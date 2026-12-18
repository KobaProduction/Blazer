//! The service owns the descriptor. Its number is used only to compare
//! equivalent renders and is never opened, closed or transferred here.
use super::{AndroidPlatform, runtime_protocol::Revision};
use crate::client_engine::{render_android_routed, runtime_edit::document_edits};
use vpn_application::session::RuntimeUpdateError as Failure;
use vpn_domain::{client::ProxyProfile, routing::RoutingProfile};

pub(super) struct Session {
    handle: i64,
    descriptor: i32,
    port: u16,
    revision: Revision,
}

impl Session {
    pub(super) fn attach(hooks: &AndroidPlatform, descriptor: i32, port: u16) -> Option<Self> {
        let handle = hooks.tunnel_handle().ok().filter(|handle| *handle > 0)?;
        let reply = hooks.runtime_config(handle, r#"{"op":"status"}"#).ok()??;
        Some(Self {
            handle,
            descriptor,
            port,
            revision: Revision::ready(&reply)?,
        })
    }

    pub(super) fn apply(
        &mut self,
        hooks: &AndroidPlatform,
        old: &ProxyProfile,
        new: &ProxyProfile,
        current: Option<&RoutingProfile>,
        next: Option<&RoutingProfile>,
    ) -> Result<(), Failure> {
        let render =
            |profile, policy| render_android_routed(profile, self.descriptor, self.port, policy);
        let (Ok(before), Ok(after)) = (render(old, current), render(new, next)) else {
            return Err(Failure::Rejected);
        };
        let changes = document_edits(before, after).ok_or(Failure::Unsupported)?;
        self.revision.apply(changes, |body| {
            hooks.runtime_config(self.handle, body).ok().flatten()
        })
    }
}
