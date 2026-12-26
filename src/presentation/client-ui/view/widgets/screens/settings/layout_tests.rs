use super::*;

#[test]
fn compact_setting_row_does_not_expand_with_viewport_height() {
    let short = render(260.0);
    assert_eq!(short, render(800.0));
    assert!(short < 180.0);
}

fn render(height: f32) -> f32 {
    let context = egui::Context::default();
    let mut rows_height = 0.0;
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(310.0, height),
            )),
            ..Default::default()
        },
        |ui| {
            rows_height = row_height(ui);
        },
    );
    output.textures_delta.clear();
    rows_height
}

fn row_height(ui: &mut egui::Ui) -> f32 {
    let start = ui.cursor().top();
    setting_row(ui, "Язык", |ui| {
        selector(ui, "language", CONTROL_WIDTH, "Русский", |_| {});
    });
    setting_row(ui, "Параметр", |ui| {
        ui.label("Значение");
    });
    ui.cursor().top() - start
}
