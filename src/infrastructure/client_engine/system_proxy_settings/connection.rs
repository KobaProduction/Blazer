use super::*;

pub(super) fn configure_connection(address: SocketAddr) -> Result<(), ClientError> {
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

pub(super) fn connection_bytes(original: &[u8], server: &str) -> Result<Vec<u8>, ClientError> {
    let connection =
        ConnectionSettings::parse(original).ok_or(ClientError::SystemProxyUnavailable)?;
    Ok(connection.encode(3, [server.as_bytes(), BYPASS.as_bytes(), b""]))
}

struct RestoreContext<'a> {
    endpoint: &'a str,
    owns_server: bool,
    overrides: ConnectionOverrides,
}

pub(super) fn restore_connections(
    original: &Snapshot,
    expected: &Snapshot,
    current: &Snapshot,
    desired: &mut Snapshot,
    (owns_server, endpoint): (bool, &str),
) -> Result<bool, ClientError> {
    let context = RestoreContext {
        endpoint,
        owns_server,
        overrides: ConnectionOverrides::from_changes(expected, current)?,
    };
    let mut unchanged_connections = true;
    for index in 5..VALUES.len() {
        let (value, unchanged) = context.restore(
            &original.0[index],
            &expected.0[index],
            &current.0[index],
            desired,
        )?;
        desired.0[index] = value;
        unchanged_connections &= unchanged;
    }
    Ok(unchanged_connections)
}

impl RestoreContext<'_> {
    fn restore(
        &self,
        original: &Option<Value>,
        expected: &Option<Value>,
        current: &Option<Value>,
        desired: &Snapshot,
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
        if settings.values[0] != self.endpoint.as_bytes() {
            return Ok((current.clone(), unchanged));
        }
        if self.owns_server && unchanged {
            return Ok((restore_original_connection(original, &self.overrides), true));
        }
        let cleaned = self.clean(value, &settings, desired, unchanged)?;
        Ok((Some(cleaned), false))
    }
    fn clean(
        &self,
        value: &Value,
        settings: &ConnectionSettings<'_>,
        desired: &Snapshot,
        unchanged: bool,
    ) -> Result<Value, ClientError> {
        let server = string_value(&desired.0[1])?;
        let manual = if self.owns_server {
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
        Ok(if unchanged {
            self.overrides.apply(&cleaned)
        } else {
            cleaned
        })
    }
}

pub(super) fn restore_original_connection(
    original: &Option<Value>,
    overrides: &ConnectionOverrides,
) -> Option<Value> {
    original.as_ref().map(|value| overrides.apply(value))
}

#[derive(Default)]
pub(super) struct ConnectionOverrides {
    pub(super) manual: Option<bool>,
    pub(super) bypass: Option<String>,
    pub(super) pac: Option<String>,
    pub(super) auto_detect: Option<bool>,
}

impl ConnectionOverrides {
    pub(super) fn from_changes(
        expected: &Snapshot,
        current: &Snapshot,
    ) -> Result<Self, ClientError> {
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

    pub(super) fn apply(&self, value: &Value) -> Value {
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

pub(super) fn override_flag(flags: u32, bit: u32, value: Option<bool>) -> u32 {
    match value {
        Some(true) => flags | bit,
        Some(false) => flags & !bit,
        None => flags,
    }
}

pub(super) fn enabled_value(value: &Option<Value>) -> bool {
    value
        .clone()
        .and_then(|value| u32::try_from(value).ok())
        .is_some_and(|value| value != 0)
}

pub(super) fn connection_value_with_type(original: &Value, bytes: &[u8]) -> Value {
    let mut value = Value::from(bytes);
    value.set_ty(original.ty());
    value
}

pub(super) struct ConnectionSettings<'a> {
    pub(super) header: &'a [u8],
    pub(super) values: [&'a [u8]; 3],
    pub(super) tail: &'a [u8],
}

impl<'a> ConnectionSettings<'a> {
    pub(super) fn parse(bytes: &'a [u8]) -> Option<Self> {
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

    pub(super) fn flags(&self) -> u32 {
        u32::from_le_bytes([
            self.header[8],
            self.header[9],
            self.header[10],
            self.header[11],
        ])
    }

    pub(super) fn same_options(&self, other: &Self) -> bool {
        // WinINet can increment the counter without changing any settings.
        self.header[..4] == other.header[..4]
            && self.flags() == other.flags()
            && self.values == other.values
    }

    pub(super) fn encode(&self, flags: u32, values: [&[u8]; 3]) -> Vec<u8> {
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
