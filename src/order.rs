//! The order of the tabs. Those of one project are next to each other, and a tab
//! has the number of its place, so that the list, the numbers, and the keys for
//! the next and the previous tab all go by what the user sees.
//!
//! It never changes by itself, with one exception: a tab whose shell has gone to
//! another project goes along.
//!
//! In here, a tab is only the project it belongs to.

/// Where a new tab of a project goes: after the others of it, and with a new
/// project at the end.
pub fn place_of_new<P: PartialEq>(tabs: &[P], project: &P) -> usize {
    tabs.iter().rposition(|p| p == project).map_or(tabs.len(), |last| last + 1)
}

/// Where the tab at `from` goes when it now belongs to `project`. A tab that was
/// the only one of its project, and is of the new one too, stays: its shell only
/// walks through directories.
pub fn place_after_change<P: PartialEq>(tabs: &[P], from: usize, project: &P) -> usize {
    let others = |wanted: &P| {
        let mut places = (0..tabs.len()).filter(|&i| i != from);
        // Without the tab, all behind it move up.
        places.rfind(|&i| tabs[i] == *wanted).map(|i| if i > from { i - 1 } else { i })
    };
    match (others(project), others(&tabs[from])) {
        (Some(last), _) => last + 1,
        (None, Some(_)) => tabs.len() - 1,
        (None, None) => from,
    }
}

/// Which tab is selected after the one at `closed` is gone: the next one, or the
/// one before if only that one is of the same project.
pub fn place_after_close<P: PartialEq>(tabs: &[P], closed: usize) -> usize {
    let same = |i: Option<usize>| i.and_then(|i| tabs.get(i)).is_some_and(|p| *p == tabs[closed]);
    let before = closed.checked_sub(1);
    let next_is_there = closed + 1 < tabs.len();
    match before {
        Some(before) if !next_is_there || same(Some(before)) && !same(Some(closed + 1)) => before,
        _ => closed,
    }
}

/// Where a tab, or a project with its name, begins and ends on the screen, along
/// the list.
pub type Span = (f32, f32);

/// What the user drags.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dragged {
    Tab(usize),
    /// The project of this tab, with all of its tabs.
    Project(usize),
}

/// The new order while the user drags something and the mouse is at `at`, as the
/// places the tabs have now. None if nothing changes.
///
/// A tab trades places with the others of its project. Beyond them it takes the
/// whole project along, because a tab cannot go to another one: it belongs where
/// its shell is.
pub fn drag<P: PartialEq>(
    tabs: &[P],
    dragged: Dragged,
    at: f32,
    tab_spans: &[Span],
    project_spans: &[Span],
) -> Option<Vec<usize>> {
    let (Dragged::Tab(tab) | Dragged::Project(tab)) = dragged;
    let mut projects: Vec<Vec<usize>> = Vec::new();
    for i in 0..tabs.len() {
        match projects.last_mut() {
            Some(last) if tabs[last[0]] == tabs[i] => last.push(i),
            _ => projects.push(vec![i]),
        }
    }
    let own = projects.iter().position(|project| project.contains(&tab))?;
    if tab_spans.len() != tabs.len() || project_spans.len() != projects.len() {
        return None;
    }
    if let Dragged::Tab(_) = dragged {
        let own = &mut projects[own];
        let first = own[0];
        let spans = &tab_spans[first..first + own.len()];
        shift(own, tab - first, at, spans);
    }
    shift(&mut projects, own, at, project_spans);
    let order = projects.concat();
    (!order.is_sorted()).then_some(order)
}

/// Moves the thing at `from` to where the mouse is. Things have different sizes,
/// so it only goes as far as it is under the mouse afterwards, or not yet there.
/// If it went past the mouse, the next event would take it back.
fn shift<T>(things: &mut [T], from: usize, at: f32, spans: &[Span]) {
    let (start, end) = spans[from];
    let size = end - start;
    if at >= end {
        let last = (from + 1..spans.len()).rfind(|&i| at >= spans[i].1 - size);
        things[from..=last.unwrap_or(from)].rotate_left(1);
    } else if at < start {
        let first = (0..from).find(|&i| at < spans[i].0 + size);
        things[first.unwrap_or(from)..=from].rotate_right(1);
    }
}

/// Where a tab of `project` can go that is let go at `at`: to the nearest gap
/// between two tabs of it. If it has none yet, that is between two projects.
/// None if it is not known where they are.
pub fn place_near<P: PartialEq>(
    tabs: &[P],
    project: &P,
    at: f32,
    tab_spans: &[Span],
    project_spans: &[Span],
) -> Option<usize> {
    if tab_spans.len() != tabs.len() {
        return None;
    }
    let first_of_project = |i: usize| i == 0 || tabs[i] != tabs[i - 1];
    let mut gaps: Vec<(usize, f32)> = Vec::new();
    if let Some(first) = tabs.iter().position(|p| p == project) {
        let end = place_of_new(tabs, project);
        gaps.extend((first..end).map(|i| (i, tab_spans[i].0)));
        gaps.push((end, tab_spans[end - 1].1));
    } else {
        let firsts = (0..tabs.len()).filter(|&i| first_of_project(i));
        gaps.extend(firsts.zip(project_spans).map(|(i, span)| (i, span.0)));
        gaps.extend(project_spans.last().map(|span| (tabs.len(), span.1)));
    }
    let nearest = gaps.into_iter().min_by(|a, b| (a.1 - at).abs().total_cmp(&(b.1 - at).abs()));
    nearest.map(|(place, _)| place)
}

/// Whether the tabs of every project are still next to each other with a tab of
/// `project` at that place.
pub fn belongs<P: PartialEq>(tabs: &[P], place: usize, project: &P) -> bool {
    let before = place.checked_sub(1).and_then(|before| tabs.get(before));
    let next = tabs.get(place);
    if place > tabs.len() {
        false
    } else if tabs.contains(project) {
        before == Some(project) || next == Some(project)
    } else {
        before.is_none() || before != next
    }
}

/// The order that brings the tabs back to where they were before, as the places
/// they have now. Tabs are given by their ids. Some may be gone by now.
pub fn put_back(now: &[u64], before: &[u64]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..now.len()).collect();
    order.sort_by_key(|&i| before.iter().position(|id| *id == now[i]).unwrap_or(usize::MAX));
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tabs as "A1 A2 B1": a project and a number to tell them apart.
    fn list(tabs: &str) -> Vec<String> {
        tabs.split(' ').map(String::from).collect()
    }

    fn projects(tabs: &[String]) -> Vec<&str> {
        tabs.iter().map(|tab| &tab[..1]).collect()
    }

    #[test]
    fn tabs_opened_in_turns_are_numbered_as_they_are_seen() {
        let mut tabs: Vec<String> = Vec::new();
        for new in ["A1", "B1", "A2", "B2", "C1", "A3"] {
            let at = place_of_new(&projects(&tabs), &&new[..1]);
            tabs.insert(at, new.into());
        }
        assert_eq!(tabs, list("A1 A2 A3 B1 B2 C1"));
    }

    #[test]
    fn a_tab_goes_along_with_its_shell() {
        let moved = |tabs: &str, from: usize, to: &str| {
            let mut tabs = list(tabs);
            let at = place_after_change(&projects(&tabs), from, &to);
            let tab = tabs.remove(from);
            tabs.insert(at, format!("{to}{}", &tab[1..]));
            tabs.join(" ")
        };
        // To the end of a project that is there already, before it and after it.
        assert_eq!(moved("A1 A2 B1 B2 C1", 0, "B"), "A2 B1 B2 B1 C1");
        assert_eq!(moved("A1 A2 B1 B2 C1", 4, "A"), "A1 A2 A1 B1 B2");
        assert_eq!(moved("A1 B1 C1", 1, "A"), "A1 A1 C1");
        // To a new one: at the end, but nothing jumps if it was alone.
        assert_eq!(moved("A1 A2 B1", 0, "D"), "A2 B1 D1");
        assert_eq!(moved("A1 B1 C1", 1, "D"), "A1 D1 C1");
        assert_eq!(moved("A1", 0, "D"), "D1");
    }

    #[test]
    fn closing_a_tab_selects_the_one_next_to_it() {
        let next = |tabs: &str, closed: usize| {
            let mut tabs = list(tabs);
            let at = place_after_close(&projects(&tabs), closed);
            tabs.remove(closed);
            tabs[at].clone()
        };
        assert_eq!(next("A1 A2 B1", 0), "A2");
        assert_eq!(next("A1 A2 B1", 1), "A1", "stays in the project");
        assert_eq!(next("A1 A2 A3 B1", 1), "A3");
        assert_eq!(next("A1 B1 C1", 1), "C1");
        assert_eq!(next("A1 B1 C1", 2), "B1");
    }

    /// Tabs one below the other, each with its height, below the names of the
    /// projects, 30 high.
    fn spans(tabs: &[String], heights: &[f32]) -> (Vec<Span>, Vec<Span>) {
        let (mut of_tabs, mut of_projects): (Vec<Span>, Vec<Span>) = Default::default();
        let mut y = 0.0;
        for (i, tab) in tabs.iter().enumerate() {
            if i == 0 || tabs[i - 1][..1] != tab[..1] {
                of_projects.push((y, y));
                y += 30.0;
            }
            of_tabs.push((y, y + heights[i]));
            y += heights[i];
            of_projects.last_mut().unwrap().1 = y;
        }
        (of_tabs, of_projects)
    }

    /// Moves the mouse there in small steps, like a hand, or in one. Returns the
    /// order, which has to hold still when the mouse does.
    fn dragged(tabs: &str, what: Dragged, way: impl Iterator<Item = f32>) -> String {
        let mut tabs = list(tabs);
        let mut what = what;
        // Some have a second line.
        let height = |tab: &String| if tab.ends_with('2') { 50.0 } else { 30.0 };
        for at in way {
            for settled in 0.. {
                // In its new place, the project may be under the mouse elsewhere.
                assert!(settled < 3, "never holds still at {at}: {tabs:?}");
                let heights: Vec<f32> = tabs.iter().map(height).collect();
                let (of_tabs, of_projects) = spans(&tabs, &heights);
                let Some(order) = drag(&projects(&tabs), what, at, &of_tabs, &of_projects) else {
                    break;
                };
                let (Dragged::Tab(tab) | Dragged::Project(tab)) = &mut what;
                *tab = order.iter().position(|i| i == tab).unwrap();
                tabs = order.iter().map(|&i| tabs[i].clone()).collect();
            }
        }
        tabs.join(" ")
    }

    fn way(from: i32, to: i32) -> impl Iterator<Item = f32> {
        let step = if to > from { 1 } else { -1 };
        (0..=(to - from).abs()).map(move |i| (from + i * step) as f32)
    }

    #[test]
    fn a_dragged_tab_trades_places_within_its_project() {
        use Dragged::Tab;
        // A: 0 to 140, its tabs from 30, 60 and 110. B: 140 to 250.
        let tabs = "A1 A2 A3 B1 B2";
        assert_eq!(dragged(tabs, Tab(0), way(40, 75)), tabs, "not under the mouse yet");
        assert_eq!(dragged(tabs, Tab(0), way(40, 85)), "A2 A1 A3 B1 B2");
        assert_eq!(dragged(tabs, Tab(0), way(40, 130)), "A2 A3 A1 B1 B2");
        assert_eq!(dragged(tabs, Tab(2), way(130, 0)), "A3 A1 A2 B1 B2");
        assert_eq!(dragged(tabs, Tab(2), [40.0].into_iter()), "A3 A1 A2 B1 B2", "in one go");
        assert_eq!(dragged(tabs, Tab(1), way(80, 40).chain(way(40, 80))), "A1 A2 A3 B1 B2");
    }

    #[test]
    fn a_tab_dragged_to_another_project_takes_its_own_along() {
        use Dragged::Tab;
        let tabs = "A1 A3 B1 B2 C1";
        // B: 90 to 200. C: 200 to 260.
        assert_eq!(dragged(tabs, Tab(0), way(40, 100)), "A3 A1 B1 B2 C1");
        assert_eq!(dragged(tabs, Tab(0), way(40, 190)), "B1 B2 A3 A1 C1");
        assert_eq!(dragged(tabs, Tab(0), way(40, 400)), "B1 B2 C1 A3 A1");
        assert_eq!(dragged(tabs, Tab(0), [400.0].into_iter()), "B1 B2 C1 A3 A1");
        assert_eq!(dragged(tabs, Tab(4), way(240, 0)), "C1 A1 A3 B1 B2");
        assert_eq!(dragged(tabs, Tab(3), way(170, 10)), "B2 B1 A1 A3 C1");
    }

    #[test]
    fn a_project_is_dragged_by_its_name() {
        use Dragged::Project;
        let tabs = "A1 A3 B1 B2 C1";
        assert_eq!(dragged(tabs, Project(0), way(10, 85)), tabs, "over its own tabs");
        assert_eq!(dragged(tabs, Project(0), way(10, 190)), "B1 B2 A1 A3 C1");
        assert_eq!(dragged(tabs, Project(3), way(100, 300)), "A1 A3 C1 B1 B2");
        assert_eq!(dragged(tabs, Project(4), way(210, -20)), "C1 A1 A3 B1 B2");
    }

    #[test]
    fn projects_stay_together_wherever_the_mouse_goes() {
        let tabs = "A1 A2 A3 B1 C1 C2 D2";
        for what in (0..7).flat_map(|i| [Dragged::Tab(i), Dragged::Project(i)]) {
            for to in [-50, 5, 45, 95, 150, 205, 260, 330, 500] {
                let there = dragged(tabs, what, way(200, to).chain(way(to, 120)));
                let mut seen: Vec<char> = there.chars().filter(|c| c.is_alphabetic()).collect();
                seen.dedup();
                assert_eq!(seen.len(), 4, "{what:?} to {to}: {there}");
            }
        }
    }

    #[test]
    fn a_pane_becomes_a_tab_where_it_is_let_go() {
        let tabs = list("A1 A3 B1 B2 C1");
        let heights = [30.0, 30.0, 30.0, 50.0, 30.0];
        // A: 0 to 90, its tabs from 30 and 60. B: to 200, from 120 and 150. C: to 260.
        let (of_tabs, of_projects) = spans(&tabs, &heights);
        let near = |project: &str, at: f32| {
            let tabs = projects(&tabs);
            let place = place_near(&tabs, &project, at, &of_tabs, &of_projects).unwrap();
            assert!(belongs(&tabs, place, &project), "{project} at {place}");
            place
        };
        assert_eq!([0.0, 44.0, 46.0, 74.0, 76.0, 900.0].map(|at| near("A", at)), [0, 0, 1, 1, 2, 2]);
        assert_eq!([-50.0, 134.0, 136.0, 174.0, 176.0].map(|at| near("B", at)), [2, 2, 3, 3, 4]);
        // The first of its project goes between the others.
        assert_eq!([-9.0, 44.0, 46.0, 144.0, 146.0, 231.0].map(|at| near("D", at)), [0, 0, 2, 2, 4, 5]);
        assert_eq!(place_near(&projects(&tabs), &"A", 0.0, &[], &[]), None);
        assert_eq!(place_near(&[], &"A", 0.0, &[], &[]), None);
    }

    #[test]
    fn no_place_is_in_another_project() {
        let tabs = list("A1 A2 B1 C1 C2");
        let places = |project: &str| -> Vec<usize> {
            (0..7).filter(|&place| belongs(&projects(&tabs), place, &project)).collect()
        };
        assert_eq!(places("A"), [0, 1, 2]);
        assert_eq!(places("B"), [2, 3]);
        assert_eq!(places("C"), [3, 4, 5]);
        assert_eq!(places("D"), [0, 2, 3, 5]);
    }

    #[test]
    fn a_dragged_tab_can_go_back() {
        let back = |now: &[u64], before: &[u64]| -> Vec<u64> {
            put_back(now, before).into_iter().map(|i| now[i]).collect()
        };
        assert_eq!(back(&[7, 9, 3, 5], &[3, 5, 7, 9]), [3, 5, 7, 9]);
        assert_eq!(back(&[9, 3, 5], &[3, 5, 7, 9]), [3, 5, 9], "one has been closed");
        assert_eq!(back(&[], &[3]), []);
    }
}
