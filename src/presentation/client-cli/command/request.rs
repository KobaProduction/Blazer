use super::*;

impl Operation {
    pub fn request(
        self,
        stdin: impl Read,
        routing: &RoutingCatalog,
        probe: &ProbeSettings,
    ) -> Result<(ClientCommand, Completion), ClientError> {
        let command = match self {
            Self::WireGuardEdit(profile_uuid) => ClientCommand::UpdateProfile {
                profile_uuid,
                title: None,
                text: client_core::Secret::new(read_text(stdin, MAX_SUBSCRIPTION_BYTES)?),
            },
            Self::Import => {
                return Ok((
                    ClientCommand::ImportText {
                        title: "Imported profile".to_owned(),
                        text: read_text(stdin, MAX_SUBSCRIPTION_BYTES)?,
                    },
                    Completion::Imported,
                ));
            }
            other => return other.service_request(stdin, routing, probe),
        };
        Ok((command, Completion::Updated))
    }

    fn service_request(
        self,
        stdin: impl Read,
        routing: &RoutingCatalog,
        probe: &ProbeSettings,
    ) -> Result<(ClientCommand, Completion), ClientError> {
        let command = match self {
            Self::SetProbeSettings { settings, tun } => {
                configure_probe(stdin, settings, tun, probe)?
            }
            Self::Probe(profile_uuid) => {
                let command = ClientCommand::ProbeProfile {
                    profile_uuid: profile_uuid.clone(),
                };
                return Ok((command, Completion::Probe(profile_uuid)));
            }
            Self::ProbeProfiles(subscription_uuid) => {
                let command = ClientCommand::ProbeProfiles { subscription_uuid };
                return Ok((command, Completion::ProbeProfiles));
            }
            other => other.edit(stdin, routing)?,
        };
        let completion = completion(&command);
        Ok((command, completion))
    }

    fn edit(
        self,
        stdin: impl Read,
        routing: &RoutingCatalog,
    ) -> Result<ClientCommand, ClientError> {
        Ok(match self {
            Self::AddSubscription(title) => ClientCommand::AddSubscription {
                title,
                url: read_url(stdin)?,
            },
            Self::EditSubscription { uuid, title } => ClientCommand::UpdateSubscription {
                subscription_uuid: uuid,
                title,
                url: read_url(stdin)?,
            },
            Self::SetFallback(uuid) => ClientCommand::SetSubscriptionFallback {
                subscription_uuid: uuid,
                url: Some(read_url(stdin)?),
            },
            other => other.routing(stdin, routing)?,
        })
    }

    fn routing(
        self,
        stdin: impl Read,
        routing: &RoutingCatalog,
    ) -> Result<ClientCommand, ClientError> {
        Ok(match self {
            Self::SetAntiDpi(uuid) => set_anti_dpi(stdin, routing, uuid)?,
            Self::SelectAntiDpi(source, choice) => select_anti_dpi(routing, source, choice),
            Self::SaveRoutingProfile { uuid, title } => {
                let mut profile = read_routing(stdin, title)?;
                if let Some(old) = uuid.as_deref().and_then(|id| routing.lookup(id)) {
                    profile.anti_dpi.clone_from(&old.input.anti_dpi);
                }
                ClientCommand::SaveRoutingProfile { uuid, profile }
            }
            Self::CopyRoutingProfile { source_uuid, title } => {
                copy_profile(routing, source_uuid, title)?
            }
            Self::Submit(command) => prepare_submission(command, routing),
            _ => return Err(ClientError::InvalidInput),
        })
    }
}

fn completion(command: &ClientCommand) -> Completion {
    if matches!(
        command,
        ClientCommand::SaveRoutingProfile { .. } | ClientCommand::SetDnsPolicy { .. }
    ) {
        Completion::RoutingSaved
    } else {
        Completion::Updated
    }
}

fn configure_probe(
    stdin: impl Read,
    mut settings: ProbeSettings,
    tun: bool,
    probe: &ProbeSettings,
) -> Result<ClientCommand, ClientError> {
    if settings.method == ProbeMethod::Icmp {
        settings.icmp_target = read_text(stdin, 64)?.trim().to_owned();
        settings.url.clone_from(&probe.url);
    } else {
        settings.url = read_url(stdin)?;
        settings.icmp_target.clone_from(&probe.icmp_target);
    }
    if tun {
        settings.tun_method = settings.method;
        settings.method = probe.method;
    } else {
        settings.tun_method = probe.tun_method;
    }
    settings.validate()?;
    Ok(ClientCommand::SetProbeSettings { settings })
}

fn set_anti_dpi(
    stdin: impl Read,
    routing: &RoutingCatalog,
    uuid: String,
) -> Result<ClientCommand, ClientError> {
    let mut profile = routing
        .lookup(&uuid)
        .ok_or(ClientError::RoutingProfileMissing)?
        .input
        .clone();
    profile.anti_dpi = read_text(stdin, 65536)?.trim().to_owned();
    Ok(ClientCommand::SaveRoutingProfile {
        uuid: Some(uuid),
        profile,
    })
}

fn select_anti_dpi(routing: &RoutingCatalog, source: String, choice: String) -> ClientCommand {
    let mut assignment = routing
        .assignments
        .get(&source)
        .cloned()
        .unwrap_or_default();
    assignment.anti_dpi_source = (choice != "auto").then_some(choice);
    ClientCommand::SetRoutingAssignment {
        subscription_uuid: Some(source),
        assignment,
    }
}

fn copy_profile(
    routing: &RoutingCatalog,
    source_uuid: String,
    title: String,
) -> Result<ClientCommand, ClientError> {
    let mut profile = routing
        .lookup(&source_uuid)
        .ok_or(ClientError::RoutingProfileMissing)?
        .input
        .clone();
    profile.title = title;
    Ok(ClientCommand::SaveRoutingProfile {
        uuid: None,
        profile,
    })
}

fn prepare_submission(mut command: ClientCommand, routing: &RoutingCatalog) -> ClientCommand {
    if let ClientCommand::SetRoutingAssignment {
        subscription_uuid,
        assignment,
    } = &mut command
    {
        assignment.anti_dpi_source = subscription_uuid
            .as_ref()
            .and_then(|id| routing.assignments.get(id))
            .and_then(|a| a.anti_dpi_source.clone());
    }
    command
}
