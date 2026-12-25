//! Updates for the window: a thread that looks for new versions, and says what there
//! is to tell the user. The window only gets to know the result.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::store::Running;
use super::updater::{Found, Mode, Settled, Updater};
use super::{Failure, Refusal, Version};

/// Yagura starts in peace first.
const START: Duration = Duration::from_secs(10);

/// How often to see whether a day is over. The computer may have slept in between.
const PAUSE: Duration = Duration::from_secs(30 * 60);

const DAY: u64 = 24 * 60 * 60;

/// On so many days yagura asks whether it may update itself. Then it leaves it at that.
const QUESTION_DAYS: u32 = 3;

/// For so long, it does not matter that there is no network. After that, somebody may be
/// keeping new versions from the user.
const SILENCE: u64 = 14 * DAY;

/// What there is to tell the user.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum News {
    /// Whether yagura may update itself.
    Question,
    /// This version is installed when yagura ends.
    Ready(Version),
    /// This one is for the user to install.
    New(Version, ByHand),
    /// It has not become this version.
    NotInstalled(Version),
    /// Something came that was not right.
    Refused(Failure),
    /// It could not find out for a long time whether there is a new version.
    Silence,
}

/// Why yagura does not install a version itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ByHand {
    /// The settings say so.
    Wanted,
    /// It cannot, where it is.
    Place,
    /// It has not worked.
    Failing,
}

/// What the settings file says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Setting {
    /// It cannot be read. Perhaps it says "off".
    Unreadable,
    /// Nothing: it is up to the answer to the question.
    Open,
    Mode(Mode),
}

enum Order {
    /// The settings or the answer have changed.
    Changed,
    LookNow,
    /// The user has seen that something went wrong.
    Seen,
}

/// The part that belongs to the window.
pub struct Updates {
    shared: Arc<Shared>,
    orders: Sender<Order>,
}

struct Shared {
    updater: Updater,
    setting: Mutex<Setting>,
    running: Mutex<Option<Running>>,
    /// Yagura is about to end.
    ends: AtomicBool,
}

impl Shared {
    fn setting(&self) -> Setting {
        *self.setting.lock().unwrap()
    }

    fn mode(&self) -> Mode {
        match self.setting() {
            Setting::Unreadable => Mode::Off,
            Setting::Open => Mode::of(None, self.updater.store().state().answer),
            Setting::Mode(mode) => mode,
        }
    }
}

impl Updates {
    /// None if this yagura does not update itself at all. `tell` gets what there is to
    /// say whenever that changes, and returns whether there is still anybody to tell.
    pub fn start(
        setting: Setting,
        tell: impl Fn(Option<News>) -> bool + Send + 'static,
    ) -> Option<Self> {
        Updater::new().map(|updater| Self::with(updater, setting, START, tell))
    }

    fn with(
        updater: Updater,
        setting: Setting,
        start: Duration,
        tell: impl Fn(Option<News>) -> bool + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            updater,
            setting: Mutex::new(setting),
            running: Mutex::default(),
            ends: AtomicBool::new(false),
        });
        let (orders, inbox) = channel();
        let worker = Worker { shared: shared.clone(), trouble: None };
        std::thread::spawn(move || worker.run(&inbox, start, tell));
        Self { shared, orders }
    }

    pub fn setting(&self) -> Setting {
        self.shared.setting()
    }

    pub fn mode(&self) -> Mode {
        self.shared.mode()
    }

    pub fn set(&self, setting: Setting) {
        let before = std::mem::replace(&mut *self.shared.setting.lock().unwrap(), setting);
        if before != setting {
            self.order(Order::Changed);
        }
    }

    /// Whether yagura may update itself. It counts at once, for all yaguras.
    pub fn answer(&self, yes: bool) {
        self.change(|state| state.answer = Some(yes));
        self.order(if yes { Order::LookNow } else { Order::Changed });
    }

    /// Nothing more about this version.
    pub fn hide(&self, version: Version) {
        self.change(|state| state.hidden = Some(version));
        self.order(Order::Changed);
    }

    pub fn look_now(&self) {
        self.order(Order::LookNow);
    }

    pub fn seen(&self) {
        self.order(Order::Seen);
    }

    fn change(&self, change: impl FnOnce(&mut super::store::State)) {
        if let Err(error) = self.shared.updater.store().change(change) {
            log(format_args!("cannot remember it: {error}"));
        }
    }

    fn order(&self, order: Order) {
        // Without the thread there is nothing to be done about it.
        let _ = self.orders.send(order);
    }

    /// Whether no other yagura runs. As long as one does, nothing is installed.
    pub fn is_alone(&self) -> bool {
        let running = self.shared.running.lock().unwrap();
        running.as_ref().is_none_or(Running::is_alone)
    }

    /// The last thing before yagura ends: installs what is ready. With `restart`, there
    /// is a yagura again after that.
    pub fn finish(&self, restart: bool) {
        self.shared.ends.store(true, Ordering::Relaxed);
        let updater = &self.shared.updater;
        let running = self.shared.running.lock().unwrap().take();
        match running.map(|running| updater.finish(running, self.mode(), restart)) {
            Some(Ok(_)) => {}
            Some(Err(failure)) => log(format_args!("cannot install the new version: {failure:?}")),
            None if restart => updater.start(),
            None => {}
        }
    }
}

struct Worker {
    shared: Arc<Shared>,
    /// What went wrong the last time.
    trouble: Option<News>,
}

impl Worker {
    fn run(mut self, orders: &Receiver<Order>, start: Duration, tell: impl Fn(Option<News>) -> bool) {
        // Has to wait here while the last yagura is being replaced.
        match self.shared.updater.store().enter() {
            Ok(running) => *self.shared.running.lock().unwrap() = Some(running),
            // Then nothing is installed.
            Err(error) => log(format_args!("cannot lock: {error}")),
        }
        self.settle();
        let mut told = None;
        let mut starting = true;
        loop {
            let news = self.news(now());
            if news != told && !tell(news) {
                return;
            }
            told = news;
            match orders.recv_timeout(if starting { start } else { PAUSE }) {
                Ok(Order::Changed) => self.look(now(), true, false),
                Ok(Order::LookNow) => self.look(now(), true, true),
                Ok(Order::Seen) => self.trouble = None,
                Err(RecvTimeoutError::Timeout) => {
                    self.look(now(), starting, false);
                    starting = false;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Finds out whether this is what has become of an update.
    fn settle(&mut self) {
        // The installer for Windows waits for half a minute, and then has to work.
        for _ in 0..120 {
            match self.shared.updater.settle() {
                Ok(Settled::NotYet) => std::thread::sleep(Duration::from_secs(1)),
                Ok(Settled::Failed(version)) => {
                    log(format_args!("{version} was not installed"));
                    self.trouble = Some(News::NotInstalled(version));
                    return;
                }
                Ok(Settled::Updated(version)) => {
                    log(format_args!("this is {version} now"));
                    return;
                }
                Ok(Settled::Nothing) | Err(_) => return,
            }
        }
    }

    /// Looks for a new version if it is time, or if the user wants it now (`must`).
    fn look(&mut self, now: u64, starting: bool, must: bool) {
        if self.shared.setting() == Setting::Unreadable {
            // Perhaps the user is just writing it. What is downloaded can wait for that.
            return;
        }
        let mode = self.shared.mode();
        let updater = &self.shared.updater;
        if mode != Mode::Auto {
            updater.forget();
        }
        if mode == Mode::Off {
            self.trouble = None;
            return;
        }
        if !must && !updater.store().state().is_due(now, starting) {
            return;
        }
        let wanted = || !self.shared.ends.load(Ordering::Relaxed) && self.shared.mode() == mode;
        let result = updater.look_while(mode, now, wanted);
        if let Err(failure) = result {
            log(format_args!("cannot get a new version: {failure:?}"));
        }
        self.trouble = match result {
            // Not every network lets yagura out, and on some days there is none.
            Err(Failure::Network | Failure::Refused(Refusal::NoList)) => {
                let since = now.saturating_sub(updater.store().state().reached);
                (since >= SILENCE).then_some(News::Silence)
            }
            // It tries again tomorrow.
            Err(Failure::Disk(_)) | Ok(_) => None,
            Err(failure) => Some(News::Refused(failure)),
        };
    }

    /// The one thing that the user should know most.
    fn news(&self, now: u64) -> Option<News> {
        let (mode, updater) = (self.shared.mode(), &self.shared.updater);
        let state = updater.store().state();
        if mode == Mode::Off {
            let open = self.shared.setting() == Setting::Open && state.answer.is_none();
            return (open && self.may_ask(state.asked, now / DAY)).then_some(News::Question);
        }
        if let Some(News::NotInstalled(_) | News::Refused(_)) = self.trouble {
            return self.trouble;
        }
        match updater.known(mode) {
            Found::Ready(version) => Some(News::Ready(version)),
            Found::New(version) if state.hidden != Some(version) => {
                let why = match mode {
                    Mode::Notify => ByHand::Wanted,
                    _ if !updater.is_replaceable() => ByHand::Place,
                    _ => ByHand::Failing,
                };
                Some(News::New(version, why))
            }
            _ => self.trouble,
        }
    }

    /// Counts the days on which yagura has asked, not how often.
    fn may_ask(&self, (days, last): (u32, u64), today: u64) -> bool {
        if days > 0 && last == today {
            return true;
        }
        let store = self.shared.updater.store();
        days < QUESTION_DAYS && store.change(|state| state.asked = (days + 1, today)).is_ok()
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

fn log(text: std::fmt::Arguments) {
    crate::diag::log(format_args!("updates: {text}"));
}

#[cfg(test)]
#[path = "../../tests/update/worker.rs"]
pub mod tests;
