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

/// A save that runs in the background. Dropping it cancels the save, but
/// does not wait for it to stop.
pub struct Saver {
    pub messages: Receiver<Message>,
    thread: JoinHandle<()>,
}

/// A cancelled save that is stopping ffmpeg and deleting its temporary files.
pub struct Stopping(JoinHandle<()>);

impl Saver {
    /// Cancels the save. It stops at its next progress report, when it finds
    /// that no one receives the messages.
    pub fn cancel(self) -> Stopping {
        Stopping(self.thread)
    }
}

impl Stopping {
    pub fn is_finished(&self) -> bool {
        self.0.is_finished()
    }

    /// Waits until ffmpeg has stopped and the temporary files are deleted.
    pub fn wait(self) {
        let _ = self.0.join();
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
