//! Puts a new version in the place of the yagura that is installed, on macOS and
//! Windows.
//!
//! On **macOS** that is an app, a folder. The new one is unpacked next to nothing that
//! anybody uses, its signature is checked, and then the two change places in a single
//! step. So there is a complete app at any moment. Then the one that is in place now is
//! checked once more: another program of the same user could have changed it before, but
//! not after that, because macOS protects apps from each other. If it is not right, they
//! change places again.
//!
//! On **Windows** it is the installer that replaces yagura, once it has ended: see
//! `[Code]` in windows/yagura.iss.
//!
//! Where that is not possible without asking for a password or the like, yagura only
//! says that there is a new version. That is also so if anything here is unclear. The log
//! says why.

use std::path::Path;

use super::store::Store;
use super::updater::Checked;
use super::{Failure, Version};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// The new version is in place.
    #[cfg_attr(windows, allow(dead_code))]
    Done,
    /// The installer waits until this yagura has ended. If asked for a restart, it starts
    /// yagura after that, also if it does not work.
    HandedOver,
}

/// The yagura that is installed.
pub trait Install: Send + Sync {
    /// Whether the file has a version of yagura in it that can be installed. `folder` is
    /// for trying it, and goes away later.
    fn check(&self, file: &Checked, version: Version, folder: &Path) -> Result<(), Failure>;

    /// If this fails, the old one is still in place.
    fn install(
        &self,
        file: Checked,
        version: Version,
        store: &Store,
        restart: bool,
    ) -> Result<Outcome, Failure>;

    /// Starts the yagura that is installed now.
    fn start(&self);
}

/// Starts this yagura once more, wherever it is.
pub fn start_this() {
    if let Ok(program) = std::env::current_exe() {
        let _ = std::process::Command::new(program).spawn();
    }
}

#[cfg(windows)]
pub use windows::find;

#[cfg(target_os = "macos")]
pub use macos::find;

/// Yagura does not replace itself on Linux.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn find(_: &Store) -> Result<Box<dyn Install>, &'static str> {
    Err("there is no installer for this system")
}

#[cfg(target_os = "macos")]
pub mod macos {
    use std::ffi::{CString, c_char, c_int, c_uint};
    use std::fs::{self, File};
    use std::io::{self, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use super::super::app::{self, Like};
    use super::super::store::Unfinished;
    use super::*;

    unsafe extern "C" {
        fn access(path: *const c_char, mode: c_int) -> c_int;
        fn geteuid() -> c_uint;
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }

    /// The name of the app in the archive of a release.
    const APP: &str = "yagura.app";

    pub struct App {
        /// Something like /Applications/yagura.app.
        pub bundle: PathBuf,
        /// Which app a new one has to be a version of.
        pub like: Like,
    }

    /// The app that yagura runs from. If it cannot be replaced, this says why.
    pub fn find(store: &Store) -> Result<Box<dyn Install>, &'static str> {
        let program = std::env::current_exe().and_then(|program| program.canonicalize());
        let program = program.map_err(|_| "it does not know where it is")?;
        let bundle = bundle_of(&program).ok_or("it does not run from an app")?;
        if unsafe { geteuid() } == 0 {
            return Err("it runs as root");
        }
        if !can_be_replaced(bundle, store) {
            return Err("this user cannot replace the app where it is");
        }
        if !app::is_from_a_developer(bundle) {
            return Err("the app is not signed by a developer");
        }
        Ok(Box::new(App { bundle: bundle.into(), like: Like::Running }))
    }

    fn bundle_of(program: &Path) -> Option<&Path> {
        let bundle = program.ancestors().nth(3)?;
        (bundle.join("Contents/MacOS/yagura") == program && bundle.extension()? == "app")
            .then_some(bundle)
    }

    pub fn can_be_replaced(bundle: &Path, store: &Store) -> bool {
        const W_OK: c_int = 2;
        let writable = |path: &Path| {
            c_path(path).is_ok_and(|path| unsafe { access(path.as_ptr(), W_OK) } == 0)
        };
        let volume = |path: &Path| fs::metadata(path).map(|meta| meta.dev()).ok();
        // macOS runs an app that somebody has just downloaded and not moved from another
        // place, which cannot be written ("App Translocation"). Two apps can only change
        // places on the same volume.
        !bundle.components().any(|part| part.as_os_str() == "AppTranslocation")
            && writable(bundle)
            && bundle.parent().is_some_and(writable)
            && volume(bundle).is_some()
            && volume(bundle) == volume(store.folder())
    }

    fn c_path(path: &Path) -> io::Result<CString> {
        CString::new(path.as_os_str().as_bytes()).map_err(io::Error::from)
    }

    /// Both change places, or nothing happens.
    fn swap(a: &Path, b: &Path) -> io::Result<()> {
        const RENAME_SWAP: c_uint = 2;
        let (a, b) = (c_path(a)?, c_path(b)?);
        match unsafe { renamex_np(a.as_ptr(), b.as_ptr(), RENAME_SWAP) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// Unpacks the app from the contents that were checked, not from the file: that could
    /// be another one by now. `ditto` is what made the archive, and it knows how to keep
    /// the signature right.
    fn unpack(file: &Checked, folder: &Path) -> Result<PathBuf, Failure> {
        let folder = folder.join("app");
        let mut ditto = Command::new("/usr/bin/ditto")
            .args(["-x", "-k", "-"])
            .arg(&folder)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let written = ditto.stdin.take().unwrap().write_all(&file.contents);
        let status = ditto.wait()?;
        written?;
        let names: Vec<_> = fs::read_dir(&folder)?.collect::<io::Result<_>>()?;
        if !status.success() || names.len() != 1 || names[0].file_name() != APP {
            return Err(Failure::App);
        }
        Ok(folder.join(APP))
    }

    /// Everything is on the disk before the old app goes away. Otherwise there could be
    /// an empty one after a power failure.
    fn write_out(path: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        if meta.is_dir() {
            for entry in fs::read_dir(path)? {
                write_out(&entry?.path())?;
            }
        }
        if meta.is_symlink() { Ok(()) } else { File::open(path)?.sync_all() }
    }

    impl App {
        fn is_right(&self, app: &Path, version: Version) -> Result<(), Failure> {
            if app::is_version_of(app, &self.like, version) { Ok(()) } else { Err(Failure::App) }
        }

        /// Unlike [`Install::install`], this can be told what happens in between.
        pub fn replace(
            &self,
            file: &Checked,
            version: Version,
            folder: &Unfinished,
            in_between: impl FnOnce(&Path),
        ) -> Result<(), Failure> {
            let new = unpack(file, folder.path())?;
            self.is_right(&new, version)?;
            write_out(&new)?;
            in_between(&new);
            swap(&new, &self.bundle)?;
            self.is_right(&self.bundle, version).inspect_err(|_| {
                let _ = swap(&new, &self.bundle);
            })
        }
    }

    impl Install for App {
        fn check(&self, file: &Checked, version: Version, folder: &Path) -> Result<(), Failure> {
            let app = unpack(file, folder)?;
            let result = self.is_right(&app, version);
            fs::remove_dir_all(app.parent().unwrap())?;
            result
        }

        fn install(
            &self,
            file: Checked,
            version: Version,
            store: &Store,
            _restart: bool,
        ) -> Result<Outcome, Failure> {
            let folder = store.unfinished()?;
            self.replace(&file, version, &folder, |_| {})?;
            // The old one, which still runs, is in there now.
            store.keep_old(folder);
            Ok(Outcome::Done)
        }

        fn start(&self) {
            // Not the program in it, so that it is an app like any other one.
            let _ = Command::new("/usr/bin/open").arg("-n").arg(&self.bundle).status();
        }
    }
}

#[cfg(windows)]
pub mod windows {
    use std::ffi::OsString;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};

    use super::super::token;
    use super::*;

    /// Where the installer writes down what it has done, for a user that is not an
    /// administrator. The key has the AppId of windows/yagura.iss in it.
    pub const KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\\
        {96F8C1D3-CDFF-4D49-8072-53061FC9742F}_is1";

    pub struct Program {
        /// With yagura.exe in it.
        pub folder: PathBuf,
    }

    /// The yagura that the installer has installed for this user. If this is another one,
    /// or it cannot be replaced, this says why.
    pub fn find(_store: &Store) -> Result<Box<dyn Install>, &'static str> {
        let program = std::env::current_exe().map_err(|_| "it does not know where it is")?;
        let installed = crate::shell::user_registry_string(KEY, "InstallLocation");
        let folder = program.parent().zip(installed);
        let folder = folder.filter(|(folder, installed)| is_same(folder, installed));
        let (folder, _) = folder.ok_or("it was not installed for this user alone")?;
        // As administrator, the new one would run as administrator as well.
        match token::is_elevated() {
            Some(false) => Ok(Box::new(Program { folder: folder.into() })),
            Some(true) => Err("it runs as administrator"),
            None => Err("Windows does not say whether it runs as administrator"),
        }
    }

    /// The installer writes a `\` at the end.
    pub fn is_same(folder: &Path, installed: &str) -> bool {
        let folder = folder.to_string_lossy();
        let plain = |path: &str| path.trim_end_matches('\\').to_lowercase();
        !installed.is_empty() && plain(&folder) == plain(installed)
    }

    impl Install for Program {
        fn check(&self, _: &Checked, _: Version, _: &Path) -> Result<(), Failure> {
            // The installer of yagura is not signed for Windows. The list says all there is.
            Ok(())
        }

        fn install(
            &self,
            file: Checked,
            _version: Version,
            store: &Store,
            restart: bool,
        ) -> Result<Outcome, Failure> {
            // Windows would end the installer in the middle.
            if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0 {
                return Err(Failure::Disk(std::io::ErrorKind::Interrupted));
            }
            // The installer gets the open file as well, without knowing about it. So nobody
            // can put another one in its place as long as it runs, also when this process
            // has ended.
            let handle = file.file.as_raw_handle();
            let flag = HANDLE_FLAG_INHERIT;
            if unsafe { SetHandleInformation(handle, flag, flag) } == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let quoted = |name: &str, path: &Path| {
                let mut argument = OsString::from(format!("/{name}=\""));
                argument.push(path);
                argument.push("\"");
                argument
            };
            let mut setup = Command::new(&file.path);
            // What an installer has to understand for good: see CONTRIBUTING.md.
            setup.raw_arg("/VERYSILENT /SUPPRESSMSGBOXES /SP- /NORESTART /NOCANCEL");
            setup.raw_arg("/NOCLOSEAPPLICATIONS /CURRENTUSER /UPDATE=1");
            if restart {
                setup.raw_arg("/RELAUNCH=1");
            }
            setup.raw_arg(quoted("DIR", &self.folder));
            setup.raw_arg(quoted("LOG", &store.folder().join("install.log")));
            if let Some(system) = crate::winpath::system_dir() {
                setup.current_dir(system);
            }
            setup.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            setup.spawn()?;
            Ok(Outcome::HandedOver)
        }

        fn start(&self) {
            let _ = Command::new(self.folder.join("yagura.exe")).spawn();
        }
    }
}
