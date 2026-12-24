//! What an AI agent in a pane is doing, as far as its screen tells. No agent
//! says so in a way made for programs, so this looks for what the ones people
//! use have in common:
//!
//! ```text
//! I'll wrap the request in a loop.          Edit src/settings.rs?
//!                                           ❯ 1. Yes
//! ✻ Running the tests… (25s · esc to …)       2. No, and tell it what to do
//!
//! ╭──────────────────────────────╮          Esc to cancel
//! │ >                            │
//! ╰──────────────────────────────╯
//!   ? for shortcuts
//! ```
//!
//! If a screen looks different, the last line above the input is taken, and in
//! the worst case that is one that says little.

use crate::title;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// No agent, or one that has ended and that the user has looked at since.
    Idle,
    Working,
    NeedsInput,
    Done,
}

/// The most characters of a line that are kept.
const MAX_CHARS: usize = 160;

/// Of a choice, only this many. The rest is an explanation most of the time.
const MAX_CHOICE: usize = 24;

/// What the agent is doing right now, or empty.
pub fn activity(screen: &[String]) -> String {
    let lines = readable(screen);
    // From the end, because what has scrolled up is over.
    let status = lines.iter().rev().find_map(|line| {
        let text = after_spinner(line)?;
        let (text, more) = text.split_once(" (").unwrap_or((text, ""));
        let busy = text.ends_with('…') || text.ends_with("...") || stops_with_esc(more);
        busy.then(|| text.trim_end_matches(['…', '.', ' ']))
    });
    title::fit(status.unwrap_or_else(|| last_words(&lines)), MAX_CHARS)
}

/// What the agent wants to know, in up to two lines: a question and the choices
/// for the answer. Or else the last thing it has said.
pub fn question(screen: &[String]) -> Vec<String> {
    let lines = readable(screen);
    let choices = |from: usize| -> Vec<&str> {
        // An explanation may stand between two of them.
        let near = lines[from..].iter().take(24);
        let mut found: Vec<&str> = Vec::new();
        for (number, text) in near.filter_map(|line| choice(line)) {
            if number == found.len() + 1 {
                found.push(text);
            }
        }
        found
    };
    let asked = (0..lines.len()).rev().find_map(|at| {
        let line = lines[at];
        let asks = line.ends_with(['?', '？']) && !line.starts_with('?') && choice(line).is_none();
        let choices = if asks { choices(at + 1) } else { return None };
        (choices.len() > 1).then_some((line, choices))
    });
    let lines = match asked {
        Some((question, choices)) => {
            let choices = choices.iter().enumerate().map(|(i, text)| {
                // "Yes, and don't ask again for …", "No (esc)"
                let end = text.find([',', '、', '(', '（']).unwrap_or(text.len());
                let short = title::fit(text[..end].trim_end(), MAX_CHOICE);
                let cut = end < text.len() && !text[end..].starts_with(['(', '（']);
                format!("{} {short}{}", i + 1, if cut { "…" } else { "" })
            });
            vec![title::fit(question, MAX_CHARS), choices.collect::<Vec<_>>().join("  ")]
        }
        // Perhaps a question whose answers look different, or that has none.
        None => {
            let words = above_input(&lines);
            let from = words.len().saturating_sub(3);
            let asked = words[from..].iter().rposition(|line| line.ends_with(['?', '？']));
            let lines = match asked {
                Some(at) => words[from + at..].iter().take(2).copied().collect(),
                None => vec![last_words(&lines)],
            };
            lines.into_iter().map(|line| title::fit(line, MAX_CHARS)).collect()
        }
    };
    lines.into_iter().filter(|line| !line.is_empty()).collect()
}

/// The title of an agent without the mark in front, which says the same as the
/// one yagura draws, and with some agents moves.
pub fn without_mark(title: &str) -> &str {
    let rest = title.trim_start_matches(is_mark).trim_start();
    if rest.is_empty() { title } else { rest }
}

fn is_mark(c: char) -> bool {
    matches!(c, '✳' | '✶' | '✻' | '✽' | '✢' | '✺' | '✦' | '◇' | '◆' | '●' | '○' | '·' | '✋' | '\u{fe0e}' | '\u{fe0f}')
        // Braille, which many programs turn a wheel with.
        || ('\u{2800}'..='\u{28ff}').contains(&c)
}

/// The text after the mark that agents have in front of what they are doing.
fn after_spinner(line: &str) -> Option<&str> {
    let mut chars = line.chars();
    let first = chars.next()?;
    let text = chars.as_str();
    let spins = is_mark(first) || matches!(first, '*' | '•' | '◦' | '■' | '⬝');
    (spins && text.starts_with([' ', '\u{fe0e}', '\u{fe0f}']))
        .then(|| text.trim_start_matches(['\u{fe0e}', '\u{fe0f}', ' ']))
        .filter(|text| !text.is_empty())
}

fn stops_with_esc(text: &str) -> bool {
    text.contains("esc to ") || text.contains("Esc to ")
}

/// "2. No" and "❯ 1) Yes" as a number and a text.
fn choice(line: &str) -> Option<(usize, &str)> {
    let line = line.trim_start_matches(['❯', '›', '>', '●', '○', ' ']);
    let digits = line.find(|c: char| !c.is_ascii_digit()).filter(|n| (1..=2).contains(n))?;
    let text = line[digits..].strip_prefix(['.', ')'])?.trim();
    Some((line[..digits].parse().ok()?, text)).filter(|(_, text)| !text.is_empty())
}

/// The lines without the frames around them, and without those that have
/// nothing to read.
fn readable(screen: &[String]) -> Vec<&str> {
    let drawn = |c: char| ('\u{2500}'..='\u{259f}').contains(&c) || c.is_whitespace();
    let lines = screen.iter().map(|line| line.trim_matches(drawn));
    lines.filter(|line| line.chars().any(char::is_alphanumeric) || is_prompt(line)).collect()
}

/// The line the user types into, with or without something in it.
fn is_prompt(line: &str) -> bool {
    matches!(line.chars().next(), Some('>' | '❯' | '›')) && choice(line).is_none()
}

/// The lines above the one the user types into. What is below that tells about
/// keys and the like.
fn above_input<'l, 'a>(lines: &'l [&'a str]) -> &'l [&'a str] {
    let end = lines.iter().rposition(|line| is_prompt(line)).unwrap_or(lines.len());
    &lines[..end]
}

/// The last thing in them that says something.
fn last_words<'a>(lines: &[&'a str]) -> &'a str {
    let last = above_input(lines).iter().rfind(|line| !is_prompt(line));
    let text = last.or(lines.last()).copied().unwrap_or_default();
    let text = match after_spinner(text) {
        // Without the time it has taken so far.
        Some(text) => text.split_once(" (").map_or(text, |(text, _)| text),
        None => text,
    };
    text.trim_start_matches(['⏺', '⎿', '└', '-', ' '])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(text: &str) -> Vec<String> {
        text.lines().map(String::from).collect()
    }

    const BOX: &str = "\n╭──────────╮\n│ >        │\n╰──────────╯\n  ? for shortcuts\n\n";

    #[test]
    fn tells_what_agents_are_doing() {
        for (text, wanted) in [
            ("⏺ I'll look.\n\n✻ Running the tests… (25s · ↓ 1.2k tokens · esc to interrupt)\n", "Running the tests"),
            ("· Reading 14 commits… (4m 2s)\n", "Reading 14 commits"),
            ("✳ 変更履歴を書いています… (12s)\n", "変更履歴を書いています"),
            ("• Working (12s • esc to interrupt)\n", "Working"),
            ("⠏ Thinking... (esc to cancel, 12s)\n", "Thinking"),
            // Nothing in front of it that turns.
            ("⏺ Bash(cargo test)\n  ⎿  Compiling app v0.1.0\n", "Compiling app v0.1.0"),
            ("Applied edit to src/main.rs\n", "Applied edit to src/main.rs"),
            ("* Running the tests (25s)\n", "Running the tests"),
        ] {
            assert_eq!(activity(&screen(&format!("{text}{BOX}"))), wanted);
            assert_eq!(activity(&screen(text)), wanted, "without a box");
        }
        assert_eq!(activity(&screen(BOX)), "? for shortcuts", "nothing better to say");
        assert_eq!(activity(&[]), "");
    }

    #[test]
    fn a_list_is_not_what_an_agent_is_doing() {
        let text = "✻ Writing… (2s)\n\n* Fast\n* Small (and tidy)\n";
        assert_eq!(activity(&screen(text)), "Writing");
    }

    #[test]
    fn tells_what_agents_ask() {
        let asks = |text: &str| question(&screen(text));
        assert_eq!(
            asks(
                "╭─────────────────────────╮\n│ Edit file               │\n│ src/settings.rs         │\n\
                 │ Edit src/settings.rs?   │\n│ ❯ 1. Yes                │\n│   2. Yes, and don't ask │\n\
                 │   3. No, tell it (esc)  │\n╰─────────────────────────╯\n  Esc to cancel\n"
            ),
            ["Edit src/settings.rs?", "1 Yes  2 Yes…  3 No…"]
        );
        assert_eq!(
            asks("どちらにしますか？\n› 1) 右 (おすすめ)\n    端に寄せる\n  2) 左\n\n  Enter で決定\n"),
            ["どちらにしますか？", "1 右  2 左"]
        );
        // It has stopped, and waits for whatever comes next.
        assert_eq!(asks(&format!("⏺ All 6 tests pass.{BOX}")), ["All 6 tests pass."]);
        assert_eq!(asks(&format!("Shall I go on?{BOX}")), ["Shall I go on?"]);
        assert_eq!(asks("Go on?\n[y] yes  [n] no\n"), ["Go on?", "[y] yes  [n] no"]);
        assert!(asks("").is_empty());
    }

    /// It comes from the program, or from a file the program shows.
    #[test]
    fn what_is_on_the_screen_is_made_fit_to_show() {
        let nasty = format!("Delete \u{202e}it\u{7}{}?\n1. Yes\u{202d}\n2. No\n", "x".repeat(9999));
        for line in question(&screen(&nasty)) {
            assert!(line.chars().count() <= MAX_CHARS, "{line}");
            assert!(!line.contains(['\u{202e}', '\u{202d}', '\u{7}']), "{line}");
        }
        let nasty = format!("✻ {}\u{202e}… (1s)\n", "x".repeat(9999));
        assert_eq!(activity(&screen(&nasty)).chars().count(), MAX_CHARS);
    }

    #[test]
    fn a_title_loses_its_mark() {
        assert_eq!(without_mark("✳ Retry uploads"), "Retry uploads");
        assert_eq!(without_mark("⠐ Retry uploads"), "Retry uploads");
        assert_eq!(without_mark("✳"), "✳");
        assert_eq!(without_mark("Retry uploads"), "Retry uploads");
        assert_eq!(without_mark(""), "");
    }
}
