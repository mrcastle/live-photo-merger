//! Finds the clips that share frames and puts all clips on one timeline.

use crate::frames::{mean_difference, Frame};
use crate::probe::Clip;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::error::Error;

/// In bursts, creationdate is up to about 2 s off from the real start of a
/// clip, on top of its 1 s precision. A clip whose capture time is up to this
/// many seconds after an earlier clip ends can still overlap it.
const CANDIDATE_MARGIN_SECONDS: f64 = 3.0;

/// Largest mean pixel difference at which two frames count as the same frame.
/// Some shared frames in original iPhone clips differ by up to about 1.0, and
/// frames from clips that do not overlap differ by 2.0 or more.
const MATCH_THRESHOLD: f64 = 1.0;

/// Two clips that share frames. Clip `a` starts first. `a` and `b` are
/// indexes into [`Timeline::clips`].
#[derive(Debug, Clone, PartialEq)]
pub struct Overlap {
    pub a: usize,
    pub b: usize,
    /// Seconds from the start of clip `a` to the start of clip `b`.
    pub offset: f64,
    /// Seconds of footage that both clips contain.
    pub duration: f64,
    /// Frames that match a frame of the other clip at `offset`.
    pub frames_matched: usize,
    /// How many of `frames_matched` are pixel-identical.
    pub identical_frames: usize,
    /// Largest pixel difference among `frames_matched`.
    pub max_difference: f64,
    /// Frame matches at offsets other than `offset`. Near-still scenes give
    /// these, and then the offset can be wrong by a frame or more.
    pub other_offset_matches: usize,
}

/// How well the shared frames support an overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    /// Every matched frame is pixel-identical, all at one offset.
    Identical,
    /// Some matched frames differ slightly, all at one offset.
    NearIdentical,
    /// Frames also match at other offsets.
    OffsetUnclear,
}

impl Overlap {
    /// Returns how well the shared frames support this overlap.
    pub fn strength(&self) -> Strength {
        if self.other_offset_matches > 0 {
            Strength::OffsetUnclear
        } else if self.identical_frames == self.frames_matched {
            Strength::Identical
        } else {
            Strength::NearIdentical
        }
    }

    /// Returns true if the overlap needs a check by eye: it rests on one frame,
    /// or its frames are not all identical at one offset.
    pub fn is_weak(&self) -> bool {
        self.frames_matched == 1 || self.strength() != Strength::Identical
    }
}

/// Clips joined by overlaps, in order of their measured start.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Indexes into [`Timeline::clips`].
    pub clips: Vec<usize>,
    /// Start of each clip in seconds from the start of the group, in the same
    /// order as `clips`.
    pub starts: Vec<f64>,
    /// Seconds from the start of the group to the end of its last clip.
    pub span: f64,
    /// Seconds of footage that more than one clip shows. The merge leaves the
    /// repeats out.
    pub repeated: f64,
}

impl Group {
    /// Returns the position of a clip in [`Group::clips`].
    ///
    /// # Panics
    ///
    /// Panics if the clip is not in the group.
    pub fn position(&self, clip: usize) -> usize {
        self.clips
            .iter()
            .position(|&c| c == clip)
            .expect("the clip is in the group")
    }
}

/// All clips, with the overlaps and groups found between them.
#[derive(Debug)]
pub struct Timeline {
    /// In order of capture time, then file name.
    pub clips: Vec<Clip>,
    pub overlaps: Vec<Overlap>,
    /// In order of their first captured clip.
    pub groups: Vec<Group>,
}

impl Timeline {
    /// Returns the index into [`Timeline::groups`] of each clip's group, by
    /// clip index.
    pub fn group_index(&self) -> Vec<Option<usize>> {
        let mut index = vec![None; self.clips.len()];
        for (g, group) in self.groups.iter().enumerate() {
            for &c in &group.clips {
                index[c] = Some(g);
            }
        }
        index
    }

    /// Returns clip indexes in merge order: capture order, except that each
    /// group is in its measured order.
    pub fn merge_order(&self) -> Vec<usize> {
        let group_index = self.group_index();
        let mut added = vec![false; self.clips.len()];
        let mut order = Vec::with_capacity(self.clips.len());

        for (i, group) in group_index.iter().enumerate() {
            let members = match group {
                Some(g) => self.groups[*g].clips.clone(),
                None => vec![i],
            };
            for c in members {
                if !added[c] {
                    added[c] = true;
                    order.push(c);
                }
            }
        }
        order
    }

    /// Returns the overlap between two clips, in either order.
    pub fn find_overlap(&self, a: usize, b: usize) -> Option<&Overlap> {
        self.overlaps
            .iter()
            .find(|o| (o.a == a && o.b == b) || (o.a == b && o.b == a))
    }
}

/// Sorts the clips, compares the frames of clips that are near in time, and
/// groups the clips that overlap. Frames are loaded only for clips that have
/// a candidate pair.
///
/// # Errors
///
/// Returns the first error from `load_frames`.
pub fn build<F>(mut clips: Vec<Clip>, mut load_frames: F) -> Result<Timeline, Box<dyn Error>>
where
    F: FnMut(&Clip) -> Result<Vec<Frame>, Box<dyn Error>>,
{
    clips.sort_by(|x, y| {
        x.capture_time
            .cmp(&y.capture_time)
            .then_with(|| x.name.cmp(&y.name))
    });

    let mut frames: HashMap<usize, Vec<Frame>> = HashMap::new();
    let mut overlaps = Vec::new();

    for (a, b) in candidate_pairs(&clips) {
        for i in [a, b] {
            if let Entry::Vacant(entry) = frames.entry(i) {
                entry.insert(load_frames(&clips[i])?);
            }
        }
        if let Some(m) = match_frames(&frames[&a], &frames[&b]) {
            let (a, b, offset) = if m.offset < 0.0 {
                (b, a, -m.offset)
            } else {
                (a, b, m.offset)
            };
            overlaps.push(Overlap {
                a,
                b,
                offset,
                duration: overlap_seconds(clips[a].duration, clips[b].duration, offset),
                frames_matched: m.frames,
                identical_frames: m.identical,
                max_difference: m.max_difference,
                other_offset_matches: m.other_offset_matches,
            });
        }
    }

    let groups = build_groups(&clips, &overlaps);
    Ok(Timeline {
        clips,
        overlaps,
        groups,
    })
}

/// Pairs of clips (by index, in capture order) where the later capture time
/// falls before the earlier clip ends, plus the margin.
fn candidate_pairs(clips: &[Clip]) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    for a in 0..clips.len() {
        let limit = clips[a].duration + CANDIDATE_MARGIN_SECONDS;
        for b in a + 1..clips.len() {
            let gap =
                (clips[b].capture_time - clips[a].capture_time).num_milliseconds() as f64 / 1000.0;
            if gap > limit {
                break;
            }
            pairs.push((a, b));
        }
    }
    pairs
}

/// The offset that the most shared frames agree on, and how well they match.
#[derive(Debug, Clone, PartialEq)]
struct FrameMatch {
    /// Start of `b` minus start of `a`, in seconds.
    offset: f64,
    frames: usize,
    identical: usize,
    max_difference: f64,
    other_offset_matches: usize,
}

#[derive(Default)]
struct Tally {
    frames: usize,
    identical: usize,
    max_difference: f64,
}

/// Finds frames that two clips share. Each frame of `a` votes once for each
/// offset at which it matches a frame of `b`.
fn match_frames(a: &[Frame], b: &[Frame]) -> Option<FrameMatch> {
    let mut tallies: HashMap<i64, Tally> = HashMap::new();

    for x in a {
        let mut best: HashMap<i64, f64> = HashMap::new();
        for y in b {
            let difference = mean_difference(&x.pixels, &y.pixels);
            if difference <= MATCH_THRESHOLD {
                let offset_ms = ((x.time - y.time) * 1000.0).round() as i64;
                let d = best.entry(offset_ms).or_insert(difference);
                *d = d.min(difference);
            }
        }
        for (offset_ms, difference) in best {
            let tally = tallies.entry(offset_ms).or_default();
            tally.frames += 1;
            if difference == 0.0 {
                tally.identical += 1;
            }
            tally.max_difference = tally.max_difference.max(difference);
        }
    }

    let total: usize = tallies.values().map(|t| t.frames).sum();
    tallies
        .into_iter()
        .max_by_key(|(offset_ms, t)| (t.frames, Reverse(offset_ms.abs()), *offset_ms))
        .map(|(offset_ms, t)| FrameMatch {
            offset: offset_ms as f64 / 1000.0,
            frames: t.frames,
            identical: t.identical,
            max_difference: t.max_difference,
            other_offset_matches: total - t.frames,
        })
}

fn overlap_seconds(duration_a: f64, duration_b: f64, offset: f64) -> f64 {
    (duration_a.min(offset + duration_b) - offset.max(0.0)).max(0.0)
}

fn build_groups(clips: &[Clip], overlaps: &[Overlap]) -> Vec<Group> {
    let mut neighbours: HashMap<usize, Vec<(usize, f64)>> = HashMap::new();
    for o in overlaps {
        neighbours.entry(o.a).or_default().push((o.b, o.offset));
        neighbours.entry(o.b).or_default().push((o.a, -o.offset));
    }

    let mut starts: HashMap<usize, f64> = HashMap::new();
    let mut groups = Vec::new();

    // Clips are in capture order, so each group starts from its first
    // captured clip and groups come out in capture order.
    for first in 0..clips.len() {
        if starts.contains_key(&first) || !neighbours.contains_key(&first) {
            continue;
        }

        let mut members = vec![first];
        starts.insert(first, 0.0);
        let mut queue = vec![first];
        while let Some(c) = queue.pop() {
            for &(next, offset) in &neighbours[&c] {
                if !starts.contains_key(&next) {
                    starts.insert(next, starts[&c] + offset);
                    members.push(next);
                    queue.push(next);
                }
            }
        }

        let earliest = members
            .iter()
            .map(|c| starts[c])
            .fold(f64::INFINITY, f64::min);
        members.sort_by(|x, y| starts[x].total_cmp(&starts[y]).then(x.cmp(y)));
        let member_starts: Vec<f64> = members.iter().map(|c| starts[c] - earliest).collect();

        let intervals: Vec<(f64, f64)> = members
            .iter()
            .zip(&member_starts)
            .map(|(&c, &s)| (s, s + clips[c].duration))
            .collect();
        let total: f64 = members.iter().map(|&c| clips[c].duration).sum();

        groups.push(Group {
            span: intervals.iter().map(|&(_, end)| end).fold(0.0, f64::max),
            repeated: total - covered_seconds(&intervals),
            clips: members,
            starts: member_starts,
        });
    }

    groups
}

/// Length of the union of intervals that are sorted by start.
fn covered_seconds(intervals: &[(f64, f64)]) -> f64 {
    let mut covered = 0.0;
    let mut current: Option<(f64, f64)> = None;
    for &(start, end) in intervals {
        current = match current {
            Some((s, e)) if start <= e => Some((s, e.max(end))),
            Some((s, e)) => {
                covered += e - s;
                Some((start, end))
            }
            None => Some((start, end)),
        };
    }
    if let Some((s, e)) = current {
        covered += e - s;
    }
    covered
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "the expected values are exact, so exact comparison is correct"
)]
mod tests {
    use super::*;
    use crate::probe::test_clip as clip;

    /// Frames with one pixel each. Values are 10 apart so that only equal
    /// values match.
    fn frames(start: f64, values: &[u8]) -> Vec<Frame> {
        values
            .iter()
            .enumerate()
            .map(|(i, &v)| Frame {
                time: start + i as f64 * 0.1,
                pixels: vec![v],
            })
            .collect()
    }

    fn build_with(clips: Vec<Clip>, clip_frames: &[(&str, Vec<Frame>)]) -> Timeline {
        let by_name: HashMap<String, Vec<Frame>> = clip_frames
            .iter()
            .map(|&(n, ref f)| (n.to_string(), f.clone()))
            .collect();
        build(clips, |c| Ok(by_name[&c.name].clone())).unwrap()
    }

    fn names(timeline: &Timeline, indexes: &[usize]) -> Vec<String> {
        indexes
            .iter()
            .map(|&i| timeline.clips[i].name.clone())
            .collect()
    }

    #[test]
    fn sorts_by_capture_time_then_name() {
        let t = build_with(
            vec![clip("B", 1, 1.0), clip("C", 0, 1.0), clip("A", 1, 1.0)],
            &[
                ("A", frames(0.0, &[10])),
                ("B", frames(0.0, &[20])),
                ("C", frames(0.0, &[30])),
            ],
        );
        assert_eq!(names(&t, &[0, 1, 2]), ["C", "A", "B"]);
    }

    #[test]
    fn compares_only_clips_inside_the_window() {
        let window = 2 + CANDIDATE_MARGIN_SECONDS as i64;
        let clips = vec![
            clip("A", 0, 2.0),
            clip("B", window, 2.0),
            clip("C", window + 1, 2.0),
        ];
        assert_eq!(candidate_pairs(&clips), [(0, 1), (1, 2)]);
    }

    #[test]
    fn match_frames_finds_the_offset_most_frames_agree_on() {
        let a = frames(0.0, &[10, 20, 30, 40]);
        let b = frames(0.0, &[30, 40, 50]);
        assert_eq!(
            match_frames(&a, &b),
            Some(FrameMatch {
                offset: 0.2,
                frames: 2,
                identical: 2,
                max_difference: 0.0,
                other_offset_matches: 0,
            })
        );
    }

    #[test]
    fn match_frames_counts_near_identical_frames() {
        let a = frames(0.0, &[10, 20, 30, 40]);
        let b = frames(0.0, &[31, 40, 50]);
        let m = match_frames(&a, &b).unwrap();
        assert_eq!((m.frames, m.identical, m.max_difference), (2, 1, 1.0));
    }

    #[test]
    fn match_frames_counts_matches_at_other_offsets() {
        // A still scene: every frame matches every other frame.
        let m = match_frames(&frames(0.0, &[10, 10, 10]), &frames(0.0, &[10, 10])).unwrap();
        assert_eq!((m.offset, m.frames, m.other_offset_matches), (0.0, 2, 4));
    }

    fn overlap(frames: usize, identical: usize, other: usize) -> Overlap {
        Overlap {
            a: 0,
            b: 1,
            offset: 0.5,
            duration: 1.0,
            frames_matched: frames,
            identical_frames: identical,
            max_difference: if identical == frames { 0.0 } else { 0.5 },
            other_offset_matches: other,
        }
    }

    #[test]
    fn strength_and_weak_flag() {
        assert_eq!(overlap(5, 5, 0).strength(), Strength::Identical);
        assert!(!overlap(5, 5, 0).is_weak());
        assert_eq!(overlap(5, 3, 0).strength(), Strength::NearIdentical);
        assert!(overlap(5, 3, 0).is_weak());
        assert_eq!(overlap(5, 5, 2).strength(), Strength::OffsetUnclear);
        assert!(overlap(1, 1, 0).is_weak());
    }

    #[test]
    fn match_frames_without_shared_frames_is_none() {
        assert_eq!(match_frames(&frames(0.0, &[10]), &frames(0.0, &[20])), None);
    }

    #[test]
    fn overlap_seconds_covers_both_directions() {
        assert!((overlap_seconds(2.133, 2.333, 0.6) - 1.533).abs() < 1e-9);
        assert!((overlap_seconds(2.0, 2.0, -0.5) - 1.5).abs() < 1e-9);
        assert_eq!(overlap_seconds(1.0, 1.0, 2.0), 0.0);
    }

    #[test]
    fn group_uses_measured_order_not_capture_order() {
        // C is captured after B, but its frames show that it starts first.
        let t = build_with(
            vec![clip("A", 0, 0.4), clip("B", 1, 0.4), clip("C", 2, 0.4)],
            &[
                ("A", frames(0.0, &[10, 20, 30, 40])),
                ("B", frames(0.0, &[30, 40, 50, 60])),
                ("C", frames(0.0, &[20, 30, 40, 50])),
            ],
        );

        assert_eq!(t.groups.len(), 1);
        let group = &t.groups[0];
        assert_eq!(names(&t, &group.clips), ["A", "C", "B"]);
        assert_eq!(group.starts, [0.0, 0.1, 0.2]);
        assert!((group.span - 0.6).abs() < 1e-9);
        assert!((group.repeated - 0.6).abs() < 1e-9);
        assert_eq!(names(&t, &t.merge_order()), ["A", "C", "B"]);
    }

    #[test]
    fn clips_without_overlaps_stay_in_capture_order() {
        let t = build_with(
            vec![clip("A", 0, 1.0), clip("B", 1, 1.0), clip("C", 30, 1.0)],
            &[
                ("A", frames(0.0, &[10])),
                ("B", frames(0.0, &[20])),
                ("C", frames(0.0, &[30])),
            ],
        );
        assert_eq!(t.groups, []);
        assert_eq!(names(&t, &t.merge_order()), ["A", "B", "C"]);
    }

    #[test]
    fn frames_load_only_for_candidate_clips() {
        let mut loaded = Vec::new();
        build(vec![clip("A", 0, 1.0), clip("B", 60, 1.0)], |c| {
            loaded.push(c.name.clone());
            Ok(Vec::new())
        })
        .unwrap();
        assert_eq!(loaded, Vec::<String>::new());
    }

    #[test]
    fn covered_seconds_merges_overlapping_intervals() {
        assert_eq!(covered_seconds(&[(0.0, 2.0), (1.0, 3.0), (5.0, 6.0)]), 4.0);
    }
}
