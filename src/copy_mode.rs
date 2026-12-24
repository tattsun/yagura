//! Copy mode (`[` after the prefix): move around in what a pane shows and has
//! shown, search it, and select and copy text, all from the keyboard.
//!
//! As in tmux, it works on a copy of the screen and its history. So a program
//! that goes on writing, as an agent does all the time, neither moves what the
//! user looks at nor has to wait until they are done.
//!
//! That copy is a terminal of its own without a program. Its cursor, selection
//! and search are the ones alacritty_terminal has for its vi mode. Where a key
//! moves the cursor follows the vi keys of tmux 3.6 (`window-copy.c` and
//! `grid-reader.c`), in which it stays on the text.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::{Flags, LineLength};
use alacritty_terminal::term::search::{Match, RegexSearch};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vi_mode::ViMotion;
use winit::keyboard::{Key, NamedKey};

use crate::prefix::Press;
use crate::term::GridSize;

/// What ends a word, besides a space (tmux's `word-separators`).
const SEPARATORS: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^`{|}~";

/// What a key asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    Go(To),
    /// Start a selection at the cursor.
    Select,
    /// Copy what is selected, and leave.
    Copy,
    /// Ask what to search for. Right is down, towards what is newer.
    Search(Direction),
    /// The next match, in the direction of the search or `back`.
    Again { back: bool },
    Leave,
}

/// Where the cursor goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum To {
    Left,
    Right,
    Up,
    Down,
    HalfPageUp,
    HalfPageDown,
    PageUp,
    PageDown,
    NextWord,
    /// The start of this word, or of the one before.
    PreviousWord,
    LineStart,
    LineEnd,
    /// The start of the history.
    Top,
    Bottom,
}

impl Command {
    pub fn of(press: &Press) -> Option<Self> {
        use NamedKey::*;
        let mods = press.mods;
        if mods.super_key() || mods.alt_key() {
            return None;
        }
        if mods.control_key() {
            return Some(match press.typed()? {
                'u' => Self::Go(To::HalfPageUp),
                'd' => Self::Go(To::HalfPageDown),
                'c' => Self::Leave,
                _ => return None,
            });
        }
        Some(match &press.key {
            Key::Named(ArrowLeft) => Self::Go(To::Left),
            Key::Named(ArrowRight) => Self::Go(To::Right),
            Key::Named(ArrowUp) => Self::Go(To::Up),
            Key::Named(ArrowDown) => Self::Go(To::Down),
            Key::Named(PageUp) => Self::Go(To::PageUp),
            Key::Named(PageDown) => Self::Go(To::PageDown),
            Key::Named(Enter) => Self::Copy,
            Key::Named(Escape) => Self::Leave,
            _ => match press.typed()? {
                'h' => Self::Go(To::Left),
                'l' => Self::Go(To::Right),
                'k' => Self::Go(To::Up),
                'j' => Self::Go(To::Down),
                'w' => Self::Go(To::NextWord),
                'b' => Self::Go(To::PreviousWord),
                '0' => Self::Go(To::LineStart),
                '$' => Self::Go(To::LineEnd),
                'g' => Self::Go(To::Top),
                'G' => Self::Go(To::Bottom),
                ' ' | 'v' => Self::Select,
                'y' => Self::Copy,
                '/' => Self::Search(Direction::Right),
                '?' => Self::Search(Direction::Left),
                'n' => Self::Again { back: false },
                'N' => Self::Again { back: true },
                'q' => Self::Leave,
                _ => return None,
            },
        })
    }
}

pub struct CopyMode<T> {
    pub term: FairMutex<Term<T>>,
    /// The column that going up and down aims for. Lines that are shorter do
    /// not change it.
    column: usize,
    search: Option<(RegexSearch, Direction)>,
    /// The match the last search went to.
    pub found: Option<Match>,
}

impl<T: EventListener> CopyMode<T> {
    /// A copy of what `of` shows now. The cursor is where it is there.
    pub fn new<S>(of: &Term<S>, listener: T) -> Self {
        let size = GridSize { cols: of.columns(), rows: of.screen_lines() };
        let config =
            Config { semantic_escape_chars: format!(" \t{SEPARATORS}"), ..Config::default() };
        let mut term = Term::new(config, &size, listener);
        *term.grid_mut() = of.grid().clone();
        term.toggle_vi_mode();
        let column = term.vi_mode_cursor.point.column.0;
        Self { term: FairMutex::new(term), column, search: None, found: None }
    }

    /// How far it is scrolled up, and how far it can be.
    pub fn position(&self) -> String {
        let term = self.term.lock();
        format!("[{}/{}]", term.grid().display_offset(), term.history_size())
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let mut term = self.term.lock();
        if (term.columns(), term.screen_lines()) != (cols, rows) {
            term.resize(GridSize { cols, rows });
            // The lines are broken in other places now.
            self.found = None;
            self.column = term.vi_mode_cursor.point.column.0;
        }
    }

    pub fn go(&mut self, to: To) {
        let term = &mut *self.term.lock();
        let (top, bottom) = (term.topmost_line(), term.bottommost_line());
        let from = term.vi_mode_cursor.point;
        // The mouse may have put the cursor in another column.
        let left_at = Point::new(from.line, Column(self.column).min(end_of(term, from.line)));
        if term.expand_wide(left_at, Direction::Left).column != from.column {
            self.column = from.column.0;
        }
        let rows = term.screen_lines() as i32;
        let page = (rows - 2).max(1);
        let half = (rows / 2).max(1);
        // As many lines up as that; down if it is less than 0.
        let vertical = match to {
            To::Up => Some(1),
            To::Down => Some(-1),
            To::HalfPageUp => Some(half),
            To::HalfPageDown => Some(-half),
            To::PageUp => Some(page),
            To::PageDown => Some(-page),
            _ => None,
        };
        let point = match to {
            _ if let Some(up) = vertical => {
                if !matches!(to, To::Up | To::Down) {
                    term.scroll_display(Scroll::Delta(up));
                }
                let line = Line((from.line.0 - up).clamp(top.0, bottom.0));
                Point::new(line, Column(self.column).min(end_of(term, line)))
            }
            To::Left => {
                let from = term.expand_wide(from, Direction::Left);
                if from.column > 0 {
                    Point::new(from.line, from.column - 1)
                } else if from.line > top {
                    Point::new(from.line - 1i32, end_of(term, from.line - 1i32))
                } else {
                    from
                }
            }
            To::Right => {
                let end = term.expand_wide(from, Direction::Right);
                if end.column < end_of(term, end.line) {
                    Point::new(end.line, end.column + 1)
                } else if end.line < bottom {
                    Point::new(end.line + 1i32, Column(0))
                } else {
                    from
                }
            }
            To::LineStart => Point::new(term.line_search_left(from).line, Column(0)),
            To::LineEnd => {
                let line = term.line_search_right(from).line;
                Point::new(line, end_of(term, line))
            }
            To::Top => Point::new(top, Column(0)),
            To::Bottom => Point::new(bottom, end_of(term, bottom)),
            _ => word(term, from, to == To::NextWord),
        };
        let point = term.expand_wide(point, Direction::Left);
        term.vi_goto_point(point);
        match to {
            _ if vertical.is_some() => {}
            // As in vi: from here, up and down go to the end of every line.
            To::LineEnd => self.column = usize::MAX,
            _ => self.column = point.column.0,
        }
    }

    /// Select from here on. If there is a selection, it starts anew.
    pub fn select(&mut self) {
        let mut term = self.term.lock();
        let point = term.vi_mode_cursor.point;
        let mut selection = Selection::new(SelectionType::Simple, point, Side::Left);
        selection.include_all();
        term.selection = Some(selection);
    }

    /// Go to the next match of `regex`.
    pub fn search(&mut self, regex: RegexSearch, direction: Direction) {
        self.search = Some((regex, direction));
        self.search_again(false);
    }

    /// Around the end if there is no match before it.
    pub fn search_again(&mut self, back: bool) {
        let Some((regex, direction)) = &mut self.search else {
            return;
        };
        let direction = if back { direction.opposite() } else { *direction };
        let term = &mut *self.term.lock();
        let cursor = term.vi_mode_cursor.point;
        let origin = match direction {
            Direction::Left => cursor.sub(term, Boundary::None, 1),
            // Not inside the match that the cursor is on.
            Direction::Right => {
                let on = self.found.as_ref().filter(|found| *found.start() == cursor);
                on.map_or(cursor, |found| *found.end()).add(term, Boundary::None, 1)
            }
        };
        self.found = term.search_next(regex, origin, direction, Side::Left, None);
        if let Some(found) = &self.found {
            term.vi_goto_point(*found.start());
            self.column = found.start().column.0;
        }
    }
}

/// The last column with something in it.
fn end_of<T>(term: &Term<T>, line: Line) -> Column {
    Column(term.grid()[line].line_length().0.saturating_sub(1))
}

/// The start of the next word, or of this one or the one before. The cursor
/// stays where it is if there is none.
fn word<T: EventListener>(term: &mut Term<T>, from: Point, next: bool) -> Point {
    let separator = |term: &Term<T>, point: Point| {
        let cell = &term.grid()[point];
        SEPARATORS.contains(cell.c) && !cell.flags.contains(Flags::WIDE_CHAR_SPACER)
    };
    // Several separators in a row are one word, but for alacritty they are one
    // each. So go to the end of them first, on the way there or back.
    let to_edge = |term: &Term<T>, mut point: Point, next: bool| {
        while separator(term, point) {
            let beside = if next {
                point.add(term, Boundary::Grid, 1)
            } else {
                point.sub(term, Boundary::Grid, 1)
            };
            if beside == point || !separator(term, beside) {
                break;
            }
            point = beside;
        }
        point
    };
    let to = if next {
        term.vi_mode_cursor.point = to_edge(term, from, true);
        term.vi_motion(ViMotion::SemanticRight);
        term.vi_mode_cursor.point
    } else {
        term.vi_motion(ViMotion::SemanticLeft);
        to_edge(term, term.vi_mode_cursor.point, false)
    };
    let blank = matches!(term.grid()[to].c, ' ' | '\t')
        && !term.grid()[to].flags.contains(Flags::WIDE_CHAR_SPACER);
    if blank { from } else { to }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::vte::ansi::Processor;
    use winit::keyboard::ModifiersState;

    use super::*;

    fn write(term: &mut Term<VoidListener>, text: &str) {
        let text = text.replace('\n', "\r\n");
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new()
            .advance(term, text.as_bytes());
    }

    fn terminal(cols: usize, rows: usize, text: &str) -> Term<VoidListener> {
        let size = GridSize { cols, rows };
        let mut term = Term::new(Config::default(), &size, VoidListener);
        write(&mut term, text);
        term
    }

    fn copy_mode(cols: usize, rows: usize, text: &str) -> CopyMode<VoidListener> {
        CopyMode::new(&terminal(cols, rows, text), VoidListener)
    }

    impl CopyMode<VoidListener> {
        /// Line and column of the cursor. Lines before 0 are in the history.
        fn at(&self) -> (i32, usize) {
            let point = self.term.lock().vi_mode_cursor.point;
            (point.line.0, point.column.0)
        }

        fn keys(&mut self, keys: &str) -> (i32, usize) {
            for key in keys.chars() {
                let mut press = Press::of_text(&key.to_string());
                press.mods.set(ModifiersState::SHIFT, key.is_uppercase());
                match Command::of(&press) {
                    Some(Command::Go(to)) => self.go(to),
                    Some(Command::Select) => self.select(),
                    Some(Command::Again { back }) => self.search_again(back),
                    other => panic!("{key}: {other:?}"),
                }
            }
            self.at()
        }

        fn find(&mut self, regex: &str, direction: Direction) -> (i32, usize) {
            self.search(RegexSearch::new(regex).unwrap(), direction);
            self.at()
        }

        fn selected(&self) -> Option<String> {
            self.term.lock().selection_to_string()
        }
    }

    #[test]
    fn what_the_keys_do() {
        let of = |key: Key, mods: ModifiersState| {
            Command::of(&Press { plain: key.clone(), key, mods, ..Press::of_text("") })
        };
        let typed = |c: &str, mods| of(Key::Character(c.into()), mods);
        let (none, ctrl) = (ModifiersState::empty(), ModifiersState::CONTROL);
        assert_eq!(of(Key::Named(NamedKey::PageUp), none), Some(Command::Go(To::PageUp)));
        assert_eq!(of(Key::Named(NamedKey::Space), none), Some(Command::Select));
        assert_eq!(of(Key::Named(NamedKey::Enter), none), Some(Command::Copy));
        assert_eq!(of(Key::Named(NamedKey::Escape), none), Some(Command::Leave));
        assert_eq!(typed("G", ModifiersState::SHIFT), Some(Command::Go(To::Bottom)));
        assert_eq!(typed("/", none), Some(Command::Search(Direction::Right)));
        assert_eq!(typed("?", ModifiersState::SHIFT), Some(Command::Search(Direction::Left)));
        assert_eq!(typed("d", ctrl), Some(Command::Go(To::HalfPageDown)));
        // Those are nothing here, and must not get to the program either.
        assert_eq!(typed("a", none), None);
        assert_eq!(typed("h", ctrl), None);
        assert_eq!(typed("v", ModifiersState::SUPER), None);
    }

    #[test]
    fn the_cursor_stays_on_the_text() {
        let mut copy = copy_mode(20, 5, "a longer line\nab\n\nlast one");
        assert_eq!(copy.at(), (3, 8), "where the program has it");
        assert_eq!(copy.keys("k"), (2, 0));
        assert_eq!(copy.keys("k"), (1, 1));
        assert_eq!(copy.keys("k"), (0, 8), "back in its column");
        assert_eq!(copy.keys("$"), (0, 12));
        assert_eq!(copy.keys("$"), (0, 12));
        assert_eq!(copy.keys("jjj"), (3, 7), "the end of each line");
        assert_eq!(copy.keys("0"), (3, 0));
        assert_eq!(copy.keys("h"), (2, 0), "over the start of a line");
        assert_eq!(copy.keys("hh"), (1, 0));
        assert_eq!(copy.keys("ll"), (2, 0), "and over its end");
        assert_eq!(copy.keys("g"), (0, 0));
        assert_eq!(copy.keys("hk"), (0, 0));
        assert_eq!(copy.keys("G"), (4, 0));
        assert_eq!(copy.keys("lj"), (4, 0));
    }

    #[test]
    fn goes_on_from_where_the_mouse_puts_it() {
        let mut copy = copy_mode(20, 3, "one two three\none two three\none two three");
        assert_eq!(copy.keys("g$"), (0, 12));
        copy.term.lock().vi_mode_cursor.point = Point::new(Line(1), Column(4));
        assert_eq!(copy.keys("j"), (2, 4));
        assert_eq!(copy.keys("kk"), (0, 4));
    }

    #[test]
    fn wide_characters_are_one_step() {
        let mut copy = copy_mode(10, 3, "a日本b\n漢字");
        assert_eq!(copy.keys("g"), (0, 0));
        assert_eq!(copy.keys("l"), (0, 1));
        assert_eq!(copy.keys("l"), (0, 3));
        assert_eq!(copy.keys("l"), (0, 5));
        assert_eq!(copy.keys("h"), (0, 3));
        assert_eq!(copy.keys("j"), (1, 2));
        assert_eq!(copy.keys("0$"), (1, 2));
        assert_eq!(copy.keys(" h"), (1, 0));
        assert_eq!(copy.selected().as_deref(), Some("漢字"));
    }

    #[test]
    fn words_end_where_they_do_in_tmux() {
        let mut copy = copy_mode(40, 4, "cd /home/me && ls --all 日本 x\n\n  end");
        copy.keys("g");
        let mut stops = Vec::new();
        for _ in 0..12 {
            stops.push(copy.keys("w"));
        }
        let line = |columns: &[usize]| columns.iter().map(|&c| (0, c)).collect::<Vec<_>>();
        let mut wanted = line(&[3, 4, 8, 9, 12, 15, 18, 20, 24, 29]);
        wanted.extend([(2, 2), (2, 2)]);
        assert_eq!(stops, wanted);
        let mut back = Vec::new();
        for _ in 0..12 {
            back.push(copy.keys("b"));
        }
        wanted.truncate(10);
        wanted.reverse();
        wanted.extend([(0, 0), (0, 0)]);
        assert_eq!(back, wanted);
    }

    #[test]
    fn a_line_that_is_broken_is_one_line() {
        let mut copy = copy_mode(5, 4, "0123456789ab\nx");
        assert_eq!(copy.keys("gjl"), (1, 1));
        assert_eq!(copy.keys("$"), (2, 1));
        assert_eq!(copy.keys("0"), (0, 0));
        copy.keys(" $");
        assert_eq!(copy.selected().as_deref(), Some("0123456789ab"));
    }

    #[test]
    fn pages_scroll() {
        let lines: Vec<String> = (0..100).map(|i| format!("line {i}")).collect();
        let mut copy = copy_mode(20, 10, &lines.join("\n"));
        assert_eq!(copy.position(), "[0/90]");
        assert_eq!(copy.at(), (9, 7));
        copy.go(To::HalfPageUp);
        assert_eq!((copy.at(), copy.position()), ((4, 6), "[5/90]".into()));
        copy.go(To::PageUp);
        assert_eq!((copy.at(), copy.position()), ((-4, 6), "[13/90]".into()));
        copy.go(To::PageDown);
        copy.go(To::HalfPageDown);
        assert_eq!((copy.at(), copy.position()), ((9, 6), "[0/90]".into()));
        assert_eq!(copy.keys("g"), (-90, 0));
        assert_eq!(copy.position(), "[90/90]");
        copy.go(To::PageUp);
        assert_eq!(copy.at(), (-90, 0));
        assert_eq!(copy.keys(&"j".repeat(9)), (-81, 0));
        assert_eq!(copy.position(), "[90/90]");
        copy.keys("j");
        assert_eq!(copy.position(), "[89/90]", "only as far as it takes");
        copy.keys("G");
        assert_eq!((copy.at(), copy.position()), ((9, 6), "[0/90]".into()));
    }

    #[test]
    fn a_selection_follows_the_cursor() {
        let mut copy = copy_mode(20, 4, "one two\nthree four\nfive");
        assert_eq!(copy.selected(), None);
        copy.keys("gw ");
        assert_eq!(copy.selected().as_deref(), Some("t"));
        copy.keys("ll");
        assert_eq!(copy.selected().as_deref(), Some("two"));
        copy.keys("0");
        assert_eq!(copy.selected().as_deref(), Some("one t"), "to the other side");
        copy.keys("jw");
        assert_eq!(copy.selected().as_deref(), Some("two\nthree f"));
        copy.keys("vb");
        assert_eq!(copy.selected().as_deref(), Some("three f"), "starts anew");
    }

    #[test]
    fn searches_both_ways_and_around_the_ends() {
        use Direction::{Left, Right};
        let mut copy = copy_mode(20, 3, "Error a error\nb\nerror c\nd\ne");
        assert_eq!(copy.keys("g"), (-2, 0));
        assert_eq!(copy.find("error", Right), (-2, 8), "not the one it is on");
        assert_eq!(copy.keys("n"), (0, 0));
        assert_eq!(copy.keys("n"), (-2, 0));
        assert_eq!(copy.keys("N"), (0, 0));
        assert_eq!(copy.keys("N"), (-2, 8));
        assert_eq!(copy.find("error", Left), (-2, 0));
        assert_eq!(copy.keys("n"), (0, 0));
        assert_eq!(copy.keys("N"), (-2, 0));
        // A capital letter only finds that.
        assert_eq!(copy.find("Error", Right), (-2, 0));
        assert_eq!(copy.keys("G"), (2, 0));
        assert_eq!(copy.find("nothing", Right), (2, 0));
        assert!(copy.found.is_none());
        // What is selected reaches to the match.
        copy.keys("g ");
        copy.find("a", Right);
        assert_eq!(copy.selected().as_deref(), Some("Error a"));
    }

    #[test]
    fn what_the_program_writes_changes_nothing() {
        let mut term = terminal(20, 3, "one\ntwo\nthree\nfour");
        let mut copy = CopyMode::new(&term, VoidListener);
        copy.keys("gvj$");
        write(&mut term, "\x1b[2J\x1b[3J\x1b[Hnew\nnew\nnew\nnew\nnew");
        assert_eq!(copy.selected().as_deref(), Some("one\ntwo"));
        assert_eq!(copy.position(), "[1/1]");
    }

    #[test]
    fn starts_where_the_user_has_scrolled_to() {
        let mut term = terminal(20, 3, "1\n2\n3\n4\n5\n6\n7");
        term.scroll_display(Scroll::Delta(3));
        let copy = CopyMode::new(&term, VoidListener);
        assert_eq!(copy.position(), "[3/4]");
        assert_eq!(copy.at(), (-3, 0));
    }

    #[test]
    fn a_new_size_keeps_the_text() {
        let mut copy = copy_mode(10, 4, "0123456789ab\nerror");
        copy.find("error", Direction::Left);
        copy.resize(5, 2);
        assert!(copy.found.is_none());
        copy.keys("g $");
        assert_eq!(copy.selected().as_deref(), Some("0123456789ab"));
        copy.resize(40, 10);
        assert_eq!(copy.keys("n"), (1, 0));
    }

    #[test]
    fn an_empty_screen_is_no_trouble() {
        for (cols, rows) in [(1, 1), (2, 1), (10, 3)] {
            let mut copy = copy_mode(cols, rows, "");
            assert_eq!(copy.keys("hjklwb0$gG"), (rows as i32 - 1, 0));
            for to in [To::PageUp, To::PageDown, To::HalfPageUp, To::HalfPageDown] {
                copy.go(to);
            }
            copy.find("x", Direction::Right);
            copy.keys(" h");
            assert_eq!(copy.selected().unwrap_or_default().trim(), "");
        }
    }
}
