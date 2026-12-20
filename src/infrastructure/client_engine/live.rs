//! Session-scoped local management transport. Never accept endpoints from profiles.
use super::config;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;
use vpn_application::session::RuntimeUpdateError as Failure;
use vpn_domain::client::{ProxyProfile, Secret};
use vpn_domain::routing::RoutingProfile;

const LISTENER: &str = "blazer-runtime";
const PATCH_LIMIT_BYTES: usize = 65536;
const LEGACY_RELEASE: &str = "0.31";

#[derive(Clone)]
pub(super) struct Session {
    path: std::path::PathBuf,
    secret: Secret,
    #[cfg(target_os = "linux")]
    _owner: std::sync::Arc<tempfile::TempDir>,
    revision: Option<(String, u64)>,
    pub(super) preserves_tun: bool,
}

impl Session {
    pub(super) fn attach(document: &mut Value, version: &str) -> Option<Self> {
        // This release has no negotiated live-edit contract on any desktop.
        if version == LEGACY_RELEASE {
            return None;
        }
        #[cfg(windows)]
        let path =
            std::path::PathBuf::from(format!(r"\\.\pipe\blazecore-{}", Uuid::new_v4().simple()));
        #[cfg(target_os = "linux")]
        let (owner, path) = {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::Builder::new()
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()
                .ok()?;
            let path = dir.path().join("control.sock");
            if path.as_os_str().len() >= 108 {
                return None;
            }
            (dir, path)
        };
        let secret = Secret::new(format!(
            "{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        ));
        document["management"]["listeners"][LISTENER] =
            json!({"path":path,"management_api":true,"secret":secret.expose()});
        Some(Self {
            path,
            secret,
            revision: None,
            preserves_tun: false,
            #[cfg(target_os = "linux")]
            _owner: std::sync::Arc::new(owner),
        })
    }

    pub(super) fn probe(
        &self,
        body: &str,
        cancel: &vpn_application::client::Cancellation,
    ) -> Result<Value, vpn_domain::client::ClientError> {
        use vpn_domain::client::ClientError;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ClientError::EngineStart)?;
        runtime.block_on(async {
            let operation = async {
                #[cfg(windows)]
                let stream = loop {
                    match tokio::net::windows::named_pipe::ClientOptions::new().open(&self.path) {
                        Ok(stream) => break stream,
                        Err(err) if err.raw_os_error() == Some(231) => {
                            tokio::time::sleep(Duration::from_millis(15)).await
                        }
                        Err(_) => return Err(ClientError::EngineStopped),
                    }
                };
                #[cfg(target_os = "linux")]
                let stream = tokio::net::UnixStream::connect(&self.path)
                    .await
                    .map_err(|_| ClientError::EngineStopped)?;
                match self
                    .exchange(stream, "POST", "/v1/runtime/probe", body)
                    .await
                {
                    Some((200, value)) => Ok(value),
                    Some((404 | 405, _)) => Err(ClientError::UnsupportedFeature),
                    _ => Err(ClientError::Network),
                }
            };
            tokio::pin!(operation);
            let deadline = tokio::time::sleep(Duration::from_secs(75));
            tokio::pin!(deadline);
            loop {
                cancel.check()?;
                tokio::select! {
                    response = &mut operation => return response,
                    _ = &mut deadline => return Err(ClientError::Timeout),
                    _ = tokio::time::sleep(Duration::from_millis(25)) => {}
                }
            }
        })
    }

    pub(super) fn initialize(&mut self) {
        self.revision = None;
        self.preserves_tun = false;
        let revision = self
            .request_json("GET", "/v1/runtime", "")
            .and_then(ready_revision);
        let Some(revision) = revision else { return };
        let capabilities = self.request_json("GET", "/v1/runtime/capabilities", "");
        if let Some(preserves_tun) = capabilities.as_ref().and_then(patch_capability) {
            self.revision = Some(revision);
            self.preserves_tun = preserves_tun;
        }
    }

    pub(super) fn update(
        &mut self,
        changes: Vec<Value>,
        policy: vpn_domain::routing::FlowPolicy,
    ) -> Result<(), Failure> {
        if changes.is_empty() {
            return Ok(());
        }
        let (epoch, generation) = self.revision.clone().ok_or(Failure::Unsupported)?;
        let body = zeroize::Zeroizing::new(
            json!({"epoch":epoch, "generation":generation, "changes":changes, "flow_policy":policy.name()}).to_string(),
        );
        if body.len() > PATCH_LIMIT_BYTES {
            return Err(Failure::Rejected);
        }
        let result = patch_result(
            self.response("PATCH", "/v1/runtime/config", &body),
            &epoch,
            generation,
        );
        match result {
            Ok(next) => self.revision = Some((epoch, next)),
            Err(ref error) if invalidates_revision(error) => self.revision = None,
            Err(_) => {}
        }
        result.map(|_| ())
    }

    pub(super) fn request_json(&self, method: &str, path: &str, body: &str) -> Option<Value> {
        let (code, value) = self.response(method, path, body)?;
        (code == 200).then_some(value)
    }

    fn response(&self, method: &str, path: &str, body: &str) -> Option<(u16, Value)> {
        if tokio::runtime::Handle::try_current().is_ok() {
            return None;
        }
        self.blocking_response(method, path, body)
    }

    // Also called from the observer's spawn_blocking threads, which carry a Tokio
    // handle even though they are not polling the observer's async event loop.
    fn blocking_response(&self, method: &str, path: &str, body: &str) -> Option<(u16, Value)> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        rt.block_on(async {
            let duration = match method {
                "PATCH" => 32,
                "POST" => 6,
                _ => 2,
            };
            tokio::time::timeout(Duration::from_secs(duration), async {
                #[cfg(windows)]
                let stream = loop {
                    match tokio::net::windows::named_pipe::ClientOptions::new().open(&self.path) {
                        Ok(stream) => break stream,
                        Err(err) if err.raw_os_error() == Some(231) => {
                            tokio::time::sleep(Duration::from_millis(15)).await
                        }
                        Err(_) => return None,
                    }
                };
                #[cfg(target_os = "linux")]
                let stream = tokio::net::UnixStream::connect(&self.path).await.ok()?;
                self.exchange(stream, method, path, body).await
            })
            .await
            .ok()?
        })
    }

    async fn exchange(
        &self,
        mut stream: impl AsyncRead + AsyncWrite + Unpin,
        method: &str,
        path: &str,
        body: &str,
    ) -> Option<(u16, Value)> {
        let header = zeroize::Zeroizing::new(format!(
            "{method} {path} HTTP/1.0\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.secret.expose(),
            body.len()
        ));
        stream.write_all(header.as_bytes()).await.ok()?;
        stream.write_all(body.as_bytes()).await.ok()?;
        let mut response = String::new();
        stream
            .take(16384)
            .read_to_string(&mut response)
            .await
            .ok()?;
        let (head, data) = response.split_once("\r\n\r\n")?;
        let code = head.split_whitespace().nth(1)?.parse().ok()?;
        Some((
            code,
            if code == 204 {
                Value::Null
            } else {
                serde_json::from_str(data).ok()?
            },
        ))
    }
}

impl super::least_ping::RuntimeControl for Session {
    fn ready(&self) -> bool {
        self.revision.is_some()
    }

    fn probe(&self, request: Value) -> Option<Value> {
        let (status, reply) =
            self.blocking_response("POST", "/v1/runtime/probe", &request.to_string())?;
        (status == 200).then_some(reply)
    }

    fn select(&self, group: &str, member: &str) -> bool {
        let path = format!("/proxies/{group}?preserve=true");
        let body = json!({"name":member}).to_string();
        matches!(self.blocking_response("PUT", &path, &body), Some((204, _)))
    }
}

fn ready_revision(response: Value) -> Option<(String, u64)> {
    let epoch = response["epoch"].as_str()?;
    if response["ready"] != true
        || epoch.is_empty()
        || epoch.len() > 128
        || epoch.contains(|ch: char| ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    Some((epoch.to_owned(), response["generation"].as_u64()?))
}

fn patch_capability(response: &Value) -> Option<bool> {
    (response["patch"].as_bool() == Some(true))
        .then(|| response["preserves_tun"].as_bool() == Some(true))
}

fn patch_result(
    response: Option<(u16, Value)>,
    epoch: &str,
    generation: u64,
) -> Result<u64, Failure> {
    let (status, response) = response.ok_or(Failure::Unknown)?;
    match status {
        200 => super::runtime_edit::acknowledged_generation(&response, generation, Some(epoch)),
        409 => Err(Failure::Conflict),
        400 | 422 => Err(super::runtime_edit::rejection(&response)),
        404 | 405 => Err(Failure::Unsupported),
        _ => Err(Failure::Unknown),
    }
}

fn invalidates_revision(failure: &Failure) -> bool {
    matches!(
        failure,
        Failure::Unknown | Failure::Conflict | Failure::Unsupported
    )
}

pub(super) fn remove_listener(document: &mut Value) {
    let Some(management) = document
        .get_mut("management")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    if let Some(listeners) = management
        .get_mut("listeners")
        .and_then(Value::as_object_mut)
    {
        listeners.remove(LISTENER);
        if listeners.is_empty() {
            management.remove("listeners");
        }
    }
    if management.is_empty()
        && let Some(root) = document.as_object_mut()
    {
        root.remove("management");
    }
}

pub(super) fn edits(
    old: &ProxyProfile,
    new: &ProxyProfile,
    current: Option<&RoutingProfile>,
    next: Option<&RoutingProfile>,
    tunnel: bool,
    probe_listener: bool,
) -> Option<Vec<Value>> {
    let render = |profile, policy| -> Option<Value> {
        if tunnel {
            return super::managed_tunnel::document(profile, policy).ok();
        }
        let bytes = zeroize::Zeroizing::new(config::render(profile, 1080, policy).ok()?);
        serde_json::from_slice(&bytes).ok()
    };
    super::runtime_edit::profile_edits(
        old,
        new,
        render(old, current)?,
        render(new, next)?,
        probe_listener,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_trusted_desktop_release_does_not_change_the_connection_document() {
        let mut document = json!({"inbounds":{}});
        let original = document.clone();
        assert!(Session::attach(&mut document, LEGACY_RELEASE).is_none());
        assert_eq!(document, original);
    }

    #[test]
    fn patch_and_tun_must_be_explicitly_advertised() {
        assert_eq!(patch_capability(&json!({"preserves_tun":true})), None);
        assert_eq!(
            patch_capability(&json!({"patch":false,"preserves_tun":true})),
            None
        );
        assert_eq!(patch_capability(&json!({"patch":true})), Some(false));
        assert_eq!(
            patch_capability(&json!({"patch":true,"preserves_tun":true})),
            Some(true)
        );
    }

    #[test]
    fn only_a_ready_identified_generation_can_be_edited() {
        let response = |epoch, ready| json!({"epoch":epoch,"ready":ready,"generation":7});
        assert_eq!(
            ready_revision(response("epoch-a", true)),
            Some(("epoch-a".into(), 7))
        );
        assert_eq!(ready_revision(response("epoch-a", false)), None);
        assert_eq!(ready_revision(response("invalid epoch", true)), None);
        assert_eq!(
            ready_revision(json!({"epoch":"epoch-a","ready":true})),
            None
        );
    }

    #[test]
    fn an_unknown_or_conflicted_edit_invalidates_local_authority() {
        let applied = json!({"epoch":"a","generation":9});
        assert_eq!(patch_result(Some((200, applied)), "a", 7), Ok(9));
        let outcomes = [
            None,
            Some((504, json!({}))),
            Some((409, json!({}))),
            Some((200, json!({"epoch":"other","generation":9}))),
        ];
        for outcome in outcomes {
            assert!(invalidates_revision(
                &patch_result(outcome, "a", 7).unwrap_err()
            ));
        }
        let rejected = Some((
            422,
            json!({"status":"restart_required","fields":["/routing"]}),
        ));
        let failure = patch_result(rejected, "a", 7).unwrap_err();
        assert_eq!(failure, Failure::RestartRequired(vec!["/routing".into()]));
        assert!(!invalidates_revision(&failure));
    }

    #[test]
    fn a_rejected_optional_listener_leaves_observer_and_ordinary_config_untouched() {
        let mut document = json!({
            "management":{"listeners":{"blazer-runtime":{},"blazer-observer":{}}},
            "outbounds":{"direct":{"protocol":{"type":"direct"}}}
        });
        remove_listener(&mut document);
        assert_eq!(
            document,
            json!({
                "management":{"listeners":{"blazer-observer":{}}},
                "outbounds":{"direct":{"protocol":{"type":"direct"}}}
            })
        );
        let mut standalone = json!({"management":{"listeners":{"blazer-runtime":{}}}});
        remove_listener(&mut standalone);
        assert_eq!(standalone, json!({}));
    }
}
