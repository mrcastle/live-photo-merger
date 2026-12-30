//! Desktop app: shows Live Photo clips on one timeline and marks the footage
//! that repeats.

// Without this, Windows opens a console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod loader;
mod moments;
mod saver;
mod stills;
#[cfg(test)]
mod test_folder;
mod timeline_view;

use app::App;
use eframe::egui::ViewportBuilder;
use std::path::PathBuf;

fn main() -> eframe::Result {
    let folder = std::env::args_os().nth(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([app::WIDTH, app::HEIGHT])
            .with_min_inner_size([app::MIN_WIDTH, 400.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Live Photo Merger",
        options,
        Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx, folder)))),
    )
}
