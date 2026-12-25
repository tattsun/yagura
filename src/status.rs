//! What programs say about themselves: the Program Status Protocol, OSC 7501.
//! <https://www.superlogical.com/rex/docs/build/program-status>, revision 0.4.
//!
//! ```text
//! ESC ] 7501 ; state=blocked:kind=permission:msg=UnVuIG1ha2U/ ESC \
//! ```
//!
//! With that nothing has to be guessed from the screen. alacritty_terminal does not
//! know this sequence and drops it, so a [`Scanner`] looks for it in what comes from
//! the program first. What it finds goes into the [`Records`] of the pane.
//!
//! Whatever can write to the terminal can send this: a remote host, or a file that is
//! shown with `cat`. So all of it is checked and has a limit, and nothing of it is
//! ever sent back.

use std::time::Instant;

use crate::title;

/// The answer to a program that asks whether it is understood here. It is the same
/// for everyone.
pub const ANSWER: &str =
    "\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

const PREFIX: &[u8] = b"7501;";
/// How to go on with a program, see [`crate::recall`].
const RECALL: &[u8] = b"7577;";
/// With shell integration (OSC 133), the shell is about to write its prompt.
const PROMPT: &[u8] = b"133;A";

/// Of the whole sequence, from its ESC to its end.
const MAX_SEQUENCE: usize = 4096;
const MAX_KEY: usize = 16;
/// Of a message and a title, in base64 and as text.
const MAX_MESSAGE: (usize, usize) = (2732, 2048);
const MAX_TITLE: (usize, usize) = (256, 192);
const MAX_APP: usize = 32;
const MAX_ID: usize = 128;
const MAX_SEGMENT: usize = 32;
const MAX_LEVELS: usize = 8;
const MAX_RECORDS: usize = 256;

/// The most characters of a message that are shown.
const MAX_SHOWN: usize = 160;

/// Something in the output of a program that has to do with its status.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Signal {
    /// It asks whether it is understood.
    Query,
    Report(Report),
    /// It says how to go on with it the next time. What comes behind the number.
    Recall(Vec<u8>),
    /// A shell is at its prompt again, so what ran before is over.
    Prompt,
    /// Everything about the terminal starts over (RIS).
    Reset,
}

/// Where the next ESC ends that a sequence may begin with which matters here. Of one at
/// the very end, that is not known yet.
///
/// All output comes through here, and a program that writes in colors has an ESC every
/// few bytes. So this first asks whole blocks, without a branch for each byte: then the
/// compiler makes it compare many of them at once.
fn next_escape(bytes: &[u8]) -> Option<usize> {
    const BLOCK: usize = 64;
    // OSC 7501, 7577 or 133, or RIS. Titles and links have other numbers.
    let begins = |a: u8, b: u8, c: u8| {
        (a == 0x1b) & ((b == b'c') | ((b == b']') & ((c == b'7') | (c == b'1'))))
    };
    let mut at = 0;
    while let Some(block) = bytes.get(at..at + BLOCK + 2) {
        let next = block[1..].iter().zip(&block[2..]);
        let any = |any: bool, (&a, (&b, &c)): (&u8, (&u8, &u8))| any | begins(a, b, c);
        if block[..BLOCK].iter().zip(next).fold(false, any) {
            break;
        }
        at += BLOCK;
    }
    let rest = &bytes[at..];
    let end = rest.len().saturating_sub(2);
    let found = rest.windows(3).position(|next| begins(next[0], next[1], next[2]));
    let last = || rest[end..].iter().position(|&byte| byte == 0x1b).map(|last| end + last);
    found.or_else(last).map(|escape| at + escape + 1)
}

/// Finds the signals in what a program writes, however it is cut into pieces.
///
/// The same rule as in the parser of the terminal makes this easy: an ESC ends
/// whatever was going on, and starts something new. So nothing else has to be looked
/// for in the rest of the output.
#[derive(Default)]
pub struct Scanner {
    at: At,
    /// What has come after `ESC ]` so far.
    body: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum At {
    /// In a text, or a sequence that does not matter here.
    #[default]
    Text,
    /// Behind an ESC.
    Escape,
    /// In a sequence that may be one of these.
    Command,
    /// Behind an ESC in it, which is the first half of its end.
    End,
}

impl Scanner {
    /// Every byte the program writes comes through here.
    pub fn read(&mut self, mut bytes: &[u8], mut found: impl FnMut(Signal)) {
        while let Some(&byte) = bytes.first() {
            if self.at == At::Text {
                let Some(behind) = next_escape(bytes) else { return };
                bytes = &bytes[behind..];
                self.at = At::Escape;
                continue;
            }
            bytes = &bytes[1..];
            self.at = match (self.at, byte) {
                (At::End, b'\\') | (At::Command, 0x07) => {
                    let end = if byte == 0x07 { 1 } else { 2 };
                    if self.body.len() + 2 + end <= MAX_SEQUENCE {
                        signal(&self.body).map(&mut found);
                    }
                    At::Text
                }
                (At::Command, 0x1b) => At::End,
                // CAN and SUB break it off.
                (At::Command, 0x18 | 0x1a) => At::Text,
                (At::Command, _) => {
                    self.body.push(byte);
                    self.may_matter()
                }
                (_, b']') => {
                    self.body.clear();
                    At::Command
                }
                (_, b'c') => {
                    found(Signal::Reset);
                    At::Text
                }
                (_, 0x1b) => At::Escape,
                _ => At::Text,
            };
        }
    }

    /// Most sequences are for something else. Those that never end are given up.
    fn may_matter(&self) -> At {
        let start = |of: &[u8]| self.body.iter().zip(of).all(|(a, b)| a == b);
        let ours = [PREFIX, RECALL, PROMPT].into_iter().any(start) && self.body.len() < MAX_SEQUENCE;
        if ours { At::Command } else { At::Text }
    }
}

fn signal(body: &[u8]) -> Option<Signal> {
    if let Some(rest) = body.strip_prefix(PROMPT) {
        return (rest.is_empty() || rest[0] == b';').then_some(Signal::Prompt);
    }
    if let Some(body) = body.strip_prefix(RECALL) {
        return Some(Signal::Recall(body.to_vec()));
    }
    let body = body.strip_prefix(PREFIX)?;
    if body.trim_ascii() == b"?" {
        return Some(Signal::Query);
    }
    Report::parse(body).map(Signal::Report)
}

/// What a program says it is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Says {
    /// At rest, until the user wants something.
    Idle,
    Working,
    Done,
    /// It cannot go on without the user.
    Blocked,
    /// It has failed, and stopped.
    Error,
}

/// What it needs from the user when it is blocked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Permission,
    Question,
    Auth,
}

/// One report. It is about one part of the program, or with an empty `id` about the
/// program itself.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Report {
    id: String,
    /// None: forget the part, and everything below it.
    record: Option<Record>,
}

/// What is known of one part of a program: exactly what its last report said. (Its
/// `progress` is shown nowhere, so it is not kept.)
#[derive(Clone, PartialEq, Eq, Debug)]
struct Record {
    says: Says,
    kind: Option<Kind>,
    app: Option<String>,
    title: String,
    message: String,
}

impl Report {
    /// None if it breaks a rule that makes the whole of it void. Nothing may have
    /// changed by then, so this is all done before anybody hears of it.
    fn parse(body: &[u8]) -> Option<Self> {
        let (mut id, mut state, mut kind, mut app) = (String::new(), None, None, None);
        let (mut title, mut message) = (String::new(), String::new());
        for pair in body.split(|&byte| byte == b':') {
            let Some(equals) = pair.iter().position(|&byte| byte == b'=') else { continue };
            let (key, value) = (pair[..equals].trim_ascii(), pair[equals + 1..].trim_ascii());
            let in_value = |b: &u8| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(b);
            if key.is_empty()
                || !key.iter().all(u8::is_ascii_lowercase)
                || !value.iter().all(in_value)
            {
                continue;
            }
            if key.len() > MAX_KEY {
                return None;
            }
            let value = str::from_utf8(value).ok()?;
            match key {
                b"state" => state = Some(value),
                b"id" => id = Some(value).filter(|id| is_id(id))?.into(),
                b"kind" => {
                    kind = match value {
                        "permission" => Some(Kind::Permission),
                        "question" => Some(Kind::Question),
                        "auth" => Some(Kind::Auth),
                        _ => None,
                    }
                }
                b"app" if value.len() > MAX_APP => return None,
                b"app" => app = Some(value.to_string()).filter(|app| is_name(app)),
                b"title" => title = text(value, MAX_TITLE)?,
                b"msg" => message = text(value, MAX_MESSAGE)?,
                // There may be more keys one day.
                _ => {}
            }
        }
        let says = match state? {
            "idle" => Says::Idle,
            "working" => Says::Working,
            "done" => Says::Done,
            "blocked" => Says::Blocked,
            "error" => Says::Error,
            "clear" => return Some(Self { id, record: None }),
            // Nor is a state that is not known yet the same as being idle.
            _ => return None,
        };
        let kind = kind.filter(|_| says == Says::Blocked);
        Some(Self { id, record: Some(Record { says, kind, app, title, message }) })
    }
}

/// The characters of an app, and of each part of an id.
fn is_name(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
}

fn is_id(id: &str) -> bool {
    id.len() <= MAX_ID
        && id.split('/').count() <= MAX_LEVELS
        && id.split('/').all(|part| is_name(part) && part.len() <= MAX_SEGMENT)
}

/// A text in base64, whose length before and after decoding has a limit. None if
/// there is anything wrong with it.
pub fn text(encoded: &str, (max_encoded, max): (usize, usize)) -> Option<String> {
    if encoded.len() > max_encoded {
        return None;
    }
    // The = at the end may be missing, but only all of them.
    let missing = if encoded.contains('=') { 0 } else { encoded.len().wrapping_neg() % 4 };
    let decoded = crate::signature::base64(&format!("{encoded}{}", "=".repeat(missing)))?;
    let text = String::from_utf8(decoded).ok()?;
    (text.len() <= max && !text.chars().any(char::is_control)).then_some(text)
}

/// The text without what cannot be seen, or changes the order of what can, and no
/// longer than anybody would read.
fn fit_to_show(text: &str) -> String {
    let invisible = |c: char| {
        matches!(c,
            // Soft hyphens, joiners, fillers, and spaces without a width,
            '\u{ad}' | '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{206f}'
            | '\u{3164}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
            // characters for shorthand and music, and a second alphabet for tags.
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
    };
    let seen: String = text.chars().filter(|&c| !invisible(c)).collect();
    title::fit(&seen, MAX_SHOWN)
}

/// What the programs in a terminal have said about themselves.
#[derive(Default, Debug)]
pub struct Records {
    /// By id, the last one to be updated at the end.
    all: Vec<(String, Entry)>,
    /// When the last report came, if whoever sent it is still there.
    heard: Option<Instant>,
}

#[derive(Debug)]
struct Entry {
    record: Record,
    at: Instant,
    /// The user has had it in front of them since.
    seen: bool,
    /// The program has ended since.
    ended: bool,
}

impl Entry {
    /// It has finished or failed, and the user does not know yet.
    fn is_news(&self) -> bool {
        matches!(self.record.says, Says::Done | Says::Error) && !self.seen
    }
}

/// What it all comes to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Word {
    /// It has not finished or failed if the user has seen that already.
    pub says: Says,
    pub kind: Option<Kind>,
    /// What it is doing or waiting for, if it says so.
    pub text: String,
    /// What the program calls itself, if it does.
    pub app: Option<String>,
}

impl Records {
    pub fn report(&mut self, report: Report, now: Instant) {
        let Report { id, record } = report;
        let Some(record) = record else {
            let below = format!("{id}/");
            self.all.retain(|(at, _)| !id.is_empty() && *at != id && !at.starts_with(&below));
            // Whoever has only ever taken something back has not said anything.
            self.heard = self.heard.map(|_| now);
            return;
        };
        self.heard = Some(now);
        self.all.retain(|(at, _)| *at != id);
        if self.all.len() == MAX_RECORDS {
            self.all.remove(0);
        }
        self.all.push((id, Entry { record, at: now, seen: false, ended: false }));
    }

    /// Whatever ran at that time has ended, and what it was doing is over. That it has
    /// finished or failed stays until the user has seen it.
    pub fn ended(&mut self, at: Instant) {
        for (_, entry) in &mut self.all {
            entry.ended |= entry.at <= at;
        }
        self.all.retain(|(_, entry)| !entry.ended || entry.is_news());
        self.heard = self.heard.filter(|&heard| heard > at);
    }

    /// The user has the terminal in front of them.
    pub fn looked(&mut self) {
        for (_, entry) in &mut self.all {
            entry.seen = true;
        }
        self.all.retain(|(_, entry)| !entry.ended);
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// None if nothing that runs here has said anything. Then yagura has to find out
    /// by itself.
    ///
    /// If one part of a program waits for the user, it all does. It has not finished
    /// before every part has, and then a failure counts more than the rest.
    pub fn word(&self) -> Option<Word> {
        let rank = |(_, entry): &&(String, Entry)| match entry.record.says {
            Says::Blocked => 4,
            Says::Working => 3,
            Says::Error if !entry.seen => 2,
            Says::Done if !entry.seen => 1,
            _ => 0,
        };
        let highest = self.all.iter().map(|entry| rank(&entry)).max();
        let mut these = self.all.iter().filter(|entry| Some(rank(entry)) == highest);
        let (id, entry) = match highest {
            None => {
                let word = Word { says: Says::Idle, kind: None, text: String::new(), app: None };
                return self.heard.map(|_| word);
            }
            // The one that has waited the longest.
            Some(4) => these.next()?,
            // The program itself, or else the part with the latest news.
            Some(_) => these.clone().find(|(id, _)| id.is_empty()).or(these.next_back())?,
        };
        let Record { says, kind, title, message, .. } = &entry.record;
        // The title of a program itself is that of the tab.
        let title = if id.is_empty() { String::new() } else { fit_to_show(title) };
        let mut texts = vec![title, fit_to_show(message)];
        texts.retain(|text| !text.is_empty());
        Some(Word {
            says: if highest == Some(0) { Says::Idle } else { *says },
            kind: *kind,
            text: texts.join(": "),
            app: self.app_of(id).map(String::from),
        })
    }

    /// If it does not say, that of the nearest part above it that does.
    fn app_of(&self, id: &str) -> Option<&str> {
        let own = self.all.iter().find(|(at, _)| at == id).and_then(|(_, at)| at.record.app.as_deref());
        let above = id.rsplit_once('/').map_or("", |(above, _)| above);
        own.or_else(|| self.app_of(Some(above).filter(|_| !id.is_empty())?))
    }
}

#[cfg(test)]
pub mod tests {
    use std::time::Duration;

    use super::*;

    /// What is found in these pieces of output. Of a report, what it leaves on an
    /// empty terminal.
    fn read(pieces: &[&[u8]]) -> Vec<String> {
        let mut scanner = Scanner::default();
        let mut found = Vec::new();
        for piece in pieces {
            scanner.read(piece, |signal| {
                found.push(match signal {
                    Signal::Report(report) => match &report.record {
                        Some(record) => format!("{}{:?} {}", report.id, record.says, record.message),
                        None => format!("{}clear", report.id),
                    },
                    other => format!("{other:?}"),
                });
            });
        }
        found
    }

    #[test]
    fn finds_reports_in_the_output() {
        let long = [b"\x1b]7501;state=done;".as_slice(), &[b'x'; 5000], b"\x07"].concat();
        let longest = |n: usize| {
            let start = b"\x1b]7501;state=done:more=";
            [start, &*vec![b'x'; n - start.len() - 1], b"\x07"].concat()
        };
        let (just, over) = (longest(MAX_SEQUENCE), longest(MAX_SEQUENCE + 1));
        for (output, wanted) in [
            (&b"\x1b]7501;state=done\x1b\\"[..], &["Done "][..]),
            (b"\x1b]7501;state=done\x07", &["Done "]),
            (b"one\x1b[31mtwo\x1b]7501;state=working:msg=UnVu\x07three\x1b]7501;state=idle\x1b\\", &["Working Run", "Idle "]),
            (b"\x1b]7501;?\x07", &["Query"]),
            (b"\x1b]7501; ? \x1b\\", &["Query"]),
            // Whether that is right is not decided here.
            (b"a\x1b]7577;pid=1:x\x1b\\b\x1b]7577;?\x07", &["Recall([112, 105, 100, 61, 49, 58, 120])", "Recall([63])"]),
            (b"\x1b]7577;pid=1\x18\x1b]757;?\x07\x1b]75777;?\x07", &[]),
            // Our own answer, back from a shell that repeats it, is no question.
            (ANSWER.as_bytes(), &[]),
            // It ends in the middle, and something else begins.
            (b"\x1b]7501;state=do\x1b[2J", &[]),
            (b"\x1b]7501;state=do\x1b]7501;state=error\x07", &["Error "]),
            (b"\x1b]7501;state=done\x1b\x1b\\", &[]),
            (b"\x1b]7501;state=done\x18\x07", &[]),
            (b"\x1b]7501;state=done\x1a\x07", &[]),
            // Others have an ESC and a BEL, too.
            (b"\x1b]0;7501;state=done\x07\x1b]7501state=done\x07\x1b]750;state=done\x07", &[]),
            (b"\x1b]8;;https://example.com\x1b\\x\x1b]8;;\x1b\\\x1b]777;a\x07\x1b]7;b\x07", &[]),
            (b"\x1b\x1b]7501;state=done\x07", &["Done "]),
            (b"]7501;state=done\x07", &[]),
            (&long, &[]),
            (&just, &["Done "]),
            (&over, &[]),
            // The shell, and the terminal.
            (b"\x1b]133;A\x07$ \x1b]133;B\x07", &["Prompt"]),
            (b"\x1b]133;A;cl=m;aid=1\x1b\\\x1b]133;D;0\x1b\\", &["Prompt"]),
            (b"\x1b]133;AB\x07\x1b]1337;A\x07", &[]),
            (b"\x1bc\x1b(c\x1b[c\x1b[!p", &["Reset"]),
            // Far from the beginning, and on both sides of where a block ends.
            (&[&[b'x'; 63][..], b"\x1b]7501;state=done\x07", &[b'x'; 300], b"\x1bc"].concat(), &["Done ", "Reset"]),
            (&[&[b'x'; 63][..], b"\x1b]133;A\x07", &[b'x'; 61], b"\x1bc"].concat(), &["Prompt", "Reset"]),
            (&[&[b'x'; 64][..], b"\x1bc", &b"\x1b[31mx".repeat(40), b"\x1b]7501;?\x07"].concat(), &["Reset", "Query"]),
        ] {
            let name = String::from_utf8_lossy(&output[..output.len().min(60)]).into_owned();
            assert_eq!(read(&[output]), wanted, "{name:?}");
            // Wherever it is cut in two, and byte by byte.
            for at in (0..output.len()).filter(|at| at % (1 + output.len() / 200) == 0) {
                assert_eq!(read(&[&output[..at], &output[at..]]), wanted, "{name:?} at {at}");
            }
            assert_eq!(read(&output.chunks(1).collect::<Vec<_>>()), wanted, "{name:?}");
        }
    }

    #[test]
    fn goes_on_after_a_sequence_without_an_end() {
        let text = vec![b'.'; 3 * MAX_SEQUENCE];
        let done = b"\x1b]7501;state=done\x07";
        assert_eq!(read(&[b"\x1b]7501;state=working:msg=", &text, done]), ["Done "]);
        // And does not keep all of it.
        let mut scanner = Scanner::default();
        scanner.read(b"\x1b]7501;state=working:msg=", |_| {});
        scanner.read(&text, |_| {});
        assert!(scanner.body.capacity() <= 2 * MAX_SEQUENCE);
    }

    pub fn encode(text: &[u8]) -> String {
        const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for part in text.chunks(3) {
            let bits = part.iter().fold(0, |bits, &b| bits << 8 | u32::from(b)) << (8 * (3 - part.len()));
            for i in 0..=part.len() {
                out.push(LETTERS[(bits >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    }

    /// The record that a report makes: "state kind app title|message".
    fn parse(body: &str) -> Option<String> {
        let report = Report::parse(body.as_bytes())?;
        let Some(Record { says, kind, app, title, message }) = report.record else {
            return Some("clear".into());
        };
        let kind = kind.map_or(String::new(), |kind| format!(" {kind:?}"));
        let app = app.map_or(String::new(), |app| format!(" app={app}"));
        let texts = if title.is_empty() && message.is_empty() { "".into() } else { format!(" {title}|{message}") };
        let id = if report.id.is_empty() { "".into() } else { format!("{} ", report.id) };
        Some(format!("{id}{says:?}{kind}{app}{texts}"))
    }

    #[test]
    fn takes_what_the_protocol_allows() {
        for (body, wanted) in [
            ("state=idle", "Idle"),
            ("state=blocked:kind=permission:app=terraform:msg=QXBwbHkgMw", "Blocked Permission app=terraform |Apply 3"),
            ("state=blocked:kind=question", "Blocked Question"),
            ("state=blocked:kind=auth", "Blocked Auth"),
            ("state=error:msg=ZmFpbGVk", "Error |failed"),
            ("state=clear", "clear"),
            ("state=done:id=build/test:title=VGVzdA==", "build/test Done Test|"),
            // With or without the = at the end, and with nothing at all.
            ("state=done:msg=VGVzdA==", "Done |Test"),
            ("state=done:msg=VGVzdA", "Done |Test"),
            ("state=done:msg=", "Done"),
            // Spaces, and what is not known yet or makes no sense.
            (" state = done : app = make ", "Done app=make"),
            ("state=done:sound=loud:x=1", "Done"),
            ("state=done:kind", "Done"),
            ("state=done:=x:::", "Done"),
            ("state=done:Msg=bm8=:m1=bm8=", "Done"),
            ("state=done:app=ma;ke", "Done"),
            ("state=done:app=a/b", "Done"),
            ("state=done:app=", "Done"),
            ("state=blocked:kind=coffee", "Blocked"),
            ("state=working:progress=40", "Working"),
            ("state=working:progress=lots", "Working"),
            // Only what is blocked has a kind.
            ("state=working:kind=permission", "Working"),
            // The last one counts.
            ("state=done:state=error:app=a:app=b", "Error app=b"),
            ("state=blocked:kind=auth:kind=coffee", "Blocked"),
        ] {
            assert_eq!(parse(body).as_deref(), Some(wanted), "{body}");
        }
    }

    #[test]
    fn refuses_what_it_does_not() {
        let of = |key: &str, text: &str| format!("state=done:{key}={}", encode(text.as_bytes()));
        for body in [
            "",
            "?",
            "msg=VGVzdA==",
            "state",
            "state=",
            "state=Done",
            "state=sleeping",
            "state=done:state=sleeping",
            // Not base64, not UTF-8.
            "state=done:msg=VGVzd",
            "state=done:msg=VGVzdA=",
            "state=done:msg=VG=zdA==",
            "state=done:msg=VGVz_A==",
            "state=done:title=/w",
            // An id that is none must not end up as that of the program itself.
            "state=done:id=",
            "state=done:id=/",
            "state=done:id=a/",
            "state=done:id=/a",
            "state=done:id=a//b",
            "state=done:id=a=b",
            "state=clear:id=a,b",
            // Control characters, the C1 ones too.
            &of("msg", "two\nlines"),
            &of("msg", "\u{1b}]0;x"),
            &of("title", "tab\there"),
            &of("msg", "\u{7f}"),
            &of("msg", "\u{85}"),
            // One bad pair is enough, even if a good one follows.
            &format!("{}:msg=VGVzdA==", of("msg", "\u{0}")),
        ] {
            assert_eq!(parse(body), None, "{body}");
        }
    }

    #[test]
    fn everything_has_a_limit() {
        let id = |parts: usize, len: usize| vec!["i".repeat(len); parts].join("/");
        // 8 parts with 128 characters are 7 of 15 and one of 16.
        let longest = format!("{}/{}", id(7, 15), "i".repeat(16));
        for (key, at, over) in [
            ("msg", encode(&[b'm'; 2048]), encode(&[b'm'; 2049])),
            ("title", encode(&[b't'; 192]), encode(&[b't'; 193])),
            ("app", "a".repeat(32), "a".repeat(33)),
            ("id", id(1, 32), id(1, 33)),
            ("id", id(8, 2), id(9, 2)),
            ("id", longest.clone(), longest + "i"),
        ] {
            assert!(parse(&format!("state=done:{key}={at}")).is_some(), "{key} {}", at.len());
            assert_eq!(parse(&format!("state=done:{key}={over}")), None, "{key} {}", over.len());
        }
        assert!(parse(&format!("state=done:{}=1", "k".repeat(16))).is_some());
        assert_eq!(parse(&format!("state=done:{}=1", "k".repeat(17))), None);
        // The length of the text in base64 counts first, whatever would come of it.
        assert_eq!(parse(&format!("state=done:title={}", "=".repeat(257))), None);
    }

    /// Goes through these steps, one a second, and tells the word after each.
    fn story(steps: &[&str]) -> Vec<String> {
        let start = Instant::now();
        let mut records = Records::default();
        let words = steps.iter().zip(1..).map(|(step, second)| {
            let now = start + Duration::from_secs(second);
            match *step {
                "prompt" | "gone" => records.ended(now),
                // It takes a moment until yagura knows.
                "gone before" => records.ended(now - Duration::from_millis(1500)),
                "look" => records.looked(),
                "reset" => records.reset(),
                body => records.report(Report::parse(body.as_bytes()).expect(body), now),
            }
            records.word().map_or("-".into(), |word| {
                let kind = word.kind.map_or(String::new(), |kind| format!(" {kind:?}"));
                let app = word.app.map_or(String::new(), |app| format!(" by {app}"));
                let text = if word.text.is_empty() { word.text } else { format!(" {}", word.text) };
                format!("{:?}{kind}{app}{text}", word.says)
            })
        });
        words.collect()
    }

    #[test]
    fn a_report_replaces_the_one_before() {
        for (steps, wanted) in [
            // An agent, from its start to its end.
            (
                &["state=blocked:kind=permission:app=a:msg=T2s/", "state=clear", "state=idle:app=a", "state=working:app=a",
                  "state=done:app=a", "look", "state=working", "state=clear", "gone"][..],
                &["Blocked Permission by a Ok?", "Idle", "Idle by a", "Working by a",
                  "Done by a", "Idle by a", "Working", "Idle", "-"][..],
            ),
            // Nothing is left of the one before.
            (
                &["state=blocked:kind=auth:app=a:msg=T2s/", "state=blocked"],
                &["Blocked Auth by a Ok?", "Blocked"],
            ),
            // Who takes something back without having said anything has not said anything.
            (&["state=clear", "state=clear:id=a", "state=idle"], &["-", "-", "Idle"]),
            // It finishes twice.
            (&["state=done", "look", "state=done"], &["Done", "Idle", "Done"]),
            (&["state=error", "look", "state=idle"], &["Error", "Idle", "Idle"]),
        ] {
            assert_eq!(story(steps), wanted, "{steps:?}");
        }
    }

    #[test]
    fn several_parts_have_one_word() {
        for (steps, wanted) in [
            // The deployment from the text of the protocol.
            (
                &["state=working:app=deploy:msg=R28=", "state=working:id=us-east:title=VVM=:msg=UHVzaA==",
                  "state=blocked:kind=permission:id=eu-west:title=RVU=:msg=T2s/", "state=done:id=us-east",
                  "state=clear:id=us-east", "state=clear:id=eu-west", "state=done:app=deploy"][..],
                &["Working by deploy Go", "Working by deploy Go",
                  "Blocked Permission by deploy EU: Ok?", "Blocked Permission by deploy EU: Ok?",
                  "Blocked Permission by deploy EU: Ok?", "Working by deploy Go", "Done by deploy"][..],
            ),
            // Without one for the whole, the latest news counts.
            (
                &["state=working:id=a:msg=QQ==", "state=working:id=b:msg=Qg==", "state=done:id=b", "state=error:id=a"],
                &["Working A", "Working B", "Working A", "Error"],
            ),
            // Of two that wait, the one that has waited for longer.
            (
                &["state=blocked:id=a:msg=QQ==", "state=blocked:id=b:msg=Qg==", "state=working:id=a"],
                &["Blocked A", "Blocked A", "Blocked B"],
            ),
            // At its prompt, while a part of it goes on.
            (
                &["state=idle", "state=working:id=a", "state=blocked:id=a", "state=done:id=a", "look"],
                &["Idle", "Working", "Blocked", "Done", "Idle"],
            ),
            // The app of the nearest one above, whether there is one in between or not.
            (
                &["state=idle:app=a", "state=idle:id=x:app=b", "state=blocked:id=x/y/z", "state=clear:id=x/y",
                  "state=blocked:id=xy/z"],
                &["Idle by a", "Idle by a", "Blocked by b", "Idle by a", "Blocked by a"],
            ),
            // What is cleared takes with it what is below, and nothing else.
            (
                &["state=blocked:id=a", "state=blocked:id=a/b/c", "state=blocked:id=ab", "state=clear:id=a", "state=clear"],
                &["Blocked", "Blocked", "Blocked", "Blocked", "Idle"],
            ),
        ] {
            assert_eq!(story(steps), wanted, "{steps:?}");
        }
    }

    #[test]
    fn what_ended_has_nothing_more_to_say() {
        for (steps, wanted) in [
            (&["state=working", "prompt"][..], &["Working", "-"][..]),
            (&["state=blocked", "gone"], &["Blocked", "-"]),
            (&["state=idle", "gone"], &["Idle", "-"]),
            // The next program has begun to speak in the meantime.
            (&["state=working:id=a", "state=idle", "gone before"], &["Working", "Working", "Idle"]),
            // What came of it stays until the user knows.
            (&["state=done", "prompt", "prompt", "look"], &["Done", "Done", "Done", "-"]),
            (&["state=error", "gone", "look"], &["Error", "Error", "-"]),
            (&["state=done", "look", "gone"], &["Done", "Idle", "-"]),
            (&["state=working", "state=done:id=a", "gone", "look"], &["Working", "Working", "Done", "-"]),
            // Or until the next one has something to say about the same.
            (&["state=done", "gone", "state=working", "gone"], &["Done", "Done", "Working", "-"]),
            (&["state=done", "state=working:id=a", "reset"], &["Done", "Working", "-"]),
        ] {
            assert_eq!(story(steps), wanted, "{steps:?}");
        }
    }

    #[test]
    fn the_oldest_record_makes_room() {
        let mut records = Records::default();
        let mut report = |body: &str| {
            records.report(Report::parse(body.as_bytes()).unwrap(), Instant::now());
            records.all.len()
        };
        for i in 0..MAX_RECORDS {
            assert_eq!(report(&format!("state=idle:id=a/{i}")), i + 1);
        }
        // One that is known needs no room.
        assert_eq!(report("state=working:id=a/0"), MAX_RECORDS);
        assert_eq!(report("state=idle"), MAX_RECORDS);
        let has = |id: &str| records.all.iter().any(|(at, _)| at == id);
        assert!(has("a/0") && !has("a/1") && has("a/2") && has(""));
    }

    /// It comes from whoever can write to the terminal, and goes onto a card.
    #[test]
    fn a_message_is_shown_as_it_reads() {
        let long = "x".repeat(400);
        for (message, wanted) in [
            ("Run cargo test?", "Run cargo test?"),
            ("テストを実行しますか？", "テストを実行しますか？"),
            // As it is, markup or not.
            ("<b>&amp;</b> %s", "<b>&amp;</b> %s"),
            ("safe\u{202e}txt.exe\u{2066}", "safetxt.exe"),
            ("a\u{200b}\u{2060}\u{feff}\u{ad}\u{e0041}\u{3164}b", "ab"),
            ("a\u{2028}b", "ab"),
            ("⚠\u{fe0f} careful", "⚠\u{fe0f} careful"),
            ("  \u{200b} ", ""),
            (&long, &format!("{}…", "x".repeat(MAX_SHOWN - 1))),
        ] {
            let body = format!("state=blocked:msg={}", encode(message.as_bytes()));
            let mut records = Records::default();
            records.report(Report::parse(body.as_bytes()).unwrap(), Instant::now());
            assert_eq!(records.word().unwrap().text, wanted, "{message:?}");
        }
    }
}
