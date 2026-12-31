//! PTY + terminal state, backed by alacritty_terminal.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, Notify, WindowSize};
use alacritty_terminal::event_loop::{EventLoop as PtyEventLoop, Msg, Notifier};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::Point;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Osc52, Term, TermMode, point_to_viewport};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::CursorShape;
use winit::event_loop::EventLoopProxy;

use crate::UserEvent;
use crate::procinfo::Pid;
use crate::recall::{self, Recalls};
use crate::shell::Profile;
use crate::status::Records;
use crate::tap::Tap;

pub type TabId = u64;

/// Forwards terminal events onto the winit event loop, tagged with the tab
/// they belong to.
#[derive(Clone)]
pub struct EventProxy {
    proxy: EventLoopProxy<UserEvent>,
    tab: TabId,
}

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        let _ = self.proxy.send_event(UserEvent::Term(self.tab, event));
    }
}

pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct TermSession {
    pub term: Arc<FairMutex<Term<EventProxy>>>,
    pub listener: EventProxy,
    /// What the programs in it say about themselves.
    pub records: Arc<Mutex<Records>>,
    /// How to go on with the programs in it the next time.
    pub recalls: Arc<Mutex<Recalls>>,
    notifier: Notifier,
    /// PID of the spawned child (on macOS this is the `login` wrapper).
    #[cfg(unix)]
    pub shell_pid: u32,
    /// The directory that one was started in.
    #[cfg(target_os = "macos")]
    started_in: Option<PathBuf>,
    /// Dup of the PTY master fd, for foreground process group lookup.
    #[cfg(unix)]
    master: std::fs::File,
    /// How this session's shell is hosted, and the key its process info is
    /// looked up by.
    #[cfg(windows)]
    host: WinHost,
}

/// Windows shells run either inside WSL or straight under ConPTY; the two
/// report process info through different caches (see `wsl.rs` and `winproc.rs`).
#[cfg(windows)]
enum WinHost {
    /// Key of this session in the WSL sidecar registry.
    Wsl(u64),
    /// The native shell process ConPTY started.
    Native(u32),
}

impl TermSession {
    /// What this tab is doing right now, as procinfo wants it named: the
    /// PTY's foreground process, falling back to the direct child. A WSL
    /// session names itself instead of its Linux pid, which means nothing
    /// outside its distro.
    pub fn foreground_pid(&self) -> Pid {
        #[cfg(unix)]
        {
            Pid::Local(crate::procinfo::foreground_pid(&self.master).unwrap_or(self.shell_pid))
        }
        #[cfg(windows)]
        {
            match self.host {
                WinHost::Wsl(session) => Pid::Wsl(session),
                WinHost::Native(pid) => Pid::Local(crate::winproc::foreground_pid(pid)),
            }
        }
    }

    /// The directory of `pid`, which is the process in the foreground.
    pub fn cwd_of(&self, pid: Pid) -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        return cwd_from_the_start(pid, self.shell_pid, self.started_in.as_deref());
        #[cfg(not(target_os = "macos"))]
        crate::procinfo::cwd_of(pid)
    }

    /// When a shell at its prompt was last known to be in the foreground: now,
    /// if it is, on unix. The Windows pollers report the latest one they saw,
    /// and never a time later than the moment it was actually there.
    pub fn shell_seen(&self) -> Option<Instant> {
        #[cfg(unix)]
        {
            let now = Instant::now();
            crate::procinfo::at_prompt(self.foreground_pid()).then_some(now)
        }
        #[cfg(windows)]
        {
            match self.host {
                WinHost::Wsl(session) => crate::wsl::shell_seen(session),
                WinHost::Native(pid) => crate::winproc::shell_seen(pid),
            }
        }
    }
}

#[cfg(windows)]
impl Drop for TermSession {
    fn drop(&mut self) {
        match self.host {
            WinHost::Wsl(session) => crate::wsl::unregister_session(session),
            WinHost::Native(pid) => crate::winproc::unregister_shell(pid),
        }
    }
}

impl TermSession {
    pub fn new(
        proxy: EventLoopProxy<UserEvent>,
        tab: TabId,
        cols: usize,
        rows: usize,
        cell_w: u16,
        cell_h: u16,
        working_directory: Option<PathBuf>,
        scrollback: usize,
        profile: &Profile,
        recalls: bool,
    ) -> crate::error::Result<Self> {
        let listener = EventProxy { proxy, tab };
        let term = Term::new(term_config(scrollback), &GridSize { cols, rows }, listener.clone());
        let term = Arc::new(FairMutex::new(term));

        let window_size = WindowSize {
            num_lines: rows as u16,
            num_cols: cols as u16,
            cell_width: cell_w,
            cell_height: cell_h,
        };
        let mut options = tty::Options::default();
        let recall = recalls.then(recall::Token::for_pane).flatten();
        if let Some(token) = &recall {
            options.env.insert(recall::VARIABLE.into(), token.as_str().into());
        }
        // If that directory is gone by now, the shell starts where yagura is.
        #[cfg(target_os = "macos")]
        let started_in = (working_directory.clone().filter(|dir| dir.is_dir()))
            .or_else(|| std::env::current_dir().ok());
        #[cfg(unix)]
        {
            // Only Windows has more than one kind of shell to pick from; here
            // alacritty starts the user's login shell.
            let _ = profile;
            options.working_directory = working_directory;
            options.env.insert("TERM".into(), "xterm-256color".into());
            options.env.insert("COLORTERM".into(), "truecolor".into());
            // Apps launched from Finder get no LANG, and without a UTF-8 locale
            // zsh mangles multibyte input and output.
            #[cfg(target_os = "macos")]
            if std::env::var_os("LANG").is_none() {
                options.env.insert("LANG".into(), macos_lang());
            }
        }
        #[cfg(windows)]
        let token = crate::wsl::new_token(tab);
        #[cfg(windows)]
        match &profile.kind {
            crate::shell::Kind::Wsl { distro } => {
                if recall.is_some() {
                    // A list of what gets from Windows into the distribution.
                    let list = std::env::var("WSLENV").unwrap_or_default();
                    let list = format!("{list}:{}/u", recall::VARIABLE);
                    options.env.insert("WSLENV".into(), list.trim_start_matches(':').into());
                }
                // The shell lives inside WSL: wsl.exe under ConPTY. The bootstrap
                // writes its PID to the sidecar handshake file, goes to that
                // directory, then execs the user's login shell.
                let cd = working_directory
                    .as_deref()
                    .and_then(|p| p.to_str())
                    .filter(|s| s.starts_with('/'));
                let script = crate::wsl::bootstrap(&token, cd);
                let mut args: Vec<String> = Vec::new();
                if let Some(distro) = distro {
                    args.push("--distribution".into());
                    args.push(distro.clone());
                }
                args.extend(["--cd".into(), "~".into(), "--exec".into(), "/bin/sh".into(), "-c".into(), script]);
                let wsl = crate::winpath::resolve_quoted("wsl.exe")?;
                options.shell = Some(tty::Shell::new(wsl, args));
                // C-runtime escaping keeps the -c script one argv entry through
                // CreateProcess -> wsl.exe's CommandLineToArgvW round trip.
                options.escape_args = true;
            }
            crate::shell::Kind::Native { program, args } => {
                // A Windows shell straight under ConPTY. CreateProcessW fails
                // outright on a directory that has gone away, which would take
                // the whole tab with it.
                options.working_directory = working_directory.filter(|p| p.is_dir());
                options.env.insert("COLORTERM".into(), "truecolor".into());
                // alacritty puts the program at the head of the command line
                // as it is, without escaping it.
                let program = crate::winpath::resolve_quoted(program)?;
                options.shell = Some(tty::Shell::new(program, args.clone()));
                options.escape_args = true;
            }
        }
        let pty = tty::new(&options, window_size, tab)?;
        #[cfg(unix)]
        let shell_pid = pty.child().id();
        #[cfg(unix)]
        let master = pty.file().try_clone()?;
        #[cfg(windows)]
        let host = match &profile.kind {
            crate::shell::Kind::Wsl { distro } => {
                crate::wsl::register_session(tab, distro.clone(), token);
                WinHost::Wsl(tab)
            }
            crate::shell::Kind::Native { .. } => {
                let pid = pty.child_watcher().pid().map_or(0, |pid| pid.get());
                crate::winproc::register_shell(pid);
                WinHost::Native(pid)
            }
        };

        let records = Arc::new(Mutex::new(Records::default()));
        let recalls = Arc::new(Mutex::new(Recalls::new(recall)));
        let pty = Tap::new(pty, records.clone(), recalls.clone(), listener.clone());
        let event_loop = PtyEventLoop::new(term.clone(), listener.clone(), pty, false, false)?;
        let notifier = Notifier(event_loop.channel());
        event_loop.spawn();

        Ok(Self {
            term,
            listener,
            records,
            recalls,
            notifier,
            #[cfg(unix)]
            shell_pid,
            #[cfg(target_os = "macos")]
            started_in,
            #[cfg(unix)]
            master,
            #[cfg(windows)]
            host,
        })
    }

    pub fn write<B: Into<Cow<'static, [u8]>>>(&self, bytes: B) {
        self.notifier.notify(bytes);
    }

    pub fn resize(&self, cols: usize, rows: usize, cell_w: u16, cell_h: u16) {
        let window_size = WindowSize {
            num_lines: rows as u16,
            num_cols: cols as u16,
            cell_width: cell_w,
            cell_height: cell_h,
        };
        let _ = self.notifier.0.send(Msg::Resize(window_size));
        self.term.lock().resize(GridSize { cols, rows });
    }

    /// Every keystroke calls this; it leaves the view alone unless it is
    /// scrolled back, because scrolling tells the pane (MouseCursorDirty) that
    /// the app may have asked for the mouse again — see `MouseRequest`.
    pub fn scroll_to_bottom(&self) {
        let mut term = self.term.lock();
        if term.grid().display_offset() != 0 {
            term.scroll_display(Scroll::Bottom);
        }
    }

    /// Change how many lines are kept. What no longer fits is gone at once.
    pub fn set_scrollback(&self, lines: usize) {
        self.term.lock().set_options(term_config(lines));
    }

    /// Stop reporting the mouse to the app, the way an app that exits cleanly
    /// would: every tracking mode and encoding off.
    pub fn release_mouse(&self) {
        use alacritty_terminal::vte::ansi::{Handler, NamedPrivateMode, PrivateMode};
        let mut term = self.term.lock();
        for mode in [
            NamedPrivateMode::ReportMouseClicks,
            NamedPrivateMode::ReportCellMouseMotion,
            NamedPrivateMode::ReportAllMouseMotion,
            NamedPrivateMode::SgrMouse,
            NamedPrivateMode::Utf8Mouse,
        ] {
            term.unset_private_mode(PrivateMode::Named(mode));
        }
    }

    pub fn shutdown(&self) {
        let _ = self.notifier.0.send(Msg::Shutdown);
    }
}

/// The directory of the process in the foreground, also in the first moment of a
/// session. Then that is still `login`, and macOS does not say where it is, because
/// it runs as root. The shell will be where `login` was started.
#[cfg(target_os = "macos")]
pub fn cwd_from_the_start(
    pid: Pid,
    login: u32,
    started_in: Option<&std::path::Path>,
) -> Option<PathBuf> {
    let start = || started_in.filter(|_| pid == Pid::Local(login)).map(PathBuf::from);
    crate::procinfo::cwd_of(pid).or_else(start)
}

fn term_config(scrollback: usize) -> Config {
    Config {
        scrolling_history: scrollback,
        // Lets apps push/pop the kitty keyboard protocol (CSI u); the
        // resulting mode flags drive key encoding in key_bytes.
        kitty_keyboard: true,
        // Apps may write to the clipboard, never read it: whatever can print
        // to the terminal, on a remote host too, would get to see what the
        // user last copied, passwords included.
        osc52: Osc52::OnlyCopy,
        ..Config::default()
    }
}

/// A UTF-8 LANG for the user's macOS locale (e.g. `ja_JP.UTF-8`), falling
/// back to `en_US.UTF-8` when the system has no such locale.
#[cfg(target_os = "macos")]
fn macos_lang() -> String {
    use objc2_foundation::NSLocale;
    let id = NSLocale::currentLocale().localeIdentifier().to_string();
    // Identifiers can carry `@calendar=...` style keywords; LANG cannot.
    let lang = format!("{}.UTF-8", id.split('@').next().unwrap_or_default());
    if std::path::Path::new("/usr/share/locale").join(&lang).is_dir() {
        lang
    } else {
        "en_US.UTF-8".into()
    }
}

/// When the app in a pane last asked for mouse reports, to tell a request
/// that has outlived the program that made it.
///
/// A program that is killed, or whose ssh connection drops, never turns mouse
/// reporting off, and the shell that gets the terminal back has every mouse
/// move typed into its prompt (`35;42;10M35;43;10M...`) for good. Once a
/// bare shell has been seen in the foreground after the request, the program
/// that made it is gone.
///
/// alacritty_terminal does not say when modes change, only that the mouse
/// cursor may need another look (MouseCursorDirty), which a mouse mode being
/// set or unset is one cause of and scrolling the view another. Taking every
/// such event while reporting is on as a fresh request can only put the request
/// later than it was, which delays a release but never makes a wrong one: a
/// program that asks for the mouse after a poll last saw the shell keeps it.
#[derive(Default)]
pub struct MouseRequest {
    /// When reporting was last seen asked for; None while it is off.
    since: Option<Instant>,
}

impl MouseRequest {
    /// The mouse modes may have changed; `on` is whether any reporting is
    /// asked for now.
    pub fn touched(&mut self, on: bool, now: Instant) {
        self.since = on.then_some(now);
    }

    /// A bare shell was in the foreground at `at`. Returns true, once, when
    /// the reporting still on is left over from a program that has gone.
    pub fn orphaned(&mut self, at: Instant) -> bool {
        let orphaned = self.since.is_some_and(|since| at > since);
        if orphaned {
            self.since = None;
        }
        orphaned
    }
}

/// Where to draw the cursor, once it has stopped moving.
///
/// ConPTY re-renders the screen in frames of its own and hands those to the
/// terminal, so what arrives is not what the application wrote: a frame
/// regularly ends with the cursor parked where the repaint left it — the start
/// of the region it painted — and only the next frame, 8 to 25ms later as
/// measured, puts it back where the application had it. Drawing in that gap
/// puts the block cursor in the wrong cell, which is what an agent's TUI
/// repainting at 60Hz looks like from the outside: a cursor that flickers
/// between two places (Codex under PowerShell is the loudest case).
///
/// So a new position is only drawn once it has held still for `SETTLE`. The
/// cursor stepping along its own line — an application echoing what is typed —
/// is followed at once, so typing keeps its latency. Measured with Codex under
/// PowerShell, the cursor moves drawn went from 43 to 10, one per key typed.
#[derive(Default)]
pub struct CursorDamper {
    /// What the last frame drew; None while the cursor is hidden.
    drawn: Option<Point>,
    /// A position seen since, and when it first showed up.
    pending: Option<(Option<Point>, Instant)>,
}

impl CursorDamper {
    /// Longer than a ConPTY repaint frame (~16ms), short enough that the wait
    /// for anything else — a jump to another line, the cursor appearing —
    /// stays imperceptible.
    const SETTLE: Duration = Duration::from_millis(30);
    /// Columns the cursor may step along its line and still be followed
    /// immediately: enough for a wide (CJK) character.
    const STEP: usize = 2;

    /// The position to draw now that the terminal reports `observed`
    /// (None = hidden).
    pub fn settle(&mut self, observed: Option<Point>, now: Instant) -> Option<Point> {
        if observed == self.drawn {
            self.pending = None;
        } else if self.stepped(observed) {
            self.drawn = observed;
            self.pending = None;
        } else {
            match self.pending {
                Some((pending, since)) if pending == observed => {
                    if now.duration_since(since) >= Self::SETTLE {
                        self.drawn = observed;
                        self.pending = None;
                    }
                }
                _ => self.pending = Some((observed, now)),
            }
        }
        self.drawn
    }

    /// When the pending position is due to be drawn, so the frame that adopts
    /// it happens even if the PTY has gone quiet by then.
    pub fn deadline(&self) -> Option<Instant> {
        self.pending.map(|(_, since)| since + Self::SETTLE)
    }

    /// Ordinary editing motion: one line, at most a wide character over.
    fn stepped(&self, observed: Option<Point>) -> bool {
        match (self.drawn, observed) {
            (Some(from), Some(to)) => {
                from.line == to.line && from.column.0.abs_diff(to.column.0) <= Self::STEP
            }
            _ => false,
        }
    }
}

/// What the cursor of a pane is for: the block that is drawn, and the place where text
/// goes, which is where the input method shows what is being composed.
///
/// The second one counts even if the program hides the cursor. Claude Code hides it from
/// its start on and draws one of its own, but always puts that of the terminal back in the
/// same place (2.1.357). Codex shows the cursor.
///
/// While it works, it repaints several times a second, and every time takes the hidden
/// cursor to the top, to what has changed, to the last line and back. That is one write,
/// but a frame can fall in the middle of it, because it may arrive in pieces. So the place
/// has to come to rest like the block. A program that marks its frames as synchronized
/// (`?2026`, as Codex does and Claude Code does not) is never seen half way:
/// alacritty_terminal keeps all of it back until the end.
///
/// The place is not held while something is being composed. What was entered before often
/// only arrives then, and moves the cursor to where the next text goes.
///
/// On Windows, only a cursor that is shown counts. ConPTY does not pass on where a hidden
/// one goes: it stays where something was written last. With Claude Code that was at its
/// logo, and while it worked, somewhere else in the line with the wheel every 0.1 seconds.
#[derive(Default)]
pub struct PaneCursor {
    block: CursorDamper,
    typing: CursorDamper,
}

/// Columns and rows, counted from the first one in view.
#[derive(Debug, Default, PartialEq)]
pub struct CursorCells {
    /// None if the program hides it.
    pub block: Option<(usize, usize)>,
    pub typing: Option<(usize, usize)>,
}

impl PaneCursor {
    /// Where the two are now.
    pub fn look<T: EventListener>(&mut self, term: &Term<T>, now: Instant) -> CursorCells {
        self.look_with(cfg!(not(windows)), term, now)
    }

    /// `hidden_counts`: it is known where a hidden cursor is.
    fn look_with<T: EventListener>(
        &mut self,
        hidden_counts: bool,
        term: &Term<T>,
        now: Instant,
    ) -> CursorCells {
        let content = term.renderable_content();
        let cursor = content.cursor;
        let shown = (cursor.shape != CursorShape::Hidden).then_some(cursor.point);
        let known = shown.or(hidden_counts.then_some(cursor.point));
        let (block, typing) = if content.mode.contains(TermMode::VI) {
            // In copy mode it only moves when the user moves it.
            *self = Self::default();
            (shown, shown)
        } else {
            (self.block.settle(shown, now), self.typing.settle(known, now))
        };
        let cell = |point| {
            point_to_viewport(content.display_offset, point).map(|p| (p.column.0, p.line))
        };
        CursorCells { block: block.and_then(cell), typing: typing.and_then(cell) }
    }

    /// When a frame is due because one of them has come to rest.
    pub fn deadline(&self) -> Option<Instant> {
        [self.block.deadline(), self.typing.deadline()].into_iter().flatten().min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::index::{Column, Line};

    fn point(col: usize, line: i32) -> Option<Point> {
        Some(Point::new(Line(line), Column(col)))
    }

    #[test]
    fn osc52_writes_the_clipboard_and_never_reads_it() {
        use alacritty_terminal::vte::ansi::Processor;
        use std::sync::Mutex;

        #[derive(Clone, Default)]
        struct Events(Arc<Mutex<Vec<Event>>>);
        impl EventListener for Events {
            fn send_event(&self, event: Event) {
                self.0.lock().unwrap().push(event);
            }
        }

        let events = Events::default();
        let mut term =
            Term::new(term_config(100), &GridSize { cols: 80, rows: 24 }, events.clone());
        let mut parser: Processor = Processor::new();
        for clipboard in ["c", "p", "s"] {
            parser.advance(&mut term, format!("\x1b]52;{clipboard};?\x07").as_bytes());
            parser.advance(&mut term, format!("\x1b]52;{clipboard};?\x1b\\").as_bytes());
        }
        assert!(events.0.lock().unwrap().is_empty(), "a request to read got through");

        parser.advance(&mut term, b"\x1b]52;c;aGVsbG8=\x07");
        let events = events.0.lock().unwrap();
        assert!(matches!(&events[..], [Event::ClipboardStore(_, text)] if text == "hello"));
    }

    /// What `set_scrollback` relies on in alacritty_terminal.
    #[test]
    fn the_scrollback_of_a_running_terminal_can_change() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::term::TermMode;
        use alacritty_terminal::vte::ansi::Processor;

        let mut term = Term::new(term_config(100), &GridSize { cols: 20, rows: 5 }, VoidListener);
        let mut parser: Processor = Processor::new();
        let print = |term: &mut Term<_>, parser: &mut Processor, lines: std::ops::Range<i32>| {
            for i in lines {
                parser.advance(term, format!("line {i}\r\n").as_bytes());
            }
        };
        let oldest = |term: &Term<VoidListener>| {
            let grid = term.grid();
            grid[Line(-(grid.history_size() as i32))].into_iter().map(|cell| cell.c).collect::<String>()
        };
        // An agent's TUI has asked for the kitty keyboard, and keeps it.
        parser.advance(&mut term, b"\x1b[>1u");
        print(&mut term, &mut parser, 0..200);
        assert_eq!(term.grid().history_size(), 100);

        // Fewer: the oldest go, the view stays within what is left.
        term.scroll_display(Scroll::Top);
        term.set_options(term_config(30));
        assert_eq!((term.grid().history_size(), term.grid().display_offset()), (30, 30));
        assert_eq!(oldest(&term).trim(), "line 166");
        assert!(term.mode().contains(TermMode::DISAMBIGUATE_ESC_CODES));

        // More: nothing comes back, but there is room for what follows. Also
        // for a pane with a full-screen program, which has no history itself.
        parser.advance(&mut term, b"\x1b[?1049h");
        term.set_options(term_config(50));
        assert_eq!(term.grid().history_size(), 0);
        parser.advance(&mut term, b"\x1b[?1049l");
        assert_eq!(term.grid().history_size(), 30);
        print(&mut term, &mut parser, 200..300);
        assert_eq!(term.grid().history_size(), 50);
    }

    #[test]
    fn conpty_parking_never_reaches_the_screen() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut damper = CursorDamper::default();
        // The composer's cursor settles where the application put it.
        assert_eq!(damper.settle(point(3, 9), ms(0)), None);
        assert_eq!(damper.settle(point(3, 9), ms(40)), point(3, 9));
        // A repaint parks it at the top of the painted region for ~20ms.
        assert_eq!(damper.settle(point(0, 0), ms(45)), point(3, 9));
        assert_eq!(damper.settle(point(0, 0), ms(60)), point(3, 9));
        assert_eq!(damper.settle(point(3, 9), ms(65)), point(3, 9));
        // A parking that outlasts the wait is the application's own doing.
        assert_eq!(damper.settle(point(0, 0), ms(70)), point(3, 9));
        assert_eq!(damper.settle(point(0, 0), ms(105)), point(0, 0));
    }

    #[test]
    fn typing_moves_the_cursor_at_once() {
        let t0 = Instant::now();
        let mut damper = CursorDamper::default();
        damper.settle(point(3, 9), t0);
        damper.settle(point(3, 9), t0 + Duration::from_millis(40));
        // A step along the line, and the wide character after it.
        assert_eq!(damper.settle(point(4, 9), t0 + Duration::from_millis(41)), point(4, 9));
        assert_eq!(damper.settle(point(6, 9), t0 + Duration::from_millis(42)), point(6, 9));
        // Hiding the cursor is not a step, so it waits like any other change.
        assert_eq!(damper.settle(None, t0 + Duration::from_millis(43)), point(6, 9));
        assert_eq!(damper.settle(None, t0 + Duration::from_millis(80)), None);
    }

    /// A terminal, and what is seen of its cursor when a frame is drawn.
    struct Screen {
        term: Term<alacritty_terminal::event::VoidListener>,
        parser: alacritty_terminal::vte::ansi::Processor,
        cursor: PaneCursor,
        hidden_counts: bool,
        start: Instant,
        ms: u64,
    }

    impl Screen {
        const SIZE: GridSize = GridSize { cols: 100, rows: 30 };

        fn new() -> Self {
            Self {
                term: Term::new(term_config(100), &Self::SIZE, alacritty_terminal::event::VoidListener),
                parser: Default::default(),
                cursor: PaneCursor::default(),
                hidden_counts: true,
                start: Instant::now(),
                ms: 0,
            }
        }

        /// Claude Code at rest: a cursor of its own in the line for the input, and that of
        /// the terminal hidden in the same place.
        fn with_claude_code() -> Self {
            let mut screen = Self::new();
            screen.write("$ claude\r\n\x1b[?1049h\x1b[2J\x1b[H\x1b[?25l");
            screen.write("\x1b[28;1H\u{276f}\u{a0}\x1b[7m \x1b[27m\x1b[30;1H\x1b[28;3H");
            screen.at(0);
            screen.at(40);
            screen
        }

        fn write(&mut self, text: &str) {
            self.parser.advance(&mut self.term, text.as_bytes());
        }

        /// What a frame shows that is drawn that many milliseconds after the last one.
        fn at(&mut self, after: u64) -> CursorCells {
            self.ms += after;
            let now = self.start + Duration::from_millis(self.ms);
            self.cursor.look_with(self.hidden_counts, &self.term, now)
        }

        fn typing(&mut self, after: u64) -> Option<(usize, usize)> {
            self.at(after).typing
        }
    }

    #[test]
    fn a_hidden_cursor_is_not_drawn_but_says_where_to_compose() {
        let mut screen = Screen::with_claude_code();
        assert_eq!(screen.at(10), CursorCells { block: None, typing: Some((2, 27)) });
        // The program takes what was typed, one wide character and then several.
        screen.write("\x1b[H\r\x1b[2C\x1b[27B\u{3053}\x1b[7m \x1b[27m\x1b[30;1H\x1b[28;5H");
        assert_eq!(screen.at(5), CursorCells { block: None, typing: Some((4, 27)) });
        screen.write("\x1b[H\r\x1b[4C\x1b[27B\u{65e5}\u{672c}\u{8a9e}\x1b[7m \x1b[27m\x1b[30;1H\x1b[28;11H");
        screen.at(5);
        assert_eq!(screen.at(30), CursorCells { block: None, typing: Some((10, 27)) });
        // A cursor that is there, as with CLAUDE_CODE_NATIVE_CURSOR=1.
        screen.write("\x1b[?25h");
        screen.at(5);
        assert_eq!(screen.at(30), CursorCells { block: Some((10, 27)), typing: Some((10, 27)) });
    }

    #[test]
    fn a_hidden_cursor_that_nobody_knows_about_changes_nothing() {
        let mut screen = Screen { hidden_counts: false, ..Screen::new() };
        screen.write("$ claude\r\n");
        screen.at(0);
        assert_eq!(screen.at(30), CursorCells { block: Some((0, 1)), typing: Some((0, 1)) });
        screen.write("\x1b[?25l\x1b[10;20H");
        screen.at(1);
        assert_eq!(screen.at(30), CursorCells { block: None, typing: None });
        screen.write("\x1b[?25h");
        screen.at(1);
        assert_eq!(screen.at(30), CursorCells { block: Some((19, 9)), typing: Some((19, 9)) });
    }

    #[test]
    fn a_working_agent_does_not_carry_the_composed_text_around() {
        let mut screen = Screen::with_claude_code();
        // It turns its wheel, and the cursor passes the top, the wheel and the last line.
        let repaint = ["\x1b[H\r\x1b[24B", "\u{2736}\x1b[7Gt\x1b[10Gi\x1b[30;1H", "\x1b[28;3H"];
        for _ in 0..20 {
            // What it writes may arrive in pieces, with a frame drawn after each.
            for piece in repaint {
                screen.write(piece);
                assert_eq!(screen.at(8), CursorCells { block: None, typing: Some((2, 27)) });
            }
            assert_eq!(screen.typing(60), Some((2, 27)));
        }
        // With synchronized frames, the pieces are not even seen.
        for _ in 0..20 {
            screen.write("\x1b[?2026h");
            for piece in repaint {
                screen.write(piece);
                assert_eq!(screen.typing(40), Some((2, 27)));
            }
            screen.write("\x1b[?2026l");
            assert_eq!(screen.typing(1), Some((2, 27)));
        }
        // The line for the input has moved down for good, and what is composed goes along.
        screen.write("\x1b[27;1H \x1b[29;3H");
        assert_eq!(screen.typing(1), Some((2, 27)));
        assert!(screen.cursor.deadline().is_some(), "a frame is due, whether or not more comes");
        assert_eq!(screen.typing(30), Some((2, 28)));
        assert_eq!(screen.cursor.deadline(), None);
    }

    #[test]
    fn scrolling_back_moves_the_place_to_compose_like_the_cursor() {
        let [shown, hidden] = ["", "\x1b[?25l"].map(|hide| {
            let mut screen = Screen::new();
            (0..60).for_each(|i| screen.write(&format!("line {i}\r\n")));
            screen.write(&format!("{hide}\x1b[20;5H"));
            screen.at(0);
            screen.at(30);
            [Scroll::Delta(5), Scroll::Delta(20), Scroll::Bottom].map(|scroll| {
                screen.term.scroll_display(scroll);
                screen.at(1)
            })
        });
        let places = [Some((4, 24)), Some((4, 44)), Some((4, 19))];
        assert_eq!(shown, places.map(|at| CursorCells { block: at, typing: at }));
        assert_eq!(hidden, places.map(|at| CursorCells { block: None, typing: at }));
    }

    #[test]
    fn copy_mode_has_a_cursor_of_its_own() {
        let mut screen = Screen::with_claude_code();
        screen.term.toggle_vi_mode();
        screen.term.vi_mode_cursor.point = Point::new(Line(3), Column(7));
        // It moves at once, however far.
        assert_eq!(screen.at(1), CursorCells { block: Some((7, 3)), typing: Some((7, 3)) });
        screen.term.vi_mode_cursor.point = Point::new(Line(20), Column(0));
        assert_eq!(screen.at(1), CursorCells { block: Some((0, 20)), typing: Some((0, 20)) });
        screen.term.toggle_vi_mode();
        screen.at(1);
        assert_eq!(screen.at(30), CursorCells { block: None, typing: Some((2, 27)) });
    }

    #[test]
    fn mouse_reporting_left_by_a_dead_program_is_released_once() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut mouse = MouseRequest::default();
        // Claude Code, over ssh, asks for the mouse; the connection drops.
        mouse.touched(true, ms(0));
        // A poll that still saw the shell before ssh started changes nothing.
        assert!(!mouse.orphaned(ms(0)));
        // The shell is back at its prompt.
        assert!(mouse.orphaned(ms(300)));
        assert!(!mouse.orphaned(ms(600)));
    }

    #[test]
    fn a_program_asking_after_the_last_sighting_keeps_the_mouse() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut mouse = MouseRequest::default();
        mouse.touched(true, ms(0));
        // vim starts and asks again before any poll saw the shell in between;
        // the poller's latest sighting is from before that.
        mouse.touched(true, ms(500));
        assert!(!mouse.orphaned(ms(300)));
        assert!(mouse.orphaned(ms(800)));
    }

    #[test]
    fn mouse_reporting_turned_off_needs_no_release() {
        let t0 = Instant::now();
        let mut mouse = MouseRequest::default();
        mouse.touched(true, t0);
        mouse.touched(false, t0 + Duration::from_millis(100));
        assert!(!mouse.orphaned(t0 + Duration::from_millis(300)));
    }

    #[test]
    fn a_pending_position_reports_when_it_is_due() {
        let t0 = Instant::now();
        let mut damper = CursorDamper::default();
        assert_eq!(damper.deadline(), None);
        damper.settle(point(1, 1), t0);
        assert_eq!(damper.deadline(), Some(t0 + CursorDamper::SETTLE));
        damper.settle(point(1, 1), t0 + Duration::from_millis(30));
        assert_eq!(damper.deadline(), None);
    }
}
