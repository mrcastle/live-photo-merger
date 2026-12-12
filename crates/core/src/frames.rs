//! Decodes clip frames with ffmpeg and compares them.

use std::error::Error;
use std::path::Path;
use std::process::Command;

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
    let times = frame_times(path)?;

    let scale = format!("scale={WIDTH}:{HEIGHT},format=gray");
    let output = Command::new("ffmpeg")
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

    let (chunks, _) = output.stdout.as_chunks::<FRAME_BYTES>();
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
        .map(|(pixels, time)| Frame {
            time,
            pixels: pixels.to_vec(),
        })
        .collect())
}

fn frame_times(path: &Path) -> Result<Vec<f64>, Box<dyn Error>> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "quiet",
            "-select_streams",
            "v:0",
            "-show_entries",
            "frame=pts_time",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()?;

    if !output.status.success() {
        return Err(format!("ffprobe could not list frames of {}", path.display()).into());
    }

    // A line can end with extra side-data fields after a comma.
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let field = line.split(',').next().unwrap_or("").trim();
            field
                .parse::<f64>()
                .map_err(|_| format!("{}: bad frame time {field:?}", path.display()).into())
        })
        .collect()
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
