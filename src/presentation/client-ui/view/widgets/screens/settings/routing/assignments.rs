use super::*;

impl<'a> ViewFrame<'a> {
    pub(super) fn routing_subscriptions(&mut self, ui: &mut egui::Ui) {
        for source in &self.snapshot.subscriptions {
            let uuid = &source.subscription_uuid;
            let catalog = &self.snapshot.routing.catalog;
            let profile = catalog
                .assignments
                .get(uuid)
                .and_then(|assignment| assignment.profile_uuid.as_deref())
                .and_then(|profile_uuid| catalog.lookup(profile_uuid));
            ui.push_id(uuid, |ui| {
                self.routing_link(ui, uuid, &source.title, profile)
            });
        }
    }

    fn routing_link(
        &mut self,
        ui: &mut egui::Ui,
        uuid: &str,
        title: &str,
        profile: Option<&RoutingProfile>,
    ) {
        let (mut open_context, mut open_profile) = (false, false);
        group(ui, Some(title), |ui| {
            open_context = link_row(ui, self.tr(Key::Routing));
            if let Some(profile) = profile {
                divider(ui);
                open_profile = link_row(ui, &profile.input.title);
            }
        });
        if open_context || open_profile {
            self.view.open_subscription_routing(uuid);
        }
        if open_profile && let Some(profile) = profile {
            self.open_routing_editor(
                Some(RoutingProfileDraft::from_profile(profile)),
                SettingsPage::SubscriptionRouting,
            );
        }
    }

    pub(in super::super) fn subscription_routing(&mut self, ui: &mut egui::Ui) {
        let Some(source) = self.snapshot.subscriptions.iter().find(|source| {
            self.view.subscription_routing_uuid.as_deref() == Some(&source.subscription_uuid)
        }) else {
            ui.weak(self.tr(Key::SubscriptionMissing));
            return;
        };
        let uuid = &source.subscription_uuid;
        let current = self.current_assignment(uuid);
        let mut assignment = current.clone();
        ui.label(&source.title);
        self.provider_policy(ui, uuid);
        ui.add_enabled_ui(self.routing_writable(), |ui| {
            self.policy_source(ui, uuid, &mut assignment)
        });
        let open = self.rule_choices(ui, &mut assignment);
        self.save_assignment(uuid, current, assignment);
        if let Some(profile) = open {
            self.open_routing_editor(Some(profile), SettingsPage::SubscriptionRouting);
        }
    }

    fn current_assignment(&self, uuid: &str) -> RoutingAssignment {
        self.snapshot
            .routing
            .catalog
            .assignments
            .get(uuid)
            .cloned()
            .unwrap_or_default()
    }

    fn provider_policy(&self, ui: &mut egui::Ui, uuid: &str) {
        let catalog = &self.snapshot.routing.catalog;
        if !self
            .snapshot
            .provider_subscriptions
            .iter()
            .any(|p| p.subscription_uuid == uuid && p.raw_config_hidden)
            && let Some(policy) = catalog.providers.get(uuid)
        {
            ui.collapsing(self.tr(Key::RoutingFromProvider), |ui| {
                ui.label(&policy.input.title);
                for rule in &policy.input.rules {
                    ui.monospace(format!("{:?} → {:?}", rule.target, rule.action));
                }
                if !policy.input.anti_dpi.is_empty() {
                    ui.monospace(&policy.input.anti_dpi);
                }
            });
        }
    }

    fn policy_source(&self, ui: &mut egui::Ui, uuid: &str, assignment: &mut RoutingAssignment) {
        let catalog = &self.snapshot.routing.catalog;
        ui.label("Anti-DPI");
        ui.selectable_value(
            &mut assignment.anti_dpi_source,
            None,
            self.tr(Key::Automatic),
        );
        if catalog
            .providers
            .get(uuid)
            .is_some_and(|p| !p.input.anti_dpi.is_empty())
        {
            self.required_policy(ui);
            return;
        }
        self.select_policy(ui, &mut assignment.anti_dpi_source);
    }

    fn required_policy(&self, ui: &mut egui::Ui) {
        let catalog = &self.snapshot.routing.catalog;
        let origin = if catalog.options.enabled && catalog.options.replace_provider {
            catalog
                .local()
                .map(|p| p.input.title.as_str())
                .unwrap_or_default()
        } else {
            self.tr(Key::RoutingFromProvider)
        };
        ui.label(format!("Anti-DPI · {origin}"));
        ui.weak(self.tr(Key::AntiDpiRequired));
    }

    fn select_policy(&self, ui: &mut egui::Ui, source: &mut Option<String>) {
        let catalog = &self.snapshot.routing.catalog;
        ui.selectable_value(source, Some("off".into()), self.tr(Key::SettingDisabled));
        ui.selectable_value(
            source,
            Some("global".into()),
            self.tr(Key::RoutingUseGlobal),
        );

        for profile in &catalog.profiles {
            if !profile.input.anti_dpi.is_empty() {
                ui.selectable_value(source, Some(profile.uuid.clone()), &profile.input.title);
            }
        }
    }

    fn rule_choices(
        &self,
        ui: &mut egui::Ui,
        assignment: &mut RoutingAssignment,
    ) -> Option<RoutingProfileDraft> {
        let catalog = &self.snapshot.routing.catalog;
        let mut open = None;
        group(ui, Some(self.tr(Key::RoutingRuleSelection)), |ui| {
            let writable = self.routing_writable();
            self.default_rules(ui, assignment, writable);
            for profile in &catalog.profiles {
                divider(ui);
                let label = profile.input.title.as_str();
                if subscription_rule(
                    ui,
                    label,
                    Some(&profile.uuid),
                    &mut assignment.profile_uuid,
                    writable,
                ) {
                    open = Some(RoutingProfileDraft::from_profile(profile));
                }
            }
        });
        open
    }

    fn default_rules(&self, ui: &mut egui::Ui, assignment: &mut RoutingAssignment, writable: bool) {
        for (key, enabled, ignore) in [
            (Key::Automatic, false, false),
            (Key::RoutingUseGlobal, false, true),
            (Key::RoutingOff, true, true),
        ] {
            let selected = assignment.profile_uuid.is_none()
                && (assignment.enabled, assignment.ignore_provider) == (enabled, ignore);
            if ui
                .add_enabled(writable, egui::RadioButton::new(selected, self.tr(key)))
                .clicked()
            {
                assignment.profile_uuid = None;
                assignment.enabled = enabled;
                assignment.ignore_provider = ignore;
            }
        }
    }

    fn save_assignment(
        &mut self,
        uuid: &str,
        current: RoutingAssignment,
        mut assignment: RoutingAssignment,
    ) {
        if assignment.profile_uuid.is_some() && assignment.profile_uuid != current.profile_uuid {
            assignment.enabled = true;
            assignment.ignore_provider = false;
        }
        if assignment != current {
            self.emit(Intent::SetRoutingAssignment {
                subscription_uuid: Some(uuid.to_owned()),
                assignment,
            });
        }
    }
}
