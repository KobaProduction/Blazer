use super::*;

pub(super) fn parse_interval(value: Option<&str>) -> Result<Duration, ClientError> {
    let Some(value) = value else {
        return Ok(Duration::from_secs(10));
    };
    let remaining = value.strip_prefix('+').unwrap_or(value);
    if remaining == "0" {
        return Ok(Duration::from_secs(10));
    }
    if remaining.is_empty() {
        return Err(ClientError::InvalidSubscription);
    }
    let nanos = duration_nanos(remaining)?;
    if nanos == 0 {
        return Ok(Duration::from_secs(10));
    }
    Ok(Duration::from_nanos(
        u64::try_from(nanos).map_err(|_| ClientError::InvalidSubscription)?,
    ))
}
fn duration_nanos(mut remaining: &str) -> Result<u128, ClientError> {
    let mut nanos = 0u128;
    while !remaining.is_empty() {
        let number_end = remaining
            .find(|value: char| !value.is_ascii_digit() && value != '.')
            .ok_or(ClientError::InvalidSubscription)?;
        let number = &remaining[..number_end];
        let (scale, rest) = duration_unit(&remaining[number_end..])?;
        nanos = nanos
            .checked_add(duration_number(number, scale)?)
            .ok_or(ClientError::InvalidSubscription)?;
        if nanos > 86_400_000_000_000 {
            return Err(ClientError::UnsupportedFeature);
        }
        remaining = rest;
    }
    Ok(nanos)
}
pub(super) fn duration_unit(value: &str) -> Result<(u128, &str), ClientError> {
    for (unit, scale) in [
        ("ns", 1),
        ("us", 1_000),
        ("µs", 1_000),
        ("μs", 1_000),
        ("ms", 1_000_000),
        ("s", 1_000_000_000),
        ("m", 60_000_000_000),
        ("h", 3_600_000_000_000),
    ] {
        if let Some(rest) = value.strip_prefix(unit) {
            return Ok((scale, rest));
        }
    }
    Err(ClientError::InvalidSubscription)
}

pub(super) fn duration_number(value: &str, scale: u128) -> Result<u128, ClientError> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    validate_digits(whole, fraction)?;
    let whole = digits(whole)?;
    let fraction = digits(fraction)?
        .checked_mul(scale)
        .ok_or(ClientError::InvalidSubscription)?
        / 10u128.pow(fraction.len() as u32);
    whole
        .checked_mul(scale)
        .and_then(|whole| whole.checked_add(fraction))
        .ok_or(ClientError::InvalidSubscription)
}
fn validate_digits(whole: &str, fraction: &str) -> Result<(), ClientError> {
    if whole.is_empty() && fraction.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|value| value.is_ascii_digit())
    {
        return Err(ClientError::InvalidSubscription);
    }
    if fraction.len() > 18 {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}
fn digits(value: &str) -> Result<u128, ClientError> {
    if value.is_empty() {
        return Ok(0);
    }
    value.parse().map_err(|_| ClientError::InvalidSubscription)
}
