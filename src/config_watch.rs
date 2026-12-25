//! Notices changes to the config file by looking at it once a second.
//!
//! A look is one `stat` on a thread of its own, so an idle window is not
//! redrawn and the event loop does not wake up for it. While the window cannot
//! be seen the thread does not wake up at all, and it looks right away once
//! the window is back or gets the focus, as when returning from an editor.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::Thread;
use std::time::{Duration, SystemTime};

const INTERVAL: Duration = Duration::from_secs(1);
/// How long the file has to stay as it is before it is read: an editor that
/// writes in place empties the file first, and an empty file is a valid config
/// that would switch everything to the defaults for a moment.
const SETTLE: Duration = Duration::from_millis(150);

/// What a write or a replacement changes about the file. None = no such file
/// (or no way to tell), which turns into something once there is one.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
    /// Inode and ctime: a replacement can carry an old mtime over (`cp -p`).
    #[cfg(unix)]
    unix: (u64, i64, i64),
}

fn stamp(path: &Path) -> Option<Stamp> {
    // Follows a symlink, so a config kept in a dotfiles repository counts.
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp {
        modified: meta.modified().ok(),
        len: meta.len(),
        #[cfg(unix)]
        unix: {
            use std::os::unix::fs::MetadataExt;
            (meta.ino(), meta.ctime(), meta.ctime_nsec())
        },
    })
}

#[derive(PartialEq, Eq, Debug)]
enum Look {
    Same,
    /// Different, but perhaps still being written: look again after `SETTLE`.
    Settling,
    Changed,
}

pub struct Watch {
    path: PathBuf,
    /// As of the last time the file was reported (or the start).
    known: Option<Stamp>,
    /// Seen on the last look, when that was something new.
    pending: Option<Option<Stamp>>,
    /// Reading it failed, so it counts as changed even if it is not.
    unread: bool,
}

impl Watch {
    /// Changes count from now on, so make this before reading the file.
    pub fn new(path: PathBuf) -> Self {
        let known = stamp(&path);
        Self { path, known, pending: None, unread: false }
    }

    /// The file could not be read. On Windows a program can have it to itself
    /// for a moment (one that saves, syncs or scans it), and nothing about the
    /// file changes when that is over.
    pub fn read_again(&mut self) {
        self.unread = true;
    }

    fn look(&mut self) -> Look {
        let now = stamp(&self.path);
        if now == self.known && !self.unread {
            self.pending = None;
            Look::Same
        } else if self.pending.as_ref() == Some(&now) {
            // Whoever is told reads the file after this stamp was taken, so
            // a write they miss makes for another change.
            self.known = now;
            self.pending = None;
            self.unread = false;
            Look::Changed
        } else {
            self.pending = Some(now);
            Look::Settling
        }
    }
}

/// What came of reading the file after a change.
pub enum Outcome {
    Read,
    /// To be tried again after `INTERVAL`.
    Unreadable,
    /// Nobody is interested any more.
    Stop,
}

/// The running watcher.
pub struct ConfigWatcher {
    thread: Thread,
    visible: Arc<AtomicBool>,
}

impl ConfigWatcher {
    /// Calls `changed` from the watching thread whenever the file has changed,
    /// appeared or gone away.
    pub fn spawn(
        mut watch: Watch,
        mut changed: impl FnMut() -> Outcome + Send + 'static,
    ) -> Option<Self> {
        let visible = Arc::new(AtomicBool::new(true));
        let seen = visible.clone();
        let thread = std::thread::Builder::new()
            .name("config watcher".into())
            .spawn(move || {
                loop {
                    let look = watch.look();
                    let wait = if look == Look::Settling { SETTLE } else { INTERVAL };
                    if look == Look::Changed {
                        match changed() {
                            Outcome::Read => {}
                            Outcome::Unreadable => watch.read_again(),
                            Outcome::Stop => return,
                        }
                    }
                    // Waking up early, for no reason even, costs one look. The
                    // second look at a change is due in any case, or
                    // `look_now` would come to nothing in a hidden window.
                    if seen.load(Ordering::Relaxed) || look == Look::Settling {
                        std::thread::park_timeout(wait);
                    } else {
                        std::thread::park();
                    }
                }
            })
            .ok()?;
        Some(Self { thread: thread.thread().clone(), visible })
    }

    /// Whether the window can be seen at all; nothing is watched while not.
    pub fn set_visible(&self, visible: bool) {
        if self.visible.swap(visible, Ordering::Relaxed) != visible && visible {
            self.look_now();
        }
    }

    pub fn look_now(&self) {
        self.thread.unpark();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::mpsc::{Receiver, channel};

    /// A directory that is gone again at the end of the test.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("yagura-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn assert_one_change(watch: &mut Watch) {
        assert_eq!(watch.look(), Look::Settling);
        assert_eq!(watch.look(), Look::Changed);
        assert_eq!(watch.look(), Look::Same);
    }

    #[test]
    fn sees_writes_in_place_and_replacements() {
        let dir = TempDir::new("watch-save");
        let path = dir.0.join("yagura.toml");
        fs::write(&path, "a = 1").unwrap();
        let mut watch = Watch::new(path.clone());
        assert_eq!(watch.look(), Look::Same);

        fs::write(&path, "a = 12").unwrap();
        assert_one_change(&mut watch);

        // The way vim and most others save: a new file renamed over the old.
        let new = dir.0.join("yagura.toml.new");
        fs::write(&new, "a = 123").unwrap();
        fs::rename(&new, &path).unwrap();
        assert_one_change(&mut watch);
    }

    /// Same length and mtime as the file it replaces.
    #[cfg(unix)]
    #[test]
    fn sees_a_replacement_that_kept_the_mtime() {
        let dir = TempDir::new("watch-mtime");
        let (path, new) = (dir.0.join("yagura.toml"), dir.0.join("new"));
        fs::write(&path, "a = 1").unwrap();
        fs::write(&new, "a = 2").unwrap();
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();
        fs::File::options().write(true).open(&new).unwrap().set_modified(mtime).unwrap();
        let mut watch = Watch::new(path.clone());
        fs::rename(&new, &path).unwrap();
        assert_one_change(&mut watch);
    }

    /// A file kept elsewhere, as in a dotfiles repository.
    #[cfg(unix)]
    #[test]
    fn follows_symlinks_to_the_file_and_to_its_directory() {
        use std::os::unix::fs::symlink;
        let dir = TempDir::new("watch-symlink");
        let (dotfiles, config) = (dir.0.join("dotfiles"), dir.0.join("yagura"));
        fs::create_dir(&dotfiles).unwrap();
        fs::create_dir(&config).unwrap();
        let path = config.join("yagura.toml");
        // Dangling at first.
        symlink(dotfiles.join("a.toml"), &path).unwrap();
        let mut watch = Watch::new(path.clone());
        assert_eq!(watch.look(), Look::Same);
        fs::write(dotfiles.join("a.toml"), "a = 1").unwrap();
        assert_one_change(&mut watch);
        fs::write(dotfiles.join("a.toml"), "a = 12").unwrap();
        assert_one_change(&mut watch);
        // Pointed elsewhere.
        fs::write(dotfiles.join("b.toml"), "a = 34").unwrap();
        fs::remove_file(&path).unwrap();
        symlink(dotfiles.join("b.toml"), &path).unwrap();
        assert_one_change(&mut watch);
        // The directory becomes a link itself.
        fs::write(dotfiles.join("yagura.toml"), "a = 56").unwrap();
        fs::remove_dir_all(&config).unwrap();
        symlink(&dotfiles, &config).unwrap();
        assert_one_change(&mut watch);
        fs::write(dotfiles.join("yagura.toml"), "a = 567").unwrap();
        assert_one_change(&mut watch);
    }

    #[test]
    fn waits_until_a_save_is_finished() {
        let dir = TempDir::new("watch-settle");
        let path = dir.0.join("yagura.toml");
        fs::write(&path, "a = 1").unwrap();
        let mut watch = Watch::new(path.clone());
        fs::write(&path, "").unwrap();
        assert_eq!(watch.look(), Look::Settling);
        fs::write(&path, "a =").unwrap();
        assert_eq!(watch.look(), Look::Settling);
        // Not as long as at first: the clock of Windows may not have moved since then.
        fs::write(&path, "a = 23").unwrap();
        assert_one_change(&mut watch);
    }

    #[test]
    fn sees_a_file_whose_directory_did_not_exist_yet() {
        let dir = TempDir::new("watch-missing");
        let path = dir.0.join("yagura").join("yagura.toml");
        let mut watch = Watch::new(path.clone());
        assert_eq!(watch.look(), Look::Same);
        fs::create_dir(path.parent().unwrap()).unwrap();
        assert_eq!(watch.look(), Look::Same);
        fs::write(&path, "a = 1").unwrap();
        assert_one_change(&mut watch);
        fs::remove_file(&path).unwrap();
        assert_one_change(&mut watch);
    }

    fn spawn(path: &Path) -> (ConfigWatcher, Receiver<()>) {
        let (tx, rx) = channel();
        let changed = move || if tx.send(()).is_ok() { Outcome::Read } else { Outcome::Stop };
        let watcher = ConfigWatcher::spawn(Watch::new(path.into()), changed).unwrap();
        (watcher, rx)
    }

    #[test]
    fn the_thread_reports_a_change_once() {
        let dir = TempDir::new("watch-thread");
        let path = dir.0.join("yagura.toml");
        let (_watcher, rx) = spawn(&path);
        fs::write(&path, "a = 1").unwrap();
        rx.recv_timeout(Duration::from_secs(20)).expect("the change is reported");
        assert!(rx.recv_timeout(INTERVAL * 2).is_err(), "reported twice");
    }

    /// Nothing about the file says when it can be read again.
    #[test]
    fn a_file_that_could_not_be_read_is_reported_until_it_can() {
        let dir = TempDir::new("watch-unread");
        let path = dir.0.join("yagura.toml");
        fs::write(&path, "a = 1").unwrap();
        let mut watch = Watch::new(path.clone());
        watch.read_again();
        assert_one_change(&mut watch);

        let (tx, rx) = channel();
        let mut outcomes = [Outcome::Unreadable, Outcome::Unreadable, Outcome::Read].into_iter();
        let changed = move || {
            let _ = tx.send(());
            outcomes.next().unwrap_or(Outcome::Stop)
        };
        let _watcher = ConfigWatcher::spawn(Watch::new(path.clone()), changed).unwrap();
        fs::write(&path, "a = 12").unwrap();
        for _ in 0..3 {
            rx.recv_timeout(Duration::from_secs(20)).expect("the change is reported");
        }
        assert!(rx.recv_timeout(INTERVAL * 2).is_err(), "reported after it was read");
    }

    #[test]
    fn a_hidden_window_catches_up_when_it_is_back() {
        let dir = TempDir::new("watch-hidden");
        let path = dir.0.join("yagura.toml");
        let (watcher, rx) = spawn(&path);
        watcher.set_visible(false);
        // The look already waited for; after it the thread stays asleep.
        std::thread::sleep(INTERVAL + SETTLE);
        fs::write(&path, "a = 1").unwrap();
        assert!(rx.recv_timeout(INTERVAL * 2).is_err(), "looked while hidden");
        watcher.set_visible(true);
        rx.recv_timeout(Duration::from_secs(20)).expect("the change is reported");

        // One look on request takes in a change even while hidden.
        watcher.set_visible(false);
        std::thread::sleep(INTERVAL + SETTLE);
        fs::write(&path, "a = 12").unwrap();
        watcher.look_now();
        rx.recv_timeout(Duration::from_secs(20)).expect("the change is reported");
    }
}
