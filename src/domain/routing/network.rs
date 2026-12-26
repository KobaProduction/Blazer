use super::{RouteAction, RouteRule, RouteTarget, RoutingCatalog, RoutingInput, RoutingProfile};
use crate::client::{
    CatalogProfile, ClientError, GraphOutbound, GraphOutboundKind, GraphTarget, ProxyGraph,
    ProxyProfile, ProxyProtocol, ProxySecurity, ProxyTransport,
};

pub const LOCAL_ANTI_DPI: &str = "local-anti-dpi";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowPolicy {
    Recheck,
    Drain,
    Close,
}

impl FlowPolicy {
    pub fn name(self) -> &'static str {
        match self {
            Self::Recheck => "recheck",
            Self::Drain => "drain",
            Self::Close => "close",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NetworkOptions {
    pub local_profile: Option<String>,
    pub enabled: bool,
    pub priority: bool,
    pub override_blocks: bool,
    pub replace_provider: bool,
    pub close_on_switch: bool,
    pub drain_direct: bool,
}

impl NetworkOptions {
    pub fn switch(&self, old: &str, new: &str) -> FlowPolicy {
        if old == new {
            return FlowPolicy::Recheck;
        }
        let close = if old == LOCAL_ANTI_DPI || new == LOCAL_ANTI_DPI {
            !self.drain_direct
        } else {
            self.close_on_switch
        };
        if close {
            FlowPolicy::Close
        } else {
            FlowPolicy::Drain
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overlay {
    pub provider: Option<RoutingInput>,
    pub local: Option<RoutingInput>,
    pub priority: bool,
    pub override_blocks: bool,
    pub replace_provider: bool,
}

impl RoutingCatalog {
    pub fn local(&self) -> Option<&RoutingProfile> {
        self.options
            .local_profile
            .as_deref()
            .and_then(|id| self.lookup(id))
            .filter(|profile| !profile.input.anti_dpi.is_empty())
    }

    pub fn check_options(&self) -> Result<(), ClientError> {
        if (self.options.enabled || self.options.local_profile.is_some()) && self.local().is_none()
        {
            return Err(ClientError::RoutingProfileMissing);
        }
        Ok(())
    }

    pub fn for_profile(&self, item: &CatalogProfile) -> Option<RoutingProfile> {
        if item.profile.profile_uuid != LOCAL_ANTI_DPI {
            return self.resolved(item.subscription_uuid.as_deref());
        }
        let mut local = self.local()?.clone();
        local
            .input
            .rules
            .retain(|rule| rule.action == RouteAction::Direct);
        if local.input.rules.is_empty() {
            local.input.rules.push(RouteRule {
                target: RouteTarget::Predicate(r#"{"any_destination":true}"#.into()),
                action: RouteAction::Direct,
            });
        }
        Some(local)
    }

    fn provider_overlay(&self, source: Option<&str>) -> Option<RoutingInput> {
        let options = &self.options;
        source
            .and_then(|id| self.providers.get(id))
            .filter(|p| {
                (!p.input.anti_dpi.is_empty()
                    && p.input
                        .rules
                        .iter()
                        .any(|rule| rule.action == RouteAction::Direct))
                    || (options.enabled && options.priority)
            })
            .map(|p| p.input.clone())
    }
    pub(super) fn overlay(&self, source: Option<&str>) -> Option<Box<Overlay>> {
        let options = &self.options;
        let provider = self.provider_overlay(source);
        let local = self
            .local()
            .filter(|_| {
                options.enabled
                    && (options.priority || options.replace_provider && provider.is_some())
            })
            .map(|p| p.input.clone());
        if provider.is_none() && local.is_none() {
            return None;
        }
        Some(Box::new(Overlay {
            provider,
            local,
            priority: options.enabled && options.priority,
            override_blocks: options.override_blocks,
            replace_provider: options.enabled && options.replace_provider,
        }))
    }
}

fn local_graph() -> ProxyGraph {
    ProxyGraph {
        outbounds: vec![GraphOutbound {
            tag: "local".into(),
            kind: GraphOutboundKind::Direct,
        }],
        groups: Vec::new(),
        rules: Vec::new(),
        default_target: GraphTarget::Outbound("local".into()),
        dns: Default::default(),
        observatory: None,
    }
}
pub fn standalone_profile() -> CatalogProfile {
    let graph = local_graph();
    CatalogProfile {
        subscription_uuid: None,
        profile: ProxyProfile {
            profile_uuid: LOCAL_ANTI_DPI.into(),
            name: "Anti-DPI".into(),
            source: None,
            host: "localhost".into(),
            port: 0,
            protocol: ProxyProtocol::Graph(Box::new(graph)),
            transport: ProxyTransport::Tcp,
            security: ProxySecurity::None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switch_preferences_are_independent() {
        let mut options = NetworkOptions::default();
        assert_eq!(options.switch("a", "b"), FlowPolicy::Drain);
        assert_eq!(options.switch("a", LOCAL_ANTI_DPI), FlowPolicy::Close);
        options.drain_direct = true;
        options.close_on_switch = true;
        assert_eq!(options.switch(LOCAL_ANTI_DPI, "b"), FlowPolicy::Drain);
        assert_eq!(options.switch("a", "b"), FlowPolicy::Close);
        assert_eq!(options.switch("a", "a"), FlowPolicy::Recheck);
    }
}
