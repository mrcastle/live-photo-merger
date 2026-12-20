//! Makes colour pictures of clips, to show to the user.

use crate::ffmpeg;
use crate::probe::Clip;
use std::error::Error;

#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// Red, green and blue values, row by row.
    pub rgb: Vec<u8>,
}

/// Small pictures of the frames of a clip, in pages with a grid of frames. The
/// frames go from left to right, then from top to bottom.
#[derive(Debug, Clone, PartialEq)]
pub struct FilmStrip {
    pub pages: Vec<Picture>,
    /// Number of rows in each page.
    pub rows: usize,
    /// Time of each frame, in seconds from the start of the clip.
    pub times: Vec<f64>,
    /// The strip has every `step`th frame of the clip.
    pub step: usize,
    /// Number of frames in the clip.
    pub frame_count: usize,
}

impl FilmStrip {
    /// Number of frames in each row.
    pub const COLUMNS: usize = 16;
    /// eframe's renderer always supports textures of 8192 pixels on each side.
    /// With at most 16 frames each way, a page stays in that limit while a
    /// frame is at most 512 pixels on each side.
    const MAX_ROWS: usize = 16;
    /// Limits the memory for a long video. A Live Photo has fewer than 100.
    const MAX_FRAMES: usize = 2048;

    /// Returns the ffmpeg filter that makes the pages, with frames
    /// `frame_height` pixels high.
    pub(crate) fn filter(frame_count: usize, frame_height: usize) -> String {
        let step = Self::step(frame_count);
        let (columns, rows) = (Self::COLUMNS, Self::rows(frame_count));
        format!("select=not(mod(n\\,{step})),scale=-2:{frame_height},tile={columns}x{rows}")
    }

    /// Reads the pages that ffmpeg writes. `times` has all frames of the clip.
    /// Returns `None` if the pages are not complete.
    pub(crate) fn from_ppm(times: &[f64], mut ppm: &[u8]) -> Option<Self> {
        let (frame_count, step) = (times.len(), Self::step(times.len()));
        let rows = Self::rows(frame_count);
        let times: Vec<f64> = times.iter().copied().step_by(step).collect();
        let mut pages = Vec::new();
        while !ppm.is_empty() {
            let (page, rest) = parse_ppm(ppm)?;
            pages.push(page);
            ppm = rest;
        }
        let complete = pages.len() == times.len().div_ceil(Self::COLUMNS * rows);
        complete.then_some(Self {
            pages,
            rows,
            times,
            step,
            frame_count,
        })
    }

    /// The strip has every frame, unless the clip is longer than the limit.
    /// Then it has every second frame, every third, and so on.
    fn step(frame_count: usize) -> usize {
        frame_count.div_ceil(Self::MAX_FRAMES).max(1)
    }

    fn rows(frame_count: usize) -> usize {
        let frames = frame_count.div_ceil(Self::step(frame_count));
        frames.div_ceil(Self::COLUMNS).clamp(1, Self::MAX_ROWS)
    }
}

/// Reads the frame that starts at `time`, in seconds from the start of the
/// clip.
///
/// # Errors
///
/// Returns an error if ffmpeg fails, or if no frame starts at `time` or later.
pub fn still(clip: &Clip, time: f64, height: usize) -> Result<Picture, Box<dyn Error>> {
    // ffmpeg gives the first frame that does not start before the seek time.
    // The frame times include the start time of the clip, so the seek uses
    // timestamps, not time from the start.
    // The margin prevents a rounding error from skipping the frame.
    const MARGIN: f64 = 0.002;
    let seek = format!("{:.6}", (time - MARGIN).max(0.0));
    let scale = format!("scale=-2:{height}");
    let output = ffmpeg::command("ffmpeg")
        .args(["-v", "quiet", "-seek_timestamp", "1", "-ss", &seek, "-i"])
        .arg(&clip.path)
        .args(["-vf", &scale, "-frames:v", "1"])
        .args(["-f", "image2pipe", "-c:v", "ppm", "pipe:1"])
        .output()?;
    parse_ppm(&output.stdout)
        .map(|(picture, _)| picture)
        .ok_or_else(|| format!("ffmpeg could not make a picture of {}", clip.name).into())
}

/// Reads one binary PPM image, and returns it with the bytes after it. ffmpeg
/// writes the lines `P6`, `<width> <height>` and `255`, then the pixels.
fn parse_ppm(bytes: &[u8]) -> Option<(Picture, &[u8])> {
    let mut parts = bytes.splitn(4, |&b| b == b'\n');
    if parts.next()? != b"P6" {
        return None;
    }
    let (width, height) = std::str::from_utf8(parts.next()?).ok()?.split_once(' ')?;
    let (width, height) = (width.parse().ok()?, height.parse().ok()?);
    if parts.next()? != b"255" {
        return None;
    }
    let (rgb, rest) = parts.next()?.split_at_checked(width * height * 3)?;
    let rgb = rgb.to_vec();
    Some((Picture { width, height, rgb }, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pixel value 10 is also the newline byte that ends the header lines.
    const PPM: &[u8] = b"P6\n2 1\n255\n\x01\x02\x03\x0a\x05\x06";

    #[test]
    fn parse_ppm_reads_one_picture() {
        let bytes = [PPM, b"P6"].concat();
        let (picture, rest) = parse_ppm(&bytes).unwrap();
        assert_eq!((picture.width, picture.height), (2, 1));
        assert_eq!(picture.rgb, [1, 2, 3, 10, 5, 6]);
        assert_eq!(rest, b"P6");
    }

    #[test]
    fn parse_ppm_rejects_missing_pixels() {
        assert_eq!(parse_ppm(b"P6\n2 1\n255\n\x01\x02\x03"), None);
    }

    #[test]
    fn film_strip_has_every_frame_on_enough_pages() {
        let times: Vec<f64> = (0..300).map(f64::from).collect();
        let strip = FilmStrip::from_ppm(&times, &[PPM, PPM].concat()).unwrap();
        assert_eq!((strip.pages.len(), strip.rows), (2, 16));
        assert_eq!(strip.times, times);

        assert_eq!(FilmStrip::from_ppm(&times, PPM), None);
    }

    #[test]
    fn film_strip_of_a_long_video_skips_frames() {
        let times: Vec<f64> = (0..5000).map(f64::from).collect();
        let strip = FilmStrip::from_ppm(&times, &PPM.repeat(7)).unwrap();
        assert_eq!(strip.times[..3], [0.0, 3.0, 6.0]);
        assert_eq!((strip.step, strip.frame_count), (3, 5000));
        assert!(FilmStrip::filter(5000, 120).contains("mod(n\\,3)"));
    }
}
