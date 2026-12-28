use super::*;

pub(super) fn profile_editor(
    ui: &mut egui::Ui,
    locale: Locale,
    draft: &mut RoutingProfileDraft,
    enabled: bool,
    parent: SettingsPage,
) -> bool {
    ui.add_enabled_ui(enabled, |ui| {
        if parent == SettingsPage::AntiDpi {
            profile_name(ui, locale, &mut draft.title);
            service_settings(ui, locale, draft);
            policy_editor(ui, locale, draft, true);
            row_note(ui, localization::text(locale, Key::AntiDpiScope));
            rule_editor(ui, locale, &mut draft.rules, RouteAction::Direct);
            return false;
        }
        routing_form(ui, locale, draft)
    })
    .inner
}
fn routing_form(ui: &mut egui::Ui, locale: Locale, draft: &mut RoutingProfileDraft) -> bool {
    group(ui, None, |ui| title_field(ui, locale, draft));
    geo_card(ui, locale, "geoip", None);
    geo_card(ui, locale, "geosite", None);
    dns_editor(ui, locale, draft);
    group(ui, None, |ui| {
        let label = localization::text(locale, Key::RoutingDomainStrategy);
        value_label(ui, label, "—");
    });
    rule_editor(ui, locale, &mut draft.rules, RouteAction::Proxy);
    egui::CollapsingHeader::new("Anti-DPI")
        .default_open(!draft.anti_dpi.is_empty())
        .show(ui, |ui| policy_editor(ui, locale, draft, false));
    ui.add_enabled(
        !draft.title.trim().is_empty(),
        egui::Button::new(localization::text(locale, Key::Save)).min_size(egui::vec2(
            ui.available_width(),
            super::super::SELECTOR_HEIGHT,
        )),
    )
    .clicked()
}

fn title_field(ui: &mut egui::Ui, locale: Locale, draft: &mut RoutingProfileDraft) {
    setting_row(
        ui,
        localization::text(locale, Key::RoutingProfileTitle),
        |ui| {
            TextActions::Searchable.show(
                ui,
                locale,
                roomy_input(
                    &mut draft.title,
                    super::super::ENTRY_WIDTH.min(ui.available_width()),
                )
                .id_salt(Key::RoutingProfileTitle.id())
                .char_limit(PROFILE_TITLE_LIMIT),
            );
        },
    );
}

use super::policy::switch_row;
fn service_settings(ui: &mut egui::Ui, locale: Locale, draft: &mut RoutingProfileDraft) {
    let tr = |key| localization::text(locale, key);
    group(ui, None, |ui| {
        let mut enabled = draft.preset.enabled;
        switch_row(ui, locale, Key::AntiDpiBundle, &mut enabled);
        if enabled != draft.preset.enabled {
            draft.preset.set_enabled(enabled, &mut draft.anti_dpi);
        }
        divider(ui);
        ui.spacing_mut().interact_size.y = super::super::SELECTOR_HEIGHT;
        domain_list(ui, locale);
        if !draft.preset.enabled
            && !draft
                .rules
                .iter()
                .any(|rule| rule.action == RouteAction::Direct)
        {
            row_note(ui, tr(Key::AntiDpiEmptyScope));
        }
    });
}
fn domain_list(ui: &mut egui::Ui, locale: Locale) {
    use crate::anti_dpi::DOMAINS;
    let tr = |key| localization::text(locale, key);
    ui.collapsing(
        format!("{} · {}", tr(Key::AntiDpiDomains), DOMAINS.len()),
        |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            egui::ScrollArea::vertical()
                .id_salt("preset-domains")
                .max_height(190.0)
                .show(ui, |ui| {
                    for domain in DOMAINS {
                        ui.add(egui::Label::new(*domain).wrap());
                    }
                });
        },
    );
}
fn profile_name(ui: &mut egui::Ui, locale: Locale, name: &mut String) {
    let id = ui.make_persistent_id("anti-dpi-name");
    let focused = ui.memory(|memory| memory.has_focus(id));
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), ROW_HEIGHT),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let clicked = rename_action(ui, locale, focused);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let response = name_input(ui, locale, name, id).response;
                if clicked && !focused {
                    response.request_focus();
                } else if clicked {
                    response.surrender_focus();
                }
            });
        },
    );
    divider(ui);
    ui.add_space(8.0);
}
fn rename_action(ui: &mut egui::Ui, locale: Locale, focused: bool) -> bool {
    let key = if focused {
        Key::AntiDpiDone
    } else {
        Key::AntiDpiRename
    };
    let action =
        egui::RichText::new(localization::text(locale, key)).color(ui.visuals().hyperlink_color);
    ui.add(
        egui::Button::new(action)
            .frame(false)
            .min_size(egui::vec2(54.0, ROW_HEIGHT)),
    )
    .clicked()
}
fn name_input(
    ui: &mut egui::Ui,
    locale: Locale,
    name: &mut String,
    id: egui::Id,
) -> egui::text_edit::TextEditOutput {
    let width = ui.available_width().max(1.0);
    let edit = egui::TextEdit::singleline(name)
        .id(id)
        .hint_text(localization::text(locale, Key::AntiDpiName))
        .char_limit(PROFILE_TITLE_LIMIT)
        .font(egui::FontId::proportional(21.0))
        .text_color(ui.visuals().strong_text_color())
        .desired_width(width)
        .min_size(egui::vec2(width, ROW_HEIGHT))
        .align(egui::Align2::LEFT_CENTER)
        .frame(egui::Frame::NONE);
    TextActions::Searchable.show(ui, locale, edit)
}
fn policy_editor(ui: &mut egui::Ui, locale: Locale, draft: &mut RoutingProfileDraft, local: bool) {
    let tr = |key| localization::text(locale, key);
    ui.push_id(("anti-dpi-editor", draft.profile_uuid.as_deref()), |ui| {
        crate::view::widgets::network_forms::anti_dpi(
            ui,
            locale,
            &mut draft.anti_dpi,
            &mut draft.inactive_binding,
            &draft.rules,
        );
        ui.add_space(6.0);
        ui.collapsing(tr(Key::AntiDpiJson), |ui| {
            edit_json(ui, &mut draft.anti_dpi);
            if !local && !draft.anti_dpi.is_empty() && ui.button(tr(Key::AntiDpiRemove)).clicked() {
                draft.anti_dpi.clear();
            }
        });
        ui.add_space(GROUP_GAP);
    });
}
fn edit_json(ui: &mut egui::Ui, text: &mut String) {
    let edit = egui::TextEdit::multiline(text)
        .id_salt("policy-json")
        .code_editor()
        .desired_rows(7)
        .desired_width(f32::INFINITY)
        .char_limit(65536)
        .show(ui);
    let resized = viewport_changed(ui, edit.response.id);
    if edit.response.has_focus()
        && (resized || edit.response.changed() || edit.response.gained_focus())
        && let Some(range) = edit.cursor_range
    {
        let caret = edit
            .galley
            .pos_from_cursor(range.primary)
            .translate(edit.galley_pos.to_vec2());
        if !ui.clip_rect().contains_rect(caret) {
            ui.scroll_to_rect(caret, Some(egui::Align::Center));
        }
    }
}
fn viewport_changed(ui: &egui::Ui, id: egui::Id) -> bool {
    let viewport_height = ui.clip_rect().height();
    let size_key = id.with("viewport-height");
    ui.data_mut(|data| {
        let old = data.get_temp::<f32>(size_key);
        data.insert_temp(size_key, viewport_height);
        old != Some(viewport_height)
    })
}
fn dns_editor(ui: &mut egui::Ui, locale: Locale, draft: &mut RoutingProfileDraft) {
    group(
        ui,
        Some(localization::text(locale, Key::RoutingDnsSettings)),
        |ui| {
            dns_type(ui, locale, draft);
            dns_fields(ui, locale, draft);
            let note = match draft.dns_type {
                DnsType::Automatic => Key::RoutingDnsAutoHint,
                DnsType::Bootstrap => Key::RoutingDnsBootstrapHint,
                DnsType::System => Key::RoutingDnsSystemHint,
                _ => Key::RoutingDnsDirectHint,
            };
            row_note(ui, localization::text(locale, note));
        },
    );
}

fn dns_type(ui: &mut egui::Ui, locale: Locale, draft: &mut RoutingProfileDraft) {
    choice_row(
        ui,
        locale,
        Key::RoutingDnsType,
        &mut draft.dns_type,
        &[
            (DnsType::Automatic, Key::Automatic),
            (DnsType::Bootstrap, Key::RoutingDnsBootstrap),
            (DnsType::System, Key::RoutingDnsSystem),
            (DnsType::Tcp, Key::RoutingDnsTcp),
            (DnsType::Tls, Key::RoutingDnsTls),
            (DnsType::Https, Key::RoutingDnsHttps),
        ],
    );
}

fn dns_fields(ui: &mut egui::Ui, locale: Locale, draft: &mut RoutingProfileDraft) {
    if matches!(
        draft.dns_type,
        DnsType::Tcp | DnsType::Tls | DnsType::Https | DnsType::Bootstrap
    ) {
        divider(ui);
        text_row(ui, locale, Key::RoutingDnsEndpoint, &mut draft.dns_endpoint);
    }
    if matches!(draft.dns_type, DnsType::Tls | DnsType::Https) {
        divider(ui);
        text_row(
            ui,
            locale,
            Key::RoutingDnsDomain,
            &mut draft.dns_server_name,
        );
    }
    if matches!(draft.dns_type, DnsType::Https | DnsType::Bootstrap) {
        divider(ui);
        text_row(ui, locale, Key::RoutingDnsPath, &mut draft.dns_path);
    }
}

fn rule_editor(
    ui: &mut egui::Ui,
    locale: Locale,
    rules: &mut Vec<RouteRule>,
    default_action: RouteAction,
) {
    let tr = |key| localization::text(locale, key);
    group(ui, Some(tr(Key::RoutingRules)), |ui| {
        ui.spacing_mut().interact_size.y = super::super::SELECTOR_HEIGHT;
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.weak(tr(Key::RoutingFirstMatch));
        let mut edit = None;
        let count = rules.len();
        for (index, rule) in rules.iter_mut().enumerate() {
            divider(ui);
            let action = ui
                .push_id(index, |ui| rule_row(ui, locale, rule, index, count))
                .inner;
            edit = action.or(edit);
        }
        apply_rule_edit(rules, edit);
        if ui.button(tr(Key::RoutingAddRule)).clicked() {
            add_rule(rules, default_action);
        }
    });
}
fn add_rule(rules: &mut Vec<RouteRule>, default_action: RouteAction) {
    rules.push(RouteRule {
        target: RouteTarget::Domain(String::new()),
        action: default_action,
    });
}

enum RuleEdit {
    Swap(usize, usize),
    Remove(usize),
}

fn apply_rule_edit(rules: &mut Vec<RouteRule>, action: Option<RuleEdit>) {
    match action {
        Some(RuleEdit::Swap(left, right)) => rules.swap(left, right),
        Some(RuleEdit::Remove(index)) => {
            rules.remove(index);
        }
        None => {}
    }
}

fn rule_row(
    ui: &mut egui::Ui,
    locale: Locale,
    rule: &mut RouteRule,
    index: usize,
    count: usize,
) -> Option<RuleEdit> {
    choice_row(
        ui,
        locale,
        Key::RoutingRuleAction,
        &mut rule.action,
        &[
            (RouteAction::Proxy, Key::RoutingProxy),
            (RouteAction::Direct, Key::RoutingDirect),
            (RouteAction::Block, Key::RoutingBlock),
        ],
    );
    target_editor(ui, locale, &mut rule.target);
    ui.horizontal_wrapped(|ui| rule_actions(ui, locale, index, count))
        .inner
}
fn rule_actions(ui: &mut egui::Ui, locale: Locale, index: usize, count: usize) -> Option<RuleEdit> {
    let tr = |key| localization::text(locale, key);
    if ui
        .add_enabled(index > 0, egui::Button::new(tr(Key::RoutingMoveUp)))
        .clicked()
    {
        return Some(RuleEdit::Swap(index, index - 1));
    }
    if ui
        .add_enabled(
            index + 1 < count,
            egui::Button::new(tr(Key::RoutingMoveDown)),
        )
        .clicked()
    {
        return Some(RuleEdit::Swap(index, index + 1));
    }
    ui.button(tr(Key::Remove))
        .clicked()
        .then_some(RuleEdit::Remove(index))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    Domain,
    Suffix,
    Cidr,
    Predicate,
}

fn target_editor(ui: &mut egui::Ui, locale: Locale, target: &mut RouteTarget) {
    let (original, value) = match target {
        RouteTarget::Domain(value) => (TargetKind::Domain, value),
        RouteTarget::DomainSuffix(value) => (TargetKind::Suffix, value),
        RouteTarget::Cidr(value) => (TargetKind::Cidr, value),
        RouteTarget::Predicate(value) => (TargetKind::Predicate, value),
    };
    let mut kind = original;
    target_choice(ui, locale, &mut kind);
    text_row(ui, locale, Key::RoutingRuleValue, value);
    if kind != original {
        let value = std::mem::take(value);
        *target = match kind {
            TargetKind::Domain => RouteTarget::Domain(value),
            TargetKind::Suffix => RouteTarget::DomainSuffix(value),
            TargetKind::Cidr => RouteTarget::Cidr(value),
            TargetKind::Predicate => RouteTarget::Predicate(value),
        };
    }
}

fn target_choice(ui: &mut egui::Ui, locale: Locale, kind: &mut TargetKind) {
    choice_row(
        ui,
        locale,
        Key::RoutingRuleTarget,
        kind,
        &[
            (TargetKind::Domain, Key::RoutingExactDomain),
            (TargetKind::Suffix, Key::RoutingDomainSuffix),
            (TargetKind::Cidr, Key::RoutingCidr),
            (TargetKind::Predicate, Key::RoutingPredicate),
        ],
    );
}

pub(super) fn unavailable_menu_item(ui: &mut egui::Ui, locale: Locale, key: Key) {
    ui.add_enabled(false, egui::Button::new(localization::text(locale, key)))
        .on_disabled_hover_text(localization::text(locale, Key::SettingUnavailable));
}

pub(super) struct DialogButtons {
    pub(super) confirm: bool,
    pub(super) cancel: bool,
}

pub(super) fn routing_dialog_width(ui: &egui::Ui) -> f32 {
    ROUTING_DIALOG_WIDTH.min((ui.ctx().content_rect().width() - 24.0).max(0.0))
}

pub(super) fn dialog_buttons(
    ui: &mut egui::Ui,
    locale: Locale,
    confirm: Key,
    enabled: bool,
) -> DialogButtons {
    ui.with_layout(
        egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
        |ui| {
            use crate::view::widgets::controls::{
                destructive_action, primary_action, secondary_action,
            };
            let caption = localization::text(locale, confirm);
            let button = if matches!(confirm, Key::ConfirmRemove) {
                destructive_action(ui, caption)
            } else {
                primary_action(ui, caption)
            };
            let confirm = ui.add_enabled(enabled, button).clicked();
            let back = localization::text(locale, Key::Cancel);
            let cancel = ui.add(secondary_action(ui, back)).clicked();
            DialogButtons { confirm, cancel }
        },
    )
    .inner
}
