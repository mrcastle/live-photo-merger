//! Joins clips into one video with ffmpeg.

use std::error::Error;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::Command;

/// Joins the clips in the given order into one video at `output_path`,
/// without re-encoding.
///
/// # Errors
///
/// Returns an error if there are no clips, a file cannot be read or written,
/// or ffmpeg fails.
pub fn merge_videos(paths: &[&Path], output_path: &Path) -> Result<(), Box<dyn Error>> {
    if paths.is_empty() {
        return Err("No videos to merge".into());
    }

    if paths.len() == 1 {
        fs::copy(paths[0], output_path)?;
        return Ok(());
    }

    // ffmpeg's concat demuxer reads the input list from a file, and resolves
    // relative paths in it from the list's folder, not the working folder.
    let temp_list_path = output_path.with_extension("txt");
    let mut file_list = String::new();
    for path in paths {
        writeln!(file_list, "file '{}'", std::path::absolute(path)?.display())?;
    }
    fs::write(&temp_list_path, file_list)?;

    let output = Command::new("ffmpeg")
        .args(["-f", "concat", "-safe", "0", "-i"])
        .arg(&temp_list_path)
        .args(["-c", "copy", "-y"])
        .arg(output_path)
        .output()?;

    let _ = fs::remove_file(&temp_list_path);

    if !output.status.success() {
        return Err(format!("ffmpeg failed: {}", String::from_utf8_lossy(&output.stderr)).into());
    }

    Ok(())
}
