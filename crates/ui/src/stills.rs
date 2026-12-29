//! Loads sharp frames for the preview in the background.

use crate::loader::texture;
use eframe::egui::{Context, TextureHandle};
use live_photo_merger_core::picture;
use live_photo_merger_core::probe::Clip;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;

const HEIGHT: usize = 720;

/// One frame of a clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Still {
    /// Index into the list of clips.
    pub clip: usize,
    /// Index into the frame times of the clip.
    pub frame: usize,
}

pub struct Stills {
    requests: Sender<Vec<Still>>,
    loaded: Receiver<(Still, TextureHandle)>,
    wanted: Vec<Still>,
    ready: Vec<(Still, TextureHandle)>,
}

impl Stills {
    /// Takes each clip with its frame times.
    pub fn new(ctx: Context, clips: Vec<(Clip, Vec<f64>)>) -> Self {
        let (requests, incoming) = channel::<Vec<Still>>();
        let (outgoing, loaded) = channel();
        thread::spawn(move || {
            while let Ok(request) = incoming.recv() {
                // While the playhead moves, only the latest place matters.
                let request = incoming.try_iter().last().unwrap_or(request);
                thread::scope(|scope| {
                    for still in request {
                        let (ctx, clips, outgoing) = (&ctx, &clips, outgoing.clone());
                        scope.spawn(move || {
                            let (clip, times) = &clips[still.clip];
                            // If this fails, the preview keeps the frame of
                            // the film strip.
                            if let Ok(picture) = picture::still(clip, times[still.frame], HEIGHT) {
                                let texture = texture(ctx, &clip.name, &picture);
                                let _ = outgoing.send((still, texture));
                                ctx.request_repaint();
                            }
                        });
                    }
                });
            }
        });
        Self {
            requests,
            loaded,
            wanted: Vec::new(),
            ready: Vec::new(),
        }
    }

    /// Sets the frames to load, and drops the others.
    pub fn want(&mut self, stills: Vec<Still>) {
        if stills != self.wanted {
            self.ready.retain(|(still, _)| stills.contains(still));
            let _ = self.requests.send(stills.clone());
            self.wanted = stills;
        }
        for (still, texture) in self.loaded.try_iter() {
            if self.wanted.contains(&still) {
                self.ready.push((still, texture));
            }
        }
    }

    /// Returns the frame if it is loaded.
    pub fn get(&self, still: Still) -> Option<&TextureHandle> {
        self.ready
            .iter()
            .find(|(ready, _)| *ready == still)
            .map(|(_, texture)| texture)
    }
}
