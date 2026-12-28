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
    fn resume_tunnel(
        &mut self,
        target: vpn_application::client::RoutedProfile<'_>,
    ) -> Result<bool, ClientError> {
        if self.running && target.profile.host != "127.0.0.1" {
            return Err(ClientError::EngineReadiness);
        }
        Ok(self.running)
    }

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

fn restarted(directory: &TestDirectory) -> TestBackend {
    let handle = ClientHandle::spawn_with_platform(
        directory.path.clone(),
        Box::new(UserSecretProtection),
        Box::new(TunnelFixture {
            reported: RunningConnection::Tun,
            running: true,
            active_probe: false,
            probe_calls: Arc::default(),
        }),
        SubscriptionRefreshMode::Manual,
    )
    .unwrap();
    let (notify, changed) = mpsc::sync_channel(1);
    handle.set_notifier(Arc::new(move || {
        let _ = notify.try_send(());
    }));
    TestBackend { handle, changed }
}

#[test]
fn restores_verified_system_tunnel_after_client_restart_and_allows_disconnect() {
    let directory = TestDirectory::new();
    let backend = tunnel_backend(&directory, RunningConnection::Tun);
    let selected = backend.handle.snapshot().selected_profile_uuid.unwrap();
    drop(backend);
    let next = restarted(&directory);
    let status = next.wait(None, "resume tunnel");
    assert_eq!(status.last_error, None);
    assert_eq!(status.connection, ConnectionStatus::Connected);
    assert_eq!(
        status.active_profile_uuid.as_deref(),
        Some(selected.as_str())
    );
    let stopped = next.run(ClientCommand::Disconnect);
    assert_eq!(stopped.connection, ConnectionStatus::Disconnected);
    assert!(stopped.active_profile_uuid.is_none());
}

#[test]
fn unverified_system_tunnel_requires_cleanup_instead_of_claiming_connection() {
    let directory = TestDirectory::new();
    save_other_profile(&directory);
    let next = restarted(&directory);
    let status = next.wait(None, "refuse mismatched tunnel");
    assert_eq!(status.connection, ConnectionStatus::Failed);
    assert_eq!(status.last_error, Some(ClientError::EngineReadiness));
    assert!(status.cleanup_required);
    assert!(status.active_profile_uuid.is_none());
    assert!(!next.run(ClientCommand::Disconnect).cleanup_required);
}

fn save_other_profile(directory: &TestDirectory) {
    let backend = tunnel_backend(directory, RunningConnection::Tun);
    let imported = backend.run(ClientCommand::ImportText {
        title: "Mismatch".into(),
        text: "socks5://192.0.2.1:1080#Other".into(),
    });
    let other = imported
        .profiles
        .iter()
        .find(|p| p.server.starts_with("192.0.2.1"))
        .unwrap();
    backend.run(ClientCommand::SelectProfile {
        profile_uuid: other.profile_uuid.clone(),
    });
}
