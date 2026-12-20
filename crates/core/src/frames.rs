//! Decodes clip frames with ffmpeg and compares them.

use crate::ffmpeg;
use crate::picture::FilmStrip;
use crate::probe::Clip;
use std::error::Error;
use std::path::Path;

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
/// Returns an error if ffmpeg or ffprobe fails, or if they do not agree on
/// the number of frames.
pub fn load(path: &Path) -> Result<Vec<Frame>, Box<dyn Error>> {
    let scale = grey_filter();
    let output = ffmpeg::command("ffmpeg")
        .args(["-v", "quiet", "-i"])
        .arg(path)
        .args([
            "-vf",
            &scale,
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .output()?;

    if !output.status.success() {
        return Err(format!("ffmpeg could not decode {}", path.display()).into());
    }

    to_frames(path, &frame_times(path)?, &output.stdout)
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
    let times = frame_times(&clip.path)?;
    let strip = FilmStrip::filter(times.len(), strip_height);
    let filter = format!(
        "[0:v:0]split[a][b];[a]{}[frames];[b]{strip}[strip]",
        grey_filter()
    );
    // ffmpeg has only two output pipes. With `-v quiet` it writes no messages
    // to stderr, so stderr can carry the film strip.
    let output = ffmpeg::command("ffmpeg")
        .args(["-v", "quiet", "-i"])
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
    let strip = FilmStrip::from_ppm(&times, &output.stderr)
        .ok_or_else(|| format!("ffmpeg could not make a film strip of {}", clip.name))?;
    Ok((to_frames(&clip.path, &times, &output.stdout)?, strip))
}

fn grey_filter() -> String {
    format!("scale={WIDTH}:{HEIGHT},format=gray")
}

fn to_frames(path: &Path, times: &[f64], pixels: &[u8]) -> Result<Vec<Frame>, Box<dyn Error>> {
    if times.is_empty() {
        return Err(format!("{} has no video frames", path.display()).into());
    }
    let (chunks, _) = pixels.as_chunks::<FRAME_BYTES>();
    if chunks.len() != times.len() {
        return Err(format!(
            "{}: ffmpeg decoded {} frames, ffprobe listed {}",
            path.display(),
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

/// Returns the time of each frame of a clip, in order, in seconds.
///
/// # Errors
///
/// Returns an error if ffprobe fails or gives a time that is not a number.
pub fn frame_times(path: &Path) -> Result<Vec<f64>, Box<dyn Error>> {
    let output = ffmpeg::command("ffprobe")
        .args([
            "-v",
            "quiet",
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=pts_time,flags",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()?;

    if !output.status.success() {
        return Err(format!("ffprobe could not list frames of {}", path.display()).into());
    }

    parse_packet_times(&String::from_utf8_lossy(&output.stdout))
        .map_err(|field| format!("{}: bad frame time {field:?}", path.display()).into())
}

/// Reads `<time>,<flags>` lines. Packets are in decode order, which is not
/// always the order of the frames. Returns a time that is not a number as the
/// error.
fn parse_packet_times(lines: &str) -> Result<Vec<f64>, &str> {
    let mut times = lines
        .lines()
        .filter_map(|line| line.trim().split_once(','))
        // A player decodes a packet with the discard flag, but does not show it.
        .filter(|(_, flags)| !flags.contains('D'))
        .map(|(time, _)| time.parse().map_err(|_| time))
        .collect::<Result<Vec<f64>, &str>>()?;
    times.sort_by(f64::total_cmp);
    Ok(times)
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
    fn packet_times_are_sorted_without_discarded_packets() {
        let lines = "0.000000,K__\r\n0.100000,___\r\n0.033333,_D_\r\n0.066667,___\r\n";
        assert_eq!(parse_packet_times(lines), Ok(vec![0.0, 0.066_667, 0.1]));
        assert_eq!(parse_packet_times("N/A,K__"), Err("N/A"));
    }

    #[test]
    fn mean_difference_of_same_frames_is_zero() {
        assert_eq!(mean_difference(&[1, 2, 3], &[1, 2, 3]), 0.0);
    }

    #[test]
    fn mean_difference_averages_per_pixel() {
        assert_eq!(mean_difference(&[0, 10], &[4, 0]), 7.0);
    }
}
