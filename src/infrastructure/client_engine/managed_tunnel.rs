use serde_json::{Value, json};
use vpn_domain::client::{ClientError, ProxyProfile};
use vpn_domain::routing::RoutingProfile;

use super::config;

pub(super) fn render(
    profile: &ProxyProfile,
    routing: Option<&RoutingProfile>,
) -> Result<Vec<u8>, ClientError> {
    serde_json::to_vec(&document(profile, routing)?).map_err(|_| ClientError::EngineInvalid)
}

pub(super) fn document(
    profile: &ProxyProfile,
    routing: Option<&RoutingProfile>,
) -> Result<Value, ClientError> {
    let chain = config::entry_chain(profile)?;
    let mut tunnel = json!({
        "auto_route": true,
        "addresses": ["10.233.0.1/30", "fd73:686f:6573::1/126"],
        "mtu": 1500,
        "bootstrap_dns": ["1.1.1.1:53", "9.9.9.9:53"],
        "auto_dns": true,
        "dns_hijack": true
    });
    if cfg!(target_os = "linux") {
        tunnel["device_name"] = json!("blazer0");
    }
    let dns = json!({"servers": [{"url": "tcp://1.1.1.1", "client_chain": chain}]});
    let listener = json!({"tun": tunnel, "dns": dns});
    config::configure_profile_ingress(listener, profile, routing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_normalize::SubscriptionNormalizer;
    use vpn_application::client::ClientNormalizerPort;
    use vpn_domain::routing::{DnsPolicy, RouteAction, RouteRule, RouteTarget, RoutingInput};

    #[test]
    fn managed_tun_keeps_the_selected_outbound_and_routing_policy() {
        let profile = SubscriptionNormalizer
            .normalize(b"socks5://127.0.0.1:1080#Fixture")
            .unwrap()
            .remove(0);
        let routing = fixture_rules();
        let document = document(&profile, Some(&routing)).unwrap();
        let inbound = &document["inbounds"]["blazer-ingress"];
        let tun = &inbound["tun"];
        let policy = &document["routing"]["blazer-ingress"];
        assert_eq!(tun["auto_route"], true);
        assert_eq!(tun["auto_dns"], true);
        assert_eq!(policy["rules"][0]["action"]["type"], "reject");
        assert_eq!(policy["default"]["target"], "blazer-outbound");
        assert_eq!(
            document["outbounds"]["blazer-outbound"]["server"],
            "127.0.0.1:1080"
        );
        assert!(inbound.get("protocol").is_none());
        check_device(tun);
    }
    fn fixture_rules() -> RoutingProfile {
        RoutingProfile {
            overlay: None,
            uuid: "test".into(),
            revision: 1,
            input: RoutingInput {
                anti_dpi: String::new(),
                title: "TUN routing".into(),
                rules: vec![RouteRule {
                    target: RouteTarget::Cidr("198.51.100.0/24".into()),
                    action: RouteAction::Block,
                }],
                dns: DnsPolicy::Automatic,
            },
        }
    }
    fn check_device(tun: &serde_json::Value) {
        if cfg!(target_os = "linux") {
            assert_eq!(tun["device_name"], "blazer0");
        } else {
            assert!(tun.get("device_name").is_none());
        }
    }
}
