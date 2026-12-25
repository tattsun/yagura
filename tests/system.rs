//! What yagura will count on when it replaces itself, tried on the real system:
//! what macOS and Windows do with files that are in use, and with locks whose
//! owner is gone. If one of these fails, updating is not safe as it is meant to be.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

/// An empty folder that goes away at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("yagura-test-{}-{name}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What [`child`] locks, if anything.
const LOCK: &str = "YAGURA_TEST_LOCK";

/// This program once more, or a copy of it: it runs [`child`] and nothing else.
struct Running {
    process: Child,
    output: BufReader<ChildStdout>,
}

impl Running {
    fn start(program: &Path, lock: Option<&Path>) -> Self {
        let mut process = Command::new(program)
            .args(["child", "--exact", "--ignored", "--nocapture"])
            .env(LOCK, lock.unwrap_or(Path::new("")))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        let mut running = Self { process, output };
        running.answers();
        running
    }

    /// Whether it still does something. Panics otherwise.
    fn answers(&mut self) {
        self.process.stdin.as_mut().unwrap().write_all(b"hello\n").unwrap();
        // The test harness writes to the same place, partly without a line break.
        let mut lines = (&mut self.output).lines().map(Result::unwrap);
        assert!(lines.any(|line| line.ends_with("hello")), "it has ended");
    }

    fn ends(mut self) {
        drop(self.process.stdin.take());
        assert!(self.process.wait().unwrap().success());
    }

    fn is_killed(mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Not a test, but the other process in the ones below: answers until nobody asks
/// any more.
#[test]
#[ignore = "started by the other tests"]
fn child() {
    let lock = std::env::var_os(LOCK).filter(|path| !path.is_empty()).map(|path| {
        let file = File::open(path).unwrap();
        file.lock_shared().unwrap();
        file
    });
    for line in std::io::stdin().lines() {
        println!("{}", line.unwrap());
    }
    drop(lock);
}

fn this_program() -> PathBuf {
    std::env::current_exe().unwrap()
}

/// Windows takes a moment to let go of what a process had that is gone.
fn becomes(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < Duration::from_secs(10), "never {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Each yagura that runs holds a shared lock. Whoever gets the file for itself is
/// the only one left, and nobody has to clean up after a crash.
#[test]
fn a_lock_tells_whether_another_one_runs() {
    let folder = Folder::new("lock");
    let path = folder.join("running");
    let file = File::create(&path).unwrap();
    let alone = || {
        let alone = file.try_lock().is_ok();
        if alone {
            file.unlock().unwrap();
        }
        alone
    };
    assert!(alone());
    let first = Running::start(&this_program(), Some(&path));
    let second = Running::start(&this_program(), Some(&path));
    assert!(!alone());
    first.ends();
    assert!(!alone());
    second.is_killed();
    becomes("alone", alone);
}

/// Between checking the installer and starting it, nobody can put another one in
/// its place, as long as we have it open.
#[cfg(windows)]
#[test]
fn an_open_file_can_be_started_but_not_exchanged() {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ: u32 = 1;

    let folder = Folder::new("open");
    fs::create_dir(folder.join("in")).unwrap();
    let (setup, other) = (folder.join("in").join("setup.exe"), folder.join("other.exe"));
    fs::copy(this_program(), &setup).unwrap();
    fs::write(&other, "something else").unwrap();
    let exchange = || {
        [
            File::options().write(true).open(&setup).map(drop),
            fs::write(&setup, "something else"),
            fs::rename(&other, &setup),
            fs::rename(&setup, folder.join("away.exe")),
            fs::rename(folder.join("in"), folder.join("away")),
            fs::remove_file(&setup),
        ]
    };

    let open = File::options().read(true).share_mode(FILE_SHARE_READ).open(&setup).unwrap();
    for (i, result) in exchange().into_iter().enumerate() {
        assert!(result.is_err(), "way {i} to exchange it");
    }
    let mut running = Running::start(&setup, None);
    drop(open);
    running.answers();
    running.ends();
    assert_eq!(fs::read(&setup).unwrap(), fs::read(this_program()).unwrap());
    // The reason was that it was open: now the first way works.
    becomes("writable", || File::options().write(true).open(&setup).is_ok());

    // And somebody who has it open for writing already is noticed.
    let _writer = File::options().write(true).open(&setup).unwrap();
    assert!(File::options().read(true).share_mode(FILE_SHARE_READ).open(&setup).is_err());
}

/// How the installer knows that yagura has ended and it can write the new one.
#[cfg(windows)]
#[test]
fn a_program_that_runs_cannot_be_written() {
    let folder = Folder::new("program");
    let program = folder.join("app.exe");
    fs::copy(this_program(), &program).unwrap();
    let free = || File::options().read(true).write(true).open(&program).is_ok();
    assert!(free());
    let running = Running::start(&program, None);
    assert!(!free());
    running.ends();
    becomes("free", free);
}

/// The new app takes the place of the old one in a single step, while that runs.
#[cfg(target_os = "macos")]
#[test]
fn two_apps_change_places_at_once() {
    use std::ffi::{CString, c_char, c_int, c_uint};
    use std::os::unix::ffi::OsStrExt;

    const RENAME_SWAP: c_uint = 2;
    unsafe extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }
    let swap = |a: &Path, b: &Path| {
        let [a, b] = [a, b].map(|path| CString::new(path.as_os_str().as_bytes()).unwrap());
        match unsafe { renamex_np(a.as_ptr(), b.as_ptr(), RENAME_SWAP) } {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error().kind()),
        }
    };

    let folder = Folder::new("swap");
    let (old, new) = (folder.join("app.app"), folder.join("new.app"));
    for (app, version) in [(&old, "old"), (&new, "new")] {
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::copy(this_program(), app.join("Contents/MacOS/app")).unwrap();
        fs::write(app.join("Contents/version"), version).unwrap();
    }
    let version = |app: &Path| fs::read_to_string(app.join("Contents/version")).unwrap();
    let mut running = Running::start(&old.join("Contents/MacOS/app"), None);

    // There is always a complete app, also if it cannot be done.
    assert_eq!(swap(&folder.join("missing.app"), &old), Err(std::io::ErrorKind::NotFound));
    assert_eq!((version(&old), version(&new)), ("old".into(), "new".into()));
    running.answers();

    swap(&new, &old).unwrap();
    assert_eq!((version(&old), version(&new)), ("new".into(), "old".into()));
    running.answers();
    // The new one starts, while the old one goes on, even after its files are gone.
    let mut next = Running::start(&old.join("Contents/MacOS/app"), None);
    fs::remove_dir_all(&new).unwrap();
    running.answers();
    next.answers();
    running.ends();
    next.ends();
}
