//! Finds a font for `monospace` on Linux. macOS and Windows always have the one that is
//! the default there. On Linux, `monospace` stands for whatever the system prefers, and
//! no font is called that. Without this, the text would come out in the first font there
//! is for missing letters, and that one is not monospaced: the characters do not line up.
//!
//! The settings of the system (fontconfig) are not asked. What reads the fonts for us
//! only takes the first name out of them, whether that font is installed or not.
//! `fc-match` knows better, but it is a program of its own, which may be missing.

use cosmic_text::fontdb::{Database, FaceInfo, ID};
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Wrap};

/// What the settings file and other programs call it.
const NAME: &str = "monospace";

/// Fonts that distributions come with, the best ones first. The last ones are for a
/// system with nothing else.
const KNOWN: [&str; 9] = [
    "DejaVu Sans Mono",
    "Noto Sans Mono",
    "Liberation Mono",
    "Adwaita Mono",
    "Ubuntu Sans Mono",
    "Ubuntu Mono",
    "Cousine",
    "FreeMono",
    "Noto Sans Mono CJK JP",
];

/// The font to use if the settings say `family`. None if that is the one: it is the name
/// of a font, or there is nothing better.
pub fn instead_of(family: &str, fonts: &mut FontSystem) -> Option<String> {
    if !family.eq_ignore_ascii_case(NAME) || is_installed(family, fonts.db()) {
        return None;
    }
    candidates(fonts.db()).into_iter().find(|name| lines_up(name, fonts))
}

/// For the log: the font that letters really come out in if `family` is asked for. With
/// one that is not installed, that is another one, which may not be monospaced.
pub fn describe(family: &str, fonts: &mut FontSystem) -> String {
    let Some(letters) = letters(family, fonts) else { return "none".into() };
    let Some(face) = fonts.db().face(letters[0].0) else { return "none".into() };
    let name = face.families.first().map_or("without a name", |(name, _)| name);
    if is_called(family, face) {
        name.into()
    } else {
        format!("{name}, because {family} is not installed")
    }
}

/// A font can have several names, for different languages.
fn is_called(name: &str, face: &FaceInfo) -> bool {
    face.families.iter().any(|(family, _)| family == name)
}

fn is_installed(name: &str, fonts: &Database) -> bool {
    fonts.faces().any(|face| is_called(name, face))
}

/// The known ones, then all others that say they are monospaced.
fn candidates(fonts: &Database) -> Vec<String> {
    let known = KNOWN.into_iter().filter(|name| is_installed(name, fonts));
    let mut names: Vec<String> = known.map(String::from).collect();
    let others = fonts.faces().filter(|face| face.monospaced);
    let mut others: Vec<&String> =
        others.filter_map(|face| Some(&face.families.first()?.0)).collect();
    // They come in the order of the files on the disk, which is a different one on every
    // computer.
    others.sort();
    others.dedup();
    names.extend(others.into_iter().filter(|name| !KNOWN.contains(&name.as_str())).cloned());
    names
}

/// Whether it has letters, all of the same width. Fonts with nothing but emoji say that
/// they are monospaced too.
fn lines_up(name: &str, fonts: &mut FontSystem) -> bool {
    let Some([(i, i_width), (m, m_width)]) = letters(name, fonts) else { return false };
    let from_it = |id| fonts.db().face(id).is_some_and(|face| is_called(name, face));
    from_it(i) && from_it(m) && (i_width - m_width).abs() < 0.01
}

/// The fonts that `i` and `M` come out in, and their widths.
fn letters(family: &str, fonts: &mut FontSystem) -> Option<[(ID, f32); 2]> {
    let mut line = Buffer::new(fonts, Metrics::new(16.0, 16.0));
    line.set_wrap(Wrap::None);
    line.set_size(None, None);
    let attrs = Attrs::new().family(Family::Name(family));
    line.set_text("iM", &attrs, Shaping::Advanced, None);
    line.shape_until_scroll(fonts, false);
    let run = line.layout_runs().next()?;
    let [i, m] = run.glyphs else { return None };
    Some([(i.font_id, i.w), (m.font_id, m.w)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::fontdb::{Language, Source, Stretch, Style, Weight};
    use std::sync::Arc;

    /// Fonts with these names that have no letters in them.
    fn fonts(names: &[(&str, bool)]) -> Database {
        let mut fonts = Database::new();
        for (name, monospaced) in names {
            fonts.push_face_info(FaceInfo {
                id: ID::dummy(),
                source: Source::Binary(Arc::new([])),
                index: 0,
                families: vec![(name.to_string(), Language::English_UnitedStates)],
                post_script_name: name.replace(' ', ""),
                style: Style::Normal,
                weight: Weight::NORMAL,
                stretch: Stretch::Normal,
                monospaced: *monospaced,
            });
        }
        fonts
    }

    #[test]
    fn known_fonts_come_first_and_then_any_that_are_monospaced() {
        let installed = fonts(&[
            ("Some Sans", false),
            ("Some Mono", true),
            // Whatever the file says about it.
            ("Liberation Mono", false),
            ("Another Mono", true),
            ("DejaVu Sans Mono", true),
            ("Some Mono", true),
        ]);
        let expected = ["DejaVu Sans Mono", "Liberation Mono", "Another Mono", "Some Mono"];
        assert_eq!(candidates(&installed), expected);
        assert!(candidates(&fonts(&[("Some Sans", false)])).is_empty());
    }

    #[test]
    fn a_font_that_was_asked_for_stays() {
        let with = |names| FontSystem::new_with_locale_and_db("en".into(), fonts(names));
        let mut system = with(&[("DejaVu Sans Mono", true), ("monospace", true)]);
        for family in ["monospace", "DejaVu Sans Mono", "Some Mono"] {
            assert_eq!(instead_of(family, &mut system), None);
        }
    }

    /// With the fonts of this computer, whatever they are.
    #[test]
    fn the_letters_of_the_font_line_up() {
        let mut system = FontSystem::new();
        let Some(name) = instead_of("Monospace", &mut system) else { return };
        assert!(is_installed(&name, system.db()));
        assert!(lines_up(&name, &mut system), "{name}");
        assert_eq!(describe(&name, &mut system), name);
        assert!(!lines_up("Not Installed", &mut system));
        let other = describe("Not Installed", &mut system);
        assert!(other.ends_with(", because Not Installed is not installed"), "{other}");
    }
}
