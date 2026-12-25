//! From looking for a new version to installing it. What can go wrong on the way, and
//! what somebody else could do in between, all has to end in the same way: with the
//! yagura that is installed.
//!
//! - Nothing is sent before the user has said yes, in the settings or when asked, nor
//!   after they have said no.
//! - The signed list decides about everything. It is read again before the new version is
//!   installed, and so is the file: what waits on the disk is not trusted.
//! - The file that is checked is the one that is used. See [`Checked`].
//! - Of several yaguras only one looks for a new version, and only the last one that
//!   ends installs it. The others still need the old one.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use super::fetch::Server;
use super::install::{self, Install, Outcome};
use super::store::{Running, Store};
use super::{MAX_LIST, Refusal, Release, Version, read_as};
use crate::signature::Signature;

/// The name of the list of a release.
const LIST: &str = "yagura-update.txt";

/// After that many times, a version is not installed any more, only told about.
const MAX_TRIES: u32 = 2;

/// What yagura does about new versions.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Downloads them, and installs them when it ends.
    Auto,
    /// Only says that there is one.
    Notify,
    Off,
}

impl Mode {
    /// What is in the settings counts more than the answer to the question. As long as
    /// there is neither, nothing is sent.
    pub fn of(setting: Option<Self>, answer: Option<bool>) -> Self {
        setting.unwrap_or(if answer == Some(true) { Self::Auto } else { Self::Off })
    }
}

/// What came out of looking for a new version.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Found {
    Nothing,
    /// There is one, and the user has to install it.
    New(Version),
    /// It is downloaded and checked, and is installed when the last yagura ends.
    Ready(Version),
}

/// Whatever it is, the yagura that is installed stays as it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failure {
    /// Nothing came, or not all of it.
    Network,
    /// The list is not to be believed.
    Refused(Refusal),
    /// The file is not the one from the list.
    Damaged,
    /// The app is not one of the same developer, or not the right version (macOS).
    App,
    Disk(std::io::ErrorKind),
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::Disk(error.kind())
    }
}

/// How it went that yagura was replaced.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Settled {
    /// It was not, or this has been said already.
    Nothing,
    /// The installer is still at work.
    NotYet,
    Updated(Version),
    Failed(Version),
}

/// A file whose contents are those that the list says, and that nobody can exchange any
/// more: on Windows it is open, and as long as it is, nobody else can write to it,
/// rename or delete it. On macOS, what is used is not the file but the contents, which
/// are in memory.
pub struct Checked {
    pub path: PathBuf,
    pub contents: Vec<u8>,
    #[cfg(windows)]
    pub file: File,
}

impl Checked {
    fn open(path: PathBuf, release: &Release) -> Result<Self, Failure> {
        let mut options = File::options();
        #[cfg(windows)]
        {
            const FILE_SHARE_READ: u32 = 1;
            std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, FILE_SHARE_READ);
        }
        let mut file = options.read(true).open(&path)?;
        let mut contents = Vec::new();
        // More than one byte too many makes no difference.
        (&mut file).take(release.size + 1).read_to_end(&mut contents)?;
        if !release.is(&contents) {
            return Err(Failure::Damaged);
        }
        Ok(Self {
            path,
            contents,
            #[cfg(windows)]
            file,
        })
    }
}

pub struct Updater {
    store: Store,
    server: Server,
    /// The file for this system.
    file: &'static str,
    running: Version,
    genuine: fn(&[u8], &Signature) -> bool,
    /// None if yagura cannot be replaced where it is.
    installed: Option<Box<dyn Install>>,
}

impl Updater {
    /// None if this yagura has no updates at all. Then there is nothing that could send
    /// anything.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn new() -> Option<Self> {
        use super::{FILE, KEYS, keys_in, possible, signed_by};

        if !possible() {
            return None;
        }
        let store = Store::open(crate::project_colors::directory()?.join("updates")).ok()?;
        Some(Self {
            installed: install::find(&store),
            store,
            server: Server::github(),
            file: FILE,
            running: Version::new(env!("CARGO_PKG_VERSION"))?,
            genuine: |text, signature| signed_by(&keys_in(KEYS), text, signature),
        })
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Looks for a new version and downloads it, if `mode` says so. Takes as long as the
    /// network does.
    pub fn look(&self, mode: Mode, now: u64) -> Result<Found, Failure> {
        if mode == Mode::Off {
            return Ok(Found::Nothing);
        }
        let Some(_lock) = self.store.work()? else { return Ok(Found::Nothing) };
        self.store.clean();
        self.store.change(|state| {
            state.looked = now;
            if state.reached == 0 || state.reached > now {
                state.reached = now;
            }
        })?;

        let mut list = Vec::new();
        let url = self.server.list();
        let result = self.server.fetch(&url, MAX_LIST as u64, 60, |part| {
            list.extend(part);
            Ok(())
        });
        result.map_err(|failure| match failure {
            Failure::Damaged => Failure::Refused(Refusal::NoList),
            other => other,
        })?;
        let release = self.read(&list).map_err(Failure::Refused)?;
        self.store.change(|state| state.reached = now)?;

        // What is ready but not the latest version any more is not installed: either there
        // is a better one, or it has been taken back.
        let ready = self.ready().map(|(release, _)| release);
        if ready != release || mode != Mode::Auto {
            self.store.remove_ready();
        }
        let Some(release) = release else { return Ok(Found::Nothing) };
        let version = release.version;
        let Some(installed) = self.installed.as_ref().filter(|_| mode == Mode::Auto) else {
            return Ok(Found::New(version));
        };
        if self.has_given_up(version) {
            return Ok(Found::New(version));
        }
        if ready.is_some_and(|ready| ready == release) {
            return Ok(Found::Ready(version));
        }

        let folder = self.store.unfinished()?;
        let path = folder.path().join(self.file);
        let mut file = File::create_new(&path)?;
        let url = self.server.file(version, self.file);
        self.server.fetch(&url, release.size, 15 * 60, |part| file.write_all(part))?;
        drop(file);
        fs::write(folder.path().join(LIST), &list)?;
        let file = Checked::open(path, &release)?;
        installed.check(&file, version, folder.path())?;
        drop(file);
        self.store.finish(folder)?;
        Ok(Found::Ready(version))
    }

    fn read(&self, list: &[u8]) -> Result<Option<Release>, Refusal> {
        read_as(list, self.file, self.running, self.genuine)
    }

    fn has_given_up(&self, version: Version) -> bool {
        self.store.state().failed.is_some_and(|(failed, n)| failed == version && n >= MAX_TRIES)
    }

    /// The version that waits to be installed, if everything about it is right.
    fn ready(&self) -> Option<(Release, Checked)> {
        let folder = self.store.ready();
        let list = fs::read(folder.join(LIST)).ok()?;
        let release = self.read(&list).ok()??;
        let file = Checked::open(folder.join(self.file), &release).ok()?;
        Some((release, file))
    }

    /// The last thing that yagura does before it ends: installs the version that is
    /// ready, if it is the last yagura. With `restart`, there is a yagura again after
    /// that, whatever happens.
    pub fn finish(&self, running: Running, mode: Mode, restart: bool) -> Result<bool, Failure> {
        let result = self.install(running, mode, restart);
        if restart && result != Ok(Some(Outcome::HandedOver)) {
            match &self.installed {
                Some(installed) => installed.start(),
                None => install::start_this(),
            }
        }
        result.map(|outcome| outcome.is_some())
    }

    fn install(
        &self,
        running: Running,
        mode: Mode,
        restart: bool,
    ) -> Result<Option<Outcome>, Failure> {
        let Some(installed) = self.installed.as_ref().filter(|_| mode == Mode::Auto) else {
            return Ok(None);
        };
        let Some(alone) = running.alone() else { return Ok(None) };
        let Some(_lock) = self.store.work()? else { return Ok(None) };
        let Some((Release { version, .. }, file)) = self.ready() else { return Ok(None) };
        if self.has_given_up(version) {
            return Ok(None);
        }
        // If this process ends in the middle, the next one knows (see `settle`).
        self.store.change(|state| state.trying = Some(version))?;
        let result = installed.install(file, version, &self.store, restart);
        match result {
            // Until this process has ended, no other yagura should start.
            Ok(Outcome::HandedOver) => std::mem::forget(alone),
            Ok(Outcome::Done) => {
                self.store.remove_ready();
                self.store.change(|state| (state.trying, state.failed) = (None, None))?;
            }
            Err(_) => self.store.change(|state| has_failed(state, version))?,
        }
        result.map(Some)
    }

    /// For a yagura that has just started: how it went if the last one was being
    /// replaced.
    pub fn settle(&self) -> Result<Settled, Failure> {
        let Some(_lock) = self.store.work()? else { return Ok(Settled::Nothing) };
        let Some(version) = self.store.state().trying else {
            self.store.clean();
            return Ok(Settled::Nothing);
        };
        if self.running >= version {
            self.store.remove_ready();
            self.store.clean();
            self.store.change(|state| (state.trying, state.failed) = (None, None))?;
            return Ok(Settled::Updated(version));
        }
        // The installer has its own file open as long as it runs.
        if is_in_use(&self.store.ready().join(self.file)) {
            return Ok(Settled::NotYet);
        }
        self.store.change(|state| has_failed(state, version))?;
        Ok(Settled::Failed(version))
    }
}

fn has_failed(state: &mut super::store::State, version: Version) {
    let before = state.failed.filter(|(failed, _)| *failed == version).map_or(0, |(_, n)| n);
    state.failed = Some((version, before.saturating_add(1)));
    state.trying = None;
}

fn is_in_use(file: &Path) -> bool {
    file.exists() && File::options().write(true).open(file).is_err()
}

#[cfg(test)]
#[path = "../../tests/update/updates.rs"]
mod tests;
