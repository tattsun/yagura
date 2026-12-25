//! The keys there are, for the user to read: the ones after the prefix, over the
//! bottom of the panes while yagura waits for one of them, and the list of all.

use crate::canvas::{Canvas, Font};
use crate::chrome::panel;
use crate::color::Rgb;
use crate::pane::Rect;
use crate::theme::{Theme, Tint};

/// One or more keys, with a space between them, and what they do.
#[derive(Clone, PartialEq, Debug)]
pub struct Key {
    pub keys: String,
    pub does: String,
}

impl Key {
    pub fn all(keys: Vec<(&str, &str)>) -> Vec<Self> {
        let key = |(keys, does): (&str, &str)| Self { keys: keys.into(), does: does.into() };
        keys.into_iter().map(key).collect()
    }
}

/// The height of a key, and the least width.
const CAP: (f32, f32) = (20.0, 22.0);
/// Between two keys, and between a key and what it does.
const CAP_GAP: f32 = 4.0;
const DOES_GAP: f32 = 10.0;
/// Left and right of the name of a key.
const CAP_PADDING: f32 = 6.0;

fn cap_width(name: &str, c: &mut Canvas) -> f32 {
    (c.width(name, Font::SMALL_BOLD) + 2.0 * c.px(CAP_PADDING)).max(c.px(CAP.1)).round()
}

pub fn caps_width(keys: &str, c: &mut Canvas) -> f32 {
    let widths = keys.split(' ').map(|name| cap_width(name, c) + c.px(CAP_GAP));
    widths.sum::<f32>() - c.px(CAP_GAP)
}

/// Draws keys the way they are on a keyboard, as far as there is room.
pub fn draw_caps(keys: &str, x: f32, middle: f32, right: f32, theme: &Theme, c: &mut Canvas) {
    draw_caps_in((theme.key, theme.key_ink), keys, x, middle, right, c);
}

/// On something that has the color of a key itself, which nobody could tell from it.
pub fn draw_caps_on_key(
    keys: &str,
    x: f32,
    middle: f32,
    right: f32,
    theme: &Theme,
    c: &mut Canvas,
) {
    draw_caps_in((theme.key_ink, theme.key), keys, x, middle, right, c);
}

fn draw_caps_in(
    (cap, ink): (Rgb, Rgb),
    keys: &str,
    x: f32,
    middle: f32,
    right: f32,
    c: &mut Canvas,
) {
    let mut x = x.round();
    for name in keys.split(' ') {
        let w = cap_width(name, c);
        if x + w > right + 0.5 {
            return;
        }
        let h = c.px(CAP.0);
        c.round(Rect { x, y: (middle - h / 2.0).round(), w, h }, cap, c.px(4.0));
        let name_w = c.width(name, Font::SMALL_BOLD);
        // A small letter is narrower than the least that is worth drawing.
        let room = name_w.max(c.m.cell.0) + 1.0;
        c.text(name, Font::SMALL_BOLD, ink, x + (w - name_w) / 2.0, middle, room);
        x += w + c.px(CAP_GAP);
    }
}

/// How wide a column has to be for these, and where in it the texts start.
fn columns_of<'a>(keys: impl Iterator<Item = &'a Key>, c: &mut Canvas) -> (f32, f32) {
    let (mut caps_w, mut does_w) = (0.0f32, 0.0f32);
    for key in keys {
        caps_w = caps_w.max(caps_width(&key.keys, c));
        does_w = does_w.max(c.width(&key.does, Font::SMALL));
    }
    let text = caps_w + c.px(DOES_GAP);
    (text + does_w + 1.0, text)
}

fn draw_key(key: &Key, x: f32, text: f32, middle: f32, right: f32, theme: &Theme, c: &mut Canvas) {
    draw_caps(&key.keys, x, middle, right, theme, c);
    let x = x + text;
    if x < right {
        c.text(&key.does, Font::SMALL, theme.text, x, middle, right - x);
    }
}

/// What may come after the prefix. The last one is shown in any case: it leads
/// to all others.
#[derive(Clone, PartialEq, Debug)]
pub struct Guide {
    pub keys: Vec<Key>,
}

impl Guide {
    /// Over the bottom of `area`. The panes do not make room for it, because every
    /// program in them would have to draw itself again, twice for each key.
    pub fn draw(&self, area: Rect, theme: &Theme, c: &mut Canvas) {
        const ROW: f32 = 28.0;
        let (side, above) = (c.px(18.0), c.px(14.0));
        let gap = c.px(16.0);
        let (column_w, text) = columns_of(self.keys.iter(), c);
        let w = area.w.min(c.px(1100.0));
        let inner = w - 2.0 * side;
        // The terminal stays in sight above it.
        let most = ((area.h * 0.7 - 2.0 * above + c.px(ROW - CAP.0)) / c.px(ROW)).floor();
        if most < 1.0 || column_w > inner {
            return;
        }
        let columns = (((inner + gap) / (column_w + gap)) as usize).clamp(1, 4);
        let rows = self.keys.len().div_ceil(columns).min(most as usize);
        let shown = (rows * columns).min(self.keys.len());
        let (last, others) = self.keys.split_last().expect("there are always some");
        let keys: Vec<&Key> = others.iter().take(shown - 1).chain([last]).collect();
        let columns = keys.len().div_ceil(rows);

        let h = 2.0 * above + rows as f32 * c.px(ROW) - c.px(ROW - CAP.0);
        let rect = Rect {
            x: (area.x + (area.w - w) / 2.0).round(),
            y: (area.y + area.h - h).round(),
            w: w.round(),
            h,
        };
        // The corners of the frames are less round: they would show behind it.
        let foot = c.px(9.0);
        c.fill(Rect { y: rect.y + rect.h - foot, h: foot, ..rect }, theme.bg);
        panel(rect, theme, c);
        let step = (inner + gap) / columns as f32;
        for (i, key) in keys.into_iter().enumerate() {
            let x = rect.x + side + (i / rows) as f32 * step;
            let middle = rect.y + above + c.px(CAP.0 / 2.0) + (i % rows) as f32 * c.px(ROW);
            draw_key(key, x, text, middle, x + step - gap, theme, c);
        }
    }
}

/// All keys, in groups with a name, in as many columns as it takes.
#[derive(Clone, PartialEq, Debug)]
pub struct KeyList {
    pub title: String,
    pub groups: Vec<(String, Vec<Key>)>,
    /// Scrolled down by that many rows.
    pub top: usize,
}

/// How far down a list can be scrolled, and how many rows of it can be seen.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Rows {
    pub last_top: usize,
    pub visible: usize,
}

enum Line<'a> {
    Name(&'a str),
    Key(&'a Key),
    Blank,
}

/// Some of the lines, and how wide they are: all of it, and up to the texts.
struct Column<'a> {
    lines: Vec<Line<'a>>,
    w: f32,
    text: f32,
}

impl KeyList {
    /// The lines in columns of up to `rows`. A group is only broken apart if it may
    /// be, and never right after its name.
    fn columns(&self, rows: usize, broken: bool) -> Vec<Vec<Line<'_>>> {
        let mut columns: Vec<Vec<Line>> = vec![Vec::new()];
        for (name, keys) in &self.groups {
            let least = if broken { 1 } else { keys.len() };
            let column = columns.last_mut().expect("there is always one");
            if column.is_empty() {
                column.push(Line::Name(name));
            } else if column.len() + 2 + least <= rows {
                column.extend([Line::Blank, Line::Name(name)]);
            } else {
                columns.push(vec![Line::Name(name)]);
            }
            for key in keys {
                if broken && columns.last().is_none_or(|column| column.len() >= rows) {
                    columns.push(Vec::new());
                }
                columns.last_mut().expect("there is always one").push(Line::Key(key));
            }
        }
        columns
    }

    /// In as many columns as there is room for, all about as long.
    fn layout(&self, room: usize, w: f32, gap: f32, c: &mut Canvas) -> Vec<Column<'_>> {
        const MOST: usize = 3;
        let lines = self.columns(usize::MAX, false)[0].len();
        let mut find = |broken: bool, longest: usize| {
            (1..=MOST).rev().find_map(|most| {
                // A blank line between two groups goes away where a column ends.
                let least = (lines + 1).saturating_sub(most).div_ceil(most);
                let columns = (least..=longest)
                    .map(|rows| self.columns(rows, broken))
                    .find(|columns| {
                        columns.len() <= most && columns.iter().all(|lines| lines.len() <= longest)
                    })?;
                let measured = columns.into_iter().map(|lines| {
                    let keys = lines.iter().filter_map(|line| match line {
                        Line::Key(key) => Some(*key),
                        _ => None,
                    });
                    let (w, text) = columns_of(keys, c);
                    Column { lines, w, text }
                });
                let columns: Vec<Column> = measured.collect();
                let all: f32 = columns.iter().map(|column| column.w + gap).sum();
                (all - gap <= w || most == 1).then_some(columns)
            })
        };
        // A group is only broken apart if that saves the scrolling.
        let room = room.min(lines);
        let all = find(false, room).or_else(|| find(true, room));
        all.or_else(|| find(false, lines)).unwrap_or_default()
    }

    pub fn draw(&self, window: Rect, tint: &Tint, theme: &Theme, c: &mut Canvas) {
        const ROW: f32 = 24.0;
        const HEAD: f32 = 42.0;
        let margin = c.px(20.0).min(window.w * 0.03).round();
        let padding = c.px(18.0).min(window.w * 0.04).round();
        let gap = c.px(28.0);
        let inner = window.w - 2.0 * (margin + padding);
        let below = c.px(14.0);
        let room = (window.h - 2.0 * margin - c.px(HEAD) - below) / c.px(ROW);
        let room = (room.max(1.0)) as usize;
        let columns = self.layout(room, inner, gap, c);
        let longest = columns.iter().map(|column| column.lines.len()).max().unwrap_or(1);
        let visible = longest.min(room);
        let last_top = longest - visible;
        let top = self.top.min(last_top);
        c.picture.rows = Rows { last_top, visible };

        let all: f32 = columns.iter().map(|column| column.w + gap).sum();
        let title_w = c.width(&self.title, Font::BOLD) + 1.0;
        let w = (all - gap).max(title_w).min(inner) + 2.0 * padding;
        let h = c.px(HEAD) + visible as f32 * c.px(ROW) + below;
        let rect = Rect {
            x: (window.x + (window.w - w) / 2.0).round(),
            y: (window.y + ((window.h - h) / 2.0).max(0.0)).round(),
            w: w.round(),
            h,
        };
        panel(rect, theme, c);
        let (left, right) = (rect.x + padding, rect.x + rect.w - padding);
        let middle = rect.y + c.px(HEAD / 2.0);
        c.text(&self.title, Font::BOLD, tint.text, left, middle, right - left);
        let line = Rect { x: rect.x, y: rect.y + c.px(HEAD - 4.0), w: rect.w, h: c.m.thin() };
        c.fill(line, theme.line);
        let mut x = left;
        for column in &columns {
            let end = (x + column.w).min(right);
            for (row, line) in column.lines.iter().skip(top).take(visible).enumerate() {
                let middle = rect.y + c.px(HEAD + 2.0) + (row as f32 + 0.5) * c.px(ROW);
                match line {
                    Line::Blank => {}
                    Line::Name(name) => {
                        c.text(name, Font::SMALL_BOLD, theme.soft_text, x, middle, end - x);
                    }
                    Line::Key(key) => draw_key(key, x, column.text, middle, end, theme, c),
                }
            }
            x += column.w + gap;
        }
        if last_top > 0 {
            let track = Rect {
                x: rect.x + rect.w - c.px(6.0),
                y: rect.y + c.px(HEAD),
                w: c.px(3.0),
                h: visible as f32 * c.px(ROW),
            };
            let h = (track.h * visible as f32 / longest as f32).max(c.px(16.0)).min(track.h);
            let y = track.y + top as f32 / last_top as f32 * (track.h - h);
            c.round(Rect { y, h, ..track }, theme.line, track.w / 2.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Picture;
    use crate::chrome::tests::{SIZES, check, draw};
    use crate::lang::Lang;
    use crate::shortcuts::Os;
    use crate::theme::Hue;

    fn shown(picture: &Picture, text: &str) -> bool {
        picture.layers.iter().flat_map(|layer| &layer.labels).any(|label| label.text == text)
    }

    #[test]
    fn the_guide_fits_every_window_and_leads_to_all_keys() {
        for lang in [Lang::En, Lang::Ja] {
            for split in [true, false] {
                let guide = Guide { keys: Key::all(lang.guide(split)) };
                for (w, h) in SIZES {
                    for scale in [1.0, 1.5, 2.0] {
                        let picture = draw(w, h, scale, |area, theme, c| guide.draw(area, theme, c));
                        check(&picture, w, scale);
                        let Some((rect, _)) = picture.hits.first() else {
                            assert!(w < 300.0 || h < 100.0, "none in {w}x{h}");
                            continue;
                        };
                        assert!(rect.y >= h * scale * 0.29, "{rect:?} in {w}x{h}");
                        assert!(shown(&picture, "?"), "in {w}x{h}");
                    }
                }
                // As in the design: four rows of four.
                let picture = draw(1000.0, 700.0, 1.0, |area, theme, c| guide.draw(area, theme, c));
                assert!(guide.keys.iter().all(|key| shown(&picture, &key.does)));
            }
        }
    }

    #[test]
    fn all_keys_can_be_reached_in_every_window() {
        for lang in [Lang::En, Lang::Ja] {
            for os in [Os::Mac, Os::Windows, Os::Linux] {
                let groups: Vec<_> = lang.all_keys("Ctrl+B", os, true);
                let all: Vec<Key> = groups.iter().flat_map(|(_, keys)| keys.clone()).collect();
                for (w, h) in SIZES {
                    let mut seen = vec![false; all.len()];
                    let mut top = 0;
                    loop {
                        let list = KeyList { title: "Keys".into(), groups: groups.clone(), top };
                        let picture = draw(w, h, 1.0, |window, theme, c| {
                            list.draw(window, theme.tint(Hue::Project(0)), theme, c);
                        });
                        check(&picture, w, 1.0);
                        for (key, seen) in all.iter().zip(&mut seen) {
                            *seen |= shown(&picture, &key.does);
                        }
                        if top >= picture.rows.last_top {
                            break;
                        }
                        top = (top + picture.rows.visible).min(picture.rows.last_top);
                    }
                    assert!(seen.iter().all(|seen| *seen) || w <= 150.0, "{lang:?} {os:?} {w}x{h}: {seen:?}");
                }
                // Where only one column has room, the end of it is not put next to it.
                let list = KeyList { title: "Keys".into(), groups: groups.clone(), top: 0 };
                let picture = draw(560.0, 400.0, 1.0, |window, theme, c| {
                    list.draw(window, theme.tint(Hue::Project(0)), theme, c);
                });
                assert!(!shown(&picture, &all.last().unwrap().does));
                // In a window of the usual size, there is no need to scroll.
                let list = KeyList { title: "Keys".into(), groups, top: 0 };
                let (w, h) = crate::view::WINDOW;
                let picture = draw(w as f32, h as f32 - 34.0, 1.0, |window, theme, c| {
                    list.draw(window, theme.tint(Hue::Project(0)), theme, c);
                });
                assert_eq!(picture.rows.last_top, 0, "{lang:?} {os:?}");
            }
        }
    }
}
