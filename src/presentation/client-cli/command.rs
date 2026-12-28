use std::io::Read;

use client_core::{
    ClientCommand, ClientError, ConnectionMode, DnsPolicy, Language, MAX_SUBSCRIPTION_BYTES,
    ProbeHttpMethod, ProbeMethod, ProbeSettings, ProbeStrategy, RouteAction, RouteRule,
    RouteTarget, RoutingAssignment, RoutingCatalog, RoutingInput,
};

const MAX_SUBSCRIPTION_URL_BYTES: usize = 8192;

pub enum Action {
    Status,
    Profiles,
    Subscriptions,
    Settings,
    PingSettings,
    Diagnostics,
    Routing(Option<String>),
    ExportWireGuard(String),
    ExportAntiDpi(String),
    Serve(ConnectionMode),
    Execute(Operation),
}

pub enum Operation {
    Import,
    WireGuardEdit(String),
    AddSubscription(String),
    EditSubscription { uuid: String, title: String },
    SetFallback(String),
    Probe(String),
    ProbeProfiles(Option<String>),
    SetProbeSettings { settings: ProbeSettings, tun: bool },
    SetAntiDpi(String),
    SelectAntiDpi(String, String),
    SaveRoutingProfile { uuid: Option<String>, title: String },
    CopyRoutingProfile { source_uuid: String, title: String },
    Submit(ClientCommand),
}

pub enum Completion {
    Imported,
    Probe(String),
    ProbeProfiles,
    RoutingSaved,
    Updated,
}

impl Action {
    pub fn parse(args: &[&str]) -> Result<Option<Self>, ()> {
        if matches!(args, [] | ["-h" | "--help"]) {
            return Ok(None);
        }
        let action = match args {
            ["status"] => Self::Status,
            ["profiles"] => Self::Profiles,
            ["subscriptions"] => Self::Subscriptions,
            ["settings"] => Self::Settings,
            ["ping-settings"] => Self::PingSettings,
            ["diagnostics"] => Self::Diagnostics,
            _ => Self::connection_or_edit(args)?,
        };
        Ok(Some(action))
    }

    fn connection_or_edit(args: &[&str]) -> Result<Self, ()> {
        Ok(match args {
            ["proxy"] => Self::Serve(ConnectionMode::LocalProxy),
            ["tun"] => Self::Serve(ConnectionMode::Tun),
            ["system-proxy"] => Self::Serve(ConnectionMode::SystemProxy),
            _ => Self::edit(args)?,
        })
    }

    fn edit(args: &[&str]) -> Result<Self, ()> {
        Ok(match args {
            ["profiles", "test", "manual"] => Self::Execute(Operation::ProbeProfiles(Some(
                client_core::MANUAL_GROUP.into(),
            ))),
            ["profiles", "test"] => Self::Execute(Operation::ProbeProfiles(None)),
            ["wireguard", "edit", id] => Self::Execute(Operation::WireGuardEdit((*id).into())),
            ["wireguard", "export", id] => Self::ExportWireGuard((*id).into()),
            ["wireguard", "import"] => Self::Execute(Operation::Import),
            ["import"] => Self::Execute(Operation::Import),
            ["profile", action, uuid] => Self::Execute(profile_command(action, uuid)?),
            ["subscription", rest @ ..] => Self::Execute(subscription_command(rest)?),
            _ => Self::routing(args)?,
        })
    }

    fn routing(args: &[&str]) -> Result<Self, ()> {
        Ok(match args {
            ["anti-dpi", "export", id] => Self::ExportAntiDpi((*id).into()),
            ["anti-dpi", "show", uuid] => Self::Routing(Some((*uuid).into())),
            ["anti-dpi", "set", uuid] => Self::Execute(Operation::SetAntiDpi((*uuid).into())),
            ["anti-dpi", "source", source, choice] => {
                Self::Execute(Operation::SelectAntiDpi((*source).into(), (*choice).into()))
            }
            ["routing"] => Self::Routing(None),
            ["routing", "show", uuid] => Self::Routing(Some((*uuid).into())),
            ["routing", rest @ ..] => Self::Execute(routing_command(rest)?),
            _ => Self::settings(args)?,
        })
    }

    fn settings(args: &[&str]) -> Result<Self, ()> {
        match args {
            ["ping-settings", "tun", rest @ ..] => Self::probe(rest, true),
            ["ping-settings", rest @ ..] => Self::probe(rest, false),
            ["local-proxy-port", port] => Ok(Self::submit(ClientCommand::SetLocalProxyPort {
                port: port.parse().map_err(|_| ())?,
            })),
            ["language", language] => Ok(Self::submit(ClientCommand::SetLanguage {
                language: parse_language(language)?,
            })),
            ["mode", mode] => Ok(Self::submit(ClientCommand::SetConnectionMode {
                mode: parse_mode(mode)?,
            })),
            _ => Err(()),
        }
    }

    fn submit(command: ClientCommand) -> Self {
        Self::Execute(Operation::Submit(command))
    }

    fn probe(args: &[&str], tun: bool) -> Result<Self, ()> {
        Ok(Self::Execute(Operation::SetProbeSettings {
            settings: parse_probe_settings(args)?,
            tun,
        }))
    }
}

fn profile_command(action: &str, uuid: &str) -> Result<Operation, ()> {
    let profile_uuid = uuid.to_owned();
    match action {
        "select" => Ok(Operation::Submit(ClientCommand::SelectProfile {
            profile_uuid,
        })),
        "remove" => Ok(Operation::Submit(ClientCommand::RemoveProfile {
            profile_uuid,
        })),
        "test" => Ok(Operation::Probe(profile_uuid)),
        _ => Err(()),
    }
}

fn parse_probe_settings(args: &[&str]) -> Result<ProbeSettings, ()> {
    let [method, http_method, timeout_ms, warmup, attempts, strategy] = args else {
        return Err(());
    };
    let settings = ProbeSettings {
        method: probe_method(method)?,
        http_method: http_method_name(http_method)?,
        timeout_ms: timeout_ms.parse().map_err(|_| ())?,
        warmup: match *warmup {
            "warmup" => true,
            "cold" => false,
            _ => return Err(()),
        },
        attempts: attempts.parse().map_err(|_| ())?,
        strategy: parse_probe_strategy(strategy)?,
        ..ProbeSettings::default()
    };
    settings.validate().map_err(|_| ())?;
    Ok(settings)
}

fn probe_method(value: &str) -> Result<ProbeMethod, ()> {
    Ok(match value {
        "auto" => ProbeMethod::Automatic,
        "tcp" => ProbeMethod::Tcp,
        "icmp" => ProbeMethod::Icmp,
        "proxy" => ProbeMethod::Proxy,
        _ => return Err(()),
    })
}

fn http_method_name(value: &str) -> Result<ProbeHttpMethod, ()> {
    Ok(match value {
        "get" => ProbeHttpMethod::Get,
        "head" => ProbeHttpMethod::Head,
        _ => return Err(()),
    })
}

fn parse_probe_strategy(value: &str) -> Result<ProbeStrategy, ()> {
    match value {
        "last" => Ok(ProbeStrategy::Last),
        "min" => Ok(ProbeStrategy::Minimum),
        "average" => Ok(ProbeStrategy::Average),
        "median" => Ok(ProbeStrategy::Median),
        _ => Err(()),
    }
}

fn subscription_command(args: &[&str]) -> Result<Operation, ()> {
    match args {
        ["add", title] => Ok(Operation::AddSubscription((*title).into())),
        ["edit", uuid, title] => Ok(Operation::EditSubscription {
            uuid: (*uuid).into(),
            title: (*title).into(),
        }),
        ["fallback", uuid] => Ok(Operation::SetFallback((*uuid).into())),
        ["test", uuid] => Ok(Operation::ProbeProfiles(Some((*uuid).into()))),
        _ => subscription_edit(args).map(Operation::Submit),
    }
}

fn subscription_edit(args: &[&str]) -> Result<ClientCommand, ()> {
    Ok(match args {
        ["rename", uuid, title] => ClientCommand::RenameSubscription {
            subscription_uuid: (*uuid).into(),
            title: (*title).into(),
        },

        ["refresh", uuid] => ClientCommand::RefreshSubscription {
            subscription_uuid: (*uuid).into(),
        },

        ["remove", uuid] => ClientCommand::RemoveSubscription {
            subscription_uuid: (*uuid).into(),
        },
        _ => return provider_change(args),
    })
}

fn provider_change(args: &[&str]) -> Result<ClientCommand, ()> {
    Ok(match args {
        ["clear-fallback", uuid] => ClientCommand::SetSubscriptionFallback {
            subscription_uuid: (*uuid).into(),
            url: None,
        },
        ["approve", uuid, nonce] => ClientCommand::ApproveProviderChange {
            subscription_uuid: (*uuid).into(),
            nonce: (*nonce).into(),
        },
        ["reject", uuid, nonce] => ClientCommand::RejectProviderChange {
            subscription_uuid: (*uuid).into(),
            nonce: (*nonce).into(),
        },
        _ => return Err(()),
    })
}

fn parse_language(value: &str) -> Result<Language, ()> {
    match value {
        "ru" => Ok(Language::Russian),
        "en" => Ok(Language::English),
        _ => Err(()),
    }
}

fn routing_command(args: &[&str]) -> Result<Operation, ()> {
    match args {
        ["add", title] => Ok(Operation::SaveRoutingProfile {
            uuid: None,
            title: (*title).into(),
        }),
        ["edit", uuid, title] => Ok(Operation::SaveRoutingProfile {
            uuid: Some((*uuid).into()),
            title: (*title).into(),
        }),
        ["copy", uuid, title] => Ok(Operation::CopyRoutingProfile {
            source_uuid: (*uuid).into(),
            title: (*title).into(),
        }),
        _ => routing_edit(args).map(Operation::Submit),
    }
}

fn routing_edit(args: &[&str]) -> Result<ClientCommand, ()> {
    Ok(match args {
        ["remove", uuid] => ClientCommand::RemoveRoutingProfile {
            profile_uuid: (*uuid).into(),
        },
        ["source", scope, choice @ ("auto" | "global" | "off")] => routing_source(scope, choice),
        ["assign", scope, uuid, state] => assign(scope, uuid, state)?,
        ["dns", uuid, policy @ ..] => ClientCommand::SetDnsPolicy {
            profile_uuid: (*uuid).into(),
            policy: parse_dns(policy)?,
        },
        _ => return Err(()),
    })
}

fn routing_source(scope: &str, choice: &str) -> ClientCommand {
    ClientCommand::SetRoutingAssignment {
        subscription_uuid: Some(scope.into()),
        assignment: RoutingAssignment {
            enabled: choice == "off",
            ignore_provider: choice != "auto",
            ..Default::default()
        },
    }
}

fn assign(scope: &str, uuid: &str, state: &str) -> Result<ClientCommand, ()> {
    let enabled = match state {
        "enabled" => true,
        "disabled" => false,
        _ => return Err(()),
    };
    Ok(ClientCommand::SetRoutingAssignment {
        subscription_uuid: (scope != "global").then(|| scope.into()),
        assignment: RoutingAssignment {
            profile_uuid: (uuid != "none").then(|| uuid.into()),
            enabled,
            ignore_provider: false,
            anti_dpi_source: None,
        },
    })
}

fn parse_dns(args: &[&str]) -> Result<DnsPolicy, ()> {
    let address = |value: &str| value.parse().map_err(|_| ());
    match args {
        ["bootstrap", ip, path] => Ok(DnsPolicy::Bootstrap {
            endpoint: address(ip)?,
            path: (*path).into(),
        }),
        ["automatic"] => Ok(DnsPolicy::Automatic),
        ["system"] => Ok(DnsPolicy::System),
        ["tcp", endpoint] => Ok(DnsPolicy::Tcp {
            endpoint: address(endpoint)?,
        }),
        ["tls", ip, name] => Ok(DnsPolicy::Tls {
            endpoint: address(ip)?,
            server_name: (*name).into(),
        }),
        ["https", ip, name, path] => https_policy(ip, name, path),
        _ => Err(()),
    }
}

fn https_policy(ip: &str, name: &str, path: &str) -> Result<DnsPolicy, ()> {
    Ok(DnsPolicy::Https {
        endpoint: ip.parse().map_err(|_| ())?,
        server_name: name.into(),
        path: path.into(),
    })
}

fn read_routing(input: impl Read, title: String) -> Result<RoutingInput, ClientError> {
    let text = read_text(input, MAX_SUBSCRIPTION_BYTES)?;
    let mut dns = None;
    let mut rules = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let words: Vec<_> = line.split_whitespace().collect();
        match words.as_slice() {
            ["dns", policy @ ..] if dns.is_none() => {
                dns = Some(parse_dns(policy).map_err(|()| ClientError::InvalidInput)?);
            }
            [action, kind, value] => rules.push(parse_rule(action, kind, value)?),
            _ => return Err(ClientError::InvalidInput),
        }
    }
    Ok(RoutingInput {
        anti_dpi: String::new(),
        title,
        rules,
        dns: dns.unwrap_or(DnsPolicy::Automatic),
    })
}

fn parse_rule(action: &str, kind: &str, value: &str) -> Result<RouteRule, ClientError> {
    let action = match action {
        "proxy" => RouteAction::Proxy,
        "direct" => RouteAction::Direct,
        "block" => RouteAction::Block,
        _ => return Err(ClientError::InvalidInput),
    };
    let target = match kind {
        "domain" => RouteTarget::Domain(value.into()),
        "suffix" => RouteTarget::DomainSuffix(value.into()),
        "cidr" => RouteTarget::Cidr(value.into()),
        "json" => RouteTarget::Predicate(value.into()),
        _ => return Err(ClientError::InvalidInput),
    };
    Ok(RouteRule { target, action })
}

fn parse_mode(value: &str) -> Result<ConnectionMode, ()> {
    match value {
        "proxy" => Ok(ConnectionMode::LocalProxy),
        "system-proxy" => Ok(ConnectionMode::SystemProxy),
        "tun" => Ok(ConnectionMode::Tun),
        _ => Err(()),
    }
}

mod request;

fn read_url(input: impl Read) -> Result<String, ClientError> {
    let incoming = read_text(input, MAX_SUBSCRIPTION_URL_BYTES)?;
    let url = incoming.trim();
    if url.is_empty() {
        return Err(ClientError::InvalidInput);
    }
    Ok(url.to_owned())
}

fn read_text(input: impl Read, limit: usize) -> Result<String, ClientError> {
    let mut bytes = Vec::new();
    input
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| ClientError::InvalidInput)?;
    if bytes.len() > limit {
        return Err(ClientError::PayloadTooLarge);
    }
    String::from_utf8(bytes).map_err(|_| ClientError::InvalidInput)
}

#[cfg(test)]
mod tests;
