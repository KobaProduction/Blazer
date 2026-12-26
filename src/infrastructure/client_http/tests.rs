use super::*;

#[test]
fn device_id_requires_tls_or_local_loopback() {
    for url in [
        "https://provider.test/subscription",
        "http://localhost/subscription",
        "http://127.0.0.1/subscription",
        "http://[::1]/subscription",
    ] {
        assert!(permits_device_id(&Url::parse(url).unwrap()));
    }
    for url in [
        "http://provider.test/subscription",
        "http://localhost.provider.test/subscription",
        "http://192.0.2.1/subscription",
        "http://[2001:db8::1]/subscription",
    ] {
        assert!(!permits_device_id(&Url::parse(url).unwrap()));
    }
}

#[test]
fn extracts_short_structured_and_plain_response_details() {
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    assert_eq!(
        error_detail(&headers, br#"{"detail":"HWID header required"}"#).as_deref(),
        Some("HWID header required")
    );
    assert_eq!(
        error_detail(&headers, br#"{"error":{"reason":123}}"#).as_deref(),
        Some("123")
    );
}

#[test]
fn extracts_plain_response_detail() {
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    assert_eq!(
        error_detail(&headers, b"Condition required\n").as_deref(),
        Some("Condition required")
    );
}

#[test]
fn excludes_html_links_controls_and_credentials() {
    let headers = HeaderMap::new();
    for body in [
        "<html>Forbidden</html>",
        "See https://example.test/sub",
        "Authorization: Bearer sample",
        "Token: sample",
        "Forbidden\nTry later",
        "\u{202e}Forbidden",
        "{\"message\":",
    ] {
        assert_eq!(error_detail(&headers, body.as_bytes()), None);
    }
}

#[test]
fn rejects_url_and_version_secrets() {
    let url = Url::parse("https://example.test/my%20subscription?access=query%2Dvalue").unwrap();
    for secret in [
        "my%20subscription",
        "my subscription",
        "query-value",
        "query%2Dvalue",
    ] {
        assert!(url_secrets_appear(
            &url,
            &format!("Invalid token {secret}.")
        ));
    }
    let tag = HeaderValue::from_static("W/\"private-version\"");
    assert!(condition_secret_appears(
        Some(&tag),
        "Invalid tag private-version"
    ));
}
