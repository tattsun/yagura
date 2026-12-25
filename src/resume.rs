//! Going on with a conversation that an agent had with the user when yagura ended.
//!
//! yagura writes down which agent ran in a pane and, if that says so, in which conversation
//! (see `recall`), and nothing else about it (see `restore`). The next time, there is a
//! shell in the folder where the agent was, and an [`Offer`] in the frame of the pane: with
//! one key, yagura types the command that goes on with it. The user sees the command, and
//! it is in the history of the shell.
//!
//! **Nothing is ever run that somebody else could have chosen.** The commands are the ones
//! in here, whatever the file says and whatever is on a screen. All that is ever added to
//! them is an [`Id`], in which there is no place for more than a UUID. yagura types one only
//! if the user asks for it, into a shell that is at its prompt and into which nothing was
//! typed yet: `claude --continue` after half an `rm ` would be another command. And never
//! into cmd, which would run a `claude.bat` in the folder rather than the agent.
//!
//! **Which conversation it is** may not be known. Both agents can go on with the latest one
//! of a folder. That is the right one if there was only one of them there, and if none has
//! been started since. Otherwise both panes would open the same conversation, and what is
//! said in one would be missing in the other. So then the user chooses from the agent's own
//! list.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::restore;
use crate::shell::Fs;

/// One that can go on with a conversation, and whose commands for that are known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
}

/// What is known of an agent.
struct Facts {
    /// What its program is called, and what it is written down as. The latter may never
    /// change.
    program: &'static str,
    name: &'static str,
    /// Goes on with the latest conversation of the folder.
    latest: &'static str,
    /// Lists the conversations of the folder to choose from. With an [`Id`] behind it, it
    /// goes on with that one.
    choose: &'static str,
}

impl Agent {
    const ALL: [Self; 2] = [Self::Claude, Self::Codex];

    fn facts(self) -> Facts {
        match self {
            Self::Claude => Facts {
                program: "claude",
                name: "Claude Code",
                latest: "claude --continue",
                choose: "claude --resume",
            },
            Self::Codex => Facts {
                program: "codex",
                name: "Codex",
                latest: "codex resume --last",
                choose: "codex resume",
            },
        }
    }

    /// The one that a program with that name is. A release of it may be called
    /// `codex-aarch64-apple-darwin`.
    pub fn with(program: &str) -> Option<Self> {
        let is = |agent: &Self| {
            let rest = program.strip_prefix(agent.program());
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
        };
        Self::ALL.into_iter().find(is)
    }

    /// The word before the [`Id`] in the command that goes on with it.
    pub fn before_id(self) -> &'static str {
        self.facts().choose.rsplit(' ').next().unwrap_or_default()
    }

    /// The one with that program. Only the whole name counts.
    pub fn of(program: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|agent| agent.program() == program)
    }

    pub fn program(self) -> &'static str {
        self.facts().program
    }

    /// As its maker writes it.
    pub fn name(self) -> &'static str {
        self.facts().name
    }
}

/// Which conversation of an agent it is. It becomes a part of a command, so there can be
/// nothing else in it than a UUID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Id(String);

impl Id {
    pub fn of(text: &str) -> Option<Self> {
        let of_uuid = text.split('-').map(str::len).eq([8, 4, 4, 4, 12]);
        let plain = text.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
        (of_uuid && plain).then(|| Self(text.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Where conversations are: the agents keep them by folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub folder: PathBuf,
    pub fs: Fs,
}

/// What the user can do in a pane whose agent is gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub agent: Agent,
    /// Where the conversation is.
    pub at: Place,
    /// The conversation, if that is known.
    pub id: Option<Id>,
    /// If not, the latest one in this folder is the one that was in this pane.
    latest: bool,
}

impl Offer {
    /// What is typed for the user.
    pub fn command(&self) -> String {
        let facts = self.agent.facts();
        match &self.id {
            Some(Id(id)) => format!("{} {id}", facts.choose),
            None => String::from(if self.latest { facts.latest } else { facts.choose }),
        }
    }

    /// `agent` runs in a pane, perhaps with another conversation in the same folder, or
    /// with this one.
    pub fn saw(&mut self, agent: Agent, id: Option<&Id>, at: &Place) {
        self.latest &= agent != self.agent || *at != self.at;
        self.id.take_if(|own| Some(&*own) == id);
    }
}

/// For each pane in `open`, what is offered in it. `fs`: the one of its shell.
pub fn offers(open: &restore::Open, fs: impl Fn(&restore::Pane) -> Fs) -> Vec<Option<Offer>> {
    let panes = open.tabs.iter().flat_map(|tab| &tab.panes);
    let offer = |pane: &restore::Pane| {
        let at = Place { folder: pane.folder.clone()?, fs: fs(pane) };
        Some(Offer { agent: pane.agent?, at, id: pane.conversation.clone(), latest: true })
    };
    let mut offers: Vec<Option<Offer>> = panes.map(offer).collect();
    let all: Vec<Offer> = offers.iter().flatten().cloned().collect();
    let mut ids = Vec::new();
    for offer in offers.iter_mut().flatten() {
        let same = |other: &&Offer| (other.agent, &other.at) == (offer.agent, &offer.at);
        offer.latest = all.iter().filter(same).count() == 1;
        // Not twice at the same time either.
        offer.id.take_if(|id| ids.contains(id));
        ids.extend(offer.id.clone());
    }
    offers
}

/// Whether yagura may type a command into a shell with that name.
pub fn may_type_into(shell: &str) -> bool {
    // On Windows, cmd looks for a program in the current folder first.
    crate::procinfo::SHELLS.contains(&shell) && !matches!(shell, "cmd" | "login")
}

/// How long an agent that has ended still counts as running. When the user logs out, all
/// programs end at the same time, and yagura may be the last one of them.
pub const STILL_THERE: Duration = Duration::from_secs(2);

/// Which agent runs in a pane, or did until a moment ago.
#[derive(Default)]
pub struct Trace {
    last: Option<(Agent, Option<Id>, Instant)>,
    runs: bool,
}

impl Trace {
    /// `id`: of its conversation, if that is known.
    pub fn saw(&mut self, agent: Option<Agent>, id: Option<Id>, now: Instant) {
        self.runs = agent.is_some();
        match agent {
            Some(agent) => self.last = Some((agent, id, now)),
            None => _ = self.last.take_if(|(.., at)| now >= *at + STILL_THERE),
        }
    }

    /// It has ended, and only counts for another moment.
    pub fn fades(&self) -> bool {
        self.last.is_some() && !self.runs
    }

    /// The one to write down.
    pub fn agent(&self) -> Option<Agent> {
        self.last.as_ref().map(|(agent, ..)| *agent)
    }

    pub fn id(&self) -> Option<&Id> {
        self.last.as_ref().and_then(|(_, id, _)| id.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::Layout;

    fn pane(agent: Option<Agent>, folder: Option<&str>) -> restore::Pane {
        restore::Pane { folder: folder.map(PathBuf::from), agent, ..restore::Pane::default() }
    }

    /// Each in a tab of its own.
    fn open(panes: Vec<restore::Pane>) -> restore::Open {
        let tab = |pane| restore::Tab {
            name: None,
            project: None,
            layout: Layout::Leaf(0),
            focus: 0,
            panes: vec![pane],
        };
        restore::Open { tabs: panes.into_iter().map(tab).collect(), ..restore::Open::default() }
    }

    fn commands(panes: Vec<restore::Pane>) -> Vec<Option<String>> {
        let offers = offers(&open(panes), |_| Fs::Host);
        offers.iter().map(|offer| offer.as_ref().map(Offer::command)).collect()
    }

    #[test]
    fn the_latest_conversation_if_there_was_only_one_in_the_folder() {
        use Agent::{Claude, Codex};
        let (app, lib) = (Some("/home/me/app"), Some("/home/me/lib"));
        let panes = vec![
            pane(Some(Claude), app),
            pane(Some(Codex), app),
            pane(None, app),
            pane(Some(Claude), lib),
            pane(Some(Claude), None),
        ];
        let (claude, codex) = (Some("claude --continue"), Some("codex resume --last"));
        assert_eq!(commands(panes), [claude, codex, None, claude, None].map(own));

        let both = |agent| vec![pane(Some(agent), app), pane(Some(agent), app)];
        assert_eq!(commands(both(Claude)), [Some("claude --resume"); 2].map(own));
        assert_eq!(commands(both(Codex)), [Some("codex resume"); 2].map(own));
    }

    fn own(command: Option<&str>) -> Option<String> {
        command.map(String::from)
    }

    const IDS: [&str; 2] =
        ["0199a213-81c0-7800-8aa1-bbab2a035a53", "7b1c62de-4a0f-4a3b-9d1e-2f6c5a8b9c0d"];

    #[test]
    fn a_conversation_that_is_known_is_the_one() {
        let (claude, codex) = (Agent::Claude, Agent::Codex);
        let with = |agent, id: Option<&str>| restore::Pane {
            conversation: id.and_then(Id::of),
            ..pane(Some(agent), Some("/home/me/app"))
        };
        let panes = vec![
            with(claude, Some(IDS[0])),
            with(codex, Some(IDS[1])),
            // Nobody knows which one this was, but it may be one of the others.
            with(claude, None),
            // It cannot be open twice.
            with(codex, Some(IDS[1])),
        ];
        let wanted = [
            format!("claude --resume {}", IDS[0]),
            format!("codex resume {}", IDS[1]),
            "claude --resume".into(),
            "codex resume".into(),
        ];
        assert_eq!(commands(panes), wanted.map(Some));

        // Other conversations change nothing. If the user has opened this one elsewhere,
        // there may be another one to go on with here.
        let mut offers = offers(&open(vec![with(codex, Some(IDS[0]))]), |_| Fs::Host);
        let mut offer = offers.remove(0).unwrap();
        let at = offer.at.clone();
        offer.saw(codex, None, &at);
        offer.saw(codex, Id::of(IDS[1]).as_ref(), &at);
        assert_eq!(offer.command(), format!("codex resume {}", IDS[0]));
        offer.saw(codex, Id::of(IDS[0]).as_ref(), &at);
        assert_eq!(offer.command(), "codex resume");
    }

    #[test]
    fn an_id_is_nothing_but_a_uuid() {
        let id = IDS[0];
        assert_eq!(Id::of(id).unwrap().as_str(), id);
        let odd = ["g", " ", "/", "é", "$"].map(|odd| id.replacen('a', odd, 1));
        let more = [format!("{id}0"), format!("{id}\r"), format!(" {id}"), id.replace('-', "")];
        let short = ["", "-", "----", "--continue", &id[1..]].map(String::from);
        for wrong in odd.into_iter().chain(more).chain(short) {
            assert_eq!(Id::of(&wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn the_same_path_in_a_distribution_of_wsl_is_another_folder() {
        let panes = vec![
            pane(Some(Agent::Claude), Some("/home/me/app")),
            pane(Some(Agent::Claude), Some("/home/me/app")),
        ];
        let count = std::cell::Cell::new(0);
        let offers = offers(&open(panes), |_| {
            count.set(count.get() + 1);
            Fs::Wsl(Some(format!("ubuntu{}", count.get())))
        });
        assert!(offers.iter().flatten().all(|offer| offer.command() == "claude --continue"));
    }

    /// The user has started one before going on with the one from the last time.
    #[test]
    fn another_conversation_in_the_folder_is_the_latest_now() {
        let place = |folder: &str| Place { folder: folder.into(), fs: Fs::Host };
        let panes = vec![pane(Some(Agent::Claude), Some("/home/me/app"))];
        let mut offer = offers(&open(panes), |_| Fs::Host).remove(0).unwrap();
        offer.saw(Agent::Claude, None, &place("/home/me/lib"));
        offer.saw(Agent::Codex, None, &place("/home/me/app"));
        assert_eq!(offer.command(), "claude --continue");
        offer.saw(Agent::Claude, None, &place("/home/me/app"));
        offer.saw(Agent::Claude, None, &place("/home/me/lib"));
        assert_eq!(offer.command(), "claude --resume");
    }

    /// Whatever the file says, one of these is all that is ever typed.
    #[test]
    fn a_command_is_a_plain_line() {
        for agent in Agent::ALL {
            let Facts { program, latest, choose, .. } = agent.facts();
            assert_eq!(Agent::of(program), Some(agent));
            for command in [latest, choose] {
                assert_eq!(command.split(' ').next(), Some(program));
                let plain = |c: char| c.is_ascii_lowercase() || c == ' ' || c == '-';
                assert!(command.chars().all(plain), "{command}");
            }
        }
        for other in ["", "gemini", "Claude", "claude --continue", "claude; ls", "../claude"] {
            assert_eq!(Agent::of(other), None, "{other}");
        }
    }

    #[test]
    fn nothing_is_typed_into_cmd() {
        let may = ["bash", "zsh", "fish", "pwsh"];
        assert!(may.into_iter().all(may_type_into));
        assert!(!["cmd", "login", "vim", "python3", ""].into_iter().any(may_type_into));
    }

    #[test]
    fn one_that_ends_just_before_yagura_counts_as_running() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let id = Id::of(IDS[0]);
        let mut trace = Trace::default();
        trace.saw(None, None, at(0));
        assert!(trace.agent().is_none() && !trace.fades());
        trace.saw(Some(Agent::Codex), id.clone(), at(500));
        assert!(trace.agent() == Some(Agent::Codex) && !trace.fades());
        trace.saw(None, None, at(2000));
        assert!(trace.agent() == Some(Agent::Codex) && trace.fades());
        assert_eq!(trace.id(), id.as_ref());
        trace.saw(None, None, at(2600));
        assert!(trace.agent().is_none() && !trace.fades());
        // The next one counts at once.
        trace.saw(Some(Agent::Claude), None, at(2700));
        assert_eq!((trace.agent(), trace.id()), (Some(Agent::Claude), None));
    }
}
