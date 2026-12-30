//! Decodes clip frames with ffmpeg and compares them.

use crate::ffmpeg;
use crate::picture::FilmStrip;
use crate::probe::Clip;
use std::error::Error;

const WIDTH: usize = 48;
const HEIGHT: usize = 27;
const FRAME_BYTES: usize = WIDTH * HEIGHT;

/// One decoded frame, scaled down to small grey pixels. Overlapping Live
/// Photo clips contain the same frames, so this size is enough to match them.
#[derive(Debug, Clone)]
pub struct Frame {
    /// Seconds from the start of the clip.
    pub time: f64,
    /// Grey values, row by row.
    pub pixels: Vec<u8>,
}

/// Decodes every frame of a clip with ffmpeg.
///
/// # Errors
///
/// Returns an error if ffmpeg fails, or if it decodes a different number of
/// frames than the clip lists.
pub fn load(clip: &Clip) -> Result<Vec<Frame>, Box<dyn Error>> {
    let output = ffmpeg::command("ffmpeg")
        .args(["-v", "quiet"])
        // The command line tool decodes one clip at a time.
        .args(thread_args(ffmpeg::thread_budget()))
        .arg("-i")
        .arg(&clip.path)
        .args([
            "-vf",
            &grey_filter(),
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .output()?;

    if !output.status.success() {
        return Err(format!("ffmpeg could not decode {}", clip.name).into());
    }

    to_frames(clip, &output.stdout)
}

/// Decodes every frame of a clip, and makes its film strip from the same
/// decode, because the decode takes most of the time. The frames of the film
/// strip are `strip_height` pixels high.
///
/// # Errors
///
/// Returns an error in the same cases as [`load`].
pub fn load_with_film_strip(
    clip: &Clip,
    strip_height: usize,
) -> Result<(Vec<Frame>, FilmStrip), Box<dyn Error>> {
    let times = &clip.frame_times;
    let strip = FilmStrip::filter(times.len(), strip_height);
    let filter = format!(
        "[0:v:0]split[a][b];[a]{}[frames];[b]{strip}[strip]",
        grey_filter()
    );
    // ffmpeg has only two output pipes. With `-v quiet` it writes no messages
    // to stderr, so stderr can carry the film strip.
    let output = ffmpeg::command("ffmpeg")
        .args(["-v", "quiet"])
        // The app decodes as many clips at a time as the thread budget allows.
        .args(thread_args(1))
        .arg("-i")
        .arg(&clip.path)
        .args(["-filter_complex", &filter])
        .args(["-map", "[frames]", "-fps_mode", "passthrough"])
        .args(["-f", "rawvideo", "pipe:1"])
        .args(["-map", "[strip]", "-fps_mode", "passthrough"])
        .args(["-f", "image2pipe", "-c:v", "ppm", "pipe:2"])
        .output()?;

    if !output.status.success() {
        return Err(format!("ffmpeg could not decode {}", clip.name).into());
    }
    let strip = FilmStrip::from_ppm(times, &output.stderr)
        .ok_or_else(|| format!("ffmpeg could not make a film strip of {}", clip.name))?;
    Ok((to_frames(clip, &output.stdout)?, strip))
}

/// Returns the options that limit a decode and its filters to `threads`
/// threads.
fn thread_args(threads: usize) -> [String; 6] {
    let threads = threads.to_string();
    [
        "-threads".into(),
        threads.clone(),
        "-filter_threads".into(),
        threads.clone(),
        "-filter_complex_threads".into(),
        threads,
    ]
}

fn grey_filter() -> String {
    format!("scale={WIDTH}:{HEIGHT},format=gray")
}

fn to_frames(clip: &Clip, pixels: &[u8]) -> Result<Vec<Frame>, Box<dyn Error>> {
    let times = &clip.frame_times;
    if times.is_empty() {
        return Err(format!("{} has no video frames", clip.name).into());
    }
    let (chunks, _) = pixels.as_chunks::<FRAME_BYTES>();
    if chunks.len() != times.len() {
        return Err(format!(
            "{}: ffmpeg decoded {} frames, ffprobe listed {}",
            clip.name,
            chunks.len(),
            times.len()
        )
        .into());
    }

    Ok(chunks
        .iter()
        .zip(times)
        .map(|(pixels, &time)| Frame {
            time,
            pixels: pixels.to_vec(),
        })
        .collect())
}

/// Returns the mean absolute difference per pixel of two frames of the same
/// size, from 0 (same) to 255.
pub fn mean_difference(a: &[u8], b: &[u8]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    let total: u64 = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| u64::from(x.abs_diff(y)))
        .sum();
    total as f64 / a.len().max(1) as f64
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "the expected values are exact, so exact comparison is correct"
)]
mod tests {
    use super::*;

    #[test]
    fn mean_difference_of_same_frames_is_zero() {
        assert_eq!(mean_difference(&[1, 2, 3], &[1, 2, 3]), 0.0);
    }

    #[test]
    fn mean_difference_averages_per_pixel() {
        assert_eq!(mean_difference(&[0, 10], &[4, 0]), 7.0);
    }
}
