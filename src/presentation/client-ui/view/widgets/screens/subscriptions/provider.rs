use super::*;

impl<'a> ViewFrame<'a> {
    pub(super) fn provider_banner(&self, ui: &mut egui::Ui, uuid: &str, display: &ProviderDisplay) {
        if let Some(notice) = &display.expiry {
            let caption = self
                .snapshot
                .subscription_usage
                .get(uuid)
                .and_then(|usage| usage.expires_at)
                .and_then(|expires| self.expiry_caption(expires));
            self.provider_notice(ui, notice, caption.as_deref().unwrap_or_default());
        } else if let Some(notice) = &display.info {
            self.provider_notice(ui, notice, "");
        }
    }

    pub(super) fn provider_announcement(&self, ui: &mut egui::Ui, display: &ProviderDisplay) {
        if let Some(text) = &display.announcement {
            ui.vertical_centered(|ui| {
                ui.add(egui::Label::new(text).wrap().halign(egui::Align::Center));
            });
        }
    }

    fn provider_notice(&self, ui: &mut egui::Ui, notice: &ProviderNotice, fallback_text: &str) {
        let color = notice_color(ui, notice);
        let text = if notice.text.is_empty() {
            fallback_text
        } else {
            &notice.text
        };
        if text.is_empty() && notice.button.is_none() {
            return;
        }
        egui::Frame::new()
            .fill(ui.visuals().panel_fill.lerp_to_gamma(color, 0.10))
            .corner_radius(5)
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    self.notice_contents(ui, text, color, notice);
                });
            });
    }

    fn notice_contents(
        &self,
        ui: &mut egui::Ui,
        text: &str,
        color: egui::Color32,
        notice: &ProviderNotice,
    ) {
        if !text.is_empty() {
            ui.add(
                egui::Label::new(egui::RichText::new(text).color(color))
                    .wrap()
                    .halign(egui::Align::Center),
            );
        }
        if let Some(button) = &notice.button {
            self.notice_button(ui, &button.label, &button.url);
        }
    }
    fn notice_button(&self, ui: &mut egui::Ui, label: &str, url: &str) {
        let label = if label.is_empty() {
            self.tr(Key::CatalogProviderRenew)
        } else {
            label
        };
        if ui
            .add_sized(
                [ui.available_width(), 26.0],
                egui::Button::new(label).wrap(),
            )
            .clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    }

    pub(super) fn subscription_usage(
        &self,
        ui: &mut egui::Ui,
        uuid: &str,
        display: Option<&ProviderDisplay>,
    ) {
        let usage = self.snapshot.subscription_usage.get(uuid);
        let traffic = usage.and_then(|usage| self.traffic_caption(usage));
        let expiry = usage
            .filter(|_| display.is_none_or(|display| display.expiry.is_none()))
            .and_then(|usage| usage.expires_at)
            .and_then(|expires| self.expiry_caption(expires));
        self.usage_row(ui, display, traffic.as_deref().or(expiry.as_deref()), usage);
        if traffic.is_some()
            && let Some(expiry) = expiry
        {
            ui.weak(expiry);
        }
    }

    fn usage_row(
        &self,
        ui: &mut egui::Ui,
        display: Option<&ProviderDisplay>,
        label: Option<&str>,
        usage: Option<&SubscriptionUsage>,
    ) {
        let website = display.and_then(|display| display.website_url.as_deref());
        let support = display.and_then(|display| display.support_url.as_deref());
        if label.is_none() && website.is_none() && support.is_none() {
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = TOOL_GAP;
            if let Some(url) = website {
                self.provider_link_button(ui, Key::CatalogUsageDetails, Icon::About, url);
            }
            self.usage_bar(ui, support, label, usage);
            if let Some(url) = support {
                self.provider_link_button(ui, Key::CatalogProviderSupport, Icon::Link, url);
            }
        });
    }

    fn usage_bar(
        &self,
        ui: &mut egui::Ui,
        support: Option<&str>,
        label: Option<&str>,
        usage: Option<&SubscriptionUsage>,
    ) {
        let reserved = support.map_or(0.0, |_| TOOL_SIZE + ui.spacing().item_spacing.x);
        let width = (ui.available_width() - reserved).max(0.0);
        if let Some(label) = label {
            traffic_bar(ui, width, usage.map_or(0.0, traffic_fraction), label);
        } else {
            ui.add_space(width);
        }
    }

    fn provider_link_button(&self, ui: &mut egui::Ui, key: Key, icon: Icon, url: &str) {
        let button = catalog_icon_button(ui, self.tr(key), true);
        icon.paint(
            ui.painter(),
            button.rect.center(),
            ui.visuals().hyperlink_color,
        );
        if button.clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    }

    fn traffic_caption(&self, usage: &SubscriptionUsage) -> Option<String> {
        let used = usage.used_bytes.map(format_bytes);
        let total = usage.total_bytes.map(|bytes| match bytes {
            0 => "∞".to_owned(),
            bytes => format_bytes(bytes),
        });
        match (used.as_deref(), total.as_deref()) {
            (Some(used), Some(total)) => {
                Some(self.message(Key::CatalogTraffic, &[("used", used), ("total", total)]))
            }
            (Some(used), None) => Some(self.message(Key::CatalogTrafficUsed, &[("used", used)])),
            (None, Some(total)) => {
                Some(self.message(Key::CatalogTrafficLimit, &[("total", total)]))
            }
            (None, None) => None,
        }
    }

    fn expiry_caption(&self, expiry: SubscriptionExpiry) -> Option<String> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        let remaining = expiry.unix_seconds().saturating_sub(now);
        let (key, count) = match remaining {
            0 => return Some(self.tr(Key::CatalogUsageExpired).to_owned()),
            1..86400 => (Key::CatalogUsageExpiresHours, remaining.div_ceil(3600)),
            _ => (Key::CatalogUsageExpiresDays, remaining.div_ceil(86400)),
        };
        Some(self.message(key, &[("count", &count.to_string())]))
    }

    pub(super) fn subscription_caption(
        &self,
        provider: Option<&ProviderSubscriptionSummary>,
    ) -> Option<String> {
        let updated = subscription_updated_at(provider);
        let settings = &self.view.settings.subscriptions;
        let interval = settings.auto_update.then(|| {
            self.message(
                Key::CatalogAutoUpdateInterval,
                &[("count", &settings.interval_hours.to_string())],
            )
        });
        match (updated, interval) {
            (Some(updated), Some(interval)) => Some(format!("{updated} | {interval}")),
            (updated, interval) => updated.or(interval),
        }
    }

    pub(super) fn refresh_button(
        &self,
        ui: &mut egui::Ui,
        subscription: &SubscriptionSummary,
    ) -> egui::Response {
        let uuid = subscription.subscription_uuid.as_str();
        let blocked = self.subscription_change_blocked(uuid);
        let refreshed_until = self
            .view
            .refreshed_subscription
            .as_ref()
            .filter(|(refreshed, _)| refreshed == uuid)
            .map(|(_, deadline)| *deadline);
        let refreshing = self.refreshing_subscription() == Some(uuid);
        let label = self.refresh_label(subscription, refreshing, refreshed_until);
        let button = catalog_icon_button(ui, &label, blocked.is_none());
        self.refresh_state_icon(ui, &button, subscription, refreshed_until);
        button.on_disabled_hover_text(self.tr(blocked.unwrap_or(Key::Refresh)))
    }

    pub(in crate::view::widgets) fn refreshing_subscription(&self) -> Option<&str> {
        self.view
            .subscription_refresh
            .as_ref()
            .map(|(uuid, _)| uuid.as_str())
    }

    fn ping_blocked(&self, subscription_uuid: Option<&str>) -> Option<Key> {
        if self.snapshot.probe_batches.iter().any(|batch| {
            batch.completed < batch.total && batch.subscription_uuid.as_deref() == subscription_uuid
        }) {
            return Some(Key::Working);
        }
        if let Some(reason) = self.probe_blocked() {
            return Some(reason);
        }
        let has_profiles = self
            .snapshot
            .profiles
            .iter()
            .any(|profile| match subscription_uuid {
                Some(vpn_presentation::session::MANUAL_GROUP) => {
                    profile.subscription_uuid.is_none()
                }
                Some(uuid) => profile.subscription_uuid.as_deref() == Some(uuid),
                None => true,
            });
        (!has_profiles).then_some(Key::NoAvailableServers)
    }

    fn refresh_label(
        &self,
        subscription: &SubscriptionSummary,
        refreshing: bool,
        refreshed_until: Option<Instant>,
    ) -> std::borrow::Cow<'static, str> {
        if refreshing {
            self.tr(Key::Working).into()
        } else if let Some(error) = subscription.last_error {
            viewmodel::ErrorNotice::Client(error).text(self.view.locale)
        } else if refreshed_until.is_some() {
            self.tr(Key::EventSubscriptionUpdated).into()
        } else {
            self.tr(Key::Refresh).into()
        }
    }

    fn refresh_state_icon(
        &self,
        ui: &egui::Ui,
        button: &egui::Response,
        subscription: &SubscriptionSummary,
        refreshed_until: Option<Instant>,
    ) {
        let refreshing =
            self.refreshing_subscription() == Some(subscription.subscription_uuid.as_str());
        let center = button.rect.center();
        if refreshing {
            paint_spinner(ui, center, TOOL_SPINNER_SIZE);
        } else if subscription.last_error.is_some() {
            paint_failure_badge(
                ui.painter(),
                center,
                theme::ping_failure_color(ui.visuals()),
                ui.visuals().extreme_bg_color,
            );
        } else if let Some(deadline) = refreshed_until {
            paint_refreshed(ui, center, deadline);
        } else {
            paint_refresh_icon(ui, center, ui.style().interact(button).fg_stroke);
        }
    }

    pub(super) fn ping_button(
        &mut self,
        ui: &mut egui::Ui,
        key: Key,
        subscription_uuid: Option<&str>,
    ) {
        let blocked = self.ping_blocked(subscription_uuid);
        let batch = self.snapshot.probe_batches.iter().find(|batch| {
            batch.completed < batch.total && batch.subscription_uuid.as_deref() == subscription_uuid
        });
        let progress = batch.map(|batch| format!("{}/{}", batch.completed, batch.total));
        let button = self.batch_button(ui, key, (subscription_uuid, blocked.is_none()), progress);
        if let Some(batch) = batch {
            button.on_disabled_hover_text(format!(
                "{}: {}/{}",
                self.tr(Key::PingRunning),
                batch.completed,
                batch.total
            ));
        } else if let Some(reason) = blocked {
            button.on_disabled_hover_text(self.tr(reason));
        } else if button.clicked() {
            self.emit(Intent::ProbeProfiles(subscription_uuid.map(str::to_owned)));
        }
    }
    fn batch_button(
        &self,
        ui: &mut egui::Ui,
        key: Key,
        (subscription_uuid, enabled): (Option<&str>, bool),
        progress: Option<String>,
    ) -> egui::Response {
        if subscription_uuid.is_some() {
            let button = catalog_icon_button(ui, self.tr(key), enabled);
            let center = button.rect.center();
            if progress.is_some() {
                paint_spinner(ui, center, TOOL_SPINNER_SIZE);
            } else {
                let stroke = ui.style().interact(&button).fg_stroke;
                paint_signal(ui.painter(), center, stroke);
            }
            button
        } else {
            let text = progress.unwrap_or_else(|| self.tr(key).to_owned());
            ui.add_enabled(
                enabled,
                egui::Button::new(text)
                    .min_size(egui::vec2(ui.available_width(), TOOL_SIZE))
                    .truncate(),
            )
        }
    }
}

fn paint_signal(painter: &egui::Painter, center: egui::Pos2, stroke: egui::Stroke) {
    for (x, height) in [(-5.0, 3.0), (0.0, 6.0), (5.0, 10.0)] {
        painter.line_segment(
            [
                center + egui::vec2(x, 4.0),
                center + egui::vec2(x, 4.0 - height),
            ],
            stroke,
        );
    }
}

fn notice_color(ui: &egui::Ui, notice: &ProviderNotice) -> egui::Color32 {
    match notice.color {
        ProviderNoticeColor::Red => ui.visuals().error_fg_color,
        ProviderNoticeColor::Blue => ui.visuals().hyperlink_color,
        ProviderNoticeColor::Green => crate::view::theme::success_color(ui.visuals()),
    }
}

fn paint_refreshed(ui: &egui::Ui, center: egui::Pos2, deadline: Instant) {
    let stroke = egui::Stroke::new(2.0, theme::success_color(ui.visuals()));
    ui.painter().add(egui::Shape::line(
        vec![
            center + egui::vec2(-5.0, 0.0),
            center + egui::vec2(-1.5, 3.5),
            center + egui::vec2(5.5, -4.0),
        ],
        stroke,
    ));
    ui.ctx()
        .request_repaint_after(deadline.saturating_duration_since(Instant::now()));
}
