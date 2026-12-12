//! Command line tool: merges iPhone Live Photo clips in capture order, and
//! reports the clips that overlap.

mod report;

use clap::{Arg, ArgAction, Command as ClapCommand};
use live_photo_merger_core::{frames, merge, probe, timeline};
use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::Command;

fn main() -> Result<(), Box<dyn Error>> {
    let matches = cli().get_matches();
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
    eprintln!("Reading clips...");
    let (clips, skipped) = probe::probe_folder(input, extension)?;

    eprintln!("Comparing frames of clips that are near in time...");
    let timeline = timeline::build(clips, |clip| frames::load(&clip.path))?;

    if matches.get_flag("json") {
        println!("{}", report::json(input, &timeline, &skipped)?);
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
    eprintln!("Concatenating {} videos...", paths.len());
    merge::merge_videos(&paths, &output_path)?;
    eprintln!("Created: {}", output_path.display());

    Ok(())
}

fn cli() -> ClapCommand {
    ClapCommand::new(env!("CARGO_PKG_NAME"))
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
}

fn require_tool(name: &str) -> Result<(), String> {
    match Command::new(name).arg("-version").output() {
        Ok(output) if output.status.success() => Ok(()),
        _ => Err(format!(
            "{name} not found. Install FFmpeg and add it to PATH."
        )),
    }
}
