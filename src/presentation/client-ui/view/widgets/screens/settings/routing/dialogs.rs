use super::*;

impl<'a> ViewFrame<'a> {
    pub(in super::super) fn routing_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(dialog) = self.view.settings.routing.dialog.take() else {
            return;
        };
        self.view.settings.routing.dialog = match dialog {
            RoutingDialog::ChooseGroup { subscription_uuid } => {
                self.routing_destination_dialog(ui, subscription_uuid)
            }
            RoutingDialog::Title {
                subscription_uuid,
                title,
            } => self.routing_title_dialog(ui, subscription_uuid, title),
            RoutingDialog::CopyFromSubscription(source) => self.copy_routing_dialog(ui, source),
            RoutingDialog::Remove {
                profile_uuid,
                title,
            } => self.remove_routing_dialog(ui, profile_uuid, title),
        };
    }

    fn routing_destination_dialog(
        &self,
        ui: &mut egui::Ui,
        mut subscription_uuid: Option<String>,
    ) -> Option<RoutingDialog> {
        let modal = egui::Modal::new(ui.make_persistent_id("routing-destination"))
            .show(ui.ctx(), |ui| {
                self.destination_form(ui, &mut subscription_uuid)
            });
        if modal.inner.confirm {
            Some(RoutingDialog::Title {
                subscription_uuid,
                title: String::new(),
            })
        } else {
            (!modal.inner.cancel && !modal.should_close())
                .then_some(RoutingDialog::ChooseGroup { subscription_uuid })
        }
    }

    fn destination_form(
        &self,
        ui: &mut egui::Ui,
        subscription_uuid: &mut Option<String>,
    ) -> editor::DialogButtons {
        ui.set_width(routing_dialog_width(ui));
        ui.heading(self.tr(Key::RoutingEditGroup));
        let label = self.destination_label(subscription_uuid.as_deref());
        selector(
            ui,
            "routing-destination-choice",
            ui.available_width(),
            label,
            |ui| self.destination_choices(ui, subscription_uuid),
        );
        dialog_buttons(
            ui,
            self.view.locale,
            Key::RoutingNext,
            self.routing_writable(),
        )
    }

    fn destination_label(&self, uuid: Option<&str>) -> &str {
        let source = self
            .snapshot
            .subscriptions
            .iter()
            .find(|source| Some(source.subscription_uuid.as_str()) == uuid);
        source.map_or(self.tr(Key::RoutingManualGroup), |source| {
            source.title.as_str()
        })
    }

    fn destination_choices(&self, ui: &mut egui::Ui, subscription_uuid: &mut Option<String>) {
        select_value(
            ui,
            subscription_uuid,
            None,
            self.tr(Key::RoutingManualGroup),
        );
        for source in &self.snapshot.subscriptions {
            select_value(
                ui,
                subscription_uuid,
                Some(source.subscription_uuid.clone()),
                &source.title,
            );
        }
    }

    fn routing_title_dialog(
        &mut self,
        ui: &mut egui::Ui,
        subscription_uuid: Option<String>,
        mut title: String,
    ) -> Option<RoutingDialog> {
        let modal = egui::Modal::new(ui.make_persistent_id("routing-title"))
            .show(ui.ctx(), |ui| self.title_form(ui, &mut title));
        if modal.inner.confirm {
            self.create_routing_profile(subscription_uuid, title);
            return None;
        }
        (!modal.inner.cancel && !modal.should_close()).then_some(RoutingDialog::Title {
            subscription_uuid,
            title,
        })
    }

    fn title_form(&self, ui: &mut egui::Ui, title: &mut String) -> editor::DialogButtons {
        ui.set_width(routing_dialog_width(ui));
        ui.heading(self.tr(Key::RoutingProfileTitle));
        TextActions::Searchable.show(
            ui,
            self.view.locale,
            roomy_input(title, ui.available_width())
                .id_salt("new-routing-profile-title")
                .char_limit(PROFILE_TITLE_LIMIT),
        );
        dialog_buttons(
            ui,
            self.view.locale,
            Key::RoutingCreate,
            self.routing_writable() && !title.trim().is_empty(),
        )
    }

    fn create_routing_profile(&mut self, subscription_uuid: Option<String>, title: String) {
        let from_subscription = subscription_uuid.is_some();
        if let Some(uuid) = &subscription_uuid {
            self.view.open_subscription_routing(uuid);
        }
        self.open_routing_editor(
            Some(RoutingProfileDraft {
                title,
                ..Default::default()
            }),
            if from_subscription {
                SettingsPage::SubscriptionRouting
            } else {
                SettingsPage::Routing
            },
        );
    }

    pub(super) fn copyable_subscriptions(
        &self,
    ) -> impl Iterator<Item = (&str, &str, &RoutingProfile)> {
        self.snapshot
            .subscriptions
            .iter()
            .filter_map(|subscription| {
                let uuid = subscription.subscription_uuid.as_str();
                if self.view.subscription_routing_uuid.as_deref() == Some(uuid) {
                    return None;
                }
                let assignment = self.snapshot.routing.catalog.assignments.get(uuid)?;
                let profile = self.routing_profile_by_uuid(assignment.profile_uuid.as_deref()?)?;
                Some((uuid, subscription.title.as_str(), profile))
            })
    }

    fn copy_routing_dialog(
        &mut self,
        ui: &mut egui::Ui,
        mut source_uuid: Option<String>,
    ) -> Option<RoutingDialog> {
        let modal = egui::Modal::new(ui.make_persistent_id("routing-copy"))
            .show(ui.ctx(), |ui| self.copy_form(ui, &mut source_uuid));
        if modal.inner.confirm {
            let profile = self
                .copyable_subscriptions()
                .find(|(uuid, _, _)| Some(*uuid) == source_uuid.as_deref())
                .map(|(_, _, profile)| profile.clone());
            if let Some(profile) = profile {
                self.open_routing_copy(&profile, SettingsPage::SubscriptionRouting);
                return None;
            }
        }
        (!modal.inner.cancel && !modal.should_close())
            .then_some(RoutingDialog::CopyFromSubscription(source_uuid))
    }

    fn copy_form(
        &self,
        ui: &mut egui::Ui,
        source_uuid: &mut Option<String>,
    ) -> editor::DialogButtons {
        ui.set_width(routing_dialog_width(ui));
        ui.heading(self.tr(Key::RoutingCopyOther));
        self.copy_selector(ui, source_uuid);
        dialog_buttons(
            ui,
            self.view.locale,
            Key::RoutingCopyOther,
            self.routing_writable() && source_uuid.is_some(),
        )
    }

    fn copy_selector(&self, ui: &mut egui::Ui, source_uuid: &mut Option<String>) {
        let selected = self
            .copyable_subscriptions()
            .find(|(uuid, _, _)| Some(*uuid) == source_uuid.as_deref());
        let label = selected.map_or(self.tr(Key::Select), |(_, title, _)| title);
        selector(
            ui,
            "routing-copy-source",
            ui.available_width(),
            label,
            |ui| {
                for (uuid, title, _) in self.copyable_subscriptions() {
                    select_value(ui, source_uuid, Some(uuid.to_owned()), title);
                }
            },
        );
    }

    fn remove_routing_dialog(
        &mut self,
        ui: &mut egui::Ui,
        profile_uuid: String,
        title: String,
    ) -> Option<RoutingDialog> {
        let modal =
            egui::Modal::new(ui.make_persistent_id("routing-remove")).show(ui.ctx(), |ui| {
                ui.set_width(routing_dialog_width(ui));
                self.remove_heading(ui, &title);
                dialog_buttons(
                    ui,
                    self.view.locale,
                    Key::ConfirmRemove,
                    self.routing_writable(),
                )
            });
        if modal.inner.confirm {
            self.emit(Intent::RemoveRoutingProfile { profile_uuid });
            return None;
        }
        (!modal.inner.cancel && !modal.should_close()).then_some(RoutingDialog::Remove {
            profile_uuid,
            title,
        })
    }
    fn remove_heading(&self, ui: &mut egui::Ui, title: &str) {
        let heading = if self.view.settings.routing.profile_parent() == SettingsPage::AntiDpi {
            Key::AntiDpiDeleteConfirm
        } else {
            Key::RoutingRemoveTitle
        };
        ui.heading(self.tr(heading));
        ui.add(egui::Label::new(title).wrap());
        ui.add_space(8.0);
    }
}
