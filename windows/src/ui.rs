//! 界面通用组件与配色。
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};

pub const BG: Color32 = Color32::from_rgb(21, 24, 31);
pub const CARD: Color32 = Color32::from_rgb(30, 35, 45);
pub const CARD_SOFT: Color32 = Color32::from_rgb(36, 42, 54);
pub const ACCENT: Color32 = Color32::from_rgb(79, 140, 255);
pub const TEXT: Color32 = Color32::from_rgb(233, 237, 245);
pub const MUTED: Color32 = Color32::from_rgb(146, 157, 178);
pub const OK: Color32 = Color32::from_rgb(74, 197, 138);
pub const WARN: Color32 = Color32::from_rgb(241, 181, 78);
pub const ERR: Color32 = Color32::from_rgb(240, 98, 98);

pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::none()
        .fill(CARD)
        .rounding(egui::Rounding::same(12.0))
        .inner_margin(egui::Margin::same(16.0))
        .show(ui, add)
        .inner
}

pub fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(22.0).strong().color(TEXT));
}

pub fn subtitle(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(13.0).color(MUTED));
}

pub fn section(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(15.0).strong().color(TEXT));
}

pub fn primary_button(ui: &mut egui::Ui, label: &str, min_width: f32) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(16.0).color(Color32::WHITE))
            .fill(ACCENT)
            .rounding(9.0)
            .min_size(Vec2::new(min_width, 40.0)),
    )
}

pub fn secondary_button(ui: &mut egui::Ui, label: &str, min_width: f32) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(15.0).color(TEXT))
            .fill(CARD_SOFT)
            .rounding(9.0)
            .min_size(Vec2::new(min_width, 38.0)),
    )
}

pub fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::none()
        .fill(Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            38,
        ))
        .rounding(egui::Rounding::same(6.0))
        .inner_margin(egui::Margin::symmetric(7.0, 2.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).color(color));
        });
}

/// 桌面快捷键提示小标签
pub fn key_hint(ui: &mut egui::Ui, key: &str) {
    egui::Frame::none()
        .fill(Color32::from_rgb(46, 53, 68))
        .rounding(egui::Rounding::same(5.0))
        .inner_margin(egui::Margin::symmetric(6.0, 1.0))
        .show(ui, |ui| {
            ui.label(RichText::new(key).size(11.0).color(MUTED).monospace());
        });
}

/// 虚线矩形（拖放区）
pub fn dashed_rect(painter: &egui::Painter, rect: egui::Rect, stroke: Stroke) {
    let dash = 6.0;
    let gap = 5.0;
    let draw_edge = |from: egui::Pos2, to: egui::Pos2| {
        let len = (to - from).length();
        if len <= 0.0 {
            return;
        }
        let dir = (to - from) / len;
        let mut t = 0.0;
        while t < len {
            let end = (t + dash).min(len);
            painter.line_segment([from + dir * t, from + dir * end], stroke);
            t += dash + gap;
        }
    };
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    for i in 0..4 {
        draw_edge(corners[i], corners[(i + 1) % 4]);
    }
}

pub fn divider(ui: &mut egui::Ui) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(
        rect,
        egui::Rounding::same(0.0),
        Color32::from_rgb(48, 55, 70),
    );
}

/// 简易旋转加载指示
pub fn spinner(ui: &mut egui::Ui, size: f32) {
    ui.add(egui::Spinner::new().size(size).color(ACCENT));
}

pub fn big_icon(ui: &mut egui::Ui, glyph: &str, color: Color32) {
    ui.label(RichText::new(glyph).size(56.0).color(color));
}

pub fn progress_bar(ui: &mut egui::Ui, fraction: f32, text: &str) {
    let pb = egui::ProgressBar::new(fraction.clamp(0.0, 1.0))
        .desired_width(ui.available_width().min(520.0))
        .animate(true)
        .text(RichText::new(text).size(13.0).color(TEXT));
    let pb = pb.fill(ACCENT);
    ui.add(pb);
}
