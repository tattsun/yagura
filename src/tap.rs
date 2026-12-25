//! Listens in on what a program writes, on its way from the PTY to
//! alacritty_terminal, which keeps to itself what it does not know: the status of the
//! program (see [`crate::status`]), and how to go on with it the next time (see
//! [`crate::recall`]). Nothing of it is changed or held back.

use std::io::{self, Read};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite, Pty};
use polling::{Event as Interest, PollMode, Poller};

use crate::recall::Recalls;
use crate::status::{ANSWER, Records, Scanner, Signal};

/// The PTY of a terminal, with somebody who listens to what is read from it.
///
/// Nobody is told of what there is to hear, however much that may be. yagura looks at
/// the records each time after there was output, as it does at the screen.
pub struct Tap<L> {
    pty: Pty,
    scanner: Scanner,
    records: Arc<Mutex<Records>>,
    recalls: Arc<Mutex<Recalls>>,
    /// Sends the answers, as it does for the terminal.
    listener: L,
}

impl<L: EventListener> Tap<L> {
    pub fn new(
        pty: Pty,
        records: Arc<Mutex<Records>>,
        recalls: Arc<Mutex<Recalls>>,
        listener: L,
    ) -> Self {
        Self { pty, scanner: Scanner::default(), records, recalls, listener }
    }
}

impl<L: EventListener> Read for Tap<L> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.pty.reader().read(buf)?;
        self.scanner.read(&buf[..count], |signal| {
            let mut records = self.records.lock().unwrap();
            match signal {
                // The same way as the answers of the terminal, and ahead of those to
                // what comes after it: a program that gets one to `CSI c` first takes
                // it that there will be none to this.
                Signal::Query => self.listener.send_event(Event::PtyWrite(ANSWER.into())),
                Signal::Report(report) => records.report(report, Instant::now()),
                Signal::Recall(body) => self.recalls.lock().unwrap().report(&body),
                Signal::Prompt => records.ended(Instant::now()),
                Signal::Reset => records.reset(),
            }
        });
        Ok(count)
    }
}

/// All the rest is as it was.
impl<L: EventListener> EventedReadWrite for Tap<L> {
    type Reader = Self;
    type Writer = <Pty as EventedReadWrite>::Writer;

    unsafe fn register(
        &mut self,
        poller: &Arc<Poller>,
        interest: Interest,
        mode: PollMode,
    ) -> io::Result<()> {
        // SAFETY: the caller promises the same to us.
        unsafe { self.pty.register(poller, interest, mode) }
    }

    fn reregister(
        &mut self,
        poller: &Arc<Poller>,
        interest: Interest,
        mode: PollMode,
    ) -> io::Result<()> {
        self.pty.reregister(poller, interest, mode)
    }

    fn deregister(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        self.pty.deregister(poller)
    }

    fn reader(&mut self) -> &mut Self {
        self
    }

    fn writer(&mut self) -> &mut Self::Writer {
        self.pty.writer()
    }
}

impl<L: EventListener> EventedPty for Tap<L> {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.pty.next_child_event()
    }
}

impl<L: EventListener> OnResize for Tap<L> {
    fn on_resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size);
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::Write;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    use alacritty_terminal::event::Notify;
    use alacritty_terminal::event_loop::{EventLoop, Msg, Notifier};
    use alacritty_terminal::sync::FairMutex;
    use alacritty_terminal::term::{Config, Term};
    use alacritty_terminal::tty;

    use super::*;
    use crate::procinfo::{self, Pid};
    use crate::recall::{self, Token};
    use crate::resume::Agent;
    use crate::status::Says;
    use crate::status::tests::encode;
    use crate::term::GridSize;

    #[derive(Clone)]
    struct Ear(Sender<Event>);

    impl EventListener for Ear {
        fn send_event(&self, event: Event) {
            let _ = self.0.send(event);
        }
    }

    /// [`child`] in a terminal.
    struct Running {
        pid: Pid,
        records: Arc<Mutex<Records>>,
        recalls: Arc<Mutex<Recalls>>,
        term: Arc<FairMutex<Term<Ear>>>,
        events: Receiver<Event>,
        notifier: Notifier,
    }

    impl Running {
        fn start() -> Self {
            let program = std::env::current_exe().unwrap().to_str().unwrap().to_string();
            let args = ["tap::tests::child", "--exact", "--ignored", "--nocapture"];
            let shell = tty::Shell::new(program, args.map(String::from).to_vec());
            let mut options = tty::Options { shell: Some(shell), ..tty::Options::default() };
            // There is none if the tests run as root.
            let token = Token::new();
            let known = token.as_ref().map(|token| token.as_str().into());
            options.env.extend(known.map(|token| (recall::VARIABLE.to_string(), token)));
            let size = WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };
            let (sender, events) = channel();
            let ear = Ear(sender);
            let grid = GridSize { cols: 80, rows: 24 };
            let term = Arc::new(FairMutex::new(Term::new(Config::default(), &grid, ear.clone())));
            let records = Arc::new(Mutex::new(Records::default()));
            let recalls = Arc::new(Mutex::new(Recalls::new(token)));
            let pty = tty::new(&options, size, 0).unwrap();
            #[cfg(unix)]
            let pid = pty.child().id();
            #[cfg(windows)]
            let pid = pty.child_watcher().pid().unwrap().get();
            #[cfg(windows)]
            crate::winproc::register_shell(pid);
            let pty = Tap::new(pty, records.clone(), recalls.clone(), ear.clone());
            let event_loop = EventLoop::new(term.clone(), ear, pty, false, false).unwrap();
            let notifier = Notifier(event_loop.channel());
            event_loop.spawn();
            Self { pid: Pid::Local(pid), records, recalls, term, events, notifier }
        }

        /// The message with which it says that, once it does.
        fn says(&self, says: Says) -> String {
            let start = Instant::now();
            loop {
                if let Some(word) = self.records.lock().unwrap().word().filter(|word| word.says == says) {
                    return word.text;
                }
                let screen = || crate::screen_lines(&*self.term.lock()).join("\n");
                assert!(start.elapsed() < Duration::from_secs(20), "never {says:?}:\n{}", screen());
                if let Ok(Event::PtyWrite(text)) = self.events.recv_timeout(Duration::from_millis(20)) {
                    self.notifier.notify(text.into_bytes());
                }
            }
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.notifier.0.send(Msg::Shutdown);
        }
    }

    /// With a real terminal in between, which on Windows has a mind of its own: it lets
    /// reports through, but answers `CSI c` itself, and keeps our answer from the program.
    /// Who asks before reporting anything then takes it that nobody understands.
    #[test]
    fn reports_come_through_the_terminal() {
        let running = Running::start();
        assert_eq!(running.says(Says::Blocked), "Really?");
        // It has said how to go on with it before that.
        let listens = Token::new().is_some();
        let start = Instant::now();
        let its_own = loop {
            let kin = |pid| procinfo::kin(pid, running.pid);
            let id = running.recalls.lock().unwrap().of(Some(Agent::Codex), start, kin);
            // On Windows, it takes a moment until the processes are known.
            if id.is_some() || !listens || start.elapsed() > Duration::from_secs(5) {
                break id;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(its_own.is_some(), listens);
        let mut recalls = running.recalls.lock().unwrap();
        let elsewhere = |pid| procinfo::kin(pid, Pid::Local(1));
        assert_eq!(recalls.of(Some(Agent::Claude), start, elsewhere), None);
        drop(recalls);
        running.notifier.notify(&b"y"[..]);
        let answers = running.says(Says::Done);
        if cfg!(unix) {
            assert_eq!(answers, format!("{ANSWER}\x1b[?6c").escape_debug().to_string());
        }
    }

    /// Not a test, but the program in the one above.
    #[test]
    #[ignore = "started by the test above"]
    fn child() {
        // What the harness writes to need not be the terminal.
        let (input, output) = if cfg!(windows) { ("CONIN$", "CONOUT$") } else { ("/dev/tty", "/dev/tty") };
        let open = |name: &str| File::options().read(true).write(true).open(name).unwrap();
        let (mut input, mut output) = (open(input), open(output));
        make_raw(&input, &output);
        let (got, keys) = channel();
        std::thread::spawn(move || {
            let mut buf = [0; 100];
            while let Ok(count @ 1..) = input.read(&mut buf) {
                let _ = got.send(buf[..count].to_vec());
            }
        });
        let mut say = |text: &str| output.write_all(text.as_bytes()).unwrap();
        if std::env::var_os(recall::VARIABLE).is_some() {
            let id = "0199a213-81c0-7800-8aa1-bbab2a035a53";
            say(&recall::tests::from_here(&["codex", "resume", id]));
        }
        say(&format!("one\x1b]7501;state=blocked:msg={}\x1b\\two\r\n", encode(b"Really?")));
        keys.recv().unwrap();
        say("\x1b]7501;?\x07\x1b[c");
        // What comes after the answer to the second one is too late.
        let mut answers = String::new();
        while !answers.contains("[?") || !answers.ends_with('c') {
            answers += str::from_utf8(&keys.recv().unwrap()).unwrap();
        }
        let answers = answers.escape_debug().to_string();
        say(&format!("\x1b]7501;state=done:msg={}\x07", encode(answers.as_bytes())));
        std::thread::sleep(Duration::from_secs(20));
    }

    /// What is typed comes at once, and as it is.
    #[cfg(unix)]
    fn make_raw(input: &File, _: &File) {
        let input = input.try_clone().unwrap();
        std::process::Command::new("stty").args(["raw", "-echo"]).stdin(input).status().unwrap();
    }

    /// The same, and what is written may contain sequences.
    #[cfg(windows)]
    fn make_raw(input: &File, output: &File) {
        use std::os::windows::io::{AsRawHandle, RawHandle};
        const VIRTUAL_TERMINAL_INPUT: u32 = 0x200;
        const PROCESSED_OUTPUT: u32 = 1;
        const VIRTUAL_TERMINAL_PROCESSING: u32 = 4;
        unsafe extern "system" {
            fn SetConsoleMode(handle: RawHandle, mode: u32) -> i32;
        }
        for (file, mode) in
            [(input, VIRTUAL_TERMINAL_INPUT), (output, PROCESSED_OUTPUT | VIRTUAL_TERMINAL_PROCESSING)]
        {
            // SAFETY: a plain call, with a handle that is open.
            assert_ne!(unsafe { SetConsoleMode(file.as_raw_handle(), mode) }, 0);
        }
    }
}
