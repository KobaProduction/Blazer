use base64::{Engine as _, engine::general_purpose::STANDARD};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use vpn_application::client::ClientNormalizerPort;
use vpn_domain::client::ProxyProfile;

use super::{android_profile, apple_tunnel, config, routing};
use crate::client_normalize::SubscriptionNormalizer;

const ID: &str = "a5c41b77-fc31-4ab0-a275-1c67aa9aab31";
const PROFILE: &str = include_str!("fixtures/xhttp-packet-up.json");

pub(super) fn xray_outbound() -> Value {
    serde_json::from_str(PROFILE).unwrap()
}

fn expected_packet() -> Value {
    json!({
        "type":"xhttp", "host":"localhost", "mode":"packet-up", "path":"/uploadFile2/data.js",
        "protocol":{"type":"vless", "user_id":ID},
        "headers":{"User-Agent":format!("Blazer/{}",vpn_application::APP_VERSION),
            "Accept":"*/*","Cache-Control":"no-cache","Pragma":"no-cache"},
        "no_grpc_header":true, "sc_max_each_post_bytes":"4096-6144", "sc_min_posts_interval_ms":100,
        "seq_key":"chunk_id", "seq_placement":"query", "session_id_length":"16-32",
        "session_id_placement":"cookie", "session_id_table":"Base62", "uplink_chunk_size":"512-1024",
        "uplink_data_placement":"cookie", "uplink_http_method":"GET", "x_padding_bytes":"50-200",
        "x_padding_header":"X-Client-Version", "x_padding_key":"hash", "x_padding_method":"tokenish",
        "x_padding_obfs_mode":true, "x_padding_placement":"query"
    })
}

fn imported(source: &str) -> ProxyProfile {
    SubscriptionNormalizer
        .normalize(source.as_bytes())
        .unwrap()
        .remove(0)
}

#[test]
fn xhttp_packet_up_reaches_android_and_desktop_from_xray_subscription_and_uri() {
    let outbound = xray_outbound();
    let extra = outbound["streamSettings"]["xhttpSettings"]["extra"].to_string();
    let source = json!({"remarks":"Fixture", "outbounds":[outbound]}).to_string();
    let subscription = SubscriptionNormalizer
        .normalize_subscription(STANDARD.encode(&source).as_bytes())
        .unwrap();
    assert!(subscription.unavailable_profiles.is_empty());
    assert_eq!(subscription.profiles.len(), 1);
    let extra = utf8_percent_encode(&extra, NON_ALPHANUMERIC);
    let link = format!(
        "vless://{ID}@localhost:443?type=xhttp&mode=packet-up&path=%2FuploadFile2%2Fdata.js&security=tls&alpn=h2&fp=firefox&extra={extra}"
    );
    let profile = &subscription.profiles[0];
    check_renderers(profile);
    check_renderers(&imported(&source));
    check_renderers(&imported(&link));
    check_renderers(&imported(profile.source.as_ref().unwrap().expose()));
}

fn check_renderers(profile: &ProxyProfile) {
    android_profile::validate_android_profile(profile, false).unwrap();
    let android = config::render_android_tunnel_document(profile, 42, 1080).unwrap();
    check_outbound(&android);
    let proxy = config::render(profile, 1080, None).unwrap();
    check_outbound(&serde_json::from_slice(&proxy).unwrap());
    let apple = apple_tunnel::render_apple_tunnel(profile, None).unwrap();
    check_outbound(&serde_json::from_slice::<Value>(&apple).unwrap()["configuration"]);
    #[cfg(any(windows, target_os = "linux"))]
    check_outbound(&super::managed_tunnel::document(profile, None).unwrap());
}

fn check_outbound(document: &Value) {
    let tls = &document["outbounds"][routing::PROXY_OUTBOUND]["protocol"];
    assert_eq!(tls["type"], "tls");
    assert_eq!(tls["verify"], true);
    assert_eq!(tls["sni_hostname"], "localhost");
    assert_eq!(tls["alpn_protocols"], json!(["h2"]));
    assert_eq!(tls["fingerprint"], "firefox-148");
    assert_eq!(tls["protocol"], expected_packet());
}

#[cfg(windows)]
#[test]
fn xhttp_packet_up_reopens_sealed_catalog_and_renders_android_tunnel() {
    use crate::client_store::SealedCatalogStore;
    use vpn_application::client::StateStorePort;
    use vpn_domain::client::{Catalog, CatalogProfile};

    let directory = tempfile::tempdir().unwrap();
    let open = || SealedCatalogStore::new(directory.path().to_owned()).unwrap();
    let mut profile = imported(PROFILE);
    profile.profile_uuid = uuid::Uuid::new_v4().to_string();
    let mut catalog = Catalog::default();
    catalog.profiles.push(CatalogProfile {
        profile,
        subscription_uuid: None,
    });
    open().save(&catalog).unwrap();
    let restored = open().load().unwrap().unwrap();
    assert_eq!(restored.profiles, catalog.profiles);
    check_renderers(&restored.profiles[0].profile);
}

#[test]
fn xhttp_native_outbound_can_be_imported_again() {
    let profile = imported(PROFILE);
    let android = config::render_android_tunnel_document(&profile, 42, 1080).unwrap();
    let native = json!({"version":1,"outbounds":android["outbounds"]});
    check_renderers(&imported(&native.to_string()));
}

#[test]
fn xhttp_preserves_native_headers_including_absence() {
    let source = imported(PROFILE);
    let doc = config::render_android_tunnel_document(&source, 42, 1080).unwrap();
    let mut native = json!({"version":1,"outbounds":doc["outbounds"]});
    let key = routing::PROXY_OUTBOUND;
    for headers in [Some(json!({"User-Agent":"Fixture/1"})), None] {
        let packet = &mut native["outbounds"][key]["protocol"]["protocol"];
        packet.as_object_mut().unwrap().remove("headers");
        if let Some(value) = &headers {
            packet["headers"] = value.clone();
        }
        let profile = imported(&native.to_string());
        let rendered = config::render_android_tunnel_document(&profile, 42, 1080).unwrap();
        let packet = &rendered["outbounds"][key]["protocol"]["protocol"];
        assert_eq!(packet.get("headers"), headers.as_ref());
    }
}

#[test]
fn xhttp_defaults_respect_case_insensitive_metadata_and_padding_headers() {
    let mut outbound = xray_outbound();
    outbound["streamSettings"]["xhttpSettings"]["extra"] = json!({
        "sessionIDPlacement":"header", "sessionIDKey":"user-AGENT",
        "seqPlacement":"header", "seqKey":"ACCEPT",
        "xPaddingObfsMode":true, "xPaddingPlacement":"header", "xPaddingHeader":"pRaGmA"
    });
    let profile = imported(&outbound.to_string());
    let doc = config::render_android_tunnel_document(&profile, 42, 1080).unwrap();
    let packet = &doc["outbounds"][routing::PROXY_OUTBOUND]["protocol"]["protocol"];
    assert_eq!(packet["headers"], json!({"Cache-Control":"no-cache"}));
}

#[test]
fn xhttp_no_grpc_header_rejects_duplicates_and_invalid_values() {
    let uri = format!("vless://{ID}@localhost:443?type=xhttp");
    for invalid in ["noGRPCHeader=1", "noGRPCHeader=true&no_grpc_header=false"] {
        assert!(
            SubscriptionNormalizer
                .normalize(format!("{uri}&{invalid}").as_bytes())
                .is_err()
        );
    }
    let profile = imported(&format!("{uri}&noGRPCHeader=false"));
    let android = config::render_android_tunnel_document(&profile, 42, 1080).unwrap();
    assert_eq!(
        android["outbounds"][routing::PROXY_OUTBOUND]["protocol"]["no_grpc_header"],
        false
    );
}

#[test]
fn xhttp_subscription_bootstraps_the_proxy_before_android_tunnel_dns() {
    let extra = xray_outbound()["streamSettings"]["xhttpSettings"]["extra"].to_string();
    let extra = utf8_percent_encode(&extra, NON_ALPHANUMERIC);
    let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([42; 32]);
    let encryption = format!("mlkem768x25519plus.native.0rtt.{key}");
    let link = format!(
        "vless://{ID}@proxy.example:443?type=xhttp&mode=packet-up&path=%2FuploadFile2%2Fdata.js&security=tls&alpn=h2&encryption={encryption}&extra={extra}"
    );
    let subscription = SubscriptionNormalizer
        .normalize_subscription(STANDARD.encode(link).as_bytes())
        .unwrap();
    assert!(subscription.unavailable_profiles.is_empty());
    let doc = config::render_android_tunnel_document(&subscription.profiles[0], 42, 1080).unwrap();
    let outbound = &doc["outbounds"][routing::PROXY_OUTBOUND];
    assert_eq!(outbound["server"], "proxy.example:443");
    assert_eq!(outbound["protocol"]["sni_hostname"], "proxy.example");
    let packet = &outbound["protocol"]["protocol"];
    assert_eq!(packet["mode"], "packet-up");
    assert_eq!(packet["no_grpc_header"], true);
    assert_eq!(packet["protocol"]["encryption"], encryption);
    check_tunnel_dns(&doc);
}

fn check_tunnel_dns(doc: &Value) {
    let ingress = &doc["inbounds"][config::MAIN_INGRESS];
    assert_eq!(ingress["tun"]["dns_hijack"], true);
    let name = doc["dns"]["proxy_bootstrap"].as_str().unwrap();
    let boot = doc["dns"]["groups"][name]["servers"].as_array().unwrap();
    assert_eq!(boot.len(), 2);
    assert_eq!(boot[0]["url"], "https://1.1.1.1/dns-query");
    assert_eq!(boot[1]["url"], "https://9.9.9.9/dns-query");
    for candidate in boot {
        assert!(candidate.get("client_chain").is_none());
        assert!(candidate.get("bootstrap_url").is_none());
    }
    for server in ingress["dns"]["servers"].as_array().unwrap() {
        assert_eq!(server["client_chain"], routing::PROXY_OUTBOUND);
        assert_eq!(server["bootstrap_url"], name);
    }
}
