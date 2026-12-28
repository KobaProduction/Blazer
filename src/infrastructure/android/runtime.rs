//! The service owns the descriptor. Its number is used only to compare
//! equivalent renders and is never opened, closed or transferred here.
use super::{AndroidPlatform, runtime_protocol::Revision};
use crate::client_engine::{
    android_system_dns_edit, render_android_routed, runtime_edit::profile_edits,
};
use vpn_application::client::RoutedProfile;
use vpn_application::session::RuntimeUpdateError as Failure;

use serde_json::Value;
use std::time::{Duration, Instant};
use vpn_domain::routing::FlowPolicy;

#[derive(Default)]
pub(super) struct SystemDns {
    servers: Option<Value>,
    missing: Option<Instant>,
}

impl SystemDns {
    pub(super) fn active(&self) -> bool {
        self.servers.is_some()
    }

    pub(super) fn capture(&mut self, hooks: &AndroidPlatform) -> Option<Value> {
        self.servers = hooks.system_dns();
        self.servers.clone()
    }

    fn replacement(&mut self, current: Option<Value>) -> Result<Option<Value>, Failure> {
        if let Some(servers) = current {
            if servers.as_array().is_none_or(Vec::is_empty) {
                return Err(Failure::Unknown);
            }
            self.missing = None;
            return Ok((Some(&servers) != self.servers.as_ref()).then_some(servers));
        }
        // No physical network during handover. An attached network with unusable
        // resolvers is reported as an empty list above and has no grace period.
        let since = self.missing.get_or_insert_with(Instant::now);
        if since.elapsed() >= Duration::from_secs(5) {
            return Err(Failure::Unknown);
        }
        Ok(None)
    }
}

pub(super) struct Session {
    system: SystemDns,
    handle: i64,
    descriptor: i32,
    port: u16,
    probe_listener: bool,
    revision: Revision,
}

impl Session {
    pub(super) fn attach(
        hooks: &AndroidPlatform,
        descriptor: i32,
        port: u16,
        probe_listener: bool,
        system: SystemDns,
    ) -> Option<Self> {
        let handle = hooks.tunnel_handle().ok().filter(|handle| *handle > 0)?;
        let reply = hooks.runtime_config(handle, r#"{"op":"status"}"#).ok()??;
        Some(Self {
            handle,
            system,
            descriptor,
            port,
            probe_listener,
            revision: Revision::ready(&reply)?,
        })
    }

    pub(super) fn anti_dpi_failures(&self, hooks: &AndroidPlatform) -> Option<u64> {
        let reply = hooks
            .runtime_config(self.handle, r#"{"op":"status"}"#)
            .ok()??;
        serde_json::from_str::<serde_json::Value>(&reply).ok()?["anti_dpi_failures"].as_u64()
    }

    pub(super) fn apply(
        &mut self,
        hooks: &AndroidPlatform,
        old: RoutedProfile<'_>,
        new: RoutedProfile<'_>,
        policy: vpn_domain::routing::FlowPolicy,
    ) -> Result<(), Failure> {
        let mut next = SystemDns::default();
        let before = self.render(old, || self.system.servers.clone())?;
        let after = self.render(new, || next.capture(hooks))?;
        let changes = profile_edits(old.profile, new.profile, before, after, self.probe_listener)
            .ok_or(Failure::Unsupported)?;
        self.submit(hooks, policy, changes)?;
        self.system = next;
        Ok(())
    }

    fn render(
        &self,
        entry: RoutedProfile<'_>,
        system: impl FnOnce() -> Option<Value>,
    ) -> Result<Value, Failure> {
        render_android_routed(
            entry.profile,
            self.descriptor,
            self.port,
            entry.routing,
            system,
        )
        .map_err(|_| Failure::Rejected)
    }

    pub(super) fn refresh_dns(&mut self, hooks: &AndroidPlatform) -> Result<(), Failure> {
        if !self.system.active() {
            return Ok(());
        }
        let Some(servers) = self.system.replacement(hooks.system_dns())? else {
            return Ok(());
        };
        let change = android_system_dns_edit(&servers);
        self.submit(hooks, FlowPolicy::Recheck, vec![change])?;
        self.system.servers = Some(servers);
        Ok(())
    }

    fn submit(
        &mut self,
        hooks: &AndroidPlatform,
        policy: FlowPolicy,
        changes: Vec<Value>,
    ) -> Result<(), Failure> {
        if changes.is_empty() {
            return Ok(());
        }
        self.revision.apply(policy, changes, |body| {
            hooks.runtime_config(self.handle, body).ok().flatten()
        })
    }
}
