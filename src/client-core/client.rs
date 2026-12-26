//! Nonblocking GUI/headless facade. All I/O and mutable catalog state live on one worker.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use vpn_application::MAX_SUBSCRIPTION_BYTES;
pub use vpn_application::client::ClientServices;
use vpn_application::client::{
    Cancellation, CancellationSignal, ClientApplication, ClientEnginePort, EngineRuntime,
    Subscription, TelemetrySettings, UuidPort,
};
pub use vpn_application::session::*;
use vpn_application::subscription_refresh::AutomaticRefresh;
use vpn_infrastructure::client_engine::{
    APPROVED_ENGINE_SHA256, APPROVED_ENGINE_VERSION, BlazeCoreProcess, TrustedEngineSpec,
};
use vpn_infrastructure::client_http::HttpSubscriptionSource;
use vpn_infrastructure::client_normalize::SubscriptionNormalizer;
use vpn_infrastructure::client_store::{CatalogProtection, SealedCatalogStore};

use crate::telemetry::Telemetry;

type Notifier = Arc<dyn Fn() + Send + Sync>;
const COMMAND_CAPACITY: usize = 32;
const ENGINE_CHECK_INTERVAL: Duration = Duration::from_millis(400);
const EXPIRY_CLOCK_RECHECK: Duration = Duration::from_secs(60);
mod commands;
mod probes;
#[cfg(any(windows, target_os = "linux"))]
mod runtime_control;
mod snapshot;
use probes::ProbeQueue;
#[cfg(any(windows, target_os = "linux"))]
pub use runtime_control::RuntimeControl;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum SubscriptionRefreshMode {
    #[default]
    Manual,
    Automatic,
    Platform,
}

#[derive(Clone)]
pub struct ClientCoreOptions {
    pub data_dir: PathBuf,
    pub engine_path: PathBuf,
    pub local_proxy_port: u16,
    pub expected_engine_sha256: String,
    pub expected_engine_version: String,
    pub subscription_refresh: SubscriptionRefreshMode,
}

impl Default for ClientCoreOptions {
    fn default() -> Self {
        Self {
            data_dir: std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .map(|path| path.join("Blazer"))
                .unwrap_or_default(),
            engine_path: bundled_engine_path(),
            local_proxy_port: 0,
            expected_engine_sha256: option_env!("BLAZER_WINDOWS_CORE_SHA256")
                .unwrap_or(APPROVED_ENGINE_SHA256)
                .to_owned(),
            expected_engine_version: option_env!("BLAZER_WINDOWS_CORE_VERSION")
                .unwrap_or(APPROVED_ENGINE_VERSION)
                .to_owned(),
            subscription_refresh: SubscriptionRefreshMode::Manual,
        }
    }
}

#[derive(Default)]
pub struct ClientServiceOptions {
    pub subscription_refresh: SubscriptionRefreshMode,
    /// The caller's display value. The injected source independently controls HTTP headers.
    pub subscription_hwid: Option<Secret>,
    pub component_versions: ComponentVersions,
}

fn bundled_engine_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|path| path.join("blazecore.exe")))
        .unwrap_or_default()
}

struct Envelope {
    request_id: RequestId,
    work: Work,
}

enum Work {
    Command(ClientCommand),
    #[cfg(any(windows, target_os = "linux"))]
    Runtime(ClientCommand, u64, SyncSender<Result<String, ClientError>>),
    Foreground(bool),
    PeriodicRefresh(Arc<CancellationSignal>),
    Shutdown,
}

struct Submission {
    next_request: u64,
    queued: usize,
    closed: bool,
    scheduled_request: Option<(u64, Arc<CancellationSignal>)>,
}

pub struct RefreshControl {
    sender: SyncSender<Envelope>,
    submission: Arc<Mutex<Submission>>,
    status: Arc<RwLock<RefreshStatus>>,
}

impl RefreshControl {
    pub fn set_foreground(&self, visible: bool) -> Result<(), SubmitError> {
        self.submit(Work::Foreground(visible)).map(|_| ())
    }

    pub fn status(&self) -> RefreshStatus {
        self.status
            .read()
            .map(|status| *status)
            .unwrap_or(RefreshStatus::Failed)
    }

    pub fn periodic(&self) -> Result<PeriodicRefresh, SubmitError> {
        let signal = Arc::new(CancellationSignal::default());
        let id = self.submit(Work::PeriodicRefresh(signal.clone()))?;
        Ok(PeriodicRefresh { id, signal })
    }

    fn submit(&self, work: Work) -> Result<RequestId, SubmitError> {
        self.submission
            .lock()
            .map_err(|_| SubmitError::Stopped)?
            .enqueue(&self.sender, work)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum RefreshStatus {
    #[default]
    Starting,
    Scheduled {
        next_unix: Option<u64>,
        completed: Option<RequestId>,
    },
    Failed,
}

pub struct PeriodicRefresh {
    pub id: RequestId,
    signal: Arc<CancellationSignal>,
}

impl PeriodicRefresh {
    pub fn cancel(&self) {
        self.signal.cancel(self.id.0);
    }
}

pub struct ClientHandle {
    sender: SyncSender<Envelope>,
    snapshot: Arc<RwLock<ClientSnapshot>>,
    notifier: Arc<Mutex<Option<Notifier>>>,
    cancellation: Arc<CancellationSignal>,
    submission: Arc<Mutex<Submission>>,
    refresh_status: Arc<RwLock<RefreshStatus>>,
    done: Mutex<Receiver<Result<(), ClientError>>>,
    worker: Option<JoinHandle<()>>,
    shutdown_requested: bool,
    shutdown_result: Option<Result<(), ClientError>>,
}

impl ClientHandle {
    pub fn spawn(options: ClientCoreOptions) -> Result<Self, ClientError> {
        if options.data_dir.as_os_str().is_empty() {
            return Err(ClientError::InvalidInput);
        }
        let component_versions = ComponentVersions {
            expected_blazecore: (!options.expected_engine_version.is_empty())
                .then(|| options.expected_engine_version.clone()),
        };
        Self::spawn_worker(
            options.subscription_refresh,
            component_versions,
            move || process_services(&options),
        )
    }

    pub fn spawn_with_platform(
        data_dir: PathBuf,
        protection: Box<dyn CatalogProtection>,
        engine: Box<dyn ClientEnginePort>,
        subscription_refresh: SubscriptionRefreshMode,
    ) -> Result<Self, ClientError> {
        if !data_dir.is_absolute() {
            return Err(ClientError::InvalidInput);
        }
        Self::spawn_worker(
            subscription_refresh,
            ComponentVersions::default(),
            move || {
                let store = SealedCatalogStore::with_protection(data_dir, protection)?;
                Ok(default_services(store, engine))
            },
        )
    }

    pub fn spawn_with_services(
        services: ClientServices,
        options: ClientServiceOptions,
    ) -> Result<Self, ClientError> {
        let ClientServiceOptions {
            subscription_refresh,
            subscription_hwid,
            component_versions,
        } = options;
        Self::spawn_worker(subscription_refresh, component_versions, move || {
            Ok(WorkerServices {
                services,
                subscription_hwid,
            })
        })
    }

    fn spawn_worker(
        subscription_refresh: SubscriptionRefreshMode,
        component_versions: ComponentVersions,
        services: impl FnOnce() -> Result<WorkerServices, ClientError> + Send + 'static,
    ) -> Result<Self, ClientError> {
        // Commands share a FIFO, with one additional slot reserved for Disconnect.
        let (sender, receiver) = mpsc::sync_channel(COMMAND_CAPACITY + 1);
        let (done_sender, done) = mpsc::sync_channel(1);
        let shared = WorkerContext::new(component_versions);
        let context = shared.clone();
        let worker = std::thread::Builder::new()
            .name("blazer-backend".to_owned())
            .spawn(move || {
                let result = run_worker(services, receiver, context, subscription_refresh);
                let _ = done_sender.send(result);
            })
            .map_err(|_| ClientError::StorageUnavailable)?;
        Ok(Self::from_worker(sender, shared, done, worker))
    }

    fn from_worker(
        sender: SyncSender<Envelope>,
        shared: WorkerContext,
        done: Receiver<Result<(), ClientError>>,
        worker: JoinHandle<()>,
    ) -> Self {
        Self {
            sender,
            snapshot: shared.snapshot,
            notifier: shared.notifier,
            cancellation: shared.cancellation,
            submission: shared.submission,
            refresh_status: shared.refresh_status,
            done: Mutex::new(done),
            worker: Some(worker),
            shutdown_requested: false,
            shutdown_result: None,
        }
    }

    pub fn set_notifier(&self, notifier: Notifier) {
        if let Ok(mut target) = self.notifier.lock() {
            *target = Some(notifier);
        }
    }

    pub fn snapshot(&self) -> ClientSnapshot {
        self.snapshot
            .read()
            .map(|value| value.clone())
            .unwrap_or_else(|_| ClientSnapshot {
                busy: false,
                last_error: Some(ClientError::EngineStopped),
                ..ClientSnapshot::default()
            })
    }

    pub fn send(&self, command: ClientCommand) -> Result<RequestId, SubmitError> {
        validate_command(&command).map_err(SubmitError::Rejected)?;
        let mut submission = self.submission.lock().map_err(|_| SubmitError::Stopped)?;
        let disconnect = matches!(command, ClientCommand::Disconnect);
        let request_id = submission.enqueue(&self.sender, Work::Command(command))?;
        if disconnect {
            self.cancellation.cancel(request_id.0);
        }
        submission.interrupt_scheduled();
        Ok(request_id)
    }

    pub fn refresh_control(&self) -> RefreshControl {
        RefreshControl {
            sender: self.sender.clone(),
            submission: self.submission.clone(),
            status: self.refresh_status.clone(),
        }
    }

    pub fn shutdown(&mut self) -> Result<(), ClientError> {
        if let Some(result) = self.shutdown_result {
            return result;
        }
        self.request_shutdown()?;
        let completion = self
            .done
            .lock()
            .map_err(|_| ClientError::ShutdownTimeout)?
            .recv_timeout(Duration::from_secs(12));
        let result = match completion {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => return Err(ClientError::ShutdownTimeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(ClientError::EngineStopped),
        };
        self.join_worker(result)
    }

    fn request_shutdown(&mut self) -> Result<(), ClientError> {
        if !self.shutdown_requested {
            let mut submission = self
                .submission
                .lock()
                .map_err(|_| ClientError::EngineStopped)?;
            self.shutdown_requested = true;
            submission.closed = true;
            self.cancellation.cancel(u64::MAX);
            submission.interrupt_scheduled();
            let _ = self.sender.try_send(Envelope {
                request_id: RequestId(u64::MAX),
                work: Work::Shutdown,
            });
        }
        Ok(())
    }

    fn join_worker(&mut self, result: Result<(), ClientError>) -> Result<(), ClientError> {
        let result = match self.worker.take().map(JoinHandle::join) {
            Some(Err(_)) => Err(ClientError::EngineStopped),
            _ => result,
        };
        self.shutdown_result = Some(result);
        result
    }
}

impl Drop for ClientHandle {
    fn drop(&mut self) {
        if !self.shutdown_requested {
            let _ = self.shutdown();
        }
    }
}

mod validation;
use validation::*;
#[derive(Clone)]
struct WorkerContext {
    snapshot: Arc<RwLock<ClientSnapshot>>,
    notifier: Arc<Mutex<Option<Notifier>>>,
    cancellation: Arc<CancellationSignal>,
    submission: Arc<Mutex<Submission>>,
    refresh_status: Arc<RwLock<RefreshStatus>>,
}

mod context;
mod services;
use services::*;
mod worker;
use worker::*;
struct WorkerState {
    last_anti_dpi_check: Option<Instant>,
    anti_dpi_failures: u64,
    probes: ProbeQueue,
    connection: ConnectionStatus,
    local_proxy: Option<String>,
    cleanup_required: bool,
    telemetry: Telemetry,
    subscription_hwid: Option<Secret>,
    subscription_errors: HashMap<String, ClientError>,
    next_expiry_notice_unix: Option<u64>,
}

impl WorkerState {
    fn new(telemetry_settings: &TelemetrySettings, subscription_hwid: Option<Secret>) -> Self {
        Self {
            last_anti_dpi_check: None,
            anti_dpi_failures: 0,
            probes: ProbeQueue::default(),
            connection: ConnectionStatus::Disconnected,
            local_proxy: None,
            cleanup_required: false,
            telemetry: Telemetry::new(telemetry_settings),
            subscription_hwid,
            subscription_errors: HashMap::new(),
            next_expiry_notice_unix: None,
        }
    }

    fn record(&mut self, kind: ClientEventKind) {
        self.telemetry.record(kind);
    }
}

mod execution;
use execution::*;
impl ClientSession for ClientHandle {
    fn snapshot(&self) -> ClientSnapshot {
        ClientHandle::snapshot(self)
    }

    fn send(&self, command: ClientCommand) -> Result<RequestId, SubmitError> {
        ClientHandle::send(self, command)
    }

    fn shutdown(&mut self) -> Result<(), ClientError> {
        ClientHandle::shutdown(self)
    }
}

// Receiver timeouts are monotonic. Recheck a pending wall-clock deadline even
// when an idle client has no commands, probes, refreshes or active engine.
fn expiry_deadline_wait(deadline_unix: Option<u64>, now: Option<Duration>) -> Option<Duration> {
    let deadline = Duration::from_secs(deadline_unix?);
    Some(now.map_or(EXPIRY_CLOCK_RECHECK, |now| {
        deadline.saturating_sub(now).min(EXPIRY_CLOCK_RECHECK)
    }))
}

#[cfg(test)]
mod tests;
