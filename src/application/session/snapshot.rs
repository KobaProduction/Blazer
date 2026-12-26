use super::*;

// Keep each field next to its startup value. Unspecified fields use their type's default.
macro_rules! snapshot {
    ($($field:ident: $ty:ty $(= $value:expr)?),+ $(,)?) => {
        #[derive(Debug, Clone)]
        pub struct ClientSnapshot {
            $(pub $field: $ty),+
        }

        impl Default for ClientSnapshot {
            fn default() -> Self {
                Self { $($field: snapshot!(@value $($value)?)),+ }
            }
        }
    };
    (@value $value:expr) => { $value };
    (@value) => { Default::default() };
}

snapshot! {
    revision: u64,
    completed_request: Option<RequestId>,
    subscriptions: Vec<SubscriptionSummary>,
    subscription_usage: HashMap<String, SubscriptionUsage>,
    provider_subscriptions: Vec<ProviderSubscriptionSummary>,
    profiles: Vec<ProfileSummary>,
    unavailable_profiles: HashMap<String, Vec<UnavailableProfile>>,
    profile_latencies: HashMap<String, ProfileLatency>,
    profile_probes: HashMap<String, ProfileProbeStatus>,
    probe_batches: Vec<ProbeBatchProgress>,
    probe_completions: Vec<ProbeCompletion>,
    anti_dpi_failures: u64,
    profile_probe_available: bool,
    probe_settings: ProbeSettings,
    selected_profile_uuid: Option<String>,
    active_profile_uuid: Option<String>,
    connection: ConnectionStatus = ConnectionStatus::Disconnected,
    selected_mode: ConnectionMode,
    active_mode: Option<ConnectionMode>,
    mode_capabilities: ModeCapabilities,
    cleanup_required: bool,
    local_proxy: Option<String>,
    local_proxy_port: u16,
    send_subscription_hwid: bool = true,
    subscription_user_agent: Option<Secret>,
    subscription_hwid: Option<Secret>,
    http_proxy: Option<String>,
    busy: bool = true,
    last_error: Option<ClientError>,
    language: Language = Language::Russian,
    component_versions: ComponentVersions,
    diagnostics: DiagnosticSummary,
    telemetry_export_configured: bool,
    telemetry_settings: TelemetrySettingsSummary,
    diagnostic_events: Vec<ClientEvent>,
    routing: RoutingSnapshot,
}
