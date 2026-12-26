use super::*;
use crate::view::view_model::ViewState;
use vpn_presentation::session::ClientSnapshot;
type Shapes = Vec<egui::epaint::ClippedShape>;

fn context() -> egui::Context {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    context
}

fn snapshot() -> ClientSnapshot {
    ClientSnapshot {
        busy: false,
        ..Default::default()
    }
}

fn render(
    context: &egui::Context,
    size: egui::Vec2,
    events: Vec<egui::Event>,
    draw: impl FnMut(&mut egui::Ui),
) -> Shapes {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let mut output = context.run_ui(input, draw);
    output.textures_delta.clear();
    output.shapes
}

#[test]
fn clipboard_action_routes_a_subscription_and_a_base64_configuration() {
    let subscription = paste_import("https://provider.example/subscription");
    assert!(matches!(subscription, Intent::SaveSubscription {
            subscription_uuid: None, title, url
        } if title.is_empty() && url == "https://provider.example/subscription"));

    let encoded = "c29ja3M1Oi8vZXhhbXBsZS50ZXN0OjEwODA=";
    assert!(
        matches!(paste_import(encoded), Intent::ImportProfiles { text, .. } if text == encoded)
    );
}

#[test]
fn subscription_form_keeps_a_manually_entered_title() {
    let draft = ConfigurationDraft {
        kind: ConfigurationKind::Subscription,
        title: "My subscription".to_owned(),
        input: "https://provider.example/subscription".to_owned(),
        ..Default::default()
    };
    assert!(matches!(
        configuration_intent(&draft, Locale::English),
        Some(Intent::SaveSubscription { subscription_uuid: None, title, .. })
            if title == "My subscription"
    ));
}

#[test]
fn configuration_footer_keeps_file_open_beside_add_at_desktop_and_narrow_widths() {
    for (width, height) in [(360.0, 640.0), (288.0, 260.0), (1100.0, 640.0)] {
        let context = context();
        let mut state = ViewState::default();
        state.locale = Locale::English;
        state.host.pick_configuration = Some(std::sync::Arc::new(|_| Ok(None)));
        state.open_configuration(ConfigurationKind::Configuration);
        let snapshot = snapshot();
        let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
        let mut shapes = Vec::new();
        for _ in 0..6 {
            shapes = render(&context, egui::vec2(width, height), vec![], |ui| {
                view.configuration_dialog(ui)
            });
        }
        check_footer(shapes, width, height);
    }
}

fn check_footer(shapes: Shapes, width: f32, height: f32) {
    let label = |text: &str| {
        shapes
            .iter()
            .find_map(|s| label_rect(&s.shape, text))
            .unwrap()
    };
    let open = label("Open file");
    let add = label("Add");
    let field = label("Configuration text or share links");
    assert!((open.center().y - add.center().y).abs() < 1.0);
    assert!(open.right() < add.left());
    assert!(open.top() > field.bottom());
    assert!(open.left() >= 0.0 && add.right() <= width);
    assert!(add.bottom() <= height);
    let close = label("×");
    assert!(close.top() >= 0.0 && close.left() >= add.left());
}

#[test]
fn removal_dialog_blocks_background_clicks_and_stays_centered() {
    let context = context();
    let mut state = ViewState::default();
    state.locale = Locale::English;
    state.removal = Some(Removal::Profile("fixture".into()));
    let snapshot = snapshot();
    let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
    let mut clicked_background = false;
    let background = egui::pos2(20.0, 20.0);
    let mut draw = |events| {
        render(&context, egui::vec2(720.0, 600.0), events, |ui| {
            let rect = egui::Rect::from_center_size(background, egui::vec2(32.0, 28.0));
            clicked_background |= ui.put(rect, egui::Button::new("X")).clicked();
            view.remove_confirmation(ui);
        })
    };
    check_removal(&mut draw, background);
    assert!(!clicked_background);
    assert!(view.intent.is_none());
}

fn check_removal(draw: &mut impl FnMut(Vec<egui::Event>) -> Shapes, background: egui::Pos2) {
    for _ in 0..6 {
        draw(Vec::new());
    }
    let shapes = draw(Vec::new());
    assert_removal_centered(shapes);
    for pressed in [true, false] {
        draw(vec![
            egui::Event::PointerMoved(background),
            egui::Event::PointerButton {
                pos: background,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
}
fn assert_removal_centered(shapes: Shapes) {
    assert!(
        shapes
            .iter()
            .any(|item| label_rect(&item.shape, "Yes, remove").is_some())
    );
    let question = shapes
        .iter()
        .find_map(|item| label_rect(&item.shape, "Remove this configuration?"))
        .unwrap();
    assert!((question.center().x - 360.0).abs() < 10.0);
}

fn label_rect(shape: &egui::Shape, label: &str) -> Option<egui::Rect> {
    match shape {
        egui::Shape::Text(text) if text.galley.job.text == label => {
            Some(text.galley.rect.translate(text.pos.to_vec2()))
        }
        egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| label_rect(shape, label)),
        _ => None,
    }
}

fn paste_import(payload: &str) -> Intent {
    paste_into_import(payload)
        .0
        .expect("clipboard import intent")
}

#[test]
fn blazer_clipboard_link_waits_for_confirmation() {
    let payload = "blazer://add/https://provider.example/subscription";
    let (intent, state) = paste_into_import(payload);
    assert!(intent.is_none());
    let draft = state.configuration.expect("import form populated");
    assert!(matches!(
        configuration_intent(&draft, Locale::English),
        Some(Intent::SaveSubscription { title, url, .. })
            if title.is_empty() && url == "https://provider.example/subscription"
    ));
}

fn paste_into_import(payload: &str) -> (Option<Intent>, ViewState) {
    let context = egui::Context::default();
    let mut state = ViewState::default();
    state.open_configuration(ConfigurationKind::Clipboard);
    let snapshot = ClientSnapshot {
        busy: false,
        ..ClientSnapshot::default()
    };
    let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
    let mut output = context.run_ui(
        egui::RawInput {
            events: vec![egui::Event::Paste(payload.to_owned())],
            ..Default::default()
        },
        |ui| view.configuration_dialog(ui),
    );
    output.textures_delta.clear();
    (view.intent, state)
}

#[test]
fn subscription_url_receives_paste_with_the_same_field_layout_as_name() {
    let context = context();
    let mut state = ViewState::default();
    state.open_configuration(ConfigurationKind::Subscription);
    let snapshot = snapshot();
    let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
    let mut draw = |events| {
        render(&context, egui::vec2(1014.0, 880.0), events, |ui| {
            view.configuration_dialog(ui)
        })
    };
    focus_url(&context, &mut draw);
    let sample = "https://provider.example/subscription";
    let shapes = draw(vec![egui::Event::Paste(sample.to_owned())]);
    check_paste(view, shapes, sample);
}

fn focus_url(context: &egui::Context, render: &mut impl FnMut(Vec<egui::Event>) -> Shapes) {
    for _ in 0..6 {
        render(Vec::new());
    }
    let url_id = form_field_id(Key::SubscriptionUrl);
    let pos = check_url_position(context, url_id);
    render(vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        render(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }]);
    }
    let response = context.read_response(url_id).unwrap();
    assert!(
        response.has_focus(),
        "URL field at {pos:?} did not receive focus: {response:?}"
    );
}

fn check_url_position(context: &egui::Context, url_id: egui::Id) -> egui::Pos2 {
    let name_id = form_field_id(Key::SubscriptionName);
    let url = context.read_response(url_id).unwrap().rect;
    let name = context.read_response(name_id).unwrap().rect;
    assert_eq!(url.size(), name.size());
    assert_eq!(url.left(), name.left());
    url.center()
}

fn check_paste(view: ViewFrame<'_>, shapes: Shapes, sample: &str) {
    let draft = view.view.configuration.as_ref().unwrap();
    assert_eq!(draft.input, sample);
    assert!(draft.title.is_empty());
    assert!(
        shapes
            .iter()
            .all(|shape| hides_sample(&shape.shape, sample))
    );
}

fn hides_sample(shape: &egui::Shape, sample: &str) -> bool {
    match shape {
        egui::Shape::Text(text) => !text.galley.job.text.contains(sample),
        egui::Shape::Vec(shapes) => shapes.iter().all(|shape| hides_sample(shape, sample)),
        _ => true,
    }
}
