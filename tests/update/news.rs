//! Tests of what yagura says about updates, and of how the user answers. For its tests,
//! this is a part of src/news.rs.

use winit::keyboard::{ModifiersState, NativeKeyCode, PhysicalKey};

use super::*;
use crate::canvas::{Label, Picture};
use crate::chrome::tests::{SIZES, check, draw};
use crate::chrome::{BAR, StatusLine, WaitingNote};
use crate::theme::Hue;
use crate::update::{ByHand, Failure, Refusal, idle};

fn version(text: &str) -> Version {
    Version::new(text).unwrap()
}

fn all_news() -> Vec<News> {
    let new = version("0.4.0");
    let mut all = vec![News::Question, News::Ready(new), News::NotInstalled(new), News::Silence];
    all.extend([ByHand::Wanted, ByHand::Place, ByHand::Failing].map(|why| News::New(new, why)));
    let failures = [Failure::App, Failure::Damaged, Failure::Refused(Refusal::Signature)];
    all.extend(failures.map(News::Refused));
    all
}

fn all_topics() -> Vec<Topic> {
    let mut all: Vec<Topic> = all_news().into_iter().map(Topic::News).collect();
    all.push(Topic::Others(version("0.4.0")));
    for mode in [Mode::Auto, Mode::Notify, Mode::Off] {
        for setting in [Setting::Open, Setting::Mode(mode), Setting::Unreadable] {
            all.push(Topic::Choice { mode, setting });
        }
    }
    all
}

fn key(key: Key, mods: ModifiersState) -> Press {
    let physical = PhysicalKey::Unidentified(NativeKeyCode::Unidentified);
    Press { plain: key.clone(), key, physical, mods, repeat: false }
}

fn typed(text: &str) -> Press {
    key(Key::Character(text.into()), ModifiersState::empty())
}

fn corner(news: Option<News>) -> Corner {
    let mut corner = Corner::new(idle(Setting::Open));
    corner.tell(news);
    corner
}

fn frame(corner: &Corner) -> Option<Frame> {
    corner.frame(Lang::En, Some("Ctrl+B".into()), true)
}

#[test]
fn the_frame_only_opens_when_it_is_asked_for() {
    let mut corner = corner(Some(News::Question));
    assert!(frame(&corner).is_none() && !corner.waits_for_key());
    corner.toggle();
    // It takes no keys: they are for the terminal.
    assert!(frame(&corner).is_some() && !corner.waits_for_key());
    corner.toggle();
    assert!(frame(&corner).is_none());
    corner.toggle();
    corner.dismiss();
    assert!(frame(&corner).is_none());
    assert!(corner.pill(Lang::En).is_some(), "later is not no");
    // Nothing takes the place of what the user is about to click on.
    corner.toggle();
    corner.tell(Some(News::Ready(version("0.4.0"))));
    assert!(frame(&corner).is_none());
    corner.tell(None);
    assert!(corner.pill(Lang::En).is_none());
}

#[test]
fn only_the_numbers_answer() {
    let open = || {
        let mut corner = corner(Some(News::Question));
        corner.open_for_keys(Instant::now());
        corner
    };
    let (none, ctrl) = (ModifiersState::empty(), ModifiersState::CONTROL);
    let mut corner = open();
    for other in [
        key(Key::Named(NamedKey::Enter), none),
        key(Key::Named(NamedKey::Space), none),
        key(Key::Named(NamedKey::Tab), none),
        key(Key::Named(NamedKey::Shift), none),
        key(Key::Character("1".into()), ctrl),
        Press { repeat: true, ..typed("1") },
        typed("y"),
        typed("0"),
        typed("3"),
        typed("9"),
        typed("u"),
    ] {
        assert_eq!(corner.press(&other), None);
        assert!(corner.waits_for_key() && frame(&corner).is_some());
    }
    assert_eq!(corner.press(&typed("1")), Some(Deed::Use));
    assert!(!corner.waits_for_key() && frame(&corner).is_none());
    assert_eq!(open().press(&typed("2")), Some(Deed::DoNotUse));
    let mut corner = open();
    assert_eq!(corner.press(&key(Key::Named(NamedKey::Escape), none)), None);
    assert!(!corner.waits_for_key() && frame(&corner).is_none());

    // When it takes too long, the keys are for the terminal again.
    let start = Instant::now();
    corner.open_for_keys(start);
    assert_eq!(corner.deadline(), Some(start + Duration::from_secs(10)));
    assert!(corner.stop_waiting() && !corner.stop_waiting());
    assert!(frame(&corner).is_some() && corner.deadline().is_none());
}

/// Also when there is something else to say, there is a way to change one's mind.
#[test]
fn the_choice_can_always_be_reached() {
    let mut corner = corner(None);
    corner.open_for_keys(Instant::now());
    assert_eq!(corner.press(&typed("2")), Some(Deed::DoNotUse));
    for news in all_news().into_iter().filter(|news| *news != News::Question) {
        corner.tell(Some(news));
        corner.open_for_keys(Instant::now());
        assert_eq!(corner.press(&typed("3")), None, "{news:?}");
        assert!(corner.waits_for_key());
        assert_eq!(corner.press(&typed("2")), Some(Deed::DoNotUse), "{news:?}");
        corner.toggle();
        assert_eq!(corner.deed(CHOOSE), None);
        assert_eq!(corner.deed(0), Some(Deed::Use));
    }
}

#[test]
fn the_keys_are_told_where_they_count() {
    let mut corner = corner(Some(News::Ready(version("0.4.0"))));
    corner.toggle();
    assert_eq!(corner.press(&typed("1")), Some(Deed::Restart));
    corner.open_for_keys(Instant::now());
    assert_eq!(
        corner.hints(Lang::En),
        [
            ("1", "Restart and update"),
            ("2", "What's new"),
            ("3", "Automatic updates"),
            ("Esc", "Close"),
        ]
    );
    let labels = |corner: &Corner| -> Vec<String> {
        let frame = frame(corner).unwrap();
        let picture = draw(1240.0, 760.0, 1.0, |area, theme, c| frame.draw(area, theme, c));
        let labels = picture.layers.iter().flat_map(|layer| &layer.labels);
        labels.map(|Label { text, .. }| text.clone()).collect()
    };
    let count = |labels: &[String], text: &str| labels.iter().filter(|label| *label == text).count();
    // On the buttons, or below them how to get there.
    let said = labels(&corner);
    assert_eq!(["1", "2", "3", "Esc", "Ctrl+B"].map(|key| count(&said, key)), [1, 1, 1, 1, 0]);
    corner.stop_waiting();
    let said = labels(&corner);
    assert_eq!(["1", "2", "3", "Esc", "Ctrl+B"].map(|key| count(&said, key)), [1, 1, 0, 0, 1]);
    corner.tell(Some(News::Question));
    corner.toggle();
    let said = labels(&corner);
    let foot: Vec<_> = said.iter().rev().take(7).rev().map(String::as_str).collect();
    assert_eq!(foot, ["Ctrl+B", "u", "then", "1", "Use", "2", "Don't use"]);
}

#[test]
fn it_says_what_a_restart_does_to_the_tabs() {
    let mut corner = corner(Some(News::Ready(version("0.4.0"))));
    corner.toggle();
    let says = |lang: Lang, comes_back: bool, words: &[&str]| {
        let text = corner.frame(lang, None, comes_back).unwrap().text;
        assert!(words.iter().all(|word| text.contains(word)), "{words:?} in: {text}");
    };
    // What runs in them ends in any case.
    says(Lang::En, true, &["ends the programs", "tabs and folders come back"]);
    says(Lang::En, false, &["closes your tabs", "ends the programs"]);
    says(Lang::Ja, true, &["プログラムは終了します", "タブとフォルダは戻ります"]);
    says(Lang::Ja, false, &["タブは閉じ", "プログラムは終了します"]);
}

#[test]
fn there_is_one_way_to_say_close() {
    for topic in all_topics() {
        let mut corner = corner(None);
        (corner.open, corner.keys_until) = (Some(topic), Some(Instant::now()));
        let hints = corner.hints(Lang::En);
        let closing = hints.iter().filter(|(_, does)| *does == "Close").count();
        assert_eq!(closing, 1, "{topic:?}: {hints:?}");
    }
}

#[test]
fn neither_answer_to_the_question_stands_out() {
    let theme = Theme::new(&crate::color::Palette::default());
    let filled = |topic: Topic| {
        let mut corner = corner(None);
        corner.open = Some(topic);
        let frame = frame(&corner).unwrap();
        let picture = draw(1240.0, 760.0, 1.0, |area, theme, c| frame.draw(area, theme, c));
        let button = picture.hits.iter().find(|(_, hit)| *hit == Hit::Update(0)).unwrap().0;
        let key = theme.key.map(crate::theme::to_linear);
        picture.layers.iter().flat_map(|layer| &layer.shapes).any(|shape| {
            shape[..4] == [button.x, button.y, button.w, button.h] && shape[4..7] == key
        })
    };
    assert!(!filled(Topic::News(News::Question)));
    assert!(!filled(Topic::Choice { mode: Mode::Off, setting: Setting::Open }));
    assert!(filled(Topic::News(News::Ready(version("0.4.0")))));
}

#[test]
fn the_frame_fits_every_window() {
    let mut corner = corner(None);
    for topic in all_topics() {
        for waits in [false, true] {
            corner.open = Some(topic);
            corner.keys_until = waits.then(Instant::now);
            for (lang, prefix) in
                [(Lang::En, Some("Ctrl+B")), (Lang::Ja, Some("Ctrl+Option+Space")), (Lang::Ja, None)]
            {
                for comes_back in [true, false] {
                    let frame = corner.frame(lang, prefix.map(Into::into), comes_back).unwrap();
                    for (w, h) in SIZES {
                        for scale in [1.0, 1.5, 2.0] {
                            let picture =
                                draw(w, h, scale, |area, theme, c| frame.draw(area, theme, c));
                            fits(&picture, topic, (w, h), scale);
                        }
                    }
                }
            }
        }
    }
}

fn fits(picture: &Picture, topic: Topic, (w, h): (f32, f32), scale: f32) {
    let buttons = picture.hits.iter().filter(|(_, hit)| matches!(hit, Hit::Update(0 | 1)));
    assert_eq!(buttons.count(), topic.deeds().len(), "{topic:?} in {w} by {h}");
    if h >= 90.0 {
        for (rect, hit) in &picture.hits {
            let inside = rect.x >= 0.0
                && rect.y >= 0.0
                && rect.x + rect.w <= w * scale
                && rect.y + rect.h <= h * scale;
            assert!(inside, "{topic:?}: {hit:?} at {rect:?} in {w} by {h}, {scale}");
        }
    }
    if w >= 150.0 {
        check(picture, w, scale);
    }
    if w >= 640.0 && h >= 400.0 {
        // All of the text, and the way with the keyboard.
        let choice = picture.hits.iter().any(|(_, hit)| *hit == Hit::Update(CHOOSE));
        assert_eq!(choice, topic.leads_to_choice());
    }
}

#[test]
fn the_words_leave_room_for_the_rest() {
    let line = |lang: Lang, news: News, waiting: bool| StatusLine {
        project: "harbor".into(),
        path: "~/src/harbor".into(),
        agents: "2 working, 1 done".into(),
        waiting: waiting.then(|| WaitingNote {
            hit: Hit::MoreWaiting,
            texts: vec!["Split the settings 2 min".into(), "1 waiting".into(), "1".into()],
        }),
        update: corner(Some(news)).pill(lang),
        input: None,
        mode: None,
        hints: Hints::new(),
    };
    for news in all_news() {
        for (lang, waiting) in [(Lang::En, false), (Lang::En, true), (Lang::Ja, false)] {
            let line = line(lang, news, waiting);
            for (w, _) in SIZES {
                for scale in [1.0, 2.0] {
                    let picture = draw(w, BAR, scale, |bar, theme, c| {
                        line.draw(bar, theme.tint(Hue::Project(0)), c, theme);
                    });
                    check(&picture, w, scale);
                    let end = picture.hit((w * scale) as f64 - 1.0, 1.0);
                    assert_eq!(end, Some(Hit::AboutUpdate), "{news:?} in {w}");
                }
            }
        }
    }
    let shown = |w: f32, waiting: bool| -> Vec<String> {
        let line = line(Lang::En, News::Ready(version("0.4.0")), waiting);
        let picture =
            draw(w, BAR, 1.0, |bar, theme, c| line.draw(bar, theme.tint(Hue::Project(0)), c, theme));
        picture.layers[0].labels.iter().map(|label| label.text.clone()).collect()
    };
    let all = ["harbor", "↑", "Restart to update", "2 working, 1 done", "~/src/harbor"];
    assert_eq!(shown(1240.0, false), all);
    assert_eq!(shown(560.0, false)[..3], ["harbor", "↑", "Restart to update"]);
    assert_eq!(shown(360.0, false)[..3], ["harbor", "↑", "Update"]);
    assert_eq!(shown(260.0, false)[..2], ["harbor", "↑"]);
    // Next to an agent that waits, which has its place to the left of it.
    assert_eq!(shown(1240.0, true)[..4], [
        "harbor",
        "↑",
        "Restart to update",
        "Split the settings 2 min"
    ]);
    assert_eq!(shown(560.0, true)[..4], ["harbor", "↑", "Restart to update", "1 waiting"]);
}
