//! What an AI agent in a pane is doing, as far as its screen tells. This looks for
//! what the ones people use have in common:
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

/// How it is with the agent in a pane. The later ones need the user more, and stand
/// for a tab with several.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum State {
    /// There is none.
    Idle,
    /// At its prompt: it has not been asked for anything yet, or the user has seen
    /// what came of it.
    Resting,
    Working,
    /// It has finished, or ended, and the user has not looked since.
    Done,
    /// It has failed and stopped, and the user has not looked since. Only what says
    /// so itself (see `status`) is known to have failed.
    Failed,
    /// It cannot go on without an answer.
    NeedsInput,
}

impl State {
    /// Whether it wants the user to come.
    pub fn calls(self) -> bool {
        self >= Self::Done
    }
}

/// The most characters of a line that are kept.
const MAX_CHARS: usize = 160;

/// Of a choice, only this many. The rest is an explanation most of the time.
const MAX_CHOICE: usize = 24;

/// What the agent is doing right now, or empty.
pub fn activity(screen: &[String]) -> String {
    let lines = readable(screen);
    // From the end, because what has scrolled up is over.
    let status = lines.iter().rev().find_map(|line| status(line));
    title::fit(status.unwrap_or_else(|| last_words(&lines)), MAX_CHARS)
}

/// Whether the screen says that the agent is working.
pub fn is_busy(screen: &[String]) -> bool {
    let lines = readable(screen);
    // Some say it below the line to type into.
    let below = &lines[lines.len().saturating_sub(4)..];
    // What they say to the user starts with a dot, too, and may end with "…".
    let says = |line: &&str| !line.starts_with(['●', '•']) || stops_with_esc(line);
    below.iter().any(|line| line.contains("esc to interrupt"))
        || lines.iter().any(|line| status(line).is_some() && says(line))
}

/// The text of a line that says what the agent is doing, if it is one.
fn status(line: &str) -> Option<&str> {
    let text = after_spinner(line)?;
    let (text, more) = text.split_once(" (").unwrap_or((text, ""));
    let busy = text.ends_with('…') || text.ends_with("...") || stops_with_esc(more);
    busy.then(|| text.trim_end_matches(['…', '.', ' ']))
}

/// Something the agent waits for an answer to.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Question {
    /// Up to two lines: the question and the choices.
    pub lines: Vec<String>,
    /// It is a dialog, with one of its choices selected or the keys to do that below.
    /// Without either, it may as well be a part of a text that is still being written.
    pub dialog: bool,
}

/// What the agent asks, if it does.
///
/// Many an answer ends with a question. That one does not count, because the agent
/// has finished and is at its prompt again: the line to type into is below it.
pub fn question(screen: &[String]) -> Option<Question> {
    let lines = readable(screen);
    let input = lines.iter().rposition(|line| is_prompt(line));
    // A choice without a number, "❯ No, exit", looks like that line. The keys that
    // are named below it tell which one it is.
    let keys = names_keys(&lines);
    let open = match input {
        Some(at) if !keys => &lines[at + 1..],
        _ => &lines[..],
    };
    let question = |lines: &[&str], dialog| {
        let lines = lines.iter().take(2).map(|line| title::fit(line, MAX_CHARS));
        Some(Question { lines: lines.filter(|line| !line.is_empty()).collect(), dialog })
    };
    if let Some((asked, choices, selected)) = list_to_choose_from(open) {
        return question(&[asked, &choices], keys || selected);
    }
    // Perhaps a question whose answers look different, or that has none.
    let last_asked = |near: usize| {
        let from = open.len().saturating_sub(near);
        open[from..].iter().rposition(|line| is_question(line)).map(|at| from + at)
    };
    if keys {
        // Without a question, what is right above the choices.
        let at = last_asked(12).or(input?.checked_sub(1))?;
        return question(&open[at..], true);
    }
    if input.is_some() {
        return None;
    }
    let yes_or_no = || open.len().checked_sub(1).filter(|&last| is_yes_or_no(open[last]));
    question(&open[last_asked(3).or_else(yes_or_no)?..], false)
}

/// The last question with several choices, these in one line, and whether one of
/// them is selected.
fn list_to_choose_from<'a>(lines: &[&'a str]) -> Option<(&'a str, String, bool)> {
    (0..lines.len()).rev().find_map(|first| {
        choice(lines[first]).filter(|(number, _)| *number == 1)?;
        let mut choices: Vec<String> = Vec::new();
        let mut selected = false;
        // An explanation may stand between two of them.
        for line in lines[first..].iter().take(24) {
            let next = choices.len() + 1;
            if let Some((_, text)) = choice(line).filter(|(number, _)| *number == next) {
                // "Yes, and don't ask again for …", "No (esc)"
                let end = text.find([',', '、', '(', '（']).unwrap_or(text.len());
                let short = title::fit(text[..end].trim_end(), MAX_CHOICE);
                let cut = end < text.len() && !text[end..].starts_with(['(', '（']);
                choices.push(format!("{next} {short}{}", if cut { "…" } else { "" }));
                selected |= line.starts_with(['❯', '›', '>', '●']);
            }
        }
        let above = &lines[..first];
        let asked = above.iter().rev().take(12).find(|line| is_question(line));
        // Not every question ends with a mark. But where nothing is selected either,
        // it is just a list.
        let asked = asked.or(above.last().filter(|_| selected))?;
        (choices.len() > 1).then(|| (*asked, choices.join("  "), selected))
    })
}

fn is_question(line: &str) -> bool {
    line.ends_with(['?', '？']) && !line.starts_with('?') && choice(line).is_none()
}

/// "Add src/main.rs to the chat? (Y)es/(N)o [Yes]:"
fn is_yes_or_no(line: &str) -> bool {
    let answers = line.rsplit_once(['?', '？']).map_or("", |(_, answers)| answers).to_lowercase();
    ["(y)", "(y/n)", "[y/n]", "[yes/no]", "(yes/no)"].iter().any(|yes| answers.contains(yes))
}

/// Whether the last lines, below the choices, say how to choose one.
fn names_keys(lines: &[&str]) -> bool {
    let choices = lines.iter().rposition(|line| is_prompt(line) || choice(line).is_some());
    let below = choices.map_or(&[][..], |at| &lines[at + 1..]).join(" ").to_lowercase();
    ["esc to cancel", "enter to confirm", "enter to select"].iter().any(|keys| below.contains(keys))
}

/// The title of an agent without the mark in front, which says the same as the
/// one yagura draws, and with some agents moves.
pub fn without_mark(title: &str) -> &str {
    let rest = title.trim_start_matches(is_mark).trim_start();
    if rest.is_empty() { title } else { rest }
}

fn is_mark(c: char) -> bool {
    matches!(c, '✳' | '✶' | '✻' | '✽' | '✢' | '✺' | '✦' | '◇' | '◆' | '●' | '○' | '·' | '✋' | '\u{fe0e}' | '\u{fe0f}')
        // What programs turn a wheel with: circles that are filled in part, and Braille.
        || ('◐'..='◗').contains(&c)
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

    /// A newer one, while Claude Code works.
    const LINES: &str = "\n────────────\n❯\n────────────\n  ⏸ manual mode on · esc to interrupt\n";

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
    fn tells_whether_agents_are_busy() {
        for (busy, text) in [
            (true, format!("✻ Running the tests… (25s · esc to interrupt){BOX}")),
            (true, format!("* Pondering… (1s · ↓ 2 tokens){LINES}")),
            (true, format!("✻ 529 overloaded · retrying in 15s · attempt 6/10{LINES}")),
            (true, "• Working (12s • esc to interrupt)\n\n› Ask for a change\n".into()),
            (true, "⠏ Thinking... (esc to cancel, 12s)\n\n> \n  ~/src/app\n".into()),
            (false, format!("⏺ All 6 tests pass.\n\n✻ Worked for 25s{BOX}")),
            (false, format!("● All 6 tests pass. Next would be the queue…{BOX}")),
            (false, "Edit src/settings.rs?\n❯ 1. Yes\n  2. No\n\n  Esc to cancel\n".into()),
            (false, String::new()),
        ] {
            assert_eq!(is_busy(&screen(&text)), busy, "{text}");
        }
    }

    #[test]
    fn tells_what_agents_ask() {
        for (text, wanted) in [
            (
                "╭─────────────────────────╮\n│ Edit file               │\n│ src/settings.rs         │\n\
                 │ Edit src/settings.rs?   │\n│ ❯ 1. Yes                │\n│   2. Yes, and don't ask │\n\
                 │   3. No, tell it (esc)  │\n╰─────────────────────────╯\n  Esc to cancel\n",
                vec!["Edit src/settings.rs?", "1 Yes  2 Yes…  3 No…"],
            ),
            (
                "どちらにしますか？\n› 1) 右 (おすすめ)\n    端に寄せる\n  2) 左\n\n  Enter で決定\n",
                vec!["どちらにしますか？", "1 右  2 左"],
            ),
            // Claude Code 2.1: what was asked before is above it.
            (
                "❯ Retry the uploads\n\n● Bash(make test)\n\n────────────\n Bash command\n\n╌╌╌╌╌╌\n make test\n\
                 ╌╌╌╌╌╌\n Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and always allow access to app\n      \
                 from this project\n   3. No\n\n tab to amend · esc to cancel\n",
                vec!["Do you want to proceed?", "1 Yes  2 Yes…  3 No"],
            ),
            (
                "────────────\n  Ask · Queue\n\n  どのキューを使いますか\n\n  ❯ 1. 速い方\n       高い\n    2. 安い方\n       \
                 遅い\n\n  ↑/↓ to navigate · enter to select · esc to cancel\n",
                vec!["どのキューを使いますか", "1 速い方  2 安い方"],
            ),
            (
                "────────────\n Trust this folder?\n\n ~/src/app\n\n ❯ No, exit\n   Yes, I trust this folder\n\n \
                 enter to confirm · esc to cancel\n",
                vec!["Trust this folder?", "~/src/app"],
            ),
            (
                "  Welcome to Codex\n\n  Choose how you want to use it.\n\n> 1. Sign in\n     With a browser\n\n  \
                 2. Use a key\n\n  Press enter to continue\n",
                vec!["Choose how you want to use it.", "1 Sign in  2 Use a key"],
            ),
            ("Go on?\n[y] yes  [n] no\n", vec!["Go on?", "[y] yes  [n] no"]),
            (
                "Add src/main.rs to the chat? (Y)es/(N)o [Yes]:\n",
                vec!["Add src/main.rs to the chat? (Y)es/(N)o [Yes]:"],
            ),
        ] {
            let question = question(&screen(text)).unwrap_or_default();
            assert_eq!(question.lines, wanted, "{text}");
            // These two have nothing that a text could not have.
            assert_eq!(question.dialog, !text.starts_with("Go on") && !text.starts_with("Add"), "{text}");
        }
    }

    /// It is at its prompt, and waits for whatever comes next.
    #[test]
    fn an_answer_that_ends_with_a_question_is_an_answer() {
        for text in [
            "⏺ All 6 tests pass.",
            "Shall I go on?",
            "● Which one do you prefer?\n\n  1. Retry the upload\n  2. Show an error",
            "● Which one do you prefer?\n\n  1. Retry the upload\n  2. Show an error\n\n✻ Worked for 2s",
        ] {
            for input in [BOX, LINES, "\n> \n", "\n› Ask for a change\n\n  ~/src/app\n"] {
                assert_eq!(question(&screen(&format!("{text}{input}"))), None, "{text}{input}");
            }
        }
        // A list, but nobody is asked to choose.
        assert_eq!(question(&screen("I did this:\n1. Read the file\n2. Changed it\n")), None);
        assert_eq!(question(&[]), None);
    }

    /// It comes from the program, or from a file the program shows.
    #[test]
    fn what_is_on_the_screen_is_made_fit_to_show() {
        let nasty = format!("Delete \u{202e}it\u{7}{}?\n1. Yes\u{202d}\n2. No\n", "x".repeat(9999));
        let lines = question(&screen(&nasty)).expect("a question").lines;
        assert_eq!(lines.len(), 2);
        for line in lines {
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
        assert_eq!(without_mark("◑ Retry uploads"), "Retry uploads");
        assert_eq!(without_mark("✳"), "✳");
        assert_eq!(without_mark("Retry uploads"), "Retry uploads");
        assert_eq!(without_mark(""), "");
    }
}
