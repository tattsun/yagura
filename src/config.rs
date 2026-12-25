//! TOML configuration: ~/.config/yagura/yagura.toml, hot-reloaded on save
//! (see `config_watch`). docs/configuration.md describes every setting; a test
//! below keeps it in line with the structs here.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::agent::State;
use crate::color::Palette;
use crate::lang::Lang;
use crate::prefix;
use crate::toml::{self, FromToml, Item, Problem, Unknown, What};
use crate::update::Mode;

#[derive(Debug, Clone, Default)]
pub struct Config {
    pub font: Font,
    pub terminal: TerminalCfg,
    pub clipboard: ClipboardCfg,
    pub colors: Colors,
    pub ui: UiCfg,
    pub startup: StartupCfg,
    pub keys: KeysCfg,
    pub agents: AgentsCfg,
    pub notifications: NotificationsCfg,
    pub updates: UpdatesCfg,
    pub shell: ShellCfg,
    pub wsl: WslCfg,
}

/// Writes to the OS clipboard requested by terminal applications via OSC 52.
/// Even when on, they only work for the selected pane of a focused window.
/// Reading the clipboard is never allowed (see `term::term_config`). Normal
/// user-initiated copy and paste are unaffected by these settings.
#[derive(Debug, Clone)]
pub struct ClipboardCfg {
    pub osc52_write: bool,
    pub osc52_max_bytes: usize,
}

impl Default for ClipboardCfg {
    fn default() -> Self {
        Self { osc52_write: true, osc52_max_bytes: 100_000 }
    }
}

/// Windows only: the shells a tab can run. The first profile is what a plain
/// new tab opens; the rest are offered by the picker. Changes apply to tabs
/// and panes opened after them (see `shell::current`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellCfg {
    /// Empty = detect: every installed WSL distro, then PowerShell and cmd.
    pub profiles: Vec<ProfileCfg>,
}

/// `program` is required; the rest are optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileCfg {
    /// Label in the picker. Unset = the distro or the program's usual name.
    pub name: Option<String>,
    /// "wsl", "powershell", "pwsh", "cmd", or an executable: a path to it, or
    /// its name if it is in PATH.
    pub program: String,
    /// Arguments for a native Windows shell; ignored by "wsl", which always
    /// runs the distro's login shell. Unset = "-NoLogo" for PowerShell,
    /// nothing for anything else.
    pub args: Option<Vec<String>>,
    /// "wsl" only: which distro. Unset = the default distro.
    pub distro: Option<String>,
    /// PowerShell only: keep the process's working directory in step with
    /// `Set-Location`, so tab titles and cwd inheritance follow `cd`. On by
    /// default; turn it off if the injected `-EncodedCommand` clashes with
    /// arguments of your own.
    pub sync_cwd: Option<bool>,
}

/// Windows only: shells run inside WSL (ConPTY hosts wsl.exe).
#[derive(Debug, Clone, Default)]
pub struct WslCfg {
    /// Shorthand for a single WSL profile: the distro to put first in the
    /// detected list. Ignored once `[[shell.profiles]]` is spelled out.
    pub distro: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UiCfg {
    /// Where the tab list lives: "top" or "sidebar".
    pub tab_list: String,
    /// Sidebar width in logical px. Unset = automatic; dragging the sidebar
    /// edge overrides it at runtime.
    pub sidebar_width: Option<f32>,
    /// Language of yagura's own text: "en", "ja", or "auto" for the one of the
    /// OS (see `Lang::new`).
    pub language: String,
}

impl Default for UiCfg {
    fn default() -> Self {
        Self { tab_list: "sidebar".into(), sidebar_width: None, language: "auto".into() }
    }
}

#[derive(Debug, Clone)]
pub struct StartupCfg {
    /// Open what was open the last time (see `restore`).
    pub restore: bool,
}

impl Default for StartupCfg {
    fn default() -> Self {
        Self { restore: true }
    }
}

#[derive(Debug, Clone, Default)]
pub struct KeysCfg {
    /// The key before the keys of tmux.
    pub prefix: prefix::Setting,
}

#[derive(Debug, Clone, Default)]
pub struct UpdatesCfg {
    /// Unset = yagura asks the user, and does nothing before they say yes.
    pub mode: Option<Mode>,
}

impl UpdatesCfg {
    const MODES: [&str; 3] = ["auto", "notify", "off"];
}

impl FromToml for Option<Mode> {
    fn from_toml(item: Item, unknown: &mut Vec<Unknown>) -> toml::Result<Self> {
        let at = item.at;
        let value = String::from_toml(item, unknown)?;
        Ok(Some(match value.as_str() {
            "auto" => Mode::Auto,
            "notify" => Mode::Notify,
            "off" => Mode::Off,
            _ => {
                let what = What::Value { value, known: &UpdatesCfg::MODES };
                unknown.push(Unknown { at, what });
                // Unlike with the other settings, it is not as if nothing were there: with
                // an `"of"`, yagura must not go and look for updates.
                Mode::Off
            }
        }))
    }
}

#[derive(Debug, Clone)]
pub struct AgentsCfg {
    /// Process names recognized as AI agents (matched against the foreground
    /// process's exe name or leading argv entries).
    pub names: Vec<String>,
    /// Output silence (ms) after which a running agent has stopped working.
    pub quiet_ms: u64,
    /// `"ask"`: yagura offers to go on with a conversation that was open the last time.
    /// `"off"`: neither that, nor is it written down that there was one.
    pub resume: String,
}

impl Default for AgentsCfg {
    fn default() -> Self {
        Self {
            names: ["claude", "codex", "gemini", "aider", "goose", "amp", "cursor-agent"]
                .map(String::from)
                .to_vec(),
            quiet_ms: 1500,
            resume: "ask".into(),
        }
    }
}

impl AgentsCfg {
    pub fn quiet(&self) -> Duration {
        Duration::from_millis(self.quiet_ms)
    }
}

/// What the user gets a notification of. The marks, the card and the number on the
/// Dock do not depend on it.
#[derive(Debug, Clone)]
pub struct NotificationsCfg {
    /// An agent asks something.
    pub waiting: bool,
    /// It has finished, or ended.
    pub done: bool,
    /// It says that it has failed.
    pub failed: bool,
    /// Whether they come with a sound. The system plays it, as it does for others, so
    /// it knows when to be silent.
    pub sound: bool,
}

impl Default for NotificationsCfg {
    fn default() -> Self {
        Self { waiting: true, done: true, failed: true, sound: false }
    }
}

impl NotificationsCfg {
    /// Whether the user wants to be told of an agent in that state.
    pub fn wants(&self, state: State) -> bool {
        match state {
            State::NeedsInput => self.waiting,
            State::Done => self.done,
            State::Failed => self.failed,
            State::Idle | State::Resting | State::Working => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Font {
    pub family: String,
    pub size: f32,
}

impl Font {
    /// `os` is `std::env::consts::OS`.
    fn default_family(os: &str) -> &'static str {
        match os {
            "macos" => "Menlo",
            "windows" => "Consolas",
            _ => "monospace",
        }
    }
}

impl Default for Font {
    fn default() -> Self {
        Self { family: Self::default_family(std::env::consts::OS).into(), size: 15.0 }
    }
}

#[derive(Debug, Clone)]
pub struct TerminalCfg {
    /// Scrollback lines. Lowering it drops the oldest lines of open panes.
    pub scrollback: usize,
    /// Treat Option as Meta (ESC prefix) instead of composing characters.
    pub option_as_alt: bool,
}

impl Default for TerminalCfg {
    fn default() -> Self {
        Self { scrollback: 10_000, option_as_alt: true }
    }
}

/// "#rrggbb" in the file. None means the default, also for one that cannot be
/// read.
#[derive(Debug, Clone, Default)]
pub struct Colors {
    pub background: Option<[u8; 3]>,
    pub foreground: Option<[u8; 3]>,
    pub cursor: Option<[u8; 3]>,
    pub selection_background: Option<[u8; 3]>,
    /// Up to 16 ANSI colors, index 0-15.
    pub palette: Vec<Option<[u8; 3]>>,
}

impl FromToml for Option<[u8; 3]> {
    fn from_toml(item: Item, unknown: &mut Vec<Unknown>) -> toml::Result<Self> {
        let at = item.at;
        let text = String::from_toml(item, unknown)?;
        let color = parse_hex(&text);
        if color.is_none() {
            unknown.push(Unknown { at, what: What::Color(text) });
        }
        Ok(color)
    }
}

/// Reads a struct from the table with its fields as keys. A field without a
/// key keeps its default; one missing from the list does not compile. A text that
/// is not `of` the ones listed for it is told, and the default stays. A number
/// that is not `in` the range given for it is a mistake.
macro_rules! from_table {
    (
        $name:ident { $($field:ident $(of $known:tt)? $(in $range:expr)?),* $(,)? }
        $(requires $required:ident)?
    ) => {
        impl FromToml for $name {
            fn from_toml(item: Item, unknown: &mut Vec<Unknown>) -> toml::Result<Self> {
                let at = item.at;
                let mut table = item.into_table()?;
                $(table.require(stringify!($required), at)?;)?
                let _ = at;
                let Self { $(mut $field),* } = Self::default();
                $(
                    let _at = table.entries.get(stringify!($field)).map(|item| item.at);
                    table.read(stringify!($field), &mut $field, unknown)?;
                    $(if let Some(at) = _at && !$known.contains(&&*$field) {
                        let value = std::mem::replace(&mut $field, Self::default().$field);
                        unknown.push(Unknown { at, what: What::Value { value, known: &$known } });
                    })?
                    $(if let Some(at) = _at && !$range.contains(&$field) {
                        let problem = Problem::OutOfRange($field.to_string());
                        return Err(toml::Error { at, problem });
                    })?
                )*
                unknown.extend(table.rest());
                Ok(Self { $($field),* })
            }
        }

        #[cfg(test)]
        impl $name {
            const KEYS: &[&str] = &[$(stringify!($field)),*];
        }
    };
}

from_table!(Config {
    font,
    terminal,
    clipboard,
    colors,
    ui,
    startup,
    keys,
    agents,
    notifications,
    updates,
    shell,
    wsl,
});
// Drawing text of size 0 is a panic, and one of `1` is what an editor that saves
// by itself has written on the way to `18`.
from_table!(Font { family, size in (4.0..=200.0) });
from_table!(TerminalCfg { scrollback, option_as_alt });
from_table!(ClipboardCfg { osc52_write, osc52_max_bytes });
from_table!(Colors { background, foreground, cursor, selection_background, palette });
from_table!(UiCfg {
    tab_list of ["sidebar", "top"],
    sidebar_width,
    language of (Lang::SETTINGS),
});
from_table!(StartupCfg { restore });
from_table!(KeysCfg { prefix });
from_table!(AgentsCfg { names, quiet_ms, resume of ["ask", "off"] });
from_table!(NotificationsCfg { waiting, done, failed, sound });
from_table!(UpdatesCfg { mode });
from_table!(ShellCfg { profiles });
from_table!(ProfileCfg { name, program, args, distro, sync_cwd } requires program);
from_table!(WslCfg { distro });

fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.strip_prefix('#').unwrap_or(s);
    if s.len() != 6 {
        return None;
    }
    let b = u32::from_str_radix(s, 16).ok()?;
    Some([(b >> 16) as u8, (b >> 8) as u8, b as u8])
}

/// What reading the file came to.
pub struct Loaded {
    /// None if there is a mistake in the file, and nothing in it counts.
    pub config: Option<Config>,
    /// What to tell the user.
    pub problems: Vec<Message>,
}

/// Something to tell about the settings file, or about how yagura has started.
/// `Lang::message` puts it into words where it is shown, and not before.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// Keeps the whole file from being used.
    Mistake { line: usize, problem: Problem },
    /// With what the system says about it.
    CannotRead(String),
    /// The rest of the file counts.
    Unknown { line: usize, what: What },
    /// In place of the ones there is no room for.
    More(usize),
    /// So many folders from the last time are not there any more.
    FoldersGone(usize),
}

impl Message {
    /// Whether the file is not in use because of it.
    pub fn severe(&self) -> bool {
        matches!(self, Self::Mistake { .. } | Self::CannotRead(_))
    }
}

/// The most problems told at once. The rest is only counted.
const MAX_PROBLEMS: usize = 3;

impl Config {
    /// Where the file is, or would be. None without a home directory.
    pub fn path() -> Option<PathBuf> {
        Self::path_in(|name| std::env::var_os(name), std::env::home_dir())
    }

    /// `home` is what the system says when `HOME` does not, as on Windows. An
    /// empty or relative directory does not count (for XDG_CONFIG_HOME, its
    /// specification says so): the file would depend on where yagura was
    /// started. On Windows that includes the `/home/me` of a Unix shell.
    fn path_in(var: impl Fn(&str) -> Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
        let dir = |name| var(name).map(PathBuf::from).filter(|dir| dir.is_absolute());
        let base = dir("XDG_CONFIG_HOME").or_else(|| {
            let home = dir("HOME").or_else(|| home.filter(|dir| dir.is_absolute()))?;
            Some(home.join(".config"))
        })?;
        Some(base.join("yagura").join("yagura.toml"))
    }

    /// Reads the config file. A missing one is not an error (it means the
    /// defaults), one that cannot be read is.
    pub fn load(path: &Path) -> std::io::Result<Loaded> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Self::check(&bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::check(b"")),
            Err(err) => Err(err),
        }
    }

    fn check(bytes: &[u8]) -> Loaded {
        match Self::read(bytes) {
            Ok((config, unknown)) => {
                let all = unknown.len();
                let shown = if all > MAX_PROBLEMS { MAX_PROBLEMS - 1 } else { all };
                let mut problems: Vec<Message> = unknown
                    .into_iter()
                    .take(shown)
                    .map(|Unknown { at, what }| {
                        Message::Unknown { line: toml::line_of(bytes, at), what }
                    })
                    .collect();
                if shown < all {
                    problems.push(Message::More(all - shown));
                }
                Loaded { config: Some(config), problems }
            }
            Err(err) => {
                let line = toml::line_of(bytes, err.at);
                let problem = err.problem;
                Loaded { config: None, problems: vec![Message::Mistake { line, problem }] }
            }
        }
    }

    /// The settings, and what is none, in the order of the file.
    fn read(bytes: &[u8]) -> toml::Result<(Config, Vec<Unknown>)> {
        let text = std::str::from_utf8(bytes)
            .map_err(|err| toml::Error { at: err.valid_up_to(), problem: Problem::NotUtf8 })?;
        let mut unknown = Vec::new();
        let config = Config::from_toml(toml::parse(text)?.into(), &mut unknown)?;
        unknown.sort_by_key(|unknown| unknown.at);
        Ok((config, unknown))
    }

    pub fn palette(&self) -> Palette {
        let mut p = Palette::default();
        let c = &self.colors;
        p.bg = c.background.unwrap_or(p.bg);
        p.fg = c.foreground.unwrap_or(p.fg);
        p.cursor = c.cursor;
        p.selection_bg = c.selection_background.unwrap_or(p.selection_bg);
        for (color, set) in p.ansi.iter_mut().zip(&c.palette) {
            *color = set.unwrap_or(*color);
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefix::Setting;

    impl Config {
        fn parse(text: &str) -> Result<Config, String> {
            Self::read(text.as_bytes()).map(|(config, _)| config).map_err(|err| {
                let line = toml::line_of(text.as_bytes(), err.at);
                format!("line {line}: {}", Lang::En.problem(&err.problem))
            })
        }
    }

    fn told(loaded: &Loaded) -> Vec<String> {
        loaded.problems.iter().map(|problem| Lang::En.message(problem)).collect()
    }

    #[test]
    fn parses_full_config() {
        let cfg = Config::parse(
            r##"
            [font]
            family = "JetBrains Mono"
            size = 13.5

            [terminal]
            scrollback = 50000
            option_as_alt = false

            [clipboard]
            osc52_write = false
            osc52_max_bytes = 4096

            [colors]
            background = "#000000"
            palette = ["#111111", "222222"]
            "##,
        )
        .unwrap();
        assert_eq!(cfg.font.family, "JetBrains Mono");
        assert_eq!(cfg.terminal.scrollback, 50_000);
        assert!(!cfg.terminal.option_as_alt);
        assert!(!cfg.clipboard.osc52_write);
        assert_eq!(cfg.clipboard.osc52_max_bytes, 4096);
        let p = cfg.palette();
        assert_eq!(p.bg, [0, 0, 0]);
        assert_eq!(p.ansi[0], [0x11, 0x11, 0x11]);
        assert_eq!(p.ansi[1], [0x22, 0x22, 0x22]);
    }

    #[test]
    fn parses_shell_profiles() {
        let cfg = Config::parse(
            r#"
            [[shell.profiles]]
            program = "wsl"
            distro = "Ubuntu"

            [[shell.profiles]]
            name = "PS7"
            program = "pwsh"
            args = ["-NoLogo"]
            "#,
        )
        .unwrap();
        assert_eq!(cfg.shell.profiles.len(), 2);
        assert_eq!(cfg.shell.profiles[0].program, "wsl");
        assert_eq!(cfg.shell.profiles[0].distro.as_deref(), Some("Ubuntu"));
        assert!(cfg.shell.profiles[0].name.is_none());
        assert_eq!(cfg.shell.profiles[1].name.as_deref(), Some("PS7"));
        assert_eq!(cfg.shell.profiles[1].args.as_deref(), Some(["-NoLogo".to_string()].as_slice()));
    }

    /// A profile without a program is a mistake worth reporting, not a shell.
    #[test]
    fn a_profile_needs_a_program() {
        let err = Config::parse(
            r#"
            [[shell.profiles]]
            name = "x"
            "#,
        );
        assert!(err.is_err(), "expected a missing-field error");
    }

    /// docs/configuration.md has a row for every setting and for nothing else,
    /// the defaults in it are the real ones, and its examples work.
    #[test]
    fn the_documentation_matches_the_code() {
        let doc = include_str!("../docs/configuration.md").replace("\r\n", "\n");
        let tables = [
            ("font", Font::KEYS),
            ("terminal", TerminalCfg::KEYS),
            ("clipboard", ClipboardCfg::KEYS),
            ("colors", Colors::KEYS),
            ("ui", UiCfg::KEYS),
            ("startup", StartupCfg::KEYS),
            ("keys", KeysCfg::KEYS),
            ("agents", AgentsCfg::KEYS),
            ("notifications", NotificationsCfg::KEYS),
            ("updates", UpdatesCfg::KEYS),
            ("shell.profiles", ProfileCfg::KEYS),
            ("wsl", WslCfg::KEYS),
        ];
        assert_eq!(tables.map(|(table, _)| table.split('.').next().unwrap()), Config::KEYS);
        assert_eq!(ShellCfg::KEYS, ["profiles"]);
        let mut settings: Vec<String> = tables
            .iter()
            .flat_map(|(table, keys)| keys.iter().map(move |key| format!("{table}.{key}")))
            .collect();
        settings.sort();

        let code = format!("{:?} {:?}", Config::default(), ProfileCfg::default());
        let mut documented = Vec::new();
        let mut defaults = String::new();
        let mut table = "";
        for line in doc.lines() {
            if let Some(header) = line.strip_prefix("## `[") {
                table = header.split(']').next().unwrap().trim_start_matches('[');
            }
            let Some(row) = line.strip_prefix("| `") else { continue };
            let cells: Vec<&str> = row.split(" | ").collect();
            let key = cells[0].trim_end_matches('`');
            let setting = format!("{table}.{key}");
            match cells[2].split('`').collect::<Vec<_>>()[..] {
                ["", value, ""] => defaults += &format!("{setting} = {value}\n"),
                ["macOS ", macos, ", Windows ", windows, ", Linux ", linux, ""] => assert_eq!(
                    [macos, windows, linux],
                    ["macos", "windows", "linux"].map(|os| format!("{:?}", Font::default_family(os)))
                ),
                // In words: the code has no value either.
                _ => assert!(
                    ["None", "[]", "\"\""].iter().any(|v| code.contains(&format!("{key}: {v}"))),
                    "the default of {setting} is missing"
                ),
            }
            documented.push(setting);
        }
        documented.sort();
        assert_eq!(documented, settings);

        assert_eq!(Config::check(defaults.as_bytes()).problems, []);
        let mut cfg = Config::parse(&defaults).unwrap();
        assert_eq!(format!("{:?}", cfg.palette()), format!("{:?}", Palette::default()));
        cfg.colors = Colors::default();
        assert_eq!(format!("{cfg:?}"), format!("{:?}", Config::default()));

        for example in doc.split("```toml\n").skip(1).map(|s| s.split("```").next().unwrap()) {
            assert_eq!(Config::check(example.as_bytes()).problems, [], "{example}");
            let cfg = Config::parse(example).unwrap();
            if !cfg.colors.palette.is_empty() {
                assert_eq!(cfg.colors.palette.len(), 16);
                assert_eq!(cfg.palette().ansi, Palette::default().ansi);
            }
            let mut table = "";
            for line in example.lines() {
                if line.starts_with('[') {
                    table = line.trim_matches(['[', ']']);
                } else if let Some((key, _)) = line.split_once(" = ") {
                    assert!(settings.contains(&format!("{table}.{key}")), "{table}.{key}?");
                }
            }
        }
    }

    #[test]
    fn the_prefix_can_be_changed_and_turned_off() {
        let prefix = |text: &str| {
            let Setting(chord) = Config::parse(text).unwrap().keys.prefix;
            chord.map(|chord| chord.to_string())
        };
        assert_eq!(prefix("").as_deref(), Some("C-b"));
        assert_eq!(prefix("[keys]\nprefix = \"C-Space\"").as_deref(), Some("C-Space"));
        assert_eq!(prefix("[keys]\nprefix = \"none\""), None);

        let unreadable = "[keys]\nprefix = \"ctrl-a\"";
        assert_eq!(prefix(unreadable).as_deref(), Some("C-b"));
        assert_eq!(
            told(&Config::check(unreadable.as_bytes())),
            ["yagura.toml:2: `ctrl-a` is not a key; write it like `C-b`, or `none`"]
        );
    }

    #[test]
    fn each_kind_of_notification_can_be_turned_off() {
        use State::*;
        let wants = |text: &str| {
            let cfg = Config::parse(&format!("[notifications]\n{text}")).unwrap().notifications;
            let states = [Idle, Resting, Working, Done, Failed, NeedsInput];
            let wanted: Vec<State> = states.into_iter().filter(|&state| cfg.wants(state)).collect();
            (wanted, cfg.sound)
        };
        assert_eq!(wants(""), (vec![Done, Failed, NeedsInput], false));
        assert_eq!(wants("done = false"), (vec![Failed, NeedsInput], false));
        assert_eq!(wants("failed = false\nsound = true"), (vec![Done, NeedsInput], true));
        assert_eq!(wants("waiting = false"), (vec![Done, Failed], false));
        assert_eq!(wants("waiting = false\ndone = false\nfailed = false"), (vec![], false));
    }

    /// Whoever writes something there does not want to be asked. If it is not clear what
    /// they want, yagura must not send anything.
    #[test]
    fn updates_are_off_after_a_mistake() {
        let mode = |text: &str| {
            let loaded = Config::check(text.as_bytes());
            let problems = told(&loaded);
            (loaded.config.unwrap().updates.mode, problems)
        };
        assert_eq!(mode(""), (None, vec![]));
        assert_eq!(mode("[updates]\nmode = \"auto\""), (Some(Mode::Auto), vec![]));
        assert_eq!(mode("[updates]\nmode = \"notify\""), (Some(Mode::Notify), vec![]));
        assert_eq!(mode("[updates]\nmode = \"off\""), (Some(Mode::Off), vec![]));
        for wrong in ["of", "Auto", "", "on"] {
            let (mode, problems) = mode(&format!("[updates]\nmode = \"{wrong}\""));
            assert_eq!((mode, problems.len()), (Some(Mode::Off), 1), "{wrong}");
        }
        assert!(Config::check(b"[updates]\nmode = false").config.is_none());
    }

    #[test]
    fn unknown_keys_are_named_and_change_nothing() {
        let text = "x = 1\n[font]\nweight = { a = [1] }\nsize = 18\n\
                    [y.z]\na = 1\n[[shell.profiles]]\nprogram = 'cmd'\nnmae = 'x'\n";
        let (cfg, unknown) = Config::read(text.as_bytes()).unwrap();
        assert_eq!(cfg.font.size, 18.0, "an integer will do for a float");
        assert_eq!(cfg.font.family, Font::default().family);
        assert_eq!(cfg.shell.profiles.len(), 1);
        let what = |name: &str| What::Setting(name.into());
        let found: Vec<(usize, What)> = unknown
            .into_iter()
            .map(|Unknown { at, what }| (toml::line_of(text.as_bytes(), at), what))
            .collect();
        assert_eq!(
            found,
            [
                (1, what("x")),
                (3, what("font.weight")),
                (5, what("y")),
                (9, what("shell.profiles.nmae")),
            ]
        );

        let loaded = Config::check(text.as_bytes());
        assert!(loaded.config.is_some());
        assert_eq!(
            told(&loaded),
            [
                "yagura.toml:1: unknown setting `x`",
                "yagura.toml:3: unknown setting `font.weight`",
                "… and 2 more",
            ]
        );
        // Three fit, so none of them has to be left out.
        assert_eq!(Config::check(b"a = 1\nb = 1\nc = 1").problems.len(), 3);
        assert_eq!(Config::check(b"[font]\nsize = 18\n[ui]\nlanguage = 'ja'").problems.len(), 0);
    }

    #[test]
    fn unknown_colors_and_values_are_told_and_keep_their_defaults() {
        let text = "[ui]\ntab_list = 'left'\nlanguage = 'jp'\nsidebar_width = 300\n\
                    [colors]\nbackground = 'black'\nforeground = '#fff'\ncursor = '#010203'\n\
                    palette = [\n'#040506',\n'#12345g',\n'070809',\n]\n";
        let (cfg, unknown) = Config::read(text.as_bytes()).unwrap();
        let found: Vec<(usize, &str)> = unknown
            .iter()
            .map(|Unknown { at, what }| match what {
                What::Setting(it)
                | What::Color(it)
                | What::Key(it)
                | What::Value { value: it, .. } => {
                    (toml::line_of(text.as_bytes(), *at), &**it)
                }
            })
            .collect();
        assert_eq!(found, [(2, "left"), (3, "jp"), (6, "black"), (7, "#fff"), (11, "#12345g")]);

        assert_eq!((&*cfg.ui.tab_list, &*cfg.ui.language), ("sidebar", "auto"));
        assert_eq!(cfg.ui.sidebar_width, Some(300.0));
        let (p, default) = (cfg.palette(), Palette::default());
        assert_eq!((p.bg, p.fg, p.cursor), (default.bg, default.fg, Some([1, 2, 3])));
        assert_eq!(p.ansi[..4], [[4, 5, 6], default.ansi[1], [7, 8, 9], default.ansi[3]]);

        for known in ["[ui]\ntab_list = 'top'", "[ui]\ntab_list = 'sidebar'"] {
            assert_eq!(Config::check(known.as_bytes()).problems, [], "{known}");
        }
        for language in Lang::SETTINGS {
            let known = format!("[ui]\nlanguage = '{language}'");
            assert_eq!(Config::check(known.as_bytes()).problems, [], "{known}");
        }
        // The type is still a mistake.
        assert!(Config::check(b"[colors]\nbackground = 1").config.is_none());
    }

    #[test]
    fn a_mistake_is_told_and_nothing_of_the_file_is_used() {
        for (bytes, wanted) in [
            (&b"[font]\nsize = 18\nfamily = Menlo"[..], "3: cannot read `Menlo`; text goes in quotes"),
            (b"[font\nsize = 18", "1: expected `]`, found the end of the line"),
            (b"[font]\nsize = '18'", "2: expected a number, found a string"),
            // Shift JIS, and what PowerShell 5.1 makes with `>`.
            (b"[font]\n# \x83t\x83H\n", "2: this is not UTF-8 text"),
            (b"\xff\xfe[\0f\0", "1: this is not UTF-8 text"),
        ] {
            let loaded = Config::check(bytes);
            assert!(loaded.config.is_none());
            assert_eq!(told(&loaded), [format!("yagura.toml:{wanted} (settings not applied)")]);
        }
    }

    #[test]
    fn the_file_is_never_looked_for_in_the_current_directory() {
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        let path = |vars: &[(&str, &str)], home: &str| {
            let var = |name: &str| {
                vars.iter().find(|(key, _)| *key == name).map(|(_, value)| value.into())
            };
            Config::path_in(var, Some(home.into()))
        };
        let at = |dir: &str| Some(Path::new(root).join(dir).join("yagura").join("yagura.toml"));
        let (home, xdg, me) = (format!("{root}home"), format!("{root}xdg"), format!("{root}me"));
        assert_eq!(path(&[("HOME", &home), ("XDG_CONFIG_HOME", &xdg)], &me), at("xdg"));
        assert_eq!(path(&[("HOME", &home)], &me), at("home/.config"));
        assert_eq!(path(&[], &me), at("me/.config"));
        for bad in ["", "config", "./config", "~/.config"] {
            assert_eq!(path(&[("HOME", &home), ("XDG_CONFIG_HOME", bad)], &me), at("home/.config"));
            assert_eq!(path(&[("HOME", bad)], &me), at("me/.config"));
            assert_eq!(path(&[("HOME", bad)], bad), None);
        }
    }

    #[test]
    fn a_missing_file_means_the_defaults_and_an_unreadable_one_is_an_error() {
        // Without the `\` at the end that Windows puts there: with it, a directory is
        // "not found" as a file.
        let dir: PathBuf = std::env::temp_dir().components().collect();
        let loaded = Config::load(&dir.join("yagura-no-such-dir").join("yagura.toml")).unwrap();
        assert_eq!(format!("{:?}", loaded.config.unwrap()), format!("{:?}", Config::default()));
        assert!(loaded.problems.is_empty());
        assert!(Config::load(&dir).is_err(), "a directory");
    }

    /// There is no setting for reading the clipboard. A file that asks for one
    /// all the same must load with everything else in it intact.
    #[test]
    fn osc52_read_is_not_a_setting_and_the_others_still_apply() {
        for value in ["true", "false"] {
            let text = format!(
                "[clipboard]\nosc52_read = {value}\nosc52_write = false\n\
                 osc52_max_bytes = 4096\n[font]\nsize = 18.0\n"
            );
            let cfg = Config::parse(&text).unwrap();
            assert!(!cfg.clipboard.osc52_write);
            assert_eq!(cfg.clipboard.osc52_max_bytes, 4096);
            assert_eq!(cfg.font.size, 18.0);
        }
    }

    #[test]
    fn a_wrong_type_is_an_error_that_names_the_line() {
        for (text, wanted) in [
            ("[font]\nsize = \"18\"", "line 2: expected a number, found a string"),
            ("font = 18", "line 1: expected a table, found an integer"),
            ("[terminal]\n\nscrollback = -1", "line 3: -1 is out of range"),
            ("[terminal]\nscrollback = 1.5", "line 2: expected an integer, found a float"),
            ("[font]\nfamily = 'x'\nsize = 0", "line 3: 0 is out of range"),
            ("[font]\nsize = nan", "line 2: NaN is out of range"),
            ("[ui]\nsidebar_width = inf", "line 2: inf is out of range"),
            ("[colors]\npalette = [\n'#000000',\n1]", "line 4: expected a string, found an integer"),
            ("[ui]\n[[shell.profiles]]\nname = 'x'", "line 2: `program` is missing"),
        ] {
            assert_eq!(Config::parse(text).unwrap_err(), wanted, "{text}");
        }
    }

    #[test]
    fn empty_config_is_defaults() {
        let cfg = Config::parse("").unwrap();
        assert_eq!(cfg.font.family, Font::default().family);
        assert_eq!(cfg.terminal.scrollback, 10_000);
        assert!(cfg.clipboard.osc52_write);
        assert_eq!(cfg.clipboard.osc52_max_bytes, 100_000);
        assert!(cfg.wsl.distro.is_none());
        assert!(cfg.shell.profiles.is_empty());
    }
}
