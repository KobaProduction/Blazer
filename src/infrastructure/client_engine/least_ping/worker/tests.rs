use super::*;
use crate::client_engine::least_ping::{Monitor, SelectorControlFuture};
use std::sync::{Arc, Mutex};
use vpn_domain::client::{
    GraphGroup, GraphObservatory, GraphOutbound, GraphOutboundKind, GraphStrategy, GraphTarget,
    ProxyGraph, ProxyProfile, ProxyProtocol, ProxySecurity, ProxyTransport, Secret,
};

#[derive(Default)]
struct EmbeddedControl {
    calls: Mutex<Vec<(String, String)>>,
    fail: bool,
}

impl SelectorControl for EmbeddedControl {
    fn ready(&self) -> SelectorControlFuture<'_> {
        Box::pin(async move {
            if self.fail {
                Err(ClientError::UnsupportedFeature)
            } else {
                Ok(())
            }
        })
    }
    fn select<'a>(&'a self, group: &'a str, member: &'a str) -> SelectorControlFuture<'a> {
        Box::pin(async move {
            self.calls
                .lock()
                .unwrap()
                .push((group.into(), member.into()));
            Ok(())
        })
    }
}

fn profile() -> ProxyProfile {
    let provider = provider_graph();
    ProxyProfile {
        profile_uuid: "embedded".into(),
        name: "Embedded".into(),
        source: None,
        host: "placeholder.invalid".into(),
        port: 443,
        protocol: ProxyProtocol::Graph(Box::new(provider)),
        transport: ProxyTransport::Tcp,
        security: ProxySecurity::None,
    }
}

#[test]
fn embedded_document_needs_no_http_controller_and_keeps_probes_authenticated() {
    let prepared = Prepared::for_embedded_profile(&profile()).unwrap().unwrap();
    let mut document = serde_json::json!({"version": 1});
    prepared.decorate_embedded(&mut document).unwrap();
    assert!(document.get("management").is_none());
    let inbounds = document["inbounds"].as_object().unwrap();
    assert_eq!(inbounds.len(), 2);
    for inbound in inbounds.values() {
        assert_eq!(inbound["protocol"]["type"], "socks");
        assert_eq!(inbound["protocol"]["username"], "observer");
        assert!(inbound["protocol"]["password"].as_str().unwrap().len() >= 32);
        assert!(
            inbound["listen"]
                .as_str()
                .unwrap()
                .starts_with("127.0.0.1:")
        );
    }
}

#[test]
fn embedded_selector_port_receives_shared_health_selection_failure_and_recovery() {
    let prepared = Prepared::for_embedded_profile(&profile()).unwrap().unwrap();
    let control = Arc::new(EmbeddedControl::default());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(record_samples(prepared, control.clone()));
    let expected = [0, 1, 2, 0].map(|index| {
        (
            "blazer-graph-group-0".to_owned(),
            format!("blazer-graph-outbound-{index}"),
        )
    });
    assert_eq!(*control.calls.lock().unwrap(), expected);
}

#[test]
fn a_missing_embedded_selector_capability_fails_before_observations_start() {
    let prepared = Prepared::for_embedded_profile(&profile()).unwrap().unwrap();
    let cancel = Cancellation::new(Arc::default(), 1);
    let control = Arc::new(EmbeddedControl {
        fail: true,
        ..Default::default()
    });
    let result: Result<Monitor, ClientError> =
        prepared.start_with_control(&cancel, control.clone());
    assert!(matches!(result, Err(ClientError::UnsupportedFeature)));
    assert!(control.calls.lock().unwrap().is_empty());
}

struct PendingControl;

impl SelectorControl for PendingControl {
    fn ready(&self) -> SelectorControlFuture<'_> {
        Box::pin(std::future::pending())
    }

    fn select<'a>(&'a self, _: &'a str, _: &'a str) -> SelectorControlFuture<'a> {
        Box::pin(std::future::pending())
    }
}

#[test]
fn embedded_control_readiness_cancellation_does_not_wait_for_the_callback_timeout() {
    let prepared = Prepared::for_embedded_profile(&profile()).unwrap().unwrap();
    let signal = Arc::new(vpn_application::client::CancellationSignal::default());
    let cancel = Cancellation::new(Arc::clone(&signal), 1);
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        signal.cancel(1);
    });
    let started = Instant::now();
    let result = prepared.start_with_control(&cancel, Arc::new(PendingControl));
    canceller.join().unwrap();
    assert!(matches!(result, Err(ClientError::Cancelled)));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn embedded_monitor_stops_without_waiting_for_the_next_observation_interval() {
    let mut profile = profile();
    let ProxyProtocol::Graph(graph) = &mut profile.protocol else {
        unreachable!()
    };
    graph.observatory.as_mut().unwrap().members.clear();
    let prepared = Prepared::for_embedded_profile(&profile).unwrap().unwrap();
    let cancel = Cancellation::new(Arc::default(), 1);
    let mut monitor = prepared
        .start_with_control(&cancel, Arc::new(EmbeddedControl::default()))
        .unwrap();
    let started = Instant::now();
    monitor.stop().unwrap();
    assert!(monitor.is_finished());
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[cfg(any(windows, target_os = "linux", target_os = "android"))]
#[test]
fn least_ping_rejected_update_never_activates_staged_observer() {
    let old = profile();
    let new = changed_profile();
    let (send, receive) = std::sync::mpsc::channel();
    let runtime = Arc::new(Control(send));
    let mut monitor = Some(initial_monitor(&old, runtime.clone(), &receive));
    check_rejected(&mut monitor, &old, &new, runtime.clone(), &receive);
    Monitor::update(&mut monitor, &old, &new, || Ok(runtime.clone()), || Ok(())).unwrap();
    assert_eq!(
        receive.recv_timeout(Duration::from_secs(2)).unwrap(),
        "https://other.invalid/"
    );
    monitor.unwrap().stop().unwrap();
}

fn provider_graph() -> ProxyGraph {
    ProxyGraph {
        outbounds: fixture_outbounds(),
        groups: vec![GraphGroup {
            tag: "least".into(),
            members: vec!["a".into(), "b".into()],
            strategy: GraphStrategy::LeastPing {
                fallback: Some("fallback".into()),
            },
        }],
        rules: Vec::new(),
        default_target: GraphTarget::Outbound("fallback".into()),
        dns: vpn_domain::routing::DnsPolicy::Automatic,
        observatory: Some(fixture_observer()),
    }
}
fn fixture_observer() -> GraphObservatory {
    GraphObservatory {
        members: vec!["a".into(), "b".into()],
        probe_url: Secret::new("http://probe.invalid/"),
        interval: Duration::from_secs(60),
        enable_concurrency: false,
    }
}
fn fixture_outbounds() -> Vec<GraphOutbound> {
    ["a", "b", "fallback"]
        .map(|tag| GraphOutbound {
            tag: tag.into(),
            kind: if tag == "fallback" {
                GraphOutboundKind::Direct
            } else {
                use vpn_application::client::ClientNormalizerPort;
                let proxy = crate::client_normalize::SubscriptionNormalizer
                    .normalize(b"socks5://127.0.0.1:1080#Observer")
                    .unwrap()
                    .remove(0);
                GraphOutboundKind::Proxy(Box::new(proxy))
            },
        })
        .into()
}
async fn record_samples(prepared: Prepared, control: Arc<EmbeddedControl>) {
    let mut observer = Observer::new(prepared, control).unwrap();
    observer
        .record("a", Some(Duration::from_millis(5)))
        .await
        .unwrap();
    observer
        .record("b", Some(Duration::from_millis(150)))
        .await
        .unwrap();
    observer.record("a", None).await.unwrap();
    observer.record("b", None).await.unwrap();
    observer
        .record("a", Some(Duration::from_millis(5)))
        .await
        .unwrap();
}
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
use crate::client_engine::least_ping::RuntimeControl;
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
struct Control(std::sync::mpsc::Sender<String>);
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
impl RuntimeControl for Control {
    fn ready(&self) -> bool {
        true
    }
    fn select(&self, _: &str, _: &str) -> bool {
        true
    }
    fn probe(&self, request: serde_json::Value) -> Option<serde_json::Value> {
        self.0.send(request["url"].as_str()?.to_owned()).ok()?;
        Some(serde_json::json!({"status":"ok","micros":[1500]}))
    }
}
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
fn changed_profile() -> ProxyProfile {
    let mut new = profile();
    let ProxyProtocol::Graph(graph) = &mut new.protocol else {
        unreachable!()
    };
    graph.observatory.as_mut().unwrap().probe_url = Secret::new("https://other.invalid/");
    new
}
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
fn initial_monitor(
    old: &ProxyProfile,
    runtime: Arc<Control>,
    receive: &std::sync::mpsc::Receiver<String>,
) -> Monitor {
    let prepared = Prepared::for_runtime(old).unwrap().unwrap();
    assert!(prepared.reservations.is_empty());
    let cancel = Cancellation::new(Arc::default(), 1);
    let monitor = prepared.start_runtime(&cancel, runtime.clone()).unwrap();
    assert_eq!(
        receive.recv_timeout(Duration::from_secs(2)).unwrap(),
        "http://probe.invalid/"
    );
    monitor
}
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
fn check_rejected(
    monitor: &mut Option<Monitor>,
    old: &ProxyProfile,
    new: &ProxyProfile,
    runtime: Arc<Control>,
    receive: &std::sync::mpsc::Receiver<String>,
) {
    use vpn_application::session::RuntimeUpdateError;
    let result = Monitor::update(
        monitor,
        old,
        new,
        || Ok(runtime.clone()),
        || Err(RuntimeUpdateError::Rejected),
    );
    assert_eq!(result, Err(RuntimeUpdateError::Rejected));
    assert!(!monitor.as_ref().unwrap().is_finished());
    assert!(receive.try_recv().is_err());
}
