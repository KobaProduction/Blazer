//! Session-scoped local management transport. Never accept endpoints from profiles.
use super::config;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;
use vpn_application::client::RoutedProfile;
use vpn_application::session::RuntimeUpdateError as Failure;
use vpn_domain::client::{ClientError, Secret};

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
    #[cfg(target_os = "linux")]
    fn unix_socket() -> Option<(tempfile::TempDir, std::path::PathBuf)> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .ok()?;
        let path = dir.path().join("control.sock");
        if path.as_os_str().len() >= 108 {
            return None;
        }
        Some((dir, path))
    }
    #[cfg(windows)]
    async fn connect(
        &self,
    ) -> Result<tokio::net::windows::named_pipe::NamedPipeClient, ClientError> {
        loop {
            match tokio::net::windows::named_pipe::ClientOptions::new().open(&self.path) {
                Ok(stream) => return Ok(stream),
                Err(err) if err.raw_os_error() == Some(231) => {
                    tokio::time::sleep(Duration::from_millis(15)).await
                }
                Err(_) => return Err(ClientError::EngineStopped),
            }
        }
    }
    #[cfg(target_os = "linux")]
    async fn connect(&self) -> Result<tokio::net::UnixStream, ClientError> {
        tokio::net::UnixStream::connect(&self.path)
            .await
            .map_err(|_| ClientError::EngineStopped)
    }
    fn session_secret() -> Secret {
        Secret::new(format!(
            "{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        ))
    }
    #[cfg(windows)]
    fn pipe_path(version: &str) -> Option<std::path::PathBuf> {
        if version == "0.31" {
            return None;
        }
        Some(std::path::PathBuf::from(format!(
            r"\\.\pipe\blazecore-{}",
            Uuid::new_v4().simple()
        )))
    }
    pub(super) fn attach(document: &mut Value, version: &str) -> Option<Self> {
        #[cfg(windows)]
        let path = Self::pipe_path(version)?;
        #[cfg(target_os = "linux")]
        let (owner, path) = Self::unix_socket()?;
        let _ = version;
        let secret = Self::session_secret();
        document["management"]["listeners"]["blazer-runtime"] =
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
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ClientError::EngineStart)?;
        runtime.block_on(async {
            let operation = self.probe_request(body);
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
    async fn probe_request(&self, body: &str) -> Result<Value, ClientError> {
        let stream = self.connect().await?;
        match self
            .exchange(stream, "POST", "/v1/runtime/probe", body)
            .await
        {
            Some((200, value)) => Ok(value),
            Some((404 | 405, _)) => Err(ClientError::UnsupportedFeature),
            _ => Err(ClientError::Network),
        }
    }
    pub(super) fn initialize(&mut self) {
        self.revision = self.request("GET", "/v1/runtime", "");
        self.preserves_tun = self
            .request_json("GET", "/v1/runtime/capabilities", "")
            .is_some_and(|caps| caps["preserves_tun"] == true);
    }

    pub(super) fn update(
        &mut self,
        changes: Vec<Value>,
        policy: vpn_domain::routing::FlowPolicy,
    ) -> Result<(), Failure> {
        if changes.is_empty() {
            return Ok(());
        }
        let (epoch, generation) = self.revision.as_ref().ok_or(Failure::Unsupported)?;
        let body = zeroize::Zeroizing::new(
            json!({"epoch":epoch, "generation":generation, "changes":changes, "flow_policy":policy.name()}).to_string(),
        );
        if body.len() > 65536 {
            return Err(Failure::Rejected);
        }
        let response = self.patch_config(&body)?;
        let next =
            super::runtime_edit::acknowledged_generation(&response, *generation, Some(epoch))?;
        self.revision = Some((epoch.clone(), next));
        Ok(())
    }
    fn patch_config(&self, body: &str) -> Result<Value, Failure> {
        let (code, response) = self
            .response("PATCH", "/v1/runtime/config", body)
            .ok_or(Failure::Unknown)?;
        match code {
            200 => {}
            409 => return Err(Failure::Conflict),
            400 | 422 => return Err(super::runtime_edit::rejection(&response)),
            404 | 405 => return Err(Failure::Unsupported),
            _ => return Err(Failure::Unknown),
        }
        Ok(response)
    }
    fn request(&self, method: &str, path: &str, body: &str) -> Option<(String, u64)> {
        let result = self.request_json(method, path, body)?;
        Some((
            result["epoch"].as_str()?.to_owned(),
            result["generation"].as_u64()?,
        ))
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
                let stream = self.connect().await.ok()?;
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
        Self::parse_response(&response)
    }
    fn parse_response(response: &str) -> Option<(u16, Value)> {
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

pub(super) enum Ingress {
    Tunnel,
    Proxy,
}

pub(super) fn edits(
    old: RoutedProfile<'_>,
    new: RoutedProfile<'_>,
    ingress: Ingress,
    probe_listener: bool,
) -> Option<Vec<Value>> {
    let render = |entry: RoutedProfile<'_>| -> Option<Value> {
        if matches!(ingress, Ingress::Tunnel) {
            return super::managed_tunnel::document(entry.profile, entry.routing).ok();
        }
        let bytes =
            zeroize::Zeroizing::new(config::render(entry.profile, 1080, entry.routing).ok()?);
        serde_json::from_slice(&bytes).ok()
    };
    super::runtime_edit::profile_edits(
        old.profile,
        new.profile,
        render(old)?,
        render(new)?,
        probe_listener,
    )
}
