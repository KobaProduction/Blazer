//! Bounded desktop IPC commands share the same queue and catalog owner as the GUI.
use super::*;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_INPUT_BYTES: usize = 65536;
const MAX_IDENTIFIER_BYTES: usize = 64;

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
        use std::io::Read;
        let invalid = || {
            std::io::Error::other(
                "expected runtime status, save, rollback, revert, select UUID, anti-dpi UUID, profile UUID or wireguard UUID",
            )
        };
        let args = args
            .map(|s| s.into_string().map_err(|_| invalid()))
            .collect::<std::io::Result<Vec<_>>>()?;
        match args.as_slice() {
            [cmd] if matches!(cmd.as_str(), "status" | "save" | "rollback" | "revert") => {
                Ok(cmd.clone())
            }
            [cmd, id] if cmd == "select" && valid_identifier(id) => Ok(format!("select {id}")),
            [cmd, id]
                if matches!(cmd.as_str(), "anti-dpi" | "wireguard" | "profile")
                    && valid_identifier(id) =>
            {
                let mut body = String::new();
                input
                    .take((MAX_INPUT_BYTES + 1) as u64)
                    .read_to_string(&mut body)?;
                if body.len() > MAX_INPUT_BYTES {
                    return Err(invalid());
                }
                Ok(format!("{cmd} {id}\n{body}"))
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
        validate_command(&command)?;
        let (reply, result) = std::sync::mpsc::sync_channel(1);
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let work = Work::Runtime {
            command,
            revision,
            deadline,
            reply,
        };
        self.submission
            .lock()
            .map_err(|_| ClientError::EngineStopped)?
            .enqueue(&self.sender, work)
            .map_err(|_| ClientError::EngineReadiness)?;
        result
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| ClientError::Timeout)?
    }
}

fn valid_identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_IDENTIFIER_BYTES
        && !id.contains(|ch: char| ch.is_whitespace() || ch.is_control())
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

fn edit(
    command: &str,
    body: &str,
    snapshot: &ClientSnapshot,
) -> Result<ClientCommand, ClientError> {
    let (kind, id) = command.split_once(' ').ok_or(ClientError::InvalidInput)?;
    if !valid_identifier(id)
        || body.len() > MAX_INPUT_BYTES
        || snapshot.active_profile_uuid.is_none()
    {
        return Err(ClientError::InvalidInput);
    }
    match kind {
        "select" if body.is_empty() => Ok(ClientCommand::SelectProfile {
            profile_uuid: id.into(),
        }),
        "anti-dpi" => {
            if snapshot.active_profile_uuid != snapshot.selected_profile_uuid {
                return Err(ClientError::InvalidInput);
            }
            let source = snapshot
                .profiles
                .iter()
                .find(|row| Some(&row.profile_uuid) == snapshot.active_profile_uuid.as_ref())
                .and_then(|row| row.subscription_uuid.as_deref());
            let catalog = &snapshot.routing.catalog;
            let mut profile = catalog
                .lookup(id)
                .ok_or(ClientError::RoutingProfileMissing)?
                .input
                .clone();
            profile.anti_dpi = body.trim().into();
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
            Ok(ClientCommand::SaveRoutingProfile {
                uuid: Some(id.into()),
                profile,
            })
        }
        "profile" | "wireguard"
            if snapshot.active_profile_uuid.as_deref() == Some(id)
                && snapshot.profiles.iter().any(|row| {
                    row.profile_uuid == id
                        && (kind == "profile"
                            || matches!(row.protocol.as_str(), "WireGuard" | "AmneziaWG"))
                        && row.subscription_uuid.is_none()
                }) =>
        {
            Ok(ClientCommand::UpdateProfile {
                profile_uuid: id.into(),
                text: Secret::new(body),
                title: None,
            })
        }
        _ => Err(ClientError::InvalidInput),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn request(args: &[&str], body: &[u8]) -> std::io::Result<String> {
        RuntimeControl::request(args.iter().copied().map(OsString::from), body)
    }

    #[test]
    fn cli_keeps_command_identifiers_unambiguous() {
        assert_eq!(
            request(&["select", "profile-1"], b"").unwrap(),
            "select profile-1"
        );
        assert_eq!(request(&["status"], b"not read").unwrap(), "status");
        for bad in ["", "two words", "a\u{7f}b", "a\nb"] {
            assert!(request(&["select", bad], b"").is_err());
            assert!(request(&["profile", bad], b"").is_err());
        }
    }

    #[test]
    fn cli_accepts_at_most_the_declared_input_limit() {
        let input = vec![b'x'; MAX_INPUT_BYTES + 1];
        let accepted = request(&["wireguard", "fixture"], &input[..MAX_INPUT_BYTES]).unwrap();
        assert_eq!(
            accepted.len(),
            "wireguard fixture\n".len() + MAX_INPUT_BYTES
        );
        assert!(request(&["wireguard", "fixture"], &input).is_err());
    }
}
