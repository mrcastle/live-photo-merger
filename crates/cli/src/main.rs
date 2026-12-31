//! Command line tool: merges iPhone Live Photo clips in capture order, and
//! reports the clips that overlap.

mod report;

use clap::{Arg, ArgAction, Command as ClapCommand};
use live_photo_merger_core::{ffmpeg, frames, merge, probe, timeline};
use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn main() -> Result<ExitCode, Box<dyn Error>> {
    let matches = cli().get_matches();
    let input = Path::new(
        matches
            .get_one::<String>("input")
            .expect("clap requires --input"),
    );
    let extension = matches
        .get_one::<String>("extension")
        .expect("clap sets a default");

    ffmpeg::check_installed()?;

    // Progress goes to stderr so that stdout holds only the report.
    eprintln!("Reading clips...");
    let (clips, skipped) = probe::probe_folder(input, extension)?;

    eprintln!("Comparing frames of clips that are near in time...");
    let timeline = timeline::build(clips, frames::load)?;

    if matches.get_flag("json") {
        println!("{}", report::json(input, &timeline, &skipped)?);
        return Ok(ExitCode::SUCCESS);
    }
    println!("{}", report::text(input, &timeline, &skipped));
    if matches.get_flag("report") {
        return Ok(ExitCode::SUCCESS);
    }

    let output_folder = Path::new(
        matches
            .get_one::<String>("output")
            .expect("clap requires --output without --report"),
    );
    fs::create_dir_all(output_folder)?;
    let output_path = output_folder.join(merge::file_name(chrono::Local::now().naive_local()));

    let times: Vec<&[f64]> = timeline
        .clips
        .iter()
        .map(|clip| clip.frame_times.as_slice())
        .collect();
    let parts = merge::plan(&timeline, &times, &[]);
    // Ctrl+C stops the save, so that it deletes its temporary files.
    let interrupted = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&interrupted);
    ctrlc::set_handler(move || flag.store(true, Ordering::Relaxed))?;
    let mut shown = String::new();
    let saved = merge::save(&parts, &output_path, |done, total| {
        let line = format!("Saving the video: {done:.0} of {total:.0} s");
        if line != shown {
            eprint!("\r{line}");
            let _ = std::io::stderr().flush();
            shown = line;
        }
        !interrupted.load(Ordering::Relaxed)
    })?;
    if !saved {
        eprintln!("\nStopped. No video was saved.");
        return Ok(ExitCode::from(130));
    }
    eprintln!("\nCreated: {}", output_path.display());

    Ok(ExitCode::SUCCESS)
}

fn cli() -> ClapCommand {
    ClapCommand::new(env!("CARGO_PKG_NAME"))
        .version(env!("CARGO_PKG_VERSION"))
        .about(
            "Merges iPhone Live Photo video files in capture order, without the footage that \
             repeats, and reports clips that overlap",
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
                .help("Folder for the merged video. Its name has the time of the merge.")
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
