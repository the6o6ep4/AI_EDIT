//! Edit Room — десктопний відеоредактор з агентом Claude.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod mcp_link;
mod media_cache;
mod preview;
mod scopes;
mod theme;
mod timeline;

fn main() -> eframe::Result<()> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png")).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_title("Edit Room").with_inner_size([1440.0, 900.0]).with_min_inner_size([1180.0, 700.0]).with_drag_and_drop(true).with_icon(icon).with_app_id("edit-room"),
        ..Default::default()
    };
    eframe::run_native("Edit Room", options, Box::new(|cc| Ok(Box::new(app::EditRoomApp::new(cc)))))
}
