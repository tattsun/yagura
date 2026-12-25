//! The rest of what is around the panes: the line at the bottom of the window,
//! the tabs at the top for those who have no sidebar, and what opens over the
//! panes.

use crate::agent::State;
use crate::canvas::{Canvas, Cut, Font, Hit};
use crate::color::Rgb;
use crate::keys::{caps_width, draw_caps, draw_caps_on_key};
use crate::lang::Hints;
use crate::news::Pill;
use crate::pane::Rect;
use crate::sidebar::{Button, Group, TabRow, draw_state, fade};
use crate::theme::{Hue, Theme, Tint};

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
    /// What there is to say about it, behind it.
    pub note: Option<&'static str>,
}

/// The line at the bottom: where the user is, and what the agents do.
#[derive(Clone, PartialEq, Debug)]
pub struct StatusLine {
    pub project: String,
    pub path: String,
    pub agents: String,
    pub waiting: Option<WaitingNote>,
    /// About updates, at the right end.
    pub update: Option<Pill>,
    /// In place of all that.
    pub input: Option<Input>,
    /// What yagura waits for.
    pub mode: Option<String>,
    /// What can be done right now, in place of what the agents do.
    pub hints: Hints,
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
            right -= draw_hints(&self.hints, right - padding, (right - left) * 0.6, middle, tint, c);
            let mut x = left + padding;
            x += draw_input(&input.text, x, middle, right - padding, tint.ink, c) + c.px(8.0);
            if let Some(note) = input.note.filter(|_| x < right - padding) {
                c.text(note, Font::NORMAL, tint.soft_ink, x, middle, right - padding - x);
            }
            return;
        }
        if let Some(mode) = &self.mode {
            left = first(mode, tint.ink, tint.color, left, c);
        }
        left = first(&self.project, tint.pale, tint.pale_ink, left, c);
        if let Some(pill) = &self.update {
            right -= pill.draw(bar, (right - left) * 0.5, padding, tint, c);
        }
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
        right -= draw_hints(&self.hints, right - padding, right - left - 2.0 * padding, middle, tint, c);
        let agents_w = c.width(&self.agents, Font::NORMAL);
        if self.hints.is_empty() && agents_w > 0.0 && agents_w + 2.0 * padding <= right - left {
            let x = right - padding - agents_w;
            c.text(&self.agents, Font::NORMAL, tint.ink, x, middle, agents_w + 1.0);
            right -= agents_w + padding;
        }
        let (x, right) = (left + padding, right - padding);
        // The end of a path says more than its beginning.
        if right - x >= c.width(&self.path, Font::NORMAL).min(8.0 * c.m.cell.0) {
            c.text_cut(&self.path, Font::NORMAL, tint.ink, x, middle, right - x, Cut::Start);
        }
    }
}

/// Keys and what they do, in a line that ends at `right`. One without a key is
/// only something to say. If they are wider than `room`, those before the last one
/// are left out first. Returns how much of the line they take, with a gap before
/// them.
fn draw_hints(hints: &Hints, right: f32, room: f32, middle: f32, tint: &Tint, c: &mut Canvas) -> f32 {
    let gap = c.px(18.0);
    // The width of a key is with the space after it.
    let mut shown: Vec<(&str, f32, &str, f32)> = Vec::new();
    for (key, does) in hints {
        let key_w = if key.is_empty() { 0.0 } else { c.width(key, Font::BOLD) + c.px(6.0) };
        shown.push((key, key_w, does, c.width(does, Font::NORMAL)));
    }
    let width = |shown: &[(&str, f32, &str, f32)]| -> f32 {
        shown.iter().map(|(_, key_w, _, does_w)| key_w + does_w + gap).sum()
    };
    while !shown.is_empty() && width(&shown) - gap > room {
        shown.remove(shown.len().saturating_sub(2));
    }
    let taken = width(&shown);
    let mut x = right - taken + gap;
    for (key, key_w, does, does_w) in shown {
        c.text(key, Font::BOLD, tint.ink, x, middle, key_w + 1.0);
        x += key_w;
        c.text(does, Font::NORMAL, tint.ink, x, middle, does_w + 1.0);
        x += does_w + gap;
    }
    taken
}

/// Text that is being typed, with a cursor at its end. The end is what stays in
/// view. Returns how wide it is with the cursor.
fn draw_input(text: &str, x: f32, middle: f32, right: f32, ink: Rgb, c: &mut Canvas) -> f32 {
    let caret_w = (c.m.cell.0 * 0.9).round();
    let room = (right - x - caret_w - 2.0).max(0.0);
    let w = c.width(text, Font::NORMAL).min(room);
    c.text_cut(text, Font::NORMAL, ink, x, middle, w + 1.0, Cut::Start);
    let h = c.m.cell.1;
    let caret =
        Rect { x: (x + w + 1.0).round(), y: (middle - h / 2.0).round(), w: caret_w, h };
    c.fill(caret, ink);
    c.picture.caret = Some(caret);
    caret.x + caret.w - x
}

/// Left and right of what the button at the end of the tabs says.
const SWITCH_PADDING: f32 = 9.0;

/// The tabs in a row at the top.
pub struct TopTabs<'a> {
    pub groups: &'a [Group],
    pub new_tab: &'a Button,
    /// Puts them in the sidebar.
    pub switch: &'a Button,
}

impl TopTabs<'_> {
    pub fn draw(&self, bar: Rect, theme: &Theme, c: &mut Canvas) {
        /// As wide as a tab gets, and how much of that the words of a button may not
        /// take from it.
        const TAB: (f32, f32) = (190.0, 150.0);
        c.fill(bar, theme.sidebar);
        c.click(bar, Hit::Nothing);
        let gap = c.px(4.0);
        let button_w = c.width("+", Font::NORMAL) + c.px(24.0);
        let count: usize = self.groups.iter().map(|group| group.tabs.len()).sum();
        let room = |switch_w: f32| bar.w - switch_w - button_w - gap;
        // In a very small window, there is a key for it.
        let least = count as f32 * c.px(TAB.1);
        let switch =
            (bar.w >= c.px(180.0)).then(|| self.switch_for(|w| room(w) >= least, c));
        let room = room(switch.as_ref().map_or(0.0, |(_, w)| *w));
        let each = (room / count.max(1) as f32).min(c.px(TAB.0));
        let middle = bar.y + bar.h / 2.0;
        let start = |i: usize| bar.x + gap + i as f32 * each;
        let mut tabs = Vec::with_capacity(count);
        c.picture.places.shown = (bar.x, bar.x + bar.w);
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
            self.draw_tab(pill, middle, tab, theme.tint(color), theme, c);
            c.fade = None;
        }
        let button = Rect { x: start(count), w: button_w, ..bar };
        c.click(button, Hit::NewTab);
        let plate = |all: Rect, c: &Canvas| {
            let (x, w) = (all.x.round(), (all.w - gap).round());
            Rect { x, y: bar.y + c.px(4.0), w, h: bar.h - c.px(8.0) }
        };
        let ink = if self.new_tab.hovered { theme.hovered_ink } else { theme.soft_text };
        if self.new_tab.hovered {
            c.round(plate(button, c), theme.hovered, c.px(RADIUS));
        }
        let left = button.x + (button_w - gap - c.width("+", Font::NORMAL)) / 2.0;
        c.text("+", Font::NORMAL, ink, left, middle, button_w);
        if let Some((switch, w)) = switch {
            // At the end of the window, so that it stays where it is.
            let all = Rect { x: bar.x + bar.w - w, w, ..bar };
            c.click(all, Hit::SwitchList);
            switch.draw(plate(all, c), Hit::SwitchList, c.px(SWITCH_PADDING), theme, c);
        }
    }

    /// The button at the right end with as much of what it says as `fits` allows,
    /// and how wide that is.
    fn switch_for(&self, fits: impl Fn(f32) -> bool, c: &mut Canvas) -> (Button, f32) {
        let Button { mark, label, keys, hovered } = self.switch.clone();
        let none = String::new;
        let mut choices = [(label, keys.clone()), (none(), keys), (none(), none())]
            .map(|(label, keys)| Button { mark, label, keys, hovered })
            .map(|button| {
                let w = button.width(c.px(SWITCH_PADDING), c) + c.px(4.0);
                (button, w)
            })
            .into_iter();
        let last = choices.next_back().expect("there are three");
        choices.find(|(_, w)| fits(*w)).unwrap_or(last)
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
        if tab.gone {
            fade(theme, c);
            c.dashes(pill, tint.color, c.m.thin(), c.px(RADIUS));
        }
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
        let marked = tab.has_mark();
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
                State::Failed => Some(ink.unwrap_or(theme.failed)),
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
            tab.draw_mark(x + mark_w / 2.0, middle, ink, tint, theme, c);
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
pub fn panel(rect: Rect, theme: &Theme, c: &mut Canvas) {
    c.glow(rect, [0; 3], 0.45, c.px(30.0));
    c.round(rect, theme.panel, c.px(9.0));
    c.frame(rect, theme.line, c.m.thin(), c.px(9.0));
    c.click(rect, Hit::Popup);
}

/// A list to choose from.
#[derive(Clone, PartialEq, Debug)]
pub struct List {
    pub title: String,
    /// What the user has typed to find something in it.
    pub query: String,
    pub rows: Vec<ListRow>,
    /// What it says if there are no rows.
    pub nothing: &'static str,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ListRow {
    pub number: String,
    pub text: String,
    pub detail: String,
    pub state: State,
    /// Of the place the tab is in. None for a shell to pick.
    pub color: Option<Hue>,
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
        let rows = self.rows.len().max(1);
        let h = c.px(LIST_HEAD) + rows as f32 * c.px(LIST_ROW) + c.px(8.0);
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
        let title_w = c.width(&self.title, Font::BOLD).min(w / 2.0);
        c.text(&self.title, Font::BOLD, tint.text, left, middle, title_w + 1.0);
        draw_input(&self.query, left + title_w + c.px(12.0), middle, right, theme.text, c);
        let line = Rect { x: rect.x, y: rect.y + c.px(LIST_HEAD - 4.0), w: rect.w, h: c.m.thin() };
        c.fill(line, theme.line);
        if self.rows.is_empty() {
            let middle = rect.y + c.px(LIST_HEAD + LIST_ROW / 2.0);
            c.text(self.nothing, Font::NORMAL, theme.soft_text, left, middle, right - left);
        }
        let numbers = self.rows.iter().map(|row| c.width(&row.number, Font::BOLD));
        let numbers_w = numbers.fold(0.0, f32::max);
        for (i, row) in self.rows.iter().enumerate() {
            let place = Rect {
                x: rect.x + c.px(5.0),
                y: rect.y + c.px(LIST_HEAD) + i as f32 * c.px(LIST_ROW),
                w: rect.w - c.px(10.0),
                h: c.px(LIST_ROW),
            };
            c.click(Rect { x: rect.x, w: rect.w, ..place }, Hit::Choice(i));
            row.draw(place, (left, right), numbers_w, tint, theme, c);
        }
    }
}

impl ListRow {
    fn draw(
        &self,
        place: Rect,
        (left, right): (f32, f32),
        numbers_w: f32,
        tint: &Tint,
        theme: &Theme,
        c: &mut Canvas,
    ) {
        let own = self.color.map_or(tint, |color| theme.tint(color));
        if self.selected {
            c.round(place, own.color, c.px(5.0));
        }
        let ink = self.selected.then_some(own.ink);
        let middle = place.y + place.h / 2.0;
        let mut x = left;
        let font = if self.selected { Font::BOLD } else { Font::NORMAL };
        // To the right, as in the sidebar.
        let number_x = x + numbers_w - c.width(&self.number, font);
        let number_ink = if self.selected { own.soft_ink } else { theme.soft_text };
        c.text(&self.number, font, number_ink, number_x, middle, numbers_w + 1.0);
        x += numbers_w + c.px(12.0);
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
        c.text(&self.text, font, ink.unwrap_or(theme.text), x, middle, room);
    }
}

/// The question before something is closed.
#[derive(Clone, PartialEq, Debug)]
pub struct Question {
    pub text: String,
    /// The answers: a key, and what it does.
    pub cancel: (&'static str, &'static str),
    pub close: (&'static str, &'static str),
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
        let answers = [(self.close, true), (self.cancel, false)].map(|((key, label), closes)| {
            Answer { key, label, main: closes, hit: Hit::Confirm(closes) }
        });
        let top = rect.y + rect.h - c.px(16.0 + 30.0);
        draw_answers(&answers, rect.x + rect.w - padding, top, inner, theme, c);
    }
}

/// A button to answer a question with.
pub struct Answer {
    /// Which key does the same. Empty if none does.
    pub key: &'static str,
    pub label: &'static str,
    /// It stands out.
    pub main: bool,
    pub hit: Hit,
}

/// Up to two of them next to each other in `room`, from `right` on.
pub fn draw_answers(
    answers: &[Answer],
    mut right: f32,
    top: f32,
    room: f32,
    theme: &Theme,
    c: &mut Canvas,
) {
    let (side, gap, between) = (c.px(12.0), c.px(8.0), c.px(10.0));
    let labels: Vec<f32> = answers.iter().map(|answer| c.width(answer.label, Font::BOLD)).collect();
    let keys: Vec<f32> = answers
        .iter()
        .map(|answer| if answer.key.is_empty() { 0.0 } else { caps_width(answer.key, c) + gap })
        .collect();
    let all = |widths: &[f32]| widths.iter().map(|w| w + 2.0 * side + between).sum::<f32>() - between;
    // In a small window the keys go first, and then the ends of the labels.
    let keyed = all(&labels) + keys.iter().sum::<f32>() <= room;
    let most = if all(&labels) <= room { room } else { (room - between) / answers.len() as f32 };
    for (i, &Answer { key, label, main, hit }) in answers.iter().enumerate() {
        let (label_w, key_w) = (labels[i], if keyed { keys[i] } else { 0.0 });
        let text_w = key_w + label_w;
        let button_w = (text_w + 2.0 * side).min(most).round();
        let button = Rect { x: right - button_w, y: top, w: button_w, h: c.px(30.0) };
        let middle = button.y + button.h / 2.0;
        let ink = if main {
            c.round(button, theme.key, c.px(6.0));
            theme.key_ink
        } else {
            c.frame(button, theme.line, c.m.thin(), c.px(6.0));
            theme.text
        };
        let mut x = button.x + ((button_w - text_w) / 2.0).max(c.px(6.0));
        let end = button.x + button_w - c.px(6.0);
        if key_w > 0.0 {
            let draw = if main { draw_caps_on_key } else { draw_caps };
            draw(key, x, middle, end, theme, c);
            x += key_w;
        }
        c.text(label, Font::BOLD, ink, x, middle, (end - x).min(label_w + 1.0));
        c.click(button, hit);
        right = button.x - between;
    }
}

impl Pill {
    /// At the right end of the line, no wider than `most` unless that is too little for
    /// the mark. Returns how wide it is.
    fn draw(&self, bar: Rect, most: f32, padding: f32, tint: &Tint, c: &mut Canvas) -> f32 {
        let (mark_w, gap) = (c.px(17.0), c.px(8.0));
        let widths = self.texts.each_ref().map(|text| c.width(text, Font::BOLD));
        let fits = widths.iter().position(|w| 2.0 * padding + mark_w + gap + w <= most);
        let text_w = fits.map_or(0.0, |i| gap + widths[i]);
        let w = (2.0 * padding + mark_w + text_w).min(bar.w).round();
        let place = Rect { x: bar.x + bar.w - w, w, ..bar };
        c.fill(place, tint.pale);
        // Next to the name of the project, or an agent that waits.
        c.fill(Rect { w: c.m.thin(), ..place }, tint.color);
        c.click(place, Hit::AboutUpdate);
        let middle = bar.y + bar.h / 2.0;
        let x = (place.x + padding).round();
        let round = Rect { x, y: (middle - mark_w / 2.0).round(), w: mark_w, h: mark_w };
        c.round(round, tint.pale_ink, mark_w / 2.0);
        let sign_w = c.width(self.mark, Font::SMALL_BOLD);
        let sign_x = x + (mark_w - sign_w) / 2.0;
        let room = sign_w.max(c.m.cell.0) + 1.0;
        c.text(self.mark, Font::SMALL_BOLD, tint.pale, sign_x, middle, room);
        if let Some(i) = fits {
            let x = x + mark_w + gap;
            c.text(&self.texts[i], Font::BOLD, tint.pale_ink, x, middle, widths[i] + 1.0);
        }
        w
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
/// have none, but not where something is quoted before its first character or
/// after its last one.
pub fn wrap(text: &str, font: Font, width: f32, c: &mut Canvas) -> Vec<String> {
    let opens = |c: char| "「『（【".contains(c);
    let closes = |c: char| "。、，．？！」』）】…".contains(c);
    // From here on, most characters are Chinese, Japanese or Korean.
    let free = |c: char| c >= '\u{2e80}';
    let mut pieces: Vec<String> = Vec::new();
    let mut last = ' ';
    for ch in text.chars() {
        let between = (free(last) || free(ch)) && !opens(last) && !closes(ch);
        match pieces.last_mut() {
            Some(piece) if ch == ' ' || last != ' ' && !between => piece.push(ch),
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
pub mod tests {
    use super::*;
    use crate::canvas::tests::{Monospace, metrics};
    use crate::canvas::{Label, Measure, Picture, TabsAt};
    use crate::color::Palette;
    use crate::lang::Lang;
    use crate::sidebar::tests::button;

    pub const SIZES: [(f32, f32); 6] =
        [(1100.0, 750.0), (2560.0, 1400.0), (640.0, 400.0), (300.0, 200.0), (150.0, 90.0), (60.0, 40.0)];

    pub fn draw(w: f32, h: f32, scale: f32, what: impl Fn(Rect, &Theme, &mut Canvas)) -> Picture {
        draw_in(&Theme::new(&Palette::default()), w, h, scale, what)
    }

    fn draw_in(
        theme: &Theme,
        w: f32,
        h: f32,
        scale: f32,
        what: impl Fn(Rect, &Theme, &mut Canvas),
    ) -> Picture {
        let m = metrics(scale);
        let mut measure = Monospace(m.font_px);
        let mut c = Canvas::new(m, &mut measure);
        what(Rect { x: 0.0, y: 0.0, w: w * scale, h: h * scale }, theme, &mut c);
        c.picture
    }

    fn right_of(label: &Label, scale: f32) -> f32 {
        label.x + Monospace(15.0 * scale).width(&label.text, label.font).min(label.width)
    }

    /// Labels of one line do not run into each other or out of the window.
    pub fn check(picture: &Picture, w: f32, scale: f32) {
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
            update: None,
            input: None,
            mode: None,
            hints: Hints::new(),
        }
    }

    #[test]
    fn the_status_line_fits_every_window() {
        let long = "とても長い名前のプロジェクト and more ".repeat(5);
        let note = WaitingNote {
            hit: Hit::MoreWaiting,
            texts: vec![long.clone(), "3 waiting".into(), "3".into()],
        };
        let input = |text: &str| {
            Some(Input { label: "Search:".into(), text: text.into(), note: Some("no match") })
        };
        let hints = || Lang::En.search_hints();
        for line in [
            status(),
            StatusLine { project: long.clone(), path: long.clone(), ..status() },
            StatusLine { waiting: Some(note.clone()), ..status() },
            StatusLine { mode: Some("Ctrl+B".into()), hints: Lang::Ja.prefix_hints(), ..status() },
            StatusLine { hints: Lang::En.copy_hints(), ..status() },
            StatusLine { input: input(""), hints: hints(), ..status() },
            StatusLine { input: input(&long), waiting: Some(note), hints: hints(), ..status() },
        ] {
            for (w, _) in SIZES {
                for scale in [1.0, 1.5, 2.0] {
                    let picture = draw(w, BAR, scale, |bar, theme, c| {
                        line.draw(bar, theme.tint(Hue::Project(0)), c, theme);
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
                draw(w, BAR, 1.0, |bar, theme, c| line.draw(bar, theme.tint(Hue::Project(0)), c, theme));
            assert_eq!(picture.hit(w as f64 - 5.0, 5.0), Some(Hit::Waiting { tab: 1, pane: 5 }));
            picture.layers[0].labels.iter().map(|label| label.text.clone()).collect()
        };
        assert_eq!(
            shown(1100.0),
            ["harbor", "Split the settings 2 min", "2 working, 1 done", "~/src/harbor"]
        );
        assert_eq!(shown(420.0), ["harbor", "1 waiting", "2 working, 1 done"]);
        assert_eq!(shown(320.0), ["harbor", "1 waiting", "~/src/harbor"]);
        assert_eq!(shown(150.0), ["harbor", "1"]);
    }

    #[test]
    fn the_way_out_stays_the_longest() {
        let line = StatusLine { hints: Lang::En.copy_hints(), ..status() };
        let shown = |w: f32| -> Vec<String> {
            let picture =
                draw(w, BAR, 1.0, |bar, theme, c| line.draw(bar, theme.tint(Hue::Project(0)), c, theme));
            let bold = picture.layers[0].labels.iter().filter(|label| label.font.bold);
            bold.map(|label| label.text.clone()).skip(1).collect()
        };
        assert_eq!(shown(1100.0), ["Space", "Enter", "/", "n", "Esc"]);
        assert_eq!(shown(420.0), ["Space", "Enter", "Esc"]);
        assert_eq!(shown(200.0), ["Esc"]);
    }

    fn row(index: usize, state: State) -> TabRow {
        TabRow {
            index,
            name: "Split the settings".into(),
            state,
            time: "2m".into(),
            activity: String::new(),
            resumes: index == 0,
            selected: index == 1,
            gone: index == 2,
        }
    }

    #[test]
    fn tabs_at_the_top_share_the_window() {
        let states =
            [State::Idle, State::Resting, State::Working, State::NeedsInput, State::Done];
        for count in [1, 6, 45] {
            let rows: Vec<TabRow> = (0..count).map(|i| row(i, states[i % 5])).collect();
            let groups = rows.chunks(count.div_ceil(3)).enumerate().map(|(color, tabs)| Group {
                name: "harbor".into(),
                color: Hue::Project(color),
                tabs: tabs.to_vec(),
            });
            let groups: Vec<_> = groups.collect();
            for (w, _) in SIZES {
                let picture = draw(w, BAR, 1.0, |bar, theme, c| {
                    let new_tab = &button(None, "New tab", "Ctrl+B c");
                    let switch = &button(Some(TabsAt::Left), "Sidebar", "Ctrl+Shift+B");
                    TopTabs { groups: &groups, new_tab, switch }.draw(bar, theme, c);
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

    /// The button that puts the tabs in the sidebar is at the right end whatever is
    /// open, and says as much as the tabs leave room for.
    #[test]
    fn the_tabs_at_the_top_can_go_back_to_the_sidebar() {
        let said = |count: usize, w: f32| -> Vec<String> {
            let tabs = (0..count).map(|i| row(i, State::Idle)).collect();
            let groups = [Group { name: "harbor".into(), color: Hue::Project(0), tabs }];
            let picture = draw(w, BAR, 1.0, |bar, theme, c| {
                let new_tab = &button(None, "New tab", "Ctrl+B c");
                let switch = &button(Some(TabsAt::Left), "Sidebar", "Ctrl+Shift+B");
                TopTabs { groups: &groups, new_tab, switch }.draw(bar, theme, c);
            });
            assert_eq!(picture.hit(w as f64 - 1.0, 0.0), Some(Hit::SwitchList), "{count} in {w}");
            let labels = picture.layers[0].labels.iter().map(|label| label.text.clone());
            labels.filter(|text| text.contains("Sidebar") || text.contains("Ctrl")).collect()
        };
        assert_eq!(said(2, 1240.0), ["Sidebar", "Ctrl+Shift+B"]);
        assert_eq!(said(6, 1240.0), ["Ctrl+Shift+B"]);
        assert_eq!(said(12, 1240.0), [""; 0]);
        assert_eq!(said(45, 640.0), [""; 0]);
        assert_eq!(said(1, 300.0), [""; 0]);
    }

    #[test]
    fn popups_fit_every_window() {
        let long = "Find the slow query. 遅い問い合わせを探す。".repeat(12);
        let row = |i: usize| ListRow {
            number: i.to_string(),
            text: if i == 2 { long.clone() } else { "Retry uploads".into() },
            detail: "harbor".into(),
            state: State::Working,
            color: Some(Hue::Project(i)),
            selected: i == 1,
        };
        for (w, h) in SIZES {
            for scale in [1.0, 2.0] {
                let picture = draw(w, h, scale, |window, theme, c| {
                    let rows = List::room(window.h, &c.m).min(12);
                    let list = List {
                        title: "Shell".into(),
                        query: "up".into(),
                        rows: (0..rows).map(row).collect(),
                        nothing: "Nothing found",
                    };
                    list.draw(window, theme.tint(Hue::Project(0)), theme, c);
                });
                if h >= 90.0 {
                    let bottom = picture.hits.iter().map(|(rect, _)| rect.y + rect.h);
                    assert!(bottom.fold(0.0, f32::max) <= h * scale, "in {w} by {h}");
                }
                if w >= 150.0 {
                    check(&picture, w, scale);
                }
                let picture = draw(w, h, scale, |window, theme, c| {
                    let (cancel, close) = (Lang::Ja.cancel_button(), Lang::Ja.close_button());
                    Question { text: long.clone(), cancel, close }.draw(window, theme, c);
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

    /// Also on the button that stands out, which has the color of a key.
    #[test]
    fn a_key_on_a_button_looks_like_one() {
        let light = Palette { bg: [0xfd, 0xf6, 0xe3], fg: [0x58, 0x6e, 0x75], ..Palette::default() };
        let luminance = |[r, g, b]: [f32; 3]| 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let contrast = |a: [f32; 3], b: [f32; 3]| {
            let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
            a.max(b) / a.min(b)
        };
        for palette in [Palette::default(), light] {
            let theme = Theme::new(&palette);
            let answers = [("1", true), ("2", false)]
                .map(|(key, main)| Answer { key, label: "Do it", main, hit: Hit::Confirm(main) });
            let picture = draw_in(&theme, 400.0, 100.0, 1.0, |area, theme, c| {
                c.fill(area, theme.panel);
                draw_answers(&answers, area.w, 0.0, area.w, theme, c);
            });
            for Answer { key, main, .. } in answers {
                let layer = &picture.layers[0];
                let name = layer.labels.iter().find(|label| label.text == key).unwrap();
                let behind: Vec<[f32; 3]> = layer
                    .shapes
                    .iter()
                    .filter(|[x, y, w, h, ..]| {
                        let inside = |at: f32, from: f32, len: f32| at > from && at < from + len;
                        inside(name.x, *x, *w) && inside(name.middle, *y, *h)
                    })
                    .map(|shape| [shape[4], shape[5], shape[6]])
                    .collect();
                let [.., button, cap] = behind[..] else { panic!("no key is drawn") };
                let ink = name.color.map(crate::theme::to_linear);
                assert!(contrast(cap, button) >= 3.0, "{key}, {main}: {cap:?} on {button:?}");
                assert!(contrast(ink, cap) >= 4.5, "{key}, {main}: {ink:?} on {cap:?}");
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
        assert_eq!(wrap("タブの「vim」を"), ["タブの", "「vim」を"]);
        assert_eq!(wrap("the “ab” it"), ["the “ab”", "it"]);
        assert_eq!(wrap("abcdé fghé"), ["abcdé", "fghé"]);
    }
}
