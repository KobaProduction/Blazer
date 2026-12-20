use std::sync::Arc;

use vpn_application::client::ClientError;

use crate::client_engine::RuntimeControl;

use super::AndroidPlatform;

pub(super) struct AndroidSelectorControl {
    hooks: Arc<AndroidPlatform>,
    handle: i64,
}

impl AndroidSelectorControl {
    pub(super) fn new(hooks: Arc<AndroidPlatform>) -> Result<Self, ClientError> {
        let handle = hooks
            .tunnel_handle()
            .map_err(|_| ClientError::EngineReadiness)?;
        if handle <= 0 {
            return Err(ClientError::EngineReadiness);
        }
        Ok(Self { hooks, handle })
    }
}

impl RuntimeControl for AndroidSelectorControl {
    fn ready(&self) -> bool {
        self.hooks.selector_ready(self.handle).unwrap_or(false)
    }

    fn select(&self, group: &str, member: &str) -> bool {
        self.hooks
            .select_outbound(self.handle, group, member)
            .unwrap_or(false)
    }

    fn probe(&self, request: serde_json::Value) -> Option<serde_json::Value> {
        let body = serde_json::json!({"probe":request}).to_string();
        let reply = self.hooks.runtime_config(self.handle, &body).ok()??;
        serde_json::from_str(&reply).ok()
    }
}
