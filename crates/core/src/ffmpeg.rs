//! Runs the ffmpeg and ffprobe programs.

use std::process::Command;
use std::thread;

/// Checks that `ffmpeg` and `ffprobe` can run.
///
/// # Errors
///
/// Returns a message to show the user if one of them is not found.
pub fn check_installed() -> Result<(), String> {
    for name in ["ffprobe", "ffmpeg"] {
        match command(name).arg("-version").output() {
            Ok(output) if output.status.success() => {}
            _ => {
                return Err(format!(
                    "{name} not found. Install FFmpeg and add it to PATH."
                ))
            }
        }
    }
    Ok(())
}

/// Returns how many ffmpeg threads the app runs at one time: half the CPU
/// threads, so that other programs stay responsive during a scan or a save.
pub fn thread_budget() -> usize {
    thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1))
}

pub(crate) fn command(name: &str) -> Command {
    #[allow(unused_mut, reason = "only Windows changes the command")]
    let mut command = Command::new(name);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Without this flag, Windows opens a console window for each run when
        // the program that uses this crate has no console.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Other programs then get the CPU first, so the PC stays responsive.
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        command.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    command
}
