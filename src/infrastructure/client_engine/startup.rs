use super::*;

impl BlazeCoreProcess {
    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn prepare_profile(
        &mut self,
        profile: &ProxyProfile,
        document: &[u8],
        cancel: &Cancellation,
    ) -> Result<private::PrivateDirectory, ClientError> {
        let bundled = self.spec.clone();
        self.prepare_profile_using(&bundled, profile, document, cancel)
    }

    pub(super) fn prepare_profile_using(
        &mut self,
        spec: &TrustedEngineSpec,
        profile: &ProxyProfile,
        document: &[u8],
        cancel: &Cancellation,
    ) -> Result<private::PrivateDirectory, ClientError> {
        #[cfg(target_os = "android")]
        {
            let _ = profile;
            self.prepare_using(spec, document, cancel)
        }
        #[cfg(not(target_os = "android"))]
        {
            let mut probe = probe_listener::ProbeListener::reserve(profile)?;
            let mut configuration = probe_configuration(profile, document, probe.as_mut())?;
            let named = self.attach_session(spec, &mut configuration);
            let observer = self.prepare_observer(profile, named, &mut configuration)?;
            let directory =
                self.check_with_icmp_fallback(spec, &mut configuration, probe.as_mut(), cancel)?;
            self.probes.pending_observer = observer;
            self.probes.pending_probe = probe;
            Ok(directory)
        }
    }
    #[cfg(not(target_os = "android"))]
    fn attach_session(
        &mut self,
        spec: &TrustedEngineSpec,
        configuration: &mut serde_json::Value,
    ) -> bool {
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.live = live::Session::attach(configuration, &spec.expected_version);
            self.live.is_some()
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (spec, configuration);
            false
        }
    }
    #[cfg(not(target_os = "android"))]
    fn check_with_icmp_fallback(
        &self,
        spec: &TrustedEngineSpec,
        configuration: &mut serde_json::Value,
        probe: Option<&mut probe_listener::ProbeListener>,
        cancel: &Cancellation,
    ) -> Result<private::PrivateDirectory, ClientError> {
        match self.check_probe_configuration(spec, configuration, cancel) {
            Err(ClientError::EngineInvalid)
                if probe.is_some_and(|listener| listener.remove_icmp(configuration)) =>
            {
                self.check_probe_configuration(spec, configuration, cancel)
            }
            result => result,
        }
    }

    #[cfg(not(target_os = "android"))]
    pub(super) fn check_probe_configuration(
        &self,
        spec: &TrustedEngineSpec,
        configuration: &serde_json::Value,
        cancel: &Cancellation,
    ) -> Result<private::PrivateDirectory, ClientError> {
        let document = Zeroizing::new(
            serde_json::to_vec(configuration).map_err(|_| ClientError::EngineInvalid)?,
        );
        self.prepare_using(spec, &document, cancel)
    }

    #[cfg(all(test, windows))]
    pub(super) fn prepare(
        &self,
        document: &[u8],
        cancel: &Cancellation,
    ) -> Result<private::PrivateDirectory, ClientError> {
        self.prepare_using(&self.spec, document, cancel)
    }

    pub(super) fn prepare_using(
        &self,
        spec: &TrustedEngineSpec,
        document: &[u8],
        cancel: &Cancellation,
    ) -> Result<private::PrivateDirectory, ClientError> {
        validate_source(spec)?;
        cancel.check()?;
        let mut directory = private::PrivateDirectory::create(&self.data_directory)?;
        let executable = copy_engine(spec, &directory.0)?;
        cancel.check()?;
        verify_version(&executable, &directory.0, &spec.expected_version, cancel)?;
        let path = directory.write_profile(document)?;
        let mut check = engine_command(&executable, &directory.0);
        check.arg("check").arg(&path);
        run_bounded(check, cancel, ClientError::EngineInvalid)?;
        Ok(directory)
    }

    #[cfg(not(target_os = "android"))]
    pub(super) fn prepare_observer(
        &self,
        profile: &ProxyProfile,
        named: bool,
        configuration: &mut serde_json::Value,
    ) -> Result<Option<least_ping::Prepared>, ClientError> {
        #[cfg(any(windows, target_os = "linux"))]
        if named {
            return least_ping::Prepared::for_runtime(profile);
        }
        let _ = named;
        let observer = least_ping::Prepared::for_profile(profile)?;
        if let Some(prepared) = &observer {
            prepared.decorate(configuration)?;
        }
        Ok(observer)
    }

    #[cfg(not(target_os = "android"))]
    pub(super) fn start_observer(
        &self,
        prepared: least_ping::Prepared,
        cancel: &Cancellation,
    ) -> Result<least_ping::Monitor, ClientError> {
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(session) = &self.live {
            return prepared.start_runtime(cancel, std::sync::Arc::new(session.clone()));
        }
        prepared.start(cancel)
    }

    pub(super) fn start_config(
        &mut self,
        directory: private::PrivateDirectory,
        connection: impl Into<Option<RunningConnection>>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        let connection = connection.into();
        cancel
            .check()
            .inspect_err(|_| self.clear_pending_probes())?;
        #[cfg(not(target_os = "android"))]
        let (observer, probe) = self.release_ports();
        self.launch(directory, connection, cancel)?;
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(session) = self.live.as_mut() {
            session.initialize();
        }
        self.connection = connection;
        #[cfg(not(target_os = "android"))]
        {
            self.probes.endpoint = probe;
            self.activate_observer(observer, cancel)?;
        }
        Ok(())
    }
    fn clear_pending_probes(&mut self) {
        #[cfg(not(target_os = "android"))]
        {
            self.probes.pending_observer = None;
            self.probes.pending_probe = None;
        }
    }
    #[cfg(not(target_os = "android"))]
    fn release_ports(
        &mut self,
    ) -> (
        Option<least_ping::Prepared>,
        Option<probe_listener::ProbeEndpoint>,
    ) {
        let mut observer = self.probes.pending_observer.take();
        if let Some(prepared) = observer.as_mut() {
            prepared.release_ports();
        }
        let probe = self
            .probes
            .pending_probe
            .take()
            .map(probe_listener::ProbeListener::release);
        (observer, probe)
    }
    fn launch(
        &mut self,
        directory: private::PrivateDirectory,
        connection: Option<RunningConnection>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        let profile_path = directory.0.join(private::RUNTIME_PROFILE);
        let (child, stdout) = RuntimeProcess::spawn(&directory.0, &profile_path)
            .map_err(|_| ClientError::EngineStart)?;
        self.child = Some(child);
        self.private_directory = Some(directory);
        if let Err(error) = self.complete_start(stdout, connection, cancel) {
            self.stop()?;
            return Err(error);
        }
        Ok(())
    }
    fn complete_start(
        &mut self,
        stdout: impl Read + Send + 'static,
        connection: Option<RunningConnection>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        watch_readiness(stdout).and_then(|marker| {
            wait_until_ready(
                self.child.as_mut().ok_or(ClientError::EngineStart)?,
                connection,
                cancel,
                marker,
            )
        })?;
        // The pinned engine has finished loading the config and reload is disabled.
        self.private_directory
            .as_mut()
            .ok_or(ClientError::EngineStart)?
            .release_profile()
    }
    #[cfg(not(target_os = "android"))]
    fn activate_observer(
        &mut self,
        observer: Option<least_ping::Prepared>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        if let Some(prepared) = observer {
            match self.start_observer(prepared, cancel) {
                Ok(monitor) => self.probes.observer = Some(monitor),
                Err(error) => {
                    self.stop()?;
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

fn validate_source(spec: &TrustedEngineSpec) -> Result<(), ClientError> {
    if !spec.source_path.is_absolute() {
        return Err(ClientError::EngineUntrusted);
    }
    let metadata = fs::metadata(&spec.source_path).map_err(|_| ClientError::EngineNotFound)?;
    if !metadata.is_file() || metadata.len() > 128 * 1024 * 1024 {
        return Err(ClientError::EngineUntrusted);
    }
    Ok(())
}
fn copy_engine(spec: &TrustedEngineSpec, directory: &Path) -> Result<PathBuf, ClientError> {
    let executable = directory.join(private::RUNTIME_EXECUTABLE);
    fs::copy(&spec.source_path, &executable).map_err(|_| ClientError::EngineNotFound)?;
    if file_sha256(&executable)? != spec.expected_sha256.to_ascii_uppercase() {
        return Err(ClientError::EngineUntrusted);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))
            .map_err(|_| ClientError::EngineUntrusted)?;
    }
    Ok(executable)
}
#[cfg(not(target_os = "android"))]
fn probe_configuration(
    profile: &ProxyProfile,
    document: &[u8],
    probe: Option<&mut probe_listener::ProbeListener>,
) -> Result<serde_json::Value, ClientError> {
    let mut configuration: serde_json::Value =
        serde_json::from_slice(document).map_err(|_| ClientError::EngineInvalid)?;
    if let Some(listener) = probe {
        if configuration["inbounds"][config::MAIN_INGRESS]["tun"].is_object() {
            listener.enable_icmp(profile)?;
        }
        listener.decorate(&mut configuration);
    }
    Ok(configuration)
}
