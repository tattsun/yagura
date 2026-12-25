//! What yagura keeps on the disk to update itself: a folder that only the user can
//! write to, with what is downloaded and a small file of what to remember, and locks
//! that several yaguras tell each other with.
//!
//! ```text
//! updates/
//!   state         what to remember, see [`State`]
//!   state.lock    held for a moment to change it
//!   working       held by the one yagura that looks for a new version or installs it
//!   running       held by every yagura as long as it runs, together with the others
//!   new-…         a download that is not finished
//!   ready/        a new version that waits: the list of its release, and the file
//!   old/          the app that has been replaced (macOS), until the new one runs
//! ```
//!
//! The locks are those of the system, so they are gone with the process, however it
//! ended. Nothing in here is trusted because it is here: before a file is used, it is
//! compared with the list again, and the list with its signature.
//!
//! On Windows, all of it goes away when the user uninstalls yagura (windows/yagura.iss).

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use super::Version;

/// The name of the folder, next to what else yagura writes down.
pub const FOLDER: &str = "updates";

/// What yagura remembers. In the file it is a line for each, a word and what
/// belongs to it. What is not there or makes no sense is as at the beginning.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct State {
    /// Whether yagura may update itself. None: the user has not said it.
    pub answer: Option<bool>,
    /// On how many days yagura has asked for that, and the last one of them.
    pub asked: (u32, u64),
    /// When it began to look for a new version the last time. All times are in seconds
    /// since 1970.
    pub looked: u64,
    /// When it got an answer the last time. Before the first one: since when it tries.
    pub reached: u64,
    /// The latest version the last time, if it was a new one.
    pub newest: Option<Version>,
    /// The one that the user does not want to hear of again.
    pub hidden: Option<Version>,
    /// The version that it is being replaced with.
    pub trying: Option<Version>,
    /// A version that could not be installed, and how often.
    pub failed: Option<(Version, u32)>,
}

impl State {
    fn parse(text: &str) -> Self {
        let mut state = Self::default();
        for line in text.lines() {
            let mut words = line.split(' ');
            let word = words.next().unwrap_or("");
            let (first, second) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
            let number = |text: &str| text.parse::<u64>().unwrap_or(0);
            match word {
                "answer" if first == "yes" => state.answer = Some(true),
                "answer" if first == "no" => state.answer = Some(false),
                "asked" => state.asked = (number(first).try_into().unwrap_or(0), number(second)),
                "looked" => state.looked = number(first),
                "reached" => state.reached = number(first),
                "newest" => state.newest = Version::new(first),
                "hidden" => state.hidden = Version::new(first),
                "trying" => state.trying = Version::new(first),
                "failed" => {
                    let times = number(second).try_into().unwrap_or(0);
                    state.failed = Version::new(first).map(|version| (version, times));
                }
                _ => {}
            }
        }
        state
    }

    fn to_text(&self) -> String {
        let mut lines = Vec::new();
        if let Some(answer) = self.answer {
            lines.push(format!("answer {}", if answer { "yes" } else { "no" }));
        }
        lines.push(format!("asked {} {}", self.asked.0, self.asked.1));
        lines.push(format!("looked {}", self.looked));
        lines.push(format!("reached {}", self.reached));
        let versions = [("newest", self.newest), ("hidden", self.hidden), ("trying", self.trying)];
        for (word, version) in versions {
            lines.extend(version.map(|version| format!("{word} {version}")));
        }
        if let Some((version, times)) = self.failed {
            lines.push(format!("failed {version} {times}"));
        }
        lines.join("\n") + "\n"
    }

    /// Whether it is time to look for a new version again: once a day, and when yagura
    /// starts, but then not more than once an hour.
    pub fn is_due(&self, now: u64, starting: bool) -> bool {
        let pause = if starting { 60 * 60 } else { 24 * 60 * 60 };
        // The clock may have been put back.
        now.checked_sub(self.looked).is_none_or(|since| since >= pause)
    }
}

pub struct Store {
    folder: PathBuf,
}

/// A lock, until this is gone.
pub struct Lock(File);

/// Says that a yagura runs, until this is gone.
pub struct Running(Lock);

/// The folder of a download that is not finished. It goes away with this.
pub struct Unfinished(PathBuf);

impl Store {
    pub fn open(folder: PathBuf) -> io::Result<Self> {
        open_private(&folder)?;
        Ok(Self { folder })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn state(&self) -> State {
        State::parse(&fs::read_to_string(self.folder.join("state")).unwrap_or_default())
    }

    /// Two yaguras can do this at the same time, and neither change is lost.
    pub fn change(&self, change: impl FnOnce(&mut State)) -> io::Result<()> {
        let lock = self.lock_file("state.lock")?;
        lock.lock()?;
        let mut state = self.state();
        change(&mut state);
        let (new, path) = (self.folder.join("state.new"), self.folder.join("state"));
        fs::write(&new, state.to_text())?;
        fs::rename(new, path)
    }

    /// For looking for a new version and for installing it. None: another yagura is at
    /// it.
    pub fn work(&self) -> io::Result<Option<Lock>> {
        let file = self.lock_file("working")?;
        Ok(file.try_lock().is_ok().then_some(Lock(file)))
    }

    /// To be called when yagura starts, and kept until it ends.
    pub fn enter(&self) -> io::Result<Running> {
        let file = self.lock_file("running")?;
        file.lock_shared()?;
        Ok(Running(Lock(file)))
    }

    fn lock_file(&self, name: &str) -> io::Result<File> {
        let path = self.folder.join(name);
        File::options().read(true).write(true).create(true).truncate(false).open(path)
    }

    /// Removes what is left of a yagura that ended in the middle of something. Only
    /// for whoever has the lock of [`Self::work`].
    pub fn clean(&self) {
        for entry in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("new-") || name == "old" {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }

    pub fn unfinished(&self) -> io::Result<Unfinished> {
        for n in 0.. {
            let folder = self.folder.join(format!("new-{}-{n}", std::process::id()));
            match private_folder(&folder) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                result => return result.map(|()| Unfinished(folder)),
            }
        }
        unreachable!()
    }

    /// Where a new version waits until it is installed.
    pub fn ready(&self) -> PathBuf {
        self.folder.join("ready")
    }

    pub fn remove_ready(&self) {
        let _ = fs::remove_dir_all(self.ready());
    }

    /// Puts a download in the place of the one that is ready. From one moment to the
    /// next: there is never half of one.
    pub fn finish(&self, download: Unfinished) -> io::Result<()> {
        self.remove_ready();
        fs::rename(download.path(), self.ready())
    }

    /// Keeps the app that has been replaced, until [`Self::clean`].
    #[cfg(target_os = "macos")]
    pub fn keep_old(&self, folder: Unfinished) {
        let old = self.folder.join("old");
        let _ = fs::remove_dir_all(&old);
        let _ = fs::rename(folder.path(), old);
    }
}

impl Unfinished {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Lock {
    /// Takes the lock of a file, which is made if there is none. None: another process
    /// has it.
    pub fn take(path: &Path) -> io::Result<Option<Self>> {
        let file = File::options().read(true).write(true).create(true).truncate(false).open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }
}

impl Drop for Lock {
    /// Closing the file would not do: a process that is just being started has it open
    /// for a moment too, and the lock is only gone when all have closed it.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Running {
    /// Whether this is the only yagura. If so, [`Self::alone`] is what makes sure that
    /// it stays so.
    pub fn is_alone(&self) -> bool {
        // There is no way from the one kind of lock to the other. In between, another
        // yagura may take this one for gone, and that does no harm.
        let file = &self.0.0;
        let _ = file.unlock();
        let alone = file.try_lock().is_ok();
        if alone {
            let _ = file.unlock();
        }
        let _ = file.lock_shared();
        alone
    }

    /// For a yagura that ends: if it is the last one, no other one gets past
    /// [`Store::enter`] until the lock is gone.
    pub fn alone(self) -> Option<Lock> {
        let _ = self.0.0.unlock();
        self.0.0.try_lock().is_ok().then_some(self.0)
    }
}

/// Makes a folder that only the user can get into, with those above it. If it is there
/// already, it has to be such a one.
pub fn open_private(folder: &Path) -> io::Result<()> {
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent)?;
    }
    match private_folder(folder) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => check_private(folder),
        result => result,
    }
}

/// Makes a folder for the user alone. Fails if there is something already.
#[cfg(unix)]
fn private_folder(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

/// Whether a folder that is there already belongs to the user alone.
#[cfg(unix)]
fn check_private(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // Of the link, if it is one.
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != unsafe { geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

/// The folder above, in the profile of the user, is only for them too, unless somebody
/// has changed that. Here nothing is taken over from it: only the user, the system and
/// administrators, who can do everything anyway.
#[cfg(windows)]
fn private_folder(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;

    let wide = |text: &std::ffi::OsStr| -> Vec<u16> { text.encode_wide().chain([0]).collect() };
    let user = super::token::user().ok_or(io::ErrorKind::PermissionDenied)?;
    // Protected from inheriting. Full access, for all that is made in it too, for the
    // system, administrators and the user.
    let rules = format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{user})");
    let rules = wide(rules.as_ref());
    let mut descriptor = null_mut();
    let made = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rules.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    };
    if made == 0 {
        return Err(io::Error::last_os_error());
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let made = unsafe { CreateDirectoryW(wide(path.as_os_str()).as_ptr(), &attributes) };
    let result = if made == 0 { Err(io::Error::last_os_error()) } else { Ok(()) };
    unsafe { LocalFree(descriptor) };
    result
}

/// What is downloaded gets a folder of its own in it, made by [`private_folder`].
#[cfg(windows)]
fn check_private(path: &Path) -> io::Result<()> {
    let is_dir = fs::symlink_metadata(path)?.is_dir();
    if is_dir { Ok(()) } else { Err(io::ErrorKind::NotADirectory.into()) }
}
