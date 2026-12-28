//! Desktop-only preferences and drafts for settings forms.

use vpn_presentation::localization::{self, Key, Locale};
use vpn_presentation::session::{
    ClientError, ClientSnapshot, DnsPolicy, ProbeSettings, RequestId, RouteRule, RoutingInput,
    RoutingProfile,
};

use super::view_model::SettingsPage;

#[derive(Default)]
pub(super) struct ViewSettings {
    pub interface: InterfaceSettings,
    pub tunnel: TunnelSettings,
    pub advanced: AdvancedSettings,
    pub subscriptions: SubscriptionSettings,
    pub ping: PingSettings,
    pub local_proxy_port_draft: Option<String>,
    pub inbound_auth: [bool; 2],
    pub routing: RoutingSettings,
    pub confirm_reset: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum DesktopTheme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Default)]
pub(super) struct InterfaceSettings {
    pub theme: DesktopTheme,
    pub scale_percent: Option<u16>,
}

impl InterfaceSettings {
    pub fn zoom_factor(&self, scale_reference: f32) -> f32 {
        self.scale_percent
            .map_or(1.0, |scale| f32::from(scale) / (100.0 * scale_reference))
    }
}

#[cfg(test)]
mod interface_tests {
    use super::*;

    #[test]
    fn default_scale_follows_the_monitor_and_manual_scale_is_absolute() {
        let mut interface = InterfaceSettings::default();
        assert_eq!(interface.zoom_factor(1.5), 1.0);
        assert_eq!(interface.zoom_factor(2.0), 1.0);

        interface.scale_percent = Some(150);
        assert_eq!(interface.zoom_factor(1.5), 1.0);
        assert_eq!(interface.zoom_factor(2.0), 0.75);
    }
}

#[derive(Default)]
pub(super) struct TunnelSettings {
    pub multiplex: bool,
    pub preferred_ip: PreferredIp,
    pub allow_lan: bool,
    pub per_app_mode: PerAppMode,
    pub excluded_apps: Vec<String>,
    pub app_input: String,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PreferredIp {
    #[default]
    Automatic,
    V4,
    V6,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PerAppMode {
    #[default]
    System,
    Direct,
    ProxyOnly,
}

#[derive(Default)]
pub(super) struct AdvancedSettings {
    pub local_dns: bool,
    pub json_dns: bool,
    pub resolve_server: bool,
    pub sniffing: bool,
    pub autostart: bool,
    pub bypass_local_proxy: bool,
    pub excluded_routes: Vec<String>,
    pub cidr_input: Option<String>,
    pub invalid_cidr: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ServerSort {
    #[default]
    Original,
    Ping,
    Alphabetical,
}

pub(super) struct SubscriptionSettings {
    pub user_agent_draft: Option<String>,
    pub auto_update: bool,
    pub interval_hours: u16,
    pub notify_on_update: bool,
    pub timeout_seconds: u16,
    pub update_on_open: bool,
    pub ping_on_open: bool,
    pub connect_on_open: bool,
    pub prevent_duplicates: bool,
    pub collapse: bool,
    pub disable_filter: bool,
    pub server_sort_override: Option<ServerSort>,
}

impl Default for SubscriptionSettings {
    fn default() -> Self {
        Self {
            user_agent_draft: None,
            auto_update: false,
            interval_hours: 24,
            notify_on_update: false,
            timeout_seconds: 30,
            update_on_open: false,
            ping_on_open: false,
            connect_on_open: false,
            prevent_duplicates: true,
            collapse: false,
            disable_filter: false,
            server_sort_override: None,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PingDisplay {
    #[default]
    Time,
    Icon,
}

#[derive(Default)]
pub(super) struct PingSettings {
    pub draft: Option<ProbeSettingsDraft>,
    pub display_override: Option<PingDisplay>,
}

pub(super) struct ProbeSettingsDraft {
    saved: ProbeSettings,
    pub value: ProbeSettings,
    pub pending: Option<RequestId>,
    pub outcome: Option<Result<(), ClientError>>,
}

impl ProbeSettingsDraft {
    pub fn new(saved: &ProbeSettings) -> Self {
        Self {
            saved: saved.clone(),
            value: saved.clone(),
            pending: None,
            outcome: None,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.saved != self.value
    }

    pub fn synchronize(&mut self, snapshot: &ClientSnapshot) {
        if let Some((pending, done)) = self.pending.zip(snapshot.completed_request)
            && done.0 >= pending.0
        {
            self.complete_probe(snapshot, done == pending);
            return;
        }
        self.sync_probe_value(snapshot);
    }
    fn sync_probe_value(&mut self, snapshot: &ClientSnapshot) {
        if self.pending.is_none() && self.saved != snapshot.probe_settings {
            let dirty = self.is_dirty();
            self.saved.clone_from(&snapshot.probe_settings);
            if !dirty {
                self.value.clone_from(&snapshot.probe_settings);
                self.outcome = None;
            }
        }
    }
    fn complete_probe(&mut self, snapshot: &ClientSnapshot, exact: bool) {
        self.pending = None;
        if exact && let Some(error) = snapshot.last_error {
            self.saved.clone_from(&snapshot.probe_settings);
            self.outcome = Some(Err(error));
            return;
        }
        if exact || self.value == snapshot.probe_settings {
            *self = Self::new(&snapshot.probe_settings);
            self.outcome = Some(Ok(()));
            return;
        }
        self.outcome = None;
        self.sync_probe_value(snapshot);
    }
}

#[cfg(test)]
mod probe_settings_tests {
    use super::*;

    #[test]
    fn bootstrap_dns_draft_round_trip() {
        let dns = DnsPolicy::Bootstrap {
            endpoint: "192.0.2.53:443".parse().unwrap(),
            path: "/dns-query".into(),
        };
        let mut draft = RoutingProfileDraft::default();
        draft.apply_dns(&dns);
        assert_eq!(draft.dns_policy(), Some(dns));
        draft.dns_path.clear();
        assert!(draft.input().is_none());
    }

    #[test]
    fn dirty_probe_settings_survive_unrelated_updates_and_failed_save() {
        let mut snapshot = ClientSnapshot::default();
        let mut draft = ProbeSettingsDraft::new(&snapshot.probe_settings);
        let original_attempts = draft.value.attempts;
        draft.value.url = "https://probe.example/check".into();
        snapshot.probe_settings.attempts = 3;
        draft.synchronize(&snapshot);
        assert_eq!(draft.value.url, "https://probe.example/check");
        assert_eq!(draft.value.attempts, original_attempts);
        assert!(draft.is_dirty());
        draft.pending = Some(RequestId(4));
        snapshot.completed_request = Some(RequestId(4));
        snapshot.last_error = Some(ClientError::StorageWrite);
        draft.synchronize(&snapshot);
        assert_eq!(draft.outcome, Some(Err(ClientError::StorageWrite)));
        assert!(draft.pending.is_none());
        assert_eq!(draft.value.url, "https://probe.example/check");
        assert!(draft.is_dirty());
    }

    #[test]
    fn acknowledged_probe_settings_refresh_saved_values_and_clear_dirty_state() {
        let mut snapshot = ClientSnapshot::default();
        let mut draft = ProbeSettingsDraft::new(&snapshot.probe_settings);
        draft.value.attempts = 3;
        draft.pending = Some(RequestId(7));
        snapshot.completed_request = Some(RequestId(6));
        draft.synchronize(&snapshot);
        assert_eq!(draft.pending, Some(RequestId(7)));
        assert!(draft.is_dirty());
        snapshot.completed_request = Some(RequestId(7));
        snapshot.probe_settings = draft.value.clone();
        draft.synchronize(&snapshot);
        assert!(draft.pending.is_none());
        assert!(!draft.is_dirty());
        assert_eq!(draft.outcome, Some(Ok(())));
    }

    #[test]
    fn later_request_error_is_not_attributed_to_a_saved_probe_form() {
        let mut snapshot = ClientSnapshot::default();
        let mut draft = ProbeSettingsDraft::new(&snapshot.probe_settings);
        draft.value.warmup = false;
        draft.pending = Some(RequestId(2));
        snapshot.probe_settings = draft.value.clone();
        snapshot.completed_request = Some(RequestId(3));
        snapshot.last_error = Some(ClientError::Network);
        draft.synchronize(&snapshot);
        assert_eq!(draft.outcome, Some(Ok(())));
        assert!(!draft.is_dirty());
        assert!(draft.pending.is_none());
    }
}

#[derive(Default)]
pub(super) struct RoutingProfileDraft {
    pub profile_uuid: Option<String>,
    pub title: String,
    pub rules: Vec<RouteRule>,
    pub anti_dpi: String,
    pub inactive_binding: Option<serde_json::Value>,
    pub preset: crate::anti_dpi::ServicePreset,
    pub dns_type: DnsType,
    pub dns_endpoint: String,
    pub dns_server_name: String,
    pub dns_path: String,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum DnsType {
    #[default]
    Automatic,
    Bootstrap,
    System,
    Tcp,
    Tls,
    Https,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum RoutingMutation {
    #[default]
    Save,
    Remove,
}

pub(super) enum RoutingDialog {
    ChooseGroup {
        subscription_uuid: Option<String>,
    },
    Title {
        subscription_uuid: Option<String>,
        title: String,
    },
    CopyFromSubscription(Option<String>),
    Remove {
        profile_uuid: String,
        title: String,
    },
}

#[derive(Default)]
pub(super) struct RoutingSettings {
    pub draft: Option<RoutingProfileDraft>,
    pub dialog: Option<RoutingDialog>,
    pub pending: Option<(RequestId, RoutingMutation)>,
    pub invalid_dns_endpoint: bool,
    pub editor_session: u64,
    parent: Option<SettingsPage>,
}

impl RoutingProfileDraft {
    pub fn from_profile(profile: &RoutingProfile) -> Self {
        Self {
            profile_uuid: Some(profile.uuid.clone()),
            ..Self::from_input(&profile.input)
        }
    }

    pub fn from_input(input: &RoutingInput) -> Self {
        let mut draft = Self {
            title: input.title.clone(),
            rules: input.rules.clone(),
            anti_dpi: input.anti_dpi.clone(),
            ..Self::default()
        };
        draft.apply_dns(&input.dns);
        draft
    }

    fn apply_dns(&mut self, dns: &DnsPolicy) {
        match dns {
            DnsPolicy::Automatic => {}
            DnsPolicy::Bootstrap { endpoint, path } => self.bootstrap_dns(endpoint, path),
            DnsPolicy::System => self.dns_type = DnsType::System,
            DnsPolicy::Tcp { endpoint } => self.tcp_dns(endpoint.to_string()),
            DnsPolicy::Tls {
                endpoint,
                server_name,
            }
            | DnsPolicy::Https {
                endpoint,
                server_name,
                ..
            } => {
                self.dns_endpoint = endpoint.to_string();
                self.dns_server_name.clone_from(server_name);
                self.secure_dns_type(dns);
            }
        }
    }

    fn bootstrap_dns(&mut self, endpoint: &std::net::SocketAddr, path: &str) {
        self.dns_type = DnsType::Bootstrap;
        self.dns_endpoint = endpoint.to_string();
        self.dns_path = path.into();
    }

    fn tcp_dns(&mut self, endpoint: String) {
        self.dns_type = DnsType::Tcp;
        self.dns_endpoint = endpoint;
    }

    fn secure_dns_type(&mut self, dns: &DnsPolicy) {
        if let DnsPolicy::Https { path, .. } = dns {
            self.dns_type = DnsType::Https;
            self.dns_path.clone_from(path);
        } else {
            self.dns_type = DnsType::Tls;
        }
    }

    pub fn input(&self) -> Option<RoutingInput> {
        let mut rules = self.rules.clone();
        self.preset.append_to(&mut rules);
        Some(RoutingInput {
            title: self.title.trim().to_owned(),
            rules,
            anti_dpi: self.anti_dpi.trim().to_owned(),
            dns: self.dns_policy().filter(|dns| dns.validate().is_ok())?,
        })
    }

    fn bootstrap_policy(&self) -> Option<DnsPolicy> {
        Some(DnsPolicy::Bootstrap {
            endpoint: self.dns_endpoint.trim().parse().ok()?,
            path: self.dns_path.trim().to_owned(),
        })
    }

    fn dns_policy(&self) -> Option<DnsPolicy> {
        let endpoint = || self.dns_endpoint.trim().parse().ok();
        match self.dns_type {
            DnsType::Automatic => Some(DnsPolicy::Automatic),
            DnsType::System => Some(DnsPolicy::System),
            DnsType::Bootstrap => self.bootstrap_policy(),
            DnsType::Tcp => Some(DnsPolicy::Tcp {
                endpoint: endpoint()?,
            }),
            DnsType::Tls => Some(DnsPolicy::Tls {
                endpoint: endpoint()?,
                server_name: self.dns_server_name.trim().to_owned(),
            }),
            DnsType::Https => Some(DnsPolicy::Https {
                endpoint: endpoint()?,
                server_name: self.dns_server_name.trim().to_owned(),
                path: self.dns_path.trim().to_owned(),
            }),
        }
    }
}

impl RoutingSettings {
    pub fn open_profile(&mut self, draft: Option<RoutingProfileDraft>, parent: SettingsPage) {
        self.editor_session = self.editor_session.wrapping_add(1);
        self.draft = draft;
        if parent == SettingsPage::AntiDpi
            && let Some(draft) = &mut self.draft
        {
            draft.preset = crate::anti_dpi::ServicePreset::extract(&mut draft.rules);
        }
        self.parent = Some(parent);
        self.invalid_dns_endpoint = false;
    }

    pub fn profile_parent(&self) -> SettingsPage {
        self.parent.unwrap_or(SettingsPage::Routing)
    }

    pub fn profile_title(&self, locale: Locale) -> &str {
        match &self.draft {
            Some(draft) if !draft.title.trim().is_empty() => &draft.title,
            Some(_) => localization::text(locale, Key::RoutingProfile),
            None => localization::text(locale, Key::RoutingDefaultProfile),
        }
    }

    pub fn acknowledge(&mut self, snapshot: &ClientSnapshot) -> Option<SettingsPage> {
        let (request, mutation) = self.pending?;
        let done = snapshot.completed_request?;
        if done.0 < request.0 {
            return None;
        }
        self.pending = None;
        if done != request || snapshot.last_error.is_some() {
            return None;
        }
        match mutation {
            RoutingMutation::Save => self.load_saved_profile(snapshot),
            RoutingMutation::Remove => {
                self.draft = None;
                Some(self.profile_parent())
            }
        }
    }
    fn load_saved_profile(&mut self, snapshot: &ClientSnapshot) -> Option<SettingsPage> {
        let uuid = snapshot.routing.last_saved_profile_uuid.as_deref()?;
        let profile = snapshot
            .routing
            .catalog
            .profiles
            .iter()
            .find(|item| item.uuid == uuid)?;
        self.draft = Some(RoutingProfileDraft::from_profile(profile));
        (self.profile_parent() == SettingsPage::AntiDpi).then_some(SettingsPage::AntiDpi)
    }
}
