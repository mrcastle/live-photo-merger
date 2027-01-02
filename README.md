# live-photo-merger

For iPhone Live Photos that are imported to a PC. Finds Live Photo clips (`.MOV`) that overlap, and merges the clips into one video in the order of capture. The video has each moment one time: footage that repeats an earlier clip is left out. There are two programs:

- A desktop app that shows all clips on one timeline, lines up the clips that overlap, marks the footage that repeats, and saves the video.
- A command line tool that prints a report and saves the video.

![Desktop app with two overlapping clips on one timeline, a preview of the shared frame, and an overlap to check by eye](assets/timeline.png)

The clips in the picture are generated.

## Requirements

- Rust and Cargo. The programs are tested with Rust 1.100.
- FFmpeg, with `ffmpeg` and `ffprobe` on `PATH`. The programs show an error if they are not found. The save needs a build with the `libx264` encoder.

On Windows, you can install FFmpeg with winget. winget adds the folder of the programs to `PATH`:

```
winget install --id Gyan.FFmpeg.Essentials --exact --source winget
```

Put the folder of the real `ffmpeg.exe` on `PATH`, not a shim. The Chocolatey `ffmpeg` package puts shims on `PATH`. A shim starts the real program as a second process, so each run of ffmpeg costs more time and more processes.

## Build

```
cargo build --release
```

The programs are `live-photo-merger-ui` (desktop app) and `live-photo-merger` (command line tool), in `target/release/`. The examples below use `cargo run`, which builds and runs a program.

## Desktop app

```
cargo run --release -p live-photo-merger-ui
```

Click "Open…". The Open dialog shows the `.mov` clips:

- To open clips, select one or more and click "Open".
- To open all clips in a folder, go into the folder and click "Use this folder".

You can also drop clips, folders, or both on the window. The app reads the `.mov` files in each folder, but not in its subfolders. A dropped file that is not a `.mov` file is in the list of files that the app did not read.

You can also give clips and folders when you start the app:

```
cargo run --release -p live-photo-merger-ui -- <FOLDER or CLIP>...
```

On macOS, the Open dialog can select clips and folders together. On Linux, it selects only clips; drop a folder to open it.

The app shows how many clips it has read and about how much time is left. "Cancel" stops it.

### The timeline

- All clips are in merge order on one timeline. A gap of one minute or more has a label, for example "13 min later".
- Each frame has one column. Frames that clips share are in the same column. All columns have the same width, also when the time between frames is not the same.
- At full zoom, every frame is next to the one before it. At a lower zoom, a picture covers several columns and shows the frame at its left edge.
- Clips that overlap are on separate rows.
- Bright footage is new. Dim footage repeats an earlier clip.
- An orange outline marks an overlap that you must check by eye. "Previous" and "Next", or the P and N keys, go to these overlaps. The app does not mark a weak match if the clip also has a sure match with an earlier clip, so it can show fewer overlaps to check than the report.

The playhead is always on one frame. The top of the window shows that frame for each clip that contains it, with the frame number. The earliest clip is always in the middle, and the others are to the right and to the left.

| To do this | Do this |
|---|---|
| Move the playhead | Click or drag on the timeline. The left and right arrow keys move it by one frame. Shift and an arrow key move it by 10 frames. Home and End move it to the start or the end. |
| See more clips in the preview | Use the mouse wheel on the preview, or drag it. It centers again when the playhead moves. |
| Move along the timeline | Use the mouse wheel, or click or drag on the overview bar. |
| Zoom | Use the slider, or Ctrl + mouse wheel. "Fit this moment" fits the clips at the playhead. |
| Make the rows higher | Drag the line above the timeline. |

### Check an overlap

When the playhead is on an overlap to check, the preview shows two buttons:

- "Same footage": the video leaves out the dimmed part of the clip.
- "Not the same": the overlap is not real. The video keeps all of the clip, and the clip is no longer dimmed. The place of the clip is then not sure, so it makes footage of a later clip a repeat only if the two clips match directly.

To compare the clips, move the playhead through the overlap with the arrow keys. One frame is not sufficient in a still scene, because many frames look the same.

If you do not answer, the video leaves out the dimmed part. A checked overlap has a grey outline. The header shows how many overlaps are not checked.

"Rescan" reads the same clips and folders again. "Rescan", "Open…" and a drop make a new timeline, which has no answers. If you have answered a check, the app asks before it reads the clips.

### Save the video

Click "Save video…". The Save dialog opens in the folder above the folder of the clips, with a name that has the time of the save, for example `live-photos-2026-12-14_153000.mp4`.

The app shows how much of the video is saved and about how much time is left. "Cancel" stops the save and leaves no file. At the end, "Show in folder" opens the folder of the video.

## Command line tool

### Report only

```
cargo run --release -p live-photo-merger -- --input <FOLDER> --report
```

This reads all clips in `<FOLDER>` and prints the report. It does not merge.

To get the report as JSON:

```
cargo run --release -p live-photo-merger -- --input <FOLDER> --report --json
```

### Merge

```
cargo run --release -p live-photo-merger -- --input <FOLDER> --output <FOLDER>
```

This prints the report, then saves the video in the output folder, with a name that has the time of the save. The video leaves out the footage that repeats. For overlaps to check by eye, it uses the measured offset, as the app does when you do not answer.

Ctrl+C stops the save and leaves no file. The exit code is then 130.

### Options

| Option | Description |
|---|---|
| `-i`, `--input <FOLDER>` | Folder with the clips. Required. Any folder can be used. |
| `-o`, `--output <FOLDER>` | Folder for the merged video. Required, except with `--report`. |
| `-e`, `--extension <EXT>` | File extension to read, in any case. Default: `mov`. |
| `--report` | Print the report and do not merge. |
| `--json` | Print the report as JSON. Use with `--report`. |

Progress messages go to stderr. The report goes to stdout, so you can send it to a file:

```
cargo run --release -p live-photo-merger -- --input <FOLDER> --report --json > report.json
```

## Report

The text report has these sections:

| Section | Content |
|---|---|
| Summary | Clip count, time span, overlap groups, and match strength counts. |
| Timeline | All clips in merge order. Overlapping clips are shown as a group, with the start of each clip in seconds from the start of the group. |
| Check these overlaps | Overlaps that you must check by eye. See "Match strength". |
| Not Live Photos | Clips with no Live Photo tag. The merge uses them. |
| Save time used | Clips with no `creationdate` tag. Their order can be wrong. |
| Skipped | Files that ffprobe could not read, and why. |

### Match strength

| Strength | Meaning |
|---|---|
| `identical` | All shared frames are pixel-identical, at one offset. |
| `near_identical` | Some shared frames differ a little, at one offset. |
| `offset_unclear` | Frames also match at other offsets. This occurs in still scenes. The offset can be wrong by a frame or more. |

An overlap is in "Check these overlaps" if it is not `identical`, or if only one frame matches.

## How it works

1. **Capture time.** The tool reads `com.apple.quicktime.creationdate` with ffprobe. If this tag is missing, it uses `creation_time`, which is the time the phone saved the file.
2. **Candidate pairs.** The capture time has a precision of 1 s and can be about 2 s wrong in a burst. The tool compares a pair of clips only if the second clip's capture time is at most 3 s after the first clip ends.
3. **Frame match.** ffmpeg decodes each candidate clip to 48 × 27 grey frames. Two frames match if their mean pixel difference is 1.0 or less. The offset that most matching frames agree on is the start of the second clip, relative to the first.
4. **Groups.** Clips that are joined by overlaps form a group. In a group, the clips are in the order of their measured start.
5. **Merge order.** Clips are in order of capture time. Each group is in its measured order.
6. **Video.** Each clip starts at its first frame that no earlier clip of its group has. A clip with no new frame is left out. ffmpeg cuts each clip at that frame and encodes it again, because a cut without encoding can only be at a key frame. The clips are turned upright and fitted to the most common picture size, with black bars if necessary. All clips get limited colour range and BT.709 colour, because the video has one set of colour tags for all clips. The frame rate stays variable, so no frame is added. The video is H.264 (CRF 18) with AAC audio. Clips with no audio get silence.

## Limits

- If the offset of an overlap is wrong, the video can lose or repeat a frame or more at that place. Check the overlaps that the app marks. You cannot move a clip by hand.
- The 3 s and 1.0 values in "How it works" come from one set of iPhone clips. They can be wrong for other clips, for example clips from other iPhone models or clips that were exported again. Look at the report before you merge.
- Both programs decode video, which takes time: up to 1 minute for 85 clips on an 8-thread PC. The save encodes the video again: about 3 minutes for 85 clips (3.5 minutes of video).
- Both programs use at most half of the CPU threads for ffmpeg, so that other programs stay responsive. On Windows, ffmpeg also runs at below normal priority.
- For a video of more than 2048 frames (about 1 minute), the app shows every second frame, every third, and so on.
- A screen reader can read the buttons, but not the timeline, the preview or the check text.

## Local folders

You can keep your clips in `source-files/` and the merged video in `output-files/`, in the repo root. Git ignores both folders. Do not commit videos: they can show people, places and capture times.

```
cargo run --release -p live-photo-merger -- --input source-files --output output-files
```

## Development

### Project layout

The repo is a Cargo workspace:

```
Cargo.toml          workspace members, shared dependency versions, lint levels
crates/
  core/             live-photo-merger-core: library with all the logic
    src/probe.rs      folder scan, clip metadata and frame times from ffprobe
    src/frames.rs     frame decode with ffmpeg, and frame comparison
    src/timeline.rs   candidate pairs, frame match, match strength, groups, merge order
    src/merge.rs      the parts of the video, and the save with ffmpeg
    src/picture.rs    colour film strips and still frames
    src/ffmpeg.rs     runs ffmpeg and ffprobe
  cli/              live-photo-merger: the command line tool
    src/main.rs       arguments and the run steps
    src/report.rs     text and JSON report
    tests/            end-to-end tests of the program
  ui/               live-photo-merger-ui: the desktop app (egui)
    src/main.rs       window setup
    src/app.rs        start, progress, save and error screens
    src/selection.rs  the clips and folders that the user opened
    src/open_dialog.rs  the Open dialog for clips and folders
    src/loader.rs     background reading of the clips
    src/moments.rs    place of each clip on the timeline
    src/timeline_view.rs  timeline, overview, preview and check answers
    src/stills.rs     sharp frames for the preview
    src/saver.rs      background save of the video
```

Rules:

1. `core` has all the logic. It does not print, and it has no argument parsing or UI code.
2. A program (such as `cli`) is a thin front end: it reads the input, calls `core`, and shows the results.
3. Programs depend on `core`. `core` does not depend on a program.
4. A new program is a new crate in `crates/`. It does not need changes to the other programs.
5. Dependency versions and lint levels go in the root `Cargo.toml`. The crates use `<name>.workspace = true`.
6. Test helpers that other crates use go in `core`, behind the `test-utils` feature.

### Naming

- Folder and package names use kebab-case: `live-photo-merger-core`. In Rust code, the crate is `live_photo_merger_core`.
- Rust code follows the Rust naming rules: snake_case for files, modules and functions, CamelCase for types, SCREAMING_SNAKE_CASE for constants.

### Checks

Run these in the repo root before each commit. They cover all crates:

```
cargo fmt --check
cargo clippy --all-targets
cargo test
```

The Clippy `pedantic` group is on. Fix a warning, or allow the lint with a reason.

### Tests

The tests do not need real clips. The unit tests use made-up data. The end-to-end tests make short clips with ffmpeg, with a known overlap, and run the program on them. The UI tests make clips in the same way, open them in the app, and use [egui_kittest](https://docs.rs/egui_kittest) to click buttons and press keys. The end-to-end tests and the UI tests need an ffmpeg build with the `libx264` encoder.

Do not put names, dates or footage from real clips in a test.

### Doc comments

Use `///` for items and `//!` for modules. Start with a one-line summary, for example "Returns …". Add `# Errors` and `# Panics` sections where they apply. Use `//` only for a reason that the code cannot show.

## License

[MIT](LICENSE)
