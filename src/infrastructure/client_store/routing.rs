use super::*;

impl RoutingCatalogDto {
    pub(super) fn from_catalog(catalog: &RoutingCatalog) -> Option<Self> {
        if empty_routing(catalog) {
            return None;
        }
        Some(Self {
            options: (&catalog.options).into(),
            providers: store_map(&catalog.providers),
            profiles: catalog.profiles.iter().map(Into::into).collect(),
            default_profile_uuid: catalog.default_profile_uuid.clone(),
            assignments: store_map(&catalog.assignments),
        })
    }

    pub(super) fn into_catalog(self) -> RoutingCatalog {
        RoutingCatalog {
            options: self.options.into(),
            providers: load_map(self.providers),
            profiles: self.profiles.into_iter().map(Into::into).collect(),
            default_profile_uuid: self.default_profile_uuid,
            assignments: load_map(self.assignments),
        }
    }
}

fn empty_routing(catalog: &RoutingCatalog) -> bool {
    catalog.options == Default::default()
        && catalog.profiles.is_empty()
        && catalog.providers.is_empty()
        && catalog.default_profile_uuid.is_none()
        && catalog.assignments.is_empty()
}
fn store_map<'a, T, U: From<&'a T>>(values: &'a BTreeMap<String, T>) -> BTreeMap<String, U> {
    values
        .iter()
        .map(|(key, value)| (key.clone(), value.into()))
        .collect()
}
fn load_map<T, U: From<T>>(values: BTreeMap<String, T>) -> BTreeMap<String, U> {
    values
        .into_iter()
        .map(|(key, value)| (key, value.into()))
        .collect()
}
impl From<NetworkOptionsDto> for vpn_domain::routing::NetworkOptions {
    fn from(o: NetworkOptionsDto) -> Self {
        Self {
            local_profile: o.local_profile,
            enabled: o.enabled,
            priority: o.priority,
            override_blocks: o.override_blocks,
            replace_provider: o.replace_provider,
            close_on_switch: o.close_on_switch,
            drain_direct: o.drain_direct,
        }
    }
}
impl From<&RoutingAssignment> for RoutingAssignmentDto {
    fn from(assignment: &RoutingAssignment) -> Self {
        Self {
            profile_uuid: assignment.profile_uuid.clone(),
            enabled: assignment.enabled,
            ignore_provider: assignment.ignore_provider,
            anti_dpi_source: assignment.anti_dpi_source.clone(),
        }
    }
}
impl From<RoutingAssignmentDto> for RoutingAssignment {
    fn from(assignment: RoutingAssignmentDto) -> Self {
        Self {
            profile_uuid: assignment.profile_uuid,
            enabled: assignment.enabled,
            ignore_provider: assignment.ignore_provider,
            anti_dpi_source: assignment.anti_dpi_source,
        }
    }
}
impl From<&RoutingProfile> for RoutingProfileDto {
    fn from(profile: &RoutingProfile) -> Self {
        Self {
            uuid: profile.uuid.clone(),
            revision: profile.revision,
            title: profile.input.title.clone(),
            anti_dpi: profile.input.anti_dpi.clone(),
            rules: profile.input.rules.iter().map(RouteRuleDto::from).collect(),
            dns: DnsPolicyDto::from(&profile.input.dns),
        }
    }
}

impl From<RoutingProfileDto> for RoutingProfile {
    fn from(profile: RoutingProfileDto) -> Self {
        Self {
            overlay: None,
            uuid: profile.uuid,
            revision: profile.revision,
            input: RoutingInput {
                anti_dpi: profile.anti_dpi,
                title: profile.title,
                rules: profile.rules.into_iter().map(RouteRule::from).collect(),
                dns: DnsPolicy::from(profile.dns),
            },
        }
    }
}

impl From<&RouteRule> for RouteRuleDto {
    fn from(rule: &RouteRule) -> Self {
        let target = match &rule.target {
            RouteTarget::Domain(name) => RouteTargetDto::Domain(name.clone()),
            RouteTarget::DomainSuffix(name) => RouteTargetDto::DomainSuffix(name.clone()),
            RouteTarget::Cidr(cidr) => RouteTargetDto::Cidr(cidr.clone()),
            RouteTarget::Predicate(data) => RouteTargetDto::Predicate(data.clone()),
        };
        let action = match rule.action {
            RouteAction::Proxy => RouteActionDto::Proxy,
            RouteAction::Direct => RouteActionDto::Direct,
            RouteAction::Block => RouteActionDto::Block,
        };
        Self { target, action }
    }
}

impl From<RouteRuleDto> for RouteRule {
    fn from(rule: RouteRuleDto) -> Self {
        let target = match rule.target {
            RouteTargetDto::Domain(name) => RouteTarget::Domain(name),
            RouteTargetDto::DomainSuffix(name) => RouteTarget::DomainSuffix(name),
            RouteTargetDto::Cidr(cidr) => RouteTarget::Cidr(cidr),
            RouteTargetDto::Predicate(data) => RouteTarget::Predicate(data),
        };
        let action = match rule.action {
            RouteActionDto::Proxy => RouteAction::Proxy,
            RouteActionDto::Direct => RouteAction::Direct,
            RouteActionDto::Block => RouteAction::Block,
        };
        Self { target, action }
    }
}

// The DNS DTO mirrors the domain variants and owns every field.
macro_rules! dns_variants {
    ($($variant:ident $( { $($field:ident),+ } )?),+ $(,)?) => {
        impl From<&DnsPolicy> for DnsPolicyDto {
            fn from(dns: &DnsPolicy) -> Self {
                match dns.clone() {
                    $( DnsPolicy::$variant $( { $($field),+ } )? => Self::$variant $( { $($field),+ } )?, )+
                }
            }
        }
        impl From<DnsPolicyDto> for DnsPolicy {
            fn from(dns: DnsPolicyDto) -> Self {
                match dns {
                    $( DnsPolicyDto::$variant $( { $($field),+ } )? => Self::$variant $( { $($field),+ } )?, )+
                }
            }
        }
    };
}
dns_variants! {
    Automatic,
    System,
    Bootstrap { endpoint, path },
    Tcp { endpoint },
    Tls { endpoint, server_name },
    Https { endpoint, server_name, path },
}
