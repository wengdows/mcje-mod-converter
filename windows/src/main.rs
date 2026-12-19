#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod catalog;
mod fonts;
mod jar_meta;
mod jobs;
mod model;
mod providers;
mod tempdir;
mod ui;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([920.0, 800.0])
            .with_min_inner_size([860.0, 720.0])
            .with_title("MCJE模组转版本")
            .with_icon(window_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "MCJE模组转版本",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}

/// 窗口 / 任务栏图标（assets/icon_256.rgba 由 tools/make_icons.py 生成）
fn window_icon() -> egui::IconData {
    const RGBA: &[u8] = include_bytes!("../assets/icon_256.rgba");
    egui::IconData {
        rgba: RGBA.to_vec(),
        width: 256,
        height: 256,
    }
}
