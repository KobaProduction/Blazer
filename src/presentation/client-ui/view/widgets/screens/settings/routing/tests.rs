use super::*;
use crate::view::settings_state::RoutingMutation;
use crate::view::view_model::ViewState;
use vpn_presentation::session::{ClientSnapshot, RequestId, RoutingInput};

fn snapshot() -> ClientSnapshot {
    let mut snapshot = ClientSnapshot {
        busy: false,
        ..Default::default()
    };
    snapshot.routing.tun_available = true;
    for uuid in ["first", "second"] {
        snapshot.routing.catalog.profiles.push(RoutingProfile {
            uuid: uuid.to_owned(),
            overlay: None,
            revision: 1,
            input: RoutingInput {
                title: "Test".into(),
                anti_dpi: crate::anti_dpi::default_policy(),
                ..Default::default()
            },
        });
    }
    snapshot
}

#[test]
fn anti_dpi_shared_domain_list_survives_reopening_and_editing() {
    let mut state = ViewState::default();
    let settings = &mut state.settings.routing;
    let input = crate::anti_dpi::basic_anti_dpi_profile("Test".to_owned());
    settings.open_profile(
        Some(RoutingProfileDraft::from_input(&input)),
        SettingsPage::AntiDpi,
    );
    let draft = settings.draft.as_mut().unwrap();
    assert!(draft.preset.enabled);
    assert!(draft.rules.is_empty());
    assert_eq!(draft.input().unwrap(), input);
    draft.preset.set_enabled(false, &mut draft.anti_dpi);
    assert!(draft.input().unwrap().rules.is_empty());
    draft.preset.set_enabled(true, &mut draft.anti_dpi);
    assert_eq!(draft.input().unwrap(), input);
}

#[test]
fn anti_dpi_save_returns_to_profiles_only_after_acknowledgement() {
    let mut snapshot = snapshot();
    let mut state = ViewState::default();
    let settings = &mut state.settings.routing;
    settings.open_profile(Some(RoutingProfileDraft::default()), SettingsPage::AntiDpi);
    let first = settings.editor_session;
    settings.pending = Some((RequestId(7), RoutingMutation::Save));
    snapshot.completed_request = Some(RequestId(6));
    assert!(settings.acknowledge(&snapshot).is_none());
    snapshot.completed_request = Some(RequestId(7));
    snapshot.routing.last_saved_profile_uuid = Some("second".into());
    assert_eq!(settings.acknowledge(&snapshot), Some(SettingsPage::AntiDpi));
    assert_eq!(
        settings.draft.as_ref().unwrap().profile_uuid.as_deref(),
        Some("second")
    );
    settings.open_profile(Some(RoutingProfileDraft::default()), SettingsPage::AntiDpi);
    assert_ne!(settings.editor_session, first);
}

#[test]
fn anti_dpi_header_has_one_editable_name_and_saves_the_current_profile() {
    for width in [320.0, 980.0] {
        check_header(width);
    }
}
fn check_header(width: f32) {
    let snapshot = snapshot();
    let mut state = editor_state(&snapshot);
    let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
    let title = view.tr(Key::RoutingProfileTitle);
    let save = view.tr(Key::Save);
    let rename = view.tr(Key::AntiDpiRename);
    let ctx = egui::Context::default();
    ctx.global_style_mut(|style| style.animation_time = 0.0);
    let mut render = |events| draw(&ctx, width, events, |ui| view.render(ui));
    render(Vec::new());
    let shapes = render(Vec::new());
    let pos = save_position(&shapes, width, title, save, rename);
    click(&mut render, pos);
    assert!(
        matches!(view.intent, Some(Intent::SaveRoutingProfile { uuid: Some(id), profile })
                if id == "second" && profile.title == "Renamed")
    );
}
fn editor_state(snapshot: &ClientSnapshot) -> ViewState {
    let mut state = ViewState::default();
    let mut draft = RoutingProfileDraft::from_profile(&snapshot.routing.catalog.profiles[1]);
    draft.title = "Renamed".to_owned();
    state
        .settings
        .routing
        .open_profile(Some(draft), SettingsPage::AntiDpi);
    state.open(Screen::Settings(SettingsPage::RoutingProfile));
    state
}
type Shapes = Vec<egui::epaint::ClippedShape>;
fn draw(
    ctx: &egui::Context,
    width: f32,
    events: Vec<egui::Event>,
    render: impl FnMut(&mut egui::Ui),
) -> Shapes {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 800.0),
            )),
            events,
            ..Default::default()
        },
        render,
    );
    output.textures_delta.clear();
    output.shapes
}
fn click(render: &mut impl FnMut(Vec<egui::Event>) -> Shapes, pos: egui::Pos2) {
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
fn save_position(shapes: &Shapes, width: f32, title: &str, save: &str, rename: &str) -> egui::Pos2 {
    let texts: Vec<_> = shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.job.text.as_str(), t.visual_bounding_rect())),
            _ => None,
        })
        .collect();
    assert_eq!(texts.iter().filter(|(s, _)| *s == "Renamed").count(), 1);
    assert!(!texts.iter().any(|(s, _)| *s == title || *s == "…"));
    assert!(
        texts
            .iter()
            .any(|(s, r)| *s == rename && r.right() <= width)
    );
    texts.iter().find(|(s, _)| *s == save).unwrap().1.center()
}
#[test]
fn anti_dpi_switches_between_same_named_profiles_on_phone_and_desktop() {
    for width in [320.0, 980.0] {
        check_selection(width);
    }
}
fn check_selection(width: f32) {
    let snapshot = snapshot();
    let mut state = ViewState::default();
    let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
    let ctx = egui::Context::default();
    ctx.global_style_mut(|style| style.animation_time = 0.0);
    let mut render = |events| draw(&ctx, width, events, |ui| view.anti_dpi_settings(ui));
    for title in ["Test · 1", "Test · 2"] {
        render(Vec::new());
        let pos = selector_position(render(Vec::new()), title);
        click(&mut render, pos);
    }
    assert!(
        matches!(view.intent, Some(Intent::SetNetworkOptions(options))
                if options.local_profile.as_deref() == Some("second") && !options.enabled)
    );
}
fn selector_position(shapes: Shapes, title: &str) -> egui::Pos2 {
    shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.job.text == title => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("profile selector option")
}
