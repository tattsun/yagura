//! Copies of files that are gone before the program in the pane has read them.
//!
//! macOS shows a screenshot in the corner of the screen for a few seconds before it saves
//! it. Dragged from there, it is a file such as
//!
//! ```text
//! /var/folders/ab/c1/T/TemporaryItems/NSIRD_screencaptureui_x1Y2z3/Screenshot ….png
//! ```
//!
//! and macOS deletes it as soon as it is dropped, or some time later (26.7). The path alone
//! is worth nothing then, and the screenshot is lost, since it is not saved anywhere else
//! either. So yagura makes a copy, and gives the program the path of that one.
//!
//! **Which files**: those below a folder called `TemporaryItems`. That is where macOS has
//! programs put what they only need for a moment (`NSItemReplacementDirectory`, which makes
//! the folder that starts with `NSIRD`), in the folder for temporary files or, for another
//! disk, in `.TemporaryItems` on that one. Everything else that is dropped stays where it
//! is, and the user means that very file: also one in the folder for temporary files itself,
//! where scripts and people put things that they come back for.
//!
//! **In time**: the file is opened when it is dragged onto the window, and once more when it
//! is dropped. What is open can still be read after somebody has deleted it.
//!
//! **For how long**: an agent reads an image when it gets the path, or at the latest when
//! the message is sent, but it may want to look at the file again later in the conversation.
//! So a copy stays for a week. Whatever yagura has not made itself is not touched.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::diag;
use crate::update::open_private;

const KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// More than any screenshot, and enough for a recording of some minutes. The window stands
/// still while it is copied.
const MAX_BYTES: u64 = 256 << 20;

/// Whether that file will be gone in a moment.
pub fn is_fleeting(path: &Path) -> bool {
    let mut folders = path.parent().into_iter().flat_map(Path::components);
    folders.any(|folder| folder.as_os_str() == "TemporaryItems")
}

/// Opens a file, so that it can still be read when it has been deleted. None if it is not
/// there, or if it is something else: a folder, a link to wherever, or a pipe that would
/// keep yagura waiting.
pub fn hold(path: &Path) -> Option<File> {
    let named = fs::symlink_metadata(path).ok().filter(fs::Metadata::is_file)?;
    let file = File::open(path).ok()?;
    let opened = file.metadata().ok()?;
    // Something else may have come into its place in between.
    #[cfg(unix)]
    let same = {
        use std::os::unix::fs::MetadataExt;
        (named.dev(), named.ino()) == (opened.dev(), opened.ino())
    };
    #[cfg(not(unix))]
    let same = named.len() == opened.len();
    (opened.is_file() && same).then_some(file)
}

pub fn is_too_large(file: &File) -> bool {
    file.metadata().is_ok_and(|file| file.len() > MAX_BYTES)
}

/// Where the copies are. Nobody has to back them up, and the path has no space in it.
fn folder() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let home = std::env::home_dir().filter(|home| home.is_absolute())?;
        return Some(home.join("Library/Caches/yagura/dropped"));
    }
    Some(crate::project_colors::directory()?.join("dropped"))
}

/// Makes a copy of a file that was called `name`, and returns where it is.
pub fn keep(file: &File, name: &str) -> io::Result<PathBuf> {
    let folder = folder().ok_or(io::ErrorKind::NotFound)?;
    let now = SystemTime::now();
    let copy = keep_in(&folder, file, name, now)?;
    tidy_in(&folder, now);
    Ok(copy)
}

fn keep_in(folder: &Path, file: &File, name: &str, now: SystemTime) -> io::Result<PathBuf> {
    use std::hash::{BuildHasher, Hasher, RandomState};
    if is_too_large(file) {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    open_private(folder)?;
    let seconds = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let random = RandomState::new().build_hasher().finish() as u32;
    let path = folder.join(format!("{seconds:010}-{random:08x}-{}", plain_name(name)));
    let mut options = File::options();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut copy = options.write(true).create_new(true).open(&path)?;
    // It may still grow.
    let done = io::copy(&mut file.take(MAX_BYTES + 1), &mut copy).and_then(|bytes| {
        if bytes > MAX_BYTES { Err(io::ErrorKind::FileTooLarge.into()) } else { Ok(()) }
    });
    if let Err(error) = done {
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

/// A name that anybody can type. In English, macOS puts a space into the time that looks
/// like any other but is not, and an agent that writes the path down itself gets it wrong.
fn plain_name(name: &str) -> String {
    let is_kind = |end: &str| {
        (1..=10).contains(&end.len()) && end.bytes().all(|b| b.is_ascii_alphanumeric())
    };
    let (stem, end) = match name.rsplit_once('.') {
        Some((stem, end)) if is_kind(end) => (stem, end),
        _ => (name, ""),
    };
    let mut plain = String::new();
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_') {
            plain.push(c);
        } else if !plain.is_empty() && !plain.ends_with('-') {
            plain.push('-');
        }
    }
    plain.truncate(60);
    let plain = plain.trim_matches(['-', '.']);
    let plain = if plain.is_empty() { "file" } else { plain };
    if end.is_empty() { plain.into() } else { format!("{plain}.{end}") }
}

/// When a copy with that name was made. None if it is not one of yagura's.
fn made_at(name: &str) -> Option<SystemTime> {
    let mut parts = name.splitn(3, '-');
    let (seconds, random, _) = (parts.next()?, parts.next()?, parts.next()?);
    let digits = seconds.len() == 10 && seconds.bytes().all(|b| b.is_ascii_digit());
    let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    if !digits || random.len() != 8 || !random.bytes().all(hex) {
        return None;
    }
    Some(UNIX_EPOCH + Duration::from_secs(seconds.parse().ok()?))
}

/// Removes the copies that nobody needs any more.
pub fn tidy() {
    if let Some(folder) = folder() {
        tidy_in(&folder, SystemTime::now());
    }
}

fn tidy_in(folder: &Path, now: SystemTime) {
    // A link may lead to where files with such names are somebody else's.
    if !fs::symlink_metadata(folder).is_ok_and(|there| there.is_dir()) {
        return;
    }
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let made = entry.file_name().to_str().and_then(made_at);
        let old = made.is_some_and(|made| now.duration_since(made).is_ok_and(|age| age >= KEPT_FOR));
        if old && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            if let Err(error) = fs::remove_file(entry.path()) {
                diag::log(format_args!("cannot remove an old copy: {error}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Lab(PathBuf);

    impl Lab {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("yagura-copies-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn copies(&self) -> PathBuf {
            self.0.join("cache/dropped")
        }

        fn names(&self) -> Vec<String> {
            let entries = fs::read_dir(self.copies()).unwrap();
            let mut names: Vec<_> =
                entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn only_what_is_about_to_go_is_copied() {
        for path in [
            "/var/folders/ab/c1/T/TemporaryItems/NSIRD_screencaptureui_x1Y2z3/Screenshot 1.png",
            "/private/var/folders/ab/c1/T/TemporaryItems/NSIRD_screencaptureui_x1Y2z3/画像.png",
            "/var/folders/ab/c1/T/com.example.app/TemporaryItems/a.mov",
            "/Volumes/Disk/.TemporaryItems/folders.501/TemporaryItems/NSIRD_app_x/a.png",
        ] {
            assert!(is_fleeting(Path::new(path)), "{path}");
        }
        for path in [
            "/Users/me/Desktop/Screenshot 1.png",
            "/var/folders/ab/c1/T/tmp.x1Y2z3/a.png",
            "/tmp/a.png",
            "/Users/me/app/TemporaryItems",
            "/Users/me/TemporaryItems.png",
            "/Users/me/NSIRD_notes/a.png",
        ] {
            assert!(!is_fleeting(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn a_file_that_is_gone_can_still_be_copied() {
        let lab = Lab::new("gone");
        let path = lab.0.join("Screenshot 1.png");
        fs::write(&path, "the picture").unwrap();
        let held = hold(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(hold(&path).is_none());
        let copy = keep_in(&lab.copies(), &held, "Screenshot 1.png", at(1_767_000_000)).unwrap();
        assert_eq!(fs::read_to_string(&copy).unwrap(), "the picture");
        let name = copy.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("1767000000-") && name.ends_with("-Screenshot-1.png"), "{name}");
        // The next one with the same name does not take its place.
        fs::write(&path, "another one").unwrap();
        let held = hold(&path).unwrap();
        keep_in(&lab.copies(), &held, "Screenshot 1.png", at(1_767_000_000)).unwrap();
        assert_eq!(lab.names().len(), 2);
        assert_eq!(fs::read_to_string(&copy).unwrap(), "the picture");
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_a_copy() {
        use std::os::unix::fs::PermissionsExt;
        let lab = Lab::new("private");
        let path = lab.0.join("a.png");
        fs::write(&path, "the picture").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        // Somebody may have been there first.
        fs::create_dir_all(lab.copies()).unwrap();
        fs::set_permissions(lab.copies(), fs::Permissions::from_mode(0o777)).unwrap();
        let copy = keep_in(&lab.copies(), &hold(&path).unwrap(), "a.png", at(1_767_000_000)).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&lab.copies()), mode(&copy)), (0o700, 0o600));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_or_a_pipe_is_not_copied() {
        let lab = Lab::new("link");
        let (secret, link) = (lab.0.join("secret"), lab.0.join("a.png"));
        fs::write(&secret, "secret").unwrap();
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        assert!(hold(&link).is_none() && hold(&lab.0).is_none());
        let pipe = lab.0.join("pipe.png");
        assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        assert!(hold(&pipe).is_none());
        // Nor is anything written to where a link leads.
        let (elsewhere, copies) = (lab.0.join("elsewhere"), lab.copies());
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(copies.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &copies).unwrap();
        assert!(keep_in(&copies, &hold(&secret).unwrap(), "a.png", at(1_767_000_000)).is_err());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    #[test]
    fn one_that_is_too_large_leaves_nothing_behind() {
        let lab = Lab::new("large");
        let path = lab.0.join("a.mov");
        // It takes no room on the disk.
        let file = File::options().read(true).write(true).create_new(true).open(&path).unwrap();
        file.set_len(MAX_BYTES + 1).unwrap();
        drop(file);
        let result = keep_in(&lab.copies(), &hold(&path).unwrap(), "a.mov", at(1_767_000_000));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::FileTooLarge);
        assert!(!lab.copies().exists());
    }

    #[test]
    fn a_copy_has_a_name_that_anybody_can_type() {
        for (name, plain) in [
            ("Screenshot 2026-01-02 at 3.04.05\u{202f}PM.png", "Screenshot-2026-01-02-at-3.04.05-PM.png"),
            ("スクリーンショット 2026-01-02 3.04.05.png", "2026-01-02-3.04.05.png"),
            ("スクショ.png", "file.png"),
            ("a\nb;$(calc).png", "a-b-calc.png"),
            ("../../a.png", "a.png"),
            ("notes", "notes"),
            (".profile", "file.profile"),
            ("a.b c", "a.b-c"),
            ("", "file"),
        ] {
            assert_eq!(plain_name(name), plain, "{name}");
        }
        assert!(plain_name(&"a".repeat(255)).len() <= 60);
    }

    #[test]
    fn only_old_copies_of_its_own_are_removed() {
        let lab = Lab::new("tidy");
        let now = 1_767_000_000;
        let day = 24 * 60 * 60;
        fs::create_dir_all(lab.copies()).unwrap();
        let old = format!("{}-0123abcd-a.png", now - 7 * day);
        let keep = [
            format!("{}-0123abcd-a.png", now - 7 * day + 60),
            // The clock was wrong.
            format!("{}-0123abcd-a.png", now + 30 * day),
            // Somebody else's.
            "0000000001-notes.txt".into(),
            "0000000001-0123ABCD-a.png".into(),
            "1-0123abcd-a.png".into(),
            "a.png".into(),
        ];
        let folder = format!("{}-0123abcd-folder", now - 9 * day);
        fs::create_dir(lab.copies().join(&folder)).unwrap();
        for name in keep.iter().chain([&old]) {
            fs::write(lab.copies().join(name), "").unwrap();
        }
        tidy_in(&lab.copies(), at(now));
        let mut left: Vec<String> = keep.into_iter().chain([folder]).collect();
        left.sort();
        assert_eq!(lab.names(), left);
        // Without a folder there is nothing to do.
        tidy_in(&lab.0.join("nothing"), at(now));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_folder_is_not_followed() {
        let lab = Lab::new("tidy-link");
        let elsewhere = lab.0.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        let file = elsewhere.join("1700000000-0123abcd-a.png");
        fs::write(&file, "").unwrap();
        fs::create_dir_all(lab.copies().parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, lab.copies()).unwrap();
        tidy_in(&lab.copies(), at(1_767_000_000));
        assert!(file.exists());
    }
}
