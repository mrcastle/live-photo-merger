use chrono::{DateTime, Utc};
use clap::{Arg, Command as ClapCommand};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StreamInfo {
    codec_type: String,
    tags: Option<HashMap<String, String>>,
    duration: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FormatInfo {
    duration: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FfprobeOutput {
    streams: Vec<StreamInfo>,
    format: FormatInfo,
}

#[derive(Debug, Clone)]
struct VideoFile {
    path: PathBuf,
    creation_time: DateTime<Utc>,
    duration: f64,
}

#[derive(Debug, Clone)]
struct VideoCluster {
    files: Vec<VideoFile>,
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let matches = ClapCommand::new("livephoto-merger")
        .version("1.0")
        .about("Merges iPhone Live Photo video files based on creation time and duration overlap")
        .arg(
            Arg::new("input")
                .short('i')
                .long("input")
                .value_name("FOLDER")
                .help("Input folder containing Live Photo video files")
                .required(true),
        )
        .arg(
            Arg::new("output")
                .short('o')
                .long("output")
                .value_name("FOLDER")
                .help("Output folder for merged video files")
                .required(true),
        )
        .arg(
            Arg::new("extension")
                .short('e')
                .long("extension")
                .value_name("EXT")
                .help("Video file extension to process (default: mov)")
                .default_value("mov"),
        )
        .get_matches();

    let input_folder = matches.get_one::<String>("input").unwrap();
    let output_folder = matches.get_one::<String>("output").unwrap();
    let extension = matches.get_one::<String>("extension").unwrap();

    // Create output directory if it doesn't exist
    fs::create_dir_all(output_folder)?;

    // Find all video files in the input folder
    let video_files = find_video_files(input_folder, extension)?;
    println!("Found {} video files", video_files.len());

    // Parse metadata for each video file
    let mut parsed_videos = Vec::new();
    for file_path in video_files {
        match parse_video_metadata(&file_path) {
            Ok(video) => {
                println!(
                    "Parsed: {} - {} ({}s)",
                    video.path.display(),
                    video.creation_time.format("%Y-%m-%d %H:%M:%S UTC"),
                    video.duration
                );
                parsed_videos.push(video);
            }
            Err(e) => {
                eprintln!("Error parsing {}: {}", file_path.display(), e);
            }
        }
    }

    // Sort videos by creation time
    parsed_videos.sort_by(|a, b| a.creation_time.cmp(&b.creation_time));

    // Create a single merged video with all files ordered by timestamp
    let output_path = Path::new(output_folder).join("merged_livephotos.mp4");

    println!("Merging {} videos into single output:", parsed_videos.len());
    for video in &parsed_videos {
        println!(
            "  - {} ({})",
            video.path.display(),
            video.creation_time.format("%Y-%m-%d %H:%M:%S UTC")
        );
    }

    merge_videos_by_timestamp(&parsed_videos, &output_path)?;
    println!("Created: {}", output_path.display());

    Ok(())
}

fn find_video_files(
    folder: &str,
    extension: &str,
) -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
    let mut video_files = Vec::new();

    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();

        if path.is_file() {
            if let Some(ext) = path.extension() {
                if ext.to_string_lossy().to_lowercase() == extension.to_lowercase() {
                    video_files.push(path);
                }
            }
        }
    }

    Ok(video_files)
}

fn parse_video_metadata(file_path: &Path) -> Result<VideoFile, Box<dyn std::error::Error>> {
    // Use ffprobe to get video metadata
    let output = Command::new("ffprobe")
        .arg("-v")
        .arg("quiet")
        .arg("-print_format")
        .arg("json")
        .arg("-show_streams")
        .arg("-show_format")
        .arg(file_path)
        .output()?;

    if !output.status.success() {
        return Err(format!(
            "ffprobe failed for {}: {}",
            file_path.display(),
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }

    let probe_data: FfprobeOutput = serde_json::from_slice(&output.stdout)?;

    // Find the video stream with creation_time
    let mut creation_time = None;
    for stream in &probe_data.streams {
        if stream.codec_type == "video" {
            if let Some(tags) = &stream.tags {
                if let Some(time_str) = tags.get("creation_time") {
                    creation_time =
                        Some(DateTime::parse_from_rfc3339(time_str)?.with_timezone(&Utc));
                    break;
                }
            }
        }
    }

    let creation_time = creation_time.ok_or("No creation_time found in video streams")?;

    // Get duration from format info
    let duration_str = probe_data
        .format
        .duration
        .ok_or("No duration found in format info")?;
    let duration: f64 = duration_str.parse()?;

    Ok(VideoFile {
        path: file_path.to_path_buf(),
        creation_time,
        duration,
    })
}

fn group_overlapping_videos(videos: Vec<VideoFile>, gap_tolerance: f64) -> Vec<VideoCluster> {
    let mut clusters = Vec::new();
    let mut current_cluster: Option<VideoCluster> = None;

    for video in videos {
        let video_start = video.creation_time;
        let video_end =
            video.creation_time + chrono::Duration::milliseconds((video.duration * 1000.0) as i64);

        match &mut current_cluster {
            None => {
                // Start a new cluster
                current_cluster = Some(VideoCluster {
                    files: vec![video.clone()],
                    start_time: video_start,
                    end_time: video_end,
                });
            }
            Some(cluster) => {
                // Check if this video overlaps with the current cluster or is within gap tolerance
                let gap_duration = chrono::Duration::milliseconds((gap_tolerance * 1000.0) as i64);
                let extended_end = cluster.end_time + gap_duration;

                if video_start <= extended_end {
                    // Overlaps or within gap tolerance, add to current cluster
                    cluster.files.push(video.clone());
                    cluster.end_time = cluster.end_time.max(video_end);
                } else {
                    // No overlap and beyond gap tolerance, finalize current cluster and start a new one
                    clusters.push(cluster.clone());
                    current_cluster = Some(VideoCluster {
                        files: vec![video.clone()],
                        start_time: video_start,
                        end_time: video_end,
                    });
                }
            }
        }
    }

    // Add the last cluster if it exists
    if let Some(cluster) = current_cluster {
        clusters.push(cluster);
    }

    clusters
}

fn merge_videos_by_timestamp(
    videos: &[VideoFile],
    output_path: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    if videos.is_empty() {
        return Err("No videos to merge".into());
    }

    if videos.len() == 1 {
        // Single file, just copy it
        fs::copy(&videos[0].path, output_path)?;
        return Ok(());
    }

    // Create a temporary file list for ffmpeg concat
    let temp_list_path = output_path.with_extension("txt");
    let mut file_list = String::new();

    // Add videos in chronological order (already sorted by creation_time)
    for video in videos {
        file_list.push_str(&format!("file '{}'\n", video.path.display()));
    }

    fs::write(&temp_list_path, file_list)?;

    println!(
        "Concatenating {} videos in chronological order...",
        videos.len()
    );

    // Use ffmpeg to concatenate the videos
    let output = Command::new("ffmpeg")
        .arg("-f")
        .arg("concat")
        .arg("-safe")
        .arg("0")
        .arg("-i")
        .arg(&temp_list_path)
        .arg("-c")
        .arg("copy")
        .arg("-y") // Overwrite output file
        .arg(output_path)
        .output()?;

    // Clean up temporary file
    let _ = fs::remove_file(&temp_list_path);

    if !output.status.success() {
        return Err(format!("ffmpeg failed: {}", String::from_utf8_lossy(&output.stderr)).into());
    }

    Ok(())
}

// Add to Cargo.toml dependencies:
/*
[dependencies]
chrono = { version = "0.4", features = ["serde"] }
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
clap = "4.0"
*/
