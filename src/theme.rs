//! The colors of everything around the terminals. The settings only have those
//! of the terminal itself, so all others are made from its background and text:
//! a sidebar a little off the background, lines, and text that steps back. That
//! way they fit whatever someone has set, a light background too.
//!
//! Text always has a contrast of at least [`TEXT`] to what is behind it, and a
//! mark or a line that means something [`MARK`] (the limits of WCAG 2.2, AA).
//!
//! Amber is for agents that wait for the user, and for nothing else.

use crate::color::{Palette, Rgb};

const TEXT: f32 = 4.5;
const MARK: f32 = 3.0;

const BLACK: Rgb = [0; 3];
const WHITE: Rgb = [255; 3];
const AMBER: Rgb = [0xf0, 0xb4, 0x6a];
/// For marks on a light background, where the other one would hardly be seen.
const DEEP_AMBER: Rgb = [0xc4, 0x72, 0x00];

/// The colors projects can have, for a dark and for a light background. None of
/// them comes near amber, or near the one of all other places.
const PROJECTS: [(Rgb, Rgb); PROJECT_COLORS] = [
    ([0x79, 0xc6, 0xd8], [0x0b, 0x6e, 0x82]), // cyan
    ([0xc3, 0xa2, 0xee], [0x74, 0x47, 0xb8]), // violet
    ([0x93, 0xcf, 0x9b], [0x2b, 0x76, 0x3c]), // green
    ([0xee, 0x9c, 0xc6], [0xb0, 0x2f, 0x74]), // pink
    ([0x8f, 0xb2, 0xee], [0x2f, 0x5c, 0xb8]), // blue
    ([0xbf, 0xcf, 0x7f], [0x5b, 0x6d, 0x12]), // lime
];

pub const PROJECT_COLORS: usize = 6;

/// A gray that is as bright as they are, so that it can be told from the lines
/// around what is not selected.
const NEUTRAL: (Rgb, Rgb) = ([0xb9, 0xb6, 0xc2], [0x5a, 0x57, 0x63]);

/// Which color a place has.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hue {
    /// The same for everything that is in no Git repository.
    Neutral,
    /// Of a repository: one of the `PROJECT_COLORS`.
    Project(usize),
}

/// The color of a place, and the ones that go with it.
#[derive(Clone, Copy)]
pub struct Tint {
    pub color: Rgb,
    /// Text on it.
    pub ink: Rgb,
    /// Text on it that steps back.
    pub soft_ink: Rgb,
    /// A stronger or weaker shade next to it, and text on that.
    pub pale: Rgb,
    pub pale_ink: Rgb,
    /// Text in this color on the background of the terminal.
    pub text: Rgb,
    /// Behind the name of what is dragged, and that name.
    pub held: Rgb,
    pub held_ink: Rgb,
    /// The background of the terminal with a `veil` of this color, where something
    /// can be dropped, and text on it.
    pub zone: Rgb,
    pub zone_ink: Rgb,
}

#[derive(Clone)]
pub struct Theme {
    /// Whether the background is.
    pub dark: bool,
    pub bg: Rgb,
    pub sidebar: Rgb,
    /// Behind popups.
    pub panel: Rgb,
    pub line: Rgb,
    pub text: Rgb,
    pub soft_text: Rgb,
    /// Of a key, drawn as on a keyboard, and its name.
    pub key: Rgb,
    pub key_ink: Rgb,
    /// Behind a button of the sidebar that the mouse is on, and text on it.
    pub hovered: Rgb,
    pub hovered_ink: Rgb,
    /// Of the card of an agent that waits, with text on it as in `Tint`.
    pub amber: Rgb,
    pub amber_ink: Rgb,
    pub amber_soft_ink: Rgb,
    /// The marks of waiting, done and failed, on any of the backgrounds.
    pub waiting: Rgb,
    pub done: Rgb,
    pub failed: Rgb,
    pub mistake: Rgb,
    /// How opaque a color over the terminals is. Light adds up on a dark
    /// background, and hardly shows on a light one.
    pub veil: f32,
    neutral: Tint,
    projects: [Tint; PROJECT_COLORS],
}

impl Theme {
    pub fn new(palette: &Palette) -> Self {
        let (bg, fg) = (palette.bg, palette.fg);
        let sidebar = mix(bg, fg, 0.045);
        let panel = mix(bg, fg, 0.07);
        let behind = [bg, sidebar, panel];
        let hovered = mix(bg, fg, 0.15);
        let dark = luminance(bg) < 0.18;
        // So that the background can be the color of its name.
        let key = readable(mix(fg, bg, 0.12), &[bg], 5.5);
        let veil = if dark { 0.09 } else { 0.3 };
        let tint = |(on_dark, on_light): (Rgb, Rgb)| {
            let color = readable(if dark { on_dark } else { on_light }, &behind, TEXT);
            Tint::new(color, bg, fg, veil)
        };
        Self {
            dark,
            bg,
            sidebar,
            panel,
            line: mix(bg, fg, 0.21),
            text: readable(fg, &behind, TEXT),
            soft_text: readable(mix(bg, fg, 0.65), &behind, TEXT),
            key,
            key_ink: readable(bg, &[key], TEXT),
            hovered,
            hovered_ink: readable(fg, &[hovered], TEXT),
            amber: AMBER,
            amber_ink: [0x2c, 0x1a, 0x00],
            amber_soft_ink: [0x5a, 0x3a, 0x08],
            waiting: readable(if dark { AMBER } else { DEEP_AMBER }, &behind, MARK),
            done: readable(palette.ansi[2], &behind, MARK),
            failed: readable(palette.ansi[1], &behind, MARK),
            mistake: readable(palette.ansi[1], &behind, TEXT),
            veil,
            neutral: tint(NEUTRAL),
            projects: PROJECTS.map(tint),
        }
    }

    pub fn tint(&self, hue: Hue) -> &Tint {
        match hue {
            Hue::Neutral => &self.neutral,
            Hue::Project(color) => &self.projects[color % PROJECT_COLORS],
        }
    }
}

impl Tint {
    fn new(color: Rgb, bg: Rgb, fg: Rgb, veil: f32) -> Self {
        // Towards black or white, whichever stands out more.
        let far = furthest(color);
        let pale = mix(color, WHITE, 0.72);
        let (held, zone) = (mix(bg, color, 0.29), veiled(bg, color, veil));
        Self {
            color,
            ink: readable(mix(color, far, 0.82), &[color], 7.0),
            soft_ink: readable(mix(color, far, 0.68), &[color], TEXT),
            pale,
            pale_ink: readable(mix(color, BLACK, 0.82), &[pale], TEXT),
            text: readable(mix(color, fg, 0.4), &[bg], TEXT),
            held,
            held_ink: readable(mix(fg, color, 0.15), &[held], TEXT),
            zone,
            zone_ink: readable(mix(color, fg, 0.6), &[zone], TEXT),
        }
    }
}

/// `part` of the way from one color to another.
pub fn mix(from: Rgb, to: Rgb, part: f32) -> Rgb {
    let mut out = from;
    for (a, b) in out.iter_mut().zip(to) {
        *a = (*a as f32 + (b as f32 - *a as f32) * part).round() as u8;
    }
    out
}

pub fn to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(c: f32) -> u8 {
    let c = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (c * 255.0).round() as u8
}

/// What the GPU makes of a color with that opacity over another one.
fn veiled(under: Rgb, color: Rgb, opacity: f32) -> Rgb {
    let mut out = under;
    for (a, b) in out.iter_mut().zip(color) {
        let under = to_linear(*a);
        *a = from_linear(under + (to_linear(b) - under) * opacity);
    }
    out
}

fn luminance(color: Rgb) -> f32 {
    let [r, g, b] = color.map(to_linear);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// From 1 (the same) to 21 (black and white).
fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn furthest(from: Rgb) -> Rgb {
    if contrast(from, WHITE) > contrast(from, BLACK) { WHITE } else { BLACK }
}

/// The color, or as close to it as has that much contrast to all of `behind`.
fn readable(color: Rgb, behind: &[Rgb], wanted: f32) -> Rgb {
    let enough = |color| behind.iter().all(|&on| contrast(color, on) >= wanted);
    let end = furthest(behind[0]);
    (0..20).map(|step| mix(color, end, step as f32 / 20.0)).find(|&c| enough(c)).unwrap_or(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(bg: Rgb, fg: Rgb) -> Theme {
        Theme::new(&Palette { bg, fg, ..Palette::default() })
    }

    /// Black, white and the backgrounds of a few well-known color schemes, with
    /// a text that somebody has chosen badly at the end.
    fn themes() -> Vec<Theme> {
        let mut themes = vec![Theme::new(&Palette::default())];
        for (bg, fg) in [
            (BLACK, WHITE),
            (WHITE, BLACK),
            ([0x28, 0x2c, 0x34], [0xab, 0xb2, 0xbf]),
            ([0x00, 0x2b, 0x36], [0x83, 0x94, 0x96]),
            ([0xfd, 0xf6, 0xe3], [0x65, 0x7b, 0x83]),
            ([0xfa, 0xfa, 0xfa], [0x38, 0x3a, 0x42]),
            ([0x60, 0x60, 0x60], [0x90, 0x90, 0x90]),
        ] {
            themes.push(with(bg, fg));
        }
        themes
    }

    #[test]
    fn text_is_readable_on_every_background() {
        for t in themes() {
            for on in [t.bg, t.sidebar, t.panel] {
                for color in [t.text, t.soft_text, t.mistake] {
                    assert!(contrast(color, on) >= TEXT, "{color:?} on {on:?}");
                }
                for mark in [t.waiting, t.done, t.failed] {
                    assert!(contrast(mark, on) >= MARK, "{mark:?} on {on:?}");
                }
            }
            assert!(contrast(t.key_ink, t.key) >= TEXT);
            assert!(contrast(t.amber_ink, t.amber) >= 7.0);
            assert!(contrast(t.amber_soft_ink, t.amber) >= TEXT);
        }
    }

    fn tints(theme: &Theme) -> Vec<&Tint> {
        std::iter::once(&theme.neutral).chain(&theme.projects).collect()
    }

    #[test]
    fn projects_and_other_places_stand_out_from_the_background() {
        for t in themes() {
            for tint in tints(&t) {
                for on in [t.bg, t.sidebar, t.panel] {
                    assert!(contrast(tint.color, on) >= TEXT, "{:?} on {on:?}", tint.color);
                }
                assert!(contrast(tint.ink, tint.color) >= TEXT, "{:?}", tint.color);
                assert!(contrast(tint.soft_ink, tint.color) >= TEXT);
                assert!(contrast(tint.pale_ink, tint.pale) >= TEXT);
                assert!(contrast(tint.text, t.bg) >= TEXT);
                assert!(contrast(tint.held_ink, tint.held) >= TEXT);
                assert!(contrast(tint.zone_ink, tint.zone) >= TEXT);
                assert_ne!(tint.zone, t.bg);
                // The frame of the selected pane, from those of the others.
                assert!(contrast(tint.color, t.line) >= MARK, "{:?} {:?}", tint.color, t.line);
            }
        }
    }

    #[test]
    fn a_color_that_shows_through_is_known_beforehand() {
        for c in 0..=255 {
            assert_eq!(from_linear(to_linear(c)), c);
        }
        assert_eq!(veiled([30, 26, 38], [143, 178, 238], 0.0), [30, 26, 38]);
        assert_eq!(veiled([30, 26, 38], [143, 178, 238], 1.0), [143, 178, 238]);
        assert_eq!(veiled(BLACK, WHITE, 0.5), [188; 3]);
    }

    /// Apart from each other, from the color of all other places and from amber,
    /// which always means waiting.
    #[test]
    fn project_colors_are_told_apart() {
        let apart = |a: Rgb, b: Rgb| {
            a.iter().zip(b).map(|(&a, b)| (a as f32 - b as f32).powi(2)).sum::<f32>().sqrt()
        };
        for bg in [[0x1e, 0x1a, 0x26], WHITE] {
            let t = with(bg, furthest(bg));
            let tints = tints(&t);
            for (i, a) in tints.iter().enumerate() {
                assert!(apart(a.color, t.waiting) > 50.0, "{:?}", a.color);
                for b in &tints[i + 1..] {
                    assert!(apart(a.color, b.color) > 35.0, "{:?} {:?}", a.color, b.color);
                }
            }
        }
    }
}
