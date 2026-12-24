//! The rest of what is around the panes: the line at the bottom of the window,
//! the tabs at the top for those who have no sidebar, and what opens over the
//! panes.

use crate::agent::State;
use crate::canvas::{Canvas, Cut, Font, Hit};
use crate::color::Rgb;
use crate::pane::Rect;
use crate::sidebar::{Group, TabRow, draw_state};
use crate::theme::{Theme, Tint};

const RADIUS: f32 = 7.0;
/// Of a line of text.
const LINE: f32 = 20.0;

/// The height of the line at the bottom, and of the tabs at the top.
pub const BAR: f32 = 34.0;

/// An agent that waits, for a window without the card in the sidebar.
#[derive(Clone, PartialEq, Debug)]
pub struct WaitingNote {
    pub hit: Hit,
    /// The first one there is room for is shown.
    pub texts: Vec<String>,
}

/// Text that is typed into the line at the bottom.
#[derive(Clone, PartialEq, Debug)]
pub struct Input {
    pub label: String,
    pub text: String,
}

/// The line at the bottom: where the user is, and what the agents do.
#[derive(Clone, PartialEq, Debug)]
pub struct StatusLine {
    pub project: String,
    pub path: String,
    pub agents: String,
    pub waiting: Option<WaitingNote>,
    /// In place of all that.
    pub input: Option<Input>,
    /// What yagura waits for, and what can be done about it. The rest stays.
    pub mode: Option<(String, String)>,
}

impl StatusLine {
    pub fn draw(&self, bar: Rect, tint: &Tint, c: &mut Canvas, theme: &Theme) {
        c.fill(bar, tint.color);
        let middle = bar.y + bar.h / 2.0;
        let padding = c.px(if bar.w < c.px(560.0) { 10.0 } else { 16.0 });
        let (mut left, mut right) = (bar.x, bar.x + bar.w);
        // A part of another color at the left end, or the right one.
        let part = |x: f32, w: f32, color: Rgb, c: &mut Canvas| {
            c.fill(Rect { x: x.round(), w: w.round(), ..bar }, color);
        };
        let first = |text: &str, color: Rgb, ink: Rgb, left: f32, c: &mut Canvas| {
            let room = ((bar.w * 0.45) - 2.0 * padding).max(0.0);
            let text_w = c.width(text, Font::BOLD).min(room);
            part(left, text_w + 2.0 * padding, color, c);
            c.text(text, Font::BOLD, ink, left + padding, middle, text_w + 1.0);
            (left + text_w + 2.0 * padding).round()
        };

        if let Some(input) = &self.input {
            left = first(&input.label, tint.ink, tint.color, left, c);
            draw_input(&input.text, left + padding, middle, right - padding, tint.ink, c);
            return;
        }
        if let Some((mode, _)) = &self.mode {
            left = first(mode, tint.ink, tint.color, left, c);
        }
        left = first(&self.project, tint.pale, tint.pale_ink, left, c);
        if let Some(note) = &self.waiting {
            let room = right - left - 2.0 * padding;
            let mark_w = c.px(16.0);
            let widths: Vec<f32> =
                note.texts.iter().map(|text| c.width(text, Font::BOLD) + mark_w).collect();
            // At least half of the line is for where the user is.
            let fits = widths.iter().position(|w| *w <= room * 0.6).unwrap_or(widths.len() - 1);
            let text_w = widths[fits].min(room.max(0.0));
            let w = text_w + 2.0 * padding;
            part(right - w, w, theme.amber, c);
            c.click(Rect { x: right - w, w, ..bar }, note.hit);
            c.dot(right - w + padding + c.px(5.0), middle, theme.amber_ink);
            let (x, text) = (right - w + padding + mark_w, &note.texts[fits]);
            c.text(text, Font::BOLD, theme.amber_ink, x, middle, text_w - mark_w + 1.0);
            right -= w;
        }
        let end = self.mode.as_ref().map_or(&self.agents, |(_, hint)| hint);
        let end_w = c.width(end, Font::NORMAL);
        if !end.is_empty() && end_w + 2.0 * padding <= right - left {
            c.text(end, Font::NORMAL, tint.ink, right - padding - end_w, middle, end_w + 1.0);
            right -= end_w + 2.0 * padding;
        }
        let x = left + padding;
        // The end of a path says more than its beginning.
        c.text_cut(&self.path, Font::NORMAL, tint.ink, x, middle, right - x - padding, Cut::Start);
    }
}

/// Text that is being typed, with a cursor at its end. The end is what stays in
/// view.
fn draw_input(text: &str, x: f32, middle: f32, right: f32, ink: Rgb, c: &mut Canvas) {
    let caret_w = (c.m.cell.0 * 0.9).round();
    let room = (right - x - caret_w - 2.0).max(0.0);
    let w = c.width(text, Font::NORMAL).min(room);
    c.text_cut(text, Font::NORMAL, ink, x, middle, w + 1.0, Cut::Start);
    let h = c.m.cell.1;
    let caret =
        Rect { x: (x + w + 1.0).round(), y: (middle - h / 2.0).round(), w: caret_w, h };
    c.fill(caret, ink);
    c.picture.caret = Some(caret);
}

/// The tabs in a row at the top.
pub struct TopTabs<'a> {
    pub groups: &'a [Group],
    pub new_tab: &'a str,
}

impl TopTabs<'_> {
    pub fn draw(&self, bar: Rect, theme: &Theme, c: &mut Canvas) {
        c.fill(bar, theme.sidebar);
        c.click(bar, Hit::Nothing);
        let gap = c.px(4.0);
        let button_w = c.width(self.new_tab, Font::NORMAL) + c.px(24.0);
        let room = bar.w - button_w - gap;
        let count: usize = self.groups.iter().map(|group| group.tabs.len()).sum();
        let each = (room / count.max(1) as f32).min(c.px(190.0));
        let middle = bar.y + bar.h / 2.0;
        let start = |i: usize| bar.x + gap + i as f32 * each;
        let mut tabs = Vec::with_capacity(count);
        for group in self.groups {
            c.picture.places.project(start(tabs.len()));
            for tab in &group.tabs {
                let x = start(tabs.len());
                c.picture.places.tab(x, x + each);
                tabs.push((x, group.color, tab));
            }
        }
        for (x, color, tab) in tabs {
            c.click(Rect { x, w: each, ..bar }, Hit::Tab(tab.index));
            let pill = Rect {
                x: x.round(),
                y: bar.y + c.px(4.0),
                w: (each - gap).round().max(1.0),
                h: bar.h - c.px(8.0),
            };
            self.draw_tab(pill, middle, tab, theme.project(color), theme, c);
        }
        let x = start(count);
        let button = Rect { x, w: button_w, ..bar };
        c.click(button, Hit::NewTab);
        let left = x + c.px(12.0);
        c.text(self.new_tab, Font::NORMAL, theme.soft_text, left, middle, button_w - c.px(12.0));
    }

    fn draw_tab(
        &self,
        pill: Rect,
        middle: f32,
        tab: &TabRow,
        tint: &Tint,
        theme: &Theme,
        c: &mut Canvas,
    ) {
        if tab.selected {
            c.round(pill, tint.color, c.px(RADIUS));
        }
        let ink = tab.selected.then_some(tint.ink);
        let font = if tab.selected { Font::BOLD } else { Font::NORMAL };
        let number = (tab.index + 1).to_string();
        let number_w = c.width(&number, font);
        let number_color = ink.unwrap_or(tint.color);
        let padding = c.px(10.0);
        let (gap, mark_w) = (c.px(7.0), c.px(12.0));
        let marked = tab.state != State::Idle;
        let named = pill.w >= 2.0 * padding + number_w + gap + mark_w;
        let roomy = pill.w >= 2.0 * padding + number_w + 2.0 * gap + mark_w + c.px(36.0);
        if marked && !roomy {
            // A mark would leave nothing of the name: a line under the tab says it.
            let line = Rect {
                x: pill.x + c.px(3.0),
                y: pill.y + pill.h - c.px(3.0),
                w: pill.w - c.px(6.0),
                h: c.px(2.0),
            };
            let color = match tab.state {
                State::NeedsInput => Some(ink.unwrap_or(theme.waiting)),
                State::Done => Some(ink.unwrap_or(theme.done)),
                _ => None,
            };
            if let (Some(color), true) = (color, line.w > 0.0) {
                c.fill(line, color);
            }
        }
        if !named {
            // Only room for the number, or not even that.
            let w = number_w.min(pill.w);
            c.text(&number, font, number_color, pill.x + (pill.w - w) / 2.0, middle, w + 1.0);
            return;
        }
        let mut x = pill.x + padding;
        let mut right = pill.x + pill.w - padding;
        c.text(&number, font, number_color, x, middle, number_w + 1.0);
        x += number_w + gap;
        if marked && roomy {
            draw_state(tab.state, x + mark_w / 2.0, middle, ink, tint, theme, c);
            x += mark_w + gap;
        }
        let time_w = c.width(&tab.time, Font::SMALL);
        if tab.state == State::NeedsInput && time_w > 0.0 && right - x > time_w + c.px(60.0) {
            let color = ink.unwrap_or(theme.soft_text);
            c.text(&tab.time, Font::SMALL, color, right - time_w, middle, time_w + 1.0);
            right -= time_w + gap;
        }
        let color = ink.unwrap_or(theme.text);
        c.text(&tab.name, font, color, x, middle, right - x);
    }
}

/// A rectangle over everything else.
fn panel(rect: Rect, theme: &Theme, c: &mut Canvas) {
    c.glow(rect, [0; 3], 0.45, c.px(30.0));
    c.round(rect, theme.panel, c.px(9.0));
    c.frame(rect, theme.line, c.m.thin(), c.px(9.0));
    c.click(rect, Hit::Popup);
}

/// A list to choose from, or only to read.
#[derive(Clone, PartialEq, Debug)]
pub struct List {
    pub title: String,
    /// What the user has typed to find something in it.
    pub query: Option<String>,
    pub rows: Vec<ListRow>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ListRow {
    /// A number or a key.
    pub key: String,
    pub text: String,
    pub detail: String,
    pub state: State,
    /// Of the project.
    pub color: Option<usize>,
    pub selected: bool,
}

const LIST_ROW: f32 = 26.0;
const LIST_HEAD: f32 = 42.0;

impl List {
    /// How many rows fit into a window that high.
    pub fn room(window_h: f32, m: &crate::canvas::Metrics) -> usize {
        let rows = (window_h - m.px(2.0 * 24.0 + LIST_HEAD + 8.0)) / m.px(LIST_ROW);
        (rows.max(1.0)) as usize
    }

    pub fn draw(&self, window: Rect, tint: &Tint, theme: &Theme, c: &mut Canvas) {
        let w = (window.w * 0.6).clamp(c.px(300.0), c.px(620.0)).min(window.w - c.px(16.0));
        let h = c.px(LIST_HEAD) + self.rows.len() as f32 * c.px(LIST_ROW) + c.px(8.0);
        let rect = Rect {
            x: (window.x + (window.w - w) / 2.0).round(),
            y: window.y + c.px(24.0).min(((window.h - h) / 2.0).max(0.0)).round(),
            w: w.round(),
            h,
        };
        panel(rect, theme, c);
        let padding = c.px(16.0).min(w * 0.05).round();
        let (left, right) = (rect.x + padding, rect.x + rect.w - padding);
        let middle = rect.y + c.px(LIST_HEAD / 2.0);
        match &self.query {
            Some(query) => {
                let mut x = left;
                if !self.title.is_empty() {
                    let title_w = c.width(&self.title, Font::BOLD).min(w / 2.0);
                    c.text(&self.title, Font::BOLD, tint.text, x, middle, title_w + 1.0);
                    x += title_w + c.px(12.0);
                }
                draw_input(query, x, middle, right, theme.text, c);
            }
            None => c.text(&self.title, Font::BOLD, tint.text, left, middle, right - left),
        }
        let line = Rect { x: rect.x, y: rect.y + c.px(LIST_HEAD - 4.0), w: rect.w, h: c.m.thin() };
        c.fill(line, theme.line);
        let keys_w = self.rows.iter().map(|row| c.width(&row.key, Font::BOLD)).fold(0.0, f32::max);
        for (i, row) in self.rows.iter().enumerate() {
            let place = Rect {
                x: rect.x + c.px(5.0),
                y: rect.y + c.px(LIST_HEAD) + i as f32 * c.px(LIST_ROW),
                w: rect.w - c.px(10.0),
                h: c.px(LIST_ROW),
            };
            c.click(Rect { x: rect.x, w: rect.w, ..place }, Hit::Choice(i));
            row.draw(place, (left, right), keys_w, tint, theme, c);
        }
    }
}

impl ListRow {
    fn draw(
        &self,
        place: Rect,
        (left, right): (f32, f32),
        keys_w: f32,
        tint: &Tint,
        theme: &Theme,
        c: &mut Canvas,
    ) {
        let own = self.color.map_or(tint, |color| theme.project(color));
        if self.selected {
            c.round(place, own.color, c.px(5.0));
        }
        let ink = self.selected.then_some(own.ink);
        let middle = place.y + place.h / 2.0;
        let mut x = left;
        c.text(&self.key, Font::BOLD, ink.unwrap_or(theme.text), x, middle, keys_w + 1.0);
        x += keys_w + c.px(12.0);
        if self.color.is_some() {
            draw_state(self.state, x + c.px(6.0), middle, ink, own, theme, c);
            x += c.px(22.0);
        }
        let mut room = right - x;
        let detail_w = c.width(&self.detail, Font::SMALL);
        if detail_w > 0.0 && detail_w + c.px(80.0) <= room {
            let color = ink.unwrap_or(own.color);
            c.text(&self.detail, Font::SMALL, color, right - detail_w, middle, detail_w + 1.0);
            room -= detail_w + c.px(10.0);
        }
        c.text(&self.text, Font::NORMAL, ink.unwrap_or(theme.text), x, middle, room);
    }
}

/// The question before something is closed.
#[derive(Clone, PartialEq, Debug)]
pub struct Question {
    pub text: String,
    pub cancel: &'static str,
    pub close: &'static str,
}

impl Question {
    pub fn draw(&self, window: Rect, theme: &Theme, c: &mut Canvas) {
        let w = (window.w * 0.6).clamp(c.px(300.0), c.px(560.0)).min(window.w - c.px(16.0));
        let padding = c.px(20.0).min(w * 0.06).round();
        let inner = w - 2.0 * padding;
        let mut lines = wrap(&self.text, Font::NORMAL, inner, c);
        // The buttons stay on the screen, however long the question is.
        let room = window.h - c.px(20.0 + 14.0 + 32.0 + 18.0);
        lines.truncate(((room / c.px(LINE)) as usize).max(1));
        let text_h = lines.len() as f32 * c.px(LINE);
        let h = c.px(18.0) + text_h + c.px(16.0 + 30.0 + 16.0);
        let rect = Rect {
            x: (window.x + (window.w - w) / 2.0).round(),
            y: (window.y + ((window.h - h) / 2.0).max(0.0)).round(),
            w: w.round(),
            h: h.min(window.h),
        };
        panel(rect, theme, c);
        for (i, line) in lines.iter().enumerate() {
            let middle = rect.y + c.px(18.0) + (i as f32 + 0.5) * c.px(LINE);
            c.text(line, Font::NORMAL, theme.text, rect.x + padding, middle, inner + 1.0);
        }
        // From the right: the one that closes, and next to it the way back.
        let top = rect.y + rect.h - c.px(16.0 + 30.0);
        let mut right = rect.x + rect.w - padding;
        let most = (inner - c.px(10.0)) / 2.0;
        for (label, closes) in [(self.close, true), (self.cancel, false)] {
            let text_w = c.width(label, Font::BOLD);
            let button_w = (text_w + c.px(28.0)).min(most).round();
            let button = Rect { x: right - button_w, y: top, w: button_w, h: c.px(30.0) };
            let (color, ink) =
                if closes { (theme.text, theme.panel) } else { (theme.line, theme.text) };
            if closes {
                c.round(button, color, c.px(6.0));
            } else {
                c.frame(button, color, c.m.thin(), c.px(6.0));
            }
            let room = button_w - c.px(12.0);
            let x = button.x + ((button_w - text_w) / 2.0).max(c.px(6.0));
            c.text(label, Font::BOLD, ink, x, button.y + button.h / 2.0, room.min(text_w + 1.0));
            c.click(button, Hit::Confirm(closes));
            right = button.x - c.px(10.0);
        }
    }
}

/// What is wrong with the settings file: a strip below the panes, which give up
/// the room for it, so it does not cover what a program shows.
#[derive(Clone, PartialEq, Debug)]
pub struct Notice {
    pub lines: Vec<String>,
    /// The file is not in use because of it.
    pub severe: bool,
}

impl Notice {
    pub fn height(lines: usize, m: &crate::canvas::Metrics) -> f32 {
        m.px(lines as f32 * LINE + 14.0)
    }

    pub fn draw(&self, strip: Rect, theme: &Theme, c: &mut Canvas) {
        c.fill(strip, theme.panel);
        c.fill(Rect { h: c.m.thin(), ..strip }, theme.line);
        c.click(strip, Hit::Nothing);
        let left = strip.x + c.px(14.0);
        let right = strip.x + strip.w - c.px(40.0);
        for (i, line) in self.lines.iter().enumerate() {
            let middle = strip.y + c.px(7.0) + (i as f32 + 0.5) * c.px(LINE);
            if i == 0 {
                let color = if self.severe { theme.mistake } else { theme.text };
                c.text("!", Font::BOLD, color, left, middle, c.m.cell.0 * 1.5);
                c.text("×", Font::NORMAL, theme.text, right + c.px(14.0), middle, c.m.cell.0 * 2.0);
            }
            let x = left + c.px(20.0);
            c.text(line, Font::NORMAL, theme.text, x, middle, right - x);
        }
        let close = Rect { x: right, y: strip.y, w: c.px(40.0), h: c.px(14.0 + LINE) };
        c.click(close, Hit::CloseNotice);
    }
}

/// Breaks a text into lines: at spaces, and between characters of scripts that
/// have none, but not before a mark that closes something.
fn wrap(text: &str, font: Font, width: f32, c: &mut Canvas) -> Vec<String> {
    let closes = |c: char| "。、，．？！」』）】…".contains(c);
    let mut pieces: Vec<String> = Vec::new();
    let mut last = ' ';
    for ch in text.chars() {
        let new = last == ' ' && ch != ' ' || !ch.is_ascii() && !closes(ch) && last != '“';
        match pieces.last_mut() {
            Some(piece) if !(new || !last.is_ascii() && ch.is_ascii() && ch != ' ') => {
                piece.push(ch);
            }
            _ => pieces.push(ch.to_string()),
        }
        last = ch;
    }
    let mut lines = vec![String::new()];
    for piece in pieces {
        let line = lines.last_mut().expect("there is always a line");
        let longer = format!("{line}{piece}");
        if c.width(longer.trim_end(), font) <= width {
            *line = longer;
            continue;
        }
        if !line.is_empty() {
            lines.push(String::new());
        }
        // Longer than a line on its own, such as a path.
        for ch in piece.chars() {
            let line = lines.last_mut().expect("there is always a line");
            let longer = format!("{line}{ch}");
            if line.is_empty() || c.width(&longer, font) <= width {
                *line = longer;
            } else {
                lines.push(ch.to_string());
            }
        }
    }
    lines.iter().map(|line| line.trim_end().to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::tests::{Monospace, metrics};
    use crate::canvas::{Label, Measure, Picture};
    use crate::color::Palette;

    const SIZES: [(f32, f32); 6] =
        [(1100.0, 750.0), (2560.0, 1400.0), (640.0, 400.0), (300.0, 200.0), (150.0, 90.0), (60.0, 40.0)];

    fn draw(w: f32, h: f32, scale: f32, what: impl Fn(Rect, &Theme, &mut Canvas)) -> Picture {
        let theme = Theme::new(&Palette::default());
        let m = metrics(scale);
        let mut measure = Monospace(m.font_px);
        let mut c = Canvas::new(m, &mut measure);
        what(Rect { x: 0.0, y: 0.0, w: w * scale, h: h * scale }, &theme, &mut c);
        c.picture
    }

    fn right_of(label: &Label, scale: f32) -> f32 {
        label.x + Monospace(15.0 * scale).width(&label.text, label.font).min(label.width)
    }

    /// Labels of one line do not run into each other or out of the window.
    fn check(picture: &Picture, w: f32, scale: f32) {
        for layer in &picture.layers {
            for (i, a) in layer.labels.iter().enumerate() {
                assert!(a.x >= -1.0 && right_of(a, scale) <= w * scale + 1.0, "{a:?} in {w}");
                for b in &layer.labels[i + 1..] {
                    let apart = right_of(a, scale) <= b.x + 1.0 || right_of(b, scale) <= a.x + 1.0;
                    assert!(apart || a.middle != b.middle, "{a:?} and {b:?} in {w}");
                }
            }
        }
    }

    fn status() -> StatusLine {
        StatusLine {
            project: "harbor".into(),
            path: "~/src/harbor".into(),
            agents: "2 working, 1 done".into(),
            waiting: None,
            input: None,
            mode: None,
        }
    }

    #[test]
    fn the_status_line_fits_every_window() {
        let long = "とても長い名前のプロジェクト and more ".repeat(5);
        let note = WaitingNote {
            hit: Hit::MoreWaiting,
            texts: vec![long.clone(), "3 waiting".into(), "3".into()],
        };
        let input = |text: &str| Some(Input { label: "Search:".into(), text: text.into() });
        for line in [
            status(),
            StatusLine { project: long.clone(), path: long.clone(), ..status() },
            StatusLine { waiting: Some(note.clone()), ..status() },
            StatusLine { mode: Some(("Ctrl+B".into(), "Esc to cancel".into())), ..status() },
            StatusLine { input: input(""), ..status() },
            StatusLine { input: input(&long), waiting: Some(note), ..status() },
        ] {
            for (w, _) in SIZES {
                for scale in [1.0, 1.5, 2.0] {
                    let picture = draw(w, BAR, scale, |bar, theme, c| {
                        line.draw(bar, theme.project(0), c, theme);
                    });
                    check(&picture, w, scale);
                    assert_eq!(picture.caret.is_some(), line.input.is_some());
                }
            }
        }
    }

    #[test]
    fn the_status_line_gives_up_what_matters_least() {
        let note = WaitingNote {
            hit: Hit::Waiting { tab: 1, pane: 5 },
            texts: vec!["Split the settings 2 min".into(), "1 waiting".into(), "1".into()],
        };
        let line = StatusLine { waiting: Some(note), ..status() };
        let shown = |w: f32| -> Vec<String> {
            let picture =
                draw(w, BAR, 1.0, |bar, theme, c| line.draw(bar, theme.project(0), c, theme));
            assert_eq!(picture.hit(w as f64 - 5.0, 5.0), Some(Hit::Waiting { tab: 1, pane: 5 }));
            picture.layers[0].labels.iter().map(|label| label.text.clone()).collect()
        };
        assert_eq!(
            shown(1100.0),
            ["harbor", "Split the settings 2 min", "2 working, 1 done", "~/src/harbor"]
        );
        assert_eq!(shown(420.0), ["harbor", "1 waiting", "2 working, 1 done", "~/src/harbor"]);
        assert_eq!(shown(320.0), ["harbor", "1 waiting", "~/src/harbor"]);
        assert_eq!(shown(150.0), ["harbor", "1"]);
    }

    fn row(index: usize, state: State) -> TabRow {
        TabRow {
            index,
            name: "Split the settings".into(),
            state,
            time: "2m".into(),
            activity: String::new(),
            selected: index == 1,
        }
    }

    #[test]
    fn tabs_at_the_top_share_the_window() {
        let states = [State::Idle, State::Working, State::NeedsInput, State::Done];
        for count in [1, 6, 45] {
            let rows: Vec<TabRow> = (0..count).map(|i| row(i, states[i % 4])).collect();
            let groups = rows.chunks(count.div_ceil(3)).enumerate().map(|(color, tabs)| Group {
                name: "harbor".into(),
                color,
                tabs: tabs.to_vec(),
            });
            let groups: Vec<_> = groups.collect();
            for (w, _) in SIZES {
                let picture = draw(w, BAR, 1.0, |bar, theme, c| {
                    TopTabs { groups: &groups, new_tab: "+" }.draw(bar, theme, c);
                });
                let hits = picture.hits.iter().filter(|(rect, hit)| {
                    assert!(rect.x + rect.w <= w.max(110.0), "{hit:?} in {w}");
                    matches!(hit, Hit::Tab(_))
                });
                if w >= 150.0 {
                    check(&picture, w, 1.0);
                    assert_eq!(hits.count(), count);
                    assert_eq!(picture.places.tabs.len(), count);
                    assert_eq!(picture.places.projects.len(), groups.len());
                    assert!(picture.hits.iter().any(|(_, hit)| *hit == Hit::NewTab));
                }
            }
        }
    }

    #[test]
    fn popups_fit_every_window() {
        let long = "Find the slow query. 遅い問い合わせを探す。".repeat(12);
        let row = |i: usize| ListRow {
            key: i.to_string(),
            text: if i == 2 { long.clone() } else { "Retry uploads".into() },
            detail: "harbor".into(),
            state: State::Working,
            color: Some(i),
            selected: i == 1,
        };
        for (w, h) in SIZES {
            for scale in [1.0, 2.0] {
                let picture = draw(w, h, scale, |window, theme, c| {
                    let rows = List::room(window.h, &c.m).min(12);
                    let list = List {
                        title: "Shell".into(),
                        query: Some("up".into()),
                        rows: (0..rows).map(row).collect(),
                    };
                    list.draw(window, theme.project(0), theme, c);
                });
                if h >= 90.0 {
                    let bottom = picture.hits.iter().map(|(rect, _)| rect.y + rect.h);
                    assert!(bottom.fold(0.0, f32::max) <= h * scale, "in {w} by {h}");
                }
                if w >= 150.0 {
                    check(&picture, w, scale);
                }
                let picture = draw(w, h, scale, |window, theme, c| {
                    let question =
                        Question { text: long.clone(), cancel: "Esc  Cancel", close: "Enter  Close" };
                    question.draw(window, theme, c);
                });
                for answer in [true, false] {
                    let button =
                        picture.hits.iter().find(|(_, hit)| *hit == Hit::Confirm(answer)).unwrap();
                    if h >= 90.0 {
                        assert!(button.0.y >= 0.0 && button.0.y + button.0.h <= h * scale);
                    }
                }
                if w >= 150.0 {
                    check(&picture, w, scale);
                }
            }
        }
    }

    #[test]
    fn text_is_broken_where_it_may_be() {
        let mut measure = Monospace(15.0);
        let mut c = Canvas::new(metrics(1.0), &mut measure);
        // Ten characters.
        let mut wrap = |text: &str| wrap(text, Font::NORMAL, 90.5, &mut c);
        assert_eq!(wrap("one two three"), ["one two", "three"]);
        assert_eq!(wrap("a b"), ["a b"]);
        assert_eq!(wrap(""), [""]);
        assert_eq!(wrap("/home/me/src/app"), ["/home/me/s", "rc/app"]);
        assert_eq!(wrap("これを閉じる。"), ["これを閉じ", "る。"]);
        assert_eq!(wrap("五文字です。"), ["五文字で", "す。"]);
        assert_eq!(wrap("「vim」を閉じる"), ["「vim」を", "閉じる"]);
    }
}
