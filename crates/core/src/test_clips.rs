//! Generates short Live Photo clips with ffmpeg, for tests that need real
//! files with a known overlap. Needs ffmpeg with the libx264 encoder.

use crate::ffmpeg;
use std::path::Path;

/// A clip of 3 s, cut from an ffmpeg test video.
pub struct TestClip<'a> {
    /// An ffmpeg `lavfi` source, such as `testsrc2=size=320x180:rate=30`.
    /// Clips cut from the same source show the same footage where their times
    /// overlap.
    pub source: &'a str,
    /// The second of the source where the clip starts.
    pub start: u32,
    /// The capture time of day, as `HH:MM:SS`.
    pub capture_time: &'a str,
    pub audio: bool,
    pub pixel_format: &'a str,
    /// The x264 quantizer. At 0 the shared frames of two clips stay
    /// pixel-identical. Above 0 they only look the same, as in clips from a
    /// phone, so the app is less sure of the overlap.
    pub qp: u32,
}

impl Default for TestClip<'_> {
    fn default() -> Self {
        Self {
            source: "testsrc2=size=320x180:rate=30",
            start: 0,
            capture_time: "10:00:00",
            audio: true,
            pixel_format: "yuv420p",
            qp: 0,
        }
    }
}

impl TestClip<'_> {
    /// Writes the clip to `path`.
    ///
    /// # Panics
    ///
    /// Panics if ffmpeg is not on the path or fails.
    pub fn generate(&self, path: &Path) {
        let cut = format!(
            "{},trim=start={}:duration=3,setpts=PTS-STARTPTS",
            self.source, self.start
        );
        let creationdate = format!(
            "com.apple.quicktime.creationdate=2024-01-01T{}+0000",
            self.capture_time
        );
        let mut command = ffmpeg::command("ffmpeg");
        command.args(["-v", "error", "-f", "lavfi", "-i", &cut]);
        if self.audio {
            command.args(["-f", "lavfi", "-i", "sine=frequency=440:duration=3"]);
            command.args(["-c:a", "pcm_s16le"]);
        }
        let output = command
            .args(["-metadata", &creationdate])
            .args(["-metadata", "com.apple.quicktime.content.identifier=TEST"])
            .args(["-movflags", "use_metadata_tags"])
            .args(["-c:v", "libx264", "-qp", &self.qp.to_string()])
            .args(["-pix_fmt", self.pixel_format])
            // As phones tag their clips. Without tags, ffmpeg takes small
            // pictures as BT.601, and the merge converts them to BT.709.
            .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
            .args(["-color_trc", "bt709"])
            .arg(path)
            .output()
            .expect("ffmpeg is on PATH");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
