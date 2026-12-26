use super::*;

impl StoredProfile {
    pub(super) fn from_profile(value: &CatalogProfile) -> Self {
        let profile = &value.profile;
        Self {
            profile_uuid: profile.profile_uuid.clone(),
            subscription_uuid: value.subscription_uuid.clone(),
            name: profile.name.clone(),
            source: profile
                .source
                .as_ref()
                .map(|source| source.expose().to_owned()),
            host: profile.host.clone(),
            port: profile.port,
            protocol: ProtocolDto::from_protocol(&profile.protocol),
            transport: TransportDto::from_transport(&profile.transport),
            security: SecurityDto::from_security(&profile.security),
        }
    }

    pub(super) fn into_profile(self) -> Result<CatalogProfile, ClientError> {
        let mut restored = CatalogProfile {
            subscription_uuid: self.subscription_uuid,
            profile: ProxyProfile {
                profile_uuid: self.profile_uuid,
                name: self.name,
                source: self.source.map(Secret::new),
                host: self.host,
                port: self.port,
                protocol: self.protocol.into_protocol()?,
                transport: self.transport.into_transport()?,
                security: self.security.into_security()?,
            },
        };
        crate::native_profile::set_wireguard_editor_source(&mut restored.profile)
            .map_err(|_| ClientError::StorageCorrupt)?;
        Ok(restored)
    }
}

use vpn_domain::client::XhttpMode;

// A stored field has one representation in each direction. Decoding validates
// values before they can become part of a runnable profile.
trait StoredField<T>: Sized {
    fn store(value: &T) -> Self;
    fn load(self) -> Result<T, ClientError>;
}

impl<T: Clone> StoredField<T> for T {
    fn store(value: &T) -> Self {
        value.clone()
    }
    fn load(self) -> Result<T, ClientError> {
        Ok(self)
    }
}

impl StoredField<Secret> for String {
    fn store(value: &Secret) -> Self {
        value.expose().to_owned()
    }
    fn load(self) -> Result<Secret, ClientError> {
        Ok(Secret::new(self))
    }
}
impl StoredField<Option<Secret>> for Option<String> {
    fn store(value: &Option<Secret>) -> Self {
        value.as_ref().map(String::store)
    }
    fn load(self) -> Result<Option<Secret>, ClientError> {
        Ok(self.map(Secret::new))
    }
}
impl StoredField<XhttpMode> for String {
    fn store(value: &XhttpMode) -> Self {
        value.name().to_owned()
    }
    fn load(self) -> Result<XhttpMode, ClientError> {
        self.parse().map_err(|_| ClientError::StorageCorrupt)
    }
}
impl StoredField<XhttpMetadata> for Option<XhttpMetadataDto> {
    fn store(value: &XhttpMetadata) -> Self {
        XhttpMetadataDto::from_metadata(value)
    }
    fn load(self) -> Result<XhttpMetadata, ClientError> {
        Ok(self
            .map(XhttpMetadataDto::into_metadata)
            .transpose()?
            .unwrap_or_default())
    }
}
impl StoredField<XhttpPacketOptions> for Option<XhttpPacketDto> {
    fn store(value: &XhttpPacketOptions) -> Self {
        XhttpPacketDto::from_options(value)
    }
    fn load(self) -> Result<XhttpPacketOptions, ClientError> {
        Ok(self
            .map(XhttpPacketDto::into_options)
            .transpose()?
            .unwrap_or_default())
    }
}
impl StoredField<Option<WebSocketEarlyData>> for Option<WebSocketEarlyDataDto> {
    fn store(value: &Option<WebSocketEarlyData>) -> Self {
        value.as_ref().map(|data| WebSocketEarlyDataDto {
            max_bytes: data.max_bytes,
            header_name: data.header_name.clone(),
        })
    }
    fn load(self) -> Result<Option<WebSocketEarlyData>, ClientError> {
        Ok(self.map(|data| WebSocketEarlyData {
            max_bytes: data.max_bytes,
            header_name: data.header_name,
        }))
    }
}
impl StoredField<AlpnProtocols> for Vec<String> {
    fn store(value: &AlpnProtocols) -> Self {
        value.as_slice().to_vec()
    }
    fn load(self) -> Result<AlpnProtocols, ClientError> {
        AlpnProtocols::new(self).map_err(|_| ClientError::StorageCorrupt)
    }
}
impl StoredField<Option<TlsFingerprint>> for Option<String> {
    fn store(value: &Option<TlsFingerprint>) -> Self {
        value.as_ref().map(|v| v.name().to_owned())
    }
    fn load(self) -> Result<Option<TlsFingerprint>, ClientError> {
        self.as_deref()
            .map(TlsFingerprint::parse)
            .transpose()
            .map_err(|_| ClientError::StorageCorrupt)
    }
}

// List mirrored variant fields once, including the fields which carry secrets.
macro_rules! profile_mapping {
    ($dto:ident, $model:ident, $encode:ident, $decode:ident,
    { $($save:pat => $stored:expr,)* },
    { $($read:pat => $restored:expr,)* },
    $($variant:ident $( { $($field:ident),+ } )?),+ $(,)?) => {
        impl $dto {
            pub(super) fn $encode(value: &$model) -> Self {
                match value {
                    $($save => $stored,)*
                    $($model::$variant $( { $($field),+ } )? =>
                        Self::$variant $( { $($field: StoredField::store($field)),+ } )?,)+
                }
            }
            pub(super) fn $decode(self) -> Result<$model, ClientError> {
                Ok(match self {
                    $($read => $restored,)*
                    $(Self::$variant $( { $($field),+ } )? =>
                        $model::$variant $( { $($field: StoredField::load($field)?),+ } )?,)+
                })
            }
        }
    };
}

profile_mapping! {
    TransportDto, ProxyTransport, from_transport, into_transport, {}, {},
    Tcp, Udp,
    WebSocket { path, host, early_data },
    Xhttp { path, host, mode, metadata, packet },
    Quic { certificate_sha256 },
}
profile_mapping! {
    SecurityDto, ProxySecurity, from_security, into_security, {}, {},
    None,
    Tls { server_name, allow_insecure, alpn, fingerprint },
    Reality { server_name, public_key, short_id, fingerprint },
}
profile_mapping! {
    ProtocolDto, ProxyProtocol, from_protocol, into_protocol,
    {
        ProxyProtocol::Graph(graph) => Self::Graph {
            graph: Box::new(GraphDto::from_graph(graph)),
        },
        ProxyProtocol::Native(proxy) => Self::Native {
            settings: proxy.settings.expose().to_owned(),
            dns_servers: proxy.dns_servers.clone(),
        },
    },
    {
        Self::Graph { graph } => ProxyProtocol::Graph(Box::new(graph.into_graph()?)),
        Self::Native {
            settings,
            dns_servers,
        } => ProxyProtocol::Native(crate::native_profile::restore(&settings, dns_servers)?),
    },
    Socks5 { username, password },
    Http { username, password },
    Vless { user_uuid, vision, encryption },
    Vmess { user_uuid, cipher },
    Trojan { password },
    Hysteria2 { password, salamander_password, udp_enabled },
    Shadowsocks { cipher, password },
}
