//! What goes in, as kinds of bins with a count: a content is every placement that carries its
//! name ([`Placement::content`]), its copies share their settings. Bins without a content only
//! fill the rest of a drawer; the planner makes them anew where cells stay empty.
//!
//! Arranging packs the copies that were not put somewhere by hand ([`Placement::pinned`]): the
//! tallest first, from the back row forward, as the solver places items.

use crate::model::{BinSpec, Placement};
use crate::solver::Occupancy;

/// One kind of bin and how many copies of it there are.
#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    pub name: String,
    pub count: u32,
    /// The index of its first copy in the placements.
    pub first: usize,
    pub cells: [u32; 2],
    pub units: u32,
    pub holder: bool,
}

/// The contents of `placements`, in the order their first copies stand.
pub fn contents(placements: &[Placement]) -> Vec<Content> {
    let mut out: Vec<Content> = Vec::new();
    for (i, p) in placements.iter().enumerate() {
        let Some(name) = &p.content else { continue };
        match out.iter_mut().find(|c| c.name == *name) {
            Some(c) => c.count += 1,
            None => out.push(Content {
                name: name.clone(),
                count: 1,
                first: i,
                cells: p.cells(),
                units: p.bin.units,
                holder: p.holder.is_some(),
            }),
        }
    }
    out
}

/// The cells the contents take; filling bins do not count.
pub fn cells_used(placements: &[Placement]) -> u32 {
    placements.iter().filter(|p| p.content.is_some()).map(|p| p.cells()[0] * p.cells()[1]).sum()
}

/// A bin nobody set up: no holder, caption, lid or content, nothing but its size and height.
pub fn is_plain(p: &Placement) -> bool {
    p.holder.is_none()
        && p.label.is_none()
        && !p.lid
        && p.content.is_none()
        && p.bin == BinSpec { cells: p.bin.cells, units: p.bin.units, ..BinSpec::default() }
}

/// A project from before contents: the bins someone set up become contents, identical ones one
/// content, named by `name_of` (and numbered where two kinds would get one name). Plain bins
/// stay what they were, the fill. Nothing changes when any bin has a content already.
pub fn name_unnamed(placements: &mut [Placement], name_of: impl Fn(&Placement) -> String) -> bool {
    if placements.iter().any(|p| p.content.is_some()) {
        return false;
    }
    // A kind of bin: everything but where it stands and whether it was put there by hand.
    let kind = |p: &Placement| Placement { x: 0, y: 0, pinned: false, ..p.clone() };
    let mut kinds: Vec<(Placement, String)> = Vec::new();
    let mut changed = false;
    for p in placements.iter_mut() {
        if is_plain(p) {
            continue;
        }
        let k = kind(p);
        let name = match kinds.iter().find(|(other, _)| *other == k) {
            Some((_, name)) => name.clone(),
            None => {
                let mut name = name_of(p);
                let base = name.clone();
                let mut n = 2;
                while kinds.iter().any(|(_, taken)| *taken == name) {
                    name = format!("{base} {n}");
                    n += 1;
                }
                kinds.push((k, name.clone()));
                name
            }
        };
        p.content = Some(name);
        changed = true;
    }
    changed
}

/// `base`, or `base 2`, `base 3` … when a content of that name is there already.
pub fn unique_name(placements: &[Placement], base: &str) -> String {
    let taken = |name: &str| placements.iter().any(|p| p.content.as_deref() == Some(name));
    if !taken(base) {
        return base.to_owned();
    }
    (2..).map(|n| format!("{base} {n}")).find(|name| !taken(name)).unwrap_or_default()
}

/// The first free spot for `cells` from the back row forward, left to right.
fn spot(occ: &Occupancy, cells: [u32; 2]) -> Option<(u32, u32)> {
    if cells[1] > occ.ny {
        return None;
    }
    (0..=occ.ny - cells[1]).rev().find_map(|y| (0..occ.nx).find(|&x| occ.free(x, y, cells)).map(|x| (x, y)))
}

/// Where the contents stand, filling bins left out.
fn occupancy(placements: &[Placement], nx: u32, ny: u32) -> Occupancy {
    let mut occ = Occupancy::new(nx, ny);
    for p in placements.iter().filter(|p| p.content.is_some()) {
        if occ.free(p.x, p.y, p.cells()) {
            occ.take(p.x, p.y, p.cells());
        }
    }
    occ
}

/// Lays the contents out afresh on an `nx` × `ny` grid: copies put somewhere by hand stay,
/// the others are packed (the tallest first, from the back), filling bins go (the planner fills
/// again). Returns the new placements and the names of copies that found no room.
pub fn arrange(placements: &[Placement], nx: u32, ny: u32) -> (Vec<Placement>, Vec<String>) {
    let mut out: Vec<Placement> = placements.iter().filter(|p| p.content.is_some() && p.pinned).cloned().collect();
    let mut occ = occupancy(&out, nx, ny);
    let mut loose: Vec<&Placement> = placements.iter().filter(|p| p.content.is_some() && !p.pinned).collect();
    // Stable: copies of one content stay together in their order.
    loose.sort_by_key(|p| (std::cmp::Reverse(p.bin.units), std::cmp::Reverse(p.cells()[0] * p.cells()[1])));
    let mut unplaced = Vec::new();
    for p in loose {
        match spot(&occ, p.cells()) {
            Some((x, y)) => {
                occ.take(x, y, p.cells());
                out.push(Placement { x, y, ..p.clone() });
            }
            None => unplaced.push(p.content.clone().unwrap_or_default()),
        }
    }
    (out, unplaced)
}

/// Adds a copy of content `name` where there is room (filling bins count as room and give
/// way). `false` when there is none.
pub fn add_copy(placements: &mut Vec<Placement>, name: &str, nx: u32, ny: u32) -> bool {
    let Some(template) = placements.iter().find(|p| p.content.as_deref() == Some(name)).cloned() else {
        return false;
    };
    let cells = template.cells();
    let Some((x, y)) = spot(&occupancy(placements, nx, ny), cells) else { return false };
    let overlaps = |p: &Placement| {
        let [w, d] = p.cells();
        p.x < x + cells[0] && x < p.x + w && p.y < y + cells[1] && y < p.y + d
    };
    placements.retain(|p| p.content.is_some() || !overlaps(p));
    placements.push(Placement { x, y, pinned: false, label: template.label.clone(), ..template });
    true
}

/// Where a new bin of `cells` would go: the first free spot from the back, filling bins
/// counting as free.
pub fn free_spot(placements: &[Placement], cells: [u32; 2], nx: u32, ny: u32) -> Option<(u32, u32)> {
    spot(&occupancy(placements, nx, ny), cells)
}

/// Adds `count` copies of a new content, `template` (its content set), where there is room.
/// Returns how many found room.
pub fn add_new(placements: &mut Vec<Placement>, template: Placement, count: u32, nx: u32, ny: u32) -> u32 {
    let Some(name) = template.content.clone() else { return 0 };
    let cells = template.cells();
    let Some((x, y)) = free_spot(placements, cells, nx, ny) else { return 0 };
    let overlaps = |p: &Placement| {
        let [w, d] = p.cells();
        p.x < x + cells[0] && x < p.x + w && p.y < y + cells[1] && y < p.y + d
    };
    placements.retain(|p| p.content.is_some() || !overlaps(p));
    placements.push(Placement { x, y, pinned: false, ..template });
    let mut added = 1;
    while added < count && add_copy(placements, &name, nx, ny) {
        added += 1;
    }
    added
}

/// Takes one copy of content `name` away, one that was not put somewhere by hand if there is
/// one. Taking the last one ends the content. `false` when it has no copy.
pub fn remove_copy(placements: &mut Vec<Placement>, name: &str) -> bool {
    let of = |p: &Placement| p.content.as_deref() == Some(name);
    let index = placements.iter().rposition(|p| of(p) && !p.pinned).or_else(|| placements.iter().rposition(of));
    match index {
        Some(i) => {
            placements.remove(i);
            true
        }
        None => false,
    }
}

/// Gives copy `index` a content of its own, named after the one it leaves ("Parts 2"), so its
/// settings can differ. Returns the new name.
pub fn separate(placements: &mut [Placement], index: usize) -> Option<String> {
    let base = placements.get(index)?.content.clone()?;
    let name = unique_name(placements, &base);
    placements[index].content = Some(name.clone());
    Some(name)
}

/// The indices of every copy of the contents of `indices` (a bin without a content stands for
/// itself).
pub fn copies_of(placements: &[Placement], indices: &[usize]) -> Vec<usize> {
    let names: Vec<&str> = indices.iter().filter_map(|&i| placements.get(i)?.content.as_deref()).collect();
    let mut out: Vec<usize> = (0..placements.len())
        .filter(|&i| placements[i].content.as_deref().is_some_and(|n| names.contains(&n)) || indices.contains(&i))
        .collect();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::validate_cover;
    use crate::model::Cover;

    fn bin(x: u32, y: u32, w: u32, d: u32, content: Option<&str>) -> Placement {
        Placement {
            content: content.map(Into::into),
            ..Placement::bin(x, y, BinSpec { cells: [w, d], units: 6, ..BinSpec::default() })
        }
    }

    #[test]
    fn contents_group_their_copies_in_order() {
        let p = vec![
            bin(0, 0, 2, 1, Some("Parts")),
            bin(2, 0, 1, 1, None),
            bin(0, 1, 2, 1, Some("Parts")),
            bin(3, 0, 1, 1, Some("Small")),
        ];
        let c = contents(&p);
        assert_eq!(
            c.iter().map(|c| (c.name.as_str(), c.count, c.first)).collect::<Vec<_>>(),
            [("Parts", 2, 0), ("Small", 1, 3)]
        );
        assert_eq!(cells_used(&p), 5, "the filling bin does not count");
    }

    #[test]
    fn old_projects_get_contents_for_what_was_set_up() {
        let mut p = vec![bin(0, 0, 1, 1, None), bin(1, 0, 1, 1, None), bin(2, 0, 1, 1, None), bin(3, 0, 1, 1, None)];
        p[1].label = Some("Screws".into());
        p[2].bin.dividers = [2, 2];
        p[3].bin.dividers = [2, 2];
        assert!(name_unnamed(&mut p, |p| p.label.clone().unwrap_or_else(|| "Bin".into())));
        let names: Vec<Option<&str>> = p.iter().map(|p| p.content.as_deref()).collect();
        assert_eq!(names, [None, Some("Screws"), Some("Bin"), Some("Bin")], "identical ones share one content");
        // Once there are contents, nothing is renamed again.
        p[0].bin.dividers = [3, 1];
        assert!(!name_unnamed(&mut p, |_| "x".into()));
        assert_eq!(p[0].content, None);
    }

    #[test]
    fn two_kinds_with_one_name_are_numbered() {
        let mut p = vec![bin(0, 0, 1, 1, None), bin(1, 0, 1, 1, None)];
        p[0].lid = true;
        p[1].bin.dividers = [2, 1];
        name_unnamed(&mut p, |_| "Bin".into());
        assert_eq!((p[0].content.as_deref(), p[1].content.as_deref()), (Some("Bin"), Some("Bin 2")));
    }

    #[test]
    fn arranging_keeps_what_was_put_by_hand_and_packs_the_rest_from_the_back() {
        let mut tall = bin(3, 0, 1, 2, Some("Tall"));
        tall.bin.units = 12;
        let mut pinned = bin(0, 0, 1, 1, Some("Pinned"));
        pinned.pinned = true;
        let p = vec![pinned.clone(), bin(1, 0, 2, 1, Some("Wide")), tall, bin(2, 1, 1, 1, None)];
        let (out, unplaced) = arrange(&p, 4, 3);
        assert!(unplaced.is_empty());
        assert!(out.iter().all(|p| p.content.is_some()), "filling bins go");
        assert!(out.contains(&pinned), "the pinned one stays where it was");
        let tall = out.iter().find(|p| p.content.as_deref() == Some("Tall")).unwrap();
        assert_eq!((tall.x, tall.y), (0, 1), "the tallest goes to the back first");
        validate_cover(4, 3, &out, Cover::Partial).unwrap();
    }

    #[test]
    fn copies_that_find_no_room_are_named() {
        let p = vec![bin(0, 0, 2, 2, Some("Big")), bin(0, 0, 2, 2, Some("Big"))];
        let (out, unplaced) = arrange(&p, 2, 3);
        assert_eq!((out.len(), unplaced), (1, vec!["Big".to_string()]));
    }

    #[test]
    fn a_copy_is_added_over_filling_bins_and_removed_again() {
        let mut p = vec![bin(0, 0, 1, 1, Some("Small")), bin(1, 0, 1, 1, None), bin(0, 1, 2, 1, None)];
        assert!(add_copy(&mut p, "Small", 2, 2));
        assert_eq!(contents(&p)[0].count, 2);
        // It went to the back row, where the 2×1 filling bin gave way.
        assert!(!p.iter().any(|q| q.content.is_none() && q.y == 1));
        validate_cover(2, 2, &p, Cover::Partial).unwrap();
        assert!(!add_copy(&mut p, "Missing", 2, 2));
        assert!(remove_copy(&mut p, "Small") && remove_copy(&mut p, "Small"));
        assert!(contents(&p).is_empty(), "the last copy ends the content");
        assert!(!remove_copy(&mut p, "Small"));
    }

    #[test]
    fn a_new_content_goes_where_there_is_room() {
        let mut p = vec![bin(0, 0, 1, 1, Some("Small")), bin(1, 0, 1, 1, None), bin(0, 1, 2, 1, None)];
        assert_eq!(free_spot(&p, [2, 1], 2, 2), Some((0, 1)));
        let new = bin(0, 0, 1, 1, Some("New"));
        assert_eq!(add_new(&mut p, new.clone(), 5, 2, 2), 3, "three of five find room");
        assert_eq!(contents(&p).iter().find(|c| c.name == "New").unwrap().count, 3);
        validate_cover(2, 2, &p, Cover::Partial).unwrap();
        assert_eq!(add_new(&mut p, new, 1, 2, 2), 0, "full");
    }

    #[test]
    fn no_room_no_copy() {
        let mut p = vec![bin(0, 0, 2, 2, Some("Big"))];
        assert!(!add_copy(&mut p, "Big", 2, 3));
        assert_eq!(p.len(), 1);
    }

    #[test]
    fn a_separated_copy_has_its_own_content() {
        let mut p =
            vec![bin(0, 0, 1, 1, Some("Parts")), bin(1, 0, 1, 1, Some("Parts")), bin(2, 0, 1, 1, Some("Parts 2"))];
        assert_eq!(separate(&mut p, 1).as_deref(), Some("Parts 3"));
        assert_eq!(contents(&p).len(), 3);
        assert_eq!(copies_of(&p, &[0]), [0]);
        p[1].content = Some("Parts".into());
        assert_eq!(copies_of(&p, &[0]), [0, 1]);
        assert_eq!(separate(&mut p, 9), None);
    }
}
