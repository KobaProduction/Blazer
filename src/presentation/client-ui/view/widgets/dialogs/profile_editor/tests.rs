use super::*;
use crate::view::view_model::ViewState;
use vpn_presentation::session::ClientSnapshot;

#[test]
fn resized_editor_keeps_actions_in_view_and_edits_intact() {
    let snapshot = editor_snapshot();
    let edited = "unsaved".repeat(700);
    let mut state = edited_state(&snapshot, &edited);
    let context = egui::Context::default();
    for (width, height, expanded) in [
        (640., 530., false),
        (970., 640., true),
        (320., 260., true),
        (360., 510., false),
    ] {
        state.profile_editor.as_mut().unwrap().expanded = expanded;
        verify_layout(
            &context,
            &mut state,
            &snapshot,
            egui::vec2(width, height),
            expanded,
        );
        assert_eq!(state.profile_editor.as_ref().unwrap().text, edited);
    }
}

fn edited_state(snapshot: &ClientSnapshot, edited: &str) -> ViewState {
    let mut state = ViewState::default();
    state.open_profile_editor(&snapshot.profiles[0]);
    state.profile_editor.as_mut().unwrap().text = edited.to_owned();
    state
}

fn editor_snapshot() -> ClientSnapshot {
    let profile = ProfileSummary {
        profile_uuid: "editor".into(),
        name: "Server".into(),
        protocol: "SOCKS5".into(),
        server: "127.0.0.1:1080".into(),
        subscription_uuid: None,
        source: Some(Secret::new("x".repeat(4096))),
    };
    ClientSnapshot {
        busy: false,
        profiles: vec![profile],
        ..Default::default()
    }
}

fn verify_layout(
    context: &egui::Context,
    state: &mut ViewState,
    snapshot: &ClientSnapshot,
    size: egui::Vec2,
    expanded: bool,
) {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let mut view = ViewFrame::new(state, snapshot, false, None);
    let output = render_editor(context, &mut view, screen);
    for key in [
        Key::Save,
        Key::Close,
        if expanded {
            Key::EditorRestore
        } else {
            Key::EditorExpand
        },
    ] {
        let label = view.tr(key);
        check_label(&output, screen, label);
    }
}

fn render_editor(
    context: &egui::Context,
    view: &mut ViewFrame<'_>,
    screen: egui::Rect,
) -> egui::FullOutput {
    let mut render = || {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| view.profile_editor_dialog(ui),
        )
    };
    render().textures_delta.clear();
    let mut output = render();
    output.textures_delta.clear();
    output
}

fn check_label(output: &egui::FullOutput, screen: egui::Rect, label: &str) {
    let bounds = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.job.text == label => Some(t.visual_bounding_rect()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {label} at {screen:?}"));
    assert!(
        screen.contains_rect(bounds),
        "{label} {bounds:?} outside {screen:?}"
    );
}
