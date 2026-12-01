use std::net::SocketAddr;

use sysproxy::Sysproxy;
use vpn_domain::client::ClientError;
use windows_registry::{CURRENT_USER, Key, Value};
use zeroize::Zeroizing;

const INTERNET: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
const CONNECTIONS: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Internet Settings\Connections";
const JOURNAL: &str = r"Software\KobaProduction\Blazer\SystemProxy";
const BYPASS: &str = "<local>;localhost;127.*;[::1]";
const MANUAL_PROXY: u32 = 2;
const PROXY_PAC: u32 = 4;
const PROXY_AUTO_DETECT: u32 = 8;
const VALUES: [(&str, &str); 7] = [
    (INTERNET, "ProxyEnable"),
    (INTERNET, "ProxyServer"),
    (INTERNET, "ProxyOverride"),
    (INTERNET, "AutoConfigURL"),
    (INTERNET, "AutoDetect"),
    (CONNECTIONS, "DefaultConnectionSettings"),
    (CONNECTIONS, "SavedLegacySettings"),
];

#[derive(Clone, PartialEq)]
struct Snapshot([Option<Value>; 7]);
type SerializedSnapshot = [Option<(u32, Vec<u8>)>; 7];

pub(super) struct ProxyLease {
    address: SocketAddr,
    original: Snapshot,
    applied: Option<Snapshot>,
    restored: bool,
}

impl ProxyLease {
    pub(super) fn apply(address: SocketAddr) -> Result<Self, ClientError> {
        check_policy()?;
        recover()?;
        let original = Snapshot::read()?;
        original.notification()?;
        let mut lease = Self {
            address,
            original,
            applied: None,
            restored: false,
        };
        lease.save_journal()?;
        if let Err(error) = enable(address) {
            lease.restore()?;
            return Err(error);
        }
        lease.applied = Some(Snapshot::read()?);
        lease.save_journal()?;
        Ok(lease)
    }

    pub(super) fn restore(&mut self) -> Result<(), ClientError> {
        if self.restored {
            return Ok(());
        }
        self.restore_inner()
            .map_err(|_| ClientError::SystemProxyRestoreFailed)?;
        clear_journal()?;
        self.restored = true;
        Ok(())
    }

    fn save_journal(&self) -> Result<(), ClientError> {
        let journal = Journal {
            original: self.original.serialized(),
            applied: self.applied.as_ref().map(Snapshot::serialized),
            address: self.address,
        };
        let plain = Zeroizing::new(
            serde_json::to_vec(&journal).map_err(|_| ClientError::SystemProxyUnavailable)?,
        );
        let sealed = windows_dpapi::encrypt_data(
            &plain,
            windows_dpapi::Scope::User,
            Some(b"Blazer.SystemProxy"),
        )
        .map_err(|_| ClientError::SystemProxyUnavailable)?;
        CURRENT_USER
            .create(JOURNAL)
            .and_then(|key| key.set_value("Recovery", &Value::from(sealed.as_slice())))
            .map_err(|_| ClientError::SystemProxyUnavailable)
    }

    fn restore_inner(&self) -> Result<(), ClientError> {
        let current = Snapshot::read()?;
        let (desired, notify) =
            self.original
                .restore_plan(self.applied.as_ref(), &current, self.address)?;
        if !notify {
            return desired.write_changes(&current);
        }
        // The sysproxy setter writes the flat values as well as refreshing
        // WinINet. Use it only when no other writer changed the configuration.
        if Snapshot::read()? != current {
            return Err(ClientError::SystemProxyRestoreFailed);
        }
        let notification = desired.notification()?;
        desired.write()?;
        let notified = notification
            .set_system_proxy()
            .map_err(|_| ClientError::SystemProxyRestoreFailed);
        let restored = desired.write();
        notified.and(restored)
    }
}

impl Drop for ProxyLease {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

impl Snapshot {
    fn points_to(&self, address: SocketAddr) -> Result<bool, ClientError> {
        Ok(string_value(&self.0[1])? == address.to_string())
    }

    fn read() -> Result<Self, ClientError> {
        let mut values = std::array::from_fn(|_| None);
        for (index, (path, name)) in VALUES.iter().enumerate() {
            values[index] = read_value(path, name)?;
        }
        Ok(Self(values))
    }

    fn write(&self) -> Result<(), ClientError> {
        for ((path, name), value) in VALUES.iter().zip(&self.0) {
            let key = CURRENT_USER
                .create(path)
                .map_err(|_| ClientError::SystemProxyUnavailable)?;
            write_value(&key, name, value.as_ref())?;
        }
        Ok(())
    }

    fn write_changes(&self, observed: &Self) -> Result<(), ClientError> {
        // Keep ProxyServer as the ownership marker until the other writes finish.
        for index in [5, 6, 0, 2, 3, 4, 1] {
            let (path, name) = VALUES[index];
            let old = &observed.0[index];
            let new = &self.0[index];
            if old == new {
                continue;
            }
            if read_value(path, name)?.as_ref() != old.as_ref() {
                return Err(ClientError::SystemProxyRestoreFailed);
            }
            let key = CURRENT_USER
                .create(path)
                .map_err(|_| ClientError::SystemProxyUnavailable)?;
            write_value(&key, name, new.as_ref())?;
        }
        Ok(())
    }

    fn restore_plan(
        &self,
        applied: Option<&Self>,
        current: &Self,
        address: SocketAddr,
    ) -> Result<(Self, bool), ClientError> {
        let endpoint = address.to_string();
        let owns_server = current.points_to(address)?;
        let pending = self.pending_snapshot(&endpoint);
        let expected = applied.unwrap_or(&pending);
        let owns_partial_write = applied.is_none() && self.0[1] == current.0[1];
        let mut desired = current.clone();
        if owns_server || owns_partial_write {
            desired.restore_flat(self, expected, owns_server);
        }
        if owns_server {
            desired.adopt_replaced_connection(expected, current, &endpoint);
        }
        let overrides = ConnectionOverrides::from_changes(expected, current)?;
        let mut unchanged_connections = true;
        for index in 5..VALUES.len() {
            let (value, unchanged) = restore_connection(
                &self.0[index],
                &expected.0[index],
                &current.0[index],
                &desired,
                &endpoint,
                owns_server,
                &overrides,
            )?;
            desired.0[index] = value;
            unchanged_connections &= unchanged;
        }
        let unchanged_flat = current.0[..5] == expected.0[..5];
        let notify = owns_server && unchanged_flat && unchanged_connections && desired != *current;
        Ok((desired, notify))
    }

    fn restore_flat(&mut self, original: &Self, expected: &Self, owns_server: bool) {
        for (index, value) in self.0[..5].iter_mut().enumerate() {
            if (index == 1 && owns_server) || *value == expected.0[index] {
                *value = original.0[index].clone();
            }
        }
    }

    fn adopt_replaced_connection(&mut self, expected: &Self, current: &Self, endpoint: &str) {
        let Some(connection) = current.0[5]
            .as_ref()
            .and_then(|value| ConnectionSettings::parse(value))
        else {
            return;
        };
        let old_server = expected.0[5]
            .as_ref()
            .and_then(|value| ConnectionSettings::parse(value))
            .map(|connection| connection.values[0]);
        let server = connection.values[0];
        if server == endpoint.as_bytes()
            || Some(server) == old_server
            || (server.is_empty() && old_server.is_none())
        {
            return;
        }
        let Ok(server) = std::str::from_utf8(server) else {
            return;
        };
        self.0[1] = (!server.is_empty()).then(|| Value::from(server));
        if current.0[0] == expected.0[0] {
            let enabled = !server.is_empty() && connection.flags() & MANUAL_PROXY != 0;
            self.0[0] = Some(Value::from(u32::from(enabled)));
        }
        self.adopt_connection_strings(expected, current, &connection);
    }

    fn adopt_connection_strings(
        &mut self,
        expected: &Self,
        current: &Self,
        connection: &ConnectionSettings<'_>,
    ) {
        for (index, bytes) in [(2, connection.values[1]), (3, connection.values[2])] {
            if current.0[index] == expected.0[index]
                && let Ok(value) = std::str::from_utf8(bytes)
            {
                self.0[index] = (!value.is_empty()).then(|| Value::from(value));
            }
        }
        if current.0[4] == expected.0[4] {
            self.0[4] = Some(Value::from(u32::from(
                connection.flags() & PROXY_AUTO_DETECT != 0,
            )));
        }
    }

    fn pending_snapshot(&self, endpoint: &str) -> Self {
        let mut expected = self.clone();
        expected.0[..5].clone_from_slice(&[
            Some(Value::from(1u32)),
            Some(Value::from(endpoint)),
            Some(Value::from(BYPASS)),
            None,
            Some(Value::from(0u32)),
        ]);
        expected
    }

    fn manual_flag(&self) -> u32 {
        if enabled_value(&self.0[0]) {
            MANUAL_PROXY
        } else {
            0
        }
    }

    fn serialized(&self) -> SerializedSnapshot {
        std::array::from_fn(|index| {
            self.0[index]
                .as_ref()
                .map(|value| (value.ty().into(), value.to_vec()))
        })
    }

    fn from_serialized(values: SerializedSnapshot) -> Self {
        Self(values.map(|value| {
            value.map(|(ty, bytes)| {
                let mut value = Value::from(bytes.as_slice());
                value.set_ty(ty.into());
                value
            })
        }))
    }

    fn notification(&self) -> Result<Sysproxy, ClientError> {
        let enabled = self.0[0]
            .clone()
            .map(u32::try_from)
            .transpose()
            .map_err(|_| ClientError::SystemProxyUnavailable)?
            .unwrap_or(0)
            != 0;
        let server = string_value(&self.0[1])?;
        let (host, port) = notification_server(&server, enabled)?;
        Ok(Sysproxy {
            enable: enabled,
            host,
            port,
            bypass: string_value(&self.0[2])?,
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Journal {
    original: SerializedSnapshot,
    applied: Option<SerializedSnapshot>,
    address: SocketAddr,
}

pub(super) fn recover() -> Result<(), ClientError> {
    let Some(sealed) = read_value(JOURNAL, "Recovery")? else {
        return Ok(());
    };
    if sealed.len() > 128 * 1024 {
        return Err(ClientError::SystemProxyRestoreFailed);
    }
    let plain = Zeroizing::new(
        windows_dpapi::decrypt_data(
            &sealed,
            windows_dpapi::Scope::User,
            Some(b"Blazer.SystemProxy"),
        )
        .map_err(|_| ClientError::SystemProxyRestoreFailed)?,
    );
    let journal: Journal =
        serde_json::from_slice(&plain).map_err(|_| ClientError::SystemProxyRestoreFailed)?;
    let mut lease = ProxyLease {
        address: journal.address,
        original: Snapshot::from_serialized(journal.original),
        applied: journal.applied.map(Snapshot::from_serialized),
        restored: false,
    };
    lease.restore()
}

fn clear_journal() -> Result<(), ClientError> {
    let key = CURRENT_USER
        .create(JOURNAL)
        .map_err(|_| ClientError::SystemProxyRestoreFailed)?;
    write_value(&key, "Recovery", None).map_err(|_| ClientError::SystemProxyRestoreFailed)
}

fn notification_server(server: &str, enabled: bool) -> Result<(String, u16), ClientError> {
    if server.is_empty() && !enabled {
        return Ok(("127.0.0.1".into(), 9));
    }
    let (host, port) = server
        .rsplit_once(':')
        .ok_or(ClientError::SystemProxyUnavailable)?;
    let port = port
        .parse()
        .map_err(|_| ClientError::SystemProxyUnavailable)?;
    Ok((host.to_owned(), port))
}

fn string_value(value: &Option<Value>) -> Result<String, ClientError> {
    value
        .clone()
        .map(String::try_from)
        .transpose()
        .map_err(|_| ClientError::SystemProxyUnavailable)
        .map(Option::unwrap_or_default)
}

fn read_value(path: &str, name: &str) -> Result<Option<Value>, ClientError> {
    let key = match CURRENT_USER.open(path) {
        Ok(key) => key,
        Err(error) if error.code().0 as u32 == 0x80070002 => return Ok(None),
        Err(_) => return Err(ClientError::SystemProxyUnavailable),
    };
    match key.get_value(name) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code().0 as u32 == 0x80070002 => Ok(None),
        Err(_) => Err(ClientError::SystemProxyUnavailable),
    }
}

fn write_value(key: &Key, name: &str, value: Option<&Value>) -> Result<(), ClientError> {
    match value {
        Some(value) => key
            .set_value(name, value)
            .map_err(|_| ClientError::SystemProxyUnavailable),
        None => match key.remove_value(name) {
            Ok(()) => Ok(()),
            Err(error) if error.code().0 as u32 == 0x80070002 => Ok(()),
            Err(_) => Err(ClientError::SystemProxyUnavailable),
        },
    }
}

fn check_policy() -> Result<(), ClientError> {
    use windows_registry::LOCAL_MACHINE;
    let path = r"Software\Policies\Microsoft\Windows\CurrentVersion\Internet Settings";
    if LOCAL_MACHINE
        .open(path)
        .ok()
        .and_then(|key| key.get_u32("ProxySettingsPerUser").ok())
        == Some(0)
    {
        return Err(ClientError::SystemProxyUnavailable);
    }
    Ok(())
}

fn enable(address: SocketAddr) -> Result<(), ClientError> {
    let key = CURRENT_USER
        .create(INTERNET)
        .map_err(|_| ClientError::SystemProxyUnavailable)?;
    write_value(&key, "AutoConfigURL", None)?;
    key.set_u32("AutoDetect", 0)
        .map_err(|_| ClientError::SystemProxyUnavailable)?;
    configure_connection(address)?;
    Sysproxy {
        enable: true,
        host: address.ip().to_string(),
        port: address.port(),
        bypass: BYPASS.into(),
    }
    .set_system_proxy()
    .map_err(|_| ClientError::SystemProxyUnavailable)
}

fn configure_connection(address: SocketAddr) -> Result<(), ClientError> {
    let Some(value) = read_value(CONNECTIONS, "DefaultConnectionSettings")? else {
        return Ok(());
    };
    let bytes = connection_bytes(&value, &address.to_string())?;
    let key = CURRENT_USER
        .create(CONNECTIONS)
        .map_err(|_| ClientError::SystemProxyUnavailable)?;
    key.set_bytes("DefaultConnectionSettings", value.ty(), &bytes)
        .map_err(|_| ClientError::SystemProxyUnavailable)
}

fn connection_bytes(original: &[u8], server: &str) -> Result<Vec<u8>, ClientError> {
    let connection =
        ConnectionSettings::parse(original).ok_or(ClientError::SystemProxyUnavailable)?;
    Ok(connection.encode(3, [server.as_bytes(), BYPASS.as_bytes(), b""]))
}

fn restore_connection(
    original: &Option<Value>,
    expected: &Option<Value>,
    current: &Option<Value>,
    desired: &Snapshot,
    endpoint: &str,
    owns_server: bool,
    overrides: &ConnectionOverrides,
) -> Result<(Option<Value>, bool), ClientError> {
    let Some(value) = current else {
        return Ok((None, expected.is_none()));
    };
    let Some(settings) = ConnectionSettings::parse(value) else {
        return Ok((current.clone(), current == expected));
    };
    let unchanged = expected
        .as_ref()
        .and_then(|value| ConnectionSettings::parse(value))
        .is_some_and(|expected| settings.same_options(&expected));
    if settings.values[0] != endpoint.as_bytes() {
        return Ok((current.clone(), unchanged));
    }
    if owns_server && unchanged {
        return Ok((restore_original_connection(original, overrides), true));
    }
    let server = string_value(&desired.0[1])?;
    let manual = if owns_server {
        settings.flags() & MANUAL_PROXY
    } else {
        desired.manual_flag()
    };
    let flags = (settings.flags() & !MANUAL_PROXY) | if server.is_empty() { 0 } else { manual };
    let bytes = settings.encode(
        flags,
        [server.as_bytes(), settings.values[1], settings.values[2]],
    );
    let cleaned = connection_value_with_type(value, &bytes);
    if unchanged {
        return Ok((Some(overrides.apply(&cleaned)), false));
    }
    Ok((Some(cleaned), false))
}

fn restore_original_connection(
    original: &Option<Value>,
    overrides: &ConnectionOverrides,
) -> Option<Value> {
    original.as_ref().map(|value| overrides.apply(value))
}

#[derive(Default)]
struct ConnectionOverrides {
    manual: Option<bool>,
    bypass: Option<String>,
    pac: Option<String>,
    auto_detect: Option<bool>,
}

impl ConnectionOverrides {
    fn from_changes(expected: &Snapshot, current: &Snapshot) -> Result<Self, ClientError> {
        let changed = |index: usize| current.0[index] != expected.0[index];
        Ok(Self {
            manual: changed(0).then(|| enabled_value(&current.0[0])),
            bypass: changed(2)
                .then(|| string_value(&current.0[2]))
                .transpose()?,
            pac: changed(3)
                .then(|| string_value(&current.0[3]))
                .transpose()?,
            auto_detect: changed(4).then(|| enabled_value(&current.0[4])),
        })
    }

    fn apply(&self, value: &Value) -> Value {
        let Some(settings) = ConnectionSettings::parse(value) else {
            return value.clone();
        };
        let mut values = settings.values;
        if let Some(bypass) = &self.bypass {
            values[1] = bypass.as_bytes();
        }
        if let Some(pac) = &self.pac {
            values[2] = pac.as_bytes();
        }
        let manual = self.manual.map(|enabled| enabled && !values[0].is_empty());
        let flags = override_flag(settings.flags(), MANUAL_PROXY, manual);
        let flags = override_flag(
            flags,
            PROXY_PAC,
            self.pac.as_ref().map(|pac| !pac.is_empty()),
        );
        let flags = override_flag(flags, PROXY_AUTO_DETECT, self.auto_detect);
        connection_value_with_type(value, &settings.encode(flags, values))
    }
}

fn override_flag(flags: u32, bit: u32, value: Option<bool>) -> u32 {
    match value {
        Some(true) => flags | bit,
        Some(false) => flags & !bit,
        None => flags,
    }
}

fn enabled_value(value: &Option<Value>) -> bool {
    value
        .clone()
        .and_then(|value| u32::try_from(value).ok())
        .is_some_and(|value| value != 0)
}

fn connection_value_with_type(original: &Value, bytes: &[u8]) -> Value {
    let mut value = Value::from(bytes);
    value.set_ty(original.ty());
    value
}

struct ConnectionSettings<'a> {
    header: &'a [u8],
    values: [&'a [u8]; 3],
    tail: &'a [u8],
}

impl<'a> ConnectionSettings<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        let (header, mut tail) = bytes.split_at_checked(12)?;
        let mut values = [b"".as_slice(); 3];
        for value in &mut values {
            let (length, rest) = tail.split_at_checked(4)?;
            (*value, tail) =
                rest.split_at_checked(u32::from_le_bytes(length.try_into().ok()?) as usize)?;
        }
        Some(Self {
            header,
            values,
            tail,
        })
    }

    fn flags(&self) -> u32 {
        u32::from_le_bytes([
            self.header[8],
            self.header[9],
            self.header[10],
            self.header[11],
        ])
    }

    fn same_options(&self, other: &Self) -> bool {
        // WinINet can increment the counter without changing any settings.
        self.header[..4] == other.header[..4]
            && self.flags() == other.flags()
            && self.values == other.values
    }

    fn encode(&self, flags: u32, values: [&[u8]; 3]) -> Vec<u8> {
        let mut bytes = self.header.to_vec();
        bytes[8..12].copy_from_slice(&flags.to_le_bytes());
        for value in values {
            bytes.extend_from_slice(&(value.len() as u32).to_le_bytes());
            bytes.extend_from_slice(value);
        }
        bytes.extend_from_slice(self.tail);
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_preserves_protocol_specific_and_ipv6_servers() {
        for server in [
            "http=proxy.example:3128;https=secure.example:8443",
            "[::1]:1080",
            "proxy.example:8080",
        ] {
            let (host, port) = notification_server(server, true).unwrap();
            assert_eq!(format!("{host}:{port}"), server);
        }
    }

    #[test]
    fn malformed_original_proxy_is_rejected_without_mutation() {
        for server in ["invalid", "proxy:abc", "proxy:99999", ""] {
            assert_eq!(
                notification_server(server, true),
                Err(ClientError::SystemProxyUnavailable)
            );
        }
    }

    #[test]
    fn replacing_the_proxy_releases_ownership_without_disabling_it() {
        let address = "127.0.0.1:1080".parse().unwrap();
        let original = Snapshot(std::array::from_fn(|_| None));
        let mut applied = original.clone();
        applied.0[0] = Some(Value::from(1u32));
        applied.0[1] = Some(Value::from("127.0.0.1:1080"));
        let mut changed = applied.clone();
        changed.0[1] = Some(Value::from("new.example:8080"));
        assert!(applied.points_to(address).unwrap());
        assert!(!changed.points_to(address).unwrap());
    }

    #[test]
    fn disabling_the_proxy_in_windows_keeps_ownership_until_its_address_is_removed() {
        let address: SocketAddr = "127.0.0.1:1080".parse().unwrap();
        let mut original = Snapshot(std::array::from_fn(|_| None));
        original.0[0] = Some(Value::from(0u32));
        let mut applied = original.clone();
        applied.0[0] = Some(Value::from(1u32));
        applied.0[1] = Some(Value::from(address.to_string().as_str()));
        applied.0[2] = Some(Value::from("<local>"));
        let mut changed = applied.clone();
        changed.0[0] = Some(Value::from(0u32));
        assert!(changed.points_to(address).unwrap());
        let (desired, notify) = original
            .restore_plan(Some(&applied), &changed, address)
            .unwrap();
        assert_eq!(desired.0, original.0);
        assert!(!notify);
    }

    #[test]
    fn takeover_keeps_foreign_settings_and_replaces_only_the_stale_connection_address() {
        let address: SocketAddr = "127.0.0.1:1080".parse().unwrap();
        let original = Snapshot(std::array::from_fn(|_| None));
        let mut applied = original.pending_snapshot("127.0.0.1:1080");
        applied.0[5] = Some(connection_value(b"127.0.0.1:1080", b"", b""));
        let mut current = applied.clone();
        current.0[1] = Some(Value::from("new.example:8080"));
        current.0[2] = Some(Value::from("new-bypass"));
        current.0[6] = Some(connection_value(b"new.example:8080", b"new-bypass", b"pac"));

        for expected in [Some(&applied), None] {
            let (desired, notify) = original.restore_plan(expected, &current, address).unwrap();
            assert_eq!(desired.0[..5], current.0[..5]);
            assert_eq!(desired.0[6], current.0[6]);
            let connection = ConnectionSettings::parse(desired.0[5].as_ref().unwrap()).unwrap();
            assert_eq!(connection.values[0], b"new.example:8080");
            assert_eq!(connection.flags() & MANUAL_PROXY, MANUAL_PROXY);
            assert!(!notify);
        }
    }

    #[test]
    fn explicitly_disabling_proxy_does_not_reenable_the_previous_proxy() {
        let address = "127.0.0.1:1080".parse().unwrap();
        let mut original = Snapshot(std::array::from_fn(|_| None));
        original.0[0] = Some(Value::from(1u32));
        original.0[1] = Some(Value::from("old.example:8080"));
        original.0[5] = Some(connection_value(b"old.example:8080", b"", b""));
        let mut applied = original.pending_snapshot("127.0.0.1:1080");
        applied.0[5] = Some(connection_value(b"127.0.0.1:1080", b"", b""));
        let mut current = applied.clone();
        current.0[0] = Some(Value::from(0u32));

        let (desired, notify) = original
            .restore_plan(Some(&applied), &current, address)
            .unwrap();
        assert_eq!(desired.0[0], current.0[0]);
        assert_eq!(desired.0[1], original.0[1]);
        let connection = ConnectionSettings::parse(desired.0[5].as_ref().unwrap()).unwrap();
        assert_eq!(connection.flags() & MANUAL_PROXY, 0);
        assert!(!notify);
    }

    #[test]
    fn external_pac_bypass_and_connection_changes_survive_restore() {
        let address: SocketAddr = "127.0.0.1:1080".parse().unwrap();
        let original = Snapshot(std::array::from_fn(|_| None));
        let mut applied = original.pending_snapshot("127.0.0.1:1080");
        applied.0[5] = Some(connection_value(b"127.0.0.1:1080", b"", b""));
        applied.0[6] = applied.0[5].clone();
        let mut current = applied.clone();
        current.0[2] = Some(Value::from("new-bypass"));
        current.0[3] = Some(Value::from("https://new.example/proxy.pac"));
        current.0[5] = Some(connection_value(b"127.0.0.1:1080", b"new-bypass", b"pac"));
        current.0[6] = Some(connection_value(b"new.example:8080", b"new-bypass", b"pac"));

        let (desired, notify) = original
            .restore_plan(Some(&applied), &current, address)
            .unwrap();
        assert_eq!(desired.0[1], None);
        assert_eq!(desired.0[2..4], current.0[2..4]);
        assert_eq!(desired.0[6], current.0[6]);
        let connection = ConnectionSettings::parse(desired.0[5].as_ref().unwrap()).unwrap();
        assert_eq!(connection.values, [b"".as_slice(), b"new-bypass", b"pac"]);
        assert_eq!(connection.flags() & MANUAL_PROXY, 0);
        assert!(!notify);
    }

    #[test]
    fn new_default_connection_takes_over_the_flat_blazecore_address() {
        let address = "127.0.0.1:1080".parse().unwrap();
        let original = Snapshot(std::array::from_fn(|_| None));
        let mut applied = original.pending_snapshot("127.0.0.1:1080");
        applied.0[5] = Some(connection_value(b"127.0.0.1:1080", b"", b""));
        let mut current = applied.clone();
        current.0[5] = Some(connection_value(b"new.example:8080", b"new-bypass", b""));
        let (desired, notify) = original
            .restore_plan(Some(&applied), &current, address)
            .unwrap();
        assert_eq!(desired.0[1], Some(Value::from("new.example:8080")));
        assert_eq!(desired.0[2], Some(Value::from("new-bypass")));
        assert_eq!(desired.0[5], current.0[5]);
        assert!(!notify);
    }

    #[test]
    fn pending_restore_keeps_a_new_pac_during_partial_activation() {
        let address = "127.0.0.1:1080".parse().unwrap();
        let mut original = Snapshot(std::array::from_fn(|_| None));
        original.0[0] = Some(Value::from(0u32));
        original.0[1] = Some(Value::from("older.example:1080"));
        let mut current = original.clone();
        current.0[0] = Some(Value::from(1u32));
        current.0[3] = Some(Value::from("https://new.example/proxy.pac"));
        let (desired, notify) = original.restore_plan(None, &current, address).unwrap();
        assert_eq!(desired.0[..3], original.0[..3]);
        assert_eq!(desired.0[3], current.0[3]);
        assert!(!notify);
    }

    #[test]
    fn new_flat_automatic_settings_are_kept_in_the_wininet_connection() {
        let address = "127.0.0.1:1080".parse().unwrap();
        let mut original = Snapshot(std::array::from_fn(|_| None));
        original.0[5] = Some(connection_value(b"old.example:8080", b"old-bypass", b""));
        let mut applied = original.pending_snapshot("127.0.0.1:1080");
        applied.0[5] = Some(connection_value(b"127.0.0.1:1080", b"", b""));
        let mut current = applied.clone();
        current.0[2] = Some(Value::from("new-bypass"));
        current.0[3] = Some(Value::from("https://new.example/proxy.pac"));
        current.0[4] = Some(Value::from(1u32));

        let (desired, notify) = original
            .restore_plan(Some(&applied), &current, address)
            .unwrap();
        let connection = ConnectionSettings::parse(desired.0[5].as_ref().unwrap()).unwrap();
        assert_eq!(connection.values[1], b"new-bypass");
        assert_eq!(connection.values[2], b"https://new.example/proxy.pac");
        assert_eq!(connection.flags() & 12, 12);
        assert!(!notify);
    }

    fn connection_value(server: &[u8], bypass: &[u8], pac: &[u8]) -> Value {
        let settings = ConnectionSettings {
            header: &[0; 12],
            values: [b""; 3],
            tail: &[],
        };
        let bytes = settings.encode(3, [server, bypass, pac]);
        Value::from(bytes.as_slice())
    }

    #[test]
    fn recovery_preserves_raw_types_absence_and_connection_blobs() {
        let mut snapshot = Snapshot(std::array::from_fn(|_| None));
        snapshot.0[0] = Some(Value::from(0u32));
        snapshot.0[1] = Some(Value::from("http=host:3128;https=host:8443"));
        snapshot.0[5] = Some(Value::from([0u8, 255, 1, 2].as_slice()));
        let recovered = Snapshot::from_serialized(snapshot.serialized());
        assert_eq!(recovered.0, snapshot.0);
    }
}
