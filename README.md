# livephoto-merger

Command line tool for iPhone Live Photo video clips (`.MOV`). It does two things:

1. It finds clips that overlap, and prints a report.
2. It merges all clips into one video, in the order of capture.

## Requirements

- Rust and Cargo. The tool is tested with Rust 1.88.
- FFmpeg, with `ffmpeg` and `ffprobe` on `PATH`. The tool stops with an error if they are not found.

## Build

```
cargo build --release
```

The binary is `target/release/livephoto-merger`. The examples below use `cargo run --release --`, which builds and runs the tool.

## Use

### Report only

```
cargo run --release -- --input <FOLDER> --report
```

This reads all clips in `<FOLDER>` and prints the report. It does not merge.

To get the report as JSON:

```
cargo run --release -- --input <FOLDER> --report --json
```

### Merge

```
cargo run --release -- --input <FOLDER> --output <FOLDER>
```

This prints the report, then writes `merged_livephotos.mp4` to the output folder. An existing file with that name is replaced. The merge copies the video and audio streams; it does not re-encode.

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
cargo run --release -- --input <FOLDER> --report --json > report.json
```

## Report

The text report has these sections:

| Section | Content |
|---|---|
| Summary | Clip count, time span, overlap groups, and match strength counts. |
| Timeline | All clips in merge order. Overlapping clips are shown as a group, with the start of each clip in seconds from the start of the group. |
| Check these overlaps | Overlaps that you must check by eye. See "Match strength". |
| Not Live Photos | Clips with no Live Photo tag. The merge keeps them. |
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

## Limits

- The merge joins whole clips. Footage that two clips share is in the merged video two times.
- A file name with an apostrophe (`'`) causes the merge to fail.
- A report decodes every candidate clip. For about 100 clips this takes 1 to 2 minutes.

## Test files

Put test clips in `source-files/` and outputs in `output-files/`. Git ignores both folders. Do not commit video files. The clips are personal videos.

```
cargo run --release -- --input source-files --output output-files
```

## Development

### Layout

| File | Content |
|---|---|
| `src/main.rs` | Command line arguments and the run steps. |
| `src/lib.rs` | Library root. |
| `src/probe.rs` | Folder scan and clip metadata from ffprobe. |
| `src/frames.rs` | Frame decode with ffmpeg, and frame comparison. |
| `src/timeline.rs` | Candidate pairs, frame match, match strength, groups, merge order. |
| `src/report.rs` | Text and JSON report. |
| `src/merge.rs` | Merge with the ffmpeg concat demuxer. |

The logic is in the library, so that other tools can use it. Keep `main.rs` to argument parsing and the run steps.

### Checks

Run these before each commit:

```
cargo fmt --check
cargo clippy --all-targets
cargo test
```

`Cargo.toml` sets the Clippy lint levels: the `pedantic` group is on. Fix a warning, or allow the lint with a reason.

### Doc comments

Use `///` for items and `//!` for modules. Start with a one-line summary, for example "Returns …". Add `# Errors` and `# Panics` sections where they apply. Use `//` only for a reason that the code cannot show.
