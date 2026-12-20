use serde_json::{Value, json};
use vpn_domain::routing::{DnsPolicy, RouteAction, RouteRule, RouteTarget};

pub(super) const PROXY_OUTBOUND: &str = "blazer-outbound";

pub(super) fn route(target: &str) -> Value {
    json!({"type": "route", "target": target})
}

pub(super) fn reject() -> Value {
    json!({"type": "reject"})
}

pub(super) fn render_rule(rule: &RouteRule) -> Result<Value, vpn_domain::client::ClientError> {
    let target = match &rule.target {
        RouteTarget::Domain(name) => json!({"domain": [name]}),
        RouteTarget::DomainSuffix(name) => json!({"domain_suffix": [name]}),
        RouteTarget::Cidr(cidr) => json!({"ip_cidr": [cidr]}),
        RouteTarget::Predicate(json) => crate::client_normalize::policy::predicate(json)?,
    };
    let action = match rule.action {
        RouteAction::Proxy => route(PROXY_OUTBOUND),
        RouteAction::Direct => route("direct"),
        RouteAction::Block => reject(),
    };
    Ok(json!({"match": target, "action": action}))
}

mod overlay;

pub(super) fn apply_anti_dpi(
    document: &mut Value,
    profile: Option<&vpn_domain::routing::RoutingProfile>,
) -> Result<(), vpn_domain::client::ClientError> {
    apply_base(document, profile)?;
    if let Some(overlay) = profile.and_then(|p| p.overlay.as_deref()) {
        overlay::apply(document, overlay)?;
    }
    Ok(())
}

fn apply_base(
    document: &mut Value,
    profile: Option<&vpn_domain::routing::RoutingProfile>,
) -> Result<(), vpn_domain::client::ClientError> {
    let Some(input) = profile.map(|p| &p.input.anti_dpi).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let policy = crate::client_normalize::policy::policy(input)?;
    let rules = document["routing"][super::config::MAIN_INGRESS]["rules"]
        .as_array_mut()
        .ok_or(vpn_domain::client::ClientError::EngineInvalid)?;
    let mut applied = false;
    for rule in rules.iter_mut().filter(|r| r["action"] == route("direct")) {
        let selection = policy["rules"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["match"] == rule["match"]))
            .unwrap_or(&policy);
        for key in ["anti_dpi", "anti_dpi_auto"] {
            if let Some(value) = selection.get(key) {
                rule[key] = value.clone();
                if key == "anti_dpi" {
                    rule["require_anti_dpi"] = json!(true);
                }
                applied = true;
            }
        }
    }
    if applied {
        document["settings"]["anti_dpi_profiles"] = policy["anti_dpi_profiles"].clone();
    }
    Ok(())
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
            anti_dpi: String::new(),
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
        let rules: Vec<_> = policy
            .rules
            .iter()
            .map(render_rule)
            .collect::<Result<_, _>>()
            .unwrap();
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
