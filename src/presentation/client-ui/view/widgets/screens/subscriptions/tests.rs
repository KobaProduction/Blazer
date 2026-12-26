use super::*;
use crate::view::view_model::ViewState;
use vpn_presentation::session::{ClientSnapshot, ProfileUnavailableReason, RequestId};

fn manual_profile() -> ProfileSummary {
    ProfileSummary {
        profile_uuid: "manual".into(),
        name: "Test server".into(),
        protocol: "SOCKS5".into(),
        server: "127.0.0.1:1081".into(),
        subscription_uuid: None,
        source: None,
    }
}

#[test]
fn local_strategy_edit_opens_anti_dpi_settings() {
    let mut profile = manual_profile();
    profile.profile_uuid = vpn_presentation::session::LOCAL_ANTI_DPI.into();
    let mut state = ViewState::default();
    state.open_profile_editor(&profile);
    assert!(state.profile_editor.is_none());
    assert_eq!(
        state.screen,
        Screen::Settings(crate::view::view_model::SettingsPage::AntiDpi)
    );
}

#[test]
fn ping_actions_remain_visible_on_narrow_screens() {
    for width in [220.0, 320.0, 480.0] {
        for subscription in [false, true] {
            check_ping_actions(width, subscription);
        }
    }
}

fn check_ping_actions(width: f32, subscription: bool) {
    let snapshot = ping_snapshot(subscription);
    let group = if subscription {
        "subscription"
    } else {
        vpn_presentation::session::MANUAL_GROUP
    };
    assert!(matches!(
        click_ping(&snapshot, width, Some(Key::PingAll)),
        Intent::ProbeProfiles(None)
    ));
    assert!(matches!(
                    click_ping(&snapshot, width, None),
        Intent::ProbeProfiles(Some(id)) if id == group
    ));
    assert!(matches!(
                    click_ping(&snapshot, width, Some(Key::TestServer)),
        Intent::ProbeProfile(id) if id == "manual"
    ));
}

fn ping_snapshot(subscription: bool) -> ClientSnapshot {
    let mut profile = manual_profile();
    let mut subscriptions = Vec::new();
    if subscription {
        profile.subscription_uuid = Some("subscription".into());
        subscriptions.push(SubscriptionSummary {
            subscription_uuid: "subscription".into(),
            title: "Test subscription".into(),
            auto_title: false,
            url: vpn_presentation::session::Secret::new("https://provider.example/sub"),
            profile_count: 1,
            last_error: None,
        });
    }
    ClientSnapshot {
        profiles: vec![profile],
        subscriptions,
        busy: false,
        profile_probe_available: true,
        ..Default::default()
    }
}

fn click_ping(snapshot: &ClientSnapshot, width: f32, key: Option<Key>) -> Intent {
    let mut state = ViewState::default();
    let mut view = ViewFrame::new(&mut state, snapshot, false, None);
    let context = egui::Context::default();
    theme::apply(&context);
    let label = key.map(|key| view.tr(key));
    let mut render = |events| {
        draw(&context, Some((width, 480.0)), events, |ui| {
            view.catalog_header(ui);
            view.catalog_contents(ui);
        })
    };
    let pos = ping_position(&render(vec![]), label, width);
    click(&mut render, pos);
    view.intent
        .expect("clicking ping should emit a probe request")
}

fn ping_position(output: &egui::FullOutput, label: Option<&str>, width: f32) -> egui::Pos2 {
    output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            // The middle bar identifies the group action, including on narrow screens.
            egui::Shape::LineSegment { points: [a, b], .. }
                if label.is_none() && *a - *b == egui::vec2(0.0, 6.0) =>
            {
                assert!(s.clip_rect.contains(*a));
                Some(*a)
            }
            egui::Shape::Text(t) if Some(t.galley.job.text.as_str()) == label => {
                let rect = t.visual_bounding_rect();
                assert!(!t.galley.elided);
                assert!(rect.left() >= 0.0 && rect.right() <= width);
                assert!(s.clip_rect.contains(rect.center()));
                Some(rect.center())
            }
            _ => None,
        })
        .expect("visible ping action")
}

#[test]
fn ping_result_is_a_single_localized_value_without_method() {
    let mut snapshot = ping_snapshot(false);
    snapshot.profile_latencies.insert(
        "manual".into(),
        ProfileLatency::Reachable { milliseconds: 201 },
    );
    let mut state = ViewState::default();
    let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
    let context = egui::Context::default();
    theme::apply(&context);
    let output = draw(&context, None, vec![], |ui| {
        ui.set_width(320.0);
        view.catalog_contents(ui);
    });
    let expected = view.ping_status(ProfileLatency::Reachable { milliseconds: 201 });
    check_latency(&output, &expected);
}

fn check_latency(output: &egui::FullOutput, expected: &str) {
    let result = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.job.text == expected => Some(&t.galley),
            _ => None,
        })
        .expect("visible latency");
    assert_eq!(result.rows.len(), 1);
    assert!(!result.elided);
}

#[test]
fn subscription_hides_empty_manual_catalog() {
    let unavailable = UnavailableProfile::new(
        "Unavailable test server",
        Some("unsupported"),
        ProfileUnavailableReason::Unsupported,
    );
    for profiles in [Vec::new(), vec![unavailable]] {
        let snapshot = subscription_snapshot(profiles);
        check_catalog_labels(&snapshot);
    }
}

fn subscription_snapshot(profiles: Vec<UnavailableProfile>) -> ClientSnapshot {
    let source = subscription("https://provider.example/sub");
    let uuid = source.subscription_uuid.clone();
    ClientSnapshot {
        busy: false,
        subscriptions: vec![source],
        unavailable_profiles: HashMap::from([(uuid, profiles)]),
        ..Default::default()
    }
}

fn check_catalog_labels(snapshot: &ClientSnapshot) {
    let mut state = ViewState::default();
    let mut view = ViewFrame::new(&mut state, snapshot, false, None);
    let context = egui::Context::default();
    let output = draw(&context, Some((500., 400.)), vec![], |ui| {
        view.catalog_contents(ui)
    });
    let title = "Test subscription";
    let labels: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(labels.contains(&title));
    for key in [Key::ServerList, Key::NoProfiles, Key::AddConfiguration] {
        assert!(!labels.contains(&view.tr(key)));
    }
}

#[test]
fn subscription_refresh_keeps_catalog_layout() {
    for width in [170.0, 480.0] {
        check_refresh(width);
    }
}

fn check_refresh(width: f32) {
    let subscription = subscription("https://provider.example/sub");
    let mut snapshot = subscription_snapshot(Vec::new());
    let context = egui::Context::default();
    let mut state = ViewState::default();
    let render = |state: &mut ViewState, snapshot: &ClientSnapshot| {
        refresh_layout(&context, state, snapshot, &subscription, width)
    };

    let idle = render(&mut state, &snapshot);
    let request = RequestId(1);
    state.subscription_refresh = Some((subscription.subscription_uuid.clone(), request));
    snapshot.busy = true;
    assert_eq!(render(&mut state, &snapshot), idle);
    snapshot.busy = false;
    snapshot.completed_request = Some(request);
    assert_eq!(
        state.update_catalog_request(&snapshot, Instant::now()),
        None
    );
    assert_eq!(render(&mut state, &snapshot), idle);
}

fn refresh_layout(
    context: &egui::Context,
    state: &mut ViewState,
    snapshot: &ClientSnapshot,
    subscription: &SubscriptionSummary,
    width: f32,
) -> ((egui::Rect, egui::Rect), egui::Rect) {
    let mut view = ViewFrame::new(state, snapshot, false, None);
    let mut refresh_rect = egui::Rect::NOTHING;
    let output = draw(context, Some((width, 400.)), vec![], |ui| {
        view.home_catalog(ui);
        refresh_rect = view.refresh_button(ui, subscription).rect;
    });
    (label_rect(&output, &subscription.title), refresh_rect)
}

fn label_rect(output: &egui::FullOutput, label: &str) -> (egui::Rect, egui::Rect) {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some((text.visual_bounding_rect(), shape.clip_rect))
            }
            _ => None,
        })
        .expect(label)
}

#[test]
fn probe_keeps_subscription_controls_available() {
    let mut state = ViewState::default();
    let snapshot = ClientSnapshot {
        busy: false,
        profile_probe_available: true,
        ..Default::default()
    };
    let view = ViewFrame::new(&mut state, &snapshot, false, None);
    assert_eq!(view.subscription_change_blocked("subscription"), None);
    assert_eq!(view.probe_blocked(), None);
}

#[test]
fn busy_catalog_keeps_empty_state_layout_in_both_languages() {
    for locale in [Locale::Russian, Locale::English] {
        assert_eq!(empty_labels(locale, false), empty_labels(locale, true));
    }
}

fn empty_labels(locale: Locale, busy: bool) -> [egui::Rect; 2] {
    let context = egui::Context::default();
    let snapshot = ClientSnapshot {
        busy,
        ..ClientSnapshot::default()
    };
    let mut state = ViewState::default();
    state.locale = locale;
    let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
    let output = draw(&context, Some((480., 400.)), vec![], |ui| {
        view.home_catalog(ui)
    });
    [Key::NoProfiles, Key::AddConfiguration].map(|key| label_rect(&output, view.tr(key)).0)
}

#[test]
fn subscription_menu_copies_the_saved_url_in_the_regular_client() {
    let url = "https://provider.example/sub?key=fixture";
    let subscription = subscription(url);
    let context = egui::Context::default();
    let snapshot = ClientSnapshot::default();
    let mut state = ViewState::default();
    let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
    let label = view.tr(Key::CopySubscriptionUrl);
    let render = |events| {
        draw(&context, None, events, |ui| {
            view.subscription_menu(ui, &subscription)
        })
    };
    let output = menu_click(render, label);
    assert!(
        output.platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(text) if text == url)
        })
    );
}

fn subscription(url: &str) -> SubscriptionSummary {
    SubscriptionSummary {
        subscription_uuid: "subscription".into(),
        title: "Test subscription".into(),
        auto_title: false,
        url: vpn_presentation::session::Secret::new(url),
        profile_count: 0,
        last_error: None,
    }
}

fn menu_click(
    mut render: impl FnMut(Vec<egui::Event>) -> egui::FullOutput,
    label: &str,
) -> egui::FullOutput {
    let pos = label_rect(&render(vec![]), label).0.center();
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    render(vec![egui::Event::PointerMoved(pos), click(true)]);
    render(vec![click(false)])
}

#[test]
fn empty_catalog_button_opens_configuration_import() {
    let context = egui::Context::default();
    let snapshot = ClientSnapshot {
        busy: false,
        ..ClientSnapshot::default()
    };
    let mut state = ViewState::default();
    let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
    let button_label = view.tr(Key::AddConfiguration);
    let mut render = |events| {
        draw(&context, Some((500., 400.)), events, |ui| {
            view.catalog_contents(ui)
        })
    };
    let pos = label_rect(&render(vec![]), button_label).0.center();
    click(&mut render, pos);
    assert_eq!(
        state.configuration.map(|draft| draft.kind),
        Some(ConfigurationKind::Configuration)
    );
}

fn click(render: &mut impl FnMut(Vec<egui::Event>) -> egui::FullOutput, pos: egui::Pos2) {
    render(vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        render(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }]);
    }
}

fn draw(
    context: &egui::Context,
    size: Option<(f32, f32)>,
    events: Vec<egui::Event>,
    body: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let screen_rect =
        size.map(|(w, h)| egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h)));
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect,
            events,
            ..Default::default()
        },
        body,
    );
    output.textures_delta.clear();
    output
}
