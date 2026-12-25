//! Tests of handing over to the installer on Windows. For its tests, this is a part of
//! src/update/updater.rs.

use std::process::Command;
use std::time::{Duration, Instant};

use super::super::super::install::windows::{KEY, Program, find, is_same};
use super::super::super::token;
use super::*;

#[test]
fn a_file_that_was_checked_cannot_be_exchanged() {
    let place = Place::with_release();
    let yagura = place.yagura();
    assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.0"))));
    let (_, checked) = yagura.ready().unwrap();
    cannot_be_exchanged(&checked.path);
    assert_eq!(fs::read(&checked.path).unwrap(), b"the new one");
    drop(checked);
    fs::write(yagura.store.ready().join("yagura.bin"), "the bad one").unwrap();
    assert!(yagura.ready().is_none());

    // While somebody could still write to it, it does not count.
    let place = Place::with_release();
    let yagura = place.yagura();
    assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.0"))));
    let path = yagura.store.ready().join("yagura.bin");
    let writer = File::options().write(true).open(path).unwrap();
    assert!(yagura.ready().is_none());
    drop(writer);
    assert!(yagura.ready().is_some());
}

/// Neither the file nor the folders that it is in.
fn cannot_be_exchanged(file: &Path) {
    let (ready, other) = (file.parent().unwrap(), file.with_extension("other"));
    fs::write(&other, "the bad one").unwrap();
    assert!(fs::write(file, "the bad one").is_err());
    assert!(File::options().append(true).open(file).is_err());
    assert!(fs::rename(&other, file).is_err());
    assert!(fs::rename(file, file.with_extension("away")).is_err());
    assert!(fs::remove_file(file).is_err());
    assert!(fs::rename(ready, ready.with_extension("away")).is_err());
    let updates = ready.parent().unwrap();
    assert!(fs::rename(updates, updates.with_extension("away")).is_err());
    fs::remove_file(other).unwrap();
}

#[test]
fn only_a_yagura_that_was_installed_for_this_user_is_replaced() {
    let place = Place::new();
    // The program of the tests is not where the installer puts yagura.
    let why = find(&place.yagura().store).err();
    assert_eq!(why, Some("it was not installed for this user alone"));
    let folder = Path::new(r"C:\Users\me\AppData\Local\Programs\yagura");
    assert!(is_same(folder, r"C:\Users\me\AppData\Local\Programs\yagura\"));
    assert!(is_same(folder, r"c:\users\me\appdata\local\programs\YAGURA"));
    assert!(!is_same(folder, r"C:\Users\me\AppData\Local\Programs\"));
    assert!(!is_same(folder, r"C:\Program Files\yagura\"));
    assert!(!is_same(folder, "") && !is_same(Path::new(""), ""));
}

/// Without these answers, yagura would never replace itself.
#[test]
fn windows_says_who_yagura_runs_as() {
    assert!(token::is_elevated().is_some());
    assert!(token::user().unwrap().starts_with("S-1-5-"));
}

/// windows/test-installer.ps1 puts the program of the tests next to a yagura that it has
/// installed, and starts it there: once as a user like any other, for whom yagura has to
/// update itself, and once as an administrator.
#[test]
#[ignore = "started by windows/test-installer.ps1"]
fn what_is_installed_can_be_replaced() {
    let why_not = std::env::var("YAGURA_TEST_WHY_NOT").ok();
    assert_eq!(find(&Place::new().yagura().store).err(), why_not.as_deref());
}

/// The way of an update with the real installer, which windows/test-installer.ps1 has
/// built. It has installed a yagura with it as well, and has changed it a little.
#[test]
#[ignore = "started by windows/test-installer.ps1"]
fn the_installer_takes_over() {
    let [setup, folder] = ["YAGURA_TEST_SETUP", "YAGURA_TEST_FOLDER"]
        .map(|name| PathBuf::from(std::env::var_os(name).unwrap()));
    let exe = folder.join("yagura.exe");
    // What `find` goes by.
    let installed = crate::shell::user_registry_string(KEY, "InstallLocation").unwrap();
    assert!(is_same(&folder, &installed), "{installed}");

    let contents = fs::read(setup).unwrap();
    for (restart, ends) in [(false, true), (true, true), (true, false)] {
        // Not the same folder again: a yagura that has handed over keeps its lock until its
        // process has ended, and this one goes on.
        let place = Place::new();
        place.put_release("0.4.0", &contents);
        let new = |version: &str| {
            let installed = Program { folder: folder.clone() };
            Updater { installed: Some(Box::new(installed)), ..place.yagura_of(version, true) }
        };
        // Another one than what is in the installer, and it still runs.
        let mut old = fs::read(&exe).unwrap();
        old.extend(b"old");
        fs::write(&exe, &old).unwrap();
        let mut running = Started::new(&exe);

        let yagura = new("0.3.0");
        assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.0"))));
        assert_eq!(yagura.finish(yagura.store.enter().unwrap(), Mode::Auto, restart), Ok(true));
        // This process has closed the file. The installer runs, and still has it open.
        let file = yagura.store.ready().join("yagura.bin");
        std::thread::sleep(Duration::from_secs(3));
        cannot_be_exchanged(&file);
        assert_eq!(fs::read(&file).unwrap(), contents);
        assert_eq!(yagura.settle(), Ok(Settled::NotYet));
        assert_eq!(fs::read(&exe).unwrap(), old);

        if ends {
            running.stop();
        }
        let start = Instant::now();
        while is_in_use(&file) {
            assert!(start.elapsed() < Duration::from_secs(90), "the installer does not end");
            std::thread::sleep(Duration::from_millis(500));
        }
        println!("restart: {restart}, ends: {ends}, after {:?}", start.elapsed());
        assert_eq!(fs::read(&exe).unwrap() == old, !ends);
        if ends {
            assert_eq!(new("0.4.0").settle(), Ok(Settled::Updated(v("0.4.0"))));
            assert_eq!(place.left(), ["install.log"]);
        } else {
            assert_eq!(new("0.3.0").settle(), Ok(Settled::Failed(v("0.4.0"))));
            running.stop();
        }
        std::thread::sleep(Duration::from_secs(1));
        let again = started_by_the_installer(&exe);
        assert_eq!(again.len(), usize::from(restart), "{again:?}");
        for id in again {
            let kill = crate::winpath::system_dir().unwrap() + r"\taskkill.exe";
            assert!(Command::new(kill).args(["/F", "/PID", &id]).status().unwrap().success());
        }
        while is_in_use(&exe) {
            assert!(start.elapsed() < Duration::from_secs(90), "yagura does not end");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// A yagura that ends with the test, however that ends. It must not have the output of the
/// test open: whoever reads that would wait for it.
struct Started(std::process::Child);

impl Started {
    fn new(exe: &Path) -> Self {
        let nothing = std::process::Stdio::null;
        let mut yagura = Command::new(exe);
        yagura.stdin(nothing()).stdout(nothing()).stderr(nothing());
        Self(yagura.spawn().unwrap())
    }

    fn stop(&mut self) {
        let _ = self.0.kill();
        self.0.wait().unwrap();
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The ids of the processes of this program.
fn started_by_the_installer(exe: &Path) -> Vec<String> {
    let shell = crate::winpath::system_dir().unwrap() + r"\WindowsPowerShell\v1.0\powershell.exe";
    let script = "Get-Process yagura -ErrorAction Ignore | Where-Object Path -eq $env:EXE | \
        ForEach-Object Id";
    let mut shell = Command::new(shell);
    let output = shell.args(["-NoProfile", "-Command", script]).env("EXE", exe).output().unwrap();
    String::from_utf8(output.stdout).unwrap().split_whitespace().map(Into::into).collect()
}
