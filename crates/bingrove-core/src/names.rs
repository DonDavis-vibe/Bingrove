//! File names of the parts, ASCII. German like the original script, so existing print lists and
//! folders keep their names; English (`english`) for a Meshgrove that speaks English.

use crate::model::{
    BinSpec, DividerMode, EdgeMode, HolderSpec, LidSpec, MagnetMode, PlateBuild, PlateFloor, PlateStyle, Side, TapeSpec,
};

/// The word for the language: both stand side by side where they are used.
fn word(english: bool, de: &'static str, en: &'static str) -> &'static str {
    if english { en } else { de }
}

/// A side's initial: links, rechts, vorne, hinten, or left, right, front, back.
fn initial(side: Side, english: bool) -> char {
    if english { ['L', 'R', 'F', 'B'][side as usize] } else { side.letter() }
}

pub fn baseplate(row: usize, col: usize, cells: [u32; 2], build: PlateBuild, english: bool) -> String {
    let col = char::from(b'A' + col as u8);
    if build.wall {
        let kind = word(english, "wandplatte", "wallplate");
        return wall_plate(format!("{kind}_{}{col}_{}x{}", row + 1, cells[0], cells[1]), build, english);
    }
    let mut name = format!("baseplate_{}{col}_{}x{}", row + 1, cells[0], cells[1]);
    match build.floor {
        PlateFloor::Open => {}
        PlateFloor::Solid => name += word(english, "_boden", "_floor"),
        PlateFloor::Magnets => name += word(english, "_magnete", "_magnets"),
    }
    if build.floor != PlateFloor::Open {
        if build.style == PlateStyle::Full {
            name += word(english, "_voll", "_full");
        }
        if build.magnets_below {
            name += word(english, "_magnete_unten", "_magnets_below");
        }
        if build.mount.screws {
            name += word(english, "_schrauben", "_screws");
        }
        if build.mount.connectors {
            name += word(english, "_verbinder", "_connectors");
        }
    }
    name + ".stl"
}

/// A wall plate is always full; what tells them apart is the hooks, magnets and mounting.
fn wall_plate(mut name: String, build: PlateBuild, english: bool) -> String {
    if build.floor == PlateFloor::Magnets {
        name += word(english, "_magnete", "_magnets");
    }
    if build.hooks {
        name += word(english, "_haken", "_hooks");
    }
    if build.mount.screws {
        name += word(english, "_schrauben", "_screws");
    }
    if build.mount.connectors {
        name += word(english, "_verbinder", "_connectors");
    }
    if build.mount.skadis {
        name += "_skadis";
    }
    name + ".stl"
}

/// A bin hanging on a wall plate: compartments, open front, text, magnets; `_ohne_haken`
/// (`_no_hooks`) when it has no keyholes (a plate without hooks).
pub fn wall_bin(b: &BinSpec, hooks: bool, english: bool) -> String {
    let [gx, gy] = b.cells;
    let kind = if b.hopper { word(english, "wandschuette", "wallhopper") } else { word(english, "wandbin", "wallbin") };
    let mut name = format!("{kind}_{gx}x{gy}_{}u", b.units);
    name += &compartments(b, english);
    if b.open_front && !b.hopper {
        name += word(english, "_offen", "_open");
    }
    if let Some(text) = b.label_text.as_deref().map(slug).filter(|s| !s.is_empty()) {
        name += &format!("_{text}");
    }
    name += magnets(b, english);
    if !hooks {
        name += word(english, "_ohne_haken", "_no_hooks");
    }
    name + ".stl"
}

pub fn bin(b: &BinSpec, english: bool) -> String {
    let [gx, gy] = b.cells;
    let name = format!("bin_{gx}x{gy}_{}u", b.units);
    with_options(name, b, english)
}

/// A bin reaching into the margins: `randbin_` (`edgebin_`) and the extent per side, e.g.
/// `_L19.25`.
pub fn edge_bin(b: &BinSpec, extents: [f64; 4], mode: EdgeMode, english: bool) -> String {
    if extents.iter().all(|&e| e == 0.0) {
        return bin(b, english);
    }
    let [gx, gy] = b.cells;
    let mut name = format!("{}_{gx}x{gy}_{}u", word(english, "randbin", "edgebin"), b.units);
    for s in Side::ALL {
        let e = extents[s as usize];
        if e > 0.0 {
            name += &format!("_{}{}", initial(s, english), mm(e));
        }
    }
    if mode == EdgeMode::Resting {
        name += word(english, "_aufliegend", "_resting");
    }
    with_options(name, b, english)
}

/// Millimetres without trailing zeros: 19.25, 19.5, 19.
pub fn mm(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Free text as a file-name piece: ASCII letters and digits, umlauts spelled out, the rest
/// becomes one underscore, at most 24 characters.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let piece: &str = match c {
            'ä' => "ae",
            'ö' => "oe",
            'ü' => "ue",
            'Ä' => "Ae",
            'Ö' => "Oe",
            'Ü' => "Ue",
            'ß' => "ss",
            c if c.is_ascii_alphanumeric() => {
                out.push(c);
                continue;
            }
            _ => "_",
        };
        if piece != "_" || !out.ends_with('_') {
            out.push_str(piece);
        }
    }
    let out = out.trim_matches('_');
    out.chars().take(24).collect::<String>().trim_end_matches('_').to_string()
}

fn with_options(mut name: String, b: &BinSpec, english: bool) -> String {
    name += &compartments(b, english);
    if b.divider_mode == DividerMode::Grid {
        name += word(english, "_rasterfach", "_grid");
    }
    if b.label_tab {
        name += "_label";
        if b.label_side != Side::Back {
            name.push(initial(b.label_side, english));
        }
    }
    if b.scoop > 0 {
        name += &format!("{}{}", word(english, "_mulde", "_scoop"), b.scoop);
        let sides = b.scoops();
        if sides != [Side::Front] {
            name.extend(sides.iter().map(|&s| initial(s, english)));
        }
    }
    if b.open_front {
        name += word(english, "_offen", "_open");
    }
    if b.finger_cutouts && b.dividers != [1, 1] {
        name += word(english, "_finger", "_notches");
    }
    if let Some(w) = &b.window {
        name += &format!("{}{}", word(english, "_fenster", "_window"), mm(w.width));
    }
    if !b.cutouts.is_empty() {
        name += &format!("_{}{}", b.cutouts.len(), word(english, "ausschnitt", "cutout"));
    }
    if let Some(text) = b.label_text.as_deref().map(slug).filter(|s| !s.is_empty()) {
        name += &format!("_{text}");
    }
    if !b.lip {
        name += word(english, "_ohne_rand", "_no_lip");
    }
    name += magnets(b, english);
    name + ".stl"
}

fn compartments(b: &BinSpec, english: bool) -> String {
    match b.dividers {
        [1, 1] => String::new(),
        [x, y] => format!("_{x}x{y}{}", word(english, "fach", "split")),
    }
}

/// A 1x1 bin has only corner holes, so "corners" and "all" are the same part there.
fn magnets(b: &BinSpec, english: bool) -> &'static str {
    match b.magnets {
        MagnetMode::None => "",
        MagnetMode::Corners if b.cells != [1, 1] => word(english, "_magnete_ecken", "_magnets_corners"),
        MagnetMode::All | MagnetMode::Corners => word(english, "_magnete", "_magnets"),
    }
}

pub fn lid(l: &LidSpec, english: bool) -> String {
    let [gx, gy] = l.cells;
    let text = l.label.as_deref().map(slug).filter(|s| !s.is_empty()).map(|s| format!("_{s}")).unwrap_or_default();
    let clicks = if l.clicks { word(english, "_klick", "_click") } else { "" };
    format!("{}_{gx}x{gy}{clicks}{text}.stl", word(english, "deckel", "lid"))
}

/// The file of the body that fills a part's engraving: `<part>_schrift.stl` (`<part>_inlay.stl`).
pub fn inlay(part: &str, english: bool) -> String {
    format!("{}{}", part.strip_suffix(".stl").unwrap_or(part), word(english, "_schrift.stl", "_inlay.stl"))
}

/// The part whose engraving the file `inlay` fills, the other way round from [`inlay`].
pub fn inlaid(inlay: &str) -> String {
    let part = inlay.strip_suffix("_schrift.stl").or_else(|| inlay.strip_suffix("_inlay.stl"));
    part.map_or_else(|| inlay.to_string(), |p| format!("{p}.stl"))
}

pub fn holder(h: &HolderSpec, english: bool) -> String {
    match h {
        HolderSpec::Tape(t) => tape(t, english),
        h if h.is_wall() => wall_holder(h, true, english),
        _ => {
            let [gx, gy] = h.cells();
            format!("{}_{}_{gx}x{gy}_{}u.stl", word(english, "halter", "holder"), h.slug(english), h.units())
        }
    }
}

/// A holder hanging on a wall plate; `_ohne_haken` (`_no_hooks`) without keyholes.
pub fn wall_holder(h: &HolderSpec, hooks: bool, english: bool) -> String {
    let [gx, gy] = h.cells();
    let kind = word(english, "wandhalter", "wallholder");
    let hooks = if hooks { "" } else { word(english, "_ohne_haken", "_no_hooks") };
    format!("{kind}_{}_{gx}x{gy}_{}u{hooks}.stl", h.slug(english), h.units())
}

pub fn tape(t: &TapeSpec, english: bool) -> String {
    let [gx, gy] = t.cells();
    let n = t.stacks[0] * t.stacks[1];
    let (h, d) = (t.height, t.max_roll().floor() as i64);
    if english {
        let places = if n > 1 { "spots" } else { "spot" };
        format!("tape_{gx}x{gy}_{n}{places}_{h}high_upto{d}mm.stl")
    } else {
        let places = if n > 1 { "plaetze" } else { "platz" };
        format!("tape_{gx}x{gy}_{n}{places}_{h}hoch_bis{d}mm.stl")
    }
}

/// The hook that hangs a wall plate on a Skadis board.
pub fn skadis_hook(english: bool) -> String {
    word(english, "skadis_haken.stl", "skadis_hook.stl").into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Mount;

    #[test]
    fn names_match_the_python_script() {
        let build = |floor: PlateFloor, mount: Mount| PlateBuild { floor, mount, ..PlateBuild::default() };
        assert_eq!(baseplate(0, 1, [2, 4], build(PlateFloor::Open, Mount::default()), false), "baseplate_1B_2x4.stl");
        assert_eq!(
            baseplate(1, 0, [5, 3], build(PlateFloor::Magnets, Mount::default()), false),
            "baseplate_2A_5x3_magnete.stl"
        );
        let mount = Mount { screws: true, connectors: true, ..Mount::default() };
        assert_eq!(
            baseplate(0, 0, [5, 3], build(PlateFloor::Solid, mount), false),
            "baseplate_1A_5x3_boden_schrauben_verbinder.stl"
        );
        let full =
            PlateBuild { style: PlateStyle::Full, magnets_below: true, ..build(PlateFloor::Solid, Mount::default()) };
        assert_eq!(baseplate(0, 0, [5, 3], full, false), "baseplate_1A_5x3_boden_voll_magnete_unten.stl");
        let b = BinSpec { cells: [2, 1], units: 9, dividers: [2, 1], ..BinSpec::default() };
        assert_eq!(bin(&b, false), "bin_2x1_9u_2x1fach.stl");
        let b = BinSpec { cells: [1, 1], magnets: MagnetMode::Corners, lip: false, ..BinSpec::default() };
        assert_eq!(bin(&b, false), "bin_1x1_6u_ohne_rand_magnete.stl");
        let wall = PlateBuild { wall: true, hooks: true, style: PlateStyle::Full, ..build(PlateFloor::Magnets, mount) };
        assert_eq!(baseplate(0, 0, [8, 6], wall, false), "wandplatte_1A_8x6_magnete_haken_schrauben_verbinder.stl");
        let b = BinSpec { cells: [2, 1], units: 6, dividers: [3, 1], open_front: true, ..BinSpec::default() };
        assert_eq!(wall_bin(&b, true, false), "wandbin_2x1_6u_3x1fach_offen.stl");
        assert_eq!(wall_bin(&BinSpec::default(), false, false), "wandbin_1x1_6u_ohne_haken.stl");
        let t = TapeSpec { od: 103.0, stacks: [2, 1], height: 3, ..TapeSpec::default() };
        assert_eq!(tape(&t, false), "tape_5x3_2plaetze_3hoch_bis103mm.stl");
        let t = TapeSpec { od: 124.0, stacks: [1, 1], height: 2, ..TapeSpec::default() };
        assert_eq!(tape(&t, false), "tape_3x3_1platz_2hoch_bis124mm.stl");
    }

    #[test]
    fn names_in_english() {
        let mount = Mount { screws: true, connectors: true, ..Mount::default() };
        let floor = PlateBuild {
            floor: PlateFloor::Solid,
            mount,
            style: PlateStyle::Full,
            magnets_below: true,
            ..PlateBuild::default()
        };
        assert_eq!(
            baseplate(0, 0, [5, 3], floor, true),
            "baseplate_1A_5x3_floor_full_magnets_below_screws_connectors.stl"
        );
        let b = BinSpec { cells: [2, 2], label_tab: true, scoop: 60, ..BinSpec::default() };
        assert_eq!(
            edge_bin(&b, [19.25, 0.0, 0.0, 8.0], EdgeMode::Resting, true),
            "edgebin_2x2_6u_L19.25_B8_resting_label_scoop60.stl"
        );
        let b = BinSpec { cells: [2, 1], dividers: [3, 1], open_front: true, ..BinSpec::default() };
        assert_eq!(wall_bin(&b, false, true), "wallbin_2x1_6u_3x1split_open_no_hooks.stl");
        let l = LidSpec { cells: [2, 1], label: Some("Cable".into()), ..LidSpec::default() };
        let lid = lid(&l, true);
        assert_eq!(lid, "lid_2x1_click_Cable.stl");
        assert_eq!(inlay(&lid, true), "lid_2x1_click_Cable_inlay.stl");
        for english in [false, true] {
            assert_eq!(inlaid(&inlay(&lid, english)), lid);
        }
        let t = TapeSpec { od: 103.0, stacks: [2, 1], height: 3, ..TapeSpec::default() };
        assert_eq!(tape(&t, true), "tape_5x3_2spots_3high_upto103mm.stl");
    }

    /// Every holder and set there is: no German is left in the English names, and two that have
    /// names of their own in German have them in English too (one file would replace the other).
    #[test]
    fn every_holder_has_an_english_name() {
        use crate::catalog::{catalog, set, sets};
        use std::collections::BTreeSet;
        let german = [
            "halter",
            "wand",
            "akku",
            "loch",
            "loecher",
            "reihe",
            "stecker",
            "schraeg",
            "gestuft",
            "schlitz",
            "wiegen",
            "rampe",
            "ringe",
            "haken",
            "buegel",
            "koecher",
            "durch",
            "zoll",
            "inbus",
            "bohrer",
            "dreher",
            "laenger",
            "ratschen",
            "zangen",
            "scheren",
            "schluessel",
            "stifte",
            "pinsel",
            "flaschen",
            "kabel",
            "eckig",
            "liegend",
            "platz",
            "plaetze",
            "hoch",
        ];
        let mut pairs: Vec<(String, String)> =
            catalog().iter().map(|c| (holder(&c.holder, false), holder(&c.holder, true))).collect();
        for s in sets() {
            pairs.push((holder(&s.holder, false), holder(&set(s.id, true).unwrap().holder, true)));
        }
        for (de, en) in &pairs {
            let words = en.to_lowercase();
            // "holes" and "holder" are fine; "screwdriver" holds no German word.
            assert!(!german.iter().any(|w| words.contains(w)), "{de} is {en} in English");
        }
        let count = |f: fn(&(String, String)) -> &String| pairs.iter().map(f).collect::<BTreeSet<_>>().len();
        assert_eq!(count(|p| &p.0), count(|p| &p.1), "two holders got one name");
    }
}
