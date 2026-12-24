//! yagura: the window, its tabs and panes, and what keys and clicks do. The
//! other modules each say at their top what they are for.

// GUI subsystem: no console window behind the app. eprintln diagnostics are
// discarded on Windows release runs (attach a debugger or use unix builds).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod color;
mod config;
mod config_watch;
mod copy_mode;
mod diag;
mod error;
mod gfx;
mod lang;
mod pane;
mod prefix;
mod procinfo;
mod shell;
mod term;
mod text;
mod title;
mod toast;
mod toml;
// Compiled into unix test builds too, so the sidecar protocol and command
// line parsing tests run in CI.
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod winpath;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod winproc;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod wsl;

// build.rs's half of the Windows build, here for its tests.
#[cfg(test)]
#[path = "../windows/resource.rs"]
mod resource;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::{Match, RegexSearch};
use alacritty_terminal::term::{Term, TermMode, point_to_viewport, viewport_to_point};
use alacritty_terminal::vte::ansi::CursorShape;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{
    ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{CursorIcon, Window, WindowId};

use color::Palette;
use config::{Config, Loaded, Message};
use config_watch::{ConfigWatcher, Outcome, Watch};
use copy_mode::{Command, CopyMode};
use gfx::{
    BadgeState, BarRow, CellDraw, ConfirmView, Gfx, NoticeView, OVERLAY_PAD, PaneView, Snapshot,
    SwitcherView, TabLabel,
};
use lang::{Closing, Lang};
use pane::{Arrangement, Layout, MIN_PANE, Recent, Rect, Room, SplitDir, Toward};
use prefix::{Action, Prefix, Press};
use shell::Profile;
use term::{CursorDamper, EventProxy, MouseRequest, TabId, TermSession};
use title::OscTitle;

/// Show `count` on the Dock icon (empty when zero). Main thread only.
fn set_dock_badge(count: usize) {
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;
        use objc2_foundation::NSString;
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
        app.dockTile().setBadgeLabel(label.as_deref());
    }
    #[cfg(not(target_os = "macos"))]
    let _ = count;
}

/// Put the application menu, which winit makes in English, into `lang`. Main
/// thread only.
#[cfg(target_os = "macos")]
fn translate_menu(lang: Lang) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;
    let menu = MainThreadMarker::new()
        .and_then(|mtm| NSApplication::sharedApplication(mtm).mainMenu())
        .and_then(|bar| bar.itemArray().firstObject())
        .and_then(|item| item.submenu());
    for item in menu.iter().flat_map(|menu| menu.itemArray()) {
        let title = if item.hasSubmenu() {
            Some(lang.services_menu())
        } else {
            item.action().and_then(|action| lang.menu_item(action.name().to_str().ok()?))
        };
        if let Some(title) = title {
            item.setTitle(&NSString::from_str(title));
        }
    }
}

pub enum UserEvent {
    /// A terminal event from the session of the given *pane*.
    Term(TabId, TermEvent),
    /// The settings file has changed, and this is what is in it now.
    ConfigChanged(Box<Loaded>),
}

#[derive(Clone, Copy)]
enum CloseTarget {
    Tab(TabId),
    Pane(u64),
    Window,
}

struct CloseConfirmation {
    target: CloseTarget,
    /// Names of the processes that are in the way.
    running: Vec<String>,
    /// Title of the tab or pane.
    title: String,
}

/// A title a program actually chose, made fit to show. ConPTY seeds every
/// pseudoconsole with the child's image path, so a fresh PowerShell tab would
/// otherwise be named
/// "C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe" instead of
/// falling back to its directory.
fn usable_title(title: &str) -> Option<String> {
    #[cfg(windows)]
    if title.to_ascii_lowercase().ends_with(".exe") {
        return None;
    }
    Some(title::sanitize(title))
}

/// What a sidebar row does when clicked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarHit {
    /// A project group header: nothing to click.
    None,
    Tab(usize),
    /// The new-tab button pinned under the list.
    NewTab,
}

/// Label of the new-tab button. The caret, where there is room for one, is
/// Windows Terminal's hint that there is more than one shell behind it.
fn new_tab_label(words: Option<&str>, caret: bool) -> String {
    let caret = (caret && shell::profiles().len() > 1).then_some("▾");
    ["+"].into_iter().chain(words).chain(caret).collect::<Vec<_>>().join(" ")
}

/// The name of the non-shell process running in the pane, if any.
fn busy_process(pane: &Pane) -> Option<String> {
    let name = procinfo::name_of(pane.session.foreground_pid()).unwrap_or_default();
    (!name.is_empty() && !procinfo::SHELLS.contains(&name.as_str()))
        .then(|| title::sanitize(&name))
}

fn ask_to_close(ws: &mut WinState, target: CloseTarget, running: Vec<String>, title: String) {
    ws.renaming = None;
    ws.key_list = None;
    ws.stop_waiting();
    ws.search = None;
    ws.switcher = None;
    ws.dragging = false;
    ws.drag_tab = None;
    ws.resizing_sidebar = false;
    ws.resizing_split = None;
    ws.preedit = None;
    ws.cursor_icon = CursorIcon::Default;
    ws.window.set_cursor(CursorIcon::Default);
    ws.pending_close = Some(CloseConfirmation { target, running, title });
    ws.window.request_redraw();
}

/// Close a tab (all its panes), but ask first when something other than a
/// bare shell is running in any of them. Returns true if the app should exit.
fn close_tab_guarded(ws: &mut WinState, index: usize) -> bool {
    let Some(tab) = ws.tabs.get(index) else {
        return false;
    };
    let busy: Vec<String> = tab.panes.iter().filter_map(busy_process).collect();
    if busy.is_empty() {
        return ws.close_tab(index);
    }
    let title = tab.display_title();
    let tab_id = tab.id;
    ask_to_close(ws, CloseTarget::Tab(tab_id), busy, title);
    false
}

/// Close the focused pane of the active tab (the whole tab when it is the
/// last pane), asking first when a non-shell process is running in it.
/// Returns true if the app should exit.
fn close_pane_guarded(ws: &mut WinState) -> bool {
    let tab = &ws.tabs[ws.active];
    if tab.panes.len() <= 1 {
        return close_tab_guarded(ws, ws.active);
    }
    let pane = tab.focused();
    let Some(busy) = busy_process(pane) else {
        let (active, id) = (ws.active, pane.id);
        ws.close_pane(active, id);
        return false;
    };
    let title = pane.display_title();
    let pane_id = pane.id;
    ask_to_close(ws, CloseTarget::Pane(pane_id), vec![busy], title);
    false
}

/// Where a tab's work lives, for sidebar grouping: the project root (git
/// root, else the cwd) and the filesystem that path is on. The filesystem
/// matters on Windows, where tabs in two WSL distros can sit in same-named
/// directories that have nothing to do with each other.
#[derive(Clone, PartialEq, Eq)]
struct Project {
    root: PathBuf,
    fs: shell::Fs,
}

impl Project {
    fn name(&self) -> String {
        project_name(&self.root)
    }
}

/// What the system says about the program in a pane's foreground. It takes
/// several calls for each pane, which would add up if every frame made them for
/// every tab, so `Pane::look` asks now and then.
struct Seen {
    /// None for a shell at its prompt.
    program: Option<String>,
    cwd: Option<PathBuf>,
    project: Project,
}

/// A program's terminal, or the copy of one in copy mode.
type Screen = FairMutex<Term<EventProxy>>;

/// One terminal session inside a tab. The agent state machine runs per pane.
struct Pane {
    id: u64,
    session: TermSession,
    /// What is on the screen while the pane is in copy mode.
    copy: Option<CopyMode<EventProxy>>,
    osc_title: OscTitle,
    /// Agent state, derived from the foreground process + output activity.
    state: BadgeState,
    /// Recent PTY output timestamps (newest at the back). Used to tell
    /// sustained streaming from isolated repaint bursts.
    outputs: std::collections::VecDeque<Instant>,
    /// An agent ran in this pane and the user has not looked at it since.
    agent_seen: bool,
    needs_since: Option<Instant>,
    /// Notification fired (or deemed unnecessary) for the current
    /// waiting episode; cleared only when the user responds.
    notified: bool,
    /// When the user last typed into this pane; grants a short Working grace
    /// so the badge doesn't flash yellow while the agent spins up.
    responded_at: Option<Instant>,
    seen: Seen,
    /// Shell profile this pane was started with, so splits and cwd
    /// inheritance stay within the same kind of shell.
    profile: Arc<Profile>,
    /// Holds the drawn cursor still while a repaint moves it around.
    cursor: CursorDamper,
    /// When the app last asked for mouse reports, to take them back from a
    /// program that died with them on.
    mouse: MouseRequest,
}

impl Pane {
    fn new(id: u64, session: TermSession, profile: Arc<Profile>) -> Self {
        let project = Project { root: PathBuf::from("-"), fs: profile.fs() };
        let mut pane = Self {
            id,
            session,
            copy: None,
            profile,
            osc_title: OscTitle::default(),
            state: BadgeState::Idle,
            outputs: std::collections::VecDeque::with_capacity(16),
            agent_seen: false,
            needs_since: None,
            notified: false,
            responded_at: None,
            seen: Seen { program: None, cwd: None, project },
            cursor: CursorDamper::default(),
            mouse: MouseRequest::default(),
        };
        pane.look();
        pane
    }

    /// Find out what runs here now, and where. Returns whether that is news.
    fn look(&mut self) -> bool {
        let pid = self.session.foreground_pid();
        let (program, cwd) = (procinfo::foreground_program(pid), procinfo::cwd_of(pid));
        let moved = cwd != self.seen.cwd;
        if moved {
            // The project is the root of the Git repository, or else the
            // directory itself.
            self.seen.project.root = cwd
                .as_ref()
                .map_or_else(|| PathBuf::from("-"), |cwd| procinfo::project_root(pid, cwd));
        }
        let news = moved || program != self.seen.program;
        (self.seen.program, self.seen.cwd) = (program, cwd);
        news
    }

    /// The terminal that is on the screen: the program's, or in copy mode the
    /// copy of it.
    fn shown(&self) -> &Screen {
        self.copy.as_ref().map_or(&*self.session.term, |copy| &copy.term)
    }

    fn record_output(&mut self) {
        if self.outputs.len() >= 16 {
            self.outputs.pop_front();
        }
        self.outputs.push_back(Instant::now());
    }

    /// A bare shell was in this pane's foreground at `at`, so whatever ran
    /// before it is gone, along with any claim it had on the title or mouse.
    fn shell_seen(&mut self, at: Instant) {
        self.osc_title.shell_seen(at);
        if self.mouse.orphaned(at) {
            self.session.release_mouse();
            diag::log(format!("pane {}: turned off mouse reporting its program left on", self.id));
        }
    }

    /// The user just typed into this pane: the current waiting episode is
    /// answered, so notifications may fire again for the next one.
    fn mark_responded(&mut self) {
        self.notified = false;
        self.needs_since = None;
        self.responded_at = Some(Instant::now());
    }

    /// Title of this pane: the OSC title if the running program set one,
    /// else the foreground program's name (htop, vim, ...), else the shell's
    /// live cwd basename.
    fn display_title(&self) -> String {
        let Seen { program, cwd, .. } = &self.seen;
        if let Some(title) = self.osc_title.get(program.is_some()) {
            return title.to_string();
        }
        // Both are named by whoever made the file or the directory.
        program
            .clone()
            .or_else(|| {
                cwd.as_ref().map(|p| match p.file_name() {
                    Some(name) => name.to_string_lossy().into_owned(),
                    None => p.to_string_lossy().into_owned(), // e.g. "/"
                })
            })
            .map(|name| title::sanitize(&name))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "shell".into())
    }
}

/// A tab: one or more panes in a split layout.
struct Tab {
    id: TabId,
    layout: Layout,
    panes: Vec<Pane>,
    /// Id of the focused pane (keyboard input, cursor, IME).
    active_pane: u64,
    /// The panes that had the focus before it.
    recent_panes: Recent,
    /// The focused pane has the tab to itself for now.
    zoomed: bool,
    /// The last of the ready-made layouts the tab got.
    arrangement: Option<Arrangement>,
    /// What the user has called the tab. None: it is named after what runs.
    name: Option<String>,
    /// Title as of the last `evaluate_states`, to notice it changing.
    last_title: String,
}

fn state_rank(state: BadgeState) -> u8 {
    match state {
        BadgeState::NeedsInput => 3,
        BadgeState::Working => 2,
        BadgeState::Done => 1,
        BadgeState::Idle => 0,
    }
}

impl Tab {
    fn new(id: TabId, pane: Pane) -> Self {
        Self {
            id,
            layout: Layout::Leaf(pane.id),
            active_pane: pane.id,
            panes: vec![pane],
            recent_panes: Recent::default(),
            zoomed: false,
            arrangement: None,
            name: None,
            last_title: String::new(),
        }
    }

    /// The panes on the screen and the dividers between them, in `rect`.
    fn pane_rects(&self, rect: Rect) -> (Vec<(u64, Rect)>, Vec<pane::Divider>) {
        if self.zoomed {
            return (vec![(self.active_pane, rect)], Vec::new());
        }
        self.layout.pane_rects(rect)
    }

    /// Move the focus to another pane of the tab.
    fn focus_pane(&mut self, id: u64) {
        if id != self.active_pane {
            self.recent_panes.moved(self.active_pane, id);
            self.active_pane = id;
        }
    }

    /// Take a pane out of the tab. The focus goes back to where it was before,
    /// and what was zoomed makes room for the rest. None if it is the only one.
    fn take_pane(&mut self, id: u64) -> Option<Pane> {
        let at = self.panes.iter().position(|p| p.id == id)?;
        self.layout.break_out(id)?;
        self.zoomed = false;
        self.recent_panes.forget(id);
        if self.active_pane == id {
            let last = self.recent_panes.last();
            self.active_pane = last.unwrap_or_else(|| self.layout.first());
            self.recent_panes.forget(self.active_pane);
        }
        Some(self.panes.remove(at))
    }

    fn pane(&self, id: u64) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }

    fn pane_mut(&mut self, id: u64) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.id == id)
    }

    /// The focused pane. A tab always has at least one pane.
    fn focused(&self) -> &Pane {
        self.pane(self.active_pane).unwrap_or(&self.panes[0])
    }

    fn focused_mut(&mut self) -> &mut Pane {
        let id = self.active_pane;
        let idx = self.panes.iter().position(|p| p.id == id).unwrap_or(0);
        &mut self.panes[idx]
    }

    /// Aggregate badge across panes: the most urgent state wins.
    fn state(&self) -> BadgeState {
        self.panes
            .iter()
            .map(|p| p.state)
            .max_by_key(|&s| state_rank(s))
            .unwrap_or(BadgeState::Idle)
    }

    /// Earliest waiting start among input-waiting panes.
    fn needs_since(&self) -> Option<Instant> {
        self.panes
            .iter()
            .filter(|p| p.state == BadgeState::NeedsInput)
            .filter_map(|p| p.needs_since)
            .min()
    }

    /// Tab bar title: the name the user gave it, or the focused pane's title.
    fn display_title(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.focused().display_title())
    }

    /// Project of the focused pane, for sidebar grouping.
    fn project(&self) -> &Project {
        &self.focused().seen.project
    }
}

/// Case-insensitive fuzzy match: every whitespace-separated term of `needle`
/// must appear as a subsequence of `haystack`. Higher score = better match
/// (consecutive runs and word starts score extra). None = no match.
fn fuzzy_score(haystack: &str, needle: &str) -> Option<i32> {
    let hay: Vec<char> = haystack.to_lowercase().chars().collect();
    let mut score = 0;
    for term in needle.split_whitespace() {
        let term: Vec<char> = term.to_lowercase().chars().collect();
        let mut ti = 0;
        let mut prev_hit = usize::MAX;
        for (i, &c) in hay.iter().enumerate() {
            if ti < term.len() && c == term[ti] {
                score += if prev_hit != usize::MAX && i == prev_hit.wrapping_add(1) {
                    2
                } else {
                    1
                };
                if i == 0 || matches!(hay[i - 1], ' ' | '/' | '-' | '_' | '.') {
                    score += 2;
                }
                prev_hit = i;
                ti += 1;
            }
        }
        if ti < term.len() {
            return None;
        }
    }
    Some(score)
}

/// What the fuzzy popup is picking from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SwitcherMode {
    /// Cmd+P: jump to a tab.
    Tabs,
    /// Cmd/Ctrl+Shift+Alt+T: open a tab running a chosen shell.
    Shells,
}

/// The fuzzy picker popup.
struct SwitcherState {
    mode: SwitcherMode,
    query: String,
    /// Highlighted row (index into `hits`).
    selected: usize,
    /// Matching tab (or shell profile) indices, best score first.
    hits: Vec<usize>,
    /// The shells to pick from, as of when the popup opened: a row keeps
    /// meaning what it says if the settings change under it.
    shells: shell::Profiles,
}

impl SwitcherState {
    fn new(mode: SwitcherMode) -> Self {
        let shells = shell::profiles();
        Self { mode, query: String::new(), selected: 0, hits: Vec::new(), shells }
    }
}

/// Result rows shown in the switcher at most.
const SWITCHER_ROWS: usize = 12;

struct SearchState {
    /// In copy mode: which way to go once the user has typed what to look for.
    /// Otherwise the search follows the typing, from the bottom up.
    toward: Option<Direction>,
    query: String,
    regex: Option<RegexSearch>,
    focused: Option<Match>,
}

impl SearchState {
    fn new(toward: Option<Direction>) -> Self {
        Self {
            toward,
            query: String::new(),
            regex: None,
            focused: None,
        }
    }
}

/// A tab that is being renamed.
struct Renaming {
    tab: TabId,
    text: String,
}

/// How long the panes show their numbers (tmux's `display-panes-time`).
const NUMBERS_SHOWN: Duration = Duration::from_secs(1);

/// The keys that select the panes, in visual order. Like the tabs, they are
/// counted from 1, and 0 is the tenth.
const PANE_NUMBERS: &str = "1234567890abcdefghijklmnopqrstuvwxyz";

struct WinState {
    window: Arc<Window>,
    gfx: Gfx,
    config: Config,
    lang: Lang,
    palette: Palette,
    search: Option<SearchState>,
    switcher: Option<SwitcherState>,
    pending_close: Option<CloseConfirmation>,
    prefix: Prefix,
    renaming: Option<Renaming>,
    /// The panes show their numbers until then.
    numbers_until: Option<Instant>,
    /// The list of keys is open, and scrolled down by that many rows.
    key_list: Option<usize>,
    /// Whether the input method may take keys, as last told to the window.
    ime_allowed: bool,
    config_watcher: Option<ConfigWatcher>,
    /// What is wrong with the settings file, until it is fixed or dismissed.
    notice: Vec<Message>,
    tabs: Vec<Tab>,
    active: usize,
    /// The tabs that were selected before it.
    recent_tabs: Recent,
    /// Id source for both tabs and panes.
    next_id: u64,
    focused: bool,
    sidebar_on: bool,
    /// Per sidebar row: the tab index it selects (None for group headers).
    sidebar_hits: Vec<SidebarHit>,
    resizing_sidebar: bool,
    /// Divider being dragged to resize a split (active tab).
    resizing_split: Option<pane::Divider>,
    /// Cursor icon currently applied to the window.
    cursor_icon: CursorIcon,
    /// Last title applied to the window, to avoid redundant set_title calls.
    last_window_title: String,
    /// Count currently shown on the Dock icon, to avoid redundant updates.
    dock_badge: usize,
    last_eval: Instant,
    modifiers: ModifiersState,
    preedit: Option<String>,
    clipboard: Option<arboard::Clipboard>,
    mouse_pos: (f64, f64),
    /// Wheel movement in pixels short of a whole line, kept for the next
    /// event (see `wheel_lines`).
    wheel_carry: f64,
    dragging: bool,
    /// A button press reported to the app in a pane (mouse-reporting mode):
    /// its motion and release go to that same pane.
    mouse_capture: Option<MouseCapture>,
    /// Last cell a motion report was sent for, to send one per cell change.
    mouse_last_cell: Option<(u64, usize, usize)>,
    /// Tab being dragged to reorder (index into `tabs`, kept current as the
    /// live reorder moves it).
    drag_tab: Option<usize>,
    last_ime_pos: Option<(usize, usize)>,
    frames: u32,
    frame_accum_ms: f32,
    frame_max_ms: f32,
    skipped: u32,
    wakeups: u32,
    stats_since: Instant,
}

impl WinState {
    /// The pixel area available to the active tab's panes.
    fn content_rect(&self) -> Rect {
        let size = self.window.inner_size();
        let (ox, oy) = self.gfx.content_origin(self.sidebar_on);
        Rect {
            x: ox,
            y: oy,
            w: (size.width as f32 - ox).max(self.gfx.cell_w * 2.0),
            h: (size.height as f32 - oy - self.gfx.notice_h(self.notice.len()))
                .max(self.gfx.cell_h * 2.0),
        }
    }

    /// Grid size of a pixel rect, for PTY sizing.
    fn dims_of(&self, rect: Rect) -> (usize, usize) {
        let cols = ((rect.w / self.gfx.cell_w) as usize).max(2);
        let rows = ((rect.h / self.gfx.cell_h) as usize).max(2);
        (cols, rows)
    }

    fn resize_sessions(&mut self) {
        // A minimized window has no client area (Windows reports 0x0), and
        // sizing the PTYs to that squeezes every tab's shell down to 2x2.
        // The shell and ConPTY redraw for it, so when the window comes back
        // the screen is mangled: the cursor parked at the top left, typing
        // drawn nowhere until Enter, scrollback rewrapped at two columns.
        // Keep the last size instead; the restore reports the real one.
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        let rect = self.content_rect();
        for i in 0..self.tabs.len() {
            // The panes behind a zoomed one keep the size they had.
            let (rects, _) = self.tabs[i].layout.pane_rects(rect);
            for (id, r) in rects {
                let tab = &self.tabs[i];
                let r = if tab.zoomed && id == tab.active_pane { rect } else { r };
                let (cols, rows) = self.dims_of(r);
                if let Some(pane) = self.tabs[i].pane_mut(id) {
                    pane.session
                        .resize(cols, rows, self.gfx.cell_w as u16, self.gfx.cell_h as u16);
                    if let Some(copy) = &mut pane.copy {
                        copy.resize(cols, rows);
                    }
                }
            }
        }
    }

    /// Pane rects + dividers of the active tab.
    fn active_layout(&self) -> (Vec<(u64, Rect)>, Vec<pane::Divider>) {
        self.tabs[self.active].pane_rects(self.content_rect())
    }

    /// Pixel rect of the focused pane in the active tab.
    fn active_pane_rect(&self) -> Rect {
        let want = self.tabs[self.active].active_pane;
        let (rects, _) = self.active_layout();
        rects
            .into_iter()
            .find(|(id, _)| *id == want)
            .map(|(_, r)| r)
            .unwrap_or_else(|| self.content_rect())
    }

    /// The pane (and its rect) under a window pixel position, in the active tab.
    fn pane_at(&self, x: f64, y: f64) -> Option<(u64, Rect)> {
        let (rects, _) = self.active_layout();
        rects.into_iter().find(|(_, r)| r.contains(x, y))
    }

    /// Cell under a window pixel position, clamped to a pane's grid.
    fn cell_in(&self, rect: Rect, x: f64, y: f64) -> (usize, usize) {
        let (cols, rows) = self.dims_of(rect);
        let col = (((x - rect.x as f64) / self.gfx.cell_w as f64).max(0.0) as usize).min(cols - 1);
        let row = (((y - rect.y as f64) / self.gfx.cell_h as f64).max(0.0) as usize).min(rows - 1);
        (col, row)
    }

    /// Session and rect of a pane in the active tab.
    fn pane_with_rect(&self, id: u64) -> Option<(&Pane, Rect)> {
        let (rects, _) = self.active_layout();
        let rect = rects.into_iter().find(|(i, _)| *i == id)?.1;
        Some((self.tabs[self.active].pane(id)?, rect))
    }

    /// Report a button press to the app in the pane under the mouse when it
    /// asked for mouse reports (Claude Code's fullscreen UI expands tool
    /// output on click). Shift bypasses this so the terminal can still
    /// select. Returns whether the press went to the app.
    fn mouse_press(&mut self, button: u8) -> bool {
        if self.modifiers.shift_key() || self.pending_close.is_some() || self.switcher.is_some() {
            return false;
        }
        let (x, y) = self.mouse_pos;
        let Some((pane_id, rect)) = self.pane_at(x, y) else {
            return false;
        };
        let Some(pane) = self.tabs[self.active].pane(pane_id) else {
            return false;
        };
        let mode = *pane.shown().lock().mode();
        if !mode.intersects(TermMode::MOUSE_MODE) {
            return false;
        }
        let (col, row) = self.cell_in(rect, x, y);
        let code = button | mouse_mods(self.modifiers);
        pane.session.term.lock().selection = None;
        pane.session.write(mouse_report(mode, code, true, col, row));
        self.focus_pane(pane_id);
        self.mouse_capture = Some(MouseCapture { pane: pane_id, button });
        self.mouse_last_cell = Some((pane_id, col, row));
        self.window.request_redraw();
        true
    }

    /// Report the release of a button whose press went to the app (to the
    /// same pane, even if the mouse has left it). Returns whether it did.
    fn mouse_release(&mut self, button: u8) -> bool {
        let Some(cap) = self.mouse_capture.filter(|c| c.button == button) else {
            return false;
        };
        self.mouse_capture = None;
        let (x, y) = self.mouse_pos;
        if let Some((Pane { session, .. }, rect)) = self.pane_with_rect(cap.pane) {
            let mode = *session.term.lock().mode();
            if mode.intersects(TermMode::MOUSE_MODE) {
                let (col, row) = self.cell_in(rect, x, y);
                let code = button | mouse_mods(self.modifiers);
                session.write(mouse_report(mode, code, false, col, row));
            }
        }
        true
    }

    /// Report mouse motion to the app: drags (button held after a reported
    /// press) under modes 1002/1003, plain hover only under 1003. One report
    /// per cell change.
    fn mouse_motion(&mut self) {
        if self.pending_close.is_some() || self.switcher.is_some() {
            return;
        }
        let (x, y) = self.mouse_pos;
        let (pane_id, button) = match self.mouse_capture {
            Some(cap) => (cap.pane, cap.button),
            None => match self.pane_at(x, y) {
                Some((id, _)) => (id, 3),
                None => return,
            },
        };
        let Some((pane, rect)) = self.pane_with_rect(pane_id) else {
            return;
        };
        let mode = *pane.shown().lock().mode();
        let wanted = if button == 3 {
            mode.contains(TermMode::MOUSE_MOTION)
        } else {
            mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
        };
        if !wanted {
            return;
        }
        let (col, row) = self.cell_in(rect, x, y);
        if self.mouse_last_cell == Some((pane_id, col, row)) {
            return;
        }
        let code = button | 32 | mouse_mods(self.modifiers);
        pane.session.write(mouse_report(mode, code, true, col, row));
        self.mouse_last_cell = Some((pane_id, col, row));
    }

    /// Context-sensitive keybinding hints shown at the sidebar bottom.
    fn cheatsheet_lines(&self) -> Option<Vec<&'static str>> {
        if !self.sidebar_on {
            return None;
        }
        let split = self.tabs[self.active].panes.len() > 1;
        Some(if self.renaming.is_some() {
            self.lang.rename_hints()
        } else if self.key_list.is_some() {
            self.lang.list_hints()
        } else if self.numbers_until.is_some() {
            self.lang.number_hints()
        } else if self.switcher.is_some() {
            self.lang.switcher_hints()
        } else if let Some(search) = &self.search {
            match search.toward {
                Some(_) => self.lang.copy_search_hints(),
                None => self.lang.search_hints(),
            }
        } else if self.prefix.waiting() || self.prefix.repeating() {
            self.lang.prefix_hints(split)
        } else if self.copying() {
            self.lang.copy_hints()
        } else {
            let waiting = self
                .tabs
                .iter()
                .any(|t| matches!(t.state(), BadgeState::NeedsInput | BadgeState::Done));
            self.lang.key_hints(cfg!(target_os = "macos"), split, waiting)
        })
    }

    /// Whether a top-bar click landed on the new-tab button.
    fn new_tab_button_at(&self, x: f64) -> bool {
        let width = self.window.inner_size().width as f32;
        self.gfx
            .new_tab_x(self.tabs.len(), width)
            .is_some_and(|bx| x >= bx as f64 && x < (bx + self.gfx.new_tab_w()) as f64)
    }

    /// Sidebar row index at pixel y; None when y falls on the cheatsheet.
    fn sidebar_row_at(&self, y: f64) -> Option<usize> {
        (y < self.gfx.sidebar_bottom() as f64).then(|| (y / self.gfx.row_h() as f64) as usize)
    }

    /// The split divider under a window pixel position (with grab slack).
    fn divider_at(&self, x: f64, y: f64) -> Option<pane::Divider> {
        const GRAB: f64 = 3.0;
        let (_, divs) = self.active_layout();
        divs.into_iter().find(|d| {
            x >= d.rect.x as f64 - GRAB
                && x < (d.rect.x + d.rect.w) as f64 + GRAB
                && y >= d.rect.y as f64 - GRAB
                && y < (d.rect.y + d.rect.h) as f64 + GRAB
        })
    }

    /// Re-derive every pane's agent state and title. Returns true if anything
    /// changed. Throttled to avoid hammering proc syscalls during output bursts.
    fn evaluate_states(&mut self, force: bool) -> bool {
        if !force && self.last_eval.elapsed() < Duration::from_millis(250) {
            return false;
        }
        self.last_eval = Instant::now();
        let quiet = Duration::from_millis(self.config.agents.quiet_ms);
        let agents = self.config.agents.names.clone();
        let mut changed = false;
        for i in 0..self.tabs.len() {
            // Every pane of the active tab is on screen.
            let is_visible = i == self.active && self.focused;
            let name = self.tabs[i].name.clone();
            for pane in &mut self.tabs[i].panes {
                changed |= pane.look();
                if let Some(at) = pane.session.shell_seen() {
                    pane.shell_seen(at);
                }
                let agent = procinfo::agent_of(pane.session.foreground_pid(), &agents);
                let now = Instant::now();
                let new_state = if agent.is_some() {
                    pane.agent_seen = true;
                    let last = pane.outputs.back().copied();
                    let output_recent = last.is_some_and(|t| now.duration_since(t) < quiet);
                    // A lone repaint burst (idle-prompt hint cycling etc.) is not
                    // work: require output sustained over 300ms inside the window.
                    let streaming = {
                        let first = pane
                            .outputs
                            .iter()
                            .copied()
                            .find(|&t| now.duration_since(t) < quiet);
                        match (first, last) {
                            (Some(f), Some(l)) => l.duration_since(f) >= Duration::from_millis(300),
                            _ => false,
                        }
                    };
                    let responded_grace = pane
                        .responded_at
                        .is_some_and(|t| now.duration_since(t) < Duration::from_secs(3));
                    if (output_recent && streaming) || responded_grace {
                        BadgeState::Working
                    } else {
                        BadgeState::NeedsInput
                    }
                } else if pane.agent_seen {
                    BadgeState::Done
                } else {
                    BadgeState::Idle
                };
                if new_state != pane.state {
                    changed = true;
                    let title = name.clone().unwrap_or_else(|| pane.display_title());
                    match new_state {
                        BadgeState::NeedsInput => {
                            if pane.needs_since.is_none() {
                                pane.needs_since = Some(now);
                            }
                            if is_visible {
                                // The user is looking right at it.
                                pane.notified = true;
                            } else if !pane.notified {
                                toast::send("yagura", &self.lang.waiting(&title));
                                pane.notified = true;
                            }
                        }
                        BadgeState::Done => {
                            pane.needs_since = None;
                            if !pane.notified && !is_visible {
                                toast::send("yagura", &self.lang.done(&title));
                            }
                            pane.notified = true;
                        }
                        BadgeState::Working => {}
                        BadgeState::Idle => {
                            pane.needs_since = None;
                            pane.notified = false;
                        }
                    }
                    pane.state = new_state;
                }
                // Looking at a finished pane acknowledges it.
                if pane.state == BadgeState::Done && is_visible {
                    pane.agent_seen = false;
                    pane.notified = false;
                    pane.state = BadgeState::Idle;
                    changed = true;
                }
            }
            // A program starting or exiting renames its tab without any OSC
            // title event, and by the time the poller has noticed, the output
            // that came with it has long been drawn.
            let title = self.tabs[i].display_title();
            if title != self.tabs[i].last_title {
                self.tabs[i].last_title = title;
                changed = true;
            }
        }
        self.update_dock_badge();
        // The window title follows the foreground program, which can change
        // without any OSC title event (e.g. launching htop).
        if let Some(tab) = self.tabs.get(self.active) {
            let title = tab.display_title();
            if title != self.last_window_title {
                self.last_window_title = title;
                self.window.set_title(&self.last_window_title);
            }
        }
        changed
    }

    /// Mirror the number of input-waiting panes onto the Dock icon.
    fn update_dock_badge(&mut self) {
        let count = self
            .tabs
            .iter()
            .flat_map(|t| t.panes.iter())
            .filter(|p| p.state == BadgeState::NeedsInput)
            .count();
        if count != self.dock_badge {
            self.dock_badge = count;
            set_dock_badge(count);
        }
    }

    /// Any pane in a state that needs periodic re-evaluation.
    fn needs_ticks(&self) -> bool {
        // Output means something may have started or exited, which the process
        // pollers only report a moment later.
        const SETTLE: Duration = Duration::from_secs(1);
        self.tabs.iter().flat_map(|t| t.panes.iter()).any(|p| {
            matches!(p.state, BadgeState::Working | BadgeState::NeedsInput)
                || p.outputs.back().is_some_and(|at| at.elapsed() < SETTLE)
        })
    }

    /// Session of the focused pane in the active tab.
    fn active_session(&self) -> &TermSession {
        &self.tabs[self.active].focused().session
    }

    /// The terminal on the screen in the focused pane.
    fn shown(&self) -> &Screen {
        self.tabs[self.active].focused().shown()
    }

    /// Whether the focused pane is in copy mode.
    fn copying(&self) -> bool {
        self.tabs[self.active].focused().copy.is_some()
    }

    fn enter_copy_mode(&mut self) {
        let pane = self.tabs[self.active].focused_mut();
        if pane.copy.is_none() {
            let mut term = pane.session.term.lock();
            term.selection = None;
            pane.copy = Some(CopyMode::new(&term, pane.session.listener.clone()));
        }
    }

    /// Back to what the program writes, at its end.
    fn leave_copy_mode(&mut self) {
        let pane = self.tabs[self.active].focused_mut();
        if pane.copy.take().is_some() {
            pane.session.scroll_to_bottom();
            self.sync_ime();
            self.window.request_redraw();
        }
    }

    /// Open the line for what to search for, or close it.
    fn toggle_search(&mut self) {
        self.search = match self.search {
            Some(_) => None,
            // Up, as everywhere else.
            None => Some(SearchState::new(self.copying().then_some(Direction::Left))),
        };
        self.sync_ime();
        self.window.request_redraw();
    }

    /// Go to what the user has typed after `/` or `?` in copy mode.
    fn search_in_copy(&mut self) {
        let Some(SearchState { toward: Some(toward), query, .. }) = &self.search else {
            return;
        };
        if !query.is_empty() {
            // One that is not a regular expression yet can still be completed.
            let Ok(regex) = RegexSearch::new(query) else { return };
            if let Some(copy) = &mut self.tabs[self.active].focused_mut().copy {
                copy.search(regex, *toward);
            }
        }
        self.search = None;
        self.sync_ime();
        self.window.request_redraw();
    }

    /// Tab index owning the pane with the given id.
    fn pane_tab_index(&self, pane_id: u64) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.id == pane_id))
    }

    /// Spawn a session sized to `rect` running `profile`, cwd-inherited from
    /// the focused pane when it runs the same shell (a Linux path means
    /// nothing to PowerShell, and vice versa).
    fn spawn_session(
        &mut self,
        proxy: &EventLoopProxy<UserEvent>,
        pane_id: u64,
        rect: Rect,
        profile: &Arc<Profile>,
    ) -> error::Result<TermSession> {
        let cwd = self
            .tabs
            .get(self.active)
            .map(|t| t.focused())
            .filter(|pane| shell::current(&pane.profile) == *profile)
            .and_then(|pane| procinfo::cwd_of(pane.session.foreground_pid()));
        let (cols, rows) = self.dims_of(rect);
        TermSession::new(
            proxy.clone(),
            pane_id,
            cols,
            rows,
            self.gfx.cell_w as u16,
            self.gfx.cell_h as u16,
            cwd,
            self.config.terminal.scrollback,
            profile,
        )
    }

    /// Open the shell picker, or just open a tab when there is nothing to
    /// pick between (every unix build, and Windows with one profile).
    fn pick_shell(&mut self, proxy: &EventLoopProxy<UserEvent>) {
        if shell::profiles().len() < 2 {
            self.new_tab(proxy, shell::default_profile());
            return;
        }
        self.search = None;
        self.renaming = None;
        self.switcher = Some(SwitcherState::new(SwitcherMode::Shells));
        self.switcher_refresh();
    }

    fn find_tab(&mut self) {
        self.switcher = Some(SwitcherState::new(SwitcherMode::Tabs));
        self.search = None;
        self.switcher_refresh();
    }

    /// Act on the highlighted picker row and close the popup.
    fn switcher_commit(&mut self, row: usize, proxy: &EventLoopProxy<UserEvent>) {
        let Some(sw) = self.switcher.take() else {
            return;
        };
        match sw.mode {
            SwitcherMode::Tabs => self.select_tab(row),
            SwitcherMode::Shells => self.new_tab(proxy, sw.shells[row].clone()),
        }
        self.window.request_redraw();
    }

    fn new_tab(&mut self, proxy: &EventLoopProxy<UserEvent>, profile: Arc<Profile>) {
        let tab_id = self.next_id;
        let pane_id = self.next_id + 1;
        self.next_id += 2;
        match self.spawn_session(proxy, pane_id, self.content_rect(), &profile) {
            Ok(session) => {
                self.tabs.push(Tab::new(tab_id, Pane::new(pane_id, session, profile)));
                self.select_tab(self.tabs.len() - 1);
            }
            // Without a console this is the only trace of a profile that
            // would not start (e.g. a junction in its path; see yagura.iss).
            Err(err) => diag::log(format!(
                "failed to spawn a tab running {}: {}",
                profile.name,
                error::chain(&*err)
            )),
        }
    }

    /// Split the focused pane of the active tab; the new pane gets focus.
    fn split_active(&mut self, dir: SplitDir, proxy: &EventLoopProxy<UserEvent>) {
        self.unzoom();
        // Don't create panes too small to be useful.
        let rect = self.active_pane_rect();
        let fits = match dir {
            SplitDir::SideBySide => rect.w / 2.0 >= self.gfx.cell_w * 20.0,
            SplitDir::Stacked => rect.h / 2.0 >= self.gfx.cell_h * 6.0,
        };
        if !fits {
            return;
        }
        let pane_id = self.next_id;
        self.next_id += 1;
        let profile = shell::current(&self.tabs[self.active].focused().profile);
        let half = match dir {
            SplitDir::SideBySide => Rect {
                w: rect.w / 2.0,
                ..rect
            },
            SplitDir::Stacked => Rect {
                h: rect.h / 2.0,
                ..rect
            },
        };
        match self.spawn_session(proxy, pane_id, half, &profile) {
            Ok(session) => {
                let tab = &mut self.tabs[self.active];
                tab.layout.split(tab.active_pane, pane_id, dir);
                tab.panes.push(Pane::new(pane_id, session, profile));
                tab.focus_pane(pane_id);
                self.resize_sessions();
                self.last_ime_pos = None;
                self.window.request_redraw();
            }
            Err(err) => diag::log(format!(
                "failed to split a pane running {}: {err:#}",
                profile.name
            )),
        }
    }

    /// Cycle pane focus within the active tab (visual order).
    fn cycle_pane(&mut self, delta: isize) {
        let tab = &self.tabs[self.active];
        if let Some(id) = tab.layout.after(tab.active_pane, delta) {
            self.focus_pane(id);
        }
    }

    /// Move pane focus directionally (Cmd+Opt+arrows).
    fn focus_direction(&mut self, dx: i32, dy: i32) {
        let tab = &self.tabs[self.active];
        let (rects, _) = tab.layout.pane_rects(self.content_rect());
        if let Some(id) = pane::neighbor(&rects, tab.active_pane, dx, dy) {
            self.focus_pane(id);
        }
    }

    /// The same for the arrows of tmux, which go around the edges.
    fn focus_toward(&mut self, toward: Toward) {
        let (tab, area) = (&self.tabs[self.active], self.content_rect());
        let (rects, _) = tab.layout.pane_rects(area);
        let recent = tab.recent_panes.ids();
        if let Some(id) = pane::pane_toward(&rects, area, tab.active_pane, toward, recent) {
            self.focus_pane(id);
        }
    }

    /// Give a pane of the active tab the focus. As in tmux, a zoomed pane that
    /// loses it is no longer zoomed.
    fn focus_pane(&mut self, id: u64) {
        let tab = &mut self.tabs[self.active];
        if id != tab.active_pane {
            tab.focus_pane(id);
            self.unzoom();
            self.after_pane_focus();
        }
    }

    /// Show all panes of the active tab again.
    fn unzoom(&mut self) {
        if std::mem::take(&mut self.tabs[self.active].zoomed) {
            self.panes_moved();
        }
    }

    fn toggle_zoom(&mut self) {
        let tab = &mut self.tabs[self.active];
        if tab.panes.len() > 1 {
            tab.zoomed = !tab.zoomed;
            self.panes_moved();
        }
    }

    /// Change where the panes of the active tab are. Like tmux, this ends the
    /// zoom first.
    fn change_layout(&mut self, change: impl FnOnce(&mut Tab, &Room)) {
        let room = Room {
            area: self.content_rect(),
            cell: (self.gfx.cell_w, self.gfx.cell_h),
        };
        let tab = &mut self.tabs[self.active];
        tab.zoomed = false;
        change(tab, &room);
        self.panes_moved();
    }

    fn panes_moved(&mut self) {
        // The line that is dragged may be another one now, or none.
        self.resizing_split = None;
        self.resize_sessions();
        self.after_pane_focus();
    }

    /// Move the focused pane to a new tab at the end of the list.
    fn break_pane(&mut self) {
        let tab = &mut self.tabs[self.active];
        let Some(pane) = tab.take_pane(tab.active_pane) else {
            return;
        };
        self.tabs.push(Tab::new(self.next_id, pane));
        self.next_id += 1;
        self.select_tab(self.tabs.len() - 1);
        self.panes_moved();
    }

    /// Stop waiting for a key after the prefix, or for the number of a pane.
    fn stop_waiting(&mut self) {
        let numbers = self.numbers_until.take().is_some();
        if self.prefix.cancel() || numbers {
            self.window.request_redraw();
        }
        self.sync_ime();
    }

    /// While single keys are waited for, the input method must not get them:
    /// with Japanese input on, `c` would start a word there instead of opening
    /// a tab. Whether input is on or off stays as the user has it, because on
    /// macOS and Windows only this window lets go of the input method. This
    /// has to happen before the next key is read, not with the next frame.
    fn sync_ime(&mut self) {
        let typing = self.search.is_some() || self.renaming.is_some() || self.switcher.is_some();
        let allowed = !self.prefix.waiting()
            && self.numbers_until.is_none()
            && self.key_list.is_none()
            && (typing || !self.copying());
        if allowed != self.ime_allowed {
            self.ime_allowed = allowed;
            self.window.set_ime_allowed(allowed);
        }
    }

    /// Whether there is a line of text at the bottom, over the panes. The prefix
    /// only needs one without the sidebar, which has a list of keys to change.
    fn has_bottom_bar(&self) -> bool {
        self.renaming.is_some()
            || self.search.is_some()
            || (self.prefix.waiting() && !self.sidebar_on)
    }

    /// Something is open that takes the keys, or a word is being composed.
    fn keys_are_taken(&self) -> bool {
        self.pending_close.is_some()
            || self.renaming.is_some()
            || self.key_list.is_some()
            || self.numbers_until.is_some()
            || self.switcher.is_some()
            || self.search.is_some()
            || self.preedit.is_some()
    }

    fn go_to_pane_number(&mut self, number: char) {
        let leaves = self.tabs[self.active].layout.leaves();
        let index = PANE_NUMBERS.chars().position(|c| c == number);
        if let Some(&id) = index.and_then(|index| leaves.get(index)) {
            self.focus_pane(id);
        }
    }

    fn scroll_key_list(&mut self, rows: isize) {
        if let Some(top) = self.key_list {
            // The last row is the prefix itself.
            let len = self.lang.prefix_keys().len() + 1;
            let last = len.saturating_sub(self.gfx.switcher_room());
            self.key_list = Some(top.saturating_add_signed(rows).min(last));
            self.window.request_redraw();
        }
    }

    fn finish_renaming(&mut self) {
        let Some(Renaming { tab, text }) = self.renaming.take() else {
            return;
        };
        let name = title::sanitize(&text);
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab) {
            tab.name = (!name.is_empty()).then_some(name);
        }
        self.after_pane_focus();
    }

    fn after_pane_focus(&mut self) {
        self.last_ime_pos = None;
        self.window
            .set_title(&self.tabs[self.active].display_title());
        self.window.request_redraw();
    }

    /// Remove a pane from a tab; removes the tab when it was the last pane.
    /// Returns true when the app should exit.
    fn close_pane(&mut self, tab_index: usize, pane_id: u64) -> bool {
        if self.tabs[tab_index].panes.len() <= 1 {
            return self.close_tab(tab_index);
        }
        if let Some(pane) = self.tabs[tab_index].take_pane(pane_id) {
            pane.session.shutdown();
        }
        self.update_dock_badge();
        self.resize_sessions();
        self.last_ime_pos = None;
        if tab_index == self.active {
            self.window
                .set_title(&self.tabs[self.active].display_title());
        }
        self.window.request_redraw();
        false
    }

    /// Removes a tab. Returns true when no tabs remain (app should exit).
    fn close_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return self.tabs.is_empty();
        }
        let tab = self.tabs.remove(index);
        for pane in &tab.panes {
            pane.session.shutdown();
        }
        self.update_dock_badge();
        // Tab indices cached in the switcher are stale now; just dismiss it.
        self.switcher = None;
        self.drag_tab = None;
        self.renaming.take_if(|renaming| renaming.tab == tab.id);
        self.recent_tabs.forget(tab.id);
        if self.tabs.is_empty() {
            return true;
        }
        if index < self.active {
            self.active -= 1;
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        self.recent_tabs.forget(self.tabs[self.active].id);
        self.window
            .set_title(&self.tabs[self.active].display_title());
        self.window.request_redraw();
        false
    }

    fn finish_close(&mut self, target: CloseTarget) -> bool {
        match target {
            CloseTarget::Tab(tab_id) => self
                .tabs
                .iter()
                .position(|tab| tab.id == tab_id)
                .is_some_and(|index| self.close_tab(index)),
            CloseTarget::Pane(pane_id) => self
                .pane_tab_index(pane_id)
                .is_some_and(|index| self.close_pane(index, pane_id)),
            CloseTarget::Window => {
                for tab in &self.tabs {
                    for pane in &tab.panes {
                        pane.session.shutdown();
                    }
                }
                true
            }
        }
    }

    fn select_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            if index != self.active {
                self.recent_tabs.moved(self.tabs[self.active].id, self.tabs[index].id);
            }
            self.active = index;
            self.window.set_title(&self.tabs[index].display_title());
            self.window.request_redraw();
        }
    }

    /// Select the tab that many places further down the list, around the end.
    fn step_tab(&mut self, delta: isize) {
        let n = self.tabs.len() as isize;
        self.select_tab((self.active as isize + delta).rem_euclid(n) as usize);
    }

    /// Move a tab to a new position, keeping the selection on the same tab.
    fn move_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        if self.active == from {
            self.active = to;
        } else if from < self.active && self.active <= to {
            self.active -= 1;
        } else if to <= self.active && self.active < from {
            self.active += 1;
        }
        self.window.request_redraw();
    }

    /// Live-reorder the dragged tab into the slot under the cursor. In the
    /// sidebar this stays within the tab's own project group: rows are
    /// regrouped by project root on redraw, so a cross-group position in
    /// `tabs` would not render at the drop point.
    fn drag_tab_over(&mut self, x: f64, y: f64) {
        let Some(from) = self.drag_tab else { return };
        if from >= self.tabs.len() {
            self.drag_tab = None;
            return;
        }
        let to = if self.sidebar_on {
            if x >= self.gfx.sidebar_w() as f64 {
                return;
            }
            let Some(to) = self
                .sidebar_row_at(y)
                .and_then(|row| match self.sidebar_hits.get(row) {
                    Some(SidebarHit::Tab(index)) => Some(*index),
                    _ => None,
                })
            else {
                return;
            };
            if self.tabs[from].project() != self.tabs[to].project() {
                return;
            }
            to
        } else {
            let width = self.window.inner_size().width as f32;
            let tab_w = self.gfx.tab_width(self.tabs.len(), width) as f64;
            ((x / tab_w) as usize).min(self.tabs.len() - 1)
        };
        if to != from {
            self.move_tab(from, to);
            self.drag_tab = Some(to);
        }
    }

    /// Recompute the picker's matching rows after a query edit (or open).
    fn switcher_refresh(&mut self) {
        let Some(mode) = self.switcher.as_ref().map(|sw| sw.mode) else {
            return;
        };
        let haystacks: Vec<String> = match mode {
            SwitcherMode::Shells => {
                self.switcher.iter().flat_map(|sw| &*sw.shells).map(|p| p.name.clone()).collect()
            }
            SwitcherMode::Tabs => {
                let mut haystacks = Vec::with_capacity(self.tabs.len());
                for i in 0..self.tabs.len() {
                    let project = self.tabs[i].project().name();
                    let tab = &self.tabs[i];
                    haystacks.push(format!(
                        "{} {} {}",
                        project,
                        tab.display_title(),
                        lang::state_words(tab.state())
                    ));
                }
                haystacks
            }
        };
        let sw = self.switcher.as_mut().unwrap();
        let mut scored: Vec<(i32, usize)> = haystacks
            .iter()
            .enumerate()
            .filter_map(|(i, hay)| {
                if sw.query.is_empty() {
                    Some((0, i))
                } else {
                    fuzzy_score(hay, &sw.query).map(|s| (s, i))
                }
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        sw.hits = scored.into_iter().map(|(_, i)| i).collect();
        sw.selected = sw.selected.min(sw.hits.len().saturating_sub(1));
        self.window.request_redraw();
    }

    /// Rebuild the regex after a query edit and jump to the most recent match.
    fn search_refresh(&mut self) {
        if let Some(search) = self.search.as_mut() {
            if search.toward.is_some() {
                self.window.request_redraw();
                return;
            }
            search.focused = None;
            search.regex = if search.query.is_empty() {
                None
            } else {
                RegexSearch::new(&search.query).ok()
            };
        }
        self.search_step(Direction::Left, false);
    }

    /// Move to the next match: Left = older (into history), Right = newer.
    fn search_step(&mut self, direction: Direction, from_focused: bool) {
        let term = self.tabs[self.active].focused().shown();
        let Some(search) = self.search.as_mut() else {
            return;
        };
        let Some(regex) = search.regex.as_mut() else {
            search.focused = None;
            self.window.request_redraw();
            return;
        };

        let mut term = term.lock();
        let rows = term.grid().screen_lines() as i32;
        let bottom = Point::new(Line(rows - 1), Column(term.grid().columns() - 1));
        let origin = if from_focused {
            match (&search.focused, direction) {
                (Some(m), Direction::Left) => m.start().sub(term.grid(), Boundary::Grid, 1),
                (Some(m), Direction::Right) => m.end().add(term.grid(), Boundary::Grid, 1),
                _ => bottom,
            }
        } else {
            bottom
        };
        let side = match direction {
            Direction::Left => Side::Right,
            Direction::Right => Side::Left,
        };
        if let Some(m) = term.search_next(regex, origin, direction, side, None) {
            // Scroll so the match sits roughly mid-screen.
            let match_line = m.start().line.0;
            let offset = term.grid().display_offset() as i32;
            let history = term.grid().history_size() as i32;
            let target = (rows / 2 - 1 - match_line).clamp(0, history);
            term.scroll_display(Scroll::Delta(target - offset));
            search.focused = Some(m);
        } else if !from_focused {
            search.focused = None;
        }
        drop(term);
        self.window.request_redraw();
    }

    /// Recompute pixel metrics for a new window scale factor, keeping the
    /// sidebar at the same logical width.
    fn rescale(&mut self, scale: f32) {
        let sidebar_w = self.gfx.sidebar_w() * scale / self.gfx.scale();
        self.gfx
            .set_font(&self.config.font.family, self.config.font.size, scale);
        self.gfx.set_sidebar_w(sidebar_w);
        self.resize_sessions();
        self.window.request_redraw();
    }

    /// Nobody sees a config change in a window that cannot be seen itself.
    fn set_visible(&self, visible: bool) {
        if let Some(watcher) = &self.config_watcher {
            watcher.set_visible(visible);
        }
    }

    /// Take in what the settings file holds after a change.
    fn config_changed(&mut self, loaded: Loaded) {
        self.notice = loaded.problems;
        match loaded.config {
            Some(config) => self.apply_config(config),
            // What is in use stays, but the notice takes some room.
            None => {
                self.resize_sessions();
                self.window.request_redraw();
            }
        }
    }

    fn apply_config(&mut self, config: Config) {
        self.palette = config.palette();
        let scale = self.window.scale_factor() as f32;
        // Unless someone dragged it, the sidebar is as wide as the font asks for.
        let automatic = self.config.ui.sidebar_width.is_some()
            || self.gfx.sidebar_w() == self.gfx.automatic_sidebar_w();
        self.gfx
            .set_font(&config.font.family, config.font.size, scale);
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::{OptionAsAlt, WindowExtMacOS};
            self.window
                .set_option_as_alt(if config.terminal.option_as_alt {
                    OptionAsAlt::Both
                } else {
                    OptionAsAlt::None
                });
        }
        if let Some(w) = config.ui.sidebar_width {
            self.gfx.set_sidebar_w(w * scale);
        } else if automatic {
            self.gfx.set_sidebar_w(self.gfx.automatic_sidebar_w());
        }
        self.sidebar_on = config.ui.tab_list == "sidebar";
        if config.terminal.scrollback != self.config.terminal.scrollback {
            for pane in self.tabs.iter().flat_map(|tab| &tab.panes) {
                pane.session.set_scrollback(config.terminal.scrollback);
            }
        }
        self.lang = Lang::new(&config.ui.language, self.gfx.os_locale());
        // One that waits for a key goes on waiting if nothing has changed.
        if self.prefix.chord != config.keys.prefix.0 {
            self.prefix = Prefix::new(config.keys.prefix);
            self.sync_ime();
        }
        #[cfg(target_os = "macos")]
        translate_menu(self.lang);
        self.config = config;
        self.resize_sessions();
        self.window.request_redraw();
    }
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    win: Option<WinState>,
}

fn main() -> std::process::ExitCode {
    // First of all, before anything gets to load a DLL.
    #[cfg(windows)]
    winpath::restrict_dll_search();
    // Launched from Finder (yagura.app) the cwd is `/`, and the macOS login
    // shell does not cd home on its own, so the first tab would open at `/`.
    #[cfg(target_os = "macos")]
    if std::env::current_dir().is_ok_and(|d| d == std::path::Path::new("/"))
        && let Some(home) = std::env::var_os("HOME")
    {
        let _ = std::env::set_current_dir(home);
    }
    diag::log_panics();
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {}", error::chain(&err));
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), winit::error::EventLoopError> {
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    event_loop.run_app(&mut App { proxy, win: None })
}

/// Reads the settings file and makes the list of shells it asks for.
fn load_config(path: &std::path::Path) -> std::io::Result<Loaded> {
    let loaded = Config::load(path)?;
    if let Some(config) = &loaded.config {
        shell::init(&config.shell, config.wsl.distro.as_deref());
    }
    log_config(path, &loaded);
    Ok(loaded)
}

/// Which file it is and what is wrong with it, for someone whose changes do
/// nothing: they may be editing another one.
fn log_config(path: &std::path::Path, loaded: &Loaded) {
    let found = if path.exists() { "" } else { " (no such file)" };
    diag::log(format!("settings: {}{found}", path.display()));
    for problem in &loaded.problems {
        diag::log(Lang::En.message(problem));
    }
}

/// Loads the settings again whenever the file changes, away from the thread
/// that draws and takes the input. `told` is whether the user already knows that
/// the file cannot be read.
fn watch_config(
    watch: Watch,
    path: PathBuf,
    told: bool,
    proxy: EventLoopProxy<UserEvent>,
) -> Option<ConfigWatcher> {
    /// The first failure may well be over by the next try.
    const TELL_AT: u32 = 2;
    let mut failures = if told { TELL_AT } else { 0 };
    ConfigWatcher::spawn(watch, move || {
        let (loaded, outcome) = match load_config(&path) {
            Ok(loaded) => {
                failures = 0;
                (loaded, Outcome::Read)
            }
            Err(err) => {
                failures = (failures + 1).min(TELL_AT + 1);
                if failures != TELL_AT {
                    return Outcome::Unreadable;
                }
                (unreadable(&path, &err), Outcome::Unreadable)
            }
        };
        match proxy.send_event(UserEvent::ConfigChanged(Box::new(loaded))) {
            Ok(()) => outcome,
            Err(_) => Outcome::Stop,
        }
    })
}

fn unreadable(path: &std::path::Path, err: &std::io::Error) -> Loaded {
    let loaded = Loaded { config: None, problems: vec![Message::CannotRead(err.to_string())] };
    log_config(path, &loaded);
    loaded
}

fn build_pane_view(
    term: &Screen,
    damper: &mut CursorDamper,
    rect: Rect,
    active: bool,
    state: BadgeState,
    palette: &Palette,
    search_match: Option<Match>,
) -> PaneView {
    let term = term.lock();
    let content = term.renderable_content();
    let display_offset = content.display_offset;

    // A repaint drags the cursor across the screen on its way through, so draw
    // it where it has come to rest rather than where this frame caught it.
    let observed = (content.cursor.shape != CursorShape::Hidden).then_some(content.cursor.point);
    let copying = content.mode.contains(TermMode::VI);
    let settled = if copying {
        // In copy mode it only moves when the user moves it.
        *damper = CursorDamper::default();
        observed
    } else {
        damper.settle(observed, Instant::now())
    };
    // Only the focused pane shows a cursor.
    let cursor = if !active {
        None
    } else {
        settled.and_then(|p| point_to_viewport(display_offset, p)).map(|p| (p.column.0, p.line))
    };

    let selection = content.selection;
    let mut cells = Vec::new();
    for indexed in content.display_iter {
        let flags = indexed.flags;
        if flags.contains(Flags::HIDDEN) {
            continue;
        }
        let Some(vp) = point_to_viewport(display_offset, indexed.point) else {
            continue;
        };
        let (col, row) = (vp.column.0, vp.line);

        let mut fg = palette.resolve(indexed.fg);
        let mut bg = palette.resolve(indexed.bg);
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if flags.contains(Flags::DIM) {
            fg = fg.map(|v| (v as f32 * 0.66) as u8);
        }

        let is_cursor = cursor == Some((col, row));
        if is_cursor {
            fg = palette.bg;
        }

        let selected = selection.is_some_and(|range| range.contains(indexed.point));
        if selected {
            bg = palette.selection_bg;
        }
        // In copy mode a selection often starts at a match, and has to be seen.
        if !(selected && copying)
            && search_match.as_ref().is_some_and(|m| m.contains(&indexed.point))
        {
            bg = palette.search_match_bg;
            fg = palette.bg;
        }

        let ch = if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            ' '
        } else {
            indexed.c
        };
        // The other half of a wide character that the cursor is on.
        if flags.contains(Flags::WIDE_CHAR_SPACER)
            && cursor.is_some_and(|(x, y)| (x + 1, y) == (col, row))
        {
            bg = palette.cursor;
        }
        let bg = if bg != palette.bg { Some(bg) } else { None };

        if ch == ' ' && bg.is_none() && !is_cursor {
            continue;
        }
        cells.push(CellDraw {
            col,
            row,
            ch,
            fg,
            bg,
            bold: flags.contains(Flags::BOLD),
            italic: flags.contains(Flags::ITALIC),
        });
    }

    PaneView {
        origin: (rect.x, rect.y),
        size: (rect.w, rect.h),
        cells,
        cursor,
        active,
        state,
        number: None,
    }
}

/// Write over the top right corner of a pane, as tmux does with the position in
/// copy mode.
fn write_corner(view: &mut PaneView, cols: usize, text: &str, palette: &Palette) {
    let Some(left) = cols.checked_sub(text.len()) else {
        return;
    };
    view.cells.retain(|cell| cell.row != 0 || cell.col < left);
    view.cells.extend(text.chars().enumerate().map(|(i, ch)| CellDraw {
        col: left + i,
        row: 0,
        ch,
        fg: palette.bg,
        bg: Some(palette.search_match_bg),
        bold: false,
        italic: false,
    }));
}

fn key_bytes(
    key: &KeyEvent,
    mods: ModifiersState,
    mode: TermMode,
    composing: bool,
) -> Option<Vec<u8>> {
    // winit suppresses KeyboardInput during IME composition on macOS, but
    // other platforms are less strict — never type through a preedit.
    if composing {
        return None;
    }
    // Cmd combos belong to the app/OS, not the shell.
    if mods.super_key() {
        return None;
    }
    let alt = mods.alt_key();
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    // Kitty keyboard protocol, "disambiguate escape codes" level: apps opt in
    // (Claude Code does on startup) and get CSI <codepoint>;<mod> u for keys
    // that are ambiguous in legacy encoding — Shift+Enter, the Esc key,
    // ctrl/alt+letter. The higher report-* flags are not implemented; arrows
    // and function keys keep their legacy encodings per the spec.
    let kitty = mode.contains(TermMode::DISAMBIGUATE_ESC_CODES);
    // xterm modifier parameter: 1 + Shift(1) + Alt(2) + Ctrl(4). 1 = unmodified.
    let modcode = 1 + mods.shift_key() as u8 + 2 * alt as u8 + 4 * mods.control_key() as u8;
    if let Key::Named(named) = &key.logical_key {
        // CSI <final> keys: SS3 <final> unmodified in app-cursor mode (always
        // for F1-F4), CSI 1;<mod> <final> when modified.
        let csi = match named {
            NamedKey::ArrowUp => Some(('A', app_cursor)),
            NamedKey::ArrowDown => Some(('B', app_cursor)),
            NamedKey::ArrowRight => Some(('C', app_cursor)),
            NamedKey::ArrowLeft => Some(('D', app_cursor)),
            NamedKey::Home => Some(('H', app_cursor)),
            NamedKey::End => Some(('F', app_cursor)),
            NamedKey::F1 => Some(('P', true)),
            NamedKey::F2 => Some(('Q', true)),
            NamedKey::F3 => Some(('R', true)),
            NamedKey::F4 => Some(('S', true)),
            _ => None,
        };
        if let Some((ch, ss3)) = csi {
            return Some(if modcode > 1 {
                format!("\x1b[1;{modcode}{ch}").into_bytes()
            } else if ss3 {
                format!("\x1bO{ch}").into_bytes()
            } else {
                format!("\x1b[{ch}").into_bytes()
            });
        }
        // CSI <n> ~ keys: CSI <n>;<mod> ~ when modified.
        let tilde = match named {
            NamedKey::Insert => Some(2),
            NamedKey::Delete => Some(3),
            NamedKey::PageUp => Some(5),
            NamedKey::PageDown => Some(6),
            NamedKey::F5 => Some(15),
            NamedKey::F6 => Some(17),
            NamedKey::F7 => Some(18),
            NamedKey::F8 => Some(19),
            NamedKey::F9 => Some(20),
            NamedKey::F10 => Some(21),
            NamedKey::F11 => Some(23),
            NamedKey::F12 => Some(24),
            _ => None,
        };
        if let Some(n) = tilde {
            return Some(if modcode > 1 {
                format!("\x1b[{n};{modcode}~").into_bytes()
            } else {
                format!("\x1b[{n}~").into_bytes()
            });
        }
        // Kitty mode: Esc always goes CSI u; Enter/Tab/Backspace only when
        // modified (unmodified they keep legacy bytes, so `reset` still types
        // after a crashed app leaves the mode on); Space only under ctrl/alt
        // (shift+space stays text).
        if kitty {
            let cp: Option<u32> = match named {
                NamedKey::Escape => Some(27),
                NamedKey::Enter if modcode > 1 => Some(13),
                NamedKey::Tab if modcode > 1 => Some(9),
                NamedKey::Backspace if modcode > 1 => Some(127),
                NamedKey::Space if mods.control_key() || alt => Some(32),
                _ => None,
            };
            if let Some(cp) = cp {
                return Some(if modcode > 1 {
                    format!("\x1b[{cp};{modcode}u").into_bytes()
                } else {
                    format!("\x1b[{cp}u").into_bytes()
                });
            }
        }
        let meta = |byte: u8| Some(if alt { vec![0x1b, byte] } else { vec![byte] });
        let bytes = match named {
            // Legacy fallback: Shift+Enter sends ESC CR (what iTerm2's
            // /terminal-setup binding produces) — Claude Code and friends
            // read it as "insert newline".
            NamedKey::Enter if mods.shift_key() => Some(b"\x1b\r".to_vec()),
            NamedKey::Enter => meta(b'\r'),
            NamedKey::Backspace => meta(0x7f),
            // Shift+Tab is back-tab (CSI Z) — Claude Code etc. bind it.
            NamedKey::Tab if mods.shift_key() => Some(b"\x1b[Z".to_vec()),
            NamedKey::Tab => meta(b'\t'),
            NamedKey::Escape => Some(vec![0x1b]),
            _ => None,
        };
        if bytes.is_some() {
            return bytes;
        }
    }
    // Kitty mode: ctrl/alt-modified text keys go CSI u, keyed on the
    // layout key without modifiers (macOS Option composes characters into
    // logical_key, e.g. Option+B = "∫").
    if kitty
        && (mods.control_key() || alt)
        && let Key::Character(s) = key.key_without_modifiers()
    {
        let mut chars = s.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && c.is_ascii()
        {
            let cp = c.to_ascii_lowercase() as u32;
            return Some(format!("\x1b[{cp};{modcode}u").into_bytes());
        }
        // Non-ASCII layouts fall through to the legacy encoding.
    }
    if mods.control_key() {
        if let Key::Character(s) = &key.logical_key {
            let c = s.chars().next()?.to_ascii_lowercase();
            let byte = match c {
                'a'..='z' => c as u8 - b'a' + 1,
                '@' | ' ' => 0,
                '[' => 27,
                '\\' => 28,
                ']' => 29,
                '^' => 30,
                '_' => 31,
                _ => return None,
            };
            return Some(if alt { vec![0x1b, byte] } else { vec![byte] });
        }
        return None;
    }
    // Plain input: IME commits arrive via Ime::Commit and never reach here
    // (winit dispatches KeyboardInput and Ime events mutually exclusively);
    // direct keystrokes carry their text on the key event itself.
    // With Meta (Option) held, prefix ESC: Meta-b etc.
    let with_meta = |s: &str| {
        let mut v = Vec::with_capacity(s.len() + 1);
        if alt {
            v.push(0x1b);
        }
        v.extend_from_slice(s.as_bytes());
        Some(v)
    };
    if let Some(text) = key.text.as_ref() {
        return with_meta(text);
    }
    if let Key::Character(s) = &key.logical_key {
        return with_meta(s);
    }
    None
}

/// A pressed button that was reported to the app running in a pane.
#[derive(Clone, Copy)]
struct MouseCapture {
    pane: u64,
    /// xterm button number: 0 left, 1 middle, 2 right.
    button: u8,
}

/// xterm button number of a winit button, if it has one.
fn xterm_button(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    }
}

/// xterm modifier bits added to a mouse button code (shift is not reported:
/// it bypasses app mouse handling instead).
fn mouse_mods(mods: ModifiersState) -> u8 {
    let mut bits = 0;
    if mods.alt_key() {
        bits |= 8;
    }
    if mods.control_key() {
        bits |= 16;
    }
    bits
}

/// Whole lines a wheel event scrolls, up positive; the part short of a line
/// stays in `carry` for the next event. A trackpad on macOS sends a few
/// pixels per event, under a line each, and rounding every event down on its
/// own dropped slow scrolls entirely and shortened fast ones. A wheel notch
/// is three lines; macOS sends fractions of a notch for an accelerated wheel.
fn wheel_lines(carry: &mut f64, delta: MouseScrollDelta, cell_h: f64) -> i32 {
    *carry += match delta {
        MouseScrollDelta::LineDelta(_, y) => y as f64 * 3.0 * cell_h,
        MouseScrollDelta::PixelDelta(p) => p.y,
    };
    let lines = (*carry / cell_h).trunc();
    *carry -= lines * cell_h;
    lines as i32
}

/// One xterm mouse report at a 0-based cell: SGR (CSI < b;x;y M/m) when the
/// app asked for it, else the legacy byte encoding (clamped to its 223-cell
/// protocol limit, where a release carries button 3 instead of its number).
/// `code` is the full button code (button + modifier/motion bits).
fn mouse_report(mode: TermMode, code: u8, pressed: bool, col: usize, row: usize) -> Vec<u8> {
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        format!("\x1b[<{code};{};{}{end}", col + 1, row + 1).into_bytes()
    } else {
        let code = if pressed { code } else { (code & !0b11) | 3 };
        let cx = 32 + (col + 1).min(223) as u8;
        let cy = 32 + (row + 1).min(223) as u8;
        vec![0x1b, b'[', b'M', 32 + code, cx, cy]
    }
}

/// Display name of a project root: its directory basename.
fn project_name(root: &std::path::Path) -> String {
    title::sanitize(&root.file_name().unwrap_or(root.as_os_str()).to_string_lossy())
}

/// Sidebar header per group, given each group's project and the shell
/// profile of its first tab: the project's name, plus that profile when
/// another group of the same name is on a different filesystem (the home
/// directories of two WSL distros, say). Same-named projects on one
/// filesystem keep the bare name, since a profile would not tell them apart.
fn group_headers(groups: &[(&Project, &str)]) -> Vec<String> {
    groups
        .iter()
        .map(|(project, profile)| {
            let name = project.name();
            let clash = groups.iter().any(|(other, _)| other.fs != project.fs && other.name() == name);
            if clash { format!("{name} · {profile}") } else { name }
        })
        .collect()
}

/// Convert a content-area pixel position to a grid point (+ cell side).
fn grid_point(term: &Screen, cell_w: f32, cell_h: f32, x: f64, y: f64) -> (Point, Side) {
    let term = term.lock();
    let grid = term.grid();
    let col = ((x.max(0.0) / cell_w as f64) as usize).min(grid.columns().saturating_sub(1));
    let line = ((y.max(0.0) / cell_h as f64) as usize).min(grid.screen_lines().saturating_sub(1));
    let point = viewport_to_point(grid.display_offset(), Point::new(line, Column(col)));
    let in_cell = x.max(0.0) - col as f64 * cell_w as f64;
    let side = if in_cell < cell_w as f64 / 2.0 {
        Side::Left
    } else {
        Side::Right
    };
    (point, side)
}

fn copy_selection(ws: &mut WinState) {
    let text = ws.shown().lock().selection_to_string();
    if let (Some(text), Some(clipboard)) = (text.filter(|t| !t.is_empty()), ws.clipboard.as_mut()) {
        let _ = clipboard.set_text(text);
    }
}

/// What a paste types. On macOS, files copied in Finder paste as their
/// escaped full paths, Terminal.app-style: Finder's text flavor holds only
/// the bare file name, which neither a shell nor Claude Code (it attaches a
/// pasted image path as an image) can resolve.
fn clipboard_paste_text(clipboard: &mut arboard::Clipboard) -> Option<String> {
    #[cfg(target_os = "macos")]
    if let Ok(paths) = clipboard.get().file_list() {
        let escaped: Vec<String> = paths.iter().map(|p| shell_escape(&p.to_string_lossy())).collect();
        return Some(escaped.join(" "));
    }
    clipboard.get_text().ok()
}

/// Backslash-escape everything a POSIX shell would treat specially. Non-ASCII
/// passes through, so Japanese file names stay readable.
#[cfg(target_os = "macos")]
fn shell_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && !"/._-+,:@%".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn paste(ws: &mut WinState) {
    let Some(text) = ws.clipboard.as_mut().and_then(clipboard_paste_text) else {
        return;
    };
    ws.leave_copy_mode();
    let session = ws.active_session();
    let bracketed = session
        .term
        .lock()
        .mode()
        .contains(TermMode::BRACKETED_PASTE);
    session.scroll_to_bottom();
    session.write(paste_bytes(&text, bracketed));
    ws.tabs[ws.active].focused_mut().mark_responded();
    ws.window.request_redraw();
}

/// The bytes a paste writes to the PTY. Windows clipboard text ends lines
/// with CRLF, and readline turns each CR inside a bracketed paste into a
/// newline, so a raw CRLF typed two newlines: a trailing `\` continued onto
/// an empty line, and each line of a multi-line command ran on its own.
/// CRLF becomes a single CR, as in Windows Terminal. Without bracketed
/// paste, a bare LF becomes CR too, since CR is what Enter types.
///
/// A bracketed paste drops ESC and ^C, as Alacritty does: pasted text holding
/// `ESC[201~` would end the paste early, and the shell would run whatever
/// followed it as typed input; ^C gets out of the paste too in some shells.
/// U+009B goes with them, being ESC[ in one character to whoever reads C1.
///
/// Without bracketing every character counts as typed, so no control
/// character but a tab or a line break gets through: ^D, ^Z, the ^X^E that
/// opens an editor, an ESC that starts a key binding.
fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r");
    if bracketed {
        let text = text.replace(['\x1b', '\x03', '\u{9b}'], "");
        [b"\x1b[200~", text.as_bytes(), b"\x1b[201~"].concat()
    } else {
        let mut text = text.replace('\n', "\r");
        text.retain(|c| !c.is_control() || matches!(c, '\t' | '\r'));
        text.into_bytes()
    }
}

/// Whether a pane may write to the OS clipboard through OSC 52. Turning it on
/// is not enough: it takes the pane the user is working in, selected in a
/// focused window. Otherwise anything that can print to a tab in the
/// background could swap out what the user is about to paste elsewhere.
/// Panes are given as (tab index, pane id).
fn osc52_allowed(
    enabled: bool,
    window_focused: bool,
    pane: (usize, u64),
    selected: (usize, u64),
) -> bool {
    enabled && window_focused && pane == selected
}

/// Do what the key after the prefix asks for. Returns true if the app should
/// exit.
fn do_action(ws: &mut WinState, action: Action, proxy: &EventLoopProxy<UserEvent>) -> bool {
    match action {
        Action::NewTab => ws.new_tab(proxy, shell::default_profile()),
        Action::NextTab => ws.step_tab(1),
        Action::PreviousTab => ws.step_tab(-1),
        Action::LastTab => {
            let last = ws.recent_tabs.last();
            if let Some(index) = ws.tabs.iter().position(|tab| Some(tab.id) == last) {
                ws.select_tab(index);
            }
        }
        Action::GoToTab(index) => ws.select_tab(index),
        Action::FindTab => ws.find_tab(),
        Action::RenameTab => {
            let tab = &ws.tabs[ws.active];
            ws.renaming = Some(Renaming { tab: tab.id, text: tab.display_title() });
        }
        Action::CloseTab => return close_tab_guarded(ws, ws.active),
        Action::Split(dir) => ws.split_active(dir, proxy),
        Action::Focus(toward) => ws.focus_toward(toward),
        Action::NextPane => ws.cycle_pane(1),
        Action::LastPane => {
            if let Some(id) = ws.tabs[ws.active].recent_panes.last() {
                ws.focus_pane(id);
            }
        }
        Action::NumberPanes => ws.numbers_until = Some(Instant::now() + NUMBERS_SHOWN),
        Action::ClosePane => return close_pane_guarded(ws),
        Action::Zoom => ws.toggle_zoom(),
        Action::SwapWithPrevious | Action::SwapWithNext => {
            let delta = if action == Action::SwapWithNext { 1 } else { -1 };
            ws.change_layout(|tab, _| {
                if let Some(other) = tab.layout.after(tab.active_pane, delta) {
                    tab.layout.swap(tab.active_pane, other);
                }
            });
        }
        Action::BreakPane => ws.break_pane(),
        Action::Resize(toward, cells) => ws.change_layout(|tab, room| {
            tab.layout.move_edge(tab.active_pane, toward, cells, room);
        }),
        Action::NextArrangement | Action::Arrange(_) => ws.change_layout(|tab, room| {
            let arrangement = match action {
                Action::Arrange(arrangement) => arrangement,
                _ => Arrangement::next(tab.arrangement),
            };
            tab.arrangement = Some(arrangement);
            tab.layout.arrange(arrangement, room);
        }),
        Action::EvenOut => ws.change_layout(|tab, _| tab.layout.even_out(tab.active_pane)),
        Action::Rotate => ws.change_layout(|tab, _| {
            // The focus stays in its place, and gets the pane that comes there.
            if let Some(id) = tab.layout.after(tab.active_pane, 1) {
                tab.layout.rotate();
                tab.focus_pane(id);
            }
        }),
        Action::CopyMode => ws.enter_copy_mode(),
        Action::Paste => paste(ws),
        Action::ListKeys => ws.key_list = Some(0),
    }
    ws.sync_ime();
    ws.window.request_redraw();
    false
}

/// A key press that may be the prefix or come after it. Returns whether it is
/// dealt with.
fn prefix_press(
    ws: &mut WinState,
    press: &Press,
    proxy: &EventLoopProxy<UserEvent>,
    event_loop: &ActiveEventLoop,
) -> bool {
    let free = !ws.keys_are_taken();
    let repeating = ws.prefix.repeating();
    let outcome = ws.prefix.press(press, free, Instant::now());
    ws.sync_ime();
    match outcome {
        prefix::Outcome::Pass => {
            if repeating && !ws.prefix.repeating() {
                ws.window.request_redraw();
            }
            return false;
        }
        prefix::Outcome::Drop => ws.window.request_redraw(),
        // In copy mode, no key gets to the program.
        prefix::Outcome::Send(_) if ws.copying() => ws.window.request_redraw(),
        prefix::Outcome::Send(chord) => {
            let mode = *ws.active_session().term.lock().mode();
            type_bytes(ws, chord.bytes(mode));
        }
        prefix::Outcome::Do(action) => {
            if do_action(ws, action, proxy) {
                event_loop.exit();
            }
        }
    }
    true
}

/// A key press while the panes show their numbers, the list of keys is open or
/// a tab is renamed. Returns whether it is dealt with.
fn popup_press(ws: &mut WinState, event: &KeyEvent) -> bool {
    let press = Press::new(event, ws.modifiers);
    let command = ws.modifiers.control_key() || ws.modifiers.super_key();
    if let Some(renaming) = ws.renaming.as_mut() {
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => ws.renaming = None,
            Key::Named(NamedKey::Enter) => ws.finish_renaming(),
            Key::Named(NamedKey::Backspace) => {
                renaming.text.pop();
            }
            _ if ws.modifiers.control_key() && press.typed() == Some('u') => renaming.text.clear(),
            _ if !command && ws.preedit.is_none() => {
                let text = event.text.as_deref().unwrap_or_default();
                renaming.text.extend(text.chars().filter(|c| !c.is_control()));
            }
            _ => {}
        }
        ws.window.request_redraw();
    } else if ws.key_list.is_some() {
        let page = ws.gfx.switcher_room() as isize;
        match &event.logical_key {
            Key::Named(NamedKey::ArrowUp) => ws.scroll_key_list(-1),
            Key::Named(NamedKey::ArrowDown) => ws.scroll_key_list(1),
            Key::Named(NamedKey::PageUp) => ws.scroll_key_list(-page),
            Key::Named(NamedKey::PageDown) => ws.scroll_key_list(page),
            Key::Named(NamedKey::Escape | NamedKey::Enter) => ws.key_list = None,
            _ if press.typed() == Some('q') => ws.key_list = None,
            _ => {}
        }
        ws.window.request_redraw();
    } else if ws.numbers_until.is_some() {
        if !press.is_modifier() {
            ws.stop_waiting();
            if let Some(number) = press.typed().filter(|_| !command) {
                ws.go_to_pane_number(number);
            }
        }
    } else {
        return false;
    }
    ws.sync_ime();
    true
}

/// A key press while the focused pane is in copy mode. None of them gets to
/// the program.
fn copy_press(ws: &mut WinState, press: &Press) {
    let Some(copy) = &mut ws.tabs[ws.active].focused_mut().copy else {
        return;
    };
    let command = Command::of(press);
    match command {
        Some(Command::Go(to)) => copy.go(to),
        Some(Command::Select) => copy.select(),
        Some(Command::Again { back }) => copy.search_again(back),
        Some(Command::Search(toward)) => ws.search = Some(SearchState::new(Some(toward))),
        Some(Command::Copy | Command::Leave) => {
            if command == Some(Command::Copy) {
                copy_selection(ws);
            }
            ws.leave_copy_mode();
            ws.prefix.hold(press);
        }
        None => {}
    }
    ws.sync_ime();
    ws.window.request_redraw();
}

/// Send what the user types to the program in the focused pane.
fn type_bytes(ws: &mut WinState, bytes: Vec<u8>) {
    let session = ws.active_session();
    session.term.lock().selection = None;
    session.scroll_to_bottom();
    session.write(bytes);
    ws.tabs[ws.active].focused_mut().mark_responded();
    ws.window.request_redraw();
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.win.is_some() {
            return;
        }
        let mut notice = Vec::new();
        let mut config = None;
        let config_watcher = Config::path().and_then(|path| {
            // Before reading the file, so that no change falls in between.
            let mut watch = Watch::new(path.clone());
            let mut told = false;
            let loaded = load_config(&path).unwrap_or_else(|err| {
                watch.read_again();
                told = true;
                unreadable(&path, &err)
            });
            notice = loaded.problems;
            config = loaded.config;
            watch_config(watch, path, told, self.proxy.clone())
        });
        let config = config.unwrap_or_else(|| {
            let config = Config::default();
            shell::init(&config.shell, config.wsl.distro.as_deref());
            config
        });
        let palette = config.palette();

        let attrs = Window::default_attributes()
            .with_title("yagura")
            .with_inner_size(LogicalSize::new(1100.0, 750.0));
        // Option acts as Meta (ESC prefix), like other terminals; without this
        // Option+b would compose "∫" instead of moving by word.
        #[cfg(target_os = "macos")]
        let attrs = {
            use winit::platform::macos::{OptionAsAlt, WindowAttributesExtMacOS};
            attrs.with_option_as_alt(if config.terminal.option_as_alt {
                OptionAsAlt::Both
            } else {
                OptionAsAlt::None
            })
        };
        // The icon build.rs embeds (resource ID 1), loaded at the pixel sizes
        // the title bar (16pt) and taskbar / Alt+Tab (32pt) draw it, so the
        // hand-tuned small frames are used instead of a downscaled large one.
        #[cfg(windows)]
        let attrs = {
            use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
            use winit::window::Icon;
            let scale = event_loop.primary_monitor().map_or(1.0, |m| m.scale_factor());
            let icon = |pt: f64| {
                let px = (pt * scale).round() as u32;
                Icon::from_resource(1, Some(PhysicalSize::new(px, px))).ok()
            };
            attrs.with_window_icon(icon(16.0)).with_taskbar_icon(icon(32.0))
        };
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        window.set_ime_allowed(true);

        let mut gfx = gfx::block_on(Gfx::new(
            window.clone(),
            event_loop,
            &config.font.family,
            config.font.size,
        ))
        .unwrap_or_else(|err| panic!("gfx init: {}", error::chain(&*err)));
        if let Some(w) = config.ui.sidebar_width {
            gfx.set_sidebar_w(w * window.scale_factor() as f32);
        }
        let sidebar_on = config.ui.tab_list == "sidebar";
        let lang = Lang::new(&config.ui.language, gfx.os_locale());
        #[cfg(target_os = "macos")]
        translate_menu(lang);
        let prefix = Prefix::new(config.keys.prefix);
        let mut ws = WinState {
            window,
            gfx,
            config,
            lang,
            palette,
            search: None,
            switcher: None,
            pending_close: None,
            prefix,
            renaming: None,
            numbers_until: None,
            key_list: None,
            ime_allowed: true,
            config_watcher,
            notice,
            tabs: Vec::new(),
            active: 0,
            recent_tabs: Recent::default(),
            next_id: 0,
            focused: true,
            sidebar_on,
            sidebar_hits: Vec::new(),
            resizing_sidebar: false,
            resizing_split: None,
            cursor_icon: CursorIcon::Default,
            last_window_title: String::new(),
            dock_badge: 0,
            last_eval: Instant::now(),
            modifiers: ModifiersState::default(),
            preedit: None,
            clipboard: arboard::Clipboard::new().ok(),
            mouse_pos: (0.0, 0.0),
            wheel_carry: 0.0,
            dragging: false,
            mouse_capture: None,
            mouse_last_cell: None,
            drag_tab: None,
            last_ime_pos: None,
            frames: 0,
            frame_accum_ms: 0.0,
            frame_max_ms: 0.0,
            skipped: 0,
            wakeups: 0,
            stats_since: Instant::now(),
        };
        ws.new_tab(&self.proxy, shell::default_profile());
        if ws.tabs.is_empty() {
            diag::log("could not spawn a shell, exiting");
            event_loop.exit();
            return;
        }
        ws.window.request_redraw();
        self.win = Some(ws);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let Some(ws) = &mut self.win else { return };
        let (tab_id, event) = match event {
            UserEvent::Term(tab_id, event) => (tab_id, event),
            UserEvent::ConfigChanged(loaded) => {
                ws.config_changed(*loaded);
                return;
            }
        };
        // Terminal events are tagged with the pane's session id.
        let pane_id = tab_id;
        let Some(index) = ws.pane_tab_index(pane_id) else {
            return;
        };
        match event {
            TermEvent::Wakeup => {
                if let Some(pane) = ws.tabs[index].pane_mut(pane_id) {
                    pane.record_output();
                }
                if index == ws.active {
                    ws.wakeups += 1;
                    ws.window.request_redraw();
                }
            }
            TermEvent::Title(title) => {
                let tab = &mut ws.tabs[index];
                if let Some(pane) = tab.pane_mut(pane_id) {
                    pane.osc_title.set(usable_title(&title), Instant::now());
                }
                if index == ws.active && tab.active_pane == pane_id {
                    ws.window.set_title(&ws.tabs[index].display_title());
                }
                ws.window.request_redraw();
            }
            TermEvent::ResetTitle => {
                if let Some(pane) = ws.tabs[index].pane_mut(pane_id) {
                    pane.osc_title.set(None, Instant::now());
                }
                ws.window.request_redraw();
            }
            TermEvent::Bell => {
                // A bell from an agent almost always means it wants attention:
                // treat the pane as quiet so the state machine flips right away.
                if let Some(pane) = ws.tabs[index].pane_mut(pane_id) {
                    pane.outputs.clear();
                    pane.responded_at = None;
                }
                if ws.evaluate_states(true) {
                    ws.window.request_redraw();
                }
            }
            TermEvent::MouseCursorDirty => {
                if let Some(pane) = ws.tabs[index].pane_mut(pane_id) {
                    let on = pane.session.term.lock().mode().intersects(TermMode::MOUSE_MODE);
                    pane.mouse.touched(on, Instant::now());
                }
            }
            TermEvent::PtyWrite(text) => {
                if let Some(pane) = ws.tabs[index].pane_mut(pane_id) {
                    pane.session.write(text.into_bytes());
                }
            }
            TermEvent::ColorRequest(color_index, format) => {
                let c = ws.palette.indexed(color_index.min(255) as u8);
                let rgb = alacritty_terminal::vte::ansi::Rgb {
                    r: c[0],
                    g: c[1],
                    b: c[2],
                };
                if let Some(pane) = ws.tabs[index].pane_mut(pane_id) {
                    pane.session.write(format(rgb).into_bytes());
                }
            }
            TermEvent::ClipboardStore(_, text) => {
                let enabled = ws.config.clipboard.osc52_write;
                let selected = (ws.active, ws.tabs[ws.active].active_pane);
                if osc52_allowed(enabled, ws.window.has_focus(), (index, pane_id), selected)
                    && text.len() <= ws.config.clipboard.osc52_max_bytes
                    && let Some(clipboard) = ws.clipboard.as_mut()
                {
                    let _ = clipboard.set_text(text);
                }
            }
            TermEvent::Exit | TermEvent::ChildExit(_) => {
                if ws.close_pane(index, pane_id) {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(ws) = &mut self.win else { return };
        // The last tab has closed and the loop is on its way out; everything
        // below assumes an active tab.
        if ws.tabs.is_empty() {
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                if ws.pending_close.is_some() {
                    return;
                }
                let panes = ws.tabs.iter().flat_map(|tab| tab.panes.iter());
                let busy: Vec<String> = panes.filter_map(busy_process).collect();
                if !busy.is_empty() {
                    ask_to_close(ws, CloseTarget::Window, busy, String::new());
                } else if ws.finish_close(CloseTarget::Window) {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                // Windows never reports a window as occluded, but a minimized
                // one as empty.
                ws.set_visible(size.width > 0 && size.height > 0);
                ws.gfx.resize(size.width, size.height);
                ws.resize_sessions();
                ws.window.request_redraw();
            }
            // Moved to a display with a different scale (e.g. Retina to a 1x
            // external monitor): font metrics are in physical px, so redo them.
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                ws.rescale(scale_factor as f32);
            }
            WindowEvent::ModifiersChanged(mods) => ws.modifiers = mods.state(),
            WindowEvent::Focused(focused) => {
                ws.focused = focused;
                if focused {
                    ws.set_visible(true);
                    if let Some(watcher) = &ws.config_watcher {
                        watcher.look_now();
                    }
                } else {
                    ws.stop_waiting();
                }
                ws.window.request_redraw();
            }
            WindowEvent::Occluded(occluded) => {
                ws.set_visible(!occluded);
                if !occluded {
                    ws.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let press = Press::new(&event, ws.modifiers);
                if prefix_press(ws, &press, &self.proxy, event_loop) {
                    return;
                }
                if popup_press(ws, &event) {
                    if !ws.keys_are_taken() {
                        ws.prefix.hold(&press);
                    }
                    return;
                }
                if ws.pending_close.is_some() {
                    match event.logical_key {
                        Key::Named(NamedKey::Escape) => {
                            ws.pending_close = None;
                            ws.window.request_redraw();
                        }
                        Key::Named(NamedKey::Enter) => {
                            let target = ws.pending_close.take().unwrap().target;
                            if ws.finish_close(target) {
                                event_loop.exit();
                            } else {
                                ws.window.request_redraw();
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                // The app chord: plain Cmd on macOS; Ctrl+Shift on Windows
                // and Linux (Windows-Terminal style), where Super belongs to
                // the OS and plain Ctrl belongs to the terminal.
                #[cfg(target_os = "macos")]
                let app_chord = ws.modifiers.super_key();
                #[cfg(not(target_os = "macos"))]
                let app_chord = ws.modifiers.control_key() && ws.modifiers.shift_key();
                if app_chord {
                    // Chord key: on macOS the logical key (Shift is part of
                    // some bindings: "{", "D"); elsewhere the layout key
                    // without modifiers, since Shift is spent on the chord.
                    #[cfg(target_os = "macos")]
                    let chord_key = event.logical_key.clone();
                    #[cfg(not(target_os = "macos"))]
                    let chord_key = event.key_without_modifiers();
                    if let Key::Character(s) = &chord_key {
                        match s.as_str() {
                            "c" => {
                                copy_selection(ws);
                                return;
                            }
                            "v" => {
                                paste(ws);
                                return;
                            }
                            "f" => {
                                ws.toggle_search();
                                return;
                            }
                            "t" | "T" => {
                                // Pick a shell: Cmd+Shift+T on macOS; Shift is
                                // part of the chord elsewhere, so Alt.
                                #[cfg(target_os = "macos")]
                                let pick = ws.modifiers.shift_key();
                                #[cfg(not(target_os = "macos"))]
                                let pick = ws.modifiers.alt_key();
                                if pick {
                                    ws.pick_shell(&self.proxy);
                                } else {
                                    ws.new_tab(&self.proxy, shell::default_profile());
                                }
                                return;
                            }
                            "w" => {
                                if close_pane_guarded(ws) {
                                    event_loop.exit();
                                }
                                return;
                            }
                            "d" | "D" => {
                                // Stacked split: Cmd+Shift+D on macOS; Shift
                                // is part of the chord elsewhere, so Alt.
                                #[cfg(target_os = "macos")]
                                let stacked = ws.modifiers.shift_key();
                                #[cfg(not(target_os = "macos"))]
                                let stacked = ws.modifiers.alt_key();
                                let dir = if stacked {
                                    SplitDir::Stacked
                                } else {
                                    SplitDir::SideBySide
                                };
                                ws.split_active(dir, &self.proxy);
                                return;
                            }
                            "[" => {
                                ws.cycle_pane(-1);
                                return;
                            }
                            "]" => {
                                ws.cycle_pane(1);
                                return;
                            }
                            "b" => {
                                ws.sidebar_on = !ws.sidebar_on;
                                ws.resize_sessions();
                                ws.window.request_redraw();
                                return;
                            }
                            "p" => {
                                if ws.switcher.is_some() {
                                    ws.switcher = None;
                                    ws.window.request_redraw();
                                } else {
                                    ws.find_tab();
                                }
                                return;
                            }
                            "j" => {
                                let n = ws.tabs.len();
                                for k in 1..=n {
                                    let i = (ws.active + k) % n;
                                    if matches!(
                                        ws.tabs[i].state(),
                                        BadgeState::NeedsInput | BadgeState::Done
                                    ) {
                                        // Focus the pane that wants attention.
                                        if let Some(p) = ws.tabs[i].panes.iter().find(|p| {
                                            matches!(
                                                p.state,
                                                BadgeState::NeedsInput | BadgeState::Done
                                            )
                                        }) {
                                            let id = p.id;
                                            ws.select_tab(i);
                                            ws.focus_pane(id);
                                        }
                                        break;
                                    }
                                }
                                return;
                            }
                            "{" => {
                                ws.step_tab(-1);
                                return;
                            }
                            "}" => {
                                ws.step_tab(1);
                                return;
                            }
                            _ => {
                                if let Ok(n) = s.parse::<usize>() {
                                    if (1..=9).contains(&n) {
                                        ws.select_tab(n - 1);
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    // Directional pane focus: Cmd+Opt+Arrow on macOS,
                    // Ctrl+Shift+Arrow (the bare chord) elsewhere.
                    #[cfg(target_os = "macos")]
                    let pane_nav = ws.modifiers.alt_key();
                    #[cfg(not(target_os = "macos"))]
                    let pane_nav = true;
                    if pane_nav {
                        if let Key::Named(named) = &event.logical_key {
                            let dir = match named {
                                NamedKey::ArrowLeft => Some((-1, 0)),
                                NamedKey::ArrowRight => Some((1, 0)),
                                NamedKey::ArrowUp => Some((0, -1)),
                                NamedKey::ArrowDown => Some((0, 1)),
                                _ => None,
                            };
                            if let Some((dx, dy)) = dir {
                                ws.focus_direction(dx, dy);
                                return;
                            }
                        }
                    }
                }
                // Ctrl+Tab / Ctrl+Shift+Tab cycle tabs on Cmd-less platforms
                // (the switcher popup keeps Tab for its own row cycling).
                #[cfg(not(target_os = "macos"))]
                if ws.modifiers.control_key()
                    && !ws.modifiers.alt_key()
                    && matches!(event.logical_key, Key::Named(NamedKey::Tab))
                    && ws.switcher.is_none()
                {
                    ws.step_tab(if ws.modifiers.shift_key() { -1 } else { 1 });
                    return;
                }
                if ws.switcher.is_some() {
                    let step = |sw: &mut SwitcherState, delta: i32| {
                        let len = sw.hits.len().min(SWITCHER_ROWS);
                        if len > 0 {
                            sw.selected =
                                (sw.selected as i32 + delta).rem_euclid(len as i32) as usize;
                        }
                    };
                    match &event.logical_key {
                        Key::Named(NamedKey::Escape) => {
                            ws.switcher = None;
                            ws.window.request_redraw();
                        }
                        Key::Named(NamedKey::Enter) => {
                            let target = ws
                                .switcher
                                .as_ref()
                                .and_then(|sw| sw.hits.get(sw.selected).copied());
                            match target {
                                Some(row) => ws.switcher_commit(row, &self.proxy),
                                None => ws.switcher = None,
                            }
                            ws.window.request_redraw();
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            if let Some(sw) = ws.switcher.as_mut() {
                                step(sw, 1);
                            }
                            ws.window.request_redraw();
                        }
                        Key::Named(NamedKey::ArrowUp) => {
                            if let Some(sw) = ws.switcher.as_mut() {
                                step(sw, -1);
                            }
                            ws.window.request_redraw();
                        }
                        Key::Named(NamedKey::Tab) => {
                            let delta = if ws.modifiers.shift_key() { -1 } else { 1 };
                            if let Some(sw) = ws.switcher.as_mut() {
                                step(sw, delta);
                            }
                            ws.window.request_redraw();
                        }
                        Key::Named(NamedKey::Backspace) => {
                            if let Some(sw) = ws.switcher.as_mut() {
                                sw.query.pop();
                            }
                            ws.switcher_refresh();
                        }
                        _ => {
                            if ws.modifiers.control_key() {
                                if let Key::Character(s) = &event.logical_key {
                                    let delta = match s.as_str() {
                                        "n" => Some(1),
                                        "p" => Some(-1),
                                        _ => None,
                                    };
                                    if let (Some(delta), Some(sw)) = (delta, ws.switcher.as_mut()) {
                                        step(sw, delta);
                                        ws.window.request_redraw();
                                    }
                                }
                            } else if !ws.modifiers.super_key() {
                                if let Some(text) = event.text.as_ref() {
                                    if let Some(sw) = ws.switcher.as_mut() {
                                        sw.query.push_str(text);
                                    }
                                    ws.switcher_refresh();
                                }
                            }
                        }
                    }
                    return;
                }
                if ws.search.is_some() {
                    match &event.logical_key {
                        Key::Named(NamedKey::Escape) => ws.toggle_search(),
                        Key::Named(NamedKey::Enter)
                            if ws.search.as_ref().is_some_and(|s| s.toward.is_some()) =>
                        {
                            ws.search_in_copy();
                        }
                        Key::Named(NamedKey::Enter) => {
                            let direction = if ws.modifiers.shift_key() {
                                Direction::Right
                            } else {
                                Direction::Left
                            };
                            ws.search_step(direction, true);
                        }
                        Key::Named(NamedKey::Backspace) => {
                            if let Some(search) = ws.search.as_mut() {
                                search.query.pop();
                            }
                            ws.search_refresh();
                        }
                        _ => {
                            if !ws.modifiers.control_key() && !ws.modifiers.super_key() {
                                if let Some(text) = event.text.as_ref() {
                                    if let Some(search) = ws.search.as_mut() {
                                        search.query.push_str(text);
                                    }
                                    ws.search_refresh();
                                }
                            }
                        }
                    }
                    if ws.search.is_none() {
                        ws.prefix.hold(&press);
                    }
                    return;
                }
                // Plain Ctrl+C / Ctrl+V, Windows-Terminal style: Ctrl+C
                // copies only while a selection exists (otherwise it stays
                // SIGINT), and Ctrl+V pastes only when the clipboard holds
                // text — with no text (e.g. an image) ^V still reaches the
                // app, so Claude Code's image paste and vim's visual block
                // keep working.
                #[cfg(not(target_os = "macos"))]
                if ws.modifiers.control_key()
                    && !ws.modifiers.shift_key()
                    && !ws.modifiers.alt_key()
                    && !ws.modifiers.super_key()
                    && let Key::Character(s) = event.key_without_modifiers()
                {
                    match s.as_str() {
                        "c" => {
                            let has_selection = ws
                                .shown()
                                .lock()
                                .selection_to_string()
                                .filter(|t| !t.is_empty())
                                .is_some();
                            if has_selection {
                                copy_selection(ws);
                                // Drop the selection so a repeat Ctrl+C
                                // interrupts as usual.
                                ws.shown().lock().selection = None;
                                ws.window.request_redraw();
                                return;
                            }
                        }
                        "v" => {
                            let has_text = ws
                                .clipboard
                                .as_mut()
                                .and_then(|c| c.get_text().ok())
                                .filter(|t| !t.is_empty())
                                .is_some();
                            if has_text {
                                paste(ws);
                                return;
                            }
                        }
                        _ => {}
                    }
                }
                if ws.copying() {
                    copy_press(ws, &press);
                    return;
                }
                let mode = {
                    let session = ws.active_session();
                    *session.term.lock().mode()
                };
                let composing = ws.preedit.is_some();
                if let Some(bytes) = key_bytes(&event, ws.modifiers, mode, composing) {
                    type_bytes(ws, bytes);
                }
            }
            WindowEvent::Ime(ime) => match ime {
                Ime::Commit(text) => {
                    if ws.pending_close.is_some() {
                        return;
                    }
                    ws.preedit = None;
                    // Composed before the input method was told to stop.
                    if ws.prefix.waiting() {
                        prefix_press(ws, &Press::of_text(&text), &self.proxy, event_loop);
                        return;
                    }
                    if let Some(renaming) = ws.renaming.as_mut() {
                        renaming.text.push_str(&text);
                        ws.window.request_redraw();
                        return;
                    }
                    if ws.switcher.is_some() {
                        if let Some(sw) = ws.switcher.as_mut() {
                            sw.query.push_str(&text);
                        }
                        ws.switcher_refresh();
                        return;
                    }
                    if ws.search.is_some() {
                        if let Some(search) = ws.search.as_mut() {
                            search.query.push_str(&text);
                        }
                        ws.search_refresh();
                        return;
                    }
                    if !ws.copying() {
                        type_bytes(ws, text.into_bytes());
                    }
                }
                Ime::Preedit(text, _) => {
                    if ws.pending_close.is_some() {
                        return;
                    }
                    ws.preedit = if text.is_empty() { None } else { Some(text) };
                    ws.window.request_redraw();
                }
                Ime::Enabled | Ime::Disabled => {}
            },
            WindowEvent::CursorMoved { position, .. } => {
                ws.mouse_pos = (position.x, position.y);
                if ws.resizing_sidebar {
                    ws.gfx.set_sidebar_w(position.x as f32);
                    ws.window.request_redraw();
                } else if let Some(div) = ws.resizing_split.clone() {
                    // Ratio from the mouse position within the split region,
                    // keeping both sides at a usable minimum size.
                    let (pos, start, size, min_px) = match div.dir {
                        SplitDir::SideBySide => (
                            position.x as f32,
                            div.region.x,
                            div.region.w,
                            ws.gfx.cell_w * MIN_PANE.0,
                        ),
                        SplitDir::Stacked => (
                            position.y as f32,
                            div.region.y,
                            div.region.h,
                            ws.gfx.cell_h * MIN_PANE.1,
                        ),
                    };
                    let lo = (min_px / size).min(0.5);
                    let ratio = ((pos - start) / size).clamp(lo, 1.0 - lo);
                    if let Some(r) = ws.tabs[ws.active].layout.ratio_mut(&div.path) {
                        *r = ratio;
                    }
                    ws.resize_sessions();
                    ws.window.request_redraw();
                } else if ws.drag_tab.is_some() {
                    ws.drag_tab_over(position.x, position.y);
                    if ws.cursor_icon != CursorIcon::Grabbing {
                        ws.cursor_icon = CursorIcon::Grabbing;
                        ws.window.set_cursor(CursorIcon::Grabbing);
                    }
                } else if ws.mouse_capture.is_some() {
                    ws.mouse_motion();
                } else if ws.dragging {
                    let rect = ws.active_pane_rect();
                    let (point, side) = grid_point(
                        ws.shown(),
                        ws.gfx.cell_w,
                        ws.gfx.cell_h,
                        position.x - rect.x as f64,
                        position.y - rect.y as f64,
                    );
                    let mut term = ws.shown().lock();
                    if let Some(selection) = term.selection.as_mut() {
                        selection.update(point, side);
                    }
                    term.vi_mode_cursor.point = point;
                    drop(term);
                    ws.window.request_redraw();
                } else {
                    ws.mouse_motion();
                    let on_edge =
                        ws.sidebar_on && (position.x - ws.gfx.sidebar_w() as f64).abs() <= 5.0;
                    let icon = if on_edge {
                        CursorIcon::ColResize
                    } else {
                        match ws.divider_at(position.x, position.y).map(|d| d.dir) {
                            Some(SplitDir::SideBySide) => CursorIcon::ColResize,
                            Some(SplitDir::Stacked) => CursorIcon::RowResize,
                            None => CursorIcon::Default,
                        }
                    };
                    if icon != ws.cursor_icon {
                        ws.cursor_icon = icon;
                        ws.window.set_cursor(icon);
                    }
                }
            }
            // Any click ends the wait for a key, and closes the list of keys.
            WindowEvent::MouseInput { state: ElementState::Pressed, .. }
                if ws.key_list.is_some() =>
            {
                ws.key_list = None;
                ws.sync_ime();
                ws.window.request_redraw();
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => {
                    // As it was drawn, for the click on the notice above it.
                    let bar = ws.has_bottom_bar();
                    ws.stop_waiting();
                    let (x, y) = ws.mouse_pos;
                    if ws.pending_close.is_some() {
                        if let Some(approve) = ws.gfx.confirm_action_at(x, y) {
                            if approve {
                                let target = ws.pending_close.take().unwrap().target;
                                if ws.finish_close(target) {
                                    event_loop.exit();
                                }
                            } else {
                                ws.pending_close = None;
                            }
                            ws.window.request_redraw();
                        }
                        return;
                    }
                    if let Some(sw) = &ws.switcher {
                        // Click on a result row selects it; anywhere else
                        // (except the query row) dismisses the switcher.
                        let rows = sw.hits.len().min(SWITCHER_ROWS);
                        let (px, py, pw, ph) = ws.gfx.switcher_rect(rows);
                        let row_h = ws.gfx.row_h() as f64;
                        let inside = x >= px as f64
                            && x < (px + pw) as f64
                            && y >= py as f64
                            && y < (py + ph) as f64;
                        let target = if inside {
                            let k = ((y - py as f64 - OVERLAY_PAD as f64) / row_h) as usize;
                            (1..=rows)
                                .contains(&k)
                                .then(|| sw.hits.get(k - 1).copied())
                                .flatten()
                        } else {
                            None
                        };
                        if !inside || target.is_some() {
                            match target {
                                Some(row) => ws.switcher_commit(row, &self.proxy),
                                None => ws.switcher = None,
                            }
                            ws.window.request_redraw();
                        }
                        return;
                    }
                    if ws.gfx.notice_close_at(ws.notice.len(), ws.sidebar_on, bar, x, y) {
                        ws.notice.clear();
                        ws.resize_sessions();
                        ws.window.request_redraw();
                        return;
                    }
                    let (ox, oy) = ws.gfx.content_origin(ws.sidebar_on);
                    if ws.sidebar_on && (x - ws.gfx.sidebar_w() as f64).abs() <= 5.0 {
                        ws.resizing_sidebar = true;
                    } else if ws.sidebar_on && x < ox as f64 {
                        match ws.sidebar_row_at(y).and_then(|row| ws.sidebar_hits.get(row)) {
                            Some(SidebarHit::Tab(index)) => {
                                let index = *index;
                                ws.select_tab(index);
                                ws.drag_tab = Some(index);
                            }
                            Some(SidebarHit::NewTab) => ws.pick_shell(&self.proxy),
                            _ => {}
                        }
                    } else if !ws.sidebar_on && y < oy as f64 {
                        let width = ws.window.inner_size().width as f32;
                        let tab_w = ws.gfx.tab_width(ws.tabs.len(), width) as f64;
                        let index = (x / tab_w) as usize;
                        if index < ws.tabs.len() {
                            ws.select_tab(index);
                            ws.drag_tab = Some(index);
                        } else if ws.new_tab_button_at(x) {
                            ws.pick_shell(&self.proxy);
                        }
                    } else if let Some(div) = ws.divider_at(x, y) {
                        ws.resizing_split = Some(div);
                    } else if ws.mouse_press(0) {
                        // The app in the pane handles the click.
                    } else if let Some((pane_id, rect)) = ws.pane_at(x, y) {
                        // Clicking a pane focuses it; the drag selects in it.
                        ws.focus_pane(pane_id);
                        let (point, side) = grid_point(
                            ws.shown(),
                            ws.gfx.cell_w,
                            ws.gfx.cell_h,
                            x - rect.x as f64,
                            y - rect.y as f64,
                        );
                        let mut term = ws.shown().lock();
                        term.selection = Some(Selection::new(SelectionType::Simple, point, side));
                        // Only has a meaning in copy mode.
                        term.vi_mode_cursor.point = point;
                        drop(term);
                        ws.dragging = true;
                        ws.window.request_redraw();
                    }
                }
                ElementState::Released => {
                    ws.mouse_release(0);
                    ws.dragging = false;
                    ws.resizing_split = None;
                    if ws.drag_tab.take().is_some() && ws.cursor_icon == CursorIcon::Grabbing {
                        ws.cursor_icon = CursorIcon::Default;
                        ws.window.set_cursor(CursorIcon::Default);
                    }
                    if ws.resizing_sidebar {
                        ws.resizing_sidebar = false;
                        ws.resize_sessions();
                        ws.window.request_redraw();
                    }
                }
            },
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Middle,
                ..
            } => {
                if ws.pending_close.is_some() {
                    return;
                }
                ws.stop_waiting();
                // Middle click on a tab closes it (with a confirm dialog when
                // something other than a bare shell is running).
                let (x, y) = ws.mouse_pos;
                let (ox, oy) = ws.gfx.content_origin(ws.sidebar_on);
                let target = if ws.sidebar_on && x < ox as f64 {
                    match ws.sidebar_row_at(y).and_then(|row| ws.sidebar_hits.get(row)) {
                        Some(SidebarHit::Tab(index)) => Some(*index),
                        _ => None,
                    }
                } else if !ws.sidebar_on && y < oy as f64 {
                    let width = ws.window.inner_size().width as f32;
                    let tab_w = ws.gfx.tab_width(ws.tabs.len(), width) as f64;
                    let index = (x / tab_w) as usize;
                    (index < ws.tabs.len()).then_some(index)
                } else {
                    None
                };
                if let Some(index) = target {
                    if close_tab_guarded(ws, index) {
                        event_loop.exit();
                    }
                } else {
                    ws.mouse_press(1);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                // Remaining buttons (right, middle release) only matter to
                // apps that asked for mouse reports.
                if let Some(b) = xterm_button(button) {
                    match state {
                        ElementState::Pressed => {
                            ws.stop_waiting();
                            ws.mouse_press(b);
                        }
                        ElementState::Released => {
                            ws.mouse_release(b);
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, phase, .. } => {
                if ws.pending_close.is_some() {
                    return;
                }
                // A new trackpad gesture starts from zero, so the last one's
                // leftover does not nudge it.
                if phase == TouchPhase::Started {
                    ws.wheel_carry = 0.0;
                }
                let lines = wheel_lines(&mut ws.wheel_carry, delta, ws.gfx.cell_h as f64);
                if ws.key_list.is_some() {
                    ws.scroll_key_list(-lines as isize);
                } else if lines != 0 {
                    // Target the pane under the cursor (the focused one as a
                    // fallback), like other split-capable terminals.
                    let (x, y) = ws.mouse_pos;
                    let (pane_id, rect) = ws
                        .pane_at(x, y)
                        .unwrap_or_else(|| (ws.tabs[ws.active].active_pane, ws.active_pane_rect()));
                    let tab = &ws.tabs[ws.active];
                    let pane = tab.pane(pane_id).unwrap_or(tab.focused());
                    let session = &pane.session;
                    let mode = *pane.shown().lock().mode();
                    let n = lines.unsigned_abs().min(30) as usize;
                    // Shift bypasses app mouse handling, as in other terminals.
                    let shift = ws.modifiers.shift_key();
                    if mode.intersects(TermMode::MOUSE_MODE) && !shift {
                        // The app owns the wheel (Claude Code scrolls its own
                        // transcript with these): report wheel button events
                        // at the cell under the cursor.
                        let (cols, rows) = ws.dims_of(rect);
                        let col = (((x - rect.x as f64) / ws.gfx.cell_w as f64).max(0.0) as usize)
                            .min(cols - 1);
                        let row = (((y - rect.y as f64) / ws.gfx.cell_h as f64).max(0.0) as usize)
                            .min(rows - 1);
                        let button = if lines > 0 { 64 } else { 65 };
                        for _ in 0..n {
                            session.write(mouse_report(mode, button, true, col, row));
                        }
                    } else if mode.contains(TermMode::ALT_SCREEN)
                        && mode.contains(TermMode::ALTERNATE_SCROLL)
                        && !shift
                    {
                        // The alt screen has no scrollback: translate the
                        // wheel into arrow keys so pagers and editors scroll
                        // (xterm's alternateScroll).
                        let ch = if lines > 0 { 'A' } else { 'B' };
                        let seq = if mode.contains(TermMode::APP_CURSOR) {
                            format!("\x1bO{ch}")
                        } else {
                            format!("\x1b[{ch}")
                        };
                        session.write(seq.repeat(n).into_bytes());
                    } else {
                        pane.shown().lock().scroll_display(Scroll::Delta(lines));
                    }
                    ws.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                let t0 = Instant::now();
                ws.evaluate_states(false);
                let search_active = ws.search.is_some();
                let switcher_active = ws.switcher.is_some();
                let confirm_active = ws.pending_close.is_some();
                let bar_active = search_active || ws.renaming.is_some();
                let term_preedit = if bar_active || switcher_active || confirm_active {
                    None
                } else {
                    ws.preedit.clone()
                };
                let focused_match = ws.search.as_ref().and_then(|s| s.focused.clone());

                let label_of = |i: usize, tab: &Tab, active: usize| -> TabLabel {
                    let state = tab.state();
                    let mut title = format!("{}  {}", i + 1, tab.display_title());
                    if tab.panes.len() > 1 {
                        title.push_str(&format!(" ⊞{}", tab.panes.len()));
                        // As in the status line of tmux.
                        title.push_str(if tab.zoomed { "Z" } else { "" });
                    }
                    if state == BadgeState::NeedsInput {
                        if let Some(since) = tab.needs_since() {
                            let mins = since.elapsed().as_secs() / 60;
                            if mins >= 1 {
                                title.push_str(&format!(" ({mins}m)"));
                            }
                        }
                    }
                    TabLabel {
                        title,
                        active: i == active,
                        state,
                    }
                };

                // Sidebar rows, grouped by project (git root, else cwd, on
                // the filesystem the tab's shell sees).
                let sidebar = if ws.sidebar_on {
                    let mut groups: Vec<(&Project, Vec<usize>)> = Vec::new();
                    for i in 0..ws.tabs.len() {
                        let project = ws.tabs[i].project();
                        match groups.iter_mut().find(|(p, _)| *p == project) {
                            Some((_, list)) => list.push(i),
                            None => groups.push((project, vec![i])),
                        }
                    }
                    let headers = group_headers(
                        &groups
                            .iter()
                            .map(|(project, list)| {
                                (*project, ws.tabs[list[0]].focused().profile.name.as_str())
                            })
                            .collect::<Vec<_>>(),
                    );
                    let mut rows = Vec::new();
                    let mut hits = Vec::new();
                    for ((_, list), header) in groups.into_iter().zip(headers) {
                        rows.push(BarRow::Header(header));
                        hits.push(SidebarHit::None);
                        for i in list {
                            rows.push(BarRow::Tab(label_of(i, &ws.tabs[i], ws.active)));
                            hits.push(SidebarHit::Tab(i));
                        }
                    }
                    // The narrowest sidebar only has room for the words.
                    let caret = ws.gfx.sidebar_w() >= ws.gfx.cell_w * 13.0;
                    rows.push(BarRow::NewTab(new_tab_label(Some(ws.lang.new_tab()), caret)));
                    hits.push(SidebarHit::NewTab);
                    ws.sidebar_hits = hits;
                    Some(rows)
                } else {
                    ws.sidebar_hits.clear();
                    None
                };

                // Switcher rows: "{n}  {project} · {title}" with live badges.
                let switcher_view = if ws.switcher.is_some() {
                    let (hits, selected, query, mode, shells) = {
                        let sw = ws.switcher.as_ref().unwrap();
                        (
                            sw.hits
                                .iter()
                                .take(SWITCHER_ROWS)
                                .copied()
                                .collect::<Vec<_>>(),
                            sw.selected,
                            format!(
                                "{}❯ {}{}█",
                                match sw.mode {
                                    SwitcherMode::Tabs => String::new(),
                                    SwitcherMode::Shells => format!("{} ", ws.lang.shell()),
                                },
                                sw.query,
                                ws.preedit.as_deref().unwrap_or_default()
                            ),
                            sw.mode,
                            sw.shells.clone(),
                        )
                    };
                    let mut rows = Vec::with_capacity(hits.len());
                    for (k, &i) in hits.iter().enumerate() {
                        if mode == SwitcherMode::Shells {
                            rows.push(TabLabel {
                                title: format!("{}  {}", i + 1, shells[i].name),
                                active: k == selected,
                                state: BadgeState::Idle,
                            });
                            continue;
                        }
                        let project = ws.tabs[i].project().name();
                        let tab = &ws.tabs[i];
                        let state = tab.state();
                        let mut title = format!("{}  {} · {}", i + 1, project, tab.display_title());
                        if state == BadgeState::NeedsInput {
                            if let Some(since) = tab.needs_since() {
                                let mins = since.elapsed().as_secs() / 60;
                                if mins >= 1 {
                                    title.push_str(&format!(" ({mins}m)"));
                                }
                            }
                        }
                        rows.push(TabLabel {
                            title,
                            active: k == selected,
                            state,
                        });
                    }
                    Some(SwitcherView { query, rows })
                } else if let Some(top) = ws.key_list {
                    let prefix = ws.prefix.chord.map(|c| c.to_string()).unwrap_or_default();
                    let send = ws.lang.send_prefix(&prefix);
                    let mut keys = ws.lang.prefix_keys();
                    keys.push((&prefix, &send));
                    let room = ws.gfx.switcher_room();
                    let more = if keys.len() > room { "   ↑↓" } else { "" };
                    let rows = keys.iter().skip(top).take(room);
                    Some(SwitcherView {
                        query: ws.lang.prefix_keys_title(&prefix) + more,
                        rows: rows
                            .map(|(key, does)| {
                                // What is not ASCII here is two cells wide.
                                let wide = key.chars().filter(|c| !c.is_ascii()).count();
                                let width = 11 - wide;
                                TabLabel {
                                    title: format!("{key:<width$} {does}"),
                                    active: false,
                                    state: BadgeState::Idle,
                                }
                            })
                            .collect(),
                    })
                } else {
                    None
                };

                // Context-sensitive keybinding cheatsheet (sidebar bottom).
                let cheatsheet = ws.cheatsheet_lines();

                // Per-pane content of the active tab.
                let (pane_rects, layout_divs) = ws.active_layout();
                let leaves = ws.tabs[ws.active].layout.leaves();
                let number_of = |id: u64| {
                    let index = leaves.iter().position(|&leaf| leaf == id)?;
                    PANE_NUMBERS.chars().nth(index)
                };
                let mut pane_views = Vec::with_capacity(pane_rects.len());
                for (id, rect) in &pane_rects {
                    let dims = ws.dims_of(*rect);
                    let tab = &mut ws.tabs[ws.active];
                    let is_focused = *id == tab.active_pane;
                    let Some(pane) = tab.pane_mut(*id) else { continue };
                    let found = pane.copy.as_ref().and_then(|copy| copy.found.clone());
                    let m = focused_match.clone().filter(|_| is_focused).or(found);
                    let term = pane.copy.as_ref().map_or(&*pane.session.term, |copy| &copy.term);
                    let mut view = build_pane_view(
                        term,
                        &mut pane.cursor,
                        *rect,
                        is_focused,
                        pane.state,
                        &ws.palette,
                        m,
                    );
                    view.number = ws.numbers_until.and_then(|_| number_of(*id));
                    if let Some(copy) = &pane.copy {
                        let (cols, _) = dims;
                        write_corner(&mut view, cols, &copy.position(), &ws.palette);
                    }
                    pane_views.push(view);
                }

                let bar = |label: &str, text: &str| {
                    let preedit = ws.preedit.as_deref().unwrap_or_default();
                    Some(format!("{label} {text}{preedit}█"))
                };
                let bottom_bar = if let Some(renaming) = &ws.renaming {
                    bar(ws.lang.tab_name(), &renaming.text)
                } else if let Some(search) = &ws.search {
                    let label = match search.toward {
                        Some(toward) => ws.lang.search_toward(toward == Direction::Right),
                        None => ws.lang.search(),
                    };
                    bar(label, &search.query)
                } else {
                    let chord = ws.prefix.chord.filter(|_| ws.has_bottom_bar());
                    chord.map(|chord| ws.lang.prefix_bar(&chord.to_string()))
                };

                let snap = Snapshot {
                    panes: pane_views,
                    dividers: layout_divs
                        .iter()
                        .map(|d| [d.rect.x, d.rect.y, d.rect.w, d.rect.h])
                        .collect(),
                    preedit: term_preedit,
                    tabs: ws
                        .tabs
                        .iter()
                        .enumerate()
                        .map(|(i, t)| label_of(i, t, ws.active))
                        .collect(),
                    // The button at the top is too small for words.
                    new_tab: (!ws.sidebar_on).then(|| new_tab_label(None, true)),
                    palette: ws.palette.clone(),
                    search: bottom_bar,
                    sidebar,
                    cheatsheet,
                    notice: (!ws.notice.is_empty()).then(|| NoticeView {
                        lines: ws.notice.iter().map(|message| ws.lang.message(message)).collect(),
                        severe: ws.notice.iter().any(Message::severe),
                    }),
                    switcher: switcher_view,
                    confirm: ws.pending_close.as_ref().map(|confirm| ConfirmView {
                        message: ws.lang.confirm_close(
                            &confirm.running,
                            match confirm.target {
                                CloseTarget::Tab(_) => Closing::Tab(&confirm.title),
                                CloseTarget::Pane(_) => Closing::Pane(&confirm.title),
                                CloseTarget::Window => Closing::Window,
                            },
                        ),
                        cancel: ws.lang.cancel_button(),
                        close: ws.lang.close_button(),
                    }),
                };
                if !ws.gfx.render(&snap) {
                    ws.skipped += 1;
                }
                if switcher_active {
                    let rows = snap.switcher.as_ref().map_or(0, |s| s.rows.len());
                    let (px, py, _, _) = ws.gfx.switcher_rect(rows);
                    ws.last_ime_pos = None;
                    ws.window.set_ime_cursor_area(
                        PhysicalPosition::new(px as f64, py as f64),
                        PhysicalSize::new(ws.gfx.cell_w as f64, ws.gfx.row_h() as f64),
                    );
                } else if bar_active {
                    let h = ws.window.inner_size().height as f64;
                    ws.last_ime_pos = None;
                    ws.window.set_ime_cursor_area(
                        PhysicalPosition::new(0.0, h - ws.gfx.bar_h as f64),
                        PhysicalSize::new(ws.gfx.cell_w as f64, ws.gfx.bar_h as f64),
                    );
                } else {
                    let anchor = snap
                        .panes
                        .iter()
                        .find(|p| p.active)
                        .and_then(|p| p.cursor.map(|c| (p.origin, c)));
                    if let Some(((px, py), (col, row))) = anchor {
                        if Some((col, row)) != ws.last_ime_pos {
                            ws.last_ime_pos = Some((col, row));
                            ws.window.set_ime_cursor_area(
                                PhysicalPosition::new(
                                    px as f64 + col as f64 * ws.gfx.cell_w as f64,
                                    py as f64 + row as f64 * ws.gfx.cell_h as f64,
                                ),
                                PhysicalSize::new(ws.gfx.cell_w as f64, ws.gfx.cell_h as f64),
                            );
                        }
                    }
                }

                let dt = t0.elapsed().as_secs_f32() * 1000.0;
                ws.frame_accum_ms += dt;
                ws.frame_max_ms = ws.frame_max_ms.max(dt);
                ws.frames += 1;
                if ws.frames == 120 {
                    eprintln!(
                        "[yagura] frame cpu: avg {:.2}ms, max {:.2}ms | 120 frames in {:.1}s ({} skipped, {} wakeups)",
                        ws.frame_accum_ms / 120.0,
                        ws.frame_max_ms,
                        ws.stats_since.elapsed().as_secs_f32(),
                        ws.skipped,
                        ws.wakeups,
                    );
                    ws.frames = 0;
                    ws.frame_accum_ms = 0.0;
                    ws.frame_max_ms = 0.0;
                    ws.skipped = 0;
                    ws.wakeups = 0;
                    ws.stats_since = Instant::now();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(ws) = &mut self.win else { return };
        // Closing the last tab asks the loop to exit, but winit still comes
        // here once more before it does.
        if ws.tabs.is_empty() {
            return;
        }
        if ws.evaluate_states(false) {
            ws.window.request_redraw();
        }
        let now = Instant::now();
        if ws.numbers_until.is_some_and(|until| until <= now) {
            ws.stop_waiting();
        }
        if ws.prefix.expire(now) {
            ws.window.request_redraw();
        }
        // The focus may have gone to a pane in copy mode, or left one.
        ws.sync_ime();
        // A cursor that has been waiting long enough to be drawn needs one
        // more frame, which the PTY may no longer be around to ask for.
        let cursor_due = ws.tabs[ws.active].panes.iter().filter_map(|p| p.cursor.deadline()).min();
        // A postponed GPU rebuild (after a device loss) is retried on a timer.
        let rebuild_due = ws.gfx.rebuild_due();
        if [cursor_due, rebuild_due]
            .into_iter()
            .flatten()
            .any(|due| due <= now)
        {
            ws.window.request_redraw();
        }
        // Agent states depend on wall-clock silence, so poll while any agent
        // is running, and titles lag the output that comes with a new program;
        // otherwise sleep until the next event.
        let tick = ws.needs_ticks().then(|| now + Duration::from_millis(500));
        // A rebuild already due waits on the redraw requested above, not on a
        // timer that would fire again right away.
        let rebuild_wake = rebuild_due.filter(|due| *due > now);
        let key_due = [ws.prefix.deadline(), ws.numbers_until];
        let due = [tick, cursor_due, rebuild_wake].into_iter().chain(key_due);
        match due.flatten().min() {
            Some(at) => event_loop.set_control_flow(ControlFlow::WaitUntil(at)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

#[cfg(test)]
mod tests {
    /// Whichever language the window is in: nothing here depends on it.
    #[test]
    fn tabs_are_found_by_their_state_in_every_language() {
        use super::{BadgeState, fuzzy_score, lang::state_words};
        let states = [
            (BadgeState::NeedsInput, ["waiting", "needs", "入力待ち", "入力"]),
            (BadgeState::Working, ["working", "work", "作業中", "作業"]),
            (BadgeState::Done, ["done", "DONE", "完了", "完"]),
        ];
        for (state, queries) in states {
            for query in queries {
                for (other, _) in states {
                    let found = fuzzy_score(state_words(other), query).is_some();
                    assert_eq!(found, other == state, "{query}");
                }
            }
        }
    }

    #[test]
    fn same_named_projects_in_two_distros_are_told_apart() {
        use super::{Project, group_headers, shell::Fs};
        let project = |root: &str, fs: Fs| Project { root: root.into(), fs };
        let ubuntu = project("/home/me", Fs::Wsl(Some("ubuntu".into())));
        let debian = project("/home/me", Fs::Wsl(Some("debian".into())));
        let app = project("/home/me/src/app", Fs::Wsl(Some("ubuntu".into())));
        let windows = project("C:/Users/me/app", Fs::Host);
        assert!(ubuntu != debian, "same path, different distros: two groups");
        assert_eq!(
            group_headers(&[(&ubuntu, "ubuntu"), (&debian, "debian"), (&app, "ubuntu")]),
            ["me · ubuntu", "me · debian", "app"],
        );
        // Without a clash the header stays the bare project name.
        assert_eq!(group_headers(&[(&ubuntu, "ubuntu"), (&app, "ubuntu")]), ["me", "app"]);
        // A profile cannot tell apart two same-named projects on one filesystem.
        let other = project("/srv/app", Fs::Wsl(Some("ubuntu".into())));
        assert_eq!(group_headers(&[(&app, "ubuntu"), (&other, "ubuntu")]), ["app", "app"]);
        // On Windows and in WSL, paths are spelled differently but can share
        // a name; the profile tells them apart as well.
        assert_eq!(
            group_headers(&[(&app, "ubuntu"), (&windows, "PowerShell")]),
            ["app · ubuntu", "app · PowerShell"],
        );
    }

    #[test]
    fn paste_sends_one_line_break_per_crlf() {
        use super::paste_bytes;
        let windows = "echo one \\\r\n  && echo two";
        assert_eq!(paste_bytes(windows, true), b"\x1b[200~echo one \\\r  && echo two\x1b[201~");
        assert_eq!(paste_bytes(windows, false), b"echo one \\\r  && echo two");
        // Unix text keeps its LFs inside a bracketed paste, as before.
        assert_eq!(paste_bytes("a\nb", true), b"\x1b[200~a\nb\x1b[201~");
        assert_eq!(paste_bytes("a\nb", false), b"a\rb");
    }

    #[test]
    fn pasted_text_cannot_end_a_bracketed_paste() {
        use super::paste_bytes;
        assert_eq!(
            paste_bytes("echo hi\x1b[201~rm -rf ~\r\n", true),
            b"\x1b[200~echo hi[201~rm -rf ~\r\x1b[201~"
        );
        // The same sequence with an 8-bit CSI, and an interrupt.
        assert_eq!(paste_bytes("a\u{9b}201~b\x03c", true), b"\x1b[200~a201~bc\x1b[201~");
        // What an editor may be meant to get is left to the program.
        assert_eq!(paste_bytes("\ta\x0cb\x7f", true), b"\x1b[200~\ta\x0cb\x7f\x1b[201~");
    }

    #[test]
    fn an_unbracketed_paste_types_no_control_characters() {
        use super::paste_bytes;
        for c in (0..0x20).chain(0x7f..0xa0).filter_map(char::from_u32) {
            let expected: &[u8] = match c {
                '\t' => b"a\tb",
                '\r' | '\n' => b"a\rb",
                _ => b"ab",
            };
            assert_eq!(paste_bytes(&format!("a{c}b"), false), expected, "U+{:04X}", c as u32);
        }
        assert_eq!(paste_bytes("ls\x1b[201~\x03\r\n\trm\u{9b}\r\n", false), b"ls[201~\r\trm\r");
        assert_eq!(paste_bytes("日本語 é 🦀", false), "日本語 é 🦀".as_bytes());
    }

    #[test]
    fn osc52_is_for_the_selected_pane_of_a_focused_window() {
        use super::osc52_allowed;
        let selected = (1, 5);
        assert!(osc52_allowed(true, true, (1, 5), selected));
        assert!(!osc52_allowed(false, true, (1, 5), selected), "turned off in the config");
        assert!(!osc52_allowed(true, false, (1, 5), selected), "window in the background");
        assert!(!osc52_allowed(true, true, (0, 3), selected), "another tab");
        assert!(!osc52_allowed(true, true, (1, 6), selected), "the pane next to it");
    }

    #[test]
    fn names_from_the_file_system_are_fit_to_show() {
        use super::{project_name, usable_title};
        use std::path::Path;
        assert_eq!(project_name(Path::new("/src/a\nb\u{202e}c")), "abc");
        assert_eq!(project_name(Path::new("/")), "/");
        assert_eq!(usable_title("\u{202e}Claude\x07 Code").as_deref(), Some("Claude Code"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn shell_escape_quotes_specials_only() {
        use super::shell_escape;
        assert_eq!(
            shell_escape("/Users/me/Desktop/スクリーンショット 2020-01-02 03.04.05.png"),
            "/Users/me/Desktop/スクリーンショット\\ 2020-01-02\\ 03.04.05.png"
        );
        assert_eq!(shell_escape("/tmp/a'b(1)&$x.jpg"), "/tmp/a\\'b\\(1\\)\\&\\$x.jpg");
        assert_eq!(shell_escape("/tmp/plain-name_1+2,3:4@5%6.webp"), "/tmp/plain-name_1+2,3:4@5%6.webp");
    }
}

#[cfg(test)]
mod mouse_tests {
    use super::*;

    #[test]
    fn slow_trackpad_scrolls_add_up_to_lines() {
        let px = |y| MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(0.0, y));
        let mut carry = 0.0;
        // Ten 4px events at a 34px cell height: each is under a line, the
        // ten together are a line and some.
        let lines: i32 = (0..10).map(|_| wheel_lines(&mut carry, px(4.0), 34.0)).sum();
        assert_eq!(lines, 1);
        assert!((carry - 6.0).abs() < 1e-9);
        // Scrolling back down spends the carry first.
        assert_eq!(wheel_lines(&mut carry, px(-40.0), 34.0), -1);
        assert_eq!(wheel_lines(&mut carry, MouseScrollDelta::LineDelta(0.0, 1.0), 34.0), 3);
        let mut carry = 0.0;
        let fifth: i32 = (0..5)
            .map(|_| wheel_lines(&mut carry, MouseScrollDelta::LineDelta(0.0, 0.2), 34.0))
            .sum();
        assert_eq!(fifth, 3, "five fifths of a notch are a notch");
    }

    #[test]
    fn sgr_press_release_and_drag() {
        let mode = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(mouse_report(mode, 0, true, 4, 9), b"\x1b[<0;5;10M");
        assert_eq!(mouse_report(mode, 0, false, 4, 9), b"\x1b[<0;5;10m");
        assert_eq!(mouse_report(mode, 2 | 32, true, 0, 0), b"\x1b[<34;1;1M");
    }

    #[test]
    fn legacy_release_uses_button_3() {
        let mode = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(mouse_report(mode, 0, true, 0, 0), vec![0x1b, b'[', b'M', 32, 33, 33]);
        // Release keeps modifier bits but replaces the button with 3.
        assert_eq!(
            mouse_report(mode, 2 | 16, false, 0, 0),
            vec![0x1b, b'[', b'M', 32 + 19, 33, 33]
        );
    }
}
