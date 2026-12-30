//! Shows all clips on one timeline, with one column for each frame, and a
//! preview of the frames at the playhead.

use crate::loader::{Library, Strip};
use crate::moments::{self, Answer, Moment, PlacedClip};
use crate::stills::{Still, Stills};
use eframe::egui::scroll_area::{DragScroll, ScrollSource};
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    pos2, vec2, Align2, Button, CentralPanel, Color32, Context, CursorIcon, FontId, Frame, Key,
    Painter, Panel, Pos2, Rangef, Rect, Response, RichText, ScrollArea, Sense, Shape, Sides,
    Slider, Stroke, StrokeKind, TextStyle, TextWrapMode, Ui, Vec2,
};
use live_photo_merger_core::merge::{self, Part};
use live_photo_merger_core::probe::Skipped;
use live_photo_merger_core::timeline::Timeline;

const BACKGROUND: Color32 = Color32::from_rgb(23, 25, 28);
const NAME_BACKGROUND: Color32 = Color32::from_rgb(43, 48, 54);
const TEXT: Color32 = Color32::from_rgb(232, 234, 237);
const SOFT_TEXT: Color32 = Color32::from_rgb(169, 176, 184);
const OVERVIEW_CLIP: Color32 = Color32::from_rgb(79, 127, 155);
const CHECK: Color32 = Color32::from_rgb(240, 170, 60);
const CHECKED: Color32 = Color32::from_rgb(138, 146, 155);
/// Covers repeated footage, so that new footage stands out.
const DIM: Color32 = Color32::from_black_alpha(120);

const TITLE_HEIGHT: f32 = 26.0;
const RULER_HEIGHT: f32 = 24.0;
const NAME_HEIGHT: f32 = 18.0;
const ROW_GAP: f32 = 5.0;
const MIN_PICTURE_HEIGHT: f32 = 24.0;
const MAX_PICTURE_HEIGHT: f32 = 120.0;
const OVERVIEW_HEIGHT: f32 = 36.0;

const MARGIN: f32 = 16.0;
const SHORT_GAP: f32 = 22.0;
const LONG_GAP: f32 = 84.0;
/// Gaps of at least this many seconds have a label.
const LONG_GAP_SECONDS: f64 = 60.0;
/// Leaves space for the capture time of a short clip.
const MIN_MOMENT_WIDTH: f32 = 66.0;

const MIN_COLUMN_WIDTH: f32 = 1.5;
const FIRST_COLUMN_WIDTH: f32 = 14.0;

pub struct TimelineView {
    timeline: Timeline,
    /// Time of every frame of each clip, by clip index.
    times: Vec<Vec<f64>>,
    strips: Vec<Strip>,
    skipped: Vec<Skipped>,
    moments: Vec<Moment>,
    stills: Stills,
    /// The places to check by eye.
    checks: Vec<Check>,
    current_check: Option<usize>,
    playhead: Place,
    column_width: f32,
    /// Shows the pictures next to each other, one for each frame.
    max_column_width: f32,
    /// Pixels of the timeline to the left of the window.
    scroll: f32,
    /// Width of the timeline on the screen, from the last frame.
    width: f32,
    scroll_to_playhead: bool,
    /// The playhead and the preview size for which the preview was centered. If
    /// one of them changes, the preview centers again.
    preview_centered: Option<(Place, Vec2)>,
}

/// A frame column in a moment.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    moment: usize,
    column: usize,
}

/// A clip whose place the user can check by eye.
#[derive(Debug, Clone, Copy)]
struct Check {
    /// The middle of the doubtful part.
    place: Place,
    /// Index into the clips of the moment.
    clip: usize,
}

impl TimelineView {
    pub fn new(ctx: &Context, library: Library) -> Self {
        let times: Vec<&[f64]> = library.strips.iter().map(|s| s.times.as_slice()).collect();
        let all_times: Vec<&[f64]> = library.times.iter().map(Vec::as_slice).collect();
        let parts = merge::plan(&library.timeline, &all_times, &[]);
        let first_new = first_new(&parts, &library.strips);
        let moments = moments::arrange(&library.timeline, &times, &first_new);
        let times = times.into_iter().map(<[f64]>::to_vec);
        let stills = library.timeline.clips.iter().cloned().zip(times).collect();
        let aspects = library.strips.iter().map(Strip::aspect);
        let max_aspect = aspects.fold(0.0, f32::max);
        let checks = moments.iter().enumerate().flat_map(|(moment, m)| {
            let doubtful = m.clips.iter().enumerate();
            let doubtful = doubtful.filter(|(_, clip)| clip.doubt.is_some());
            doubtful.map(move |(index, clip)| Check {
                place: Place {
                    moment,
                    column: usize::midpoint(clip.first(), clip.repeat_end),
                },
                clip: index,
            })
        });
        Self {
            checks: checks.collect(),
            stills: Stills::new(ctx.clone(), stills),
            timeline: library.timeline,
            times: library.times,
            strips: library.strips,
            skipped: library.skipped,
            moments,
            current_check: None,
            playhead: Place {
                moment: 0,
                column: 0,
            },
            column_width: FIRST_COLUMN_WIDTH,
            max_column_width: max_aspect * MAX_PICTURE_HEIGHT,
            scroll: 0.0,
            width: 0.0,
            scroll_to_playhead: false,
            preview_centered: None,
        }
    }

    /// Returns the parts of the video, with the user's answers.
    pub fn video(&self) -> Vec<Part> {
        let times: Vec<&[f64]> = self.times.iter().map(Vec::as_slice).collect();
        let keep_whole: Vec<usize> = self
            .moments
            .iter()
            .flat_map(|moment| &moment.clips)
            .filter(|clip| clip.answer == Some(Answer::NotSame))
            .map(|clip| clip.clip)
            .collect();
        merge::plan(&self.timeline, &times, &keep_whole)
    }

    /// Returns the number of checks that the user has not answered.
    pub fn unanswered(&self) -> usize {
        let answer = |check: &&Check| self.moments[check.place.moment].clips[check.clip].answer;
        self.checks
            .iter()
            .filter(|check| answer(check).is_none())
            .count()
    }

    /// Returns the number of checks that the user has answered.
    pub fn answered(&self) -> usize {
        self.checks.len() - self.unanswered()
    }

    /// Adds a row with the buttons that go to the checks and how many are not
    /// checked, if there are checks, and then the number of clips. The header
    /// above has no space for these in a narrow window.
    pub fn show_status(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        // The buttons come first, so that they stay in place when the text
        // changes. The row wraps, because a narrow window cannot hold all of
        // it on one line. Each text moves to the next line as a whole, so
        // that no phrase breaks.
        ui.horizontal_wrapped(|ui| {
            ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
            self.show_checks(ui);
            self.show_summary(ui);
        });
    }

    fn show_checks(&mut self, ui: &mut Ui) {
        let total = self.checks.len();
        if total == 0 {
            return;
        }
        if button(ui, "Previous", "Go to the previous check (P)") {
            self.go_to_check(false);
        }
        if button(ui, "Next", "Go to the next check (N)") {
            self.go_to_check(true);
        }
        let at = match self.current_check {
            Some(i) => format!("Check {} of {total}, ", i + 1),
            None => String::new(),
        };
        let (text, color) = match self.unanswered() {
            0 => (format!("{at}all checked"), SOFT_TEXT),
            open => (format!("{at}{open} not checked"), CHECK),
        };
        ui.colored_label(color, text)
            .on_hover_text("Overlaps that the app is not sure about");
        ui.separator();
    }

    fn show_summary(&self, ui: &mut Ui) {
        let overlapping = self.moments.iter().filter(|m| m.clips.len() > 1).count();
        ui.label(format!(
            "{}, {} with overlaps",
            count(self.timeline.clips.len(), "clip"),
            count(overlapping, "moment"),
        ));
        if !self.skipped.is_empty() {
            let text = format!("{} not read", count(self.skipped.len(), "file"));
            ui.menu_button(RichText::new(text).color(CHECK), |ui| {
                for skipped in &self.skipped {
                    ui.label(format!("{}: {}", skipped.file, skipped.reason));
                }
            });
        }
    }

    fn go_to_check(&mut self, next: bool) {
        let total = self.checks.len();
        if total == 0 {
            return;
        }
        let i = match self.current_check {
            None if next => 0,
            Some(i) if next => (i + 1) % total,
            current => (current.unwrap_or(0) + total - 1) % total,
        };
        self.current_check = Some(i);
        self.playhead = self.checks[i].place;
        self.scroll_to_playhead = true;
    }

    pub fn show(&mut self, ui: &mut Ui) {
        self.move_with_keys(ui);

        let frame = Frame::side_top_panel(ui.style()).inner_margin(10);
        Panel::bottom("tools")
            .frame(frame)
            .show(ui, |ui| self.show_tools(ui));

        let height = ui.available_height();
        Panel::bottom("timeline")
            .frame(Frame::new().fill(BACKGROUND))
            .resizable(true)
            .default_size(height * 0.5)
            .size_range(150.0..=(height - 140.0).max(150.0))
            .show(ui, |ui| self.show_timeline(ui));

        Panel::bottom("overview")
            .frame(Frame::new().fill(BACKGROUND))
            .exact_size(OVERVIEW_HEIGHT)
            .show(ui, |ui| self.show_overview(ui));

        CentralPanel::default()
            .frame(Frame::new().fill(BACKGROUND).inner_margin(10))
            .show(ui, |ui| self.show_preview(ui));
    }

    fn show_tools(&mut self, ui: &mut Ui) {
        let has_checks = !self.checks.is_empty();
        let legend = |ui: &mut Ui| {
            let key = |ui: &mut Ui, fill: Color32, stroke: Color32, text: &str| {
                const SWATCH: Vec2 = vec2(22.0, 12.0);
                const GAP: f32 = 6.0;
                let color = ui.visuals().text_color();
                let font = TextStyle::Body.resolve(ui.style());
                let galley = ui.painter().layout_no_wrap(text.into(), font, color);
                // One space for the key and its text, so that they stay
                // together when the legend wraps.
                let width = SWATCH.x + GAP + galley.size().x + 2.0 * GAP;
                let size = vec2(width, ui.spacing().interact_size.y);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let swatch = Rect::from_min_size(
                    pos2(rect.left(), rect.center().y - SWATCH.y / 2.0),
                    SWATCH,
                );
                let stroke = Stroke::new(2.0, stroke);
                ui.painter()
                    .rect(swatch, 2.0, fill, stroke, StrokeKind::Inside);
                let at = pos2(
                    swatch.right() + GAP,
                    rect.center().y - galley.size().y / 2.0,
                );
                ui.painter().galley(at, galley, color);
            };
            // The repeat key has at least 3:1 contrast with the panel, so that
            // it is easy to see (WCAG 1.4.11).
            let (new, repeat) = (Color32::from_gray(190), Color32::from_gray(110));
            ui.horizontal_wrapped(|ui| {
                key(ui, new, new, "New footage");
                key(ui, repeat, repeat, "Repeat of an earlier clip");
                if has_checks {
                    key(ui, Color32::TRANSPARENT, CHECK, "Check by eye");
                    key(ui, Color32::TRANSPARENT, CHECKED, "Checked");
                }
            });
        };
        // The zoom keeps its size in a narrow window, and the legend wraps.
        Sides::new().shrink_left().show(ui, legend, |ui| {
            if button(ui, "Fit this moment", "Zoom to show all of this moment") {
                self.fit_moment();
            }
            let mut width = self.column_width;
            let slider = Slider::new(&mut width, MIN_COLUMN_WIDTH..=self.max_column_width)
                .logarithmic(true)
                .show_value(false);
            let slider = ui.add(slider);
            if slider.drag_stopped() {
                slider.surrender_focus();
            }
            if slider.changed() {
                let x = self.x(self.playhead) - self.scroll;
                let visible = (0.0..=self.width).contains(&x);
                self.zoom(width, if visible { x } else { self.width / 2.0 });
            }
            let label = ui.label("Zoom").on_hover_text("Ctrl + mouse wheel");
            // So that a screen reader can name the slider.
            slider.labelled_by(label.id);
        });
    }

    fn move_with_keys(&mut self, ui: &Ui) {
        if ui.memory(|memory| memory.focused().is_some()) {
            return;
        }
        let pressed = |key| ui.input(|i| i.key_pressed(key));
        if pressed(Key::N) || pressed(Key::P) {
            self.go_to_check(pressed(Key::N));
            return;
        }
        let frames = if ui.input(|i| i.modifiers.shift) {
            10
        } else {
            1
        };
        let last = self.moments.len() - 1;
        self.playhead = if pressed(Key::ArrowRight) {
            (0..frames).fold(self.playhead, |place, _| self.step(place, true))
        } else if pressed(Key::ArrowLeft) {
            (0..frames).fold(self.playhead, |place, _| self.step(place, false))
        } else if pressed(Key::Home) {
            Place {
                moment: 0,
                column: 0,
            }
        } else if pressed(Key::End) {
            Place {
                moment: last,
                column: self.moments[last].instants.len() - 1,
            }
        } else {
            return;
        };
        let x = self.x(self.playhead) - self.scroll;
        if !(40.0..self.width - 40.0).contains(&x) {
            self.scroll_to_playhead = true;
        }
    }

    /// Returns the next or previous column, or `place` at the end.
    fn step(&self, place: Place, forward: bool) -> Place {
        let Place { moment, column } = place;
        let last = |moment: usize| self.moments[moment].instants.len() - 1;
        if forward && column < last(moment) {
            Place {
                moment,
                column: column + 1,
            }
        } else if forward && moment + 1 < self.moments.len() {
            Place {
                moment: moment + 1,
                column: 0,
            }
        } else if !forward && column > 0 {
            Place {
                moment,
                column: column - 1,
            }
        } else if !forward && moment > 0 {
            Place {
                moment: moment - 1,
                column: last(moment - 1),
            }
        } else {
            place
        }
    }

    /// Returns the left edge of each moment, and then the full width.
    fn edges(&self) -> Vec<f32> {
        let mut x = MARGIN;
        let mut edges = Vec::with_capacity(self.moments.len() + 1);
        for (i, moment) in self.moments.iter().enumerate() {
            if i > 0 {
                let long = moment.gap >= LONG_GAP_SECONDS;
                x += if long { LONG_GAP } else { SHORT_GAP };
            }
            edges.push(x);
            x += self.width_of(moment).max(MIN_MOMENT_WIDTH);
        }
        edges.push(x + MARGIN);
        edges
    }

    fn width_of(&self, moment: &Moment) -> f32 {
        moment.instants.len() as f32 * self.column_width
    }

    /// Returns the left edge of a column.
    fn x(&self, place: Place) -> f32 {
        self.edges()[place.moment] + place.column as f32 * self.column_width
    }

    /// Returns the column nearest to `x`, in pixels from the start of the
    /// timeline.
    fn place_at(&self, x: f32) -> Place {
        let edges = self.edges();
        // The boundary between two moments is in the middle of the gap.
        let moment = (1..self.moments.len())
            .take_while(|&i| {
                let previous = &self.moments[i - 1];
                let end = edges[i - 1] + self.width_of(previous).max(MIN_MOMENT_WIDTH);
                f32::midpoint(end, edges[i]) <= x
            })
            .count();
        let columns = ((x - edges[moment]) / self.column_width).max(0.0);
        #[allow(clippy::cast_sign_loss, reason = "the value is not negative")]
        let column = (columns as usize).min(self.moments[moment].instants.len() - 1);
        Place { moment, column }
    }

    /// Changes the width of the columns, and keeps the column at `x` on the
    /// screen.
    fn zoom(&mut self, column_width: f32, x: f32) {
        let place = self.place_at(self.scroll + x);
        let inside = (self.scroll + x - self.x(place)) / self.column_width;
        self.column_width = column_width.clamp(MIN_COLUMN_WIDTH, self.max_column_width);
        self.scroll = self.x(place) + inside * self.column_width - x;
    }

    fn fit_moment(&mut self) {
        let Place { moment, .. } = self.playhead;
        let columns = self.moments[moment].instants.len() as f32;
        self.column_width =
            ((self.width - 4.0 * MARGIN) / columns).clamp(MIN_COLUMN_WIDTH, self.max_column_width);
        let middle = self.edges()[moment] + self.width_of(&self.moments[moment]) / 2.0;
        self.scroll = middle - self.width / 2.0;
    }

    /// Returns the number of rows in the moment that has the most.
    fn rows(&self) -> usize {
        self.moments.iter().map(Moment::rows).max().unwrap_or(1)
    }

    /// Returns the height of the pictures of a moment. `space` is the height
    /// for all its rows.
    fn picture_height(&self, moment: &Moment, space: f32) -> f32 {
        // A burst has many rows, so a shared height would make all clips small.
        let to_fit_rows = space / moment.rows() as f32 - NAME_HEIGHT - ROW_GAP;
        let to_fill_column = self.column_width / self.aspect(moment);
        to_fit_rows
            .max(to_fill_column)
            .clamp(MIN_PICTURE_HEIGHT, MAX_PICTURE_HEIGHT)
    }

    /// Returns the aspect of the widest clip.
    fn aspect(&self, moment: &Moment) -> f32 {
        let aspects = moment.clips.iter().map(|c| self.strips[c.clip].aspect());
        aspects.fold(0.0, f32::max)
    }

    fn show_timeline(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        self.width = ui.available_width();
        if std::mem::take(&mut self.scroll_to_playhead) {
            self.scroll = self.x(self.playhead) - self.width / 2.0;
        }

        let size = vec2(self.width, TITLE_HEIGHT + RULER_HEIGHT);
        let (header, header_painter) = ui.allocate_painter(size, Sense::click_and_drag());
        let header = header.on_hover_text(
            "Click or drag to move the playhead.\n\
             ← →: one frame. Shift + ← →: 10 frames.\n\
             Home, End: the start or the end.",
        );
        self.use_mouse(ui, &header);

        let space = ui.available_height();
        let rows_height = |i: usize| {
            let moment = &self.moments[i];
            let row = self.picture_height(moment, space) + NAME_HEIGHT + ROW_GAP;
            moment.rows() as f32 * row
        };
        let height = self
            .visible_moments()
            .map(rows_height)
            .fold(space, f32::max);

        // The wheel moves along the timeline, so only the bar scrolls the rows.
        ScrollArea::vertical()
            .scroll_source(ScrollSource::SCROLL_BAR)
            .auto_shrink(false)
            .show(ui, |ui| {
                let size = vec2(self.width, height);
                let (rows, painter) = ui.allocate_painter(size, Sense::click_and_drag());
                self.use_mouse(ui, &rows);

                let edges = self.edges();
                let full_width = edges[self.moments.len()];
                self.scroll = self.scroll.min(full_width - self.width).max(0.0);
                let left = rows.rect.left() - self.scroll;
                for i in self.visible_moments() {
                    let x = left + edges[i];
                    self.paint_title(&header_painter, i, pos2(x, header.rect.top()));
                    let ruler = pos2(x, header.rect.top() + TITLE_HEIGHT);
                    self.paint_ruler(&header_painter, &self.moments[i], ruler);
                    self.paint_rows(&painter, i, pos2(x, rows.rect.top()), space);
                }

                let x = left + self.x(self.playhead);
                let column = Rangef::new(x, x + self.column_width);
                paint_playhead(&header_painter, &painter, column);
            });
    }

    /// Returns the moments that are in view, or whose gap is.
    fn visible_moments(&self) -> std::ops::Range<usize> {
        let edges = self.edges();
        let moments = self.moments.len();
        let first = edges[1..=moments].partition_point(|&end| end < self.scroll);
        let end = edges[..moments].partition_point(|&x| x - LONG_GAP <= self.scroll + self.width);
        first.min(end)..end
    }

    fn use_mouse(&mut self, ui: &Ui, response: &Response) {
        let left = response.rect.left();
        if let Some(pointer) = response.interact_pointer_pos() {
            self.playhead = self.place_at(self.scroll + pointer.x - left);
        }
        if let Some(pointer) = response.hover_pos() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta()));
            self.scroll -= scroll.x + scroll.y;
            if (zoom - 1.0).abs() > f32::EPSILON {
                self.zoom(self.column_width * zoom, pointer.x - left);
            }
        }
    }

    fn paint_rows(&self, painter: &Painter, index: usize, corner: Pos2, space: f32) {
        let moment = &self.moments[index];
        if index > 0 && moment.gap >= LONG_GAP_SECONDS {
            painter.text(
                corner + vec2(-LONG_GAP / 2.0, 16.0),
                Align2::CENTER_TOP,
                gap_text(moment.gap),
                FontId::proportional(12.0),
                SOFT_TEXT,
            );
        }

        let height = self.picture_height(moment, space);
        // Below full zoom, a picture covers several columns.
        let picture_width = self.aspect(moment) * height;
        #[allow(clippy::cast_sign_loss, reason = "widths are not negative")]
        let columns_per_picture = ((picture_width / self.column_width) as usize).max(1);
        for clip in &moment.clips {
            let top = clip.row as f32 * (height + NAME_HEIGHT + ROW_GAP) + NAME_HEIGHT;
            let pictures = Rect::from_min_size(
                corner + vec2(clip.first() as f32 * self.column_width, top),
                vec2(
                    (clip.end() - clip.first()) as f32 * self.column_width,
                    height,
                ),
            );
            self.paint_clip(painter, clip, pictures, corner.x, columns_per_picture);
        }
    }

    fn paint_title(&self, painter: &Painter, index: usize, corner: Pos2) {
        let moment = &self.moments[index];
        let width = self.width_of(moment);
        let time = moment.capture_time;
        let previous = index.checked_sub(1).map(|i| self.moments[i].capture_time);
        let new_day = previous.is_none_or(|p| p.date_naive() != time.date_naive());

        let mut text = time.format("%H:%M:%S").to_string();
        if moment.clips.len() > 1 {
            let clips = count(moment.clips.len(), "clip");
            text = format!("{text}   {clips}, {:.1} s", moment.duration);
        }
        if new_day && width > 160.0 {
            text = format!("{}  {text}", time.format("%Y-%m-%d"));
        }
        let selected = index == self.playhead.moment;
        let color = if selected { TEXT } else { SOFT_TEXT };
        let galley = painter.layout_no_wrap(text, FontId::proportional(13.0), color);
        // The title stays in view while a part of the moment is in view.
        let last = corner.x + width - galley.size().x;
        let x = (painter.clip_rect().left() + 8.0).min(last).max(corner.x);
        painter.galley(pos2(x, corner.y + 6.0), galley, color);
    }

    /// Labels each second, or each frame if the columns are wide.
    fn paint_ruler(&self, painter: &Painter, moment: &Moment, corner: Pos2) {
        const LABEL_WIDTH: f32 = 40.0;
        let every_frame = self.column_width >= LABEL_WIDTH;
        let visible = painter.clip_rect().x_range().expand(LABEL_WIDTH);
        let mut second = 0.0;
        let mut free_from = f32::NEG_INFINITY;
        for (column, &time) in moment.instants.iter().enumerate() {
            let x = corner.x + column as f32 * self.column_width;
            let label = if every_frame {
                format!("{time:.2}")
            } else if time >= second && x >= free_from {
                second = time.floor() + 1.0;
                free_from = x + LABEL_WIDTH;
                format!("{:.0}s", time.floor())
            } else {
                continue;
            };
            if visible.contains(x) {
                let tick = [pos2(x, corner.y + 4.0), pos2(x, corner.y + 20.0)];
                painter.line_segment(tick, Stroke::new(1.0, SOFT_TEXT.gamma_multiply(0.6)));
                let at = tick[0] + vec2(4.0, 0.0);
                let font = FontId::proportional(11.0);
                painter.text(at, Align2::LEFT_TOP, label, font, SOFT_TEXT);
            }
        }
    }

    /// Paints a clip. Each picture is the frame at its left edge. The pictures
    /// of all clips in a moment start at the same columns, counted from
    /// `moment_x`, so that shared frames are above each other. A clip that
    /// starts inside a picture has no frame at its left edge, so that place
    /// stays empty.
    fn paint_clip(
        &self,
        painter: &Painter,
        clip: &PlacedClip,
        pictures: Rect,
        moment_x: f32,
        columns_per_picture: usize,
    ) {
        let with_name = pictures.with_min_y(pictures.top() - NAME_HEIGHT);
        let painter = painter.with_clip_rect(with_name.intersect(painter.clip_rect()));
        let visible = painter.clip_rect().x_range();
        if visible.span() <= 0.0 {
            return;
        }
        painter.rect_filled(with_name, 0.0, NAME_BACKGROUND);
        painter.text(
            // The name stays in view while a part of the clip is in view.
            pos2(visible.min + 5.0, with_name.top() + 2.0),
            Align2::LEFT_TOP,
            &self.timeline.clips[clip.clip].name,
            FontId::proportional(12.0),
            TEXT,
        );

        let strip = &self.strips[clip.clip];
        let width = strip.aspect() * pictures.height();
        let x = |column: usize| moment_x + column as f32 * self.column_width;
        let first = clip.first() - clip.first() % columns_per_picture;
        for column in (first..clip.end()).step_by(columns_per_picture) {
            let from = column.max(clip.first());
            let to = (column + columns_per_picture).min(clip.end());
            let place = Rect::from_x_y_ranges(x(from)..=x(to), pictures.y_range());
            let frame = clip.frame_at(from);
            let has_frame = clip.columns[frame] == from;
            // A clip that is shorter than one picture still shows a frame.
            let starts_inside = from > column && to < clip.end();
            if !visible.intersects(place.x_range())
                || (columns_per_picture == 1 && !has_frame)
                || starts_inside
            {
                continue;
            }
            let (texture, part) = strip.frame(frame);
            // Shows the middle of the picture if the place is narrower.
            let shown = (place.width() / width).min(1.0);
            let part = Rect::from_center_size(part.center(), part.size() * vec2(shown, 1.0));
            let size = vec2(width * shown, place.height());
            let place = Rect::from_center_size(place.center(), size);
            painter.image(texture, place, part, Color32::WHITE);
        }

        if clip.new_from > clip.first() {
            painter.rect_filled(pictures.with_max_x(x(clip.new_from)), 0.0, DIM);
        }
        if clip.doubt.is_some() && clip.repeat_end > clip.first() {
            let doubtful = pictures.with_max_x(x(clip.repeat_end));
            let stroke = Stroke::new(2.0, check_color(clip));
            painter.rect_stroke(doubtful, 0.0, stroke, StrokeKind::Inside);
        }
        // Separates clips that follow each other in one row.
        let separator = Stroke::new(2.0, BACKGROUND);
        painter.vline(pictures.right(), with_name.y_range(), separator);
    }

    fn show_overview(&mut self, ui: &mut Ui) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let area = response.rect;
        let edges = self.edges();
        let ratio = area.width() / edges[self.moments.len()];

        if let Some(pointer) = response.interact_pointer_pos() {
            self.scroll = (pointer.x - area.left()) / ratio - self.width / 2.0;
        }

        let row_height = (area.height() - 8.0) / self.rows() as f32;
        for (moment, edge) in self.moments.iter().zip(&edges) {
            for clip in &moment.clips {
                let x = (edge + clip.first() as f32 * self.column_width) * ratio;
                let y = 4.0 + clip.row as f32 * row_height;
                let columns = clip.end() - clip.first();
                let width = columns as f32 * self.column_width * ratio;
                let size = vec2((width - 1.0).max(1.5), (row_height - 1.0).min(8.0));
                let unanswered = clip.doubt.is_some() && clip.answer.is_none();
                let color = if unanswered { CHECK } else { OVERVIEW_CLIP };
                let bar = Rect::from_min_size(area.min + vec2(x, y), size);
                painter.rect_filled(bar, 1.0, color);
            }
        }

        let playhead = area.left() + self.x(self.playhead) * ratio;
        painter.vline(playhead, area.y_range(), Stroke::new(1.0, Color32::WHITE));
        let shown = Rect::from_min_size(
            area.min + vec2(self.scroll * ratio, 1.0),
            vec2((self.width * ratio).min(area.width()), area.height() - 2.0),
        );
        painter.rect_stroke(shown, 2.0, Stroke::new(1.5, TEXT), StrokeKind::Inside);
    }

    fn show_preview(&mut self, ui: &mut Ui) {
        let Place {
            moment: index,
            column,
        } = self.playhead;
        let moment = &self.moments[index];
        let clips = moment.clips.iter();
        let shown: Vec<&PlacedClip> = clips.filter(|clip| clip.contains(column)).collect();
        let still = |clip: &PlacedClip| Still {
            clip: clip.clip,
            frame: clip.frame_at(column),
        };
        self.stills.want(shown.iter().map(|c| still(c)).collect());

        let doubtful_index = doubtful_at(&self.checks, moment, self.playhead);
        let area = ui.available_rect_before_wrap();
        // Two lines under each picture, so that the text of narrow pictures
        // does not overlap.
        let (name_height, scroll_bar_height, caption_height) = (34.0, 14.0, 24.0);
        let answer_height = if doubtful_index.is_some() {
            ANSWER_HEIGHT
        } else {
            0.0
        };
        // The height does not depend on the other pictures, so the middle one
        // keeps its size. It is as large as fits.
        let middle_aspect = shown.first().map_or(1.0, |c| self.strips[c.clip].aspect());
        let height =
            area.height() - name_height - scroll_bar_height - caption_height - answer_height;
        let height = height.min(area.width() / middle_aspect).max(20.0);
        let widths: Vec<f32> = shown
            .iter()
            .map(|clip| self.strips[clip.clip].aspect() * height)
            .collect();
        let (full_width, lefts) = around_middle(&widths, area.width());

        ui.style_mut().always_scroll_the_only_direction = true;
        let mut scroll_area = ScrollArea::horizontal()
            .scroll_source(ScrollSource {
                drag: DragScroll::Always,
                ..ScrollSource::ALL
            })
            .auto_shrink(false)
            .max_height(height + name_height + scroll_bar_height);
        let centered = (self.playhead, area.size());
        if self.preview_centered != Some(centered) {
            self.preview_centered = Some(centered);
            scroll_area = scroll_area.horizontal_scroll_offset((full_width - area.width()) / 2.0);
        }
        scroll_area.show(ui, |ui| {
            let size = vec2(full_width, height + name_height);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let painter = ui.painter();
            for ((clip, &width), left) in shown.iter().zip(&widths).zip(lefts) {
                let strip = &self.strips[clip.clip];
                let place = Rect::from_min_size(rect.min + vec2(left, 0.0), vec2(width, height));
                let (texture, part) = match self.stills.get(still(clip)) {
                    Some(sharp) => (sharp.id(), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0))),
                    None => strip.frame(still(clip).frame),
                };
                painter.image(texture, place, part, Color32::WHITE);
                if clip.is_doubtful_at(column) {
                    let stroke = Stroke::new(2.0, check_color(clip));
                    painter.rect_stroke(place, 0.0, stroke, StrokeKind::Inside);
                }
                let frame = still(clip).frame * strip.step + 1;
                let lines = [
                    self.timeline.clips[clip.clip].name.clone(),
                    format!("frame {frame} of {}", strip.frame_count),
                ];
                for (line, text) in lines.into_iter().enumerate() {
                    // Text that is wider than the picture is cut, so that it does
                    // not overlap the text of the next picture.
                    let mut job =
                        LayoutJob::simple_singleline(text, FontId::proportional(12.0), SOFT_TEXT);
                    job.wrap = TextWrapping::truncate_at_width(width);
                    let galley = painter.layout_job(job);
                    let top = place.bottom() + 4.0 + 15.0 * line as f32;
                    let at = pos2(place.center().x - galley.size().x / 2.0, top);
                    painter.galley(at, galley, SOFT_TEXT);
                }
            }
        });

        let doubtful = doubtful_index.map(|i| &moment.clips[i]);
        let name = |clip: &PlacedClip| self.timeline.clips[clip.clip].name.clone();
        let (text, color) = match doubtful {
            Some(clip) if clip.answer.is_some() => (format!("Checked: {}", name(clip)), TEXT),
            Some(clip) => (format!("Check by eye: {}", clip.doubt.unwrap_or("")), CHECK),
            None if shown.len() == 1 => ("Only this clip shows this instant".into(), TEXT),
            None => (format!("{} clips show this instant", shown.len()), TEXT),
        };
        let start = moment.capture_time.format("%H:%M:%S");
        let time = moment.instants[column];
        ui.painter().text(
            area.center_bottom() - vec2(0.0, answer_height),
            Align2::CENTER_BOTTOM,
            format!("{start} + {time:.2} s    {text}"),
            FontId::proportional(14.0),
            color,
        );

        if let Some(clip_index) = doubtful_index {
            self.show_answer(ui, area, clip_index);
        }
    }

    /// Shows the answer to a doubtful clip in the moment at the playhead, and
    /// the buttons that change it.
    fn show_answer(&mut self, ui: &mut Ui, area: Rect, clip_index: usize) {
        let index = self.playhead.moment;
        let clip = &self.moments[index].clips[clip_index];
        let name = &self.timeline.clips[clip.clip].name;
        let status = match clip.answer {
            Some(Answer::NotSame) => format!("The video keeps all of {name}."),
            _ => format!("The video leaves out the dimmed part of {name}."),
        };
        if let Some(answer) = answer_buttons(ui, area, &status, clip.answer) {
            self.moments[index].clips[clip_index].answer = Some(answer);
            // An answer can change what later clips repeat, too.
            let first_new = first_new(&self.video(), &self.strips);
            moments::set_new_from(&mut self.moments, &first_new);
        }
    }
}

/// Returns the strip index of the first frame that the video has, of each
/// clip. The plan counts all frames, and the strip of a long clip has only
/// every `step`th frame.
fn first_new(parts: &[Part], strips: &[Strip]) -> Vec<Option<usize>> {
    let mut first_new = vec![None; strips.len()];
    for part in parts {
        first_new[part.clip] = Some(part.first_frame.div_ceil(strips[part.clip].step));
    }
    first_new
}

/// Returns the index of the doubtful clip to answer at a place of a moment. On
/// a check, it is the clip of the check, because an earlier doubtful clip can
/// also cover the place.
fn doubtful_at(checks: &[Check], moment: &Moment, place: Place) -> Option<usize> {
    let doubtful = |clip: usize| moment.clips[clip].is_doubtful_at(place.column);
    checks
        .iter()
        .find(|check| check.place == place && doubtful(check.clip))
        .map(|check| check.clip)
        .or_else(|| (0..moment.clips.len()).find(|&clip| doubtful(clip)))
}

const ANSWER_BUTTON: Vec2 = vec2(130.0, 30.0);
const ANSWER_LINE: f32 = 24.0;
/// The status line, the buttons and the hint.
const ANSWER_HEIGHT: f32 = 2.0 * ANSWER_LINE + ANSWER_BUTTON.y + 8.0;

/// Shows what the video does with a doubtful clip, the buttons that change
/// it, and how to compare the frames, centered at the bottom of `area`. Each
/// is on its own line, so that they fit in a narrow window. Returns the answer
/// if a button is clicked.
fn answer_buttons(ui: &mut Ui, area: Rect, status: &str, answer: Option<Answer>) -> Option<Answer> {
    const GAP: f32 = 10.0;
    let center = area.center().x;
    let font = FontId::proportional(14.0);
    let painter = ui.painter();
    let status_bottom = area.bottom() - ANSWER_LINE - ANSWER_BUTTON.y - 4.0;
    painter.text(
        pos2(center, status_bottom),
        Align2::CENTER_BOTTOM,
        status,
        font.clone(),
        SOFT_TEXT,
    );
    painter.text(
        area.center_bottom(),
        Align2::CENTER_BOTTOM,
        "Use ← → to compare the frames",
        font,
        SOFT_TEXT,
    );
    let mut x = center - ANSWER_BUTTON.x - GAP / 2.0;
    let y = area.bottom() - ANSWER_LINE - ANSWER_BUTTON.y;

    let mut clicked = None;
    for (text, value) in [
        ("Same footage", Answer::Same),
        ("Not the same", Answer::NotSame),
    ] {
        let button = Button::new(text).selected(answer == Some(value));
        let response = ui.put(Rect::from_min_size(pos2(x, y), ANSWER_BUTTON), button);
        if response.clicked() {
            response.surrender_focus();
            clicked = Some(value);
        }
        x += ANSWER_BUTTON.x + GAP;
    }
    clicked
}

/// Returns the outline color of a doubtful clip.
fn check_color(clip: &PlacedClip) -> Color32 {
    if clip.answer.is_some() {
        CHECKED
    } else {
        CHECK
    }
}

/// Adds a button with a tooltip, and returns true if it is clicked. The button
/// gives up the keyboard focus, so that the keys move the playhead again.
fn button(ui: &mut Ui, text: &str, hover: &str) -> bool {
    let response = ui.button(text).on_hover_text(hover);
    if response.clicked() {
        response.surrender_focus();
    }
    response.clicked()
}

/// Places the first picture in the middle, and the others in turn to the right
/// and to the left of it. Returns the full width, with the same space on both
/// sides of the middle, and the left edge of each picture.
fn around_middle(widths: &[f32], min_width: f32) -> (f32, Vec<f32>) {
    const GAP: f32 = 10.0;
    let middle = widths.first().copied().unwrap_or(0.0);
    // Relative to the middle of the first picture.
    let (mut left, mut right) = (-middle / 2.0, middle / 2.0);
    let mut lefts = vec![left];
    for (i, width) in widths.iter().enumerate().skip(1) {
        if i % 2 == 1 {
            lefts.push(right + GAP);
            right += GAP + width;
        } else {
            left -= GAP + width;
            lefts.push(left);
        }
    }
    let full_width = (2.0 * right.max(-left)).max(min_width);
    let lefts = lefts.iter().map(|left| left + full_width / 2.0).collect();
    (full_width, lefts)
}

/// Outlines the column of the playhead, or paints a line if it is narrow.
fn paint_playhead(header: &Painter, rows: &Painter, column: Rangef) {
    const MIN_OUTLINE_WIDTH: f32 = 8.0;
    let x = column.center();
    let y = rows.clip_rect().y_range();
    let stroke = Stroke::new(2.0, Color32::WHITE);
    if column.span() < MIN_OUTLINE_WIDTH {
        rows.vline(x, y, stroke);
    } else {
        let outline = Rect::from_x_y_ranges(column, y);
        rows.rect_stroke(outline, 0.0, stroke, StrokeKind::Inside);
    }
    let bottom = header.clip_rect().bottom();
    let marker = vec![
        pos2(x - 6.0, bottom - 9.0),
        pos2(x + 6.0, bottom - 9.0),
        pos2(x, bottom),
    ];
    header.add(Shape::convex_polygon(marker, Color32::WHITE, Stroke::NONE));
}

fn gap_text(seconds: f64) -> String {
    const HOUR: f64 = 3600.0;
    const DAY: f64 = 24.0 * HOUR;
    if seconds < HOUR {
        format!("{:.0} min\nlater", seconds / 60.0)
    } else if seconds < DAY {
        format!("{:.0} h\nlater", seconds / HOUR)
    } else {
        format!("{:.0} d\nlater", seconds / DAY)
    }
}

fn count(n: usize, noun: &str) -> String {
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {noun}{plural}")
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "the expected values are exact, so exact comparison is correct"
)]
mod tests {
    use super::*;
    use crate::test_folder;
    use eframe::egui::Modifiers;
    use egui_kittest::Harness;
    use tempfile::TempDir;

    #[test]
    fn a_check_answers_its_own_clip() {
        let clip = |clip, first: usize, repeat_end, end| PlacedClip {
            clip,
            columns: (first..end).collect(),
            row: clip,
            repeat_end,
            doubt: Some("only one frame matches"),
            answer: None,
            new_from: repeat_end,
        };
        // The check of the second clip is in the doubtful part of the first.
        let moment = Moment {
            instants: (0..12).map(f64::from).collect(),
            clips: vec![clip(0, 2, 8, 10), clip(1, 3, 10, 12)],
            capture_time: chrono::DateTime::parse_from_rfc3339("2024-01-01T12:00:00Z").unwrap(),
            duration: 12.0,
            gap: 0.0,
        };
        let place = |column| Place { moment: 0, column };
        let checks = [(5, 0), (6, 1)].map(|(column, clip)| Check {
            place: place(column),
            clip,
        });

        assert_eq!(doubtful_at(&checks, &moment, place(6)), Some(1));
        assert_eq!(doubtful_at(&checks, &moment, place(7)), Some(0));
        assert_eq!(doubtful_at(&checks, &moment, place(9)), Some(1));
        assert_eq!(doubtful_at(&checks, &moment, place(11)), None);
    }

    #[test]
    fn the_first_picture_is_always_in_the_middle() {
        let (full_width, lefts) = around_middle(&[100.0], 500.0);
        assert_eq!((full_width, lefts), (500.0, vec![200.0]));

        let (full_width, lefts) = around_middle(&[100.0, 80.0, 60.0], 500.0);
        assert_eq!((full_width, lefts), (500.0, vec![200.0, 310.0, 130.0]));

        // Too wide for the window.
        let (full_width, lefts) = around_middle(&[100.0; 4], 200.0);
        assert_eq!(full_width, 540.0);
        assert_eq!(lefts, [220.0, 330.0, 110.0, 440.0]);
    }

    /// Shows the timeline of a folder of real clips that make one check. The
    /// folder must stay until the test ends, because the preview reads it.
    fn one_check() -> (TempDir, Harness<'static, Option<TimelineView>>) {
        let show = |ui: &mut Ui, view: &mut Option<TimelineView>| {
            if let Some(view) = view {
                view.show(ui);
            }
        };
        let mut harness = test_folder::harness(crate::app::WIDTH).build_ui_state(show, None);
        test_folder::use_app_texture_limit(&mut harness);
        let folder = test_folder::with_one_check();
        let ctx = harness.ctx.clone();
        let library = test_folder::load(&ctx, folder.path());
        *harness.state_mut() = Some(TimelineView::new(&ctx, library));
        harness.run();
        let view = harness.state().as_ref().unwrap();
        assert_eq!(view.checks.len(), 1);
        (folder, harness)
    }

    #[test]
    fn keys_move_the_playhead() {
        let (_folder, mut harness) = one_check();
        let check = harness.state().as_ref().unwrap().checks[0].place.column;
        let mut press = |modifiers, key| {
            harness.key_press_modifiers(modifiers, key);
            harness.run();
            let view = harness.state().as_ref().unwrap();
            (view.playhead.column, view.current_check)
        };

        assert_eq!(press(Modifiers::NONE, Key::ArrowRight), (1, None));
        assert_eq!(press(Modifiers::SHIFT, Key::ArrowRight), (11, None));
        assert_eq!(press(Modifiers::SHIFT, Key::ArrowLeft), (1, None));
        // Two clips of 90 frames that share 30 make 150 columns.
        assert_eq!(press(Modifiers::NONE, Key::End), (149, None));
        assert_eq!(press(Modifiers::NONE, Key::Home), (0, None));
        assert_eq!(press(Modifiers::NONE, Key::N), (check, Some(0)));
        press(Modifiers::NONE, Key::Home);
        // There is one check, so the previous check is the same one.
        assert_eq!(press(Modifiers::NONE, Key::P), (check, Some(0)));
    }

    #[test]
    fn the_preview_loads_sharp_frames() {
        let (_folder, mut harness) = one_check();
        harness.key_press(Key::N);
        harness.run();
        test_folder::wait_for(&mut harness, "sharp frames of both clips", |view| {
            let view = view.as_ref().unwrap();
            let Place { moment, column } = view.playhead;
            let clips = view.moments[moment].clips.iter();
            let shown: Vec<_> = clips.filter(|clip| clip.contains(column)).collect();
            assert_eq!(shown.len(), 2, "both clips show the check");
            shown.iter().all(|clip| {
                let frame = clip.frame_at(column);
                let still = Still {
                    clip: clip.clip,
                    frame,
                };
                view.stills.get(still).is_some()
            })
        });
    }
}
