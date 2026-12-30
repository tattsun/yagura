//! What the user drags with the mouse: a tab, a project with all of its tabs, or a
//! pane by its name.
//!
//! In the list, tabs and projects trade places right away, see `order`. Over the
//! panes a tab can be dropped to split one of them, and a pane to go next to
//! another one. A pane in the list becomes a tab of its own.
//!
//! A tab is selected when the button goes down, because a click must not feel slow.
//! But then only its own panes would be there to drop it on, so once it leaves the
//! list, the tab that was selected before is back, and the list is in its old order.
//! Only letting go changes the layout, and with it the size of the terminals.
//!
//! While something is dragged, a tab may close or the window may change. So
//! everything is kept by its id, and where to drop is forgotten whenever things
//! may have moved, until the mouse does: the user has to have seen the place. What
//! is moved within the list is in its place already.

use winit::window::CursorIcon;

use super::WinState;
use crate::agent::State;
use crate::canvas::{Canvas, Font, Hit, Places};
use crate::lang::{Hints, Lang};
use crate::order::{self, Dragged};
use crate::pane::{Layout, Recent, Rect, Room, Toward};
use crate::sidebar::draw_state;
use crate::term::TabId;
use crate::theme::{Hue, Theme, Tint};
use crate::view::Areas;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Held {
    Tab(TabId),
    /// The project of this tab.
    Project(TabId),
    Pane(u64),
}

/// What letting go would do right now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Aim {
    /// It is where it goes already.
    InList,
    /// A pane becomes a tab, before this one or after it.
    Tab { next_to: TabId, after: bool },
    /// To that side of a pane.
    Pane { at: u64, side: Toward },
    /// A pane is there already, on that side of another one or in its own place.
    Stay { at: Option<(u64, Toward)> },
    /// Everything goes back to where it was. There may be a reason why it cannot
    /// be dropped here, and a side of a pane where it would have gone.
    Nowhere { why: Option<Refusal>, at: Option<(u64, Toward)> },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    /// It is the tab that the panes belong to.
    Itself,
    /// A pane would be too small.
    NoRoom,
    /// Only tabs can be dropped on panes.
    Project,
}

const NOWHERE: Aim = Aim::Nowhere { why: None, at: None };

#[derive(Clone, Copy, PartialEq, Debug)]
enum Stage {
    /// The button went down here, and the mouse has not gone far yet: a click
    /// moves nothing.
    Pressed(f64, f64),
    Moving,
    /// Given up, but the button is still down.
    Over,
}

pub struct Drag {
    held: Held,
    stage: Stage,
    in_list: bool,
    aim: Aim,
    before: Before,
}

/// How things were when the button went down.
struct Before {
    order: Vec<TabId>,
    selected: TabId,
    recent: Recent,
    /// The same for the panes of that tab.
    pane: u64,
    recent_panes: Recent,
}

/// How far the mouse may stray from the list while something is moved in it, also
/// out of the window. Hands do not go straight down.
const STRAY: f32 = 16.0;

/// The same at the edge between two panes, so that nothing flickers there.
const STICKY: f32 = 6.0;

/// How much nearer another side has to be than the one that was chosen, in parts of
/// the pane.
const NEARER: f32 = 0.04;

fn grown(rect: Rect, by: f32) -> Rect {
    Rect { x: rect.x - by, y: rect.y - by, w: rect.w + 2.0 * by, h: rect.h + 2.0 * by }
}

pub fn holds(rect: Rect, (x, y): (f32, f32)) -> bool {
    rect.contains(x.into(), y.into())
}

/// The pane that the mouse is on, or has only just left.
pub fn pane_under(
    panes: &[(u64, Rect)],
    at: (f32, f32),
    last: Option<u64>,
    sticky: f32,
) -> Option<(u64, Rect)> {
    let last = panes.iter().find(|(id, rect)| Some(*id) == last && holds(grown(*rect, sticky), at));
    last.or_else(|| panes.iter().find(|(_, rect)| holds(*rect, at))).copied()
}

/// The side of the pane that the mouse is nearest to, in parts of its width and
/// height: every side gets a quarter of the pane, whatever its form. In pixels, a
/// tall pane would have next to nothing for its upper and lower side.
fn side_of(pane: Rect, (x, y): (f32, f32), last: Option<Toward>) -> Toward {
    let (x, y) = ((x - pane.x) / pane.w.max(1.0), (y - pane.y) / pane.h.max(1.0));
    let far = |side| match side {
        Toward::Left => x,
        Toward::Right => 1.0 - x,
        Toward::Up => y,
        Toward::Down => 1.0 - y,
    };
    let sides = [Toward::Left, Toward::Right, Toward::Up, Toward::Down];
    let nearest = sides.into_iter().min_by(|a, b| far(*a).total_cmp(&far(*b)));
    let nearest = nearest.expect("there are four");
    last.filter(|last| far(*last) <= far(nearest) + NEARER).unwrap_or(nearest)
}

/// The half of a pane that something new gets.
fn half(pane: Rect, side: Toward) -> Rect {
    let (w, h) = ((pane.w / 2.0).round(), (pane.h / 2.0).round());
    match side {
        Toward::Left => Rect { w, ..pane },
        Toward::Right => Rect { x: pane.x + pane.w - w, w, ..pane },
        Toward::Up => Rect { h, ..pane },
        Toward::Down => Rect { y: pane.y + pane.h - h, h, ..pane },
    }
}

/// What is dropped on a pane.
enum Load<'a> {
    /// All panes of another tab.
    Tab(&'a Layout),
    /// A pane of the same one.
    Pane(u64),
}

/// The layout of a tab after something was dropped on that side of a pane, or what
/// happens instead. This decides what is shown, and then what is done.
fn landed(
    layout: &Layout,
    held: Load,
    at: u64,
    side: Toward,
    room: &Room,
) -> Result<Layout, Aim> {
    let (landed, mut smaller) = match held {
        Load::Tab(held) => {
            let mut landed = layout.clone();
            (landed.insert(at, held.clone(), side).then_some(landed), held.leaves())
        }
        Load::Pane(id) if id == at => return Err(Aim::Stay { at: None }),
        Load::Pane(id) => (layout.moved(id, at, side), vec![id]),
    };
    let landed = landed.ok_or(NOWHERE)?;
    if landed.same_places(layout) {
        return Err(Aim::Stay { at: Some((at, side)) });
    }
    smaller.push(at);
    if !room.fits(&landed, &smaller) {
        return Err(Aim::Nowhere { why: Some(Refusal::NoRoom), at: Some((at, side)) });
    }
    Ok(landed)
}

impl WinState {
    /// The button goes down on something that can be dragged.
    pub fn grab(&mut self, held: Held) {
        let tab = &self.tabs[self.active];
        // It may have ended since the last frame.
        if matches!(held, Held::Pane(id) if tab.pane(id).is_none()) {
            return;
        }
        let before = Before {
            order: self.tabs.iter().map(|tab| tab.id).collect(),
            selected: tab.id,
            recent: self.recent_tabs.clone(),
            pane: tab.active_pane,
            recent_panes: tab.recent_panes.clone(),
        };
        let stage = Stage::Pressed(self.mouse_pos.0, self.mouse_pos.1);
        let (in_list, aim) = match held {
            Held::Tab(_) | Held::Project(_) => (true, Aim::InList),
            Held::Pane(_) => (false, Aim::Stay { at: None }),
        };
        self.drag = Some(Drag { held, stage, in_list, aim, before });
        match held {
            Held::Tab(id) => self.select_tab_id(id),
            Held::Project(_) => {}
            Held::Pane(id) => self.focus_pane(id),
        }
    }

    /// The mouse is on this now, or on nothing that shows it.
    pub fn hover(&mut self, hit: Option<Hit>) {
        if hit != self.hovered {
            self.hovered = hit;
            self.window.request_redraw();
        }
    }

    fn select_tab_id(&mut self, id: TabId) {
        if let Some(index) = self.tab_index(id) {
            self.select_tab(index);
        }
    }

    fn tab_index(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    /// Whether something is being dragged. The mouse and the keys are for that
    /// then, and not for the programs.
    pub fn carrying(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.stage == Stage::Moving)
    }

    /// The same, or about to be: nothing may move under the user's hand.
    pub fn holding(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.stage != Stage::Over)
    }

    /// Whether what is held is over the list of tabs.
    pub fn over_list(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.in_list)
    }

    /// The mouse has moved with the button down.
    pub fn drag_to_mouse(&mut self) {
        let (x, y) = self.mouse_pos;
        let some_way = self.gfx.cell_h as f64 / 4.0;
        let Some(drag) = &mut self.drag else { return };
        if let Stage::Pressed(from_x, from_y) = drag.stage
            && (x - from_x).hypot(y - from_y) > some_way
        {
            drag.stage = Stage::Moving;
            self.hovered = None;
            self.window.request_redraw();
        }
        if drag.stage != Stage::Moving {
            return;
        }
        let (held, was_in_list, last) = (drag.held, drag.in_list, drag.aim);
        let in_list = self.near_list(held, was_in_list);
        if in_list != was_in_list {
            self.drag.as_mut().expect("it was just there").in_list = in_list;
            match held {
                Held::Tab(id) if in_list => self.select_tab_id(id),
                Held::Tab(_) | Held::Project(_) => self.put_back(),
                Held::Pane(_) => {}
            }
        }
        // The list stays where it is while another tab is selected for a while.
        self.scroll.held = !in_list;
        let aim = match held {
            Held::Pane(id) if in_list => self.aim_in_list(id),
            _ if in_list => Aim::InList,
            _ => self.aim(held, last),
        };
        self.drag.as_mut().expect("it was just there").aim = aim;
        self.arrange_list();
        self.set_cursor(match aim {
            Aim::Nowhere { .. } => CursorIcon::NoDrop,
            _ => CursorIcon::Grabbing,
        });
        if aim != Aim::InList {
            // The name of what is held goes along with the mouse.
            self.window.request_redraw();
        }
    }

    fn near_list(&self, held: Held, was: bool) -> bool {
        let (w, h) = self.gfx.size();
        let list = if self.sidebar_on {
            // Below it is the line at the bottom, where a hand easily gets to.
            Rect { x: 0.0, y: 0.0, w: self.sidebar_w(), h }
        } else {
            let h = self.areas().top.map_or(0.0, |top| top.h);
            Rect { x: 0.0, y: 0.0, w, h }
        };
        // For what trades places in it. Outside of the window, a pane goes nowhere.
        let trades = !matches!(held, Held::Pane(_));
        let stray = if was && trades { self.gfx.metrics().px(STRAY) } else { 0.0 };
        holds(grown(list, stray), self.mouse())
    }

    fn mouse(&self) -> (f32, f32) {
        (self.mouse_pos.0 as f32, self.mouse_pos.1 as f32)
    }

    /// Where the mouse is along the list.
    fn along_list(&self) -> f32 {
        let (x, y) = self.mouse();
        if self.sidebar_on { y } else { x }
    }

    /// Where a pane goes that is let go in the list.
    fn aim_in_list(&self, id: u64) -> Aim {
        let tab = &self.tabs[self.active];
        let Some(pane) = tab.pane(id).filter(|_| tab.panes.len() > 1) else { return NOWHERE };
        let (tabs, project) = (self.projects(), &pane.seen.project);
        let places = &self.picture.places;
        let at = self.along_list();
        match order::place_near(&tabs, &project, at, &places.tabs, &places.projects) {
            Some(place) => {
                // Next to one of its own project, if there is one.
                let after = place > 0 && (tabs[place - 1] == project || !tabs.contains(&project));
                Aim::Tab { next_to: self.tabs[place - usize::from(after)].id, after }
            }
            None => NOWHERE,
        }
    }

    /// What letting go over the panes would do. `last` is what it was before.
    fn aim(&self, held: Held, last: Aim) -> Aim {
        let refused = |why| Aim::Nowhere { why: Some(why), at: None };
        if !holds(self.areas().main, self.mouse()) {
            return NOWHERE;
        }
        let tab = &self.tabs[self.active];
        let load = match held {
            Held::Project(_) => return refused(Refusal::Project),
            Held::Tab(id) if id == tab.id => return refused(Refusal::Itself),
            Held::Tab(id) => match self.tab_index(id) {
                Some(index) => Load::Tab(&self.tabs[index].layout),
                None => return NOWHERE,
            },
            Held::Pane(id) => Load::Pane(id),
        };
        let last = match last {
            Aim::Pane { at, side } => Some((at, side)),
            Aim::Stay { at } | Aim::Nowhere { at, .. } => at,
            Aim::InList | Aim::Tab { .. } => None,
        };
        // The edge around the panes belongs to the nearest one.
        let area = self.content_rect();
        let (x, y) = self.mouse();
        let x = x.clamp(area.x, area.x + (area.w - 1.0).max(0.0));
        let y = y.clamp(area.y, area.y + (area.h - 1.0).max(0.0));
        let (parts, _) = tab.pane_rects(area);
        let sticky = self.gfx.metrics().px(STICKY);
        let under = pane_under(&parts, (x, y), last.map(|(id, _)| id), sticky);
        let Some((at, part)) = under else { return NOWHERE };
        let last = last.filter(|(id, _)| *id == at).map(|(_, side)| side);
        let side = side_of(part, (x, y), last);
        match landed(&tab.layout, load, at, side, &self.room()) {
            Ok(_) => Aim::Pane { at, side },
            Err(instead) => instead,
        }
    }

    /// Bring what is dragged in the list to where the mouse is, as far as it is
    /// known where the others are. The list may also have moved below the mouse.
    pub fn arrange_list(&mut self) {
        let Some(drag) = self.drag.as_ref().filter(|drag| drag.in_list) else { return };
        // The settings may have put the list somewhere else.
        if drag.stage != Stage::Moving || !self.near_list(drag.held, true) {
            return;
        }
        let dragged = match drag.held {
            Held::Tab(id) => self.tab_index(id).map(Dragged::Tab),
            Held::Project(id) => self.tab_index(id).map(Dragged::Project),
            Held::Pane(id) => {
                let (last, aim) = (drag.aim, self.aim_in_list(id));
                if last != NOWHERE && aim != last {
                    self.drag.as_mut().expect("it was just there").aim = aim;
                    self.window.request_redraw();
                }
                None
            }
        };
        let Some(dragged) = dragged else { return };
        let at = self.along_list();
        let places = &self.picture.places;
        let order = order::drag(&self.projects(), dragged, at, &places.tabs, &places.projects);
        if let Some(order) = order {
            self.reorder(&order);
        }
    }

    /// Put the tabs back in the order they had, and select what was.
    fn put_back(&mut self) {
        let Some(Drag { before, .. }) = &self.drag else { return };
        let (selected, mut recent) = (before.selected, before.recent.clone());
        let (pane, mut recent_panes) = (before.pane, before.recent_panes.clone());
        let now: Vec<TabId> = self.tabs.iter().map(|tab| tab.id).collect();
        let order = order::put_back(&now, &before.order);
        if !order.is_sorted() {
            self.reorder(&order);
        }
        self.select_tab_id(selected);
        recent.keep(&now);
        recent.forget(self.tabs[self.active].id);
        self.recent_tabs = recent;
        let tab = &mut self.tabs[self.active];
        if tab.id == selected && tab.pane(pane).is_some() {
            recent_panes.keep(&tab.layout.leaves());
            tab.active_pane = pane;
            tab.recent_panes = recent_panes;
            self.after_pane_focus();
        }
        self.window.request_redraw();
    }

    /// Give up: everything goes back to where it was.
    pub fn cancel_drag(&mut self) {
        if self.carrying() {
            self.put_back();
            self.let_go();
        }
        if let Some(drag) = &mut self.drag {
            drag.stage = Stage::Over;
        }
    }

    fn let_go(&mut self) {
        self.scroll.held = false;
        self.hovered = None;
        self.set_cursor(CursorIcon::Default);
        self.window.request_redraw();
    }

    /// The same if the button may never come up.
    pub fn abandon_drag(&mut self) {
        self.cancel_drag();
        self.drag = None;
    }

    /// Things may be somewhere else now, or gone.
    pub fn unaim(&mut self) {
        let Some(drag) = &mut self.drag else { return };
        if drag.aim != Aim::InList {
            drag.aim = NOWHERE;
        }
        let there = match drag.held {
            Held::Tab(id) | Held::Project(id) => self.tab_index(id).is_some(),
            Held::Pane(id) => {
                let tab = &self.tabs[self.active];
                tab.pane(id).is_some() && tab.panes.len() > 1
            }
        };
        if !there {
            self.cancel_drag();
        }
        self.window.request_redraw();
    }

    /// The button comes up.
    pub fn drop_held(&mut self) {
        if !self.carrying() {
            self.drag = None;
            return;
        }
        let done = match self.drag.as_ref().map(|drag| (drag.held, drag.aim)) {
            Some((_, Aim::InList | Aim::Stay { .. })) => true,
            Some((Held::Tab(id), Aim::Pane { at, side })) => self.join_tab(id, at, side),
            Some((Held::Pane(id), Aim::Pane { at, side })) => self.move_pane(id, at, side),
            Some((Held::Pane(id), Aim::Tab { next_to, after })) => {
                let place = self.tab_index(next_to).map(|index| index + usize::from(after));
                self.drag = None;
                self.break_pane(id, place)
            }
            _ => false,
        };
        if !done {
            self.cancel_drag();
        }
        self.drag = None;
        self.let_go();
    }

    /// Move a pane of the selected tab to that side of another one. Returns whether
    /// that was possible.
    fn move_pane(&mut self, id: u64, at: u64, side: Toward) -> bool {
        let layout = &self.tabs[self.active].layout;
        let Ok(layout) = landed(layout, Load::Pane(id), at, side, &self.room()) else {
            return false;
        };
        self.change_layout(|tab, _| {
            tab.layout = layout;
            tab.focus_pane(id);
        });
        true
    }

    /// Move all panes of a tab into the selected one, to that side of a pane.
    /// Returns whether that was possible.
    fn join_tab(&mut self, id: TabId, at: u64, side: Toward) -> bool {
        let Some(from) = self.tab_index(id).filter(|from| *from != self.active) else {
            return false;
        };
        let layout = &self.tabs[self.active].layout;
        let held = Load::Tab(&self.tabs[from].layout);
        let Ok(layout) = landed(layout, held, at, side, &self.room()) else {
            return false;
        };
        let held = self.tabs.remove(from);
        if from < self.active {
            self.active -= 1;
        }
        self.picture.forget_tabs();
        self.recent_tabs.forget(id);
        self.renaming.take_if(|renaming| renaming.tab == id);
        let tab = &mut self.tabs[self.active];
        tab.layout = layout;
        tab.zoomed = false;
        tab.panes.extend(held.panes);
        tab.focus_pane(held.active_pane);
        self.panes_moved();
        true
    }

    /// For the line at the bottom.
    pub fn drag_hints(&self) -> Hints {
        let Some(drag) = &self.drag else { return Hints::new() };
        self.lang.drag_hints(match drag.aim {
            Aim::InList => Ok(self.lang.put_here()),
            Aim::Tab { .. } => Ok(self.lang.make_tab()),
            Aim::Pane { side, .. } => Ok(drag.held.to_side(side, self.lang)),
            Aim::Stay { .. } => Ok(self.lang.stay()),
            Aim::Nowhere { why, .. } => Err(why),
        })
    }

    /// Whether this tab is somewhere else for now.
    pub fn is_gone(&self, index: usize) -> bool {
        let away = self.drag.as_ref().filter(|drag| drag.stage == Stage::Moving && !drag.in_list);
        away.is_some_and(|drag| match drag.held {
            Held::Tab(id) => self.tabs[index].id == id,
            Held::Project(id) => {
                let held = self.tabs.iter().find(|tab| tab.id == id);
                held.is_some_and(|tab| tab.project == self.tabs[index].project)
            }
            Held::Pane(_) => false,
        })
    }

    /// The same for a pane.
    pub fn is_pane_gone(&self, id: u64) -> bool {
        let moving = self.drag.as_ref().filter(|drag| drag.stage == Stage::Moving);
        moving.is_some_and(|drag| drag.held == Held::Pane(id))
    }

    /// What is drawn over everything else for it.
    pub fn carried(&self) -> Option<Carried> {
        let drag = self.drag.as_ref().filter(|drag| drag.stage == Stage::Moving)?;
        if drag.aim == Aim::InList {
            return None;
        }
        let tab = |id: TabId| self.tabs.iter().find(|tab| tab.id == id);
        let pane = |id: u64| self.tabs[self.active].pane(id);
        let (name, state, color) = match drag.held {
            Held::Tab(id) => tab(id).map(|tab| (self.name_in_list(tab), tab.state(), tab.color()))?,
            Held::Project(id) => tab(id).map(|tab| (tab.project.name(), State::Idle, tab.color()))?,
            Held::Pane(id) => pane(id).map(|pane| (pane.row_name(), pane.state(), pane.seen.color))?,
        };
        let ((parts, _), frames) = (self.active_layout(), self.frames());
        let part = |id: u64| parts.iter().find(|(other, _)| *other == id).map(|(_, part)| *part);
        let zone = |at: u64, side, text| Some((half(frames.frame(part(at)?), side), text));
        let zone = match drag.aim {
            Aim::InList | Aim::Tab { .. } | Aim::Stay { at: None } => None,
            Aim::Pane { at, side } => zone(at, side, drag.held.to_side(side, self.lang)),
            Aim::Stay { at: Some((at, side)) } => zone(at, side, self.lang.stay()),
            Aim::Nowhere { why, at } => why.and_then(|why| {
                let text = self.lang.refusal(why);
                match at {
                    Some((at, side)) => zone(at, side, text),
                    None => Some((self.content_rect(), text)),
                }
            }),
        };
        let trace = match drag.held {
            Held::Pane(id) => part(id).map(|part| frames.text(part)),
            Held::Tab(_) | Held::Project(_) => None,
        };
        let gap = match (drag.held, drag.aim) {
            (Held::Pane(id), Aim::Tab { next_to, after }) => {
                let own = tab(next_to)?.project == pane(id)?.seen.project;
                Some(Gap { tab: self.tab_index(next_to)?, after, own })
            }
            _ => None,
        };
        let fits = matches!(drag.aim, Aim::Pane { .. } | Aim::Tab { .. });
        let nowhere = matches!(drag.aim, Aim::Nowhere { at: None, .. });
        Some(Carried { at: self.mouse(), name, state, color, trace, zone, gap, fits, nowhere })
    }
}

impl Held {
    /// What dropping it on that side of a pane does.
    fn to_side(self, side: Toward, lang: Lang) -> &'static str {
        match self {
            Held::Pane(_) => lang.move_to(side),
            Held::Tab(_) | Held::Project(_) => lang.split_to(side),
        }
    }
}

/// A place in the list, next to one of the tabs.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Gap {
    tab: usize,
    after: bool,
    /// That tab is of the same project.
    own: bool,
}

impl Gap {
    /// Where it is along the list. If that is not in view, at the end it is behind.
    fn at(&self, places: &Places) -> Option<f32> {
        let (start, end) = *places.tabs.get(self.tab)?;
        let at = match (self.after, self.own) {
            (true, _) => end,
            (false, true) => start,
            // Before the name of the first project.
            (false, false) => places.projects.first()?.0,
        };
        let (from, to) = places.shown;
        Some(at.min(to).max(from))
    }
}

/// What is dragged, away from the list.
#[derive(Clone, PartialEq, Debug)]
pub struct Carried {
    /// Where the mouse is.
    pub at: (f32, f32),
    pub name: String,
    pub state: State,
    /// Of its project.
    pub color: Hue,
    /// The terminal of a pane that is still there until it is let go.
    pub trace: Option<Rect>,
    /// Where it goes, and what that does or why it does not go there.
    pub zone: Option<(Rect, &'static str)>,
    /// The same in the list.
    pub gap: Option<Gap>,
    /// Whether letting go changes anything.
    pub fits: bool,
    /// There is no such place at all, whichever pane the mouse is on.
    pub nowhere: bool,
}

impl Carried {
    pub fn draw(&self, areas: &Areas, theme: &Theme, c: &mut Canvas) {
        let tint = theme.tint(self.color);
        c.next_layer();
        if let Some(terminal) = self.trace {
            c.veil(terminal, theme.bg, 0.6, 0.0);
        }
        if let Some((zone, text)) = self.zone {
            draw_zone(zone, text, self.fits, !self.nowhere, tint, theme, c);
        }
        if let Some(at) = self.gap.and_then(|gap| gap.at(&c.picture.places)) {
            draw_gap(at, areas, tint, theme, c);
        }
        c.next_layer();
        self.draw_name(areas.popups(), tint, theme, c);
    }

    /// The name next to the mouse, where it does not hide what the mouse is on, nor
    /// the line at the bottom.
    fn draw_name(&self, room: Rect, tint: &Tint, theme: &Theme, c: &mut Canvas) {
        let (padding, h) = (c.px(13.0), c.px(34.0));
        let mark_w = if self.state == State::Idle { 0.0 } else { c.px(21.0) };
        let most = c.px(252.0).min(room.w * 0.6) - 2.0 * padding - mark_w;
        let name_w = c.width(&self.name, Font::NORMAL).min(most).max(0.0);
        let w = (name_w + mark_w + 2.0 * padding).round();
        let (x, y) = self.at;
        let (right, below) = (x + c.px(14.0), y + c.px(14.0));
        let (left, above) = (x - c.px(8.0) - w, y - c.px(8.0) - h);
        let end = (room.x + room.w, room.y + room.h);
        let rect = Rect {
            x: if right + w <= end.0 { right } else { left.min(end.0 - w) }.max(room.x).round(),
            y: if below + h <= end.1 { below } else { above.min(end.1 - h) }.max(room.y).round(),
            w,
            h,
        };
        let (color, ink) =
            if self.fits { (tint.held, tint.held_ink) } else { (theme.panel, theme.soft_text) };
        c.glow(rect, [0; 3], 0.42, c.px(20.0));
        c.round(rect, color, c.px(7.0));
        if !self.fits {
            c.frame(rect, theme.line, c.m.thin(), c.px(7.0));
        }
        let middle = rect.y + h / 2.0;
        let left = rect.x + padding;
        draw_state(self.state, left + c.px(5.5), middle, None, tint, theme, c);
        c.text(&self.name, Font::NORMAL, ink, left + mark_w, middle, name_w + 1.0);
    }
}

/// A place where something goes when it is let go, and what that does. If it does not go
/// there, why not.
pub fn draw_zone(
    zone: Rect,
    text: &str,
    fits: bool,
    outlined: bool,
    tint: &Tint,
    theme: &Theme,
    c: &mut Canvas,
) {
    // Inside of the frame of the pane, if it is not too small for that.
    let inset = c.px(8.0).min(zone.w * 0.1).min(zone.h * 0.1).round();
    let zone = grown(zone, -inset);
    let radius = c.px(5.0);
    let (plate, ink, line) = if fits {
        c.veil(zone, tint.color, theme.veil, radius);
        (tint.zone, tint.zone_ink, tint.color)
    } else {
        (theme.panel, theme.text, theme.soft_text)
    };
    if outlined {
        c.dashes(zone, line, c.m.thick(), radius);
    }
    let (padding, h) = (c.px(10.0), c.px(26.0));
    let text_w = c.width(text, Font::BOLD).min(zone.w - 2.0 * padding);
    if text_w < c.m.cell.0 * 3.0 || zone.h < h + c.px(4.0) {
        return;
    }
    // The text of the terminal would run into it.
    let plate_rect = Rect {
        x: (zone.x + (zone.w - text_w) / 2.0 - padding).round(),
        y: (zone.y + (zone.h - h) / 2.0).round(),
        w: (text_w + 2.0 * padding).round(),
        h,
    };
    c.round(plate_rect, plate, radius);
    let middle = plate_rect.y + h / 2.0;
    c.text(text, Font::BOLD, ink, plate_rect.x + padding, middle, text_w + 1.0);
}

/// A line between two tabs, where another one goes.
fn draw_gap(at: f32, areas: &Areas, tint: &Tint, theme: &Theme, c: &mut Canvas) {
    let (line, around, end) = (c.px(3.0), c.px(2.0), c.px(6.0));
    let along = |thick: f32| (at - thick / 2.0).round();
    let line_at = |thick: f32| match (areas.sidebar, areas.top) {
        (Some(list), _) => {
            Rect { x: list.x + end, y: along(thick), w: list.w - 2.0 * end, h: thick }
        }
        (None, top) => {
            let bar = top.unwrap_or(areas.window);
            let edge = c.m.px(3.0);
            Rect { x: along(thick).max(bar.x), y: bar.y + edge, w: thick, h: bar.h - 2.0 * edge }
        }
    };
    // The selected tab next to it may have the same color.
    let (behind, front) = (line_at(line + 2.0 * around), line_at(line));
    c.fill(behind, theme.sidebar);
    c.round(front, tint.color, line / 2.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::tests::metrics;
    use crate::chrome::tests::{SIZES, check, draw};
    use crate::lang::Lang;
    use crate::pane::{DIVIDER_PX, MIN_PANE, SplitDir};

    const PANE: Rect = Rect { x: 100.0, y: 50.0, w: 800.0, h: 400.0 };
    const SIDES: [Toward; 4] = [Toward::Left, Toward::Right, Toward::Up, Toward::Down];

    /// The sides that the mouse chooses on its way.
    fn way(pane: Rect, points: impl Iterator<Item = (f32, f32)>) -> Vec<Toward> {
        let mut sides: Vec<Toward> = Vec::new();
        for (x, y) in points {
            let at = (pane.x + x * pane.w, pane.y + y * pane.h);
            let side = side_of(pane, at, sides.last().copied());
            if sides.last() != Some(&side) {
                sides.push(side);
            }
        }
        sides
    }

    #[test]
    fn the_nearest_side_is_the_one() {
        use Toward::*;
        for pane in [PANE, Rect { w: 90.0, ..PANE }, Rect { h: 30.0, ..PANE }] {
            for (x, y, side) in
                [(0.1, 0.5, Left), (0.9, 0.4, Right), (0.5, 0.1, Up), (0.6, 0.95, Down), (0.3, 0.45, Left)]
            {
                assert_eq!(way(pane, [(x, y)].into_iter()), [side], "{x}, {y}");
            }
        }
        // A pane without a size is no reason to panic.
        side_of(Rect { w: 0.0, h: 0.0, ..PANE }, (100.0, 50.0), None);
    }

    #[test]
    fn a_hand_that_shakes_does_not_change_the_side() {
        use Toward::*;
        // Around the line between two sides, and around the middle.
        let shaking = |x: f32, y: f32| {
            (0..40).map(move |i| (x + [0.012, -0.012][i % 2], y + [-0.012, 0.012][i / 2 % 2]))
        };
        for (x, y) in [(0.25, 0.25), (0.8, 0.2), (0.5, 0.5), (0.4, 0.6)] {
            assert_eq!(way(PANE, shaking(x, y)).len(), 1, "{x}, {y}");
        }
        // Someone who means it gets there.
        let around = (0..=100).map(|i| i as f32 / 100.0);
        assert_eq!(way(PANE, around.clone().map(|x| (x, 0.5))), [Left, Right]);
        assert_eq!(way(PANE, around.map(|x| (x, 0.2))), [Left, Up, Right]);
    }

    #[test]
    fn the_pane_changes_a_little_after_its_edge() {
        let panes = [(1, Rect { w: 300.0, ..PANE }), (2, Rect { x: 402.0, w: 498.0, ..PANE })];
        let under = |x: f32, last| pane_under(&panes, (x, 100.0), last, 6.0).map(|(id, _)| id);
        assert_eq!((under(399.0, None), under(402.0, None)), (Some(1), Some(2)));
        assert_eq!((under(404.0, Some(1)), under(397.0, Some(2))), (Some(1), Some(2)));
        assert_eq!((under(410.0, Some(1)), under(390.0, Some(2))), (Some(2), Some(1)));
        // Between the two, and where there is none.
        assert_eq!((under(401.0, None), under(401.0, Some(2))), (None, Some(2)));
        assert_eq!((under(99.0, None), under(500.0, Some(9))), (None, Some(2)));
    }

    #[test]
    fn half_of_a_pane_is_on_its_side() {
        for side in SIDES {
            let half = half(PANE, side);
            assert_eq!(half.within(PANE), half, "{side:?}");
            assert_eq!(half.w * half.h, PANE.w * PANE.h / 2.0);
            let middle = (half.x + half.w / 2.0, half.y + half.h / 2.0);
            assert_eq!(side_of(PANE, middle, None), side);
        }
    }

    /// Numbers that only look random, the same ones every time.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as usize % n
        }

        /// A tab with that many panes, whose ids start at `first`.
        fn layout(&mut self, first: u64, panes: u64) -> Layout {
            let mut layout = Layout::Leaf(first);
            for id in first + 1..first + panes {
                let leaves = layout.leaves();
                let dir = [SplitDir::SideBySide, SplitDir::Stacked][self.below(2)];
                layout.split(leaves[self.below(leaves.len())], id, dir);
            }
            layout
        }
    }

    fn room(w: f32, h: f32) -> Room {
        Room { area: Rect { x: 300.0, y: 0.0, w, h }, cell: (9.0, 20.0), extra: (32.0, 40.0) }
    }

    /// The panes cover the room, and no other place, whatever has been done.
    fn check_places(layout: &Layout, room: &Room) {
        let (parts, dividers) = layout.pane_rects(room.area);
        let size = |rect: &Rect| rect.w * rect.h;
        let all: f32 = parts.iter().map(|(_, part)| size(part)).sum();
        let between: f32 = dividers.iter().map(|divider| size(&divider.rect)).sum();
        assert!((all + between - size(&room.area)).abs() < DIVIDER_PX, "{all} + {between}");
        for (i, (_, a)) in parts.iter().enumerate() {
            for (_, b) in &parts[i + 1..] {
                assert_eq!(size(&a.within(*b)), 0.0);
            }
        }
    }

    #[test]
    fn no_pane_is_lost_or_doubled() {
        let mut dice = Dice(7);
        let (mut done, mut refused) = (0, 0);
        for _ in 0..3000 {
            let (panes, others) = (1 + dice.below(6) as u64, 1 + dice.below(4) as u64);
            let (tab, held) = (dice.layout(1, panes), dice.layout(100, others));
            let room = room(300.0 + dice.below(2200) as f32, 150.0 + dice.below(1300) as f32);
            let (at, side) = (1 + dice.below(panes as usize) as u64, SIDES[dice.below(4)]);
            match landed(&tab, Load::Tab(&held), at, side, &room) {
                Err(instead) => {
                    let at = Some((at, side));
                    assert_eq!(instead, Aim::Nowhere { why: Some(Refusal::NoRoom), at });
                    refused += 1;
                }
                Ok(layout) => {
                    done += 1;
                    let mut ids = layout.leaves();
                    ids.sort();
                    assert!(ids.into_iter().eq((1..=panes).chain(100..100 + others)));
                    check_places(&layout, &room);
                    // What came in is still together, in its own order.
                    let leaves = layout.leaves();
                    let first = leaves.iter().position(|id| *id >= 100).unwrap();
                    assert_eq!(leaves[first..first + others as usize], held.leaves());
                    let (parts, _) = layout.pane_rects(room.area);
                    for (id, part) in parts.iter().filter(|(id, _)| *id >= 100 || *id == at) {
                        let columns = (part.w - room.extra.0) / room.cell.0;
                        let rows = (part.h - room.extra.1) / room.cell.1;
                        assert!(columns >= MIN_PANE.0 && rows >= MIN_PANE.1, "{id}: {part:?}");
                    }
                }
            }
        }
        assert!(done > 500 && refused > 500, "{done}, {refused}");
    }

    #[test]
    fn a_pane_that_is_gone_is_no_place() {
        let (tab, held) = (Layout::Leaf(1), Layout::Leaf(2));
        for load in [Load::Tab(&held), Load::Pane(1), Load::Pane(3)] {
            assert_eq!(landed(&tab, load, 9, Toward::Left, &room(900.0, 700.0)), Err(NOWHERE));
        }
    }

    #[test]
    fn a_pane_goes_anywhere_in_its_tab() {
        let mut dice = Dice(11);
        let (mut done, mut stayed, mut refused) = (0, 0, 0);
        for _ in 0..3000 {
            let panes = 2 + dice.below(6) as u64;
            let tab = dice.layout(1, panes);
            let room = room(300.0 + dice.below(2200) as f32, 150.0 + dice.below(1300) as f32);
            let mut any = || 1 + dice.below(panes as usize) as u64;
            let (id, at) = (any(), any());
            let side = SIDES[dice.below(4)];
            match landed(&tab, Load::Pane(id), at, side, &room) {
                Ok(layout) => {
                    done += 1;
                    let mut ids = layout.leaves();
                    ids.sort();
                    assert!(ids.into_iter().eq(1..=panes));
                    check_places(&layout, &room);
                    assert!(id != at && !layout.same_places(&tab));
                    assert!(room.fits(&layout, &[id, at]));
                    // It has gone there, and is there now.
                    let again = landed(&layout, Load::Pane(id), at, side, &room);
                    assert_eq!(again, Err(Aim::Stay { at: Some((at, side)) }));
                }
                Err(Aim::Stay { at: place }) => {
                    stayed += 1;
                    assert_eq!(place.is_none(), id == at);
                }
                Err(instead) => {
                    let at = Some((at, side));
                    assert_eq!(instead, Aim::Nowhere { why: Some(Refusal::NoRoom), at });
                    refused += 1;
                }
            }
        }
        assert!(done > 300 && stayed > 300 && refused > 300, "{done}, {stayed}, {refused}");
    }

    #[test]
    fn the_line_in_the_list_stays_in_view() {
        let places = Places {
            tabs: vec![(30.0, 60.0), (60.0, 90.0), (120.0, 150.0)],
            projects: vec![(0.0, 90.0), (90.0, 150.0)],
            shown: (20.0, 100.0),
        };
        let at = |tab, after, own| Gap { tab, after, own }.at(&places);
        assert_eq!((at(0, true, true), at(1, false, true)), (Some(60.0), Some(60.0)));
        assert_eq!((at(0, false, false), at(2, true, true)), (Some(20.0), Some(100.0)));
        assert_eq!(at(3, true, true), None);
    }

    #[test]
    fn what_is_dragged_stays_in_the_window() {
        for lang in [Lang::En, Lang::Ja] {
            for (w, h) in SIZES {
                for scale in [1.0, 1.5, 2.0] {
                    for (x, y) in [(0.0, 0.0), (0.5, 0.4), (0.99, 0.99), (-0.5, 0.5), (2.0, 3.0)] {
                        for (fits, text) in [
                            (true, lang.split_to(Toward::Right)),
                            (false, lang.refusal(Refusal::Itself)),
                        ] {
                            let area = Rect { x: 0.0, y: 0.0, w: w * scale, h: h * scale };
                            let carried = Carried {
                                at: (area.w * x, area.h * y),
                                name: "とても長い名前のタブ and more of it".into(),
                                state: State::Working,
                                color: Hue::Project(1),
                                trace: Some(half(area, Toward::Left)),
                                zone: Some((half(area, Toward::Right), text)),
                                gap: Some(Gap { tab: 0, after: true, own: true }),
                                fits,
                                nowhere: !fits,
                            };
                            let areas = Areas::of((area.w, area.h), None, 0, &metrics(scale));
                            let picture = draw(w, h, scale, |_, theme, c| {
                                c.picture.places.tab(0.0, 90.0);
                                carried.draw(&areas, theme, c);
                            });
                            check(&picture, w.max(80.0), scale);
                            // The line at the bottom says what letting go does.
                            let mut labels = picture.layers.iter().flat_map(|layer| &layer.labels);
                            let end = areas.status.y;
                            assert!(end < 60.0 * scale || labels.all(|label| label.middle < end));
                            assert!(picture.hits.is_empty(), "it is not for clicks");
                        }
                    }
                }
            }
        }
    }
}
