use super::*;
use vpn_presentation::session::{
    ClientError, ClientEvent, ClientEventKind, ConnectionStatus, TunAdapterKind, TunConflict,
};
type Shapes = Vec<egui::epaint::ClippedShape>;

#[test]
fn handoff_waits_in_the_pass_that_opens_a_diagnostic_modal() {
    let context = egui::Context::default();
    let snapshot = ClientSnapshot::default();
    let mut state = ViewState::default();
    state.navigate(Screen::Settings(SettingsPage::Logs));
    context.begin_pass(report_shortcut());
    context.root_ui(|ui| {
        assert!(accepts_import(&state, &context, false));
        let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
        view.render(ui);
        assert!(context.memory(|memory| memory.top_modal_layer().is_none()));
        assert!(view.rendered_diagnostic_modal.get());
        assert!(!accepts_import(
            view.view,
            &context,
            view.rendered_diagnostic_modal.get()
        ));
    });
    let mut output = context.end_pass();
    output.textures_delta.clear();
}

fn report_shortcut() -> egui::RawInput {
    let modifiers = egui::Modifiers::CTRL;
    egui::RawInput {
        events: vec![
            egui::Event::ModifiersChanged(modifiers),
            egui::Event::Key {
                key: egui::Key::R,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            },
        ],
        ..Default::default()
    }
}

#[test]
fn tun_conflict_modal_is_exclusive_and_reopens_only_for_a_new_failure() {
    for error in [
        ClientError::TunConflict(TunConflict::new(
            "Other VPN",
            "WireGuard Tunnel",
            TunAdapterKind::WireGuard,
        )),
        ClientError::TunPreflightUnavailable,
    ] {
        verify_tun_modal(error);
    }
}

fn verify_tun_modal(error: ClientError) {
    let notice = ErrorNotice::Client(error);
    let mut snapshot = tun_snapshot(error);
    let mut state = ViewState::default();
    let shapes = tun_modal(&mut state, &snapshot, notice);
    check_modal_text(shapes, notice);
    assert_eq!(state.tun_start_notice.current(), Some(notice));
    state.tun_start_notice.update(&snapshot, None);
    assert_eq!(state.tun_start_notice.current(), Some(notice));
    state.tun_start_notice.dismiss();
    state.tun_start_notice.update(&snapshot, None);
    assert!(state.tun_start_notice.connection_blocked());
    check_new_failure(&mut state, &mut snapshot, error, notice);
    check_new_attempt(&mut state, &mut snapshot);
}

fn tun_snapshot(error: ClientError) -> ClientSnapshot {
    ClientSnapshot {
        connection: ConnectionStatus::Failed,
        last_error: Some(error),
        completed_request: Some(RequestId(1)),
        diagnostic_events: vec![ClientEvent {
            sequence: 1,
            kind: ClientEventKind::Failed(error),
        }],
        busy: false,
        ..Default::default()
    }
}

fn tun_modal(state: &mut ViewState, snapshot: &ClientSnapshot, notice: ErrorNotice) -> Shapes {
    let context = egui::Context::default();
    let mut shapes = Vec::new();
    for _ in 0..6 {
        let mut output = context.run_ui(screen_input(980.0, 700.0), |ui| {
            let mut view = ViewFrame::new(state, snapshot, false, Some(notice));
            view.render(ui);
            assert!(view.intent.is_none());
        });
        output.textures_delta.clear();
        shapes = output.shapes;
    }
    shapes
}

fn check_modal_text(shapes: Shapes, notice: ErrorNotice) {
    let texts: Vec<_> = shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts
            .iter()
            .filter(|text| **text == notice.text(Locale::Russian))
            .count(),
        1
    );
    assert!(!texts.contains(&localization::text(Locale::Russian, Key::Failed)));
}
fn check_new_failure(
    state: &mut ViewState,
    snapshot: &mut ClientSnapshot,
    error: ClientError,
    notice: ErrorNotice,
) {
    snapshot.revision += 1;
    snapshot.completed_request = Some(RequestId(2));
    state.tun_start_notice.update(snapshot, Some(notice));
    assert_eq!(state.tun_start_notice.current(), None);
    snapshot.diagnostic_events.clear();
    state.tun_start_notice.update(snapshot, Some(notice));
    assert_eq!(state.tun_start_notice.current(), None);
    snapshot.diagnostic_events.push(ClientEvent {
        sequence: 3,
        kind: ClientEventKind::Failed(error),
    });
    state.tun_start_notice.update(snapshot, Some(notice));
    assert_eq!(state.tun_start_notice.current(), Some(notice));
    state.tun_start_notice.dismiss();
}

fn check_new_attempt(state: &mut ViewState, snapshot: &mut ClientSnapshot) {
    snapshot.diagnostic_events.push(ClientEvent {
        sequence: 4,
        kind: ClientEventKind::ConnectionStarting,
    });
    snapshot.diagnostic_events.push(ClientEvent {
        sequence: 5,
        kind: ClientEventKind::Failed(ClientError::EngineStart),
    });
    state.tun_start_notice.update(snapshot, None);
    assert!(!state.tun_start_notice.connection_blocked());
}

#[test]
fn settings_content_stays_below_the_top_header_at_each_width() {
    for width in [980.0, 760.0, 360.0] {
        let context = egui::Context::default();
        let snapshot = ClientSnapshot {
            busy: false,
            ..Default::default()
        };
        let mut state = ViewState::default();
        state.navigate(Screen::Settings(SettingsPage::Index));
        let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
        let mut output = context.run_ui(screen_input(width, 840.0), |ui| view.render(ui));
        output.textures_delta.clear();
        let first_section = view.tr(Key::InterfaceSettings);
        assert_header_visible(&output, first_section, width);
    }
}
fn assert_header_visible(output: &egui::FullOutput, first_section: &str, width: f32) {
    assert!(
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
                        if text.galley.job.text == first_section
                            && text.visual_bounding_rect().top() < 140.0
                            && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
        }),
        "first settings section is outside the top of the viewport at {width} points",
    );
}

#[test]
fn resizing_keeps_navigation_and_sidebar_preference() {
    let context = egui::Context::default();
    let snapshot = ClientSnapshot::default();
    let mut state = ViewState::default();
    let screen = Screen::Settings(SettingsPage::Subscription);
    state.navigate(screen);
    state.sidebar_expanded = true;
    state.search = "profile search".into();
    let mut view = ViewFrame::new(&mut state, &snapshot, false, None);

    for (width, layout) in RESIZE_SEQUENCE {
        let mut output = context.run_ui(screen_input(width, 700.0), |ui| view.render(ui));
        output.textures_delta.clear();
        assert_eq!(view.layout, layout);
        assert_eq!(view.view.screen, screen);
        assert!(view.view.sidebar_expanded);
        assert_eq!(view.view.search, "profile search");
    }
}

const RESIZE_SEQUENCE: [(f32, ViewportLayout); 4] = [
    (980.0, ViewportLayout::Desktop),
    (360.0, ViewportLayout::Mobile),
    (760.0, ViewportLayout::Tablet),
    (980.0, ViewportLayout::Desktop),
];

fn screen_input(width: f32, height: f32) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, height),
        )),
        ..Default::default()
    }
}
