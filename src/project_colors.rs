//! Which color a project has. It has to be the same tomorrow, or it would be of
//! no help in finding the project, so a color stays with the first project that
//! gets it and is written to a small file. A new project gets the color that
//! the fewest have.
//!
//! Only Git repositories have one. All other places share a color that says
//! nothing (`Hue::Neutral`), or else everything around the terminal would change
//! its color with every directory that someone walks through.
//!
//! The file has a line for each project: a number that is made from the path and
//! cannot be turned back into it, and the color.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::theme::PROJECT_COLORS;

/// Of older projects, only this many are read.
const MAX_KNOWN: usize = 500;

pub struct ProjectColors {
    known: Vec<(u64, usize)>,
    file: Option<PathBuf>,
}

impl ProjectColors {
    pub fn load() -> Self {
        Self::load_from(directory().map(|dir| dir.join("project-colors")))
    }

    /// Without a file, nothing is remembered.
    pub fn load_from(file: Option<PathBuf>) -> Self {
        let text = file.as_ref().and_then(|file| std::fs::read_to_string(file).ok());
        let lines: Vec<(u64, usize)> =
            text.unwrap_or_default().lines().filter_map(parse_line).collect();
        let mut known: Vec<(u64, usize)> = Vec::new();
        // Two windows may have written the same project: the first one counts.
        for &(id, color) in &lines[lines.len().saturating_sub(MAX_KNOWN)..] {
            if known.iter().all(|(other, _)| *other != id) {
                known.push((id, color));
            }
        }
        Self { known, file }
    }

    /// The color that a repository already has. `name` is its path, with what tells
    /// apart two of the same path (see `shell::Fs`).
    pub fn known(&self, name: &str) -> Option<usize> {
        let id = id_of(name);
        self.known.iter().find(|(known, _)| *known == id).map(|(_, color)| *color)
    }

    /// The same, but it gets one if it has none.
    pub fn of(&mut self, name: &str) -> usize {
        if let Some(color) = self.known(name) {
            return color;
        }
        let id = id_of(name);
        let first = (id % PROJECT_COLORS as u64) as usize;
        let uses = |color: usize| self.known.iter().filter(|(_, c)| *c == color).count();
        let color = (0..PROJECT_COLORS)
            .map(|i| (first + i) % PROJECT_COLORS)
            .min_by_key(|&color| uses(color))
            .unwrap_or(first);
        self.known.push((id, color));
        if let Some(file) = self.file.clone() {
            // Not on the thread that draws: the disk may be slow.
            std::thread::spawn(move || append(&file, &format!("{id:016x} {color}\n")));
        }
        color
    }
}

fn parse_line(line: &str) -> Option<(u64, usize)> {
    let (id, color) = line.split_once(' ')?;
    let color = color.trim().parse().ok().filter(|&color| color < PROJECT_COLORS)?;
    Some((u64::from_str_radix(id, 16).ok()?, color))
}

/// If this fails, the color may be another one next time. That is not worth a
/// message.
fn append(file: &Path, line: &str) {
    let _ = file.parent().map(std::fs::create_dir_all);
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    if let Ok(mut file) = options.append(true).create(true).open(file) {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Where programs keep what they want to remember and the user does not edit.
pub fn directory() -> Option<PathBuf> {
    let dir = |name| std::env::var_os(name).map(PathBuf::from).filter(|dir| dir.is_absolute());
    let base = if cfg!(windows) {
        dir("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        dir("HOME")?.join("Library/Application Support")
    } else {
        dir("XDG_STATE_HOME").or_else(|| Some(dir("HOME")?.join(".local/state")))?
    };
    Some(base.join("yagura"))
}

/// FNV-1a. The hashes of the standard library may change with its version.
fn id_of(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_share_a_color_only_when_all_are_taken() {
        let mut colors = ProjectColors::load_from(None);
        let of = |colors: &mut ProjectColors, n: usize| colors.of(&format!("/home/me/{n}"));
        let first: Vec<usize> = (0..PROJECT_COLORS).map(|n| of(&mut colors, n)).collect();
        let mut sorted = first.clone();
        sorted.sort();
        assert_eq!(sorted, (0..PROJECT_COLORS).collect::<Vec<_>>());
        of(&mut colors, 99);
        // The others keep what they have.
        let again: Vec<usize> = (0..PROJECT_COLORS).map(|n| of(&mut colors, n)).collect();
        assert_eq!(again, first);
    }

    #[test]
    fn colors_are_remembered() {
        let dir = std::env::temp_dir().join(format!("yagura-colors-{}", std::process::id()));
        let file = dir.join("state/project-colors");
        let mut colors = ProjectColors::load_from(Some(file.clone()));
        let wanted = [colors.of("/home/me/app"), colors.of("/home/me/lib")];
        // To ask for one gives none away.
        assert_eq!(colors.known("/home/me/app"), Some(wanted[0]));
        assert_eq!(colors.known("/home/me"), None);
        let lines = || std::fs::read_to_string(&file).unwrap_or_default().lines().count();
        for _ in 0..500 {
            if lines() == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(lines(), 2);
        append(&file, "nonsense\n0000000000000000 77\n");
        let mut later = ProjectColors::load_from(Some(file));
        assert_eq!([later.of("/home/me/app"), later.of("/home/me/lib")], wanted);
        assert_eq!(later.known.len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_path_always_gives_the_same_number() {
        assert_eq!(id_of(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(id_of("a"), 0xaf63_dc4c_8601_ec8c);
    }
}
