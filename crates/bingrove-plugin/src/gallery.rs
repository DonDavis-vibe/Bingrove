//! The gallery that contents are added from: tiles with a picture and a caption (both
//! languages drawn into the picture), each standing for a few kinds of bin or holder.

use bingrove_core::catalog::{catalog, sets};
use bingrove_core::model::{BinSpec, HolderSpec, Placement, Side};

use crate::lang::{self, tr};

/// The tiles' pictures, English and German: 208 × 176 px, shown 104 points wide.
const PICTURES: &[(&str, &[u8], &[u8])] = &[
    ("plain", include_bytes!("../assets/tiles/plain-en.png"), include_bytes!("../assets/tiles/plain-de.png")),
    ("divided", include_bytes!("../assets/tiles/divided-en.png"), include_bytes!("../assets/tiles/divided-de.png")),
    ("small", include_bytes!("../assets/tiles/small-en.png"), include_bytes!("../assets/tiles/small-de.png")),
    ("scoop", include_bytes!("../assets/tiles/scoop-en.png"), include_bytes!("../assets/tiles/scoop-de.png")),
    (
        "batteries",
        include_bytes!("../assets/tiles/batteries-en.png"),
        include_bytes!("../assets/tiles/batteries-de.png"),
    ),
    ("bits", include_bytes!("../assets/tiles/bits-en.png"), include_bytes!("../assets/tiles/bits-de.png")),
    ("pens", include_bytes!("../assets/tiles/pens-en.png"), include_bytes!("../assets/tiles/pens-de.png")),
    ("shanks", include_bytes!("../assets/tiles/shanks-en.png"), include_bytes!("../assets/tiles/shanks-de.png")),
    ("sockets", include_bytes!("../assets/tiles/sockets-en.png"), include_bytes!("../assets/tiles/sockets-de.png")),
    (
        "screwdrivers",
        include_bytes!("../assets/tiles/screwdrivers-en.png"),
        include_bytes!("../assets/tiles/screwdrivers-de.png"),
    ),
    ("cradles", include_bytes!("../assets/tiles/cradles-en.png"), include_bytes!("../assets/tiles/cradles-de.png")),
    ("pliers", include_bytes!("../assets/tiles/pliers-en.png"), include_bytes!("../assets/tiles/pliers-de.png")),
    ("rings", include_bytes!("../assets/tiles/rings-en.png"), include_bytes!("../assets/tiles/rings-de.png")),
    ("cards", include_bytes!("../assets/tiles/cards-en.png"), include_bytes!("../assets/tiles/cards-de.png")),
    ("tape", include_bytes!("../assets/tiles/tape-en.png"), include_bytes!("../assets/tiles/tape-de.png")),
    ("tray", include_bytes!("../assets/tiles/tray-en.png"), include_bytes!("../assets/tiles/tray-de.png")),
    ("hopper", include_bytes!("../assets/tiles/hopper-en.png"), include_bytes!("../assets/tiles/hopper-de.png")),
    (
        "wall_holes",
        include_bytes!("../assets/tiles/wall_holes-en.png"),
        include_bytes!("../assets/tiles/wall_holes-de.png"),
    ),
    (
        "wall_cradles",
        include_bytes!("../assets/tiles/wall_cradles-en.png"),
        include_bytes!("../assets/tiles/wall_cradles-de.png"),
    ),
    (
        "wall_vslots",
        include_bytes!("../assets/tiles/wall_vslots-en.png"),
        include_bytes!("../assets/tiles/wall_vslots-de.png"),
    ),
    (
        "wall_hooks",
        include_bytes!("../assets/tiles/wall_hooks-en.png"),
        include_bytes!("../assets/tiles/wall_hooks-de.png"),
    ),
    (
        "wall_quivers",
        include_bytes!("../assets/tiles/wall_quivers-en.png"),
        include_bytes!("../assets/tiles/wall_quivers-de.png"),
    ),
];

/// The width a tile is shown at.
pub(crate) const TILE_WIDTH: f32 = 104.0;

/// A tile: what it shows and which kinds it stands for.
pub(crate) struct Tile {
    pub id: &'static str,
    /// "bins", "holders" or "wall".
    pub tab: &'static str,
    /// Catalogue entries it offers.
    pub entries: &'static [&'static str],
    /// Sets it offers: those whose holder this accepts.
    pub sets: fn(&HolderSpec) -> bool,
    /// Words to find it by, both languages.
    pub words: &'static str,
}

fn none(_: &HolderSpec) -> bool {
    false
}

pub(crate) const TILES: &[Tile] = &[
    Tile { id: "plain", tab: "bins", entries: &[], sets: none, words: "plain bin einfach" },
    Tile { id: "divided", tab: "bins", entries: &[], sets: none, words: "divided compartments geteilt fächer" },
    Tile { id: "small", tab: "bins", entries: &[], sets: none, words: "small parts screws kleinteile schrauben" },
    Tile { id: "scoop", tab: "bins", entries: &[], sets: none, words: "scoop label mulde" },
    Tile {
        id: "batteries",
        tab: "holders",
        entries: &["aa", "aaa", "c", "d", "18650", "21700"],
        sets: none,
        words: "batteries cells akku batterien zellen aa aaa 18650",
    },
    Tile { id: "bits", tab: "holders", entries: &["bits"], sets: none, words: "bits 1/4" },
    Tile {
        id: "pens",
        tab: "holders",
        entries: &["pens", "pens_lying"],
        sets: |h| matches!(h, HolderSpec::Row(r) if r.title.as_deref() == Some("Stifte")),
        words: "pens stifte",
    },
    Tile {
        id: "shanks",
        tab: "holders",
        entries: &["shank_6", "shank_6_35", "shank_8", "shank_12", "shank_12_7", "dremel", "hex_5_16", "hex_3_8"],
        sets: none,
        words: "router dremel shanks hex fräser schäfte",
    },
    Tile {
        id: "sockets",
        tab: "holders",
        entries: &["row"],
        sets: |h| matches!(h, HolderSpec::Row(r) if r.title.as_deref() != Some("Stifte")),
        words: "sockets drills hex keys nüsse bohrer inbus",
    },
    Tile {
        id: "screwdrivers",
        tab: "holders",
        entries: &["screwdrivers"],
        sets: none,
        words: "screwdrivers schraubendreher",
    },
    Tile {
        id: "cradles",
        tab: "holders",
        entries: &["cradles"],
        sets: |h| matches!(h, HolderSpec::Cradles(_)),
        words: "ratchets files extensions ratschen feilen verlängerungen",
    },
    Tile {
        id: "pliers",
        tab: "holders",
        entries: &[],
        sets: |h| matches!(h, HolderSpec::VSlots(_)),
        words: "pliers scissors wrenches zangen scheren schlüssel",
    },
    Tile {
        id: "rings",
        tab: "holders",
        entries: &[],
        sets: |h| matches!(h, HolderSpec::Rings(_)),
        words: "bottles cans spray spools flaschen dosen spulen",
    },
    Tile {
        id: "cards",
        tab: "holders",
        entries: &["sd", "usb", "cr2032", "swatches", "blades"],
        sets: none,
        words: "cards sd usb coin swatches blades karten knopfzellen",
    },
    Tile { id: "tape", tab: "holders", entries: &["tape"], sets: none, words: "tape rolls rollen" },
    Tile { id: "tray", tab: "wall", entries: &[], sets: none, words: "tray ablage" },
    Tile { id: "hopper", tab: "wall", entries: &[], sets: none, words: "hopper schütte" },
    Tile {
        id: "wall_holes",
        tab: "wall",
        entries: &["wall_holes"],
        sets: |h| matches!(h, HolderSpec::WallHoles(_)),
        words: "standing holes screwdrivers löcher",
    },
    Tile {
        id: "wall_cradles",
        tab: "wall",
        entries: &["wall_cradles"],
        sets: |h| matches!(h, HolderSpec::WallCradles(_)),
        words: "leaning sockets extensions hex fassungen",
    },
    Tile {
        id: "wall_vslots",
        tab: "wall",
        entries: &["wall_vslots"],
        sets: |h| matches!(h, HolderSpec::WallVSlots(_)),
        words: "v-slots pliers zangen",
    },
    Tile {
        id: "wall_hooks",
        tab: "wall",
        entries: &["wall_hooks"],
        sets: |h| matches!(h, HolderSpec::WallHooks(_)),
        words: "hooks hammer cable haken kabel",
    },
    Tile {
        id: "wall_quivers",
        tab: "wall",
        entries: &["wall_quivers"],
        sets: |h| matches!(h, HolderSpec::WallQuivers(_)),
        words: "quivers tubes pens köcher röhren",
    },
];

pub(crate) fn tile(id: &str) -> Option<&'static Tile> {
    TILES.iter().find(|t| t.id == id)
}

/// The tile's picture in the panel's language, as base64.
pub(crate) fn picture(id: &str) -> String {
    PICTURES
        .iter()
        .find(|(t, ..)| *t == id)
        .map(|(_, en, de)| base64(if lang::german() { de } else { en }))
        .unwrap_or_default()
}

/// A tile's caption, for texts beside it.
pub(crate) fn caption(id: &str) -> &'static str {
    match id {
        "plain" => tr("Einfacher Bin", "Plain bin"),
        "divided" => tr("Geteilter Bin", "Divided bin"),
        "small" => tr("Kleinteile", "Small parts"),
        "scoop" => tr("Mulde + Label", "Scoop + label"),
        "batteries" => tr("Batterien", "Batteries"),
        "bits" => tr("1/4\"-Bits", "1/4\" bits"),
        "pens" => tr("Stifte", "Pens"),
        "shanks" => tr("Schäfte", "Shanks"),
        "sockets" => tr("Nüsse, Bohrer", "Sockets, drills"),
        "screwdrivers" => tr("Schraubendreher", "Screwdrivers"),
        "cradles" => tr("Ratschen, Feilen", "Ratchets, files"),
        "pliers" => tr("Zangen, Scheren", "Pliers, scissors"),
        "rings" => tr("Flaschen, Dosen", "Bottles, cans"),
        "cards" => tr("Karten, SD", "Cards, SD"),
        "tape" => tr("Tape-Rollen", "Tape rolls"),
        "tray" => tr("Ablage", "Tray"),
        "hopper" => tr("Schütte", "Hopper"),
        "wall_holes" => tr("Löcher stehend", "Standing holes"),
        "wall_cradles" => tr("Fassungen lehnend", "Leaning sockets"),
        "wall_vslots" => tr("V-Schlitze", "V-slots"),
        "wall_hooks" => tr("Haken", "Hooks"),
        "wall_quivers" => tr("Köcher", "Quivers"),
        _ => "",
    }
}

/// Whether the tile has bins of a size to choose (not holders, whose size is their own).
pub(crate) fn is_bin(id: &str) -> bool {
    matches!(id, "plain" | "divided" | "small" | "scoop" | "tray" | "hopper")
}

/// The kinds a tile offers, as (value, label): catalogue ids and "set:<id>".
pub(crate) fn choices(t: &Tile) -> Vec<(String, String)> {
    let cat = catalog();
    let mut out: Vec<(String, String)> = t
        .entries
        .iter()
        .filter_map(|id| cat.iter().find(|c| c.id == *id))
        .map(|c| (c.id.to_string(), lang::label(c.id, c.label)))
        .collect();
    out.extend(
        sets().iter().filter(|s| (t.sets)(&s.holder)).map(|s| (format!("set:{}", s.id), lang::label(s.id, s.label))),
    );
    out
}

/// A new content of the tile's kind `choice` (a bin of `cells` and `units` for a bin's tile),
/// named `name`, standing at (0, 0) until it is placed.
pub(crate) fn template(tile: &str, choice: &str, cells: [u32; 2], units: u32, name: &str) -> Placement {
    let mut bin = BinSpec { cells, units, ..BinSpec::default() };
    match tile {
        "divided" => bin.dividers = [2, 1],
        "small" => bin.dividers = [2, 2],
        "scoop" => {
            bin.scoop = 60;
            bin.scoop_sides = vec![Side::Front];
            bin.label_tab = true;
        }
        "hopper" => bin.hopper = true,
        _ => {}
    }
    let mut p = Placement::bin(0, 0, bin);
    if !is_bin(tile) {
        match choice.strip_prefix("set:") {
            Some(set) => {
                if let Some(s) = sets().into_iter().find(|s| s.id == set) {
                    p.holder = Some(s.holder);
                    crate::panel::refresh_holder(&mut p);
                }
            }
            None => crate::panel::set_holder(&mut p, choice),
        }
    }
    p.content = Some(name.to_owned());
    p.label = Some(name.to_owned());
    p
}

/// Standard base64 of `bytes`, for pictures in the panel.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn every_tile_has_pictures_a_caption_and_something_to_add() {
        lang::set("en");
        for t in TILES {
            assert!(PICTURES.iter().any(|(id, en, de)| *id == t.id && !en.is_empty() && !de.is_empty()), "{}", t.id);
            assert!(!caption(t.id).is_empty(), "{}", t.id);
            assert!(is_bin(t.id) || !choices(t).is_empty(), "{} offers nothing", t.id);
            for (value, _) in choices(t) {
                let p = template(t.id, &value, [1, 1], 6, "x");
                assert!(p.holder.is_some(), "{}: {value} gives no holder", t.id);
                assert_eq!(p.holder.as_ref().unwrap().is_wall(), t.tab == "wall", "{}: {value}", t.id);
            }
        }
    }
}
