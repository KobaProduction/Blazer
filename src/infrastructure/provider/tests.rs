use super::*;
use vpn_application::provider::check_security;

#[test]
fn subscription_display_projects_known_values_and_hides_link_values_from_debug() {
    let raw = DISPLAY_FIELDS;
    let metadata =
        stored_metadata(raw.into_iter().map(|(k, v)| (k.into(), v.into())).collect()).unwrap();
    let display = subscription_display(&metadata, 10);
    assert!(!format!("{display:?}").contains("private-value"));
    assert_eq!(display.announcement.as_deref(), Some("Привет"));
    assert_eq!(display.support_url.as_deref(), Some(raw[1].1));
    assert_eq!(display.website_url.as_deref(), Some(raw[2].1));
    assert_eq!(display.pin, Some(false));
    assert!(display.keep_expanded);
    assert!(display.expand_now);
    assert_eq!(display.sort, Some(ProviderSort::Latency));
    assert_eq!(display.ping_icon, Some(true));
    let info = display.info.unwrap();
    assert_eq!(info.text, "Planned maintenance");
    assert_eq!(info.color, ProviderNoticeColor::Green);
    let button = info.button.unwrap();
    assert_eq!(button.label, "Details");
    assert_eq!(button.url, raw[6].1);
}

#[test]
fn provider_notice_text_decodes_explicit_base64_from_headers_and_body() {
    let headers = encoded_headers();
    let button = URL_SAFE_NO_PAD.encode("Подробнее");
    let body = format!(
        "#sub-info-button-text: base64:{button}\n#sub-info-button-link: https://provider.invalid/status\nvless://sample"
    );
    let source = Url::parse("https://provider.invalid/subscription").unwrap();
    let fetched = parse_document(&source, &headers, body.into_bytes()).unwrap();
    let display = subscription_display(&fetched.metadata, 0);
    assert_eq!(fetched.body, b"vless://sample");
    assert_eq!(
        display.announcement.as_deref(),
        Some("Новости 🧪\n消息\nNews\nMore\tinfo")
    );
    let info = display.info.unwrap();
    assert_eq!(info.text, "Плановые работы\nStatus\tupdate");
    let button = info.button.unwrap();
    assert_eq!(button.label, "Подробнее");
    assert_eq!(button.url, "https://provider.invalid/status");
}

#[test]
fn decoded_notice_text_obeys_display_validation() {
    for label in ["я".repeat(BUTTON_LABEL_CHARS + 1), "\tПодробнее".to_owned()] {
        let metadata = invalid_notice(label);
        let display = subscription_display(&metadata, 0);
        assert!(display.announcement.is_none());
        let info = display.info.unwrap();
        assert_eq!(info.text, "QUJD");
        assert!(info.button.is_none());
    }
}

#[test]
fn subscription_expiry_notice_starts_exactly_three_days_before_expiry() {
    let expires = 400_000_u64;
    let start = expires - 3 * 86_400;
    let metadata = expiry_metadata(expires);
    assert!(subscription_display(&metadata, start - 1).expiry.is_none());
    for now in [start, expires, expires + 1] {
        let display = subscription_display(&metadata, now);
        assert!(display.info.is_none());
        let notice = display.expiry.unwrap();
        assert_eq!(notice.color, ProviderNoticeColor::Red);
        assert!(notice.text.is_empty());
        let button = notice.button.unwrap();
        assert!(button.label.is_empty());
        assert_eq!(button.url, "https://provider.invalid/renew");
    }
}

#[test]
fn invalid_decoration_does_not_reject_subscription_profiles() {
    let headers = invalid_headers();
    let body = format!(
        "#sub-info-button-text: {}\nvless://example",
        "x".repeat(MAX_METADATA_VALUE_BYTES + 1)
    );
    let url = Url::parse("https://provider.invalid/subscription").unwrap();
    let fetched = parse_document(&url, &headers, body.into_bytes()).unwrap();
    assert_eq!(fetched.body, b"vless://example");
    assert_eq!(
        subscription_display(&fetched.metadata, 10),
        ProviderDisplay::default()
    );
}
const DISPLAY_FIELDS: [(&str, &str); 12] = [
    ("announce", "base64:0J/RgNC40LLQtdGC"),
    (
        "support-url",
        "https://provider.invalid/support?ticket=private-value",
    ),
    ("profile-web-page-url", "http://provider.invalid/info"),
    ("sub-info-text", "Planned maintenance"),
    ("sub-info-color", "green"),
    ("sub-info-button-text", "Details"),
    ("sub-info-button-link", "https://provider.invalid/details"),
    ("subscription-pin", "0"),
    ("subscriptions-collapse", "false"),
    ("subscriptions-expand-now", "1"),
    ("subscriptions-sort-type", "ping"),
    ("ping-result", "icon"),
];
fn encoded_headers() -> HeaderMap {
    use reqwest::header::HeaderValue;

    let mut headers = HeaderMap::new();
    for (name, text) in [
        ("announce", "Новости 🧪\r\n消息\nNews\rMore\tinfo"),
        ("sub-info-text", "Плановые работы\r\nStatus\tupdate"),
    ] {
        let encoded = format!("BASE64:{}", STANDARD.encode(text));
        headers.insert(name, HeaderValue::from_str(&encoded).unwrap());
    }
    headers
}
fn invalid_notice(label: String) -> ProviderMetadata {
    let unsafe_text = format!("base64:{}", STANDARD.encode("unsafe\u{202e}text"));
    let fields = [
        ("announce", unsafe_text),
        ("sub-info-text", "QUJD".to_owned()),
        ("sub-info-button-text", encoded_label(&label)),
        (
            "sub-info-button-link",
            "https://provider.invalid/status".to_owned(),
        ),
    ];
    stored_metadata(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
    .unwrap()
}
fn encoded_label(label: &str) -> String {
    format!("base64:{}", STANDARD.encode(label))
}
fn expiry_metadata(expires: u64) -> ProviderMetadata {
    stored_metadata(BTreeMap::from([
        (
            "subscription-userinfo".to_owned(),
            format!("expire={expires}; total=0"),
        ),
        ("sub-expire".to_owned(), "true".to_owned()),
        (
            "sub-expire-button-link".to_owned(),
            "https://provider.invalid/renew".to_owned(),
        ),
        ("sub-info-text".to_owned(), "0".to_owned()),
    ]))
    .unwrap()
}
fn invalid_headers() -> HeaderMap {
    use reqwest::header::HeaderValue;

    let mut headers = HeaderMap::new();
    headers.insert("sub-info-text", HeaderValue::from_bytes(b"\xff").unwrap());
    headers.insert(
        "support-url",
        HeaderValue::from_static("https://user:pass@provider.invalid/"),
    );
    headers.insert(
        "profile-web-page-url",
        HeaderValue::from_static("javascript:noop()"),
    );
    headers.insert("announce", HeaderValue::from_static("base64:%%%"));
    headers
}

#[test]
fn domain_migration_validates_hostname_and_preserves_other_url_components() {
    let primary =
        endpoint("https://example.invalid:8443/sub/%2F?k=opaque#?providerid=one").unwrap();
    let target = replace_domain(&primary, "replacement.invalid").unwrap();
    assert_eq!(target.origin, "https://replacement.invalid:8443");
    assert_eq!(
        target.url.expose(),
        "https://replacement.invalid:8443/sub/%2F?k=opaque#?providerid=one"
    );
    assert_eq!(
        replace_domain(&primary, "replacement.invalid@third.invalid"),
        Err(ClientError::InvalidUrl)
    );
    let insecure = endpoint("http://replacement.invalid/sub").unwrap();
    assert_eq!(
        check_security(&primary, &insecure),
        Err(ClientError::InvalidUrl)
    );
}
