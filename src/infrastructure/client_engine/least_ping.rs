//! Xray observatory over named exits in the live core or authenticated embedded listeners.

use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vpn_application::client::{Cancellation, CancellationSignal};
use vpn_domain::client::{
    ClientError, GraphOutboundKind, ProxyGraph, ProxyProfile, ProxyProtocol, Secret,
};

use super::graph;

mod control;
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
mod runtime;
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
pub(crate) use runtime::RuntimeControl;
mod worker;
pub use control::{SelectorControl, SelectorControlFuture};

struct Endpoint {
    tag: String,
    address: Option<SocketAddr>,
    member: Option<String>,
}

pub struct Prepared {
    graph: Arc<ProxyGraph>,
    #[cfg(not(target_os = "android"))]
    controller: Option<SocketAddr>,
    secret: Secret,
    endpoints: Vec<Endpoint>,
    reservations: Vec<TcpListener>,
    activation: Option<tokio::sync::oneshot::Receiver<()>>,
}

#[derive(Clone, Copy)]
enum ObserverMode {
    #[cfg(not(target_os = "android"))]
    Process,
    Embedded,
    #[cfg(any(windows, target_os = "linux", target_os = "android"))]
    Named,
}

impl ObserverMode {
    fn named(self) -> bool {
        #[cfg(any(windows, target_os = "linux", target_os = "android"))]
        {
            matches!(self, Self::Named)
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
        {
            false
        }
    }

    #[cfg(not(target_os = "android"))]
    fn controller(
        self,
        reservations: &mut Vec<TcpListener>,
    ) -> Result<Option<SocketAddr>, ClientError> {
        matches!(self, Self::Process)
            .then(|| reserve(reservations))
            .transpose()
    }
}

impl Prepared {
    fn spawn(
        self,
        control: Arc<dyn SelectorControl>,
        ready: mpsc::SyncSender<Result<(), ClientError>>,
    ) -> Result<Monitor, ClientError> {
        let signal = Arc::new(CancellationSignal::default());
        let stopped = Cancellation::new(Arc::clone(&signal), 1);
        let status = Arc::new(Mutex::new(None));
        let finished_status = Arc::clone(&status);
        let (done, completion) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("blazer-observatory".into())
            .spawn(move || {
                let result = worker::execute(self, control, stopped, ready);
                if let Ok(mut status) = finished_status.lock() {
                    *status = Some(result);
                }
                let _ = done.send(());
            })
            .map_err(|_| ClientError::EngineStart)?;
        Ok(Monitor::new(signal, thread, completion, status))
    }

    #[cfg(not(target_os = "android"))]
    pub(super) fn for_profile(profile: &ProxyProfile) -> Result<Option<Self>, ClientError> {
        Self::prepare(profile, ObserverMode::Process)
    }

    pub fn for_embedded_profile(profile: &ProxyProfile) -> Result<Option<Self>, ClientError> {
        Self::prepare(profile, ObserverMode::Embedded)
    }

    fn prepare(profile: &ProxyProfile, mode: ObserverMode) -> Result<Option<Self>, ClientError> {
        if !graph::needs_observer(profile) {
            return Ok(None);
        }
        let ProxyProtocol::Graph(provider) = &profile.protocol else {
            return Err(ClientError::InvalidInput);
        };
        graph::validate(provider)?;
        let mut reservations = Vec::new();
        #[cfg(not(target_os = "android"))]
        let controller = mode.controller(&mut reservations)?;
        let endpoints = Self::endpoints(provider, mode, &mut reservations)?;
        let prepared = Self::new(provider, endpoints, reservations);
        #[cfg(not(target_os = "android"))]
        let prepared = Self {
            controller,
            ..prepared
        };
        Ok(Some(prepared))
    }

    fn new(
        provider: &ProxyGraph,
        endpoints: Vec<Endpoint>,
        reservations: Vec<TcpListener>,
    ) -> Self {
        Self {
            graph: Arc::new(provider.clone()),
            #[cfg(not(target_os = "android"))]
            controller: None,
            secret: Secret::new(format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            )),
            endpoints,
            reservations,
            activation: None,
        }
    }

    fn endpoints(
        provider: &ProxyGraph,
        mode: ObserverMode,
        reservations: &mut Vec<TcpListener>,
    ) -> Result<Vec<Endpoint>, ClientError> {
        let observatory = provider
            .observatory
            .as_ref()
            .ok_or(ClientError::UnsupportedFeature)?;
        let mut members = observatory.members.clone();
        members.sort();
        members
            .into_iter()
            .map(|tag| Self::endpoint(provider, tag, mode.named(), reservations))
            .collect()
    }

    fn endpoint(
        provider: &ProxyGraph,
        tag: String,
        named: bool,
        reservations: &mut Vec<TcpListener>,
    ) -> Result<Endpoint, ClientError> {
        let outbound = provider
            .outbounds
            .iter()
            .find(|outbound| outbound.tag == tag)
            .ok_or(ClientError::InvalidInput)?;
        let proxy = matches!(outbound.kind, GraphOutboundKind::Proxy(_));
        let address = (proxy && !named)
            .then(|| reserve(reservations))
            .transpose()?;
        let member = (proxy && named)
            .then(|| graph::member_name(provider, &tag))
            .transpose()?;
        Ok(Endpoint {
            tag,
            address,
            member,
        })
    }

    #[cfg(not(target_os = "android"))]
    pub(super) fn decorate(&self, document: &mut Value) -> Result<(), ClientError> {
        let address = self.controller.ok_or(ClientError::UnsupportedFeature)?;
        document["management"]["listeners"]["blazer-observer"] =
            json!({"listen": address.to_string(), "secret": self.secret.expose()});
        self.decorate_embedded(document)
    }

    pub fn decorate_embedded(&self, document: &mut Value) -> Result<(), ClientError> {
        for (index, endpoint) in self.endpoints.iter().enumerate() {
            let Some(address) = endpoint.address else {
                continue;
            };
            let target = graph::member_name(&self.graph, &endpoint.tag)?;
            let listener = json!({
                "listen": address.to_string(),
                "protocol": {"type": "socks", "username": "observer", "password": self.secret.expose()}
            });
            super::config::add_ingress(
                document,
                &format!("blazer-observer-{index}"),
                listener,
                Vec::new(),
                super::routing::route(&target),
            );
        }
        Ok(())
    }

    pub fn release_ports(&mut self) {
        self.reservations.clear();
    }

    #[cfg(not(target_os = "android"))]
    pub(super) fn start(self, cancel: &Cancellation) -> Result<Monitor, ClientError> {
        let address = self.controller.ok_or(ClientError::UnsupportedFeature)?;
        let control = Arc::new(control::HttpSelectorControl::new(
            address,
            self.secret.clone(),
        )?);
        self.start_with_control(cancel, control)
    }

    pub fn start_with_control(
        self,
        cancel: &Cancellation,
        control: Arc<dyn SelectorControl>,
    ) -> Result<Monitor, ClientError> {
        let (ready, readiness) = mpsc::sync_channel(1);
        let mut monitor = self.spawn(control, ready)?;
        if let Err(error) = await_ready(readiness, cancel) {
            monitor.stop()?;
            return Err(error);
        }
        Ok(monitor)
    }
}

type MonitorStatus = Arc<Mutex<Option<Result<(), ClientError>>>>;

pub struct Monitor {
    active: Option<Arc<Mutex<bool>>>,
    signal: Arc<CancellationSignal>,
    thread: Option<JoinHandle<()>>,
    completion: mpsc::Receiver<()>,
    status: MonitorStatus,
}

impl Monitor {
    fn cancel(&mut self) {
        self.signal.cancel(1);
        if let Some(active) = self.active.take()
            && let Ok(mut enabled) = active.lock()
        {
            *enabled = false;
        }
    }

    fn new(
        signal: Arc<CancellationSignal>,
        thread: JoinHandle<()>,
        completion: mpsc::Receiver<()>,
        status: MonitorStatus,
    ) -> Self {
        Self {
            signal,
            thread: Some(thread),
            completion,
            active: None,
            status,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn failure(&self) -> ClientError {
        self.status
            .lock()
            .ok()
            .and_then(|status| {
                status
                    .as_ref()
                    .and_then(|result| result.as_ref().err())
                    .copied()
            })
            .unwrap_or(ClientError::EngineStopped)
    }

    pub fn stop(&mut self) -> Result<(), ClientError> {
        self.cancel();
        if self.thread.is_none() {
            return Ok(());
        }
        if !self.is_finished()
            && self
                .completion
                .recv_timeout(Duration::from_secs(2))
                .is_err()
            && !self.is_finished()
        {
            return Err(ClientError::EngineStopped);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        Ok(())
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn reserve(reservations: &mut Vec<TcpListener>) -> Result<SocketAddr, ClientError> {
    let listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| ClientError::EngineStart)?;
    let address = listener
        .local_addr()
        .map_err(|_| ClientError::EngineStart)?;
    reservations.push(listener);
    Ok(address)
}

fn await_ready(
    receiver: mpsc::Receiver<Result<(), ClientError>>,
    cancel: &Cancellation,
) -> Result<(), ClientError> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        cancel.check()?;
        match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
            _ => return Err(ClientError::EngineReadiness),
        }
    }
}
