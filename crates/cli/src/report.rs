//! Writes the overlap report as text or JSON.

use live_photo_merger_core::probe::{Skipped, TimeSource};
use live_photo_merger_core::timeline::{Overlap, Strength, Timeline};
use serde::Serialize;
use std::fmt;
use std::path::Path;

const TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// Returns the report as text, with the timeline in merge order.
pub fn text(input: &Path, timeline: &Timeline, skipped: &[Skipped]) -> String {
    TextReport {
        input,
        timeline,
        skipped,
    }
    .to_string()
}

/// Writing through `Display` lets the section writers use `?`, with no
/// error to handle for the `String` that `text` returns.
struct TextReport<'a> {
    input: &'a Path,
    timeline: &'a Timeline,
    skipped: &'a [Skipped],
}

impl fmt::Display for TextReport<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_text(f, self.input, self.timeline, self.skipped)
    }
}

fn write_text(
    out: &mut fmt::Formatter<'_>,
    input: &Path,
    timeline: &Timeline,
    skipped: &[Skipped],
) -> fmt::Result {
    let clips = &timeline.clips;
    let width = clips.iter().map(|c| c.name.len()).max().unwrap_or(0);

    write_summary(out, input, timeline, skipped)?;
    write_timeline(out, timeline, width)?;

    let weak: Vec<String> = timeline
        .overlaps
        .iter()
        .filter(|o| o.is_weak())
        .map(|o| {
            format!(
                "{:<width$}  {:<width$}  {:>+8.3} s  {}",
                clips[o.a].name,
                clips[o.b].name,
                o.offset,
                describe(o)
            )
        })
        .collect();
    write_section(
        out,
        "Check these overlaps (one frame, near-identical, or offset unclear)",
        &weak,
    )?;

    let others: Vec<String> = clips
        .iter()
        .filter(|c| !c.live_photo)
        .map(|c| format!("{:<width$}  {:>5.1} s", c.name, c.duration))
        .collect();
    write_section(out, "Not Live Photos (kept in the merge)", &others)?;

    let save_time: Vec<String> = clips
        .iter()
        .filter(|c| c.time_source == TimeSource::CreationTime)
        .map(|c| format!("{:<width$}  {}", c.name, c.capture_time.format(TIME_FORMAT)))
        .collect();
    write_section(out, "Save time used (no creationdate)", &save_time)?;

    let skipped: Vec<String> = skipped
        .iter()
        .map(|s| format!("{}: {}", s.file, s.reason))
        .collect();
    write_section(out, "Skipped", &skipped)?;

    if !timeline.groups.is_empty() {
        writeln!(
            out,
            "\nThe merge joins whole clips, so it repeats the footage that overlaps."
        )?;
    }
    Ok(())
}

fn write_summary(
    out: &mut fmt::Formatter<'_>,
    input: &Path,
    timeline: &Timeline,
    skipped: &[Skipped],
) -> fmt::Result {
    let clips = &timeline.clips;
    writeln!(out, "Live Photo overlap report")?;
    writeln!(out, "Input:     {}", input.display())?;
    writeln!(
        out,
        "Clips:     {} read, {} skipped",
        clips.len(),
        skipped.len()
    )?;
    if let (Some(first), Some(last)) = (clips.first(), clips.last()) {
        let with_zone = format!("{TIME_FORMAT} %:z");
        writeln!(
            out,
            "Span:      {} to {}",
            first.capture_time.format(&with_zone),
            last.capture_time.format(&with_zone)
        )?;
    }
    if timeline.groups.is_empty() {
        return writeln!(out, "Overlaps:  none");
    }

    let grouped: usize = timeline.groups.iter().map(|g| g.clips.len()).sum();
    let repeated: f64 = timeline.groups.iter().map(|g| g.repeated).sum();
    writeln!(
        out,
        "Overlaps:  {} groups, {} clips, {:.1} s of repeated footage",
        timeline.groups.len(),
        grouped,
        repeated
    )?;
    let count = |s: Strength| {
        timeline
            .overlaps
            .iter()
            .filter(|o| o.strength() == s)
            .count()
    };
    let single = timeline
        .overlaps
        .iter()
        .filter(|o| o.frames_matched == 1)
        .count();
    writeln!(
        out,
        "Matches:   {} pairs: {} identical, {} near-identical, {} offset unclear; {} on one frame",
        timeline.overlaps.len(),
        count(Strength::Identical),
        count(Strength::NearIdentical),
        count(Strength::OffsetUnclear),
        single
    )
}

/// Writes one line per clip in merge order, with each group drawn as a block.
fn write_timeline(out: &mut fmt::Formatter<'_>, timeline: &Timeline, width: usize) -> fmt::Result {
    let clips = &timeline.clips;
    let group_index = timeline.group_index();
    writeln!(out, "\nTimeline")?;

    for i in timeline.merge_order() {
        let clip = &clips[i];
        let time = clip.capture_time.format(TIME_FORMAT);

        let Some(g) = group_index[i] else {
            writeln!(
                out,
                "    {:<width$}  {}  {:8}  {:>5.1} s",
                clip.name, time, "", clip.duration
            )?;
            continue;
        };

        let group = &timeline.groups[g];
        let position = group.position(i);
        if position == 0 {
            writeln!(
                out,
                "  ┌ group {}: {} clips, {:.1} s long, {:.1} s repeated",
                g + 1,
                group.clips.len(),
                group.span,
                group.repeated
            )?;
        }

        let bar = if position + 1 == group.clips.len() {
            '└'
        } else {
            '│'
        };
        let start = format!("{:+.3}", group.starts[position]);
        write!(
            out,
            "  {bar} {:<width$}  {}  {:>8}  {:>5.1} s",
            clip.name, time, start, clip.duration
        )?;

        if position > 0 {
            let previous = group.clips[position - 1];
            let previous_end = group.starts[position - 1] + clips[previous].duration;
            let overlap = previous_end - group.starts[position];
            if overlap > 0.0 {
                write!(out, "  overlaps previous by {overlap:.1} s")?;
                if let Some(o) = timeline.find_overlap(previous, i) {
                    write!(out, " ({})", describe(o))?;
                }
            } else {
                write!(out, "  no overlap with previous")?;
            }
        }
        writeln!(out)?;
    }
    Ok(())
}

/// Writes a heading and its indented lines, or "none" if there are no lines.
fn write_section(out: &mut fmt::Formatter<'_>, heading: &str, lines: &[String]) -> fmt::Result {
    writeln!(out, "\n{heading}")?;
    if lines.is_empty() {
        writeln!(out, "  none")?;
    }
    for line in lines {
        writeln!(out, "  {line}")?;
    }
    Ok(())
}

/// Returns how many frames matched and how well, for one overlap.
fn describe(o: &Overlap) -> String {
    let frames = if o.frames_matched == 1 {
        "1 frame".to_string()
    } else {
        format!("{} frames", o.frames_matched)
    };
    match o.strength() {
        Strength::Identical => format!("{frames}, identical"),
        Strength::NearIdentical => format!(
            "{frames}, {} identical, max diff {:.2}",
            o.identical_frames, o.max_difference
        ),
        Strength::OffsetUnclear => format!(
            "{frames}, offset unclear: {} matches at other offsets",
            o.other_offset_matches
        ),
    }
}

#[derive(Serialize)]
struct JsonReport<'a> {
    input: String,
    /// In merge order.
    clips: Vec<JsonClip<'a>>,
    groups: Vec<JsonGroup<'a>>,
    overlaps: Vec<JsonOverlap<'a>>,
    skipped: &'a [Skipped],
}

#[derive(Serialize)]
struct JsonClip<'a> {
    file: &'a str,
    capture_time: String,
    time_source: TimeSource,
    duration_seconds: f64,
    live_photo: bool,
    group: Option<usize>,
    offset_in_group_seconds: Option<f64>,
}

#[derive(Serialize)]
struct JsonGroup<'a> {
    id: usize,
    clips: Vec<&'a str>,
    span_seconds: f64,
    repeated_seconds: f64,
}

#[derive(Serialize)]
struct JsonOverlap<'a> {
    a: &'a str,
    b: &'a str,
    offset_seconds: f64,
    overlap_seconds: f64,
    frames_matched: usize,
    identical_frames: usize,
    max_difference: f64,
    other_offset_matches: usize,
    strength: Strength,
    weak: bool,
}

/// Returns the report as pretty-printed JSON, with the clips in merge order.
///
/// # Errors
///
/// Returns the error from `serde_json`. The report holds only strings,
/// numbers and lists, so this does not occur in practice.
pub fn json(input: &Path, timeline: &Timeline, skipped: &[Skipped]) -> serde_json::Result<String> {
    let clips = &timeline.clips;
    let group_index = timeline.group_index();

    let report = JsonReport {
        input: input.display().to_string(),
        clips: timeline
            .merge_order()
            .into_iter()
            .map(|i| {
                let clip = &clips[i];
                let offset = group_index[i].map(|g| {
                    let group = &timeline.groups[g];
                    round(group.starts[group.position(i)])
                });
                JsonClip {
                    file: &clip.name,
                    capture_time: clip.capture_time.to_rfc3339(),
                    time_source: clip.time_source,
                    duration_seconds: round(clip.duration),
                    live_photo: clip.live_photo,
                    group: group_index[i].map(|g| g + 1),
                    offset_in_group_seconds: offset,
                }
            })
            .collect(),
        groups: timeline
            .groups
            .iter()
            .enumerate()
            .map(|(g, group)| JsonGroup {
                id: g + 1,
                clips: group
                    .clips
                    .iter()
                    .map(|&c| clips[c].name.as_str())
                    .collect(),
                span_seconds: round(group.span),
                repeated_seconds: round(group.repeated),
            })
            .collect(),
        overlaps: timeline
            .overlaps
            .iter()
            .map(|o| JsonOverlap {
                a: &clips[o.a].name,
                b: &clips[o.b].name,
                offset_seconds: round(o.offset),
                overlap_seconds: round(o.duration),
                frames_matched: o.frames_matched,
                identical_frames: o.identical_frames,
                max_difference: round(o.max_difference),
                other_offset_matches: o.other_offset_matches,
                strength: o.strength(),
                weak: o.is_weak(),
            })
            .collect(),
        skipped,
    };

    serde_json::to_string_pretty(&report)
}

/// Rounds to milliseconds, the precision of the frame offsets.
/// Rounds seconds to milliseconds, so the JSON has no float noise.
fn round(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use live_photo_merger_core::frames::Frame;
    use live_photo_merger_core::probe::{test_clip, Clip};
    use live_photo_merger_core::timeline;

    fn sample() -> Timeline {
        let frames = |values: [u8; 4]| -> Vec<Frame> {
            values
                .iter()
                .enumerate()
                .map(|(i, &v)| Frame {
                    time: i as f64 * 0.1,
                    pixels: vec![v],
                })
                .collect()
        };
        timeline::build(
            vec![
                test_clip("A", 0, 0.4),
                test_clip("B", 1, 0.4),
                Clip {
                    live_photo: false,
                    ..test_clip("C", 30, 0.4)
                },
            ],
            |c| {
                Ok(match c.name.as_str() {
                    "A" => frames([10, 20, 30, 40]),
                    "B" => frames([30, 40, 50, 60]),
                    _ => frames([70, 80, 90, 100]),
                })
            },
        )
        .unwrap()
    }

    #[test]
    fn text_shows_groups_and_sections() {
        let skipped = [Skipped {
            file: "bad.MOV".into(),
            reason: "no duration".into(),
        }];
        let text = text(Path::new("in"), &sample(), &skipped);

        assert!(text.contains("Clips:     3 read, 1 skipped"));
        assert!(text.contains("Overlaps:  1 groups, 2 clips, 0.2 s of repeated footage"));
        assert!(text.contains("┌ group 1: 2 clips, 0.6 s long, 0.2 s repeated"));
        assert!(text.contains(
            "Matches:   1 pairs: 1 identical, 0 near-identical, 0 offset unclear; 0 on one frame"
        ));
        assert!(text.contains("+0.200    0.4 s  overlaps previous by 0.2 s (2 frames, identical)"));
        assert!(text.contains(
            "Check these overlaps (one frame, near-identical, or offset unclear)\n  none"
        ));
        assert!(text.contains("Not Live Photos (kept in the merge)\n  C"));
        assert!(text.contains("  bad.MOV: no duration"));
    }

    #[test]
    fn json_lists_clips_groups_and_overlaps() {
        let value: serde_json::Value =
            serde_json::from_str(&json(Path::new("in"), &sample(), &[]).unwrap()).unwrap();

        assert_eq!(value["clips"][1]["file"], "B");
        assert_eq!(value["clips"][1]["group"], 1);
        assert_eq!(value["clips"][1]["offset_in_group_seconds"], 0.2);
        assert_eq!(value["clips"][2]["group"], serde_json::Value::Null);
        assert_eq!(value["groups"][0]["clips"], serde_json::json!(["A", "B"]));
        assert_eq!(value["overlaps"][0]["overlap_seconds"], 0.2);
        assert_eq!(value["overlaps"][0]["frames_matched"], 2);
        assert_eq!(value["overlaps"][0]["identical_frames"], 2);
        assert_eq!(value["overlaps"][0]["strength"], "identical");
        assert_eq!(value["overlaps"][0]["weak"], false);
    }

    #[test]
    fn describe_names_each_strength() {
        let o = |frames, identical, other| Overlap {
            a: 0,
            b: 1,
            offset: 0.5,
            duration: 1.0,
            frames_matched: frames,
            identical_frames: identical,
            max_difference: 0.601,
            other_offset_matches: other,
        };
        assert_eq!(describe(&o(1, 1, 0)), "1 frame, identical");
        assert_eq!(
            describe(&o(11, 9, 0)),
            "11 frames, 9 identical, max diff 0.60"
        );
        assert_eq!(
            describe(&o(6, 0, 6)),
            "6 frames, offset unclear: 6 matches at other offsets"
        );
    }
}
