//! The frames around the panes: how much room they take from the terminals, and
//! how they look. The name of a pane stands in the line at its top.

use crate::agent::State;
use crate::canvas::{Canvas, Font, Hit, Metrics};
use crate::pane::{DIVIDER_PX, Rect};
use crate::sidebar::draw_state;
use crate::theme::{Theme, Tint};

/// The same for all panes of a window, so that a pane has as many characters
/// wherever it is. All in physical pixels, but not in whole ones: only where
/// something is drawn is rounded (see [`Metrics::exact_x`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Frames {
    /// Around all of them: left and right, top, and bottom.
    side: f32,
    top: f32,
    bottom: f32,
    /// Between two that are next to each other, and one above the other.
    gap: (f32, f32),
    line: f32,
    /// Between the line and the text: left and right, top, and bottom.
    padding: (f32, f32, f32),
    /// How far from the middle of a gap one can at least take hold of it. A gap that
    /// is a few pixels wide would be hard to hit.
    reach: f32,
    /// Too small for anything but a line over the edge of the text.
    bare: bool,
}

impl Frames {
    /// For panes that share `area`. The smaller it is, the more of it goes to
    /// the text.
    pub fn of(area: Rect, m: &Metrics) -> Self {
        let (columns, rows) = (area.w / m.cell.0, area.h / m.cell.1);
        if columns >= 24.0 && rows >= 7.0 {
            Self {
                side: m.exact_x(5.0, 13.0),
                // The names in the lines at the top need the space above them.
                top: m.exact_y(10.0, 13.0),
                bottom: m.exact_y(5.0, 12.0),
                gap: (m.exact_x(6.0, 12.0), m.exact_y(14.0, 18.0)),
                line: m.thick(),
                padding: (
                    m.exact_x(5.0, 13.0),
                    m.exact_y(9.0, 13.0),
                    m.exact_y(4.0, 6.0),
                ),
                // Over the line, but not over the text.
                reach: m.px(5.0),
                bare: false,
            }
        } else {
            Self {
                side: 0.0,
                top: 0.0,
                bottom: 0.0,
                gap: (DIVIDER_PX, DIVIDER_PX),
                line: m.thin(),
                padding: (0.0, 0.0, 0.0),
                reach: 3.0,
                bare: true,
            }
        }
    }

    /// Half a gap, without the part that is the divider of the layout.
    fn half_gap(&self) -> (f32, f32) {
        ((self.gap.0 - DIVIDER_PX) / 2.0, (self.gap.1 - DIVIDER_PX) / 2.0)
    }

    /// What the layout divides among the panes.
    pub fn layout(&self, area: Rect) -> Rect {
        let (x, y) = self.half_gap();
        let (left, top) = (self.side - x, self.top - y);
        Rect {
            x: area.x + left,
            y: area.y + top,
            w: (area.w - 2.0 * left).max(1.0),
            h: (area.h - top - (self.bottom - y)).max(1.0),
        }
    }

    /// Where the line is, for a pane that has `part` of the layout.
    pub fn frame(&self, part: Rect) -> Rect {
        let (x, y) = self.half_gap();
        let left = (part.x + x).round();
        let top = (part.y + y).round();
        Rect {
            x: left,
            y: top,
            w: ((part.x + part.w - x).round() - left).max(1.0),
            h: ((part.y + part.h - y).round() - top).max(1.0),
        }
    }

    /// Where the text is. It begins at a whole pixel.
    pub fn text(&self, part: Rect) -> Rect {
        let frame = self.frame(part);
        if self.bare {
            return frame;
        }
        let (side, top, _) = self.padding;
        let extra = self.extra();
        Rect {
            x: (frame.x + self.line + side).round(),
            y: (frame.y + self.line + top).round(),
            w: (part.w - extra.0).max(1.0),
            h: (part.h - extra.1).max(1.0),
        }
    }

    /// How much more a pane takes than its text.
    pub fn extra(&self) -> (f32, f32) {
        if self.bare {
            return (0.0, 0.0);
        }
        let (x, y) = self.half_gap();
        let (side, top, bottom) = self.padding;
        (2.0 * (x + self.line + side), 2.0 * (y + self.line) + top + bottom)
    }

    /// What moves the edge between two panes: the space between them, from the line
    /// that divides the layout.
    pub fn grip(&self, divider: Rect) -> Rect {
        let (x, y) = self.half_gap();
        let side_by_side = divider.w < divider.h;
        let (x, y) =
            if side_by_side { (x.max(self.reach), 0.0) } else { (0.0, y.max(self.reach)) };
        Rect { x: divider.x - x, y: divider.y - y, w: divider.w + 2.0 * x, h: divider.h + 2.0 * y }
    }
}

/// What the frame of a pane tells about it.
#[derive(Clone, PartialEq, Debug)]
pub struct Framed {
    pub id: u64,
    /// The pane's part of the layout.
    pub part: Rect,
    pub focused: bool,
    pub state: State,
    /// The program that runs in it, and more about what it does.
    pub name: String,
    pub detail: String,
    /// How many panes are hidden behind it.
    pub zoomed: String,
    /// Where it is scrolled to in copy mode.
    pub copying: String,
    /// The conversation that can go on here.
    pub resume: Option<Resume>,
    /// The key that selects it, while the user is asked for one.
    pub number: Option<char>,
    /// It can be dragged by its name, and whether the mouse is on that.
    pub movable: bool,
    pub hovered: bool,
    /// It is being dragged, but still here until it is let go.
    pub gone: bool,
}

/// What to click on to go on with a conversation.
#[derive(Clone, PartialEq, Debug)]
pub struct Resume {
    pub label: String,
    /// For when there is less room.
    pub short: String,
    /// The keys that do the same, or empty.
    pub keys: String,
    /// The mouse is on it.
    pub hovered: bool,
}

pub fn draw(frames: &Frames, panes: &[Framed], tint: &Tint, theme: &Theme, c: &mut Canvas) {
    for pane in panes {
        // Nothing needs to tell a pane from the only other thing there is.
        if frames.bare && panes.len() == 1 {
            continue;
        }
        let frame = frames.frame(pane.part);
        let (color, line) = if pane.gone {
            (theme.line, c.m.thick())
        } else if pane.focused {
            (tint.color, c.m.thick())
        } else if pane.state == State::NeedsInput {
            (theme.waiting, c.m.thin())
        } else {
            (theme.line, c.m.thin())
        };
        let radius = if frames.bare { 0.0 } else { c.px(7.0) };
        if pane.gone {
            c.dashes(frame, color, line, radius);
        } else {
            c.frame(frame, color, line, radius);
        }
        if !frames.bare {
            pane.draw_title(frame, line, tint, theme, c);
        }
    }
    if panes.iter().any(|pane| pane.number.is_some()) {
        c.next_layer();
        panes.iter().for_each(|pane| pane.draw_number(frames, tint, theme, c));
    }
}

impl Framed {
    fn draw_title(&self, frame: Rect, line: f32, tint: &Tint, theme: &Theme, c: &mut Canvas) {
        let (indent, gap) = (c.px(11.0), c.px(8.0));
        let middle = frame.y + (line / 2.0).floor();
        let left = frame.x + indent;
        let mut right = frame.x + frame.w - indent;
        // Takes the line away behind a text.
        let clear = |x: f32, w: f32, c: &mut Canvas| {
            c.fill(Rect { x: x.round(), y: frame.y, w: w.round(), h: line }, theme.bg);
        };
        let fits = |w: f32, right: f32, c: &Canvas| right - w - left > c.px(60.0);
        let bright = self.focused && !self.gone;

        if !self.copying.is_empty() {
            let text_w = c.width(&self.copying, Font::SMALL);
            let w = text_w + 2.0 * gap;
            if fits(w, right, c) {
                let h = c.px(20.0);
                let pill = Rect { x: (right - w).round(), y: (middle - h / 2.0).round(), w, h };
                clear(pill.x - gap / 2.0, w + gap, c);
                c.round(pill, tint.color, c.px(5.0));
                c.text(&self.copying, Font::SMALL, tint.ink, pill.x + gap, middle, text_w + 1.0);
                right = pill.x - gap;
            }
        }
        if !self.zoomed.is_empty() {
            let text_w = c.width(&self.zoomed, Font::SMALL);
            let w = text_w + 2.0 * gap;
            if fits(w, right, c) {
                clear(right - w, w, c);
                let color = if bright { tint.text } else { theme.soft_text };
                c.text(&self.zoomed, Font::SMALL, color, right - w + gap, middle, text_w + 1.0);
                right -= w + gap;
            }
        }

        if let Some(resume) = &self.resume {
            // First without the keys, and then without all but the name.
            let (label, short) = (&resume.label, &resume.short);
            let ways = [(label, &*resume.keys), (label, ""), (short, "")].map(|(text, keys)| {
                let (text_w, keys_w) = (c.width(text, Font::SMALL), c.width(keys, Font::SMALL));
                let between = if keys.is_empty() { 0.0 } else { 1.75 * gap };
                (text, keys, text_w, keys_w, text_w + between + keys_w + 2.0 * gap)
            });
            if let Some((text, keys, text_w, keys_w, w)) =
                ways.into_iter().find(|(.., w)| fits(*w, right, c))
            {
                let h = c.px(20.0);
                let pill = Rect { x: (right - w).round(), y: (middle - h / 2.0).round(), w, h };
                clear(pill.x - gap / 2.0, w + gap, c);
                let (color, ink, soft_ink) = if resume.hovered {
                    (tint.held, tint.held_ink, tint.held_ink)
                } else if bright {
                    (tint.color, tint.ink, tint.soft_ink)
                } else {
                    (theme.panel, theme.text, theme.soft_text)
                };
                c.round(pill, color, c.px(5.0));
                if !bright && !resume.hovered {
                    c.frame(pill, theme.line, c.m.thin(), c.px(5.0));
                }
                c.text(text, Font::SMALL, ink, pill.x + gap, middle, text_w + 1.0);
                let keys_x = pill.x + w - gap - keys_w;
                c.text(keys, Font::SMALL, soft_ink, keys_x, middle, keys_w + 1.0);
                // As with the name: not over the terminal.
                let (above, below) = (c.px(6.0), c.px(9.0));
                let place = Rect { x: pill.x, y: middle - above, w, h: above + below };
                c.click(place, Hit::Resume(self.id));
                right = pill.x - gap;
            }
        }

        let room = right - left - 2.0 * gap;
        let mark_w = if self.state == State::Idle { 0.0 } else { c.px(18.0) };
        let name_w = c.width(&self.name, Font::SMALL).min(room - mark_w);
        if name_w < c.m.cell.0 {
            return;
        }
        let detail_left = mark_w + name_w + c.m.cell.0;
        let detail_w = if self.detail.is_empty() || room - detail_left < c.m.cell.0 * 4.0 {
            0.0
        } else {
            c.width(&self.detail, Font::SMALL).min(room - detail_left)
        };
        let all = if detail_w > 0.0 { detail_left + detail_w } else { mark_w + name_w };
        clear(left, all + 2.0 * gap, c);
        if self.movable {
            let (w, h) = (all + 2.0 * gap, c.px(20.0));
            if self.hovered {
                let plate = Rect { x: left, y: (middle - h / 2.0).round(), w, h };
                c.round(plate, tint.held, c.px(5.0));
            }
            // Not all of the space above it: that is for the edge between two panes.
            let (above, below) = (c.px(6.0), c.px(9.0));
            let name = Rect { x: left, y: middle - above, w, h: above + below };
            c.click(name, Hit::PaneName(self.id));
        }
        let x = left + gap;
        draw_state(self.state, x + c.px(5.0), middle, None, tint, theme, c);
        let (color, detail) = if self.hovered {
            (tint.held_ink, tint.held_ink)
        } else if bright {
            (tint.text, theme.text)
        } else {
            (theme.soft_text, theme.soft_text)
        };
        c.text(&self.name, Font::SMALL, color, x + mark_w, middle, name_w + 1.0);
        if detail_w > 0.0 {
            c.text(&self.detail, Font::SMALL, detail, x + detail_left, middle, detail_w + 1.0);
        }
    }

    /// The number, large in the middle of the pane.
    fn draw_number(&self, frames: &Frames, tint: &Tint, theme: &Theme, c: &mut Canvas) {
        let Some(number) = self.number.map(String::from) else { return };
        let frame = frames.frame(self.part);
        let text_w = c.width(&number, Font::HUGE);
        let (w, h) = (text_w + c.px(36.0), c.px(56.0));
        let (x, y) = (frame.x + (frame.w - w) / 2.0, frame.y + (frame.h - h) / 2.0);
        let plate = Rect { x: x.round(), y: y.round(), w: w.round(), h };
        let (color, ink) =
            if self.focused { (tint.color, tint.ink) } else { (theme.panel, theme.text) };
        c.glow(plate, [0; 3], 0.3, c.px(20.0));
        c.round(plate, color, c.px(9.0));
        if !self.focused {
            c.frame(plate, theme.line, c.m.thin(), c.px(9.0));
        }
        let middle = plate.y + h / 2.0;
        c.text(&number, Font::HUGE, ink, plate.x + (w - text_w) / 2.0, middle, text_w + 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::tests::{Monospace, metrics, metrics_in};
    use crate::color::Palette;
    use crate::theme::Hue;
    use crate::pane::{Layout, SplitDir};

    fn area(w: f32, h: f32) -> Rect {
        Rect { x: 306.0, y: 0.0, w, h }
    }

    /// Nothing is lost between the pieces.
    #[test]
    fn a_window_is_frames_gaps_and_text() {
        for scale in [1.0, 1.5, 2.0] {
            let m = metrics(scale);
            for (w, h) in [(794.0, 711.0), (400.0, 300.0), (120.0, 60.0), (1.0, 1.0)] {
                let area = area(w * scale, h * scale);
                let frames = Frames::of(area, &m);
                let mut layout = Layout::Leaf(1);
                layout.split(1, 2, SplitDir::SideBySide);
                layout.split(2, 3, SplitDir::Stacked);
                let (parts, dividers) = layout.pane_rects(frames.layout(area));
                let frame = |i: usize| frames.frame(parts[i].1);
                if w >= 120.0 {
                    let gap = frame(1).x - (frame(0).x + frame(0).w);
                    assert!((gap - frames.gap.0).abs() <= 1.0, "{gap}");
                    let gap = frame(2).y - (frame(1).y + frame(1).h);
                    assert!((gap - frames.gap.1).abs() <= 1.0, "{gap}");
                    // Between two frames is something to hold on to.
                    for divider in dividers {
                        let grip = frames.grip(divider.rect);
                        assert!(grip.w.min(grip.h) >= if frames.bare { 8.0 } else { 13.0 * scale });
                        for (_, part) in &parts {
                            let over = grip.within(frames.text(*part));
                            assert!(frames.bare || over.w.min(over.h) <= 0.0, "over the text");
                        }
                    }
                }
                for (_, part) in parts {
                    let (frame, text) = (frames.frame(part), frames.text(part));
                    assert!(text.w >= 1.0 && text.h >= 1.0);
                    assert!(text.x >= frame.x && text.y >= frame.y);
                    if w >= 400.0 {
                        assert!(text.x + text.w <= frame.x + frame.w);
                        assert!((part.w - frames.extra().0 - text.w).abs() <= 1.0);
                        assert!((part.h - frames.extra().1 - text.h).abs() <= 1.0);
                    }
                }
            }
        }
    }

    #[test]
    fn titles_stay_in_their_frame() {
        let theme = Theme::new(&Palette::default());
        // A small, a middle and a large window have more and more space.
        let windows = [(1240.0, 760.0), (1800.0, 1100.0), (2560.0, 1400.0)];
        let widths = [2.0, 40.0, 100.0, 250.0, 900.0];
        let sizes = windows.iter().flat_map(|window| widths.map(|w| (*window, w)));
        for ((window, w), resumes) in sizes.flat_map(|size| [(size, false), (size, true)]) {
            let m = metrics_in(window, 1.0);
            let part = Rect { x: 10.0, y: 20.0, w, h: 300.0 };
            let pane = Framed {
                id: 1,
                part,
                focused: true,
                state: State::Working,
                name: "claude".into(),
                detail: "とても長い名前 ".repeat(20),
                zoomed: "zoomed (3 panes)".into(),
                copying: "Copy mode 120/4000".into(),
                resume: resumes.then(|| Resume {
                    label: "続きあり: Claude Code".into(),
                    short: "Claude Code".into(),
                    keys: "Ctrl+B r".into(),
                    hovered: false,
                }),
                number: Some('1'),
                movable: true,
                hovered: true,
                gone: false,
            };
            let frames = Frames::of(area(794.0, 711.0), &m);
            let mut measure = Monospace(15.0);
            let mut c = Canvas::new(m, &mut measure);
            draw(&frames, &[pane], theme.tint(Hue::Project(0)), &theme, &mut c);
            let mut end = 0.0;
            let mut labels = c.picture.layers[0].labels.clone();
            labels.sort_by(|a, b| a.x.total_cmp(&b.x));
            for label in labels {
                assert!(label.x >= end - 1.0, "{} over another", label.text);
                end = label.x + label.width;
                assert!(end <= part.x + part.w, "{} in {w}", label.text);
            }
            // What it is dragged by is neither where a program is nor all of the
            // space above it.
            let (frame, text) = (frames.frame(part), frames.text(part));
            for (rect, hit) in &c.picture.hits {
                assert!(matches!(hit, Hit::PaneName(1) | Hit::Resume(1)));
                assert!(rect.y + rect.h <= text.y, "over the terminal in {w}");
                assert!(rect.x >= frame.x && rect.x + rect.w <= frame.x + frame.w);
                assert!(frame.y - rect.y <= frames.gap.1 / 2.0, "nothing left of the edge");
                assert!(rect.h >= 17.0, "hard to grab in {window:?}");
            }
            assert_eq!(c.picture.hits.is_empty(), w < 100.0);
            // It is not only said, one can click on it.
            let says = c.picture.layers[0].labels.iter().any(|l| l.text.contains("Claude Code"));
            let place = c.picture.hits.iter().any(|(_, hit)| *hit == Hit::Resume(1));
            assert!(says == place && (!place || resumes), "in {w}");
            assert!(place || !resumes || w < 900.0);
        }
    }
}
