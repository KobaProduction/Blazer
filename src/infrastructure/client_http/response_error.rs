use super::*;

pub(super) async fn response_error(
    mut response: Response,
    transfer: &Transfer<'_>,
    condition: Option<&HeaderValue>,
) -> Result<SubscriptionHttpError, FetchError> {
    let status = response.status();
    let bytes = error_bytes(&mut response, transfer).await?;
    let detail = bytes
        .and_then(|bytes| error_detail(response.headers(), &bytes))
        .filter(|detail| {
            !url_secrets_appear(transfer.original_url, detail)
                && !url_secrets_appear(response.url(), detail)
                && !condition_secret_appears(condition, detail)
                && !transfer.identity.appears_in(detail)
        });
    transfer.cancel.check().map_err(rejected)?;
    Ok(SubscriptionHttpError::new(
        status.as_u16(),
        detail
            .as_deref()
            .or_else(|| status.canonical_reason())
            .unwrap_or_default(),
    ))
}

async fn error_bytes(
    response: &mut Response,
    transfer: &Transfer<'_>,
) -> Result<Option<Vec<u8>>, FetchError> {
    let read_deadline = transfer
        .deadline
        .min(Instant::now() + ERROR_BODY_READ_BUDGET);
    Ok(tokio::select! {
        biased;
        () = transfer.cancel.cancelled() => return Err(rejected(ClientError::Cancelled)),
        bytes = timeout_at(read_deadline, read_error_body(response)) => bytes.ok().flatten(),
    })
}

pub(super) async fn read_error_body(response: &mut Response) -> Option<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length == 0 || length > MAX_ERROR_BODY_BYTES as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len().saturating_add(chunk.len()) > MAX_ERROR_BODY_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

pub(super) fn error_detail(headers: &HeaderMap, bytes: &[u8]) -> Option<String> {
    let content_type = match headers.get(CONTENT_TYPE) {
        Some(value) => value
            .to_str()
            .ok()?
            .split(';')
            .next()?
            .trim()
            .to_ascii_lowercase(),
        None => String::new(),
    };
    let json = content_type == "application/json" || content_type.ends_with("+json");
    if !json && !content_type.is_empty() && content_type != "text/plain" {
        return None;
    }
    let body = std::str::from_utf8(bytes).ok()?.trim();
    match serde_json::from_str::<Value>(body) {
        Ok(value) => json_error_detail(&value, 0),
        Err(_) if !json && !body.starts_with(['{', '[', '"']) => response_text(body),
        Err(_) => None,
    }
}

pub(super) fn json_error_detail(value: &Value, depth: usize) -> Option<String> {
    if depth == 4 {
        return None;
    }
    match value {
        Value::String(text) => response_text(text),
        Value::Bool(_) | Value::Number(_) => response_text(&value.to_string()),
        Value::Object(fields) => ["detail", "message", "error", "reason"]
            .into_iter()
            .filter_map(|field| fields.get(field))
            .find_map(|value| json_error_detail(value, depth + 1)),
        Value::Array(values) => values
            .iter()
            .find_map(|value| json_error_detail(value, depth + 1)),
        Value::Null => None,
    }
}

pub(super) fn response_text(text: &str) -> Option<String> {
    let text = text.trim();
    safe_error_detail(text).then(|| text.to_owned())
}

pub(super) fn safe_error_detail(detail: &str) -> bool {
    if detail.is_empty()
        || detail.len() > MAX_ERROR_DETAIL_BYTES
        || detail.contains(['<', '>', '{', '}', '@', '=', '\\'])
        || detail.contains("//")
        || detail.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return false;
    }
    !has_secret_label(detail) && !detail.split_whitespace().any(sensitive_word)
}

fn has_secret_label(detail: &str) -> bool {
    let lowercase = detail.to_ascii_lowercase();
    [
        "token:",
        "password:",
        "authorization:",
        "api-key:",
        "api_key:",
        "secret:",
        "cookie:",
    ]
    .iter()
    .any(|label| lowercase.contains(label))
}

pub(super) fn sensitive_word(word: &str) -> bool {
    let word = word.trim_matches(['"', '\'', '(', ')', '[', ']', ',', ';', '.', '!', '?']);
    word.eq_ignore_ascii_case("bearer")
        || word.starts_with('/')
        || resembles_host(word)
        || (word.len() >= 24
            && word
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
            && word.bytes().any(|byte| byte.is_ascii_digit()))
}

fn resembles_host(word: &str) -> bool {
    word.rsplit_once('.').is_some_and(|(name, suffix)| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte))
            && suffix.len() >= 2
            && suffix.bytes().all(|byte| byte.is_ascii_alphabetic())
    })
}

pub(super) fn url_secrets_appear(url: &Url, detail: &str) -> bool {
    url.host_str()
        .is_some_and(|host| contains_secret(detail, host))
        || url.path_segments().into_iter().flatten().any(|segment| {
            contains_secret(detail, segment)
                || percent_decode_str(segment)
                    .decode_utf8()
                    .is_ok_and(|decoded| contains_secret(detail, &decoded))
        })
        || url.query_pairs().any(|(key, value)| {
            contains_secret(detail, if value.is_empty() { &key } else { &value })
        })
        || url.query().is_some_and(|query| {
            query.split('&').any(|pair| {
                let value = pair.split_once('=').map_or(pair, |(_, value)| value);
                contains_secret(detail, value)
            })
        })
}

pub(super) fn condition_secret_appears(condition: Option<&HeaderValue>, detail: &str) -> bool {
    let Some(value) = condition.and_then(|value| value.to_str().ok()) else {
        return false;
    };
    let tag = value.strip_prefix("W/").unwrap_or(value).trim_matches('"');
    contains_secret(detail, tag)
}

pub(super) fn contains_secret(detail: &str, secret: &str) -> bool {
    !secret.is_empty()
        && detail.match_indices(secret).any(|(start, _)| {
            let end = start + secret.len();
            let boundary = |ch: char| !ch.is_alphanumeric();
            detail[..start].chars().next_back().is_none_or(boundary)
                && detail[end..].chars().next().is_none_or(boundary)
        })
}
