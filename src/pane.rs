//! Pane split layout: a binary tree of splits resolved to pixel rects.
//! Pure geometry — no sessions or rendering here.
//!
//! What moves panes around in a tab follows tmux (3.6: `layout.c`,
//! `layout-set.c` and the `cmd-*-pane.c` files). A split there can have any
//! number of parts, where this tree nests one split of the same direction in
//! another. So "the parts of a split" below are what a whole run of such
//! splits divides its room into: three panes side by side are three parts,
//! however they are nested.

/// How a split divides its region.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SplitDir {
    /// Panes side by side (vertical divider line). Cmd+D.
    SideBySide,
    /// Panes stacked on top of each other (horizontal divider line). Cmd+Shift+D.
    Stacked,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A way to go from a pane, or to move one of its edges.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Toward {
    Left,
    Right,
    Up,
    Down,
}

impl Toward {
    /// The splits it crosses.
    fn along(self) -> SplitDir {
        match self {
            Self::Left | Self::Right => SplitDir::SideBySide,
            Self::Up | Self::Down => SplitDir::Stacked,
        }
    }

    fn forward(self) -> bool {
        matches!(self, Self::Right | Self::Down)
    }
}

/// The ready-made layouts of tmux, in the order `next` goes through them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Arrangement {
    /// All side by side.
    EvenHorizontal,
    /// All stacked.
    EvenVertical,
    /// The first at the top, the others side by side below it.
    MainHorizontal,
    /// The first on the left, the others stacked next to it.
    MainVertical,
    Tiled,
}

impl Arrangement {
    pub const ALL: [Self; 5] = [
        Self::EvenHorizontal,
        Self::EvenVertical,
        Self::MainHorizontal,
        Self::MainVertical,
        Self::Tiled,
    ];

    /// The one after `last`, the one a tab got before.
    pub fn next(last: Option<Self>) -> Self {
        let last = last.and_then(|last| Self::ALL.iter().position(|&a| a == last));
        Self::ALL[last.map_or(0, |i| (i + 1) % Self::ALL.len())]
    }
}

/// The room a layout is in, and the size of a character cell there.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    pub area: Rect,
    pub cell: (f32, f32),
    /// How much more a pane takes than its cells.
    pub extra: (f32, f32),
}

/// The smallest pane that moving an edge or a pane leaves, in columns and rows.
pub const MIN_PANE: (f32, f32) = (8.0, 3.0);

/// How large the main pane is, in columns and rows (tmux's `main-pane-width`
/// and `main-pane-height`).
const MAIN_PANE: (f32, f32) = (80.0, 24.0);

impl Room {
    /// `cells` columns or rows in pixels.
    fn px(&self, cells: (f32, f32), along: SplitDir) -> f32 {
        match along {
            SplitDir::SideBySide => cells.0 * self.cell.0,
            SplitDir::Stacked => cells.1 * self.cell.1,
        }
    }

    /// A pane with that many columns or rows.
    fn pane_px(&self, cells: (f32, f32), along: SplitDir) -> f32 {
        let extra = match along {
            SplitDir::SideBySide => self.extra.0,
            SplitDir::Stacked => self.extra.1,
        };
        self.px(cells, along) + extra
    }

    /// Whether these panes of a layout have the smallest size at least.
    pub fn fits(&self, layout: &Layout, panes: &[u64]) -> bool {
        let least = |along| self.pane_px(MIN_PANE, along);
        let (w, h) = (least(SplitDir::SideBySide), least(SplitDir::Stacked));
        let (parts, _) = layout.pane_rects(self.area);
        parts.iter().all(|(id, part)| !panes.contains(id) || part.w >= w && part.h >= h)
    }

    /// The share of the room that the main pane gets. The others keep the
    /// smallest size at least.
    fn main_share(&self, along: SplitDir) -> f32 {
        let len = length(self.area, along);
        let most = (len - DIVIDER_PX - self.pane_px(MIN_PANE, along)).max((len - DIVIDER_PX) / 2.0);
        (self.pane_px(MAIN_PANE, along).min(most) + DIVIDER_PX / 2.0) / len
    }
}

fn length(rect: Rect, along: SplitDir) -> f32 {
    match along {
        SplitDir::SideBySide => rect.w,
        SplitDir::Stacked => rect.h,
    }
}

impl Rect {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x as f64
            && x < (self.x + self.w) as f64
            && y >= self.y as f64
            && y < (self.y + self.h) as f64
    }

    /// The part of it inside another one. It may be empty.
    pub fn within(&self, other: Rect) -> Rect {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let right = (self.x + self.w).min(other.x + other.w);
        let bottom = (self.y + self.h).min(other.y + other.h);
        Rect { x, y, w: (right - x).max(0.0), h: (bottom - y).max(0.0) }
    }
}

/// Total thickness of the gap between two panes.
pub const DIVIDER_PX: f32 = 2.0;

/// Binary split tree; leaves are pane ids.
#[derive(Clone, Debug, PartialEq)]
pub enum Layout {
    Leaf(u64),
    Split { dir: SplitDir, ratio: f32, a: Box<Layout>, b: Box<Layout> },
}

/// A divider between two pane groups: where it is drawn/grabbed, and the
/// region of its split (for turning a mouse position back into a ratio).
#[derive(Clone, Debug)]
pub struct Divider {
    /// Path from the root to the split node (false = a side, true = b side).
    pub path: Vec<bool>,
    pub dir: SplitDir,
    pub rect: Rect,
    pub region: Rect,
}

impl Layout {
    /// First pane in visual order.
    pub fn first(&self) -> u64 {
        match self {
            Layout::Leaf(id) => *id,
            Layout::Split { a, .. } => a.first(),
        }
    }

    /// Pane ids in visual order (a before b).
    pub fn leaves(&self) -> Vec<u64> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<u64>) {
        match self {
            Layout::Leaf(id) => out.push(*id),
            Layout::Split { a, b, .. } => {
                a.collect(out);
                b.collect(out);
            }
        }
    }

    /// Replace Leaf(`at`) with a split holding `at` and `new_id`.
    pub fn split(&mut self, at: u64, new_id: u64, dir: SplitDir) -> bool {
        let side = match dir {
            SplitDir::SideBySide => Toward::Right,
            SplitDir::Stacked => Toward::Down,
        };
        self.insert(at, Layout::Leaf(new_id), side)
    }

    /// Put another layout, as it is, on that side of the pane `at`. Each gets
    /// half of the room that pane had. Returns whether it was there.
    pub fn insert(&mut self, at: u64, other: Layout, side: Toward) -> bool {
        match self {
            Layout::Leaf(id) if *id == at => {
                let (there, other) = (Box::new(Layout::Leaf(at)), Box::new(other));
                let (a, b) = if side.forward() { (there, other) } else { (other, there) };
                *self = Layout::Split { dir: side.along(), ratio: 0.5, a, b };
                true
            }
            Layout::Leaf(_) => false,
            Layout::Split { a, b, .. } => {
                (if a.contains(at) { a } else { b }).insert(at, other, side)
            }
        }
    }

    /// The layout after a pane has gone to that side of another one. None if one
    /// of them is not there.
    pub fn moved(&self, id: u64, at: u64, side: Toward) -> Option<Layout> {
        let mut layout = self.clone();
        let pane = layout.break_out(id)?;
        layout.insert(at, pane, side).then_some(layout)
    }

    /// Whether every pane is in the same place, whatever the sizes: the parts of
    /// each split are the same, in the same order.
    pub fn same_places(&self, other: &Layout) -> bool {
        match (self, other) {
            (Layout::Leaf(one), Layout::Leaf(other)) => one == other,
            (Layout::Split { dir, .. }, Layout::Split { dir: also, .. }) if dir == also => {
                let (mut ours, mut theirs) = (Vec::new(), Vec::new());
                self.parts(*dir, 0.0, &mut ours);
                other.parts(*dir, 0.0, &mut theirs);
                let mut pairs = ours.iter().zip(&theirs);
                ours.len() == theirs.len() && pairs.all(|((a, _), (b, _))| a.same_places(b))
            }
            _ => false,
        }
    }

    /// Remove a leaf, collapsing its parent split. The last remaining leaf
    /// cannot be removed (returns false) — dropping the tab is the caller's
    /// job then.
    pub fn remove(&mut self, id: u64) -> bool {
        match self {
            Layout::Leaf(_) => false,
            Layout::Split { a, b, .. } => {
                if matches!(**a, Layout::Leaf(x) if x == id) {
                    *self = std::mem::replace(&mut **b, Layout::Leaf(0));
                    return true;
                }
                if matches!(**b, Layout::Leaf(x) if x == id) {
                    *self = std::mem::replace(&mut **a, Layout::Leaf(0));
                    return true;
                }
                a.remove(id) || b.remove(id)
            }
        }
    }

    fn contains(&self, id: u64) -> bool {
        match self {
            Layout::Leaf(leaf) => *leaf == id,
            Layout::Split { a, b, .. } => a.contains(id) || b.contains(id),
        }
    }

    /// Take a pane out, into a layout of its own. None if it is not there or
    /// the only one.
    pub fn break_out(&mut self, id: u64) -> Option<Layout> {
        self.remove(id).then_some(Layout::Leaf(id))
    }

    /// Put these panes into the places there are, in visual order.
    fn seat(&mut self, ids: &mut std::vec::IntoIter<u64>) {
        match self {
            Layout::Leaf(id) => *id = ids.next().unwrap_or(*id),
            Layout::Split { a, b, .. } => {
                a.seat(ids);
                b.seat(ids);
            }
        }
    }

    /// The same places with other panes in them, in visual order.
    pub fn with_panes(mut self, ids: Vec<u64>) -> Self {
        self.seat(&mut ids.into_iter());
        self
    }

    /// Panes of the same size next to each other. There has to be one at least.
    pub fn side_by_side(ids: impl Iterator<Item = u64>) -> Self {
        row(SplitDir::SideBySide, ids.map(|id| (Layout::Leaf(id), 1.0)).collect())
    }

    /// Let two panes change places.
    pub fn swap(&mut self, one: u64, other: u64) {
        let mut ids = self.leaves();
        for id in &mut ids {
            if *id == one {
                *id = other;
            } else if *id == other {
                *id = one;
            }
        }
        self.seat(&mut ids.into_iter());
    }

    /// The pane `delta` places after `id` in visual order, around the end.
    pub fn after(&self, id: u64, delta: isize) -> Option<u64> {
        let ids = self.leaves();
        let at = ids.iter().position(|&leaf| leaf == id)?;
        Some(ids[(at as isize + delta).rem_euclid(ids.len() as isize) as usize])
    }

    /// Move every pane to the place before its own, and the first one to the
    /// last.
    pub fn rotate(&mut self) {
        let mut ids = self.leaves();
        ids.rotate_left(1);
        self.seat(&mut ids.into_iter());
    }

    /// Lay the panes out anew, in the order they are in.
    pub fn arrange(&mut self, arrangement: Arrangement, room: &Room) {
        use SplitDir::{SideBySide, Stacked};
        let ids = self.leaves();
        let even = |along, ids: &[u64]| {
            row(along, ids.iter().map(|&id| (Layout::Leaf(id), 1.0)).collect())
        };
        let main = |along, others| {
            let share = room.main_share(along);
            row(along, vec![(Layout::Leaf(ids[0]), share), (even(others, &ids[1..]), 1.0 - share)])
        };
        *self = match arrangement {
            _ if ids.len() < 2 => return,
            Arrangement::EvenHorizontal => even(SideBySide, &ids),
            Arrangement::EvenVertical => even(Stacked, &ids),
            Arrangement::MainHorizontal => main(Stacked, SideBySide),
            Arrangement::MainVertical => main(SideBySide, Stacked),
            Arrangement::Tiled => {
                let (mut rows, mut columns) = (1, 1);
                while rows * columns < ids.len() {
                    rows += 1;
                    if rows * columns < ids.len() {
                        columns += 1;
                    }
                }
                let tiled = |ids: &[u64]| {
                    // The last one of a row that is not full takes what is left.
                    let left = (columns - ids.len()) as f32;
                    let mut parts: Vec<_> =
                        ids.iter().map(|&id| (Layout::Leaf(id), 1.0)).collect();
                    parts.last_mut().expect("chunks are not empty").1 += left;
                    row(SideBySide, parts)
                };
                row(Stacked, ids.chunks(columns).map(|ids| (tiled(ids), 1.0)).collect())
            }
        };
    }

    /// Give a pane and those next to it the same size. If they have it
    /// already, do the same one level up, and so on.
    pub fn even_out(&mut self, id: u64) {
        let runs = self.runs_to(id);
        for (path, along) in runs.iter().rev() {
            if self.node_mut(path).is_some_and(|node| node.spread(*along).1) {
                return;
            }
        }
    }

    /// Give the parts of this split the same size. Returns how many there are,
    /// and whether that changed any.
    fn spread(&mut self, along: SplitDir) -> (f32, bool) {
        match self {
            Layout::Split { dir, ratio, a, b } if *dir == along => {
                let (first, changed_a) = a.spread(along);
                let (second, changed_b) = b.spread(along);
                let even = first / (first + second);
                let changed = (*ratio - even).abs() > 0.001;
                *ratio = even;
                (first + second, changed || changed_a || changed_b)
            }
            _ => (1.0, false),
        }
    }

    /// Move an edge of a pane by that many columns or rows: the one on its
    /// right (or below it), or if it is the last in its row, the one on its
    /// left (or above it). Only the panes at that edge change, unless one of
    /// them is as small as they get: then the next one gives way.
    pub fn move_edge(&mut self, id: u64, toward: Toward, cells: u16, room: &Room) {
        let along = toward.along();
        let runs = self.runs_to(id);
        let Some((path, _)) = runs.iter().rev().find(|(_, dir)| *dir == along) else {
            return;
        };
        let (_, splits) = self.pane_rects(room.area);
        let Some(region) = splits.iter().find(|split| split.path == *path).map(|s| s.region) else {
            return;
        };
        let cell = room.px((1.0, 1.0), along);
        let Some(node) = self.node_mut(path) else { return };
        let mut parts = Vec::new();
        node.parts(along, length(region, along), &mut parts);
        let Some(at) = parts.iter().position(|(part, _)| part.contains(id)) else {
            return;
        };
        // In whole cells: how much each part can give.
        let mut spare: Vec<u32> = parts
            .iter()
            .map(|(part, size)| ((size - part.min_len(along, room)) / cell + 0.01).max(0.0) as u32)
            .collect();
        let mut sizes: Vec<f32> = parts.iter().map(|(_, size)| *size).collect();
        let at = at.min(sizes.len() - 2);
        let mut left = u32::from(cells);
        while left > 0 {
            let has_spare = |i: &usize| spare[*i] > 0;
            let (gets, gives) = if toward.forward() {
                (at, (at + 1..sizes.len()).find(has_spare).or_else(|| (0..at).rev().find(has_spare)))
            } else {
                (at + 1, (0..=at).rev().find(has_spare))
            };
            let Some(gives) = gives else { break };
            let n = left.min(spare[gives]);
            spare[gives] -= n;
            sizes[gives] -= n as f32 * cell;
            sizes[gets] += n as f32 * cell;
            left -= n;
        }
        node.set_parts(along, &mut sizes.iter());
    }

    /// The runs of splits in one direction on the way to a pane, from the
    /// outermost in: where each starts, and its direction.
    fn runs_to(&self, id: u64) -> Vec<(Vec<bool>, SplitDir)> {
        let mut runs: Vec<(Vec<bool>, SplitDir)> = Vec::new();
        let mut path = Vec::new();
        let mut node = self;
        while let Layout::Split { dir, a, b, .. } = node {
            if runs.last().is_none_or(|(_, last)| last != dir) {
                runs.push((path.clone(), *dir));
            }
            let side = b.contains(id);
            path.push(side);
            node = if side { b } else { a };
        }
        if *node == Layout::Leaf(id) { runs } else { Vec::new() }
    }

    fn node_mut(&mut self, path: &[bool]) -> Option<&mut Layout> {
        match (self, path.split_first()) {
            (node, None) => Some(node),
            (Layout::Split { a, b, .. }, Some((&side, rest))) => {
                (if side { b } else { a }).node_mut(rest)
            }
            _ => None,
        }
    }

    /// The parts of this split and their sizes, in a region `len` long.
    fn parts<'a>(&'a self, along: SplitDir, len: f32, out: &mut Vec<(&'a Layout, f32)>) {
        match self {
            Layout::Split { dir, ratio, a, b } if *dir == along => {
                let first = len * ratio;
                a.parts(along, first - DIVIDER_PX / 2.0, out);
                b.parts(along, len - first - DIVIDER_PX / 2.0, out);
            }
            _ => out.push((self, len)),
        }
    }

    /// Give the parts of this split these sizes. Returns the length of all of
    /// it, dividers included.
    fn set_parts(&mut self, along: SplitDir, sizes: &mut std::slice::Iter<f32>) -> f32 {
        match self {
            Layout::Split { dir, ratio, a, b } if *dir == along => {
                let first = a.set_parts(along, sizes) + DIVIDER_PX / 2.0;
                let len = first + DIVIDER_PX / 2.0 + b.set_parts(along, sizes);
                *ratio = first / len;
                len
            }
            _ => sizes.next().copied().unwrap_or_default(),
        }
    }

    /// How small this can get.
    fn min_len(&self, along: SplitDir, room: &Room) -> f32 {
        match self {
            Layout::Leaf(_) => room.pane_px(MIN_PANE, along),
            Layout::Split { dir, a, b, .. } => {
                let (a, b) = (a.min_len(along, room), b.min_len(along, room));
                if *dir == along { a + DIVIDER_PX + b } else { a.max(b) }
            }
        }
    }

    /// The ratio of the split at `path` (as reported by `pane_rects`).
    pub fn ratio_mut(&mut self, path: &[bool]) -> Option<&mut f32> {
        match (self, path.split_first()) {
            (Layout::Split { ratio, .. }, None) => Some(ratio),
            (Layout::Split { a, b, .. }, Some((&side, rest))) => {
                (if side { b } else { a }).ratio_mut(rest)
            }
            _ => None,
        }
    }

    /// Resolve the tree into per-pane pixel rects (visual order) and divider
    /// bars, within `rect`. Not in whole pixels: if every edge were rounded for
    /// itself, a larger window could have a smaller pane.
    pub fn pane_rects(&self, rect: Rect) -> (Vec<(u64, Rect)>, Vec<Divider>) {
        let mut panes = Vec::new();
        let mut divs = Vec::new();
        self.walk(rect, &mut Vec::new(), &mut panes, &mut divs);
        (panes, divs)
    }

    fn walk(
        &self,
        rect: Rect,
        path: &mut Vec<bool>,
        panes: &mut Vec<(u64, Rect)>,
        divs: &mut Vec<Divider>,
    ) {
        match self {
            Layout::Leaf(id) => panes.push((*id, rect)),
            Layout::Split { dir, ratio, a, b } => {
                let half = DIVIDER_PX / 2.0;
                let (ra, rb, div) = match dir {
                    SplitDir::SideBySide => {
                        let pos = rect.x + rect.w * ratio;
                        (
                            Rect { x: rect.x, y: rect.y, w: pos - half - rect.x, h: rect.h },
                            Rect {
                                x: pos + half,
                                y: rect.y,
                                w: rect.x + rect.w - (pos + half),
                                h: rect.h,
                            },
                            Rect { x: pos - half, y: rect.y, w: DIVIDER_PX, h: rect.h },
                        )
                    }
                    SplitDir::Stacked => {
                        let pos = rect.y + rect.h * ratio;
                        (
                            Rect { x: rect.x, y: rect.y, w: rect.w, h: pos - half - rect.y },
                            Rect {
                                x: rect.x,
                                y: pos + half,
                                w: rect.w,
                                h: rect.y + rect.h - (pos + half),
                            },
                            Rect { x: rect.x, y: pos - half, w: rect.w, h: DIVIDER_PX },
                        )
                    }
                };
                divs.push(Divider { path: path.clone(), dir: *dir, rect: div, region: rect });
                path.push(false);
                a.walk(ra, path, panes, divs);
                path.pop();
                path.push(true);
                b.walk(rb, path, panes, divs);
                path.pop();
            }
        }
    }
}

/// Layouts next to each other (or stacked), each with its share of the room.
fn row(along: SplitDir, parts: Vec<(Layout, f32)>) -> Layout {
    let mut parts = parts.into_iter().rev();
    let (mut layout, mut total) = parts.next().expect("a row has at least one part");
    for (part, share) in parts {
        total += share;
        let (a, b) = (Box::new(part), Box::new(layout));
        layout = Layout::Split { dir: along, ratio: share / total, a, b };
    }
    layout
}

fn overlap_1d(a0: f32, alen: f32, b0: f32, blen: f32) -> f32 {
    (a0 + alen).min(b0 + blen) - a0.max(b0)
}

/// The pane adjacent to `from` in direction (dx, dy): the closest pane that
/// direction with the most edge overlap.
pub fn neighbor(panes: &[(u64, Rect)], from: u64, dx: i32, dy: i32) -> Option<u64> {
    let from_rect = panes.iter().find(|(id, _)| *id == from)?.1;
    let mut best: Option<((f32, f32), u64)> = None;
    for &(id, r) in panes {
        if id == from {
            continue;
        }
        let (dist, overlap) = if dx > 0 {
            (r.x - (from_rect.x + from_rect.w), overlap_1d(r.y, r.h, from_rect.y, from_rect.h))
        } else if dx < 0 {
            (from_rect.x - (r.x + r.w), overlap_1d(r.y, r.h, from_rect.y, from_rect.h))
        } else if dy > 0 {
            (r.y - (from_rect.y + from_rect.h), overlap_1d(r.x, r.w, from_rect.x, from_rect.w))
        } else {
            (from_rect.y - (r.y + r.h), overlap_1d(r.x, r.w, from_rect.x, from_rect.w))
        };
        if dist < -1.0 || overlap <= 0.0 {
            continue;
        }
        let key = (dist, -overlap);
        if best.is_none_or(|(bk, _)| key < bk) {
            best = Some((key, id));
        }
    }
    best.map(|(_, id)| id)
}

/// Where an arrow goes from `from` in tmux: to the pane that touches that edge
/// or, at the edge of the tab, to one at the opposite edge. If there are
/// several, it is the one that had the focus last; `recent` has them in order,
/// the latest at the end.
pub fn pane_toward(
    panes: &[(u64, Rect)],
    area: Rect,
    from: u64,
    toward: Toward,
    recent: &[u64],
) -> Option<u64> {
    // Start and length in the direction of the arrow, and across it.
    let spans = |r: Rect| match toward.along() {
        SplitDir::SideBySide => ((r.x, r.w), (r.y, r.h)),
        SplitDir::Stacked => ((r.y, r.h), (r.x, r.w)),
    };
    // The edges that an arrow leaves a pane and enters another by.
    let (leaves, enters) = if toward.forward() { (1.0, 0.0) } else { (0.0, 1.0) };
    let edge = |(start, len): (f32, f32), end: f32| start + len * end;
    let near = |a: f32, b: f32| (a - b).abs() <= DIVIDER_PX + 1.0;

    let (along, across) = spans(panes.iter().find(|(id, _)| *id == from)?.1);
    let whole = spans(area).0;
    let mut target = edge(along, leaves);
    if near(target, edge(whole, leaves)) {
        target = edge(whole, enters);
    }
    let touches = |r: Rect| {
        let (other, other_across) = spans(r);
        near(edge(other, enters), target)
            && overlap_1d(across.0, across.1, other_across.0, other_across.1) > 0.0
    };
    let candidates = panes.iter().filter(|&&(id, r)| id != from && touches(r)).map(|&(id, _)| id);
    let last_used = |id: &u64| recent.iter().position(|other| other == id);
    // Of equals, max_by_key takes the last one; this wants the first.
    candidates.rev().max_by_key(last_used)
}

/// What had the focus before what has it now (panes of a tab, or tabs), to go
/// back to.
#[derive(Clone, Default)]
pub struct Recent(Vec<u64>);

impl Recent {
    /// The focus goes from one to another.
    pub fn moved(&mut self, from: u64, to: u64) {
        self.forget(from);
        self.forget(to);
        self.0.push(from);
    }

    /// This one is gone, or got the focus because the one that had it is.
    pub fn forget(&mut self, id: u64) {
        self.0.retain(|&other| other != id);
    }

    /// Forget all but these.
    pub fn keep(&mut self, ids: &[u64]) {
        self.0.retain(|id| ids.contains(id));
    }

    pub fn last(&self) -> Option<u64> {
        self.0.last().copied()
    }

    /// The latest at the end.
    pub fn ids(&self) -> &[u64] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rect = Rect { x: 0.0, y: 0.0, w: 1000.0, h: 600.0 };

    #[test]
    fn split_and_leaves() {
        let mut l = Layout::Leaf(1);
        assert!(l.split(1, 2, SplitDir::SideBySide));
        assert!(l.split(2, 3, SplitDir::Stacked));
        assert_eq!(l.leaves(), vec![1, 2, 3]);
        assert!(!l.split(99, 4, SplitDir::Stacked));
        assert_eq!(l.first(), 1);
    }

    /// Whatever the side, nothing is lost, and what comes in keeps its own splits.
    #[test]
    fn a_layout_goes_next_to_a_pane() {
        use Toward::*;
        let mut other = Layout::Leaf(7);
        other.split(7, 8, SplitDir::Stacked);
        *other.ratio_mut(&[]).unwrap() = 0.25;
        for (side, order, place) in [
            (Left, [1, 7, 8, 2, 3], Rect { x: 501.0, y: 0.0, w: 248.5, h: 299.0 }),
            (Right, [1, 2, 7, 8, 3], Rect { x: 751.5, y: 0.0, w: 248.5, h: 299.0 }),
            (Up, [1, 7, 8, 2, 3], Rect { x: 501.0, y: 0.0, w: 499.0, h: 148.5 }),
            (Down, [1, 2, 7, 8, 3], Rect { x: 501.0, y: 150.5, w: 499.0, h: 148.5 }),
        ] {
            let mut l = Layout::Leaf(1);
            l.split(1, 2, SplitDir::SideBySide);
            l.split(2, 3, SplitDir::Stacked);
            assert!(l.insert(2, other.clone(), side));
            assert_eq!(l.leaves(), order, "{side:?}");
            let (parts, _) = l.pane_rects(R);
            let part = |id| parts.iter().find(|(i, _)| *i == id).unwrap().1;
            let (top, bottom) = (part(7), part(8));
            assert_eq!((top.x, top.y, top.w), (place.x, place.y, place.w), "{side:?}");
            assert!((bottom.y + bottom.h - place.y - place.h).abs() <= 1.0, "{side:?}");
            assert!((top.h / place.h - 0.25).abs() < 0.02, "{side:?}: {}", top.h);
            // The others are where they were.
            assert_eq!((part(1).w, part(3).h), (499.0, 299.0));
            assert!(!l.insert(99, Layout::Leaf(9), side));
        }
    }

    #[test]
    fn a_pane_goes_to_another_place() {
        use Toward::*;
        // 1 | 2 | 3 side by side, and 4 below 3.
        let l = three_and_one();
        let to = |id, at, side| {
            let moved = l.moved(id, at, side).unwrap();
            (grid(&moved), moved.same_places(&l))
        };
        assert_eq!(
            to(1, 4, Down),
            (vec![(2, 0, 0, 100, 60), (3, 100, 0, 100, 30), (4, 100, 30, 100, 15), (1, 100, 45, 100, 15)], false)
        );
        assert_eq!(
            to(3, 1, Up),
            (vec![(3, 0, 0, 100, 30), (1, 0, 30, 100, 30), (2, 100, 0, 50, 60), (4, 150, 0, 50, 60)], false)
        );
        // To where it is already, also if that is on the other side of a split.
        for (id, at, side) in [(1, 2, Left), (2, 1, Right), (4, 3, Down), (3, 4, Up)] {
            assert!(to(id, at, side).1, "{id} to {at}, {side:?}");
        }
        for (id, at, side) in [(1, 2, Right), (2, 1, Left), (4, 3, Up), (2, 3, Left), (1, 2, Up)] {
            assert!(!to(id, at, side).1, "{id} to {at}, {side:?}");
        }
        assert_eq!((l.moved(1, 1, Left), l.moved(9, 1, Left), l.moved(1, 9, Left)), (None, None, None));
        assert_eq!(Layout::Leaf(1).moved(1, 1, Left), None);
    }

    /// Splits of the same direction are nested in one way or another.
    #[test]
    fn places_are_what_the_user_sees() {
        let mut one = Layout::Leaf(1);
        one.split(1, 2, SplitDir::SideBySide);
        one.split(2, 3, SplitDir::SideBySide);
        let mut other = Layout::Leaf(1);
        other.split(1, 3, SplitDir::SideBySide);
        other.split(1, 2, SplitDir::SideBySide);
        assert!(one != other && one.same_places(&other));
        other.swap(1, 3);
        assert!(!one.same_places(&other));
        assert!(!one.same_places(&Layout::Leaf(1)));
        let mut stacked = Layout::Leaf(1);
        stacked.split(1, 2, SplitDir::Stacked);
        stacked.split(2, 3, SplitDir::Stacked);
        assert!(!one.same_places(&stacked));
    }

    #[test]
    fn a_pane_has_to_be_worth_having() {
        let mut l = Layout::Leaf(1);
        l.split(1, 2, SplitDir::SideBySide);
        let room = |w, h| Room { area: Rect { w, h, ..R }, cell: (10.0, 20.0), extra: (20.0, 30.0) };
        // Eight columns and three rows, with what is around them, twice.
        assert!(room(202.0, 90.0).fits(&l, &[1, 2]));
        assert!(!room(200.0, 90.0).fits(&l, &[1, 2]));
        assert!(!room(202.0, 89.0).fits(&l, &[1, 2]));
        *l.ratio_mut(&[]).unwrap() = 0.1;
        assert!(!room(500.0, 90.0).fits(&l, &[1, 2]));
        assert!(room(500.0, 90.0).fits(&l, &[2]), "the other one was small before");
    }

    #[test]
    fn remove_collapses_parent() {
        let mut l = Layout::Leaf(1);
        l.split(1, 2, SplitDir::SideBySide);
        l.split(2, 3, SplitDir::Stacked);
        assert!(l.remove(3));
        assert_eq!(l.leaves(), vec![1, 2]);
        assert!(l.remove(1));
        assert_eq!(l, Layout::Leaf(2));
        // The last leaf cannot be removed.
        assert!(!l.remove(2));
    }

    #[test]
    fn rects_partition_the_region() {
        let mut l = Layout::Leaf(1);
        l.split(1, 2, SplitDir::SideBySide);
        let (panes, divs) = l.pane_rects(R);
        assert_eq!(panes.len(), 2);
        assert_eq!(divs.len(), 1);
        let (a, b) = (panes[0].1, panes[1].1);
        assert_eq!(a.x, 0.0);
        assert_eq!(a.w + DIVIDER_PX + b.w, R.w);
        assert_eq!(b.x, a.w + DIVIDER_PX);
        assert_eq!(divs[0].rect.x, a.w);
    }

    #[test]
    fn ratio_mut_follows_divider_path() {
        let mut l = Layout::Leaf(1);
        l.split(1, 2, SplitDir::SideBySide);
        l.split(2, 3, SplitDir::Stacked);
        let (_, divs) = l.pane_rects(R);
        for d in &divs {
            assert!(l.ratio_mut(&d.path).is_some());
        }
        *l.ratio_mut(&divs[1].path).unwrap() = 0.25;
        let (panes, _) = l.pane_rects(R);
        // Pane 2 is the a-side of the inner (stacked) split: a quarter height.
        let p2 = panes.iter().find(|(id, _)| *id == 2).unwrap().1;
        assert_eq!(p2.h, R.h * 0.25 - DIVIDER_PX / 2.0);
    }

    #[test]
    fn neighbor_picks_adjacent_pane() {
        let mut l = Layout::Leaf(1);
        l.split(1, 2, SplitDir::SideBySide);
        l.split(2, 3, SplitDir::Stacked);
        let (panes, _) = l.pane_rects(R);
        assert_eq!(neighbor(&panes, 1, 1, 0), Some(2));
        assert_eq!(neighbor(&panes, 2, -1, 0), Some(1));
        assert_eq!(neighbor(&panes, 2, 0, 1), Some(3));
        assert_eq!(neighbor(&panes, 3, 0, -1), Some(2));
        assert_eq!(neighbor(&panes, 1, -1, 0), None);
    }

    /// Ten pixels to a column, twenty to a row: 200 by 60.
    const ROOM: Room = Room {
        area: Rect { x: 0.0, y: 0.0, w: 2000.0, h: 1200.0 },
        cell: (10.0, 20.0),
        extra: (0.0, 0.0),
    };

    /// The panes as (id, column, row, columns, rows), as a terminal of that
    /// size would have them.
    fn grid(l: &Layout) -> Vec<(u64, i32, i32, i32, i32)> {
        let cells = |px: f32, cell: f32| (px / cell).round() as i32;
        let (panes, _) = l.pane_rects(ROOM.area);
        panes
            .iter()
            .map(|(id, r)| {
                (*id, cells(r.x, 10.0), cells(r.y, 20.0), cells(r.w, 10.0), cells(r.h, 20.0))
            })
            .collect()
    }

    fn widths(l: &Layout) -> Vec<i32> {
        grid(l).iter().map(|pane| pane.3).collect()
    }

    fn heights(l: &Layout) -> Vec<i32> {
        grid(l).iter().map(|pane| pane.4).collect()
    }

    fn arranged(n: u64, arrangement: Arrangement) -> Layout {
        let mut l = Layout::Leaf(1);
        for id in 2..=n {
            l.split(id - 1, id, if id % 2 == 0 { SplitDir::SideBySide } else { SplitDir::Stacked });
        }
        l.arrange(arrangement, &ROOM);
        assert_eq!(l.leaves(), (1..=n).collect::<Vec<_>>(), "{arrangement:?} keeps the order");
        l
    }

    #[test]
    fn even_arrangements() {
        let l = arranged(4, Arrangement::EvenHorizontal);
        assert_eq!(widths(&l), [50; 4]);
        assert_eq!(heights(&l), [60; 4]);
        let l = arranged(3, Arrangement::EvenVertical);
        assert_eq!(widths(&l), [200; 3]);
        assert_eq!(heights(&l), [20; 3]);
        assert_eq!(arranged(1, Arrangement::EvenVertical), Layout::Leaf(1));
    }

    #[test]
    fn the_main_pane_is_80_by_24() {
        let l = arranged(4, Arrangement::MainVertical);
        assert_eq!(
            grid(&l),
            [(1, 0, 0, 80, 60), (2, 80, 0, 120, 20), (3, 80, 20, 120, 20), (4, 80, 40, 120, 20)]
        );
        let l = arranged(3, Arrangement::MainHorizontal);
        assert_eq!(grid(&l), [(1, 0, 0, 200, 24), (2, 0, 24, 100, 36), (3, 100, 24, 100, 36)]);
        // Two panes: the other one takes the rest.
        assert_eq!(widths(&arranged(2, Arrangement::MainVertical)), [80, 120]);
    }

    /// Where there is no room for a main pane of that size, the others keep
    /// the smallest one.
    #[test]
    fn a_main_pane_leaves_room_for_the_others() {
        let small = Room { area: Rect { w: 800.0, h: 400.0, ..ROOM.area }, ..ROOM };
        let mut l = arranged(3, Arrangement::EvenVertical);
        l.arrange(Arrangement::MainVertical, &small);
        let (panes, _) = l.pane_rects(small.area);
        assert_eq!((panes[1].1.w / 10.0).round(), MIN_PANE.0);
        l.arrange(Arrangement::MainHorizontal, &small);
        let (panes, _) = l.pane_rects(small.area);
        assert_eq!((panes[1].1.h / 20.0).round(), MIN_PANE.1);
    }

    /// The same rows and columns as tmux: rows first, and the last pane fills
    /// its row.
    #[test]
    fn tiles() {
        let rows = |n| {
            let mut rows: Vec<Vec<i32>> = Vec::new();
            let mut top = -1;
            for (_, _, y, w, _) in grid(&arranged(n, Arrangement::Tiled)) {
                if y != top {
                    rows.push(Vec::new());
                    top = y;
                }
                rows.last_mut().unwrap().push(w);
            }
            rows
        };
        assert_eq!(rows(2), [[200], [200]]);
        assert_eq!(rows(3), [vec![100, 100], vec![200]]);
        assert_eq!(rows(4), [[100, 100], [100, 100]]);
        assert_eq!(rows(5), [vec![100, 100], vec![100, 100], vec![200]]);
        assert_eq!(rows(8), [vec![67, 67, 67], vec![67, 67, 67], vec![67, 133]]);
        assert_eq!(heights(&arranged(5, Arrangement::Tiled)), [20; 5]);
    }

    #[test]
    fn arrangements_take_turns() {
        let mut last = None;
        for wanted in Arrangement::ALL.into_iter().chain([Arrangement::EvenHorizontal]) {
            let next = Arrangement::next(last);
            assert_eq!(next, wanted);
            last = Some(next);
        }
    }

    #[test]
    fn swapping_and_rotating_keep_the_places() {
        let mut l = Layout::Leaf(1);
        l.split(1, 2, SplitDir::SideBySide);
        l.split(2, 3, SplitDir::Stacked);
        *l.ratio_mut(&[]).unwrap() = 0.3;
        let places = |l: &Layout| l.pane_rects(R).0.iter().map(|(_, r)| *r).collect::<Vec<_>>();
        let before = places(&l);
        l.swap(1, 3);
        assert_eq!(l.leaves(), [3, 2, 1]);
        l.rotate();
        assert_eq!(l.leaves(), [2, 1, 3]);
        assert_eq!(places(&l), before);
        // Around the end, both ways.
        assert_eq!((l.after(3, 1), l.after(2, -1), l.after(2, 1)), (Some(2), Some(3), Some(1)));
        assert_eq!(l.after(9, 1), None);
    }

    #[test]
    fn a_pane_breaks_out_into_a_layout_of_its_own() {
        let mut l = Layout::Leaf(1);
        l.split(1, 2, SplitDir::SideBySide);
        l.split(2, 3, SplitDir::Stacked);
        assert_eq!(l.break_out(2), Some(Layout::Leaf(2)));
        assert_eq!(l.leaves(), [1, 3]);
        assert_eq!(l.break_out(9), None);
        assert_eq!(l.break_out(1), Some(Layout::Leaf(1)));
        assert_eq!(l.break_out(3), None, "the only one stays");
        assert_eq!(l, Layout::Leaf(3));
    }

    /// 1 | 2 | 3 side by side, and 4 below 3.
    fn three_and_one() -> Layout {
        let mut l = Layout::Leaf(1);
        l.split(1, 2, SplitDir::SideBySide);
        l.split(2, 3, SplitDir::SideBySide);
        l.split(3, 4, SplitDir::Stacked);
        l
    }

    #[test]
    fn evening_out_starts_with_the_neighbors() {
        let mut l = three_and_one();
        *l.ratio_mut(&[true, true]).unwrap() = 0.2;
        assert_eq!(widths(&l), [100, 50, 50, 50]);
        // 3 and 4 share a column: first their heights, then the columns.
        l.even_out(4);
        assert_eq!((widths(&l), heights(&l)), (vec![100, 50, 50, 50], vec![60, 60, 30, 30]));
        l.even_out(4);
        assert_eq!(widths(&l), [67, 67, 67, 67]);
        let done = l.clone();
        l.even_out(4);
        assert_eq!(l, done);
        Layout::Leaf(1).even_out(1);
    }

    #[test]
    fn moving_an_edge_changes_the_panes_at_it() {
        use Toward::*;
        let edge = |id, toward, cells| {
            let mut l = three_and_one();
            l.even_out(1);
            l.move_edge(id, toward, cells, &ROOM);
            (widths(&l), heights(&l))
        };
        let same = vec![60, 60, 30, 30];
        assert_eq!(edge(1, Right, 5), (vec![72, 62, 67, 67], same.clone()));
        assert_eq!(edge(1, Left, 5), (vec![62, 72, 67, 67], same.clone()));
        // The third pane does not move with the edge between the first two.
        assert_eq!(edge(2, Right, 5), (vec![67, 72, 62, 62], same.clone()));
        // The last one has its edge on the left.
        assert_eq!(edge(4, Left, 5), (vec![67, 62, 72, 72], same.clone()));
        assert_eq!(edge(4, Up, 1), (vec![67; 4], vec![60, 60, 29, 31]));
        assert_eq!(edge(3, Down, 5), (vec![67; 4], vec![60, 60, 35, 25]));
        // Nothing above or below.
        assert_eq!(edge(1, Up, 5), (vec![67; 4], same));
    }

    #[test]
    fn an_edge_stops_at_the_smallest_pane() {
        let mut l = three_and_one();
        l.even_out(1);
        // First the next pane gives way, then the one after it.
        l.move_edge(1, Toward::Right, 60, &ROOM);
        assert_eq!(widths(&l), [127, 9, 65, 65]);
        l.move_edge(1, Toward::Right, 1000, &ROOM);
        assert!(widths(&l)[1..].iter().all(|w| (8..=9).contains(w)), "{:?}", widths(&l));
        let total: i32 = widths(&l)[..3].iter().sum();
        assert!((199..=201).contains(&total));
        l.move_edge(1, Toward::Left, 1000, &ROOM);
        assert!((8..=9).contains(&widths(&l)[0]));
        // One cell there and back is where it was.
        let mut l = three_and_one();
        let before = grid(&l);
        for toward in [Toward::Right, Toward::Left] {
            for _ in 0..40 {
                l.move_edge(2, toward, 1, &ROOM);
            }
        }
        assert_eq!(grid(&l), before);
    }

    #[test]
    fn arrows_go_around_and_prefer_the_pane_used_last() {
        use Toward::*;
        let l = three_and_one();
        let (panes, _) = l.pane_rects(R);
        let go = |from, toward, recent: &[u64]| pane_toward(&panes, R, from, toward, recent);
        assert_eq!(go(1, Right, &[]), Some(2));
        assert_eq!(go(2, Left, &[]), Some(1));
        // Two panes touch that edge.
        assert_eq!(go(2, Right, &[]), Some(3));
        assert_eq!(go(2, Right, &[3, 4, 1]), Some(4));
        assert_eq!(go(2, Right, &[4, 3, 1]), Some(3));
        // From one edge of the tab to the other.
        assert_eq!(go(1, Left, &[3, 4]), Some(4));
        assert_eq!(go(4, Right, &[]), Some(1));
        assert_eq!((go(3, Up, &[]), go(4, Down, &[])), (Some(4), Some(3)));
        // Nothing else in that column.
        assert_eq!(go(1, Up, &[2, 3]), None);
        assert_eq!(pane_toward(&[(1, R)], R, 1, Left, &[]), None);
    }

    #[test]
    fn the_last_one_is_the_one_before() {
        let mut recent = Recent::default();
        assert_eq!(recent.last(), None);
        recent.moved(1, 2);
        recent.moved(2, 3);
        assert_eq!(recent.ids(), [1, 2]);
        // There and back.
        recent.moved(3, 2);
        assert_eq!(recent.last(), Some(3));
        recent.moved(2, 3);
        assert_eq!(recent.ids(), [1, 2]);
        recent.forget(2);
        assert_eq!(recent.last(), Some(1));
        recent.moved(4, 5);
        recent.keep(&[1, 5]);
        assert_eq!(recent.ids(), [1]);
    }
}
