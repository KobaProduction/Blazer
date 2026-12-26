use super::*;

const WIREGUARD_FIELDS: &[&str] = &[
    "type",
    "private_key",
    "public_key",
    "pre_shared_key",
    "addresses",
    "allowed_ips",
    "persistent_keepalive",
    "mtu",
    "resource_limits",
    "amnezia",
];
fn check_keys(value: &Value) -> Result<(), ClientError> {
    for field in ["private_key", "public_key", "pre_shared_key"] {
        if field == "pre_shared_key" && value.get(field).is_none_or(Value::is_null) {
            continue;
        }
        let key = required_string(value, field)?;
        let mut decoded = zeroize::Zeroizing::new([0_u8; 33]);
        if STANDARD.decode_slice(key, &mut decoded[..]).ok() != Some(32) {
            return Err(ClientError::InvalidSubscription);
        }
    }
    Ok(())
}
pub(super) fn wireguard(value: &Value) -> Result<NativeProxyKind, ClientError> {
    check_fields(value, WIREGUARD_FIELDS)?;
    check_keys(value)?;
    check_cidrs(value, "addresses", true)?;
    check_cidrs(value, "allowed_ips", false)?;
    check_wireguard_mtu(value)?;
    if let Some(amnezia) = value.get("amnezia") {
        if amnezia.get("version").and_then(Value::as_str) != Some("3.1") {
            return Err(ClientError::UnsupportedFeature);
        }
        return Ok(NativeProxyKind::AmneziaWg);
    }
    Ok(NativeProxyKind::WireGuard)
}

pub(super) fn check_wireguard_mtu(value: &Value) -> Result<(), ClientError> {
    if value
        .get("mtu")
        .is_some_and(|mtu| !mtu.as_u64().is_some_and(|mtu| (1280..=1420).contains(&mtu)))
    {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(())
}

pub(super) fn check_cidrs(value: &Value, key: &str, required: bool) -> Result<(), ClientError> {
    let Some(value) = value.get(key) else {
        return if required {
            Err(ClientError::InvalidSubscription)
        } else {
            Ok(())
        };
    };
    let items = value
        .as_array()
        .filter(|items| !items.is_empty())
        .ok_or(ClientError::InvalidSubscription)?;
    let mut families = [false; 2];
    for item in items {
        let ip = cidr_address(item)?;
        if key == "addresses" && std::mem::replace(&mut families[usize::from(ip.is_ipv6())], true) {
            return Err(ClientError::InvalidSubscription);
        }
    }
    Ok(())
}
fn cidr_address(item: &Value) -> Result<IpAddr, ClientError> {
    let (address, prefix) = item
        .as_str()
        .and_then(|item| item.split_once('/'))
        .ok_or(ClientError::InvalidSubscription)?;
    let ip: IpAddr = address
        .parse()
        .map_err(|_| ClientError::InvalidSubscription)?;
    let prefix: u8 = prefix
        .parse()
        .map_err(|_| ClientError::InvalidSubscription)?;
    if prefix > if ip.is_ipv4() { 32 } else { 128 } {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(ip)
}
