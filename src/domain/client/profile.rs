use super::{ClientError, ProxyGraph, Secret, XhttpMetadata, XhttpPacketOptions};
use std::num::NonZeroU16;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyProtocol {
    Graph(Box<ProxyGraph>),
    Native(NativeProxy),
    Socks5 {
        username: Option<Secret>,
        password: Option<Secret>,
    },
    Http {
        username: Option<Secret>,
        password: Option<Secret>,
    },
    Vless {
        user_uuid: Secret,
        vision: bool,
        encryption: Option<Secret>,
    },
    Vmess {
        user_uuid: Secret,
        cipher: String,
    },
    Trojan {
        password: Secret,
    },
    Hysteria2 {
        password: Secret,
        salamander_password: Option<Secret>,
        udp_enabled: bool,
    },
    Shadowsocks {
        cipher: String,
        password: Secret,
    },
}

impl ProxyProtocol {
    pub fn is_wireguard(&self) -> bool {
        matches!(
            self,
            Self::Native(NativeProxy {
                kind: NativeProxyKind::WireGuard | NativeProxyKind::AmneziaWg,
                ..
            })
        )
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Graph(_) => "Xray graph",
            Self::Native(proxy) => proxy.kind.name(),
            Self::Socks5 { .. } => "SOCKS5",
            Self::Http { .. } => "HTTP",
            Self::Vless { .. } => "VLESS",
            Self::Vmess { .. } => "VMess",
            Self::Trojan { .. } => "Trojan",
            Self::Hysteria2 { .. } => "Hysteria2",
            Self::Shadowsocks { .. } => "Shadowsocks",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeProxy {
    pub kind: NativeProxyKind,
    pub settings: Secret,
    pub dns_servers: Vec<std::net::IpAddr>,
}

macro_rules! native_kinds {
    ($($kind:ident => $name:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum NativeProxyKind { $($kind),+ }

        impl NativeProxyKind {
            pub const fn name(self) -> &'static str {
                match self { $(Self::$kind => $name),+ }
            }
        }
    };
}

native_kinds! {
    WireGuard => "WireGuard",
    AmneziaWg => "AmneziaWG",
    Hysteria2 => "Hysteria2",
    Tuic => "TUIC",
    Http => "HTTP",
    Socks5 => "SOCKS5",
    Shadowsocks => "Shadowsocks",
    Snell => "Snell",
    Vless => "VLESS",
    Vmess => "VMess",
    Trojan => "Trojan",
    AnyTls => "AnyTLS",
    NaiveProxy => "NaiveProxy",
    PortForward => "Port forward",
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyTransport {
    Tcp,
    Udp,
    WebSocket {
        path: String,
        host: Option<String>,
        early_data: Option<WebSocketEarlyData>,
    },
    Xhttp {
        path: String,
        host: Option<String>,
        mode: XhttpMode,
        metadata: XhttpMetadata,
        packet: XhttpPacketOptions,
    },
    Quic {
        certificate_sha256: Option<String>,
    },
}

impl ProxyTransport {
    pub const fn has_tcp_endpoint(&self) -> bool {
        !matches!(self, Self::Udp | Self::Quic { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebSocketEarlyData {
    pub max_bytes: NonZeroU16,
    pub header_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XhttpMode {
    Auto,
    PacketUp,
    StreamUp,
    StreamOne,
}

impl XhttpMode {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::PacketUp => "packet-up",
            Self::StreamUp => "stream-up",
            Self::StreamOne => "stream-one",
        }
    }
}

impl std::str::FromStr for XhttpMode {
    type Err = ClientError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "auto" => Ok(Self::Auto),
            "packet-up" => Ok(Self::PacketUp),
            "stream-up" => Ok(Self::StreamUp),
            "stream-one" => Ok(Self::StreamOne),
            _ => Err(ClientError::UnsupportedFeature),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxySecurity {
    None,
    Tls {
        server_name: String,
        allow_insecure: bool,
        alpn: AlpnProtocols,
        fingerprint: Option<TlsFingerprint>,
    },
    Reality {
        server_name: String,
        public_key: String,
        short_id: String,
        fingerprint: Option<TlsFingerprint>,
    },
}

impl ProxySecurity {
    pub fn fingerprint(&self) -> Option<&TlsFingerprint> {
        match self {
            Self::Tls { fingerprint, .. } | Self::Reality { fingerprint, .. } => {
                fingerprint.as_ref()
            }
            Self::None => None,
        }
    }
}

/// An opaque TLS fingerprint identifier. The connection adapter checks support.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsFingerprint(Arc<str>);

impl TlsFingerprint {
    pub fn parse(identifier: &str) -> Result<Self, ClientError> {
        if identifier.is_empty()
            || identifier.len() > 64
            || !identifier.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
            })
        {
            return Err(ClientError::InvalidInput);
        }
        Ok(Self(Arc::from(identifier)))
    }

    pub fn name(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AlpnProtocols(Vec<String>);

impl AlpnProtocols {
    pub fn new(protocols: Vec<String>) -> Result<Self, ClientError> {
        // TLS ALPN names have a one-byte length within a two-byte length-prefixed list.
        let encoded_len = protocols.iter().try_fold(2usize, |total, protocol| {
            if !(1..=usize::from(u8::MAX)).contains(&protocol.len()) {
                return Err(ClientError::InvalidInput);
            }
            Ok(total + 1 + protocol.len())
        })?;
        if encoded_len > usize::from(u16::MAX) {
            return Err(ClientError::InvalidInput);
        }
        Ok(Self(protocols))
    }

    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyProfile {
    pub profile_uuid: String,
    pub name: String,
    pub source: Option<Secret>,
    pub host: String,
    pub port: u16,
    pub protocol: ProxyProtocol,
    pub transport: ProxyTransport,
    pub security: ProxySecurity,
}

impl ProxyProfile {
    pub fn same_identity(&self, other: &Self) -> bool {
        self.name == other.name
            && self.host == other.host
            && self.port == other.port
            && self.protocol.name() == other.protocol.name()
    }

    pub fn same_connection_settings(&self, other: &Self) -> bool {
        self.protocol == other.protocol
            && self.transport == other.transport
            && self.security == other.security
    }
}
