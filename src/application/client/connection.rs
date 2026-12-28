//! Connection mode and engine lifecycle commands.

use crate::session::RoutingReconnect;

use super::{
    ActiveConnection, Cancellation, ClientApplication, ClientError, ConnectionMode, EngineRuntime,
};

impl ActiveConnection {
    fn new(
        target: crate::client::RoutedProfile<'_>,
        mode: ConnectionMode,
        connection_id: String,
    ) -> Self {
        Self {
            settings_revision: 0,
            update_error: None,
            applied: target.profile.clone(),
            connection_id,
            profile_uuid: target.profile.profile_uuid.clone(),
            mode,
            routing: target.routing.cloned(),
        }
    }
}

impl ClientApplication {
    pub fn set_local_proxy_port(&mut self, port: u16) -> Result<(), ClientError> {
        if !self.capabilities().supports(ConnectionMode::LocalProxy) {
            return Err(ClientError::UnsupportedMode);
        }
        if self.catalog.settings.local_proxy_port == port {
            return Ok(());
        }
        let mut candidate = self.catalog.clone();
        candidate.settings.local_proxy_port = port;
        self.commit(candidate)
    }

    pub fn set_connection_mode(&mut self, mode: ConnectionMode) -> Result<(), ClientError> {
        if !self.capabilities().supports(mode) {
            return Err(ClientError::UnsupportedMode);
        }
        if self.active.is_some() && self.catalog.settings.connection_mode != mode {
            return Err(ClientError::DisconnectFirst);
        }
        if self.catalog.settings.connection_mode == mode {
            return Ok(());
        }
        let mut candidate = self.catalog.clone();
        candidate.settings.connection_mode = mode;
        self.commit(candidate)
    }

    pub fn connect(
        &mut self,
        mode: ConnectionMode,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        if !self.capabilities().supports(mode) {
            return Err(ClientError::UnsupportedMode);
        }
        if self.active.is_some() {
            return Err(ClientError::DisconnectFirst);
        }
        let selected = self
            .catalog
            .selected_profile_uuid
            .clone()
            .ok_or(ClientError::NoProfileSelected)?;
        self.start_profile(&selected, mode, cancel)
    }

    pub fn reconnect_routing(
        &mut self,
        pending: &RoutingReconnect,
        cancel: &Cancellation,
        on_start: impl FnOnce(&Self),
    ) -> Result<(), ClientError> {
        if self.routing_reconnect_pending().as_ref() != Some(pending) {
            return Err(ClientError::InvalidInput);
        }
        let active = self.active.as_ref().ok_or(ClientError::InvalidInput)?;
        let profile_uuid = self
            .catalog
            .selected_profile_uuid
            .clone()
            .ok_or(ClientError::NoProfileSelected)?;
        let mode = active.mode;
        cancel.check()?;
        on_start(self);
        self.disconnect()?;
        self.start_profile(&profile_uuid, mode, cancel)
    }

    fn start_profile(
        &mut self,
        profile_uuid: &str,
        mode: ConnectionMode,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        let profile = Self::catalog_profile(&self.catalog, profile_uuid)?;
        let routing = self.catalog.routing.for_profile(profile);
        cancel.check()?;
        let target = crate::client::RoutedProfile::new(&profile.profile, routing.as_ref());
        let port = self.catalog.settings.local_proxy_port;
        self.services
            .engine
            .start_with_routing(mode, target, port, cancel)?;
        self.active = Some(ActiveConnection::new(
            target,
            mode,
            self.services.uuids.new_uuid(),
        ));
        Ok(())
    }

    pub fn resume_tunnel(&mut self) -> Result<bool, ClientError> {
        if self.active.is_some() || self.catalog.settings.connection_mode != ConnectionMode::Tun {
            return Ok(false);
        }
        let Some(uuid) = &self.catalog.selected_profile_uuid else {
            return Ok(false);
        };
        let profile = Self::catalog_profile(&self.catalog, uuid)?;
        let routing = self.catalog.routing.for_profile(profile);
        let target = crate::client::RoutedProfile::new(&profile.profile, routing.as_ref());
        if !self.services.engine.resume_tunnel(target)? {
            return Ok(false);
        }
        self.active = Some(ActiveConnection::new(
            target,
            ConnectionMode::Tun,
            self.services.uuids.new_uuid(),
        ));
        Ok(true)
    }

    pub fn disconnect(&mut self) -> Result<(), ClientError> {
        self.services.engine.stop()?;
        self.active = None;
        Ok(())
    }

    pub fn anti_dpi_failures(&self) -> Option<u64> {
        let policy = self.active.as_ref()?.routing.as_ref()?;
        if policy.input.anti_dpi.is_empty() && policy.overlay.is_none() {
            return None;
        }
        self.services.engine.anti_dpi_failures()
    }

    pub fn poll_engine(&mut self) -> Result<EngineRuntime, ClientError> {
        let runtime = self.services.engine.poll()?;
        match runtime {
            EngineRuntime::Stopped => self.active = None,
            EngineRuntime::Running(connection) if self.active_mode() != Some(connection.mode()) => {
                return Err(ClientError::EngineReadiness);
            }
            EngineRuntime::Running(_) => {}
        }
        Ok(runtime)
    }
}
