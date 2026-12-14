//! Saves the video on a background thread, so the window stays responsive.

use eframe::egui::Context;
use live_photo_merger_core::merge::{self, Part};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::thread::{self, JoinHandle};

pub enum Message {
    /// Seconds of video saved, and the total.
    Progress {
        done: f64,
        total: f64,
    },
    Saved,
    Failed(String),
}

/// A save that runs in the background. Dropping it cancels the save.
pub struct Saver {
    pub messages: Receiver<Message>,
    thread: JoinHandle<()>,
}

impl Saver {
    /// Cancels the save, and waits until ffmpeg has stopped and the
    /// temporary files are deleted.
    pub fn stop(self) {
        drop(self.messages);
        let _ = self.thread.join();
    }
}

/// Starts to save the parts at `output`.
pub fn start(ctx: Context, parts: Vec<Part>, output: PathBuf) -> Saver {
    let (sender, receiver) = channel();
    let thread = thread::spawn(move || {
        let result = merge::save(&parts, &output, |done, total| {
            let sent = sender.send(Message::Progress { done, total }).is_ok();
            ctx.request_repaint();
            sent
        });
        let message = match result {
            Ok(true) => Message::Saved,
            Ok(false) => return,
            Err(error) => Message::Failed(error.to_string()),
        };
        let _ = sender.send(message);
        ctx.request_repaint();
    });
    Saver {
        messages: receiver,
        thread,
    }
}
