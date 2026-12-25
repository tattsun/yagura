//! What was open the last time, and how it comes back: the tabs in their order, how they
//! are split, and the folder and the shell of every pane. Of an agent that ran there, only
//! which one it was (see `resume`). The window is where it was and as large as it was (see
//! `bounds`).
//!
//! Each yagura has a file of its own for that. It is written a moment after something
//! has changed, so it is also there if yagura was killed or the power went off:
//!
//! ```text
//! restore/
//!   gate        held for a moment by a yagura that starts, so that no two take the same
//!   1.lock      held by a yagura as long as it runs
//!   1.toml      what that one has open, see [`Open`]
//!   1.trying    it is bringing back what was in there, and may yet crash with it
//!   1.bad       a file that makes no sense, or that yagura has crashed with
//! ```
//!
//! The locks are those of the system, so they are gone with the process, however it
//! ended. They are on files of their own, because on Windows nobody else could read one
//! that is locked.
//!
//! **Which one is brought back.** The latest that no running yagura has. But if another
//! yagura runs, only one that was left behind by a crash or that is to start again: after
//! a power cut, two that were open come back when yagura is started twice, and otherwise
//! a second window is a new one. When the user has closed all tabs, only the window is
//! left, and any file with tabs goes first.
//!
//! **What must never happen** is that yagura does not start. A file that makes no sense
//! is put aside, one from a later version is left alone, and one that yagura has crashed
//! with is not tried again. All of them mean: start as if there were nothing.
//!
//! **What is not in the file**: what is on the screen, titles that programs have set,
//! arguments, the environment, and where an `ssh` goes. There may be secrets in all of
//! those. [`Open`] has no place for them, and neither does the log, which only gets
//! numbers. On Windows, all of it goes away when the user uninstalls yagura
//! (windows/yagura.iss).

use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

use crate::bounds::{Bounds, Fills};
use crate::diag;
use crate::pane::{Layout, SplitDir};
use crate::resume::{Agent, Id};
use crate::shell::Mark;
use crate::title;
use crate::toml::{self, FromToml, Item, Unknown};
use crate::update::{Lock, open_private};

/// The name of the folder, next to what else yagura writes down.
const FOLDER: &str = "restore";

/// Of the format. Something new in it does not need another one, since what is not known
/// is skipped. Whatever version it is, all later yaguras have to be able to read it.
const VERSION: u64 = 1;

/// What is larger than that was not written by yagura.
const MAX_BYTES: u64 = 1 << 20;
const MAX_PANES: usize = 500;

/// How long nothing has to change until it is written down, unless it goes on changing
/// for so long, and how often that is at most.
const QUIET: Duration = Duration::from_secs(2);
const PAUSE: Duration = Duration::from_secs(10);

/// How often is looked at whether something has changed.
const LOOK: Duration = Duration::from_millis(500);

/// If yagura has not crashed by then, it was not because of what it has brought back.
const SURVIVED: Duration = Duration::from_secs(10);

/// What a crash has left behind is brought back for so long, unless it is the latest.
const LEFT_BEHIND: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// What a yagura has open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Open {
    pub window: Option<Bounds>,
    /// How wide the user has made the sidebar, in logical pixels.
    pub sidebar: Option<f32>,
    /// In the order of the list.
    pub tabs: Vec<Tab>,
    pub active: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    /// Only if the user has given it one.
    pub name: Option<String>,
    /// The root of the project it belongs to. The shell only says a moment after it has
    /// started where it is, and until then the tab has to stay where it was in the list.
    pub project: Option<PathBuf>,
    /// The panes in it are the places in `panes`.
    pub layout: Layout,
    /// The one with the focus.
    pub focus: usize,
    /// In visual order.
    pub panes: Vec<Pane>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pane {
    pub folder: Option<PathBuf>,
    /// None if there is only one kind of shell.
    pub shell: Option<Mark>,
    /// The agent that ran in it, or that the user can still go on with (see `resume`).
    pub agent: Option<Agent>,
    /// Its conversation, if it said which one that was.
    pub conversation: Option<Id>,
}

/// How a yagura has ended. If its file says nothing, it runs or has crashed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ended {
    Quit,
    /// It starts again right away.
    Restart,
}

impl Ended {
    const ALL: [(Self, &str); 2] = [(Self::Quit, "quit"), (Self::Restart, "restart")];
}

/// Why a file is of no use.
#[derive(Debug, PartialEq)]
enum Useless {
    Broken,
    /// It is from a later yagura.
    Newer,
}

impl Open {
    fn to_text(&self, ended: Option<Ended>) -> String {
        let mut text = String::from("# What yagura had open. It writes this itself.\n");
        text += &format!("version = {VERSION}\n");
        if let Some((_, word)) = Ended::ALL.iter().find(|(value, _)| Some(*value) == ended) {
            text += &format!("ended = \"{word}\"\n");
        }
        text += &format!("active = {}\n", self.active);
        if let Some(sidebar) = self.sidebar {
            text += &format!("sidebar = {sidebar}\n");
        }
        if let Some(Bounds { size, frame, at, fills }) = self.window {
            text += "\n[window]\n";
            for (key, pair) in [("size", Some(size)), ("frame", Some(frame)), ("at", at)] {
                if let Some((a, b)) = pair {
                    text += &format!("{key} = [{a}, {b}]\n");
                }
            }
            if let Some((_, word)) = Fills::ALL.iter().find(|(value, _)| Some(*value) == fills) {
                text += &format!("fills = \"{word}\"\n");
            }
        }
        for tab in &self.tabs {
            text += "\n[[tabs]]\n";
            let mut set = |key: &str, value: Option<&str>| {
                if let Some(value) = value {
                    text += &format!("{key} = {}\n", quoted(value));
                }
            };
            set("name", tab.name.as_deref());
            // Nothing stands for a path that is not Unicode: a similar one would be
            // another one.
            set("project", tab.project.as_deref().and_then(Path::to_str));
            let mut words = Vec::new();
            write_layout(&tab.layout, &mut words);
            let words: Vec<String> = words.iter().map(|word| quoted(word)).collect();
            text += &format!("layout = [{}]\nfocus = {}\n", words.join(", "), tab.focus);
            for pane in &tab.panes {
                text += "\n[[tabs.panes]]\n";
                let mut set = |key: &str, value: Option<&str>| {
                    if let Some(value) = value {
                        text += &format!("{key} = {}\n", quoted(value));
                    }
                };
                set("folder", pane.folder.as_deref().and_then(Path::to_str));
                if let Some(Mark { name, program, distro }) = &pane.shell {
                    set("shell", Some(name));
                    set("program", program.as_deref());
                    set("distro", distro.as_deref());
                }
                set("agent", pane.agent.map(Agent::program));
                set("conversation", pane.conversation.as_ref().map(Id::as_str));
            }
        }
        text
    }

    /// Has the panes start in `home` whose folder is gone. Returns how many there are.
    /// `on_host`: whether yagura itself can look for the folder of a pane.
    pub fn leave_gone_folders(
        &mut self,
        home: Option<&Path>,
        on_host: impl Fn(&Pane) -> bool,
        there: impl FnOnce(HashSet<PathBuf>) -> HashSet<PathBuf>,
    ) -> usize {
        let panes = || self.tabs.iter().flat_map(|tab| &tab.panes).filter(|pane| on_host(pane));
        let folders = panes().filter_map(|pane| pane.folder.clone());
        // A path like `app` would depend on where yagura was started.
        let there = there(folders.filter(|folder| folder.is_absolute()).collect());
        let mut gone = 0;
        for tab in &mut self.tabs {
            let mut at_home = 0;
            for pane in tab.panes.iter_mut().filter(|pane| on_host(pane)) {
                if pane.folder.as_ref().is_none_or(|folder| !there.contains(folder)) {
                    gone += usize::from(pane.folder.is_some());
                    pane.folder = home.map(Path::to_path_buf);
                    // Its conversation belongs to that folder.
                    (pane.agent, pane.conversation) = (None, None);
                    at_home += 1;
                }
            }
            // Or else it would only get there when its shell says so, and several of them
            // would leave their places in the list one after the other.
            if at_home == tab.panes.len() {
                tab.project = home.map(Path::to_path_buf);
            }
        }
        gone
    }

    fn read(text: &str) -> Result<(Self, Option<Ended>), Useless> {
        Self::read_toml(text).unwrap_or(Err(Useless::Broken))
    }

    fn read_toml(text: &str) -> toml::Result<Result<(Self, Option<Ended>), Useless>> {
        // What is not known is from a later version, and does no harm.
        let unknown = &mut Vec::new();
        let mut table = toml::parse(text)?;
        let mut version = 0;
        table.read("version", &mut version, unknown)?;
        if version != VERSION {
            return Ok(Err(if version > VERSION { Useless::Newer } else { Useless::Broken }));
        }
        let (mut ended, mut active) = (String::new(), 0);
        let mut tabs: Vec<Tab> = Vec::new();
        table.read("ended", &mut ended, unknown)?;
        table.read("active", &mut active, unknown)?;
        table.read("tabs", &mut tabs, unknown)?;
        let (mut window, mut sidebar) = (Window(None), None);
        table.read("window", &mut window, unknown)?;
        table.read("sidebar", &mut sidebar, unknown)?;
        let mut panes = 0;
        tabs.retain(|tab| {
            panes += tab.panes.len();
            !tab.panes.is_empty() && panes <= MAX_PANES
        });
        let ended = Ended::ALL.iter().find(|(_, word)| *word == ended).map(|(ended, _)| *ended);
        Ok(Ok((Self { window: window.0, sidebar, tabs, active }, ended)))
    }
}

/// None if there can be no such window.
struct Window(Option<Bounds>);

impl FromToml for Window {
    fn from_toml(item: Item, unknown: &mut Vec<Unknown>) -> toml::Result<Self> {
        let mut table = item.into_table()?;
        let mut pairs = [None; 3];
        for (key, pair) in ["size", "frame", "at"].into_iter().zip(&mut pairs) {
            let mut both = Vec::<f32>::new();
            table.read(key, &mut both, unknown)?;
            if let [a, b] = both[..]
                && a.abs().max(b.abs()) < 100_000.0
            {
                *pair = Some((a, b));
            }
        }
        let [size, frame, at] = pairs;
        let mut fills = String::new();
        table.read("fills", &mut fills, unknown)?;
        let fills = Fills::ALL.iter().find(|(_, word)| *word == fills).map(|(fills, _)| *fills);
        Ok(Self(size.map(|size| Bounds { size, frame: frame.unwrap_or_default(), at, fills })))
    }
}

impl FromToml for Tab {
    fn from_toml(item: Item, unknown: &mut Vec<Unknown>) -> toml::Result<Self> {
        let mut table = item.into_table()?;
        let (mut name, mut project) = (String::new(), None::<String>);
        let (mut layout, mut focus) = (Vec::<String>::new(), 0);
        let mut panes = Vec::new();
        table.read("name", &mut name, unknown)?;
        table.read("project", &mut project, unknown)?;
        table.read("layout", &mut layout, unknown)?;
        table.read("focus", &mut focus, unknown)?;
        table.read("panes", &mut panes, unknown)?;
        // As if the user had typed it.
        let name = Some(title::sanitize(&name)).filter(|name| !name.is_empty());
        let layout = read_layout(&layout, panes.len());
        Ok(Self { name, project: project.map(PathBuf::from), layout, focus, panes })
    }
}

impl FromToml for Pane {
    fn from_toml(item: Item, unknown: &mut Vec<Unknown>) -> toml::Result<Self> {
        let mut table = item.into_table()?;
        let (mut folder, mut shell) = (None::<String>, None);
        let (mut program, mut distro) = (None, None);
        let (mut agent, mut conversation) = (None::<String>, None::<String>);
        table.read("folder", &mut folder, unknown)?;
        table.read("shell", &mut shell, unknown)?;
        table.read("program", &mut program, unknown)?;
        table.read("distro", &mut distro, unknown)?;
        table.read("agent", &mut agent, unknown)?;
        table.read("conversation", &mut conversation, unknown)?;
        let shell = shell.map(|name| Mark { name, program, distro });
        // Whatever else it says, this is all that can come of it.
        let agent = agent.as_deref().and_then(Agent::of);
        let conversation = conversation.as_deref().and_then(Id::of);
        Ok(Self { folder: folder.map(PathBuf::from), shell, agent, conversation })
    }
}

/// A string in TOML.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out += &format!("\\u{:04X}", u32::from(c)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A split, then what is in its first half, then what is in the other one:
/// `beside 0.5`, `pane`, `pane`.
fn write_layout(layout: &Layout, words: &mut Vec<String>) {
    match layout {
        Layout::Leaf(_) => words.push("pane".into()),
        Layout::Split { dir, ratio, a, b } => {
            let dir = match dir {
                SplitDir::SideBySide => "beside",
                SplitDir::Stacked => "below",
            };
            words.push(format!("{dir} {ratio}"));
            write_layout(a, words);
            write_layout(b, words);
        }
    }
}

/// If the words make no sense, or not for so many panes, those are next to each other.
fn read_layout(words: &[String], panes: usize) -> Layout {
    fn part<'a>(words: &mut impl Iterator<Item = &'a str>, panes: &mut u64) -> Option<Layout> {
        let mut word = words.next()?.split(' ');
        let dir = match word.next()? {
            "pane" => {
                *panes += 1;
                return Some(Layout::Leaf(*panes - 1));
            }
            "beside" => SplitDir::SideBySide,
            "below" => SplitDir::Stacked,
            _ => return None,
        };
        let ratio = word.next()?.parse().ok().filter(|ratio: &f32| ratio.is_finite())?;
        let ratio = ratio.clamp(0.001, 0.999);
        let (a, b) = (part(words, panes)?, part(words, panes)?);
        Some(Layout::Split { dir, ratio, a: Box::new(a), b: Box::new(b) })
    }
    // So many also keep it from going too deep.
    if words.len() == 2 * panes.min(MAX_PANES) - usize::from(panes > 0) {
        let mut words = words.iter().map(String::as_str);
        let mut count = 0;
        if let Some(layout) = part(&mut words, &mut count)
            && count == panes as u64
        {
            return layout;
        }
    }
    // Those of a tab with more are not opened, but a row of them is as deep as it is long.
    Layout::side_by_side(0..panes.clamp(1, MAX_PANES) as u64)
}

/// Which of these folders are there. One on a share that does not answer in time counts
/// as gone, or else yagura would hang, and so would the shell.
pub fn there(folders: HashSet<PathBuf>) -> HashSet<PathBuf> {
    there_within(folders, Duration::from_secs(1), |folder| folder.is_dir())
}

fn there_within(
    folders: HashSet<PathBuf>,
    patience: Duration,
    is_there: impl Fn(&Path) -> bool + Copy + Send + 'static,
) -> HashSet<PathBuf> {
    let (tell, answers) = channel();
    let mut asked = 0;
    for folder in folders {
        let tell = tell.clone();
        // One each, because any of them may be stuck.
        let thread = std::thread::Builder::new().stack_size(128 * 1024);
        let ask = move || tell.send(is_there(&folder).then_some(folder));
        asked += usize::from(thread.spawn(ask).is_ok());
    }
    let until = Instant::now() + patience;
    let answer = |_| answers.recv_timeout(until.saturating_duration_since(Instant::now())).ok();
    (0..asked).map_while(answer).flatten().collect()
}

/// The number that this yagura has, with its files, until this is gone.
struct Place {
    folder: PathBuf,
    number: u32,
    _lock: Lock,
}

/// A file that no running yagura has.
struct Found {
    place: Place,
    written: SystemTime,
    open: Open,
    ended: Option<Ended>,
}

impl Place {
    /// Finds a number for this yagura, and what it brings back, if it is to do that.
    fn take(folder: &Path, bring_back: bool) -> io::Result<(Self, Option<Open>)> {
        open_private(folder)?;
        let _gate = gate(folder)?;
        let numbers = numbers(folder)?;
        let mut others = false;
        let (mut found, mut empty) = (Vec::new(), None);
        for &number in &numbers {
            let Some(_lock) = Lock::take(&folder.join(format!("{number}.lock")))? else {
                others = true;
                continue;
            };
            let place = Self { folder: folder.into(), number, _lock };
            match place.look() {
                Ok(Some((written, open, ended))) => {
                    found.push(Found { place, written, open, ended });
                }
                Ok(None) => empty = empty.or(Some(place)),
                Err(why) => diag::log(format_args!("restore: left {number} alone: {why}")),
            }
        }
        if bring_back {
            let last = |file: &Found| std::cmp::Reverse(file.written);
            found.sort_by_key(|file| (file.open.tabs.is_empty(), last(file)));
            let wanted = |file: &Found| !others || file.ended != Some(Ended::Quit);
            if let Some(at) = found.iter().position(wanted) {
                let Found { place, open, .. } = found.remove(at);
                for file in &found {
                    let old = file.written.elapsed().is_ok_and(|age| age > LEFT_BEHIND);
                    if !others && (file.ended == Some(Ended::Quit) || old) {
                        file.place.forget();
                    }
                }
                return Ok((place, Some(open)));
            }
        }
        if let Some(place) = empty {
            return Ok((place, None));
        }
        // Not one of those above, even if there is nothing to be read from it.
        for number in (1..).filter(|number| !numbers.contains(number)) {
            if let Some(_lock) = Lock::take(&folder.join(format!("{number}.lock")))? {
                return Ok((Self { folder: folder.into(), number, _lock }, None));
            }
        }
        unreachable!()
    }

    fn file(&self, kind: &str) -> PathBuf {
        self.folder.join(format!("{}.{kind}", self.number))
    }

    /// What was written down here. An error means that it is not ours to touch.
    fn look(&self) -> io::Result<Option<(SystemTime, Open, Option<Ended>)>> {
        let path = self.file("toml");
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if self.file("trying").exists() {
            self.put_aside("yagura has crashed with it")?;
            return Ok(None);
        }
        let written = file.metadata()?.modified()?;
        let mut text = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut text)?;
        let text = String::from_utf8(text).ok().filter(|text| text.len() as u64 <= MAX_BYTES);
        match text.map_or(Err(Useless::Broken), |text| Open::read(&text)) {
            Ok((open, ended)) if !open.tabs.is_empty() || open.window.is_some() => {
                Ok(Some((written, open, ended)))
            }
            Err(Useless::Newer) => Err(io::Error::other("it is from a later version")),
            Ok(_) | Err(Useless::Broken) => {
                self.put_aside("it makes no sense")?;
                Ok(None)
            }
        }
    }

    /// Keeps a file that is not brought back, in case somebody wants to have a look at it.
    fn put_aside(&self, why: &str) -> io::Result<()> {
        diag::log(format_args!("restore: put {} aside: {why}", self.number));
        fs::rename(self.file("toml"), self.file("bad"))?;
        self.survived();
        Ok(())
    }

    /// To be called before anything is brought back. If yagura then ends before
    /// [`Self::survived`], that is not tried again.
    fn trying(&self) {
        let _ = File::create(self.file("trying"));
    }

    fn survived(&self) {
        let _ = fs::remove_file(self.file("trying"));
    }

    /// From one moment to the next: whenever yagura is killed, either the old file is
    /// there or the new one.
    fn write(&self, open: &Open, ended: Option<Ended>) -> io::Result<()> {
        let new = self.file("new");
        let _ = fs::remove_file(&new);
        let mut options = File::options();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.write(true).create_new(true).open(&new)?;
        file.write_all(open.to_text(ended).as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(new, self.file("toml"))
    }

    /// Like [`Self::write`]. On Windows, another program may have the file open for a
    /// moment, to look for viruses or to make a copy.
    fn write_down(&self, open: &Open, ended: Option<Ended>) {
        for wait in [50, 200, 500, 0] {
            match self.write(open, ended) {
                Ok(()) => return,
                Err(error) if wait == 0 => {
                    diag::log(format_args!("restore: cannot write it down: {error}"));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(wait)),
            }
        }
    }

    fn forget(&self) {
        for kind in ["toml", "new", "bad", "trying"] {
            let _ = fs::remove_file(self.file(kind));
        }
    }
}

/// Only for one at a time, and only for a moment. So if it takes long, something is wrong.
fn gate(folder: &Path) -> io::Result<Lock> {
    let until = Instant::now() + Duration::from_secs(1);
    loop {
        match Lock::take(&folder.join("gate"))? {
            Some(lock) => return Ok(lock),
            None if Instant::now() > until => return Err(io::ErrorKind::TimedOut.into()),
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// Those that there are files of.
fn numbers(folder: &Path) -> io::Result<BTreeSet<u32>> {
    let names = fs::read_dir(folder)?.flatten().map(|entry| entry.file_name());
    let number = |name: std::ffi::OsString| name.to_str()?.split_once('.')?.0.parse().ok();
    Ok(names.filter_map(number).filter(|number| *number > 0).collect())
}

/// Deletes what is written down, apart from what belongs to other yaguras that run. They
/// have the same settings file, and see to it themselves.
fn forget_all(folder: &Path) -> io::Result<()> {
    if !folder.exists() {
        return Ok(());
    }
    let _gate = gate(folder)?;
    for number in numbers(folder)? {
        if let Some(_lock) = Lock::take(&folder.join(format!("{number}.lock")))? {
            Place { folder: folder.into(), number, _lock }.forget();
        }
    }
    Ok(())
}

/// What is left of a yagura that ends.
pub enum Last {
    /// This comes back. Without tabs if the user has closed them all.
    Open(Open, Ended),
    Nothing,
    /// What is written down already.
    AsItWas,
}

enum Order {
    Write(Open),
    /// What was written down is about to be brought back.
    Try(Sender<()>),
    /// Says something when it is done.
    End(Last, Sender<()>),
}

/// Writes down what there is to bring back, on a thread of its own: the disk may be slow.
#[derive(Default)]
pub struct Keeper {
    folder: Option<PathBuf>,
    /// None: nothing is written down.
    writer: Option<Sender<Order>>,
    /// As long as nobody knows what the user wants.
    paused: bool,
    rhythm: Rhythm,
}

impl Keeper {
    /// What the `setting` says, or None if it cannot be read. Returns what there is to
    /// bring back too, unless the user wants to start with nothing (`afresh`).
    pub fn start(setting: Option<bool>, afresh: bool) -> (Self, Option<Open>) {
        let folder = crate::project_colors::directory().map(|folder| folder.join(FOLDER));
        Self::start_in(folder, setting, afresh)
    }

    fn start_in(
        folder: Option<PathBuf>,
        setting: Option<bool>,
        afresh: bool,
    ) -> (Self, Option<Open>) {
        let mut keeper = Self { folder, ..Self::default() };
        // Without the setting, what is there is still brought back. It is there because
        // the user had nothing against it.
        let open = if setting == Some(false) { None } else { keeper.begin(!afresh) };
        keeper.set(setting);
        (keeper, open)
    }

    /// Takes in what the setting says now.
    pub fn set(&mut self, setting: Option<bool>) {
        self.paused = setting.is_none();
        match setting {
            Some(true) if self.writer.is_none() => {
                self.begin(false);
            }
            Some(false) => {
                self.end(Last::Nothing);
                if let Some(Err(error)) = self.folder.as_deref().map(forget_all) {
                    diag::log(format_args!("restore: cannot delete it: {error}"));
                }
            }
            _ => {}
        }
    }

    /// Whether what is open now will come back.
    pub fn is_on(&self) -> bool {
        self.writer.is_some() && !self.paused
    }

    fn begin(&mut self, bring_back: bool) -> Option<Open> {
        let (place, open) = match Place::take(self.folder.as_deref()?, bring_back) {
            Ok(place) => place,
            Err(error) => {
                diag::log(format_args!("restore: not possible: {error}"));
                return None;
            }
        };
        let (writer, orders) = channel();
        std::thread::spawn(move || write_down(place, &orders));
        self.writer = Some(writer);
        self.rhythm = Rhythm::default();
        open
    }

    /// To be called right before the tabs are brought back. If yagura crashes with them, that
    /// is not tried again.
    pub fn trying(&self) {
        self.tell(Order::Try);
    }

    /// Returns when it is done. But not never, if the disk does not answer.
    fn tell(&self, order: impl FnOnce(Sender<()>) -> Order) {
        let Some(writer) = &self.writer else { return };
        let (tell, done) = channel();
        let _ = writer.send(order(tell));
        if done.recv_timeout(Duration::from_secs(5)) == Err(RecvTimeoutError::Timeout) {
            diag::log("restore: could not write it down in time");
        }
    }

    /// Whether to call [`Self::saw`] now. It is the user who changes what is open, so that
    /// need not be often.
    pub fn wants_to_see(&mut self, now: Instant) -> bool {
        self.is_on() && self.rhythm.wants_to_see(now)
    }

    pub fn saw(&mut self, open: Open, now: Instant) {
        if let (Some(writer), Some(open)) = (&self.writer, self.rhythm.saw(open, now)) {
            let _ = writer.send(Order::Write(open));
        }
    }

    /// When to call [`Self::wants_to_see`] again, even if nothing happens until then.
    pub fn deadline(&self) -> Option<Instant> {
        self.rhythm.deadline().filter(|_| self.is_on())
    }

    /// The last thing. When this returns, another yagura can bring back what is written
    /// down.
    pub fn end(&mut self, last: Last) {
        let last = if self.paused { Last::AsItWas } else { last };
        self.tell(|done| Order::End(last, done));
        self.writer = None;
    }
}

/// The thread of a [`Keeper`].
fn write_down(place: Place, orders: &Receiver<Order>) {
    let mut survived: Option<Instant> = None;
    loop {
        let order = match survived {
            Some(at) => orders.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => orders.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match order {
            Ok(Order::Write(open)) => place.write_down(&open, None),
            Ok(Order::Try(done)) => {
                place.trying();
                survived = Some(Instant::now() + SURVIVED);
                let _ = done.send(());
            }
            Ok(Order::End(last, done)) => {
                match last {
                    Last::Open(open, ended) => place.write_down(&open, Some(ended)),
                    Last::Nothing => place.forget(),
                    Last::AsItWas => {}
                }
                place.survived();
                drop(place);
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                place.survived();
                survived = None;
            }
            // Yagura crashes. Whatever is written down stays, and so does the mark.
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// When something is written down.
#[derive(Default)]
struct Rhythm {
    looked: Option<Instant>,
    /// It was too early to look again.
    owed: bool,
    /// What there was then, and since when.
    seen: Option<(Open, Instant)>,
    written: Option<(Open, Instant)>,
    /// Since when these two are not the same.
    behind: Option<Instant>,
}

impl Rhythm {
    fn wants_to_see(&mut self, now: Instant) -> bool {
        self.owed = self.looked.is_some_and(|at| now < at + LOOK);
        !self.owed
    }

    /// Returns what to write now.
    fn saw(&mut self, open: Open, now: Instant) -> Option<Open> {
        self.looked = Some(now);
        if self.seen.as_ref().is_none_or(|(seen, _)| *seen != open) {
            self.seen = Some((open, now));
        }
        let (seen, _) = self.seen.as_ref()?;
        if self.written.as_ref().is_some_and(|(written, _)| written == seen) {
            self.behind = None;
            return None;
        }
        self.behind.get_or_insert(now);
        if self.due().is_some_and(|due| now < due) {
            return None;
        }
        self.behind = None;
        self.written = Some((seen.clone(), now));
        Some(seen.clone())
    }

    fn due(&self) -> Option<Instant> {
        let (_, changed) = self.seen.as_ref()?;
        let due = (*changed + QUIET).min(self.behind? + PAUSE);
        Some(self.written.as_ref().map_or(due, |(_, at)| due.max(*at + PAUSE)))
    }

    fn deadline(&self) -> Option<Instant> {
        let earliest = self.looked? + LOOK;
        let look = self.owed.then_some(earliest);
        look.into_iter().chain(self.due().map(|due| due.max(earliest))).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder that goes away at the end.
    struct Lab(PathBuf);

    impl Lab {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir()
                .join(format!("yagura-restore-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir(&folder).unwrap();
            Self(folder)
        }

        fn restore(&self) -> PathBuf {
            self.0.join("state/restore")
        }

        fn file(&self, name: &str) -> PathBuf {
            self.restore().join(name)
        }

        /// As when yagura starts.
        fn start(&self) -> (Place, Option<Open>) {
            Place::take(&self.restore(), true).unwrap()
        }

        /// As if this one had been running and had ended like that.
        fn leave(&self, open: &Open, ended: Option<Ended>, age: u64) {
            let (place, _) = Place::take(&self.restore(), false).unwrap();
            place.write(open, ended).unwrap();
            let file = File::options().write(true).open(place.file("toml")).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        }

        fn names(&self) -> Vec<String> {
            let entries = fs::read_dir(self.restore()).unwrap().flatten();
            let mut names: Vec<String> =
                entries.map(|entry| entry.file_name().into_string().unwrap()).collect();
            names.sort();
            names.retain(|name| name != "gate" && !name.ends_with(".lock"));
            names
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn pane(folder: &str) -> Pane {
        Pane { folder: Some(folder.into()), ..Pane::default() }
    }

    /// One tab with one pane there.
    fn one(folder: &str) -> Open {
        let layout = Layout::Leaf(0);
        let panes = vec![pane(folder)];
        let tab = Tab { name: None, project: Some(folder.into()), layout, focus: 0, panes };
        Open { tabs: vec![tab], ..Open::default() }
    }

    fn window() -> Bounds {
        let fills = Some(Fills::Maximized);
        Bounds { size: (1240.0, 760.5), frame: (16.0, 39.0), at: Some((-1920.0, 25.0)), fills }
    }

    fn everything() -> Open {
        let split = |dir, ratio, a, b| Layout::Split { dir, ratio, a: Box::new(a), b: Box::new(b) };
        let mark = |name: &str, program: Option<&str>, distro: Option<&str>| {
            let (program, distro) = (program.map(String::from), distro.map(String::from));
            Some(Mark { name: name.into(), program, distro })
        };
        let below = split(SplitDir::Stacked, 0.337_123_4, Layout::Leaf(1), Layout::Leaf(2));
        let first = Tab {
            name: Some("櫓 \"api\" \\ 1".into()),
            project: Some("/home/me/app".into()),
            layout: split(SplitDir::SideBySide, 0.5, Layout::Leaf(0), below),
            focus: 2,
            panes: vec![
                pane("/home/me/app"),
                Pane {
                    folder: Some(r"C:\Users\me\app".into()),
                    shell: mark("PS7", Some("pwsh.exe"), None),
                    agent: Some(Agent::Codex),
                    conversation: Id::of("0199a213-81c0-7800-8aa1-bbab2a035a53"),
                },
                Pane {
                    folder: None,
                    shell: mark("Ubuntu", None, Some("Ubuntu")),
                    agent: Some(Agent::Claude),
                    conversation: None,
                },
            ],
        };
        // Whatever a directory can be called.
        let odd = one("/home/me/a\nb\t\"c\" = 1 # \u{1b}[31m\u{7f}日本 🦀\\");
        let tabs = [vec![first], odd.tabs, one("/home/me").tabs].concat();
        Open { window: Some(window()), sidebar: Some(310.5), tabs, active: 1 }
    }

    #[test]
    fn what_was_open_comes_back() {
        for ended in [None, Some(Ended::Quit), Some(Ended::Restart)] {
            let open = everything();
            assert_eq!(Open::read(&open.to_text(ended)), Ok((open, ended)));
        }
        let text = "\
# What yagura had open. It writes this itself.
version = 1
ended = \"restart\"
active = 0

[[tabs]]
project = \"/home/me/app\"
layout = [\"pane\"]
focus = 0

[[tabs.panes]]
folder = \"/home/me/app\"
";
        assert_eq!(one("/home/me/app").to_text(Some(Ended::Restart)), text);
    }

    /// The files of this version, for all later ones. What they are read as may not
    /// change, so neither may this test.
    #[test]
    fn files_of_version_1_can_always_be_read() {
        let text = "\
            version = 1\nended = \"quit\"\nactive = 1\nlater = { x = 1 }\n\
            [[tabs]]\nname = \"api\"\nproject = \"/home/me/app\"\nzoomed = true\n\
            layout = [\"beside 0.25\", \"pane\", \"below 0.5\", \"pane\", \"pane\"]\nfocus = 1\n\
            [[tabs.panes]]\nfolder = \"/home/me/app\"\nsize = [80, 24]\n\
            [[tabs.panes]]\nfolder = 'C:\\app'\nshell = \"PowerShell\"\nprogram = \"pwsh.exe\"\n\
            [[tabs.panes]]\nshell = \"Ubuntu\"\ndistro = \"Ubuntu\"\n\
            [[tabs]]\nlayout = [\"pane\"]\nfocus = 0\n\
            [[tabs.panes]]\n";
        let (open, ended) = Open::read(text).unwrap();
        assert_eq!((ended, open.active, open.tabs.len()), (Some(Ended::Quit), 1, 2));
        let tab = &open.tabs[0];
        assert_eq!((tab.name.as_deref(), tab.focus), (Some("api"), 1));
        assert_eq!(tab.project.as_deref(), Some(Path::new("/home/me/app")));
        let Layout::Split { dir: SplitDir::SideBySide, ratio: 0.25, a, b } = &tab.layout else {
            panic!("{:?}", tab.layout);
        };
        assert_eq!(**a, Layout::Leaf(0));
        assert!(matches!(**b, Layout::Split { dir: SplitDir::Stacked, ratio: 0.5, .. }));
        let mark = tab.panes[1].shell.clone().unwrap();
        assert_eq!((&*mark.name, mark.program.as_deref()), ("PowerShell", Some("pwsh.exe")));
        assert_eq!(tab.panes[1].folder.as_deref(), Some(Path::new(r"C:\app")));
        let mark = tab.panes[2].shell.clone().unwrap();
        assert_eq!((mark.program, mark.distro.as_deref()), (None, Some("Ubuntu")));
        assert_eq!(open.tabs[1].panes, [Pane::default()]);
    }

    /// Somebody may have changed the file, or a later yagura may know more of them.
    #[test]
    fn only_agents_that_are_known_come_back() {
        let read = |agent: &str| {
            let text = one("/home/me/app").to_text(None) + &format!("agent = {agent}\n");
            Open::read(&text).map(|(open, _)| open.tabs[0].panes[0].agent)
        };
        assert_eq!(read("\"claude\""), Ok(Some(Agent::Claude)));
        for other in ["\"gemini\"", "\"claude; ls\"", "\"\"", "\"/tmp/claude\""] {
            assert_eq!(read(other), Ok(None), "{other}");
        }
        assert_eq!(read("[\"claude\"]"), Err(Useless::Broken));
    }

    #[test]
    fn a_conversation_is_a_uuid() {
        let read = |id: &str| {
            let text = one("/home/me/app").to_text(None);
            let text = text + &format!("agent = \"codex\"\nconversation = \"{id}\"\n");
            let pane = Open::read(&text).unwrap().0.tabs[0].panes[0].clone();
            assert_eq!(pane.agent, Some(Agent::Codex));
            pane.conversation
        };
        let id = "0199a213-81c0-7800-8aa1-bbab2a035a53";
        assert_eq!(read(id).unwrap().as_str(), id);
        for other in ["", "1", "--last", "0199a213-81c0-7800-8aa1-bbab2a035a5; ls"] {
            assert_eq!(read(other), None, "{other}");
        }
    }

    #[test]
    fn a_window_that_cannot_be_is_left_out() {
        let read = |window: &str| {
            let text = format!("version = 1\nsidebar = 300\n[window]\n{window}\n");
            let (open, _) = Open::read(&(text + "[[tabs]]\n[[tabs.panes]]\n")).unwrap();
            assert_eq!((open.sidebar, open.tabs.len()), (Some(300.0), 1));
            open.window
        };
        let normal = Bounds { size: (900.0, 600.5), frame: (0.0, 0.0), at: None, fills: None };
        assert_eq!(read("size = [900, 600.5]"), Some(normal));
        let whole = "size = [900, 600.5]\nframe = [2, 30]\nat = [-5, 7]\nfills = \"fullscreen\"";
        let (frame, at, fills) = ((2.0, 30.0), Some((-5.0, 7.0)), Some(Fills::Fullscreen));
        assert_eq!(read(whole), Some(Bounds { frame, at, fills, ..normal }));
        // It opens without what is not known.
        for odd in ["at = [1]", "at = []", "at = [1, 1e9]", "fills = 'both'", "frame = [1, 2, 3]"] {
            assert_eq!(read(&format!("size = [900, 600.5]\n{odd}")), Some(normal), "{odd}");
        }
        for odd in ["", "at = [1, 2]", "size = [900]", "size = [900, 1e30]"] {
            assert_eq!(read(odd), None, "{odd}");
        }
    }

    #[test]
    fn half_a_file_does_no_harm() {
        let lab = Lab::new("half");
        let text = everything().to_text(None);
        for end in 0..=text.len() {
            let bytes = &text.as_bytes()[..end];
            if let Ok(text) = std::str::from_utf8(bytes)
                && let Ok((open, _)) = Open::read(text)
            {
                // As far as it goes. There are as many places as panes.
                for tab in &open.tabs {
                    assert_eq!(tab.layout.leaves().len(), tab.panes.len());
                }
            }
            // On the disk, for some of them.
            if end % 97 == 0 || end + 2 > text.len() {
                lab.leave(&one("/home/me"), None, 0);
                fs::write(lab.file("1.toml"), bytes).unwrap();
                let (place, open) = lab.start();
                assert_eq!(place.number, 1);
                assert_eq!(open.is_some(), !lab.names().contains(&"1.bad".into()), "{end}");
                place.forget();
            }
        }
    }

    #[test]
    fn nonsense_is_put_aside() {
        let lab = Lab::new("nonsense");
        let huge = format!("version = 1\n# {}\n", "x".repeat(MAX_BYTES as usize));
        for bytes in [
            &b""[..],
            b"\0\0\0\0\0\0\0\0",
            b"\xff\xfe",
            b"version = 1",
            b"version = 0\n[[tabs]]\n[[tabs.panes]]",
            b"version = \"1\"",
            b"version = 1\ntabs = 1",
            b"version = 1\nactive = -1\n[[tabs]]\n[[tabs.panes]]",
            b"version = 1\n[[tabs]]\nlayout = [\"pane\"]",
            huge.as_bytes(),
        ] {
            lab.leave(&one("/home/me"), None, 0);
            fs::write(lab.file("1.toml"), bytes).unwrap();
            let (place, open) = lab.start();
            assert_eq!((place.number, open), (1, None));
            assert_eq!(lab.names(), ["1.bad"]);
            assert_eq!(fs::read(lab.file("1.bad")).unwrap(), bytes);
            // And from here on, all is as usual.
            place.write(&everything(), None).unwrap();
            drop(place);
            assert_eq!(lab.start().1, Some(everything()));
            lab.start().0.forget();
        }
    }

    #[test]
    fn a_file_of_a_later_version_is_left_alone() {
        let lab = Lab::new("newer");
        lab.leave(&one("/home/me"), None, 0);
        let text = "version = 2\ntabs = \"another way\"\n";
        fs::write(lab.file("1.toml"), text).unwrap();
        let (place, open) = lab.start();
        assert_eq!((place.number, open), (2, None));
        place.write(&one("/home/me/app"), Some(Ended::Quit)).unwrap();
        drop(place);
        assert_eq!(lab.start().1, Some(one("/home/me/app")));
        assert_eq!(fs::read_to_string(lab.file("1.toml")).unwrap(), text);
    }

    #[test]
    fn odd_layouts_become_a_row() {
        let layout = |words: &str, panes| {
            let words: Vec<String> = words.split(',').map(String::from).collect();
            read_layout(&words, panes)
        };
        let row = |panes| Layout::side_by_side(0..panes);
        assert_eq!(layout("pane", 1), Layout::Leaf(0));
        for (words, panes) in [
            ("pane", 2),
            ("beside 0.5,pane,pane", 3),
            ("beside 0.5,pane,pane", 1),
            ("beside 0.5,pane", 2),
            ("beside 0.5,pane,pane,pane", 2),
            ("pane,pane,beside 0.5", 2),
            ("beside,pane,pane", 2),
            ("beside NaN,pane,pane", 2),
            ("beside inf,pane,pane", 2),
            ("around 0.5,pane,pane", 2),
            ("beside 0.5,beside 0.5,beside 0.5", 2),
        ] {
            assert_eq!(layout(words, panes), row(panes as u64), "{words}");
        }
        let Layout::Split { ratio, .. } = layout("below -7,pane,pane", 2) else { panic!() };
        assert_eq!(ratio, 0.001);
        // As deep as it can get.
        let deep = [vec!["below 0.5"; MAX_PANES - 1], vec!["pane"; MAX_PANES]].concat().join(",");
        assert_eq!(layout(&deep, MAX_PANES).leaves().len(), MAX_PANES);
        let deeper = vec!["below 0.5"; 100_000].join(",");
        assert_eq!(layout(&deeper, 1), Layout::Leaf(0));
    }

    #[test]
    fn there_are_not_too_many_panes() {
        let tabs = vec![one("/home/me").tabs.remove(0); MAX_PANES + 10];
        let (open, _) = Open::read(&Open { tabs, ..Open::default() }.to_text(None)).unwrap();
        assert_eq!(open.tabs.len(), MAX_PANES);
    }

    /// The main thread on Windows has a stack of that size. If it ran over, yagura would
    /// not start as long as the file is there.
    #[test]
    fn a_tab_with_very_many_panes_does_no_harm() {
        let huge = format!("version = 1\n[[tabs]]\n{}", "[[tabs.panes]]\n".repeat(69_000));
        assert!(huge.len() as u64 <= MAX_BYTES);
        let most = format!("version = 1\n[[tabs]]\n{}", "[[tabs.panes]]\n".repeat(MAX_PANES));
        let read = move || {
            assert!(Open::read(&huge).unwrap().0.tabs.is_empty());
            assert_eq!(Open::read(&most).unwrap().0.tabs[0].layout.leaves().len(), MAX_PANES);
        };
        std::thread::Builder::new().stack_size(1 << 20).spawn(read).unwrap().join().unwrap();
    }

    /// Nothing that a program says and nothing it was told gets into the file. What there
    /// is of a pane is taken apart here without `..`: something new in it has to be looked
    /// at by whoever adds it.
    #[test]
    fn there_is_no_place_for_secrets() {
        let Open { window, sidebar: _, tabs, active: _ } = everything();
        let Bounds { size: _, frame: _, at: _, fills } = window.unwrap();
        match fills.unwrap() {
            Fills::Maximized | Fills::Fullscreen => {}
        }
        let Tab { name: _, project: _, layout: _, focus: _, panes } = &tabs[0];
        // There is no place for more than a UUID in a conversation.
        let Pane { folder: _, shell, agent, conversation: _ } = &panes[1];
        // One of a few.
        match agent.unwrap() {
            Agent::Claude | Agent::Codex => {}
        }
        let Mark { name: _, program: _, distro: _ } = shell.as_ref().unwrap();
        // The arguments of a shell are in the settings, and may have a token in them.
        let args = vec!["-Token".into(), "MARKER".into()];
        let kind = crate::shell::Kind::Native { program: "pwsh.exe".into(), args };
        let profile = crate::shell::Profile { name: "PS7".into(), kind };
        let mut open = one("/home/me");
        open.tabs[0].panes[0].shell = profile.mark();
        let text = open.to_text(None);
        assert!(text.contains("pwsh.exe") && !text.contains("MARKER"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_it() {
        use std::os::unix::fs::PermissionsExt;
        let lab = Lab::new("private");
        let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        // Somebody may have been there first.
        fs::create_dir_all(lab.restore()).unwrap();
        fs::set_permissions(lab.restore(), fs::Permissions::from_mode(0o777)).unwrap();
        fs::write(lab.file("1.new"), "").unwrap();
        fs::set_permissions(lab.file("1.new"), fs::Permissions::from_mode(0o666)).unwrap();
        let (place, _) = lab.start();
        place.write(&everything(), None).unwrap();
        assert_eq!((mode(lab.restore()), mode(lab.file("1.toml"))), (0o700, 0o600));
        // One that belongs to somebody else, or leads there, is of no use.
        drop(place);
        fs::remove_dir_all(lab.restore()).unwrap();
        fs::create_dir(lab.0.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(lab.0.join("elsewhere"), lab.restore()).unwrap();
        assert!(Place::take(&lab.restore(), true).is_err());
        let (keeper, open) = Keeper::start_in(Some(lab.restore()), Some(true), false);
        assert!(open.is_none() && !keeper.is_on());
    }

    #[test]
    fn a_second_yagura_starts_with_nothing() {
        let lab = Lab::new("second");
        lab.leave(&one("/home/me/app"), Some(Ended::Quit), 0);
        let (first, open) = lab.start();
        assert_eq!(open, Some(one("/home/me/app")));
        let (second, open) = lab.start();
        assert_eq!((second.number, open), (2, None));
        // They do not get into each other's way.
        first.write(&one("/home/me/app"), None).unwrap();
        second.write(&one("/home/me/lib"), None).unwrap();
        // One that is left open by the first is not for the third.
        first.write(&one("/home/me/app"), Some(Ended::Quit)).unwrap();
        drop(first);
        assert_eq!(lab.start().1, None);
        // The second one is to start again, while a third one runs.
        let (third, _) = lab.start();
        assert_eq!(third.number, 3);
        second.write(&one("/home/me/lib"), Some(Ended::Restart)).unwrap();
        drop(second);
        let (second, open) = lab.start();
        assert_eq!((second.number, open), (2, Some(one("/home/me/lib"))));
    }

    #[test]
    fn after_a_power_cut_both_come_back() {
        let lab = Lab::new("both");
        {
            let (one_of_them, other) = (lab.start().0, lab.start().0);
            one_of_them.write(&one("/home/me/app"), None).unwrap();
            other.write(&one("/home/me/lib"), None).unwrap();
        }
        let (_first, one_of_them) = lab.start();
        let (_second, other) = lab.start();
        let mut folders = [one_of_them, other].map(|open| open.unwrap().tabs[0].project.clone());
        folders.sort();
        assert_eq!(folders, ["/home/me/app", "/home/me/lib"].map(|path| Some(path.into())));
        assert_eq!(lab.start().1, None);
    }

    #[test]
    fn the_latest_comes_back_and_old_ones_go() {
        let lab = Lab::new("latest");
        const DAY: u64 = 24 * 60 * 60;
        // Each gets a number of its own, since none is brought back.
        lab.leave(&one("/old"), Some(Ended::Quit), 60);
        lab.leave(&one("/latest"), Some(Ended::Quit), 30 * DAY);
        assert_eq!(lab.names(), ["1.toml", "2.toml"]);
        fs::rename(lab.file("1.toml"), lab.file("3.toml")).unwrap();
        lab.leave(&one("/crashed"), None, 40 * DAY);
        fs::rename(lab.file("1.toml"), lab.file("4.toml")).unwrap();
        lab.leave(&one("/crashed/lately"), None, 2 * DAY);
        // The one from a minute ago is the latest.
        let (place, open) = lab.start();
        assert_eq!((place.number, open), (3, Some(one("/old"))));
        // Of the others, only what crashed lately is of use to a second yagura.
        assert_eq!(lab.names(), ["1.toml", "3.toml"]);
        assert_eq!(lab.start().1, Some(one("/crashed/lately")));
    }

    /// When the user has closed all tabs.
    #[test]
    fn only_the_window_comes_back() {
        let lab = Lab::new("window");
        let only = Open { window: Some(window()), sidebar: Some(280.0), ..Open::default() };
        lab.leave(&only, Some(Ended::Quit), 0);
        let (place, open) = lab.start();
        assert_eq!((place.number, open), (1, Some(only.clone())));
        // Nobody wants two windows in the same place.
        assert_eq!(lab.start().1, None);
        drop(place);
        // Tabs from before are worth more, and come with a window of their own.
        lab.leave(&one("/home/me/app"), Some(Ended::Quit), 60);
        assert_eq!(lab.names(), ["1.toml", "2.toml"]);
        let (place, open) = lab.start();
        assert_eq!((place.number, open), (2, Some(one("/home/me/app"))));
        assert_eq!(lab.names(), ["2.toml"]);
    }

    #[test]
    fn what_yagura_crashes_with_is_not_tried_again() {
        let lab = Lab::new("crash");
        lab.leave(&one("/home/me/app"), None, 0);
        let (place, open) = lab.start();
        assert!(open.is_some());
        place.trying();
        // It has crashed.
        drop(place);
        let (place, open) = lab.start();
        assert_eq!((place.number, open), (1, None));
        assert_eq!(lab.names(), ["1.bad"]);
        // If it runs for a while, it was something else.
        place.write(&one("/home/me/app"), None).unwrap();
        place.trying();
        place.survived();
        drop(place);
        assert!(lab.start().1.is_some());
    }

    /// Only for the test below, which starts it as a process of its own.
    #[test]
    #[ignore]
    fn child() {
        let folder = PathBuf::from(std::env::var_os("YAGURA_TEST_RESTORE").unwrap());
        let (place, open) = Place::take(&folder, true).unwrap();
        place.write(&one("/home/me/child"), None).unwrap();
        println!("\ntook {} with {}", place.number, open.map_or(0, |open| open.tabs.len()));
        std::thread::sleep(Duration::from_secs(60));
    }

    #[test]
    fn the_next_one_takes_over_from_one_that_was_killed() {
        use std::io::{BufRead, BufReader};
        let lab = Lab::new("killed");
        lab.leave(&everything(), Some(Ended::Quit), 0);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["restore::tests::child", "--exact", "--ignored", "--nocapture"])
            .env("YAGURA_TEST_RESTORE", lab.restore())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines().map(Result::unwrap);
        assert!(lines.any(|line| line == "took 1 with 3"));
        // While it runs, its file is not for anybody else.
        let (second, open) = lab.start();
        assert_eq!((second.number, open), (2, None));
        drop(second);
        child.kill().unwrap();
        child.wait().unwrap();
        // The system may need a moment to take the lock back.
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let (place, open) = lab.start();
            if place.number == 1 {
                assert_eq!(open, Some(one("/home/me/child")));
                break;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn many_can_start_at_the_same_time() {
        let lab = Lab::new("many");
        lab.leave(&one("/home/me/app"), Some(Ended::Quit), 0);
        let folder = &lab.restore();
        let places: Vec<(Place, Option<Open>)> = std::thread::scope(|scope| {
            let start = |_| scope.spawn(move || Place::take(folder, true).unwrap());
            let threads: Vec<_> = (0..8).map(start).collect();
            threads.into_iter().map(|thread| thread.join().unwrap()).collect()
        });
        let numbers: BTreeSet<u32> = places.iter().map(|(place, _)| place.number).collect();
        assert_eq!(numbers, (1..=8).collect());
        assert_eq!(places.iter().filter(|(_, open)| open.is_some()).count(), 1);
    }

    #[test]
    fn a_pane_without_its_folder_starts_at_home() {
        let lab = Lab::new("gone");
        let here = lab.0.join("here");
        fs::create_dir(&here).unwrap();
        fs::write(lab.0.join("a file"), "").unwrap();
        let home = Path::new("/home/me");
        let mut open = one("");
        let folders = [here.clone(), lab.0.join("gone"), lab.0.join("a file"), "app".into()];
        open.tabs[0].panes = folders.iter().map(|path| pane(path.to_str().unwrap())).collect();
        // One that nobody could say anything about, and one that is not ours to look for.
        open.tabs[0].panes.push(Pane::default());
        let mark = Mark { name: "Ubuntu".into(), program: None, distro: None };
        open.tabs[0].panes.push(Pane { folder: Some("/x".into()), shell: Some(mark), ..Pane::default() });
        let gone = open.leave_gone_folders(Some(home), |pane| pane.shell.is_none(), there);
        let folders = open.tabs[0].panes.iter().map(|pane| pane.folder.as_deref().unwrap());
        let wanted = [&here, home, home, home, home, Path::new("/x")];
        assert_eq!((gone, folders.collect::<Vec<_>>()), (3, wanted.to_vec()));
    }

    #[test]
    fn a_tab_without_any_of_its_folders_belongs_to_home() {
        let tabs = ["/app", "/old", "/lib"].map(|folder| one(folder).tabs.remove(0)).into();
        let mut open = Open { tabs, ..Open::default() };
        open.tabs[2].panes.push(pane("/old"));
        let there = |_| HashSet::from(["/app", "/lib"].map(PathBuf::from));
        assert_eq!(open.leave_gone_folders(Some(Path::new("/home/me")), |_| true, there), 2);
        let projects = open.tabs.iter().map(|tab| tab.project.as_deref().unwrap());
        assert!(projects.eq(["/app", "/home/me", "/lib"].map(Path::new)));
    }

    #[test]
    fn a_folder_that_does_not_answer_counts_as_gone() {
        let folders = ["/quick", "/stuck", "/gone"].map(PathBuf::from).into_iter().collect();
        let start = Instant::now();
        let there = there_within(folders, Duration::from_millis(300), |folder| {
            if folder == Path::new("/stuck") {
                std::thread::sleep(Duration::from_secs(20));
            }
            folder != Path::new("/gone")
        });
        assert_eq!(there, HashSet::from([PathBuf::from("/quick")]));
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    /// What is written while this happens, and when. `open` is what is there at that time;
    /// nothing else wakes yagura up than what it has asked for.
    fn writes(seconds: u64, open: impl Fn(Duration) -> Open) -> Vec<(f32, Open)> {
        let start = Instant::now();
        let mut rhythm = Rhythm::default();
        let mut written = Vec::new();
        for ms in (0..seconds * 1000).step_by(50) {
            let after = Duration::from_millis(ms);
            if rhythm.wants_to_see(start + after)
                && let Some(open) = rhythm.saw(open(after), start + after)
            {
                written.push((after.as_secs_f32(), open));
            }
        }
        written
    }

    #[test]
    fn it_is_written_when_it_has_been_quiet_for_a_moment() {
        // Nothing changes, however much goes on in the panes.
        let quiet = writes(3600, |_| one("/home/me"));
        assert_eq!(quiet, [(2.0, one("/home/me"))]);
        // A change, and another one soon after it.
        let changed = |after: Duration| match after.as_secs() {
            ..60 => one("/a"),
            60 => one("/b"),
            _ => one("/c"),
        };
        assert_eq!(writes(3600, changed), [(2.0, one("/a")), (63.0, one("/c"))]);
        // There and back at once.
        let back = |after: Duration| one(if after.as_secs() == 60 { "/b" } else { "/a" });
        assert_eq!(writes(3600, back).len(), 1);
    }

    #[test]
    fn it_is_not_written_all_the_time() {
        let busy = writes(600, |after| one(&format!("/{}", after.as_millis() / 700)));
        assert!((50..=60).contains(&busy.len()), "{}", busy.len());
        for pair in busy.windows(2) {
            assert!(pair[1].0 - pair[0].0 >= 10.0, "{pair:?}");
        }
    }

    #[test]
    fn yagura_wakes_up_for_it_and_not_more_often() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let mut rhythm = Rhythm::default();
        assert_eq!(rhythm.deadline(), None);
        assert!(rhythm.wants_to_see(after(0)));
        assert_eq!(rhythm.saw(one("/a"), after(0)), None);
        assert_eq!(rhythm.deadline(), Some(after(2000)));
        // Something has happened in between, and may have changed something.
        assert!(!rhythm.wants_to_see(after(100)));
        assert_eq!(rhythm.deadline(), Some(after(500)));
        assert!(rhythm.wants_to_see(after(2000)));
        assert!(rhythm.saw(one("/a"), after(2000)).is_some());
        assert_eq!(rhythm.deadline(), None);
    }

    #[test]
    fn the_setting_decides() {
        let lab = Lab::new("setting");
        let start = |setting, afresh| Keeper::start_in(Some(lab.restore()), setting, afresh);
        let (mut keeper, open) = start(Some(true), false);
        assert_eq!((open, keeper.is_on()), (None, true));
        keeper.end(Last::Open(everything(), Ended::Quit));
        assert_eq!(lab.names(), ["1.toml"]);

        // A settings file with a mistake in it says neither yes nor no.
        let (mut keeper, open) = start(None, false);
        assert_eq!((open, keeper.is_on()), (Some(everything()), false));
        assert!(!keeper.wants_to_see(Instant::now()));
        keeper.end(Last::Open(one("/home/me"), Ended::Quit));
        let (mut keeper, open) = start(None, false);
        assert_eq!(open, Some(everything()));
        keeper.set(Some(true));
        assert!(keeper.is_on());
        keeper.end(Last::Open(one("/home/me"), Ended::Restart));

        // Once without, and what is there stays.
        let (mut keeper, open) = start(Some(true), true);
        assert_eq!(open, None);
        keeper.end(Last::Nothing);
        let (mut keeper, open) = start(Some(true), false);
        assert_eq!(open, Some(one("/home/me")));

        // Never: also while yagura runs, and then again.
        keeper.set(Some(false));
        assert!(!keeper.is_on() && lab.names().is_empty());
        keeper.set(Some(true));
        assert!(keeper.is_on());
        keeper.end(Last::Open(everything(), Ended::Quit));
        fs::write(lab.file("7.bad"), "").unwrap();
        let (keeper, open) = start(Some(false), false);
        assert!(open.is_none() && !keeper.is_on() && lab.names().is_empty());
    }

    #[test]
    fn without_a_folder_there_is_nothing_to_bring_back() {
        let lab = Lab::new("nowhere");
        fs::write(lab.0.join("file"), "").unwrap();
        for folder in [None, Some(lab.0.join("file")), Some(lab.0.join("file/restore"))] {
            let (mut keeper, open) = Keeper::start_in(folder, Some(true), false);
            assert!(open.is_none() && !keeper.is_on() && keeper.deadline().is_none());
            keeper.end(Last::Open(one("/home/me"), Ended::Quit));
        }
    }

    #[test]
    fn the_uninstaller_knows_the_folder() {
        let installer = include_str!("../windows/yagura.iss");
        let folder = format!(r#"Name: "{{localappdata}}\yagura\{FOLDER}""#);
        assert_eq!(installer.matches(&folder).count(), 1);
    }
}
