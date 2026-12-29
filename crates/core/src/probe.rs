//! Reads the clip metadata that places each clip on the timeline.

use crate::ffmpeg;
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const CREATIONDATE_TAG: &str = "com.apple.quicktime.creationdate";
const CREATION_TIME_TAG: &str = "creation_time";
const LIVE_PHOTO_TAG: &str = "com.apple.quicktime.content.identifier";

/// Which metadata field gave a clip its capture time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeSource {
    /// The camera's capture time, with the local UTC offset.
    Creationdate,
    /// The time the phone saved the file. In bursts it is up to 7 s late, and
    /// several clips can share one value.
    CreationTime,
}

/// A video file and the metadata that places it on the timeline.
#[derive(Debug, Clone)]
pub struct Clip {
    pub path: PathBuf,
    /// File name, for the report.
    pub name: String,
    pub capture_time: DateTime<FixedOffset>,
    pub time_source: TimeSource,
    /// Length in seconds.
    pub duration: f64,
    /// True if the file has the Live Photo content identifier tag.
    pub live_photo: bool,
}

/// A file that the tool could not read, and why.
#[derive(Debug, Clone, Serialize)]
pub struct Skipped {
    pub file: String,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
struct FfprobeOutput {
    format: FormatInfo,
}

#[derive(Debug, Deserialize)]
struct FormatInfo {
    duration: Option<String>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

/// Reads every file in `folder` with the given extension (any case). Files
/// that ffprobe cannot read go in the second list, with the reason.
///
/// # Errors
///
/// Returns an error if the folder cannot be read.
pub fn probe_folder(folder: &Path, extension: &str) -> io::Result<(Vec<Clip>, Vec<Skipped>)> {
    let mut clips = Vec::new();
    let mut skipped = Vec::new();
    for path in find_files(folder, extension)? {
        match probe_clip(&path) {
            Ok(clip) => clips.push(clip),
            Err(reason) => skipped.push(Skipped {
                file: file_name(&path),
                reason,
            }),
        }
    }
    Ok((clips, skipped))
}

/// Returns the files in `folder` with the given extension (any case).
///
/// # Errors
///
/// Returns an error if the folder cannot be read.
pub fn find_files(folder: &Path, extension: &str) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let matches = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension));
        if matches && path.is_file() {
            files.push(path);
        }
    }
    Ok(files)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned())
}

/// Reads a clip's metadata with ffprobe.
///
/// # Errors
///
/// Returns a reason to show the user, if ffprobe fails or the file has no
/// capture time or duration.
pub fn probe_clip(path: &Path) -> Result<Clip, String> {
    let output = ffmpeg::command("ffprobe")
        .args(["-v", "quiet", "-print_format", "json", "-show_format"])
        .arg(path)
        .output()
        .map_err(|e| format!("could not run ffprobe: {e}"))?;

    if !output.status.success() {
        return Err("ffprobe could not read the file".into());
    }

    let probe: FfprobeOutput =
        serde_json::from_slice(&output.stdout).map_err(|e| format!("bad ffprobe output: {e}"))?;
    clip_from_format(path, &probe.format)
}

fn clip_from_format(path: &Path, format: &FormatInfo) -> Result<Clip, String> {
    let (capture_time, time_source) =
        capture_time(&format.tags).ok_or("no capture time (creationdate or creation_time)")?;

    let duration = format
        .duration
        .as_deref()
        .and_then(|d| d.parse::<f64>().ok())
        .ok_or("no duration")?;

    Ok(Clip {
        path: path.to_path_buf(),
        name: file_name(path),
        capture_time,
        time_source,
        duration,
        live_photo: format.tags.contains_key(LIVE_PHOTO_TAG),
    })
}

fn capture_time(tags: &HashMap<String, String>) -> Option<(DateTime<FixedOffset>, TimeSource)> {
    if let Some(time) = tags
        .get(CREATIONDATE_TAG)
        .and_then(|s| DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%z").ok())
    {
        return Some((time, TimeSource::Creationdate));
    }

    tags.get(CREATION_TIME_TAG)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|time| (time, TimeSource::CreationTime))
}

/// Returns a Live Photo clip captured `capture_second` seconds after a fixed
/// time, for tests in this crate and in the crates that use it.
#[cfg(any(test, feature = "test-utils"))]
#[allow(
    clippy::missing_panics_doc,
    reason = "the base time is a valid constant"
)]
pub fn test_clip(name: &str, capture_second: i64, duration: f64) -> Clip {
    let base = DateTime::parse_from_rfc3339("2024-01-01T12:00:00+00:00").unwrap();
    Clip {
        path: PathBuf::from(name),
        name: name.to_string(),
        capture_time: base + chrono::Duration::seconds(capture_second),
        time_source: TimeSource::Creationdate,
        duration,
        live_photo: true,
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "the expected values are exact, so exact comparison is correct"
)]
mod tests {
    use super::*;

    fn format(duration: Option<&str>, tags: &[(&str, &str)]) -> FormatInfo {
        FormatInfo {
            duration: duration.map(String::from),
            tags: tags
                .iter()
                .map(|&(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn creationdate_keeps_its_offset() {
        let clip = clip_from_format(
            Path::new("IMG_1.MOV"),
            &format(
                Some("2.733333"),
                &[
                    (CREATIONDATE_TAG, "2024-01-01T09:30:00-0500"),
                    (CREATION_TIME_TAG, "2024-01-01T14:30:01.000000Z"),
                    (LIVE_PHOTO_TAG, "ABC"),
                ],
            ),
        )
        .unwrap();

        assert_eq!(clip.time_source, TimeSource::Creationdate);
        assert_eq!(clip.capture_time.to_rfc3339(), "2024-01-01T09:30:00-05:00");
        assert_eq!(clip.duration, 2.733_333);
        assert!(clip.live_photo);
        assert_eq!(clip.name, "IMG_1.MOV");
    }

    #[test]
    fn falls_back_to_creation_time() {
        let clip = clip_from_format(
            Path::new("IMG_2.MOV"),
            &format(
                Some("1.0"),
                &[(CREATION_TIME_TAG, "2024-01-01T14:30:01.000000Z")],
            ),
        )
        .unwrap();

        assert_eq!(clip.time_source, TimeSource::CreationTime);
        assert_eq!(clip.capture_time.to_rfc3339(), "2024-01-01T14:30:01+00:00");
        assert!(!clip.live_photo);
    }

    #[test]
    fn missing_capture_time_is_an_error() {
        let err = clip_from_format(Path::new("x.MOV"), &format(Some("1.0"), &[])).unwrap_err();
        assert!(err.contains("no capture time"));
    }

    #[test]
    fn missing_duration_is_an_error() {
        let err = clip_from_format(
            Path::new("x.MOV"),
            &format(None, &[(CREATION_TIME_TAG, "2024-01-01T14:30:01Z")]),
        )
        .unwrap_err();
        assert_eq!(err, "no duration");
    }
}
