//! The small programs that a desktop on Linux comes with, for what it does in its own
//! way: `xdg-open` opens links, and `notify-send` shows notifications.
//!
//! What they get to do can come from anybody who can write to a terminal. So no shell
//! has a part in it: every argument is one of its own.

use std::ffi::OsStr;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// One of these programs, for its arguments to be added. None if it is not installed.
pub fn command(name: &str) -> Option<Command> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut command = Command::new(find(name, &path, |file| file.is_file())?);
    // It may look for others in PATH, and a relative entry there (`.`, say) must not lead
    // to where yagura was started. What it starts goes on without yagura, also when that
    // ends with Ctrl+C.
    command.current_dir("/").process_group(0);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    Some(command)
}

/// Where it usually is, or else in a directory of PATH, as on NixOS, but never relative to
/// the current one. That can be a repository somebody has just cloned.
fn find(name: &str, path: &OsStr, is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let dirs = std::env::split_paths(path).filter(|dir| dir.is_absolute());
    let mut files = std::iter::once("/usr/bin".into()).chain(dirs).map(|dir| dir.join(name));
    files.find(|file| is_file(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_never_the_one_in_the_current_directory() {
        let found = |path: &str, there: &[&str]| {
            find("xdg-open", path.as_ref(), |file| there.iter().any(|there| file == Path::new(there)))
        };
        let (usual, own) = ("/usr/bin/xdg-open", "/home/me/bin/xdg-open");
        assert_eq!(found("/home/me/bin", &[usual, own]).as_deref(), Some(Path::new(usual)));
        assert_eq!(found("bin:.::/opt:/home/me/bin", &[own]).as_deref(), Some(Path::new(own)));
        let relative = ["xdg-open", "./xdg-open", "bin/xdg-open", "../bin/xdg-open"];
        assert_eq!(found("bin:.::../bin", &relative), None);
        assert_eq!(found("", &relative), None);
    }
}
