use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use vpn_presentation::localization::{Key, Locale};
use vpn_presentation::model::{ErrorNotice, Removal, locale};
use vpn_presentation::session::{
    ClientError, ClientEvent, ClientEventKind, ClientSnapshot, ConnectionStatus, Language,
    ProfileSummary, RequestId, RoutingReconnect, TelemetryMode, TelemetrySettingsSummary,
};

use super::import_source::ImportSource;
use super::settings_state::ViewSettings;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Screen {
    #[default]
    Home,
    Statistics,
    Settings(SettingsPage),
}

impl Screen {
    pub fn key(self) -> Key {
        match self {
            Self::Home => Key::ConfigurationCatalog,
            Self::Statistics => Key::Statistics,
            Self::Settings(page) => page.key(),
        }
    }
}

macro_rules! settings_pages {
    ($($page:ident => $key:ident),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum SettingsPage { $($page),+ }

        impl SettingsPage {
            pub fn key(self) -> Key {
                match self { $(Self::$page => Key::$key),+ }
            }
        }
    };
}

settings_pages! {
    AntiDpi => AntiDpi,
    Index => Settings,
    Routing => RoutingRules,
    RoutingProfile => RoutingProfile,
    SubscriptionRouting => Routing,
    Advanced => AdvancedSettings,
    Inbounds => Inbounds,
    ExcludedRoutes => ExcludedRoutes,
    UrlSchemes => UrlSchemes,
    PerAppProxy => PerAppProxy,
    Subscriptions => Subscriptions,
    Subscription => SubscriptionSettings,
    Ping => Ping,
    Logs => Logs,
    Telemetry => OpenTelemetry,
    About => About,
}

pub(super) struct ProviderSettingsDraft {
    pub subscription_uuid: String,
    pub title: Option<String>,
    pub url: Option<String>,
    pub url_visible: bool,
    pub fallback_url: String,
    pub pending: Option<RequestId>,
}

pub(super) struct TelemetrySettingsDraft {
    saved: TelemetrySettingsSummary,
    pub mode: TelemetryMode,
    pub endpoint: String,
    pub bearer: String,
    pub clear_bearer: bool,
    pub pending: Option<RequestId>,
    pub outcome: Option<Key>,
}

impl TelemetrySettingsDraft {
    pub fn new(saved: &TelemetrySettingsSummary) -> Self {
        Self {
            saved: saved.clone(),
            mode: match saved.mode {
                TelemetryMode::Manual => TelemetryMode::Manual,
                _ => TelemetryMode::Disabled,
            },
            endpoint: saved.endpoint.clone().unwrap_or_default(),
            bearer: String::new(),
            clear_bearer: false,
            pending: None,
            outcome: None,
        }
    }

    pub fn synchronize(&mut self, snapshot: &ClientSnapshot) {
        let completed = self.pending.zip(snapshot.completed_request);
        let acknowledged = completed.is_some_and(|(pending, done)| pending.0 <= done.0);
        let outcome = completed
            .filter(|(pending, done)| pending == done)
            .map(|_| telemetry_outcome(snapshot));
        if self.saved != snapshot.telemetry_settings
            || (acknowledged && snapshot.last_error.is_none())
        {
            *self = Self::new(&snapshot.telemetry_settings);
        } else if acknowledged {
            self.pending = None;
        }
        if let Some(outcome) = outcome {
            self.outcome = Some(outcome);
        }
    }
}
fn telemetry_outcome(snapshot: &ClientSnapshot) -> Key {
    snapshot.last_error.map_or_else(
        || match snapshot.telemetry_settings.mode {
            TelemetryMode::Manual => Key::TelemetryCheckPassed,
            _ => Key::TelemetryDisabled,
        },
        vpn_presentation::model::error_key,
    )
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConfigurationKind {
    #[default]
    Subscription,
    Configuration,
    Clipboard,
    Qr,
}

#[cfg(all(debug_assertions, feature = "demo"))]
pub enum ConfigurationPreview {
    Add(ConfigurationKind),
    EditSubscription,
    EditProfile,
}

impl ConfigurationKind {
    pub(super) fn key(self) -> Key {
        match self {
            Self::Subscription => Key::AddSubscription,
            Self::Configuration => Key::AddConfiguration,
            Self::Clipboard => Key::AddClipboard,
            Self::Qr => Key::AddQr,
        }
    }

    pub(super) fn import_kind(self) -> Option<vpn_presentation::import::ImportKind> {
        use vpn_presentation::import::ImportKind;
        match self {
            Self::Subscription => Some(ImportKind::Subscription),
            Self::Configuration => Some(ImportKind::Configuration),
            Self::Qr | Self::Clipboard => None,
        }
    }
}

#[derive(Default)]
pub(super) struct ConfigurationDraft {
    pub kind: ConfigurationKind,
    pub title: String,
    pub input: String,
    pub pending: Option<RequestId>,
    pub feedback: Option<(u64, ErrorNotice)>,
    pub source: ImportSource,
}

fn completed_refresh<'a>(
    refresh: &'a Option<(String, RequestId)>,
    snapshot: &ClientSnapshot,
) -> Option<&'a str> {
    match (refresh, snapshot.completed_request) {
        (Some((uuid, pending)), Some(done))
            if *pending == done && snapshot.last_error.is_none() =>
        {
            Some(uuid.as_str())
        }
        _ => None,
    }
}

mod notices;
pub(super) use notices::*;
#[derive(Default)]
pub struct ViewState {
    pub(super) host: super::host::UiHost,
    pub screen: Screen,
    back_stack: Vec<Screen>,
    pub locale: Locale,
    pub sidebar_expanded: bool,
    pub manual_group_collapsed: bool,
    pub collapsed_subscriptions: std::collections::HashSet<String>,
    pub pinned_subscriptions: HashMap<String, bool>,
    provider_expand_updates: HashMap<String, u64>,
    pub search: String,
    pub removal: Option<Removal>,
    pub(super) configuration: Option<ConfigurationDraft>,
    pub(super) profile_editor: Option<ProfileEditor>,
    pub(super) subscription_refresh: Option<(String, RequestId)>,
    pub(super) routing_reconnect: RoutingReconnectPrompt,
    pub(super) refreshed_subscription: Option<(String, Instant)>,
    pub(super) subscription_errors: SubscriptionErrors,
    pub(super) dismissed_anti_dpi: u64,
    pub(super) dismissed_error: Option<(u64, ErrorNotice)>,
    pub(super) tun_start_notice: TunStartNotice,
    pub(super) settings: ViewSettings,
    pub subscription_routing_uuid: Option<String>,
    pub(super) preview: bool,
    pub(super) provider_settings: Option<ProviderSettingsDraft>,
    pub(super) telemetry_settings: Option<TelemetrySettingsDraft>,
}

impl ViewState {
    pub(super) fn accepts_import(&self) -> bool {
        self.configuration.is_none()
            && self.profile_editor.is_none()
            && self.provider_settings.is_none()
            && self.telemetry_settings.is_none()
            && self.screen != Screen::Settings(SettingsPage::RoutingProfile)
            && self.dialogs_closed()
    }

    fn dialogs_closed(&self) -> bool {
        self.removal.is_none()
            && self.routing_reconnect.confirmation.is_none()
            && self.subscription_errors.current().is_none()
            && self.tun_start_notice.current().is_none()
            && self.settings.routing.dialog.is_none()
            && !self.settings.confirm_reset
    }

    pub(super) fn with_host(host: super::host::UiHost) -> Self {
        Self {
            host,
            ..Self::default()
        }
    }

    pub fn navigate(&mut self, screen: Screen) {
        if screen != self.screen {
            self.telemetry_settings = None;
            if self.screen == Screen::Settings(SettingsPage::Subscription) {
                self.provider_settings = None;
            }
        }
        self.back_stack.clear();
        if screen == Screen::Settings(SettingsPage::Index) {
            self.back_stack.push(Screen::Home);
        }
        self.screen = screen;
    }

    pub fn open(&mut self, screen: Screen) {
        if screen == self.screen {
            return;
        }
        self.telemetry_settings = None;
        if self.screen == Screen::Settings(SettingsPage::Subscription) {
            self.provider_settings = None;
        }
        if let Some(previous) = self.back_stack.iter().position(|page| *page == screen) {
            self.back_stack.truncate(previous);
        } else {
            self.back_stack.push(self.screen);
        }
        self.screen = screen;
    }

    pub(super) fn previous(&self) -> Option<Screen> {
        self.back_stack.last().copied()
    }

    pub fn set_language(&mut self, language: Language) {
        self.locale = locale(language);
    }

    pub fn open_configuration(&mut self, kind: ConfigurationKind) {
        self.configuration = Some(ConfigurationDraft {
            kind,
            ..Default::default()
        });
    }

    pub(super) fn update_configuration_request(&mut self, snapshot: &ClientSnapshot) {
        let Some(draft) = &mut self.configuration else {
            return;
        };
        let Some((pending, done)) = draft.pending.zip(snapshot.completed_request) else {
            return;
        };
        if pending.0 > done.0 {
            return;
        }

        draft.pending = None;
        if pending != done {
            return;
        }
        if let Some(error) = snapshot.last_error {
            draft.feedback = Some((snapshot.revision, ErrorNotice::Client(error)));
        } else {
            self.configuration = None;
            self.search.clear();
            self.navigate(Screen::Home);
        }
    }

    pub(super) fn update_catalog_request(
        &mut self,
        snapshot: &ClientSnapshot,
        now: Instant,
    ) -> Option<ClientError> {
        self.apply_provider_expansion(snapshot);
        self.expire_refresh(now);
        let done = snapshot.completed_request?;
        if self.subscription_refresh.as_ref()?.1.0 > done.0 {
            return None;
        }
        let (uuid, pending) = self.subscription_refresh.take()?;
        if pending != done {
            return None;
        }
        self.refreshed_subscription = snapshot
            .last_error
            .is_none()
            .then_some((uuid, now + REFRESH_SUCCESS_DURATION));
        snapshot.last_error
    }

    fn expire_refresh(&mut self, now: Instant) {
        if self
            .refreshed_subscription
            .as_ref()
            .is_some_and(|(_, deadline)| *deadline <= now)
        {
            self.refreshed_subscription = None;
        }
    }

    fn apply_provider_expansion(&mut self, snapshot: &ClientSnapshot) {
        self.retain_expansions(snapshot);
        let refreshed = completed_refresh(&self.subscription_refresh, snapshot);
        for provider in &snapshot.provider_subscriptions {
            let Some(updated) = provider
                .last_success_unix
                .filter(|_| provider.display.expand_now)
            else {
                continue;
            };
            let uuid = &provider.subscription_uuid;
            if self.provider_expand_updates.get(uuid) != Some(&updated)
                || refreshed == Some(uuid.as_str())
            {
                self.provider_expand_updates.insert(uuid.clone(), updated);
                self.collapsed_subscriptions.remove(uuid);
            }
        }
    }

    fn retain_expansions(&mut self, snapshot: &ClientSnapshot) {
        self.provider_expand_updates.retain(|uuid, _| {
            snapshot
                .provider_subscriptions
                .iter()
                .any(|provider| &provider.subscription_uuid == uuid && provider.display.expand_now)
        });
    }

    pub(super) fn open_profile_editor(&mut self, profile: &ProfileSummary) {
        if profile.profile_uuid == vpn_presentation::session::LOCAL_ANTI_DPI {
            self.open(Screen::Settings(SettingsPage::AntiDpi));
            return;
        }
        self.profile_editor = Some(ProfileEditor {
            expanded: false,
            uuid: profile.profile_uuid.clone(),
            title: profile.name.clone(),
            text: profile
                .source
                .as_ref()
                .map_or_else(String::new, |source| source.expose().to_owned()),
            pending: None,
            probe_request: None,
            probe_feedback: None,
            feedback: None,
        });
    }

    pub(super) fn update_profile_request(&mut self, snapshot: &ClientSnapshot) {
        let Some(draft) = &mut self.profile_editor else {
            return;
        };
        let Some((pending, done)) = draft.pending.zip(snapshot.completed_request) else {
            return;
        };
        if pending.0 > done.0 {
            return;
        }
        draft.pending = None;
        if pending != done {
            return;
        }
        if let Some(error) = snapshot.last_error {
            draft.feedback = Some((snapshot.revision, ErrorNotice::Client(error)));
        } else {
            self.profile_editor = None;
        }
    }

    pub fn open_subscription_routing(&mut self, subscription_uuid: &str) {
        self.subscription_routing_uuid = Some(subscription_uuid.to_owned());
        self.open(Screen::Settings(SettingsPage::SubscriptionRouting));
    }

    pub(super) fn open_provider_settings(&mut self, subscription_uuid: &str) {
        if self
            .provider_settings
            .as_ref()
            .is_none_or(|draft| draft.subscription_uuid != subscription_uuid)
        {
            self.provider_settings = Some(ProviderSettingsDraft {
                subscription_uuid: subscription_uuid.to_owned(),
                title: None,
                url: None,
                url_visible: false,
                fallback_url: String::new(),
                pending: None,
            });
        }
        self.open(Screen::Settings(SettingsPage::Subscription));
    }

    pub(super) fn track_provider_edit(&mut self, request: Option<RequestId>) {
        if let (Some(draft), Some(request)) = (&mut self.provider_settings, request) {
            draft.pending = Some(request);
        }
    }
}

#[cfg(test)]
mod tests;
