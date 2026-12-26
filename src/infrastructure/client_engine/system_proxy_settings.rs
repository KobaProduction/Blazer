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
        let partial = applied.is_none() && self.0[1] == current.0[1];
        let mut desired = current.clone();
        if owns_server || partial {
            desired.restore_flat(self, expected, owns_server);
        }
        if owns_server {
            desired.adopt_replaced_connection(expected, current, &endpoint);
        }
        let ownership = (owns_server, endpoint.as_str());
        let unchanged_connections =
            restore_connections(self, expected, current, &mut desired, ownership)?;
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

    fn default_connection(&self) -> Option<ConnectionSettings<'_>> {
        self.0[5]
            .as_ref()
            .and_then(|value| ConnectionSettings::parse(value))
    }
    fn adopt_replaced_connection(&mut self, expected: &Self, current: &Self, endpoint: &str) {
        let Some(connection) = current.default_connection() else {
            return;
        };
        let server = connection.values[0];
        if !expected.server_replaced(server, endpoint) {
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
    fn server_replaced(&self, server: &[u8], endpoint: &str) -> bool {
        let old = self
            .default_connection()
            .map(|connection| connection.values[0]);
        server != endpoint.as_bytes()
            && Some(server) != old
            && !(server.is_empty() && old.is_none())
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
    let journal = decode_journal(&sealed)?;
    let mut lease = ProxyLease {
        address: journal.address,
        original: Snapshot::from_serialized(journal.original),
        applied: journal.applied.map(Snapshot::from_serialized),
        restored: false,
    };
    lease.restore()
}
fn decode_journal(sealed: &[u8]) -> Result<Journal, ClientError> {
    if sealed.len() > 128 * 1024 {
        return Err(ClientError::SystemProxyRestoreFailed);
    }
    let plain = Zeroizing::new(
        windows_dpapi::decrypt_data(
            sealed,
            windows_dpapi::Scope::User,
            Some(b"Blazer.SystemProxy"),
        )
        .map_err(|_| ClientError::SystemProxyRestoreFailed)?,
    );
    serde_json::from_slice(&plain).map_err(|_| ClientError::SystemProxyRestoreFailed)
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

#[path = "system_proxy_settings/connection.rs"]
mod connection;
use connection::*;

#[cfg(test)]
#[path = "system_proxy_settings/tests.rs"]
mod tests;
