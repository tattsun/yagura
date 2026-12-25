//! Links in a terminal: addresses that a program has written out, and those that it has
//! put behind other text (OSC 8). With Cmd held, or Ctrl on Windows and Linux, the one
//! under the mouse has a line under it, and a click opens it. Everything else about the
//! mouse stays as it is: without the key, or next to a link, a click is for selecting
//! text and for the program, as always.
//!
//! What an OSC 8 link says and where it goes are two things (`https://example.com` can
//! lead anywhere), so its address is shown next to it, always with the host in it. Which
//! addresses are opened at all is up to `browser`.
//!
//! An address in the text only has the characters of ASCII that addresses have. So it
//! ends where Japanese goes on right after it, without a space: `https://example.com/を`.
//! A line that was too long for the pane is put together again. What a program has broken
//! into lines on its own is not, because nobody can tell that from two lines.

use std::ops::Range;

use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, point_to_viewport, viewport_to_point};
use winit::keyboard::ModifiersState;
use winit::window::CursorIcon;

use super::WinState;
use crate::browser::{self, Address};
use crate::canvas::{Canvas, Cut, Font};
use crate::gfx::{CellDraw, Underline};
use crate::pane::Rect;
use crate::shortcuts::Os;
use crate::theme::Theme;

/// What belongs to the sentence around an address if it comes last. So does the `%` that
/// zsh shows after output without a line break.
const NOT_AT_THE_END: &str = ".,;:!?'*%";

/// Cells next to each other in a row of the screen, from the first to the last one.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Part {
    row: usize,
    first: usize,
    last: usize,
}

/// A link on the screen.
#[derive(Clone, PartialEq, Debug)]
struct Found {
    address: Address,
    /// The text does not say where it goes.
    behind_text: bool,
    /// Where it is, from the top to the bottom. What is scrolled out of view is missing.
    parts: Vec<Part>,
}

#[derive(Clone, PartialEq, Debug)]
struct Link {
    pane: u64,
    /// Where the text of the pane is.
    text: Rect,
    found: Found,
}

/// What the window knows about links.
#[derive(Default)]
pub struct Links {
    /// The mouse is in the window.
    pub mouse_inside: bool,
    /// The one that a click would open. It is underlined.
    hovered: Option<Link>,
    /// The button went down on it, and has not come up yet.
    pressed: Option<Link>,
}

impl Links {
    pub fn is_hovered(&self) -> bool {
        self.hovered.is_some()
    }

    /// The button may never come up, or it went down on something else.
    pub fn forget_press(&mut self) {
        self.pressed = None;
    }

    /// The lines under what is hovered, if that is in this pane. They have the color of
    /// the text, which is known to stand out from what is behind it.
    pub fn underlines(&self, pane: u64, cells: &[CellDraw]) -> Vec<Underline> {
        let Some(link) = self.hovered.as_ref().filter(|link| link.pane == pane) else {
            return Vec::new();
        };
        link.found.parts.iter().flat_map(|part| underline(part, cells)).collect()
    }

    /// Where the hovered one goes, if its text does not say so.
    pub fn destination(&self, cell: (f32, f32)) -> Option<Destination> {
        let Link { text, found, .. } = self.hovered.as_ref()?;
        // `https://example.com@example.net` looks like something else, too.
        if !found.behind_text && !found.address.has_user() {
            return None;
        }
        let (first, last) = (found.parts.first()?, found.parts.last()?);
        let top = |row: usize| text.y + row as f32 * cell.1;
        Some(Destination {
            // More than there is ever room for is only a lot to lay out.
            parts: found.address.parts().map(|part| part.chars().take(512).collect()),
            left: text.x + first.first as f32 * cell.0,
            above: top(first.row),
            below: top(last.row + 1),
        })
    }
}

/// `cells` are in the order of the screen, without those that are blank.
fn underline(part: &Part, cells: &[CellDraw]) -> Vec<Underline> {
    let from = cells.partition_point(|cell| (cell.row, cell.col) < (part.row, part.first));
    let to = cells.partition_point(|cell| (cell.row, cell.col) <= (part.row, part.last));
    let mut lines: Vec<Underline> = Vec::new();
    for cell in cells[from..to].iter().filter(|cell| cell.ch != ' ') {
        match lines.last_mut() {
            Some(line) if line.color == cell.fg => {}
            Some(line) => {
                line.count = cell.col - line.col;
                lines.push(Underline { col: cell.col, row: part.row, count: 0, color: cell.fg });
            }
            None => {
                lines.push(Underline { col: part.first, row: part.row, count: 0, color: cell.fg });
            }
        }
    }
    if let Some(line) = lines.last_mut() {
        line.count = part.last + 1 - line.col;
    }
    lines
}

/// Whether the keys that go with a click on a link are held. Alt is not one of them:
/// AltGr counts as Ctrl and Alt.
fn is_held(mods: ModifiersState, os: Os) -> bool {
    let held = if os == Os::Mac { mods.super_key() } else { mods.control_key() };
    held && !mods.alt_key()
}

/// The link in a cell of the screen.
fn link_at<T>(term: &Term<T>, column: usize, row: usize) -> Option<Found> {
    let grid = term.grid();
    if column >= grid.columns() || row >= grid.screen_lines() {
        return None;
    }
    let at = viewport_to_point(grid.display_offset(), Point::new(row, Column(column)));
    if grid[at].flags.contains(Flags::HIDDEN) {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(link) = grid[at].hyperlink() {
        let address = Address::new(link.uri())?;
        // All that a program gives the same `id` is one link, even if there is something
        // in between. Without one, each has its own.
        let cells = (0..grid.screen_lines())
            .flat_map(|row| (0..grid.columns()).map(move |column| Point::new(row, Column(column))));
        for cell in cells {
            let point = viewport_to_point(grid.display_offset(), cell);
            if grid[point].extra.is_some() && grid[point].hyperlink().as_ref() == Some(&link) {
                add(&mut parts, cell);
            }
        }
        return Some(Found { address, behind_text: true, parts });
    }
    let (start, text, at) = text_around(grid, at)?;
    let place = address_at(&text, at)?;
    let address = Address::new(&text[place.clone()])?;
    // Of a line that goes on in the next row, every row is full.
    for i in place {
        let i = start.column.0 + i;
        let columns = grid.columns();
        let point = Point::new(start.line + i / columns, Column(i % columns));
        if let Some(cell) = point_to_viewport(grid.display_offset(), point)
            && cell.line < grid.screen_lines()
        {
            add(&mut parts, cell);
        }
    }
    Some(Found { address, behind_text: false, parts })
}

fn add(parts: &mut Vec<Part>, cell: Point<usize>) {
    let (row, column) = (cell.line, cell.column.0);
    match parts.last_mut() {
        Some(part) if part.row == row && part.last + 1 == column => part.last = column,
        _ => parts.push(Part { row, first: column, last: column }),
    }
}

/// What this cell can add to an address in the text. Nothing if it belongs to an OSC 8
/// link, or cannot be seen.
fn character(cell: &Cell) -> Option<char> {
    let elsewhere = cell.flags.contains(Flags::HIDDEN)
        || cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        || cell.extra.is_some() && cell.hyperlink().is_some();
    Some(cell.c).filter(|&c| !elsewhere && browser::is_plain(c))
}

/// Something without a width follows this character: a mark on it, or what cannot be seen
/// at all. The screen does not show it, and it is no part of an address, so that ends.
fn is_marked(cell: &Cell) -> bool {
    cell.zerowidth().is_some_and(|marks| !marks.is_empty())
}

/// The characters of addresses around a cell without anything else in between, where
/// they start, and which of them is in the cell. They are all ASCII. Only as many as an
/// address can have are looked at, however long the line is.
fn text_around(grid: &Grid<Cell>, at: Point) -> Option<(Point, String, usize)> {
    let goes_on = |line: Line| grid[line][grid.last_column()].flags.contains(Flags::WRAPLINE);
    let before = |point: Point| {
        if point.column > 0 {
            Some(Point::new(point.line, point.column - 1))
        } else if point.line > grid.topmost_line() && goes_on(point.line - 1i32) {
            Some(Point::new(point.line - 1i32, grid.last_column()))
        } else {
            None
        }
    };
    let after = |point: Point| {
        if point.column < grid.last_column() {
            Some(Point::new(point.line, point.column + 1))
        } else if point.line < grid.bottommost_line() && goes_on(point.line) {
            Some(Point::new(point.line + 1i32, Column(0)))
        } else {
            None
        }
    };
    character(&grid[at])?;
    let (mut start, mut index) = (at, 0);
    while let Some(point) = before(start).filter(|_| index < browser::MAX) {
        if is_marked(&grid[point]) || character(&grid[point]).is_none() {
            break;
        }
        (start, index) = (point, index + 1);
    }
    let mut text = String::new();
    let mut next = Some(start);
    // One more than an address can have, so that one that goes on there is none.
    while let Some(point) = next.filter(|_| text.len() <= index + browser::MAX) {
        let Some(c) = character(&grid[point]) else { break };
        text.push(c);
        next = after(point).filter(|_| !is_marked(&grid[point]));
    }
    Some((start, text, index))
}

/// The address in `text` that has the character `at` in it. `text` is ASCII without
/// spaces. This goes through it once, and never back, however many addresses there seem
/// to be in it.
fn address_at(text: &str, at: usize) -> Option<Range<usize>> {
    let bytes = text.as_bytes();
    let partners = partners(bytes);
    let mut from = 0;
    while from <= at {
        // `git+https://` is fine, but `xhttps://` is something else.
        let in_word = from > 0 && bytes[from - 1].is_ascii_alphanumeric();
        let Some(scheme) = browser::scheme_of(&bytes[from..]).filter(|_| !in_word) else {
            from += 1;
            continue;
        };
        let quoted = from > 0 && bytes[from - 1] == b'\'';
        let mut end = from + scheme.len();
        while end < bytes.len() {
            let ends = match bytes[end] {
                b'\'' => quoted,
                b'(' | b'[' => partners[end].is_none(),
                // Wikipedia has addresses with brackets in them. But if one was opened
                // before the address, it is closed after it.
                b')' | b']' => partners[end].is_none_or(|partner| partner < from),
                b',' | b';' => browser::scheme_of(&bytes[end + 1..]).is_some(),
                _ => false,
            };
            if ends {
                break;
            }
            end += 1;
        }
        let address = text[from..end].trim_end_matches(|c| NOT_AT_THE_END.contains(c));
        if at < end {
            return (at < from + address.len()).then(|| from..from + address.len());
        }
        from = end;
    }
    None
}

/// For each bracket, where the one is that it belongs to.
fn partners(text: &[u8]) -> Vec<Option<usize>> {
    let mut partners = vec![None; text.len()];
    let mut open = Vec::new();
    for (i, c) in text.iter().enumerate() {
        let opening = match c {
            b'(' | b'[' => {
                open.push(i);
                continue;
            }
            b')' => b'(',
            b']' => b'[',
            _ => continue,
        };
        if let Some(partner) = open.pop_if(|partner| text[*partner] == opening) {
            partners[i] = Some(partner);
            partners[partner] = Some(i);
        }
    }
    partners
}

impl WinState {
    /// The link that a click would open now.
    fn find_link(&self) -> Option<Link> {
        // This comes first: it is all that happens as long as nobody holds the key.
        if !is_held(self.modifiers, Os::HERE) || !self.links.mouse_inside {
            return None;
        }
        let open = self.pending_close.is_some() || self.switcher.is_some() || self.key_list.is_some();
        let moving = self.dragging
            || self.resizing_sidebar
            || self.resizing_split.is_some()
            || self.mouse_capture.is_some()
            || self.holding();
        let (x, y) = self.mouse_pos;
        let elsewhere = self.picture.hit(x, y).is_some()
            || self.on_sidebar_edge(x)
            || self.divider_at(x, y).is_some();
        if open || moving || elsewhere {
            return None;
        }
        let (pane, text) = self.pane_at(x, y)?;
        let (column, row) = self.cell_under_mouse(text)?;
        let term = self.tabs[self.active].pane(pane)?.shown().lock();
        Some(Link { pane, text, found: link_at(&term, column, row)? })
    }

    /// Column and row. Unlike `cell_in`, only if there is one, and not the nearest.
    fn cell_under_mouse(&self, text: Rect) -> Option<(usize, usize)> {
        let (x, y) = self.mouse_pos;
        let column = (x - text.x as f64) / self.gfx.cell_w as f64;
        let row = (y - text.y as f64) / self.gfx.cell_h as f64;
        text.contains(x, y).then_some((column as usize, row as usize))
    }

    /// The mouse, the keys or what is on the screen may have changed.
    pub fn look_for_link(&mut self) {
        let link = self.find_link();
        if link == self.links.hovered {
            return;
        }
        self.set_cursor(if link.is_some() { CursorIcon::Pointer } else { CursorIcon::Default });
        self.links.hovered = link;
        self.window.request_redraw();
    }

    /// The button goes down. Returns whether that is on a link, and so not for anything
    /// else.
    pub fn press_link(&mut self) -> bool {
        let Some(shown) = self.links.hovered.clone() else { return false };
        // A program can write at any time. What it puts under the mouse just before a
        // click is not what the user wanted to open.
        self.look_for_link();
        let now = self.links.hovered.clone();
        self.links.pressed = now.filter(|now| now.found.address == shown.found.address);
        true
    }

    /// The button comes up. Whoever has changed their mind has moved the mouse away. The
    /// text may have moved as well, which does not matter any more.
    pub fn release_link(&mut self) {
        let Some(Link { text, found, .. }) = self.links.pressed.take() else { return };
        let there = self.cell_under_mouse(text).is_some_and(|(column, row)| {
            found.parts.iter().any(|p| p.row == row && (p.first..=p.last).contains(&column))
        });
        if there {
            found.address.open();
        }
    }
}

/// Says where a link goes, next to it.
#[derive(Clone, PartialEq, Debug)]
pub struct Destination {
    /// See [`Address::parts`]. They are all ASCII.
    parts: [String; 3],
    /// Where the link begins, and what is free above and below it.
    left: f32,
    above: f32,
    below: f32,
}

impl Destination {
    /// In `area`, and above the link if there is room, where the mouse does not cover it.
    /// It takes no clicks.
    pub fn draw(&self, area: Rect, theme: &Theme, c: &mut Canvas) {
        let (edge, gap) = (c.px(6.0), c.px(4.0));
        let padding = c.px(9.0);
        let h = c.px(25.0);
        let room = (area.w - 2.0 * (edge + padding)).min(c.px(720.0)).max(0.0);
        let labels = self.fit(room, c);
        let w = labels.iter().map(|(_, _, w, _)| w).sum::<f32>() + 2.0 * padding;
        let right = (area.x + area.w - edge - w).max(area.x);
        let above = self.above - gap - h;
        let below = (self.below + gap).min(area.y + area.h - h);
        let rect = Rect {
            x: self.left.min(right).max(area.x).round(),
            y: if above >= area.y { above } else { below }.round(),
            w: w.round(),
            h,
        };
        c.glow(rect, [0; 3], 0.35, c.px(12.0));
        c.round(rect, theme.panel, c.px(6.0));
        c.frame(rect, theme.line, c.m.thin(), c.px(6.0));
        let (mut x, middle) = (rect.x + padding, rect.y + h / 2.0);
        for (text, font, w, cut) in labels {
            let color = if font.bold { theme.text } else { theme.soft_text };
            c.text_cut(text, font, color, x, middle, w + 1.0, cut);
            x += w;
        }
    }

    /// What there is room for, each with how wide it is. The host stays whole for as long
    /// as possible, and then its end does, which says whose it is: anybody can have an
    /// `example.com.` in front of their own name.
    fn fit(&self, room: f32, c: &mut Canvas) -> Vec<(&str, Font, f32, Cut)> {
        let fonts = [Font::SMALL, Font::SMALL_BOLD, Font::SMALL];
        let mut labels: Vec<_> = self
            .parts
            .iter()
            .zip(fonts)
            .map(|(part, font)| (part.as_str(), font, c.width(part, font), Cut::End))
            .collect();
        let (scheme, owner, rest) = (labels[0].2, labels[1].2, labels[2].2);
        // At least a character, and that there is more.
        let least = rest.min(3.0 * c.m.cell.0);
        if scheme + owner + least <= room {
            labels[2].2 = rest.min(room - scheme - owner);
            return labels;
        }
        let owner = (labels[1].0, labels[1].1, owner.min(room), Cut::Start);
        vec![owner]
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::grid::Scroll;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    use super::*;
    use crate::canvas::Measure;
    use crate::canvas::tests::{Monospace, metrics};
    use crate::color::{Palette, Rgb};
    use crate::term::GridSize;

    /// The addresses in a text, found from each of its characters.
    fn all_in(text: &str) -> Vec<&str> {
        let mut found: Vec<&str> = Vec::new();
        let mut covered = vec![false; text.len()];
        for at in 0..text.len() {
            if let Some(place) = address_at(text, at) {
                assert!(place.contains(&at));
                if !covered[at] {
                    covered[place.clone()].fill(true);
                    found.push(&text[place]);
                }
            } else {
                assert!(!covered[at], "all of an address leads to it: {text}");
            }
        }
        found
    }

    #[test]
    fn a_sentence_does_not_belong_to_the_address_in_it() {
        for (text, address) in [
            ("https://example.com", "https://example.com"),
            ("https://example.com/.", "https://example.com/"),
            ("https://example.com/a,", "https://example.com/a"),
            ("https://example.com/a...", "https://example.com/a"),
            ("https://example.com/a?!", "https://example.com/a"),
            ("https://example.com/a?b=c.d,e;f:g!h", "https://example.com/a?b=c.d,e;f:g!h"),
            ("https://example.com:", "https://example.com"),
            ("https://example.com:80:", "https://example.com:80"),
            ("**https://example.com/**", "https://example.com/"),
            ("https://example.com/a%", "https://example.com/a"),
            ("https://example.com/%41", "https://example.com/%41"),
            ("HTTPS://EXAMPLE.COM/", "HTTPS://EXAMPLE.COM/"),
            ("mailto:me@example.com.", "mailto:me@example.com"),
            ("git+https://example.com/app@v1", "https://example.com/app@v1"),
            ("url=https://example.com/?a=", "https://example.com/?a="),
        ] {
            assert_eq!(all_in(text), [address], "{text}");
        }
    }

    #[test]
    fn brackets_and_quotes_are_in_it_as_pairs() {
        for (text, address) in [
            ("(https://example.com)", "https://example.com"),
            ("(https://example.com/a).", "https://example.com/a"),
            ("(https://example.com/a.)", "https://example.com/a"),
            ("https://example.com/wiki/Tower_(castle)", "https://example.com/wiki/Tower_(castle)"),
            ("(https://example.com/wiki/Tower_(castle))", "https://example.com/wiki/Tower_(castle)"),
            ("(https://example.com/wiki/Tower_(castle),", "https://example.com/wiki/Tower_(castle)"),
            ("[Tower](https://example.com/a_(b)_c)", "https://example.com/a_(b)_c"),
            ("[https://example.com/a]", "https://example.com/a"),
            ("https://example.com/?a[]=1&b[(0)]=2]", "https://example.com/?a[]=1&b[(0)]=2"),
            ("https://example.com/a(see", "https://example.com/a"),
            ("https://example.com/a(", "https://example.com/a"),
            ("https://example.com/a)b", "https://example.com/a"),
            ("http://[::1]:80/).", "http://[::1]:80/"),
            ("'https://example.com/a'", "https://example.com/a"),
            ("'https://example.com/a'+'b'", "https://example.com/a"),
            ("https://example.com/it's", "https://example.com/it's"),
        ] {
            assert_eq!(all_in(text), [address], "{text}");
        }
    }

    #[test]
    fn several_in_a_row_are_told_apart() {
        let two = ["https://example.com/a", "http://example.net/b"];
        assert_eq!(all_in("https://example.com/a,http://example.net/b"), two);
        assert_eq!(all_in("[https://example.com/a];(http://example.net/b)"), two);
        // One that has another one in it.
        let one = "https://example.com/web/https://example.net/";
        assert_eq!(all_in(one), [one]);
        for none in ["https:/example.com", "xhttps://example.com", "example.com", "me@example.com"] {
            assert_eq!(all_in(none), [""; 0], "{none}");
        }
    }

    /// Every character of the line can be under the mouse, and each time, the whole line
    /// must be looked at only once.
    #[test]
    fn the_time_does_not_grow_faster_than_the_line() {
        let hard = [
            "https://", "https://a(", "https://a[(", "https://a)", "https://*/", "((((", "a,https://b,",
            "http", "https://a'", "'https://a", "mailto:", "....", "https://a.", "h", "https://a(])",
        ];
        // Long ones first: if they took the square of the time, this would never end.
        for text in hard {
            let long = text.repeat(400_000 / text.len());
            let _ = address_at(&long, long.len() - 1);
        }
        for text in hard {
            let text = text.repeat(20);
            for at in 0..text.len() {
                let found = address_at(&text, at);
                assert!(found.is_none_or(|place| place.contains(&at)), "{text}");
            }
        }
    }

    fn terminal(cols: usize, rows: usize, text: &str) -> Term<VoidListener> {
        let size = GridSize { cols, rows };
        let mut term = Term::new(Config::default(), &size, VoidListener);
        write(&mut term, text);
        term
    }

    fn write(term: &mut Term<VoidListener>, text: &str) {
        let text = text.replace('\n', "\r\n");
        Processor::<StdSyncHandler>::new().advance(term, text.as_bytes());
    }

    /// Row, first and last column.
    type Cells = (usize, usize, usize);

    /// Every link on the screen: its address, and its cells.
    fn links(term: &Term<VoidListener>) -> Vec<(String, Vec<Cells>)> {
        let mut links = Vec::new();
        for row in 0..term.screen_lines() {
            for column in 0..term.columns() {
                let Some(Found { address, behind_text, parts }) = link_at(term, column, row) else {
                    continue;
                };
                let parts: Vec<_> = parts.iter().map(|p| (p.row, p.first, p.last)).collect();
                let has = |p: &Cells| p.0 == row && p.1 <= column && column <= p.2;
                assert!(parts.iter().any(has), "the cell is part of what it leads to");
                if !behind_text && !address.has_user() {
                    // What is underlined is what is opened, as far as it is on the screen.
                    let offset = term.grid().display_offset();
                    let cells = parts.iter().flat_map(|p| (p.1..=p.2).map(|c| (p.0, c)));
                    let points = cells.map(|(row, c)| viewport_to_point(offset, Point::new(row, Column(c))));
                    let text: String = points.map(|point| term.grid()[point].c).collect();
                    let whole = address.parts().concat().to_lowercase();
                    assert!(whole.contains(&text.to_lowercase()), "{text}");
                }
                let link = (address.parts().concat(), parts);
                if !links.contains(&link) {
                    links.push(link);
                }
            }
        }
        links
    }

    fn addresses(term: &Term<VoidListener>) -> Vec<String> {
        links(term).into_iter().map(|(address, _)| address).collect()
    }

    fn osc8(params: &str, address: &str, text: &str) -> String {
        format!("\x1b]8;{params};{address}\x1b\\{text}\x1b]8;;\x1b\\")
    }

    #[test]
    fn japanese_around_an_address_is_not_part_of_it() {
        let text = "詳しくはhttps://example.com/docsをご覧ください。\n\
            「https://example.com/a」、（https://example.com/b）\n\
            https://example.com/c。https://example.com/d、https://example.com/(e)」\n\
            https://example.comです";
        let expected = ["docs", "a", "b", "c", "d", "(e)"].map(|end| format!("https://example.com/{end}"));
        let found = addresses(&terminal(80, 6, text));
        assert_eq!(found[..6], expected);
        assert_eq!(found[6..], ["https://example.com"]);
        // Two columns for each of the letters before it.
        assert_eq!(links(&terminal(80, 1, text))[0].1, [(0, 0, 18)]);
        assert_eq!(links(&terminal(80, 6, text))[0].1, [(0, 8, 31)]);
    }

    #[test]
    fn an_address_that_did_not_fit_is_one_link() {
        let long = "https://example.com/a/very/long/path?with=a&query=b";
        let term = terminal(20, 6, &format!("see {long}. More"));
        let parts = vec![(0, 4, 19), (1, 0, 19), (2, 0, 14)];
        assert_eq!(links(&term), [(long.to_string(), parts)]);
        // It ends with the row, and the next line is another one.
        let term = terminal(20, 6, "https://example.com/\napp");
        assert_eq!(links(&term), [("https://example.com/".into(), vec![(0, 0, 19)])]);
        // A wide letter did not fit into the last column.
        let term = terminal(20, 6, "https://example.com語");
        assert_eq!(links(&term), [("https://example.com".into(), vec![(0, 0, 18)])]);
        // The row is full with the address, and Japanese goes on in the next one.
        let term = terminal(20, 6, "https://example.com/語");
        assert_eq!(links(&term), [("https://example.com/".into(), vec![(0, 0, 19)])]);
    }

    #[test]
    fn a_link_in_the_history_is_found() {
        let long = "https://example.com/a/very/long/path?with=a&query=b";
        let mut term = terminal(20, 4, &format!("a\n{long}\nb\n{}", "c\n".repeat(20)));
        assert_eq!(links(&term), []);
        term.scroll_display(Scroll::Top);
        let all = vec![(1, 0, 19), (2, 0, 19), (3, 0, 10)];
        assert_eq!(links(&term), [(long.to_string(), all)]);
        // The start of it is above the screen, and then only that is on it.
        term.scroll_display(Scroll::Delta(-2));
        assert_eq!(links(&term), [(long.to_string(), vec![(0, 0, 19), (1, 0, 10)])]);
        term.scroll_display(Scroll::Top);
        term.scroll_display(Scroll::Delta(2));
        term.resize(GridSize { cols: 20, rows: 2 });
        term.scroll_display(Scroll::Top);
        assert_eq!(links(&term), [(long.to_string(), vec![(1, 0, 19)])]);
    }

    #[test]
    fn an_address_behind_other_text_is_a_link() {
        let term = terminal(30, 5, &format!("see {}.", osc8("", "https://example.com/1", "issue 1 語")));
        assert_eq!(links(&term), [("https://example.com/1".into(), vec![(0, 4, 13)])]);
        assert!(link_at(&term, 5, 0).unwrap().behind_text);
        // Next to each other, and the same one twice.
        let one = osc8("", "https://example.com/1", "one");
        let two = osc8("", "https://example.com/2", "two");
        let term = terminal(30, 5, &format!("{one}{two}\n{one}"));
        let parts = links(&term).into_iter().map(|(_, parts)| parts).collect::<Vec<_>>();
        assert_eq!(parts, [[(0, 0, 2)], [(0, 3, 5)], [(1, 0, 2)]]);
        // A program that breaks the lines itself says that they belong together.
        let part = |text| osc8("id=1", "https://example.com/1", text);
        let term = terminal(30, 5, &format!("| {} |\n| {} |", part("one"), part("two")));
        assert_eq!(links(&term), [("https://example.com/1".into(), vec![(0, 2, 4), (1, 2, 4)])]);
    }

    #[test]
    fn the_address_behind_the_text_counts() {
        let bad = |address| osc8("", address, "https://example.com");
        for address in ["file:///etc/passwd", "javascript:alert(1)", "https://example.com/\u{202e}x"] {
            // Not even what can be read there, since the program means something else.
            assert_eq!(links(&terminal(40, 2, &bad(address))), [], "{address}");
        }
        let term = terminal(40, 2, &bad("https://example.net"));
        assert_eq!(addresses(&term), ["https://example.net"]);
        // Half of it is an address of its own, and the other half is not part of that.
        let half = osc8("", "https://example.net/x", "example.com");
        let term = terminal(40, 2, &format!("https://{half} https://example.org/{half}"));
        let expected = ["https://example.net/x", "https://example.org/"];
        assert_eq!(addresses(&term)[..2], expected);
    }

    #[test]
    fn what_cannot_be_seen_ends_an_address() {
        for unseen in ["\u{200b}", "\u{202e}", "\u{2066}", "\u{feff}", "\u{301}"] {
            let term = terminal(40, 2, &format!("https://example.com/a{unseen}"));
            assert_eq!(addresses(&term), ["https://example.com/a"], "{unseen:?}");
            let term = terminal(40, 2, &format!("https://example.com/a{unseen}b/https://"));
            assert_eq!(addresses(&term), ["https://example.com/a"], "{unseen:?}");
            let term = terminal(40, 2, &format!("ht{unseen}tps://example.com/"));
            assert_eq!(addresses(&term), [""; 0], "{unseen:?}");
        }
        // Concealed text.
        let term = terminal(40, 2, "\x1b[8mhttps://example.com/\x1b[0m");
        assert_eq!(links(&term), []);
        let term = terminal(40, 2, "https://example.com/\x1b[8m.example.net\x1b[0m");
        assert_eq!(addresses(&term), ["https://example.com/"]);
    }

    #[test]
    fn an_address_without_an_end_is_not_a_link() {
        let term = terminal(100, 200, &format!("https://example.com/{}", "a".repeat(9000)));
        assert_eq!(link_at(&term, 0, 0), None);
        assert_eq!(link_at(&term, 50, 80), None);
        let term = terminal(100, 200, &format!("https://example.com/{}", "a".repeat(8000)));
        assert!(link_at(&term, 0, 0).is_some());
        assert_eq!(link_at(&term, 10, 80), link_at(&term, 0, 0));
    }

    #[test]
    fn a_place_outside_of_the_screen_has_no_link() {
        let term = terminal(20, 1, "https://example.com/");
        assert!(link_at(&term, 19, 0).is_some());
        assert_eq!(link_at(&term, 20, 0), None);
        assert_eq!(link_at(&term, 0, 1), None);
    }

    #[test]
    fn the_key_is_the_one_of_the_system() {
        use ModifiersState as Mods;
        for (mods, mac, elsewhere) in [
            (Mods::empty(), false, false),
            (Mods::SUPER, true, false),
            (Mods::CONTROL, false, true),
            (Mods::SHIFT, false, false),
            (Mods::CONTROL | Mods::SHIFT, false, true),
            (Mods::SUPER | Mods::SHIFT, true, false),
            (Mods::CONTROL | Mods::ALT, false, false),
            (Mods::SUPER | Mods::ALT, false, false),
        ] {
            assert_eq!(is_held(mods, Os::Mac), mac, "{mods:?}");
            assert_eq!(is_held(mods, Os::Windows), elsewhere, "{mods:?}");
            assert_eq!(is_held(mods, Os::Linux), elsewhere, "{mods:?}");
        }
    }

    #[test]
    fn the_line_goes_on_under_spaces_in_the_color_of_the_text() {
        let cell = |col, row, ch, fg| CellDraw { col, row, ch, fg, bg: None, bold: false, italic: false };
        let (a, b) = ([1; 3], [2; 3]);
        // `ab cd` from the second column of the second row on, and other text around it.
        let cells = [
            cell(2, 0, 'x', b), cell(0, 1, 'x', b), cell(1, 1, 'a', a), cell(2, 1, 'b', a),
            cell(4, 1, 'c', b), cell(5, 1, 'd', b), cell(6, 1, 'x', a), cell(1, 2, 'x', a),
        ];
        let lines = |first, last| -> Vec<(usize, usize, Rgb)> {
            let lines = underline(&Part { row: 1, first, last }, &cells);
            lines.iter().map(|line| (line.col, line.count, line.color)).collect()
        };
        assert_eq!(lines(1, 5), [(1, 3, a), (4, 2, b)]);
        assert_eq!(lines(1, 3), [(1, 3, a)]);
        assert_eq!(lines(3, 4), [(3, 2, b)]);
        assert_eq!(lines(7, 9), []);
    }

    const AREA: Rect = Rect { x: 300.0, y: 34.0, w: 900.0, h: 600.0 };

    /// What it says in an area that wide, and where it is.
    fn drawn(address: &str, w: f32, (left, above, below): (f32, f32, f32)) -> (Vec<(String, f32, Cut)>, Rect) {
        let mut measure = Monospace(15.0);
        let mut c = Canvas::new(metrics(1.0), &mut measure);
        let parts = Address::new(address).unwrap().parts().map(String::from);
        let theme = Theme::new(&Palette::default());
        Destination { parts, left, above, below }.draw(Rect { w, ..AREA }, &theme, &mut c);
        assert!(c.picture.hits.is_empty(), "a click is for what is behind it");
        let layer = &c.picture.layers[0];
        let [x, y, w, h, ..] = layer.shapes[1];
        let labels = layer.labels.iter().map(|l| (l.text.clone(), l.width, l.cut)).collect();
        (labels, Rect { x, y, w, h })
    }

    #[test]
    fn the_host_is_always_shown() {
        let host = "a.host.with.a.rather.long.name.example.com";
        let long = format!("https://{host}/{}", "path/".repeat(400));
        let place = (320.0, 200.0, 220.0);
        for w in (40..1400).map(|w| w as f32) {
            let (labels, rect) = drawn(&long, w, place);
            assert!(rect.x >= AREA.x && rect.x + rect.w <= AREA.x + w.max(40.0), "{w}: {rect:?}");
            let Some((_, room, cut)) = labels.iter().find(|(text, ..)| text == host) else {
                assert!(w < 60.0, "{w}: not even room for a few characters");
                continue;
            };
            let whole = Monospace(15.0).width(host, Font::SMALL_BOLD);
            // Either all of it, or its end.
            assert!(*room >= whole || *cut == Cut::Start, "{w}: {labels:?}");
            assert!(labels.len() == 1 || *room >= whole, "{w}: nothing else takes its place");
        }
        let (labels, _) = drawn("https://example.com@example.net/", 900.0, place);
        let texts: Vec<_> = labels.into_iter().map(|(text, ..)| text).collect();
        assert_eq!(texts, ["https://", "example.net", "/"]);
        // One that has a familiar name in front.
        let fake = format!("https://example.com.{}.example.net/", "a".repeat(200));
        let (labels, _) = drawn(&fake, 400.0, place);
        assert_eq!((labels.len(), labels[0].2), (1, Cut::Start));
    }

    #[test]
    fn where_it_goes_is_next_to_the_link() {
        let of = |place| drawn("https://example.com/", 900.0, place).1;
        let rect = of((320.0, 200.0, 220.0));
        assert!(rect.x == 320.0 && rect.y + rect.h < 200.0, "{rect:?}");
        let rect = of((320.0, 40.0, 60.0));
        assert!(rect.y > 60.0, "below, since there is no room above: {rect:?}");
        let rect = of((1190.0, 200.0, 220.0));
        assert!(rect.x + rect.w <= AREA.x + AREA.w, "{rect:?}");
        let rect = of((320.0, 34.0, 634.0));
        assert!(rect.y >= AREA.y && rect.y + rect.h <= AREA.y + AREA.h, "all rows: {rect:?}");
    }
}
