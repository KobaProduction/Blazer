//! Run one profile inside a live or batch-owned BlazeCore session.
use serde_json::{Value, json};
use std::time::Duration;
use vpn_application::client::Cancellation;
use vpn_domain::client::{ClientError, ProbeHttpMethod, ProbeMethod, ProbeSettings, ProxyProfile};

pub(crate) fn request(
    profile: &ProxyProfile,
    settings: &ProbeSettings,
    routing: Option<&vpn_domain::routing::RoutingProfile>,
    #[cfg(target_os = "android")] system: impl FnOnce() -> Option<Value>,
) -> Result<Value, ClientError> {
    settings.validate()?;
    let config = super::config::configure_profile_ingress(
        json!({"listen":"127.0.0.1:1080","protocol":{"type":"mixed"}}),
        profile,
        routing,
    )?;
    #[cfg(target_os = "android")]
    let config = super::config::android_dns::configured(config, system)?;
    let method = probe_method(settings);
    let url = probe_url(settings)?;
    Ok(
        json!({"config":config,"method":method,"url":url,"timeout_ms":settings.timeout_ms,
        "attempts":settings.attempts,"warmup":settings.http_warmup_required() || (settings.method == ProbeMethod::Tcp && settings.warmup),
        "reuse":settings.http_warmup_required()}),
    )
}
fn probe_method(settings: &ProbeSettings) -> &'static str {
    match settings.method {
        ProbeMethod::Icmp => "icmp",
        ProbeMethod::Tcp => "tcp",
        _ if settings.http_method == ProbeHttpMethod::Head => "head",
        _ => "get",
    }
}
fn probe_url(settings: &ProbeSettings) -> Result<String, ClientError> {
    Ok(if settings.method == ProbeMethod::Icmp {
        format!(
            "http://{}/",
            std::net::SocketAddr::new(settings.icmp_address()?, 80)
        )
    } else {
        settings.url.clone()
    })
}
pub(crate) fn result(
    response: &Value,
    settings: &ProbeSettings,
    cancel: &Cancellation,
) -> Result<Duration, ClientError> {
    cancel.check()?;
    match response["status"].as_str() {
        Some("ok") => {}
        Some("timeout") => return Err(ClientError::Timeout),
        Some("not_reusable") => return Err(ClientError::ProbeConnectionNotReusable),
        Some("unsupported" | "blocked") => return Err(ClientError::UnsupportedFeature),
        Some("invalid") => return Err(ClientError::EngineInvalid),
        Some("not_running") => return Err(ClientError::EngineStopped),
        _ => return Err(ClientError::Network),
    }
    let samples = response["micros"]
        .as_array()
        .ok_or(ClientError::Network)?
        .iter()
        .map(|value| value.as_u64().map(Duration::from_micros))
        .collect::<Option<Vec<_>>>()
        .filter(|samples| samples.len() == usize::from(settings.attempts))
        .ok_or(ClientError::Network)?;
    settings.aggregate(&samples)
}

#[cfg(any(windows, target_os = "linux"))]
mod desktop {
    use super::*;
    use crate::client_engine::{BlazeCoreProcess, live};
    use std::sync::{Arc, Mutex, Weak};

    type Host = Mutex<Option<BlazeCoreProcess>>;

    #[derive(Default)]
    pub(crate) struct Pool(Mutex<Weak<Host>>);

    impl Pool {
        pub(super) fn acquire(&self) -> Result<Arc<Host>, ClientError> {
            let mut slot = self.0.lock().map_err(|_| ClientError::EngineStopped)?;
            if let Some(host) = slot.upgrade() {
                return Ok(host);
            }
            let host = Arc::new(Mutex::new(None));
            *slot = Arc::downgrade(&host);
            Ok(host)
        }
    }

    impl BlazeCoreProcess {
        pub(in crate::client_engine) fn measure_route(
            &self,
            profile: &ProxyProfile,
            settings: &ProbeSettings,
            routing: Option<&vpn_domain::routing::RoutingProfile>,
            cancel: &Cancellation,
        ) -> Result<Duration, ClientError> {
            let body = zeroize::Zeroizing::new(request(profile, settings, routing)?.to_string());
            let host = self
                .probe_host
                .clone()
                .map(Ok)
                .unwrap_or_else(|| self.probe_pool.acquire())?;
            let session = if let Some(session) = self.live.as_ref() {
                session.clone()
            } else if self.connection.is_some() {
                return Err(ClientError::UnsupportedFeature);
            } else {
                self.offline_session(&host, cancel)?
            };
            let response = session.probe(&body, cancel)?;
            result(&response, settings, cancel)
        }

        fn offline_session(
            &self,
            host: &Host,
            cancel: &Cancellation,
        ) -> Result<live::Session, ClientError> {
            let mut guard = host.lock().map_err(|_| ClientError::EngineStopped)?;
            cancel.check()?;
            if guard.is_none() {
                *guard = Some(self.start_offline_probe(cancel)?);
            }
            guard
                .as_ref()
                .and_then(|engine| engine.live.clone())
                .ok_or(ClientError::EngineStart)
        }
        fn start_offline_probe(&self, cancel: &Cancellation) -> Result<Self, ClientError> {
            let spec = self.proxy_spec();
            if !spec.source_path.is_file() {
                return Err(ClientError::EngineNotFound);
            }
            let mut engine = Self::new(spec.clone(), self.data_directory.clone(), 0);
            let mut document = json!({"version":1});
            engine.live = Some(
                live::Session::attach(&mut document, &spec.expected_version)
                    .ok_or(ClientError::UnsupportedFeature)?,
            );
            let directory = engine.check_probe_configuration(&spec, &document, cancel)?;
            engine.start_config(directory, None, cancel)?;
            Ok(engine)
        }
        pub(in crate::client_engine) fn share_probes(
            &self,
            context: &mut Self,
        ) -> Result<(), ClientError> {
            context.live = self.live.clone();
            context.probe_host = Some(self.probe_pool.acquire()?);
            Ok(())
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub(super) use desktop::Pool;
