//! The keys that work at any time, without the prefix of the keys of tmux (for
//! those see `prefix`): Cmd and a key on macOS. On Windows and Linux it is Ctrl
//! and Shift, as in Windows Terminal, because Super belongs to the system there
//! and plain Ctrl to the programs.
//!
//! Which key does what is decided here, and doing it is up to `main`. All systems
//! are in here on all of them, so that the tests can compare what the user reads
//! about each with what its keys do.

use winit::keyboard::{Key, NamedKey};

use crate::pane::{SplitDir, Toward};
use crate::prefix::Press;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Os {
    Mac,
    Windows,
    Linux,
}

impl Os {
    pub const HERE: Self = if cfg!(target_os = "macos") {
        Self::Mac
    } else if cfg!(windows) {
        Self::Windows
    } else {
        Self::Linux
    };

    /// How a key is written together with those that go with it: "⌘B" or
    /// "Ctrl+Shift+B".
    pub fn chord(self, key: &str) -> String {
        match self {
            Self::Mac => format!("⌘{key}"),
            Self::Windows | Self::Linux => format!("Ctrl+Shift+{key}"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shortcut {
    NewTab,
    /// The same, but the user chooses the shell first.
    PickShell,
    ClosePane,
    NextTab,
    PreviousTab,
    /// By its place in the list, from 0.
    GoToTab(usize),
    /// The next one that waits for the user or is done.
    NextWaiting,
    FindTab,
    /// Puts the tabs in the sidebar or at the top, whichever they are not.
    SwitchList,
    Split(SplitDir),
    NextPane,
    PreviousPane,
    Focus(Toward),
    Search,
    Copy,
    Paste,
}

impl Shortcut {
    pub fn of(press: &Press, os: Os) -> Option<Self> {
        let (mods, mac) = (press.mods, os == Os::Mac);
        if !mac && mods.control_key() && !mods.alt_key() && is_tab(press) {
            return Some(if mods.shift_key() { Self::PreviousTab } else { Self::NextTab });
        }
        let held = if mac { mods.super_key() } else { mods.control_key() && mods.shift_key() };
        if !held {
            return None;
        }
        // On macOS, Shift is a part of some keys, such as `{`. Elsewhere it is one of
        // those that are held, and what counts is the key without them.
        let (key, more) =
            if mac { (&press.key, mods.shift_key()) } else { (&press.plain, mods.alt_key()) };
        match key {
            Key::Character(key) => Self::of_char(key, more),
            _ if mac && !mods.alt_key() => None,
            _ => match press.key {
                Key::Named(NamedKey::ArrowLeft) => Some(Self::Focus(Toward::Left)),
                Key::Named(NamedKey::ArrowRight) => Some(Self::Focus(Toward::Right)),
                Key::Named(NamedKey::ArrowUp) => Some(Self::Focus(Toward::Up)),
                Key::Named(NamedKey::ArrowDown) => Some(Self::Focus(Toward::Down)),
                _ => None,
            },
        }
    }

    /// `more`: with one more key held, Shift on macOS and Alt elsewhere.
    fn of_char(key: &str, more: bool) -> Option<Self> {
        Some(match key {
            "t" | "T" if more => Self::PickShell,
            "t" | "T" => Self::NewTab,
            "w" => Self::ClosePane,
            "}" => Self::NextTab,
            "{" => Self::PreviousTab,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                Self::GoToTab(key.parse::<usize>().ok()? - 1)
            }
            "j" => Self::NextWaiting,
            "p" => Self::FindTab,
            "b" => Self::SwitchList,
            "d" | "D" if more => Self::Split(SplitDir::Stacked),
            "d" | "D" => Self::Split(SplitDir::SideBySide),
            "]" => Self::NextPane,
            "[" => Self::PreviousPane,
            "f" => Self::Search,
            "c" => Self::Copy,
            "v" => Self::Paste,
            _ => return None,
        })
    }
}

pub fn is_tab(press: &Press) -> bool {
    press.key == Key::Named(NamedKey::Tab)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Lang;
    use winit::keyboard::ModifiersState;

    const SYSTEMS: [Os; 3] = [Os::Mac, Os::Windows, Os::Linux];

    /// What the keys do that are written like this. `1-9` and an arrow are several.
    fn all_of(keys: &str, os: Os) -> Vec<Option<Shortcut>> {
        let mut mods = ModifiersState::empty();
        let mut rest = keys;
        let names = [
            ("⌘", ModifiersState::SUPER),
            ("⇧", ModifiersState::SHIFT),
            ("⌥", ModifiersState::ALT),
            ("Ctrl+", ModifiersState::CONTROL),
            ("Shift+", ModifiersState::SHIFT),
            ("Alt+", ModifiersState::ALT),
        ];
        while let Some((key, held)) =
            names.iter().find_map(|(name, held)| Some((rest.strip_prefix(name)?, *held)))
        {
            mods |= held;
            rest = key;
        }
        let named = |keys: &[NamedKey]| keys.iter().map(|key| Key::Named(*key)).collect();
        let typed: Vec<Key> = match rest {
            "Tab" => named(&[NamedKey::Tab]),
            "Arrow" | "矢印" => named(&[
                NamedKey::ArrowLeft,
                NamedKey::ArrowRight,
                NamedKey::ArrowUp,
                NamedKey::ArrowDown,
            ]),
            "1-9" => ('1'..='9').map(|c| Key::Character(c.to_string().into())).collect(),
            key => {
                assert_eq!(key.chars().count(), 1, "{keys}");
                vec![Key::Character(key.to_lowercase().into())]
            }
        };
        typed.into_iter().map(|key| Shortcut::of(&press(key, mods), os)).collect()
    }

    /// As it comes from an American keyboard. `plain` is the key without modifiers, or
    /// what it takes Shift to type, which then counts as held.
    fn press(plain: Key, mut mods: ModifiersState) -> Press {
        let mut press = Press::of_text("");
        press.key = match &plain {
            Key::Character(c) if mods.shift_key() => Key::Character(c.to_uppercase().into()),
            key => key.clone(),
        };
        if matches!(&plain, Key::Character(c) if "{}".contains(c.as_str())) {
            mods |= ModifiersState::SHIFT;
        }
        press.plain = plain;
        press.mods = mods;
        press
    }

    /// The keys of a row in the list, and what they do.
    fn listed(lang: Lang, os: Os) -> Vec<Vec<(String, Vec<Option<Shortcut>>)>> {
        let (_, keys) = lang.all_keys("Ctrl+B", os, true).swap_remove(0);
        let row = |keys: &str| keys.split(' ').map(|key| (key.into(), all_of(key, os))).collect();
        keys.iter().map(|key| row(&key.keys)).collect()
    }

    #[test]
    fn the_list_of_keys_is_what_they_do() {
        for lang in [Lang::En, Lang::Ja] {
            for os in SYSTEMS {
                let does = |os| -> Vec<Vec<Option<Shortcut>>> {
                    let rows = listed(lang, os).into_iter();
                    rows.map(|row| row.into_iter().flat_map(|(_, does)| does).collect()).collect()
                };
                let mut rows = does(os);
                assert!(rows.iter().flatten().all(Option::is_some), "{os:?}: {rows:?}");
                // What a row is about does not depend on the system.
                if os == Os::Windows {
                    assert_eq!(rows.remove(1), [Some(Shortcut::PickShell)]);
                }
                assert_eq!(rows, does(Os::Linux), "{os:?}");
            }
        }
    }

    /// There is no key that does something and is not in the list.
    #[test]
    fn the_list_of_keys_is_complete() {
        let named = [
            NamedKey::Tab,
            NamedKey::ArrowLeft,
            NamedKey::ArrowRight,
            NamedKey::ArrowUp,
            NamedKey::ArrowDown,
            NamedKey::Enter,
            NamedKey::Escape,
            NamedKey::Space,
            NamedKey::F1,
        ];
        let typed = ('!'..='~').map(|c| Key::Character(c.to_string().into()));
        let keys: Vec<Key> = named.map(Key::Named).into_iter().chain(typed).collect();
        for os in SYSTEMS {
            let known: Vec<_> =
                listed(Lang::En, os).into_iter().flatten().flat_map(|(_, does)| does).collect();
            for bits in 0..16 {
                let held = [
                    ModifiersState::SUPER,
                    ModifiersState::CONTROL,
                    ModifiersState::SHIFT,
                    ModifiersState::ALT,
                ];
                let held = held.into_iter().enumerate().filter(|(i, _)| bits >> i & 1 == 1);
                let mods = held.fold(ModifiersState::empty(), |all, (_, one)| all | one);
                for key in &keys {
                    let does = Shortcut::of(&press(key.clone(), mods), os);
                    // Elsewhere it opens a tab: there is nothing to choose from.
                    let other = os != Os::Windows && does == Some(Shortcut::PickShell);
                    assert!(
                        does.is_none() || other || known.contains(&does),
                        "{os:?}: {mods:?} {key:?} is not in the list"
                    );
                    if mods.is_empty() || mods == ModifiersState::SHIFT {
                        assert_eq!(does, None, "{key:?} is for typing");
                    }
                }
            }
        }
    }

    /// The table in the README has the same keys, in the same order.
    #[test]
    fn the_readme_has_the_same_keys() {
        let readme = include_str!("../README.md").replace("\r\n", "\n");
        let table = readme.split("\n## Keys\n").nth(1).expect("a section about them");
        let table = table.lines().skip_while(|line| !line.starts_with("|---"));
        let rows: Vec<Vec<&str>> = table
            .skip(1)
            .take_while(|line| line.starts_with('|'))
            .map(|line| line.split('|').skip(1).map(str::trim).collect())
            .collect();
        // Several keys are written another way there. Ctrl+C and Ctrl+V are only for
        // yagura when there is something to copy or paste, and not in the list.
        let keys = |cell: &str| -> Vec<String> {
            let cell = cell.split(", or Ctrl+").next().unwrap();
            let cell = cell.replace(" – ⌘9", "-9").replace(" – 9", "-9");
            let cell = cell.replace(" and an arrow", "+Arrow").replace("⌥+", "⌥");
            cell.split(" / ").filter(|key| !key.is_empty()).map(String::from).collect()
        };
        for os in SYSTEMS {
            let column = if os == Os::Mac { 1 } else { 2 };
            let written: Vec<Vec<String>> = rows
                .iter()
                .filter(|row| os == Os::Windows || !row[0].contains("(Windows)"))
                .map(|row| keys(row[column]))
                .collect();
            let mut listed: Vec<Vec<String>> = listed(Lang::En, os)
                .into_iter()
                .map(|row| row.into_iter().map(|(key, _)| key).collect())
                .collect();
            // Copy and Paste have a row each there.
            let paste = listed.last_mut().and_then(Vec::pop).expect("the last one");
            listed.push(vec![paste]);
            assert_eq!(written, listed, "{os:?}");
        }
    }
}
