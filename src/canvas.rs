//! What yagura draws around the terminals: shapes and lines of text, in layers
//! from back to front, and what a click on them does. Nothing here needs a GPU,
//! so where things end up can be tested. `gfx` puts it on the screen.

use crate::color::Rgb;
use crate::keys::Rows;
use crate::order::Span;
use crate::pane::Rect;
use crate::theme::{mix, to_linear};

/// The lengths in the design are for text this large.
const DESIGN_FONT_PX: f32 = 13.0;

/// Where a `window_mark` has its tabs, and its size in the design.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TabsAt {
    Top,
    Left,
}

pub const MARK: (f32, f32) = (15.0, 13.0);

/// How large things are, in physical pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Metrics {
    pub font_px: f32,
    /// A character of the terminal.
    pub cell: (f32, f32),
    /// Of the window (2 on a Retina display).
    pub scale: f32,
    pub air: Air,
}

/// How much space there is between things: from 0, where every character counts, to
/// 1, as in the design, which was made for a large window. It grows little by little
/// with the window, so that nothing jumps while the user resizes it, and nothing
/// changes back and forth. What goes from left to right only depends on the width:
/// a program must not break its lines anew because the window got higher.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Air {
    pub x: f32,
    pub y: f32,
}

impl Air {
    /// From where to where a window gets more of it, in the design: about 1540 to 2110
    /// pixels wide and 920 to 1320 high with the usual text. A window that fills the
    /// screen of a small laptop has none.
    const WIDTH: (f32, f32) = (1331.0, 1830.0);
    const HEIGHT: (f32, f32) = (797.0, 1144.0);

    pub fn of(window: (f32, f32), font_px: f32) -> Self {
        let part = |length: f32, (from, to): (f32, f32)| {
            ((length * DESIGN_FONT_PX / font_px - from) / (to - from)).clamp(0.0, 1.0)
        };
        Self { x: part(window.0, Self::WIDTH), y: part(window.1, Self::HEIGHT) }
    }
}

impl Metrics {
    /// A length in the design. It follows the size of the text, and with it the
    /// scale of the window.
    pub fn px(&self, length: f32) -> f32 {
        (length * self.font_px / DESIGN_FONT_PX).round()
    }

    /// A width that has more or less air in it: one length in the design for a small
    /// window, and one for a large one.
    pub fn airy_x(&self, tight: f32, roomy: f32) -> f32 {
        self.exact_x(tight, roomy).round()
    }

    /// The same for a height.
    pub fn airy_y(&self, tight: f32, roomy: f32) -> f32 {
        self.exact_y(tight, roomy).round()
    }

    /// The same, but not in whole pixels. What a terminal has room for is counted with
    /// these: if several lengths got a pixel longer at once, a window that is one pixel
    /// wider would have a column less.
    pub fn exact_x(&self, tight: f32, roomy: f32) -> f32 {
        (tight + (roomy - tight) * self.air.x) * self.font_px / DESIGN_FONT_PX
    }

    pub fn exact_y(&self, tight: f32, roomy: f32) -> f32 {
        (tight + (roomy - tight) * self.air.y) * self.font_px / DESIGN_FONT_PX
    }

    /// The width of a thin line. Lines follow the scale only: next to large text
    /// they need not be thick.
    pub fn thin(&self) -> f32 {
        self.scale.floor().max(1.0)
    }

    pub fn thick(&self) -> f32 {
        (self.scale * 1.5).round().max(2.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Size {
    /// As in the terminal.
    Normal,
    /// For what is said about something else.
    Small,
    /// The name on the card of an agent that waits.
    Large,
    /// The numbers of the panes.
    Huge,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Font {
    pub size: Size,
    pub bold: bool,
}

impl Font {
    pub const NORMAL: Self = Self { size: Size::Normal, bold: false };
    pub const BOLD: Self = Self { size: Size::Normal, bold: true };
    pub const SMALL: Self = Self { size: Size::Small, bold: false };
    pub const SMALL_BOLD: Self = Self { size: Size::Small, bold: true };
    pub const LARGE: Self = Self { size: Size::Large, bold: true };
    pub const HUGE: Self = Self { size: Size::Huge, bold: true };

    pub fn px(self, font_px: f32) -> f32 {
        font_px
            * match self.size {
                Size::Normal => 1.0,
                Size::Small => 0.94,
                Size::Large => 1.08,
                Size::Huge => 3.0,
            }
    }
}

/// Which end of a text is left out if there is no room for all of it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Cut {
    End,
    Start,
}

/// A line of text.
#[derive(Clone, Debug)]
pub struct Label {
    pub text: String,
    pub font: Font,
    pub color: Rgb,
    pub x: f32,
    /// The middle of the line.
    pub middle: f32,
    /// What does not fit into this is cut off and replaced by "…".
    pub width: f32,
    pub cut: Cut,
    /// Nothing is drawn outside.
    pub clip: Option<Rect>,
}

/// One shape: x, y, width and height, the color with its opacity, and the form:
/// the radius of the corners, what it is, and two numbers that depend on that
/// (see the shader in `gfx`).
pub type Shape = [f32; 12];

/// What a shape is, as the shader knows it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A rectangle, with round corners if there is a radius.
    Box = 0,
    Check = 1,
    /// A quarter of a circle, for the corner of a frame.
    Corner = 2,
    /// The light around a card.
    Glow = 3,
    /// A ring with one part brighter, which turns.
    Ring = 4,
    Cross = 5,
}

#[derive(Default)]
pub struct Layer {
    pub shapes: Vec<Shape>,
    pub labels: Vec<Label>,
}

/// What a click does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// Nothing, but it is not for what is behind this either.
    Nothing,
    /// The same, in what is open over the panes.
    Popup,
    Tab(usize),
    /// The name of the project whose first tab this is.
    Project(usize),
    NewTab,
    /// Put the tabs at the top, or back in the sidebar.
    SwitchList,
    /// The name of a pane, which it can be dragged by.
    PaneName(u64),
    /// Go on with the conversation that was in this pane.
    Resume(u64),
    /// Go to the pane of an agent that waits.
    Waiting { tab: usize, pane: u64 },
    /// The others that wait, for which there was no room.
    MoreWaiting,
    CloseNotice,
    /// A row of the popup.
    Choice(usize),
    /// Answer the question whether to close something.
    Confirm(bool),
    /// The words about updates, which open a frame.
    AboutUpdate,
    /// A button in it.
    Update(usize),
    CloseUpdate,
}

impl Hit {
    /// Whether this is part of something that is open over the panes.
    pub fn is_in_front(self) -> bool {
        matches!(self, Self::Popup | Self::Update(_) | Self::CloseUpdate)
    }
}

/// Tells how wide a text is.
pub trait Measure {
    fn width(&mut self, text: &str, font: Font) -> f32;
}

/// Where the tabs are along their list, with those that have been scrolled out of
/// it, for dragging them. A project begins with its name, if that is there.
#[derive(Default)]
pub struct Places {
    pub tabs: Vec<Span>,
    pub projects: Vec<Span>,
    /// The part of the list that is not scrolled out of view.
    pub shown: Span,
}

impl Places {
    pub fn project(&mut self, start: f32) {
        self.projects.push((start, start));
    }

    /// The next tab of the project before.
    pub fn tab(&mut self, start: f32, end: f32) {
        self.tabs.push((start, end));
        if let Some(project) = self.projects.last_mut() {
            project.1 = end;
        }
    }
}

/// Everything that is drawn around the terminals.
#[derive(Default)]
pub struct Picture {
    /// The terminals are drawn with the first one.
    pub layers: Vec<Layer>,
    /// The last one that has the point is on top.
    pub hits: Vec<(Rect, Hit)>,
    pub places: Places,
    /// Of the list of keys, if it is open.
    pub rows: Rows,
    /// Where text is typed, for the window of the input method.
    pub caret: Option<Rect>,
    /// Something in it turns.
    pub turns: bool,
}

impl Picture {
    pub fn hit(&self, x: f64, y: f64) -> Option<Hit> {
        self.hits.iter().rev().find(|(rect, _)| rect.contains(x, y)).map(|(_, hit)| *hit)
    }

    /// The tabs are not where they were, and a click before the next frame must
    /// not find the wrong one.
    pub fn forget_tabs(&mut self) {
        self.hits.retain(|(_, hit)| !matches!(hit, Hit::Tab(_) | Hit::Project(_)));
        self.places = Places::default();
    }
}

pub struct Canvas<'a> {
    pub m: Metrics,
    pub picture: Picture,
    measure: &'a mut dyn Measure,
    /// Labels, clicks and what turns are cut off outside. Shapes are not: draw
    /// over what sticks out.
    pub clip: Option<Rect>,
    /// Everything is so much closer to this color, as if it were half gone.
    pub fade: Option<(Rgb, f32)>,
}

impl<'a> Canvas<'a> {
    pub fn new(m: Metrics, measure: &'a mut dyn Measure) -> Self {
        let picture = Picture { layers: vec![Layer::default()], ..Picture::default() };
        Self { m, picture, measure, clip: None, fade: None }
    }

    /// Everything from here on is in front of what there is.
    pub fn next_layer(&mut self) {
        self.picture.layers.push(Layer::default());
    }

    fn layer(&mut self) -> &mut Layer {
        self.picture.layers.last_mut().expect("there is always a layer")
    }

    pub fn px(&self, length: f32) -> f32 {
        self.m.px(length)
    }

    pub fn width(&mut self, text: &str, font: Font) -> f32 {
        self.measure.width(text, font)
    }

    fn faded(&self, color: Rgb) -> Rgb {
        self.fade.map_or(color, |(toward, part)| mix(color, toward, part))
    }

    fn shape(&mut self, rect: Rect, color: Rgb, opacity: f32, kind: Kind, form: [f32; 3]) {
        let [r, g, b] = self.faded(color).map(to_linear);
        let [radius, one, other] = form;
        let Rect { x, y, w, h } = rect;
        self.layer()
            .shapes
            .push([x, y, w, h, r, g, b, opacity, radius, kind as u8 as f32, one, other]);
    }

    pub fn fill(&mut self, rect: Rect, color: Rgb) {
        self.round(rect, color, 0.0);
    }

    pub fn round(&mut self, rect: Rect, color: Rgb, radius: f32) {
        self.shape(rect, color, 1.0, Kind::Box, [radius, 0.0, 0.0]);
    }

    /// A color that what is behind it shows through.
    pub fn veil(&mut self, rect: Rect, color: Rgb, opacity: f32, radius: f32) {
        self.shape(rect, color, opacity, Kind::Box, [radius, 0.0, 0.0]);
    }

    /// Light or a shadow around a rectangle, `reach` wide.
    pub fn glow(&mut self, rect: Rect, color: Rgb, opacity: f32, reach: f32) {
        let around = Rect {
            x: rect.x - reach,
            y: rect.y - reach,
            w: rect.w + reach * 2.0,
            h: rect.h + reach * 2.0,
        };
        self.shape(around, color, opacity, Kind::Glow, [0.0, reach, 0.0]);
    }

    /// A line around the inside of a rectangle. In pieces, because one shape
    /// would have the GPU look at every pixel inside of it too.
    pub fn frame(&mut self, rect: Rect, color: Rgb, line: f32, radius: f32) {
        self.outline(rect, color, line, radius, None);
    }

    /// The same as a broken line.
    pub fn dashes(&mut self, rect: Rect, color: Rgb, line: f32, radius: f32) {
        let dash = (self.px(5.0).max(2.0), self.px(3.0).max(2.0));
        self.outline(rect, color, line, radius, Some(dash));
    }

    /// `dash` is how long a piece of the line is, and the gap after it.
    fn outline(&mut self, rect: Rect, color: Rgb, line: f32, radius: f32, dash: Option<(f32, f32)>) {
        let Rect { x, y, w, h } = rect;
        let r = radius.min(w / 2.0).min(h / 2.0).round();
        let (right, bottom) = (x + w, y + h);
        for (x, y, w, h) in [
            (x + r, y, w - 2.0 * r, line),
            (x + r, bottom - line, w - 2.0 * r, line),
            (x, y + r, line, h - 2.0 * r),
            (right - line, y + r, line, h - 2.0 * r),
        ] {
            if w <= 0.0 || h <= 0.0 {
                continue;
            }
            let Some((dash, gap)) = dash else {
                self.fill(Rect { x, y, w, h }, color);
                continue;
            };
            // From one corner to the other, with a piece of the line at each.
            let len = w.max(h);
            let count = ((len + gap) / (dash + gap)).round().max(1.0);
            let step = (len + gap) / count;
            for i in 0..count as usize {
                let start = (i as f32 * step).round();
                let end = ((i + 1) as f32 * step - gap).round().min(len);
                let piece = if w > h {
                    Rect { x: x + start, y, w: end - start, h }
                } else {
                    Rect { x, y: y + start, w, h: end - start }
                };
                self.fill(piece, color);
            }
        }
        // Each turned towards its circle's middle: left or right, up or down.
        for (x, y, toward_x, toward_y) in [
            (x, y, 1.0, 1.0),
            (right - r, y, -1.0, 1.0),
            (x, bottom - r, 1.0, -1.0),
            (right - r, bottom - r, -1.0, -1.0),
        ] {
            if r > 0.0 {
                let corner = Rect { x, y, w: r, h: r };
                self.shape(corner, color, 1.0, Kind::Corner, [line, toward_x, toward_y]);
            }
        }
    }

    /// Shapes in a square around the middle `x`, `y`.
    fn mark(&mut self, x: f32, y: f32, size: f32, color: Rgb, kind: Kind, form: [f32; 3]) {
        let square = |size: f32| Rect {
            x: (x - size / 2.0).round(),
            y: (y - size / 2.0).round(),
            w: size,
            h: size,
        };
        self.shape(square(size), color, 1.0, kind, form);
    }

    pub fn dot(&mut self, x: f32, y: f32, color: Rgb) {
        let size = self.px(9.0);
        self.mark(x, y, size, color, Kind::Box, [size / 2.0, 0.0, 0.0]);
    }

    /// A dot that nobody has to notice.
    pub fn speck(&mut self, x: f32, y: f32, color: Rgb) {
        let size = self.px(4.0);
        self.mark(x, y, size, color, Kind::Box, [size / 2.0, 0.0, 0.0]);
    }

    /// A dot with nothing in it: something was there.
    pub fn hollow(&mut self, x: f32, y: f32, color: Rgb) {
        let (size, line) = (self.px(8.0), self.m.thin());
        let corner = |middle: f32| (middle - size / 2.0).round();
        let place = Rect { x: corner(x), y: corner(y), w: size, h: size };
        self.frame(place, color, line, size / 2.0);
    }

    pub fn check(&mut self, x: f32, y: f32, color: Rgb) {
        let size = self.px(13.0);
        self.mark(x, y, size, color, Kind::Check, [0.0; 3]);
    }

    pub fn cross(&mut self, x: f32, y: f32, color: Rgb) {
        let size = self.px(13.0);
        self.mark(x, y, size, color, Kind::Cross, [0.0; 3]);
    }

    pub fn ring(&mut self, x: f32, y: f32, color: Rgb) {
        let (size, line) = (self.px(11.0), self.px(2.0).max(1.5));
        self.mark(x, y, size, color, Kind::Ring, [0.0, line, 0.0]);
        let shown = self.clip.is_none_or(|clip| clip.contains(x.into(), y.into()));
        self.picture.turns |= shown;
    }

    /// A small window that shows where the tabs go, from `x` on.
    pub fn window_mark(&mut self, x: f32, middle: f32, color: Rgb, tabs: TabsAt) {
        let (w, h) = (self.px(MARK.0), self.px(MARK.1));
        let window = Rect { x: x.round(), y: (middle - h / 2.0).round(), w, h };
        let line = self.m.thin();
        self.frame(window, color, line, self.px(2.5));
        let inside = Rect { x: window.x + 2.0 * line, y: window.y + 2.0 * line, ..window };
        let (w, h) = (w - 4.0 * line, h - 4.0 * line);
        let (w, h) = match tabs {
            TabsAt::Top => (w, (h * 0.4).round()),
            TabsAt::Left => ((w * 0.36).round(), h),
        };
        self.fill(Rect { w, h, ..inside }, color);
    }

    /// Writes a line of text no wider than `width`, with its middle at `middle`.
    pub fn text(&mut self, text: &str, font: Font, color: Rgb, x: f32, middle: f32, width: f32) {
        self.text_cut(text, font, color, x, middle, width, Cut::End);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn text_cut(
        &mut self,
        text: &str,
        font: Font,
        color: Rgb,
        x: f32,
        middle: f32,
        width: f32,
        cut: Cut,
    ) {
        // Not even room for a character: a lone "…" says nothing.
        if text.is_empty() || width < self.m.cell.0 {
            return;
        }
        let (clip, color) = (self.clip, self.faded(color));
        let text = text.to_string();
        self.layer().labels.push(Label { text, font, color, x, middle, width, cut, clip });
    }

    pub fn click(&mut self, rect: Rect, hit: Hit) {
        let rect = match self.clip {
            Some(clip) => rect.within(clip),
            None => rect,
        };
        if rect.w > 0.0 && rect.h > 0.0 {
            self.picture.hits.push((rect, hit));
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// As in most fonts for terminals: what is not ASCII is twice as wide.
    pub struct Monospace(pub f32);

    impl Measure for Monospace {
        fn width(&mut self, text: &str, font: Font) -> f32 {
            let cells: usize = text.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
            cells as f32 * font.px(self.0) * 0.6
        }
    }

    /// Text 15 points large, as it is without settings.
    pub fn metrics(scale: f32) -> Metrics {
        metrics_in((1440.0 * scale, 800.0 * scale), scale)
    }

    /// The same in a window of that size.
    pub fn metrics_in(window: (f32, f32), scale: f32) -> Metrics {
        let font_px = 15.0 * scale;
        let cell = ((font_px * 0.6).round(), (font_px * 1.35).round());
        Metrics { font_px, cell, scale, air: Air::of(window, font_px) }
    }

    #[test]
    fn what_is_on_top_gets_the_click() {
        let mut measure = Monospace(15.0);
        let mut canvas = Canvas::new(metrics(1.0), &mut measure);
        let all = Rect { x: 0.0, y: 0.0, w: 100.0, h: 100.0 };
        let half = Rect { h: 50.0, ..all };
        canvas.click(all, Hit::Tab(0));
        canvas.clip = Some(half);
        canvas.click(Rect { y: 40.0, h: 20.0, ..all }, Hit::Tab(1));
        canvas.click(Rect { y: 60.0, h: 20.0, ..all }, Hit::Tab(2));
        let picture = canvas.picture;
        assert_eq!(picture.hit(5.0, 5.0), Some(Hit::Tab(0)));
        assert_eq!(picture.hit(5.0, 45.0), Some(Hit::Tab(1)));
        assert_eq!(picture.hit(5.0, 55.0), Some(Hit::Tab(0)), "outside the clip");
        assert_eq!(picture.hit(5.0, 65.0), Some(Hit::Tab(0)));
        assert_eq!(picture.hit(100.0, 5.0), None);
    }

    #[test]
    fn a_frame_stays_inside_its_rectangle() {
        for (w, h) in [(300.0, 200.0), (10.0, 6.0), (3.0, 3.0)] {
            let mut measure = Monospace(15.0);
            let mut canvas = Canvas::new(metrics(1.0), &mut measure);
            let rect = Rect { x: 10.0, y: 20.0, w, h };
            canvas.frame(rect, [0; 3], 2.0, 8.0);
            canvas.dashes(rect, [0; 3], 2.0, 8.0);
            for [x, y, w, h, ..] in &canvas.picture.layers[0].shapes {
                assert!(*x >= rect.x && *y >= rect.y, "{w} by {h} at {x}, {y}");
                assert!(x + w <= rect.x + rect.w && y + h <= rect.y + rect.h);
            }
        }
    }
}
