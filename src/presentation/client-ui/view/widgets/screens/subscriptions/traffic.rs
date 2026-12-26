use super::*;

pub(super) fn traffic_fraction(usage: &SubscriptionUsage) -> f32 {
    usage
        .used_bytes
        .zip(usage.total_bytes.filter(|&total| total > 0))
        .map_or(0.0, |(used, total)| {
            (used.min(total) as f64 / total as f64) as f32
        })
}

pub(super) fn traffic_bar(ui: &mut egui::Ui, width: f32, fraction: f32, label: &str) {
    let (fill, stroke) = traffic_colors(ui, fraction);
    let bar = ui.add(
        egui::ProgressBar::new(fraction)
            .desired_width(width)
            .desired_height(17.0)
            .corner_radius(4)
            .fill(fill),
    );
    ui.painter()
        .rect_stroke(bar.rect, 4, stroke, egui::StrokeKind::Inside);
    ui.put(
        bar.rect,
        egui::Label::new(egui::RichText::new(label).small().strong())
            .truncate()
            .selectable(false)
            .halign(egui::Align::Center),
    )
    .on_hover_text(label);
}

fn traffic_colors(ui: &egui::Ui, fraction: f32) -> (egui::Color32, egui::Stroke) {
    let visuals = ui.visuals();
    let empty = visuals.extreme_bg_color;
    let fill = if fraction > 0.0 {
        empty.lerp_to_gamma(visuals.hyperlink_color, 0.4)
    } else {
        empty
    };
    let stroke = visuals.widgets.noninteractive.bg_stroke;
    (fill, stroke)
}

pub(super) fn format_bytes(bytes: u64) -> String {
    for (power, unit) in [(4, "TB"), (3, "GB"), (2, "MB"), (1, "KB")] {
        let divisor = 1000_u64.pow(power);
        if bytes >= divisor {
            let size = bytes as f64 / divisor as f64;
            let rounded = format!("{size:.1}");
            return format!("{} {unit}", rounded.trim_end_matches(".0"));
        }
    }
    format!("{bytes} B")
}
