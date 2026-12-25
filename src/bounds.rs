//! How large the window is and where, and where it opens the next time.
//!
//! The size is in logical pixels, so the window looks the same after the scale of a screen
//! has changed. The place is in the units in which the system lays out its screens: points
//! on macOS, and physical pixels on Windows and with X11. With Wayland, a program does not
//! get to know where its window is, and has no say in it.
//!
//! **Screens go away and get smaller.** So the window only opens where it was if all of
//! that is on a screen, or on several next to each other. If not, it moves to the screen
//! that most of it was on, or to the main one, and gets smaller if it has to. The parts of
//! a screen with a taskbar or the Dock do not count as free.

use std::time::{Duration, Instant};

use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Fullscreen, Window, WindowAttributes};

use crate::pane::Rect;

/// In logical pixels. Nobody could work in anything smaller.
const SMALLEST: (f32, f32) = (200.0, 120.0);

/// What a frame adds at most, in logical pixels. More than that is a mistake in the file.
const FRAME: (f32, f32) = (20.0, 60.0);

/// How much of the frame on the left, on the right and at the bottom cannot be seen, in
/// logical pixels. On Windows, that is where the mouse can take hold of the edge. So a
/// window at the edge of the screen counts as a bit outside.
const UNSEEN: f32 = if cfg!(windows) { 8.0 } else { 0.0 };

/// How long the window has to stay as it is until that is looked at. On macOS, it takes a
/// moment to become as large as the screen.
const STILL: Duration = Duration::from_millis(500);

/// What the window takes up when it does not fill the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    /// Without the frame.
    pub size: (f32, f32),
    /// What the frame adds to that.
    pub frame: (f32, f32),
    /// The top left corner of the frame. None: the system does not say.
    pub at: Option<(f32, f32)>,
    /// Whether it fills the screen now.
    pub fills: Option<Fills>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fills {
    Maximized,
    /// Without a frame. Only macOS has a button for that.
    Fullscreen,
}

impl Fills {
    /// What it is written down as.
    pub const ALL: [(Self, &str); 2] =
        [(Self::Maximized, "maximized"), (Self::Fullscreen, "fullscreen")];
}

/// What windows can use of a screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Screen {
    free: Rect,
    /// How many units are a logical pixel.
    scale: f32,
}

impl Bounds {
    /// Of a window that opens for the first time. Nobody knows yet what its frame adds.
    pub fn new(size: (f32, f32)) -> Self {
        Self { size, frame: FRAME, at: None, fills: None }
    }

    /// Where a window opens that was here the last time, or that opens for the first time.
    pub fn for_screens(self, event_loop: &ActiveEventLoop) -> Self {
        self.on(&screens(event_loop), UNSEEN)
    }

    /// The main one of the `screens` comes first.
    fn on(self, screens: &[Screen], unseen: f32) -> Self {
        let size = (self.size.0.max(SMALLEST.0), self.size.1.max(SMALLEST.1));
        let likely = |side: f32, most: f32| if (0.0..=most).contains(&side) { side } else { most };
        let frame = (likely(self.frame.0, FRAME.0), likely(self.frame.1, FRAME.1));
        let this = Self { size, frame, ..self };
        let Some(main) = screens.first() else { return Self { at: None, ..this } };
        // The corners of the frame that nobody can see may be outside.
        let room = |screen: &Screen| {
            let (Rect { x, y, w, h }, more) = (screen.free, unseen * screen.scale);
            Rect { x: x - more, y, w: w + 2.0 * more, h: h + more }
        };
        let Some(at) = self.at else {
            // The system finds a place for it, perhaps on the largest one.
            let most = |of: fn(Rect) -> f32| {
                screens.iter().map(|screen| of(room(screen)) / screen.scale).fold(0.0, f32::max)
            };
            return this.no_larger((most(|room| room.w), most(|room| room.h)));
        };
        let shared = |screen: &Screen| {
            both(this.outer(at, screen.scale), screen.free).map_or(0.0, |part| part.w * part.h)
        };
        let most = screens.iter().map(|screen| (shared(screen), screen));
        let (shared, screen) = most.reduce(|a, b| if b.0 > a.0 { b } else { a }).unwrap();
        let screen = if shared > 0.0 { screen } else { main };

        let window = this.outer(at, screen.scale);
        let left = screens.iter().fold(vec![window], |left, screen| {
            left.into_iter().flat_map(|part| without(part, room(screen))).collect()
        });
        if left.is_empty() {
            return this;
        }
        let (Rect { x, y, w, h }, scale) = (room(screen), screen.scale);
        let this = this.no_larger((w / scale, h / scale));
        let window = this.outer(at, scale);
        let (last_x, last_y) = (x + w - window.w, y + h - window.h);
        let at = if shared > 0.0 {
            (window.x.min(last_x).max(x), window.y.min(last_y).max(y))
        } else {
            // It was on a screen that is gone.
            (((x + last_x) / 2.0).round(), ((y + last_y) / 2.0).round())
        };
        Self { at: Some(at), ..this }
    }

    /// `room` is for the window with its frame.
    fn no_larger(self, room: (f32, f32)) -> Self {
        let side = |size: f32, frame: f32, room: f32| size.min((room - frame).floor()).max(1.0);
        let size = (
            side(self.size.0, self.frame.0, room.0),
            side(self.size.1, self.frame.1, room.1),
        );
        Self { size, ..self }
    }

    /// With the frame, on a screen with that scale.
    fn outer(&self, (x, y): (f32, f32), scale: f32) -> Rect {
        let side = |size: f32, frame: f32| (size + frame) * scale;
        Rect { x, y, w: side(self.size.0, self.frame.0), h: side(self.size.1, self.frame.1) }
    }

    /// Has a new window open here. It is not without a frame from the start, see
    /// [`Self::settle`].
    pub fn apply(&self, attributes: WindowAttributes) -> WindowAttributes {
        let attributes = attributes
            .with_inner_size(LogicalSize::new(self.size.0, self.size.1))
            .with_maximized(self.fills == Some(Fills::Maximized));
        let Some((x, y)) = self.at else { return attributes };
        if cfg!(target_os = "macos") {
            // For a new window, winit takes it for the place of what is below the title bar.
            attributes.with_position(LogicalPosition::new(x, y + self.frame.1))
        } else {
            attributes.with_position(PhysicalPosition::new(x as i32, y as i32))
        }
    }

    /// To be called with the window that has opened.
    pub fn settle(&self, window: &Window, event_loop: &ActiveEventLoop) {
        // Windows puts one a bit below the last one, even if it does not fit there.
        if cfg!(windows)
            && self.at.is_none()
            && let Some((now, _)) = Self::of(window)
        {
            let inside = now.for_screens(event_loop);
            if let Some((x, y)) = inside.at.filter(|_| inside != now) {
                window.set_outer_position(PhysicalPosition::new(x as i32, y as i32));
                let _ = window.request_inner_size(LogicalSize::new(inside.size.0, inside.size.1));
            }
        }
        // If it had no frame from the start, it would not know what to go back to.
        if self.fills == Some(Fills::Fullscreen) {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
    }

    /// Of the window as it is now, and the scale of its units. None if it is minimized.
    fn of(window: &Window) -> Option<(Self, f32)> {
        let (inner, outer) = (window.inner_size(), window.outer_size());
        if window.is_minimized() == Some(true) || inner.width == 0 || inner.height == 0 {
            return None;
        }
        let scale = window.scale_factor() as f32;
        let logical = |pixels: u32| pixels as f32 / scale;
        let fills = if window.fullscreen().is_some() {
            Some(Fills::Fullscreen)
        } else {
            window.is_maximized().then_some(Fills::Maximized)
        };
        // On macOS, winit makes pixels of the points.
        let units = if cfg!(target_os = "macos") { scale } else { 1.0 };
        let at = window.outer_position().ok();
        let bounds = Self {
            size: (logical(inner.width), logical(inner.height)),
            frame: (
                logical(outer.width.saturating_sub(inner.width)),
                logical(outer.height.saturating_sub(inner.height)),
            ),
            at: at.map(|at| (at.x as f32 / units, at.y as f32 / units)),
            fills,
        };
        Some((bounds, scale / units))
    }
}

/// Follows the window, to know what it takes up when it does not fill the screen. The
/// system does not say that while it does.
pub struct Follower {
    bounds: Bounds,
    /// When it last became another size or went somewhere else, until that was looked at.
    changed: Option<Instant>,
}

impl Follower {
    /// Of a window that has just opened here.
    pub fn new(bounds: Bounds) -> Self {
        Self { bounds, changed: Some(Instant::now()) }
    }

    pub fn changed(&mut self, now: Instant) {
        self.changed = Some(now);
    }

    /// When to call [`Self::look`].
    pub fn deadline(&self) -> Option<Instant> {
        self.changed.map(|at| at + STILL)
    }

    pub fn look(&mut self, window: &Window) {
        self.changed = None;
        if let Some((now, scale)) = Bounds::of(window) {
            self.saw(now, scale);
        }
    }

    /// The last look, before the window goes away.
    pub fn finish(&mut self, window: &Window) {
        if self.changed.is_some() {
            self.look(window);
        }
    }

    fn saw(&mut self, now: Bounds, scale: f32) {
        let before = self.bounds;
        self.bounds = now;
        if now.fills.is_none() {
            return;
        }
        // What it goes back to is what it was, unless it fills another screen.
        self.bounds = Bounds { fills: now.fills, ..before };
        if let (Some(at), Some(was)) = (now.at, before.at)
            && both(now.outer(at, scale), before.outer(was, scale)).is_none()
        {
            self.bounds.at = now.at;
        }
    }

    pub fn bounds(&self) -> Bounds {
        self.bounds
    }
}

/// Where they overlap.
fn both(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (w, h) = ((a.x + a.w).min(b.x + b.w) - x, (a.y + a.h).min(b.y + b.h) - y);
    (w > 0.0 && h > 0.0).then_some(Rect { x, y, w, h })
}

/// What is left of `a` outside of `b`. Up to one unit is only from rounding.
fn without(a: Rect, b: Rect) -> Vec<Rect> {
    let Some(both) = both(a, b) else { return vec![a] };
    let (right, bottom) = (both.x + both.w, both.y + both.h);
    let parts = [
        Rect { h: both.y - a.y, ..a },
        Rect { y: bottom, h: a.y + a.h - bottom, ..a },
        Rect { w: both.x - a.x, y: both.y, h: both.h, ..a },
        Rect { x: right, y: both.y, w: a.x + a.w - right, h: both.h },
    ];
    parts.into_iter().filter(|part| part.w > 1.0 && part.h > 1.0).collect()
}

/// The main one first, if there is one. Empty if the system does not say.
#[cfg(not(target_os = "macos"))]
fn screens(event_loop: &ActiveEventLoop) -> Vec<Screen> {
    let screen = |monitor: winit::monitor::MonitorHandle| {
        let (at, size) = (monitor.position(), monitor.size());
        let (w, h) = (size.width as f32, size.height as f32);
        let whole = Rect { x: at.x as f32, y: at.y as f32, w, h };
        #[cfg(windows)]
        let whole = free(&monitor).unwrap_or(whole);
        Screen { free: whole, scale: monitor.scale_factor() as f32 }
    };
    // With X11, winit makes one of a single pixel up if none of them is the main one.
    let monitors = event_loop.primary_monitor().into_iter().chain(event_loop.available_monitors());
    monitors.map(screen).filter(|screen| screen.free.w > 1.0 && screen.free.h > 1.0).collect()
}

/// The part without the taskbar.
#[cfg(windows)]
fn free(monitor: &winit::monitor::MonitorHandle) -> Option<Rect> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    use winit::platform::windows::MonitorHandleExtWindows;
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    if unsafe { GetMonitorInfoW(monitor.hmonitor() as _, &mut info) } == 0 {
        return None;
    }
    let work = info.rcWork;
    let (w, h) = ((work.right - work.left) as f32, (work.bottom - work.top) as f32);
    Some(Rect { x: work.left as f32, y: work.top as f32, w, h })
}

/// The parts without the menu bar and the Dock.
#[cfg(target_os = "macos")]
fn screens(_: &ActiveEventLoop) -> Vec<Screen> {
    let Some(main) = objc2::MainThreadMarker::new() else { return Vec::new() };
    let screens = objc2_app_kit::NSScreen::screens(main);
    // Here, up is up: from the bottom of the main screen.
    let height = screens.firstObject().map_or(0.0, |main| main.frame().size.height);
    let screen = |screen: objc2::rc::Retained<objc2_app_kit::NSScreen>| {
        let free = screen.visibleFrame();
        let (w, h) = (free.size.width as f32, free.size.height as f32);
        let y = (height - free.origin.y - free.size.height) as f32;
        Screen { free: Rect { x: free.origin.x as f32, y, w, h }, scale: 1.0 }
    };
    screens.into_iter().map(screen).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(x: f32, y: f32, w: f32, h: f32, scale: f32) -> Screen {
        Screen { free: Rect { x, y, w, h }, scale }
    }

    fn window(x: f32, y: f32, w: f32, h: f32) -> Bounds {
        Bounds { size: (w, h - 30.0), frame: (0.0, 30.0), at: Some((x, y)), fills: None }
    }

    /// All of it is on one of them.
    fn is_inside(bounds: Bounds, screens: &[Screen]) -> bool {
        screens.iter().any(|screen| {
            let window = bounds.outer(bounds.at.unwrap(), screen.scale);
            without(window, screen.free).is_empty()
        })
    }

    #[test]
    fn it_opens_where_it_was() {
        let laptop = screen(0.0, 0.0, 1440.0, 900.0, 1.0);
        let left = screen(-1920.0, -200.0, 1920.0, 1080.0, 1.0);
        for bounds in [
            window(100.0, 50.0, 1240.0, 790.0),
            window(0.0, 0.0, 1440.0, 900.0),
            window(200.0, 110.0, 1240.0, 790.0),
            window(-1920.0, -200.0, 960.0, 1080.0),
            // On both of them.
            window(-600.0, 50.0, 1240.0, 790.0),
            Bounds { fills: Some(Fills::Maximized), ..window(100.0, 50.0, 1240.0, 790.0) },
        ] {
            assert_eq!(bounds.on(&[laptop, left], 0.0), bounds);
        }
    }

    #[test]
    fn it_comes_back_from_a_screen_that_is_gone() {
        let laptop = screen(0.0, 25.0, 1440.0, 875.0, 1.0);
        for (x, y) in [(1500.0, 100.0), (-1800.0, 100.0), (100.0, -1000.0), (0.0, 5000.0)] {
            let now = window(x, y, 1000.0, 600.0).on(&[laptop], 0.0);
            // In the middle.
            assert_eq!(now, window(220.0, 163.0, 1000.0, 600.0));
        }
        // It was larger than what is left.
        let now = window(1500.0, 0.0, 2500.0, 1400.0).on(&[laptop], 0.0);
        assert_eq!(now, window(0.0, 25.0, 1440.0, 875.0));
        // Some of it was here already.
        let now = window(1000.0, 100.0, 1200.0, 600.0).on(&[laptop], 0.0);
        assert_eq!(now, window(240.0, 100.0, 1200.0, 600.0));
        // It fills the screen that is left.
        let full = Bounds { fills: Some(Fills::Maximized), ..window(3000.0, 0.0, 900.0, 600.0) };
        let now = full.on(&[laptop], 0.0);
        assert!(now.fills == full.fills && is_inside(now, &[laptop]), "{now:?}");
    }

    #[test]
    fn it_gets_smaller_with_the_screen() {
        // From 1920 x 1080 to 1280 x 720, with a taskbar of 40.
        let screens = [screen(0.0, 0.0, 1280.0, 680.0, 1.0)];
        let now = window(600.0, 200.0, 1240.0, 790.0).on(&screens, 0.0);
        assert_eq!(now, window(40.0, 0.0, 1240.0, 680.0));
        // The same pixels, but at 150 % everything in them is larger.
        let screens = [screen(0.0, 0.0, 1920.0, 1020.0, 1.5)];
        let now = window(600.0, 200.0, 1240.0, 790.0).on(&screens, 0.0);
        assert_eq!((now.size, now.at), ((1240.0, 650.0), Some((60.0, 0.0))));
        assert!(is_inside(now, &screens));
    }

    /// As with two screens where one is higher up: the corner of the window is on neither.
    #[test]
    fn a_corner_outside_counts() {
        let right = screen(1000.0, 300.0, 1000.0, 800.0, 1.0);
        let screens = [screen(0.0, 0.0, 1000.0, 800.0, 1.0), right];
        let across = window(700.0, 350.0, 600.0, 400.0);
        assert_eq!(across.on(&screens, 0.0), across);
        assert_eq!(window(500.0, 100.0, 600.0, 400.0).on(&screens, 0.0).at, Some((400.0, 100.0)));
        // The same picture on two of them does not make up for what is outside.
        let twice = [screens[0], screens[0]];
        assert_eq!(window(500.0, 100.0, 600.0, 400.0).on(&twice, 0.0).at, Some((400.0, 100.0)));
    }

    /// On Windows, a window in the left half of the screen starts at -7.
    #[test]
    fn a_frame_that_cannot_be_seen_may_be_outside() {
        let screens = [screen(0.0, 0.0, 1920.0, 1040.0, 1.0)];
        let half = window(-7.0, 0.0, 974.0, 1047.0);
        assert_eq!(half.on(&screens, 8.0), half);
        assert_eq!(half.on(&screens, 0.0).at, Some((0.0, 0.0)));
        let below = window(-7.0, 1000.0, 974.0, 500.0).on(&screens, 8.0);
        assert_eq!(below.at, Some((-7.0, 548.0)));
    }

    /// Its usual size is larger than the screen of a small laptop.
    #[test]
    fn a_new_window_fits_too() {
        let new = Bounds::new((1240.0, 760.0));
        assert_eq!(new.on(&[screen(0.0, 0.0, 1920.0, 1040.0, 1.0)], 8.0), new);
        let small = [screen(0.0, 0.0, 1366.0, 728.0, 1.0)];
        let now = new.on(&small, 0.0);
        assert_eq!((now.size, now.at), ((1240.0, 668.0), None));
        // Then the system says where it is, and how large its frame.
        let placed = Bounds { frame: (16.0, 39.0), at: Some((130.0, 130.0)), ..now };
        assert_eq!(placed.on(&small, 8.0), Bounds { at: Some((118.0, 29.0)), ..placed });
    }

    #[test]
    fn the_system_finds_a_place_with_wayland() {
        let nowhere = Bounds { at: None, ..window(0.0, 0.0, 2000.0, 1300.0) };
        let screens = [screen(0.0, 0.0, 1440.0, 900.0, 1.0), screen(0.0, 0.0, 3840.0, 2160.0, 2.0)];
        let now = nowhere.on(&screens, 0.0);
        assert_eq!((now.size, now.at), ((1920.0, 1050.0), None));
        assert_eq!(nowhere.on(&[], 0.0), nowhere);
    }

    /// Whatever is in the file, and whatever screens there are.
    #[test]
    fn it_is_never_outside() {
        let sides = [f32::MIN, -5000.0, -100.0, 0.0, 1.0, 700.0, 1919.0, 4000.0, f32::MAX];
        let sizes = [f32::MIN, 0.0, 1.0, 500.0, 1920.0, 9000.0, f32::MAX];
        let sets = [
            vec![screen(0.0, 0.0, 640.0, 480.0, 1.0)],
            vec![screen(0.0, 24.0, 1920.0, 1000.0, 1.0), screen(1920.0, 0.0, 1080.0, 1920.0, 1.0)],
            vec![screen(-2560.0, 0.0, 2560.0, 1400.0, 1.25), screen(0.0, 0.0, 3840.0, 2100.0, 2.0)],
        ];
        for screens in &sets {
            for (x, y) in sides.iter().flat_map(|x| sides.map(|y| (*x, y))) {
                for (w, h) in sizes.iter().flat_map(|w| sizes.map(|h| (*w, h))) {
                    let frame = [(0.0, 30.0), (16.0, 39.0), (-500.0, 9e9)][(w + h) as usize % 3];
                    let bounds = Bounds { size: (w, h), frame, ..window(x, y, 0.0, 0.0) };
                    let now = bounds.on(screens, 0.0);
                    let left = screens.iter().fold(
                        vec![now.outer(now.at.unwrap(), screens[0].scale)],
                        |left, screen| {
                            left.into_iter().flat_map(|part| without(part, screen.free)).collect()
                        },
                    );
                    let inside = is_inside(now, screens) || left.is_empty();
                    assert!(inside, "{bounds:?} on {screens:?}: {now:?}");
                    assert!(now.size.0 >= 200.0 && now.size.1 >= 120.0, "{now:?}");
                    // And there it stays.
                    assert_eq!(now.on(screens, 0.0), now, "{bounds:?} on {screens:?}");
                }
            }
        }
    }

    #[test]
    fn what_it_goes_back_to_is_not_forgotten() {
        let normal = window(100.0, 50.0, 1240.0, 790.0);
        let mut follower = Follower::new(Bounds::new((1240.0, 760.0)));
        follower.saw(normal, 1.0);
        assert_eq!(follower.bounds(), normal);
        for fills in Fills::ALL.map(|(fills, _)| Some(fills)) {
            follower.saw(Bounds { fills, ..window(0.0, 0.0, 1920.0, 1040.0) }, 1.0);
            assert_eq!(follower.bounds(), Bounds { fills, ..normal });
        }
        // On the next screen.
        let fills = Some(Fills::Maximized);
        follower.saw(Bounds { fills, ..window(1920.0, 0.0, 1920.0, 1040.0) }, 1.0);
        assert_eq!(follower.bounds(), Bounds { fills, ..window(1920.0, 0.0, 1240.0, 790.0) });
        follower.saw(window(2000.0, 0.0, 700.0, 500.0), 1.0);
        assert_eq!(follower.bounds(), window(2000.0, 0.0, 700.0, 500.0));
    }
}
