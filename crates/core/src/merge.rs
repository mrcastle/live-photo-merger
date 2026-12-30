//! Makes one video from all clips, without the footage that repeats.

use crate::ffmpeg;
use crate::timeline::Timeline;
use serde::Deserialize;
use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::fmt::Write;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

/// Frames of two clips whose times are this close are the same frame. The
/// times of a shared frame differ by up to 2 ms between clips, and frames of
/// one clip are at least 16 ms apart.
const SAME_FRAME_SECONDS: f64 = 0.01;

/// A part of the video: one clip, from its first new frame to its end.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Index into [`Timeline::clips`].
    pub clip: usize,
    pub path: PathBuf,
    /// Index of the first frame to keep, among the frames of the clip.
    pub first_frame: usize,
    /// Time of `first_frame`, in the time of the clip.
    pub start: f64,
    /// Seconds of video that the part gives.
    pub duration: f64,
}

/// Returns the parts of the video, in merge order. A clip that only repeats
/// earlier clips has no part.
///
/// `times` has the frame times of each clip, by clip index. The clips in
/// `keep_whole` keep all their frames: the user said that their overlap is not
/// real. Such a clip has no sure place in its group, so it covers only the
/// clips that match it directly.
pub fn plan(timeline: &Timeline, times: &[&[f64]], keep_whole: &[usize]) -> Vec<Part> {
    let group_index = timeline.group_index();
    // Each earlier clip of a group, with the time of its last frame.
    let mut ends: HashMap<usize, Vec<(usize, f64)>> = HashMap::new();
    let mut parts = Vec::new();
    for clip in timeline.merge_order() {
        let clip_times = times[clip];
        let Some(&last) = clip_times.last() else {
            continue;
        };
        // Places the frames of the clip in the time of its group.
        let mut alone = Vec::new();
        let (start, earlier) = match group_index[clip] {
            Some(g) => {
                let group = &timeline.groups[g];
                let start = group.starts[group.position(clip)];
                (start, ends.entry(g).or_default())
            }
            None => (0.0, &mut alone),
        };
        let covered = earlier
            .iter()
            .filter(|&&(other, _)| {
                !keep_whole.contains(&other) || timeline.find_overlap(other, clip).is_some()
            })
            .map(|&(_, end)| end)
            .fold(f64::NEG_INFINITY, f64::max);
        let first_frame = if keep_whole.contains(&clip) {
            0
        } else {
            clip_times.partition_point(|time| start + time <= covered + SAME_FRAME_SECONDS)
        };
        earlier.push((clip, start + last));
        if first_frame == clip_times.len() {
            continue;
        }
        parts.push(Part {
            clip,
            path: timeline.clips[clip].path.clone(),
            first_frame,
            start: clip_times[first_frame],
            duration: last - clip_times[first_frame] + frame_duration(clip_times),
        });
    }
    parts
}

/// Returns the time between the last two frames, as the time that the last
/// frame shows.
fn frame_duration(times: &[f64]) -> f64 {
    match times {
        [.., before, last] => last - before,
        _ => 1.0 / 30.0,
    }
}

/// Returns a file name with the time of the save, for example
/// `live-photos-2026-12-14_153000.mp4`.
pub fn file_name(now: chrono::NaiveDateTime) -> String {
    format!("live-photos-{}.mp4", now.format("%Y-%m-%d_%H%M%S"))
}

/// Saves the parts as one H.264 video with AAC audio at `output`. Each part
/// is turned upright and fitted to the most common picture size.
///
/// `progress` gets the seconds of video saved and the total, about ten times
/// a second, from the calling thread. If it returns false, the save stops and
/// returns `Ok(false)`, and no file is left. This also applies if ffmpeg fails
/// after the cancel, for example because Ctrl+C stopped it too.
///
/// # Errors
///
/// Returns an error if there are no parts, a file cannot be read or written,
/// or ffmpeg fails.
///
/// # Panics
///
/// Panics if a thread of the save panics.
pub fn save(
    parts: &[Part],
    output: &Path,
    mut progress: impl FnMut(f64, f64) -> bool,
) -> Result<bool, Box<dyn Error>> {
    if parts.is_empty() {
        return Err("There is no footage to save.".into());
    }
    let streams = parts
        .iter()
        .map(|part| probe_streams(&part.path))
        .collect::<Result<Vec<_>, _>>()?;
    let size = most_common_size(&streams);

    let work = WorkFolder::new()?;
    // Each save has its own partial file, so that a save that is still
    // stopping cannot delete the partial file of a new save to the same path.
    let mut partial = output.as_os_str().to_owned();
    partial.push(format!(".{}.part", work.id));
    let partial = PathBuf::from(partial);
    let total: f64 = parts.iter().map(|part| part.duration).sum();
    let cancelled = AtomicBool::new(false);
    let done = Mutex::new(0.0);
    let next = AtomicUsize::new(0);
    let failure = Mutex::new(None);
    // Two threads for each encode is near the fastest split of the budget,
    // both for short clips and for a long clip that takes most of the save.
    let workers = (ffmpeg::thread_budget() / 2).max(1);
    let threads = ffmpeg::thread_budget() / workers;

    let encode_all = || loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        let Some(part) = parts.get(i) else { return };
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        let segment = work.path.join(segment_name(i));
        let encoding = Encoding {
            has_audio: streams[i].has_audio,
            size,
            threads,
        };
        match encode(part, &encoding, &segment, &cancelled) {
            Ok(true) => *done.lock().expect("no worker panics") += part.duration,
            Ok(false) => return,
            Err(error) => {
                failure
                    .lock()
                    .expect("no worker panics")
                    .get_or_insert(error);
                cancelled.store(true, Ordering::Relaxed);
                return;
            }
        }
    };
    let stopped = thread::scope(|scope| {
        let workers: Vec<_> = (0..workers).map(|_| scope.spawn(encode_all)).collect();
        let saved = || *done.lock().expect("no worker panics");
        watch(&workers, &cancelled, || progress(saved(), total))
    });
    if stopped {
        return Ok(false);
    }
    if let Some(error) = failure.into_inner().expect("no worker panics") {
        return Err(error.into());
    }

    let (stopped, joined) = thread::scope(|scope| {
        let joiner = scope.spawn(|| join(&work.path, parts.len(), &partial, &cancelled));
        let stopped = watch(std::slice::from_ref(&joiner), &cancelled, || {
            progress(total, total)
        });
        (stopped, joiner.join().expect("the join does not panic"))
    });
    let saved = if stopped {
        Ok(false)
    } else {
        joined
            .and_then(|_| fs::rename(&partial, output).map_err(|error| error.to_string()))
            .map(|()| true)
    };
    if saved != Ok(true) {
        let _ = fs::remove_file(&partial);
    }
    Ok(saved?)
}

/// Calls `keep_going` about ten times a second until the threads end, and
/// once more at the end. If it returns false, sets `cancelled`, which stops
/// the threads. Returns true if it returned false.
fn watch<T>(
    threads: &[thread::ScopedJoinHandle<T>],
    cancelled: &AtomicBool,
    mut keep_going: impl FnMut() -> bool,
) -> bool {
    let mut stopped = false;
    loop {
        let finished = threads.iter().all(thread::ScopedJoinHandle::is_finished);
        if !keep_going() {
            stopped = true;
            cancelled.store(true, Ordering::Relaxed);
        }
        if finished {
            return stopped;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn segment_name(index: usize) -> String {
    format!("{index:05}.mkv")
}

/// How [`encode`] encodes a part.
struct Encoding {
    has_audio: bool,
    size: (u32, u32),
    /// Threads for the x264 encoder. The decode and the filters use one
    /// thread each.
    threads: usize,
}

/// Cuts and encodes one part. The video is H.264 and the audio is PCM, so that
/// the join can copy the video and encode the audio once, with no gaps.
/// Returns false if the save was cancelled.
fn encode(
    part: &Part,
    encoding: &Encoding,
    segment: &Path,
    cancelled: &AtomicBool,
) -> Result<bool, String> {
    let (width, height) = encoding.size;
    // `-copyts` keeps the times of the clip, so that the audio is cut at the
    // time of the first kept frame. The join copies the video and keeps the
    // colour tags of the first part only, so every part gets the same range and
    // tags.
    let video = format!(
        "[0:v:0]trim=start_frame={},setpts=PTS-STARTPTS,\
         scale={width}:{height}:force_original_aspect_ratio=decrease:\
         out_range=tv:out_color_matrix=bt709,\
         pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p[v]",
        part.first_frame
    );
    // The join places each segment after the end of the one before, as its
    // longest stream sets it. The audio is exactly as long as the part, last
    // frame included, so the next part starts after that frame.
    let end = format!("atrim=end={:.6}", part.duration);
    let audio = if encoding.has_audio {
        format!(
            "[0:a:0]atrim=start={:.6},asetpts=PTS-STARTPTS,aresample=48000,\
             aformat=channel_layouts=stereo,apad,{end}[a]",
            part.start
        )
    } else {
        format!("[1:a]{end}[a]")
    };
    let mut command = ffmpeg::command("ffmpeg");
    command
        .args(["-v", "error", "-y", "-copyts"])
        .args(["-threads", "1", "-filter_complex_threads", "1", "-i"])
        .arg(&part.path);
    if !encoding.has_audio {
        command.args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"]);
    }
    command
        .args(["-filter_complex", &format!("{video};{audio}")])
        .args(["-map", "[v]", "-map", "[a]", "-fps_mode", "vfr"])
        .args(["-c:v", "libx264", "-crf", "18", "-preset", "faster"])
        .args(["-threads", &encoding.threads.to_string()])
        .args(["-color_range", "tv", "-colorspace", "bt709"])
        .args(["-color_primaries", "bt709", "-color_trc", "bt709"])
        .args(["-c:a", "pcm_s16le"])
        .arg(segment);
    let name = part.path.file_name().unwrap_or_default().display();
    run(command, cancelled).map_err(|error| format!("Could not save {name}: {error}"))
}

/// Joins the parts into `partial`. The caller renames it to the output file,
/// so that a stopped save leaves no part of a file at the output path.
fn join(
    folder: &Path,
    count: usize,
    partial: &Path,
    cancelled: &AtomicBool,
) -> Result<bool, String> {
    // The names are relative, so ffmpeg finds the segments next to the list
    // and no path needs quotes.
    let mut list = String::new();
    for i in 0..count {
        let _ = writeln!(list, "file '{}'", segment_name(i));
    }
    let list_path = folder.join("list.txt");
    fs::write(&list_path, list).map_err(|error| error.to_string())?;

    let mut command = ffmpeg::command("ffmpeg");
    command
        .args(["-v", "error", "-y", "-f", "concat", "-safe", "0", "-i"])
        .arg(&list_path)
        .args(["-c:v", "copy", "-c:a", "aac", "-b:a", "192k"])
        .args(["-movflags", "+faststart", "-f", "mp4"])
        .arg(partial);
    run(command, cancelled).map_err(|error| format!("Could not join the parts: {error}"))
}

/// Runs ffmpeg until it ends, or stops it if the save is cancelled. Returns
/// false if it was stopped.
fn run(mut command: std::process::Command, cancelled: &AtomicBool) -> Result<bool, String> {
    let mut child: Child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    // ffmpeg waits when the pipe is full, so the pipe is read while it runs.
    let stderr = child.stderr.take().expect("stderr is piped");
    let reader = thread::spawn(|| last_lines(stderr));
    loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            if status.success() {
                return Ok(true);
            }
            let message = reader.join().unwrap_or_default();
            return Err(message.trim().to_string());
        }
        if cancelled.load(Ordering::Relaxed) {
            stop(&mut child);
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Reads all the text, and returns its last lines. A damaged clip can make
/// ffmpeg write one error for each frame, and the last ones are enough to
/// show.
fn last_lines(text: impl Read) -> String {
    const KEEP: usize = 10;
    let mut lines = VecDeque::with_capacity(KEEP + 1);
    for line in BufReader::new(text).split(b'\n').map_while(Result::ok) {
        lines.push_back(String::from_utf8_lossy(&line).trim_end().to_string());
        if lines.len() > KEEP {
            lines.pop_front();
        }
    }
    Vec::from(lines).join("\n")
}

/// Stops ffmpeg and waits for it to end.
///
/// The `ffmpeg` on the path can be a launcher, such as a Chocolatey shim,
/// that runs the real ffmpeg as a child process. Killing the launcher leaves
/// the child running, so ffmpeg is first asked to quit with `q`, the key that
/// stops it.
fn stop(child: &mut Child) {
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"q");
    }
    for _ in 0..60 {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A folder for the segments, which is deleted with all its files when it is
/// dropped.
struct WorkFolder {
    path: PathBuf,
    /// Unique to this save.
    id: String,
}

impl WorkFolder {
    fn new() -> std::io::Result<Self> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos());
        let id = format!("{}-{nanos}", std::process::id());
        let path = std::env::temp_dir().join(format!("live-photo-merger-{id}"));
        fs::create_dir_all(&path)?;
        Ok(Self { path, id })
    }
}

impl Drop for WorkFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Streams {
    /// Picture size after the rotation is applied.
    size: (u32, u32),
    has_audio: bool,
}

#[derive(Deserialize)]
struct ProbeOutput {
    streams: Vec<ProbeStream>,
}

#[derive(Deserialize)]
struct ProbeStream {
    codec_type: String,
    width: Option<u32>,
    height: Option<u32>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Deserialize)]
struct SideData {
    rotation: Option<f64>,
}

fn probe_streams(path: &Path) -> Result<Streams, Box<dyn Error>> {
    let output = ffmpeg::command("ffprobe")
        .args(["-v", "quiet", "-of", "json", "-show_entries"])
        .arg("stream=codec_type,width,height:stream_side_data=rotation")
        .arg(path)
        .output()?;
    if !output.status.success() {
        return Err(format!("ffprobe could not read {}", path.display()).into());
    }
    parse_streams(&output.stdout)
        .ok_or_else(|| format!("{} has no video stream", path.display()).into())
}

fn parse_streams(json: &[u8]) -> Option<Streams> {
    let probe: ProbeOutput = serde_json::from_slice(json).ok()?;
    let video = probe.streams.iter().find(|s| s.codec_type == "video")?;
    let (width, height) = (video.width?, video.height?);
    let rotation = video.side_data_list.iter().find_map(|data| data.rotation);
    let turned = rotation.is_some_and(|degrees| (degrees.abs() - 90.0).abs() < 1.0);
    Some(Streams {
        size: if turned {
            (height, width)
        } else {
            (width, height)
        },
        has_audio: probe.streams.iter().any(|s| s.codec_type == "audio"),
    })
}

/// Returns the picture size that most parts have, in even numbers as H.264
/// needs. If sizes are equally common, the first one wins.
fn most_common_size(streams: &[Streams]) -> (u32, u32) {
    let mut counts: Vec<((u32, u32), usize)> = Vec::new();
    for streams in streams {
        match counts.iter_mut().find(|(size, _)| *size == streams.size) {
            Some((_, count)) => *count += 1,
            None => counts.push((streams.size, 1)),
        }
    }
    let ((width, height), _) = counts
        .iter()
        .copied()
        .rev()
        .max_by_key(|&(_, count)| count)
        .unwrap_or(((1920, 1080), 0));
    (width & !1, height & !1)
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "the expected values are exact, so exact comparison is correct"
)]
mod tests {
    use super::*;
    use crate::frames::Frame;
    use crate::probe::test_clip;
    use crate::timeline::build;

    /// Makes one frame for each second. Frames with the same value match.
    fn frames(values: &[u8]) -> Vec<Frame> {
        let frame = |(i, &value): (usize, &u8)| Frame {
            time: i as f64,
            pixels: vec![value; 4],
        };
        values.iter().enumerate().map(frame).collect()
    }

    /// Plans the video of clips with a name, a capture second, and frames.
    fn plan_of(clips: &[(&str, i64, &[u8])], keep_whole: &[&str]) -> Vec<(String, usize)> {
        let list = clips
            .iter()
            .map(|&(name, second, values)| test_clip(name, second, values.len() as f64))
            .collect();
        let find = |name: &str| frames(clips.iter().find(|clip| clip.0 == name).unwrap().2);
        let timeline = build(list, |clip| Ok(find(&clip.name))).unwrap();
        let times: Vec<Vec<f64>> = timeline
            .clips
            .iter()
            .map(|clip| find(&clip.name).iter().map(|frame| frame.time).collect())
            .collect();
        let times: Vec<&[f64]> = times.iter().map(Vec::as_slice).collect();
        let keep_whole: Vec<usize> = keep_whole
            .iter()
            .map(|name| timeline.clips.iter().position(|c| c.name == *name).unwrap())
            .collect();
        plan(&timeline, &times, &keep_whole)
            .into_iter()
            .map(|part| (timeline.clips[part.clip].name.clone(), part.first_frame))
            .collect()
    }

    #[test]
    fn plan_leaves_out_the_frames_that_repeat() {
        let clips: &[(&str, i64, &[u8])] = &[
            ("A", 0, &[10, 20, 30, 40]),
            ("B", 2, &[30, 40, 50, 60]),
            ("C", 60, &[70, 80]),
        ];
        let expected = [("A", 0), ("B", 2), ("C", 0)].map(|(n, f)| (n.to_string(), f));
        assert_eq!(plan_of(clips, &[]), expected);
    }

    #[test]
    fn plan_keeps_a_whole_clip_if_asked() {
        let clips: &[(&str, i64, &[u8])] = &[("A", 0, &[10, 20, 30, 40]), ("B", 2, &[30, 40, 50])];
        let expected = [("A", 0), ("B", 0)].map(|(n, f)| (n.to_string(), f));
        assert_eq!(plan_of(clips, &["B"]), expected);
    }

    #[test]
    fn a_clip_kept_whole_covers_only_the_clips_that_match_it() {
        // B matches A at a wrong place that also covers the start of C. C
        // matches A, not B, so B leaves C whole.
        let clips: &[(&str, i64, &[u8])] = &[
            ("A", 0, &[10, 20, 30, 40, 50, 60]),
            ("B", 3, &[40, 100, 120, 140, 160]),
            ("C", 4, &[50, 60, 70, 80]),
        ];
        let kept = [("A", 0), ("B", 0), ("C", 2)].map(|(n, f)| (n.to_string(), f));
        assert_eq!(plan_of(clips, &["B"]), kept);

        // D matches B, so B covers the start of D.
        let clips: &[(&str, i64, &[u8])] = &[
            ("A", 0, &[10, 20, 30, 40]),
            ("B", 3, &[40, 100, 120, 140]),
            ("D", 5, &[120, 140, 200]),
        ];
        let kept = [("A", 0), ("B", 0), ("D", 2)].map(|(n, f)| (n.to_string(), f));
        assert_eq!(plan_of(clips, &["B"]), kept);
    }

    #[test]
    fn plan_drops_a_clip_that_only_repeats() {
        let clips: &[(&str, i64, &[u8])] = &[("A", 0, &[10, 20, 30, 40]), ("B", 1, &[20, 30])];
        let expected = [("A".to_string(), 0)];
        assert_eq!(plan_of(clips, &[]), expected);
    }

    #[test]
    fn part_duration_includes_the_last_frame() {
        assert!((frame_duration(&[0.0, 0.1, 0.3]) - 0.2).abs() < 1e-9);
        assert_eq!(frame_duration(&[0.5]), 1.0 / 30.0);
    }

    #[test]
    fn last_lines_keeps_the_end_of_long_text() {
        let mut text: Vec<u8> = (1..=50)
            .flat_map(|i| format!("error {i}\r\n").into_bytes())
            .collect();
        text.extend_from_slice(b"bad \xff name\n");
        let lines = last_lines(text.as_slice());
        assert_eq!(lines.lines().count(), 10);
        assert!(lines.starts_with("error 42\n"), "{lines}");
        assert!(lines.ends_with("error 50\nbad \u{fffd} name"), "{lines}");
    }

    #[test]
    fn parse_streams_turns_rotated_sizes() {
        let json = br#"{"streams": [
            {"codec_type": "video", "width": 1440, "height": 1080,
             "side_data_list": [{}, {"rotation": -90}]},
            {"codec_type": "audio"}, {"codec_type": "data"}]}"#;
        let streams = parse_streams(json).unwrap();
        assert_eq!(streams.size, (1080, 1440));
        assert!(streams.has_audio);

        let json = br#"{"streams": [{"codec_type": "video", "width": 640, "height": 480}]}"#;
        assert_eq!(
            parse_streams(json),
            Some(Streams {
                size: (640, 480),
                has_audio: false
            })
        );
    }

    #[test]
    fn most_common_size_wins_and_is_even() {
        let streams = |size| Streams {
            size,
            has_audio: true,
        };
        let list = [
            streams((1080, 1920)),
            streams((1081, 1441)),
            streams((1081, 1441)),
        ];
        assert_eq!(most_common_size(&list), (1080, 1440));
        assert_eq!(most_common_size(&list[..1]), (1080, 1920));
    }

    #[test]
    fn file_name_has_the_time() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 14)
            .unwrap()
            .and_hms_opt(15, 30, 0)
            .unwrap();
        assert_eq!(file_name(now), "live-photos-2026-12-14_153000.mp4");
    }
}
