//! Tests of what the window gets to know, and when anything is sent. For its tests, this
//! is a part of src/update/worker.rs.

use std::sync::mpsc::{Receiver, channel};

use super::super::updater::tests::{FILE_PATH, LIST_PATH, Place, v};
use super::*;

/// Longer than any test takes.
const LATER: Duration = Duration::from_secs(3600);

/// A yagura with a window that writes down what it is told.
struct Yagura {
    updates: Updates,
    news: Receiver<Option<News>>,
}

impl Yagura {
    fn new(place: &Place, setting: Setting, start: Duration) -> Self {
        Self::of(place.yagura(), setting, start)
    }

    fn of(updater: Updater, setting: Setting, start: Duration) -> Self {
        let (sender, news) = channel();
        let updates = Updates::with(updater, setting, start, move |news| sender.send(news).is_ok());
        Self { updates, news }
    }

    fn next(&self) -> Option<News> {
        self.news.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    fn silent(&self) -> bool {
        self.news.recv_timeout(Duration::from_millis(300)).is_err()
    }

    fn state(&self) -> super::super::store::State {
        self.updates.shared.updater.store().state()
    }
}

const NOW: Duration = Duration::ZERO;

/// For the tests of the window: it finds nothing, and does nothing by itself.
pub fn idle(setting: Setting) -> Updates {
    let place = Place::new();
    Updates::with(place.yagura(), setting, LATER, |_| true)
}

#[test]
fn yagura_asks_first_and_then_does_what_it_was_told() {
    let place = Place::with_release();
    let yagura = Yagura::new(&place, Setting::Open, NOW);
    assert_eq!(yagura.next(), Some(News::Question));
    assert!(yagura.silent());
    // The user does not care, and ends it.
    yagura.updates.finish(false);
    assert!(place.site.requests().is_empty() && place.log().is_empty());

    let yagura = Yagura::new(&place, Setting::Open, NOW);
    assert_eq!(yagura.next(), Some(News::Question));
    yagura.updates.answer(false);
    assert_eq!(yagura.next(), None);
    assert!(yagura.silent() && place.site.requests().is_empty());
    drop(yagura);
    // It is not asked again.
    let yagura = Yagura::new(&place, Setting::Open, NOW);
    assert!(yagura.silent() && place.site.requests().is_empty());

    // But it can be changed.
    yagura.updates.answer(true);
    assert_eq!(yagura.next(), Some(News::Ready(v("0.4.0"))));
    assert_eq!(place.site.paths(), [LIST_PATH, FILE_PATH]);
    // The next one knows it without asking again.
    let other = Yagura::new(&place, Setting::Open, NOW);
    assert_eq!(other.next(), Some(News::Ready(v("0.4.0"))));
    assert!(!yagura.updates.is_alone() && !other.updates.is_alone());
    yagura.updates.finish(false);
    assert!(place.log().is_empty() && other.updates.is_alone());
    // And back again: what has been downloaded goes away.
    other.updates.answer(false);
    assert_eq!(other.next(), None);
    other.updates.finish(true);
    assert_eq!(place.log(), ["start"]);
    assert!(place.left().is_empty() && place.site.requests().is_empty());
}

#[test]
fn the_settings_file_counts_more() {
    let place = Place::with_release();
    for setting in [Setting::Unreadable, Setting::Mode(Mode::Off)] {
        for answer in [None, Some(true)] {
            let yagura = Yagura::new(&place, setting, LATER);
            if let Some(answer) = answer {
                yagura.updates.answer(answer);
            }
            assert!(yagura.silent());
            yagura.updates.finish(false);
        }
    }
    assert!(place.site.requests().is_empty() && place.log().is_empty());

    // The file is right again, and then says something else.
    let yagura = Yagura::new(&place, Setting::Unreadable, LATER);
    assert!(yagura.silent());
    yagura.updates.set(Setting::Open);
    assert_eq!(yagura.next(), Some(News::Ready(v("0.4.0"))), "it had said yes");
    // With a mistake in between, it stops, and does not have to start all over again.
    assert_eq!(place.site.requests().len(), 2);
    yagura.updates.set(Setting::Unreadable);
    assert_eq!(yagura.next(), None);
    yagura.updates.set(Setting::Open);
    assert_eq!(yagura.next(), Some(News::Ready(v("0.4.0"))));
    assert!(place.site.requests().is_empty());
    yagura.updates.set(Setting::Mode(Mode::Notify));
    assert_eq!(yagura.next(), Some(News::New(v("0.4.0"), ByHand::Wanted)));
    assert!(place.left().is_empty());
    yagura.updates.set(Setting::Unreadable);
    assert_eq!(yagura.next(), None);
    yagura.updates.finish(false);
    assert!(place.log().is_empty());
}

#[test]
fn yagura_asks_on_three_days() {
    let place = Place::new();
    let yagura = place.yagura();
    let day = now() / DAY;
    let starts = |asked: (u32, u64)| {
        yagura.store().change(|state| state.asked = asked).unwrap();
        Yagura::new(&place, Setting::Open, LATER)
    };
    // On a busy computer, it can take a while until it asks.
    let asks = |asked: (u32, u64)| {
        let yagura = starts(asked);
        assert_eq!(yagura.next(), Some(News::Question));
        yagura.state().asked
    };
    assert_eq!(asks((0, 0)), (1, day));
    assert_eq!(asks((1, day)), (1, day), "again on the same day");
    assert_eq!(asks((1, day - 1)), (2, day));
    assert_eq!(asks((2, day - 7)), (3, day));
    assert_eq!(asks((3, day)), (3, day));
    let yagura = starts((3, day - 1));
    assert!(yagura.silent());
    assert_eq!(yagura.state().asked, (3, day - 1));
}

#[test]
fn it_does_not_look_too_often() {
    let place = Place::with_release();
    let yagura = place.yagura();
    let look = |ago: u64| {
        yagura
            .store()
            .change(|state| (state.answer, state.looked) = (Some(true), now() - ago))
            .unwrap();
        let yagura = Yagura::new(&place, Setting::Open, NOW);
        assert!(matches!(yagura.next(), Some(News::Ready(_))) || ago < 3600);
        std::thread::sleep(Duration::from_millis(200));
        place.site.paths().contains(&LIST_PATH.to_string())
    };
    assert!(look(2 * DAY));
    let store = place.yagura();
    store.forget();
    // Has it for the next hour, and then not from the network.
    assert!(look(3700));
    assert!(!look(60));
}

#[test]
fn what_goes_wrong_is_told_only_if_it_matters() {
    let place = Place::new();
    let yagura = Yagura::new(&place, Setting::Mode(Mode::Auto), NOW);
    // No answer. That is nothing special.
    assert!(yagura.silent());
    assert!(!place.site.requests().is_empty());
    let day = |days: u64| {
        yagura.updates.change(|state| state.reached = now() - days * DAY);
        yagura.updates.look_now();
    };
    day(13);
    assert!(yagura.silent());
    day(15);
    assert_eq!(yagura.next(), Some(News::Silence));

    // Something that is not right is told at once. The user has seen it, and it goes away.
    place.put_release("0.4.0", b"bad app");
    yagura.updates.look_now();
    assert_eq!(yagura.next(), Some(News::Refused(Failure::App)));
    yagura.updates.seen();
    assert_eq!(yagura.next(), None);
    // Until the next time. And that is over when it has worked.
    yagura.updates.look_now();
    assert_eq!(yagura.next(), Some(News::Refused(Failure::App)));
    place.put_release("0.4.0", b"the new one");
    yagura.updates.look_now();
    assert_eq!(yagura.next(), Some(News::Ready(v("0.4.0"))));
}

#[test]
fn a_version_can_be_skipped() {
    let place = Place::with_release();
    let yagura = Yagura::new(&place, Setting::Mode(Mode::Notify), NOW);
    assert_eq!(yagura.next(), Some(News::New(v("0.4.0"), ByHand::Wanted)));
    yagura.updates.hide(v("0.4.0"));
    assert_eq!(yagura.next(), None);
    drop(yagura);
    let yagura = Yagura::new(&place, Setting::Mode(Mode::Notify), NOW);
    assert!(yagura.silent());
    place.put_release("0.4.1", b"the next one");
    yagura.updates.look_now();
    assert_eq!(yagura.next(), Some(News::New(v("0.4.1"), ByHand::Wanted)));
}

#[test]
fn where_yagura_cannot_be_replaced_it_says_so() {
    let place = Place::with_release();
    let updater = place.yagura_that_stays();
    let yagura = Yagura::of(updater, Setting::Mode(Mode::Auto), NOW);
    assert_eq!(yagura.next(), Some(News::New(v("0.4.0"), ByHand::Place)));
    assert_eq!(place.site.paths(), [LIST_PATH]);
}

#[test]
fn the_next_yagura_says_that_it_has_not_worked() {
    let place = Place::with_release();
    let ready = Some(News::Ready(v("0.4.0")));
    for times in 1..=2 {
        let yagura = Yagura::of(place.yagura_of("0.3.0", false), Setting::Mode(Mode::Auto), NOW);
        match times {
            1 => assert_eq!(yagura.next(), ready),
            _ => {
                assert_eq!(yagura.next(), Some(News::NotInstalled(v("0.4.0"))));
                yagura.updates.seen();
                assert_eq!(yagura.next(), ready, "it can be tried again");
            }
        }
        yagura.updates.finish(true);
        assert_eq!(place.log(), ["install 0.4.0, restart: true", "start"]);
    }
    let yagura = Yagura::of(place.yagura_of("0.3.0", false), Setting::Mode(Mode::Auto), LATER);
    assert_eq!(yagura.next(), Some(News::NotInstalled(v("0.4.0"))));
    yagura.updates.seen();
    assert_eq!(yagura.next(), Some(News::New(v("0.4.0"), ByHand::Failing)));
}

/// Somebody quits, or takes back their yes, in the middle of a download.
#[test]
fn a_download_stops_when_nobody_wants_it_any_more() {
    let place = Place::with_release();
    place.put_endless("0.4.0", 50 << 20);
    for ends in [true, false] {
        let yagura = Yagura::new(&place, Setting::Mode(Mode::Auto), LATER);
        yagura.updates.look_now();
        while place.left().is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
        match ends {
            true => yagura.updates.finish(false),
            false => yagura.updates.set(Setting::Mode(Mode::Off)),
        }
        let start = std::time::Instant::now();
        while !place.left().is_empty() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(yagura.silent() && place.log().is_empty());
    }
}

/// With a restart in the middle of a look, the version that was ready is installed.
#[test]
fn a_restart_does_not_wait_for_the_network() {
    let place = Place::with_release();
    let yagura = Yagura::new(&place, Setting::Mode(Mode::Auto), NOW);
    assert_eq!(yagura.next(), Some(News::Ready(v("0.4.0"))));
    yagura.updates.look_now();
    yagura.updates.finish(true);
    assert_eq!(place.log(), ["install 0.4.0, restart: true", "start"]);
}
