use super::*;

pub(super) fn engine_command(executable: &Path, directory: &Path) -> std::process::Command {
    let mut command = private::hidden_command(executable);
    command
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    if let Some(system_root) = std::env::var_os("SystemRoot") {
        let path = PathBuf::from(&system_root).join("System32");
        command
            .env_clear()
            .env("SystemRoot", system_root)
            .env("PATH", path);
    }
    #[cfg(unix)]
    command.env_clear();
    command
}

pub(super) fn file_sha256(path: &Path) -> Result<String, ClientError> {
    let mut file = fs::File::open(path).map_err(|_| ClientError::EngineUntrusted)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 16384];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| ClientError::EngineUntrusted)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:X}", digest.finalize()))
}

pub(super) fn verify_version(
    executable: &Path,
    directory: &Path,
    expected: &str,
    cancel: &Cancellation,
) -> Result<(), ClientError> {
    let mut command = engine_command(executable, directory);
    command.arg("-V").stdout(Stdio::piped());
    let mut child = command.spawn().map_err(|_| ClientError::EngineUntrusted)?;
    wait_child(&mut child, cancel, ClientError::EngineUntrusted)?;
    let mut output = String::new();
    child
        .stdout
        .take()
        .ok_or(ClientError::EngineUntrusted)?
        .take(4096)
        .read_to_string(&mut output)
        .map_err(|_| ClientError::EngineUntrusted)?;
    let version_line = output.trim();
    let actual = version_line
        .strip_prefix("BlazeCore ")
        .ok_or(ClientError::EngineUntrusted)?;
    if actual != expected && actual.split_once('+').map(|(version, _)| version) != Some(expected) {
        return Err(ClientError::EngineUntrusted);
    }
    Ok(())
}

pub(super) fn run_bounded(
    mut command: std::process::Command,
    cancel: &Cancellation,
    error: ClientError,
) -> Result<(), ClientError> {
    let mut child = command.spawn().map_err(|_| error)?;
    wait_child(&mut child, cancel, error)
}

pub(super) fn wait_child(
    child: &mut Child,
    cancel: &Cancellation,
    error: ClientError,
) -> Result<(), ClientError> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Err(error) = cancel.check() {
            stop_child(child)?;
            return Err(error);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match wait_for_exit(child, remaining.min(Duration::from_millis(20))) {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(error),
            Ok(None) if Instant::now() < deadline => {}
            _ => {
                stop_child(child)?;
                return Err(error);
            }
        }
    }
}

pub(super) fn wait_for_exit(
    child: &mut Child,
    timeout: Duration,
) -> io::Result<Option<ExitStatus>> {
    #[cfg(windows)]
    {
        child.wait_timeout(timeout)
    }
    #[cfg(not(windows))]
    {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        std::thread::sleep(timeout);
        child.try_wait()
    }
}

pub(super) fn stop_child(child: &mut Child) -> Result<(), ClientError> {
    if child.try_wait().is_ok_and(|status| status.is_some()) {
        return Ok(());
    }
    let _ = child.kill();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if child.try_wait().is_ok_and(|status| status.is_some()) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(ClientError::EngineStopped);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(super) fn watch_readiness(
    stdout: impl Read + Send + 'static,
) -> Result<Receiver<()>, ClientError> {
    let (ready, receiver) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("vpn-blazecore-readiness".to_owned())
        .spawn(move || {
            let mut stream = BufReader::new(stdout);
            for line in Read::by_ref(&mut stream)
                .take(8192)
                .lines()
                .map_while(Result::ok)
            {
                // This exact marker is emitted by the pinned BlazeCore after it binds its servers.
                if line == "Servers ready" {
                    let _ = ready.send(());
                    break;
                }
            }
            drop(ready);
            let _ = io::copy(&mut stream, &mut io::sink());
        })
        .map_err(|_| ClientError::EngineStart)?;
    Ok(receiver)
}

pub(super) fn wait_until_ready(
    child: &mut RuntimeProcess,
    connection: Option<RunningConnection>,
    cancel: &Cancellation,
    marker: Receiver<()>,
) -> Result<(), ClientError> {
    let timeout = match connection {
        Some(RunningConnection::Tun) => Duration::from_secs(20),
        _ => Duration::from_secs(8),
    };
    let deadline = Instant::now() + timeout;
    let mut servers_ready = false;
    loop {
        check_starting_process(child, cancel)?;
        let wait = readiness_wait(deadline)?;
        if !servers_ready {
            servers_ready = readiness_marker(&marker, wait)?;
            if !servers_ready {
                continue;
            }
        }
        if connection_ready(connection) {
            return check_starting_process(child, cancel);
        }
        std::thread::sleep(wait);
    }
}
fn connection_ready(connection: Option<RunningConnection>) -> bool {
    match connection {
        Some(RunningConnection::LocalProxy(address) | RunningConnection::SystemProxy(address)) => {
            socks_ready(address)
        }
        None | Some(RunningConnection::Tun) => true,
    }
}
fn readiness_wait(deadline: Instant) -> Result<Duration, ClientError> {
    let wait = deadline
        .saturating_duration_since(Instant::now())
        .min(Duration::from_millis(25));
    if wait.is_zero() {
        return Err(ClientError::EngineReadiness);
    }
    Ok(wait)
}
fn readiness_marker(marker: &Receiver<()>, wait: Duration) -> Result<bool, ClientError> {
    match marker.recv_timeout(wait) {
        Ok(()) => Ok(true),
        Err(mpsc::RecvTimeoutError::Timeout) => Ok(false),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(ClientError::EngineStart),
    }
}
pub(super) fn check_starting_process(
    child: &mut RuntimeProcess,
    cancel: &Cancellation,
) -> Result<(), ClientError> {
    cancel.check()?;
    if !child.is_running().map_err(|_| ClientError::EngineStart)? {
        return Err(ClientError::EngineStart);
    }
    Ok(())
}

pub(super) fn socks_ready(address: SocketAddr) -> bool {
    fn probe(address: SocketAddr) -> std::io::Result<bool> {
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(100))?;
        stream.set_read_timeout(Some(Duration::from_millis(150)))?;
        stream.set_write_timeout(Some(Duration::from_millis(150)))?;
        stream.write_all(&[5, 1, 0])?;
        let mut reply = [0u8; 2];
        stream.read_exact(&mut reply)?;
        Ok(reply == [5, 0])
    }
    probe(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        address.port(),
    ))
    .unwrap_or(false)
}
