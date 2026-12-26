use super::*;
use crate::client_engine::{probe_session, profile_probe::same_wireguard_identity};
use serde_json::Value;

impl AndroidEngine {
    pub(super) fn active_endpoint(
        &self,
        profile: &ProxyProfile,
        active: Option<&ProxyProfile>,
    ) -> Result<Option<ProbeEndpoint>, ClientError> {
        let endpoint = if let Some(active) = active
            && same_wireguard_identity(profile, active)
        {
            if active != profile {
                return Err(ClientError::DisconnectFirst);
            }
            Some(
                self.probe_endpoint
                    .clone()
                    .ok_or(ClientError::UnsupportedFeature)?,
            )
        } else {
            None
        };
        Ok(endpoint)
    }
}

pub(super) fn task(
    hooks: Arc<AndroidPlatform>,
    handle: i64,
    endpoint: Option<ProbeEndpoint>,
    settings: ProbeSettings,
    request: Value,
) -> vpn_application::client::OwnedProbeTask {
    Box::new(move |cancel| {
        cancel.check()?;
        if hooks.tunnel_handle().ok() != Some(handle) {
            return Err(ClientError::EngineStopped);
        }
        if let Some(endpoint) = endpoint {
            return endpoint.measure(&settings, cancel);
        }
        let response = measure(&hooks, handle, request)?;
        probe_session::result(&response, &settings, cancel)
    })
}
fn measure(hooks: &AndroidPlatform, handle: i64, request: Value) -> Result<Value, ClientError> {
    let response = if handle > 0 {
        let body = zeroize::Zeroizing::new(serde_json::json!({"probe":request}).to_string());
        hooks.runtime_config(handle, &body)
    } else {
        let body = zeroize::Zeroizing::new(request.to_string());
        hooks.offline_probe(&body)
    }
    .ok()
    .flatten()
    .ok_or(ClientError::EngineStopped)?;
    serde_json::from_str(&response).map_err(|_| ClientError::EngineInvalid)
}
