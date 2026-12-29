//! The app window: what is open, and which screen to show.

use crate::loader::{self, Message};
use crate::saver;
use crate::timeline_view::TimelineView;
use eframe::egui::{
    self, Align2, Button, CentralPanel, Color32, Context, FontId, Frame, Id, Margin, Modal, Panel,
    ProgressBar, RichText, Sides, Stroke, Ui,
};
use live_photo_merger_core::merge;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

const ACCENT: Color32 = Color32::from_rgb(76, 194, 173);

pub struct App {
    /// The folder on the timeline. It stays during a scan, so that Cancel can
    /// go back to it.
    open: Option<(PathBuf, TimelineView)>,
    scan: Option<Scan>,
    saving: Option<Saving>,
    /// Cancelled saves that may still be stopping ffmpeg.
    stopping: Vec<saver::Stopping>,
    saved: Option<Saved>,
    error: Option<Problem>,
    /// A folder to read when the user agrees to clear the check answers.
    confirm: Option<PathBuf>,
}

/// Something that failed, to show the user.
struct Problem {
    title: &'static str,
    reason: String,
}

struct Scan {
    folder: PathBuf,
    messages: Receiver<Message>,
    started: Instant,
    done: usize,
    total: usize,
}

struct Saving {
    output: PathBuf,
    saver: saver::Saver,
    started: Instant,
    /// Seconds of video saved.
    done: f64,
    /// Seconds of video in all.
    total: f64,
    /// Checks that the user did not answer.
    unanswered: usize,
    /// Clips that the video has a part of.
    clips: usize,
}

struct Saved {
    output: PathBuf,
    seconds: f64,
    clips: usize,
}

/// What the user asked for in this frame.
enum Action {
    ChooseFolder,
    Scan(PathBuf),
    ConfirmScan,
    CancelConfirm,
    Cancel,
    CloseError,
    Save,
    CancelSave,
    ShowInFolder(PathBuf),
    CloseSaved,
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
            saving: None,
            stopping: Vec::new(),
            saved: None,
            error: None,
            confirm: None,
        };
        if let Some(folder) = folder {
            app.scan(ctx, folder);
        }
        app
    }

    /// Reads a folder, after the user agrees to clear the answers, if there are
    /// any. A new timeline has no answers.
    fn ask_to_scan(&mut self, ctx: &Context, folder: PathBuf) {
        let answered = self.open.as_ref().map_or(0, |(_, view)| view.answered());
        if answered > 0 {
            self.confirm = Some(folder);
        } else {
            self.scan(ctx, folder);
        }
    }

    fn scan(&mut self, ctx: &Context, folder: PathBuf) {
        self.confirm = None;
        self.error = None;
        self.saved = None;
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
                self.error = Some(Problem {
                    title: "Could not open the folder",
                    reason,
                });
            }
            None => {}
        }
    }

    fn receive_save(&mut self) {
        let Some(saving) = &mut self.saving else {
            return;
        };
        let mut result = None;
        for message in saving.saver.messages.try_iter() {
            match message {
                saver::Message::Progress { done, total } => {
                    (saving.done, saving.total) = (done, total);
                }
                saver::Message::Saved => result = Some(Ok(())),
                saver::Message::Failed(reason) => result = Some(Err(reason)),
            }
        }
        match result {
            Some(Ok(())) => {
                self.saved = self.saving.take().map(|saving| Saved {
                    output: saving.output,
                    seconds: saving.total,
                    clips: saving.clips,
                });
            }
            Some(Err(reason)) => {
                self.saving = None;
                self.error = Some(Problem {
                    title: "Could not save the video",
                    reason,
                });
            }
            None => {}
        }
    }

    /// Asks where to save the video, and starts the save.
    fn save(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let Some((folder, view)) = &self.open else {
            return;
        };
        let name = merge::file_name(chrono::Local::now().naive_local());
        let mut dialog = rfd::FileDialog::new()
            .set_parent(frame)
            .set_title("Save video")
            .set_file_name(name)
            .add_filter("MP4 video", &["mp4"]);
        if let Some(parent) = folder.parent() {
            dialog = dialog.set_directory(parent);
        }
        let Some(mut output) = dialog.save_file() else {
            return;
        };
        let is_mp4 = output
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
        if !is_mp4 {
            output.as_mut_os_string().push(".mp4");
        }
        let parts = view.video();
        let clips: HashSet<usize> = parts.iter().map(|part| part.clip).collect();
        self.saving = Some(Saving {
            clips: clips.len(),
            saver: saver::start(ctx.clone(), parts, output.clone()),
            output,
            started: Instant::now(),
            done: 0.0,
            total: 0.0,
            unanswered: view.unanswered(),
        });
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
                    self.ask_to_scan(ctx, folder);
                }
            }
            Action::Scan(folder) => self.ask_to_scan(ctx, folder),
            Action::ConfirmScan => {
                if let Some(folder) = self.confirm.take() {
                    self.scan(ctx, folder);
                }
            }
            Action::CancelConfirm => self.confirm = None,
            Action::Cancel => self.scan = None,
            Action::CloseError => self.error = None,
            Action::Save => self.save(ctx, frame),
            Action::CancelSave => {
                if let Some(saving) = self.saving.take() {
                    self.stopping.push(saving.saver.cancel());
                }
            }
            Action::ShowInFolder(path) => show_in_folder(&path),
            Action::CloseSaved => self.saved = None,
        }
    }
}

impl eframe::App for App {
    fn on_exit(&mut self) {
        let saving = self.saving.take().map(|saving| saving.saver.cancel());
        for stopping in self.stopping.drain(..).chain(saving) {
            stopping.wait();
        }
        // The window stays open after this until the scan's workers finish,
        // which can take many seconds. A scan writes nothing, so ending the
        // process here loses nothing.
        if self.scan.is_some() {
            std::process::exit(0);
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.receive(&ctx);
        self.receive_save();
        self.stopping.retain(|stopping| !stopping.is_finished());

        let mut action = if let Some(scan) = &self.scan {
            show_scan(ui, scan)
        } else if let Some(saving) = &self.saving {
            show_saving(ui, saving)
        } else if let Some(saved) = &self.saved {
            show_saved(ui, saved)
        } else if let Some(problem) = &self.error {
            show_error(ui, problem, self.open.is_some())
        } else if let Some((folder, view)) = &mut self.open {
            show_timeline(ui, folder, view)
        } else {
            show_start(ui)
        };

        if self.confirm.is_some() {
            if let Some((_, view)) = &self.open {
                action = show_confirm(&ctx, view.answered()).or(action);
            }
        }
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            show_drop_hint(ui);
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()));
        if let Some(folder) = dropped.filter(|_| self.saving.is_none()) {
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
    format!("{count}, {}", time_left(left))
}

fn time_left(seconds: f64) -> String {
    if seconds < 90.0 {
        format!("about {:.0} s left", seconds.ceil())
    } else {
        format!("about {:.0} min left", (seconds / 60.0).ceil())
    }
}

fn show_saving(ui: &mut Ui, saving: &Saving) -> Option<Action> {
    let mut action = None;
    centered(ui, 190.0, |ui| {
        ui.label(title("Saving the video"));
        ui.add_space(12.0);
        let fraction = (saving.done / saving.total.max(0.001)) as f32;
        ui.add(
            ProgressBar::new(fraction)
                .desired_width(460.0)
                .desired_height(10.0)
                .fill(ACCENT),
        );
        ui.add_space(6.0);
        ui.label(save_text(
            saving.done,
            saving.total,
            saving.started.elapsed(),
        ));
        if saving.unanswered > 0 {
            ui.add_space(6.0);
            ui.label(unanswered_text(saving.unanswered));
        }
        ui.add_space(12.0);
        if ui.button("Cancel").clicked() {
            action = Some(Action::CancelSave);
        }
    });
    ui.ctx().request_repaint_after(Duration::from_millis(500));
    action
}

fn save_text(done: f64, total: f64, elapsed: Duration) -> String {
    if total <= 0.0 {
        return "Getting ready".into();
    }
    if done >= total {
        return "Finishing the video".into();
    }
    let count = format!("{} of {} of video saved", minutes(done), minutes(total));
    // Earlier estimates are too far off to show.
    if done < total / 10.0 {
        return count;
    }
    let left = elapsed.as_secs_f64() / done * (total - done);
    format!("{count}, {}", time_left(left))
}

fn unanswered_text(count: usize) -> String {
    if count == 1 {
        "1 overlap was not checked. The video uses the app's guess for it.".into()
    } else {
        format!("{count} overlaps were not checked. The video uses the app's guess for them.")
    }
}

/// Formats seconds as minutes and seconds, to the nearest second, for
/// example `1:05`.
fn minutes(seconds: f64) -> String {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a video is shorter than many years"
    )]
    let seconds = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn show_saved(ui: &mut Ui, saved: &Saved) -> Option<Action> {
    let mut action = None;
    centered(ui, 160.0, |ui| {
        ui.label(title("Video saved"));
        ui.add_space(8.0);
        ui.label(RichText::new(saved.output.display().to_string()).monospace());
        ui.add_space(6.0);
        ui.label(format!(
            "{} of video from {} clips. Repeated footage is left out.",
            minutes(saved.seconds),
            saved.clips
        ));
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            let width = 150.0 + 170.0 + ui.spacing().item_spacing.x;
            ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
            if ui
                .add(primary_button("Show in folder").min_size(egui::vec2(150.0, 0.0)))
                .clicked()
            {
                action = Some(Action::ShowInFolder(saved.output.clone()));
            }
            let back = Button::new("Back to the timeline").min_size(egui::vec2(170.0, 0.0));
            if ui.add(back).clicked() {
                action = Some(Action::CloseSaved);
            }
        });
    });
    action
}

/// Opens the file manager at the file.
fn show_in_folder(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg("-R").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(folder) = path.parent() {
            let _ = Command::new("xdg-open").arg(folder).spawn();
        }
    }
}

fn show_error(ui: &mut Ui, problem: &Problem, can_go_back: bool) -> Option<Action> {
    let mut action = None;
    centered(ui, 140.0, |ui| {
        ui.label(title(problem.title));
        ui.add_space(8.0);
        ui.label(&problem.reason);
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
        // The buttons keep their size in a narrow window, and the text is cut.
        Sides::new().shrink_left().truncate().show(
            ui,
            |ui| {
                ui.label(RichText::new(folder_name(folder)).strong())
                    .on_hover_text(folder.display().to_string());
                view.show_summary(ui);
            },
            |ui| {
                let rescan = ui.button("Rescan").on_hover_text("Read this folder again");
                if rescan.clicked() {
                    action = Some(Action::Scan(folder.to_owned()));
                }
                if ui.button("Open folder…").clicked() {
                    action = Some(Action::ChooseFolder);
                }
                if ui.add(primary_button("Save video…")).clicked() {
                    action = Some(Action::Save);
                }
            },
        );
        view.show_checks(ui);
    });
    view.show(ui);
    action
}

/// Asks before a new timeline clears the answers. `answered` is the number of
/// answers.
fn show_confirm(ctx: &Context, answered: usize) -> Option<Action> {
    let mut action = None;
    let modal = Modal::new(Id::unique("confirm")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.label(RichText::new("Clear your answers?").size(18.0).strong());
        ui.add_space(8.0);
        let answers = if answered == 1 {
            "your answer to 1 check".into()
        } else {
            format!("your answers to {answered} checks")
        };
        ui.label(format!(
            "Reading a folder makes a new timeline. This clears {answers}."
        ));
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            if ui.button("Clear and read").clicked() {
                action = Some(Action::ConfirmScan);
            }
            if ui.button("Cancel").clicked() {
                action = Some(Action::CancelConfirm);
            }
        });
    });
    if modal.should_close() && action.is_none() {
        action = Some(Action::CancelConfirm);
    }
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

    #[test]
    fn save_text_gives_the_time_left_after_a_tenth() {
        let text = |done, total, seconds| save_text(done, total, Duration::from_secs(seconds));
        assert_eq!(text(0.0, 0.0, 0), "Getting ready");
        assert_eq!(text(5.0, 70.0, 1), "0:05 of 1:10 of video saved");
        assert_eq!(
            text(35.0, 70.0, 10),
            "0:35 of 1:10 of video saved, about 10 s left"
        );
        assert_eq!(text(70.0, 70.0, 20), "Finishing the video");
    }
}
