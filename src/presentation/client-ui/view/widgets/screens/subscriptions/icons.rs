const PIN_OUTLINE: [(f32, f32); 10] = [
    (-4.0, -1.5),
    (-1.5, 1.0),
    (1.5, 4.0),
    (2.5, 2.0),
    (2.0, 0.0),
    (4.5, -2.5),
    (2.5, -4.5),
    (0.0, -2.0),
    (-2.0, -2.5),
    (-4.0, -1.5),
];

pub(super) fn paint_pin(painter: &egui::Painter, center: egui::Pos2, stroke: egui::Stroke) {
    painter.add(egui::Shape::line(
        PIN_OUTLINE
            .into_iter()
            .map(|(x, y)| center + egui::vec2(x, y))
            .collect(),
        stroke,
    ));
    painter.line_segment(
        [
            center + egui::vec2(-1.5, 1.0),
            center + egui::vec2(-5.5, 5.0),
        ],
        stroke,
    );
}

pub(super) fn paint_refresh_icon(ui: &egui::Ui, center: egui::Pos2, stroke: egui::Stroke) {
    let arc = (0..=16)
        .map(|step| {
            let angle = (step as f32 * 300.0 / 16.0 + 25.0).to_radians();
            center + egui::vec2(angle.cos(), angle.sin()) * 5.0
        })
        .collect();
    ui.painter().add(egui::Shape::line(arc, stroke));
    ui.painter().add(egui::Shape::line(
        [(0.0, -2.0), (5.0, -2.0), (5.0, -7.0)]
            .map(|(x, y)| center + egui::vec2(x, y))
            .to_vec(),
        stroke,
    ));
}

pub(super) fn paint_chevron(ui: &egui::Ui, center: egui::Pos2, closed: bool) {
    let points = if closed {
        [(-2.0, -4.0), (2.0, 0.0), (-2.0, 4.0)]
    } else {
        [(-4.0, -2.0), (0.0, 2.0), (4.0, -2.0)]
    };
    let points = points
        .into_iter()
        .map(|(x, y)| center + egui::vec2(x, y))
        .collect();
    ui.painter().add(egui::Shape::line(
        points,
        egui::Stroke::new(1.5, ui.visuals().text_color()),
    ));
}
