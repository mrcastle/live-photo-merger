//! The app window: what is open, and which screen to show.

use crate::loader::{self, Message};
use crate::open_dialog;
use crate::saver;
use crate::selection::Selection;
use crate::timeline_view::TimelineView;
use eframe::egui::{
    self, Align2, Button, CentralPanel, Color32, Context, FontId, Frame, Id, Margin, Modal, Panel,
    ProgressBar, RichText, Sides, Stroke, Ui, ViewportCommand,
};
use live_photo_merger_core::merge;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const ACCENT: Color32 = Color32::from_rgb(76, 194, 173);
/// The size of the window when it opens.
pub const WIDTH: f32 = 1100.0;
pub const HEIGHT: f32 = 760.0;
/// The narrowest window that the layout fits.
pub const MIN_WIDTH: f32 = 640.0;

pub struct App {
    /// The clips on the timeline. They stay during a scan, so that Cancel can
    /// go back to them.
    open: Option<(Selection, TimelineView)>,
    scan: Option<Scan>,
    saving: Option<Saving>,
    /// Cancelled saves that may still be stopping ffmpeg.
    stopping: Vec<saver::Stopping>,
    /// Cancelled scans whose workers may still be reading files.
    cancelled: Vec<JoinHandle<()>>,
    saved: Option<Saved>,
    error: Option<Problem>,
    /// Clips to read when the user agrees to clear the check answers.
    confirm: Option<Selection>,
    /// Ends the process after the window closes. A close takes it, so it runs
    /// once. Tests replace it, because the process is the test run.
    exit: Option<Box<dyn FnOnce() + Send>>,
}

/// Something that failed, to show the user.
struct Problem {
    title: &'static str,
    reason: String,
}

struct Scan {
    selection: Selection,
    messages: Receiver<Message>,
    thread: JoinHandle<()>,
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
    Open,
    Scan(Selection),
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
    pub fn new(ctx: &Context, selection: Option<Selection>) -> Self {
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
            cancelled: Vec::new(),
            saved: None,
            error: None,
            confirm: None,
            exit: Some(Box::new(|| std::process::exit(0))),
        };
        if let Some(selection) = selection {
            app.scan(ctx, selection);
        }
        app
    }

    /// Reads the clips, after the user agrees to clear the answers, if there
    /// are any. A new timeline has no answers.
    fn ask_to_scan(&mut self, ctx: &Context, selection: Selection) {
        let answered = self.open.as_ref().map_or(0, |(_, view)| view.answered());
        if answered > 0 {
            self.confirm = Some(selection);
        } else {
            self.scan(ctx, selection);
        }
    }

    fn scan(&mut self, ctx: &Context, selection: Selection) {
        self.confirm = None;
        self.error = None;
        self.saved = None;
        self.cancel_scan();
        let (messages, thread) = loader::start(ctx.clone(), selection.clone());
        self.scan = Some(Scan {
            messages,
            thread,
            selection,
            started: Instant::now(),
            done: 0,
            total: 0,
        });
    }

    fn cancel_scan(&mut self) {
        if let Some(scan) = self.scan.take() {
            self.cancelled.push(scan.thread);
        }
    }

    fn receive(&mut self, ctx: &Context) {
        let Some(scan) = &mut self.scan else { return };
        let mut result = None;
        loop {
            let message = match scan.messages.try_recv() {
                Ok(message) => message,
                Err(TryRecvError::Empty) => break,
                // The loader sends a result before it ends, unless a bug
                // stops it.
                Err(TryRecvError::Disconnected) => {
                    let reason = "Reading stopped because of an error in the app.";
                    result.get_or_insert(Err(reason.to_string()));
                    break;
                }
            };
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
                self.open = self.scan.take().map(|scan| (scan.selection, view));
            }
            Some(Err(reason)) => {
                self.scan = None;
                self.error = Some(Problem {
                    title: "Could not open the clips",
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
        let Some((selection, _)) = &self.open else {
            return;
        };
        let name = merge::file_name(chrono::Local::now().naive_local());
        let mut dialog = rfd::FileDialog::new()
            .set_parent(frame)
            .set_title("Save video")
            .set_file_name(name)
            .add_filter("MP4 video", &["mp4"]);
        if let Some(parent) = selection.folder().and_then(Path::parent) {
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
        self.start_save(ctx, output);
    }

    fn start_save(&mut self, ctx: &Context, output: PathBuf) {
        let Some((_, view)) = &self.open else {
            return;
        };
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

    /// Lets the window close as usual when no work runs. Otherwise hides the
    /// window at once, and ends the process when a save has stopped and
    /// removed its partial files. ffmpeg can take seconds to stop, and a
    /// window that waits for it is "Not responding" on Windows.
    ///
    /// Ending the process also stops a scan, even a cancelled one, whose
    /// workers would otherwise keep the window open until they finish their
    /// files. A scan writes nothing, so nothing is lost.
    fn close(&mut self, ctx: &Context) {
        let working = self.scan.is_some()
            || self.saving.is_some()
            || self.stopping.iter().any(|stopping| !stopping.is_finished())
            || self.cancelled.iter().any(|scan| !scan.is_finished());
        if !working {
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        let Some(exit) = self.exit.take() else {
            return;
        };
        let saving = self.saving.take().map(|saving| saving.saver.cancel());
        let stopping: Vec<_> = self.stopping.drain(..).chain(saving).collect();
        thread::spawn(move || {
            for stopping in stopping {
                stopping.wait();
            }
            exit();
        });
    }

    fn act(&mut self, ctx: &Context, frame: &eframe::Frame, action: Action) {
        match action {
            Action::Open => {
                let folder = self.open.as_ref().and_then(|(open, _)| open.folder());
                let picked = open_dialog::pick(frame, folder).and_then(Selection::new);
                if let Some(selection) = picked {
                    self.ask_to_scan(ctx, selection);
                }
            }
            Action::Scan(selection) => self.ask_to_scan(ctx, selection),
            Action::ConfirmScan => {
                if let Some(selection) = self.confirm.take() {
                    self.scan(ctx, selection);
                }
            }
            Action::CancelConfirm => self.confirm = None,
            Action::Cancel => self.cancel_scan(),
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
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            self.close(&ctx);
        }
        self.receive(&ctx);
        self.receive_save();
        self.stopping.retain(|stopping| !stopping.is_finished());
        self.cancelled.retain(|scan| !scan.is_finished());

        let mut action = if let Some(scan) = &self.scan {
            show_scan(ui, scan)
        } else if let Some(saving) = &self.saving {
            show_saving(ui, saving)
        } else if let Some(saved) = &self.saved {
            show_saved(ui, saved)
        } else if let Some(problem) = &self.error {
            show_error(ui, problem, self.open.is_some())
        } else if let Some((selection, view)) = &mut self.open {
            show_timeline(ui, selection, view)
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
        let dropped = ctx.input(|i| {
            let paths = i
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_owned());
            Selection::new(paths.collect())
        });
        if let Some(selection) = dropped.filter(|_| self.saving.is_none()) {
            action = Some(Action::Scan(selection));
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
                ui.label(title("Open Live Photo clips"));
                ui.add_space(8.0);
                ui.label(
                    "The app finds clips that show the same moment and lines them up \
                     on one timeline. Your files are not changed.",
                );
                ui.add_space(16.0);
                if ui.add(primary_button("Open…")).clicked() {
                    action = Some(Action::Open);
                }
                ui.add_space(8.0);
                ui.label("Choose clips or a folder, or drop them here");
            });
    });
    action
}

fn show_scan(ui: &mut Ui, scan: &Scan) -> Option<Action> {
    let mut action = None;
    centered(ui, 160.0, |ui| {
        ui.label(title(&format!("Reading {}", scan.selection.name())));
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
        if ui.add(primary_button("Open…")).clicked() {
            action = Some(Action::Open);
        }
        ui.add_space(4.0);
        if can_go_back && ui.button("Back to the timeline").clicked() {
            action = Some(Action::CloseError);
        }
    });
    action
}

fn show_timeline(ui: &mut Ui, selection: &Selection, view: &mut TimelineView) -> Option<Action> {
    let mut action = None;
    let frame = Frame::side_top_panel(ui.style()).inner_margin(10);
    Panel::top("header").frame(frame).show(ui, |ui| {
        // The buttons keep their size in a narrow window, and the text is cut.
        Sides::new().shrink_left().truncate().show(
            ui,
            |ui| {
                ui.label(RichText::new(selection.name()).strong())
                    .on_hover_text(selection.description());
            },
            |ui| {
                let rescan = ui
                    .button("Rescan")
                    .on_hover_text("Read the same clips again");
                if rescan.clicked() {
                    action = Some(Action::Scan(selection.clone()));
                }
                if ui.button("Open…").clicked() {
                    action = Some(Action::Open);
                }
                if ui.add(primary_button("Save video…")).clicked() {
                    action = Some(Action::Save);
                }
            },
        );
        view.show_status(ui);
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
            "Reading clips makes a new timeline. This clears {answers}."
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_folder;
    use egui::{accesskit::Role, Key, Rect, ViewportEvent, ViewportId};
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    use egui_kittest::Harness;
    use live_photo_merger_core::picture::FilmStrip;
    use live_photo_merger_core::test_clips::TestClip;
    use std::sync::{Arc, Mutex};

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

    /// Opens a folder in the app and waits for the timeline.
    fn open(width: f32, folder: &Path) -> Harness<'static, App> {
        let mut harness =
            test_folder::harness(width).build_eframe(|cc| App::new(&cc.egui_ctx, None));
        test_folder::use_app_texture_limit(&mut harness);
        let ctx = harness.ctx.clone();
        harness
            .state_mut()
            .scan(&ctx, test_folder::selection(&[folder]));
        test_folder::wait_for(&mut harness, "the timeline", |app| app.scan.is_none());
        let error = harness.state().error.as_ref().map(|e| &e.reason);
        assert!(error.is_none(), "{error:?}");
        harness
    }

    fn answered(app: &App) -> Option<usize> {
        app.open.as_ref().map(|(_, view)| view.answered())
    }

    #[test]
    fn a_rescan_asks_before_it_clears_the_answers() {
        let folder = test_folder::with_one_check();
        let mut harness = open(WIDTH, folder.path());
        harness.key_press(Key::N);
        harness.run_ok();
        harness.get_by_label("Same footage").click();
        harness.run_ok();
        assert_eq!(answered(harness.state()), Some(1));

        harness.get_by_label("Rescan").click();
        harness.run_ok();
        harness.get_by_label("Clear your answers?");
        harness.get_by_label("Cancel").click();
        harness.run_ok();
        assert!(harness.state().scan.is_none());
        assert_eq!(answered(harness.state()), Some(1));

        harness.get_by_label("Rescan").click();
        harness.run_ok();
        harness.get_by_label("Clear and read").click();
        harness.run_ok();
        assert!(harness.state().scan.is_some());
        test_folder::wait_for(&mut harness, "the new timeline", |app| app.scan.is_none());
        assert_eq!(answered(harness.state()), Some(0));
    }

    /// A file that the harness drops on the window.
    #[derive(Debug)]
    struct Dropped(PathBuf);

    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &Path {
            &self.0
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            std::fs::read(&self.0).map_err(|error| error.to_string())
        }
    }

    #[test]
    fn dropped_clips_open_and_a_rescan_reads_the_same_clips() {
        let folder = test_folder::with_one_check();
        let note = folder.path().join("notes.txt");
        std::fs::write(&note, "not a clip").unwrap();
        let mut harness =
            test_folder::harness(WIDTH).build_eframe(|cc| App::new(&cc.egui_ctx, None));
        test_folder::use_app_texture_limit(&mut harness);
        // Not `broken.MOV`, which the folder also has.
        for path in [
            folder.path().join("first.MOV"),
            folder.path().join("second.MOV"),
            note,
        ] {
            harness
                .input_mut()
                .dropped_files
                .push(Arc::new(Dropped(path)));
        }
        harness.step();
        test_folder::wait_for(&mut harness, "the timeline", |app| app.scan.is_none());

        let folder_name = folder.path().file_name().unwrap().display().to_string();
        let check = |harness: &Harness<'_, App>| {
            harness.get_by_label(&format!("3 files from {folder_name}"));
            harness.get_by_label("2 clips, 1 moment with overlaps");
            harness.get_by_label("1 file not read");
        };
        check(&harness);

        harness.get_by_label("Rescan").click();
        harness.run_ok();
        assert!(harness.state().scan.is_some());
        test_folder::wait_for(&mut harness, "the new timeline", |app| app.scan.is_none());
        check(&harness);
    }

    #[test]
    fn a_scan_that_a_bug_stops_shows_an_error() {
        let folder = test_folder::with_one_check();
        // Without the texture limit of the app, the loader panics on the first
        // page of a film strip.
        let mut harness =
            test_folder::harness(WIDTH).build_eframe(|cc| App::new(&cc.egui_ctx, None));
        let ctx = harness.ctx.clone();
        // A page has a row of frames of a 16:9 clip at the strip height.
        let page_width = FilmStrip::COLUMNS * (loader::STRIP_HEIGHT * 16).div_ceil(9);
        let limit = ctx.input(|i| i.max_texture_side);
        assert!(
            limit < page_width,
            "the harness allows textures of {limit} pixels, so the loader does not fail"
        );
        harness
            .state_mut()
            .scan(&ctx, test_folder::selection(&[folder.path()]));
        test_folder::wait_for(&mut harness, "the end of the scan", |app| {
            app.scan.is_none()
        });
        harness.get_by_label("Could not open the clips");
        harness.get_by_label("Reading stopped because of an error in the app.");
    }

    /// Returns the work folders of the saves of this process.
    fn work_folders() -> Vec<PathBuf> {
        let prefix = format!("live-photo-merger-{}-", std::process::id());
        let entries = std::fs::read_dir(std::env::temp_dir()).unwrap();
        let entries = entries.map(|entry| entry.unwrap());
        let ours = entries.filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix));
        ours.map(|entry| entry.path()).collect()
    }

    /// Asks the app to close the window, as the close button does. Returns the
    /// commands of the frame, and how long the frame took.
    fn request_close(harness: &mut Harness<'_, App>) -> (Vec<ViewportCommand>, Duration) {
        let root = harness.input_mut().viewports.entry(ViewportId::ROOT);
        root.or_default().events.push(ViewportEvent::Close);
        let started = Instant::now();
        harness.step();
        let frame = started.elapsed();
        let output = &harness.output().viewport_output[&ViewportId::ROOT];
        (output.commands.clone(), frame)
    }

    #[test]
    fn a_close_with_no_work_closes_the_window_as_usual() {
        let folder = test_folder::with_one_check();
        let mut harness = open(WIDTH, folder.path());
        // So that a close that ends the process cannot end the test run.
        harness.state_mut().exit = Some(Box::new(|| {}));
        let (commands, _) = request_close(&mut harness);
        assert!(!commands.contains(&ViewportCommand::CancelClose));
        assert!(harness.state().exit.is_some(), "the app ended the process");
    }

    #[test]
    fn a_close_after_a_cancelled_scan_ends_the_process() {
        let folder = test_folder::with_one_check();
        let mut harness =
            test_folder::harness(WIDTH).build_eframe(|cc| App::new(&cc.egui_ctx, None));
        test_folder::use_app_texture_limit(&mut harness);
        let ended = Arc::new(Mutex::new(false));
        let exit = {
            let ended = Arc::clone(&ended);
            move || *ended.lock().unwrap() = true
        };
        harness.state_mut().exit = Some(Box::new(exit));
        let ctx = harness.ctx.clone();
        harness
            .state_mut()
            .scan(&ctx, test_folder::selection(&[folder.path()]));
        // The workers run ffmpeg on each clip, which takes much longer than
        // this, so they still read when the window closes.
        harness.state_mut().cancel_scan();

        let (commands, _) = request_close(&mut harness);
        assert!(commands.contains(&ViewportCommand::CancelClose));
        assert!(commands.contains(&ViewportCommand::Visible(false)));
        test_folder::wait_for(&mut harness, "the end of the process", |_| {
            *ended.lock().unwrap()
        });
    }

    #[test]
    fn a_close_during_a_save_hides_the_window_and_stops_the_save_first() {
        // Large clips, so that the save still encodes when the window closes.
        let folder = tempfile::tempdir().unwrap();
        let source = "testsrc2=size=1920x1080:rate=30";
        TestClip {
            source,
            ..TestClip::default()
        }
        .generate(&folder.path().join("first.MOV"));
        TestClip {
            source,
            start: 2,
            capture_time: "10:00:02",
            ..TestClip::default()
        }
        .generate(&folder.path().join("second.MOV"));
        let mut harness = open(WIDTH, folder.path());

        // Records whether the save had removed its files when the process
        // would end.
        let clean = Arc::new(Mutex::new(None));
        let output = folder.path().join("merged.mp4");
        let exit = {
            let (clean, folder) = (Arc::clone(&clean), folder.path().to_owned());
            move || {
                let partial = std::fs::read_dir(&folder)
                    .unwrap()
                    .any(|entry| entry.unwrap().path().extension() == Some("part".as_ref()));
                *clean.lock().unwrap() = Some(!partial && work_folders().is_empty());
            }
        };
        harness.state_mut().exit = Some(Box::new(exit));
        let ctx = harness.ctx.clone();
        harness.state_mut().start_save(&ctx, output.clone());
        test_folder::wait_for(&mut harness, "the save to encode", |_| {
            // A save that ends removes its work folder, maybe after the list.
            let segments = work_folders()
                .into_iter()
                .filter_map(|f| std::fs::read_dir(f).ok())
                .flatten();
            segments.count() > 0
        });

        let (commands, frame) = request_close(&mut harness);
        // Much less than the seconds that ffmpeg takes to stop, with time for
        // the other tests that run at the same time.
        assert!(frame < Duration::from_secs(1), "the close took {frame:?}");
        assert!(commands.contains(&ViewportCommand::CancelClose));
        assert!(commands.contains(&ViewportCommand::Visible(false)));

        test_folder::wait_for(&mut harness, "the end of the process", |_| {
            clean.lock().unwrap().is_some()
        });
        assert_eq!(*clean.lock().unwrap(), Some(true), "files were left");
        assert!(!output.exists());
    }

    #[test]
    fn the_controls_and_text_fit_every_window_width() {
        let folder = test_folder::with_one_check();
        let mut harness = open(MIN_WIDTH, folder.path());
        // The answer buttons show only on a check.
        harness.key_press(Key::N);
        harness.run_ok();
        harness.get_by_label("Same footage");

        // Text that wraps can fail at a width between the narrowest and the
        // one that the window opens with.
        let mut width = MIN_WIDTH;
        while width <= WIDTH {
            harness.set_size(egui::vec2(width, HEIGHT));
            harness.run_ok();
            assert_fits(&harness, width);
            width += 20.0;
        }
    }

    /// Asserts that each control and text is in the window, and that none
    /// covers another.
    fn assert_fits(harness: &Harness<'_, App>, width: f32) {
        let window = harness.ctx.content_rect();
        let shown: Vec<(String, Rect)> = harness
            .root()
            .children_recursive()
            .filter_map(|node| {
                let item = node.accesskit_node();
                let role = item.role();
                matches!(role, Role::Button | Role::Slider | Role::Label).then(|| {
                    let text = item.label().or_else(|| item.value()).unwrap_or_default();
                    (format!("{role:?} {text:?}"), node.rect())
                })
            })
            .collect();
        for (i, (item, rect)) in shown.iter().enumerate() {
            let outside = !window.contains_rect(*rect);
            assert!(!outside, "at {width} px, {item} is outside the window");
            for (other, other_rect) in &shown[i + 1..] {
                let shared = rect.intersect(*other_rect);
                let overlaps = shared.width() > 0.0 && shared.height() > 0.0;
                assert!(!overlaps, "at {width} px, {item} overlaps {other}");
            }
        }
    }
}
