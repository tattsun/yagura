//! Whose title is it? Prompts commonly title the terminal (the stock Debian
//! and Ubuntu bashrc sends `user@host: dir`), and nothing takes that title
//! down when the shell starts a program. Most programs never set one of their
//! own, so without telling the two apart they would all run under a title that
//! describes the shell.
//!
//! A title is also text from whatever can write to the terminal (a remote
//! host, a file that was `cat`ed) or name a directory, and it ends up in the
//! window title, the tab list, dialogs and OS notifications. [`sanitize`] is
//! what every such string goes through first.

use std::time::Instant;

/// The most characters of a title that are kept. No tab or notification has
/// room for more, and vte puts no limit of its own on an OSC string.
const MAX_CHARS: usize = 256;

/// Text fit for a title: no control characters, nothing that reorders the
/// text around it (`\u{202e}exe.txt` reads as `txt.exe`) or breaks the line,
/// and no more than [`MAX_CHARS`] of it.
pub fn sanitize(text: &str) -> String {
    fit(text, MAX_CHARS)
}

/// The same with a limit of one's own.
pub fn fit(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars().filter(|&c| !is_unsafe(c));
    let mut out: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        out.pop();
        out.push('…');
    }
    out.trim().to_string()
}

fn is_unsafe(c: char) -> bool {
    // C0, DEL and C1.
    c.is_control()
        || matches!(c,
            // The bidirectional marks, embeddings, overrides and isolates,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            // and the line and paragraph separators.
            | '\u{2028}' | '\u{2029}')
}

/// The title last set through OSC 0/2, and whether it is the shell's.
///
/// The escape sequence does not say who sent it, and asking who is in the
/// foreground when it arrives is no answer either: on Windows that comes from
/// a poll up to 300ms old, so a prompt drawn right after a program exits would
/// look like that program's work, and a program's first title like the
/// shell's. What settles it is the shell being seen in the foreground *after*
/// the title was set — a program that set it is gone by then.
#[derive(Default)]
pub struct OscTitle {
    current: Option<(String, Instant)>,
    /// The last title known to be the shell's. Kept by text, so a prompt that
    /// sets the title it had before is recognized without another sighting
    /// (the next command may already be running by the next poll).
    shell: Option<String>,
}

impl OscTitle {
    pub fn set(&mut self, title: Option<String>, now: Instant) {
        self.current = title.filter(|t| !t.is_empty()).map(|t| (t, now));
    }

    /// A bare shell was in the pane's foreground at `at`.
    pub fn shell_seen(&mut self, at: Instant) {
        if let Some((title, set_at)) = &self.current
            && at >= *set_at
            && self.shell.as_ref() != Some(title)
        {
            self.shell = Some(title.clone());
        }
    }

    /// The title to show. The shell's own only counts while the shell is what
    /// is running.
    pub fn get(&self, program_running: bool) -> Option<&str> {
        let (title, _) = self.current.as_ref()?;
        let stale = program_running && self.shell.as_ref() == Some(title);
        (!stale).then_some(title.as_str())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const PROMPT: &str = "me@host: ~/src";

    fn set(title: &mut OscTitle, text: &str, at: Instant) {
        title.set(Some(text.into()), at);
    }

    #[test]
    fn the_prompts_title_does_not_outlive_the_prompt() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut title = OscTitle::default();
        set(&mut title, PROMPT, ms(0));
        title.shell_seen(ms(200));
        assert_eq!(title.get(false), Some(PROMPT));
        // `make` starts and sets no title of its own.
        assert_eq!(title.get(true), None);
        // Back at the prompt.
        assert_eq!(title.get(false), Some(PROMPT));
    }

    #[test]
    fn a_programs_own_title_wins() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut title = OscTitle::default();
        set(&mut title, PROMPT, ms(0));
        title.shell_seen(ms(200));
        // The poll that still saw the shell predates the program's title.
        set(&mut title, "Claude Code", ms(400));
        title.shell_seen(ms(300));
        assert_eq!(title.get(true), Some("Claude Code"));
        set(&mut title, "Claude Code: busy", ms(900));
        assert_eq!(title.get(true), Some("Claude Code: busy"));
    }

    #[test]
    fn a_prompt_drawn_before_the_next_poll_is_still_the_shells() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut title = OscTitle::default();
        set(&mut title, PROMPT, ms(0));
        title.shell_seen(ms(200));
        set(&mut title, "vim", ms(500));
        // vim exits, the prompt is back, and `make` starts before any poll
        // could see the shell again.
        set(&mut title, PROMPT, ms(900));
        assert_eq!(title.get(true), None);
    }

    #[test]
    fn a_new_prompt_title_replaces_the_remembered_one() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut title = OscTitle::default();
        set(&mut title, PROMPT, ms(0));
        title.shell_seen(ms(200));
        set(&mut title, "me@host: ~/elsewhere", ms(500));
        title.shell_seen(ms(600));
        assert_eq!(title.get(true), None);
        assert_eq!(title.get(false), Some("me@host: ~/elsewhere"));
    }

    #[test]
    fn control_and_bidi_characters_are_dropped() {
        // C0, DEL and C1 (U+009B is an 8-bit CSI).
        assert_eq!(sanitize("a\0b\x07c\x1b[31md\ne\r\tf\x7fg\u{9b}h"), "abc[31mdefgh");
        for c in (0..0x20).chain(0x7f..0xa0).filter_map(char::from_u32) {
            assert_eq!(sanitize(&format!("a{c}b")), "ab", "U+{:04X}", c as u32);
        }
        for c in ['\u{61c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}',
            '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '\u{2028}', '\u{2029}']
        {
            assert_eq!(sanitize(&format!("a{c}b")), "ab", "U+{:04X}", c as u32);
        }
        // Everything else is none of its business: Japanese, emoji joined by
        // U+200D, right-to-left scripts, the quotes PowerShell cares about.
        for text in ["日本語 漢字", "👩\u{200d}💻 claude", "שלום", "it’s ‘fine’", "~/src: vim"] {
            assert_eq!(sanitize(text), text);
        }
        assert_eq!(sanitize(" \u{202e} "), "");
    }

    #[test]
    fn long_titles_are_cut() {
        let fits = "漢".repeat(MAX_CHARS);
        assert_eq!(sanitize(&fits), fits);
        let cut = sanitize(&"漢".repeat(1_000_000));
        assert_eq!(cut.chars().count(), MAX_CHARS);
        assert!(cut.ends_with("漢…"));
        assert_eq!(sanitize(&cut), cut, "sanitizing twice changes nothing");
        // What is dropped does not count against the limit.
        assert_eq!(sanitize(&format!("{fits}\x07\x07")), fits);
    }

    #[test]
    fn an_empty_title_is_no_title() {
        let mut title = OscTitle::default();
        set(&mut title, "", Instant::now());
        assert_eq!(title.get(false), None);
        set(&mut title, PROMPT, Instant::now());
        title.set(None, Instant::now());
        assert_eq!(title.get(false), None);
    }
}
