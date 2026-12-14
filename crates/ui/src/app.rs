//! The app window: what is open, and which screen to show.

use crate::loader::{self, Message};
use crate::timeline_view::TimelineView;
use eframe::egui::{
    self, Align, Align2, Button, CentralPanel, Color32, Context, FontId, Frame, Layout, Margin,
    Panel, ProgressBar, RichText, Stroke, Ui,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

const ACCENT: Color32 = Color32::from_rgb(76, 194, 173);

pub struct App {
    /// The folder on the timeline. It stays during a scan, so that Cancel can
    /// go back to it.
    open: Option<(PathBuf, TimelineView)>,
    scan: Option<Scan>,
    error: Option<String>,
}

struct Scan {
    folder: PathBuf,
    messages: Receiver<Message>,
    started: Instant,
    done: usize,
    total: usize,
}

/// What the user asked for in this frame.
enum Action {
    ChooseFolder,
    Scan(PathBuf),
    Cancel,
    CloseError,
}

impl App {
    pub fn new(ctx: &Context, folder: Option<PathBuf>) -> Self {
        ctx.set_theme(egui::Theme::Dark);
        ctx.all_styles_mut(|style| {
            style.spacing.button_padding = egui::vec2(12.0, 6.0);
            style.spacing.interact_size.y = 30.0;
            style.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_gray(195);
            for font in style.text_styles.values_mut() {
                font.size = (font.size * 1.1).round();
            }
        });
        let mut app = Self {
            open: None,
            scan: None,
            error: None,
        };
        if let Some(folder) = folder {
            app.scan(ctx, folder);
        }
        app
    }

    fn scan(&mut self, ctx: &Context, folder: PathBuf) {
        self.error = None;
        self.scan = Some(Scan {
            messages: loader::start(ctx.clone(), folder.clone()),
            folder,
            started: Instant::now(),
            done: 0,
            total: 0,
        });
    }

    fn receive(&mut self, ctx: &Context) {
        let Some(scan) = &mut self.scan else { return };
        let mut result = None;
        for message in scan.messages.try_iter() {
            match message {
                Message::Progress { done, total } => {
                    // Reports from parallel threads can come out of order.
                    scan.done = scan.done.max(done);
                    scan.total = total;
                }
                Message::Loaded(library) => result = Some(Ok(library)),
                Message::Failed(reason) => result = Some(Err(reason)),
            }
        }
        match result {
            Some(Ok(library)) => {
                let view = TimelineView::new(ctx, library);
                self.open = self.scan.take().map(|scan| (scan.folder, view));
            }
            Some(Err(reason)) => {
                self.scan = None;
                self.error = Some(reason);
            }
            None => {}
        }
    }

    fn act(&mut self, ctx: &Context, frame: &eframe::Frame, action: Action) {
        match action {
            Action::ChooseFolder => {
                let mut dialog = rfd::FileDialog::new()
                    .set_parent(frame)
                    .set_title("Open a folder of Live Photo clips");
                if let Some((folder, _)) = &self.open {
                    dialog = dialog.set_directory(folder);
                }
                if let Some(folder) = dialog.pick_folder() {
                    self.scan(ctx, folder);
                }
            }
            Action::Scan(folder) => self.scan(ctx, folder),
            Action::Cancel => self.scan = None,
            Action::CloseError => self.error = None,
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.receive(&ctx);

        let mut action = if let Some(scan) = &self.scan {
            show_scan(ui, scan)
        } else if let Some(reason) = &self.error {
            show_error(ui, reason, self.open.is_some())
        } else if let Some((folder, view)) = &mut self.open {
            show_timeline(ui, folder, view)
        } else {
            show_start(ui)
        };

        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            show_drop_hint(ui);
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()));
        if let Some(folder) = dropped {
            action = Some(Action::Scan(folder));
        }
        if let Some(action) = action {
            self.act(&ctx, frame, action);
        }
    }
}

fn show_start(ui: &mut Ui) -> Option<Action> {
    let mut action = None;
    centered(ui, 250.0, |ui| {
        Frame::new()
            .stroke(Stroke::new(1.5, ui.visuals().weak_text_color()))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(48, 40))
            .show(ui, |ui| {
                ui.set_width(400.0);
                ui.label(title("Open a folder of Live Photo clips"));
                ui.add_space(8.0);
                ui.label(
                    "The app finds clips that show the same moment and lines them up \
                     on one timeline. Your files are not changed.",
                );
                ui.add_space(16.0);
                if ui.add(primary_button("Open folder…")).clicked() {
                    action = Some(Action::ChooseFolder);
                }
                ui.add_space(8.0);
                ui.label("or drop a folder here");
            });
    });
    action
}

fn show_scan(ui: &mut Ui, scan: &Scan) -> Option<Action> {
    let mut action = None;
    centered(ui, 160.0, |ui| {
        ui.label(title(&format!("Reading {}", folder_name(&scan.folder))));
        ui.add_space(12.0);
        let fraction = scan.done as f32 / scan.total.max(1) as f32;
        ui.add(
            ProgressBar::new(fraction)
                .desired_width(460.0)
                .desired_height(10.0)
                .fill(ACCENT),
        );
        ui.add_space(6.0);
        ui.label(progress_text(scan.done, scan.total, scan.started.elapsed()));
        ui.add_space(12.0);
        if ui.button("Cancel").clicked() {
            action = Some(Action::Cancel);
        }
    });
    // The time left changes between messages.
    ui.ctx().request_repaint_after(Duration::from_millis(500));
    action
}

fn progress_text(done: usize, total: usize, elapsed: Duration) -> String {
    if total == 0 {
        return "Looking for clips".into();
    }
    if done == total {
        return "Comparing frames".into();
    }
    let count = format!("{done} of {total} clips read");
    // Earlier estimates are too far off to show.
    if done < 10 {
        return count;
    }
    let left = elapsed.as_secs_f64() / done as f64 * (total - done) as f64;
    if left < 90.0 {
        format!("{count}, about {:.0} s left", left.ceil())
    } else {
        format!("{count}, about {:.0} min left", (left / 60.0).ceil())
    }
}

fn show_error(ui: &mut Ui, reason: &str, can_go_back: bool) -> Option<Action> {
    let mut action = None;
    centered(ui, 140.0, |ui| {
        ui.label(title("Could not open the folder"));
        ui.add_space(8.0);
        ui.label(reason);
        ui.add_space(16.0);
        if ui.add(primary_button("Open folder…")).clicked() {
            action = Some(Action::ChooseFolder);
        }
        ui.add_space(4.0);
        if can_go_back && ui.button("Back to the timeline").clicked() {
            action = Some(Action::CloseError);
        }
    });
    action
}

fn show_timeline(ui: &mut Ui, folder: &Path, view: &mut TimelineView) -> Option<Action> {
    let mut action = None;
    let frame = Frame::side_top_panel(ui.style()).inner_margin(10);
    Panel::top("header").frame(frame).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(folder_name(folder)).strong())
                .on_hover_text(folder.display().to_string());
            view.show_summary(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let rescan = ui.button("Rescan").on_hover_text("Read this folder again");
                if rescan.clicked() {
                    action = Some(Action::Scan(folder.to_owned()));
                }
                if ui.button("Open folder…").clicked() {
                    action = Some(Action::ChooseFolder);
                }
                ui.add_space(12.0);
                view.show_check_buttons(ui);
            });
        });
    });
    view.show(ui);
    action
}

fn show_drop_hint(ui: &Ui) {
    let area = ui.ctx().content_rect();
    let painter = ui.painter();
    painter.rect_filled(area, 0.0, Color32::from_black_alpha(200));
    painter.text(
        area.center(),
        Align2::CENTER_CENTER,
        "Drop to open",
        FontId::proportional(24.0),
        Color32::WHITE,
    );
}

/// Shows a column in the middle of the window. `height` is its approximate
/// height.
fn centered(ui: &mut Ui, height: f32, add_contents: impl FnOnce(&mut Ui)) {
    CentralPanel::default().show(ui, |ui| {
        ui.add_space(((ui.available_height() - height) / 2.0).max(0.0));
        ui.vertical_centered(add_contents);
    });
}

fn title(text: &str) -> RichText {
    RichText::new(text).size(24.0).strong()
}

fn primary_button(text: &str) -> Button<'_> {
    let text = RichText::new(text).strong().color(Color32::from_gray(10));
    Button::new(text).fill(ACCENT)
}

fn folder_name(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_text_gives_the_time_left_after_ten_clips() {
        let text = |done, total, seconds| progress_text(done, total, Duration::from_secs(seconds));
        assert_eq!(text(0, 0, 0), "Looking for clips");
        assert_eq!(text(5, 80, 5), "5 of 80 clips read");
        assert_eq!(text(20, 80, 10), "20 of 80 clips read, about 30 s left");
        assert_eq!(text(20, 800, 10), "20 of 800 clips read, about 7 min left");
        assert_eq!(text(80, 80, 40), "Comparing frames");
    }
}
