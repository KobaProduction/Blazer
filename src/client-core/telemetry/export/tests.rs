use super::*;

#[test]
fn isolated_transport_replaces_inherited_headers() {
    let mut request = Request::new(Bytes::new());
    let headers = request.headers_mut();
    headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer inherited"));
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    headers.insert("x-provider-key", HeaderValue::from_static("inherited"));
    HeaderPolicy::Isolated(Some(HeaderValue::from_static("Bearer manual")))
        .apply(request.headers_mut());
    assert_eq!(request.headers().len(), 2);
    assert_eq!(request.headers()[AUTHORIZATION], "Bearer manual");
    assert_eq!(request.headers()[CONTENT_TYPE], "application/x-protobuf");

    HeaderPolicy::Isolated(None).apply(request.headers_mut());
    assert_eq!(request.headers().len(), 1);
    assert!(!request.headers().contains_key(AUTHORIZATION));
}

#[test]
fn general_endpoint_appends_a_signal_path_without_changing_custom_endpoints() {
    assert_eq!(
        endpoint_url("http://127.0.0.1:4318/gateway/", Some("traces")).as_deref(),
        Some("http://127.0.0.1:4318/gateway/v1/traces")
    );
    assert_eq!(
        endpoint_url("https://collector.invalid/custom-metrics", None).as_deref(),
        Some("https://collector.invalid/custom-metrics")
    );
    assert_eq!(
        endpoint_url("http://[::1]:4318", Some("logs")).as_deref(),
        Some("http://[::1]:4318/v1/logs")
    );
}

#[test]
fn rejects_endpoints_with_extra_url_components_or_non_http_transports() {
    for endpoint in [
        "file:///tmp/collector",
        "127.0.0.1:4318",
        "http://",
        "http:///127.0.0.1:4318",
        "http://@127.0.0.1:4318",
        "http://user:token@127.0.0.1:4318",
        "http://127.0.0.1:4318/?token=fixture",
        "https://collector.invalid/#fragment",
    ] {
        assert!(endpoint_url(endpoint, Some("traces")).is_none());
    }
}

#[test]
fn operator_and_manual_bearers_require_https_or_literal_loopback() {
    let bearer = || bearer_header("fixture-bearer");
    for endpoint in [
        "https://collector.invalid",
        "http://127.0.0.1:4318",
        "http://[::1]:4318",
    ] {
        assert!(isolated_endpoint(endpoint, "LOGS", bearer()).is_some());
    }
    let remote_http = "http://192.0.2.1:4318";
    assert!(isolated_endpoint(remote_http, "LOGS", bearer()).is_none());
    assert!(isolated_endpoint(remote_http, "LOGS", None).is_some());
}

#[test]
fn headers_on_built_requests_are_checked_for_credentials() {
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static(PROTOBUF_CONTENT_TYPE),
    );
    headers.insert(USER_AGENT, HeaderValue::from_static(EXPORT_USER_AGENT));
    assert!(!has_credentials(&headers));
    headers.insert("x-provider-key", HeaderValue::from_static("fixture"));
    assert!(has_credentials(&headers));
    headers.remove("x-provider-key");
    headers.insert(USER_AGENT, HeaderValue::from_static("fixture"));
    assert!(has_credentials(&headers));
}
