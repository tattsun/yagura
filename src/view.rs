//! From the state of the window to what is on the screen: where things are, what
//! they say, and when that has changed.

use std::path::Path;
use std::time::Instant;

use alacritty_terminal::index::Direction;
use winit::dpi::{PhysicalPosition, PhysicalSize};

use super::{
    CloseTarget, PANE_NUMBERS, Pane, Renaming, SWITCHER_ROWS, SearchState, SwitcherMode, Tab, WinState,
    build_pane_view, group_headers, new_tab_label,
};
use crate::agent::{self, State};
use crate::canvas::{Canvas, Cut, Font, Hit, Measure, Metrics, Picture, TabsAt};
use crate::chrome::{BAR, Input, List, ListRow, Notice, Question, StatusLine, TopTabs, WaitingNote};
use crate::config::Message;
use crate::drag::Carried;
use crate::frames::{self, Framed, Frames, Resume};
use crate::incoming::Landing;
use crate::keys::{Guide, Key, KeyList};
use crate::lang::{Closing, Hints};
use crate::links::Destination;
use crate::news;
use crate::pane::Rect;
use crate::resume::Offer;
use crate::shortcuts::Os;
use crate::sidebar::{Button, Group, Scroll, Sidebar, TabRow, Waiting};
use crate::theme::{Hue, Theme, Tint};
use crate::title;

/// The size of a new window, in logical pixels: with the usual font, the terminal
/// in it has more than 80 columns and 30 rows.
pub const WINDOW: (f32, f32) = (1240.0, 760.0);

/// How wide the sidebar is when nobody has said, in characters, in a small window and
/// in a large one, and the least and the most it can be.
const SIDEBAR: (f32, f32) = (27.0, 36.0);
const SIDEBAR_RANGE: (f32, f32) = (10.0, 60.0);

/// The first of these.
fn usual_sidebar_w(window: f32, m: &Metrics) -> f32 {
    let (small, large) = SIDEBAR;
    let characters = small + (large - small) * m.air.x;
    // In a narrow window the terminal needs the room more.
    (m.cell.0 * characters).min(window * 0.33).max(m.cell.0 * large / 2.0)
}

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
    pub fn of(size: (f32, f32), sidebar: Option<f32>, notice: usize, m: &Metrics) -> Self {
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
            Rect { x: left.round(), y: main.y + main.h, w: size.0 - left.round(), h: notice_h }
        });
        Self {
            window,
            sidebar: sidebar.map(|w| Rect { w: w.round(), h: status.y, ..window }),
            top: sidebar.is_none().then_some(Rect { h: top, ..window }),
            notice,
            status,
            main,
        }
    }

    /// For what is open over everything else. The line at the bottom says what
    /// can be done with it.
    pub fn popups(&self) -> Rect {
        Rect { h: self.status.y, ..self.window }
    }
}

/// What everything around the terminals says, and in which color. If that is the same
/// as in the last frame, there is no need for another one.
#[derive(PartialEq)]
pub struct Words {
    /// Of the place that the focused pane is in.
    color: Hue,
    /// Drawn as a sidebar, or at the top.
    sidebar: Sidebar,
    status: StatusLine,
    panes: Vec<Framed>,
    notice: Option<Notice>,
    guide: Option<Guide>,
    list: Option<List>,
    key_list: Option<KeyList>,
    question: Option<Question>,
    update: Option<news::Frame>,
    /// Where the link goes that the mouse is on.
    link: Option<Destination>,
    carried: Option<Carried>,
    /// Where the files go that are dragged over the window.
    landing: Option<Landing>,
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
        match self.state() {
            State::Idle => title,
            _ => agent::without_mark(title),
        }
    }

    /// The name of its tab under the name of the project.
    pub fn row_name(&self) -> String {
        let part = self.seen.part.as_ref().filter(|_| self.seen.program.is_none());
        let place = || Some(title::sanitize(part?)).filter(|part| !part.is_empty());
        self.topic().or_else(place).unwrap_or_else(|| self.program())
    }

    /// Since when it has been in the state it is in, if that matters to anybody.
    pub fn state_since(&self) -> Option<Instant> {
        match self.state() {
            State::Idle | State::Resting => None,
            State::Working => Some(self.working_since),
            State::NeedsInput | State::Done | State::Failed => Some(self.since),
        }
    }
}

impl Tab {
    /// The pane that the entry in the list is about: the one that needs the user
    /// the most, or else the focused one.
    pub fn speaker(&self) -> &Pane {
        let urgent = self.panes.iter().max_by_key(|pane| {
            (pane.state(), pane.id == self.active_pane)
        });
        urgent.filter(|pane| pane.state() != State::Idle).unwrap_or(self.focused())
    }

    fn row_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.speaker().row_name())
    }

    /// Everything it is or could be called.
    pub fn search_text(&self) -> String {
        let word = self.speaker().word.as_ref();
        // One that runs on another computer has no other name than this.
        let app = word.and_then(|word| word.app.as_deref()).unwrap_or_default();
        format!("{} {} {app}", self.row_name(), self.display_title())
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
    /// Not a whole number of pixels: see [`Metrics::exact_x`].
    pub fn sidebar_w(&self) -> f32 {
        let cell = self.gfx.cell_w;
        let wanted = self.sidebar_px.or_else(|| {
            let scale = self.gfx.scale();
            self.config.ui.sidebar_width.map(|w| w * scale)
        });
        let wanted = wanted
            .unwrap_or_else(|| usual_sidebar_w(self.gfx.size().0, &self.gfx.metrics()));
        wanted.clamp(cell * SIDEBAR_RANGE.0, cell * SIDEBAR_RANGE.1)
    }

    pub fn areas(&self) -> Areas {
        let sidebar = self.sidebar_on.then(|| self.sidebar_w());
        Areas::of(self.gfx.size(), sidebar, self.notice.len(), &self.gfx.metrics())
    }

    pub fn frames(&self) -> Frames {
        Frames::of(self.areas().main, &self.gfx.metrics())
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
            .filter(|(_, pane)| pane.state() == State::NeedsInput && pane.id != here)
            .collect();
        waiting.sort_by_key(|(_, pane)| (pane.looked_at, pane.since));
        waiting
    }

    /// The name of an agent that waits: that of the tab if it is about this pane.
    fn name_of(&self, tab: usize, pane: &Pane) -> String {
        let tab = &self.tabs[tab];
        let alone = tab.panes.len() == 1 || tab.speaker().id == pane.id;
        if alone { tab.row_name() } else { pane.row_name() }
    }

    /// The name of a tab where the user sees it all the time.
    pub fn name_in_list(&self, tab: &Tab) -> String {
        if self.sidebar_on { tab.row_name() } else { tab.top_name() }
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
            activity: pane.activity().to_string(),
            resumes: tab.panes.iter().any(|pane| pane.offered().is_some()),
            selected: index == self.active,
            gone: self.is_gone(index),
        }
    }

    /// The tabs by project (Git root, else the directory, on the file system the
    /// tab's shell sees). See `order` for why each has only one group.
    fn groups(&self, in_card: Option<u64>) -> Vec<Group> {
        let groups: Vec<&[Tab]> = self.tabs.chunk_by(|a, b| a.project == b.project).collect();
        let first = groups.iter().map(|tabs| &tabs[0]);
        let named = first.map(|tab| (&tab.project, tab.focused().profile.name.as_str()));
        let headers = group_headers(&named.collect::<Vec<_>>());
        let mut index = 0;
        let mut row = |tab: &Tab| {
            index += 1;
            self.tab_row(index - 1, self.name_in_list(tab), in_card)
        };
        let groups = groups.into_iter().zip(headers);
        groups
            .map(|(tabs, name)| Group {
                name,
                color: tabs[0].color(),
                tabs: tabs.iter().map(&mut row).collect(),
            })
            .collect()
    }

    fn sidebar_words(&self) -> Sidebar {
        let waiting: Vec<Waiting> = self
            .waiting()
            .into_iter()
            .map(|(tab, pane)| {
                let time = pane.since.elapsed();
                Waiting {
                    tab,
                    pane: pane.id,
                    project: pane.seen.project.name(),
                    name: self.name_of(tab, pane),
                    since: self.lang.waiting_since(time),
                    short_since: self.lang.short_time(time, false),
                    question: pane.asks_for(self.lang),
                }
            })
            .collect();
        let new_tab_keys = match self.prefix.chord {
            Some(chord) => format!("{} c", chord.label()),
            None => Os::HERE.chord("T"),
        };
        let (mark, label) = match self.sidebar_on {
            true => (TabsAt::Top, self.lang.tabs_at_top()),
            false => (TabsAt::Left, self.lang.tabs_in_sidebar()),
        };
        Sidebar {
            lang: self.lang,
            groups: self.groups(waiting.first().map(|first| first.pane)),
            waiting,
            new_tab: Button {
                mark: None,
                label: new_tab_label(self.lang.new_tab()),
                keys: new_tab_keys,
                hovered: self.hovered == Some(Hit::NewTab),
            },
            switch: Button {
                mark: Some(mark),
                label: label.into(),
                keys: Os::HERE.chord("B"),
                hovered: self.hovered == Some(Hit::SwitchList),
            },
        }
    }

    fn status_words(&self) -> StatusLine {
        let tab = &self.tabs[self.active];
        let pane = tab.focused();
        let count = |state: State| {
            self.tabs.iter().flat_map(|tab| &tab.panes).filter(|pane| pane.state() == state).count()
        };
        let waiting = self.waiting();
        let note = waiting.first().filter(|_| !self.sidebar_on).map(|&(tab, first)| {
            let time = first.since.elapsed();
            WaitingNote {
                hit: Hit::Waiting { tab, pane: first.id },
                texts: self.lang.waiting_notes(&self.name_of(tab, first), time, waiting.len()),
            }
        });
        let input = |label: &str, text: &str, note: Option<&'static str>| {
            let text = format!("{text}{}", self.preedit.as_deref().unwrap_or_default());
            Input { label: label.into(), text, note }
        };
        let home = std::env::home_dir();
        StatusLine {
            project: pane.seen.project.name(),
            path: pane.seen.cwd.as_ref().map_or(String::new(), |cwd| short_path(cwd, home.as_deref())),
            agents: self.lang.agents(
                count(State::Working),
                count(State::Failed),
                count(State::Done),
            ),
            waiting: note,
            update: self.corner.as_ref().and_then(|corner| corner.pill(self.lang)),
            input: match (&self.renaming, &self.search) {
                (Some(Renaming { text, .. }), _) => {
                    let empty = text.is_empty() && self.preedit.is_none();
                    let note = empty.then(|| self.lang.automatic_name());
                    Some(input(self.lang.tab_name(), text, note))
                }
                (None, Some(SearchState { toward: Some(toward), query, .. })) => {
                    Some(input(self.lang.search_toward(*toward == Direction::Right), query, None))
                }
                (None, Some(search)) => {
                    let missing = !search.query.is_empty() && search.focused.is_none();
                    let note = missing.then(|| self.lang.no_match());
                    Some(input(self.lang.search(), &search.query, note))
                }
                (None, None) => None,
            },
            mode: (self.prefix.chord)
                .filter(|_| self.prefix.waiting() || self.prefix.repeating())
                .map(|chord| chord.label()),
            hints: self.hints(),
        }
    }

    /// What can be done with what is open right now.
    fn hints(&self) -> Hints {
        if self.carrying() {
            self.drag_hints()
        } else if self.pending_close.is_some() {
            // The buttons say it.
            Hints::new()
        } else if self.renaming.is_some() {
            self.lang.rename_hints()
        } else if self.key_list.is_some() {
            self.lang.list_hints(self.picture.rows.last_top > 0)
        } else if self.numbers_until.is_some() {
            self.lang.number_hints()
        } else if let Some(corner) = self.corner.as_ref().filter(|corner| corner.waits_for_key()) {
            corner.hints(self.lang)
        } else if self.switcher.is_some() {
            self.lang.switcher_hints()
        } else if let Some(search) = &self.search {
            match search.toward {
                Some(_) => self.lang.copy_search_hints(),
                None => self.lang.search_hints(),
            }
        } else if self.prefix.waiting() {
            self.lang.prefix_hints()
        } else if self.copying() {
            self.lang.copy_hints()
        } else {
            Hints::new()
        }
    }

    fn resume_words(&self, tab: &Tab, pane: &Pane, offer: &Offer) -> Resume {
        // The key is for the pane with the focus.
        let chord = self.prefix.chord.filter(|_| pane.id == tab.active_pane);
        Resume {
            label: self.lang.resume(offer.agent.name()),
            short: offer.agent.name().into(),
            keys: chord.map_or(String::new(), |chord| format!("{} r", chord.label())),
            hovered: self.hovered == Some(Hit::Resume(pane.id)),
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
                    id: pane.id,
                    part,
                    focused: pane.id == tab.active_pane,
                    state: pane.state(),
                    name,
                    detail: detail.unwrap_or_default(),
                    zoomed: match tab.zoomed {
                        true => self.lang.zoomed(tab.panes.len()),
                        false => String::new(),
                    },
                    copying: copy
                        .map_or(String::new(), |copy| self.lang.copy_position(copy.position())),
                    resume: pane.offered().map(|offer| self.resume_words(tab, pane, offer)),
                    number: self.numbers_until.and_then(|_| number_of(pane.id)),
                    // Alone it is the tab itself, which is in the list.
                    movable: tab.panes.len() > 1,
                    hovered: tab.panes.len() > 1 && self.hovered == Some(Hit::PaneName(pane.id)),
                    gone: self.is_pane_gone(pane.id),
                }
            })
            .collect()
    }

    fn list_words(&self) -> Option<List> {
        let sw = self.switcher.as_ref()?;
        let row = |(k, &i): (usize, &usize)| {
            let number = (i + 1).to_string();
            let selected = k == sw.selected;
            if sw.mode == SwitcherMode::Shells {
                let text = sw.shells[i].name.clone();
                let detail = String::new();
                return ListRow { number, text, detail, state: State::Idle, color: None, selected };
            }
            let tab = &self.tabs[i];
            ListRow {
                number,
                text: tab.row_name(),
                detail: tab.project.name(),
                state: tab.state(),
                color: Some(tab.color()),
                selected,
            }
        };
        Some(List {
            title: match sw.mode {
                SwitcherMode::Tabs => self.lang.find_tab(),
                SwitcherMode::Shells => self.lang.shell(),
            }
            .into(),
            query: sw.query.clone() + self.preedit.as_deref().unwrap_or_default(),
            rows: sw.hits.iter().take(self.switcher_rows()).enumerate().map(row).collect(),
            nothing: self.lang.nothing_found(),
        })
    }

    fn key_list_words(&self) -> Option<KeyList> {
        let top = self.key_list?;
        let prefix = self.prefix.chord.map(|chord| chord.label()).unwrap_or_default();
        Some(KeyList {
            title: self.lang.keys().into(),
            groups: self.lang.all_keys(&prefix, Os::HERE, self.corner.is_some()),
            top,
        })
    }

    /// How many rows the popup to choose from has.
    pub fn switcher_rows(&self) -> usize {
        let hits = self.switcher.as_ref().map_or(0, |sw| sw.hits.len());
        hits.min(SWITCHER_ROWS).min(List::room(self.areas().popups().h, &self.gfx.metrics()))
    }

    fn words(&self) -> Words {
        let sidebar = self.sidebar_words();
        let popup = self.switcher.is_some() || self.key_list.is_some();
        let typing = self.search.is_some() || self.renaming.is_some();
        let elsewhere = popup || typing || self.pending_close.is_some();
        Words {
            color: self.tabs[self.active].focused().seen.color,
            sidebar,
            status: self.status_words(),
            panes: self.pane_words(),
            notice: (!self.notice.is_empty()).then(|| Notice {
                lines: self.notice.iter().map(|message| self.lang.message(message)).collect(),
                severe: self.notice.iter().any(Message::severe),
            }),
            guide: self.prefix.hesitates(Instant::now()).then(|| {
                let split = self.tabs[self.active].panes.len() > 1;
                Guide { keys: Key::all(self.lang.guide(split)) }
            }),
            list: self.list_words(),
            key_list: self.key_list_words(),
            question: self.pending_close.as_ref().map(|confirm| Question {
                text: self.lang.confirm_close(
                    &confirm.running,
                    match confirm.target {
                        CloseTarget::Tab(_) => Closing::Tab(&confirm.title),
                        CloseTarget::Pane(_) => Closing::Pane(&confirm.title),
                        CloseTarget::Window => Closing::Window,
                        CloseTarget::Restart => Closing::Restart,
                    },
                    self.keeper.is_on(),
                ),
                cancel: self.lang.cancel_button(),
                close: match confirm.target {
                    CloseTarget::Restart => self.lang.restart_button(),
                    _ => self.lang.close_button(),
                },
            }),
            update: self.corner.as_ref().and_then(|corner| {
                let prefix = self.prefix.chord.map(|chord| chord.label());
                corner.frame(self.lang, prefix, self.keeper.is_on())
            }),
            link: self.links.destination((self.gfx.cell_w, self.gfx.cell_h)),
            carried: self.carried(),
            landing: self.landing(),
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
        // A program may have written something else where the mouse is.
        self.look_for_link();
        let areas = self.areas();
        let frames = Frames::of(areas.main, &self.gfx.metrics());
        let words = self.words();
        let tint = self.theme.tint(words.color);
        let focused_match = self.search.as_ref().and_then(|search| search.focused.clone());

        let tab = &mut self.tabs[self.active];
        let mut views = Vec::with_capacity(words.panes.len());
        // Where the program takes text, for what the input method shows, and the terminal
        // that is in.
        let mut typing = None;
        for (id, part) in tab.pane_rects(frames.layout(areas.main)).0 {
            let focused = id == tab.active_pane;
            let Some(pane) = tab.pane_mut(id) else { continue };
            let found = pane.copy.as_ref().and_then(|copy| copy.found.clone());
            let found = focused_match.clone().filter(|_| focused).or(found);
            let text = frames.text(part);
            let mut view = build_pane_view(pane, text, focused, &self.palette, tint, found);
            view.underlines = self.links.underlines(id, &view.cells);
            if let Some((col, row)) = view.typing {
                let at = Rect {
                    x: text.x + col as f32 * self.gfx.cell_w,
                    y: text.y + row as f32 * self.gfx.cell_h,
                    w: self.gfx.cell_w,
                    h: self.gfx.cell_h,
                };
                typing = Some((at, text));
            }
            views.push(view);
        }

        let m = self.gfx.metrics();
        let scroll = &mut self.scroll;
        let picture =
            words.draw(&areas, &frames, tint, &self.theme, typing, scroll, m, &mut self.gfx.texts);
        if let Some(at) = picture.caret.or(typing.map(|(at, _)| at))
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
        if picture.rows != self.picture.rows {
            // The line at the bottom says whether the list can be scrolled.
            self.window.request_redraw();
        }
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
        typing: Option<(Rect, Rect)>,
        scroll: &mut Scroll,
        m: Metrics,
        measure: &mut dyn Measure,
    ) -> Picture {
        let mut c = Canvas::new(m, measure);
        if let Some(area) = areas.sidebar {
            self.sidebar.draw(area, theme, scroll, &mut c);
        }
        if let Some(bar) = areas.top {
            let Sidebar { groups, new_tab, switch, .. } = &self.sidebar;
            TopTabs { groups, new_tab, switch }.draw(bar, theme, &mut c);
        }
        self.status.draw(areas.status, tint, &mut c, theme);
        if let (Some(notice), Some(strip)) = (&self.notice, areas.notice) {
            notice.draw(strip, theme, &mut c);
        }
        frames::draw(frames, &self.panes, tint, theme, &mut c);
        // What is being composed is over what the program has there.
        if let (Some(text), Some((at, terminal))) = (&self.preedit, typing) {
            c.next_layer();
            let place = place_to_compose(c.width(text, Font::NORMAL), at, terminal);
            c.fill(place, theme.line);
            let middle = place.y + place.h / 2.0;
            c.text_cut(text, Font::NORMAL, theme.text, place.x, middle, place.w + 1.0, Cut::Start);
            c.picture.caret = Some(Rect { w: at.w, ..place });
        }
        if let Some(link) = &self.link {
            c.next_layer();
            link.draw(areas.main, theme, &mut c);
        }
        // Below what is open over the panes, which would not be readable through it.
        if let Some(landing) = &self.landing {
            landing.draw(theme, &mut c);
        }
        if let Some(update) = &self.update {
            c.next_layer();
            let above = Rect { h: areas.main.y + areas.main.h, ..areas.window };
            update.draw(above, theme, &mut c);
        }
        if let Some(guide) = &self.guide {
            c.next_layer();
            guide.draw(frames.frame(frames.layout(areas.main)), theme, &mut c);
        }
        if let Some(list) = &self.list {
            c.next_layer();
            list.draw(areas.popups(), tint, theme, &mut c);
        }
        if let Some(list) = &self.key_list {
            c.next_layer();
            list.draw(areas.popups(), tint, theme, &mut c);
        }
        if let Some(question) = &self.question {
            c.next_layer();
            question.draw(areas.window, theme, &mut c);
        }
        if let Some(carried) = &self.carried {
            carried.draw(areas, theme, &mut c);
        }
        c.picture
    }
}

/// Where text that wide goes while it is being composed: at the cursor, or as far left of
/// it as it takes to stay inside the terminal. If it is wider than that, its end is shown.
fn place_to_compose(width: f32, at: Rect, terminal: Rect) -> Rect {
    let w = width.ceil().max(at.w).min(terminal.w);
    Rect { x: at.x.min(terminal.x + terminal.w - w), w, ..at }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::tests::{metrics, metrics_in};
    use crate::pane::{Layout, SplitDir};

    #[test]
    fn a_new_window_has_room_for_a_terminal() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let size = (WINDOW.0 * scale, WINDOW.1 * scale);
            let m = metrics_in(size, scale);
            let main = Areas::of(size, Some(usual_sidebar_w(size.0, &m)), 0, &m).main;
            let frames = Frames::of(main, &m);
            let text = frames.text(frames.layout(main));
            assert!(text.w / m.cell.0 >= 86.0, "{} at {scale}", text.w / m.cell.0);
            assert!(text.h / m.cell.1 >= 32.0, "{} at {scale}", text.h / m.cell.1);
        }
    }

    /// The columns and rows of a terminal, in a window that the user makes larger bit
    /// by bit: a program should not break its lines anew any more often than it has to.
    #[test]
    fn a_larger_window_never_has_less_of_anything() {
        let panes = |dir: SplitDir, count: u64| {
            let mut layout = Layout::Leaf(1);
            for id in 1..count {
                layout.split(id, id + 1, dir);
            }
            layout
        };
        // The size of the sidebar, and of each terminal in characters.
        let sizes = |layout: &Layout, size: (f32, f32), scale: f32, on: bool| {
            let m = metrics_in(size, scale);
            let sidebar = on.then(|| usual_sidebar_w(size.0, &m));
            let main = Areas::of(size, sidebar, 0, &m).main;
            let frames = Frames::of(main, &m);
            let texts = layout.pane_rects(frames.layout(main)).0.into_iter().map(|(_, part)| {
                let text = frames.text(part);
                ((text.w / m.cell.0) as usize, (text.h / m.cell.1) as usize)
            });
            (sidebar.unwrap_or(0.0), texts.collect::<Vec<_>>())
        };
        for (scale, on) in [(1.0, true), (1.25, true), (1.5, true), (2.0, true), (1.0, false)] {
            for count in 1..=4 {
                let layout = panes(SplitDir::SideBySide, count);
                let mut last = sizes(&layout, (700.0 * scale, 800.0 * scale), scale, on);
                for w in (700.0 * scale) as usize..(2600.0 * scale) as usize {
                    let now = sizes(&layout, (w as f32, 800.0 * scale), scale, on);
                    let pairs = now.1.iter().zip(&last.1);
                    let grown = now.0 >= last.0 && pairs.clone().all(|(now, last)| now.0 >= last.0);
                    assert!(grown, "{w} at {scale}: {now:?} after {last:?}");
                    last = now;
                }
                let layout = panes(SplitDir::Stacked, count);
                let width = 1700.0 * scale;
                let mut last = sizes(&layout, (width, 700.0 * scale), scale, on);
                for h in (700.0 * scale) as usize..(1500.0 * scale) as usize {
                    let now = sizes(&layout, (width, h as f32), scale, on);
                    for (now, last) in now.1.iter().zip(&last.1) {
                        assert!(now.1 >= last.1, "{h} at {scale}: {now:?} after {last:?}");
                        assert_eq!(now.0, last.0, "a higher window breaks no lines");
                    }
                    last = now;
                }
            }
        }
    }

    #[test]
    fn what_is_composed_stays_inside_the_terminal() {
        let terminal = Rect { x: 100.0, y: 50.0, w: 800.0, h: 400.0 };
        let at = |x: f32| Rect { x, y: 70.0, w: 10.0, h: 20.0 };
        let place = |width: f32, x: f32| {
            let Rect { x, y, w, h } = place_to_compose(width, at(x), terminal);
            assert_eq!((y, h), (70.0, 20.0), "in the line of the cursor");
            (x, w)
        };
        assert_eq!(place(60.0, 300.0), (300.0, 60.0));
        assert_eq!(place(4.0, 300.0), (300.0, 10.0), "all of the cursor is covered");
        assert_eq!(place(60.0, 840.0), (840.0, 60.0), "it just fits");
        assert_eq!(place(59.3, 890.0), (840.0, 60.0), "from the last column to the left");
        assert_eq!(place(800.0, 890.0), (100.0, 800.0));
        assert_eq!(place(2000.0, 300.0), (100.0, 800.0), "as much of it as there is room for");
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
