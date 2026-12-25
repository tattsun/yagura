//! yagura: the window, its tabs and panes, and what keys and clicks do. The
//! other modules each say at their top what they are for.

// GUI subsystem: no console window behind the app. eprintln diagnostics are
// discarded on Windows release runs (attach a debugger or use unix builds). The
// tests need a console, though: some of them run in a terminal of their own.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod agent;
mod bounds;
mod browser;
mod canvas;
mod chrome;
mod color;
mod config;
mod config_watch;
mod copy_mode;
mod diag;
mod drag;
mod error;
mod frames;
mod gfx;
mod keys;
mod lang;
mod links;
mod lookout;
mod news;
mod order;
mod pane;
mod prefix;
mod procinfo;
mod project_colors;
mod recall;
mod restore;
mod resume;
mod shell;
mod shortcuts;
mod sidebar;
mod signature;
mod status;
mod tap;
mod term;
mod text;
mod theme;
mod title;
mod toast;
mod toml;
// Yagura does not update itself on Linux.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod update;
mod view;
#[cfg(not(any(windows, target_os = "macos")))]
mod wayland;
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

use std::cell::Cell;
use std::path::{Path, PathBuf};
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
use winit::event::{
    ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{CursorIcon, Window, WindowId};

use agent::{Question, State};
use bounds::{Bounds, Follower};
use canvas::{Hit, Picture};
use color::{Palette, Rgb};
use config::{Config, Loaded, Message, StartupCfg};
use config_watch::{ConfigWatcher, Outcome, Watch};
use copy_mode::{Command, CopyMode};
use drag::{Drag, Held};
use gfx::{CellDraw, Gfx, PaneView};
use lang::Lang;
use links::Links;
use lookout::{Facts, Lookout, Output};
use news::{Corner, Deed};
use pane::{Arrangement, Layout, MIN_PANE, Recent, Rect, Room, SplitDir, Toward};
use prefix::{Action, Prefix, Press};
use project_colors::ProjectColors;
use restore::{Ended, Keeper, Last};
use resume::{Agent, Id, Offer, Place, Trace};
use shell::Profile;
use shortcuts::{Os, Shortcut};
use status::{Says, Word};
use term::{CursorDamper, EventProxy, MouseRequest, TabId, TermSession};
use theme::{Hue, Theme, Tint};
use title::OscTitle;
use toast::{Click, Toast, Toasts};
use update::{News, Setting, Updates};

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
    /// What there is to say about updates has changed.
    News(Option<News>),
    /// The user has clicked on a notification.
    Clicked(Click),
}

#[derive(Clone, Copy)]
enum CloseTarget {
    Tab(TabId),
    Pane(u64),
    Window,
    /// The window, and then yagura starts again with the new version.
    Restart,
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

/// Label of the new-tab button. The caret is Windows Terminal's hint that there is
/// more than one shell behind it.
fn new_tab_label(words: &str) -> String {
    let caret = if shell::profiles().len() > 1 { " ▾" } else { "" };
    format!("{words}{caret}")
}

/// The name of the non-shell process running in the pane, if any.
fn busy_process(pane: &Pane) -> Option<String> {
    let name = procinfo::name_of(pane.session.foreground_pid()).unwrap_or_default();
    (!name.is_empty() && !procinfo::SHELLS.contains(&name.as_str()))
        .then(|| title::sanitize(&name))
}

fn ask_to_close(ws: &mut WinState, target: CloseTarget, running: Vec<String>, title: String) {
    ws.put_aside();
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
    let title = ws.name_in_list(tab);
    let tab_id = tab.id;
    ask_to_close(ws, CloseTarget::Tab(tab_id), busy, title);
    false
}

/// The same for all of them.
fn close_window_guarded(ws: &mut WinState, target: CloseTarget) -> bool {
    let panes = ws.tabs.iter().flat_map(|tab| tab.panes.iter());
    let busy: Vec<String> = panes.filter_map(busy_process).collect();
    if busy.is_empty() {
        return ws.finish_close(target);
    }
    ask_to_close(ws, target, busy, String::new());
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
    let title = pane.row_name();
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
    /// Of a shell that has not yet said where it is.
    fn unknown(fs: shell::Fs) -> Self {
        Self { root: PathBuf::from("-"), fs }
    }

    fn is_known(&self) -> bool {
        self.root != Path::new("-")
    }

    fn name(&self) -> String {
        project_name(&self.root)
    }

    /// What its color is remembered by. The same path in two distros is two projects,
    /// and gets two colors.
    fn full_name(&self) -> String {
        let place = match &self.fs {
            shell::Fs::Host => String::new(),
            #[cfg(any(windows, test))]
            shell::Fs::Wsl(distro) => format!("wsl {}:", distro.as_deref().unwrap_or_default()),
        };
        place + &self.root.to_string_lossy()
    }

    fn color(&self, colors: &mut ProjectColors, repository: bool) -> Hue {
        if repository { Hue::Project(colors.of(&self.full_name())) } else { Hue::Neutral }
    }

    /// As long as nobody has looked whether it is a repository: it was one if it has a
    /// color.
    fn color_before(&self, colors: &ProjectColors) -> Hue {
        colors.known(&self.full_name()).map_or(Hue::Neutral, Hue::Project)
    }
}

/// What the system says about the program in a pane's foreground. It takes
/// several calls for each pane, which would add up if every frame made them for
/// every tab, so `Pane::look` asks now and then.
struct Seen {
    /// None for a shell at its prompt.
    program: Option<String>,
    /// The name of that shell. None as long as it is not known.
    shell: Option<String>,
    cwd: Option<PathBuf>,
    project: Project,
    /// Whether that is a Git repository. None as long as nobody has looked.
    repository: Option<bool>,
    /// The color of the project, if it is one.
    color: Hue,
    /// Which part of the project the shell is in.
    part: Option<String>,
    /// Another project that it has gone to, whether that is a Git repository, and
    /// from when on that counts.
    elsewhere: Option<(Project, bool, Instant)>,
}

/// How long an agent takes at most until it shows that it works on what it was asked for.
const STARTS_WITHIN: Duration = Duration::from_secs(3);

/// How long a program that has caused a notification has to wait for the next one, if
/// the user does not look in the meantime. It can change its state as fast as it likes.
const TOLD_AGAIN: Duration = Duration::from_secs(5);

/// How long a shell has to be at its prompt until whatever ran in it is known to be over.
const AT_PROMPT: Duration = Duration::from_millis(500);

/// How long a shell has to be in another project before it counts. A script, or
/// `cd` there and back, must not have a tab jump around in the list.
const ARRIVED: Duration = Duration::from_millis(1500);

impl Seen {
    fn new(fs: shell::Fs) -> Self {
        let project = Project::unknown(fs);
        let (program, shell, cwd, part) = (None, None, None, None);
        let (repository, color, elsewhere) = (None, Hue::Neutral, None);
        Self { program, shell, cwd, project, repository, color, part, elsewhere }
    }

    /// Of a shell that starts in this place of a project where it has been before. If it
    /// turns out to be somewhere else, it goes there like any other.
    fn again(
        project: &Project,
        place: Option<&Path>,
        fs: shell::Fs,
        colors: &ProjectColors,
    ) -> Self {
        let mut seen = Self::new(fs);
        if project.is_known() && place.is_some_and(|place| place.starts_with(&project.root)) {
            seen.project = project.clone();
            seen.color = project.color_before(colors);
        }
        seen
    }

    /// This program runs now, or a shell if there is none. `name` asks the system what
    /// the shell is called, which is only done when it may be another one than before.
    fn runs(&mut self, program: Option<String>, name: impl FnOnce() -> Option<String>) {
        if program.is_none() && (self.program.is_some() || self.shell.is_none()) {
            // On macOS a shell is started by `login`, which is in the foreground until
            // the shell takes over. That is not its name, so ask again next time.
            self.shell = name().filter(|name| name != "login");
        }
        self.program = program;
    }

    /// It is in this directory now, and so in the color of that place. See `is_in`.
    fn goes_to(
        &mut self,
        cwd: Option<PathBuf>,
        now: Instant,
        repository: impl Fn(&Path) -> Option<PathBuf>,
        colors: &mut ProjectColors,
    ) {
        if let Some(is_repository) = self.is_in(cwd, now, repository) {
            self.color = self.project.color(colors, is_repository);
        }
    }

    /// It is in this directory now. `repository` finds the Git repository of one.
    /// If the project has changed, or has become a repository or none, returns
    /// whether it is one.
    fn is_in(
        &mut self,
        cwd: Option<PathBuf>,
        now: Instant,
        repository: impl Fn(&Path) -> Option<PathBuf>,
    ) -> Option<bool> {
        let mut changed = None;
        // Of a program that cannot be asked, nothing new is known.
        if let Some(place) = cwd.as_deref().filter(|_| cwd != self.cwd) {
            // The project is the root of the Git repository, or else the
            // directory itself.
            let root = repository(place);
            let is_repository = root.is_some();
            let root = root.unwrap_or_else(|| place.into());
            let project = Project { root, fs: self.project.fs.clone() };
            let from = match self.elsewhere.take() {
                Some((before, _, from)) if before == project => from,
                _ => now + ARRIVED,
            };
            if project != self.project {
                self.elsewhere = Some((project, is_repository, from));
            } else if self.repository != Some(is_repository) {
                self.repository = Some(is_repository);
                changed = self.repository;
            }
        }
        self.cwd = cwd;
        let known = self.project.is_known();
        let arrived = self.elsewhere.take_if(|(_, _, from)| !known || now >= *from);
        if let Some((project, is_repository, _)) = arrived {
            self.project = project;
            self.repository = Some(is_repository);
            changed = self.repository;
        }
        if let (Some(cwd), None) = (&self.cwd, &self.elsewhere) {
            let part = cwd.strip_prefix(&self.project.root).ok();
            self.part = part.map(|part| part.to_string_lossy().into_owned());
        }
        changed
    }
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
    /// What the agent in it is up to, and since when. That it works is counted
    /// from when it was asked to.
    agent: Lookout,
    since: Instant,
    working_since: Instant,
    output: Output,
    /// The user has seen it wait since then.
    looked_at: bool,
    /// What an agent here is doing, and what it asks, as far as its screen tells.
    activity: String,
    question: Question,
    /// Since when it asks that, if it still does. Whether it says that it works. And
    /// the last output there was when all this was read.
    asks: Option<Instant>,
    busy: bool,
    read_at: Option<Instant>,
    /// When the user last sent the agent something. It gets some time to begin
    /// with what it was asked for.
    sent_at: Option<Instant>,
    /// When the user last pressed Enter, until it is known what became of the place.
    ran_at: Option<Instant>,
    /// What the program says about all this itself, if it does.
    word: Option<Word>,
    /// When the user last got a notification, and has not looked since.
    told_at: Option<Instant>,
    /// There may still be a notification about it.
    toast: bool,
    /// The agent that was here the last time, and when that was.
    ran: Option<(String, Instant)>,
    /// Since when there has been nothing but a shell at its prompt.
    bare_since: Option<Instant>,
    seen: Seen,
    /// The agent that runs here, to go on with it the next time.
    trace: Trace,
    /// The conversation from the last time that the user can go on with.
    offer: Option<Offer>,
    /// The last directory it was known to be in. That is not always the one now: a
    /// program that runs as another user does not say it.
    place: Option<PathBuf>,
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
    fn new(
        id: u64,
        session: TermSession,
        profile: Arc<Profile>,
        colors: &mut ProjectColors,
    ) -> Self {
        let seen = Seen::new(profile.fs());
        Self::seen_as(seen, None, id, session, profile, colors)
    }

    /// One that was open the last time, in this place of that project.
    fn brought_back(
        project: &Project,
        place: Option<PathBuf>,
        id: u64,
        session: TermSession,
        profile: Arc<Profile>,
        colors: &mut ProjectColors,
    ) -> Self {
        let seen = Seen::again(project, place.as_deref(), profile.fs(), colors);
        Self::seen_as(seen, place, id, session, profile, colors)
    }

    fn seen_as(
        seen: Seen,
        place: Option<PathBuf>,
        id: u64,
        session: TermSession,
        profile: Arc<Profile>,
        colors: &mut ProjectColors,
    ) -> Self {
        let mut pane = Self {
            id,
            session,
            copy: None,
            profile,
            osc_title: OscTitle::default(),
            agent: Lookout::default(),
            since: Instant::now(),
            working_since: Instant::now(),
            output: Output::default(),
            looked_at: false,
            activity: String::new(),
            question: Question::default(),
            asks: None,
            busy: false,
            read_at: None,
            sent_at: None,
            ran_at: None,
            word: None,
            told_at: None,
            toast: false,
            ran: None,
            bare_since: None,
            trace: Trace::default(),
            offer: None,
            seen,
            place,
            cursor: CursorDamper::default(),
            mouse: MouseRequest::default(),
        };
        pane.look(colors);
        pane
    }

    /// Find out what runs here now, and where.
    fn look(&mut self, colors: &mut ProjectColors) {
        let pid = self.session.foreground_pid();
        let (program, cwd) = (procinfo::foreground_program(pid), self.session.cwd_of(pid));
        // What the user has run may have been `git init`, or an agent may have done that.
        // So look for the repository again once it is over, but not all the time: the
        // folder may be on a slow network.
        let now = Instant::now();
        let over = program.is_none() || matches!(self.state(), State::Resting | State::Done);
        if over && self.ran_at.take_if(|at| self.output.ended(*at, now, AT_PROMPT)).is_some() {
            self.seen.cwd = None;
        }
        let repository = |cwd: &Path| procinfo::git_root(pid, cwd);
        self.seen.goes_to(cwd, now, repository, colors);
        if self.seen.cwd.is_some() && self.seen.cwd != self.place {
            self.place = self.seen.cwd.clone();
        }
        self.seen.runs(program, || procinfo::name_of(pid));
        if self.seen.program.is_some() {
            self.bare_since = None;
        }
    }

    /// What the agent is up to.
    fn state(&self) -> State {
        self.agent.state
    }

    /// Read from its screen what the agent is doing, if that may have changed.
    fn read_agent(&mut self) {
        if self.output.last().is_none() || self.output.last() == self.read_at {
            return;
        }
        self.read_at = self.output.last();
        let screen = screen_lines(&*self.session.term.lock());
        self.busy = agent::is_busy(&screen);
        let activity = agent::activity(&screen);
        // Between two repaints there may be nothing. A line that comes and goes
        // would move all tabs below it.
        if !activity.is_empty() {
            self.activity = activity;
        }
        let question = agent::question(&screen);
        let same = |new: &Question| new.lines.first() == self.question.lines.first();
        let since = self.asks.filter(|_| question.as_ref().is_some_and(same));
        self.asks = question.is_some().then(|| since.unwrap_or_else(Instant::now));
        if let Some(question) = question {
            self.question = question;
        }
    }

    /// Find out what the agent is up to now. Returns whether the user should get
    /// a notification of it.
    fn follow_agent(&mut self, config: &Config, seen: bool) -> bool {
        let quiet = config.agents.quiet();
        let agent = procinfo::agent_of(self.session.foreground_pid(), &config.agents.names);
        let runs = agent.is_some();
        let now = Instant::now();
        self.listen(agent, seen, now);
        let before = self.state();
        if runs {
            if before == State::Idle {
                // What there was before is not its own.
                self.output.start();
                self.read_at = None;
            }
            self.read_agent();
        } else {
            self.activity.clear();
            self.asks = None;
        }
        let sent = self.sent_at.is_some_and(|at| now.duration_since(at) < STARTS_WITHIN);
        let output = self.output.facts(now, quiet, self.busy);
        // Something may go on turning or blinking next to a dialog.
        let stays = |since: Instant| self.question.dialog && now.duration_since(since) >= quiet;
        let asks = self.asks.is_some_and(|since| !output.writes || stays(since));
        let says = self.word.as_ref().map(|word| word.says);
        self.told_at = self.told_at.filter(|_| !seen);
        let enough = self.told_at.is_some_and(|at| now.duration_since(at) < TOLD_AGAIN);
        let facts = Facts { runs, sent, asks, seen, says, enough, ..output };
        let news = self.agent.update(&facts, |state| config.notifications.wants(state));
        if news {
            self.told_at = Some(now);
        }
        let state = self.state();
        if state != before {
            // Without being asked for anything, it had only paused.
            if state != State::Working {
                self.since = now;
            } else if !matches!(before, State::Done | State::Failed) || sent {
                self.working_since = now;
            }
            self.looked_at = false;
            if state == State::Resting {
                // It was the answer to a question, and there is nothing to do.
                self.sent_at = None;
            }
        }
        self.looked_at |= seen && state == State::NeedsInput;
        news
    }

    /// Take in what the program here has said about itself.
    fn listen(&mut self, agent: Option<String>, seen: bool, now: Instant) {
        let mut records = self.session.records.lock().unwrap();
        // An agent that has gone may not have said so. Another one in its place may
        // already have reported something, but not before this one was last seen.
        if let Some((_, at)) = self.ran.take_if(|(name, _)| agent.as_ref() != Some(name)) {
            records.ended(if agent.is_some() { at } else { now });
        }
        if seen {
            records.looked();
        }
        self.word = records.word();
        let known = agent.as_deref().and_then(Agent::of);
        let foreground = self.session.foreground_pid();
        let kin = |pid| procinfo::kin(pid, foreground);
        let id = self.session.recalls.lock().unwrap().of(known, now, kin);
        self.trace.saw(known, id, now);
        self.ran = agent.map(|name| (name, now));
    }

    /// What the program is doing: in its own words, or else as its screen says.
    fn activity(&self) -> &str {
        match &self.word {
            Some(word) if word.says == Says::Working && !word.text.is_empty() => &word.text,
            _ => &self.activity,
        }
    }

    /// What it needs the user for, in up to two lines.
    fn asks_for(&self, lang: Lang) -> Vec<String> {
        match &self.word {
            Some(word) if !word.text.is_empty() => vec![word.text.clone()],
            Some(Word { kind: Some(kind), .. }) if self.asks.is_none() => {
                vec![lang.blocked(*kind).into()]
            }
            _ if self.asks.is_none() && self.word.is_some() => Vec::new(),
            _ => self.question.lines.clone(),
        }
    }

    /// The terminal that is on the screen: the program's, or in copy mode the
    /// copy of it.
    fn shown(&self) -> &Screen {
        self.copy.as_ref().map_or(&*self.session.term, |copy| &copy.term)
    }

    /// A bare shell was in this pane's foreground at `at`, so whatever ran
    /// before it is gone, along with any claim it had on the title or mouse.
    fn shell_seen(&mut self, at: Instant) {
        self.osc_title.shell_seen(at);
        // It is also there for a moment between two commands. If one of its functions has
        // reported that it works, that goes on.
        if self.seen.program.is_none() {
            let since = *self.bare_since.get_or_insert(at);
            if let Some(until) = at.checked_sub(AT_PROMPT).filter(|until| *until >= since) {
                self.session.records.lock().unwrap().ended(until);
            }
        }
        if self.mouse.orphaned(at) {
            self.session.release_mouse();
            diag::log(format!("pane {}: turned off mouse reporting its program left on", self.id));
        }
    }

    /// What the user can go on with here. Not while a program runs, not before the shell
    /// is where the agent was, and not in one that would run something else.
    fn offered(&self) -> Option<&Offer> {
        let offer = self.offer.as_ref()?;
        let waits = self.bare_since.is_some_and(|since| since.elapsed() >= AT_PROMPT);
        let shell = self.seen.shell.as_deref().is_some_and(resume::may_type_into);
        let there = self.seen.cwd.as_ref() == Some(&offer.at.folder);
        (waits && self.seen.program.is_none() && shell && there).then_some(offer)
    }

    /// Whether what is offered here, or what runs here, will be something else in a moment
    /// without anybody doing anything.
    fn offer_due(&self) -> bool {
        self.trace.fades()
            || self.offer.is_some()
                && self.bare_since.is_some_and(|since| since.elapsed() < AT_PROMPT)
    }

    /// The user has typed something for the program here. `enter`: that was the
    /// Enter key, which sends what was typed before.
    fn typed(&mut self, enter: bool) {
        // A command would come after it, in the same line.
        self.offer = None;
        let now = Instant::now();
        self.output.stir(now);
        // One key can be the answer to a question. And what was sent to the shell
        // that has started the agent is nothing the agent was asked for.
        if enter {
            self.ran_at = Some(now);
        }
        let state = self.state();
        if state == State::NeedsInput || enter && state != State::Idle {
            self.sent_at = Some(now);
        }
    }

    /// Title of this pane: the OSC title if the running program set one,
    /// else the foreground program's name (htop, vim, ...), else the shell's
    /// live cwd basename.
    fn display_title(&self) -> String {
        let Seen { program, .. } = &self.seen;
        if let Some(title) = self.osc_title.get(program.is_some()) {
            return self.without_mark(title).to_string();
        }
        // Both are named by whoever made the file or the directory.
        program
            .clone()
            .or_else(|| {
                self.place.as_ref().map(|p| match p.file_name() {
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
    /// Where it is in the list. It stays there for as long as one of its panes is
    /// in that project, whichever has the focus.
    project: Project,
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
}

impl Tab {
    fn new(id: TabId, pane: Pane) -> Self {
        Self {
            id,
            project: pane.seen.project.clone(),
            layout: Layout::Leaf(pane.id),
            active_pane: pane.id,
            panes: vec![pane],
            recent_panes: Recent::default(),
            zoomed: false,
            arrangement: None,
            name: None,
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

    /// The state of the pane that needs the user the most.
    fn state(&self) -> State {
        self.panes.iter().map(Pane::state).max().unwrap_or(State::Idle)
    }

    /// Whether nothing hides that pane when the tab is on the screen.
    fn shows(&self, id: u64) -> bool {
        !self.zoomed || id == self.active_pane
    }

    /// The name the user gave it, or the title of the pane it is about.
    fn display_title(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.speaker().display_title())
    }

    /// The project that all of its panes have left for another one, if they have.
    fn new_project(&self) -> Option<&Project> {
        let left = self.panes.iter().all(|pane| pane.seen.project != self.project);
        // A shell that has not said yet where it is may well be where the tab is.
        left.then(|| &self.focused().seen.project).filter(|project| project.is_known())
    }

    /// The color of its project.
    fn color(&self) -> Hue {
        let pane = self.panes.iter().find(|pane| pane.seen.project == self.project);
        pane.unwrap_or(self.focused()).seen.color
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

/// The window. It knows whether what is on the screen is out of date: if it is
/// not, a frame only moves on what turns, which takes next to nothing.
struct Screenful {
    window: Arc<Window>,
    stale: Cell<bool>,
}

impl std::ops::Deref for Screenful {
    type Target = Window;

    fn deref(&self) -> &Window {
        &self.window
    }
}

impl Screenful {
    /// For a frame with something new in it.
    fn request_redraw(&self) {
        self.stale.set(true);
        self.window.request_redraw();
    }

    fn request_turn(&self) {
        self.window.request_redraw();
    }

    fn up_to_date(&self) {
        self.stale.set(false);
    }
}

struct WinState {
    window: Screenful,
    gfx: Gfx,
    config: Config,
    lang: Lang,
    palette: Palette,
    theme: Theme,
    project_colors: ProjectColors,
    /// What was around the terminals in the last frame: what it says, and what
    /// a click on it does.
    words: Option<view::Words>,
    picture: Picture,
    search: Option<SearchState>,
    switcher: Option<SwitcherState>,
    pending_close: Option<CloseConfirmation>,
    prefix: Prefix,
    renaming: Option<Renaming>,
    /// The panes show their numbers until then.
    numbers_until: Option<Instant>,
    /// The list of keys is open, and scrolled down by that many rows.
    key_list: Option<usize>,
    /// About updates. None if this yagura does not update itself.
    corner: Option<Corner>,
    /// Yagura ends to start again.
    restarts: bool,
    /// Writes down what is open, for the next time.
    keeper: Keeper,
    /// Knows how large the window is and where.
    follower: Follower,
    /// What was open when the user closed the window. After that, the shells end one by
    /// one.
    parting: Option<restore::Open>,
    /// The last shell has ended without the user having anything to do with it.
    died: bool,
    /// When the user last typed or pasted something.
    typed_at: Option<Instant>,
    /// Whether the input method may take keys, as last told to the window.
    ime_allowed: bool,
    config_watcher: Option<ConfigWatcher>,
    /// What is wrong with the settings file, until it is fixed or dismissed.
    notice: Vec<Message>,
    /// In the order of the list, see `order`.
    tabs: Vec<Tab>,
    active: usize,
    /// The tabs that were selected before it.
    recent_tabs: Recent,
    /// Id source for both tabs and panes.
    next_id: u64,
    focused: bool,
    sidebar_on: bool,
    /// How wide the user has dragged it, in physical pixels.
    sidebar_px: Option<f32>,
    scroll: sidebar::Scroll,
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
    /// What the user drags with the mouse.
    drag: Option<Drag>,
    /// What the mouse is on, if that shows.
    hovered: Option<Hit>,
    links: Links,
    toasts: Toasts,
    /// When to look whether yagura is in front, after a click on a notification.
    front_at: Option<Instant>,
    last_ime_pos: Option<Rect>,
    frames: u32,
    frame_accum_ms: f32,
    frame_max_ms: f32,
    skipped: u32,
    wakeups: u32,
    stats_since: Instant,
}

impl WinState {
    /// The pixel area that the panes of a tab divide among themselves.
    fn content_rect(&self) -> Rect {
        self.frames().layout(self.areas().main)
    }

    /// Grid size of a pane's part of that, for PTY sizing.
    fn dims_of(&self, part: Rect) -> (usize, usize) {
        let text = self.frames().text(part);
        let cols = ((text.w / self.gfx.cell_w) as usize).max(2);
        let rows = ((text.h / self.gfx.cell_h) as usize).max(2);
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
                    pane.output.stir(Instant::now());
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

    /// The part of the focused pane in the active tab.
    fn active_part(&self) -> Rect {
        let want = self.tabs[self.active].active_pane;
        let (parts, _) = self.active_layout();
        let part = parts.into_iter().find(|(id, _)| *id == want).map(|(_, part)| part);
        part.unwrap_or_else(|| self.content_rect())
    }

    /// Where the text of the focused pane is.
    fn active_text(&self) -> Rect {
        self.frames().text(self.active_part())
    }

    /// The pane under a window pixel position, in the active tab, and where its
    /// text is. The position may be on the frame.
    fn pane_at(&self, x: f64, y: f64) -> Option<(u64, Rect)> {
        // What is over it is not the program's either.
        if self.picture.hit(x, y).is_some_and(Hit::is_in_front) {
            return None;
        }
        let (parts, _) = self.active_layout();
        let (id, part) = parts.into_iter().find(|(_, part)| part.contains(x, y))?;
        Some((id, self.frames().text(part)))
    }

    /// Cell under a window pixel position, clamped to a pane's grid.
    fn cell_in(&self, text: Rect, x: f64, y: f64) -> (usize, usize) {
        let cols = ((text.w / self.gfx.cell_w) as usize).max(2);
        let rows = ((text.h / self.gfx.cell_h) as usize).max(2);
        let col = (((x - text.x as f64) / self.gfx.cell_w as f64).max(0.0) as usize).min(cols - 1);
        let row = (((y - text.y as f64) / self.gfx.cell_h as f64).max(0.0) as usize).min(rows - 1);
        (col, row)
    }

    /// A pane of the active tab, and where its text is.
    fn pane_with_text(&self, id: u64) -> Option<(&Pane, Rect)> {
        let (parts, _) = self.active_layout();
        let part = parts.into_iter().find(|(i, _)| *i == id)?.1;
        Some((self.tabs[self.active].pane(id)?, self.frames().text(part)))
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
        // The frame is not the program's.
        let Some((pane_id, rect)) = self.pane_at(x, y).filter(|(_, text)| text.contains(x, y)) else {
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
        if let Some((Pane { session, .. }, rect)) = self.pane_with_text(cap.pane) {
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
                Some((id, text)) if text.contains(x, y) => (id, 3),
                _ => return,
            },
        };
        let Some((pane, rect)) = self.pane_with_text(pane_id) else {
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

    /// The split divider under a window pixel position: the space between two
    /// frames.
    fn divider_at(&self, x: f64, y: f64) -> Option<pane::Divider> {
        let frames = self.frames();
        let (_, dividers) = self.active_layout();
        dividers.into_iter().find(|divider| frames.grip(divider.rect).contains(x, y))
    }

    fn set_cursor(&mut self, icon: CursorIcon) {
        if icon != self.cursor_icon {
            self.cursor_icon = icon;
            self.window.set_cursor(icon);
        }
    }

    /// Whether a window pixel position is on the edge of the sidebar.
    fn on_sidebar_edge(&self, x: f64) -> bool {
        self.sidebar_on && (x - self.sidebar_w() as f64).abs() <= 5.0 * self.gfx.scale() as f64
    }

    /// Re-derive every pane's agent state and title. Throttled to avoid hammering
    /// proc syscalls during output bursts. Returns whether it was time to.
    fn evaluate_states(&mut self, force: bool) -> bool {
        if !force && self.last_eval.elapsed() < Duration::from_millis(250) {
            return false;
        }
        self.last_eval = Instant::now();
        for i in 0..self.tabs.len() {
            let tab = &mut self.tabs[i];
            let on_screen = i == self.active && self.focused;
            let seen: Vec<bool> =
                tab.panes.iter().map(|pane| on_screen && tab.shows(pane.id)).collect();
            for (pane, seen) in tab.panes.iter_mut().zip(seen) {
                pane.look(&mut self.project_colors);
                if let Some(at) = pane.session.shell_seen() {
                    pane.shell_seen(at);
                }
                if pane.follow_agent(&self.config, seen) {
                    let title = tab.name.clone().unwrap_or_else(|| pane.display_title());
                    let text = match pane.state() {
                        State::NeedsInput => self.lang.waiting(&title),
                        State::Failed => self.lang.failed(&title),
                        _ => self.lang.done(&title),
                    };
                    let sound = self.config.notifications.sound;
                    self.toasts.show(Toast { pane: pane.id, text, sound });
                    pane.toast = true;
                }
                if seen && std::mem::take(&mut pane.toast) {
                    self.toasts.clear(pane.id);
                }
            }
        }
        self.follow_conversations();
        self.follow_projects();
        self.update_dock_badge();
        true
    }

    /// Notice where agents run: a conversation that is offered in the same folder may no
    /// longer be the latest one there.
    fn follow_conversations(&mut self) {
        if self.tabs.iter().flat_map(|tab| &tab.panes).all(|pane| pane.offer.is_none()) {
            return;
        }
        let panes = self.tabs.iter().flat_map(|tab| &tab.panes);
        let runs = |pane: &Pane| {
            let place = Place { folder: pane.place.clone()?, fs: pane.profile.fs() };
            Some((pane.trace.agent()?, pane.trace.id().cloned(), place))
        };
        let running: Vec<(Agent, Option<Id>, Place)> = panes.filter_map(runs).collect();
        let panes = self.tabs.iter_mut().flat_map(|tab| &mut tab.panes);
        for offer in panes.filter_map(|pane| pane.offer.as_mut()) {
            running.iter().for_each(|(agent, id, at)| offer.saw(*agent, id.as_ref(), at));
        }
    }

    /// Go on with the conversation that was in a pane: type the command for it.
    fn resume(&mut self, id: u64) {
        let pane = self.tabs.iter_mut().flat_map(|tab| &mut tab.panes).find(|pane| pane.id == id);
        let Some(pane) = pane else { return };
        // Everything may have changed since it was drawn.
        pane.look(&mut self.project_colors);
        let Some(command) = pane.offered().map(Offer::command) else { return };
        pane.copy = None;
        pane.session.term.lock().selection = None;
        pane.session.scroll_to_bottom();
        pane.session.write(format!("{command}\r").into_bytes());
        pane.typed(true);
        self.sync_ime();
        self.window.request_redraw();
    }

    /// The window title follows the program in the foreground, which can change
    /// without any OSC title event (e.g. launching htop).
    fn update_window_title(&mut self) {
        let title = self.tabs[self.active].display_title();
        if title != self.last_window_title {
            self.last_window_title = title;
            self.window.set_title(&self.last_window_title);
        }
    }

    /// Put the number of panes that want the user to come onto the Dock icon.
    fn update_dock_badge(&mut self) {
        let count = self
            .tabs
            .iter()
            .flat_map(|t| t.panes.iter())
            .filter(|p| p.state().calls())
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
        let here = &self.tabs[self.active];
        // The user is there, but it was too early to look at the states again.
        let news = |p: &Pane| matches!(p.state(), State::Done | State::Failed);
        let noticed = |p: &Pane| news(p) && here.shows(p.id);
        if self.focused && here.panes.iter().any(noticed) {
            return true;
        }
        let mut panes = self.tabs.iter().flat_map(|t| t.panes.iter());
        panes.any(|p| {
            matches!(p.state(), State::Resting | State::Working | State::NeedsInput)
                || p.seen.elsewhere.is_some()
                || p.agent.owed
                || p.offer_due()
                || p.output.last().is_some_and(|at| at.elapsed() < SETTLE)
        }) || self.tabs.iter().any(|t| t.new_project().is_some())
    }

    /// When the time next to a tab with a finished agent changes. Nothing else
    /// wakes yagura up for it, as `needs_ticks` does for the others.
    fn minute_due(&self) -> Option<Instant> {
        let done = self.tabs.iter().flat_map(|tab| &tab.panes).filter_map(|pane| {
            matches!(pane.state(), State::Done | State::Failed).then_some(pane.since)
        });
        done.map(|since| since + Duration::from_secs(60 * (since.elapsed().as_secs() / 60 + 1))).min()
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
            .and_then(|pane| pane.session.cwd_of(pane.session.foreground_pid()));
        self.start_session(proxy, pane_id, rect, profile, cwd)
    }

    fn start_session(
        &self,
        proxy: &EventLoopProxy<UserEvent>,
        pane_id: u64,
        rect: Rect,
        profile: &Profile,
        cwd: Option<PathBuf>,
    ) -> error::Result<TermSession> {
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
            self.config.startup.restore && self.config.agents.resume != "off",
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

    /// Open the list of tabs, with only those in it that match `query`.
    fn find_tab(&mut self, query: &str) {
        let mut switcher = SwitcherState::new(SwitcherMode::Tabs);
        switcher.query = query.into();
        self.switcher = Some(switcher);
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
        self.settle();
        let tab_id = self.next_id;
        let pane_id = self.next_id + 1;
        self.next_id += 2;
        match self.spawn_session(proxy, pane_id, self.content_rect(), &profile) {
            Ok(session) => {
                let pane = Pane::new(pane_id, session, profile, &mut self.project_colors);
                self.add_tab(Tab::new(tab_id, pane));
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

    /// What there is to bring back the next time, if nothing changes.
    fn open_now(&self) -> restore::Open {
        let resumes = self.config.agents.resume != "off";
        // One that nobody has gone on with yet is there the next time as well.
        let agent = |pane: &Pane| match (pane.trace.agent(), &pane.offer) {
            _ if !resumes => (None, None),
            (None, Some(offer)) => (Some(offer.agent), offer.id.clone()),
            (agent, _) => (agent, pane.trace.id().cloned()),
        };
        let tabs = self.tabs.iter().map(|tab| {
            let leaves = tab.layout.leaves();
            let panes = leaves.iter().filter_map(|id| tab.pane(*id)).map(|pane| {
                let (folder, shell) = (pane.place.clone(), pane.profile.mark());
                let (agent, conversation) = agent(pane);
                restore::Pane { folder, shell, agent, conversation }
            });
            restore::Tab {
                name: tab.name.clone(),
                project: tab.project.is_known().then(|| tab.project.root.clone()),
                layout: tab.layout.clone().with_panes((0..leaves.len() as u64).collect()),
                focus: leaves.iter().position(|id| *id == tab.active_pane).unwrap_or(0),
                panes: panes.collect(),
            }
        });
        // A width in the settings is the one for the next time.
        let dragged = self.sidebar_px.filter(|_| self.config.ui.sidebar_width.is_none());
        restore::Open {
            window: Some(self.follower.bounds()),
            sidebar: dragged.map(|_| self.sidebar_w() / self.gfx.scale()),
            tabs: tabs.collect(),
            active: self.active,
        }
    }

    /// The same, right before it is gone.
    fn open_at_last(&mut self) -> restore::Open {
        self.follower.finish(&self.window);
        self.open_now()
    }

    /// Open what was open the last time. Only shells are started, whatever ran there.
    fn bring_back(&mut self, proxy: &EventLoopProxy<UserEvent>, mut open: restore::Open) {
        let begin = Instant::now();
        // One that is no longer in the list. A folder may mean something else to another
        // shell, so that starts in its home.
        let is_gone = |pane: &restore::Pane| {
            pane.shell.as_ref().is_some_and(|mark| shell::marked(mark).is_none())
        };
        let shell_of = |pane: &restore::Pane| {
            let same = pane.shell.as_ref().and_then(shell::marked);
            same.unwrap_or_else(shell::default_profile)
        };
        for tab in &mut open.tabs {
            tab.project.take_if(|_| tab.panes.first().is_some_and(is_gone));
            for pane in tab.panes.iter_mut().filter(|pane| is_gone(pane)) {
                (pane.folder, pane.agent, pane.conversation) = (None, None, None);
            }
        }
        let on_host = |pane: &restore::Pane| shell_of(pane).fs() == shell::Fs::Host;
        let gone =
            open.leave_gone_folders(std::env::home_dir().as_deref(), on_host, restore::there);
        if gone > 0 {
            // It takes some of the room for the panes.
            self.notice.push(Message::FoldersGone(gone));
        }

        if self.config.agents.resume == "off" {
            open.tabs.iter_mut().flat_map(|tab| &mut tab.panes).for_each(|pane| pane.agent = None);
        }
        let mut offers = resume::offers(&open, |pane| shell_of(pane).fs()).into_iter();

        let area = self.content_rect();
        let count = open.tabs.iter().map(|tab| tab.panes.len()).sum::<usize>();
        let mut started = 0;
        let mut selected = None;
        for (index, tab) in open.tabs.into_iter().enumerate() {
            let tab_id = self.next_id;
            self.next_id += 1 + tab.panes.len() as u64;
            let ids: Vec<u64> = (tab_id + 1..self.next_id).collect();
            let mut layout = tab.layout.with_panes(ids.clone());
            let (parts, _) = layout.pane_rects(area);
            let fs = tab.panes.first().map_or(shell::Fs::Host, |pane| shell_of(pane).fs());
            let project = match tab.project {
                Some(root) => Project { root, fs },
                None => Project::unknown(fs),
            };
            let mut panes = Vec::new();
            for ((id, part), pane) in parts.into_iter().zip(tab.panes) {
                let offer = offers.next().flatten();
                let (profile, folder) = (shell_of(&pane), pane.folder);
                match self.start_session(proxy, id, part, &profile, folder.clone()) {
                    Ok(session) => {
                        let colors = &mut self.project_colors;
                        let mut pane =
                            Pane::brought_back(&project, folder, id, session, profile, colors);
                        pane.offer = offer;
                        panes.push(pane);
                    }
                    Err(err) => {
                        diag::log(format!(
                            "failed to bring back a pane running {}: {}",
                            profile.name,
                            error::chain(&*err)
                        ));
                        layout.remove(id);
                    }
                }
            }
            started += panes.len();
            let Some(first) = panes.first().map(|pane| pane.id) else { continue };
            let focus = ids.get(tab.focus).filter(|id| panes.iter().any(|pane| pane.id == **id));
            if index == open.active {
                selected = Some(tab_id);
            }
            // That is where it was.
            let at = order::place_of_new(&self.projects(), &&project);
            let tab = Tab {
                id: tab_id,
                project,
                layout,
                active_pane: focus.copied().unwrap_or(first),
                panes,
                recent_panes: Recent::default(),
                zoomed: false,
                arrangement: None,
                name: tab.name,
            };
            self.tabs.insert(at, tab);
        }
        self.active = self.tabs.iter().position(|tab| Some(tab.id) == selected).unwrap_or(0);
        if started < count {
            self.resize_sessions();
        }
        diag::log(format!(
            "restore: {} tabs, {started} of {count} panes, {gone} folders gone, {} ms",
            self.tabs.len(),
            begin.elapsed().as_millis(),
        ));
    }

    /// Split the focused pane of the active tab; the new pane gets focus.
    fn split_active(&mut self, dir: SplitDir, proxy: &EventLoopProxy<UserEvent>) {
        self.unzoom();
        // Don't create panes too small to be useful.
        let rect = self.active_part();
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
                let pane = Pane::new(pane_id, session, profile, &mut self.project_colors);
                let tab = &mut self.tabs[self.active];
                tab.layout.split(tab.active_pane, pane_id, dir);
                tab.panes.push(pane);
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
    fn focus_direction(&mut self, toward: Toward) {
        let (dx, dy) = match toward {
            Toward::Left => (-1, 0),
            Toward::Right => (1, 0),
            Toward::Up => (0, -1),
            Toward::Down => (0, 1),
        };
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

    /// What the panes of a tab share.
    fn room(&self) -> Room {
        Room {
            area: self.content_rect(),
            cell: (self.gfx.cell_w, self.gfx.cell_h),
            extra: self.frames().extra(),
        }
    }

    /// Change where the panes of the active tab are. Like tmux, this ends the
    /// zoom first.
    fn change_layout(&mut self, change: impl FnOnce(&mut Tab, &Room)) {
        let room = self.room();
        let tab = &mut self.tabs[self.active];
        tab.zoomed = false;
        change(tab, &room);
        self.panes_moved();
    }

    fn panes_moved(&mut self) {
        // The line that is dragged may be another one now, or none.
        self.resizing_split = None;
        self.hovered = None;
        self.resize_sessions();
        self.after_pane_focus();
    }

    /// A new tab starts in the directory of the pane that has the focus. So that
    /// one counts as being there too, or else it would come after the new one.
    fn settle(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let pane = tab.focused_mut();
        pane.look(&mut self.project_colors);
        if let Some((_, _, from)) = &mut pane.seen.elsewhere {
            *from = Instant::now();
            pane.look(&mut self.project_colors);
            self.follow_projects();
        }
    }

    /// Put a new tab where it belongs, and select it.
    fn add_tab(&mut self, tab: Tab) {
        // What the list goes back to does not have this one.
        self.abandon_drag();
        let at = order::place_of_new(&self.projects(), &&tab.project);
        self.insert_tab(at, tab);
    }

    fn insert_tab(&mut self, at: usize, tab: Tab) {
        if !self.tabs.is_empty() && at <= self.active {
            self.active += 1;
        }
        self.tabs.insert(at, tab);
        self.picture.forget_tabs();
        self.select_tab(at);
    }

    /// Move a pane of the active tab to a new one, in that place of the list if it
    /// may be there. Returns whether there was such a pane, and another one.
    fn break_pane(&mut self, id: u64, place: Option<usize>) -> bool {
        let Some(pane) = self.tabs[self.active].take_pane(id) else {
            return false;
        };
        self.next_id += 1;
        let tab = Tab::new(self.next_id - 1, pane);
        match place.filter(|&at| order::belongs(&self.projects(), at, &&tab.project)) {
            Some(at) => self.insert_tab(at, tab),
            None => self.add_tab(tab),
        }
        self.panes_moved();
        true
    }

    /// Stop waiting for a key after the prefix, or for the number of a pane.
    fn stop_waiting(&mut self) {
        let numbers = self.numbers_until.take().is_some();
        let corner = self.corner.as_mut().is_some_and(Corner::stop_waiting);
        if self.prefix.cancel() || numbers || corner {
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
            && !self.corner_waits()
            && self.key_list.is_none()
            && (typing || !self.copying());
        if allowed != self.ime_allowed {
            self.ime_allowed = allowed;
            self.window.set_ime_allowed(allowed);
        }
    }

    /// Something is open that takes the keys, or a word is being composed.
    fn keys_are_taken(&self) -> bool {
        self.pending_close.is_some()
            || self.renaming.is_some()
            || self.key_list.is_some()
            || self.numbers_until.is_some()
            || self.corner_waits()
            || self.switcher.is_some()
            || self.search.is_some()
            || self.preedit.is_some()
    }

    /// Whether the keys are for the frame about updates.
    fn corner_waits(&self) -> bool {
        self.corner.as_ref().is_some_and(Corner::waits_for_key)
    }

    /// Does what the user has chosen in that frame. Returns whether yagura should end.
    fn do_deed(&mut self, deed: Deed) -> bool {
        self.window.request_redraw();
        let Some(Corner { updates, .. }) = &self.corner else { return false };
        match deed {
            Deed::Use => updates.answer(true),
            Deed::DoNotUse => updates.answer(false),
            Deed::ShowChanges(version) | Deed::Get(version) => update::open_page(Some(version)),
            Deed::GetLatest => update::open_page(None),
            Deed::Hide(version) => updates.hide(version),
            Deed::TryAgain => updates.look_now(),
            Deed::Choose | Deed::Close => {}
            Deed::Restart => return close_window_guarded(self, CloseTarget::Restart),
        }
        false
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
            let last = self.picture.rows.last_top;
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
        self.update_window_title();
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
        self.unaim();
        self.update_dock_badge();
        self.resize_sessions();
        self.last_ime_pos = None;
        if tab_index == self.active {
            self.update_window_title();
        }
        self.window.request_redraw();
        false
    }

    /// Removes a tab. Returns true when no tabs remain (app should exit).
    fn close_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return self.tabs.is_empty();
        }
        let next = order::place_after_close(&self.projects(), index);
        let tab = self.tabs.remove(index);
        self.picture.forget_tabs();
        for pane in &tab.panes {
            pane.session.shutdown();
        }
        self.update_dock_badge();
        // Tab indices cached in the switcher are stale now; just dismiss it.
        self.switcher = None;
        self.renaming.take_if(|renaming| renaming.tab == tab.id);
        self.recent_tabs.forget(tab.id);
        if self.tabs.is_empty() {
            return true;
        }
        if index < self.active {
            self.active -= 1;
        } else if index == self.active {
            self.active = next;
        }
        self.recent_tabs.forget(self.tabs[self.active].id);
        self.unaim();
        self.update_window_title();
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
            CloseTarget::Window | CloseTarget::Restart => {
                self.restarts = matches!(target, CloseTarget::Restart);
                self.parting = Some(self.open_at_last());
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
            self.update_window_title();
            self.window.request_redraw();
        }
    }

    /// Select the tab that many places further down the list, around the end.
    fn step_tab(&mut self, delta: isize) {
        let n = self.tabs.len() as isize;
        self.select_tab((self.active as isize + delta).rem_euclid(n) as usize);
    }

    /// Go to the next tab that waits for the user or is done, and to the pane in it.
    fn go_to_next_waiting(&mut self) {
        let count = self.tabs.len();
        let next = (1..=count)
            .map(|step| (self.active + step) % count)
            .find(|&index| self.tabs[index].state().calls());
        let Some(index) = next else { return };
        let state = self.tabs[index].state();
        let pane = self.tabs[index].panes.iter().find(|pane| pane.state() == state);
        if let Some(id) = pane.map(|pane| pane.id) {
            self.select_tab(index);
            self.focus_pane(id);
        }
    }

    /// Whatever the user is in the middle of ends without an effect.
    fn put_aside(&mut self) {
        self.pending_close = None;
        self.renaming = None;
        self.key_list = None;
        self.stop_waiting();
        self.search = None;
        self.switcher = None;
        self.dragging = false;
        self.abandon_drag();
        self.resizing_sidebar = false;
        self.resizing_split = None;
        self.preedit = None;
        self.set_cursor(CursorIcon::Default);
    }

    /// The user has clicked on a notification: come to the front, and go to the pane that
    /// it was about, if there still is one.
    ///
    /// What they were in the middle of when they left does not count any more. Above all a
    /// question whether to close something: Enter would answer that one, and not the agent
    /// they have come for.
    fn clicked(&mut self, click: Click) {
        let tab = click.pane.and_then(|id| Some((self.pane_tab_index(id)?, id)));
        if let Some((tab, pane)) = tab {
            self.put_aside();
            self.select_tab(tab);
            self.focus_pane(pane);
            self.sync_ime();
        }
        // macOS itself brings the app to the front, too. With two yaguras, that can be the
        // other one, and only after this one.
        self.front_at = cfg!(target_os = "macos").then(|| Instant::now() + toast::IN_FRONT);
        // A window that is minimized does not take the focus.
        self.window.set_minimized(false);
        self.window.focus_window();
        #[cfg(not(any(windows, target_os = "macos")))]
        if let Some(token) = &click.token {
            wayland::activate(&self.window, token);
        }
        self.window.request_redraw();
    }

    /// Puts the tabs at the top if they are in the sidebar, and the other way round.
    fn switch_list(&mut self) {
        self.sidebar_on = !self.sidebar_on;
        // What the mouse was on is somewhere else now.
        self.hovered = None;
        self.set_cursor(CursorIcon::Default);
        self.resize_sessions();
        self.window.request_redraw();
    }

    /// The projects of the tabs, for `order`.
    fn projects(&self) -> Vec<&Project> {
        self.tabs.iter().map(|tab| &tab.project).collect()
    }

    /// Put the tabs in another order, given as the places they have now. The same
    /// one stays selected.
    fn reorder(&mut self, order: &[usize]) {
        self.active = order.iter().position(|&i| i == self.active).unwrap_or(0);
        let mut tabs: Vec<Option<Tab>> = self.tabs.drain(..).map(Some).collect();
        self.tabs = order.iter().filter_map(|&i| tabs[i].take()).collect();
        self.picture.forget_tabs();
        self.window.request_redraw();
    }

    /// Move the tabs whose shells have gone to another project.
    fn follow_projects(&mut self) {
        // Nothing moves under the user's hands: not in the list of tabs, nor what
        // is being dragged.
        if self.switcher.is_some() || self.holding() {
            return;
        }
        while let Some(from) = self.tabs.iter().position(|tab| tab.new_project().is_some()) {
            let project = self.tabs[from].new_project().cloned().expect("it was just there");
            let to = order::place_after_change(&self.projects(), from, &&project);
            self.tabs[from].project = project;
            let mut order: Vec<usize> = (0..self.tabs.len()).collect();
            order.remove(from);
            order.insert(to, from);
            self.reorder(&order);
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
                    let tab = &self.tabs[i];
                    haystacks.push(format!(
                        "{} {} {}",
                        tab.project.name(),
                        tab.search_text(),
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
        let before = self.gfx.scale();
        self.sidebar_px = self.sidebar_px.map(|w| w * scale / before);
        self.gfx.set_font(&self.config.font.family, self.config.font.size, scale);
        self.unaim();
        self.resize_sessions();
        self.window.request_redraw();
    }

    /// Nobody sees a config change in a window that cannot be seen itself, and
    /// what turns only does so for a user who is there: it takes a frame each time.
    fn set_visible(&mut self, visible: bool) {
        self.gfx.set_turning(visible && self.focused);
        if let Some(watcher) = &self.config_watcher {
            watcher.set_visible(visible);
        }
    }

    /// Take in what the settings file holds after a change.
    fn config_changed(&mut self, loaded: Loaded) {
        // The list may be somewhere else, and the panes smaller or larger.
        self.picture.forget_tabs();
        self.unaim();
        self.notice.retain(|message| matches!(message, Message::FoldersGone(_)));
        self.notice.splice(..0, loaded.problems);
        self.keeper.set(loaded.config.as_ref().map(|config| config.startup.restore));
        if let Some(corner) = &self.corner {
            corner.updates.set(update_setting(loaded.config.as_ref()));
        }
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
        self.theme = Theme::new(&self.palette);
        let scale = self.window.scale_factor() as f32;
        // A width in the file, or one that is no longer there, counts for more
        // than what the user has dragged it to.
        if config.ui.sidebar_width.is_some() || self.config.ui.sidebar_width.is_some() {
            self.sidebar_px = None;
        }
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
        self.sidebar_on = config.ui.tab_list == "sidebar";
        if config.agents.resume == "off" {
            self.tabs.iter_mut().flat_map(|tab| &mut tab.panes).for_each(|pane| pane.offer = None);
        }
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
    /// The user does not want back what was open the last time.
    afresh: bool,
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
    // That of the terminal in which yagura was started. It is not for the programs in here.
    // SAFETY: there is no other thread yet.
    unsafe { std::env::remove_var(recall::VARIABLE) };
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
    let afresh = std::env::args_os().skip(1).any(|arg| arg == "--new");
    event_loop.run_app(&mut App { proxy, win: None, afresh })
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

/// What the settings file says about updates. None: it cannot be read, or there is a
/// mistake in it.
fn update_setting(config: Option<&Config>) -> Setting {
    match config {
        None => Setting::Unreadable,
        Some(config) => config.updates.mode.map_or(Setting::Open, Setting::Mode),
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

/// The lines on the program's screen, wherever the user has scrolled to. One that
/// was too long for the pane is put together again.
fn screen_lines<T>(term: &Term<T>) -> Vec<String> {
    let grid = term.grid();
    let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN;
    let mut lines = Vec::with_capacity(grid.screen_lines());
    let mut goes_on = false;
    for row in 0..grid.screen_lines() {
        if !goes_on {
            lines.push(String::new());
        }
        let cells = (0..grid.columns()).map(|col| &grid[Line(row as i32)][Column(col)]);
        let shown = cells.filter(|cell| !cell.flags.intersects(spacer)).map(|cell| cell.c);
        lines.last_mut().expect("one was pushed for the first row").extend(shown);
        let last = &grid[Line(row as i32)][grid.last_column()];
        goes_on = last.flags.contains(Flags::WRAPLINE);
    }
    lines
}

/// What is in a pane, for the text in `rect`. The cursor and what was found have
/// the color of the project.
fn build_pane_view(
    pane: &mut Pane,
    rect: Rect,
    active: bool,
    palette: &Palette,
    tint: &Tint,
    search_match: Option<Match>,
) -> PaneView {
    let damper = &mut pane.cursor;
    let term = pane.copy.as_ref().map_or(&*pane.session.term, |copy| &copy.term);
    let (cursor_color, cursor_ink): (Rgb, Rgb) = match palette.cursor {
        Some(color) => (color, palette.bg),
        None => (tint.color, tint.ink),
    };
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
            fg = cursor_ink;
        }

        let selected = selection.is_some_and(|range| range.contains(indexed.point));
        if selected {
            bg = palette.selection_bg;
        }
        // In copy mode a selection often starts at a match, and has to be seen.
        if !(selected && copying)
            && search_match.as_ref().is_some_and(|m| m.contains(&indexed.point))
        {
            bg = tint.color;
            fg = tint.ink;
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
            bg = cursor_color;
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
        underlines: Vec::new(),
        cursor: cursor.map(|at| (at, cursor_color)),
    }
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
    ws.tabs[ws.active].focused_mut().typed(false);
    ws.typed_at = Some(Instant::now());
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
        Action::FindTab => ws.find_tab(""),
        Action::RenameTab => {
            let tab = &ws.tabs[ws.active];
            ws.renaming = Some(Renaming { tab: tab.id, text: ws.name_in_list(tab) });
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
        Action::BreakPane => {
            ws.break_pane(ws.tabs[ws.active].active_pane, None);
        }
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
        Action::Resume => ws.resume(ws.tabs[ws.active].active_pane),
        Action::Updates => {
            if let Some(corner) = &mut ws.corner {
                corner.open_for_keys(Instant::now());
            }
        }
    }
    ws.sync_ime();
    ws.window.request_redraw();
    false
}

/// The same for a key that works without the prefix.
fn do_shortcut(ws: &mut WinState, shortcut: Shortcut, proxy: &EventLoopProxy<UserEvent>) -> bool {
    match shortcut {
        Shortcut::NewTab => ws.new_tab(proxy, shell::default_profile()),
        Shortcut::PickShell => ws.pick_shell(proxy),
        Shortcut::ClosePane => return close_pane_guarded(ws),
        Shortcut::NextTab => ws.step_tab(1),
        Shortcut::PreviousTab => ws.step_tab(-1),
        Shortcut::GoToTab(index) => ws.select_tab(index),
        Shortcut::NextWaiting => ws.go_to_next_waiting(),
        Shortcut::FindTab => {
            if ws.switcher.is_some() {
                ws.switcher = None;
                ws.window.request_redraw();
            } else {
                ws.find_tab("");
            }
        }
        Shortcut::SwitchList => ws.switch_list(),
        Shortcut::Split(dir) => ws.split_active(dir, proxy),
        Shortcut::NextPane => ws.cycle_pane(1),
        Shortcut::PreviousPane => ws.cycle_pane(-1),
        Shortcut::Focus(toward) => ws.focus_direction(toward),
        Shortcut::Search => ws.toggle_search(),
        Shortcut::Copy => copy_selection(ws),
        Shortcut::Paste => paste(ws),
    }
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

/// A key press while the panes show their numbers, the list of keys is open, a tab is
/// renamed or the user answers about updates. Returns whether it is dealt with.
fn popup_press(ws: &mut WinState, event: &KeyEvent, event_loop: &ActiveEventLoop) -> bool {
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
        let page = ws.picture.rows.visible as isize;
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
    } else if let Some(corner) = ws.corner.as_mut().filter(|corner| corner.waits_for_key()) {
        ws.window.request_redraw();
        if let Some(deed) = corner.press(&press)
            && ws.do_deed(deed)
        {
            event_loop.exit();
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
    let enter = bytes == b"\r";
    session.write(bytes);
    ws.tabs[ws.active].focused_mut().typed(enter);
    ws.typed_at = Some(Instant::now());
    ws.window.request_redraw();
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.win.is_some() {
            return;
        }
        let mut notice = Vec::new();
        let mut config = None;
        let mut updates = Setting::Open;
        let mut restore = Some(StartupCfg::default().restore);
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
            updates = update_setting(loaded.config.as_ref());
            restore = loaded.config.as_ref().map(|config| config.startup.restore);
            config = loaded.config;
            watch_config(watch, path, told, self.proxy.clone())
        });
        let config = config.unwrap_or_else(|| {
            let config = Config::default();
            shell::init(&config.shell, config.wsl.distro.as_deref());
            config
        });
        let palette = config.palette();

        let (keeper, open) = Keeper::start(restore, self.afresh);
        let last = open.as_ref().and_then(|open| open.window);
        let bounds = last.unwrap_or(Bounds::new(view::WINDOW)).for_screens(event_loop);
        let attrs = bounds.apply(Window::default_attributes().with_title("yagura"));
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
                Icon::from_resource(1, Some(winit::dpi::PhysicalSize::new(px, px))).ok()
            };
            attrs.with_window_icon(icon(16.0)).with_taskbar_icon(icon(32.0))
        };
        // As linux/yagura.desktop is called, which has the icon for this window. With X11,
        // that is its name anyway. This sets it for both.
        #[cfg(not(any(windows, target_os = "macos")))]
        let attrs = {
            use winit::platform::wayland::WindowAttributesExtWayland;
            attrs.with_name("yagura", "yagura")
        };
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        bounds.settle(&window, event_loop);
        window.set_ime_allowed(true);

        let gfx = gfx::block_on(Gfx::new(
            window.clone(),
            event_loop,
            &config.font.family,
            config.font.size,
        ))
        .unwrap_or_else(|err| panic!("gfx init: {}", error::chain(&*err)));
        let sidebar_on = config.ui.tab_list == "sidebar";
        let lang = Lang::new(&config.ui.language, gfx.os_locale());
        #[cfg(target_os = "macos")]
        translate_menu(lang);
        let prefix = Prefix::new(config.keys.prefix);
        let proxy = self.proxy.clone();
        let mut ws = WinState {
            window: Screenful { window, stale: Cell::new(true) },
            gfx,
            config,
            lang,
            theme: Theme::new(&palette),
            palette,
            project_colors: ProjectColors::load(),
            words: None,
            picture: Picture::default(),
            search: None,
            switcher: None,
            pending_close: None,
            prefix,
            renaming: None,
            numbers_until: None,
            key_list: None,
            corner: None,
            restarts: false,
            keeper,
            follower: Follower::new(bounds),
            parting: None,
            died: false,
            typed_at: None,
            ime_allowed: true,
            config_watcher,
            notice,
            tabs: Vec::new(),
            active: 0,
            recent_tabs: Recent::default(),
            next_id: 0,
            focused: true,
            sidebar_on,
            sidebar_px: None,
            scroll: sidebar::Scroll::default(),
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
            drag: None,
            hovered: None,
            links: Links::default(),
            toasts: Toasts::new(Box::new(move |click| {
                let _ = proxy.send_event(UserEvent::Clicked(click));
            })),
            front_at: None,
            last_ime_pos: None,
            frames: 0,
            frame_accum_ms: 0.0,
            frame_max_ms: 0.0,
            skipped: 0,
            wakeups: 0,
            stats_since: Instant::now(),
        };
        if let Some(open) = open {
            if ws.config.ui.sidebar_width.is_none() {
                ws.sidebar_px = open.sidebar.map(|width| width * ws.gfx.scale());
            }
            if !open.tabs.is_empty() {
                // Not before now: if there is no window, nothing is wrong with the tabs.
                ws.keeper.trying();
                ws.bring_back(&self.proxy, open);
            }
        }
        if ws.tabs.is_empty() {
            ws.new_tab(&self.proxy, shell::default_profile());
        }
        if ws.tabs.is_empty() {
            diag::log("could not spawn a shell, exiting");
            ws.keeper.end(Last::AsItWas);
            event_loop.exit();
            return;
        }
        let proxy = self.proxy.clone();
        let updates =
            Updates::start(updates, move |news| proxy.send_event(UserEvent::News(news)).is_ok());
        ws.corner = updates.map(Corner::new);
        ws.window.request_redraw();
        self.win = Some(ws);
    }

    /// The last that yagura gets to do, also when macOS ends it.
    fn exiting(&mut self, _: &ActiveEventLoop) {
        let Some(ws) = &mut self.win else { return };
        let open = ws.parting.take().unwrap_or_else(|| ws.open_at_last());
        // It can take a moment, and there is nothing left to see.
        ws.window.set_visible(false);
        let ended = if ws.restarts { Ended::Restart } else { Ended::Quit };
        let died = open.tabs.is_empty() && ws.died;
        ws.keeper.end(if died { Last::AsItWas } else { Last::Open(open, ended) });
        ws.toasts.end();
        // The yagura that takes this one's place may start in here, and brings back what
        // has just been written down.
        if let Some(corner) = &ws.corner {
            corner.updates.finish(ws.restarts);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let Some(ws) = &mut self.win else { return };
        let (tab_id, event) = match event {
            UserEvent::Term(tab_id, event) => (tab_id, event),
            UserEvent::ConfigChanged(loaded) => {
                ws.config_changed(*loaded);
                return;
            }
            UserEvent::Clicked(click) => {
                // The last tab may just have closed.
                if !ws.tabs.is_empty() {
                    ws.clicked(click);
                }
                return;
            }
            UserEvent::News(news) => {
                if let Some(corner) = &mut ws.corner {
                    corner.tell(news);
                    ws.sync_ime();
                    ws.window.request_redraw();
                }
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
                let quiet = ws.config.agents.quiet();
                if let Some(pane) = ws.tabs[index].pane_mut(pane_id) {
                    pane.output.wrote(Instant::now(), quiet);
                }
                if index == ws.active {
                    ws.wakeups += 1;
                    ws.window.request_redraw();
                }
            }
            TermEvent::Title(title) => {
                if let Some(pane) = ws.tabs[index].pane_mut(pane_id) {
                    pane.osc_title.set(usable_title(&title), Instant::now());
                }
                // Agents send one after the other just to turn a wheel in it.
                ws.redraw_if_changed();
            }
            TermEvent::ResetTitle => {
                if let Some(pane) = ws.tabs[index].pane_mut(pane_id) {
                    pane.osc_title.set(None, Instant::now());
                }
                ws.redraw_if_changed();
            }
            TermEvent::Bell => {
                if let Some(pane) = ws.tabs[index].pane_mut(pane_id) {
                    pane.output.ring();
                    pane.sent_at = None;
                    // What the bell came with is not in `output` yet.
                    pane.read_at = None;
                }
                ws.evaluate_states(true);
                ws.redraw_if_changed();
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
                    // When the system shuts down, the shells may end before yagura does.
                    // Then nobody has typed `exit`, and the tabs are still wanted.
                    const JUST_NOW: Duration = Duration::from_secs(3);
                    ws.died = ws.typed_at.is_none_or(|at| at.elapsed() > JUST_NOW);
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
                if close_window_guarded(ws, CloseTarget::Window) {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                // Windows never reports a window as occluded, but a minimized
                // one as empty.
                ws.follower.changed(Instant::now());
                ws.set_visible(size.width > 0 && size.height > 0);
                ws.gfx.resize(size.width, size.height);
                ws.unaim();
                ws.resize_sessions();
                ws.window.request_redraw();
            }
            WindowEvent::Moved(_) => ws.follower.changed(Instant::now()),
            // Moved to a display with a different scale (e.g. Retina to a 1x
            // external monitor): font metrics are in physical px, so redo them.
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                ws.follower.changed(Instant::now());
                ws.rescale(scale_factor as f32);
            }
            WindowEvent::ModifiersChanged(mods) => {
                ws.modifiers = mods.state();
                ws.look_for_link();
            }
            WindowEvent::Focused(focused) => {
                ws.focused = focused;
                if focused {
                    ws.set_visible(true);
                    if let Some(watcher) = &ws.config_watcher {
                        watcher.look_now();
                    }
                } else {
                    ws.stop_waiting();
                    ws.abandon_drag();
                    ws.links.forget_press();
                    ws.gfx.set_turning(false);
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
                if ws.carrying() {
                    if event.logical_key == Key::Named(NamedKey::Escape) {
                        ws.cancel_drag();
                        ws.prefix.hold(&press);
                    }
                    return;
                }
                // If something is held, but not moved yet, it stays where it is: a
                // key can close a tab, or open a list of them.
                ws.cancel_drag();
                if prefix_press(ws, &press, &self.proxy, event_loop) {
                    return;
                }
                if popup_press(ws, &event, event_loop) {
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
                // The popup to choose from has Tab for its own rows.
                let shortcut = Shortcut::of(&press, Os::HERE)
                    .filter(|_| ws.switcher.is_none() || !shortcuts::is_tab(&press));
                if let Some(shortcut) = shortcut {
                    if do_shortcut(ws, shortcut, &self.proxy) {
                        event_loop.exit();
                    }
                    return;
                }
                if ws.switcher.is_some() {
                    let rows = ws.switcher_rows();
                    let step = |sw: &mut SwitcherState, delta: i32| {
                        let len = rows;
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
                    if ws.carrying() {
                        ws.window.request_redraw();
                        return;
                    }
                    ws.cancel_drag();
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
                ws.links.mouse_inside = true;
                if ws.resizing_sidebar {
                    ws.sidebar_px = Some(position.x as f32);
                    ws.window.request_redraw();
                } else if let Some(div) = ws.resizing_split.clone() {
                    // Ratio from the mouse position within the split region,
                    // keeping both sides at a usable minimum size.
                    let extra = ws.frames().extra();
                    let (pos, start, size, min_px) = match div.dir {
                        SplitDir::SideBySide => (
                            position.x as f32,
                            div.region.x,
                            div.region.w,
                            ws.gfx.cell_w * MIN_PANE.0 + extra.0,
                        ),
                        SplitDir::Stacked => (
                            position.y as f32,
                            div.region.y,
                            div.region.h,
                            ws.gfx.cell_h * MIN_PANE.1 + extra.1,
                        ),
                    };
                    let lo = (min_px / size).min(0.5);
                    let ratio = ((pos - start) / size).clamp(lo, 1.0 - lo);
                    if let Some(r) = ws.tabs[ws.active].layout.ratio_mut(&div.path) {
                        *r = ratio;
                    }
                    ws.resize_sessions();
                    ws.window.request_redraw();
                } else if ws.drag.is_some() {
                    ws.drag_to_mouse();
                } else if ws.mouse_capture.is_some() {
                    ws.mouse_motion();
                } else if ws.dragging {
                    let rect = ws.active_text();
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
                    ws.look_for_link();
                    let modal = ws.switcher.is_some() || ws.pending_close.is_some();
                    let hit = ws.picture.hit(position.x, position.y);
                    let icon = match hit {
                        _ if ws.links.is_hovered() => CursorIcon::Pointer,
                        _ if !modal && ws.on_sidebar_edge(position.x) => CursorIcon::ColResize,
                        Some(Hit::PaneName(_)) if modal || ws.key_list.is_some() => {
                            CursorIcon::Default
                        }
                        Some(Hit::PaneName(_)) => CursorIcon::Grab,
                        Some(Hit::Nothing | Hit::Popup | Hit::Tab(_) | Hit::Project(_)) => {
                            CursorIcon::Default
                        }
                        Some(_) => CursorIcon::Pointer,
                        None if modal => CursorIcon::Default,
                        None => match ws.divider_at(position.x, position.y).map(|d| d.dir) {
                            Some(SplitDir::SideBySide) => CursorIcon::ColResize,
                            Some(SplitDir::Stacked) => CursorIcon::RowResize,
                            None => CursorIcon::Default,
                        },
                    };
                    ws.set_cursor(icon);
                    ws.hover(hit.filter(|hit| match hit {
                        Hit::PaneName(_) => icon == CursorIcon::Grab,
                        Hit::NewTab | Hit::SwitchList | Hit::Resume(_) => {
                            icon == CursorIcon::Pointer && !modal && ws.key_list.is_none()
                        }
                        _ => false,
                    }));
                }
            }
            WindowEvent::CursorLeft { .. } => {
                ws.links.mouse_inside = false;
                ws.look_for_link();
                ws.hover(None);
            }
            // While something is dragged, the other buttons do nothing.
            WindowEvent::MouseInput { state: ElementState::Pressed, button, .. }
                if ws.carrying() && button != MouseButton::Left => {}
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
                    ws.stop_waiting();
                    // The button has come up where yagura was not told.
                    ws.abandon_drag();
                    ws.links.forget_press();
                    let (x, y) = ws.mouse_pos;
                    let hit = ws.picture.hit(x, y);
                    if ws.pending_close.is_some() {
                        if let Some(Hit::Confirm(approve)) = hit {
                            let target = ws.pending_close.take().unwrap().target;
                            if approve && ws.finish_close(target) {
                                event_loop.exit();
                            }
                            ws.window.request_redraw();
                        }
                        return;
                    }
                    if let Some(sw) = &ws.switcher {
                        // Click on a result row selects it; anywhere else
                        // (except the query row) dismisses the switcher.
                        match hit {
                            Some(Hit::Choice(row)) => {
                                if let Some(&target) = sw.hits.get(row) {
                                    ws.switcher_commit(target, &self.proxy);
                                }
                            }
                            Some(Hit::Popup) => {}
                            _ => ws.switcher = None,
                        }
                        ws.window.request_redraw();
                        return;
                    }
                    if ws.on_sidebar_edge(x) {
                        ws.resizing_sidebar = true;
                    } else if let Some(hit) = hit {
                        match hit {
                            Hit::Tab(index) => {
                                if let Some(id) = ws.tabs.get(index).map(|tab| tab.id) {
                                    ws.grab(Held::Tab(id));
                                }
                            }
                            Hit::Project(index) => {
                                if let Some(id) = ws.tabs.get(index).map(|tab| tab.id) {
                                    ws.grab(Held::Project(id));
                                }
                            }
                            Hit::PaneName(id) => ws.grab(Held::Pane(id)),
                            Hit::Resume(id) => {
                                ws.focus_pane(id);
                                ws.resume(id);
                            }
                            Hit::NewTab => ws.pick_shell(&self.proxy),
                            Hit::SwitchList => ws.switch_list(),
                            Hit::Waiting { tab, pane } => {
                                ws.select_tab(tab);
                                ws.focus_pane(pane);
                            }
                            Hit::MoreWaiting => ws.find_tab(ws.lang.waiting_query()),
                            Hit::CloseNotice => {
                                ws.notice.clear();
                                ws.resize_sessions();
                                ws.window.request_redraw();
                            }
                            Hit::AboutUpdate | Hit::CloseUpdate | Hit::Update(_) => {
                                let Some(corner) = &mut ws.corner else { return };
                                let deed = match hit {
                                    Hit::Update(button) => corner.deed(button),
                                    Hit::AboutUpdate => {
                                        corner.toggle();
                                        None
                                    }
                                    _ => {
                                        corner.dismiss();
                                        None
                                    }
                                };
                                ws.window.request_redraw();
                                if deed.is_some_and(|deed| ws.do_deed(deed)) {
                                    event_loop.exit();
                                }
                            }
                            Hit::Nothing | Hit::Popup | Hit::Choice(_) | Hit::Confirm(_) => {}
                        }
                    } else if let Some(div) = ws.divider_at(x, y) {
                        ws.resizing_split = Some(div);
                    } else if ws.press_link() {
                        // It opens when the button comes up.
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
                    ws.release_link();
                    ws.dragging = false;
                    ws.resizing_split = None;
                    ws.drop_held();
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
                let target = match ws.picture.hit(x, y) {
                    Some(Hit::Tab(index)) => Some(index),
                    _ => None,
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
                let over_sidebar = ws.sidebar_on && ws.mouse_pos.0 < ws.sidebar_w() as f64;
                if ws.carrying() && !(over_sidebar && ws.over_list()) {
                    return;
                }
                if over_sidebar && ws.key_list.is_none() && ws.switcher.is_none() {
                    let notch = ws.gfx.cell_h * 3.0;
                    ws.scroll.by(match delta {
                        MouseScrollDelta::LineDelta(_, y) => -y * notch,
                        MouseScrollDelta::PixelDelta(p) => -p.y as f32,
                    });
                    ws.window.request_redraw();
                    return;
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
                        .unwrap_or_else(|| (ws.tabs[ws.active].active_pane, ws.active_text()));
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
                        let (col, row) = ws.cell_in(rect, x, y);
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
                // Nothing new, and only something that turns or a window that
                // was behind another one.
                if !ws.window.stale.get() && ws.gfx.render_again() {
                    return;
                }
                let t0 = Instant::now();
                ws.evaluate_states(false);
                ws.update_window_title();
                if !ws.redraw() {
                    ws.skipped += 1;
                }
                // Now that it is known where everything has gone.
                ws.arrange_list();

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
            ws.redraw_if_changed();
        }
        let now = Instant::now();
        if ws.numbers_until.is_some_and(|until| until <= now) {
            ws.stop_waiting();
        }
        if ws.front_at.take_if(|at| *at <= now).is_some() && !ws.focused {
            ws.window.focus_window();
        }
        let corner = ws.corner.as_ref().and_then(Corner::deadline);
        if corner.is_some_and(|until| until <= now) {
            ws.stop_waiting();
        }
        // Also when the user has waited for so long that the keys are shown.
        if ws.prefix.expire(now) || ws.prefix.hesitates(now) {
            ws.redraw_if_changed();
        }
        // The focus may have gone to a pane in copy mode, or left one.
        ws.sync_ime();
        if ws.follower.deadline().is_some_and(|due| due <= now) {
            ws.follower.look(&ws.window);
        }
        if ws.keeper.wants_to_see(now) {
            let open = ws.open_now();
            ws.keeper.saw(open, now);
        }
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
        let turn_due = ws.gfx.turn_due();
        if turn_due.is_some_and(|due| due <= now) {
            ws.window.request_turn();
        }
        // Agent states depend on wall-clock silence, so poll while any agent
        // is running, and titles lag the output that comes with a new program;
        // otherwise sleep until the next event.
        let tick = ws.needs_ticks().then(|| now + Duration::from_millis(500));
        // What is already due waits on the redraw requested above, not on a
        // timer that would fire again right away.
        let cursor_wake = cursor_due.filter(|due| *due > now);
        let rebuild_wake = rebuild_due.filter(|due| *due > now);
        let turn_wake = turn_due.filter(|due| *due > now);
        let key_due = [ws.prefix.deadline(now), ws.numbers_until, corner.filter(|at| *at > now)];
        let due = [tick, cursor_wake, rebuild_wake, turn_wake, ws.minute_due(), ws.front_at];
        let written_due = [ws.keeper.deadline(), ws.follower.deadline()];
        let due = due.into_iter().chain(key_due).chain(written_due);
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
        use super::{State, fuzzy_score, lang::state_words};
        let states = [
            (State::NeedsInput, ["waiting", "needs", "入力待ち", "入力"]),
            (State::Working, ["working", "work", "作業中", "作業"]),
            (State::Done, ["done", "DONE", "完了", "完"]),
            (State::Failed, ["failed", "error", "失敗", "失"]),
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

    /// Or else the tabs would change places when yagura starts, one after the other.
    #[test]
    fn a_shell_that_comes_back_is_where_it_was() {
        use super::{ARRIVED, Project, ProjectColors, Seen, shell::Fs};
        use std::path::{Path, PathBuf};
        let now = std::time::Instant::now();
        let colors = ProjectColors::load_from(None);
        let again = |project: &Project, place: Option<&str>| {
            Seen::again(project, place.map(Path::new), Fs::Host, &colors)
        };
        let project = |root: &str| Project { root: root.into(), fs: Fs::Host };
        let repository =
            |cwd: &Path| cwd.ancestors().find(|dir| dir.ends_with("app")).map(Into::into);
        let app = project("/home/me/app");
        let mut seen = again(&app, Some("/home/me/app/web"));
        // It has not said yet where it is, and then it is there.
        assert!(seen.is_in(None, now, repository).is_none() && seen.project == app);
        let place = Some(PathBuf::from("/home/me/app/web"));
        assert_eq!(seen.is_in(place, now, repository), Some(true));
        assert!(seen.elsewhere.is_none() && seen.project == app);
        assert_eq!(seen.part.as_deref(), Some("web"));
        // The folder is gone, so it is at home. Like after a `cd`, that takes a moment.
        let mut seen = again(&app, Some("/home/me/app/web"));
        let home = || Some(PathBuf::from("/home/me"));
        assert_eq!(seen.is_in(home(), now, repository), None);
        assert_eq!(seen.is_in(home(), now + ARRIVED, repository), Some(false));
        assert!(seen.project == project("/home/me"));
        // This one was in another project than its tab, so there is nothing to wait for.
        let unknown = project("-");
        for (project, place) in
            [(&app, Some("/home/me/lib")), (&app, None), (&unknown, Some("/home/me/app"))]
        {
            assert!(!again(project, place).project.is_known());
        }
    }

    #[test]
    fn a_shell_counts_as_elsewhere_once_it_stays_there() {
        use super::{ARRIVED, Seen, shell::Fs};
        use std::path::{Path, PathBuf};
        let start = std::time::Instant::now();
        let repository = |cwd: &Path| {
            cwd.ancestors().find(|dir| dir.ends_with("app") || dir.ends_with("site")).map(Into::into)
        };
        let mut seen = Seen::new(Fs::Host);
        let mut go = |cwd: Option<&str>, after: f32| {
            let changed = seen.is_in(cwd.map(PathBuf::from), start + ARRIVED.mul_f32(after), repository);
            (changed, seen.project.root.display().to_string(), seen.part.clone())
        };
        let app = |part: &str| (None, "/src/app".into(), Some(part.into()));
        // The first place counts at once, and the parts of a project always do.
        assert_eq!(go(Some("/src/app"), 0.0), (Some(true), "/src/app".into(), Some("".into())));
        assert_eq!(go(Some("/src/app/docs"), 0.1), app("docs"));
        // There and back, twice, which takes longer than it may take once.
        assert_eq!(go(Some("/src/site"), 0.2), app("docs"));
        assert_eq!(go(Some("/src/app/docs"), 0.9), app("docs"));
        assert_eq!(go(Some("/src/site"), 1.0), app("docs"));
        assert_eq!(go(Some("/src/site/img"), 1.9), app("docs"));
        // Nobody knows where it is, or it is on its way through.
        assert_eq!(go(None, 1.95), app("docs"));
        assert_eq!(go(Some("/tmp"), 1.96), app("docs"));
        assert_eq!(go(Some("/src/site/img"), 1.97), app("docs"));
        assert_eq!(go(Some("/src/site/img"), 2.9), app("docs"));
        let site = (Some(true), "/src/site".into(), Some("img".into()));
        assert_eq!(go(Some("/src/site/img"), 2.98), site);
        assert_eq!(go(Some("/tmp"), 3.0).0, None);
        assert_eq!(go(Some("/tmp"), 4.1), (Some(false), "/tmp".into(), Some("".into())));
    }

    /// Everything around the terminal is in it, so it must not change with every `cd`.
    #[test]
    fn only_a_repository_has_a_color_of_its_own() {
        use super::{ARRIVED, Hue, ProjectColors, Seen, shell::Fs};
        use std::path::{Path, PathBuf};
        let mut colors = ProjectColors::load_from(None);
        let mut now = std::time::Instant::now();
        let mut seen = Seen::new(Fs::Host);
        // None of the six, as long as nobody knows where it is.
        assert_eq!(seen.color, Hue::Neutral);
        let mut go = |place: &str, repositories: &[&str]| {
            let repository = |cwd: &Path| {
                let mut above = cwd.ancestors();
                above.find(|dir| repositories.iter().any(|at| Path::new(at) == *dir)).map(Into::into)
            };
            // Asked again, as after something has run.
            for _ in 0..2 {
                seen.cwd = None;
                seen.goes_to(Some(PathBuf::from(place)), now, repository, &mut colors);
                now += ARRIVED;
            }
            assert!(seen.elsewhere.is_none() && Path::new(place).starts_with(&seen.project.root));
            seen.color
        };
        let both = ["/home/me/app", "/home/me/lib"];
        for place in ["/", "/etc", "/home/me", "/home/me/notes", "/home/me/notes/old", "/tmp"] {
            assert_eq!(go(place, &both), Hue::Neutral, "{place}");
        }
        let app = go("/home/me/app/web", &both);
        let lib = go("/home/me/lib", &both);
        assert!(app != Hue::Neutral && lib != Hue::Neutral && app != lib);
        assert_eq!(go("/home/me", &both), Hue::Neutral);
        assert_eq!(go("/home/me/app", &both), app);
        // `git init`, and the other way round, without going anywhere.
        assert_eq!(go("/home/me/notes", &both), Hue::Neutral);
        let notes = go("/home/me/notes", &["/home/me/notes"]);
        assert!(![Hue::Neutral, app, lib].contains(&notes));
        assert_eq!(go("/home/me/notes", &both), Hue::Neutral);
        assert_eq!(go("/home/me/notes", &["/home/me/notes"]), notes);
    }

    #[test]
    fn a_shell_that_comes_back_has_the_color_it_had() {
        use super::{Hue, Project, ProjectColors, Seen, shell::Fs};
        use std::path::{Path, PathBuf};
        let now = std::time::Instant::now();
        let project = |root: &str| Project { root: root.into(), fs: Fs::Host };
        let mut colors = ProjectColors::load_from(None);
        let app = project("/home/me/app").color(&mut colors, true);
        let was = project("/home/me/was").color(&mut colors, true);
        assert!(app != Hue::Neutral && was != Hue::Neutral);
        let repository = |cwd: &Path| {
            cwd.ancestors().find(|dir| dir.ends_with("app") || dir.ends_with("new")).map(Into::into)
        };
        // What it has until the shell says where it is, and from then on.
        let mut look = |root: &str| {
            let mut seen = Seen::again(&project(root), Some(Path::new(root)), Fs::Host, &colors);
            let first = seen.color;
            seen.goes_to(None, now, repository, &mut colors);
            assert_eq!(seen.color, first);
            seen.goes_to(Some(PathBuf::from(root)), now, repository, &mut colors);
            (first, seen.color)
        };
        assert_eq!(look("/home/me/app"), (app, app));
        assert_eq!(look("/home/me"), (Hue::Neutral, Hue::Neutral));
        // It is no repository any more, or its color could not be written down.
        assert_eq!(look("/home/me/was"), (was, Hue::Neutral));
        let (first, new) = look("/home/me/new");
        assert!(first == Hue::Neutral && ![Hue::Neutral, app, was].contains(&new));
    }

    #[test]
    fn a_shell_is_not_called_login_and_its_name_is_not_asked_for_all_the_time() {
        use super::{Seen, shell::Fs};
        let mut seen = Seen::new(Fs::Host);
        let mut look = |program: Option<&str>, name: &str| {
            let mut asked = false;
            seen.runs(program.map(String::from), || {
                asked = true;
                Some(name.into())
            });
            (seen.program.clone().or(seen.shell.clone()), asked)
        };
        let is = |name: &str, asked: bool| (Some(name.to_string()), asked);
        // It may want a password first, and then there is no name yet.
        assert_eq!(look(None, "login"), (None, true));
        assert_eq!(look(None, "login"), (None, true));
        // Nobody has to run anything for the name of the shell, and it stays.
        assert_eq!(look(None, "zsh"), is("zsh", true));
        assert_eq!(look(None, "zsh"), is("zsh", false));
        // Only a program makes a difference.
        assert_eq!(look(Some("vim"), "vim"), is("vim", false));
        assert_eq!(look(None, "fish"), is("fish", true));
        assert_eq!(look(None, "fish"), is("fish", false));
    }

    /// A real terminal, as in a new tab. Nothing is typed into it.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_new_shell_has_its_folder_at_once_and_soon_its_name() {
        use super::{Seen, procinfo, procinfo::Pid, shell::Fs, term};
        use alacritty_terminal::{event::WindowSize, tty};
        use std::time::{Duration, Instant};
        let folder = std::env::current_dir().unwrap().join("src");
        let options = tty::Options { working_directory: Some(folder.clone()), ..Default::default() };
        let size = WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };
        let pty = tty::new(&options, size, 0).unwrap();
        let login = pty.child().id();
        let started_as = procinfo::name_of(Pid::Local(login));

        let mut seen = Seen::new(Fs::Host);
        let mut looks = Vec::new();
        let start = Instant::now();
        // What is in the foreground when the tab opens.
        let mut pid = login;
        loop {
            let cwd = term::cwd_from_the_start(Pid::Local(pid), login, Some(&folder));
            seen.is_in(cwd, Instant::now(), |_| None);
            let program = procinfo::foreground_program(Pid::Local(pid));
            seen.runs(program, || procinfo::name_of(Pid::Local(pid)));
            let name = seen.program.clone().or(seen.shell.clone());
            looks.push((pid, name.clone(), seen.cwd.clone(), seen.project.root.clone()));
            if name.is_some() || start.elapsed() > Duration::from_secs(10) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            pid = procinfo::foreground_pid(pty.file()).unwrap_or(login);
        }
        // This waits for the shell to end, which may take forever, since nobody reads
        // what it has written.
        std::thread::spawn(move || drop(pty));

        assert_eq!(started_as.as_deref(), Some("login"));
        assert_eq!(looks[0], (login, None, Some(folder.clone()), folder.clone()));
        let in_folder = |look: &(u32, _, Option<_>, _)| look.2.as_ref() == Some(&folder) && look.3 == folder;
        assert!(looks.iter().all(in_folder), "{looks:?}");
        let (pid, name, ..) = looks.last().unwrap();
        assert!(*pid != login && name.as_ref().is_some_and(|name| name != "login"), "{looks:?}");
    }

    #[test]
    fn lines_that_did_not_fit_are_read_as_one() {
        use alacritty_terminal::{event::VoidListener, vte::ansi::Processor};
        let size = alacritty_terminal::term::test::TermSize::new(8, 6);
        let mut term = super::Term::new(Default::default(), &size, VoidListener);
        let mut input: Processor = Processor::new();
        input.advance(&mut term, "* Running the tests\r\nab\r\n1234567漢字".as_bytes());
        let lines = super::screen_lines(&term);
        let lines: Vec<&str> = lines.iter().map(|line| line.trim_end()).collect();
        assert_eq!(lines, ["* Running the tests", "ab", "1234567漢字"]);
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
