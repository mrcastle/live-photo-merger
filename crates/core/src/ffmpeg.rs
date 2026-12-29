//! Runs the ffmpeg and ffprobe programs.

use std::process::Command;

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

pub(crate) fn command(name: &str) -> Command {
    #[allow(unused_mut, reason = "only Windows changes the command")]
    let mut command = Command::new(name);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Without this flag, Windows opens a console window for each run when
        // the program that uses this crate has no console.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}
