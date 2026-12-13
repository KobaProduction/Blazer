use serde_json::{Value, json};
use vpn_domain::routing::{DnsPolicy, RouteAction, RouteRule, RouteTarget};

pub(super) const PROXY_OUTBOUND: &str = "blazer-outbound";

pub(super) fn route(target: &str) -> Value {
    json!({"type": "route", "target": target})
}

pub(super) fn reject() -> Value {
    json!({"type": "reject"})
}

pub(super) fn render_rule(rule: &RouteRule) -> Value {
    let target = match &rule.target {
        RouteTarget::Domain(name) => json!({"domain": [name]}),
        RouteTarget::DomainSuffix(name) => json!({"domain_suffix": [name]}),
        RouteTarget::Cidr(cidr) => json!({"ip_cidr": [cidr]}),
    };
    let action = match rule.action {
        RouteAction::Proxy => route(PROXY_OUTBOUND),
        RouteAction::Direct => route("direct"),
        RouteAction::Block => reject(),
    };
    json!({"match": target, "action": action})
}

pub(super) fn dns_server(policy: &DnsPolicy) -> Option<Value> {
    // Configure the listener's resolver. A remote proxy may resolve its own targets.
    let server = match policy {
        DnsPolicy::Automatic => return None,
        DnsPolicy::System => json!("system"),
        DnsPolicy::Tcp { endpoint } => json!(format!("tcp://{endpoint}")),
        DnsPolicy::Tls {
            endpoint,
            server_name,
        } => json!({"url": format!("tls://{endpoint}"), "server_name": server_name}),
        DnsPolicy::Https {
            endpoint,
            server_name,
            path,
        } => json!({"url": format!("https://{endpoint}{path}"), "server_name": server_name}),
    };
    Some(server)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpn_domain::routing::RoutingInput;

    #[test]
    fn routing_preserves_match_order_and_route_actions() {
        let policy = RoutingInput {
            title: "Route fixture".into(),
            rules: vec![
                RouteRule {
                    target: RouteTarget::Domain("blocked.example".into()),
                    action: RouteAction::Block,
                },
                RouteRule {
                    target: RouteTarget::DomainSuffix("example".into()),
                    action: RouteAction::Direct,
                },
                RouteRule {
                    target: RouteTarget::Cidr("192.0.2.0/24".into()),
                    action: RouteAction::Proxy,
                },
                RouteRule {
                    target: RouteTarget::Cidr("::/0".into()),
                    action: RouteAction::Block,
                },
            ],
            dns: DnsPolicy::Automatic,
        };
        let rules: Vec<_> = policy.rules.iter().map(render_rule).collect();
        assert_eq!(
            json!(rules),
            json!([
                {"match": {"domain": ["blocked.example"]}, "action": {"type": "reject"}},
                {"match": {"domain_suffix": ["example"]}, "action": {"type": "route", "target": "direct"}},
                {"match": {"ip_cidr": ["192.0.2.0/24"]}, "action": {"type": "route", "target": PROXY_OUTBOUND}},
                {"match": {"ip_cidr": ["::/0"]}, "action": {"type": "reject"}}
            ])
        );
    }

    #[test]
    fn routing_dns_keeps_literal_endpoints_and_tls_names_separate() {
        let endpoint = "[2001:db8::53]:8853".parse().unwrap();
        assert_eq!(dns_server(&DnsPolicy::Automatic), None);
        assert_eq!(dns_server(&DnsPolicy::System), Some(json!("system")));
        assert_eq!(
            dns_server(&DnsPolicy::Tcp { endpoint }),
            Some(json!("tcp://[2001:db8::53]:8853"))
        );
        assert_eq!(
            dns_server(&DnsPolicy::Tls {
                endpoint,
                server_name: "dns.example".into()
            }),
            Some(json!({"url": "tls://[2001:db8::53]:8853", "server_name": "dns.example"}))
        );
        assert_eq!(
            dns_server(&DnsPolicy::Https {
                endpoint,
                server_name: "dns.example".into(),
                path: "/dns-query".into(),
            }),
            Some(
                json!({"url": "https://[2001:db8::53]:8853/dns-query", "server_name": "dns.example"})
            )
        );
    }
}
