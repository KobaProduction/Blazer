use super::*;

impl ViewFrame<'_> {
    pub(super) fn profile_ping(
        &mut self,
        ui: &mut egui::Ui,
        row: &ProfileRow,
        profile: &ProfileSummary,
        display: PingDisplay,
    ) {
        let area = row.ping_area();
        if self.profile_probe_pending(profile) {
            self.profile_ping_at(ui, area, profile, display);
            return;
        }
        let latency = self.profile_latency(profile);
        let blocked = self.profile_ping_unavailable(Some(profile));
        let response = self.test_response(ui, area, (latency, display), blocked.is_none());
        if let Some(reason) = blocked {
            response.on_disabled_hover_text(self.tr(reason));
            return;
        }
        if response.clicked() {
            self.emit(Intent::ProbeProfile(profile.profile_uuid.clone()));
        }
        if let Some(value) = latency
            && (display == PingDisplay::Icon || !matches!(value, ProfileLatency::Reachable { .. }))
        {
            response.on_hover_text(self.ping_status(value));
        }
    }
    fn test_response(
        &self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        (latency, display): (Option<ProfileLatency>, PingDisplay),
        enabled: bool,
    ) -> egui::Response {
        let button = self
            .row_test_button(ui, latency, display)
            .frame_when_inactive(false)
            .truncate();
        let response = ui
            .add_enabled_ui(enabled, |ui| {
                ui.spacing_mut().button_padding.x = 1.0;
                ui.put(rect, button)
            })
            .inner;
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, enabled, self.tr(Key::PingTest))
        });
        response
    }
    fn row_test_button(
        &self,
        ui: &egui::Ui,
        latency: Option<ProfileLatency>,
        display: PingDisplay,
    ) -> egui::Button<'static> {
        match latency {
            None => egui::Button::new(
                egui::RichText::new(self.tr(Key::TestServer)).color(ui.visuals().hyperlink_color),
            ),
            Some(value @ ProfileLatency::Reachable { milliseconds }) => {
                let color = theme::ping_color(ui.visuals(), milliseconds);
                self.reachable_button(value, color, display)
            }
            Some(_) => egui::Button::new(egui::Atom::paint(egui::Vec2::splat(18.0), |ui, args| {
                paint_failure_badge(
                    ui.painter(),
                    args.rect.center(),
                    theme::ping_failure_color(ui.visuals()),
                    ui.visuals().extreme_bg_color,
                );
            })),
        }
    }
    fn reachable_button(
        &self,
        value: ProfileLatency,
        color: egui::Color32,
        display: PingDisplay,
    ) -> egui::Button<'static> {
        if display == PingDisplay::Icon {
            egui::Button::new(egui::Atom::paint(
                egui::Vec2::splat(8.0),
                move |ui, args| {
                    ui.painter().circle_filled(args.rect.center(), 4.0, color);
                },
            ))
        } else {
            egui::Button::new(egui::RichText::new(self.ping_status(value)).color(color))
        }
    }
    fn profile_ping_at(
        &self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        profile: &ProfileSummary,
        display: PingDisplay,
    ) {
        if self.profile_probe_pending(profile) {
            egui::Spinner::new().paint_at(
                ui,
                egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(14.0)),
            );
            return;
        }
        if let Some(latency) = self.profile_latency(profile) {
            ui.put(rect, |ui: &mut egui::Ui| {
                self.ping_indicator(ui, latency, display)
            });
        }
    }

    pub(in super::super) fn selected_profile_ping(
        &self,
        ui: &mut egui::Ui,
        profile: Option<&ProfileSummary>,
    ) {
        if let Some(profile) = profile
            && (self.profile_probe_pending(profile) || self.profile_latency(profile).is_some())
        {
            let provider = profile
                .subscription_uuid
                .as_deref()
                .and_then(|uuid| self.subscription_provider(uuid))
                .map(|provider| &provider.display);
            let (rect, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::hover());
            self.profile_ping_at(ui, rect, profile, self.group_ping_display(provider));
        }
    }

    fn ping_indicator(
        &self,
        ui: &mut egui::Ui,
        latency: ProfileLatency,
        display: PingDisplay,
    ) -> egui::Response {
        let description = self.ping_status(latency);
        let value = match latency {
            ProfileLatency::Reachable { milliseconds } => {
                let color = theme::ping_color(ui.visuals(), milliseconds);
                if display == PingDisplay::Icon {
                    return ping_badge(ui, color, false).on_hover_text(description);
                }
                egui::RichText::new(description.as_str())
                    .small()
                    .color(color)
            }
            _ => return failed_indicator(ui, description),
        };
        ui.add(
            egui::Label::new(value)
                .selectable(false)
                .truncate()
                .halign(egui::Align::Center),
        )
        .on_hover_text(description)
    }

    pub(in crate::view::widgets) fn profile_ping_button(
        &mut self,
        ui: &mut egui::Ui,
        profile: Option<&ProfileSummary>,
        prominent: bool,
    ) -> bool {
        let pending = profile.is_some_and(|profile| self.profile_probe_pending(profile));
        let button =
            self.probe_button_widget(ui, pending.then_some(egui::Vec2::splat(14.0)), prominent);
        let blocked = self.profile_ping_unavailable(profile);
        let response = ui.add_enabled(blocked.is_none(), button);
        if let Some(reason) = blocked {
            response.on_disabled_hover_text(self.tr(reason));
            return false;
        }
        self.handle_probe_click(response, profile)
    }

    fn probe_button_widget(
        &self,
        ui: &egui::Ui,
        spinner_size: Option<egui::Vec2>,
        prominent: bool,
    ) -> egui::Button<'static> {
        let label = self.tr(Key::PingTest);
        let mut button = egui::Button::new(label).truncate();
        if let Some(size) = spinner_size
            && !prominent
        {
            let spinner = egui::Atom::paint(size, |ui, args| {
                egui::Spinner::new().paint_at(ui, args.rect);
            });
            button = egui::Button::new((label, spinner)).truncate();
        }
        if prominent {
            button = button.min_size(egui::vec2(
                ui.available_width().min(CONNECTION_CONTROL_WIDTH),
                SELECTOR_HEIGHT,
            ));
        }
        button
    }

    fn handle_probe_click(
        &mut self,
        response: egui::Response,
        profile: Option<&ProfileSummary>,
    ) -> bool {
        if let Some(profile) = profile {
            let clicked = response.clicked();
            if let Some(latency) = self.profile_latency(profile) {
                response.on_hover_text(self.ping_status(latency));
            }
            if clicked {
                self.emit(Intent::ProbeProfile(profile.profile_uuid.clone()));
                return true;
            }
        }
        false
    }

    fn profile_ping_unavailable(&self, profile: Option<&ProfileSummary>) -> Option<Key> {
        self.probe_blocked()
            .or_else(|| {
                profile
                    .filter(|profile| self.profile_probe_pending(profile))
                    .map(|_| Key::Working)
            })
            .or_else(|| {
                if self.snapshot.profiles.is_empty() {
                    Some(Key::NoAvailableServers)
                } else {
                    profile.is_none().then_some(Key::SelectProfile)
                }
            })
    }

    pub(in crate::view::widgets) fn probe_blocked(&self) -> Option<Key> {
        if self.snapshot.busy || self.view.subscription_refresh.is_some() {
            Some(Key::Working)
        } else if self.snapshot.cleanup_required {
            Some(Key::CleanupRequired)
        } else if !self.snapshot.profile_probe_available {
            Some(Key::PingProxyUnavailable)
        } else {
            None
        }
    }

    fn profile_latency(&self, profile: &ProfileSummary) -> Option<ProfileLatency> {
        self.snapshot
            .profile_latencies
            .get(&profile.profile_uuid)
            .copied()
    }

    fn profile_probe_pending(&self, profile: &ProfileSummary) -> bool {
        self.probe_pending(&profile.profile_uuid)
    }

    fn probe_pending(&self, id: &str) -> bool {
        self.snapshot.profile_probes.get(id).is_some_and(|status| {
            matches!(
                status.state,
                vpn_presentation::session::ProfileProbeState::Queued
                    | vpn_presentation::session::ProfileProbeState::Running
            )
        })
    }

    pub(in crate::view::widgets) fn ping_status(&self, latency: ProfileLatency) -> String {
        match latency {
            ProfileLatency::Reachable { milliseconds } => self.message(
                Key::PingMilliseconds,
                &[("time", &milliseconds.to_string())],
            ),
            ProfileLatency::TimedOut => self.tr(Key::PingTimedOut).to_owned(),
            ProfileLatency::Unreachable => self.tr(Key::PingUnreachable).to_owned(),
            ProfileLatency::CheckUnreachable => self.tr(Key::PingCheckUnreachable).to_owned(),
            ProfileLatency::Failed(error) => {
                let notice = model::ErrorNotice::Client(error);
                notice
                    .text_with_code(self.view.locale, notice.key())
                    .into_owned()
            }
        }
    }
}

fn failed_indicator(ui: &mut egui::Ui, description: String) -> egui::Response {
    let color = theme::ping_failure_color(ui.visuals());
    let badge = ping_badge(ui, color, true);
    badge.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), &description)
    });
    badge.on_hover_text(description)
}
