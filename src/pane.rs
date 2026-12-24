//! Pane split layout: a binary tree of splits resolved to pixel rects.
//! Pure geometry — no sessions or rendering here.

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

impl Rect {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x as f64
            && x < (self.x + self.w) as f64
            && y >= self.y as f64
            && y < (self.y + self.h) as f64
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
        match self {
            Layout::Leaf(id) if *id == at => {
                *self = Layout::Split {
                    dir,
                    ratio: 0.5,
                    a: Box::new(Layout::Leaf(at)),
                    b: Box::new(Layout::Leaf(new_id)),
                };
                true
            }
            Layout::Leaf(_) => false,
            Layout::Split { a, b, .. } => a.split(at, new_id, dir) || b.split(at, new_id, dir),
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
    /// bars, within `rect`.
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
                        let pos = (rect.x + rect.w * ratio).round();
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
                        let pos = (rect.y + rect.h * ratio).round();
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
        assert_eq!(p2.h, (R.h * 0.25).round() - DIVIDER_PX / 2.0);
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
}
