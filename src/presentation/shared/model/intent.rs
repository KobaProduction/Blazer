use super::Removal;
use crate::session::{
    ClientCommand, ConnectionMode, DnsPolicy, Language, NetworkOptions, ProbeSettings,
    RoutingAssignment, RoutingInput, RoutingReconnect, Secret, TelemetryBearerChange,
    TelemetryMode,
};

// Keep pass-through actions and their command payloads in one place.
macro_rules! intents {
    (
        units { $($unit:ident),* $(,)? }
        values { $($value:ident($ty:ty) => $command:ident($arg:ident)),* $(,)? }
        records { $($record:ident { $($field:ident: $ft:ty),+ } => $target:ident),* $(,)? }
    ) => {
        pub enum Intent {
            $($unit,)*
            $($value($ty),)*
            $($record { $($field: $ft),+ },)*
            SetNetworkOptions(NetworkOptions),
            SaveSubscription { subscription_uuid: Option<String>, title: String, url: String },
            ConfirmRemoval(Removal),
        }

        impl From<Intent> for ClientCommand {
            fn from(intent: Intent) -> Self {
                match intent {
                    $(Intent::$unit => Self::$unit,)*
                    $(Intent::$value($arg) => Self::$command { $arg },)*
                    $(Intent::$record { $($field),+ } => Self::$target { $($field),+ },)*
                    Intent::SetNetworkOptions(options) => Self::SetNetworkOptions(options),
                    Intent::SaveSubscription { subscription_uuid, title, url } =>
                        save_subscription(subscription_uuid, title, url),
                    Intent::ConfirmRemoval(removal) => removal.into(),
                }
            }
        }
    };
}

intents! {
    units { Disconnect, SaveRuntime, RollbackRuntime, RevertRuntime }
    values {
        Connect(ConnectionMode) => Connect(mode),
        ChangeMode(ConnectionMode) => SetConnectionMode(mode),
        SetLocalProxyPort(u16) => SetLocalProxyPort(port),
        SetProbeSettings(ProbeSettings) => SetProbeSettings(settings),
        SetSubscriptionHwid(bool) => SetSubscriptionHwid(enabled),
        SetSubscriptionUserAgent(Option<Secret>) => SetSubscriptionUserAgent(value),
        ChangeLanguage(Language) => SetLanguage(language),
        SelectProfile(String) => SelectProfile(profile_uuid),
        ProbeProfile(String) => ProbeProfile(profile_uuid),
        ProbeProfiles(Option<String>) => ProbeProfiles(subscription_uuid),
        ReconnectRouting(RoutingReconnect) => ReconnectRouting(pending),
        RefreshSubscription(String) => RefreshSubscription(subscription_uuid),
    }
    records {
        SetTelemetrySettings {
            mode: TelemetryMode, endpoint: String, bearer: TelemetryBearerChange
        } => SetTelemetrySettings,
        SaveRoutingProfile { uuid: Option<String>, profile: RoutingInput } => SaveRoutingProfile,
        RemoveRoutingProfile { profile_uuid: String } => RemoveRoutingProfile,
        SetRoutingAssignment {
            subscription_uuid: Option<String>, assignment: RoutingAssignment
        } => SetRoutingAssignment,
        SetDnsPolicy { profile_uuid: String, policy: DnsPolicy } => SetDnsPolicy,
        ImportProfiles { title: String, text: String } => ImportText,
        RenameProfile { profile_uuid: String, title: String } => RenameProfile,
        UpdateProfile { profile_uuid: String, text: Secret, title: Option<String> } => UpdateProfile,
        SetFallback { subscription_uuid: String, url: Option<String> } => SetSubscriptionFallback,
        ApproveProviderChange { subscription_uuid: String, nonce: String } => ApproveProviderChange,
        RejectProviderChange { subscription_uuid: String, nonce: String } => RejectProviderChange,
    }
}

fn save_subscription(
    subscription_uuid: Option<String>,
    title: String,
    url: String,
) -> ClientCommand {
    match subscription_uuid {
        None => ClientCommand::AddSubscription { title, url },
        Some(subscription_uuid) if url.trim().is_empty() => ClientCommand::RenameSubscription {
            subscription_uuid,
            title,
        },
        Some(subscription_uuid) => ClientCommand::UpdateSubscription {
            subscription_uuid,
            title,
            url,
        },
    }
}

impl From<Removal> for ClientCommand {
    fn from(removal: Removal) -> Self {
        match removal {
            Removal::Subscription(subscription_uuid) => {
                Self::RemoveSubscription { subscription_uuid }
            }
            Removal::Profile(profile_uuid) => Self::RemoveProfile { profile_uuid },
        }
    }
}
