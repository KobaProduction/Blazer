use super::*;

#[derive(Clone, Copy)]
struct Expansion {
    closed: bool,
    fixed: bool,
}

impl<'a> ViewFrame<'a> {
    pub(super) fn subscription_group(
        &mut self,
        ui: &mut egui::Ui,
        subscription: &SubscriptionSummary,
        profiles: &[ServerRow<'_>],
    ) {
        let uuid = &subscription.subscription_uuid;
        let provider = self.subscription_provider(uuid);
        let display = provider.map(|provider| &provider.display);
        let subtitle = self.subscription_caption(provider);
        ui.push_id(("subscription", uuid), |ui| {
            catalog_group_frame(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let keep_expanded = display.is_some_and(|display| display.keep_expanded);
                let closed = !keep_expanded && self.view.collapsed_subscriptions.contains(uuid);
                let expansion = Expansion {
                    closed,
                    fixed: keep_expanded,
                };
                self.subscription_heading(ui, subscription, subtitle.as_deref(), expansion);
                if !closed {
                    self.subscription_body(ui, uuid, provider, profiles);
                }
            });
        });
    }

    fn subscription_body(
        &mut self,
        ui: &mut egui::Ui,
        uuid: &str,
        provider: Option<&ProviderSubscriptionSummary>,
        profiles: &[ServerRow<'_>],
    ) {
        let display = provider.map(|provider| &provider.display);
        if provider.is_some_and(|provider| provider.last_update_used_fallback) {
            ui.weak(self.tr(Key::FallbackUsed));
        }
        if let Some(display) = display {
            self.provider_banner(ui, uuid, display);
        }
        self.subscription_usage(ui, uuid, display);
        if let Some(display) = display {
            self.provider_announcement(ui, display);
        }
        self.catalog_rows(ui, profiles, self.group_ping_display(display));
    }

    fn subscription_heading(
        &mut self,
        ui: &mut egui::Ui,
        subscription: &SubscriptionSummary,
        subtitle: Option<&str>,
        expansion: Expansion,
    ) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = TOOL_GAP;
            self.subscription_toggle(ui, &subscription.subscription_uuid, expansion);
            let actions = 3.0 * TOOL_SIZE + 2.0 * TOOL_GAP;
            self.subscription_labels(ui, subscription, subtitle, actions);
            ui.allocate_ui_with_layout(
                egui::vec2(actions, TOOL_SIZE),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| self.subscription_actions(ui, subscription),
            );
        });
    }

    fn subscription_toggle(&mut self, ui: &mut egui::Ui, uuid: &str, expansion: Expansion) {
        let Expansion {
            closed,
            fixed: keep_expanded,
        } = expansion;
        if ui
            .add_enabled_ui(!keep_expanded, |ui| self.group_toggle(ui, closed))
            .inner
        {
            if closed {
                self.view.collapsed_subscriptions.remove(uuid);
            } else {
                self.view.collapsed_subscriptions.insert(uuid.to_owned());
            }
        }
    }

    fn subscription_labels(
        &self,
        ui: &mut egui::Ui,
        subscription: &SubscriptionSummary,
        subtitle: Option<&str>,
        actions: f32,
    ) {
        let width = (ui.available_width() - actions - TOOL_GAP).max(0.0);
        ui.allocate_ui_with_layout(
            egui::vec2(width, SELECTOR_HEIGHT),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(width);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    self.catalog_subscription_title(ui, subscription);
                    if let Some(subtitle) = subtitle {
                        let label = egui::RichText::new(subtitle).small().weak();
                        ui.add(egui::Label::new(label).truncate())
                            .on_hover_text(subtitle);
                    }
                });
            },
        );
    }

    fn catalog_subscription_title(&self, ui: &mut egui::Ui, subscription: &SubscriptionSummary) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if self.subscription_pinned(&subscription.subscription_uuid) {
                let (rect, response) =
                    ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
                let stroke = egui::Stroke::new(1.3, ui.visuals().hyperlink_color);
                paint_pin(ui.painter(), rect.center(), stroke);
                response.on_hover_text(self.tr(Key::SubscriptionPinned));
            }
            ui.add(egui::Label::new(egui::RichText::new(&subscription.title).strong()).truncate())
                .on_hover_text(&subscription.title);
        });
    }

    pub(super) fn catalog_rows(
        &mut self,
        ui: &mut egui::Ui,
        profiles: &[ServerRow<'_>],
        ping: PingDisplay,
    ) {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (index, profile) in profiles.iter().enumerate() {
            if index > 0 {
                ui.add(egui::Separator::default().spacing(0.0));
            }
            match profile {
                ServerRow::Available(profile) => self.profile_row(ui, profile, ping),
                ServerRow::Unavailable(profile) => {
                    ui.push_id(("unavailable", index), |ui| {
                        self.unavailable_profile_row(ui, profile)
                    });
                }
            }
        }
    }

    pub(super) fn group_toggle(&self, ui: &mut egui::Ui, closed: bool) -> bool {
        let key = if closed {
            Key::ShowGroup
        } else {
            Key::HideGroup
        };
        let label = self.tr(key);
        let button = ui.add_sized(
            [26.0, TOOL_SIZE],
            egui::Button::new("").frame_when_inactive(false),
        );
        button
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
        paint_chevron(ui, button.rect.center(), closed);
        button.on_hover_text(label).clicked()
    }

    fn subscription_actions(&mut self, ui: &mut egui::Ui, subscription: &SubscriptionSummary) {
        catalog_menu_button(ui, self.tr(Key::SubscriptionActions), |ui| {
            self.subscription_menu(ui, subscription)
        });
        self.ping_button(
            ui,
            Key::PingSubscription,
            Some(&subscription.subscription_uuid),
        );
        if self.refresh_button(ui, subscription).clicked() {
            self.emit(Intent::RefreshSubscription(
                subscription.subscription_uuid.clone(),
            ));
        }
    }

    pub(super) fn subscription_menu(
        &mut self,
        ui: &mut egui::Ui,
        subscription: &SubscriptionSummary,
    ) {
        let uuid = &subscription.subscription_uuid;
        let change_blocked = self.subscription_change_blocked(uuid);
        if ui.button(self.tr(Key::Routing)).clicked() {
            self.view.open_subscription_routing(uuid);
            ui.close();
        }
        if self
            .subscription_operation(ui, Key::Refresh, change_blocked)
            .clicked()
        {
            self.emit(Intent::RefreshSubscription(uuid.clone()));
            ui.close();
        }
        self.subscription_pin_action(ui, uuid);
        self.subscription_menu_actions(ui, subscription, change_blocked);
    }

    fn subscription_menu_actions(
        &mut self,
        ui: &mut egui::Ui,
        subscription: &SubscriptionSummary,
        change_blocked: Option<Key>,
    ) {
        let uuid = &subscription.subscription_uuid;
        if ui.button(self.tr(Key::CopySubscriptionUrl)).clicked() {
            ui.ctx().copy_text(subscription.url.expose().to_owned());
            ui.close();
        }
        if self
            .subscription_operation(ui, Key::Remove, change_blocked)
            .clicked()
        {
            self.view.removal = Some(Removal::Subscription(uuid.clone()));
            ui.close();
        }
        ui.separator();
        if ui.button(self.tr(Key::SubscriptionSettings)).clicked() {
            self.view.open_provider_settings(uuid);
            ui.close();
        }
    }

    fn subscription_pin_action(&mut self, ui: &mut egui::Ui, uuid: &str) {
        let pinned = self.subscription_pinned(uuid);
        let key = if pinned {
            Key::UnpinSubscription
        } else {
            Key::PinSubscription
        };
        if ui.button(self.tr(key)).clicked() {
            self.view
                .pinned_subscriptions
                .insert(uuid.to_owned(), !pinned);
            ui.close();
        }
    }

    pub(in super::super) fn subscription_change_blocked(
        &self,
        subscription_uuid: &str,
    ) -> Option<Key> {
        if self.snapshot.busy || self.view.subscription_refresh.is_some() {
            return Some(Key::Working);
        }
        self.snapshot
            .active_profile_uuid
            .as_ref()
            .and_then(|active| {
                self.snapshot
                    .profiles
                    .iter()
                    .find(|profile| &profile.profile_uuid == active)
            })
            .filter(|active| active.subscription_uuid.as_deref() == Some(subscription_uuid))
            .map(|_| Key::SubscriptionDisconnectFirst)
    }

    fn subscription_operation(
        &self,
        ui: &mut egui::Ui,
        key: Key,
        blocked: Option<Key>,
    ) -> egui::Response {
        let response = ui.add_enabled(blocked.is_none(), egui::Button::new(self.tr(key)));
        if let Some(reason) = blocked {
            return response.on_disabled_hover_text(self.tr(reason));
        }
        response
    }
}
