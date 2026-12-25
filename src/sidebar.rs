//! The list of tabs on the left. At the top is a card for the agents that wait
//! for the user, at the bottom the way to a new tab, and in between the tabs by
//! project.
//!
//! The tabs keep their order whatever happens in them, or they would be hard to
//! find. When there are many, they move closer together, and after that the list
//! scrolls. The card gives way to them in a low window: it leaves out the other
//! agents first, then what the first one asks.

use crate::agent::State;
use crate::canvas::{Air, Canvas, Font, Hit, MARK, Metrics, TabsAt};
use crate::chrome::wrap;
use crate::lang::Lang;
use crate::pane::Rect;
use crate::theme::{Hue, Theme, Tint, mix};

/// An agent that waits.
#[derive(Clone, PartialEq, Debug)]
pub struct Waiting {
    /// The index of its tab.
    pub tab: usize,
    pub pane: u64,
    pub project: String,
    pub name: String,
    /// "waiting 2 min", and the same as "2m". That is empty at first.
    pub since: String,
    pub short_since: String,
    /// What it asks, in up to two lines. One alone may take the room of both.
    pub question: Vec<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Group {
    pub name: String,
    pub color: Hue,
    pub tabs: Vec<TabRow>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct TabRow {
    pub index: usize,
    pub name: String,
    pub state: State,
    /// How long it has been in that state, or empty.
    pub time: String,
    /// What the agent in it does right now, or empty.
    pub activity: String,
    /// There is a conversation from the last time to go on with.
    pub resumes: bool,
    pub selected: bool,
    /// The user is dragging it somewhere else.
    pub gone: bool,
}

/// Something to click on.
#[derive(Clone, PartialEq, Debug)]
pub struct Button {
    pub mark: Option<TabsAt>,
    pub label: String,
    /// The keys that do the same, or empty.
    pub keys: String,
    /// The mouse is on it.
    pub hovered: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Sidebar {
    pub lang: Lang,
    /// The one that is shown in full comes first.
    pub waiting: Vec<Waiting>,
    pub groups: Vec<Group>,
    pub new_tab: Button,
    /// Puts the tabs at the top, or back here.
    pub switch: Button,
}

/// How far down the list is scrolled.
#[derive(Default)]
pub struct Scroll {
    /// It stays where it is for now, whichever tab is selected.
    pub held: bool,
    offset: f32,
    /// The user has just scrolled, and may leave the selected tab behind.
    by_hand: bool,
    /// As of the last frame: which tab is selected, out of how many, and whether
    /// all of it can be seen.
    selected: (usize, usize),
    in_view: bool,
}

impl Scroll {
    pub fn by(&mut self, pixels: f32) {
        self.offset += pixels;
        self.by_hand = true;
    }

    /// Keeps the selected tab in view, unless the user has scrolled away from it
    /// and selected no other since.
    fn settle(&mut self, selected: (usize, usize), row: Option<(f32, f32)>, room: f32, all: f32) {
        if self.held {
            self.offset = self.offset.clamp(0.0, (all - room).max(0.0)).round();
            return;
        }
        let (top, bottom) = row.unwrap_or_default();
        if !self.by_hand && (self.in_view || self.selected != selected) {
            self.offset = self.offset.min(top).max(bottom - room);
        }
        self.offset = self.offset.clamp(0.0, (all - room).max(0.0)).round();
        self.by_hand = false;
        self.selected = selected;
        self.in_view = top >= self.offset && bottom <= self.offset + room;
    }
}

const LINE: f32 = 20.0;
const SECOND_LINE: f32 = 17.0;
const RADIUS: f32 = 7.0;

/// The heights of the rows of tabs.
struct Spacing {
    /// The name of a project with the space around it, and where in it the name is.
    heading: f32,
    heading_middle: f32,
    /// Above and below the text of a tab, and all of it without its second line.
    padding: f32,
    tab: f32,
}

impl Spacing {
    fn of(m: &Metrics) -> Self {
        let (above, below) = (m.airy_y(7.0, 13.0), m.airy_y(2.0, 6.0));
        let (line, padding) = (m.px(LINE), m.airy_y(2.0, 6.0));
        Self {
            heading: above + line + below,
            heading_middle: above + m.px(LINE / 2.0),
            padding,
            tab: line + 2.0 * padding,
        }
    }

    /// The one with the most air that has room for all tabs, or else the tightest.
    /// Never more than the window has: a few tabs do not need more than others.
    /// It is one of a few fixed ones, so that a larger window never has lower rows.
    fn for_room(room: f32, projects: usize, tabs: usize, m: &Metrics) -> Self {
        let with = |step: i8| {
            let y = f32::from(step) / f32::from(MOST_AIR);
            Self::of(&Metrics { air: Air { y, ..m.air }, ..*m })
        };
        // As if an agent worked in every third tab: rows that get closer whenever one
        // starts would be hard to follow.
        let room = room - (tabs / 3) as f32 * m.px(SECOND_LINE);
        let fits = |s: &Self| projects as f32 * s.heading + tabs as f32 * s.tab <= room;
        let most = (m.air.y * f32::from(MOST_AIR)) as i8;
        (LEAST_AIR..=most).rev().map(with).find(fits).unwrap_or_else(|| with(LEAST_AIR))
    }
}

/// The steps between the rows that are the closest together and those in the design.
/// Below 0 are those for more tabs than would fit into a small window otherwise.
const LEAST_AIR: i8 = -4;
const MOST_AIR: i8 = 16;

/// The height of a button at the bottom, and the space above and below them.
const BUTTON: f32 = 22.0;
const FOOTER_EDGE: f32 = 5.0;
/// Between its mark, its label and its keys.
const BUTTON_GAP: f32 = 9.0;

/// In a sidebar that is lower than this, the buttons share a row.
const LOW: f32 = 420.0;

/// The height of the buttons with that space.
fn footer_h(area: Rect, c: &Canvas) -> f32 {
    let rows = if area.h < c.px(LOW) { 1.0 } else { 2.0 };
    2.0 * c.px(FOOTER_EDGE) + rows * c.px(BUTTON)
}

/// The space above a card, and between it and the list.
fn around_card(m: &Metrics) -> (f32, f32) {
    (m.airy_y(7.0, 12.0), m.airy_y(3.0, 6.0))
}

/// The height of a card with a question, and the space around it, as in the design.
/// What the spacing is may not depend on whether an agent waits right now, and with
/// a card that grows with the window, a larger one could have less room for the tabs.
fn usual_card(m: &Metrics) -> f32 {
    let m = Metrics { air: Air { y: 1.0, ..m.air }, ..*m };
    let (above, below) = around_card(&m);
    above + Card::height(Some(2), 0, &m) + below
}

/// What there is room for from left to right.
struct Columns {
    /// Outside the row of a tab, and in it left and right of the text.
    outer: f32,
    inner: f32,
    number: Option<f32>,
    gap: f32,
    time: bool,
}

impl Columns {
    fn of(width: f32, c: &mut Canvas, tabs: usize) -> Self {
        let wide = |design: f32| width >= c.px(design);
        let (roomy, number, time) = (wide(210.0), wide(140.0), wide(180.0));
        let digits = c.width(&tabs.to_string(), Font::NORMAL);
        let px = |tight, wide| if roomy { c.m.airy_x(tight, wide) } else { c.px(6.0) };
        Self {
            outer: px(6.0, 12.0),
            inner: px(8.0, 12.0),
            number: number.then(|| digits.max(c.m.airy_x(8.0, 16.0))),
            gap: px(6.0, 9.0),
            time,
        }
    }
}

impl Sidebar {
    pub fn draw(&self, area: Rect, theme: &Theme, scroll: &mut Scroll, c: &mut Canvas) {
        c.fill(area, theme.sidebar);
        c.click(area, Hit::Nothing);
        let tabs: usize = self.groups.iter().map(|group| group.tabs.len()).sum();
        let columns = Columns::of(area.w, c, tabs);
        let footer_h = footer_h(area, c);
        let room = area.h - footer_h;
        let card = Card::for_room(self, room * 0.5, area.w - 2.0 * columns.outer, c);
        let (above, below) = around_card(&c.m);
        let list_top = card.as_ref().map_or(c.px(4.0), |card| above + card.h + below);
        let list = Rect { y: area.y + list_top, h: (room - list_top).max(0.0), ..area };

        let spacing =
            Spacing::for_room(room - usual_card(&c.m), self.groups.len(), tabs, &c.m);
        let overflows = self.draw_list(list, &spacing, &columns, theme, scroll, c);

        let footer = Rect { y: area.y + room, h: footer_h, ..area };
        if overflows {
            // The rows that are only half in the list stick out of it.
            c.fill(Rect { h: list.y - area.y, ..area }, theme.sidebar);
            c.fill(footer, theme.sidebar);
            c.fill(Rect { h: c.m.thin(), ..footer }, theme.line);
        }
        if let Some(card) = card {
            let place = Rect {
                x: area.x + columns.outer,
                y: area.y + above,
                w: area.w - 2.0 * columns.outer,
                h: card.h,
            };
            card.draw(self, place, theme, c);
        }
        self.draw_footer(footer, &columns, theme, c);
    }

    /// Returns whether there is more of it than fits.
    fn draw_list(
        &self,
        list: Rect,
        spacing: &Spacing,
        columns: &Columns,
        theme: &Theme,
        scroll: &mut Scroll,
        c: &mut Canvas,
    ) -> bool {
        let heading_h = spacing.heading;
        let row_h = |tab: &TabRow, c: &Canvas| {
            spacing.tab + if tab.shows_activity() { c.px(SECOND_LINE) } else { 0.0 }
        };
        // Where everything is, from the top of the list.
        let mut y = 0.0;
        let mut headings = Vec::new();
        let mut rows = Vec::new();
        let mut selected = ((usize::MAX, 0), None);
        for group in &self.groups {
            headings.push((group, y));
            // The first tab of a project comes into view with its name.
            let mut top = y;
            y += heading_h;
            for tab in &group.tabs {
                let h = row_h(tab, c);
                rows.push((group, tab, y, h));
                if tab.selected {
                    selected = ((tab.index, 0), Some((top, y + h)));
                }
                y += h;
                top = y;
            }
        }
        selected.0.1 = rows.len();
        let all = y;
        scroll.settle(selected.0, selected.1, list.h, all);
        let top = list.y - scroll.offset;
        let visible = |y: f32, h: f32| top + y + h > list.y && top + y < list.y + list.h;

        c.clip = Some(list);
        c.picture.places.shown = (list.y, list.y + list.h);
        // As drawn, with the tabs in between.
        let mut starts = headings.iter().map(|(_, y)| top + y).peekable();
        for (_, _, y, h) in &rows {
            if let Some(start) = starts.next_if(|start| *start < top + y) {
                c.picture.places.project(start);
            }
            c.picture.places.tab(top + y, top + y + h);
        }
        for (group, y) in headings.into_iter().filter(|(_, y)| visible(*y, heading_h)) {
            let all = Rect { x: list.x, y: top + y, w: list.w, h: heading_h };
            if let Some(first) = group.tabs.first() {
                c.click(all, Hit::Project(first.index));
            }
            let middle = top + y + spacing.heading_middle;
            let left = list.x + columns.outer + c.px(14.0).min(columns.inner);
            let right = list.x + list.w - columns.outer - c.px(2.0);
            let color = theme.tint(group.color).color;
            c.text(&group.name, Font::SMALL, color, left, middle, right - left);
            let line_left = left + c.width(&group.name, Font::SMALL) + c.px(10.0);
            if right - line_left >= c.px(12.0) {
                let line = Rect {
                    x: line_left.round(),
                    y: middle.round(),
                    w: (right - line_left).round(),
                    h: c.m.thin(),
                };
                c.fill(line, mix(theme.sidebar, color, 0.32));
            }
        }
        for (group, tab, y, h) in rows.into_iter().filter(|(_, _, y, h)| visible(*y, *h)) {
            let row = Rect {
                x: list.x + columns.outer,
                y: top + y,
                w: list.w - 2.0 * columns.outer,
                h,
            };
            // The gap to the edge of the window belongs to the tab too.
            c.click(Rect { x: list.x, w: list.w, ..row }, Hit::Tab(tab.index));
            tab.draw(row, spacing.padding, columns, theme.tint(group.color), theme, c);
        }
        c.clip = None;
        if all > list.h && list.h > 0.0 {
            let h = (list.h * list.h / all).max(c.px(24.0)).min(list.h);
            let bar = Rect {
                x: list.x + list.w - c.px(5.0),
                y: list.y + scroll.offset / (all - list.h) * (list.h - h),
                w: c.px(3.0),
                h,
            };
            c.round(bar, theme.line, bar.w / 2.0);
        }
        all > list.h
    }

    fn draw_footer(&self, footer: Rect, columns: &Columns, theme: &Theme, c: &mut Canvas) {
        // The space around the buttons belongs to none of them.
        let first = Rect {
            x: footer.x + columns.outer,
            y: footer.y + c.px(FOOTER_EDGE),
            w: footer.w - 2.0 * columns.outer,
            h: c.px(BUTTON),
        };
        let second = Rect { y: first.y + first.h, ..first };
        if second.y + second.h <= footer.y + footer.h {
            self.new_tab.draw(first, Hit::NewTab, columns.inner, theme, c);
            self.switch.draw(second, Hit::SwitchList, columns.inner, theme, c);
            return;
        }
        let mark_w = (c.px(MARK.0) + 2.0 * columns.inner.min(c.px(8.0))).min(first.w / 2.0);
        let mark = Rect { x: first.x + first.w - mark_w, w: mark_w, ..first };
        let switch = Button { label: String::new(), keys: String::new(), ..self.switch };
        switch.draw(mark, Hit::SwitchList, (mark_w - c.px(MARK.0)) / 2.0, theme, c);
        let first = Rect { w: first.w - mark_w, ..first };
        self.new_tab.draw(first, Hit::NewTab, columns.inner, theme, c);
    }
}

impl Button {
    /// How wide it has to be for all it says.
    pub fn width(&self, padding: f32, c: &mut Canvas) -> f32 {
        let words = [&self.label, &self.keys].into_iter().filter(|words| !words.is_empty());
        let widths: Vec<f32> = words.map(|words| c.width(words, Font::SMALL)).collect();
        let mark = self.mark.map(|_| c.px(MARK.0));
        let parts = mark.into_iter().chain(widths);
        let all: f32 = parts.map(|w| w + c.px(BUTTON_GAP)).sum();
        (all - c.px(BUTTON_GAP) + 2.0 * padding).ceil()
    }

    /// The keys are left out if there is no room for them.
    pub fn draw(&self, place: Rect, hit: Hit, padding: f32, theme: &Theme, c: &mut Canvas) {
        c.click(place, hit);
        if self.hovered {
            c.round(place, theme.hovered, c.px(RADIUS));
        }
        let ink = if self.hovered { theme.hovered_ink } else { theme.soft_text };
        let middle = place.y + place.h / 2.0;
        let (mut left, right) = (place.x + padding, place.x + place.w - padding);
        if let Some(tabs) = self.mark {
            c.window_mark(left, middle, ink, tabs);
            left += c.px(MARK.0) + c.px(BUTTON_GAP);
        }
        let font = Font::SMALL;
        // A part of a word helps nobody. The mark can do without words, and the others
        // without the last one, which is the caret of a button with a list behind it.
        let mut label = self.label.as_str();
        if c.width(label, font) > right - left + 1.0 {
            let shorter = label.rsplit_once(' ').map_or(label, |(shorter, _)| shorter);
            label = if self.mark.is_some() { "" } else { shorter };
        }
        let (label_w, keys_w) = (c.width(label, font), c.width(&self.keys, font));
        c.text(label, font, ink, left, middle, right - left);
        let gap = if label.is_empty() { 0.0 } else { c.px(BUTTON_GAP) };
        if label_w + gap + keys_w <= right - left {
            c.text(&self.keys, font, ink, right - keys_w, middle, keys_w + 1.0);
        }
    }
}

impl TabRow {
    fn shows_activity(&self) -> bool {
        self.state == State::Working && !self.activity.is_empty()
    }

    pub fn has_mark(&self) -> bool {
        self.state != State::Idle || self.resumes
    }

    /// See [`draw_state`]. An agent that runs counts for more than one that is gone.
    pub fn draw_mark(
        &self,
        x: f32,
        middle: f32,
        ink: Option<crate::color::Rgb>,
        tint: &Tint,
        theme: &Theme,
        c: &mut Canvas,
    ) {
        if self.state == State::Idle && self.resumes {
            c.hollow(x, middle, ink.unwrap_or(theme.soft_text));
        }
        draw_state(self.state, x, middle, ink, tint, theme, c);
    }

    fn draw(
        &self,
        row: Rect,
        padding: f32,
        columns: &Columns,
        tint: &Tint,
        theme: &Theme,
        c: &mut Canvas,
    ) {
        if self.gone {
            fade(theme, c);
            c.dashes(row, tint.color, c.m.thin(), c.px(RADIUS));
        }
        if self.selected {
            c.round(row, tint.color, c.px(RADIUS));
        }
        let (ink, soft_ink) = if self.selected {
            (tint.ink, tint.soft_ink)
        } else {
            (theme.text, theme.soft_text)
        };
        let middle = row.y + padding + c.px(LINE / 2.0);
        let mut x = row.x + columns.inner;
        self.draw_mark(x + c.px(6.0), middle, self.selected.then_some(ink), tint, theme, c);
        x += c.px(14.0) + columns.gap;
        if let Some(width) = columns.number {
            let number = (self.index + 1).to_string();
            let font = if self.selected { Font::BOLD } else { Font::NORMAL };
            let left = x + width - c.width(&number, font);
            c.text(&number, font, soft_ink, left, middle, width + 1.0);
            x += width + columns.gap;
        }
        let right = row.x + row.w - columns.inner;
        let mut name_w = right - x;
        if columns.time && !self.time.is_empty() {
            let time_w = c.width(&self.time, Font::SMALL);
            c.text(&self.time, Font::SMALL, soft_ink, right - time_w, middle, time_w + 1.0);
            name_w -= time_w + columns.gap;
        }
        let font = if self.selected { Font::BOLD } else { Font::NORMAL };
        c.text(&self.name, font, ink, x, middle, name_w);
        if self.shows_activity() {
            let middle = row.y + padding + c.px(LINE + SECOND_LINE / 2.0 - 1.0);
            c.text(&self.activity, Font::SMALL, soft_ink, x, middle, right - x);
        }
        c.fade = None;
    }
}

/// From here on, what is drawn in the list is only a trace of what was there.
pub fn fade(theme: &Theme, c: &mut Canvas) {
    c.fade = Some((theme.sidebar, 0.55));
}

/// The mark of a state, around `x` and `middle`. `ink` is the color of the text
/// if it is on the color of the project.
pub fn draw_state(
    state: State,
    x: f32,
    middle: f32,
    ink: Option<crate::color::Rgb>,
    tint: &Tint,
    theme: &Theme,
    c: &mut Canvas,
) {
    match state {
        State::Idle => {}
        State::Resting => c.speck(x, middle, ink.unwrap_or(theme.soft_text)),
        State::Working => c.ring(x, middle, ink.unwrap_or(tint.color)),
        State::NeedsInput => c.dot(x, middle, ink.unwrap_or(theme.waiting)),
        State::Done => c.check(x, middle, ink.unwrap_or(theme.done)),
        State::Failed => c.cross(x, middle, ink.unwrap_or(theme.failed)),
    }
}

/// How much the card shows.
struct Card {
    /// The lines of the question. None: there is one line for everything.
    question: Option<Vec<String>>,
    /// How many other agents get a line.
    others: usize,
    /// Whether there is a line for those that do not.
    more: bool,
    h: f32,
}

/// Space above and below the line between the first agent and the others.
const OTHERS_GAP: f32 = 7.0;
const OTHER_LINE: f32 = 22.0;
const QUESTION_LINE: f32 = 18.0;

impl Card {
    /// The largest one that is no higher than `room`. None if nobody waits.
    fn for_room(view: &Sidebar, room: f32, width: f32, c: &mut Canvas) -> Option<Self> {
        let question = &view.waiting.first()?.question;
        let first = &question[..question.len().min(1)];
        let asked = match question.as_slice() {
            [line] => {
                let inner = width - 2.0 * Self::padding(width, &c.m);
                let start = wrap(line, Font::SMALL, inner, c).swap_remove(0);
                let rest = line[start.len()..].trim_start().to_string();
                [start, rest].into_iter().filter(|line| !line.is_empty()).collect()
            }
            lines => lines.to_vec(),
        };
        let others = view.waiting.len() - 1;
        let few = if others <= 3 { others } else { 2 };
        let all = [(&*asked, few), (&*asked, 0), (first, 0), (&[], 0)]
            .into_iter()
            .map(|(lines, shown)| (Some(lines.to_vec()), shown))
            .chain([(None, 0)])
            .map(|(question, shown)| {
                let more = question.is_some() && shown < others;
                let lines = question.as_ref().map(Vec::len);
                let h = Self::height(lines, shown + usize::from(more), &c.m);
                Self { question, others: shown, more, h }
            });
        let mut all = all.collect::<Vec<_>>();
        let fits = all.iter().position(|card| card.h <= room).unwrap_or(all.len() - 1);
        Some(all.swap_remove(fits))
    }

    /// On the left and on the right of the text.
    fn padding(width: f32, m: &Metrics) -> f32 {
        m.airy_x(10.0, 14.0).min(width * 0.08).round()
    }

    /// Above and below the text, and between the name and the question.
    fn paddings(m: &Metrics) -> (f32, f32, f32) {
        (m.airy_y(6.0, 10.0), m.airy_y(7.0, 11.0), m.airy_y(3.0, 6.0))
    }

    /// `below` is how many lines there are for others.
    fn height(question: Option<usize>, below: usize, m: &Metrics) -> f32 {
        let Some(lines) = question else { return m.px(LINE + 8.0) };
        let (top, bottom, gap) = Self::paddings(m);
        let asks = if lines > 0 { gap + lines as f32 * m.px(QUESTION_LINE) } else { 0.0 };
        let rest = match below {
            0 => 0.0,
            // The last one has some air of its own at its bottom.
            n => {
                m.px(2.0 * OTHERS_GAP - 2.0) + n as f32 * m.px(OTHER_LINE) - m.airy_y(2.0, 4.0)
            }
        };
        top + m.px(LINE + 1.0) + m.px(LINE) + asks + rest + bottom
    }

    fn draw(&self, view: &Sidebar, card: Rect, theme: &Theme, c: &mut Canvas) {
        let (first, others) = view.waiting.split_first().expect("a card is for somebody");
        let (ink, soft_ink) = (theme.amber_ink, theme.amber_soft_ink);
        // Light adds up on a dark background, and hardly shows on a light one.
        c.glow(card, theme.amber, if theme.dark { 0.1 } else { 0.35 }, c.px(38.0));
        c.round(card, theme.amber, c.px(RADIUS));
        c.click(card, Hit::Waiting { tab: first.tab, pane: first.pane });
        let padding = Self::padding(card.w, &c.m);
        let (left, right) = (card.x + padding, card.x + card.w - padding);
        let inner = right - left;
        // A text at the right end if there is room for it next to one of at least
        // `other` on the left, which gets what is left.
        let beside = |text: &str, color, middle, other: f32, c: &mut Canvas| {
            let w = c.width(text, Font::SMALL);
            if text.is_empty() || w + c.px(8.0) + other > inner {
                return inner;
            }
            c.text(text, Font::SMALL, color, right - w, middle, w + 1.0);
            inner - w - c.px(8.0)
        };
        let Some(question) = &self.question else {
            let middle = card.y + card.h / 2.0;
            let count = if others.is_empty() { String::new() } else { format!("+{}", others.len()) };
            let w = beside(&count, soft_ink, middle, c.px(40.0), c);
            c.text(&first.name, Font::SMALL_BOLD, ink, left, middle, w);
            return;
        };

        let (top, _, gap) = Self::paddings(&c.m);
        let mut middle = card.y + top + c.px(LINE / 2.0);
        let project_w = c.width(&first.project, Font::SMALL);
        let since_w = c.width(&first.since, Font::SMALL);
        if project_w + since_w + c.px(8.0) <= inner {
            let w = beside(&first.since, soft_ink, middle, project_w, c);
            c.text(&first.project, Font::SMALL, soft_ink, left, middle, w);
        } else {
            // Which project it is can be seen in the list too.
            c.text(&first.since, Font::SMALL, soft_ink, left, middle, inner);
        }
        middle += c.px(LINE + 1.0);
        c.text(&first.name, Font::LARGE, ink, left, middle, inner);
        let mut y = middle + c.px(LINE / 2.0);
        if !question.is_empty() {
            y += gap;
            for line in question {
                c.text(line, Font::SMALL, ink, left, y + c.px(QUESTION_LINE / 2.0), inner);
                y += c.px(QUESTION_LINE);
            }
        }
        if self.others > 0 || self.more {
            y += c.px(OTHERS_GAP);
            let line = Rect { x: left, y, w: inner, h: c.m.thin() };
            c.fill(line, mix(theme.amber, ink, 0.22));
            y += c.px(OTHERS_GAP - 2.0);
        }
        let row = |y: f32, c: &Canvas| Rect { y, h: c.px(OTHER_LINE), ..card };
        for other in &others[..self.others] {
            let middle = y + c.px(OTHER_LINE / 2.0);
            let w = beside(&other.short_since, soft_ink, middle, c.px(60.0), c);
            c.text(&other.name, Font::SMALL, ink, left, middle, w);
            c.click(row(y, c), Hit::Waiting { tab: other.tab, pane: other.pane });
            y += c.px(OTHER_LINE);
        }
        if self.more {
            let more = view.lang.more_waiting(others.len() - self.others);
            c.text(&more, Font::SMALL, soft_ink, left, y + c.px(OTHER_LINE / 2.0), inner);
            c.click(row(y, c), Hit::MoreWaiting);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::canvas::tests::{Monospace, metrics_in};
    use crate::canvas::{Measure, Picture};
    use crate::color::Palette;

    fn tab(index: usize, name: &str) -> TabRow {
        TabRow {
            index,
            name: name.into(),
            state: State::Idle,
            time: String::new(),
            activity: String::new(),
            resumes: false,
            selected: index == 0,
            gone: false,
        }
    }

    pub fn button(mark: Option<TabsAt>, label: &str, keys: &str) -> Button {
        Button { mark, label: label.into(), keys: keys.into(), hovered: false }
    }

    /// `tabs` of them in three projects.
    fn sidebar(tabs: usize, waiting: usize) -> Sidebar {
        let groups = ["lantern", "harbor", "tidewater"].iter().enumerate().map(|(g, name)| Group {
            name: name.to_string(),
            color: Hue::Project(g),
            tabs: (tabs * g / 3..tabs * (g + 1) / 3).map(|i| tab(i, "zsh")).collect(),
        });
        let waiting = (0..waiting).map(|i| Waiting {
            tab: i,
            pane: 100 + i as u64,
            project: "lantern".into(),
            name: "Split the settings".into(),
            since: "waiting 2 min".into(),
            short_since: "2m".into(),
            question: vec!["Edit src/settings.rs?".into(), "1 Yes  2 No".into()],
        });
        Sidebar {
            lang: Lang::En,
            waiting: waiting.collect(),
            groups: groups.collect(),
            new_tab: button(None, "New tab", "Ctrl+B c"),
            switch: button(Some(TabsAt::Top), "Tabs on top", "Ctrl+Shift+B"),
        }
    }

    fn draw(view: &Sidebar, w: f32, h: f32, scroll: &mut Scroll) -> Picture {
        draw_at(view, w, h, 1.0, scroll)
    }

    fn draw_at(view: &Sidebar, w: f32, h: f32, scale: f32, scroll: &mut Scroll) -> Picture {
        let theme = Theme::new(&Palette::default());
        let m = metrics_in((1440.0 * scale, h), scale);
        let mut measure = Monospace(m.font_px);
        let mut c = Canvas::new(m, &mut measure);
        view.draw(Rect { x: 0.0, y: 0.0, w, h }, &theme, scroll, &mut c);
        c.picture
    }

    fn rows(picture: &Picture) -> Vec<(usize, Rect)> {
        let tabs = picture.hits.iter().filter_map(|(rect, hit)| match hit {
            Hit::Tab(index) => Some((*index, *rect)),
            _ => None,
        });
        tabs.collect()
    }

    fn texts(picture: &Picture) -> Vec<&str> {
        picture.layers[0].labels.iter().map(|label| label.text.as_str()).collect()
    }

    /// In every size there may be, nothing is outside or over something else.
    #[test]
    fn everything_has_its_own_place() {
        let mut long = sidebar(40, 6);
        for (i, tab) in long.groups.iter_mut().flat_map(|g| &mut g.tabs).enumerate() {
            tab.name = "とても長い名前のタブ 🦀 and more of it".repeat(3);
            tab.time = "59m".into();
            tab.activity = "Reading the files".repeat(9);
            tab.state = [State::Working, State::Done, State::NeedsInput][i % 3];
        }
        for waiting in &mut long.waiting {
            waiting.name = "Name ".repeat(30);
            waiting.project = "プロジェクト".repeat(9);
            waiting.question = vec!["approve Bash: 長い名前/".repeat(9)];
        }
        for view in [sidebar(1, 0), sidebar(6, 1), sidebar(12, 3), sidebar(40, 9), long] {
            for scale in [1.0, 1.5, 2.0] {
                for w in [90.0, 135.0, 200.0, 306.0, 540.0] {
                    for h in [60.0, 150.0, 400.0, 711.0, 1400.0] {
                        let (w, h) = (w * scale, h * scale);
                        let picture = draw_at(&view, w, h, scale, &mut Scroll::default());
                        for label in &picture.layers[0].labels {
                            let right = label.x + label.width.min(
                                Monospace(15.0 * scale).width(&label.text, label.font),
                            );
                            assert!(label.x >= 0.0 && right <= w + 1.0, "{label:?} in {w}");
                        }
                        let rows = rows(&picture);
                        for pair in rows.windows(2) {
                            assert!(pair[0].1.y + pair[0].1.h <= pair[1].1.y + 0.5);
                        }
                        let below_card = picture.hits.iter().filter_map(|(rect, hit)| {
                            matches!(hit, Hit::Waiting { .. } | Hit::MoreWaiting)
                                .then_some(rect.y + rect.h)
                        });
                        let below_card = below_card.fold(0.0, f32::max);
                        if let Some((_, first)) = rows.first() {
                            assert!(first.y >= below_card, "{first:?} under the card");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_new_state_moves_no_tab_to_another_place_in_the_list() {
        let mut view = sidebar(9, 0);
        let order = |view: &Sidebar| {
            let picture = draw(view, 306.0, 800.0, &mut Scroll::default());
            rows(&picture).iter().map(|(index, _)| *index).collect::<Vec<_>>()
        };
        let before = order(&view);
        assert_eq!(before, [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        view.groups[2].tabs[1].state = State::Working;
        view.groups[2].tabs[1].activity = "Running the tests".into();
        view.waiting = sidebar(9, 3).waiting;
        assert_eq!(order(&view), before);
    }

    #[test]
    fn a_long_list_scrolls_and_shows_the_selected_tab() {
        let mut view = sidebar(45, 1);
        let mut scroll = Scroll::default();
        let seen = |picture: &Picture, index: usize| {
            rows(picture).iter().any(|(i, rect)| *i == index && rect.h >= 20.0)
        };
        let picture = draw(&view, 306.0, 711.0, &mut scroll);
        assert!(seen(&picture, 0) && !seen(&picture, 44));
        // Another tab is selected with a key.
        let select = |view: &mut Sidebar, index: usize| {
            let tabs = view.groups.iter_mut().flat_map(|group| &mut group.tabs);
            tabs.for_each(|tab| tab.selected = tab.index == index);
        };
        select(&mut view, 44);
        assert!(seen(&draw(&view, 306.0, 711.0, &mut scroll), 44));
        // The user looks at the others. That lasts until the next selection.
        scroll.by(-5000.0);
        for _ in 0..3 {
            assert!(seen(&draw(&view, 306.0, 711.0, &mut scroll), 0));
        }
        select(&mut view, 41);
        assert!(seen(&draw(&view, 306.0, 711.0, &mut scroll), 41));
        // Not while the user drags a tab out of it.
        scroll.held = true;
        select(&mut view, 0);
        assert!(!seen(&draw(&view, 306.0, 711.0, &mut scroll), 0));
        scroll.held = false;
        assert!(seen(&draw(&view, 306.0, 711.0, &mut scroll), 0));
        select(&mut view, 41);
        // Neither a card nor a lower window hides it.
        view.waiting = sidebar(45, 5).waiting;
        assert!(seen(&draw(&view, 306.0, 500.0, &mut scroll), 41));
        scroll.by(1e6);
        draw(&view, 306.0, 711.0, &mut scroll);
        assert!(scroll.offset < 2000.0, "not past the end");
    }

    #[test]
    fn the_card_makes_room_for_the_tabs() {
        let view = sidebar(6, 6);
        let shown = |h: f32| {
            let picture = draw(&view, 306.0, h, &mut Scroll::default());
            let texts = texts(&picture);
            (
                texts.contains(&"waiting 2 min"),
                texts.contains(&"1 Yes  2 No"),
                texts.iter().filter(|text| **text == "2m").count(),
                texts.contains(&"5 more waiting"),
                texts.contains(&"3 more waiting"),
            )
        };
        assert_eq!(shown(711.0), (true, true, 2, false, true));
        assert_eq!(shown(400.0), (true, true, 0, true, false));
        assert_eq!(shown(300.0), (true, false, 0, true, false));
        assert_eq!(shown(120.0), (false, false, 0, false, false));
    }

    #[test]
    fn a_long_question_gets_two_lines() {
        let ask = "approve Bash: cargo test --locked && git commit --all";
        let mut view = sidebar(6, 1);
        view.waiting[0].question = vec![ask.into()];
        let shown = |h: f32| {
            let picture = draw(&view, 306.0, h, &mut Scroll::default());
            let below_name = texts(&picture).into_iter().skip_while(|text| *text != "Split the settings");
            below_name.skip(1).take(2).map(String::from).collect::<Vec<_>>()
        };
        let lines = shown(711.0);
        assert!(lines[0].starts_with("approve Bash: cargo"), "{lines:?}");
        assert!(ask.starts_with(&lines[0]) && ask.contains(lines[1].trim_end_matches('…')), "{lines:?}");
        // With room for one, that has its beginning.
        assert!(shown(300.0)[0].starts_with("approve Bash: cargo"));
    }

    /// While the user makes a window larger, everything in it only grows.
    #[test]
    fn rows_do_not_go_back_and_forth_with_the_window() {
        for (tabs, waiting) in [(3, 0), (10, 1), (16, 4), (24, 0), (45, 9)] {
            let view = sidebar(tabs, waiting);
            for scale in [1.0, 1.5, 2.0] {
                let (mut last, mut lowest) = (0.0, f32::MAX);
                for h in 360..1400 {
                    let h = h as f32 * scale;
                    let picture = draw_at(&view, 306.0 * scale, h, scale, &mut Scroll::default());
                    // Some of them are cut off at an edge of the list.
                    let row = rows(&picture).iter().map(|(_, row)| row.h).fold(0.0, f32::max);
                    assert!(row >= last, "{row} after {last} in {h} with {tabs} tabs");
                    (last, lowest) = (row, lowest.min(row));
                }
                // Enough to hit with the mouse, and as in the design in the end.
                assert!(lowest >= 24.0 * scale, "{lowest} at {scale}");
                assert!(tabs > 16 || last >= 36.0 * scale, "{last} at {scale}");
            }
        }
    }

    /// Rows can be closer together, so that is what happens first.
    #[test]
    fn the_list_only_scrolls_if_its_rows_are_as_close_as_they_get() {
        for tabs in 3..40 {
            let mut view = sidebar(tabs, 1);
            for tab in view.groups.iter_mut().flat_map(|group| &mut group.tabs) {
                if tab.index % 3 == 2 {
                    tab.state = State::Working;
                    tab.activity = "Running the tests".into();
                }
            }
            for h in [500.0, 640.0, 761.0, 961.0, 1200.0] {
                let picture = draw(&view, 306.0, h, &mut Scroll::default());
                let rows = rows(&picture);
                let row = |i: usize| rows.iter().find(|(index, _)| *index == i).map(|(_, r)| r.h);
                let all_in_view = row(tabs - 1).is_some_and(|last| last >= row(0).unwrap());
                let m = metrics_in((1440.0, h), 1.0);
                let closest = Spacing::for_room(0.0, 3, tabs, &m).tab;
                assert!(all_in_view || row(0) == Some(closest), "{tabs} tabs in {h}");
            }
        }
    }

    #[test]
    fn a_click_on_the_card_goes_to_the_agent() {
        let picture = draw(&sidebar(6, 3), 306.0, 711.0, &mut Scroll::default());
        assert_eq!(picture.hit(100.0, 40.0), Some(Hit::Waiting { tab: 0, pane: 100 }));
        let others: Vec<Hit> = picture
            .hits
            .iter()
            .map(|(rect, _)| (rect.x + 5.0, rect.y + rect.h / 2.0))
            .filter_map(|(x, y)| picture.hit(x.into(), y.into()))
            .collect();
        for pane in 100..103 {
            assert!(others.contains(&Hit::Waiting { tab: pane as usize - 100, pane }), "{pane}");
        }
        assert_eq!(picture.hit(100.0, 675.0), Some(Hit::NewTab));
        assert_eq!(picture.hit(100.0, 695.0), Some(Hit::SwitchList));
    }

    /// The way to the tabs at the top is there in every sidebar, and says what it
    /// does wherever there is room for it.
    #[test]
    fn the_buttons_fit_every_sidebar() {
        for scale in [1.0, 1.5, 2.0] {
            for w in [90.0, 135.0, 200.0, 324.0, 540.0] {
                for h in [150.0, 400.0, 711.0] {
                    let (w, h) = (w * scale, h * scale);
                    let picture = draw_at(&sidebar(6, 0), w, h, scale, &mut Scroll::default());
                    let place = |wanted: Hit| {
                        let found = picture.hits.iter().find(|(_, hit)| *hit == wanted);
                        found.unwrap_or_else(|| panic!("no {wanted:?} in {w} by {h}")).0
                    };
                    let (new, switch) = (place(Hit::NewTab), place(Hit::SwitchList));
                    assert!(new.within(switch).w * new.within(switch).h <= 0.0);
                    for button in [new, switch] {
                        assert!(button.h >= 24.0 * scale && button.w >= 24.0 * scale);
                        assert!(button.x + button.w <= w && button.y + button.h <= h);
                    }
                    let texts = texts(&picture);
                    let roomy = w >= 324.0 * scale && h >= 711.0 * scale;
                    assert!(!roomy || texts.contains(&"Tabs on top"), "{texts:?}");
                    assert!(!roomy || texts.contains(&"Ctrl+Shift+B"), "{texts:?}");
                }
            }
        }
    }

    #[test]
    fn the_words_of_a_button_are_whole_or_not_there() {
        for (new, switch) in [("New tab ▾", "Tabs on top"), ("新規タブ ▾", "タブを上に")] {
            let mut view = sidebar(3, 0);
            view.new_tab = button(None, new, "Ctrl+B c");
            view.switch = button(Some(TabsAt::Top), switch, "Ctrl+Shift+B");
            // An even narrower one has no room for the first words either.
            for w in 100..400 {
                let picture = draw(&view, w as f32, 711.0, &mut Scroll::default());
                let short = new.trim_end_matches(" ▾");
                for label in &picture.layers[0].labels {
                    if label.text.starts_with(short) || label.text == switch {
                        let all = Monospace(15.0).width(&label.text, label.font);
                        assert!(all <= label.width + 1.0, "{label:?} in {w}");
                    }
                }
                let texts = texts(&picture);
                assert!(texts.contains(&short) || texts.contains(&new), "{texts:?} in {w}");
                // What says the most stays the longest. The usual ones have it all.
                assert!(w < 162 || texts.contains(&switch), "{texts:?} in {w}");
            }
        }
    }

    #[test]
    fn a_narrow_sidebar_leaves_out_what_matters_least() {
        let mut view = sidebar(3, 0);
        view.groups[0].tabs[0].time = "9m".into();
        let shows = |w: f32| {
            let picture = draw(&view, w, 711.0, &mut Scroll::default());
            let texts = texts(&picture);
            [texts.contains(&"zsh"), texts.contains(&"1"), texts.contains(&"9m")]
        };
        assert_eq!(shows(306.0), [true, true, true]);
        assert_eq!(shows(190.0), [true, true, false]);
        assert_eq!(shows(90.0), [true, false, false]);
    }
}
