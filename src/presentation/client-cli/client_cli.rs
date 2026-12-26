mod command;
mod render;

use std::ffi::OsString;
use std::io::{self, BufRead};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use client_core::{
    ClientCommand, ClientError, ClientSession, ClientSnapshot, ConnectionMode, ConnectionStatus,
    SubmitError,
};

use command::Action;

type SessionNotifier = Arc<dyn Fn() + Send + Sync>;

pub fn launch<S: ClientSession>(
    arguments: impl Iterator<Item = OsString>,
    open_session: impl FnOnce(SessionNotifier) -> Result<(S, bool), ClientError>,
) -> ExitCode {
    let action = match parse_arguments(arguments) {
        Ok(action) => action,
        Err(exit) => return exit,
    };
    match run(action, open_session) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", render::error_message(error));
            ExitCode::FAILURE
        }
    }
}

fn parse_arguments(arguments: impl Iterator<Item = OsString>) -> Result<Action, ExitCode> {
    let Ok(arguments) = arguments
        .map(OsString::into_string)
        .collect::<Result<Vec<_>, _>>()
    else {
        eprintln!("Command arguments must be valid Unicode.");
        return Err(ExitCode::from(2));
    };
    let words: Vec<_> = arguments.iter().map(String::as_str).collect();
    match Action::parse(&words) {
        Ok(Some(action)) => Ok(action),
        Ok(None) => {
            render::help();
            Err(ExitCode::SUCCESS)
        }
        Err(()) => {
            eprintln!("Unsupported command. Use blazer --cli --help");
            Err(ExitCode::from(2))
        }
    }
}

fn run<S: ClientSession>(
    action: Action,
    open_session: impl FnOnce(SessionNotifier) -> Result<(S, bool), ClientError>,
) -> Result<(), ClientError> {
    let (wakeup, updates) = mpsc::sync_channel(1);
    let client_wakeup = wakeup.clone();
    let (mut client, engine_present) = open_session(Arc::new(move || {
        let _ = client_wakeup.try_send(());
    }))?;

    let result = run_action(action, &client, &updates, wakeup, engine_present);
    let shutdown = client.shutdown();
    result.and(shutdown)
}

fn run_action(
    action: Action,
    client: &impl ClientSession,
    updates: &Receiver<()>,
    wakeup: SyncSender<()>,
    engine_present: bool,
) -> Result<(), ClientError> {
    let initial = wait_for(client, updates, |snapshot| !snapshot.busy)?;
    match action {
        Action::Serve(mode) => serve_connection(client, updates, wakeup, mode),
        Action::Execute(operation) => execute_operation(client, updates, &initial, operation),
        other => display(other, &initial, engine_present),
    }
}

fn display(
    action: Action,
    initial: &ClientSnapshot,
    engine_present: bool,
) -> Result<(), ClientError> {
    match action {
        Action::Status => render::status(initial, engine_present),
        Action::Profiles => render::profiles(initial),
        Action::Subscriptions => render::subscriptions(initial),
        Action::Settings => render::settings(initial),
        Action::PingSettings => render::ping_settings(initial),
        Action::Diagnostics => render::diagnostics(initial),
        Action::ExportWireGuard(uuid) => export_wireguard(initial, &uuid)?,
        Action::ExportAntiDpi(uuid) => export_anti_dpi(initial, &uuid)?,
        Action::Routing(uuid) => render::routing(initial, uuid.as_deref())?,
        Action::Serve(_) | Action::Execute(_) => unreachable!("actions handled by run_action"),
    }
    Ok(())
}

fn wireguard<'a>(
    initial: &'a ClientSnapshot,
    uuid: &str,
) -> Result<&'a client_core::ProfileSummary, ClientError> {
    let item = initial
        .profiles
        .iter()
        .find(|p| p.profile_uuid == uuid)
        .ok_or(ClientError::ProfileNotFound)?;
    if !matches!(item.protocol.as_str(), "AmneziaWG" | "WireGuard") {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(item)
}

fn export_wireguard(initial: &ClientSnapshot, uuid: &str) -> Result<(), ClientError> {
    let item = wireguard(initial, uuid)?;
    println!(
        "{}",
        item.source
            .as_ref()
            .ok_or(ClientError::UnsupportedFeature)?
            .expose()
    );
    Ok(())
}

fn export_anti_dpi(initial: &ClientSnapshot, uuid: &str) -> Result<(), ClientError> {
    let item = initial
        .routing
        .catalog
        .lookup(uuid)
        .ok_or(ClientError::RoutingProfileMissing)?;
    println!("{}", item.input.anti_dpi);
    Ok(())
}

fn execute_operation(
    client: &impl ClientSession,
    updates: &Receiver<()>,
    initial: &ClientSnapshot,
    operation: command::Operation,
) -> Result<(), ClientError> {
    if let command::Operation::WireGuardEdit(uuid) = &operation {
        wireguard(initial, uuid)?;
    }
    let (command, completion) = operation.request(
        io::stdin().lock(),
        &initial.routing.catalog,
        &initial.probe_settings,
    )?;
    let result = complete(client, updates, command)?;
    render::completion(completion, &result)?;

    Ok(())
}

fn complete(
    client: &impl ClientSession,
    updates: &Receiver<()>,
    command: ClientCommand,
) -> Result<ClientSnapshot, ClientError> {
    let probe = matches!(
        &command,
        ClientCommand::ProbeProfile { .. } | ClientCommand::ProbeProfiles { .. }
    );
    let bulk = matches!(&command, ClientCommand::ProbeProfiles { .. });
    let request = client.send(command).map_err(|error| match error {
        SubmitError::Rejected(error) => error,
        SubmitError::Busy => ClientError::Timeout,
        SubmitError::Stopped => ClientError::EngineStopped,
    })?;
    if probe {
        return wait_for_probe(client, updates, request, bulk);
    }
    wait_for(client, updates, |snapshot| {
        snapshot.completed_request == Some(request)
    })
}

fn wait_for_probe(
    client: &impl ClientSession,
    updates: &Receiver<()>,
    request: client_core::RequestId,
    bulk: bool,
) -> Result<ClientSnapshot, ClientError> {
    let initial = client.snapshot();
    let count = if bulk { initial.profiles.len() } else { 1 }.max(1);
    // Include warm-up, bounded cold-connection retries and process readiness.
    // WireGuard profiles can intentionally be serialized, so do not divide this
    // upper bound by the worker count.
    let per_profile = u64::from(initial.probe_settings.timeout_ms)
        * (3 * u64::from(initial.probe_settings.attempts) + 3)
        + 20_000;
    let deadline = Instant::now() + Duration::from_millis(per_profile.saturating_mul(count as u64));
    loop {
        let snapshot = client.snapshot();
        if let Some(completion) = snapshot
            .probe_completions
            .iter()
            .find(|item| item.request_id == request)
        {
            return completion.error.map_or(Ok(snapshot), Err);
        }
        updates
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| ClientError::Timeout)?;
    }
}

fn wait_for(
    client: &impl ClientSession,
    updates: &Receiver<()>,
    ready: impl Fn(&ClientSnapshot) -> bool,
) -> Result<ClientSnapshot, ClientError> {
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        let snapshot = client.snapshot();
        if ready(&snapshot) {
            return snapshot.last_error.map_or(Ok(snapshot), Err);
        }
        updates
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| ClientError::Timeout)?;
    }
}

fn serve_connection(
    client: &impl ClientSession,
    updates: &Receiver<()>,
    wakeup: SyncSender<()>,
    mode: ConnectionMode,
) -> Result<(), ClientError> {
    let connected = complete(client, updates, ClientCommand::Connect { mode })?;
    render::connection(&connected, mode)?;
    let stop = watch_stdin(wakeup)?;

    loop {
        let snapshot = client.snapshot();
        if snapshot.connection != ConnectionStatus::Connected {
            return Err(snapshot.last_error.unwrap_or(ClientError::EngineStopped));
        }
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        updates.recv().map_err(|_| ClientError::EngineStopped)?;
    }
}

fn watch_stdin(wakeup: SyncSender<()>) -> Result<Arc<AtomicBool>, ClientError> {
    let stop = Arc::new(AtomicBool::new(false));
    let stdin_stop = stop.clone();
    std::thread::Builder::new()
        .name("blazer-headless-stdin".to_owned())
        .spawn(move || {
            let _ = io::stdin().lock().skip_until(b'\n');
            stdin_stop.store(true, Ordering::Release);
            let _ = wakeup.try_send(());
        })
        .map_err(|_| ClientError::EngineStart)?;
    Ok(stop)
}
