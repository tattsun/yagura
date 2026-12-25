//! What programs say about how to go on with them the next time: the Program Resume
//! Protocol, OSC 7577.
//! <https://www.superlogical.com/rex/docs/build/program-resume>, revision 0.6.
//!
//! ```text
//! ESC ] 7577 ; pid=74877:time=1795543200:argv=Y29kZXg=,cmVzdW1l,…:mac=9dbb… ESC \
//! ```
//!
//! That way yagura knows which conversation an agent is in, and does not have to take the
//! latest one of the folder.
//!
//! **Not everybody is listened to.** Whatever can write to the terminal can send this: a
//! remote host, or a file that is shown with `cat`. So every pane has a [`Token`], which
//! only what is started in it gets to know, in its environment. A report comes with a hash
//! of itself and the token.
//!
//! **What is reported is not run.** It is a command, but all that yagura takes from it is
//! which [`Agent`] it is for and the [`Id`] of a conversation. The command that it types
//! when the user asks for that is one of its own (see [`crate::resume`]). So a program that
//! knows the token and lies can offer another conversation, and nothing else.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::procinfo::{self, Kin};
use crate::resume::{Agent, Id, STILL_THERE};
use crate::signature;
use crate::status;

/// Where the token is. A program that finds none does not report anything.
pub const VARIABLE: &str = "OSC7577_TOKEN";

/// How far the time of a report may be from now. An old one may be a recording.
const WINDOW: Duration = Duration::from_secs(60);

/// There are not that many programs in a pane that can be gone on with.
const MAX_KNOWN: usize = 64;

/// Only for the programs in one pane, and another one every time.
#[derive(Clone)]
pub struct Token(String);

impl Token {
    /// For a pane in which yagura may listen. With the rights of an administrator, it does
    /// not: it would have more of them than some of the programs that report.
    pub fn for_pane() -> Option<Self> {
        if has_all_rights() { None } else { Self::new() }
    }

    /// None if there is nothing random in this system.
    fn new() -> Option<Self> {
        let mut bytes = [0; 32];
        fill_randomly(&mut bytes).then(|| Self(hex(&bytes)))
    }

    /// For the environment of a pane.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(unix)]
fn has_all_rights() -> bool {
    unsafe extern "C" {
        fn geteuid() -> std::os::raw::c_uint;
    }
    unsafe { geteuid() == 0 }
}

#[cfg(windows)]
fn has_all_rights() -> bool {
    crate::update::is_elevated() != Some(false)
}

#[cfg(unix)]
fn fill_randomly(bytes: &mut [u8]) -> bool {
    use std::io::Read;
    std::fs::File::open("/dev/urandom").is_ok_and(|mut file| file.read_exact(bytes).is_ok())
}

#[cfg(windows)]
fn fill_randomly(bytes: &mut [u8]) -> bool {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let (start, len) = (bytes.as_mut_ptr(), bytes.len() as u32);
    let system = std::ptr::null_mut();
    unsafe { BCryptGenRandom(system, start, len, BCRYPT_USE_SYSTEM_PREFERRED_RNG) == 0 }
}

/// What the programs in a pane have reported.
#[derive(Default)]
pub struct Recalls {
    /// None: nobody can know it, so nobody is listened to.
    token: Option<Token>,
    /// One for each program, the last one to report at the end.
    known: Vec<Known>,
}

#[derive(Debug)]
struct Known {
    pid: u32,
    time: u64,
    /// None if there is nothing to go on with, but its earlier reports still do not count.
    what: Option<(Agent, Id)>,
    /// How far it is below the program in the foreground, if it is.
    steps: Option<u32>,
    /// Since when it is no longer there.
    gone: Option<Instant>,
}

impl Recalls {
    pub fn new(token: Option<Token>) -> Self {
        Self { token, known: Vec::new() }
    }

    /// `body` is all of the sequence behind `7577;`.
    pub fn report(&mut self, body: &[u8]) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        self.report_at(body, now);
    }

    fn report_at(&mut self, body: &[u8], now: u64) {
        let Some(token) = &self.token else { return };
        let Some(Report { pid, time, what }) = Report::read(body, token, now) else { return };
        let before = self.known.iter().position(|known| known.pid == pid);
        if before.is_some_and(|at| time < self.known[at].time) {
            return;
        }
        // Whatever it was, it is no longer true.
        if let Some(at) = before {
            self.known.remove(at);
        } else if self.known.len() == MAX_KNOWN {
            self.known.remove(0);
        }
        self.known.push(Known { pid, time, what, steps: None, gone: None });
    }

    /// The conversation of `agent`, if that runs in the foreground now. `kin`: what the
    /// program with a pid has to do with that.
    pub fn of(
        &mut self,
        agent: Option<Agent>,
        now: Instant,
        kin: impl Fn(u32) -> Kin,
    ) -> Option<Id> {
        self.known.retain_mut(|known| {
            known.steps = match kin(known.pid) {
                // Then it goes with the agent.
                #[cfg(windows)]
                Kin::Unknown if agent.is_some() => Some(0),
                #[cfg(windows)]
                Kin::Unknown => return now < *known.gone.get_or_insert(now) + STILL_THERE,
                Kin::Gone => {
                    // Like the agent itself, see `resume::Trace`.
                    return now < *known.gone.get_or_insert(now) + STILL_THERE;
                }
                Kin::Below(steps) => Some(steps),
                Kin::Elsewhere => None,
            };
            known.gone = None;
            true
        });
        // If one agent has started another one of its kind, the user talks to the first.
        let theirs = self.known.iter().rev().filter_map(|known| {
            let (whose, id) = known.what.as_ref()?;
            (Some(*whose) == agent).then_some((known.steps?, id))
        });
        theirs.min_by_key(|(steps, _)| *steps).map(|(_, id)| id.clone())
    }
}

/// One from somebody who knows the token.
struct Report {
    pid: u32,
    time: u64,
    /// None: there is nothing to go on with, or nothing that yagura knows how to.
    what: Option<(Agent, Id)>,
}

impl Report {
    /// None if it is as if it had never come.
    fn read(body: &[u8], token: &Token, now: u64) -> Option<Self> {
        let (signed, mac) = str::from_utf8(body).ok()?.rsplit_once(":mac=")?;
        let hash = signature::sha256(format!("{signed}:{}", token.0).as_bytes())?;
        if mac != hex(&hash) {
            return None;
        }
        let number = |key: &str| {
            let mut pairs = signed.split(':').filter_map(|pair| pair.split_once('='));
            let (_, digits) = pairs.find(|(is, _)| *is == key)?;
            let fits = !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit());
            digits.parse::<u64>().ok().filter(|_| fits)
        };
        let time = number("time").filter(|time| time.abs_diff(now) <= WINDOW.as_secs())?;
        let pid = number("pid").and_then(|pid| u32::try_from(pid).ok())?;
        Some(Self { pid, time, what: what(signed) })
    }
}

/// None if it breaks a rule too: then it is as good as one that takes the last one back.
fn what(signed: &str) -> Option<(Agent, Id)> {
    let argv = argv(signed)?;
    let agent = Agent::with(procinfo::basename(argv.first()?))?;
    let mut pairs = argv.windows(2);
    let id = pairs.find(|pair| pair[0] == agent.before_id()).and_then(|pair| Id::of(&pair[1]))?;
    Some((agent, id))
}

/// The command in a report.
fn argv(signed: &str) -> Option<Vec<String>> {
    let (mut keys, mut argv) = (Vec::new(), None);
    for pair in signed.split(':') {
        let (key, value) = pair.split_once('=')?;
        let in_value = |b: u8| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b);
        let word = !key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase());
        if !word || !value.bytes().all(in_value) || keys.contains(&key) {
            return None;
        }
        keys.push(key);
        match key {
            "argv" => argv = Some(value.split(',').map(text).collect::<Option<Vec<_>>>()?),
            // Nothing is started there: the shell of the pane comes back where the agent was.
            "cwd" if !is_absolute(&text(value)?) => return None,
            "need" if !value.split(',').all(|key| KEYS.contains(&key)) => return None,
            "clear" | "mac" => return None,
            // There may be more keys one day.
            _ => {}
        }
    }
    argv.filter(|argv| {
        let program = &argv[0];
        let is_name = !program.is_empty() && !program.starts_with('-') && !is_path(program);
        is_name || is_absolute(program)
    })
}

const KEYS: [&str; 7] = ["pid", "time", "mac", "argv", "cwd", "clear", "need"];

fn text(encoded: &str) -> Option<String> {
    status::text(encoded, (usize::MAX, usize::MAX))
}

fn drive(path: &str) -> Option<&str> {
    let path = path.strip_prefix(|c: char| c.is_ascii_alphabetic()).filter(|_| cfg!(windows))?;
    path.strip_prefix(':')
}

fn is_path(text: &str) -> bool {
    text.contains('/') || cfg!(windows) && (text.contains('\\') || drive(text).is_some())
}

/// On Windows, it may also be one in a distribution of WSL.
fn is_absolute(path: &str) -> bool {
    path.starts_with('/')
        || cfg!(windows) && path.starts_with(r"\\")
        || drive(path).is_some_and(|rest| rest.starts_with(['/', '\\']))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::status::tests::encode;

    /// Whoever runs the tests.
    pub fn token() -> Token {
        Token::new().unwrap()
    }

    const TOKEN: &str = "dummy-token-replace-me";
    const T: u64 = 1_795_543_200;
    const ID: &str = "0199a213-81c0-7800-8aa1-bbab2a035a53";
    const OTHER: &str = "7b1c62de-4a0f-4a3b-9d1e-2f6c5a8b9c0d";

    fn signed(body: &str) -> String {
        signed_with(TOKEN, body)
    }

    fn signed_with(token: &str, body: &str) -> String {
        let hash = signature::sha256(format!("{body}:{token}").as_bytes()).unwrap();
        format!("{body}:mac={}", hex(&hash))
    }

    /// The whole sequence that this process would write now with the token in its
    /// environment.
    pub fn from_here(words: &[&str]) -> String {
        let (pid, now) = (std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH));
        let body = format!("pid={pid}:time={}:argv={}", now.unwrap().as_secs(), argv(words));
        format!("\x1b]7577;{}\x1b\\", signed_with(&std::env::var(VARIABLE).unwrap(), &body))
    }

    fn argv(words: &[&str]) -> String {
        words.iter().map(|word| encode(word.as_bytes())).collect::<Vec<_>>().join(",")
    }

    fn goes_on(pid: u32, time: u64, words: &[&str]) -> String {
        signed(&format!("pid={pid}:time={time}:argv={}", argv(words)))
    }

    fn read(body: &str) -> Option<Report> {
        Report::read(body.as_bytes(), &Token(TOKEN.into()), T)
    }

    fn listening() -> Recalls {
        Recalls::new(Some(Token(TOKEN.into())))
    }

    /// With all of them in the foreground.
    fn of(recalls: &mut Recalls, agent: Agent) -> Option<String> {
        let id = recalls.of(Some(agent), Instant::now(), |_| Kin::Below(0));
        id.map(|id| id.as_str().into())
    }

    /// The valid ones in the specification, with their hashes.
    #[test]
    fn the_examples_can_be_read() {
        let nvim = "bnZpbQ==,LVM=,\
            L2hvbWUvdXNlci8ubG9jYWwvc3RhdGUvbnZpbS9zZXNzaW9ucy84ZjJjMWQudmlt";
        let lazygit = "bGF6eWdpdA==:cwd=L2hvbWUvdXNlci9zcmMvcHJvamVjdA==";
        let wrap = "cmVzdW1lLXdyYXA=,c3No,ZGV2Ym94";
        for (pid, keys, mac, words) in [
            (
                74877,
                format!("argv={nvim}"),
                "9dbb99bfb856749a87563839d7ce9062818d78cf25909db93f309e0cd3b1909b",
                "nvim -S /home/user/.local/state/nvim/sessions/8f2c1d.vim",
            ),
            (
                74877,
                "clear=1".into(),
                "c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93",
                "",
            ),
            (
                74877,
                format!("argv={lazygit}"),
                "35cb909805c380336efd3689a125acc774a9dec8422a1d21492ebec06ca758e1",
                "lazygit",
            ),
            (
                90412,
                format!("argv={wrap}"),
                "e76149d0ba54a83570ffab0583867dacdfa23928ba9d18604f0badea88b62b65",
                "resume-wrap ssh devbox",
            ),
        ] {
            let body = format!("pid={pid}:time={T}:{keys}");
            assert_eq!(signed(&body), format!("{body}:mac={mac}"));
            let report = read(&format!("{body}:mac={mac}")).unwrap();
            // None of them is an agent.
            assert_eq!((report.pid, report.time, report.what), (pid, T, None));
            assert_eq!(super::argv(&body).unwrap_or_default().join(" "), words);
        }
    }

    /// The invalid ones too.
    #[test]
    fn what_is_ignored_changes_nothing_and_what_is_rejected_takes_it_back() {
        let nvim = "argv=bnZpbQ==";
        let zeros = "0".repeat(64);
        let right = signed(&format!("pid=74877:time={T}:{nvim}"));
        let mac = right.rsplit_once(':').unwrap().1;
        let ignored = [
            format!("pid=74877:time={T}:{nvim}:mac={zeros}"),
            format!("pid=74877:time={T}:{nvim}"),
            format!("{mac}:pid=74877:time={T}:{nvim}"),
            signed(&format!("pid=74877:time=1000000000:{nvim}")),
            signed(&format!("pid=74877:{nvim}")),
            // And some more.
            right.replace("mac=", "mac=0"),
            right.to_uppercase(),
            format!("{right}:"),
            signed(&format!("pid=74877:time={}:{nvim}", T + 61)),
            signed(&format!("pid=74877:time=0{T}:{nvim}")),
            signed(&format!("pid=74877:time=99999999999999999999999:{nvim}")),
            signed(&format!("time={T}:{nvim}")),
            signed(&format!("pid=0:time={T}:{nvim}")),
            signed(&format!("pid=99999999999:time={T}:{nvim}")),
            "?".into(),
            String::new(),
        ];
        let codex = argv(&["codex", "resume", ID]);
        let mut rejected = vec![
            "argv=Li9ydW4uc2g=".into(),
            format!("{nvim}:clear=1"),
            format!("{nvim}:cwd=cHJvamVjdA=="),
            format!("{nvim}:need=later"),
            // Nothing is known about how to go on with that one.
            nvim.into(),
            "clear=1".into(),
        ];
        // All of these would be right without what is wrong with them.
        for wrong in [
            "argv={}:argv={}", "argv={}:need=", "argv={}:cwd=", "argv={}:cwd=L2hv!", "argv={}:",
            "argv={}:clear=1", "clear=1:argv={}", "argv={}:x", "argv={}:X=1", "argv={}:x=a b",
            "argv={}:mac=1", "argv=,{}", "argv={},Zg=", "argv={},Zg===", "argv={},Zh==",
            "argv={},/w==", "argv={},Cg==",
        ] {
            rejected.push(wrong.replace("{}", &codex));
        }
        let mut recalls = listening();
        recalls.report_at(goes_on(74877, T, &["codex", "resume", ID]).as_bytes(), T);
        for body in &ignored {
            assert!(read(body).is_none(), "{body}");
            recalls.report_at(body.as_bytes(), T);
            assert_eq!(of(&mut recalls, Agent::Codex).as_deref(), Some(ID), "{body}");
        }
        for keys in &rejected {
            recalls.report_at(goes_on(74877, T, &["codex", "resume", ID]).as_bytes(), T);
            assert_eq!(of(&mut recalls, Agent::Codex).as_deref(), Some(ID));
            let body = signed(&format!("pid=74877:time={T}:{keys}"));
            recalls.report_at(body.as_bytes(), T);
            assert_eq!(of(&mut recalls, Agent::Codex), None, "{keys}");
        }
        let more = ["argv={}:need=cwd,argv", "argv={}:later=1", "argv={},", "argv={},Zg"];
        for right in ["argv={}"].into_iter().chain(more) {
            let body = signed(&format!("pid=1:time={T}:{}", right.replace("{}", &codex)));
            assert!(read(&body).unwrap().what.is_some(), "{right}");
        }
    }

    #[test]
    fn the_program_is_a_name_or_an_absolute_path() {
        let taken = |program: &str| {
            let words = argv(&[program, "resume", ID]);
            super::argv(&format!("argv={words}")).is_some()
        };
        for right in ["codex", "/usr/bin/codex", "/opt/a b/codex"] {
            assert!(taken(right), "{right}");
        }
        for wrong in ["", "-c", "./codex", "bin/codex", "../codex"] {
            assert!(!taken(wrong), "{wrong}");
        }
        // As the specification has it.
        for path in [r"C:\Users\me\codex", "C:/Users/me/codex", r"\\server\share\codex"] {
            assert!(taken(path) || cfg!(unix), "{path}");
        }
        for wrong in [r"\code", "C:code", r"bin\code"] {
            assert_eq!(taken(wrong), cfg!(unix) && !wrong.contains('/'), "{wrong}");
        }
    }

    /// Whatever is reported, this is all that comes of it.
    #[test]
    fn only_the_agent_and_the_conversation_are_taken() {
        let what = |words: &[&str]| {
            let what = read(&goes_on(1, T, words)).unwrap().what;
            what.map(|(agent, id)| (agent, id.as_str().to_string()))
        };
        let (claude, codex) = (Some((Agent::Claude, ID.into())), Some((Agent::Codex, ID.into())));
        assert_eq!(what(&["claude", "--resume", ID]), claude);
        assert_eq!(what(&["/opt/claude", "--model", "x", "--resume", ID, "--x"]), claude);
        assert_eq!(what(&["codex", "resume", ID]), codex);
        let release = "/opt/codex-aarch64-apple-darwin";
        assert_eq!(what(&[release, "resume", ID, "--no-daemon"]), codex);
        for other in [
            &["claude"][..], &["claude", "--continue"], &["claude", "--resume"], &["claude", ID],
            &["claude", "--resume", "$(reboot)"], &["claude", "--resume", &format!("{ID} ; ls")],
            &["claude", "resume", ID], &["codex", "--resume", ID], &["codex", "resume", "--last"],
            &["sh", "-c", &format!("claude --resume {ID}")], &["claudette", "--resume", ID],
        ] {
            assert_eq!(what(other), None, "{other:?}");
        }
    }

    #[test]
    fn nobody_is_listened_to_without_a_token() {
        let mut recalls = Recalls::default();
        recalls.report_at(goes_on(1, T, &["codex", "resume", ID]).as_bytes(), T);
        assert!(recalls.known.is_empty());
        // What anybody can guess is none.
        let hash = signature::sha256(format!("pid=1:time={T}:clear=1:").as_bytes()).unwrap();
        assert!(read(&format!("pid=1:time={T}:clear=1:mac={}", hex(&hash))).is_none());
    }

    #[test]
    fn an_earlier_report_does_not_replace_a_later_one() {
        let mut recalls = listening();
        recalls.report_at(goes_on(1, T, &["codex", "resume", ID]).as_bytes(), T);
        recalls.report_at(goes_on(1, T - 1, &["codex", "resume", OTHER]).as_bytes(), T);
        assert_eq!(of(&mut recalls, Agent::Codex).as_deref(), Some(ID));
        // In the same second, the last one counts.
        recalls.report_at(goes_on(1, T, &["codex", "resume", OTHER]).as_bytes(), T);
        assert_eq!(of(&mut recalls, Agent::Codex).as_deref(), Some(OTHER));
        recalls.report_at(signed(&format!("pid=1:time={}:clear=1", T + 1)).as_bytes(), T);
        // Somebody plays back what was there before.
        recalls.report_at(goes_on(1, T, &["codex", "resume", OTHER]).as_bytes(), T);
        assert_eq!(of(&mut recalls, Agent::Codex), None);
    }

    #[test]
    fn it_is_the_conversation_of_the_agent_in_the_foreground() {
        let mut recalls = listening();
        let third = "00000000-0000-4000-8000-000000000000";
        for (pid, words) in [
            // It was started by the one that comes last,
            (30, &["codex", "resume", OTHER][..]),
            // this one was stopped with Ctrl+Z,
            (40, &["codex", "resume", third]),
            (50, &["claude", "--resume", OTHER]),
            (20, &["codex", "resume", ID]),
        ] {
            recalls.report_at(goes_on(pid, T, words).as_bytes(), T);
        }
        let kin = |pid| match pid {
            20 => Kin::Below(1),
            30 | 50 => Kin::Below(2),
            _ => Kin::Elsewhere,
        };
        let now = Instant::now();
        let mut of = |agent, kin: &dyn Fn(u32) -> Kin| {
            recalls.of(agent, now, kin).map(|id| id.as_str().to_string())
        };
        assert_eq!(of(Some(Agent::Codex), &kin).as_deref(), Some(ID));
        assert_eq!(of(Some(Agent::Claude), &kin).as_deref(), Some(OTHER));
        assert_eq!(of(None, &kin), None);
        // The user brings it back with `fg`.
        let kin = |pid| if pid == 40 { Kin::Below(0) } else { Kin::Elsewhere };
        assert_eq!(of(Some(Agent::Codex), &kin).as_deref(), Some(third));
    }

    /// When the user logs out, all of them end at the same moment.
    #[test]
    fn a_program_that_has_just_ended_still_counts() {
        let mut recalls = listening();
        recalls.report_at(goes_on(1, T, &["codex", "resume", ID]).as_bytes(), T);
        let start = Instant::now();
        let mut there = |ms, kin| {
            recalls.of(Some(Agent::Codex), start + Duration::from_millis(ms), |_| kin).is_some()
        };
        assert!(there(0, Kin::Below(1)));
        assert!(there(60_000, Kin::Gone));
        assert!(there(61_900, Kin::Gone));
        assert!(!there(62_000, Kin::Gone));
        // Another program may have the same pid now.
        assert!(!there(62_100, Kin::Below(1)));
    }

    #[test]
    fn there_is_a_limit_to_how_many_are_kept() {
        let mut recalls = listening();
        for pid in 1..=MAX_KNOWN as u32 + 5 {
            recalls.report_at(goes_on(pid, T, &["codex", "resume", ID]).as_bytes(), T);
        }
        assert_eq!((recalls.known.len(), recalls.known[0].pid), (MAX_KNOWN, 6));
    }

    #[test]
    fn no_two_tokens_are_the_same() {
        let [one, two] = [Token::new(), Token::new()].map(Option::unwrap);
        assert_ne!(one.0, two.0);
        assert!(one.0.len() == 64 && one.0.bytes().all(|b| b.is_ascii_alphanumeric()));
    }
}
