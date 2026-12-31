//! What yagura says about updates: a few words at the right end of the line at the
//! bottom, and a frame above them that opens with a click. It does not get in the way:
//! whatever is typed still goes to the terminal, also while the frame is open. Only
//! after the prefix and `u`, and not for long, a few keys are for the frame.
//!
//! What there is to say comes from `update`. The words are in `lang`, and what comes
//! from elsewhere is only the numbers of a version.

use std::time::{Duration, Instant};

use winit::keyboard::{Key, NamedKey};

use crate::canvas::{Canvas, Font, Hit};
use crate::chrome::{Answer, draw_answers, panel, wrap};
use crate::keys::{caps_width, draw_caps};
use crate::lang::{Hints, Lang};
use crate::pane::Rect;
use crate::prefix::Press;
use crate::theme::Theme;
use crate::update::{Mode, News, Setting, Updates, Version};

/// How long the keys are for the frame.
const KEYS: Duration = Duration::from_secs(10);

/// What the frame is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Topic {
    News(News),
    /// This version waits, but other yaguras are open.
    Others(Version),
    /// Nothing is new. The user wants to see or change what yagura may do.
    Choice { mode: Mode, setting: Setting },
}

/// What a button in the frame does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Deed {
    Use,
    DoNotUse,
    Restart,
    ShowChanges(Version),
    /// The page to download it from.
    Get(Version),
    GetLatest,
    Hide(Version),
    TryAgain,
    /// Whether yagura may update itself at all.
    Choose,
    Close,
}

/// The keys for all that, in this order.
const NUMBERS: [&str; 3] = ["1", "2", "3"];

/// The number of the last one, which is not a button but a few words below them.
const CHOOSE: usize = 2;

impl Topic {
    /// One or two: the first is for the key `1`, and at the right.
    fn deeds(self) -> Vec<Deed> {
        match self {
            Self::News(News::Question) => vec![Deed::Use, Deed::DoNotUse],
            Self::Choice { setting: Setting::Open, .. } => vec![Deed::Use, Deed::DoNotUse],
            Self::Choice { .. } | Self::Others(_) => vec![Deed::Close],
            Self::News(News::Ready(version)) => vec![Deed::Restart, Deed::ShowChanges(version)],
            Self::News(News::New(version, _)) => {
                vec![Deed::Get(version), Deed::Hide(version)]
            }
            Self::News(News::NotInstalled(_) | News::Refused(_) | News::Silence) => {
                vec![Deed::TryAgain, Deed::GetLatest]
            }
        }
    }

    /// Whether there is a way from here to the choice.
    fn leads_to_choice(self) -> bool {
        !matches!(self, Self::Choice { .. } | Self::News(News::Question))
    }

    /// Whether one of the answers is as good as the other. Then neither stands out.
    fn is_open(self) -> bool {
        self.deeds()[0] == Deed::Use
    }

    /// Whether there is a button that only closes it.
    fn can_be_closed(self) -> bool {
        self.deeds().contains(&Deed::Close)
    }

    /// Whether something went wrong.
    fn is_bad(self) -> bool {
        matches!(self, Self::News(News::NotInstalled(_) | News::Refused(_)))
    }
}

/// All of it that belongs to the window.
pub struct Corner {
    pub updates: Updates,
    news: Option<News>,
    /// Other yaguras were open when it was last looked at.
    others: bool,
    open: Option<Topic>,
    /// Until then, the keys are for the frame.
    keys_until: Option<Instant>,
}

impl Corner {
    pub fn new(updates: Updates) -> Self {
        Self { updates, news: None, others: false, open: None, keys_until: None }
    }

    /// Nobody should click on something that has just taken the place of something else.
    /// So the frame closes when there is something new to say.
    pub fn tell(&mut self, news: Option<News>) {
        self.news = news;
        self.close();
        self.look_around();
    }

    fn look_around(&mut self) {
        self.others = matches!(self.news, Some(News::Ready(_))) && !self.updates.is_alone();
    }

    fn topic(&self) -> Topic {
        match self.news {
            Some(News::Ready(version)) if self.others => Topic::Others(version),
            Some(news) => Topic::News(news),
            None => self.choice(),
        }
    }

    fn choice(&self) -> Topic {
        Topic::Choice { mode: self.updates.mode(), setting: self.updates.setting() }
    }

    pub fn close(&mut self) {
        (self.open, self.keys_until) = (None, None);
    }

    /// A click on the words at the bottom.
    pub fn toggle(&mut self) {
        if self.open.take().is_none() {
            self.look_around();
            self.open = Some(self.topic());
        }
        self.keys_until = None;
    }

    /// With the keyboard.
    pub fn open_for_keys(&mut self, now: Instant) {
        self.look_around();
        self.open = Some(self.topic());
        self.keys_until = Some(now + KEYS);
    }

    pub fn waits_for_key(&self) -> bool {
        self.keys_until.is_some()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.keys_until
    }

    /// The keys are for the terminal again. Returns whether they were not.
    pub fn stop_waiting(&mut self) -> bool {
        self.keys_until.take().is_some()
    }

    /// A key while they are not. The terminal gets none of them.
    pub fn press(&mut self, press: &Press) -> Option<Deed> {
        if press.key == Key::Named(NamedKey::Escape) {
            self.close();
            return None;
        }
        let plain = !press.mods.control_key() && !press.mods.alt_key() && !press.mods.super_key();
        let number = press.typed().filter(|_| plain && !press.repeat)?.to_digit(10)? as usize;
        self.deed(number.checked_sub(1)?)
    }

    /// What the button with that number does. The frame has done its part.
    pub fn deed(&mut self, button: usize) -> Option<Deed> {
        let topic = self.open?;
        if button == CHOOSE && topic.leads_to_choice() {
            self.open = Some(self.choice());
            return None;
        }
        let deed = topic.deeds().get(button).copied()?;
        self.close();
        Some(deed)
    }

    /// The little cross: later. What went wrong has been seen then.
    pub fn dismiss(&mut self) {
        let news = self.news;
        self.close();
        if matches!(news, Some(News::NotInstalled(_) | News::Refused(_) | News::Silence)) {
            self.updates.seen();
        }
    }

    pub fn pill(&self, lang: Lang) -> Option<Pill> {
        let news = self.news?;
        Some(Pill {
            mark: match news {
                News::Question => "?",
                News::Ready(_) | News::New(..) => "↑",
                News::NotInstalled(_) | News::Refused(_) | News::Silence => "!",
            },
            texts: lang.update_words(news, self.others),
        })
    }

    /// `comes_back`: what is open will be there again after a restart.
    pub fn frame(&self, lang: Lang, prefix: Option<String>, comes_back: bool) -> Option<Frame> {
        let topic = self.open?;
        let (title, text) = lang.about_update(topic, prefix.as_deref(), comes_back);
        Some(Frame {
            title,
            bad: topic.is_bad(),
            text,
            answers: topic.deeds().into_iter().map(|deed| lang.update_deed(deed)).collect(),
            choose: topic.leads_to_choice().then(|| lang.update_deed(Deed::Choose)),
            open: topic.is_open(),
            waits_for_key: self.waits_for_key(),
            keys: prefix.map(|prefix| (format!("{prefix} u"), lang.then_key())),
            close: (!topic.can_be_closed()).then(|| lang.close_button().1),
        })
    }

    /// For the line at the bottom, as long as the keys are for the frame.
    pub fn hints(&self, lang: Lang) -> Hints {
        let Some(topic) = self.open else { return Hints::new() };
        let deeds = topic.deeds().into_iter().map(|deed| lang.update_deed(deed));
        let choose = topic.leads_to_choice().then(|| (NUMBERS[CHOOSE], lang.update_deed(Deed::Choose)));
        let close = (!topic.can_be_closed()).then(|| ("Esc", lang.close_button().1));
        NUMBERS.into_iter().zip(deeds).chain(choose).chain(close).collect()
    }
}

/// The words in the line at the bottom.
#[derive(Clone, PartialEq, Debug)]
pub struct Pill {
    pub mark: &'static str,
    /// The first one there is room for is shown, or else only the mark.
    pub texts: [String; 2],
}

/// What is open above them.
#[derive(Clone, PartialEq, Debug)]
pub struct Frame {
    title: String,
    bad: bool,
    text: String,
    /// The first one is at the right.
    answers: Vec<&'static str>,
    /// The way to the choice.
    choose: Option<&'static str>,
    open: bool,
    waits_for_key: bool,
    /// How to answer with the keyboard: the keys, and a word for what follows.
    keys: Option<(String, &'static str)>,
    /// What Esc does, if no button does the same.
    close: Option<&'static str>,
}

impl Frame {
    /// In the lower right corner of `area`, next to the words it belongs to.
    pub fn draw(&self, area: Rect, theme: &Theme, c: &mut Canvas) {
        const LINE: f32 = 19.0;
        const TITLE: f32 = 25.0;
        const BUTTON: f32 = 30.0;
        const FOOT: f32 = 42.0;
        let edge = c.px(8.0);
        let w = c.px(410.0).min(area.w - 2.0 * edge).max(0.0).round();
        let side = c.px(18.0).min(w * 0.06).round();
        let inner = w - 2.0 * side;
        let mut lines = wrap(&self.text, Font::SMALL, inner, c);
        // The buttons stay in sight, however small the window is: first what is below
        // them goes, and then the text.
        let above = c.px(10.0).min(area.h - c.px(14.0 + TITLE + BUTTON + 4.0)).max(0.0);
        let least = c.px(14.0 + TITLE + BUTTON + 14.0) + above;
        let room = area.h - 2.0 * edge - least;
        let foot = (self.keys.is_some() || self.choose.is_some())
            && room >= c.px(FOOT) + lines.len() as f32 * c.px(LINE);
        lines.truncate((room.max(0.0) / c.px(LINE)) as usize);
        let foot_h = if foot { c.px(FOOT) } else { 0.0 };
        let h = (least + lines.len() as f32 * c.px(LINE) + foot_h).min(area.h);
        let rect = Rect {
            x: (area.x + area.w - edge - w).round(),
            y: (area.y + area.h - edge - h).max(area.y).round(),
            w,
            h,
        };
        panel(rect, theme, c);
        let left = rect.x + side;

        let cross = c.px(36.0).min(w / 4.0);
        let middle = rect.y + c.px(14.0 + TITLE / 2.0);
        let color = if self.bad { theme.mistake } else { theme.text };
        c.text(&self.title, Font::BOLD, color, left, middle, inner + side - cross);
        let close = Rect { x: rect.x + w - cross, y: rect.y, w: cross, h: c.px(14.0 + TITLE + 4.0) };
        let cross_w = c.width("×", Font::NORMAL);
        let x = close.x + (cross - cross_w) / 2.0;
        c.text("×", Font::NORMAL, theme.soft_text, x, middle, cross_w.max(c.m.cell.0) + 1.0);
        c.click(close, Hit::CloseUpdate);

        let mut top = rect.y + c.px(14.0 + TITLE);
        for line in &lines {
            c.text(line, Font::SMALL, theme.soft_text, left, top + c.px(LINE / 2.0), inner + 1.0);
            top += c.px(LINE);
        }
        top += above;
        let answers: Vec<Answer> = self
            .answers
            .iter()
            .enumerate()
            .map(|(i, label)| Answer {
                key: if self.waits_for_key { NUMBERS[i] } else { "" },
                label,
                main: i == 0 && !self.open,
                hit: Hit::Update(i),
            })
            .collect();
        draw_answers(&answers, left + inner, top, inner, theme, c);
        if !foot {
            return;
        }
        top += c.px(BUTTON + 12.0);
        c.fill(Rect { x: left, y: top, w: inner, h: c.m.thin() }, theme.line);
        let (middle, mut right) = (top + c.px(20.0), left + inner);
        if let Some(choose) = self.choose {
            let w = c.width(choose, Font::SMALL).min(inner);
            let x = right - w;
            c.text(choose, Font::SMALL, theme.text, x, middle, w + 1.0);
            let line = Rect { x, y: (middle + c.px(8.0)).round(), w, h: c.m.thin() };
            c.fill(line, theme.soft_text);
            c.click(Rect { x, y: top, w, h: c.px(FOOT) }, Hit::Update(CHOOSE));
            right = x - c.px(7.0);
            let key_w = caps_width(NUMBERS[CHOOSE], c);
            if self.waits_for_key && right - key_w > left {
                draw_caps(NUMBERS[CHOOSE], right - key_w, middle, right, theme, c);
                right -= key_w + c.px(7.0);
            }
        }
        self.draw_keys(left, middle, right, theme, c);
    }

    /// The prefix, `u`, and then the number of a button. What the buttons do is only
    /// said again if there is room for it. After these keys, the numbers are on the
    /// buttons, and what is left to say is how to get out of here.
    fn draw_keys(&self, left: f32, middle: f32, right: f32, theme: &Theme, c: &mut Canvas) {
        let gap = c.px(7.0);
        let numbers = NUMBERS.into_iter().zip(&self.answers);
        let mut parts = match (&self.keys, self.close) {
            (_, Some(close)) if self.waits_for_key => vec![("Esc", true), (close, false)],
            (Some((keys, then)), _) if !self.waits_for_key => {
                vec![(keys.as_str(), true), (*then, false)]
            }
            _ => return,
        };
        if !self.waits_for_key {
            parts.extend(numbers.clone().flat_map(|(n, does)| [(n, true), (*does, false)]));
        }
        let widths = |parts: &[(&str, bool)], c: &mut Canvas| -> Vec<f32> {
            let width = |&(text, key): &(&str, bool)| match key {
                true => caps_width(text, c),
                false => c.width(text, Font::SMALL),
            };
            parts.iter().map(width).collect()
        };
        let mut each = widths(&parts, c);
        let all = |each: &[f32]| each.iter().sum::<f32>() + gap * (each.len() - 1) as f32;
        if all(&each) > right - left && !self.waits_for_key {
            parts.truncate(2);
            parts.extend(numbers.map(|(number, _)| (number, true)));
            each = widths(&parts, c);
        }
        let mut x = left;
        for ((text, key), w) in parts.into_iter().zip(each) {
            if x + w > right + 1.0 {
                return;
            }
            match key {
                true => draw_caps(text, x, middle, right, theme, c),
                false => c.text(text, Font::SMALL, theme.soft_text, x, middle, w + 1.0),
            }
            x += w + gap;
        }
    }
}

#[cfg(test)]
#[path = "../tests/update/news.rs"]
mod tests;
