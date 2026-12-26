use super::*;

pub(super) fn tunnel_backend(
    directory: &TestDirectory,
    reported: RunningConnection,
) -> TestBackend {
    tunnel_backend_with_probe(directory, reported, false, Arc::new(Mutex::new(Vec::new())))
}

pub(super) fn tunnel_backend_with_probe(
    directory: &TestDirectory,
    reported: RunningConnection,
    active_probe: bool,
    probe_calls: Arc<Mutex<Vec<String>>>,
) -> TestBackend {
    let handle = ClientHandle::spawn_with_platform(
        directory.path.clone(),
        Box::new(UserSecretProtection),
        Box::new(TunnelFixture {
            reported,
            running: false,
            active_probe,
            probe_calls,
        }),
        SubscriptionRefreshMode::Manual,
    )
    .expect("spawn backend with injected engine");
    let backend = TestBackend::from_handle(handle);
    configure_tunnel(&backend);
    backend
}

struct TunnelFixture {
    reported: RunningConnection,
    running: bool,
    active_probe: bool,
    probe_calls: Arc<Mutex<Vec<String>>>,
}

impl ClientEnginePort for TunnelFixture {
    fn prepare_profile_probe(
        &self,
        profile: &ProxyProfile,
        vpn_application::client::ProbeContext {
            active,
            reuse_active_proxy: reuse,
        }: vpn_application::client::ProbeContext<'_>,
        settings: &client_core::ProbeSettings,
        _: Option<client_core::RoutingProfile>,
    ) -> Result<vpn_application::client::OwnedProbeTask, ClientError> {
        let context = Self {
            reported: self.reported,
            running: self.running,
            active_probe: self.active_probe,
            probe_calls: self.probe_calls.clone(),
        };
        let profile = profile.clone();
        let active = active.cloned();
        let settings = settings.clone();
        Ok(Box::new(move |cancel| {
            context.probe_tunnel(
                &profile,
                vpn_application::client::ProbeContext {
                    active: active.as_ref(),
                    reuse_active_proxy: reuse,
                },
                &settings,
                cancel,
            )
        }))
    }
    fn capabilities(&self) -> ModeCapabilities {
        ModeCapabilities {
            tun: true,
            ..ModeCapabilities::default()
        }
    }

    fn validate_profile(&self, _profile: &ProxyProfile) -> Result<(), ClientError> {
        Ok(())
    }

    fn supports_active_tunnel_probe(&self) -> bool {
        self.active_probe
    }

    fn probe_tunnel(
        &self,
        profile: &ProxyProfile,
        vpn_application::client::ProbeContext {
            active,
            reuse_active_proxy,
        }: vpn_application::client::ProbeContext<'_>,
        _settings: &client_core::ProbeSettings,
        cancel: &Cancellation,
    ) -> Result<Duration, ClientError> {
        cancel.check()?;
        assert!(self.running && self.active_probe);
        assert_eq!(self.reported, RunningConnection::Tun);
        assert!(active.is_some());
        assert!(!reuse_active_proxy);
        self.probe_calls
            .lock()
            .unwrap()
            .push(profile.profile_uuid.clone());
        Ok(Duration::from_millis(17))
    }

    fn start(
        &mut self,
        mode: ConnectionMode,
        _profile: &ProxyProfile,
        _local_port: u16,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        assert_eq!(mode, ConnectionMode::Tun);
        cancel.check()?;
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), ClientError> {
        self.running = false;
        Ok(())
    }

    fn poll(&mut self) -> Result<EngineRuntime, ClientError> {
        Ok(if self.running {
            EngineRuntime::Running(self.reported)
        } else {
            EngineRuntime::Stopped
        })
    }
}

fn configure_tunnel(backend: &TestBackend) {
    backend.run(ClientCommand::SetConnectionMode {
        mode: ConnectionMode::Tun,
    });
    let imported = backend.run(ClientCommand::ImportText {
        title: "Tunnel fixture".into(),
        text: "socks5://127.0.0.1:1080#Tunnel".into(),
    });
    assert!(imported.selected_profile_uuid.is_some());
}
