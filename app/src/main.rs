//! Edit Room — десктопний відеоредактор з агентом Claude.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod preview;
mod secrets;
mod timeline;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_title("Edit Room").with_inner_size([1440.0, 900.0]).with_min_inner_size([1024.0, 640.0]).with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("Edit Room", options, Box::new(|cc| Ok(Box::new(app::EditRoomApp::new(cc)))))
}
