use client_core::{
    ClientError, ClientSnapshot, ConnectionMode, DnsPolicy, Language, ProbeHttpMethod, ProbeMethod,
    ProbeStrategy, ProfileLatency, ProfileUnavailableReason, RouteAction, RouteTarget,
    RoutingSelection,
};

use crate::command::Completion;

pub fn help() {
    println!("Usage: blazer --cli <command>");
    println!("  status | profiles | subscriptions | settings | diagnostics");
    println!("  import");
    println!("  profile select|remove|test <uuid>");
    println!("  profiles test [manual] | subscription test <uuid>");
    println!("  subscription add <title> | edit|rename <uuid> <title>");
    println!("  subscription refresh|remove|fallback|clear-fallback <uuid>");
    println!("  subscription approve|reject <uuid> <nonce>");
    println!("  language en|ru");
    println!("  mode proxy|system-proxy|tun");
    println!("  local-proxy-port <0-65535>");
    println!("  ping-settings");
    println!(
        "  ping-settings tun <auto|tcp|icmp|proxy> <get|head> <timeout-ms> <warmup|cold> <1-5> <last|min|average|median>"
    );
    println!(
        "  ping-settings <auto|tcp|icmp|proxy> <get|head> <timeout-ms> <warmup|cold> <1-5> <last|min|average|median>"
    );
    println!("Ping settings updates read the HTTP(S) check URL from stdin until EOF.");
    println!(
        "HTTPS probes always warm the connection before recording samples, including when cold is selected."
    );
    println!("  runtime select <uuid> | runtime profile <active-uuid> < profile.json");
    println!("  runtime status | runtime save | runtime rollback | runtime revert");
    println!(
        "  runtime anti-dpi <routing-uuid> < policy.json | runtime wireguard <active-uuid> < profile.json"
    );
    println!("  wireguard import < profile.conf | wireguard edit <uuid> < profile.json");
    println!("  wireguard export <uuid> > profile.json (includes private keys)");
    println!("  anti-dpi export <profile-uuid> > policy.json");
    println!("  routing source <subscription-uuid> <auto|global|off>");
    println!("  anti-dpi show <profile-uuid> | anti-dpi set <profile-uuid> < policy.json");
    println!("  anti-dpi source <subscription-uuid> <auto|off|global|profile-uuid>");
    println!("  routing | routing show <profile-uuid>");
    println!("  routing add <title> | routing edit <profile-uuid> <title>");
    println!("  routing copy <profile-uuid> <title>");
    println!("  routing remove <profile-uuid>");
    println!("  routing assign <global|subscription-uuid> <profile-uuid|none> <enabled|disabled>");
    println!("  routing dns <profile-uuid> <automatic|system|tcp|tls|https> [parameters]");
    println!("  proxy | system-proxy | tun");
    println!("Import, subscription add, edit and fallback read their input from stdin until EOF.");
    println!("Connection commands serve the selected profile until Enter or EOF on stdin.");
    println!("Routing add and edit read ordered lines from stdin until EOF.");
    println!("  <proxy|direct|block> <domain|suffix|cidr> <target>");
    println!("  dns <policy> [parameters] (optional, defaults to automatic)");
    println!("DNS parameters");
    println!("  tcp <ip:port>");
    println!("  tls <ip:port> <server-name>");
    println!("  https <ip:port> <server-name> <path>");
}

pub fn status(snapshot: &ClientSnapshot, engine_present: bool) {
    let engine = if engine_present {
        "detected"
    } else {
        "unavailable"
    };
    println!("engine={engine}");
    println!(
        "connect_enabled={}",
        engine_present && snapshot.selected_profile_uuid.is_some()
    );
    println!(
        "local_proxy_supported={}",
        snapshot.mode_capabilities.local_proxy
    );
    println!(
        "local_http_proxy_supported={}",
        snapshot.mode_capabilities.local_http_proxy
    );
    println!(
        "system_proxy_supported={}",
        snapshot.mode_capabilities.system_proxy
    );
    println!("tun_supported={}", snapshot.mode_capabilities.tun);
    let telemetry = if snapshot.telemetry_export_configured {
        "configured"
    } else {
        "not_configured"
    };
    println!("telemetry_export={telemetry}");
}

pub fn profiles(snapshot: &ClientSnapshot) {
    if let Some(uuid) = &snapshot.selected_profile_uuid {
        println!("selected_profile_uuid={uuid}");
    }
    for profile in &snapshot.profiles {
        println!(
            "profile={} protocol={} subscription={} name={:?}",
            profile.profile_uuid,
            profile.protocol,
            profile.subscription_uuid.as_deref().unwrap_or("-"),
            profile.name,
        );
    }
    for subscription in &snapshot.subscriptions {
        let uuid = &subscription.subscription_uuid;
        let Some(profiles) = snapshot.unavailable_profiles.get(uuid) else {
            continue;
        };
        for profile in profiles {
            let reason = match profile.reason {
                ProfileUnavailableReason::Unsupported => "unsupported",
                ProfileUnavailableReason::UnsupportedXhttpUploadMethod => {
                    "unsupported_xhttp_upload_method"
                }
                ProfileUnavailableReason::Invalid => "invalid",
            };
            let name = if profile.name.is_empty() {
                "Unnamed server"
            } else {
                &profile.name
            };
            let protocol = profile.protocol.as_deref().unwrap_or("-");
            println!(
                "profile_unavailable={reason} protocol={protocol} subscription={uuid} name={name:?}"
            );
        }
    }
}

pub fn error_message(error: ClientError) -> String {
    if let ClientError::TunConflict(conflict) = error {
        return format!(
            "error=TunConflict adapter={:?} description={:?} — Cannot start BlazeCore TUN while another VPN is active. Disconnect the other VPN and try again; system proxy remains available.",
            conflict.name(),
            conflict.description()
        );
    }
    if error == ClientError::TunPreflightUnavailable {
        return "error=TunPreflightUnavailable — Could not check active Windows VPN connections. TUN was not started. Try again; system proxy remains available.".to_owned();
    }
    if let ClientError::SubscriptionHttp(error) = error {
        let status = error.status();
        return error.detail().map_or_else(
            || format!("error=SubscriptionHttp status={status}"),
            |detail| format!("error=SubscriptionHttp status={status} detail={detail:?}"),
        );
    }
    format!("error={error:?}")
}

pub fn subscriptions(snapshot: &ClientSnapshot) {
    for subscription in &snapshot.subscriptions {
        println!(
            "subscription={} profiles={} title={:?}",
            subscription.subscription_uuid, subscription.profile_count, subscription.title
        );
        if let Some(error) = subscription.last_error {
            println!(
                "subscription_error={} {}",
                subscription.subscription_uuid,
                error_message(error)
            );
        }
    }
    for provider in &snapshot.provider_subscriptions {
        for preview in &provider.pending {
            println!(
                "provider_change={} nonce={} kind={:?} from={:?} to={:?}",
                provider.subscription_uuid,
                preview.nonce,
                preview.kind,
                preview.from_origin,
                preview.target_origin
            );
        }
    }
}

pub fn settings(snapshot: &ClientSnapshot) {
    let language = match snapshot.language {
        Language::Russian => "ru",
        Language::English => "en",
    };
    let mode = match snapshot.selected_mode {
        ConnectionMode::LocalProxy => "proxy",
        ConnectionMode::SystemProxy => "system-proxy",
        ConnectionMode::Tun => "tun",
    };
    println!("language={language}");
    println!("mode={mode}");
    println!("local_proxy_port={}", snapshot.local_proxy_port);
    ping_settings(snapshot);
}

pub fn ping_settings(snapshot: &ClientSnapshot) {
    let settings = &snapshot.probe_settings;
    let http_method = match settings.http_method {
        ProbeHttpMethod::Get => "get",
        ProbeHttpMethod::Head => "head",
    };
    let strategy = match settings.strategy {
        ProbeStrategy::Last => "last",
        ProbeStrategy::Minimum => "min",
        ProbeStrategy::Average => "average",
        ProbeStrategy::Median => "median",
    };
    println!("ping_method={}", probe_method_label(settings.method));
    println!(
        "ping_tun_method={}",
        probe_method_label(settings.tun_method)
    );
    println!("ping_http_method={http_method}");
    println!("ping_timeout_ms={}", settings.timeout_ms);
    println!("ping_warmup={}", settings.warmup);
    println!(
        "ping_http_warmup_required={}",
        settings.http_warmup_required()
    );
    println!("ping_attempts={}", settings.attempts);
    println!("ping_strategy={strategy}");
    println!("ping_url={}", settings.url);
    println!("ping_icmp_target={}", settings.icmp_target);
}

fn probe_method_label(method: ProbeMethod) -> &'static str {
    match method {
        ProbeMethod::Automatic => "auto",
        ProbeMethod::Tcp => "tcp",
        ProbeMethod::Icmp => "icmp",
        ProbeMethod::Proxy => "proxy",
    }
}

pub fn diagnostics(snapshot: &ClientSnapshot) {
    println!(
        "buffered={} dropped={}",
        snapshot.diagnostics.buffered, snapshot.diagnostics.dropped
    );
    for event in &snapshot.diagnostic_events {
        println!("event={} kind={:?}", event.sequence, event.kind);
    }
}

pub fn routing(snapshot: &ClientSnapshot, uuid: Option<&str>) -> Result<(), ClientError> {
    let routing = &snapshot.routing;
    if let Some(uuid) = uuid {
        let profile = routing
            .catalog
            .lookup(uuid)
            .ok_or(ClientError::RoutingProfileMissing)?;
        println!(
            "routing_profile={} revision={} title={:?}",
            profile.uuid, profile.revision, profile.input.title
        );
        dns(&profile.input.dns);
        if !profile.input.anti_dpi.is_empty() {
            println!("anti_dpi={}", profile.input.anti_dpi);
        }
        for rule in &profile.input.rules {
            let action = match rule.action {
                RouteAction::Proxy => "proxy",
                RouteAction::Direct => "direct",
                RouteAction::Block => "block",
            };
            let (kind, value) = match &rule.target {
                RouteTarget::Domain(value) => ("domain", value),
                RouteTarget::DomainSuffix(value) => ("suffix", value),
                RouteTarget::Cidr(value) => ("cidr", value),
                RouteTarget::Predicate(value) => ("json", value),
            };
            println!("{action} {kind} {value}");
        }
        return Ok(());
    }

    println!(
        "routing_local_proxy_supported={}",
        routing.local_proxy_available
    );
    println!("routing_tun_supported={}", routing.tun_available);
    println!(
        "routing_global={}",
        routing
            .catalog
            .default_profile_uuid
            .as_deref()
            .unwrap_or("none")
    );
    routing_selection("routing_saved", routing.saved.as_ref());
    routing_selection("routing_active", routing.active.as_ref());
    for profile in &routing.catalog.profiles {
        println!(
            "routing_profile={} revision={} title={:?}",
            profile.uuid, profile.revision, profile.input.title
        );
    }
    for (uuid, assignment) in &routing.catalog.assignments {
        println!(
            "routing_subscription={} profile={} enabled={} ignore_provider={} anti_dpi_source={}",
            uuid,
            assignment.profile_uuid.as_deref().unwrap_or("none"),
            assignment.enabled,
            assignment.ignore_provider,
            assignment.anti_dpi_source.as_deref().unwrap_or("auto")
        );
    }
    Ok(())
}

fn dns(policy: &DnsPolicy) {
    match policy {
        DnsPolicy::Automatic => println!("dns automatic"),
        DnsPolicy::System => println!("dns system"),
        DnsPolicy::Tcp { endpoint } => println!("dns tcp {endpoint}"),
        DnsPolicy::Tls {
            endpoint,
            server_name,
        } => println!("dns tls {endpoint} {server_name}"),
        DnsPolicy::Https {
            endpoint,
            server_name,
            path,
        } => {
            println!("dns https {endpoint} {server_name} {path}");
        }
    }
}

fn routing_selection(label: &str, selection: Option<&RoutingSelection>) {
    match selection {
        Some(selection) => println!(
            "{label}={} revision={}",
            selection.profile_uuid, selection.revision
        ),
        None => println!("{label}=none"),
    }
}

pub fn completion(completion: Completion, snapshot: &ClientSnapshot) -> Result<(), ClientError> {
    match completion {
        Completion::Imported => println!("import=ok"),
        Completion::Updated => println!("command=ok"),
        Completion::RoutingSaved => {
            let routing = &snapshot.routing;
            let profile = routing
                .last_saved_profile_uuid
                .as_deref()
                .and_then(|uuid| routing.catalog.lookup(uuid))
                .ok_or(ClientError::RoutingProfileMissing)?;
            println!(
                "routing_profile_saved={} revision={}",
                profile.uuid, profile.revision
            );
        }
        Completion::Probe(uuid) => {
            let result = snapshot
                .profile_latencies
                .get(&uuid)
                .ok_or(ClientError::ProfileNotFound)?;
            println!("{}", probe_result(result));
        }
        Completion::ProbeProfiles => probe_results(snapshot),
    }
    Ok(())
}

fn probe_results(snapshot: &ClientSnapshot) {
    let available = snapshot
        .profiles
        .iter()
        .map(|profile| &profile.profile_uuid);
    println!("probed={}", snapshot.profile_latencies.len());
    for id in available {
        if let Some(result) = snapshot.profile_latencies.get(id) {
            println!("profile={id} {}", probe_result(result));
        }
    }
}

fn probe_result(result: &ProfileLatency) -> String {
    match result {
        ProfileLatency::Reachable { milliseconds } => {
            format!("probe=reachable milliseconds={milliseconds}")
        }
        ProfileLatency::TimedOut => "probe=timed_out".to_owned(),
        ProfileLatency::Unreachable => "probe=unreachable".to_owned(),
        ProfileLatency::CheckUnreachable => "probe=check_target_unreachable".to_owned(),
        ProfileLatency::Failed(error) => format!("probe=failed error={error:?}"),
    }
}

pub fn connection(snapshot: &ClientSnapshot, mode: ConnectionMode) -> Result<(), ClientError> {
    if snapshot.active_mode != Some(mode) {
        return Err(ClientError::EngineReadiness);
    }
    if mode == ConnectionMode::Tun {
        println!("tun=connected");
    } else {
        let address = snapshot
            .local_proxy
            .as_deref()
            .ok_or(ClientError::EngineReadiness)?;
        println!("local_proxy={address}");
        if let Some(address) = &snapshot.http_proxy {
            println!("http_proxy={address}");
        }
    }
    if let Some(selection) = &snapshot.routing.active {
        routing_selection("routing_active", Some(selection));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use client_core::{TunAdapterKind, TunConflict};

    #[test]
    fn tun_conflict_preserves_local_adapter_details_and_action() {
        let message = error_message(ClientError::TunConflict(TunConflict::new(
            "AmneziaVPN",
            "WireGuard Tunnel",
            TunAdapterKind::WireGuard,
        )));
        assert!(message.contains("error=TunConflict"));
        assert!(message.contains("adapter=\"AmneziaVPN\""));
        assert!(message.contains("description=\"WireGuard Tunnel\""));
        assert!(message.contains("Disconnect the other VPN"));
    }
}
