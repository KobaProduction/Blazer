use super::*;
#[cfg(any(windows, target_os = "linux"))]
pub(super) fn update_ingress(
    connection: Option<RunningConnection>,
    preserves_tun: bool,
) -> Result<live::Ingress, vpn_application::session::RuntimeUpdateError> {
    use vpn_application::session::RuntimeUpdateError as Failure;
    let tunnel = connection == Some(RunningConnection::Tun);
    if tunnel && !preserves_tun {
        return Err(Failure::Unsupported);
    }
    Ok(if tunnel {
        live::Ingress::Tunnel
    } else {
        live::Ingress::Proxy
    })
}
impl BlazeCoreProcess {
    pub(super) fn start_tunnel(
        &mut self,
        routed: RoutedProfile<'_>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        #[cfg(windows)]
        {
            windows_tunnel::start(self, routed.profile, routed.routing, cancel)
        }
        #[cfg(target_os = "linux")]
        {
            linux_tunnel::start(self, routed.profile, routed.routing, cancel)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (routed, cancel);
            Err(ClientError::UnsupportedMode)
        }
    }
    pub(super) fn start_proxy(
        &mut self,
        RoutedProfile { profile, routing }: RoutedProfile<'_>,
        local_port: u16,
        cancel: &Cancellation,
    ) -> Result<SocketAddr, ClientError> {
        let configured_port = if self.port_override != 0 {
            self.port_override
        } else {
            local_port
        };
        let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, configured_port))
            .map_err(|_| ClientError::EngineStart)?;
        let address = reservation
            .local_addr()
            .map_err(|_| ClientError::EngineStart)?;
        let document = Zeroizing::new(config::render(profile, address.port(), routing)?);
        let spec = self.proxy_spec();
        let directory = self.prepare_profile_using(&spec, profile, &document, cancel)?;
        drop(reservation);
        self.start_config(directory, RunningConnection::LocalProxy(address), cancel)?;
        Ok(address)
    }
    #[cfg(windows)]
    pub(super) fn enable_system_proxy(
        &mut self,
        address: SocketAddr,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        match system_proxy::SystemProxyGuard::start(address, cancel) {
            Ok(guard) => {
                self.system_proxy = Some(guard);
                self.connection = Some(RunningConnection::SystemProxy(address));
            }
            Err(error) => {
                self.stop()?;
                return Err(error);
            }
        }
        Ok(())
    }
    pub(super) fn stop_helpers(&mut self) -> Result<(), ClientError> {
        #[cfg(not(target_os = "android"))]
        {
            if let Some(observer) = self.probes.observer.as_mut() {
                observer.stop()?;
            }
            self.probes = ProbeState::default();
        }
        #[cfg(windows)]
        if let Some(guard) = self.system_proxy.as_mut() {
            guard.stop()?;
            self.system_proxy = None;
        }
        Ok(())
    }
    pub(super) fn check_helpers(&mut self) -> Result<(), ClientError> {
        #[cfg(not(target_os = "android"))]
        if let Some(observer) = self.probes.observer.as_ref()
            && observer.is_finished()
        {
            let error = observer.failure();
            self.stop()?;
            return Err(error);
        }
        #[cfg(windows)]
        if let Some(guard) = self.system_proxy.as_mut()
            && !guard.is_running()?
        {
            self.stop()?;
            return Err(ClientError::SystemProxyRestoreFailed);
        }
        Ok(())
    }
}
