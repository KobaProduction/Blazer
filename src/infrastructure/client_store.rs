use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use vpn_application::client::StateStorePort;
use vpn_domain::client::{
    AlpnProtocols, Catalog, CatalogProfile, ClientError, ClientSettings, ConnectionMode, Language,
    ProfileUnavailableReason, ProxyProfile, ProxyProtocol, ProxySecurity, ProxyTransport, Secret,
    Subscription, TelemetryMode, TelemetrySettings, TlsFingerprint, UnavailableProfile,
    WebSocketEarlyData, XhttpMetadata, XhttpPacketOptions, XhttpPacketRange,
    validate_subscription_user_agent,
};
use vpn_domain::routing::{
    DnsPolicy, RouteAction, RouteRule, RouteTarget, RoutingAssignment, RoutingCatalog,
    RoutingInput, RoutingProfile,
};
use zeroize::Zeroizing;

use crate::provider_store::StoredProviderState;

mod probe;
use probe::ProbeSettingsDto;
mod graph;
use graph::GraphDto;

const HEADER: &[u8] = b"VPNC01\0";
pub(crate) const MAX_CATALOG_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENCRYPTED_BYTES: usize = MAX_CATALOG_BYTES + 65536;
const SUBSCRIPTION_DEVICE_ID_FILE: &str = "subscription-device-id";

#[cfg(target_os = "android")]
mod android_lock;
#[cfg(any(target_os = "linux", target_vendor = "apple"))]
pub mod sealing;
#[cfg(target_os = "android")]
use android_lock::CatalogLock;

#[cfg(not(target_os = "android"))]
type CatalogLock = fs::File;

mod storage;
pub(crate) use storage::subscription_device_id;
pub use storage::{CatalogProtection, SealedCatalogStore, UserSecretProtection};
#[derive(Default)]
struct CatalogBuffer {
    bytes: Zeroizing<Vec<u8>>,
    exceeded_limit: bool,
}

impl CatalogBuffer {
    fn error(&self) -> ClientError {
        if self.exceeded_limit {
            ClientError::PayloadTooLarge
        } else {
            ClientError::StorageWrite
        }
    }
}

impl Write for CatalogBuffer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let length = self.bytes.len() + data.len();
        if length > MAX_CATALOG_BYTES {
            self.exceeded_limit = true;
            return Err(io::Error::other("catalog size limit exceeded"));
        }
        let capacity = self.bytes.capacity();
        if length > capacity {
            let next = length.max(capacity * 2).min(MAX_CATALOG_BYTES);
            let mut larger = Zeroizing::new(Vec::with_capacity(next));
            larger.extend_from_slice(&self.bytes);
            self.bytes = larger;
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write_encrypted(path: &Path, ciphertext: &[u8]) -> Result<(), ClientError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| ClientError::StorageWrite)?;
    file.write_all(HEADER)
        .and_then(|()| file.write_all(ciphertext))
        .and_then(|()| file.sync_all())
        .map_err(|_| ClientError::StorageWrite)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredCatalog {
    version: u32,
    subscriptions: Vec<StoredSubscription>,
    profiles: Vec<StoredProfile>,
    selected_profile_uuid: Option<String>,
    language: String,
    local_proxy_port: u16,
    #[serde(default)]
    connection_mode: ModeDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    send_subscription_hwid: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subscription_user_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    telemetry: Option<TelemetrySettingsDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    probe: Option<ProbeSettingsDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    routing: Option<RoutingCatalogDto>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TelemetrySettingsDto {
    mode: TelemetryModeDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bearer_token: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TelemetryModeDto {
    Default,
    Disabled,
    Manual,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoutingCatalogDto {
    #[serde(default)]
    options: NetworkOptionsDto,
    providers: BTreeMap<String, RoutingProfileDto>,
    profiles: Vec<RoutingProfileDto>,
    default_profile_uuid: Option<String>,
    assignments: BTreeMap<String, RoutingAssignmentDto>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkOptionsDto {
    local_profile: Option<String>,
    enabled: bool,
    priority: bool,
    override_blocks: bool,
    replace_provider: bool,
    close_on_switch: bool,
    drain_direct: bool,
}
impl Default for NetworkOptionsDto {
    fn default() -> Self {
        Self::from(&vpn_domain::routing::NetworkOptions::default())
    }
}
impl From<&vpn_domain::routing::NetworkOptions> for NetworkOptionsDto {
    fn from(o: &vpn_domain::routing::NetworkOptions) -> Self {
        Self {
            local_profile: o.local_profile.clone(),
            enabled: o.enabled,
            priority: o.priority,
            override_blocks: o.override_blocks,
            replace_provider: o.replace_provider,
            close_on_switch: o.close_on_switch,
            drain_direct: o.drain_direct,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoutingProfileDto {
    anti_dpi: String,
    uuid: String,
    revision: u64,
    title: String,
    rules: Vec<RouteRuleDto>,
    dns: DnsPolicyDto,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoutingAssignmentDto {
    anti_dpi_source: Option<String>,
    profile_uuid: Option<String>,
    enabled: bool,
    ignore_provider: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteRuleDto {
    target: RouteTargetDto,
    action: RouteActionDto,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum RouteTargetDto {
    Domain(String),
    DomainSuffix(String),
    Cidr(String),
    Predicate(String),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RouteActionDto {
    Proxy,
    Direct,
    Block,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum DnsPolicyDto {
    Automatic,
    System,
    Bootstrap {
        endpoint: SocketAddr,
        path: String,
    },
    Tcp {
        endpoint: SocketAddr,
    },
    Tls {
        endpoint: SocketAddr,
        server_name: String,
    },
    Https {
        endpoint: SocketAddr,
        server_name: String,
        path: String,
    },
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ModeDto {
    #[default]
    LocalProxy,
    SystemProxy,
    Tun,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredSubscription {
    subscription_uuid: String,
    title: String,
    #[serde(default)]
    auto_title: bool,
    url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<StoredProviderState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unavailable_profiles: Vec<StoredUnavailableProfile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredUnavailableProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    probe: Option<StoredUnavailableProbe>,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    protocol: Option<String>,
    reason: UnavailableReasonDto,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredUnavailableProbe {
    uuid: String,
    host: String,
    port: u16,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum UnavailableReasonDto {
    Unsupported,
    UnsupportedXhttpUploadMethod,
    Invalid,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredProfile {
    profile_uuid: String,
    subscription_uuid: Option<String>,
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    host: String,
    port: u16,
    protocol: ProtocolDto,
    transport: TransportDto,
    security: SecurityDto,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ProtocolDto {
    Graph {
        graph: Box<GraphDto>,
    },
    Native {
        settings: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        dns_servers: Vec<std::net::IpAddr>,
    },
    Socks5 {
        username: Option<String>,
        password: Option<String>,
    },
    Http {
        username: Option<String>,
        password: Option<String>,
    },
    Vless {
        user_uuid: String,
        vision: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        encryption: Option<String>,
    },
    Vmess {
        user_uuid: String,
        cipher: String,
    },
    Trojan {
        password: String,
    },
    Hysteria2 {
        password: String,
        salamander_password: Option<String>,
        udp_enabled: bool,
    },
    Shadowsocks {
        cipher: String,
        password: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum TransportDto {
    Tcp,
    Udp,
    WebSocket {
        path: String,
        host: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        early_data: Option<WebSocketEarlyDataDto>,
    },
    Xhttp {
        path: String,
        host: Option<String>,
        mode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<XhttpMetadataDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        packet: Option<XhttpPacketDto>,
    },
    Quic {
        certificate_sha256: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct XhttpPacketDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_post_bytes: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    min_post_interval_ms: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    wire: serde_json::Map<String, serde_json::Value>,
}

impl XhttpPacketDto {
    fn from_options(options: &XhttpPacketOptions) -> Option<Self> {
        (options != &XhttpPacketOptions::default()).then(|| Self {
            max_post_bytes: options.max_post_bytes.map(XhttpPacketRange::bounds),
            min_post_interval_ms: options.min_post_interval_ms.map(XhttpPacketRange::bounds),
            wire: crate::xhttp_wire::render(&options.wire),
        })
    }

    fn into_options(self) -> Result<XhttpPacketOptions, ClientError> {
        let range =
            |(min, max)| XhttpPacketRange::new(min, max).map_err(|_| ClientError::StorageCorrupt);
        Ok(XhttpPacketOptions {
            max_post_bytes: self.max_post_bytes.map(range).transpose()?,
            min_post_interval_ms: self.min_post_interval_ms.map(range).transpose()?,
            wire: crate::xhttp_wire::restore(&self.wire)?,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct XhttpMetadataDto {
    session_id_placement: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_id_key: Option<String>,
    seq_placement: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seq_key: Option<String>,
}

impl XhttpMetadataDto {
    fn from_metadata(value: &XhttpMetadata) -> Option<Self> {
        (value != &XhttpMetadata::default()).then(|| Self {
            session_id_placement: value.session_id_placement.name().to_owned(),
            session_id_key: value.session_id_key.clone(),
            seq_placement: value.seq_placement.name().to_owned(),
            seq_key: value.seq_key.clone(),
        })
    }

    fn into_metadata(self) -> Result<XhttpMetadata, ClientError> {
        let value = XhttpMetadata {
            session_id_placement: self
                .session_id_placement
                .parse()
                .map_err(|_| ClientError::StorageCorrupt)?,
            session_id_key: self.session_id_key,
            seq_placement: self
                .seq_placement
                .parse()
                .map_err(|_| ClientError::StorageCorrupt)?,
            seq_key: self.seq_key,
        };
        value.validate().map_err(|_| ClientError::StorageCorrupt)?;
        Ok(value)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WebSocketEarlyDataDto {
    max_bytes: NonZeroU16,
    header_name: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum SecurityDto {
    None,
    Tls {
        server_name: String,
        allow_insecure: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        alpn: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fingerprint: Option<String>,
    },
    Reality {
        server_name: String,
        public_key: String,
        short_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fingerprint: Option<String>,
    },
}

mod catalog;
#[cfg(test)]
mod compatibility_tests;
mod profile;
mod routing;
mod subscription;
