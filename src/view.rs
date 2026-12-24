//! From the state of the window to what is on the screen: where things are, what
//! they say, and when that has changed.

use std::path::Path;
use std::time::Instant;

use alacritty_terminal::index::Direction;
use winit::dpi::{PhysicalPosition, PhysicalSize};

use super::{
    CloseTarget, PANE_NUMBERS, Pane, Project, SWITCHER_ROWS, SearchState, SwitcherMode, Tab, WinState,
    build_pane_view, group_headers, new_tab_label,
};
use crate::agent::{self, State};
use crate::canvas::{Canvas, Font, Hit, Measure, Metrics, Picture};
use crate::chrome::{BAR, Input, List, ListRow, Notice, Question, StatusLine, TopTabs, WaitingNote};
use crate::config::Message;
use crate::frames::{self, Framed, Frames};
use crate::lang::Closing;
use crate::pane::Rect;
use crate::sidebar::{Group, Scroll, Sidebar, TabRow, Waiting};
use crate::theme::{Theme, Tint};
use crate::title;

/// The size of a new window, in logical pixels: with the usual font, the terminal
/// in it has more than 80 columns and 30 rows.
pub const WINDOW: (f64, f64) = (1240.0, 760.0);

/// How wide the sidebar is when nobody has said, in characters, and the least and
/// the most it can be.
const SIDEBAR: f32 = 36.0;
const SIDEBAR_RANGE: (f32, f32) = (10.0, 60.0);

/// How the window is divided.
pub struct Areas {
    pub window: Rect,
    pub sidebar: Option<Rect>,
    /// The tabs, if there is no sidebar.
    pub top: Option<Rect>,
    pub notice: Option<Rect>,
    pub status: Rect,
    /// For the panes and their frames.
    pub main: Rect,
}

impl Areas {
    /// `notice` is how many lines it has.
    fn of(size: (f32, f32), sidebar: Option<f32>, notice: usize, m: &Metrics) -> Self {
        let window = Rect { x: 0.0, y: 0.0, w: size.0, h: size.1 };
        let bar = m.px(BAR).min((size.1 / 4.0).round());
        let status = Rect { y: size.1 - bar, h: bar, ..window };
        let top = if sidebar.is_none() { bar } else { 0.0 };
        let left = sidebar.unwrap_or(0.0);
        let mut main = Rect {
            x: left,
            y: top,
            w: (size.0 - left).max(m.cell.0 * 2.0),
            h: (status.y - top).max(m.cell.1 * 2.0),
        };
        // Told only if there is still room to use the terminal.
        let notice_h = Notice::height(notice, m);
        let notice = (notice > 0 && main.h >= notice_h + m.cell.1 * 7.0).then(|| {
            main.h -= notice_h;
            Rect { y: main.y + main.h, h: notice_h, ..main }
        });
        Self {
            window,
            sidebar: sidebar.map(|w| Rect { w, h: status.y, ..window }),
            top: sidebar.is_none().then_some(Rect { h: top, ..window }),
            notice,
            status,
            main,
        }
    }
}

/// What everything around the terminals says. If it says the same as in the last
/// frame, there is no need for another one.
#[derive(PartialEq)]
pub struct Words {
    /// Drawn as a sidebar, or at the top.
    sidebar: Sidebar,
    status: StatusLine,
    panes: Vec<Framed>,
    notice: Option<Notice>,
    list: Option<List>,
    question: Option<Question>,
    preedit: Option<String>,
}

impl Pane {
    /// The program that runs here, or else the shell.
    pub fn program(&self) -> String {
        let program = self.seen.program.as_ref().or(self.seen.shell.as_ref());
        let name = title::sanitize(program.unwrap_or(&self.profile.name));
        if name.is_empty() { "shell".into() } else { name }
    }

    /// What the program says it is doing.
    fn topic(&self) -> Option<String> {
        let running = self.seen.program.is_some();
        let title = self.osc_title.get(running)?;
        if !running && only_a_place(title, self.seen.cwd.as_deref()) {
            return None;
        }
        Some(self.without_mark(title).to_string())
    }

    /// Titles of agents have a mark in front, and yagura has its own.
    pub fn without_mark<'a>(&self, title: &'a str) -> &'a str {
        match self.state {
            State::Working | State::NeedsInput => agent::without_mark(title),
            State::Idle | State::Done => title,
        }
    }

    /// The name of its tab under the name of the project.
    fn row_name(&self) -> String {
        let place = || {
            // Which part of the project, if it is not all of it.
            let part = self.seen.cwd.as_ref()?.strip_prefix(&self.seen.project.root).ok()?;
            Some(title::sanitize(&part.to_string_lossy())).filter(|part| !part.is_empty())
        };
        let at_prompt = self.seen.program.is_none();
        self.topic().or_else(|| place().filter(|_| at_prompt)).unwrap_or_else(|| self.program())
    }

    /// Since when it has been in the state it is in.
    pub fn state_since(&self) -> Option<Instant> {
        match self.state {
            State::Idle => None,
            State::Working => self.working_since,
            State::NeedsInput => self.needs_since,
            State::Done => self.done_since,
        }
    }
}

impl Tab {
    /// The pane that the entry in the list is about: the one that needs the user
    /// the most, or else the focused one.
    pub fn speaker(&self) -> &Pane {
        let urgent = self.panes.iter().max_by_key(|pane| {
            (super::state_rank(pane.state), pane.id == self.active_pane)
        });
        urgent.filter(|pane| pane.state != State::Idle).unwrap_or(self.focused())
    }

    fn row_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.speaker().row_name())
    }

    /// Everything it is or could be called.
    pub fn search_text(&self) -> String {
        format!("{} {}", self.row_name(), self.display_title())
    }

    /// The name without that of the project next to it.
    fn top_name(&self) -> String {
        let pane = self.speaker();
        if self.name.is_some() || pane.topic().is_some() || pane.seen.program.is_some() {
            return self.row_name();
        }
        pane.display_title()
    }
}

/// Whether a title only says where a shell is, which prompts do ("me@host:
/// ~/src"). yagura has other places for that.
fn only_a_place(title: &str, cwd: Option<&Path>) -> bool {
    let place = match title.split_once(':') {
        Some((who, place)) if who.contains('@') && !who.contains(' ') => place.trim_start(),
        _ => title,
    };
    // It may be ahead of what is known of the directory, so any will do.
    let is_path = place.starts_with(['~', '/']) || place.get(1..3) == Some(":\\");
    is_path || cwd.is_some_and(|cwd| cwd.file_name().is_some_and(|name| place == name))
}

/// A directory as people write it: `~/src/app`.
fn short_path(path: &Path, home: Option<&Path>) -> String {
    let text = path.to_string_lossy();
    let home = home.filter(|home| home.parent().is_some());
    if let Some(rest) = home.and_then(|home| path.strip_prefix(home).ok()) {
        let rest = rest.to_string_lossy();
        return title::sanitize(&if rest.is_empty() { "~".into() } else { format!("~/{rest}") });
    }
    // In a distro of WSL, whose home directory Windows does not know.
    #[cfg(any(windows, test))]
    if let Some(rest) = text.strip_prefix("/home/") {
        let rest = rest.split_once('/').map_or(String::new(), |(_, rest)| format!("/{rest}"));
        return title::sanitize(&format!("~{rest}"));
    }
    title::sanitize(&text)
}

impl WinState {
    pub fn sidebar_w(&self) -> f32 {
        let cell = self.gfx.cell_w;
        let wanted = self.sidebar_px.or_else(|| {
            let scale = self.gfx.scale();
            self.config.ui.sidebar_width.map(|w| w * scale)
        });
        let wanted = wanted.unwrap_or_else(|| {
            // In a narrow window the terminal needs the room more.
            let window = self.gfx.size().0;
            (cell * SIDEBAR).min(window * 0.33).max(cell * SIDEBAR / 2.0)
        });
        wanted.clamp(cell * SIDEBAR_RANGE.0, cell * SIDEBAR_RANGE.1).round()
    }

    pub fn areas(&self) -> Areas {
        let sidebar = self.sidebar_on.then(|| self.sidebar_w());
        Areas::of(self.gfx.size(), sidebar, self.notice.len(), &self.gfx.metrics())
    }

    pub fn frames(&self) -> Frames {
        Frames::of(self.areas().main, &self.gfx.metrics())
    }

    /// How many rows of a list fit into the window.
    pub fn list_room(&self) -> usize {
        List::room(self.gfx.size().1, &self.gfx.metrics())
    }

    /// The color of the project of a tab.
    fn color_of(&self, tab: &Tab) -> usize {
        tab.focused().seen.color
    }

    /// The agents that wait, but not the one in the focused pane, because that is
    /// where the user is already. First those that the user has not seen yet, and
    /// of these the one that has waited the longest.
    fn waiting(&self) -> Vec<(usize, &Pane)> {
        let here = self.tabs[self.active].active_pane;
        let mut waiting: Vec<(usize, &Pane)> = self
            .tabs
            .iter()
            .enumerate()
            .flat_map(|(i, tab)| tab.panes.iter().map(move |pane| (i, pane)))
            .filter(|(_, pane)| pane.state == State::NeedsInput && pane.id != here)
            .collect();
        waiting.sort_by_key(|(_, pane)| (pane.looked_at, pane.needs_since));
        waiting
    }

    /// The name of an agent that waits: that of the tab if it is about this pane.
    fn name_of(&self, tab: usize, pane: &Pane) -> String {
        let tab = &self.tabs[tab];
        let alone = tab.panes.len() == 1 || tab.speaker().id == pane.id;
        if alone { tab.row_name() } else { pane.row_name() }
    }

    fn tab_row(&self, index: usize, name: String, in_card: Option<u64>) -> TabRow {
        let tab = &self.tabs[index];
        let pane = tab.speaker();
        let state = tab.state();
        // The card says it already.
        let since = pane.state_since().filter(|_| in_card != Some(pane.id));
        TabRow {
            index,
            name,
            state,
            time: since.map_or(String::new(), |since| {
                self.lang.short_time(since.elapsed(), state == State::Working)
            }),
            activity: pane.activity.clone(),
            selected: index == self.active,
        }
    }

    /// The tabs by project (Git root, else the directory, on the file system the
    /// tab's shell sees).
    fn groups(&self, in_card: Option<u64>) -> Vec<Group> {
        let mut groups: Vec<(&Project, Vec<usize>)> = Vec::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            let project = tab.project();
            match groups.iter_mut().find(|(p, _)| *p == project) {
                Some((_, list)) => list.push(i),
                None => groups.push((project, vec![i])),
            }
        }
        let first = |list: &[usize]| self.tabs[list[0]].focused();
        let headers = group_headers(
            &groups
                .iter()
                .map(|(project, list)| (*project, first(list).profile.name.as_str()))
                .collect::<Vec<_>>(),
        );
        let groups = groups.iter().zip(headers);
        groups
            .map(|((_, list), name)| Group {
                name,
                color: first(list).seen.color,
                tabs: list
                    .iter()
                    .map(|&i| {
                        let tab = &self.tabs[i];
                        let name = if self.sidebar_on { tab.row_name() } else { tab.top_name() };
                        self.tab_row(i, name, in_card)
                    })
                    .collect(),
            })
            .collect()
    }

    fn sidebar_words(&self) -> Sidebar {
        let waiting: Vec<Waiting> = self
            .waiting()
            .into_iter()
            .map(|(tab, pane)| {
                let time = pane.needs_since.map(|since| since.elapsed()).unwrap_or_default();
                Waiting {
                    tab,
                    pane: pane.id,
                    project: pane.seen.project.name(),
                    name: self.name_of(tab, pane),
                    since: self.lang.waiting_since(time),
                    short_since: self.lang.short_time(time, false),
                    question: pane.question.clone(),
                }
            })
            .collect();
        let new_tab_keys = match self.prefix.chord {
            Some(chord) => format!("{} c", chord.label()),
            None if cfg!(target_os = "macos") => "⌘T".into(),
            None => "Ctrl+Shift+T".into(),
        };
        Sidebar {
            lang: self.lang,
            groups: self.groups(waiting.first().map(|first| first.pane)),
            waiting,
            new_tab: new_tab_label(self.lang.new_tab()),
            new_tab_keys,
            hints: self.key_hints(),
        }
    }

    fn status_words(&self) -> StatusLine {
        let tab = &self.tabs[self.active];
        let pane = tab.focused();
        let count = |state: State| {
            self.tabs.iter().flat_map(|tab| &tab.panes).filter(|pane| pane.state == state).count()
        };
        let waiting = self.waiting();
        let note = waiting.first().filter(|_| !self.sidebar_on).map(|&(tab, first)| {
            let time = first.needs_since.map(|since| since.elapsed()).unwrap_or_default();
            WaitingNote {
                hit: Hit::Waiting { tab, pane: first.id },
                texts: self.lang.waiting_notes(&self.name_of(tab, first), time, waiting.len()),
            }
        });
        let input = |label: &str, text: &str| {
            let text = format!("{text}{}", self.preedit.as_deref().unwrap_or_default());
            Input { label: label.into(), text }
        };
        let home = std::env::home_dir();
        StatusLine {
            project: pane.seen.project.name(),
            path: pane.seen.cwd.as_ref().map_or(String::new(), |cwd| short_path(cwd, home.as_deref())),
            agents: self.lang.agents(count(State::Working), count(State::Done)),
            waiting: note,
            input: match (&self.renaming, &self.search) {
                (Some(renaming), _) => Some(input(self.lang.tab_name(), &renaming.text)),
                (None, Some(SearchState { toward: Some(toward), query, .. })) => {
                    Some(input(self.lang.search_toward(*toward == Direction::Right), query))
                }
                (None, Some(search)) => Some(input(self.lang.search(), &search.query)),
                (None, None) => None,
            },
            mode: self
                .prefix
                .chord
                .filter(|_| self.prefix.waiting())
                .map(|chord| (chord.label(), self.lang.prefix_way_out().into())),
        }
    }

    fn pane_words(&self) -> Vec<Framed> {
        let tab = &self.tabs[self.active];
        let row_name = tab.row_name();
        let leaves = tab.layout.leaves();
        let number_of = |id: u64| {
            let index = leaves.iter().position(|&leaf| leaf == id)?;
            PANE_NUMBERS.chars().nth(index)
        };
        let (parts, _) = self.active_layout();
        let panes = parts.into_iter().filter_map(|(id, part)| Some((tab.pane(id)?, part)));
        panes
            .map(|(pane, part)| {
                let name = pane.program();
                // Not what the list of tabs says about it.
                let detail = pane.topic().filter(|topic| *topic != name && *topic != row_name);
                let copy = pane.copy.as_ref();
                Framed {
                    part,
                    focused: pane.id == tab.active_pane,
                    state: pane.state,
                    name,
                    detail: detail.unwrap_or_default(),
                    zoomed: match tab.zoomed {
                        true => self.lang.zoomed(tab.panes.len()),
                        false => String::new(),
                    },
                    copying: copy
                        .map_or(String::new(), |copy| self.lang.copy_position(copy.position())),
                    number: self.numbers_until.and_then(|_| number_of(pane.id)),
                }
            })
            .collect()
    }

    fn list_words(&self) -> Option<List> {
        if let Some(sw) = &self.switcher {
            let row = |(k, &i): (usize, &usize)| {
                let key = (i + 1).to_string();
                let selected = k == sw.selected;
                if sw.mode == SwitcherMode::Shells {
                    let text = sw.shells[i].name.clone();
                    let detail = String::new();
                    return ListRow { key, text, detail, state: State::Idle, color: None, selected };
                }
                let tab = &self.tabs[i];
                ListRow {
                    key,
                    text: tab.row_name(),
                    detail: tab.project().name(),
                    state: tab.state(),
                    color: Some(self.color_of(tab)),
                    selected,
                }
            };
            return Some(List {
                title: match sw.mode {
                    SwitcherMode::Tabs => self.lang.find_tab(),
                    SwitcherMode::Shells => self.lang.shell(),
                }
                .into(),
                query: Some(sw.query.clone() + self.preedit.as_deref().unwrap_or_default()),
                rows: sw.hits.iter().take(self.switcher_rows()).enumerate().map(row).collect(),
            });
        }
        let top = self.key_list?;
        let prefix = self.prefix.chord.map(|chord| chord.label()).unwrap_or_default();
        let send = self.lang.send_prefix(&prefix);
        let mut keys = self.lang.prefix_keys();
        keys.push((&prefix, &send));
        let room = self.list_room();
        let more = if keys.len() > room { "   ↑↓" } else { "" };
        let rows = keys.iter().skip(top).take(room).map(|(key, does)| ListRow {
            key: key.to_string(),
            text: does.to_string(),
            detail: String::new(),
            state: State::Idle,
            color: None,
            selected: false,
        });
        Some(List {
            title: self.lang.prefix_keys_title(&prefix) + more,
            query: None,
            rows: rows.collect(),
        })
    }

    /// How many rows the popup to choose from has.
    pub fn switcher_rows(&self) -> usize {
        let hits = self.switcher.as_ref().map_or(0, |sw| sw.hits.len());
        hits.min(SWITCHER_ROWS).min(self.list_room())
    }

    fn words(&self) -> Words {
        let sidebar = self.sidebar_words();
        let popup = self.switcher.is_some() || self.key_list.is_some();
        let typing = self.search.is_some() || self.renaming.is_some();
        let elsewhere = popup || typing || self.pending_close.is_some();
        Words {
            sidebar,
            status: self.status_words(),
            panes: self.pane_words(),
            notice: (!self.notice.is_empty()).then(|| Notice {
                lines: self.notice.iter().map(|message| self.lang.message(message)).collect(),
                severe: self.notice.iter().any(Message::severe),
            }),
            list: self.list_words(),
            question: self.pending_close.as_ref().map(|confirm| Question {
                text: self.lang.confirm_close(
                    &confirm.running,
                    match confirm.target {
                        CloseTarget::Tab(_) => Closing::Tab(&confirm.title),
                        CloseTarget::Pane(_) => Closing::Pane(&confirm.title),
                        CloseTarget::Window => Closing::Window,
                    },
                ),
                cancel: self.lang.cancel_button(),
                close: self.lang.close_button(),
            }),
            preedit: self.preedit.clone().filter(|_| !elsewhere),
        }
    }

    /// Asks for a new frame if anything around the terminals would look
    /// different in it.
    pub fn redraw_if_changed(&mut self) {
        self.update_window_title();
        if self.words.as_ref() != Some(&self.words()) {
            self.window.request_redraw();
        }
    }

    /// Draws a frame. Returns whether it is on the screen.
    pub fn redraw(&mut self) -> bool {
        let areas = self.areas();
        let frames = Frames::of(areas.main, &self.gfx.metrics());
        let words = self.words();
        let color = self.color_of(&self.tabs[self.active]);
        let tint = self.theme.project(color);
        let focused_match = self.search.as_ref().and_then(|search| search.focused.clone());

        let tab = &mut self.tabs[self.active];
        let mut views = Vec::with_capacity(words.panes.len());
        // Where the program's cursor is, for what the input method shows.
        let mut cursor_at = None;
        for (id, part) in tab.pane_rects(frames.layout(areas.main)).0 {
            let focused = id == tab.active_pane;
            let Some(pane) = tab.pane_mut(id) else { continue };
            let found = pane.copy.as_ref().and_then(|copy| copy.found.clone());
            let found = focused_match.clone().filter(|_| focused).or(found);
            let text = frames.text(part);
            let view = build_pane_view(pane, text, focused, &self.palette, tint, found);
            if let Some(((col, row), _)) = view.cursor {
                cursor_at = Some(Rect {
                    x: text.x + col as f32 * self.gfx.cell_w,
                    y: text.y + row as f32 * self.gfx.cell_h,
                    w: self.gfx.cell_w,
                    h: self.gfx.cell_h,
                });
            }
            views.push(view);
        }

        let m = self.gfx.metrics();
        let scroll = &mut self.scroll;
        let picture =
            words.draw(&areas, &frames, tint, &self.theme, cursor_at, scroll, m, &mut self.gfx.texts);
        if let Some(at) = picture.caret.or(cursor_at)
            && self.last_ime_pos != Some(at)
        {
            self.last_ime_pos = Some(at);
            self.window.set_ime_cursor_area(
                PhysicalPosition::new(at.x as f64, at.y as f64),
                PhysicalSize::new(at.w as f64, at.h as f64),
            );
        }
        let presented = self.gfx.render(self.theme.bg, &views, &picture);
        if presented {
            self.window.up_to_date();
        }
        self.words = Some(words);
        self.picture = picture;
        presented
    }
}

impl Words {
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &self,
        areas: &Areas,
        frames: &Frames,
        tint: &Tint,
        theme: &Theme,
        cursor: Option<Rect>,
        scroll: &mut Scroll,
        m: Metrics,
        measure: &mut dyn Measure,
    ) -> Picture {
        let mut c = Canvas::new(m, measure);
        if let Some(area) = areas.sidebar {
            self.sidebar.draw(area, theme, scroll, &mut c);
        }
        if let Some(bar) = areas.top {
            let groups = &self.sidebar.groups;
            let mut tabs: Vec<_> = groups
                .iter()
                .flat_map(|group| group.tabs.iter().map(|tab| (group.color, tab)))
                .collect();
            tabs.sort_by_key(|(_, tab)| tab.index);
            TopTabs { tabs: &tabs, new_tab: "+" }.draw(bar, theme, &mut c);
        }
        self.status.draw(areas.status, tint, &mut c, theme);
        if let (Some(notice), Some(strip)) = (&self.notice, areas.notice) {
            notice.draw(strip, theme, &mut c);
        }
        frames::draw(frames, &self.panes, tint, theme, &mut c);
        // What is being composed is over what the program has there.
        if let (Some(text), Some(at)) = (&self.preedit, cursor) {
            c.next_layer();
            let w = c.width(text, Font::NORMAL).max(at.w);
            c.fill(Rect { w, ..at }, theme.line);
            c.text(text, Font::NORMAL, theme.text, at.x, at.y + at.h / 2.0, w + 1.0);
        }
        if let Some(list) = &self.list {
            c.next_layer();
            list.draw(areas.window, tint, theme, &mut c);
        }
        if let Some(question) = &self.question {
            c.next_layer();
            question.draw(areas.window, theme, &mut c);
        }
        c.picture
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::tests::metrics;

    #[test]
    fn a_new_window_has_room_for_a_terminal() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let m = metrics(scale);
            let size = (WINDOW.0 as f32 * scale, WINDOW.1 as f32 * scale);
            let main = Areas::of(size, Some(SIDEBAR * m.cell.0), 0, &m).main;
            let frames = Frames::of(main, &m);
            let text = frames.text(frames.layout(main));
            assert!(text.w / m.cell.0 >= 86.0, "{} at {scale}", text.w / m.cell.0);
            assert!(text.h / m.cell.1 >= 32.0, "{} at {scale}", text.h / m.cell.1);
        }
    }

    #[test]
    fn everything_in_the_window_has_a_place() {
        let m = metrics(1.0);
        for size in [(1100.0, 750.0), (300.0, 200.0), (120.0, 60.0)] {
            for sidebar in [None, Some(90.0)] {
                for notice in [0, 3] {
                    let areas = Areas::of(size, sidebar, notice, &m);
                    assert_eq!(areas.sidebar.is_some(), areas.top.is_none());
                    let below = areas.notice.unwrap_or(areas.status);
                    assert!(areas.main.y + areas.main.h <= below.y.max(areas.main.y + 40.0) + 0.5);
                    assert_eq!(areas.status.y + areas.status.h, size.1);
                }
            }
        }
        assert!(Areas::of((1100.0, 750.0), None, 3, &m).notice.is_some());
        assert!(Areas::of((1100.0, 180.0), None, 3, &m).notice.is_none(), "the terminal first");
    }

    #[test]
    fn a_prompt_that_says_where_it_is_does_not_name_the_tab() {
        let cwd = Some(Path::new("/home/me/src/app"));
        for title in ["me@host: ~/src/app", "me@host:/srv", "~/src/app", "/home/me", "app", r"C:\src"] {
            assert!(only_a_place(title, cwd), "{title}");
        }
        for title in ["deploy", "Note: ~/src is full", "app logs", "me@host", ""] {
            assert!(!only_a_place(title, cwd), "{title}");
        }
        assert!(!only_a_place("app", None));
    }

    #[test]
    fn the_home_directory_is_short() {
        let short = |path: &str| short_path(Path::new(path), Some(Path::new("/Users/me")));
        assert_eq!(short("/Users/me"), "~");
        assert_eq!(short("/Users/me/src/app"), "~/src/app");
        assert_eq!(short("/Users/mei/src"), "/Users/mei/src");
        // In a distro.
        assert_eq!(short("/home/ubuntu"), "~");
        assert_eq!(short("/home/ubuntu/src"), "~/src");
        assert_eq!(short("/srv/a\u{202e}b"), "/srv/ab");
        assert_eq!(short_path(Path::new("/srv"), Some(Path::new("/"))), "/srv");
    }
}
