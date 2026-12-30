//! Reads a folder of clips on background threads, so the window stays
//! responsive.

use eframe::egui::{
    pos2, vec2, ColorImage, Context, Rect, TextureHandle, TextureId, TextureOptions,
};
use live_photo_merger_core::ffmpeg;
use live_photo_merger_core::frames::{self, Frame};
use live_photo_merger_core::picture::{FilmStrip, Picture};
use live_photo_merger_core::probe::{self, Clip, Skipped};
use live_photo_merger_core::timeline::{self, Timeline};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};

/// More than the height of a row, so that strips stay sharp on high-DPI screens.
pub const STRIP_HEIGHT: usize = 120;

pub enum Message {
    Progress { done: usize, total: usize },
    Loaded(Library),
    Failed(String),
}

/// All that the timeline shows.
pub struct Library {
    pub timeline: Timeline,
    /// By clip index.
    pub strips: Vec<Strip>,
    /// Time of every frame of each clip, by clip index.
    pub times: Vec<Vec<f64>>,
    pub skipped: Vec<Skipped>,
}

/// A film strip on the GPU.
pub struct Strip {
    pages: Vec<TextureHandle>,
    rows: usize,
    /// Time of each frame, in seconds from the start of the clip.
    pub times: Vec<f64>,
    /// The strip has every `step`th frame of the clip.
    pub step: usize,
    /// Number of frames in the clip.
    pub frame_count: usize,
}

impl Strip {
    fn new(ctx: &Context, name: &str, strip: FilmStrip) -> Self {
        let pages = strip.pages.iter();
        Self {
            pages: pages.map(|page| texture(ctx, name, page)).collect(),
            rows: strip.rows,
            times: strip.times,
            step: strip.step,
            frame_count: strip.frame_count,
        }
    }

    /// Returns the width of a frame divided by its height.
    pub fn aspect(&self) -> f32 {
        let size = self.pages[0].resolution_vec2();
        (size.x / FilmStrip::COLUMNS as f32) / (size.y / self.rows as f32)
    }

    /// Returns the texture with a frame, and the part of it that the frame uses.
    pub fn frame(&self, index: usize) -> (TextureId, Rect) {
        let per_page = FilmStrip::COLUMNS * self.rows;
        let page = &self.pages[index / per_page];
        let cell = index % per_page;
        let (column, row) = (cell % FilmStrip::COLUMNS, cell / FilmStrip::COLUMNS);
        let size = vec2(1.0 / FilmStrip::COLUMNS as f32, 1.0 / self.rows as f32);
        let corner = pos2(column as f32 * size.x, row as f32 * size.y);
        (page.id(), Rect::from_min_size(corner, size))
    }
}

pub fn texture(ctx: &Context, name: &str, picture: &Picture) -> TextureHandle {
    let image = ColorImage::from_rgb([picture.width, picture.height], &picture.rgb);
    ctx.load_texture(name, image, TextureOptions::LINEAR)
}

/// Starts to read a folder. To cancel, drop the receiver. The thread ends when
/// its workers have finished their files, which can be seconds after a cancel.
pub fn start(ctx: Context, folder: PathBuf) -> (Receiver<Message>, JoinHandle<()>) {
    let (sender, receiver) = channel();
    let thread = thread::spawn(move || {
        let send = |message| {
            let sent = sender.send(message).is_ok();
            ctx.request_repaint();
            sent
        };
        let result = read(&ctx, &folder, |done, total| {
            send(Message::Progress { done, total })
        });
        match result {
            Ok(Some(library)) => send(Message::Loaded(library)),
            Ok(None) => false,
            Err(reason) => send(Message::Failed(reason)),
        };
    });
    (receiver, thread)
}

/// Returns `None` if `progress` returns false, which cancels the work.
fn read(
    ctx: &Context,
    folder: &Path,
    progress: impl Fn(usize, usize) -> bool + Sync,
) -> Result<Option<Library>, String> {
    if !folder.is_dir() {
        return Err(format!("{} is not a folder.", folder.display()));
    }
    ffmpeg::check_installed()?;
    let files = probe::find_files(folder, "mov").map_err(|e| e.to_string())?;
    if files.is_empty() {
        return Err("This folder has no Live Photo clips (.mov files).".into());
    }

    let total = files.len();
    if !progress(0, total) {
        return Ok(None);
    }
    let Some(results) = read_files(ctx, &files, |done| progress(done, total)) else {
        return Ok(None);
    };

    let mut clips = Vec::new();
    let mut skipped = Vec::new();
    let mut frames = HashMap::new();
    let mut strips = HashMap::new();
    for (path, result) in results {
        match result {
            Ok(read) => {
                clips.push(read.clip);
                frames.insert(path.clone(), read.frames);
                strips.insert(path, read.strip);
            }
            Err(reason) => skipped.push(Skipped {
                file: path
                    .file_name()
                    .map_or_default(|name| name.display().to_string()),
                reason,
            }),
        }
    }
    if clips.is_empty() {
        return Err("None of the .mov files in this folder could be read.".into());
    }
    let mut times: HashMap<PathBuf, Vec<f64>> = frames
        .iter()
        .map(|(path, frames)| (path.clone(), frames.iter().map(|f| f.time).collect()))
        .collect();

    // The comparison asks for the frames of each clip when it needs them, so
    // this is where it can stop.
    let mut cancelled = false;
    let timeline = timeline::build(clips, |clip| {
        if !progress(total, total) {
            cancelled = true;
            return Err("cancelled".into());
        }
        Ok(frames.remove(&clip.path).expect("every clip has frames"))
    });
    if cancelled {
        return Ok(None);
    }
    let timeline = timeline.map_err(|e| e.to_string())?;
    let strips = timeline
        .clips
        .iter()
        .map(|clip| strips.remove(&clip.path).expect("every clip has a strip"))
        .collect();
    let times = timeline
        .clips
        .iter()
        .map(|clip| times.remove(&clip.path).expect("every clip has frames"))
        .collect();
    Ok(Some(Library {
        timeline,
        strips,
        times,
        skipped,
    }))
}

struct ReadClip {
    clip: Clip,
    frames: Vec<Frame>,
    strip: Strip,
}

type FileResult = (PathBuf, Result<ReadClip, String>);

/// Reads several files at a time. Returns `None` if `progress` returns false.
fn read_files(
    ctx: &Context,
    files: &[PathBuf],
    progress: impl Fn(usize) -> bool + Sync,
) -> Option<Vec<FileResult>> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    let workers = thread::available_parallelism().map_or(1, usize::from);

    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let result = read_file(ctx, path);
                    let done = {
                        let mut results = results.lock().expect("no worker panics");
                        results.push((path.clone(), result));
                        results.len()
                    };
                    if !progress(done) {
                        // The other workers then find no more files.
                        next.store(files.len(), Ordering::Relaxed);
                    }
                }
            });
        }
    });

    let results = results.into_inner().expect("no worker panics");
    (results.len() == files.len()).then_some(results)
}

fn read_file(ctx: &Context, path: &Path) -> Result<ReadClip, String> {
    let clip = probe::probe_clip(path)?;
    let (frames, strip) =
        frames::load_with_film_strip(&clip, STRIP_HEIGHT).map_err(|e| e.to_string())?;
    let strip = Strip::new(ctx, &clip.name, strip);
    Ok(ReadClip {
        clip,
        frames,
        strip,
    })
}
