//! What goes in, as kinds of bins with a count: a content is every placement that carries its
//! name ([`Placement::content`]), its copies share their settings. Bins without a content only
//! fill the rest of a drawer that is filled exactly; the planner makes them anew where cells
//! stay empty. Where it leaves cells free (a wall, a surface, a drawer whose cells may stay
//! free) every bin is a content.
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
/// content, named by `name_of` (and numbered where two kinds would get one name). A plain bin
/// becomes one too when `keep(index)` says it is wanted, not fill the planner makes anew (every
/// bin of an old project, where the planner leaves cells free, a requested item); else it stays
/// what it was, the fill. Nothing changes when any bin has a content already.
pub fn name_unnamed(
    placements: &mut [Placement],
    name_of: impl Fn(&Placement) -> String,
    keep: impl Fn(usize) -> bool,
) -> bool {
    if placements.iter().any(|p| p.content.is_some()) {
        return false;
    }
    let mut kinds: Vec<(Placement, String)> = Vec::new();
    let mut changed = false;
    for (i, p) in placements.iter_mut().enumerate() {
        if is_plain(p) && !keep(i) {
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

/// The nearest free spot for `cells` to `from` (Manhattan distance; ties go to the back, then
/// to the left).
fn nearest(occ: &Occupancy, cells: [u32; 2], from: (u32, u32)) -> Option<(u32, u32)> {
    (0..occ.ny)
        .flat_map(|y| (0..occ.nx).map(move |x| (x, y)))
        .filter(|&(x, y)| occ.free(x, y, cells))
        .min_by_key(|&(x, y)| (x.abs_diff(from.0) + y.abs_diff(from.1), std::cmp::Reverse(y), x))
}

/// Packs `loose` around what `occ` holds, in the given order, scanning rows from the back
/// (`by_rows`) or columns from the left; `None` when one finds no room.
fn pack(occ: &Occupancy, loose: &[&Placement], by_rows: bool) -> Option<Vec<Placement>> {
    let mut occ = occ.clone();
    let mut out = Vec::with_capacity(loose.len());
    for p in loose {
        let cells = p.cells();
        let (x, y) = if by_rows {
            spot(&occ, cells)?
        } else {
            (0..occ.nx).find_map(|x| (0..occ.ny).rev().find(|&y| occ.free(x, y, cells)).map(|y| (x, y)))?
        };
        occ.take(x, y, cells);
        out.push(Placement { x, y, ..(*p).clone() });
    }
    Some(out)
}

/// Packs `loose` around what `occ` holds by trying spot after spot (from the back) and going
/// back when one finds no room; gives up after `budget` tries. The biggest go first.
fn search(occ: &mut Occupancy, loose: &[&Placement], at: &mut Vec<(u32, u32)>, budget: &mut u32) -> bool {
    let Some(p) = loose.get(at.len()) else { return true };
    let cells = p.cells();
    if cells[0] > occ.nx || cells[1] > occ.ny {
        return false;
    }
    for y in (0..=occ.ny - cells[1]).rev() {
        for x in 0..=occ.nx - cells[0] {
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            if !occ.free(x, y, cells) {
                continue;
            }
            occ.take(x, y, cells);
            at.push((x, y));
            if search(occ, loose, at, budget) {
                return true;
            }
            at.pop();
            occ.clear(x, y, cells);
        }
    }
    false
}

/// Lays the contents out afresh on an `nx` × `ny` grid: copies put somewhere by hand stay,
/// the others are packed (the tallest first, from the back), filling bins go (the planner fills
/// again). `None` when the copies cannot all be packed around the ones put by hand: then the
/// layout is better left as it is, nothing is dropped.
pub fn arrange(placements: &[Placement], nx: u32, ny: u32) -> Option<Vec<Placement>> {
    let mut occ = Occupancy::new(nx, ny);
    let mut out: Vec<Placement> = placements.iter().filter(|p| p.content.is_some()).cloned().collect();
    let mut loose: Vec<usize> = Vec::new();
    for (i, p) in out.iter().enumerate() {
        // One put by hand where it no longer fits (a smaller drawer) is packed with the rest.
        if p.pinned && occ.free(p.x, p.y, p.cells()) {
            occ.take(p.x, p.y, p.cells());
        } else {
            loose.push(i);
        }
    }
    // Sorting is stable: the copies of one content stay together in their order. The first
    // order is the solver's; the others are tried when it leaves a copy without room.
    type Key = fn(&Placement) -> (u32, u32);
    let orders: [Key; 4] = [
        |p| (p.bin.units, p.cells()[0] * p.cells()[1]),
        |p| (p.cells()[0] * p.cells()[1], p.bin.units),
        |p| (p.cells()[1], p.cells()[0]),
        |p| (p.cells()[0], p.cells()[1]),
    ];
    for by_rows in [true, false] {
        for key in orders {
            let mut order = loose.clone();
            order.sort_by_key(|&i| std::cmp::Reverse(key(&out[i])));
            let refs: Vec<&Placement> = order.iter().map(|&i| &out[i]).collect();
            if let Some(packed) = pack(&occ, &refs, by_rows) {
                // In the order they were: the list of contents keeps its order.
                for (i, p) in order.into_iter().zip(packed) {
                    out[i] = p;
                }
                return Some(out);
            }
        }
    }
    // The quick ways leave one without room: search, the biggest first.
    let mut order = loose;
    order.sort_by_key(|&i| std::cmp::Reverse((out[i].cells()[0] * out[i].cells()[1], out[i].bin.units)));
    let refs: Vec<&Placement> = order.iter().map(|&i| &out[i]).collect();
    let mut at = Vec::new();
    if !search(&mut occ, &refs, &mut at, &mut 200_000) {
        return None;
    }
    for (i, (x, y)) in order.into_iter().zip(at) {
        out[i].x = x;
        out[i].y = y;
    }
    Some(out)
}

/// Puts copy `index` where `to` says (its spot, and its size when it was resized), by hand:
/// arranging leaves it there. Filling bins under it give way; contents under it go to the
/// nearest free spot. `Err` names a content that would find no room; nothing changes then.
pub fn put(placements: &mut Vec<Placement>, index: usize, to: Placement, nx: u32, ny: u32) -> Result<(), String> {
    let name = |p: &Placement| p.content.clone().unwrap_or_else(|| format!("{}×{}", p.cells()[0], p.cells()[1]));
    let mut occ = Occupancy::new(nx, ny);
    if index >= placements.len() || !occ.free(to.x, to.y, to.cells()) {
        return Err(name(&to));
    }
    occ.take(to.x, to.y, to.cells());
    let mut out = placements.clone();
    out[index] = Placement { pinned: true, ..to };
    // Contents clear of it stay; the ones under it move, the nearest first.
    let mut displaced = Vec::new();
    for (i, p) in out.iter().enumerate() {
        if i == index || p.content.is_none() {
            continue;
        }
        if occ.free(p.x, p.y, p.cells()) {
            occ.take(p.x, p.y, p.cells());
        } else {
            displaced.push(i);
        }
    }
    for &i in &displaced {
        let cells = out[i].cells();
        match nearest(&occ, cells, (out[i].x, out[i].y)) {
            Some((x, y)) => {
                occ.take(x, y, cells);
                out[i].x = x;
                out[i].y = y;
                // Moved aside, not put there by hand: arranging may move it again.
                out[i].pinned = false;
            }
            // No room nearby: the contents not put by hand are laid out afresh around it.
            None => {
                let first = name(&out[i]);
                // Those under it were put by hand where it goes now: that spot is taken.
                for &j in &displaced {
                    out[j].pinned = false;
                }
                *placements = arrange(&out, nx, ny).ok_or(first)?;
                return Ok(());
            }
        }
    }
    // Filling bins where a content stands now give way; the planner fills around again.
    let mut kept = Vec::with_capacity(out.len());
    for (i, p) in out.into_iter().enumerate() {
        if i == index || p.content.is_some() {
            kept.push(p);
        } else if occ.free(p.x, p.y, p.cells()) {
            occ.take(p.x, p.y, p.cells());
            kept.push(p);
        }
    }
    *placements = kept;
    Ok(())
}

/// A kind of bin: everything but where it stands, whether it was put there by hand and its
/// content.
fn kind(p: &Placement) -> Placement {
    Placement { x: 0, y: 0, pinned: false, content: None, ..p.clone() }
}

/// Gives filling bin `index` a content: `name` when that content is the same kind of bin (it
/// is one copy more), else a new one with a number ("2×1 bin 2").
pub fn give_content(placements: &mut [Placement], index: usize, name: &str) {
    let Some(p) = placements.get(index) else { return };
    let same = placements.iter().find(|q| q.content.as_deref() == Some(name)).is_some_and(|q| kind(q) == kind(p));
    let name = if same { name.to_owned() } else { unique_name(placements, name) };
    placements[index].content = Some(name);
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
/// settings can differ; its caption follows when it had one. Returns the new name.
pub fn separate(placements: &mut [Placement], index: usize) -> Option<String> {
    let base = placements.get(index)?.content.clone()?;
    let name = unique_name(placements, &base);
    let p = &mut placements[index];
    p.content = Some(name.clone());
    if p.label.is_some() {
        p.label = Some(name.clone());
    }
    Some(name)
}

/// Places the copies `changed` anew after their footprint changed (another holder, another
/// size), around the contents that stay: each where it stood if it still fits, else at the
/// nearest free spot; when one finds none, the copies not put by hand are laid out afresh.
/// Filling bins under them give way. `Err` says how many copies would find no room; nothing
/// changes then.
pub fn refit(placements: &mut Vec<Placement>, changed: &[usize], nx: u32, ny: u32) -> Result<(), usize> {
    let mut occ = Occupancy::new(nx, ny);
    for (i, p) in placements.iter().enumerate() {
        if !changed.contains(&i) && p.content.is_some() && occ.free(p.x, p.y, p.cells()) {
            occ.take(p.x, p.y, p.cells());
        }
    }
    let mut out = placements.clone();
    let mut missing: usize = 0;
    for &i in changed {
        let Some(p) = out.get_mut(i) else { continue };
        let cells = p.cells();
        let at = if occ.free(p.x, p.y, cells) { Some((p.x, p.y)) } else { nearest(&occ, cells, (p.x, p.y)) };
        match at {
            Some((x, y)) => {
                occ.take(x, y, cells);
                (p.x, p.y) = (x, y);
            }
            None => missing += 1,
        }
    }
    let mut out = if missing == 0 {
        out
    } else {
        for &i in changed {
            if let Some(p) = out.get_mut(i) {
                p.pinned = false;
            }
        }
        arrange(&out, nx, ny).ok_or(missing)?
    };
    // Filling bins where a content stands now give way.
    let mut occ = Occupancy::new(nx, ny);
    for p in out.iter().filter(|p| p.content.is_some()) {
        occ.take(p.x, p.y, p.cells());
    }
    out.retain(|p| {
        p.content.is_some() || {
            let free = occ.free(p.x, p.y, p.cells());
            if free {
                occ.take(p.x, p.y, p.cells());
            }
            free
        }
    });
    *placements = out;
    Ok(())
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
        assert!(name_unnamed(&mut p, |p| p.label.clone().unwrap_or_else(|| "Bin".into()), |_| false));
        let names: Vec<Option<&str>> = p.iter().map(|p| p.content.as_deref()).collect();
        assert_eq!(names, [None, Some("Screws"), Some("Bin"), Some("Bin")], "identical ones share one content");
        // Once there are contents, nothing is renamed again.
        p[0].bin.dividers = [3, 1];
        assert!(!name_unnamed(&mut p, |_| "x".into(), |_| true));
        assert_eq!(p[0].content, None);
    }

    /// Davis's repros: an old wall or surface keeps its plain bins as contents, arranging and
    /// putting a bin onto them loses none; an old full drawer keeps its plain 3×1 bins.
    #[test]
    fn plain_bins_of_old_projects_are_kept() {
        // A wall: 3 plain trays and a hook holder, the planner fills nothing.
        let mut wall = vec![bin(0, 0, 2, 1, None), bin(2, 0, 2, 1, None), bin(0, 1, 2, 1, None), bin(2, 1, 1, 1, None)];
        wall[3].label = Some("Hooks".into());
        assert!(name_unnamed(&mut wall, |p| p.label.clone().unwrap_or_else(|| "Tray".into()), |_| true));
        assert!(wall.iter().all(|p| p.content.is_some()));
        assert_eq!(contents(&wall).iter().map(|c| c.count).sum::<u32>(), 4);
        let out = arrange(&wall, 4, 3).unwrap();
        assert_eq!(out.len(), 4, "arranging again keeps every bin");
        // A surface: the labelled bin dropped onto a plain one; the plain one moves aside.
        let mut surface =
            vec![bin(0, 0, 1, 1, None), bin(1, 0, 1, 1, None), bin(2, 0, 1, 1, None), bin(0, 1, 1, 1, None)];
        surface[0].label = Some("Screws".into());
        name_unnamed(&mut surface, |p| p.label.clone().unwrap_or_else(|| "Bin".into()), |_| true);
        let to = Placement { x: 1, y: 0, ..surface[0].clone() };
        put(&mut surface, 0, to, 3, 2).unwrap();
        assert_eq!(surface.len(), 4, "4 bins stay 4");
        validate_cover(3, 2, &surface, Cover::Partial).unwrap();
        // A full drawer of plain 3×1 bins: arranging keeps their size.
        let mut drawer = vec![bin(0, 0, 3, 1, None), bin(0, 1, 3, 1, None), bin(0, 2, 3, 1, None)];
        name_unnamed(&mut drawer, |_| "3×1 bin".into(), |_| true);
        let out = arrange(&drawer, 3, 3).unwrap();
        assert!(out.len() == 3 && out.iter().all(|p| p.cells() == [3, 1]), "{out:?}");
        // Without `keep` they stay the fill, as for a drawer the planner fills exactly.
        let mut fill = vec![bin(0, 0, 1, 1, None)];
        assert!(!name_unnamed(&mut fill, |_| "Bin".into(), |_| false));
    }

    /// A content whose copies grow (another holder) is placed anew: the copies that no longer
    /// fit where they stood move, none is dropped; with no room at all nothing changes.
    #[test]
    fn copies_that_grow_are_placed_anew() {
        let mut p: Vec<Placement> = (0..4).map(|x| bin(x, 0, 1, 1, Some("Small"))).collect();
        p.push(bin(0, 1, 4, 1, None));
        for q in p.iter_mut().take(4) {
            q.bin.cells = [2, 1];
        }
        refit(&mut p, &[0, 1, 2, 3], 4, 2).unwrap();
        assert_eq!(contents(&p)[0].count, 4, "every copy kept");
        assert!(p.iter().all(|q| q.content.is_some()), "the filling bin gave way");
        validate_cover(4, 2, &p, Cover::Partial).unwrap();
        let before = p.clone();
        let mut grown = p.clone();
        for q in &mut grown {
            q.bin.cells = [3, 1];
        }
        assert_eq!(refit(&mut grown, &[0, 1, 2, 3], 4, 2), Err(2), "two of them find no room");
        let mut same = before.clone();
        assert!(refit(&mut same, &[], 4, 2).is_ok());
        assert_eq!(same, before);
    }

    #[test]
    fn a_bin_moved_aside_is_not_pinned() {
        let mut a = bin(0, 0, 1, 1, Some("A"));
        a.pinned = true;
        let mut p = vec![a, bin(1, 0, 1, 1, Some("B"))];
        let to = Placement { x: 0, y: 0, ..p[1].clone() };
        put(&mut p, 1, to, 2, 2).unwrap();
        let a = p.iter().find(|q| q.content.as_deref() == Some("A")).unwrap();
        assert!(!a.pinned, "A was moved aside, not put there by hand");
    }

    #[test]
    fn two_kinds_with_one_name_are_numbered() {
        let mut p = vec![bin(0, 0, 1, 1, None), bin(1, 0, 1, 1, None)];
        p[0].lid = true;
        p[1].bin.dividers = [2, 1];
        name_unnamed(&mut p, |_| "Bin".into(), |_| false);
        assert_eq!((p[0].content.as_deref(), p[1].content.as_deref()), (Some("Bin"), Some("Bin 2")));
    }

    #[test]
    fn arranging_keeps_what_was_put_by_hand_and_packs_the_rest_from_the_back() {
        let mut tall = bin(3, 0, 1, 2, Some("Tall"));
        tall.bin.units = 12;
        let mut pinned = bin(0, 0, 1, 1, Some("Pinned"));
        pinned.pinned = true;
        let p = vec![pinned.clone(), bin(1, 0, 2, 1, Some("Wide")), tall, bin(2, 1, 1, 1, None)];
        let out = arrange(&p, 4, 3).unwrap();
        assert!(out.iter().all(|p| p.content.is_some()), "filling bins go");
        assert!(out.contains(&pinned), "the pinned one stays where it was");
        let tall = out.iter().find(|p| p.content.as_deref() == Some("Tall")).unwrap();
        assert_eq!((tall.x, tall.y), (0, 1), "the tallest goes to the back first");
        validate_cover(4, 3, &out, Cover::Partial).unwrap();
    }

    #[test]
    fn arranging_never_drops_a_copy() {
        // Two 2×2 on a 2×3 grid: one would find no room, so the layout stays as it is.
        let p = vec![bin(0, 0, 2, 2, Some("Big")), bin(0, 0, 2, 2, Some("Big"))];
        assert_eq!(arrange(&p, 2, 3), None);
        // A bin put in the middle by hand: rows from the back leave no room for the 1×3, the
        // columns do.
        let mut middle = bin(1, 1, 1, 1, Some("Middle"));
        middle.pinned = true;
        let mut long = bin(0, 0, 1, 3, Some("Long"));
        long.bin.units = 12;
        let p = vec![middle.clone(), long, bin(2, 0, 1, 3, Some("Long 2")), bin(1, 0, 1, 1, Some("Small"))];
        let out = arrange(&p, 3, 3).expect("another order packs them");
        assert_eq!(out.len(), 4);
        assert!(out.contains(&middle));
        validate_cover(3, 3, &out, Cover::Partial).unwrap();
    }

    #[test]
    fn a_bin_put_onto_others_wins_its_spot() {
        // Back row: A (2×1) and a filling bin; front row: B (1×1) and a filling 2×1.
        let mut p =
            vec![bin(0, 1, 2, 1, Some("A")), bin(2, 1, 1, 1, None), bin(0, 0, 1, 1, Some("B")), bin(1, 0, 2, 1, None)];
        // B goes onto A's left cell: A moves to the nearest free spot, the filling bin there gives way.
        let to = Placement { x: 0, y: 1, ..p[2].clone() };
        put(&mut p, 2, to, 3, 2).unwrap();
        let b = p.iter().find(|q| q.content.as_deref() == Some("B")).unwrap();
        assert_eq!((b.x, b.y, b.pinned), (0, 1, true), "where it was put, and staying there");
        let a = p.iter().find(|q| q.content.as_deref() == Some("A")).unwrap();
        assert_ne!((a.x, a.y), (0, 1));
        assert_eq!(contents(&p).len(), 2, "nothing vanished");
        validate_cover(3, 2, &p, Cover::Partial).unwrap();
        // Out of the grid, or no room for what is under it: nothing changes.
        let before = p.clone();
        let to = Placement { x: 2, ..p[0].clone() };
        assert!(put(&mut p, 0, to, 3, 2).is_err());
        assert_eq!(p, before);
        // No room right next to it: the others are laid out afresh around it.
        let mut q = vec![bin(0, 0, 2, 1, Some("Wide")), bin(0, 1, 1, 1, Some("C")), bin(1, 1, 1, 1, Some("D"))];
        let to = Placement { x: 0, y: 0, ..q[1].clone() };
        put(&mut q, 1, to, 2, 2).unwrap();
        assert_eq!(contents(&q).len(), 3);
        assert!(q.iter().any(|p| p.content.as_deref() == Some("C") && (p.x, p.y) == (0, 0)));
        validate_cover(2, 2, &q, Cover::Exact).unwrap();
        // No room at all: nothing changes.
        let row = vec![bin(0, 0, 2, 1, Some("Wide")), bin(2, 0, 1, 1, Some("C"))];
        let mut q = row.clone();
        let to = Placement { x: 1, ..q[1].clone() };
        assert_eq!(put(&mut q, 1, to, 3, 1), Err("Wide".into()));
        assert_eq!(q, row);
    }

    #[test]
    fn a_moved_filling_bin_joins_a_content_of_its_kind() {
        let mut p = vec![bin(0, 0, 2, 1, Some("2×1 bin")), bin(0, 1, 2, 1, None), bin(2, 0, 1, 1, None)];
        give_content(&mut p, 1, "2×1 bin");
        assert_eq!(contents(&p)[0].count, 2);
        p[2].bin.units = 3;
        give_content(&mut p, 2, "2×1 bin");
        assert_eq!(p[2].content.as_deref(), Some("2×1 bin 2"), "another kind, another content");
    }

    /// A tiny random walk of a user: moves, resizes, more and fewer copies and arranging, on
    /// drawers of every size; no copy ever vanishes and nothing overlaps.
    #[test]
    fn moving_and_arranging_at_random_loses_nothing() {
        let mut seed = 0x2545_f491_u64;
        let mut rnd = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % u64::from(n.max(1))) as u32
        };
        let h = crate::solver::Heights { back: 12, front: 6, max: 12 };
        let (mut moved, mut refused, mut arranged) = (0, 0, 0);
        for round in 0..300 {
            let (nx, ny) = (2 + rnd(6), 2 + rnd(6));
            let mixes = crate::suggest::suggest([nx, ny], 2 + rnd(6), 4);
            let Some(mix) = mixes.first() else { continue };
            let Some(mut p) = crate::suggest::place([nx, ny], mix, h) else { continue };
            for q in &mut p {
                q.content = Some(format!("{}×{}", q.cells()[0], q.cells()[1]));
            }
            let count = |p: &[Placement]| {
                let mut c: Vec<(String, u32)> = contents(p).into_iter().map(|c| (c.name, c.count)).collect();
                c.sort();
                c
            };
            for step in 0..20 {
                let before = count(&p);
                let pinned: Vec<Placement> = p.iter().filter(|q| q.pinned).cloned().collect();
                let i = rnd(p.len() as u32) as usize;
                match rnd(3) {
                    0 | 1 => {
                        let to = Placement { x: rnd(nx), y: rnd(ny), ..p[i].clone() };
                        let at = (to.x, to.y);
                        if put(&mut p, i, to, nx, ny).is_ok() {
                            assert_eq!((p[i].x, p[i].y, p[i].pinned), (at.0, at.1, true), "round {round} step {step}");
                            moved += 1;
                        } else {
                            refused += 1;
                        }
                    }
                    _ => {
                        if let Some(out) = arrange(&p, nx, ny) {
                            for q in &pinned {
                                assert!(out.contains(q), "round {round} step {step}: moved by hand, kept");
                            }
                            p = out;
                            arranged += 1;
                        }
                    }
                }
                assert_eq!(count(&p), before, "round {round} step {step}: no copy vanished");
                validate_cover(nx, ny, &p, Cover::Partial).unwrap_or_else(|e| panic!("round {round} step {step}: {e}"));
            }
        }
        assert!(moved > 500 && refused > 50 && arranged > 500, "the walk did walk: {moved} {refused} {arranged}");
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
        p[1].label = Some("Parts".into());
        assert_eq!(separate(&mut p, 1).as_deref(), Some("Parts 3"));
        assert_eq!(p[1].label.as_deref(), Some("Parts 3"), "its caption follows");
        assert_eq!(contents(&p).len(), 3);
        assert_eq!(copies_of(&p, &[0]), [0]);
        p[1].content = Some("Parts".into());
        assert_eq!(copies_of(&p, &[0]), [0, 1]);
        assert_eq!(separate(&mut p, 9), None);
    }
}
