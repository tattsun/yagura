//! Whether an agent works, waits for the user or has finished.
//!
//! Some programs say so (see `status`), and then that is what counts. With all
//! others it is what shows from outside: when they write something, and what is on
//! their screen.
//!
//! An agent that asks something and one that has finished look the same at first:
//! both go quiet, or nearly so. It counts as asking only if a question can be read
//! from the screen. Any other that goes quiet has finished. If that was a question
//! yagura cannot read, the user gets to know too, by the ✓ and the notification.
//!
//! ```text
//!            sent something               goes quiet
//!   Resting ───────────────▶ Working ───────────────────▶ Done
//!      ▲                      │   ▲                        │
//!      │           a question │   │ answered               │
//!      │                      ▼   │                        │
//!      │                   NeedsInput                      │
//!      └───────────────────────────────────────────────────┘
//!                         the user looks
//! ```
//!
//! Nothing here looks at a clock or a screen. What they say comes in as [`Facts`].

use std::time::{Duration, Instant};

use crate::agent::State;
use crate::status::Says;

/// How it is with a pane right now.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Facts {
    /// An agent has the pane.
    pub runs: bool,
    /// The user has just sent it something: a request, or an answer.
    pub sent: bool,
    /// It keeps writing.
    pub writes: bool,
    /// What it writes can only be work, even if nobody has asked for any.
    pub works: bool,
    /// It has written nothing for so long that whatever it did is over.
    pub quiet: bool,
    /// There is a question on its screen that has come to stay.
    pub asks: bool,
    /// The user has it in front of them.
    pub seen: bool,
    /// What it says itself. Then all that shows of it does not matter.
    pub says: Option<Says>,
    /// The user has just got a notification about it.
    pub enough: bool,
}

/// What yagura makes of the agent in a pane.
#[derive(Debug)]
pub struct Lookout {
    pub state: State,
    /// It has been working, and that is not finished: it waits for an answer.
    in_work: bool,
    /// It has done nothing since it started.
    fresh: bool,
    /// What the user has been told of, by a notification or because they were
    /// looking, and has neither looked at since nor answered.
    told: Option<State>,
    /// They still have to be told of the state.
    pub owed: bool,
}

impl Default for Lookout {
    fn default() -> Self {
        Self { state: State::Idle, in_work: false, fresh: true, told: None, owed: false }
    }
}

impl Lookout {
    /// Take in how it is now. Returns whether the state is one that the user should get
    /// a notification of. `wanted` says of which ones they want any. Any other is not
    /// owed to them either, also if they want it again later: it is old by then.
    pub fn update(&mut self, now: &Facts, wanted: impl Fn(State) -> bool) -> bool {
        let before = self.state;
        self.state = self.next(now);
        match self.state {
            State::Idle => self.fresh = true,
            State::Resting => {}
            State::Working | State::NeedsInput | State::Done | State::Failed => self.fresh = false,
        }
        self.in_work = match self.state {
            State::Working => true,
            State::NeedsInput => self.in_work,
            State::Idle | State::Resting | State::Done | State::Failed => false,
        };
        if now.sent {
            self.told = None;
        }
        if now.seen {
            self.told = (self.state == State::NeedsInput).then_some(self.state);
            self.owed = false;
            return false;
        }
        if self.state != before {
            // One that only paused finishes twice, and says so once.
            self.owed = self.state.calls() && self.told != Some(self.state);
        }
        self.owed &= wanted(self.state);
        // One that says something else all the time does not get to say it all.
        let news = self.owed && !now.enough;
        if news {
            self.told = Some(self.state);
            self.owed = false;
        }
        news
    }

    fn next(&self, now: &Facts) -> State {
        use State::*;
        if let Some(says) = now.says {
            return match says {
                Says::Idle => Resting,
                Says::Working => Working,
                Says::Blocked => NeedsInput,
                Says::Done | Says::Error if now.seen => Resting,
                Says::Done => Done,
                Says::Error => Failed,
            };
        }
        if !now.runs {
            // What it did last, the user has seen already.
            let nothing_new = self.state == Resting && !self.fresh;
            return match self.state {
                _ if now.seen || nothing_new => Idle,
                Idle | Failed => self.state,
                _ => Done,
            };
        }
        let over = if now.seen { Resting } else { Done };
        let at_rest = match self.state {
            Done | Failed if !now.seen => self.state,
            _ => Resting,
        };
        match self.state {
            // Until there is an answer, whatever else goes on.
            _ if now.asks => NeedsInput,

            // Drawing itself when it starts, or anew for a window of another
            // size, is no work.
            Idle | Resting | Done | Failed if now.sent || now.works => Working,
            Idle | Resting | Done | Failed => at_rest,

            Working if now.sent || !now.quiet => Working,
            Working => over,

            NeedsInput if self.in_work && (now.sent || now.writes) => Working,
            NeedsInput if self.in_work && now.quiet => over,
            // It has asked before anybody asked it for something: whether it may
            // work in this directory, for example.
            NeedsInput if now.works => Working,
            NeedsInput if !self.in_work && (now.sent || now.quiet) => Resting,
            // Between two frames, the question may be gone for a moment.
            NeedsInput => NeedsInput,
        }
    }
}

/// When a program writes something, and whether that is its own doing.
#[derive(Default, Debug)]
pub struct Output {
    last: Option<Instant>,
    /// The first and the last of what it wrote of its own accord, without a
    /// longer break in between.
    run: Option<(Instant, Instant)>,
    /// When something happened that any program writes a little for.
    stirred: Option<Instant>,
    /// It has rung the bell, and written nothing since.
    rang: bool,
}

impl Output {
    /// How long the echo of a key takes, or drawing everything for a new size.
    const ECHO: Duration = Duration::from_millis(300);
    /// A repaint takes less: one hint gives way to the next, for example.
    const REPAINT: Duration = Duration::from_millis(300);
    /// No program needs that long to start and draw itself.
    const START: Duration = Duration::from_secs(5);
    /// If the screen says that it works, it may be quiet for longer. But not for
    /// ever: perhaps it has asked something that yagura cannot read.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// It has written something. A pause of `quiet` ends what it was writing.
    pub fn wrote(&mut self, now: Instant, quiet: Duration) {
        self.last = Some(now);
        self.rang = false;
        if self.stirred.is_some_and(|at| now.duration_since(at) < Self::ECHO) {
            return;
        }
        self.run = Some(match self.run {
            Some((first, last)) if now.duration_since(last) < quiet => (first, now),
            _ => (now, now),
        });
    }

    /// Another program begins, and what was written before was not its own.
    pub fn start(&mut self) {
        *self = Self { last: self.last, ..Self::default() };
    }

    /// The user has typed something, or the pane has another size.
    pub fn stir(&mut self, now: Instant) {
        self.stirred = Some(now);
    }

    /// A bell from an agent almost always means that it wants attention, so what
    /// it was doing is over.
    pub fn ring(&mut self) {
        self.rang = true;
        self.run = None;
    }

    pub fn last(&self) -> Option<Instant> {
        self.last
    }

    /// Whether something was written after `start`, and then nothing for that long.
    pub fn ended(&self, start: Instant, now: Instant, silence: Duration) -> bool {
        self.last.is_some_and(|last| last > start && now.duration_since(last) >= silence)
    }

    /// Fills in what the output tells. `busy`: the screen says that it works.
    pub fn facts(&self, now: Instant, quiet: Duration, busy: bool) -> Facts {
        let silence = self.last.map_or(Duration::MAX, |last| now.duration_since(last));
        let run = self.run.filter(|(_, last)| now.duration_since(*last) < quiet);
        let run = run.map_or(Duration::ZERO, |(first, last)| last.duration_since(first));
        let writes = run >= Self::REPAINT;
        Facts {
            writes,
            works: writes && busy || run >= Self::START,
            quiet: match busy {
                true => silence >= quiet.max(Self::PATIENCE),
                false => silence >= quiet || self.rang,
            },
            ..Facts::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use State::*;

    /// "runs quiet seen": what is named is so, and nothing else.
    fn facts(words: &str) -> Facts {
        let mut facts = Facts::default();
        for word in words.split_whitespace() {
            *match word {
                "runs" => &mut facts.runs,
                "sent" => &mut facts.sent,
                "writes" => &mut facts.writes,
                "works" => &mut facts.works,
                "quiet" => &mut facts.quiet,
                "asks" => &mut facts.asks,
                "seen" => &mut facts.seen,
                "enough" => &mut facts.enough,
                says => {
                    facts.says = Some(match says {
                        "idle" => Says::Idle,
                        "working" => Says::Working,
                        "done" => Says::Done,
                        "blocked" => Says::Blocked,
                        "error" => Says::Error,
                        _ => panic!("{word}?"),
                    });
                    continue;
                }
            } = true;
        }
        facts
    }

    /// What follows from each state, whatever there was before.
    #[test]
    fn every_step() {
        // An agent that waits in the middle of its work, and one that asked before
        // it had any.
        let after = |state, in_work| Lookout {
            state,
            in_work,
            fresh: false,
            ..Lookout::default()
        };
        for (before, now, wanted) in [
            // No agent.
            (after(Idle, false), "", Idle),
            (after(Idle, false), "writes works", Idle),
            // It starts and draws itself.
            (after(Idle, false), "runs", Resting),
            (after(Idle, false), "runs writes", Resting),
            (after(Idle, false), "runs quiet", Resting),
            (after(Idle, false), "runs writes works", Working),
            (after(Idle, false), "runs asks quiet", NeedsInput),
            // At its prompt.
            (after(Resting, false), "runs quiet", Resting),
            (after(Resting, false), "runs writes", Resting),
            (after(Resting, false), "runs sent", Working),
            (after(Resting, false), "runs writes works", Working),
            (after(Resting, false), "runs asks", NeedsInput),
            (after(Resting, false), "", Idle),
            // Working.
            (after(Working, true), "runs writes", Working),
            (after(Working, true), "runs", Working),
            (after(Working, true), "runs sent quiet", Working),
            (after(Working, true), "runs asks writes", NeedsInput),
            (after(Working, true), "runs asks", NeedsInput),
            (after(Working, true), "runs asks quiet seen", NeedsInput),
            (after(Working, true), "runs quiet", Done),
            (after(Working, true), "runs quiet seen", Resting),
            (after(Working, true), "", Done),
            (after(Working, true), "seen", Idle),
            // Waiting: until there is an answer, whoever looks and whatever moves.
            (after(NeedsInput, true), "runs asks quiet", NeedsInput),
            (after(NeedsInput, true), "runs asks quiet seen", NeedsInput),
            (after(NeedsInput, true), "runs asks sent writes works", NeedsInput),
            (after(NeedsInput, true), "runs", NeedsInput),
            (after(NeedsInput, true), "runs sent", Working),
            (after(NeedsInput, true), "runs writes", Working),
            (after(NeedsInput, true), "runs quiet", Done),
            (after(NeedsInput, true), "", Done),
            (after(NeedsInput, false), "runs", NeedsInput),
            (after(NeedsInput, false), "runs sent", Resting),
            (after(NeedsInput, false), "runs writes", NeedsInput),
            (after(NeedsInput, false), "runs writes works", Working),
            (after(NeedsInput, false), "runs quiet", Resting),
            // Finished: until the user looks.
            (after(Done, false), "runs quiet", Done),
            (after(Done, false), "runs writes", Done),
            (after(Done, false), "runs quiet seen", Resting),
            (after(Done, false), "runs writes works", Working),
            (after(Done, false), "runs sent", Working),
            (after(Done, false), "runs asks", NeedsInput),
            (after(Done, false), "", Done),
            (after(Done, false), "seen", Idle),
            // One that says what it does, whatever it looks like.
            (after(Idle, false), "runs idle", Resting),
            (after(Idle, false), "working", Working),
            (after(Resting, false), "runs idle sent writes works", Resting),
            (after(Resting, false), "runs working quiet", Working),
            (after(Resting, false), "runs done", Done),
            (after(Working, true), "runs working quiet", Working),
            (after(Working, true), "runs working asks", Working),
            (after(Working, true), "runs blocked writes", NeedsInput),
            (after(Working, true), "runs done writes", Done),
            (after(Working, true), "runs done seen", Resting),
            (after(Working, true), "runs idle quiet", Resting),
            (after(Working, true), "runs error", Failed),
            (after(Working, true), "runs error seen", Resting),
            (after(NeedsInput, true), "runs blocked sent writes seen", NeedsInput),
            (after(NeedsInput, true), "runs working asks", Working),
            (after(NeedsInput, true), "runs idle asks", Resting),
            (after(Done, false), "done", Done),
            // It has ended, and then nothing is left that it has said but a failure.
            (after(Failed, false), "error", Failed),
            (after(Failed, false), "", Failed),
            (after(Failed, false), "seen", Idle),
            (after(Failed, false), "runs quiet", Failed),
            (after(Failed, false), "runs seen", Resting),
            (after(Failed, false), "runs sent", Working),
        ] {
            let name = format!("{:?} and then {now:?}", before.state);
            let mut agent = before;
            agent.update(&facts(now), |_| true);
            assert_eq!(agent.state, wanted, "{name}");
        }
    }

    /// Goes through these, and returns the states with a ! where the user gets a
    /// notification.
    fn story(steps: &[&str]) -> String {
        let mut agent = Lookout::default();
        let states = steps.iter().map(|step| {
            let news = agent.update(&facts(step), |_| true);
            format!("{:?}{}", agent.state, if news { "!" } else { "" })
        });
        states.collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn the_user_is_told_once() {
        for (what, steps, wanted) in [
            (
                "finishes, is looked at, and gets the next request",
                &["runs seen", "runs sent seen", "runs writes", "runs quiet", "runs quiet", "runs quiet seen",
                  "runs quiet", "runs sent seen", "runs quiet"][..],
                "Resting Working Working Done! Done Resting Resting Working Done!",
            ),
            (
                "pauses, and goes on without anybody having looked",
                &["runs sent seen", "runs quiet", "runs writes works", "runs quiet", "runs writes works", "runs quiet"],
                "Working Done! Working Done Working Done",
            ),
            (
                "goes on by itself after somebody has looked",
                &["runs sent seen", "runs quiet", "runs seen", "runs writes works", "runs quiet"],
                "Working Done! Resting Working Done!",
            ),
            (
                "finishes in front of the user, who goes away then",
                &["runs sent seen", "runs quiet seen", "runs quiet", "runs"],
                "Working Resting Resting Resting",
            ),
            (
                "asks, gets an answer, and finishes",
                &["runs sent seen", "runs asks", "runs asks", "runs asks seen", "runs sent seen", "runs quiet"],
                "Working NeedsInput! NeedsInput NeedsInput Working Done!",
            ),
            (
                "asks in front of the user, who goes away without an answer",
                &["runs sent seen", "runs asks seen", "runs asks", "runs writes", "runs asks"],
                "Working NeedsInput NeedsInput Working NeedsInput",
            ),
            (
                "asks after it has finished",
                &["runs sent seen", "runs quiet", "runs asks quiet", "runs"],
                "Working Done! NeedsInput! NeedsInput",
            ),
            (
                "only starts",
                &["runs writes seen", "runs writes", "runs quiet", "runs"],
                "Resting Resting Resting Resting",
            ),
            (
                "asks whether it may work here, and nothing more",
                &["runs seen", "runs asks seen", "runs sent seen", "runs writes", "runs quiet"],
                "Resting NeedsInput Resting Resting Resting",
            ),
            (
                "starts with a request, and ends after it",
                &["runs seen", "runs writes works", "runs quiet", "", "", "seen", ""],
                "Resting Working Done! Done Done Idle Idle",
            ),
            (
                "says nothing until it ends",
                &["runs seen", "runs quiet", ""],
                "Resting Resting Done!",
            ),
            (
                "says that it has finished, twice, and then that it has failed",
                &["runs working seen", "runs done", "runs done", "runs working", "runs done", "runs error",
                  "runs error seen", "runs error seen", "runs working", "runs error"],
                "Working Done! Done Working Done Failed! Resting Resting Working Failed!",
            ),
            (
                "waits for a login, as it says itself, and gets it",
                &["runs working seen", "runs blocked", "runs blocked seen", "runs blocked", "runs working", "runs idle"],
                "Working NeedsInput! NeedsInput NeedsInput Working Resting",
            ),
            (
                "has just sent a notification, so that the next one has to wait",
                &["runs working", "runs blocked", "runs working enough", "runs done enough", "runs done enough",
                  "runs done", "runs done"],
                "Working NeedsInput! Working Done Done Done! Done",
            ),
            (
                "changes too fast to get to say all of it",
                &["runs working", "runs done", "runs blocked enough", "runs done enough", "runs error enough",
                  "runs working enough", "runs working"],
                "Working Done! NeedsInput Done Failed Working Working",
            ),
            (
                "is looked at before the next notification was due",
                &["runs done", "runs error enough", "runs error enough seen", "runs error"],
                "Done! Failed Resting Failed!",
            ),
            (
                "is looked at, and ends a while later",
                &["runs sent seen", "runs quiet", "runs quiet seen", "runs quiet", ""],
                "Working Done! Resting Resting Idle",
            ),
        ] {
            assert_eq!(story(steps), wanted, "an agent that {what}");
        }
    }

    #[test]
    fn what_the_user_does_not_want_to_be_told_is_not_owed_to_them() {
        let mut agent = Lookout::default();
        let mut step = |step: &str, unwanted: &[State]| {
            let news = agent.update(&facts(step), |state| !unwanted.contains(&state));
            (agent.state, news, agent.owed)
        };
        step("runs working", &[]);
        // The next one that is wanted comes at once: this one has not used up its turn.
        assert_eq!(step("runs done", &[Done]), (Done, false, false));
        assert_eq!(step("runs blocked", &[Done]), (NeedsInput, true, false));
        // One that had to wait is dropped when it is no longer wanted, and does not come
        // back when it is.
        assert_eq!(step("runs error enough", &[]), (Failed, false, true));
        assert_eq!(step("runs error enough", &[Failed]), (Failed, false, false));
        assert_eq!(step("runs error", &[]), (Failed, false, false));
        // But the next time it does.
        step("runs working", &[]);
        assert_eq!(step("runs error", &[]), (Failed, true, false));
        // Without any, the states are the same.
        step("runs working", &[NeedsInput, Done, Failed]);
        assert_eq!(step("runs blocked", &[NeedsInput, Done, Failed]), (NeedsInput, false, false));
    }

    const QUIET: Duration = Duration::from_millis(1500);

    /// Writes from one moment to another, every `step` milliseconds.
    fn write(output: &mut Output, t0: Instant, range: std::ops::Range<u64>, step: usize) {
        range.step_by(step).for_each(|ms| output.wrote(t0 + Duration::from_millis(ms), QUIET));
    }

    #[test]
    fn a_pause_is_not_the_end() {
        let t0 = Instant::now();
        let mut output = Output::default();
        let at = |output: &Output, ms, busy| output.facts(t0 + Duration::from_millis(ms), QUIET, busy);
        assert!(at(&output, 0, false).quiet, "it has never written anything");
        // A wheel turns, the text of the answer comes in, and then nothing.
        write(&mut output, t0, 0..4000, 80);
        assert!(at(&output, 4000, true).writes && at(&output, 4000, true).works);
        assert!(!at(&output, 5000, false).quiet);
        assert!(at(&output, 5500, false).quiet);
        // With its screen saying that it works, that takes longer.
        assert!(!at(&output, 9000, true).quiet);
        assert!(at(&output, 14_000, true).quiet);
        // The bell says it at once, unless the screen knows better.
        write(&mut output, t0, 20_000..21_000, 80);
        output.ring();
        let (rang, busy) = (at(&output, 21_000, false), at(&output, 21_000, true));
        assert!(rang.quiet && !rang.writes && !busy.quiet);
        write(&mut output, t0, 21_100..21_200, 80);
        assert!(!at(&output, 21_200, false).quiet);
    }

    #[test]
    fn what_was_run_has_ended_once_nothing_more_comes() {
        let t0 = Instant::now();
        let mut output = Output::default();
        let at = |output: &Output, start, now| {
            let after = |ms| t0 + Duration::from_millis(ms);
            output.ended(after(start), after(now), Duration::from_millis(500))
        };
        assert!(!at(&output, 0, 9000), "nothing has come yet");
        write(&mut output, t0, 0..1000, 100);
        assert!(!at(&output, 100, 1300));
        assert!(at(&output, 100, 1400));
        // That was there before it was run.
        assert!(!at(&output, 2000, 9000));
    }

    #[test]
    fn not_all_output_is_work() {
        let t0 = Instant::now();
        let at = |output: &Output, ms, busy| {
            let facts = output.facts(t0 + Duration::from_millis(ms), QUIET, busy);
            (facts.writes, facts.works)
        };
        // One hint gives way to the next.
        let mut output = Output::default();
        write(&mut output, t0, 0..200, 50);
        assert_eq!(at(&output, 200, true), (false, false));
        // It draws itself for two seconds when it starts.
        write(&mut output, t0, 200..2000, 50);
        assert_eq!(at(&output, 2000, false), (true, false));
        // No start takes that long, whatever the screen says.
        write(&mut output, t0, 2000..5500, 50);
        assert_eq!(at(&output, 5500, false), (true, true));
        assert_eq!(at(&output, 7500, false), (false, false));

        // The echo of what the user types, however long that takes.
        for (typing, wanted) in [(true, (false, false)), (false, (true, true))] {
            let mut output = Output::default();
            for key in 0..60 {
                let pressed = t0 + Duration::from_millis(200 * key);
                if typing {
                    output.stir(pressed);
                }
                output.wrote(pressed + Duration::from_millis(30), QUIET);
            }
            assert_eq!(at(&output, 12_000, false), wanted);
            assert!(!output.facts(t0 + Duration::from_millis(12_000), QUIET, false).quiet);
        }
    }
}
