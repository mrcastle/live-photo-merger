//! Writes the overlap report as text or JSON.

use crate::probe::TimeSource;
use crate::timeline::{Overlap, Strength, Timeline};
use serde::Serialize;
use std::path::Path;

const TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// A file that the tool could not read, and why.
#[derive(Debug, Clone, Serialize)]
pub struct Skipped {
    pub file: String,
    pub reason: String,
}

/// Returns the report as text, with the timeline in merge order.
pub fn text(input: &Path, timeline: &Timeline, skipped: &[Skipped]) -> String {
    let clips = &timeline.clips;
    let mut out = String::new();

    out += "Live Photo overlap report\n";
    out += &format!("Input:     {}\n", input.display());
    out += &format!(
        "Clips:     {} read, {} skipped\n",
        clips.len(),
        skipped.len()
    );
    if let (Some(first), Some(last)) = (clips.first(), clips.last()) {
        let with_zone = format!("{TIME_FORMAT} %:z");
        out += &format!(
            "Span:      {} to {}\n",
            first.capture_time.format(&with_zone),
            last.capture_time.format(&with_zone)
        );
    }
    if timeline.groups.is_empty() {
        out += "Overlaps:  none\n";
    } else {
        let grouped: usize = timeline.groups.iter().map(|g| g.clips.len()).sum();
        let repeated: f64 = timeline.groups.iter().map(|g| g.repeated).sum();
        out += &format!(
            "Overlaps:  {} groups, {} clips, {:.1} s of repeated footage\n",
            timeline.groups.len(),
            grouped,
            repeated
        );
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
        out += &format!(
            "Matches:   {} pairs: {} identical, {} near-identical, {} offset unclear; {} on one frame\n",
            timeline.overlaps.len(),
            count(Strength::Identical),
            count(Strength::NearIdentical),
            count(Strength::OffsetUnclear),
            single
        );
    }

    out += "\nTimeline\n";
    let width = clips.iter().map(|c| c.name.len()).max().unwrap_or(0);
    let group_index = timeline.group_index();

    for i in timeline.merge_order() {
        let clip = &clips[i];
        let time = clip.capture_time.format(TIME_FORMAT);

        let Some(g) = group_index[i] else {
            out += &format!(
                "    {:<width$}  {}  {:8}  {:>5.1} s\n",
                clip.name, time, "", clip.duration
            );
            continue;
        };

        let group = &timeline.groups[g];
        let position = group.position(i);
        if position == 0 {
            out += &format!(
                "  ┌ group {}: {} clips, {:.1} s long, {:.1} s repeated\n",
                g + 1,
                group.clips.len(),
                group.span,
                group.repeated
            );
        }

        let bar = if position + 1 == group.clips.len() {
            '└'
        } else {
            '│'
        };
        let start = format!("{:+.3}", group.starts[position]);
        out += &format!(
            "  {bar} {:<width$}  {}  {:>8}  {:>5.1} s",
            clip.name, time, start, clip.duration
        );

        if position > 0 {
            let previous = group.clips[position - 1];
            let previous_end = group.starts[position - 1] + clips[previous].duration;
            let overlap = previous_end - group.starts[position];
            if overlap > 0.0 {
                out += &format!("  overlaps previous by {overlap:.1} s");
                if let Some(o) = timeline.find_overlap(previous, i) {
                    out += &format!(" ({})", describe(o));
                }
            } else {
                out += "  no overlap with previous";
            }
        }
        out += "\n";
    }

    out += "\nCheck these overlaps (one frame, near-identical, or offset unclear)\n";
    let weak: Vec<_> = timeline.overlaps.iter().filter(|o| o.is_weak()).collect();
    if weak.is_empty() {
        out += "  none\n";
    }
    for o in weak {
        out += &format!(
            "  {:<width$}  {:<width$}  {:>+8.3} s  {}\n",
            clips[o.a].name,
            clips[o.b].name,
            o.offset,
            describe(o)
        );
    }

    out += "\nNot Live Photos (kept in the merge)\n";
    let others: Vec<_> = clips.iter().filter(|c| !c.live_photo).collect();
    if others.is_empty() {
        out += "  none\n";
    }
    for clip in others {
        out += &format!("  {:<width$}  {:>5.1} s\n", clip.name, clip.duration);
    }

    out += "\nSave time used (no creationdate)\n";
    let save_time: Vec<_> = clips
        .iter()
        .filter(|c| c.time_source == TimeSource::CreationTime)
        .collect();
    if save_time.is_empty() {
        out += "  none\n";
    }
    for clip in save_time {
        out += &format!(
            "  {:<width$}  {}\n",
            clip.name,
            clip.capture_time.format(TIME_FORMAT)
        );
    }

    out += "\nSkipped\n";
    if skipped.is_empty() {
        out += "  none\n";
    }
    for s in skipped {
        out += &format!("  {}: {}\n", s.file, s.reason);
    }

    if !timeline.groups.is_empty() {
        out += "\nThe merge joins whole clips, so it repeats the footage that overlaps.\n";
    }

    out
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
pub fn json(input: &Path, timeline: &Timeline, skipped: &[Skipped]) -> String {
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

    serde_json::to_string_pretty(&report).expect("report types always serialize")
}

/// Rounds to milliseconds, the precision of the frame offsets.
/// Rounds seconds to milliseconds, so the JSON has no float noise.
fn round(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::Frame;
    use crate::probe::{test_clip, Clip};
    use crate::timeline;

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
            serde_json::from_str(&json(Path::new("in"), &sample(), &[])).unwrap();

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
