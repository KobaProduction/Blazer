//! Bounded desktop IPC commands share the same queue and catalog owner as the GUI.
use super::*;

pub struct RuntimeControl {
    sender: SyncSender<Envelope>,
    submission: Arc<Mutex<Submission>>,
    snapshot: Arc<RwLock<ClientSnapshot>>,
}

impl ClientHandle {
    pub fn runtime_control(&self) -> RuntimeControl {
        RuntimeControl {
            sender: self.sender.clone(),
            submission: self.submission.clone(),
            snapshot: self.snapshot.clone(),
        }
    }
}

impl RuntimeControl {
    pub fn request(
        args: impl Iterator<Item = std::ffi::OsString>,
        input: impl std::io::Read,
    ) -> std::io::Result<String> {
        let invalid = invalid_request;
        let args = args
            .map(|s| s.into_string().map_err(|_| invalid()))
            .collect::<std::io::Result<Vec<_>>>()?;
        match args.as_slice() {
            [cmd] if matches!(cmd.as_str(), "status" | "save" | "rollback" | "revert") => {
                Ok(cmd.clone())
            }
            [cmd, id] if id.len() <= 64 && !id.contains(char::is_whitespace) => {
                request_with_id(cmd, id, input)
            }
            _ => Err(invalid()),
        }
    }

    pub fn execute(&self, request: &str) -> String {
        self.run(request)
            .unwrap_or_else(|error| format!("error={error:?}"))
    }

    fn run(&self, request: &str) -> Result<String, ClientError> {
        let (command, body) = request.split_once('\n').unwrap_or((request, ""));
        let snapshot = self
            .snapshot
            .read()
            .map_err(|_| ClientError::EngineStopped)?;
        let command = match command {
            "status" if body.is_empty() => return Ok(status(&snapshot)),
            "save" if body.is_empty() => ClientCommand::SaveRuntime,
            "rollback" if body.is_empty() => ClientCommand::RollbackRuntime,
            "revert" if body.is_empty() => ClientCommand::RevertRuntime,
            _ => edit(command, body, &snapshot)?,
        };
        let revision = snapshot.revision;
        drop(snapshot);
        self.enqueue(command, revision)
    }

    fn enqueue(&self, command: ClientCommand, revision: u64) -> Result<String, ClientError> {
        validate_command(&command)?;
        let (reply, result) = std::sync::mpsc::sync_channel(1);
        self.submission
            .lock()
            .map_err(|_| ClientError::EngineStopped)?
            .enqueue(&self.sender, Work::Runtime(command, revision, reply))
            .map_err(|_| ClientError::EngineReadiness)?;
        result
            .recv_timeout(Duration::from_secs(45))
            .map_err(|_| ClientError::Timeout)?
    }
}

pub(super) fn status(snapshot: &ClientSnapshot) -> String {
    format!(
        "connection={:?}\ndirty={}\ncan_rollback={}\npending_reconnect={}\nupdate_error={:?}",
        snapshot.connection,
        snapshot.routing.dirty,
        snapshot.routing.can_rollback,
        snapshot.routing.pending_reconnect.is_some(),
        snapshot.routing.update_error
    )
}

fn invalid_request() -> std::io::Error {
    std::io::Error::other(
        "expected runtime status, save, rollback, revert, select UUID, anti-dpi UUID, profile UUID or wireguard UUID",
    )
}

fn request_with_id(cmd: &str, id: &str, input: impl std::io::Read) -> std::io::Result<String> {
    use std::io::Read;
    match cmd {
        "select" if !id.is_empty() => Ok(format!("select {id}")),
        "anti-dpi" | "wireguard" | "profile" => {
            let mut body = String::new();
            input.take(65537).read_to_string(&mut body)?;
            if body.len() > 65536 {
                return Err(invalid_request());
            }
            Ok(format!("{cmd} {id}\n{body}"))
        }
        _ => Err(invalid_request()),
    }
}

fn edit(
    command: &str,
    body: &str,
    snapshot: &ClientSnapshot,
) -> Result<ClientCommand, ClientError> {
    let (kind, id) = command.split_once(' ').ok_or(ClientError::InvalidInput)?;
    if id.is_empty()
        || id.len() > 64
        || body.len() > 65536
        || snapshot.active_profile_uuid.is_none()
    {
        return Err(ClientError::InvalidInput);
    }
    match kind {
        "select" if body.is_empty() => Ok(ClientCommand::SelectProfile {
            profile_uuid: id.into(),
        }),
        "anti-dpi" => edit_anti_dpi(snapshot, id, body),
        "profile" | "wireguard" => edit_profile(snapshot, kind, id, body),
        _ => Err(ClientError::InvalidInput),
    }
}

fn edit_profile(
    snapshot: &ClientSnapshot,
    kind: &str,
    id: &str,
    body: &str,
) -> Result<ClientCommand, ClientError> {
    let allowed = snapshot.active_profile_uuid.as_deref() == Some(id)
        && snapshot.profiles.iter().any(|row| {
            row.profile_uuid == id
                && (kind == "profile" || matches!(row.protocol.as_str(), "WireGuard" | "AmneziaWG"))
                && row.subscription_uuid.is_none()
        });
    if !allowed {
        return Err(ClientError::InvalidInput);
    }
    Ok(ClientCommand::UpdateProfile {
        profile_uuid: id.into(),
        text: Secret::new(body),
        title: None,
    })
}

fn edit_anti_dpi(
    snapshot: &ClientSnapshot,
    id: &str,
    body: &str,
) -> Result<ClientCommand, ClientError> {
    if snapshot.active_profile_uuid != snapshot.selected_profile_uuid {
        return Err(ClientError::InvalidInput);
    }
    let catalog = &snapshot.routing.catalog;
    let mut profile = catalog
        .lookup(id)
        .ok_or(ClientError::RoutingProfileMissing)?
        .input
        .clone();
    profile.anti_dpi = body.trim().into();
    check_effective_change(snapshot, id, &profile)?;
    Ok(ClientCommand::SaveRoutingProfile {
        uuid: Some(id.into()),
        profile,
    })
}

fn check_effective_change(
    snapshot: &ClientSnapshot,
    id: &str,
    profile: &RoutingInput,
) -> Result<(), ClientError> {
    let source = snapshot
        .profiles
        .iter()
        .find(|row| Some(&row.profile_uuid) == snapshot.active_profile_uuid.as_ref())
        .and_then(|row| row.subscription_uuid.as_deref());
    let catalog = &snapshot.routing.catalog;
    let mut candidate = catalog.clone();
    let row = candidate
        .profiles
        .iter_mut()
        .find(|row| row.uuid == id)
        .ok_or(ClientError::RoutingProfileMissing)?;
    row.input = profile.clone();
    if candidate.resolved(source).map(|p| p.input.anti_dpi)
        == catalog.resolved(source).map(|p| p.input.anti_dpi)
    {
        return Err(ClientError::InvalidInput);
    }
    Ok(())
}
