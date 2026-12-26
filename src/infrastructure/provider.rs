//! Happ wire metadata and normalized HTTP endpoints.
use std::borrow::Cow;
use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use percent_encoding::percent_decode_str;
use reqwest::header::HeaderMap;
use url::{Host, Url};
use vpn_application::MAX_SUBSCRIPTION_BYTES;
use vpn_application::provider::FetchedSubscription;
use vpn_application::session::{
    ProviderDisplay, ProviderNotice, ProviderNoticeButton, ProviderNoticeColor, ProviderSort,
};
use vpn_domain::client::{ClientError, Secret};
use vpn_domain::provider::{
    MAX_METADATA_VALUE_BYTES, ProviderEndpoint, ProviderKey, ProviderMetadata, SubscriptionExpiry,
    SubscriptionUsage,
};

const DISPLAY_TEXT_CHARS: usize = 200;
const BUTTON_LABEL_CHARS: usize = 25;
const PROFILE_TITLE_CHARS: usize = 25;

pub fn subscription_display(metadata: &ProviderMetadata, now_unix: u64) -> ProviderDisplay {
    use ProviderKey::*;

    let value = |key| display_value(metadata, key);
    ProviderDisplay {
        announcement: value(Announce).and_then(announcement),
        info: info_notice(metadata),
        expiry: expiry_notice(metadata, now_unix),
        support_url: value(SupportUrl).and_then(display_url),
        website_url: value(ProfileWebPageUrl).and_then(display_url),
        pin: value(SubscriptionPin).and_then(display_bool),
        keep_expanded: value(SubscriptionsCollapse).and_then(display_bool) == Some(false),
        expand_now: value(SubscriptionsExpandNow).and_then(display_bool) == Some(true),
        sort: display_sort(value(SubscriptionsSortType)),
        ping_icon: ping_icon(value(PingResult)),
    }
}

fn display_sort(value: Option<&str>) -> Option<ProviderSort> {
    match value.map(str::to_ascii_lowercase).as_deref() {
        Some("without") => Some(ProviderSort::Original),
        Some("ping") => Some(ProviderSort::Latency),
        Some("alphabet") => Some(ProviderSort::Alphabetical),
        _ => None,
    }
}
fn ping_icon(value: Option<&str>) -> Option<bool> {
    match value.map(str::to_ascii_lowercase).as_deref() {
        Some("time") => Some(false),
        Some("icon") => Some(true),
        _ => None,
    }
}
pub(crate) fn provider_title(url: &str, metadata: &ProviderMetadata) -> Option<String> {
    [ProviderKey::ProfileTitle, ProviderKey::Name]
        .into_iter()
        .find_map(|key| display_value(metadata, key).and_then(parse_title))
        .or_else(|| url_title(url))
}

fn url_title(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let mut names = url.query()?.split('&').filter_map(|parameter| {
        let (key, value) = parameter.split_once('=').unwrap_or((parameter, ""));
        let key = percent_decode_str(key).decode_utf8().ok()?;
        key.eq_ignore_ascii_case("name").then_some(value)
    });
    let name = names.next()?;
    if names.next().is_some() {
        return None;
    }
    let decoded = name.replace('+', " ");
    let decoded = percent_decode_str(&decoded).decode_utf8().ok()?;
    parse_title(decoded.trim())
}

fn parse_title(text: &str) -> Option<String> {
    let decoded;
    let text = if let Some(encoded) = text.strip_prefix("base64:") {
        decoded = decode_base64(encoded).ok()?;
        decoded.trim()
    } else {
        text
    };
    bounded_text(text, PROFILE_TITLE_CHARS)
}

fn display_value(metadata: &ProviderMetadata, key: ProviderKey) -> Option<&str> {
    metadata.value(key).map(|value| value.expose().trim())
}

fn display_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

fn announcement(text: &str) -> Option<String> {
    let text = display_message(text)?;
    Some(text.trim().chars().take(DISPLAY_TEXT_CHARS).collect())
}

fn display_message(text: &str) -> Option<Cow<'_, str>> {
    let text = decode_display_text(text)?;
    let text = if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        text
    };
    (!text.trim().is_empty()
        && !text
            .chars()
            .any(|ch| !matches!(ch, '\n' | '\t') && invalid_display_char(ch)))
    .then_some(text)
}

fn decode_display_text(text: &str) -> Option<Cow<'_, str>> {
    if let Some((kind, encoded)) = text.split_once(':')
        && kind.eq_ignore_ascii_case("base64")
    {
        Some(Cow::Owned(decode_base64(encoded).ok()?))
    } else {
        Some(Cow::Borrowed(text))
    }
}

fn bounded_text(text: &str, max_chars: usize) -> Option<String> {
    (!text.is_empty()
        && text.chars().count() <= max_chars
        && !text.chars().any(invalid_display_char))
    .then(|| text.to_owned())
}

fn invalid_display_char(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn display_url(text: &str) -> Option<String> {
    let (scheme, authority) = text.split_once("://")?;
    if authority.starts_with('/')
        || !["https", "http"]
            .iter()
            .any(|valid| scheme.eq_ignore_ascii_case(valid))
        || text.contains('\\')
        || text
            .chars()
            .any(|ch| ch.is_whitespace() || invalid_display_char(ch))
    {
        return None;
    }
    let endpoint = endpoint(text).ok()?;
    Some(endpoint.url.expose().to_owned())
}

fn info_notice(metadata: &ProviderMetadata) -> Option<ProviderNotice> {
    use ProviderKey::*;

    let value = |key| display_value(metadata, key);
    let message = value(SubInfoText).and_then(display_message)?;
    let text = message.trim();
    if text == "0" || text.chars().count() > DISPLAY_TEXT_CHARS {
        return None;
    }
    let color = notice_color(value(SubInfoColor));
    let button = value(SubInfoButtonText)
        .and_then(decode_display_text)
        .and_then(|label| bounded_text(label.trim_matches(' '), BUTTON_LABEL_CHARS))
        .zip(value(SubInfoButtonLink).and_then(display_url))
        .map(|(label, url)| ProviderNoticeButton { label, url });
    Some(ProviderNotice {
        text: text.to_owned(),
        color,
        button,
    })
}
fn notice_color(value: Option<&str>) -> ProviderNoticeColor {
    match value.map(str::to_ascii_lowercase).as_deref() {
        Some("red") => ProviderNoticeColor::Red,
        Some("green") => ProviderNoticeColor::Green,
        _ => ProviderNoticeColor::Blue,
    }
}
fn expiry_notice(metadata: &ProviderMetadata, now_unix: u64) -> Option<ProviderNotice> {
    if subscription_expiry_notice_at(metadata)? > now_unix {
        return None;
    }
    let button = display_value(metadata, ProviderKey::SubExpireButtonLink)
        .and_then(display_url)
        .map(|url| ProviderNoticeButton {
            label: String::new(),
            url,
        });
    Some(ProviderNotice {
        text: String::new(),
        color: ProviderNoticeColor::Red,
        button,
    })
}

pub fn subscription_expiry_notice_at(metadata: &ProviderMetadata) -> Option<u64> {
    if display_value(metadata, ProviderKey::SubExpire).and_then(display_bool) != Some(true) {
        return None;
    }
    Some(subscription_usage(metadata)?.expires_at?.notice_starts_at())
}

pub fn subscription_usage(metadata: &ProviderMetadata) -> Option<SubscriptionUsage> {
    let text = metadata.value(ProviderKey::SubscriptionUserinfo)?.expose();
    let field = |name| usage_field(text, name);
    let used_bytes = field("upload")
        .zip(field("download"))
        .and_then(|(upload, download)| upload.checked_add(download));
    let total_bytes = field("total");
    let expires_at = field("expire").and_then(SubscriptionExpiry::from_unix_seconds);
    let usage = SubscriptionUsage {
        used_bytes,
        total_bytes,
        expires_at,
    };
    (usage != SubscriptionUsage::default()).then_some(usage)
}

fn usage_field(text: &str, key: &str) -> Option<u64> {
    let mut values = text
        .split(';')
        .filter_map(|entry| entry.split_once('='))
        .filter_map(|(name, value)| {
            name.trim()
                .eq_ignore_ascii_case(key)
                .then_some(value.trim())
        });
    let value = values.next()?;
    if values.next().is_some() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

mod endpoints;
pub(crate) use endpoints::valid_etag;
pub use endpoints::{endpoint, replace_domain};

pub fn parse_document(
    url: &Url,
    headers: &HeaderMap,
    body: Vec<u8>,
) -> Result<FetchedSubscription, ClientError> {
    let mut metadata = fragment_metadata(url)?;
    let mut body_metadata = ProviderMetadata::default();
    let body = strip_metadata(body, &mut body_metadata)?;
    let header_metadata = header_metadata(headers)?;
    // Prefer the transport header over the body comment, then the URL fragment.
    metadata.values.extend(body_metadata.values);
    metadata.values.extend(header_metadata.values);
    validate_with_optional_display(&mut metadata)?;
    validate_action_values(&metadata)?;
    Ok(FetchedSubscription { body, metadata })
}
fn fragment_metadata(url: &Url) -> Result<ProviderMetadata, ClientError> {
    let mut metadata = ProviderMetadata::default();
    if let Some(fragment) = url
        .fragment()
        .and_then(|fragment| fragment.strip_prefix('?'))
    {
        for (key, value) in url::form_urlencoded::parse(fragment.as_bytes()) {
            if key.eq_ignore_ascii_case("providerid") {
                insert(&mut metadata, ProviderKey::ProviderId, value.as_ref())?;
            }
        }
    }
    Ok(metadata)
}
fn header_metadata(headers: &HeaderMap) -> Result<ProviderMetadata, ClientError> {
    let mut header_metadata = ProviderMetadata::default();
    for (name, header) in headers {
        let Some(key) = ProviderKey::from_wire(name.as_str()) else {
            continue;
        };
        let value = match std::str::from_utf8(header.as_bytes()) {
            Ok(value) => value,
            Err(_) if is_projected_display_key(key) => continue,
            Err(_) => return Err(ClientError::InvalidSubscription),
        };
        insert(&mut header_metadata, key, value.trim())?;
    }
    Ok(header_metadata)
}
fn insert(
    metadata: &mut ProviderMetadata,
    key: ProviderKey,
    value: &str,
) -> Result<(), ClientError> {
    if value.is_empty() && key != ProviderKey::SubInfoText {
        return Ok(());
    }
    if is_projected_display_key(key) {
        insert_display_metadata(metadata, key, value);
        return Ok(());
    }
    if value.len() > MAX_METADATA_VALUE_BYTES {
        return Err(ClientError::PayloadTooLarge);
    }
    if let Some(previous) = metadata.value(key) {
        if previous.expose() != value {
            return Err(ClientError::InvalidSubscription);
        }
        return Ok(());
    }
    metadata.values.insert(key, Secret::new(value));
    validate_with_optional_display(metadata)
}

fn validate_with_optional_display(metadata: &mut ProviderMetadata) -> Result<(), ClientError> {
    match metadata.validate() {
        Err(ClientError::PayloadTooLarge) => {
            metadata
                .values
                .retain(|key, _| !is_projected_display_key(*key));
            metadata.validate()
        }
        result => result,
    }
}

fn is_projected_display_key(key: ProviderKey) -> bool {
    use ProviderKey::*;

    matches!(
        key,
        Announce
            | ProfileTitle
            | Name
            | SupportUrl
            | ProfileWebPageUrl
            | SubInfoColor
            | SubInfoText
            | SubInfoButtonText
            | SubInfoButtonLink
            | SubExpire
            | SubExpireButtonLink
            | SubscriptionPin
            | SubscriptionsCollapse
            | SubscriptionsExpandNow
            | SubscriptionsSortType
            | PingResult
    )
}

fn insert_display_metadata(metadata: &mut ProviderMetadata, key: ProviderKey, value: &str) {
    if value.len() > MAX_METADATA_VALUE_BYTES
        || value.chars().any(invalid_display_char)
        || matches!(key, ProviderKey::ProfileTitle | ProviderKey::Name)
            && parse_title(value).is_none()
        || metadata.values.contains_key(&key)
    {
        return;
    }
    metadata.values.insert(key, Secret::new(value));
    if metadata.validate().is_err() {
        metadata.values.remove(&key);
    }
}

fn strip_metadata(body: Vec<u8>, metadata: &mut ProviderMetadata) -> Result<Vec<u8>, ClientError> {
    let text = String::from_utf8(body).map_err(|_| ClientError::InvalidSubscription)?;
    let text = text.trim().trim_start_matches('\u{feff}').trim_start();
    if text.starts_with(['{', '[']) {
        return Ok(text.as_bytes().to_vec());
    }
    let decoded;
    let text = if text.starts_with('#') || text.contains("://") || text.is_empty() {
        text
    } else {
        decoded = decode_base64(text)?;
        let text = decoded.trim().trim_start_matches('\u{feff}').trim_start();
        if text.starts_with(['{', '[']) {
            return Ok(text.as_bytes().to_vec());
        }
        text
    };
    strip_comments(text, metadata)
}
fn strip_comments(text: &str, metadata: &mut ProviderMetadata) -> Result<Vec<u8>, ClientError> {
    let mut configuration = Vec::new();
    let mut configuration_started = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(comment) = trimmed.strip_prefix('#')
            && !configuration_started
        {
            parse_comment(comment.trim(), metadata)?;
        } else {
            configuration_started |= !trimmed.is_empty();
            if !configuration.is_empty() {
                configuration.push(b'\n');
            }
            configuration.extend_from_slice(line.as_bytes());
        }
    }
    Ok(configuration)
}

fn parse_comment(comment: &str, metadata: &mut ProviderMetadata) -> Result<(), ClientError> {
    if let Some(separator) = comment.find(|ch: char| ch == ':' || ch.is_whitespace())
        && let Some(key) = ProviderKey::from_wire(&comment[..separator])
    {
        let value = comment[separator..].trim_start();
        let value = value.strip_prefix(':').unwrap_or(value);
        insert(metadata, key, value.trim())?;
    }
    Ok(())
}

fn decode_base64(text: &str) -> Result<String, ClientError> {
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    for codec in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(decoded) = codec.decode(&compact) {
            if decoded.len() > MAX_SUBSCRIPTION_BYTES {
                return Err(ClientError::PayloadTooLarge);
            }
            return String::from_utf8(decoded).map_err(|_| ClientError::InvalidSubscription);
        }
    }
    Err(ClientError::InvalidSubscription)
}

fn validate_action_values(metadata: &ProviderMetadata) -> Result<(), ClientError> {
    if let Some(value) = metadata.value(ProviderKey::SubscriptionRequestTimeout)
        && !value
            .expose()
            .parse::<u64>()
            .is_ok_and(|seconds| (5..=15).contains(&seconds))
    {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(())
}

pub fn stored_metadata(raw: BTreeMap<String, String>) -> Result<ProviderMetadata, ClientError> {
    let mut metadata = ProviderMetadata::default();
    for (key, value) in raw {
        if let Some(key) = ProviderKey::from_wire(&key) {
            insert(&mut metadata, key, &value)?;
        }
    }
    validate_action_values(&metadata)?;
    Ok(metadata)
}

#[cfg(test)]
mod tests;
