//! Real clips and the app's real loader, for the UI tests. The tests need
//! ffmpeg with the libx264 encoder, and fail without it.

use crate::app;
use crate::loader::{self, Library, Message};
use crate::selection::Selection;
use eframe::egui::{vec2, Context};
use egui_kittest::{Harness, HarnessBuilder};
use live_photo_merger_core::test_clips::TestClip;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// Long enough for a debug build to read the clips on a slow computer.
const TIMEOUT: Duration = Duration::from_mins(1);

/// Generates two clips of 90 frames. The second starts 2 s into the first, so
/// they share 30 frames. The second is saved with loss, as a phone does, so its
/// shared frames only look the same, and the app asks the user to check them.
/// The folder also has a file that is not a clip.
pub fn with_one_check() -> TempDir {
    // A long name with spaces, as a folder of imported clips can have. A
    // narrow window has no space for all of it.
    let folder = tempfile::Builder::new()
        .prefix("Live Photos from the phone, imported for the merge test ")
        .tempdir()
        .unwrap();
    TestClip::default().generate(&folder.path().join("first.MOV"));
    TestClip {
        start: 2,
        capture_time: "10:00:02",
        qp: 20,
        ..TestClip::default()
    }
    .generate(&folder.path().join("second.MOV"));
    // A file that the app cannot read adds the list of skipped files to the
    // layout.
    std::fs::write(folder.path().join("broken.MOV"), "not a video").unwrap();
    folder
}

/// Reads a folder with the loader of the app.
pub fn load(ctx: &Context, folder: &Path) -> Library {
    let (messages, _) = loader::start(ctx.clone(), selection(&[folder]));
    for message in &messages {
        match message {
            Message::Progress { .. } => {}
            Message::Loaded(library) => return library,
            Message::Failed(reason) => panic!("{reason}"),
        }
    }
    panic!("the loader stopped without a result");
}

/// Returns a selection of the paths.
pub fn selection(paths: &[&Path]) -> Selection {
    Selection::new(paths.iter().map(|path| path.to_path_buf()).collect()).unwrap()
}

/// Returns a harness builder with the height of the app's window.
pub fn harness<State>(width: f32) -> HarnessBuilder<State> {
    // The harness has only egui's own fonts, which have no arrows for the
    // compare hint.
    Harness::builder()
        .allow_missing_glyphs()
        .with_size(vec2(width, app::HEIGHT))
}

/// Gives the harness the largest texture of the app. eframe's wgpu renderer
/// needs a GPU with textures of 8192 pixels a side. Without this, the harness
/// has egui's default of 2048, which is less than a page of a film strip.
pub fn use_app_texture_limit<State>(harness: &mut Harness<'_, State>) {
    harness.input_mut().max_texture_side = Some(8192);
    harness.step();
}

/// Runs frames until `done` is true for the state. Background threads send the
/// results, so the harness must wait in real time.
pub fn wait_for<State>(
    harness: &mut Harness<'_, State>,
    what: &str,
    done: impl Fn(&State) -> bool,
) {
    let started = Instant::now();
    while !done(harness.state()) {
        assert!(started.elapsed() < TIMEOUT, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(50));
        harness.step();
    }
    // Only a run checks that each control has a name.
    harness.run_ok();
}
