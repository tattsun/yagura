//! The keys of tmux: a prefix (Ctrl+B, unless the settings say otherwise),
//! then one key that says what to do. Which key does what, and for how long
//! yagura waits for it, is decided here; doing it is up to `main`.
//!
//! The model is tmux 3.6: `key-bindings.c` for the keys, and
//! `server_client_key_callback` in `server-client.c` for what happens to one
//! that is not bound (it is dropped) and for the keys that may be repeated
//! without the prefix.
//!
//! What counts is the character a key types, not where the key is: `"` and `{`
//! are in other places on a Japanese keyboard than on an American one. Only
//! when a layout types something other than Latin letters (Russian, Greek,
//! kana) are letters and digits taken from their place on the keyboard.

use std::fmt;
use std::time::{Duration, Instant};

use alacritty_terminal::term::TermMode;
use winit::event::KeyEvent;
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

use crate::pane::{Arrangement, SplitDir, Toward};
use crate::toml::{self, FromToml, Item, Unknown, What};

/// How long after the prefix the keys are shown.
const HESITATION: Duration = Duration::from_millis(250);

/// For how long an arrow can follow another without the prefix (tmux's
/// `repeat-time`).
const REPEAT: Duration = Duration::from_millis(500);

/// What the key after the prefix asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    NewTab,
    NextTab,
    PreviousTab,
    /// The one that was selected before.
    LastTab,
    /// By its place in the list, from 0.
    GoToTab(usize),
    FindTab,
    RenameTab,
    CloseTab,
    Split(SplitDir),
    Focus(Toward),
    NextPane,
    /// The one that had the focus before.
    LastPane,
    NumberPanes,
    ClosePane,
    Zoom,
    SwapWithPrevious,
    SwapWithNext,
    BreakPane,
    /// Moves an edge by that many cells.
    Resize(Toward, u16),
    NextArrangement,
    Arrange(Arrangement),
    EvenOut,
    Rotate,
    CopyMode,
    Paste,
    ListKeys,
    /// Go on with the conversation that was in the pane the last time.
    Resume,
    /// What there is to say about updates, and what can be done about it.
    Updates,
}

impl Action {
    /// Whether tmux binds it with `-r`. Its manual only mentions resizing, but
    /// key-bindings.c has the arrows too.
    fn repeats(self) -> bool {
        matches!(self, Self::Focus(_) | Self::Resize(..))
    }

    /// What a key without Ctrl or Alt does, by the character it types.
    fn of_char(c: char) -> Option<Self> {
        Some(match c {
            'c' => Self::NewTab,
            'n' => Self::NextTab,
            'p' => Self::PreviousTab,
            'l' => Self::LastTab,
            '1'..='9' => Self::GoToTab(c as usize - '1' as usize),
            '0' => Self::GoToTab(9),
            'w' | 'f' => Self::FindTab,
            ',' => Self::RenameTab,
            '&' => Self::CloseTab,
            '%' => Self::Split(SplitDir::SideBySide),
            '"' => Self::Split(SplitDir::Stacked),
            'o' => Self::NextPane,
            ';' => Self::LastPane,
            'q' => Self::NumberPanes,
            'x' => Self::ClosePane,
            'z' => Self::Zoom,
            '{' => Self::SwapWithPrevious,
            '}' => Self::SwapWithNext,
            '!' => Self::BreakPane,
            ' ' => Self::NextArrangement,
            'E' => Self::EvenOut,
            '[' => Self::CopyMode,
            ']' => Self::Paste,
            '?' => Self::ListKeys,
            'r' => Self::Resume,
            'u' => Self::Updates,
            _ => return None,
        })
    }
}

/// A key that was pressed, with all that is needed to tell what it is.
pub struct Press {
    /// What it types, with the modifiers that change that.
    pub key: Key,
    /// The same without any modifier.
    pub plain: Key,
    pub physical: PhysicalKey,
    pub mods: ModifiersState,
    /// The key is being held down.
    pub repeat: bool,
}

impl Press {
    pub fn new(event: &KeyEvent, mods: ModifiersState) -> Self {
        Self {
            key: event.logical_key.clone(),
            plain: event.key_without_modifiers(),
            physical: event.physical_key,
            mods,
            repeat: event.repeat,
        }
    }

    /// Text that an input method typed while yagura waited for a key.
    pub fn of_text(text: &str) -> Self {
        let key = Key::Character(text.into());
        let physical = PhysicalKey::Unidentified(winit::keyboard::NativeKeyCode::Unidentified);
        Self { plain: key.clone(), key, physical, mods: ModifiersState::empty(), repeat: false }
    }

    /// Shift and the like: on their way to another key.
    pub fn is_modifier(&self) -> bool {
        use NamedKey::*;
        matches!(
            self.key,
            Key::Named(
                Alt | AltGraph | CapsLock | Control | Fn | FnLock | NumLock | ScrollLock | Shift
                    | Symbol | SymbolLock | Meta | Hyper | Super
            )
        )
    }

    /// The ASCII character `key` stands for on this press.
    fn char_of(&self, key: &Key) -> Option<char> {
        let c = match key {
            Key::Named(NamedKey::Space) => ' ',
            // On some layouts `"` waits for a letter to go on, such as US
            // International. After the prefix it does not have to.
            Key::Dead(Some(c)) if c.is_ascii() => *c,
            Key::Character(s) => {
                let mut chars = s.chars();
                match (chars.next()?, chars.next()) {
                    (c, None) if c.is_ascii() => c,
                    _ => latin_place(self.physical)?,
                }
            }
            _ => return None,
        };
        // Caps Lock makes no difference.
        Some(if self.mods.shift_key() { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() })
    }

    /// The character it types.
    pub fn typed(&self) -> Option<char> {
        self.char_of(&self.key)
    }

    #[cfg(test)]
    pub fn is_bound(&self) -> bool {
        self.action().is_some()
    }

    fn action(&self) -> Option<Action> {
        let (ctrl, alt) = (self.mods.control_key(), self.mods.alt_key());
        if self.mods.super_key() || (ctrl && alt) {
            return None;
        }
        if let Key::Named(named) = &self.key
            && let Some(toward) = match named {
                NamedKey::ArrowLeft => Some(Toward::Left),
                NamedKey::ArrowRight => Some(Toward::Right),
                NamedKey::ArrowUp => Some(Toward::Up),
                NamedKey::ArrowDown => Some(Toward::Down),
                _ => None,
            }
        {
            return match (ctrl, alt) {
                _ if self.mods.shift_key() => None,
                (true, _) => Some(Action::Resize(toward, 1)),
                (_, true) => Some(Action::Resize(toward, 5)),
                _ => Some(Action::Focus(toward)),
            };
        }
        if ctrl {
            return (self.typed() == Some('o')).then_some(Action::Rotate);
        }
        if alt {
            let plain = self.char_of(&self.plain);
            // With `option_as_alt = false` on macOS, Option is how some
            // layouts type `{`.
            let typed = self.typed().filter(|c| c.is_ascii_punctuation() && plain != Some(*c));
            return typed.and_then(Action::of_char).or_else(|| {
                let digit = self.typed().filter(char::is_ascii_digit).or(plain)?.to_digit(10)?;
                Arrangement::ALL.get((digit as usize).checked_sub(1)?).copied().map(Action::Arrange)
            });
        }
        Action::of_char(self.typed()?)
    }
}

/// The letter or digit that a key has where the alphabet is Latin.
fn latin_place(key: PhysicalKey) -> Option<char> {
    use KeyCode::*;
    let PhysicalKey::Code(code) = key else { return None };
    const LETTERS: [KeyCode; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    const DIGITS: [KeyCode; 10] =
        [Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9];
    let place = |keys: &[KeyCode], first: u8| {
        keys.iter().position(|&key| key == code).map(|i| (first + i as u8) as char)
    };
    place(&LETTERS, b'a').or_else(|| place(&DIGITS, b'0'))
}

/// The prefix itself: Ctrl, Alt or both, and a key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Chord {
    ctrl: bool,
    alt: bool,
    /// In lower case.
    key: char,
}

impl Chord {
    /// As tmux writes keys: `C-b`, `M-a`, `C-Space`, `^b`.
    fn parse(text: &str) -> Option<Self> {
        let (mut ctrl, mut alt) = (false, false);
        let mut rest = text;
        if let Some(key) = rest.strip_prefix('^') {
            (ctrl, rest) = (true, key);
        }
        while let [modifier, b'-', _, ..] = rest.as_bytes() {
            match modifier {
                b'C' | b'c' => ctrl = true,
                b'M' | b'm' => alt = true,
                _ => return None,
            }
            rest = &rest[2..];
        }
        let mut chars = rest.chars();
        let key = match (chars.next()?, chars.next()) {
            _ if rest.eq_ignore_ascii_case("space") => ' ',
            (c, None) if c.is_ascii_graphic() => c.to_ascii_lowercase(),
            _ => return None,
        };
        // One without Ctrl or Alt would get in the way of typing, and one that
        // has no code could not be sent to a program.
        let chord = Self { ctrl, alt, key };
        ((ctrl || alt) && (!ctrl || chord.control_code().is_some())).then_some(chord)
    }

    /// What a terminal sends for Ctrl with this key.
    fn control_code(&self) -> Option<u8> {
        matches!(self.key, 'a'..='z' | ' ' | '@' | '[' | '\\' | ']' | '^' | '_')
            .then_some(self.key.to_ascii_uppercase() as u8 & 0x1f)
    }

    fn is(&self, press: &Press) -> bool {
        let mods = press.mods;
        if mods.super_key() || mods.control_key() != self.ctrl || mods.alt_key() != self.alt {
            return false;
        }
        // Shift makes another key of a letter, but may be what it takes to
        // type a symbol.
        if mods.shift_key() && matches!(self.key, 'a'..='z' | ' ') {
            return false;
        }
        [&press.key, &press.plain].into_iter().any(|key| press.char_of(key) == Some(self.key))
    }

    /// What a program gets when the user presses it twice.
    pub fn bytes(&self, mode: TermMode) -> Vec<u8> {
        // See `key_bytes` in main.rs.
        if mode.contains(TermMode::DISAMBIGUATE_ESC_CODES) {
            let mods = 1 + 2 * self.alt as u8 + 4 * self.ctrl as u8;
            return format!("\x1b[{};{mods}u", self.key as u32).into_bytes();
        }
        let code = if self.ctrl { self.control_code() } else { None };
        let mut bytes = vec![code.unwrap_or(self.key as u8)];
        if self.alt {
            bytes.insert(0, 0x1b);
        }
        bytes
    }
}

impl Chord {
    /// As it is written on the keys: "Ctrl+B".
    pub fn label(&self) -> String {
        let alt = if cfg!(target_os = "macos") { "Option+" } else { "Alt+" };
        let key = match self.key {
            ' ' => "Space".to_string(),
            // With Ctrl, large and small letters are the same.
            key if self.ctrl => key.to_uppercase().collect(),
            key => key.to_string(),
        };
        [if self.ctrl { "Ctrl+" } else { "" }, if self.alt { alt } else { "" }, &key].concat()
    }
}

/// As in the settings.
impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(if self.ctrl { "C-" } else { "" })?;
        f.write_str(if self.alt { "M-" } else { "" })?;
        if self.key == ' ' { f.write_str("Space") } else { write!(f, "{}", self.key) }
    }
}

/// The `prefix` setting: a key, or none at all.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Setting(pub Option<Chord>);

impl Default for Setting {
    fn default() -> Self {
        Self(Some(Chord { ctrl: true, alt: false, key: 'b' }))
    }
}

impl FromToml for Setting {
    fn from_toml(item: Item, unknown: &mut Vec<Unknown>) -> toml::Result<Self> {
        let at = item.at;
        let text = String::from_toml(item, unknown)?;
        if text.eq_ignore_ascii_case("none") {
            return Ok(Self(None));
        }
        Ok(match Chord::parse(&text) {
            Some(chord) => Self(Some(chord)),
            None => {
                unknown.push(Unknown { at, what: What::Key(text) });
                Self::default()
            }
        })
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Idle,
    /// The prefix was pressed, at that time.
    Waiting(Instant),
    /// An action was done that may be repeated without the prefix until then.
    Repeating(Instant),
}

/// What to do with a key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// It has nothing to do with the prefix.
    Pass,
    /// Nothing, and the program does not get it either.
    Drop,
    /// The prefix a second time: the program gets this one.
    Send(Chord),
    Do(Action),
}

pub struct Prefix {
    pub chord: Option<Chord>,
    state: State,
    /// The last key that was not passed on, for as long as it is held down,
    /// and what to do each time it repeats itself. How soon that starts is up
    /// to the system, and it can take longer than `REPEAT`.
    held: Option<(PhysicalKey, Option<Action>)>,
}

impl Prefix {
    pub fn new(Setting(chord): Setting) -> Self {
        Self { chord, state: State::Idle, held: None }
    }

    /// Whether the next key is for yagura.
    pub fn waiting(&self) -> bool {
        matches!(self.state, State::Waiting(_))
    }

    /// Whether the user has waited long enough for the keys to be shown. Those who
    /// know them would only see something flash over their text.
    pub fn hesitates(&self, now: Instant) -> bool {
        matches!(self.state, State::Waiting(since) if now >= since + HESITATION)
    }

    /// The next key is only for yagura if it is an arrow.
    pub fn repeating(&self) -> bool {
        matches!(self.state, State::Repeating(_))
    }

    /// When `expire` or `hesitates` has something new.
    pub fn deadline(&self, now: Instant) -> Option<Instant> {
        match self.state {
            State::Repeating(until) => Some(until),
            State::Waiting(since) => Some(since + HESITATION).filter(|at| *at > now),
            State::Idle => None,
        }
    }

    /// Returns whether it is too late to repeat an action, once.
    pub fn expire(&mut self, now: Instant) -> bool {
        let over = matches!(self.state, State::Repeating(until) if now >= until);
        if over {
            self.state = State::Idle;
        }
        over
    }

    /// Stop waiting. Returns whether it did.
    pub fn cancel(&mut self) -> bool {
        std::mem::replace(&mut self.state, State::Idle) != State::Idle
    }

    /// Something that was open took this key and closed. If the user is slow to
    /// let go of it, the rest is not for the program either.
    pub fn hold(&mut self, press: &Press) {
        self.held = Some((press.physical, None));
    }

    /// A key was pressed. `free`: nothing is open that takes the keys, so the
    /// prefix may start.
    pub fn press(&mut self, press: &Press, free: bool, now: Instant) -> Outcome {
        if press.is_modifier() {
            return Outcome::Pass;
        }
        if press.repeat
            && let Some((key, action)) = self.held
            && key == press.physical
        {
            return match action {
                Some(action) => {
                    self.state = State::Repeating(now + REPEAT);
                    Outcome::Do(action)
                }
                None => Outcome::Drop,
            };
        }
        self.held = None;
        self.expire(now);

        let chord = self.chord.filter(|chord| chord.is(press));
        let action = press.action();
        let outcome = match (self.state, chord, action) {
            (State::Waiting(_), Some(chord), _) => Outcome::Send(chord),
            (State::Waiting(_), None, Some(action)) => Outcome::Do(action),
            // A dead key that is no key of ours: the next one completes it.
            (State::Waiting(_), None, None) if matches!(press.key, Key::Dead(_)) => {
                return Outcome::Drop;
            }
            (State::Waiting(_), None, None) => Outcome::Drop,
            (State::Repeating(_), None, Some(action)) if action.repeats() => Outcome::Do(action),
            (_, Some(_), _) if free => {
                self.state = State::Waiting(now);
                self.held = Some((press.physical, None));
                return Outcome::Drop;
            }
            _ => {
                self.state = State::Idle;
                return Outcome::Pass;
            }
        };
        let repeated = match outcome {
            Outcome::Do(action) if action.repeats() => Some(action),
            _ => None,
        };
        self.state = if repeated.is_some() { State::Repeating(now + REPEAT) } else { State::Idle };
        self.held = Some((press.physical, repeated));
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: ModifiersState = ModifiersState::empty();
    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const ALT: ModifiersState = ModifiersState::ALT;
    const SHIFT: ModifiersState = ModifiersState::SHIFT;

    fn key(text: &str, mods: ModifiersState, code: KeyCode) -> Press {
        let key = Key::Character(text.into());
        Press { plain: key.clone(), key, physical: PhysicalKey::Code(code), mods, repeat: false }
    }

    /// A character typed without Ctrl or Alt, on a key that says nothing.
    fn typed(c: &str) -> Press {
        key(c, NONE, KeyCode::F20)
    }

    fn named(key: NamedKey, mods: ModifiersState) -> Press {
        let code = if key == NamedKey::ArrowUp { KeyCode::ArrowUp } else { KeyCode::F21 };
        let key = Key::Named(key);
        Press { plain: key.clone(), key, physical: PhysicalKey::Code(code), mods, repeat: false }
    }

    fn ctrl_b() -> Press {
        key("b", CTRL, KeyCode::KeyB)
    }

    fn held(press: Press) -> Press {
        Press { repeat: true, ..press }
    }

    fn prefix() -> Prefix {
        Prefix::new(Setting::default())
    }

    /// What `press` does after the prefix.
    fn after_prefix(press: Press) -> Outcome {
        let (mut prefix, now) = (prefix(), Instant::now());
        assert_eq!(prefix.press(&ctrl_b(), true, now), Outcome::Drop);
        assert!(prefix.waiting());
        let outcome = prefix.press(&press, true, now);
        assert!(!prefix.waiting());
        outcome
    }

    #[test]
    fn one_key_after_the_prefix() {
        let (mut prefix, now) = (prefix(), Instant::now());
        assert_eq!(prefix.press(&typed("c"), true, now), Outcome::Pass);
        assert_eq!(prefix.press(&ctrl_b(), true, now), Outcome::Drop);
        assert_eq!(prefix.press(&typed("c"), true, now), Outcome::Do(Action::NewTab));
        assert_eq!(prefix.press(&typed("c"), true, now), Outcome::Pass, "only one");
        // It waits for as long as it takes.
        prefix.press(&ctrl_b(), true, now);
        let later = now + Duration::from_secs(3600);
        assert_eq!(prefix.deadline(later), None);
        assert_eq!(prefix.press(&typed("x"), true, later), Outcome::Do(Action::ClosePane));
    }

    #[test]
    fn every_key_of_the_list() {
        use Action::*;
        for (c, action) in [
            ("c", NewTab),
            ("n", NextTab),
            ("p", PreviousTab),
            ("l", LastTab),
            ("1", GoToTab(0)),
            ("9", GoToTab(8)),
            ("0", GoToTab(9)),
            ("w", FindTab),
            ("f", FindTab),
            (",", RenameTab),
            ("&", CloseTab),
            ("%", Split(SplitDir::SideBySide)),
            ("\"", Split(SplitDir::Stacked)),
            ("o", NextPane),
            (";", LastPane),
            ("q", NumberPanes),
            ("x", ClosePane),
            ("z", Zoom),
            ("{", SwapWithPrevious),
            ("}", SwapWithNext),
            ("!", BreakPane),
            ("]", Paste),
            ("?", ListKeys),
        ] {
            assert_eq!(after_prefix(typed(c)), Outcome::Do(action), "{c}");
        }
        assert_eq!(after_prefix(key("E", SHIFT, KeyCode::KeyE)), Outcome::Do(EvenOut));
        assert_eq!(after_prefix(named(NamedKey::Space, NONE)), Outcome::Do(NextArrangement));
        assert_eq!(after_prefix(key("o", CTRL, KeyCode::KeyO)), Outcome::Do(Rotate));
        let up = |mods| after_prefix(named(NamedKey::ArrowUp, mods));
        assert_eq!(up(NONE), Outcome::Do(Focus(Toward::Up)));
        assert_eq!(up(CTRL), Outcome::Do(Resize(Toward::Up, 1)));
        assert_eq!(up(ALT), Outcome::Do(Resize(Toward::Up, 5)));
        assert_eq!(up(SHIFT), Outcome::Drop);
        for (i, arrangement) in Arrangement::ALL.into_iter().enumerate() {
            let digit = key(&(i + 1).to_string(), ALT, KeyCode::F20);
            assert_eq!(after_prefix(digit), Outcome::Do(Arrange(arrangement)));
        }
    }

    #[test]
    fn other_keys_end_the_wait_and_go_nowhere() {
        // Detaching and sessions among them.
        for c in ["d", "s", "$", "(", ")", "e", "D", ":", "あ", "é"] {
            assert_eq!(after_prefix(typed(c)), Outcome::Drop, "{c}");
        }
        assert_eq!(after_prefix(named(NamedKey::Escape, NONE)), Outcome::Drop);
        assert_eq!(after_prefix(named(NamedKey::Enter, NONE)), Outcome::Drop);
        assert_eq!(after_prefix(key("c", CTRL, KeyCode::KeyC)), Outcome::Drop);
        assert_eq!(after_prefix(key("6", ALT, KeyCode::Digit6)), Outcome::Drop);
        assert_eq!(after_prefix(key("c", ModifiersState::SUPER, KeyCode::KeyC)), Outcome::Drop);
        assert_eq!(after_prefix(key("o", CTRL | ALT, KeyCode::KeyO)), Outcome::Drop);
    }

    #[test]
    fn twice_sends_it_once() {
        let chord = Setting::default().0.unwrap();
        assert_eq!(after_prefix(ctrl_b()), Outcome::Send(chord));
        assert_eq!(chord.bytes(TermMode::empty()), b"\x02");
        assert_eq!(chord.bytes(TermMode::DISAMBIGUATE_ESC_CODES), b"\x1b[98;5u");
        let bytes = |text| Chord::parse(text).unwrap().bytes(TermMode::empty());
        assert_eq!(bytes("C-Space"), b"\0");
        assert_eq!(bytes("C-\\"), b"\x1c");
        assert_eq!(bytes("M-a"), b"\x1ba");
        assert_eq!(bytes("C-M-a"), b"\x1b\x01");
    }

    #[test]
    fn modifiers_on_their_own_do_not_end_the_wait() {
        let (mut prefix, now) = (prefix(), Instant::now());
        prefix.press(&ctrl_b(), true, now);
        for modifier in [NamedKey::Shift, NamedKey::Control, NamedKey::Alt, NamedKey::Super] {
            assert_eq!(prefix.press(&named(modifier, SHIFT), true, now), Outcome::Pass);
        }
        assert!(prefix.waiting());
        let percent = key("%", SHIFT, KeyCode::Digit5);
        assert_eq!(
            prefix.press(&percent, true, now),
            Outcome::Do(Action::Split(SplitDir::SideBySide))
        );
    }

    /// The same characters, on keys that have others in America.
    #[test]
    fn the_character_counts_and_not_the_place() {
        let stacked = Outcome::Do(Action::Split(SplitDir::Stacked));
        assert_eq!(after_prefix(key("\"", SHIFT, KeyCode::Digit2)), stacked, "Japanese");
        assert_eq!(after_prefix(key("\"", SHIFT, KeyCode::Quote)), stacked, "American");
        // The key next to P is @ in Japan and [ in America.
        assert_eq!(after_prefix(key("@", NONE, KeyCode::BracketLeft)), Outcome::Drop);
        let next = Outcome::Do(Action::SwapWithNext);
        assert_eq!(after_prefix(key("}", SHIFT, KeyCode::Backslash)), next, "Japanese");
        // B is where N is in America, on Dvorak.
        let mut prefix = prefix();
        let now = Instant::now();
        assert_eq!(prefix.press(&key("x", CTRL, KeyCode::KeyB), true, now), Outcome::Pass);
        assert_eq!(prefix.press(&key("b", CTRL, KeyCode::KeyN), true, now), Outcome::Drop);
        // In France, digits need Shift.
        let digit = || key("1", SHIFT, KeyCode::Digit1);
        assert_eq!(prefix.press(&digit(), true, now), Outcome::Do(Action::GoToTab(0)));
        let with_alt = Press { plain: Key::Character("&".into()), mods: SHIFT | ALT, ..digit() };
        assert_eq!(
            after_prefix(with_alt),
            Outcome::Do(Action::Arrange(Arrangement::EvenHorizontal))
        );
    }

    #[test]
    fn other_alphabets_go_by_the_place() {
        let (mut prefix, now) = (prefix(), Instant::now());
        for (b, c) in [("и", "с"), ("β", "ψ"), ("こ", "そ"), ("لا", "ؤ")] {
            assert_eq!(prefix.press(&key(b, CTRL, KeyCode::KeyB), true, now), Outcome::Drop, "{b}");
            assert!(prefix.waiting());
            let c = key(c, NONE, KeyCode::KeyC);
            assert_eq!(prefix.press(&c, true, now), Outcome::Do(Action::NewTab));
        }
        assert_eq!(after_prefix(key("У", SHIFT, KeyCode::KeyE)), Outcome::Do(Action::EvenOut));
        assert_eq!(after_prefix(key("ぬ", NONE, KeyCode::Digit1)), Outcome::Do(Action::GoToTab(0)));
    }

    #[test]
    fn caps_lock_changes_nothing() {
        let (mut prefix, now) = (prefix(), Instant::now());
        assert_eq!(prefix.press(&key("B", CTRL, KeyCode::KeyB), true, now), Outcome::Drop);
        assert_eq!(prefix.press(&typed("C"), true, now), Outcome::Do(Action::NewTab));
        assert_eq!(after_prefix(key("e", SHIFT, KeyCode::KeyE)), Outcome::Do(Action::EvenOut));
    }

    #[test]
    fn option_can_compose_symbols_on_macos() {
        let with_option = |typed: &str, plain: &str| {
            after_prefix(Press { plain: Key::Character(plain.into()), ..key(typed, ALT, KeyCode::F20) })
        };
        assert_eq!(with_option("{", "8"), Outcome::Do(Action::SwapWithPrevious), "German");
        let first = Outcome::Do(Action::Arrange(Arrangement::EvenHorizontal));
        assert_eq!(with_option("¡", "1"), first, "American");
        assert_eq!(with_option("1", "1"), first, "Option as Alt");
    }

    #[test]
    fn a_dead_key_is_what_it_looks_like() {
        let dead = |c| Press { key: Key::Dead(Some(c)), ..key("'", SHIFT, KeyCode::Quote) };
        assert_eq!(after_prefix(dead('"')), Outcome::Do(Action::Split(SplitDir::Stacked)));
        // This one still has a letter to come.
        let (mut prefix, now) = (prefix(), Instant::now());
        prefix.press(&ctrl_b(), true, now);
        assert_eq!(prefix.press(&dead('¨'), true, now), Outcome::Drop);
        assert!(prefix.waiting());
    }

    #[test]
    fn text_from_an_input_method_counts_as_a_key() {
        assert_eq!(after_prefix(Press::of_text("c")), Outcome::Do(Action::NewTab));
        assert_eq!(after_prefix(Press::of_text("変換")), Outcome::Drop);
    }

    #[test]
    fn arrows_repeat_for_half_a_second() {
        let (mut prefix, t0) = (prefix(), Instant::now());
        let ms = |n| t0 + Duration::from_millis(n);
        let up = || named(NamedKey::ArrowUp, CTRL);
        let resize = Outcome::Do(Action::Resize(Toward::Up, 1));
        prefix.press(&ctrl_b(), true, ms(0));
        assert_eq!(prefix.press(&up(), true, ms(0)), resize);
        assert!(prefix.repeating() && !prefix.waiting());
        // Each one starts the time anew.
        assert_eq!(prefix.press(&up(), true, ms(499)), resize);
        assert_eq!(prefix.deadline(ms(600)), Some(ms(999)));
        let left = named(NamedKey::ArrowLeft, NONE);
        assert_eq!(prefix.press(&left, true, ms(998)), Outcome::Do(Action::Focus(Toward::Left)));
        assert!(!prefix.expire(ms(1400)));
        assert!(prefix.expire(ms(1498)));
        assert_eq!(prefix.press(&up(), true, ms(1499)), Outcome::Pass);
        // Even if nobody called `expire`.
        prefix.press(&ctrl_b(), true, ms(2000));
        prefix.press(&up(), true, ms(2000));
        assert_eq!(prefix.press(&up(), true, ms(2500)), Outcome::Pass);
        assert!(!prefix.repeating());
    }

    #[test]
    fn a_key_that_does_not_repeat_is_typed() {
        let (mut prefix, now) = (prefix(), Instant::now());
        let arrow = |prefix: &mut Prefix| {
            prefix.press(&ctrl_b(), true, now);
            prefix.press(&named(NamedKey::ArrowUp, NONE), true, now);
        };
        arrow(&mut prefix);
        assert_eq!(prefix.press(&typed("c"), true, now), Outcome::Pass);
        assert!(!prefix.repeating());
        // The prefix starts over.
        arrow(&mut prefix);
        assert_eq!(prefix.press(&ctrl_b(), true, now), Outcome::Drop);
        assert!(prefix.waiting());
        assert_eq!(prefix.press(&typed("c"), true, now), Outcome::Do(Action::NewTab));
    }

    #[test]
    fn the_keys_are_shown_to_those_who_wait() {
        let (mut prefix, start) = (prefix(), Instant::now());
        prefix.press(&ctrl_b(), true, start);
        assert!(!prefix.hesitates(start));
        assert_eq!(prefix.deadline(start), Some(start + HESITATION));
        let later = start + HESITATION;
        assert!(prefix.hesitates(later));
        assert_eq!(prefix.deadline(later), None, "nothing more to wait for");
        assert!(!prefix.expire(later) && prefix.waiting());
        prefix.press(&typed("c"), true, later);
        assert!(!prefix.hesitates(later));
    }

    #[test]
    fn the_key_that_closed_something_is_used_up() {
        let (mut prefix, now) = (Prefix::new(Setting::default()), Instant::now());
        let enter = |repeat| Press { repeat, ..named(NamedKey::Enter, NONE) };
        prefix.hold(&enter(false));
        assert_eq!(prefix.press(&enter(true), true, now), Outcome::Drop);
        assert_eq!(prefix.press(&enter(false), true, now), Outcome::Pass);
        assert_eq!(prefix.press(&enter(true), true, now), Outcome::Pass);
    }

    #[test]
    fn a_key_held_down_does_not_reach_the_program() {
        let (mut prefix, now) = (prefix(), Instant::now());
        prefix.press(&ctrl_b(), true, now);
        assert_eq!(prefix.press(&held(ctrl_b()), true, now), Outcome::Drop);
        assert!(prefix.waiting(), "still the first time");
        assert_eq!(prefix.press(&typed("x"), true, now), Outcome::Do(Action::ClosePane));
        // Whatever it has opened.
        assert_eq!(prefix.press(&held(typed("x")), false, now), Outcome::Drop);
        assert_eq!(prefix.press(&typed("x"), true, now), Outcome::Pass);
        assert_eq!(prefix.press(&held(typed("x")), true, now), Outcome::Pass);
        // An arrow goes on, however long the first repeat takes to come.
        let up = || named(NamedKey::ArrowUp, NONE);
        let focus = Outcome::Do(Action::Focus(Toward::Up));
        prefix.press(&ctrl_b(), true, now);
        assert_eq!(prefix.press(&up(), true, now), focus);
        let later = now + Duration::from_millis(700);
        assert!(prefix.expire(later));
        assert_eq!(prefix.press(&held(up()), true, later), focus);
        assert_eq!(prefix.press(&up(), true, later + Duration::from_millis(400)), focus);
    }

    #[test]
    fn it_can_be_called_off() {
        let (mut prefix, now) = (prefix(), Instant::now());
        assert!(!prefix.cancel());
        prefix.press(&ctrl_b(), true, now);
        assert!(prefix.cancel());
        assert_eq!(prefix.press(&typed("c"), true, now), Outcome::Pass);
        // Not while something is open that takes the keys.
        assert_eq!(prefix.press(&ctrl_b(), false, now), Outcome::Pass);
        assert!(!prefix.waiting());
    }

    #[test]
    fn keys_are_written_as_in_tmux() {
        for (text, written) in [
            ("C-b", "C-b"),
            ("c-B", "C-b"),
            ("^a", "C-a"),
            ("C-Space", "C-Space"),
            ("M-space", "M-Space"),
            ("M-C-x", "C-M-x"),
            ("C-\\", "C-\\"),
            ("M--", "M--"),
        ] {
            let chord = Chord::parse(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(chord.to_string(), written);
            assert_eq!(Chord::parse(written), Some(chord));
        }
        for text in ["", "b", "Space", "ctrl-b", "Ctrl+B", "C-", "C-bb", "C-あ", "S-b", "C-1", "C--", "^"] {
            assert_eq!(Chord::parse(text), None, "{text}");
        }
    }

    #[test]
    fn another_prefix_or_none() {
        let now = Instant::now();
        let with = |text| Prefix::new(Setting(Chord::parse(text)));
        let space = named(NamedKey::Space, CTRL);
        assert_eq!(with("C-Space").press(&space, true, now), Outcome::Drop);
        assert_eq!(with("C-Space").press(&ctrl_b(), true, now), Outcome::Pass);
        assert_eq!(with("C-a").press(&key("a", CTRL | SHIFT, KeyCode::KeyA), true, now), Outcome::Pass);
        assert_eq!(with("C-a").press(&key("a", CTRL | ALT, KeyCode::KeyA), true, now), Outcome::Pass);
        // Shift is how `^` is typed in America.
        assert_eq!(with("C-^").press(&key("^", CTRL | SHIFT, KeyCode::Digit6), true, now), Outcome::Drop);
        let option = Press { plain: Key::Character("a".into()), ..key("å", ALT, KeyCode::KeyA) };
        assert_eq!(with("M-a").press(&option, true, now), Outcome::Drop);
        assert_eq!(Prefix::new(Setting(None)).press(&ctrl_b(), true, now), Outcome::Pass);
    }
}
