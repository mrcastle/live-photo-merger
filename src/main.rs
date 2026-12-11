//! Merges iPhone Live Photo clips in capture order, and reports the clips
//! that overlap.

mod frames;
mod probe;
mod report;
mod timeline;

use clap::{Arg, ArgAction, Command as ClapCommand};
use report::Skipped;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let matches = ClapCommand::new("livephoto-merger")
        .version(env!("CARGO_PKG_VERSION"))
        .about(
            "Merges iPhone Live Photo video files in capture order and reports clips that overlap",
        )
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
                .required_unless_present("report")
                .conflicts_with("report"),
        )
        .arg(
            Arg::new("extension")
                .short('e')
                .long("extension")
                .value_name("EXT")
                .help("Video file extension to process (default: mov)")
                .default_value("mov"),
        )
        .arg(
            Arg::new("report")
                .long("report")
                .help("Print the overlap report and do not merge")
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new("json")
                .long("json")
                .help("Print the report as JSON")
                .requires("report")
                .action(ArgAction::SetTrue),
        )
        .get_matches();

    let input = Path::new(
        matches
            .get_one::<String>("input")
            .expect("clap requires --input"),
    );
    let extension = matches
        .get_one::<String>("extension")
        .expect("clap sets a default");

    for tool in ["ffprobe", "ffmpeg"] {
        require_tool(tool)?;
    }

    // Progress goes to stderr so that stdout holds only the report.
    let video_files = find_video_files(input, extension)?;
    eprintln!("Found {} video files", video_files.len());

    let mut clips = Vec::new();
    let mut skipped = Vec::new();
    for path in video_files {
        match probe::probe_clip(&path) {
            Ok(clip) => clips.push(clip),
            Err(reason) => skipped.push(Skipped {
                file: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                reason,
            }),
        }
    }

    eprintln!("Comparing frames of clips that are near in time...");
    let timeline = timeline::build(clips, |clip| frames::load(&clip.path))?;

    if matches.get_flag("json") {
        println!("{}", report::json(input, &timeline, &skipped));
        return Ok(());
    }
    println!("{}", report::text(input, &timeline, &skipped));
    if matches.get_flag("report") {
        return Ok(());
    }

    let output_folder = Path::new(
        matches
            .get_one::<String>("output")
            .expect("clap requires --output without --report"),
    );
    fs::create_dir_all(output_folder)?;
    let output_path = output_folder.join("merged_livephotos.mp4");

    let paths: Vec<&Path> = timeline
        .merge_order()
        .into_iter()
        .map(|i| timeline.clips[i].path.as_path())
        .collect();
    merge_videos(&paths, &output_path)?;
    eprintln!("Created: {}", output_path.display());

    Ok(())
}

fn require_tool(name: &str) -> Result<(), String> {
    match Command::new(name).arg("-version").output() {
        Ok(output) if output.status.success() => Ok(()),
        _ => Err(format!(
            "{name} not found. Install FFmpeg and add it to PATH."
        )),
    }
}

fn find_video_files(
    folder: &Path,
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

fn merge_videos(paths: &[&Path], output_path: &Path) -> Result<(), Box<dyn std::error::Error>> {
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
        file_list.push_str(&format!(
            "file '{}'\n",
            std::path::absolute(path)?.display()
        ));
    }
    fs::write(&temp_list_path, file_list)?;

    eprintln!("Concatenating {} videos...", paths.len());

    let output = Command::new("ffmpeg")
        .arg("-f")
        .arg("concat")
        .arg("-safe")
        .arg("0")
        .arg("-i")
        .arg(&temp_list_path)
        .arg("-c")
        .arg("copy")
        .arg("-y")
        .arg(output_path)
        .output()?;

    let _ = fs::remove_file(&temp_list_path);

    if !output.status.success() {
        return Err(format!("ffmpeg failed: {}", String::from_utf8_lossy(&output.stderr)).into());
    }

    Ok(())
}
