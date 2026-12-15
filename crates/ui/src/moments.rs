//! Arranges the clips in moments, with a place for each clip.

use chrono::{DateTime, FixedOffset};
use live_photo_merger_core::timeline::{Overlap, Strength, Timeline};

/// Clips that overlap, or one clip that overlaps nothing.
///
/// A moment has one column for each instant at which a clip has a frame. The
/// frames that two clips share are in the same column.
#[derive(Debug, PartialEq)]
pub struct Moment {
    /// Time of each column, in seconds from the start of the moment.
    pub instants: Vec<f64>,
    pub clips: Vec<PlacedClip>,
    pub capture_time: DateTime<FixedOffset>,
    /// In seconds.
    pub duration: f64,
    /// Seconds since the end of the moment before.
    pub gap: f64,
}

impl Moment {
    /// Returns the number of rows that the clips use.
    pub fn rows(&self) -> usize {
        self.clips
            .iter()
            .map(|clip| clip.row + 1)
            .max()
            .unwrap_or(1)
    }
}

#[derive(Debug, PartialEq)]
pub struct PlacedClip {
    /// Index into [`Timeline::clips`].
    pub clip: usize,
    /// Column of each frame.
    pub columns: Vec<usize>,
    /// Row number. Clips in one row do not overlap.
    pub row: usize,
    /// The columns before this one are also in earlier clips. At least
    /// [`PlacedClip::first`].
    pub repeat_end: usize,
    /// Why the place of the clip is doubtful, if it is.
    pub doubt: Option<&'static str>,
    /// What the user said about a doubtful place.
    pub answer: Option<Answer>,
    /// The first column that the video has. The columns before it are dimmed.
    pub new_from: usize,
}

/// The user's answer to a check by eye.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The repeated part is the same footage as the earlier clip.
    Same,
    /// The overlap is not real, so the video keeps all of the clip.
    NotSame,
}

impl PlacedClip {
    pub fn first(&self) -> usize {
        self.columns[0]
    }

    /// Returns the column after the last one.
    pub fn end(&self) -> usize {
        self.columns[self.columns.len() - 1] + 1
    }

    pub fn contains(&self, column: usize) -> bool {
        (self.first()..self.end()).contains(&column)
    }

    /// Returns the frame that the clip shows at a column: the frame of the
    /// column, or the one before it if the clip has no frame there.
    pub fn frame_at(&self, column: usize) -> usize {
        self.columns
            .partition_point(|&c| c <= column)
            .saturating_sub(1)
    }

    /// Returns true if the column is in footage that has a doubtful match.
    pub fn is_doubtful_at(&self, column: usize) -> bool {
        self.doubt.is_some() && self.contains(column) && column < self.repeat_end
    }

    /// Returns the column of a frame, or the end if the frame is `None`.
    fn column_of(&self, frame: Option<usize>) -> usize {
        frame
            .and_then(|frame| self.columns.get(frame).copied())
            .unwrap_or(self.end())
    }
}

/// Sets the first column that the video has, of each clip. `first_new` is as
/// in [`arrange`].
pub fn set_new_from(moments: &mut [Moment], first_new: &[Option<usize>]) {
    for clip in moments.iter_mut().flat_map(|moment| &mut moment.clips) {
        clip.new_from = clip.column_of(first_new[clip.clip]);
    }
}

/// Returns the moments in merge order. `times` has the frame times of each
/// clip, by clip index. `first_new` has the index into `times` of the first
/// frame of each clip that the video has, or `None` if the video has none.
pub fn arrange(timeline: &Timeline, times: &[&[f64]], first_new: &[Option<usize>]) -> Vec<Moment> {
    let group_index = timeline.group_index();
    let mut moments: Vec<Moment> = Vec::new();
    for clip in timeline.merge_order() {
        let mut moment = match group_index[clip].map(|g| &timeline.groups[g]) {
            // The first clip of a group adds the whole group.
            Some(group) if group.clips[0] != clip => continue,
            Some(group) => place(timeline, times, first_new, &group.clips, &group.starts),
            None => place(timeline, times, first_new, &[clip], &[0.0]),
        };
        if let Some(previous) = moments.last() {
            let between = moment.capture_time - previous.capture_time;
            moment.gap = between.num_milliseconds() as f64 / 1000.0 - previous.duration;
        }
        moments.push(moment);
    }
    moments
}

fn place(
    timeline: &Timeline,
    times: &[&[f64]],
    first_new: &[Option<usize>],
    clips: &[usize],
    starts: &[f64],
) -> Moment {
    let frames: Vec<Vec<f64>> = clips
        .iter()
        .zip(starts)
        .map(|(&clip, &start)| times[clip].iter().map(|time| start + time).collect())
        .collect();
    let instants = merge_instants(&frames);

    let mut row_ends: Vec<usize> = Vec::new();
    let mut placed = Vec::new();
    for (i, (&clip, frames)) in clips.iter().zip(&frames).enumerate() {
        let columns: Vec<usize> = frames
            .iter()
            .map(|&time| nearest(&instants, time))
            .collect();
        let mut clip = PlacedClip {
            clip,
            columns,
            row: 0,
            repeat_end: 0,
            doubt: doubt(timeline, clip, &clips[..i]),
            answer: None,
            new_from: 0,
        };
        clip.repeat_end = clip.column_of(first_new[clip.clip]);
        clip.new_from = clip.repeat_end;
        clip.row = row_ends
            .iter()
            .position(|&row_end| row_end <= clip.first())
            .unwrap_or_else(|| {
                row_ends.push(0);
                row_ends.len() - 1
            });
        row_ends[clip.row] = clip.end();
        placed.push(clip);
    }

    let ends = clips.iter().zip(starts);
    Moment {
        instants,
        clips: placed,
        capture_time: timeline.clips[clips[0]].capture_time,
        duration: ends
            .map(|(&clip, start)| start + timeline.clips[clip].duration)
            .fold(0.0, f64::max),
        gap: 0.0,
    }
}

/// Returns the distinct times of the frames, in order.
///
/// The times of a shared frame can differ by some milliseconds between clips,
/// because the offsets are rounded. Frames of one clip are always distinct.
fn merge_instants(frames: &[Vec<f64>]) -> Vec<f64> {
    const MAX_ROUNDING: f64 = 0.01;
    let steps = frames
        .iter()
        .flat_map(|f| f.windows(2).map(|w| w[1] - w[0]));
    let tolerance = steps.fold(f64::INFINITY, f64::min) * 0.4;
    let tolerance = tolerance.min(MAX_ROUNDING);

    let mut times: Vec<f64> = frames.iter().flatten().copied().collect();
    times.sort_by(f64::total_cmp);
    times.dedup_by(|next, kept| *next - *kept <= tolerance);
    times
}

fn nearest(instants: &[f64], time: f64) -> usize {
    let after = instants.partition_point(|&instant| instant < time);
    let before = after.saturating_sub(1);
    let distance = |i: usize| instants.get(i).map_or(f64::INFINITY, |t| (t - time).abs());
    if distance(after) < distance(before) {
        after
    } else {
        before
    }
}

/// Returns why the place of a clip is doubtful. One sure overlap with an
/// earlier clip is enough to place it.
fn doubt(timeline: &Timeline, clip: usize, earlier: &[usize]) -> Option<&'static str> {
    let overlaps: Vec<&Overlap> = earlier
        .iter()
        .filter_map(|&e| timeline.find_overlap(e, clip))
        .collect();
    if overlaps.iter().any(|overlap| !overlap.is_weak()) {
        return None;
    }
    let best = overlaps.iter().max_by_key(|o| o.frames_matched)?;
    Some(match best.strength() {
        Strength::OffsetUnclear => "the frames also match at other positions",
        _ if best.frames_matched == 1 => "only one frame matches",
        _ => "the shared frames differ a little",
    })
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "the expected values are exact, so exact comparison is correct"
)]
mod tests {
    use super::*;
    use live_photo_merger_core::frames::Frame;
    use live_photo_merger_core::merge;
    use live_photo_merger_core::probe::test_clip;
    use live_photo_merger_core::timeline::build;

    /// Makes one frame for each second. Frames with the same value match.
    fn frames(values: &[u8]) -> Vec<Frame> {
        let frame = |(i, &value): (usize, &u8)| Frame {
            time: i as f64,
            pixels: vec![value; 4],
        };
        values.iter().enumerate().map(frame).collect()
    }

    /// Builds moments from clips with a name, a capture second, and frames.
    fn moments(clips: &[(&str, i64, &[u8])]) -> Vec<Moment> {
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
        let mut first_new = vec![None; times.len()];
        for part in merge::plan(&timeline, &times, &[]) {
            first_new[part.clip] = Some(part.first_frame);
        }
        arrange(&timeline, &times, &first_new)
    }

    #[test]
    fn shared_frames_are_in_the_same_column() {
        let moments = moments(&[
            ("A", 0, &[10, 20, 30, 40]),
            ("B", 2, &[30, 40, 50, 60]),
            ("C", 4, &[50, 60, 70, 80]),
        ]);

        assert_eq!(moments.len(), 1);
        assert_eq!(moments[0].duration, 8.0);
        assert_eq!(moments[0].instants.len(), 8);
        let clips = moments[0].clips.iter();
        let places: Vec<_> = clips
            .map(|c| (c.columns.clone(), c.row, c.repeat_end, c.doubt))
            .collect();
        // C starts when A ends, so it can use the row of A.
        let expected = [
            (vec![0, 1, 2, 3], 0, 0, None),
            (vec![2, 3, 4, 5], 1, 4, None),
            (vec![4, 5, 6, 7], 0, 6, None),
        ];
        assert_eq!(places, expected);
    }

    #[test]
    fn a_clip_that_overlaps_nothing_is_its_own_moment() {
        let moments = moments(&[("A", 0, &[10, 20]), ("B", 60, &[30, 40])]);

        assert_eq!(moments.len(), 2);
        assert_eq!(moments[1].gap, 58.0);
        let clip = &moments[1].clips[0];
        assert_eq!((clip.first(), clip.repeat_end, clip.end()), (0, 0, 2));
    }

    #[test]
    fn rounded_times_merge_but_other_frames_do_not() {
        let a = vec![0.0, 0.033, 0.1];
        let b = vec![0.034, 0.101, 0.167];
        let instants = merge_instants(&[a, b.clone()]);
        assert_eq!(instants, [0.0, 0.033, 0.1, 0.167]);
        let columns: Vec<_> = b.iter().map(|&t| nearest(&instants, t)).collect();
        assert_eq!(columns, [1, 2, 3]);

        // Frames that do not line up get their own columns.
        let instants = merge_instants(&[vec![0.0, 0.1], vec![0.05, 0.15]]);
        assert_eq!(instants, [0.0, 0.05, 0.1, 0.15]);
    }

    #[test]
    fn a_column_without_a_frame_shows_the_frame_before() {
        let clip = PlacedClip {
            clip: 0,
            columns: vec![2, 4, 5],
            row: 0,
            repeat_end: 2,
            doubt: None,
            answer: None,
            new_from: 2,
        };
        let frames: Vec<_> = (2..6).map(|column| clip.frame_at(column)).collect();
        assert_eq!(frames, [0, 0, 1, 2]);
    }

    #[test]
    fn one_matching_frame_is_doubtful() {
        let mut moments = moments(&[("A", 0, &[10, 20, 30]), ("B", 2, &[30, 40, 50])]);

        let b = &moments[0].clips[1];
        assert_eq!(b.doubt, Some("only one frame matches"));
        assert!(b.is_doubtful_at(2));
        assert!(!b.is_doubtful_at(3));
        assert_eq!(b.new_from, 3);

        set_new_from(&mut moments, &[Some(0), Some(0)]);
        assert_eq!(moments[0].clips[1].new_from, 2);
        set_new_from(&mut moments, &[Some(0), None]);
        assert_eq!(moments[0].clips[1].new_from, 5);
    }

    #[test]
    fn a_sure_overlap_removes_the_doubt_of_a_weak_one() {
        let moments = moments(&[
            ("A", 0, &[10, 20, 30]),
            ("B", 1, &[20, 30, 40]),
            ("C", 2, &[30, 40, 50]),
        ]);

        // C shares one frame with A, and two with B.
        assert_eq!(moments[0].clips[2].doubt, None);
    }
}
