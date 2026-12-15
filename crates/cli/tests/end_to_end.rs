//! Runs the program on clips that ffmpeg generates, so the overlaps are known
//! and no real videos are needed. Needs ffmpeg with the libx264 encoder.

use live_photo_merger_core::{frames, picture, probe};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FRAMES_PER_CLIP: usize = 90;

/// Generates three clips of 3 s. `first.MOV` and `second.MOV` are cut from the
/// same video, 2 s apart, so they share 1 s (30 frames). Their capture times
/// are in the wrong order, as in a burst. `other.MOV` is near in time but
/// shows a different video, and has no audio.
fn generate_clips(test_name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test_name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();

    let shared = "testsrc2=size=320x180:rate=30";
    let other = "mandelbrot=size=320x180:rate=30";
    generate_clip(
        &folder.join("first.MOV"),
        shared,
        0,
        "10:00:01",
        true,
        "yuv420p",
    );
    generate_clip(
        &folder.join("second.MOV"),
        shared,
        2,
        "10:00:00",
        true,
        "yuv420p",
    );
    // Full range, as some phones record, while the other clips are limited.
    generate_clip(
        &folder.join("other.MOV"),
        other,
        0,
        "10:00:05",
        false,
        "yuvj420p",
    );
    folder
}

/// Encodes without loss, so that shared frames stay pixel-identical.
fn generate_clip(
    path: &Path,
    source: &str,
    start: u32,
    capture_time: &str,
    audio: bool,
    pixel_format: &str,
) {
    let cut = format!("{source},trim=start={start}:duration=3,setpts=PTS-STARTPTS");
    let creationdate = format!("com.apple.quicktime.creationdate=2024-01-01T{capture_time}+0000");
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-f", "lavfi", "-i", &cut]);
    if audio {
        command.args(["-f", "lavfi", "-i", "sine=frequency=440:duration=3"]);
        command.args(["-c:a", "pcm_s16le"]);
    }
    let output = command
        .args(["-metadata", &creationdate])
        .args(["-metadata", "com.apple.quicktime.content.identifier=TEST"])
        .args(["-movflags", "use_metadata_tags"])
        .args(["-c:v", "libx264", "-qp", "0", "-pix_fmt", pixel_format])
        // As phones tag their clips. Without tags, ffmpeg takes small
        // pictures as BT.601, and the merge converts them to BT.709.
        .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
        .args(["-color_trc", "bt709"])
        .arg(path)
        .output()
        .expect("ffmpeg is on PATH");
    assert_success(&output);
}

fn run(args: &[&str], input: &Path) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_live-photo-merger"))
        .arg("--input")
        .arg(input)
        .args(args)
        .output()
        .unwrap();
    assert_success(&output);
    output
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn pixels(path: &Path) -> Vec<Vec<u8>> {
    frames::load(path)
        .unwrap()
        .into_iter()
        .map(|frame| frame.pixels)
        .collect()
}

#[test]
fn report_finds_the_known_overlap() {
    let input = generate_clips("report");
    let output = run(&["--report", "--json"], &input);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();

    let overlaps = report["overlaps"].as_array().unwrap();
    assert_eq!(overlaps.len(), 1);
    assert_eq!(overlaps[0]["a"], "first.MOV");
    assert_eq!(overlaps[0]["b"], "second.MOV");
    assert_eq!(overlaps[0]["offset_seconds"], 2.0);
    assert_eq!(overlaps[0]["overlap_seconds"], 1.0);
    assert_eq!(overlaps[0]["frames_matched"], 30);
    assert_eq!(overlaps[0]["strength"], "identical");

    let clips = report["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 3);
    assert!(clips.iter().all(|clip| clip["live_photo"] == true));
}

#[test]
fn merge_leaves_out_the_frames_that_repeat() {
    let input = generate_clips("merge");
    let output_folder = input.join("output");
    run(&["--output", output_folder.to_str().unwrap()], &input);

    let files: Vec<_> = fs::read_dir(&output_folder).unwrap().collect();
    assert_eq!(files.len(), 1, "only the video is left in the folder");
    let merged = files[0].as_ref().unwrap().path();
    let name = merged.file_stem().unwrap().to_str().unwrap();
    assert!(name.starts_with("live-photos-"));
    assert_eq!(merged.extension(), Some("mp4".as_ref()));

    // `second.MOV` starts in the middle of `first.MOV`, so its first 30
    // frames repeat.
    let [first, second, other] =
        ["first.MOV", "second.MOV", "other.MOV"].map(|name| pixels(&input.join(name)));
    let expected = [&first[..], &second[30..], &other[..]].concat();
    let frames = pixels(&merged);
    assert_eq!(frames.len(), expected.len());
    // The merge encodes the video again, so frames are close but not equal.
    for (i, (frame, expected)) in frames.iter().zip(&expected).enumerate() {
        let difference = frames::mean_difference(frame, expected);
        assert!(difference < 2.0, "frame {i} differs by {difference}");
    }

    // The MP4 file has the colour tags of the first part only, and some
    // players use only those. So all frames must have the same range.
    let ranges = frame_ranges(&merged);
    assert!(ranges.iter().all(|range| range == "tv"), "{ranges:?}");

    let duration = |stream| stream_duration(&merged, stream);
    let (video, audio) = (duration("v"), duration("a"));
    assert!((video - 8.0).abs() < 0.01, "video is {video} s");
    assert!(
        (audio - video).abs() < 0.03,
        "audio is {audio} s, video {video} s"
    );
}

/// Returns the colour range of each frame: `tv` (limited) or `pc` (full).
fn frame_ranges(path: &Path) -> Vec<String> {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "frame=color_range", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    assert_success(&output);
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim_end_matches(',').to_string())
        .collect()
}

/// Returns the duration of the first stream of a type: `v` or `a`.
fn stream_duration(path: &Path, stream: &str) -> f64 {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", &format!("{stream}:0")])
        .args(["-show_entries", "stream=duration", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    assert_success(&output);
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap()
}

#[test]
fn film_strip_holds_every_frame_at_its_time() {
    let input = generate_clips("film_strip");
    // The frame times of a clip can start after 0.
    let offset = input.join("offset.MOV");
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(input.join("first.MOV"))
        .args([
            "-c",
            "copy",
            "-map_metadata",
            "0",
            "-movflags",
            "use_metadata_tags",
        ])
        .args(["-output_ts_offset", "0.5"])
        .arg(&offset)
        .output()
        .unwrap();
    assert_success(&output);
    check_film_strip(&input.join("first.MOV"));
    check_film_strip(&offset);
}

fn check_film_strip(path: &Path) {
    let clip = probe::probe_clip(path).unwrap();
    let (decoded, strip) = frames::load_with_film_strip(&clip, 18).unwrap();
    let decoded: Vec<_> = decoded.into_iter().map(|frame| frame.pixels).collect();
    assert!(decoded == pixels(&clip.path), "the frames differ");
    assert_eq!(strip.times.len(), FRAMES_PER_CLIP);

    // The clips are 320x180, so each 18 pixel high frame is 32 wide.
    let page = &strip.pages[0];
    assert_eq!((page.width, page.height), (32 * 16, 18 * 6));
    for frame in [0, 1, 17, 45, FRAMES_PER_CLIP - 1] {
        let (left, top) = (frame % 16 * 32, frame / 16 * 18);
        let cell: Vec<u8> = (top..top + 18)
            .flat_map(|y| &page.rgb[(y * page.width + left) * 3..][..32 * 3])
            .copied()
            .collect();
        let still = picture::still(&clip, strip.times[frame], 18).unwrap();
        assert!(cell == still.rgb, "frame {frame} differs from its still");
    }
}
