//! The drawer panel: form on the left, the plan as a grid in the middle, parts and a 3D view
//! on the right. Every change re-plans (cheap); geometry only runs for the 3D view and the
//! export job.

use std::cell::RefCell;
use std::cmp::Ordering;

use bingrove_core::catalog::{self, cradle_cells, holes_grid, rings_grid, row_cells, sets, vslot_cells};
use bingrove_core::contents;
use bingrove_core::grid::Zone;
use bingrove_core::model::{
    Align, BinSpec, Cover, CradleSlot, Cutout, DrawerProject, Drive, EdgeMode, HolderSpec, HoleShape, Kind, Placement,
    PlateFloor, PlateStyle, RoundItem, RowHole, Side, VSlot,
};
use bingrove_core::names::mm;
use bingrove_core::outcome::{BundleFinished, BundleOutcome};
use bingrove_core::plan::{PartSpec, Plan};
use bingrove_core::silhouette::{self, Down};
use bingrove_core::spec::{GRID, UNIT};
use bingrove_core::suggest::{self, Mix};
use meshgrove_plugin_api::guest::library;
use meshgrove_plugin_api::guest::{self, GuestPanel, MeshData};
use meshgrove_plugin_api::ui::{
    self, Action, Choice, Effect, Event, FormRow, GridChange, GridEditor, GridItem, GridZone, JobSpec, Level, Node,
    Tab, TableColumn, TableRow, TextStyle, Unit, View,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::gallery;
use crate::lang::{self, tf, tr};
use crate::{ListMode, default_project, plan};
use bingrove_core::catalog::catalog;

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PanelState {
    pub project: DrawerProject,
    pub lists: ListMode,
    /// Grows with every change, so the 3D view asks for the mesh anew.
    pub revision: u64,
    /// Part shown in the 3D view; None = the whole drawer.
    pub selected_part: Option<usize>,
    pub selected_items: Vec<String>,
    pub busy: bool,
    pub message: Option<(Level, String)>,
    /// A library model whose outline the next "Silhouette" action cuts into a bin.
    pub model_id: String,
    pub model_down: Down,
    /// The preview the 3D view shows (a key into `/data/preview`), the one a job is computing,
    /// and how far that job is.
    pub preview: Option<String>,
    pub preview_job: Option<String>,
    pub preview_progress: Option<(f32, String)>,
    /// How many bins the user asked for (0: not said), and a mix of sizes they typed that does
    /// not fit yet, with the reason.
    pub bins_wanted: u32,
    pub mix_edit: Option<(Mix, String)>,
    /// The step the left column shows: [`STEP_SPACE`] … [`STEP_PRINT`].
    pub tab: usize,
    /// The library folder the user chose for the files, as Meshgrove's token and its label
    /// ("Werkstatt/Boxen"); none: `Gridfinity/<name>` in the import library.
    pub target: Option<(String, String)>,
    /// The files go into one ZIP saved anywhere, not into the library.
    pub zip: bool,
    /// The furthest step the user has been to; the steps up to it keep their tick.
    pub reached: usize,
    /// Contents being added from the gallery; none: the contents list shows.
    pub adding: Option<Adding>,
    /// What the saved state was written by: 0 before the four steps and contents (its `tab`
    /// counted Project, Layout, Output, and its plain bins were all wanted), [`STATE_VERSION`]
    /// since.
    #[serde(default)]
    pub version: u32,
}

/// The version of [`PanelState`] this Bingrove writes.
const STATE_VERSION: u32 = 1;

/// The gallery's state while contents are added.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Adding {
    /// "bins" or "holders" (a wall: its parts).
    pub tab: String,
    pub search: String,
    /// The picked tile, and in it the picked kind (a catalogue id, "set:<id>" or a bin's tile).
    pub tile: Option<String>,
    pub choice: String,
    /// A plain bin's footprint and height.
    pub cells: [u32; 2],
    pub units: u32,
    pub count: u32,
}

/// The four steps of the left column.
const STEP_SPACE: usize = 0;
const STEP_PLATE: usize = 1;
const STEP_CONTENTS: usize = 2;
const STEP_PRINT: usize = 3;

impl Default for PanelState {
    fn default() -> Self {
        PanelState {
            project: default_project(),
            lists: ListMode::Both,
            revision: 0,
            selected_part: None,
            selected_items: vec![],
            busy: false,
            message: None,
            model_id: String::new(),
            model_down: Down::Z,
            preview: None,
            preview_job: None,
            preview_progress: None,
            bins_wanted: 0,
            mix_edit: None,
            tab: 0,
            target: None,
            zip: false,
            reached: 0,
            adding: None,
            version: STATE_VERSION,
        }
    }
}

/// The bins of a plan as a mix of footprints (holders left out).
fn bins_of(p: &Plan) -> Mix {
    Mix::of(p.placements.iter().filter_map(|pl| match &p.parts[pl.part].part {
        PartSpec::Bin { spec, .. } | PartSpec::WallBin { spec, .. } => Some(spec.cells),
        _ => None,
    }))
}

impl PanelState {
    /// A project file opened in the panel. One from before contents keeps every bin it had:
    /// its plain bins become contents too.
    pub(crate) fn from_project(mut project: DrawerProject) -> Self {
        contents::name_unnamed(&mut project.placements, content_name_of, |_| true);
        PanelState { project, ..PanelState::default() }
    }

    /// A state saved by an older Bingrove: its plain bins were wanted bins (they become
    /// contents, so arranging keeps them), and its tab means the step of the same part.
    fn upgrade(&mut self) {
        if self.version < 1 {
            contents::name_unnamed(&mut self.project.placements, content_name_of, |_| true);
            // Project, Layout, Output → Space, Contents, Print.
            self.tab = match self.tab {
                1 => STEP_CONTENTS,
                2 => STEP_PRINT,
                _ => STEP_SPACE,
            };
            self.reached = self.reached.max(self.tab);
        }
        self.version = STATE_VERSION;
    }
}

pub(crate) struct DrawerPanel {
    state: RefCell<PanelState>,
    plan: RefCell<Option<Result<Plan, String>>>,
}

/// A short name of a holder for its grid cell.
fn holder_label(h: &HolderSpec) -> String {
    match h {
        HolderSpec::Tape(_) => "Tape".into(),
        HolderSpec::Holes(s) => s.item.slug().to_uppercase(),
        HolderSpec::Bits(_) => "Bits".into(),
        HolderSpec::Troughs(t) => {
            if t.handle.is_some() {
                tr("Schraubendreher", "Screwdrivers").into()
            } else {
                tr("liegend", "lying").into()
            }
        }
        HolderSpec::Row(r) => r.title.clone().unwrap_or_else(|| tf!("{} Löcher", "{} holes", r.hole_count())),
        HolderSpec::Slots(_) => tr("Schlitze", "Slots").into(),
        HolderSpec::Cradles(c) => c.title.clone().unwrap_or_else(|| tf!("{} Wiegen", "{} cradles", c.slots.len())),
        HolderSpec::VSlots(v) => v.title.clone().unwrap_or_else(|| tf!("{} V-Schlitze", "{} V-slots", v.slots.len())),
        HolderSpec::Rings(r) => r.label.clone().unwrap_or_else(|| tf!("Ringe {}", "Rings {}", mm(r.d))),
        HolderSpec::WallHoles(w) => {
            w.title.clone().unwrap_or_else(|| tf!("{} Löcher", "{} holes", w.count[0] * w.count[1]))
        }
        HolderSpec::WallCradles(w) => w.title.clone().unwrap_or_else(|| tf!("{} Wiegen", "{} cradles", w.slots.len())),
        HolderSpec::WallVSlots(w) => {
            w.title.clone().unwrap_or_else(|| tf!("{} V-Schlitze", "{} V-slots", w.slots.len()))
        }
        HolderSpec::WallHooks(w) => w.title.clone().unwrap_or_else(|| {
            if w.saddle { tr("Bügel", "Bracket").into() } else { tf!("{} Haken", "{} hooks", w.arms.max(1)) }
        }),
        HolderSpec::WallQuivers(w) => w.title.clone().unwrap_or_else(|| tf!("{} Röhren", "{} tubes", w.tubes.len())),
    }
}

/// Makes placement `p` the catalogue holder `id` on its cells, or a plain bin for any other id.
pub(crate) fn set_holder(p: &mut Placement, id: &str) {
    // V-slots and rings have no catalogue entry of their own: they start from a set (pliers,
    // bottles), whose sizes stay editable.
    let from_set = match id {
        "vslots" => Some("pliers"),
        "rings" => Some("bottles"),
        _ => None,
    };
    if let Some(set) = from_set.and_then(|id| catalog::set(id, lang::english())) {
        p.holder = Some(set.holder);
        refresh_holder(p);
        return;
    }
    match catalog().into_iter().find(|c| c.id == id) {
        Some(entry) => {
            let holder = entry.holder.with_cells(p.cells());
            p.bin.cells = holder.cells();
            p.bin.units = holder.units();
            p.holder = Some(holder);
        }
        None => p.holder = None,
    }
}

/// The holder fields of the selection form ("sel_" stripped) that carry numbers.
const HOLDER_FIELDS: [&str; 53] = [
    "wk_arms",
    "wk_gap",
    "wk_reach",
    "wk_tip",
    "wk_arm_w",
    "wk_thick",
    "wq_depth",
    "wq_wall",
    "wq_clear",
    "wh_d",
    "wh_depth",
    "wh_nx",
    "wh_ny",
    "wh_tilt",
    "wh_clear",
    "wc_angle",
    "wc_clear",
    "wc_depth",
    "wv_len",
    "wv_clear",
    "window_w",
    "window_angle",
    "cradle_angle",
    "cradle_clear",
    "row_tilt",
    "vslot_clear",
    "ring_d",
    "ring_h",
    "ring_nx",
    "ring_ny",
    "ring_clear",
    "hole_d",
    "hole_h",
    "clear",
    "hole_depth",
    "hole_pitch",
    "hole_nx",
    "hole_ny",
    "hole_chamfer",
    "trough_d",
    "trough_len",
    "handle",
    "trough_n",
    "tape_od",
    "tape_h",
    "tape_sx",
    "tape_sy",
    "slot_w",
    "slot_depth",
    "slot_pitch",
    "slot_len",
    "slot_n",
    "row_clear",
];

/// Sets one numeric holder field of placement `p`; a changed hole size makes the item a custom one.
fn holder_field(p: &mut Placement, field: &str, v: f64) {
    let whole = |v: f64| v.round().max(0.0) as u32;
    if let Some(w) = &mut p.bin.window {
        match field {
            "window_w" => w.width = v.max(6.0),
            "window_angle" => w.angle = v.clamp(0.0, 45.0),
            _ => {}
        }
    }
    match (&mut p.holder, field) {
        (Some(HolderSpec::Holes(h)), "hole_d" | "hole_h") => {
            let (d, height) = h.item.size();
            h.item = if field == "hole_d" {
                RoundItem::Custom { d: v.max(1.0), h: height }
            } else {
                RoundItem::Custom { d, h: v.max(5.0) }
            };
        }
        (Some(HolderSpec::Holes(h)), "clear") => h.clearance = v.clamp(0.0, 5.0),
        (Some(HolderSpec::Holes(h)), "hole_depth") => h.depth = (v > 0.0).then_some(v),
        (Some(HolderSpec::Holes(h)), "hole_pitch") => h.pitch = (v > 0.0).then_some(v),
        (Some(HolderSpec::Holes(h)), "hole_nx" | "hole_ny") => {
            let mut c = h.count.unwrap_or_else(|| holes_grid(h));
            c[usize::from(field == "hole_ny")] = whole(v);
            h.count = (c[0] > 0 && c[1] > 0).then_some(c);
        }
        (Some(HolderSpec::Holes(h)), "hole_chamfer") => h.chamfer = v.clamp(0.0, 3.0),
        (Some(HolderSpec::Troughs(t)), "trough_d") => t.diameter = v.max(2.0),
        (Some(HolderSpec::Troughs(t)), "trough_len") => t.length = v.max(20.0),
        (Some(HolderSpec::Troughs(t)), "handle") => t.handle = (v > 0.0).then_some(v),
        (Some(HolderSpec::Troughs(t)), "trough_n") => t.count = (v >= 1.0).then(|| whole(v)),
        (Some(HolderSpec::Tape(t)), "tape_od") => t.od = v.max(30.0),
        (Some(HolderSpec::Tape(t)), "tape_h") => t.height = whole(v).clamp(1, 10),
        (Some(HolderSpec::Tape(t)), "tape_sx") => t.stacks[0] = whole(v).clamp(1, 6),
        (Some(HolderSpec::Tape(t)), "tape_sy") => t.stacks[1] = whole(v).clamp(1, 6),
        (Some(HolderSpec::Slots(s)), "slot_w") => s.width = v.max(0.5),
        (Some(HolderSpec::Slots(s)), "slot_depth") => s.depth = v.max(2.0),
        (Some(HolderSpec::Slots(s)), "slot_pitch") => s.pitch = v.max(1.0),
        (Some(HolderSpec::Slots(s)), "slot_len") => s.length = (v > 0.0).then_some(v),
        (Some(HolderSpec::Slots(s)), "slot_n") => s.count = (v >= 1.0).then(|| whole(v)),
        (Some(HolderSpec::Row(r)), "row_clear") => r.clearance = v.clamp(0.0, 5.0),
        (Some(HolderSpec::Cradles(c)), "cradle_angle") => c.angle = v.clamp(0.0, 30.0),
        (Some(HolderSpec::Cradles(c)), "cradle_clear") => c.clearance = v.clamp(0.0, 5.0),
        (Some(HolderSpec::Row(r)), "row_tilt") => r.tilt = v.clamp(0.0, 30.0),
        (Some(HolderSpec::VSlots(vs)), "vslot_clear") => vs.clearance = v.clamp(0.0, 5.0),
        (Some(HolderSpec::Rings(r)), "ring_d") => r.d = v.max(5.0),
        (Some(HolderSpec::Rings(r)), "ring_h") => r.height = v.max(3.0),
        (Some(HolderSpec::Rings(r)), "ring_nx" | "ring_ny") => {
            let mut c = r.count.unwrap_or_else(|| rings_grid(r));
            c[usize::from(field == "ring_ny")] = whole(v);
            r.count = (c[0] > 0 && c[1] > 0).then_some(c);
        }
        (Some(HolderSpec::Rings(r)), "ring_clear") => r.clearance = v.clamp(0.0, 5.0),
        (Some(HolderSpec::WallHoles(w)), "wh_d") => w.d = v.clamp(1.0, 80.0),
        (Some(HolderSpec::WallHoles(w)), "wh_depth") => w.depth = v.clamp(3.0, 120.0),
        (Some(HolderSpec::WallHoles(w)), "wh_nx") => w.count[0] = whole(v).clamp(1, 40),
        (Some(HolderSpec::WallHoles(w)), "wh_ny") => w.count[1] = whole(v).clamp(1, 10),
        (Some(HolderSpec::WallHoles(w)), "wh_tilt") => w.tilt = v.clamp(0.0, 30.0),
        (Some(HolderSpec::WallHoles(w)), "wh_clear") => w.clearance = v.clamp(0.0, 5.0),
        (Some(HolderSpec::WallCradles(w)), "wc_angle") => w.angle = v.clamp(0.0, 30.0),
        (Some(HolderSpec::WallCradles(w)), "wc_clear") => w.clearance = v.clamp(0.0, 5.0),
        (Some(HolderSpec::WallCradles(w)), "wc_depth") => {
            for slot in &mut w.slots {
                slot.depth = Some(v.clamp(3.0, 80.0));
            }
        }
        (Some(HolderSpec::WallVSlots(w)), "wv_len") => w.length = v.clamp(10.0, 150.0),
        (Some(HolderSpec::WallVSlots(w)), "wv_clear") => w.clearance = v.clamp(0.0, 5.0),
        (Some(HolderSpec::WallHooks(w)), "wk_arms") => w.arms = whole(v).clamp(1, 6),
        (Some(HolderSpec::WallHooks(w)), "wk_gap") => w.gap = v.clamp(0.0, 150.0),
        (Some(HolderSpec::WallHooks(w)), "wk_reach") => w.reach = v.clamp(15.0, 150.0),
        (Some(HolderSpec::WallHooks(w)), "wk_tip") => w.tip = v.clamp(0.0, 60.0),
        (Some(HolderSpec::WallHooks(w)), "wk_arm_w") => w.arm_w = v.clamp(5.0, 200.0),
        (Some(HolderSpec::WallHooks(w)), "wk_thick") => w.thick = v.clamp(3.0, 30.0),
        (Some(HolderSpec::WallQuivers(w)), "wq_depth") => {
            for tube in &mut w.tubes {
                tube.depth = Some(v.clamp(10.0, 300.0));
            }
        }
        (Some(HolderSpec::WallQuivers(w)), "wq_wall") => w.wall = v.clamp(0.8, 4.0),
        (Some(HolderSpec::WallQuivers(w)), "wq_clear") => w.clearance = v.clamp(0.0, 5.0),
        _ => {}
    }
    refresh_holder(p);
}

/// "14x40=Zange, 10x35" as V-slots: thickness × depth, with a label after "=".
fn parse_vslots(text: &str) -> Vec<VSlot> {
    text.split([',', ';'])
        .filter_map(|part| {
            let part = part.trim();
            let (size, label) = match part.split_once('=') {
                Some((s, l)) => (s.trim(), l.trim()),
                None => (part, ""),
            };
            let (w, d) = size.split_once(['x', '×'])?;
            let (width, depth): (f64, f64) = (w.trim().parse().ok()?, d.trim().parse().ok()?);
            (width > 0.0 && depth > 0.0).then(|| VSlot { width, depth, label: label.to_string() })
        })
        .collect()
}

fn vslot_text(slots: &[VSlot]) -> String {
    slots
        .iter()
        .map(|s| {
            let size = format!("{}x{}", mm(s.width), mm(s.depth));
            if s.label.is_empty() { size } else { format!("{size}={}", s.label) }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// "22x150=1/4, 30x200=3/8" as cradle places: width × length, with a label after "=".
fn parse_cradles(text: &str) -> Vec<CradleSlot> {
    text.split([',', ';'])
        .filter_map(|part| {
            let part = part.trim();
            let (size, label) = match part.split_once('=') {
                Some((s, l)) => (s.trim(), l.trim()),
                None => (part, ""),
            };
            let (w, l) = size.split_once(['x', '×'])?;
            let (width, length): (f64, f64) = (w.trim().parse().ok()?, l.trim().parse().ok()?);
            (width > 0.0 && length > 0.0).then(|| CradleSlot { width, length, label: label.to_string() })
        })
        .collect()
}

fn cradle_text(slots: &[CradleSlot]) -> String {
    slots
        .iter()
        .map(|s| {
            let size = format!("{}x{}", mm(s.width), mm(s.length));
            if s.label.is_empty() { size } else { format!("{size}={}", s.label) }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Sets a placement's height: a holder keeps it as its own, so its pattern no longer decides.
fn set_units(p: &mut Placement, units: u32) {
    if let Some(h) = &mut p.holder {
        h.set_units(Some(units));
    }
    p.bin.units = units;
}

/// After a holder changed: a row's footprint follows its holes, tape its rolls, and the bin takes
/// the holder's cells and height.
pub(crate) fn refresh_holder(p: &mut Placement) {
    match &mut p.holder {
        Some(HolderSpec::Row(r)) => r.cells = row_cells(r),
        Some(HolderSpec::Cradles(c)) => c.cells = cradle_cells(c),
        Some(HolderSpec::VSlots(v)) => v.cells = vslot_cells(v),
        Some(HolderSpec::WallHoles(w)) => w.cells = w.clone().fit().cells,
        Some(HolderSpec::WallCradles(w)) => w.cells = w.clone().fit().cells,
        Some(HolderSpec::WallVSlots(w)) => w.cells = w.clone().fit().cells,
        Some(HolderSpec::WallHooks(w)) => w.cells = w.clone().fit().cells,
        Some(HolderSpec::WallQuivers(w)) => w.cells = w.clone().fit().cells,
        _ => {}
    }
    if let Some(h) = &p.holder {
        p.bin.cells = h.cells();
        p.bin.units = h.units();
    }
}

/// What the strip of a margin in the plan says, with `cell` points to a cell: how wide it is, where
/// that can be read. Meshgrove writes 11 points high and draws the bins over what sticks out, and
/// half a number is worse than none ([`summary`] has all four). The strips at the `sides` are
/// narrow, so theirs goes without the unit.
fn margin_label(margin: f64, cell: f64, sides: bool) -> Option<String> {
    let room = margin / GRID * cell;
    let text = format!("{margin:.1}");
    if sides {
        let text = text.trim_end_matches(".0");
        (room >= 6.0 * text.len() as f64).then(|| text.to_string())
    } else {
        (room >= 8.0).then(|| format!("{text} mm"))
    }
}

/// The plan in one line: the grid, its margins or cells, the plate pieces, how much is used.
fn summary(p: &Plan) -> String {
    let g = &p.grid;
    let zone = |side: Side| match g.zone(side) {
        Zone::Edge => tf!("{:.1} mm Randzone", "{:.1} mm edge zone", g.margin(side)),
        Zone::Solid => tf!("{:.1} mm fest", "{:.1} mm solid", g.margin(side)),
    };
    if p.kind == Kind::Wall {
        tf!(
            "Wand {} × {} Zellen ({:.0} × {:.0} mm) · {} Plattenteile · {} · {:.0} % belegt",
            "Wall {} × {} cells ({:.0} × {:.0} mm) · {} plate pieces · {} · {:.0} % used",
            g.cells[0],
            g.cells[1],
            g.plate[0],
            g.plate[1],
            p.pieces.len(),
            if p.plate.hooks { tr("Haken", "hooks") } else { tr("nur Magnete", "magnets only") },
            p.usable_area()
        )
    } else if p.kind == Kind::Surface {
        tf!(
            "Fläche {} × {} Zellen ({:.0} × {:.0} mm) · {} Plattenteile · {:.0} % belegt",
            "Surface {} × {} cells ({:.0} × {:.0} mm) · {} plate pieces · {:.0} % used",
            g.cells[0],
            g.cells[1],
            g.plate[0],
            g.plate[1],
            p.pieces.len(),
            p.usable_area()
        )
    } else {
        tf!(
            "Raster {} × {} ({:.0} × {:.0} mm) · L/R {} / {} · V/H {} / {} · {} Plattenteile · {:.0} % nutzbar",
            "Grid {} × {} ({:.0} × {:.0} mm) · L/R {} / {} · F/B {} / {} · {} plate pieces · {:.0} % usable",
            g.cells[0],
            g.cells[1],
            g.cells[0] as f64 * GRID,
            g.cells[1] as f64 * GRID,
            zone(Side::Left),
            zone(Side::Right),
            zone(Side::Front),
            zone(Side::Back),
            p.pieces.len(),
            p.usable_area()
        )
    }
}

/// A section's heading over its form, with a line above it after the first section.
fn section(nodes: &mut Vec<Node>, title: &str) {
    if !nodes.is_empty() {
        nodes.push(Node::Separator);
    }
    nodes.push(Node::Label { text: title.into(), style: TextStyle::Strong });
}

/// The sign between two fields of a size or a pair.
fn times() -> Node {
    Node::Label { text: "×".into(), style: TextStyle::Body }
}

/// One of a few, side by side.
fn radio(id: &str, options: &[(&str, &str)], selected: &str) -> Node {
    Node::Radio {
        id: id.into(),
        options: options.iter().map(|(v, l)| Choice { value: (*v).into(), label: (*l).into() }).collect(),
        selected: selected.into(),
    }
}

/// An angle in degrees.
fn degrees(id: &str, value: f64, min: f64, max: f64) -> Node {
    Node::NumberInput {
        id: id.into(),
        value,
        min: Some(min),
        max: Some(max),
        step: Some(1.0),
        unit: Unit::Degrees,
        decimals: Some(0),
        enabled: true,
    }
}

/// A form's rows made tidy: a label's part in brackets goes into a hint under its field ("Count
/// (0 = as many as fit)" becomes "Count" and "0 = as many as fit"; a "(°)" goes, as the field
/// shows its unit), and the numbers of a pair get a "×" between them.
fn tidy(rows: Vec<FormRow>) -> Vec<FormRow> {
    let mut out = Vec::with_capacity(rows.len());
    for mut row in rows {
        let mut hint = None;
        if row.label.ends_with(')')
            && let Some(open) = row.label.find(" (")
        {
            let inner = row.label[open + 2..row.label.len() - 1].to_owned();
            row.label.truncate(open);
            if inner != "°" {
                hint = Some(inner);
            }
        }
        if let Node::Row { children } = &mut row.node
            && children.len() >= 2
            && children.iter().all(|c| matches!(c, Node::NumberInput { .. }))
        {
            let numbers = std::mem::take(children);
            for (i, n) in numbers.into_iter().enumerate() {
                if i > 0 {
                    children.push(times());
                }
                children.push(n);
            }
        }
        out.push(row);
        if let Some(text) = hint {
            out.push(FormRow { label: String::new(), node: Node::Label { text, style: TextStyle::Small } });
        }
    }
    out
}

fn side_value(side: Side) -> &'static str {
    match side {
        Side::Back => "back",
        Side::Front => "front",
        Side::Left => "left",
        Side::Right => "right",
    }
}

fn side_of(text: &str) -> Side {
    match text {
        "front" => Side::Front,
        "left" => Side::Left,
        "right" => Side::Right,
        _ => Side::Back,
    }
}

fn shape_of(text: &str) -> HoleShape {
    match text {
        "hex" => HoleShape::Hex,
        "square" => HoleShape::Square,
        _ => HoleShape::Round,
    }
}

/// "11.8=4, 13=5.5, 15" as holes: a bare number is size and label at once.
fn parse_row(text: &str) -> Vec<RowHole> {
    text.split([',', ';'])
        .filter_map(|part| {
            let part = part.trim();
            let (d, label) = match part.split_once('=') {
                Some((d, l)) => (d.trim(), l.trim()),
                None => (part, part),
            };
            let d: f64 = d.parse().ok()?;
            (d > 0.0).then(|| RowHole { d, depth: None, label: label.to_string() })
        })
        .collect()
}

/// The holes of a row as the text the user edits.
fn row_text(holes: &[RowHole]) -> String {
    holes
        .iter()
        .map(|h| {
            let d = mm(h.d);
            if h.label.is_empty() || h.label == d { d } else { format!("{d}={}", h.label) }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The catalogue id of a placement's holder: "none" for a plain bin, "custom" for a holder the
/// catalogue does not have (an AI's own sizes).
fn holder_id(p: &Placement) -> &'static str {
    match &p.holder {
        None => "none",
        Some(h) => {
            let fallback = match h {
                HolderSpec::Row(_) => "row",
                HolderSpec::Cradles(_) => "cradles",
                HolderSpec::VSlots(_) => "vslots",
                HolderSpec::Rings(_) => "rings",
                HolderSpec::WallHoles(_) => "wall_holes",
                HolderSpec::WallCradles(_) => "wall_cradles",
                HolderSpec::WallVSlots(_) => "wall_vslots",
                HolderSpec::WallHooks(_) => "wall_hooks",
                HolderSpec::WallQuivers(_) => "wall_quivers",
                _ => "custom",
            };
            catalog().into_iter().find(|c| c.holder.clone().with_cells(h.cells()) == *h).map_or(fallback, |c| c.id)
        }
    }
}

/// How a holder holds its tools, the group it is listed under.
fn holder_group(h: &HolderSpec) -> &'static str {
    match h {
        HolderSpec::Holes(_) | HolderSpec::Bits(_) | HolderSpec::WallHoles(_) | HolderSpec::WallQuivers(_) => {
            tr("Löcher", "Holes")
        }
        HolderSpec::Row(_) => tr("Reihe von Größen", "Row of sizes"),
        HolderSpec::Cradles(_) | HolderSpec::Troughs(_) => tr("Liegend", "Lying"),
        HolderSpec::WallCradles(_) => tr("Angelehnt", "Leaning"),
        HolderSpec::VSlots(_) | HolderSpec::Rings(_) | HolderSpec::WallVSlots(_) => tr("Stehend", "Standing"),
        HolderSpec::WallHooks(_) => tr("Haken", "Hooks"),
        _ => tr("Flach", "Flat"),
    }
}

/// The holders to choose from, grouped by how they hold ("Holes · AA cells"), with V-slots and
/// rings, which only sets made so far.
fn holder_choices(wall: bool, current: &str) -> Vec<Choice> {
    let mut entries: Vec<(&'static str, String, String)> = catalog()
        .iter()
        .filter(|c| c.holder.is_wall() == wall)
        .map(|c| (holder_group(&c.holder), c.id.to_string(), lang::label(c.id, c.label)))
        .collect();
    if !wall {
        let standing = tr("Stehend", "Standing");
        entries.push((
            standing,
            "vslots".into(),
            tr("V-Schlitze (Zangen, Scheren)", "V-slots (pliers, scissors)").into(),
        ));
        entries.push((standing, "rings".into(), tr("Ringe (Flaschen, Dosen)", "Rings (bottles, cans)").into()));
    }
    let order = [
        tr("Löcher", "Holes"),
        tr("Reihe von Größen", "Row of sizes"),
        tr("Liegend", "Lying"),
        tr("Angelehnt", "Leaning"),
        tr("Stehend", "Standing"),
        tr("Haken", "Hooks"),
        tr("Flach", "Flat"),
    ];
    entries.sort_by_key(|(group, ..)| order.iter().position(|g| g == group).unwrap_or(order.len()));
    let mut choices: Vec<Choice> = entries
        .into_iter()
        .map(|(group, value, label)| Choice { value, label: format!("{group} · {label}") })
        .collect();
    if current == "custom" {
        choices.push(Choice { value: "custom".into(), label: tr("eigener Halter", "custom holder").into() });
    } else if !current.is_empty()
        && !choices.iter().any(|c| c.value == current)
        && let Some(entry) = catalog().into_iter().find(|c| c.id == current)
    {
        // A holder of the other kind (a drawer's on a wall, after switching): it stays, marked,
        // so the list shows what it is; the plan warns about it.
        let mark =
            if wall { tr("Nicht für die Wand", "Not for a wall") } else { tr("Nur für die Wand", "Wall only") };
        choices
            .push(Choice { value: current.into(), label: format!("{mark} · {}", lang::label(entry.id, entry.label)) });
    }
    choices
}

/// Items are named by their front-left cell, so the selection survives re-planning; a moved
/// bin gets a new id, which the plugin selects itself.
fn item_id(p: &Placement) -> String {
    format!("{}_{}", p.x, p.y)
}

/// Colour of a bin by its height: low bins light, tall bins deep green; holders amber.
/// How many bins the mixes are for: as many as the user asked for, as there are, or for an
/// empty plan about one per four cells.
fn wanted(s: &PanelState, p: &Plan) -> u32 {
    match (s.bins_wanted, bins_of(p).count()) {
        (0, 0) => (p.grid.cells[0] * p.grid.cells[1] / 4).max(1),
        (0, now) => now,
        (asked, _) => asked,
    }
}

/// What a bin is called as a content: its caption, its holder's name, or its size.
fn content_name_of(p: &Placement) -> String {
    if let Some(label) = p.label.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        return label.to_owned();
    }
    match &p.holder {
        Some(h) => holder_label(h),
        None => {
            let [w, d] = p.cells();
            tf!("{w}×{d}-Bin", "{w}×{d} bin")
        }
    }
}

/// The colour of a content in the plan, one of a few that tell neighbours apart; filling bins
/// are a quiet grey.
fn content_colour(index: Option<usize>) -> String {
    const COLOURS: [&str; 8] = ["#7b61ff", "#25b8cc", "#5ec98f", "#f9b25c", "#d16bff", "#ff8a6b", "#9a8cff", "#ffcf7a"];
    match index {
        Some(i) => COLOURS[i % COLOURS.len()].into(),
        None => "#4a4a5e".into(),
    }
}

impl DrawerPanel {
    fn replan(&self) {
        let s = self.state.borrow();
        *self.plan.borrow_mut() = Some(plan(&s.project).map_err(|e| e.to_string()));
    }

    fn with_plan<T>(&self, f: impl FnOnce(&Plan) -> T) -> Option<T> {
        if self.plan.borrow().is_none() {
            self.replan();
        }
        match &*self.plan.borrow() {
            Some(Ok(p)) => Some(f(p)),
            _ => None,
        }
    }

    /// Takes the plan's (repaired, filled) placements back into the project, so edits start
    /// from what the user sees.
    fn adopt_plan(&self) {
        let adopted = self.with_plan(|p| {
            let placements: Vec<Placement> = p.placements.iter().map(|q| q.placement.clone()).collect();
            (placements, p.cover, p.grid.clone(), p.heights)
        });
        if let Some((placements, cover, grid, h)) = adopted {
            let mut s = self.state.borrow_mut();
            // What the solver placed for requested items comes first, the fill after it: the
            // items are wanted bins even when plain (an AI's item without a name).
            let requested = if s.project.placements.is_empty() && !s.project.items.is_empty() {
                bingrove_core::solver::auto_layout_cover(&grid, &s.project.items, h, Cover::Partial).0.len()
            } else {
                0
            };
            s.project.placements = placements;
            s.project.items.clear();
            // Where the planner leaves cells free, no bin is fill: every one is a content.
            contents::name_unnamed(&mut s.project.placements, content_name_of, |i| {
                cover == Cover::Partial || i < requested
            });
        }
    }

    fn changed(&self) {
        let mut s = self.state.borrow_mut();
        s.revision += 1;
        s.message = None;
        s.mix_edit = None;
        drop(s);
        self.replan();
    }

    /// The mixes offered for the number of bins the user wants (or has).
    fn mixes(&self, s: &PanelState, p: &Plan) -> Vec<Mix> {
        suggest::suggest(p.grid.cells, wanted(s, p), 4)
    }

    /// Lays the drawer out with `mix`, replacing every placement; when the mix does not fit, it
    /// stays in the form with the reason.
    fn apply_mix(&self, mix: Mix) -> Vec<Effect> {
        let Some((cells, h)) = self.with_plan(|p| (p.grid.cells, p.heights)) else { return Vec::new() };
        let area = cells[0] * cells[1];
        match suggest::place(cells, &mix, h) {
            Some(mut placements) => {
                // Each size of the mix is a content ("2×1 bin"), to rename and set up; a size in
                // two heights (the back rows are taller) is two contents ("2×1 bin, 12u").
                let heights = |p: &Placement, all: &[Placement]| {
                    all.iter().filter(|q| q.cells() == p.cells()).any(|q| q.bin.units != p.bin.units)
                };
                let names: Vec<String> = placements
                    .iter()
                    .map(|p| {
                        let name = content_name_of(p);
                        if heights(p, &placements) { format!("{name}, {}u", p.bin.units) } else { name }
                    })
                    .collect();
                for (p, name) in placements.iter_mut().zip(names) {
                    p.content = Some(name);
                }
                let mut s = self.state.borrow_mut();
                s.project.placements = placements;
                s.project.items.clear();
                s.selected_items.clear();
                drop(s);
                self.changed();
            }
            None => {
                let why = match mix.area().cmp(&area) {
                    Ordering::Less => tf!("{} Zellen bleiben frei", "{} cells stay free", area - mix.area()),
                    Ordering::Greater => tf!("{} Zellen zu viel", "{} cells too many", mix.area() - area),
                    Ordering::Equal => tr(
                        "so lassen sich die Größen nicht ins Raster legen",
                        "these sizes do not fit the grid this way",
                    )
                    .to_string(),
                };
                self.state.borrow_mut().mix_edit = Some((mix, why));
            }
        }
        Vec::new()
    }

    /// The count of one size ("2x1") in the mix form changed.
    fn mix_changed(&self, size: &str, n: u32) -> Vec<Effect> {
        let Some((w, d)) = size.split_once('x').and_then(|(w, d)| Some((w.parse().ok()?, d.parse().ok()?))) else {
            return Vec::new();
        };
        let base = match &self.state.borrow().mix_edit {
            Some((m, _)) => m.clone(),
            None => self.with_plan(bins_of).unwrap_or_default(),
        };
        self.apply_mix(base.with([w, d], n))
    }

    /// A suggested mix was clicked.
    fn mix_clicked(&self, index: &str) -> Vec<Effect> {
        let Ok(i) = index.parse::<usize>() else { return Vec::new() };
        let s = self.state.borrow();
        let mix = self.with_plan(|p| self.mixes(&s, p).into_iter().nth(i)).flatten();
        drop(s);
        mix.map_or_else(Vec::new, |m| self.apply_mix(m))
    }

    /// Keeps the 3D view's preview in step with the plan: one that is already there is shown,
    /// a missing one is computed by a job. Never here: a panel call has two seconds, a drawer
    /// takes longer in the sandbox. Runs after every event, so it must not repeat itself.
    fn preview_effects(&self) -> Vec<Effect> {
        let Some(wanted) = self.with_plan(|p| crate::preview::key(p, &self.state.borrow().project.profile)) else {
            return Vec::new();
        };
        let mut s = self.state.borrow_mut();
        let mut effects = Vec::new();
        if let Some(job) = s.preview_job.clone().filter(|j| *j != wanted) {
            s.preview_job = None;
            s.preview_progress = None;
            effects.push(Effect::CancelJob { job: format!("preview:{job}") });
        }
        let shown = s.preview.as_deref() == Some(wanted.as_str()) && crate::preview::ready(&wanted);
        if shown || s.preview_job.is_some() {
            return effects;
        }
        if crate::preview::ready(&wanted) {
            s.preview = Some(wanted);
            s.revision += 1;
            return effects;
        }
        effects.push(Effect::StartJobs {
            jobs: vec![JobSpec {
                id: format!("preview:{wanted}"),
                kind: "preview".into(),
                params: json!({"project": s.project, "key": wanted}),
                label: Some(tr("Vorschau", "Preview").into()),
            }],
        });
        s.preview_job = Some(wanted);
        effects
    }

    /// A preview job ended. Results of a job the panel no longer waits for (cancelled,
    /// overtaken by a change) are ignored.
    fn preview_finished(&self, key: &str, error: Option<String>) -> Vec<Effect> {
        let mut s = self.state.borrow_mut();
        if s.preview_job.as_deref() != Some(key) {
            return Vec::new();
        }
        s.preview_job = None;
        s.preview_progress = None;
        match error {
            None => {
                s.preview = Some(key.to_owned());
                s.revision += 1;
                Vec::new()
            }
            Some(e) => vec![Effect::Toast {
                text: tf!("Vorschau fehlgeschlagen: {e}", "Preview failed: {e}"),
                level: Level::Warn,
            }],
        }
    }

    /// The export or calibration job ended: its bundle goes into the library.
    fn job_finished(&self, result: Option<Value>, error: Option<String>) -> Vec<Effect> {
        let mut s = self.state.borrow_mut();
        s.busy = false;
        if let Some(error) = error {
            s.message = Some((Level::Error, error.clone()));
            return vec![Effect::Toast { text: error, level: Level::Error }];
        }
        // A ZIP is offered for saving where the user likes; it stays out of the library.
        if let Some(r) = result.as_ref().filter(|r| r["zip"].is_string()) {
            let (path, name) = (r["zip"].as_str().unwrap_or_default(), r["name"].as_str().unwrap_or("bingrove.zip"));
            s.message = Some((
                Level::Info,
                tf!(
                    "{name} ist fertig: im Dialog speichern, wohin du willst.",
                    "{name} is ready: save it wherever you like."
                ),
            ));
            return vec![Effect::SaveFile { path: path.into(), name: name.into() }];
        }
        let bundle = result.map_or(Value::Null, |r| r["bundle"].clone());
        match serde_json::from_value::<meshgrove_plugin_api::Bundle>(bundle) {
            Ok(bundle) => {
                // Meshgrove may still refuse it; 0.8.2 and newer say so (`bundle_finished`).
                s.message = Some((Level::Info, handed_over(&bundle)));
                vec![Effect::ApplyBundle { bundle }]
            }
            Err(e) => vec![Effect::Toast { text: e.to_string(), level: Level::Error }],
        }
    }

    /// Replaces the "handed over" line with what Meshgrove did with the files.
    fn bundle_finished(&self, title: String, outcome: ui::BundleOutcome) {
        let (level, outcome) = match outcome {
            ui::BundleOutcome::Applied { skipped: 0, .. } => (Level::Success, BundleOutcome::Applied { skipped: 0 }),
            ui::BundleOutcome::Applied { skipped, .. } => (Level::Warn, BundleOutcome::Applied { skipped }),
            ui::BundleOutcome::Queued => (Level::Info, BundleOutcome::Queued),
            ui::BundleOutcome::Refused => (Level::Warn, BundleOutcome::Refused),
            ui::BundleOutcome::Failed { error } => (Level::Error, BundleOutcome::Failed { error }),
        };
        let failed = matches!(outcome, BundleOutcome::Failed { .. });
        let text = BundleFinished { title, outcome }.text(&crate::host_info().language);
        let mut s = self.state.borrow_mut();
        // A folder Meshgrove no longer takes (gone, read-only, an old token) is forgotten, so
        // the next run goes to the import library instead of failing again.
        let text = match s.target.take() {
            Some(_) if failed => {
                tf!("{text} Das gewählte Ziel ist zurückgesetzt.", "{text} The chosen folder has been reset.")
            }
            target => {
                s.target = target;
                text
            }
        };
        s.message = Some((level, text));
    }

    /// Where "Generate + print list" puts the files, and (where Meshgrove has its folder chooser)
    /// the buttons to choose another folder or go back to the import library.
    fn target_row(&self, s: &PanelState, plan: &Plan) -> Node {
        let small = |text: String| Node::Label { text, style: TextStyle::Small };
        let picks = crate::host_picks_folders();
        let mut row = vec![small(match s.target.as_ref().filter(|_| picks) {
            Some((_, label)) => tf!("Ziel: {label} / {}", "Destination: {label} / {}", plan.name),
            None => {
                tf!("Ziel: Import-Bibliothek / Gridfinity/{}", "Destination: import library / Gridfinity/{}", plan.name)
            }
        })];
        if picks {
            row.push(Node::Button {
                id: "pick_target".into(),
                label: tr("Ordner wählen …", "Choose folder …").into(),
                primary: false,
                enabled: !s.busy,
            });
            if s.target.is_some() {
                row.push(Node::Button {
                    id: "clear_target".into(),
                    label: "×".into(),
                    primary: false,
                    enabled: !s.busy,
                });
            }
        } else {
            row.push(small(tr("(Ordner wählen ab Meshgrove 0.12)", "(choosing a folder needs Meshgrove 0.12)").into()));
        }
        Node::row(row)
    }

    /// The left column: the four steps, each with Back and Next at its end.
    fn steps(&self, s: &PanelState, plan: Option<&Plan>) -> Node {
        let d = &s.project.drawer;
        let o = &s.project.options;
        let row = |label: &str, node: Node| FormRow { label: label.into(), node };
        let hint = |text: String| FormRow { label: String::new(), node: Node::Label { text, style: TextStyle::Small } };
        let check = |id: &str, label: &str, on: bool| Node::Checkbox {
            id: id.into(),
            label: label.into(),
            checked: on,
            enabled: true,
        };
        let select = |id: &str, options: &[(&str, &str)], selected: &str| Node::Select {
            id: id.into(),
            options: options.iter().map(|(v, l)| Choice { value: (*v).into(), label: (*l).into() }).collect(),
            selected: selected.into(),
            enabled: true,
        };
        let align = |a: Align| match a {
            Align::Start => "start",
            Align::Center => "center",
            Align::End => "end",
        };
        let info = crate::host_info();
        let mut printers: Vec<(String, String)> = info
            .printers
            .iter()
            .map(|p| (p.name.clone(), format!("{} · {:.0} × {:.0} mm", p.name, p.bed[0], p.bed[1])))
            .collect();
        if printers.is_empty() {
            printers.push((
                s.project.bed.name.clone(),
                format!("{} · {:.0} × {:.0} mm", s.project.bed.name, s.project.bed.x, s.project.bed.y),
            ));
        }
        let surface = o.kind == Kind::Surface;
        let wall = o.kind == Kind::Wall;
        let cells = plan.map_or([0, 0], |p| p.grid.cells);
        let int = |id: &str, value: u32| Node::NumberInput {
            id: id.into(),
            value: f64::from(value),
            min: Some(1.0),
            max: Some(35.0),
            step: Some(1.0),
            unit: Unit::None,
            decimals: Some(0),
            enabled: true,
        };
        let size = |a: &str, av: f64, b: &str, bv: f64| {
            Node::row(vec![Node::mm(a, av, 42.0, 1500.0), times(), Node::mm(b, bv, 42.0, 1500.0)])
        };
        let mut nodes = Vec::new();

        // What it goes into: the kind, the name and the space.
        let mut space = vec![
            row(
                tr("Art", "Kind"),
                radio(
                    "kind",
                    &[
                        ("drawer", tr("Schublade", "Drawer")),
                        ("surface", tr("Werkbank", "Workbench")),
                        ("wall", tr("Wand", "Wall")),
                    ],
                    match o.kind {
                        Kind::Drawer => "drawer",
                        Kind::Surface => "surface",
                        Kind::Wall => "wall",
                    },
                ),
            ),
            row("Name", Node::text_input("name", d.name.clone())),
        ];
        if wall {
            space.push(row(tr("Wand", "Wall"), size("width", d.width, "depth", d.depth)));
            space.push(hint(tr("breit × hoch", "wide × high").into()));
            space.push(row(
                tr("Zellen", "Cells"),
                Node::row(vec![int("cells_x", cells[0]), times(), int("cells_y", cells[1])]),
            ));
            space.push(hint(tf!(
                "quer × hoch; die Platte misst {:.0} × {:.0} mm",
                "across × up; the plate is {:.0} × {:.0} mm",
                f64::from(cells[0]) * GRID,
                f64::from(cells[1]) * GRID
            )));
            space.push(row(tr("Ausladung", "Reach out"), Node::mm("height", d.height, 0.0, 1000.0)));
            space.push(hint(
                tr("wie weit Teile von der Wand abstehen dürfen", "how far parts may stick out from the wall").into(),
            ));
        } else if surface {
            space.push(row(tr("Fläche", "Surface"), size("width", d.width, "depth", d.depth)));
            space.push(hint(tr("breit × tief", "wide × deep").into()));
            space.push(row(
                tr("Zellen", "Cells"),
                Node::row(vec![int("cells_x", cells[0]), times(), int("cells_y", cells[1])]),
            ));
            space.push(hint(tf!(
                "quer × tief; die Platte misst {:.0} × {:.0} mm, Zellen bleiben frei, wo nichts steht",
                "across × deep; the plate is {:.0} × {:.0} mm, cells stay free where nothing stands",
                f64::from(cells[0]) * GRID,
                f64::from(cells[1]) * GRID
            )));
            space.push(row(tr("Höhe", "Height"), Node::mm("height", d.height, 0.0, 1000.0)));
            space.push(hint(tr("Platz nach oben", "room above the surface").into()));
        } else {
            space.push(row(
                tr("Innen", "Inside"),
                Node::row(vec![
                    Node::mm("width", d.width, 42.0, 1500.0),
                    times(),
                    Node::mm("depth", d.depth, 42.0, 1500.0),
                    times(),
                    Node::mm("height", d.height, 0.0, 1000.0),
                ]),
            ));
            space.push(hint(
                tr("Breite × Tiefe × Höhe, innen gemessen", "width × depth × height, measured inside").into(),
            ));
        }
        section(&mut nodes, tr("Wofür", "What it goes into"));
        nodes.push(Node::Form { id: "space".into(), rows: space, submit: None });

        if o.kind == Kind::Drawer {
            section(&mut nodes, tr("Raster", "Grid"));
            nodes.push(Node::Form {
                id: "grid".into(),
                rows: vec![
                    row(
                        tr("Links – rechts", "Left – right"),
                        radio(
                            "align_x",
                            &[
                                ("start", tr("links", "Left")),
                                ("center", tr("Mitte", "Centre")),
                                ("end", tr("rechts", "Right")),
                            ],
                            align(o.align[0]),
                        ),
                    ),
                    row(
                        tr("Vorne – hinten", "Front – back"),
                        radio(
                            "align_y",
                            &[
                                ("start", tr("vorne", "Front")),
                                ("center", tr("Mitte", "Centre")),
                                ("end", tr("hinten", "Back")),
                            ],
                            align(o.align[1]),
                        ),
                    ),
                    row(
                        tr("Zellen", "Cells"),
                        radio(
                            "cover",
                            &[
                                ("exact", tr("alle belegt", "All filled")),
                                ("partial", tr("dürfen frei bleiben", "May stay free")),
                            ],
                            if o.cover == Cover::Partial { "partial" } else { "exact" },
                        ),
                    ),
                ],
                submit: None,
            });
            section(&mut nodes, tr("Ränder", "Margins"));
            nodes.push(Node::Form {
                id: "margins".into(),
                rows: vec![
                    row(
                        tr("Randbins", "Edge bins"),
                        select(
                            "edge_mode",
                            &[
                                ("to_floor", tr("bis zum Boden (ohne Stützen)", "to the floor (no supports)")),
                                ("resting", tr("aufliegend (Stützen nötig)", "resting (needs supports)")),
                                ("none", tr("keine, der Rand bleibt Platte", "none, the margin stays plate")),
                            ],
                            match o.edge_mode {
                                EdgeMode::ToFloor => "to_floor",
                                EdgeMode::Resting => "resting",
                                EdgeMode::None => "none",
                            },
                        ),
                    ),
                    row(tr("ab", "from"), Node::mm("edge_threshold", o.edge_threshold, 0.0, 42.0)),
                    hint(tr("schmalere Ränder bleiben Platte", "narrower margins stay plate").into()),
                ],
                submit: None,
            });
        }

        if let Some(p) = plan {
            nodes.push(Node::Label { text: summary(p), style: TextStyle::Small });
        }
        let space_nodes = std::mem::take(&mut nodes);

        // The plate, and what decides its pieces and holes: the printer and the magnets.
        let has_floor = wall || o.floor != PlateFloor::Open;
        let mut plate = Vec::new();
        if wall {
            plate.push(row(
                tr("Art", "Type"),
                radio(
                    "floor",
                    &[("solid", tr("Boden", "Floor")), ("magnets", tr("mit Magneten", "With magnets"))],
                    if o.floor == PlateFloor::Magnets { "magnets" } else { "solid" },
                ),
            ));
            plate.push(row(
                tr("Halt", "Hold"),
                radio(
                    "hooks",
                    &[("hooks", tr("Haken + Raste", "Hooks + latch")), ("magnets", tr("nur Magnete", "Magnets only"))],
                    if o.hooks { "hooks" } else { "magnets" },
                ),
            ));
            if o.hooks {
                // What the wall calibration blocks find out: the play round the hook, how firmly
                // the latch holds (0 leaves it out).
                let profile = &s.project.profile;
                plate.push(row(tr("Hakenspiel", "Hook play"), Node::mm("hook_gap", profile.hook_gap, 0.1, 0.8)));
                plate.push(row(tr("Raste", "Latch"), Node::mm("detent", profile.detent, 0.0, 1.0)));
                plate.push(hint(
                    tr("0 lässt die Raste weg; größer hält fester", "0 leaves the latch out; more holds firmer").into(),
                ));
            } else {
                plate.push(hint(tr("ohne Haken passt jeder Bin", "without hooks any bin fits").into()));
            }
            plate.push(row(
                tr("Dazu", "Add"),
                check(
                    "screws",
                    tr("Schraublöcher in den Eckzellen", "Screw holes in the corner cells"),
                    o.mount.screws,
                ),
            ));
            plate.push(row(
                "",
                check(
                    "connectors",
                    tr("Schwalbenschwanz zwischen den Teilen", "Dovetails between the pieces"),
                    o.mount.connectors,
                ),
            ));
            plate.push(row("", check("skadis", tr("Haken für IKEA Skadis", "Hooks for IKEA Skadis"), o.mount.skadis)));
        } else {
            plate.push(row(
                tr("Art", "Type"),
                radio(
                    "floor",
                    &[
                        ("open", tr("Rahmen", "Frame")),
                        ("solid", tr("Boden", "Floor")),
                        ("magnets", tr("Magnete", "Magnets")),
                    ],
                    match o.floor {
                        PlateFloor::Open => "open",
                        PlateFloor::Solid => "solid",
                        PlateFloor::Magnets => "magnets",
                    },
                ),
            ));
            plate.push(hint(
                match o.floor {
                    PlateFloor::Open => tr(
                        "offener Rahmen, die Bins stehen auf dem Boden",
                        "an open frame, the bins stand on the floor below",
                    ),
                    PlateFloor::Solid => tr("mit Boden, ohne Magnetlöcher", "with a floor, no magnet holes"),
                    PlateFloor::Magnets => tr(
                        "mit Boden und einem Magnetloch in jeder Zellecke",
                        "with a floor and a magnet hole in each cell corner",
                    ),
                }
                .into(),
            ));
            if has_floor {
                plate.push(row(
                    tr("Boden", "Floor"),
                    radio(
                        "style",
                        &[("skeleton", tr("skelettiert", "Skeleton")), ("full", tr("voll", "Full"))],
                        if o.style == PlateStyle::Full { "full" } else { "skeleton" },
                    ),
                ));
                plate.push(row(
                    tr("Dazu", "Add"),
                    check(
                        "screws",
                        tr("Schraublöcher (gesenkt, in den Ecken)", "Screw holes (countersunk, corners)"),
                        o.mount.screws,
                    ),
                ));
                plate.push(row(
                    "",
                    check(
                        "connectors",
                        tr("Schwalbenschwanz zwischen den Teilen", "Dovetails between the pieces"),
                        o.mount.connectors,
                    ),
                ));
                plate.push(row(
                    "",
                    check(
                        "magnets_below",
                        tr("Magnete unten (für Stahlplatten)", "Magnets underneath (steel tops)"),
                        o.magnets_below,
                    ),
                ));
            } else {
                plate.push(hint(
                    tr(
                        "Schraublöcher, Schwalbenschwänze und Magnete unten brauchen einen Boden",
                        "screw holes, dovetails and magnets underneath need a floor",
                    )
                    .into(),
                ));
            }
        }
        plate.push(row(
            tr("Drucker", "Printer"),
            Node::Select {
                id: "printer".into(),
                options: printers.iter().map(|(v, l)| Choice { value: v.clone(), label: l.clone() }).collect(),
                selected: s.project.bed.name.clone(),
                enabled: true,
            },
        ));
        if let Some(p) = plan {
            let pieces =
                p.parts.iter().filter(|b| matches!(b.part, PartSpec::Plate { .. })).map(|b| b.quantity).sum::<u32>();
            plate.push(hint(tf!(
                "die Platte wird für sein Bett in {pieces} Teile geschnitten",
                "the plate is cut into {pieces} pieces for its bed"
            )));
        }
        plate.push(row(
            tr("Magnetloch", "Magnet hole"),
            Node::row(vec![
                Node::mm("magnet_d", s.project.profile.magnet.d, 2.0, 12.0),
                times(),
                Node::mm("magnet_h", s.project.profile.magnet.h, 0.5, 6.0),
            ]),
        ));
        plate.push(hint(
            tr("Ø × Tiefe; die Kalibrierteile zeigen, was passt", "Ø × depth; the calibration pieces show what fits")
                .into(),
        ));
        section(&mut nodes, if wall { tr("Wandplatte", "Wall plate") } else { tr("Platte", "Plate") });
        nodes.push(Node::Form { id: "plate".into(), rows: plate, submit: None });

        let plate_nodes = nodes;
        let current = s.tab.min(STEP_PRINT);
        let valid = [plan.is_some(), plan.is_some(), plan.is_some_and(|p| !p.placements.is_empty()), true];
        let names = [tr("Raum", "Space"), tr("Platte", "Plate"), tr("Inhalt", "Contents"), tr("Drucken", "Print")];
        // A step the user has been through that has what it needs keeps its tick, also after
        // going back; the current one shows its number.
        let reached = s.reached.max(current);
        let label = |i: usize| {
            if i != current && i < reached && valid[i] {
                format!("✔ {}", names[i])
            } else {
                format!("{} {}", i + 1, names[i])
            }
        };
        let with_nav = |i: usize, mut children: Vec<Node>| {
            let mut nav = Vec::new();
            if i > STEP_SPACE {
                nav.push(Node::button("step_back", format!("← {}", names[i - 1])));
            }
            if i < STEP_PRINT {
                nav.push(Node::Button {
                    id: "step_next".into(),
                    label: tf!("Weiter: {} →", "Next: {} →", names[i + 1]),
                    primary: false,
                    enabled: true,
                });
            }
            children.push(Node::Separator);
            children.push(Node::row(nav));
            Tab { label: label(i), children }
        };
        Node::Tabs {
            id: "left_tabs".into(),
            selected: current,
            tabs: vec![
                with_nav(STEP_SPACE, space_nodes),
                with_nav(STEP_PLATE, plate_nodes),
                with_nav(STEP_CONTENTS, self.contents_step(s, plan)),
                with_nav(STEP_PRINT, self.print_step(s, plan)),
            ],
        }
    }

    /// Step 3: the contents and how full they make the plan; the content of a bin clicked in
    /// the plan, set up for all its copies; or the gallery to add contents from.
    fn contents_step(&self, s: &PanelState, plan: Option<&Plan>) -> Vec<Node> {
        let Some(p) = plan else { return Vec::new() };
        if let Some(adding) = &s.adding {
            return self.gallery(s, p, adding);
        }
        let all: Vec<Placement> = p.placements.iter().map(|q| q.placement.clone()).collect();
        let kinds = contents::contents(&all);
        if let Some(form) = self.selected_form(s, p) {
            let mut nodes = vec![Node::button("sel_clear", tr("← Inhalt", "← Contents"))];
            let chosen = s.selected_items.first().and_then(|id| all.iter().position(|pl| item_id(pl) == *id));
            if let Some(content) = chosen.and_then(|i| all[i].content.clone()) {
                let count = kinds.iter().find(|k| k.name == content).map_or(1, |k| k.count);
                let mut rows = vec![
                    FormRow { label: "Name".into(), node: Node::text_input("content_name", content.clone()) },
                    FormRow {
                        label: tr("Anzahl", "How many").into(),
                        node: Node::NumberInput {
                            id: "content_count".into(),
                            value: f64::from(count),
                            min: Some(0.0),
                            max: Some(f64::from(p.grid.cells[0] * p.grid.cells[1])),
                            step: Some(1.0),
                            unit: Unit::None,
                            decimals: Some(0),
                            enabled: true,
                        },
                    },
                ];
                if count > 1 {
                    rows.push(FormRow {
                        label: String::new(),
                        node: Node::Label {
                            text: tf!("alle {count} ändern sich zusammen", "all {count} change together"),
                            style: TextStyle::Small,
                        },
                    });
                }
                // Per copy, not per content: this one bin stays where it is when arranging.
                rows.push(FormRow {
                    label: String::new(),
                    node: Node::Checkbox {
                        id: "content_pinned".into(),
                        label: tr("Bleibt, wo es ist (beim Anordnen)", "Stays where it is (when arranging)").into(),
                        checked: chosen.is_some_and(|i| all[i].pinned),
                        enabled: true,
                    },
                });
                nodes.push(Node::Form { id: "content".into(), rows, submit: None });
                if count > 1 {
                    nodes
                        .push(Node::button("separate", tr("Das gewählte abtrennen", "Make the selected one separate")));
                }
            }
            nodes.push(form);
            return nodes;
        }
        let mut nodes = Vec::new();
        section(&mut nodes, tr("Inhalt", "Contents"));
        let total = p.grid.cells[0] * p.grid.cells[1];
        let used = contents::cells_used(&all);
        if kinds.is_empty() {
            nodes.push(Node::Label {
                text: tr(
                    "Noch nichts drin. Fang mit einer Mischung an oder füge Inhalt hinzu.",
                    "Nothing in it yet. Start from a mix, or add contents.",
                )
                .into(),
                style: TextStyle::Small,
            });
        } else {
            nodes.push(Node::Progress {
                fraction: Some(used as f32 / total.max(1) as f32),
                text: Some(tf!("{used} von {total} Zellen belegt", "{used} of {total} cells used")),
            });
            nodes.push(Node::Table {
                id: "contents".into(),
                columns: vec![
                    TableColumn { title: tr("Inhalt", "Content").into(), width: None, numeric: false },
                    TableColumn { title: tr("Größe", "Size").into(), width: None, numeric: false },
                    TableColumn { title: tr("Stk.", "Qty").into(), width: Some(40.0), numeric: true },
                ],
                rows: kinds
                    .iter()
                    .map(|k| TableRow {
                        id: k.name.clone(),
                        cells: vec![
                            k.name.clone(),
                            if k.holder {
                                tf!("{}×{} · Halter", "{}×{} · holder", k.cells[0], k.cells[1])
                            } else {
                                format!("{}×{} · {}u", k.cells[0], k.cells[1], k.units)
                            },
                            k.count.to_string(),
                        ],
                    })
                    .collect(),
                selected: None,
                max_height: Some(260.0),
            });
            let free = total.saturating_sub(used);
            if free > 0 {
                nodes.push(Node::Label {
                    text: if p.cover == Cover::Exact {
                        tf!("{free} Zellen füllen einfache Bins", "{free} cells are filled with plain bins")
                    } else {
                        tf!("{free} Zellen bleiben frei", "{free} cells stay free")
                    },
                    style: TextStyle::Small,
                });
            }
        }
        nodes.push(Node::row(vec![
            Node::Button {
                id: "add_contents".into(),
                label: tr("+ Inhalt hinzufügen", "+ Add contents").into(),
                primary: false,
                enabled: true,
            },
            Node::Button {
                id: "arrange".into(),
                label: tr("Neu anordnen", "Arrange again").into(),
                primary: false,
                enabled: !kinds.is_empty(),
            },
        ]));
        // Items asked for (by an AI or a preset) and a layout made since: the solver lays the
        // items out afresh.
        if !s.project.items.is_empty() && !s.project.placements.is_empty() {
            nodes.push(Node::row(vec![
                Node::Button {
                    id: "auto".into(),
                    label: tr("Automatisch belegen", "Lay out automatically").into(),
                    primary: false,
                    enabled: !s.busy,
                },
                Node::Label {
                    text: tr("legt die gewünschten Fächer neu aus", "lays the requested bins out afresh").into(),
                    style: TextStyle::Small,
                },
            ]));
        }
        nodes.push(Node::Label {
            text: tr(
                "Eine Zeile oder ein Fach im Plan anklicken, um es einzustellen. Ein verschobenes Fach bleibt, wo du es hinlegst (📌).",
                "Click a row or a bin in the plan to set it up. A bin you move stays where you put it (📌).",
            )
            .into(),
            style: TextStyle::Small,
        });
        // Today's filling by numbers, for a quick start or a fresh one.
        let mix = self.compartments(s, plan);
        if kinds.is_empty() {
            section(&mut nodes, tr("Mit einer Mischung anfangen", "Start from a mix"));
            nodes.extend(mix);
        } else {
            nodes.push(Node::Group {
                title: Some(
                    tr("Neu aus einer Mischung (ersetzt alles)", "Afresh from a mix (replaces everything)").into(),
                ),
                collapsible: true,
                children: mix,
            });
        }
        nodes
    }

    /// The gallery: tiles to pick a kind of content from, then its size and how many, and the
    /// button that adds them. The plan shows where they would go.
    fn gallery(&self, s: &PanelState, p: &Plan, a: &Adding) -> Vec<Node> {
        let wall = p.kind == Kind::Wall;
        let row = |label: &str, node: Node| FormRow { label: label.into(), node };
        let hint = |text: String| FormRow { label: String::new(), node: Node::Label { text, style: TextStyle::Small } };
        let int = |id: &str, value: u32, min: u32, max: u32| Node::NumberInput {
            id: id.into(),
            value: f64::from(value),
            min: Some(f64::from(min)),
            max: Some(f64::from(max)),
            step: Some(1.0),
            unit: Unit::None,
            decimals: Some(0),
            enabled: true,
        };
        let mut nodes = vec![Node::button("gallery_close", tr("← Inhalt", "← Contents"))];
        section(&mut nodes, tr("Inhalt hinzufügen", "Add contents"));
        let mut top = vec![row(
            tr("Suchen", "Search"),
            Node::TextInput {
                id: "gallery_search".into(),
                value: a.search.clone(),
                hint: Some(tr("Batterien, Nüsse, SD-Karten …", "batteries, sockets, SD cards …").into()),
                multiline: false,
                enabled: true,
            },
        )];
        if !wall {
            top.push(row(
                tr("Zeigen", "Show"),
                radio("gallery_tab", &[("bins", tr("Bins", "Bins")), ("holders", tr("Halter", "Holders"))], &a.tab),
            ));
        }
        nodes.push(Node::Form { id: "gallery_top".into(), rows: top, submit: None });
        let search = a.search.trim().to_lowercase();
        let shown: Vec<&gallery::Tile> = gallery::TILES
            .iter()
            .filter(|t| if wall { t.tab == "wall" } else { t.tab != "wall" && (!search.is_empty() || t.tab == a.tab) })
            .filter(|t| {
                search.is_empty()
                    || search
                        .split_whitespace()
                        .all(|w| t.words.contains(w) || gallery::caption(t.id).to_lowercase().contains(w))
            })
            .collect();
        if shown.is_empty() {
            nodes.push(Node::Label { text: tr("Nichts gefunden.", "Nothing found.").into(), style: TextStyle::Small });
        }
        nodes.push(Node::row(
            shown
                .iter()
                .map(|t| Node::Image {
                    data: gallery::picture(t.id),
                    mime: "image/png".into(),
                    width: Some(gallery::TILE_WIDTH),
                    alt: Some(gallery::caption(t.id).into()),
                    id: Some(format!("tile:{}", t.id)),
                    selected: a.tile.as_deref() == Some(t.id),
                })
                .collect(),
        ));
        let Some(tile) = a.tile.as_deref().and_then(gallery::tile) else {
            nodes
                .push(Node::Label { text: tr("Eine Kachel wählen.", "Pick a tile.").into(), style: TextStyle::Small });
            return nodes;
        };
        section(&mut nodes, gallery::caption(tile.id));
        let mut rows = Vec::new();
        let choices = gallery::choices(tile);
        if choices.len() > 1 {
            rows.push(row(
                tr("Art", "Kind"),
                Node::Select {
                    id: "gallery_choice".into(),
                    options: choices.iter().map(|(v, l)| Choice { value: v.clone(), label: l.clone() }).collect(),
                    selected: a.choice.clone(),
                    enabled: true,
                },
            ));
        }
        let [nx, ny] = p.grid.cells;
        if gallery::is_bin(tile.id) {
            rows.push(row(
                tr("Größe", "Size"),
                Node::row(vec![int("gallery_w", a.cells[0], 1, nx), times(), int("gallery_d", a.cells[1], 1, ny)]),
            ));
            rows.push(hint(tr("Zellen quer × tief", "cells across × deep").into()));
            rows.push(row(
                if wall { tr("Ausladung", "Reach") } else { tr("Höhe", "Height") },
                Node::row(vec![
                    int("gallery_units", a.units, 1, p.heights.max.max(1)),
                    Node::Label {
                        text: tf!("Einheiten · {:.0} mm", "units · {:.0} mm", f64::from(a.units) * UNIT),
                        style: TextStyle::Small,
                    },
                ]),
            ));
        }
        rows.push(row(tr("Anzahl", "How many"), int("gallery_count", a.count, 1, nx * ny)));
        let template = self.gallery_template(p, a);
        let cells = template.as_ref().map_or([1, 1], Placement::cells);
        let all: Vec<Placement> = p.placements.iter().map(|q| q.placement.clone()).collect();
        let room = contents::free_spot(&all, cells, nx, ny).is_some();
        rows.push(hint(if room {
            tf!(
                "{}×{} Zellen; im Plan gestrichelt, wo es hinkommt",
                "{}×{} cells; dashed in the plan where it goes",
                cells[0],
                cells[1]
            )
        } else {
            tf!(
                "Kein Platz für {}×{} Zellen: zuerst etwas entfernen oder kleiner machen",
                "No room for {}×{} cells: take something out or make it smaller first",
                cells[0],
                cells[1]
            )
        }));
        nodes.push(Node::Form { id: "gallery_form".into(), rows, submit: None });
        nodes.push(Node::Button {
            id: "gallery_add".into(),
            label: tr("Zum Inhalt hinzufügen", "Add to contents").into(),
            primary: false,
            enabled: room && template.is_some(),
        });
        let _ = s;
        nodes
    }

    /// The content the gallery would add, named after its kind.
    fn gallery_template(&self, p: &Plan, a: &Adding) -> Option<Placement> {
        let tile = gallery::tile(a.tile.as_deref()?)?;
        let choices = gallery::choices(tile);
        let label = if gallery::is_bin(tile.id) {
            let probe = Placement::bin(0, 0, BinSpec { cells: a.cells, ..BinSpec::default() });
            match tile.id {
                "plain" | "tray" => content_name_of(&probe),
                id => format!("{} {}×{}", gallery::caption(id), a.cells[0], a.cells[1]),
            }
        } else {
            choices.iter().find(|(v, _)| *v == a.choice).or(choices.first()).map(|(_, l)| l.clone())?
        };
        let all: Vec<Placement> = p.placements.iter().map(|q| q.placement.clone()).collect();
        let name = contents::unique_name(&all, &label);
        let choice = if a.choice.is_empty() {
            choices.first().map(|(v, _)| v.clone()).unwrap_or_default()
        } else {
            a.choice.clone()
        };
        Some(gallery::template(tile.id, &choice, a.cells, a.units, &name))
    }

    /// Step 4: what comes out, where it goes, the plan's warnings, calibration, and the one
    /// button that makes the files.
    fn print_step(&self, s: &PanelState, plan: Option<&Plan>) -> Vec<Node> {
        let Some(p) = plan else { return Vec::new() };
        let row = |label: &str, node: Node| FormRow { label: label.into(), node };
        let hint = |text: String| FormRow { label: String::new(), node: Node::Label { text, style: TextStyle::Small } };
        let plates: u32 = p.parts.iter().filter(|b| matches!(b.part, PartSpec::Plate { .. })).map(|b| b.quantity).sum();
        let mut nodes = Vec::new();
        section(&mut nodes, tr("Was entsteht", "What you get"));
        nodes.push(Node::Label {
            text: tf!(
                "{} Teile zu drucken: {} Bins und Halter, {} Plattenteile",
                "{} pieces to print: {} bins and holders, {} plate pieces",
                p.part_count(),
                p.part_count().saturating_sub(plates),
                plates
            ),
            style: TextStyle::Body,
        });
        nodes.push(Node::Label {
            text: tr(
                "dazu ein 3MF je Druckbett und die Projektdatei zum Wieder-Öffnen",
                "plus a 3MF per print bed and the project file to open it again",
            )
            .into(),
            style: TextStyle::Small,
        });
        section(&mut nodes, tr("Wohin", "Where it goes"));
        let mut rows = vec![row(
            tr("Speichern in", "Save to"),
            radio(
                "save_to",
                &[("library", tr("Bibliothek", "Library")), ("zip", tr("ZIP-Datei", "ZIP file"))],
                if s.zip { "zip" } else { "library" },
            ),
        )];
        if s.zip {
            rows.push(hint(
                tr(
                    "eine ZIP mit allen Dateien und einer Druckliste, gespeichert, wo du willst",
                    "one ZIP with every file and a print list, saved wherever you like",
                )
                .into(),
            ));
        } else {
            rows.push(row(
                tr("Drucklisten", "Print lists"),
                Node::Select {
                    id: "lists".into(),
                    options: [
                        ("both", tr("Teile und Druckbetten", "Parts and print beds")),
                        ("parts", tr("nur Teile (STL × Anzahl)", "Parts only (STL × quantity)")),
                        ("beds", tr("nur Druckbetten (3MF)", "Print beds only (3MF)")),
                    ]
                    .iter()
                    .map(|(v, l)| Choice { value: (*v).into(), label: (*l).into() })
                    .collect(),
                    selected: match s.lists {
                        ListMode::Both => "both",
                        ListMode::Parts => "parts",
                        ListMode::Beds => "beds",
                    }
                    .into(),
                    enabled: true,
                },
            ));
        }
        nodes.push(Node::Form { id: "print".into(), rows, submit: None });
        if !s.zip {
            nodes.push(self.target_row(s, p));
        }
        if !p.warnings.is_empty() {
            section(&mut nodes, tr("Vor dem Drucken", "Before you print"));
            let language = crate::host_info().language;
            for w in &p.warnings {
                nodes.push(Node::Notice { level: Level::Warn, text: w.text(&language) });
            }
        }
        section(&mut nodes, tr("Neuer Drucker oder neues Filament?", "New printer or filament?"));
        nodes.push(Node::Label {
            text: tr(
                "Die Kalibrierteile zeigen, welches Magnetloch und welches Spiel zu deinem Drucker passen.",
                "The calibration pieces show which magnet hole and which clearance suit your printer.",
            )
            .into(),
            style: TextStyle::Small,
        });
        nodes.push(Node::Button {
            id: "calibrate".into(),
            label: tr("Kalibrierteile machen", "Make calibration pieces").into(),
            primary: false,
            enabled: !s.busy,
        });
        nodes.push(Node::Separator);
        nodes.push(Node::Button {
            id: if s.zip { "generate_zip" } else { "generate" }.into(),
            label: if s.zip {
                tr("Als ZIP speichern …", "Save as ZIP …").into()
            } else {
                tf!("{} Teile erzeugen → Bibliothek", "Generate {} pieces → library", p.part_count())
            },
            primary: true,
            enabled: !s.busy,
        });
        nodes
    }

    /// The "Fächer" group: how many bins the user wants, mixes of sizes that make that many, and
    /// the sizes of the layout with their counts to shift around.
    fn compartments(&self, s: &PanelState, plan: Option<&Plan>) -> Vec<Node> {
        let Some(p) = plan else { return Vec::new() };
        let cells = p.grid.cells;
        let area = cells[0] * cells[1];
        let current = bins_of(p);
        let shown = wanted(s, p);
        let count = |id: String, value: u32, min: f64| Node::NumberInput {
            id,
            value: f64::from(value),
            min: Some(min),
            max: Some(f64::from(area)),
            step: Some(1.0),
            unit: Unit::None,
            decimals: Some(0),
            enabled: true,
        };
        let small = |text: String| Node::Label { text, style: TextStyle::Small };
        let mut nodes = vec![Node::Form {
            id: "bins_form".into(),
            rows: vec![FormRow {
                label: tr("Gewünscht", "Wanted").into(),
                node: Node::row(vec![
                    count("bins".into(), shown, 1.0),
                    small(tf!("derzeit {}", "now {}", current.count())),
                ]),
            }],
            submit: None,
        }];
        let mixes = self.mixes(s, p);
        if mixes.is_empty() {
            nodes.push(small(tf!(
                "Für {shown} Fächer in {} × {} gibt es keine gleichmäßige Aufteilung",
                "There is no even layout for {shown} compartments in {} × {}",
                cells[0],
                cells[1]
            )));
        } else {
            nodes.push(small(tf!(
                "Vorschläge für {shown} Fächer (ein Klick belegt die Schublade neu):",
                "Suggestions for {shown} compartments (one click lays them out afresh):"
            )));
            for (i, m) in mixes.iter().enumerate() {
                nodes.push(Node::button(format!("mix:{i}"), m.text()));
            }
        }
        // Sizes to shift counts between: those in the layout and those in the suggestions.
        let edit = s.mix_edit.as_ref().map_or(&current, |(m, _)| m);
        let mut sizes: Vec<[u32; 2]> = edit.sizes.iter().map(|(c, _)| *c).collect();
        for c in mixes.iter().flat_map(|m| m.sizes.iter().map(|(c, _)| *c)) {
            if !sizes.contains(&c) {
                sizes.push(c);
            }
        }
        sizes.sort_by_key(|c| std::cmp::Reverse((c[0] * c[1], c[0])));
        let rows = sizes
            .iter()
            .map(|&[w, d]| FormRow {
                label: format!("{w}×{d}"),
                node: count(format!("mixn:{w}x{d}"), edit.get([w, d]), 0.0),
            })
            .collect();
        nodes.push(Node::Form { id: "mix".into(), rows, submit: None });
        nodes.push(match &s.mix_edit {
            Some((m, why)) => Node::Notice {
                level: Level::Warn,
                text: tf!(
                    "{} Fächer, {} von {area} Zellen: {why}",
                    "{} compartments, {} of {area} cells: {why}",
                    m.count(),
                    m.area()
                ),
            },
            None => small(tf!(
                "{} Fächer, {area} Zellen; eine Änderung belegt die Schublade neu",
                "{} compartments, {area} cells; a change lays them out afresh",
                current.count()
            )),
        });
        nodes
    }

    /// The plan; `plate` shows the plate's pieces over faded bins (the plate step).
    fn grid(&self, s: &PanelState, p: &Plan, plate: bool) -> Node {
        let g = &p.grid;
        let [nx, ny] = g.cells;
        let m = |side: Side| g.margin(side) as f32 / GRID as f32;
        // About how large Meshgrove draws a cell: no higher than 560 points in all, in a column
        // of about 480.
        let cells = |n: u32, a: Side, b: Side| f64::from(n) + (g.margin(a) + g.margin(b)) / GRID;
        let cell = (480.0 / cells(nx, Side::Left, Side::Right)).min(560.0 / cells(ny, Side::Front, Side::Back));
        let zone = |side: Side, x: f32, y: f32, w: f32, h: f32| GridZone {
            id: format!("zone_{}", side.letter()),
            x,
            y,
            w,
            h,
            label: margin_label(g.margin(side), cell, matches!(side, Side::Left | Side::Right)),
            color: Some(if g.zone(side) == Zone::Edge { "#2ea67e55".into() } else { "#56566355".into() }),
            accepts_items: g.zone(side) == Zone::Edge,
        };
        let mut zones = vec![
            zone(Side::Left, -m(Side::Left), 0.0, m(Side::Left), ny as f32),
            zone(Side::Right, nx as f32, 0.0, m(Side::Right), ny as f32),
            // The editor's y runs down the screen: the front zone sits below the grid.
            zone(Side::Front, 0.0, ny as f32, nx as f32, m(Side::Front)),
            zone(Side::Back, 0.0, -m(Side::Back), nx as f32, m(Side::Back)),
        ];
        // A surface and a wall have no margins.
        zones.retain(|z| z.w > 0.0 && z.h > 0.0);
        if plate {
            // Each piece of the plate as the printer gets it, lettered as in the parts list.
            for (k, piece) in p.pieces.iter().enumerate() {
                let letter = char::from(b'A' + (k % 26) as u8);
                zones.push(GridZone {
                    id: format!("piece_{k}"),
                    x: piece.first[0] as f32,
                    y: (ny - piece.first[1] - piece.cells[1]) as f32,
                    w: piece.cells[0] as f32,
                    h: piece.cells[1] as f32,
                    label: Some(letter.to_string()),
                    color: Some(if k % 2 == 0 { "#25d9f030".into() } else { "#c94bff30".into() }),
                    accepts_items: false,
                });
            }
        }
        let wall_actions = vec![
            Action { id: "taller".into(), label: tr("Weiter heraus (+1 Einheit)", "Further out (+1 unit)").into() },
            Action { id: "lower".into(), label: tr("Flacher (−1 Einheit)", "Flatter (−1 unit)").into() },
            Action { id: "div_x".into(), label: tr("Fach teilen (quer)", "Split compartment (across)").into() },
            Action {
                id: "div_y".into(),
                label: tr("Fach teilen (in die Tiefe)", "Split compartment (front to back)").into(),
            },
            Action { id: "div_none".into(), label: tr("Fächer entfernen", "Remove compartments").into() },
            Action { id: "open_front".into(), label: tr("Vorne offen an/aus", "Open front on/off").into() },
            Action { id: "holder_none".into(), label: tr("Ablage (Wandbin)", "Tray (wall bin)").into() },
            Action {
                id: "holder_wall_holes".into(),
                label: tr("Halter: Löcher stehend", "Holder: standing holes").into(),
            },
            Action {
                id: "holder_wall_cradles".into(),
                label: tr("Halter: Wiegen (lehnend)", "Holder: cradles (leaning)").into(),
            },
            Action {
                id: "holder_wall_vslots".into(),
                label: tr("Halter: V-Schlitze (Zangen)", "Holder: V-slots (pliers)").into(),
            },
            Action {
                id: "holder_wall_hooks".into(),
                label: tr("Halter: Haken und Bügel", "Holder: hooks and brackets").into(),
            },
            Action {
                id: "holder_wall_quivers".into(),
                label: tr("Halter: Köcher (Röhren)", "Holder: quivers (tubes)").into(),
            },
        ];
        let actions = if p.kind == Kind::Wall {
            wall_actions
        } else {
            vec![
                Action { id: "taller".into(), label: tr("Höher (+1 Einheit)", "Taller (+1 unit)").into() },
                Action { id: "lower".into(), label: tr("Niedriger (−1 Einheit)", "Lower (−1 unit)").into() },
                Action { id: "div_x".into(), label: tr("Fach teilen (quer)", "Split compartment (across)").into() },
                Action {
                    id: "div_y".into(),
                    label: tr("Fach teilen (längs)", "Split compartment (lengthwise)").into(),
                },
                Action { id: "div_none".into(), label: tr("Fächer entfernen", "Remove compartments").into() },
                Action { id: "label_tab".into(), label: tr("Label-Lasche an/aus", "Label shelf on/off").into() },
                Action { id: "scoop".into(), label: tr("Griffmulde an/aus", "Scoop on/off").into() },
                Action { id: "lid".into(), label: tr("Deckel an/aus", "Lid on/off").into() },
                Action { id: "open_front".into(), label: tr("Vorne offen an/aus", "Open front on/off").into() },
                Action { id: "fingers".into(), label: tr("Fingerausschnitte an/aus", "Finger notches on/off").into() },
                Action { id: "window".into(), label: tr("Fenster vorne an/aus", "Front window on/off").into() },
                Action { id: "edges".into(), label: tr("Rand nutzen an/aus", "Use the margin on/off").into() },
                Action {
                    id: "holder_none".into(),
                    label: tr("Halter: keiner (normaler Bin)", "Holder: none (plain bin)").into(),
                },
                Action { id: "holder_aa".into(), label: tr("Halter: AA-Zellen", "Holder: AA cells").into() },
                Action { id: "holder_aaa".into(), label: tr("Halter: AAA-Zellen", "Holder: AAA cells").into() },
                Action { id: "holder_18650".into(), label: tr("Halter: 18650-Akkus", "Holder: 18650 cells").into() },
                Action { id: "holder_bits".into(), label: tr("Halter: 1/4\"-Bits", "Holder: 1/4\" bits").into() },
                Action {
                    id: "holder_pens".into(),
                    label: tr("Halter: Stifte stehend", "Holder: pens standing").into(),
                },
                Action {
                    id: "holder_pens_lying".into(),
                    label: tr("Halter: Stifte liegend", "Holder: pens lying").into(),
                },
                Action {
                    id: "holder_screwdrivers".into(),
                    label: tr("Halter: Schraubendreher", "Holder: screwdrivers").into(),
                },
                Action { id: "holder_tape".into(), label: tr("Halter: Tape-Rollen", "Holder: tape rolls").into() },
                Action {
                    id: "silhouette".into(),
                    label: tr("Ausschnitt: Silhouette des Modells", "Cutout: outline of the model").into(),
                },
                Action { id: "cutouts_none".into(), label: tr("Ausschnitte entfernen", "Remove cutouts").into() },
            ]
        };
        let all: Vec<Placement> = p.placements.iter().map(|q| q.placement.clone()).collect();
        let kinds = contents::contents(&all);
        // Only the bins clicked are selected (the editor's Delete, Merge and arrow keys act on
        // them); the other copies of their contents carry a mark instead.
        let chosen: Vec<usize> = if s.adding.is_some() {
            Vec::new()
        } else {
            s.selected_items.iter().filter_map(|id| all.iter().position(|pl| item_id(pl) == *id)).collect()
        };
        let siblings: Vec<usize> =
            contents::copies_of(&all, &chosen).into_iter().filter(|i| !chosen.contains(i)).collect();
        let items = p
            .placements
            .iter()
            .enumerate()
            .map(|(i, q)| {
                let pl = &q.placement;
                let [w, d] = pl.cells();
                let mut badges = vec![format!("{}u", pl.bin.units)];
                // Another copy of the picked content: it changes with it.
                if siblings.contains(&i) {
                    badges.insert(0, tr("Kopie", "copy").into());
                }
                if pl.bin.dividers != [1, 1] {
                    badges.push(format!("{}×{}", pl.bin.dividers[0], pl.bin.dividers[1]));
                }
                if q.extents.iter().any(|&e| e > 0.0) {
                    badges.push("↔".into());
                }
                if pl.lid {
                    badges.push(tr("Deckel", "Lid").into());
                }
                if pl.bin.open_front {
                    badges.push(tr("offen", "open").into());
                }
                // Stays where it was put when arranging.
                if pl.pinned {
                    badges.push("📌".into());
                }
                GridItem {
                    id: item_id(pl),
                    // The grid editor's y runs down the screen; the drawer's front is at the bottom.
                    x: pl.x as f32,
                    y: (ny - pl.y - d) as f32,
                    w: w as f32,
                    h: d as f32,
                    // Faded while the plate is set up: the pieces under them count then. Else each
                    // content has its colour, so its copies are seen together.
                    color: Some(if plate {
                        "#5a5a7040".into()
                    } else {
                        content_colour(pl.content.as_ref().and_then(|c| kinds.iter().position(|k| k.name == *c)))
                    }),
                    label: Some(pl.label.clone().unwrap_or_else(|| match &pl.holder {
                        Some(h) => holder_label(h),
                        None => format!("{w}×{d}"),
                    })),
                    badges: if plate { Vec::new() } else { badges },
                    actions: actions.clone(),
                    // The bins are only shown while the plate is set up: they cannot be moved then.
                    locked: plate,
                }
            })
            .collect();
        let mut items: Vec<GridItem> = items;
        // Where the gallery's pick would go, dashed in the accent colour.
        if let Some(a) = &s.adding
            && let Some(t) = self.gallery_template(p, a)
            && let Some((x, y)) = contents::free_spot(&all, t.cells(), nx, ny)
        {
            let [w, d] = t.cells();
            items.push(GridItem {
                id: "ghost".into(),
                x: x as f32,
                y: (ny - y - d) as f32,
                w: w as f32,
                h: d as f32,
                color: Some("#c94bff55".into()),
                label: t.content.clone(),
                badges: vec![tf!("+{}", "+{}", a.count)],
                actions: Vec::new(),
                locked: false,
            });
        }
        Node::GridEditor(GridEditor {
            id: "grid".into(),
            cols: nx,
            rows: ny,
            pitch: GRID as f32,
            snap_div: 1,
            zones,
            items,
            // The bins clicked. While the gallery is open none is, so a click on any bin picks it
            // (and leaves the gallery).
            selected: chosen.iter().map(|&i| item_id(&all[i])).collect(),
            height: None,
        })
    }

    fn parts(&self, s: &PanelState, p: &Plan) -> Node {
        let rows = p
            .parts
            .iter()
            .enumerate()
            .map(|(i, b)| TableRow {
                id: i.to_string(),
                cells: vec![
                    b.name.clone(),
                    size_text(b.size, 1, "×"),
                    b.quantity.to_string(),
                    // ✔, not ✓: Windows' own font has no ✓.
                    if s.project.bed.fits(b.size[0], b.size[1]) {
                        "✔".into()
                    } else {
                        tr("zu groß", "too big").into()
                    },
                ],
            })
            .collect();
        Node::Table {
            id: "parts".into(),
            columns: vec![
                TableColumn { title: tr("Teil", "Part").into(), width: None, numeric: false },
                TableColumn { title: tr("Größe (mm)", "Size (mm)").into(), width: None, numeric: false },
                TableColumn { title: tr("Stk.", "Qty").into(), width: Some(40.0), numeric: true },
                TableColumn { title: tr("Bett", "Bed").into(), width: Some(64.0), numeric: false },
            ],
            rows,
            selected: s.selected_part.map(|i| i.to_string()),
            max_height: Some(260.0),
        }
    }

    fn select(&self, ids: Vec<String>) {
        let mut s = self.state.borrow_mut();
        s.selected_items = ids;
        s.selected_part = None;
    }

    /// Applies `f` to every selected placement and every other copy of their contents: the
    /// copies of a content share their settings.
    fn edit_selected(&self, f: impl FnMut(&mut Placement)) {
        let ids = self.state.borrow().selected_items.clone();
        let chosen: Vec<usize> = ids.iter().filter_map(|id| self.index_of(id)).collect();
        self.edit_copies(&chosen, f);
    }

    /// Applies `f` to placements `chosen` and every other copy of their contents. Copies whose
    /// footprint changed (another holder, another size) are placed anew around the rest; when
    /// they do not all find room, nothing changes and the panel says how many would not.
    fn edit_copies(&self, chosen: &[usize], mut f: impl FnMut(&mut Placement)) {
        if chosen.is_empty() {
            return;
        }
        let Some([nx, ny]) = self.with_plan(|p| p.grid.cells) else { return };
        self.adopt_plan();
        let mut refused = None;
        {
            let mut s = self.state.borrow_mut();
            let before = s.project.placements.clone();
            let copies = contents::copies_of(&s.project.placements, chosen);
            for &i in &copies {
                if let Some(p) = s.project.placements.get_mut(i) {
                    f(p);
                }
                // A filling bin set up by hand is a content now: arranging would drop it else.
                if s.project.placements.get(i).is_some_and(|p| p.content.is_none() && !contents::is_plain(p)) {
                    let name = contents::unique_name(&s.project.placements, &content_name_of(&s.project.placements[i]));
                    s.project.placements[i].content = Some(name);
                }
            }
            let grown: Vec<usize> =
                copies.iter().copied().filter(|&i| s.project.placements[i].cells() != before[i].cells()).collect();
            if !grown.is_empty()
                && let Err(missing) = contents::refit(&mut s.project.placements, &grown, nx, ny)
            {
                refused = Some((missing, grown.len()));
                s.project.placements = before;
            }
        }
        self.changed();
        if let Some((missing, of)) = refused {
            self.state.borrow_mut().message = Some((
                Level::Warn,
                tf!(
                    "So passen {missing} der {of} Fächer nicht mehr hinein: zuerst weniger nehmen oder Platz machen. Nichts wurde geändert.",
                    "That way {missing} of the {of} bins would no longer fit: take fewer or make room first. Nothing was changed."
                ),
            ));
        }
    }

    /// The picked content's new name, for all its copies (and their caption in the plan); a
    /// name another content has gets a number.
    fn rename_content(&self, name: &str) -> Vec<Effect> {
        let name = name.trim();
        let first = self.state.borrow().selected_items.first().cloned();
        let Some(i) = first.and_then(|id| self.index_of(&id)) else { return Vec::new() };
        self.adopt_plan();
        {
            let mut s = self.state.borrow_mut();
            let Some(old) = s.project.placements[i].content.clone() else { return Vec::new() };
            if name.is_empty() || name == old {
                return Vec::new();
            }
            // Out of the way first, so the new name does not count as taken by itself.
            for p in s.project.placements.iter_mut().filter(|p| p.content.as_deref() == Some(old.as_str())) {
                p.content = Some(String::new());
            }
            let unique = contents::unique_name(&s.project.placements, name);
            for p in s.project.placements.iter_mut().filter(|p| p.content.as_deref() == Some("")) {
                p.content = Some(unique.clone());
                p.label = Some(unique.clone());
            }
        }
        self.changed();
        Vec::new()
    }

    /// The picked content gets `n` copies: new ones where there is room, the last ones go.
    fn set_count(&self, n: u32) -> Vec<Effect> {
        let first = self.state.borrow().selected_items.first().cloned();
        let Some(i) = first.as_ref().and_then(|id| self.index_of(id)) else { return Vec::new() };
        let Some([nx, ny]) = self.with_plan(|p| p.grid.cells) else { return Vec::new() };
        self.adopt_plan();
        let mut missing = 0;
        let keep_selected;
        let content;
        {
            let mut s = self.state.borrow_mut();
            let Some(name) = s.project.placements[i].content.clone() else { return Vec::new() };
            content = name.clone();
            let count = |s: &PanelState| {
                s.project.placements.iter().filter(|p| p.content.as_deref() == Some(name.as_str())).count() as u32
            };
            while count(&s) < n {
                if !contents::add_copy(&mut s.project.placements, &name, nx, ny) {
                    missing = n - count(&s);
                    break;
                }
            }
            while count(&s) > n.max(1) {
                contents::remove_copy(&mut s.project.placements, &name);
            }
            if n == 0 {
                contents::remove_copy(&mut s.project.placements, &name);
            }
            keep_selected = n > 0;
            if !keep_selected {
                s.selected_items.clear();
            }
        }
        self.changed();
        if keep_selected {
            // The picked copy may be the one that went (a filling bin may stand where it stood
            // now): then the content's first one is picked.
            let gone = first.as_ref().is_none_or(|id| {
                self.with_plan(|p| {
                    !p.placements.iter().any(|q| {
                        item_id(&q.placement) == *id && q.placement.content.as_deref() == Some(content.as_str())
                    })
                })
                .unwrap_or(true)
            });
            let first_copy = self
                .with_plan(|p| {
                    p.placements
                        .iter()
                        .find(|q| q.placement.content.as_deref() == Some(content.as_str()))
                        .map(|q| item_id(&q.placement))
                })
                .flatten();
            if gone && let Some(id) = first_copy {
                self.select(vec![id]);
            }
        }
        match missing {
            0 => Vec::new(),
            m => vec![Effect::Toast {
                text: tf!(
                    "Für {m} weitere ist kein Platz: zuerst etwas kleiner machen oder entfernen",
                    "No room for {m} more: make something smaller or take something out first"
                ),
                level: Level::Warn,
            }],
        }
    }

    /// Adds the gallery's pick to the contents, as many as find room, and shows it.
    fn gallery_add(&self) -> Vec<Effect> {
        let picked = {
            let s = self.state.borrow();
            let a = s.adding.clone();
            drop(s);
            a.and_then(|a| self.with_plan(|p| (self.gallery_template(p, &a), p.grid.cells, a.count)))
        };
        let Some((Some(template), [nx, ny], count)) = picked else { return Vec::new() };
        let name = template.content.clone().unwrap_or_default();
        self.adopt_plan();
        let added = contents::add_new(&mut self.state.borrow_mut().project.placements, template, count, nx, ny);
        self.state.borrow_mut().adding = None;
        self.changed();
        // The new content is picked, ready to be set up.
        let first = self
            .with_plan(|p| {
                p.placements
                    .iter()
                    .find(|q| q.placement.content.as_deref() == Some(name.as_str()))
                    .map(|q| item_id(&q.placement))
            })
            .flatten();
        if let Some(id) = first {
            self.select(vec![id]);
        }
        if added < count {
            vec![Effect::Toast {
                text: tf!(
                    "{added} von {count} hinzugefügt: für den Rest ist kein Platz",
                    "{added} of {count} added: there is no room for the rest"
                ),
                level: Level::Warn,
            }]
        } else {
            Vec::new()
        }
    }

    /// Lays the contents out afresh: the copies moved by hand stay, the rest is packed from the
    /// back, the planner fills what stays empty. Nothing is dropped: when the copies cannot all
    /// be packed around the ones put by hand, the plan stays as it is.
    fn arrange(&self) -> Vec<Effect> {
        let Some([nx, ny]) = self.with_plan(|p| p.grid.cells) else { return Vec::new() };
        self.adopt_plan();
        let (arranged, pinned, loose) = {
            let mut s = self.state.borrow_mut();
            let all = &s.project.placements;
            let pinned = all.iter().filter(|p| p.content.is_some() && p.pinned).count();
            let loose = all.iter().filter(|p| p.content.is_some() && !p.pinned).count();
            let arranged = contents::arrange(all, nx, ny);
            if let Some(placements) = &arranged {
                s.project.placements = placements.clone();
                s.selected_items.clear();
            }
            (arranged.is_some(), pinned, loose)
        };
        if !arranged {
            return vec![Effect::Toast {
                text: tr(
                    "Enger geht es um die festen Fächer nicht: der Plan bleibt, wie er ist.",
                    "They do not pack tighter around the bins that stay put: the plan stays as it is.",
                )
                .into(),
                level: Level::Warn,
            }];
        }
        self.changed();
        let text = match (pinned, loose) {
            (0, _) => return Vec::new(),
            (_, 0) => tr(
                "Alle Fächer bleiben, wo du sie hingelegt hast. Nimm bei einem „Bleibt, wo es ist“ weg, damit es mit angeordnet wird.",
                "Every bin stays where you put it. Untick \"Stays where it is\" on a bin to have it arranged too.",
            )
            .into(),
            (1, _) => tr(
                "Neu angeordnet; das Fach, das du hingelegt hast, ist geblieben",
                "Arranged again; the bin you placed stayed where it is",
            )
            .into(),
            (n, _) => tf!(
                "Neu angeordnet; die {n} Fächer, die du hingelegt hast, sind geblieben",
                "Arranged again; the {n} bins you placed stayed where they are"
            ),
        };
        vec![Effect::Toast { text, level: Level::Info }]
    }

    /// Puts placement `i` where `to` says, by hand: it stays there when arranging; a filling
    /// bin becomes a content (one copy more of its kind, if there is one). What stands there
    /// makes way; when that finds no room, nothing changes and a note says so.
    fn put(&self, i: usize, mut to: Placement) -> Vec<Effect> {
        let Some([nx, ny]) = self.with_plan(|p| p.grid.cells) else { return Vec::new() };
        let result = {
            let mut s = self.state.borrow_mut();
            let mut placements = s.project.placements.clone();
            if to.content.is_none() {
                // As it will be (a resized one is another kind): it joins a content of that kind.
                placements[i] = to.clone();
                contents::give_content(&mut placements, i, &content_name_of(&to));
                to.content = placements[i].content.clone();
            }
            let id = item_id(&to);
            contents::put(&mut placements, i, to, nx, ny).map(|()| {
                s.project.placements = placements;
                id
            })
        };
        match result {
            Ok(id) => {
                self.changed();
                self.select(vec![id]);
                Vec::new()
            }
            Err(name) => vec![Effect::Toast {
                text: tf!(
                    "Dort nicht: für „{name}“ wäre dann kein Platz mehr",
                    "Not there: \"{name}\" would find no room then"
                ),
                level: Level::Warn,
            }],
        }
    }

    /// A control of the selected bins changed: `field` is the id without "sel_".
    fn selected_changed(&self, field: &str, value: Value) -> Vec<Effect> {
        if let Some(v) = value.as_f64()
            && HOLDER_FIELDS.contains(&field)
        {
            self.edit_selected(|p| holder_field(p, field, v));
            return Vec::new();
        }
        let max = self.with_plan(|p| p.heights.max).unwrap_or(u32::MAX).max(1);
        let n = value.as_f64().map(|v| v.round().max(0.0) as u32);
        let on = value.as_bool();
        let text = value.as_str().map(|t| t.trim().to_owned());
        match (field, n, on, text) {
            ("units", Some(n), ..) => self.edit_selected(|p| set_units(p, n.clamp(1, max))),
            ("div_x", Some(n), ..) => self.edit_selected(|p| p.bin.dividers[0] = n.clamp(1, 12)),
            ("div_y", Some(n), ..) => self.edit_selected(|p| p.bin.dividers[1] = n.clamp(1, 12)),
            ("label_tab", _, Some(on), _) => self.edit_selected(|p| p.bin.label_tab = on),
            ("label_shelf", _, _, Some(t)) => self.edit_selected(|p| {
                p.bin.label_tab = t != "none";
                if p.bin.label_tab {
                    p.bin.label_side = side_of(&t);
                }
            }),
            ("is", _, _, Some(t)) => {
                let wall = self.with_plan(|p| p.kind == Kind::Wall).unwrap_or(false);
                // A holder to start from: the first of its kind's list; a bin drops the holder.
                let first = holder_choices(wall, "").first().map(|c| c.value.clone()).unwrap_or_default();
                self.edit_selected(|p| match (t.as_str(), p.holder.is_some()) {
                    ("holder", false) => set_holder(p, &first),
                    ("bin", true) => set_holder(p, "none"),
                    _ => {}
                })
            }
            ("label_side", _, _, Some(t)) => self.edit_selected(|p| p.bin.label_side = side_of(&t)),
            (f, _, Some(on), _) if f.starts_with("scoop_") => {
                let side = side_of(&f[6..]);
                self.edit_selected(|p| {
                    let mut sides = p.bin.scoops();
                    sides.retain(|s| *s != side);
                    if on {
                        sides.push(side);
                    }
                    p.bin.scoop = if sides.is_empty() { 0 } else { p.bin.scoop.max(60) };
                    p.bin.scoop_sides = sides;
                })
            }
            ("lid", _, Some(on), _) => self.edit_selected(|p| p.lid = on),
            ("open_front", _, Some(on), _) => self.edit_selected(|p| p.bin.open_front = on),
            ("hopper", _, Some(on), _) => self.edit_selected(|p| p.bin.hopper = on),
            ("fingers", _, Some(on), _) => self.edit_selected(|p| p.bin.finger_cutouts = on),
            ("window", _, Some(on), _) => {
                self.edit_selected(|p| p.bin.window = on.then(bingrove_core::model::Window::default))
            }
            ("edges", _, Some(on), _) => self.edit_selected(|p| p.edges.off = [!on; 4]),
            ("label", _, _, Some(t)) => self.edit_selected(|p| p.label = (!t.is_empty()).then(|| t.clone())),
            ("holder", _, _, Some(id)) => self.edit_selected(|p| set_holder(p, &id)),
            ("engrave", _, _, Some(t)) => self.edit_selected(|p| p.bin.label_text = (!t.is_empty()).then(|| t.clone())),
            ("lid_label", _, _, Some(t)) => self.edit_selected(|p| p.lid_label = (!t.is_empty()).then(|| t.clone())),
            ("hole_label" | "slot_label", _, _, Some(t)) => self.edit_selected(|p| {
                let text = (!t.is_empty()).then(|| t.clone());
                match &mut p.holder {
                    Some(HolderSpec::Holes(h)) => h.label = text,
                    Some(HolderSpec::Slots(s)) => s.label = text,
                    _ => {}
                }
            }),
            ("hole_shape", _, _, Some(t)) => self.edit_selected(|p| {
                if let Some(HolderSpec::Holes(h)) = &mut p.holder {
                    h.shape = shape_of(&t);
                }
                refresh_holder(p);
            }),
            ("row_shape", _, _, Some(t)) => self.edit_selected(|p| {
                if let Some(HolderSpec::Row(r)) = &mut p.holder {
                    r.shape = shape_of(&t);
                }
                refresh_holder(p);
            }),
            ("row_title", _, _, Some(t)) => self.edit_selected(|p| {
                if let Some(HolderSpec::Row(r)) = &mut p.holder {
                    r.title = (!t.is_empty()).then(|| t.clone());
                }
                refresh_holder(p);
            }),
            ("row_pegs", _, _, Some(t)) => self.edit_selected(|p| {
                if let Some(HolderSpec::Row(r)) = &mut p.holder {
                    r.pegs = match t.as_str() {
                        "quarter" => Some(Drive::Quarter),
                        "three_eighths" => Some(Drive::ThreeEighths),
                        "half" => Some(Drive::Half),
                        _ => None,
                    };
                }
                refresh_holder(p);
            }),
            ("cradle_title", _, _, Some(t)) => self.edit_selected(|p| {
                if let Some(HolderSpec::Cradles(c)) = &mut p.holder {
                    c.title = (!t.is_empty()).then(|| t.clone());
                }
                refresh_holder(p);
            }),
            ("cradle_stepped", _, Some(on), _) => self.edit_selected(|p| {
                if let Some(HolderSpec::Cradles(c)) = &mut p.holder {
                    c.stepped = on;
                }
                refresh_holder(p);
            }),
            ("cradle_slots", _, _, Some(t)) => {
                let slots = parse_cradles(&t);
                if slots.is_empty() {
                    return vec![Effect::Toast {
                        text: tr(
                            "Keinen Platz erkannt: Breite×Länge=Text, durch Komma",
                            "No place recognised: width×length=text, separated by commas",
                        )
                        .into(),
                        level: Level::Warn,
                    }];
                }
                self.edit_selected(|p| {
                    if let Some(HolderSpec::Cradles(c)) = &mut p.holder {
                        c.slots = slots.clone();
                    }
                    refresh_holder(p);
                });
            }
            ("vslot_title", _, _, Some(t)) => self.edit_selected(|p| {
                if let Some(HolderSpec::VSlots(v)) = &mut p.holder {
                    v.title = (!t.is_empty()).then(|| t.clone());
                }
                refresh_holder(p);
            }),
            ("ring_label", _, _, Some(t)) => self.edit_selected(|p| {
                if let Some(HolderSpec::Rings(r)) = &mut p.holder {
                    r.label = (!t.is_empty()).then(|| t.clone());
                }
                refresh_holder(p);
            }),
            ("vslot_closed" | "vslot_ramp", _, Some(on), _) => self.edit_selected(|p| {
                if let Some(HolderSpec::VSlots(v)) = &mut p.holder {
                    if field == "vslot_ramp" {
                        v.ramp = on;
                    } else {
                        v.closed_end = on;
                    }
                }
                refresh_holder(p);
            }),
            ("vslot_slots", _, _, Some(t)) => {
                let slots = parse_vslots(&t);
                if slots.is_empty() {
                    return vec![Effect::Toast {
                        text: tr(
                            "Keinen Schlitz erkannt: Dicke×Tiefe=Text, durch Komma",
                            "No slot recognised: thickness×depth=text, separated by commas",
                        )
                        .into(),
                        level: Level::Warn,
                    }];
                }
                self.edit_selected(|p| {
                    if let Some(HolderSpec::VSlots(v)) = &mut p.holder {
                        v.slots = slots.clone();
                    }
                    refresh_holder(p);
                });
            }
            ("wall_title", _, _, Some(t)) => self.edit_selected(|p| {
                let title = (!t.is_empty()).then(|| t.clone());
                match &mut p.holder {
                    Some(HolderSpec::WallHoles(x)) => x.title = title,
                    Some(HolderSpec::WallCradles(x)) => x.title = title,
                    Some(HolderSpec::WallVSlots(x)) => x.title = title,
                    Some(HolderSpec::WallHooks(x)) => x.title = title,
                    Some(HolderSpec::WallQuivers(x)) => x.title = title,
                    _ => {}
                }
                refresh_holder(p);
            }),
            ("wk_saddle", _, Some(on), _) => self.edit_selected(|p| {
                if let Some(HolderSpec::WallHooks(x)) = &mut p.holder {
                    x.saddle = on;
                }
                refresh_holder(p);
            }),
            ("wq_open", _, Some(on), _) => self.edit_selected(|p| {
                if let Some(HolderSpec::WallQuivers(x)) = &mut p.holder {
                    x.open_bottom = on;
                }
                refresh_holder(p);
            }),
            ("wq_tubes", _, _, Some(t)) => {
                let tubes = parse_row(&t);
                if tubes.is_empty() {
                    return vec![Effect::Toast {
                        text: tr(
                            "Keine Röhre erkannt: Ø oder Ø=Text, durch Komma",
                            "No tube recognised: Ø or Ø=text, separated by commas",
                        )
                        .into(),
                        level: Level::Warn,
                    }];
                }
                self.edit_selected(|p| {
                    if let Some(HolderSpec::WallQuivers(x)) = &mut p.holder {
                        // The new tubes keep the depth the old ones had.
                        let depth = x.tubes.first().and_then(|t| t.depth);
                        x.tubes = tubes.iter().map(|t| RowHole { depth, ..t.clone() }).collect();
                    }
                    refresh_holder(p);
                });
            }
            ("wh_shape", _, _, Some(t)) => self.edit_selected(|p| {
                if let Some(HolderSpec::WallHoles(x)) = &mut p.holder {
                    x.shape = shape_of(&t);
                }
                refresh_holder(p);
            }),
            ("wh_through", _, Some(on), _) => self.edit_selected(|p| {
                if let Some(HolderSpec::WallHoles(x)) = &mut p.holder {
                    x.through = on;
                }
                refresh_holder(p);
            }),
            ("wc_stepped", _, Some(on), _) => self.edit_selected(|p| {
                if let Some(HolderSpec::WallCradles(x)) = &mut p.holder {
                    x.stepped = on;
                }
                refresh_holder(p);
            }),
            ("wv_closed", _, Some(on), _) => self.edit_selected(|p| {
                if let Some(HolderSpec::WallVSlots(x)) = &mut p.holder {
                    x.closed_front = on;
                }
                refresh_holder(p);
            }),
            ("wc_slots", _, _, Some(t)) => {
                let slots = parse_row(&t);
                if slots.is_empty() {
                    return vec![Effect::Toast {
                        text: tr(
                            "Keinen Platz erkannt: Ø oder Ø=Text, durch Komma",
                            "No place recognised: Ø or Ø=text, separated by commas",
                        )
                        .into(),
                        level: Level::Warn,
                    }];
                }
                self.edit_selected(|p| {
                    if let Some(HolderSpec::WallCradles(x)) = &mut p.holder {
                        // The new places keep the depth the old ones had.
                        let depth = x.slots.first().and_then(|s| s.depth);
                        x.slots = slots.iter().map(|s| RowHole { depth, ..s.clone() }).collect();
                    }
                    refresh_holder(p);
                });
            }
            ("wv_slots", _, _, Some(t)) => {
                let slots = parse_vslots(&t);
                if slots.is_empty() {
                    return vec![Effect::Toast {
                        text: tr(
                            "Keinen Schlitz erkannt: Dicke×Tiefe=Text, durch Komma",
                            "No slot recognised: thickness×depth=text, separated by commas",
                        )
                        .into(),
                        level: Level::Warn,
                    }];
                }
                self.edit_selected(|p| {
                    if let Some(HolderSpec::WallVSlots(x)) = &mut p.holder {
                        x.slots = slots.clone();
                    }
                    refresh_holder(p);
                });
            }
            ("row_stepped", _, Some(on), _) => self.edit_selected(|p| {
                if let Some(HolderSpec::Row(r)) = &mut p.holder {
                    r.stepped = on;
                }
                refresh_holder(p);
            }),
            ("row_set", _, _, Some(id)) => {
                if let Some(set) = catalog::set(&id, lang::english()) {
                    self.edit_selected(|p| {
                        p.holder = Some(set.holder.clone());
                        refresh_holder(p);
                    });
                }
            }
            (f, _, _, Some(t)) if f.starts_with("row_holes:") => {
                let Ok(k) = f["row_holes:".len()..].parse::<usize>() else { return Vec::new() };
                let holes = parse_row(&t);
                if holes.is_empty() {
                    return vec![Effect::Toast {
                        text: tr(
                            "Keine Größe erkannt: Ø oder Ø=Text, durch Komma",
                            "No size recognised: Ø or Ø=text, separated by commas",
                        )
                        .into(),
                        level: Level::Warn,
                    }];
                }
                self.edit_selected(|p| {
                    if let Some(HolderSpec::Row(r)) = &mut p.holder
                        && let Some(row) = r.rows.get_mut(k)
                    {
                        *row = holes.clone();
                    }
                    refresh_holder(p);
                });
            }
            _ => {}
        }
        Vec::new()
    }

    /// Adds a row (a copy of the last) to or removes the last row from the selected row holders.
    fn row_count(&self, add: bool) -> Vec<Effect> {
        self.edit_selected(|p| {
            if let Some(HolderSpec::Row(r)) = &mut p.holder {
                if add {
                    r.rows.push(r.rows.last().cloned().unwrap_or_default());
                } else if r.rows.len() > 1 {
                    r.rows.pop();
                }
            }
            refresh_holder(p);
        });
        Vec::new()
    }

    /// The selected bins' settings under the grid: what the context menu does, as controls.
    fn selected_form(&self, s: &PanelState, p: &Plan) -> Option<Node> {
        let chosen: Vec<&Placement> = s
            .selected_items
            .iter()
            .filter_map(|id| p.placements.iter().find(|q| item_id(&q.placement) == *id))
            .map(|q| &q.placement)
            .collect();
        let first = *chosen.first()?;
        let [w, d] = first.cells();
        let wall = p.kind == Kind::Wall;
        let title = match chosen.len() {
            1 => tf!(
                "Fach {w}×{d} in Spalte {}, Reihe {} von {}",
                "Compartment {w}×{d} in column {}, row {} from the {}",
                first.x + 1,
                first.y + 1,
                if wall { tr("unten", "bottom") } else { tr("vorne", "front") }
            ),
            n => tf!(
                "{n} Fächer ausgewählt (Werte des ersten, Änderungen für alle)",
                "{n} compartments selected (values of the first, changes for all)"
            ),
        };
        let int = |id: &str, value: u32, min: u32, max: u32| Node::NumberInput {
            id: id.into(),
            value: f64::from(value),
            min: Some(f64::from(min)),
            max: Some(f64::from(max)),
            step: Some(1.0),
            unit: Unit::None,
            decimals: Some(0),
            enabled: true,
        };
        let check = |id: &str, label: &str, on: bool| Node::Checkbox {
            id: id.into(),
            label: label.into(),
            checked: on,
            enabled: true,
        };
        let small = |text: String| Node::Label { text, style: TextStyle::Small };
        let row = |label: &str, node: Node| FormRow { label: label.into(), node };
        let plain = first.holder.is_none();
        // Its name is the content's, above this form.
        let mut rows = Vec::new();
        // A bin or a holder: below this, only the one's settings.
        rows.push(row(
            tr("Das ist", "This is a"),
            radio(
                "sel_is",
                &[
                    ("bin", if wall { tr("Ablage", "Tray") } else { tr("Bin", "Bin") }),
                    ("holder", tr("Halter", "Holder")),
                ],
                if plain { "bin" } else { "holder" },
            ),
        ));
        let holder = holder_id(first);
        if !plain {
            rows.push(row(
                tr("Halter", "Holder"),
                Node::Select {
                    id: "sel_holder".into(),
                    options: holder_choices(wall, holder),
                    selected: holder.into(),
                    enabled: true,
                },
            ));
        }
        rows.push(row(
            if wall { tr("Ausladung", "Reach") } else { tr("Höhe", "Height") },
            Node::row(vec![
                int("sel_units", first.bin.units, 1, p.heights.max.max(1)),
                small(tf!("Einheiten · {:.0} mm", "units · {:.0} mm", f64::from(first.bin.units) * UNIT)),
            ]),
        ));
        if plain && wall {
            rows.push(row(
                tr("Fächer (quer × in die Tiefe)", "Compartments (across × front to back)"),
                Node::row(vec![
                    int("sel_div_x", first.bin.dividers[0], 1, 12),
                    int("sel_div_y", first.bin.dividers[1], 1, 12),
                ]),
            ));
            rows.push(row(
                tr("Dazu", "Add"),
                check(
                    "sel_hopper",
                    tr("Schütte (vorne niedrig, schräg)", "Hopper (low, slanted front)"),
                    first.bin.hopper,
                ),
            ));
            rows.push(row("", check("sel_open_front", tr("vorne offen", "Open front"), first.bin.open_front)));
            rows.push(row(
                tr("Gravur", "Engraving"),
                Node::TextInput {
                    id: "sel_engrave".into(),
                    value: first.bin.label_text.clone().unwrap_or_default(),
                    hint: Some(tr("vorne auf der Ablage", "on the front of the tray").into()),
                    multiline: false,
                    enabled: true,
                },
            ));
        }
        if plain && !wall {
            rows.push(row(
                tr("Fächer (quer × längs)", "Compartments (across × deep)"),
                Node::row(vec![
                    int("sel_div_x", first.bin.dividers[0], 1, 12),
                    int("sel_div_y", first.bin.dividers[1], 1, 12),
                ]),
            ));
            rows.push(row(
                tr("Label-Lasche", "Label shelf"),
                Node::Select {
                    id: "sel_label_shelf".into(),
                    options: [
                        ("none", tr("keine", "None")),
                        ("back", tr("hinten", "Back")),
                        ("front", tr("vorne", "Front")),
                        ("left", tr("links", "Left")),
                        ("right", tr("rechts", "Right")),
                    ]
                    .iter()
                    .map(|(v, l)| Choice { value: (*v).into(), label: (*l).into() })
                    .collect(),
                    selected: if first.bin.label_tab { side_value(first.bin.label_side) } else { "none" }.into(),
                    enabled: true,
                },
            ));
            // The sides with a scoop, each a button that is lit when it has one.
            let scoops = first.bin.scoops();
            rows.push(row(
                tr("Griffmulde", "Scoop"),
                Node::row(
                    [
                        (Side::Front, tr("vorne", "Front")),
                        (Side::Back, tr("hinten", "Back")),
                        (Side::Left, tr("links", "Left")),
                        (Side::Right, tr("rechts", "Right")),
                    ]
                    .iter()
                    .map(|(side, l)| Node::Button {
                        id: format!("sel_scoopbtn_{}", side_value(*side)),
                        label: (*l).into(),
                        primary: scoops.contains(side),
                        enabled: true,
                    })
                    .collect(),
                ),
            ));
            rows.push(row(tr("Dazu", "Add"), check("sel_lid", tr("Deckel", "Lid"), first.lid)));
            rows.push(row("", check("sel_open_front", tr("vorne offen", "Open front"), first.bin.open_front)));
            rows.push(row(
                "",
                check("sel_fingers", tr("Fingerausschnitte", "Finger notches"), first.bin.finger_cutouts),
            ));
            rows.push(row("", check("sel_window", tr("Fenster vorne", "Front window"), first.bin.window.is_some())));
            if p.grid.zones.contains(&Zone::Edge) {
                rows.push(row(
                    "",
                    check("sel_edges", tr("Rand nutzen", "Use the margin"), !first.edges.off.iter().all(|&o| o)),
                ));
            }
            if first.lid {
                rows.push(row(
                    tr("Deckel-Beschriftung", "Lid text"),
                    Node::TextInput {
                        id: "sel_lid_label".into(),
                        value: first.lid_label.clone().unwrap_or_default(),
                        hint: Some(
                            tr(
                                "leer: wie die Gravur; als zweiter Körper für eine zweite Farbe",
                                "empty: same as the engraving; a second body for a second colour",
                            )
                            .into(),
                        ),
                        multiline: false,
                        enabled: true,
                    },
                ));
            }
            if let Some(w) = &first.bin.window {
                rows.push(row(
                    tr("Fenster", "Window"),
                    Node::row(vec![
                        Node::mm("sel_window_w", w.width, 6.0, 200.0),
                        small(tr("breit", "wide").into()),
                        degrees("sel_window_angle", w.angle, 0.0, 45.0),
                        small(tr("° schräg", "° slant").into()),
                    ]),
                ));
            }
            rows.push(row(
                tr("Gravur", "Engraving"),
                Node::TextInput {
                    id: "sel_engrave".into(),
                    value: first.bin.label_text.clone().unwrap_or_default(),
                    hint: Some(
                        tr("auf der Label-Lasche, sonst vorne", "on the label shelf, otherwise the front").into(),
                    ),
                    multiline: false,
                    enabled: true,
                },
            ));
        }
        let shape_select = |id: &str, shape: HoleShape| Node::Select {
            id: id.into(),
            options: [
                ("round", tr("rund", "round")),
                ("hex", tr("Sechskant", "hex")),
                ("square", tr("quadratisch", "square")),
            ]
            .iter()
            .map(|(v, l)| Choice { value: (*v).into(), label: (*l).into() })
            .collect(),
            selected: match shape {
                HoleShape::Round => "round",
                HoleShape::Hex => "hex",
                HoleShape::Square => "square",
            }
            .into(),
            enabled: true,
        };
        match &first.holder {
            Some(HolderSpec::Holes(h)) => {
                let (dia, height) = h.item.size();
                rows.push(row(tr("Loch Ø", "Hole Ø"), Node::mm("sel_hole_d", dia, 1.0, 80.0)));
                rows.push(row(tr("Form", "Shape"), shape_select("sel_hole_shape", h.shape)));
                rows.push(row(tr("Teilhöhe", "Item height"), Node::mm("sel_hole_h", height, 5.0, 300.0)));
                rows.push(row(
                    tr("Tiefe (0 = aus der Höhe)", "Depth (0 = from the height)"),
                    Node::mm("sel_hole_depth", h.depth.unwrap_or(0.0), 0.0, 200.0),
                ));
                rows.push(row(
                    tr("Spiel (je Loch)", "Clearance (per hole)"),
                    Node::mm("sel_clear", h.clearance, 0.0, 5.0),
                ));
                rows.push(row(
                    tr("Teilung (0 = eng)", "Pitch (0 = tight)"),
                    Node::mm("sel_hole_pitch", h.pitch.unwrap_or(0.0), 0.0, 200.0),
                ));
                let [nx, ny] = h.count.unwrap_or([0, 0]);
                rows.push(row(
                    tr("Anzahl (quer × längs; 0 = so viele wie passen)", "Count (across × deep; 0 = as many as fit)"),
                    Node::row(vec![int("sel_hole_nx", nx, 0, 40), int("sel_hole_ny", ny, 0, 40)]),
                ));
                rows.push(row(tr("Fase", "Chamfer"), Node::mm("sel_hole_chamfer", h.chamfer, 0.0, 3.0)));
                rows.push(row(
                    tr("Gravur vorne", "Front engraving"),
                    Node::TextInput {
                        id: "sel_hole_label".into(),
                        value: h.label.clone().unwrap_or_default(),
                        hint: None,
                        multiline: false,
                        enabled: true,
                    },
                ));
            }
            Some(HolderSpec::Row(r)) => {
                let mut options =
                    vec![Choice { value: String::new(), label: tr("Satz laden …", "Load a set …").into() }];
                // Sets of rows only: a set of another kind would turn the holder into that kind.
                options.extend(
                    sets()
                        .iter()
                        .filter(|s| matches!(s.holder, HolderSpec::Row(_)))
                        .map(|s| Choice { value: s.id.into(), label: lang::label(s.id, s.label) }),
                );
                rows.push(row(
                    tr("Satz", "Set"),
                    Node::Select { id: "sel_row_set".into(), options, selected: String::new(), enabled: true },
                ));
                rows.push(row(
                    tr("Titel (graviert)", "Title (engraved)"),
                    Node::TextInput {
                        id: "sel_row_title".into(),
                        value: r.title.clone().unwrap_or_default(),
                        hint: Some(tr("vorne am Halter", "on the front of the holder").into()),
                        multiline: false,
                        enabled: true,
                    },
                ));
                rows.push(row(
                    tr("Halterung", "Mount"),
                    Node::Select {
                        id: "sel_row_pegs".into(),
                        options: [
                            ("holes", tr("Löcher", "Holes")),
                            ("quarter", tr("Stecker 1/4\" (Nüsse)", "Pegs 1/4\" (sockets)")),
                            ("three_eighths", tr("Stecker 3/8\" (Nüsse)", "Pegs 3/8\" (sockets)")),
                            ("half", tr("Stecker 1/2\" (Nüsse)", "Pegs 1/2\" (sockets)")),
                        ]
                        .iter()
                        .map(|(v, l)| Choice { value: (*v).into(), label: (*l).into() })
                        .collect(),
                        selected: match r.pegs {
                            None => "holes",
                            Some(Drive::Quarter) => "quarter",
                            Some(Drive::ThreeEighths) => "three_eighths",
                            Some(Drive::Half) => "half",
                        }
                        .into(),
                        enabled: true,
                    },
                ));
                if r.pegs.is_none() {
                    rows.push(row(tr("Form", "Shape"), shape_select("sel_row_shape", r.shape)));
                }
                rows.push(row(
                    tr("Spiel (je Loch)", "Clearance (per hole)"),
                    Node::mm("sel_row_clear", r.clearance, 0.0, 5.0),
                ));
                if r.pegs.is_none() {
                    rows.push(row(
                        tr("Neigung nach hinten (°)", "Lean back (°)"),
                        degrees("sel_row_tilt", r.tilt, 0.0, 30.0),
                    ));
                }
                rows.push(row(
                    tr("Stufen", "Steps"),
                    check(
                        "sel_row_stepped",
                        tr("hintere Reihen eine Einheit höher", "rows further back a unit higher"),
                        r.stepped,
                    ),
                ));
                for (k, holes) in r.rows.iter().enumerate() {
                    rows.push(row(
                        &tf!("Reihe {} (vorne = 1)", "Row {} (front = 1)", k + 1),
                        Node::TextInput {
                            id: format!("sel_row_holes:{k}"),
                            value: row_text(holes),
                            hint: Some(
                                tr("Ø oder Ø=Text, durch Komma getrennt", "Ø or Ø=text, separated by commas").into(),
                            ),
                            multiline: false,
                            enabled: true,
                        },
                    ));
                }
                rows.push(row(
                    tr("Reihen", "Rows"),
                    Node::row(vec![
                        Node::button("sel_row_add", tr("+ Reihe", "+ row")),
                        Node::Button {
                            id: "sel_row_del".into(),
                            label: tr("− Reihe", "− row").into(),
                            primary: false,
                            enabled: r.rows.len() > 1,
                        },
                        small(tf!(
                            "{} Löcher, {} × {} Zellen",
                            "{} holes, {} × {} cells",
                            r.hole_count(),
                            r.cells[0],
                            r.cells[1]
                        )),
                    ]),
                ));
            }
            Some(HolderSpec::Cradles(c)) => {
                let mut options =
                    vec![Choice { value: String::new(), label: tr("Satz laden …", "Load a set …").into() }];
                options.extend(
                    sets()
                        .iter()
                        .filter(|s| matches!(s.holder, HolderSpec::Cradles(_)))
                        .map(|s| Choice { value: s.id.into(), label: lang::label(s.id, s.label) }),
                );
                rows.push(row(
                    tr("Satz", "Set"),
                    Node::Select { id: "sel_row_set".into(), options, selected: String::new(), enabled: true },
                ));
                rows.push(row(
                    tr("Titel (graviert)", "Title (engraved)"),
                    Node::TextInput {
                        id: "sel_cradle_title".into(),
                        value: c.title.clone().unwrap_or_default(),
                        hint: Some(tr("vorne am Halter", "on the front of the holder").into()),
                        multiline: false,
                        enabled: true,
                    },
                ));
                rows.push(row(
                    tr("Plätze", "Places"),
                    Node::TextInput {
                        id: "sel_cradle_slots".into(),
                        value: cradle_text(&c.slots),
                        hint: Some(
                            tr(
                                "Breite×Länge=Text je Platz, durch Komma",
                                "width×length=text per place, separated by commas",
                            )
                            .into(),
                        ),
                        multiline: false,
                        enabled: true,
                    },
                ));
                rows.push(row(tr("Neigung (°)", "Slope (°)"), degrees("sel_cradle_angle", c.angle, 0.0, 30.0)));
                rows.push(row(tr("Spiel", "Clearance"), Node::mm("sel_cradle_clear", c.clearance, 0.0, 5.0)));
                rows.push(row(
                    tr("Stufen", "Steps"),
                    Node::row(vec![
                        check(
                            "sel_cradle_stepped",
                            tr(
                                "jeder Platz weiter rechts eine Einheit höher",
                                "each place further right a unit higher",
                            ),
                            c.stepped,
                        ),
                        small(tf!(
                            "{} Plätze, {} × {} Zellen",
                            "{} places, {} × {} cells",
                            c.slots.len(),
                            c.cells[0],
                            c.cells[1]
                        )),
                    ]),
                ));
            }
            Some(HolderSpec::VSlots(v)) => {
                let mut options =
                    vec![Choice { value: String::new(), label: tr("Satz laden …", "Load a set …").into() }];
                options.extend(
                    sets()
                        .iter()
                        .filter(|s| matches!(s.holder, HolderSpec::VSlots(_)))
                        .map(|s| Choice { value: s.id.into(), label: lang::label(s.id, s.label) }),
                );
                rows.push(row(
                    tr("Satz", "Set"),
                    Node::Select { id: "sel_row_set".into(), options, selected: String::new(), enabled: true },
                ));
                rows.push(row(
                    tr("Titel (graviert)", "Title (engraved)"),
                    Node::TextInput {
                        id: "sel_vslot_title".into(),
                        value: v.title.clone().unwrap_or_default(),
                        hint: Some(tr("vorne am Halter", "on the front of the holder").into()),
                        multiline: false,
                        enabled: true,
                    },
                ));
                rows.push(row(
                    tr("Schlitze", "Slots"),
                    Node::TextInput {
                        id: "sel_vslot_slots".into(),
                        value: vslot_text(&v.slots),
                        hint: Some(
                            tr(
                                "Dicke×Tiefe=Text je Schlitz, durch Komma",
                                "thickness×depth=text per slot, separated by commas",
                            )
                            .into(),
                        ),
                        multiline: false,
                        enabled: true,
                    },
                ));
                rows.push(row(tr("Spiel", "Clearance"), Node::mm("sel_vslot_clear", v.clearance, 0.0, 5.0)));
                rows.push(row(
                    tr("Form", "Shape"),
                    Node::row(vec![
                        check("sel_vslot_closed", tr("hinten geschlossen", "closed at the back"), v.closed_end),
                        check(
                            "sel_vslot_ramp",
                            tr("Rampe (Böden steigen nach hinten)", "Ramp (bottoms rise towards the back)"),
                            v.ramp,
                        ),
                        small(tf!(
                            "{} Schlitze, {} × {} Zellen",
                            "{} slots, {} × {} cells",
                            v.slots.len(),
                            v.cells[0],
                            v.cells[1]
                        )),
                    ]),
                ));
            }
            Some(HolderSpec::Rings(rg)) => {
                rows.push(row(tr("Ring-Innen-Ø", "Ring inner Ø"), Node::mm("sel_ring_d", rg.d, 5.0, 200.0)));
                rows.push(row(tr("Ringhöhe", "Ring height"), Node::mm("sel_ring_h", rg.height, 3.0, 100.0)));
                rows.push(row(tr("Spiel", "Clearance"), Node::mm("sel_ring_clear", rg.clearance, 0.0, 5.0)));
                let [nx, ny] = rg.count.unwrap_or([0, 0]);
                rows.push(row(
                    tr("Anzahl (quer × längs; 0 = so viele wie passen)", "Count (across × deep; 0 = as many as fit)"),
                    Node::row(vec![int("sel_ring_nx", nx, 0, 20), int("sel_ring_ny", ny, 0, 20)]),
                ));
                rows.push(row(
                    tr("Gravur vorne", "Front engraving"),
                    Node::TextInput {
                        id: "sel_ring_label".into(),
                        value: rg.label.clone().unwrap_or_default(),
                        hint: None,
                        multiline: false,
                        enabled: true,
                    },
                ));
            }
            Some(HolderSpec::Slots(sl)) => {
                rows.push(row(tr("Schlitzbreite", "Slot width"), Node::mm("sel_slot_w", sl.width, 0.5, 30.0)));
                rows.push(row(tr("Tiefe", "Depth"), Node::mm("sel_slot_depth", sl.depth, 2.0, 200.0)));
                rows.push(row(tr("Teilung", "Pitch"), Node::mm("sel_slot_pitch", sl.pitch, 1.0, 60.0)));
                rows.push(row(
                    tr("Länge (0 = ganze Tiefe)", "Length (0 = whole depth)"),
                    Node::mm("sel_slot_len", sl.length.unwrap_or(0.0), 0.0, 400.0),
                ));
                rows.push(row(
                    tr("Anzahl (0 = so viele wie passen)", "Count (0 = as many as fit)"),
                    int("sel_slot_n", sl.count.unwrap_or(0), 0, 60),
                ));
                rows.push(row(
                    tr("Gravur vorne", "Front engraving"),
                    Node::TextInput {
                        id: "sel_slot_label".into(),
                        value: sl.label.clone().unwrap_or_default(),
                        hint: None,
                        multiline: false,
                        enabled: true,
                    },
                ));
            }
            Some(HolderSpec::Troughs(t)) => {
                rows.push(row(tr("Durchmesser", "Diameter"), Node::mm("sel_trough_d", t.diameter, 2.0, 60.0)));
                rows.push(row(tr("Länge", "Length"), Node::mm("sel_trough_len", t.length, 20.0, 600.0)));
                rows.push(row(
                    tr("Griff Ø (0 = ohne)", "Handle Ø (0 = none)"),
                    Node::mm("sel_handle", t.handle.unwrap_or(0.0), 0.0, 60.0),
                ));
                rows.push(row(
                    tr("Anzahl (0 = so viele wie passen)", "Count (0 = as many as fit)"),
                    int("sel_trough_n", t.count.unwrap_or(0), 0, 20),
                ));
            }
            Some(HolderSpec::Tape(t)) => {
                rows.push(row(tr("Rollen-Ø", "Roll Ø"), Node::mm("sel_tape_od", t.od, 30.0, 200.0)));
                rows.push(row(
                    tr("Stapel quer × längs", "Stacks across × deep"),
                    Node::row(vec![int("sel_tape_sx", t.stacks[0], 1, 6), int("sel_tape_sy", t.stacks[1], 1, 6)]),
                ));
                rows.push(row(
                    tr("Rollen übereinander", "Rolls on top of each other"),
                    int("sel_tape_h", t.height, 1, 10),
                ));
            }
            Some(
                h @ (HolderSpec::WallHoles(_)
                | HolderSpec::WallCradles(_)
                | HolderSpec::WallVSlots(_)
                | HolderSpec::WallHooks(_)
                | HolderSpec::WallQuivers(_)),
            ) => {
                let same = |other: &HolderSpec| std::mem::discriminant(other) == std::mem::discriminant(h);
                let mut options =
                    vec![Choice { value: String::new(), label: tr("Satz laden …", "Load a set …").into() }];
                options.extend(
                    sets()
                        .iter()
                        .filter(|s| same(&s.holder))
                        .map(|s| Choice { value: s.id.into(), label: lang::label(s.id, s.label) }),
                );
                rows.push(row(
                    tr("Satz", "Set"),
                    Node::Select { id: "sel_row_set".into(), options, selected: String::new(), enabled: true },
                ));
                let title = match h {
                    HolderSpec::WallHoles(x) => x.title.clone(),
                    HolderSpec::WallCradles(x) => x.title.clone(),
                    HolderSpec::WallVSlots(x) => x.title.clone(),
                    HolderSpec::WallHooks(x) => x.title.clone(),
                    HolderSpec::WallQuivers(x) => x.title.clone(),
                    _ => None,
                };
                rows.push(row(
                    tr("Titel (graviert)", "Title (engraved)"),
                    Node::TextInput {
                        id: "sel_wall_title".into(),
                        value: title.unwrap_or_default(),
                        hint: Some(
                            tr("auf der Rückwand über den Taschen", "on the back plate above the pockets").into(),
                        ),
                        multiline: false,
                        enabled: true,
                    },
                ));
                match h {
                    HolderSpec::WallHoles(x) => {
                        rows.push(row(tr("Loch Ø", "Hole Ø"), Node::mm("sel_wh_d", x.d, 1.0, 80.0)));
                        rows.push(row(tr("Form", "Shape"), shape_select("sel_wh_shape", x.shape)));
                        rows.push(row(tr("Tiefe", "Depth"), Node::mm("sel_wh_depth", x.depth, 3.0, 120.0)));
                        rows.push(row(
                            tr("Anzahl (quer × Reihen)", "Count (across × rows)"),
                            Node::row(vec![int("sel_wh_nx", x.count[0], 1, 40), int("sel_wh_ny", x.count[1], 1, 10)]),
                        ));
                        rows.push(row(
                            tr("Neigung (oben von der Wand weg)", "Lean (top away from the wall)"),
                            degrees("sel_wh_tilt", x.tilt, 0.0, 30.0),
                        ));
                        rows.push(row(
                            tr("Spiel (je Loch)", "Clearance (per hole)"),
                            Node::mm("sel_wh_clear", x.clearance, 0.0, 5.0),
                        ));
                        rows.push(row(
                            tr("Durchgehend", "Through"),
                            check(
                                "sel_wh_through",
                                tr(
                                    "unten offen (Schraubendreher hängen durch)",
                                    "open below (screwdrivers hang through)",
                                ),
                                x.through,
                            ),
                        ));
                    }
                    HolderSpec::WallCradles(x) => {
                        rows.push(row(
                            tr("Plätze", "Places"),
                            Node::TextInput {
                                id: "sel_wc_slots".into(),
                                value: row_text(&x.slots),
                                hint: Some(
                                    tr(
                                        "Ø oder Ø=Text je Platz, durch Komma",
                                        "Ø or Ø=text per place, separated by commas",
                                    )
                                    .into(),
                                ),
                                multiline: false,
                                enabled: true,
                            },
                        ));
                        let depth = x.slots.first().map_or(20.0, RowHole::depth);
                        rows.push(row(
                            tr("Tiefe der Fassungen", "Socket depth"),
                            Node::mm("sel_wc_depth", depth, 3.0, 80.0),
                        ));
                        rows.push(row(
                            tr("Neigung (oben zur Wand)", "Lean (top towards the wall)"),
                            degrees("sel_wc_angle", x.angle, 0.0, 30.0),
                        ));
                        rows.push(row(tr("Spiel", "Clearance"), Node::mm("sel_wc_clear", x.clearance, 0.0, 5.0)));
                        rows.push(row(
                            tr("Stufen", "Steps"),
                            Node::row(vec![
                                check(
                                    "sel_wc_stepped",
                                    tr(
                                        "jeder Platz weiter rechts eine Einheit höher",
                                        "each place further right a unit higher",
                                    ),
                                    x.stepped,
                                ),
                                small(tf!(
                                    "{} Plätze, {} × {} Zellen",
                                    "{} places, {} × {} cells",
                                    x.slots.len(),
                                    x.cells[0],
                                    x.cells[1]
                                )),
                            ]),
                        ));
                    }
                    HolderSpec::WallVSlots(x) => {
                        rows.push(row(
                            tr("Schlitze", "Slots"),
                            Node::TextInput {
                                id: "sel_wv_slots".into(),
                                value: vslot_text(&x.slots),
                                hint: Some(
                                    tr(
                                        "Dicke×Tiefe=Text je Schlitz, durch Komma",
                                        "thickness×depth=text per slot, separated by commas",
                                    )
                                    .into(),
                                ),
                                multiline: false,
                                enabled: true,
                            },
                        ));
                        rows.push(row(
                            tr("Länge (aus der Wand)", "Length (out of the wall)"),
                            Node::mm("sel_wv_len", x.length, 10.0, 150.0),
                        ));
                        rows.push(row(tr("Spiel", "Clearance"), Node::mm("sel_wv_clear", x.clearance, 0.0, 5.0)));
                        rows.push(row(
                            tr("Form", "Shape"),
                            Node::row(vec![
                                check("sel_wv_closed", tr("vorne geschlossen", "closed at the front"), x.closed_front),
                                small(tf!(
                                    "{} Schlitze, {} × {} Zellen",
                                    "{} slots, {} × {} cells",
                                    x.slots.len(),
                                    x.cells[0],
                                    x.cells[1]
                                )),
                            ]),
                        ));
                    }
                    HolderSpec::WallHooks(x) => {
                        rows.push(row(
                            tr("Form", "Shape"),
                            check(
                                "sel_wk_saddle",
                                tr(
                                    "Bügel: ein breiter Arm (Kabel, Schläuche)",
                                    "Bracket: one wide arm (cables, hoses)",
                                ),
                                x.saddle,
                            ),
                        ));
                        if !x.saddle {
                            rows.push(row(
                                tr("Arme, Abstand (0 = verteilt)", "Arms, gap (0 = spread)"),
                                Node::row(vec![
                                    int("sel_wk_arms", x.arms, 1, 6),
                                    Node::mm("sel_wk_gap", x.gap, 0.0, 150.0),
                                ]),
                            ));
                        }
                        rows.push(row(tr("Ausladung", "Reach"), Node::mm("sel_wk_reach", x.reach, 15.0, 150.0)));
                        rows.push(row(tr("Spitze hoch", "Tip up"), Node::mm("sel_wk_tip", x.tip, 0.0, 60.0)));
                        rows.push(row(
                            tr("Arm (breit × dick)", "Arm (width × thickness)"),
                            Node::row(vec![
                                Node::mm("sel_wk_arm_w", x.arm_w, 5.0, 200.0),
                                Node::mm("sel_wk_thick", x.thick, 3.0, 30.0),
                            ]),
                        ));
                        rows.push(row(
                            tr("Größe", "Size"),
                            small(tf!("{} × {} Zellen", "{} × {} cells", x.cells[0], x.cells[1])),
                        ));
                    }
                    HolderSpec::WallQuivers(x) => {
                        rows.push(row(
                            tr("Röhren", "Tubes"),
                            Node::TextInput {
                                id: "sel_wq_tubes".into(),
                                value: row_text(&x.tubes),
                                hint: Some(
                                    tr(
                                        "Ø oder Ø=Text je Röhre, durch Komma",
                                        "Ø or Ø=text per tube, separated by commas",
                                    )
                                    .into(),
                                ),
                                multiline: false,
                                enabled: true,
                            },
                        ));
                        let depth = x.tubes.first().map_or(60.0, RowHole::depth);
                        rows.push(row(tr("Tiefe", "Depth"), Node::mm("sel_wq_depth", depth, 10.0, 300.0)));
                        rows.push(row(
                            tr("Wand, Spiel", "Wall, clearance"),
                            Node::row(vec![
                                Node::mm("sel_wq_wall", x.wall, 0.8, 4.0),
                                Node::mm("sel_wq_clear", x.clearance, 0.0, 5.0),
                            ]),
                        ));
                        rows.push(row(
                            tr("Boden", "Bottom"),
                            Node::row(vec![
                                check("sel_wq_open", tr("unten offen", "open below"), x.open_bottom),
                                small(tf!(
                                    "{} Röhren, {} × {} Zellen",
                                    "{} tubes, {} × {} cells",
                                    x.tubes.len(),
                                    x.cells[0],
                                    x.cells[1]
                                )),
                            ]),
                        ));
                    }
                    _ => {}
                }
            }
            Some(HolderSpec::Bits(_)) | None => {}
        }
        if plain && !wall {
            rows.push(row(
                tr("Modell (ID)", "Model (ID)"),
                Node::TextInput {
                    id: "model_id".into(),
                    value: s.model_id.clone(),
                    hint: Some(
                        tr("Bibliothek/Ordner/datei.stl für die Silhouette", "Library/folder/file.stl for the outline")
                            .into(),
                    ),
                    multiline: false,
                    enabled: true,
                },
            ));
            rows.push(row(
                tr("Modell liegt auf", "Model lies on"),
                Node::Select {
                    id: "model_down".into(),
                    options: [
                        ("z", tr("Unterseite (z unten)", "bottom (z down)")),
                        ("x", tr("Seite (x unten)", "side (x down)")),
                        ("y", tr("Seite (y unten)", "side (y down)")),
                    ]
                    .iter()
                    .map(|(v, l)| Choice { value: (*v).into(), label: (*l).into() })
                    .collect(),
                    selected: match s.model_down {
                        Down::Z => "z",
                        Down::X => "x",
                        Down::Y => "y",
                    }
                    .into(),
                    enabled: true,
                },
            ));
            let n = first.bin.cutouts.len();
            rows.push(row(
                tr("Ausschnitte", "Cutouts"),
                Node::row(vec![
                    small(if n == 0 { tr("keine", "none").into() } else { n.to_string() }),
                    Node::button("sel_silhouette", tr("Silhouette des Modells", "Outline of the model")),
                    Node::Button {
                        id: "sel_cutouts_none".into(),
                        label: tr("entfernen", "remove").into(),
                        primary: false,
                        enabled: n > 0,
                    },
                ]),
            ));
        }
        // No frame: its fields line up with the content's name and count above it.
        Some(Node::Column {
            children: vec![
                Node::Label { text: title, style: TextStyle::Small },
                Node::Form { id: "selected".into(), rows: tidy(rows), submit: None },
            ],
        })
    }

    /// The placement an item names (by its front-left cell), as an index into the project's
    /// placements after `adopt_plan`.
    fn index_of(&self, item: &str) -> Option<usize> {
        self.with_plan(|p| p.placements.iter().position(|q| item_id(&q.placement) == item)).flatten()
    }

    /// Cuts the outline of the panel's library model into placement `i`, centred, with 1 mm of air.
    fn silhouette(&self, i: usize) -> Vec<Effect> {
        let (id, down) = {
            let s = self.state.borrow();
            (s.model_id.trim().to_string(), s.model_down)
        };
        if id.is_empty() {
            return vec![Effect::Toast {
                text: tr("Erst eine Modell-ID eintragen", "Enter a model ID first").into(),
                level: Level::Warn,
            }];
        }
        let mesh = match library::triangles(&id, 50_000) {
            Ok(m) => m,
            Err(e) => return vec![Effect::Toast { text: e, level: Level::Error }],
        };
        let Some((points, height)) = silhouette::outline(&mesh.positions, down) else {
            return vec![Effect::Toast {
                text: tr("Das Modell hat keine Fläche", "The model has no area").into(),
                level: Level::Error,
            }];
        };
        let size = silhouette::size(&points);
        let clearance = 1.0;
        let mut toast = None;
        // A copy has the settings of its content: the outline goes into all of them.
        self.edit_copies(&[i], |p| {
            let [w, d] = p.cells().map(bingrove_core::spec::bin_outer);
            let inner = [
                w - 2.0 * bingrove_core::spec::WALL - 2.0 * clearance,
                d - 2.0 * bingrove_core::spec::WALL - 2.0 * clearance,
            ];
            if size[0] > inner[0] || size[1] > inner[1] {
                toast = Some(tf!(
                    "Das Modell ({:.0} × {:.0} mm) passt nicht in den Bin ({:.0} × {:.0} mm innen)",
                    "The model ({:.0} × {:.0} mm) does not fit the bin ({:.0} × {:.0} mm inside)",
                    size[0],
                    size[1],
                    inner[0],
                    inner[1]
                ));
                return;
            }
            let shift = [(w - size[0]) / 2.0, (d - size[1]) / 2.0];
            let points = points.iter().map(|q| [q[0] + shift[0], q[1] + shift[1]]).collect();
            let max_depth = bingrove_core::spec::body_height(p.bin.units)
                - bingrove_core::spec::DIVIDER_GAP
                - bingrove_core::spec::FLOOR_Z
                - bingrove_core::spec::FLOOR;
            let depth = (height * 0.7).min(max_depth).max(3.0);
            p.bin.cutouts.push(Cutout::Polygon { points, clearance, depth });
            p.holder = None;
            if p.label.is_none() {
                p.label = Some(id.rsplit('/').next().unwrap_or(&id).to_string());
            }
        });
        match toast {
            Some(text) => vec![Effect::Toast { text, level: Level::Warn }],
            None => vec![Effect::Toast {
                text: tf!(
                    "Silhouette {:.0} × {:.0} mm eingetragen",
                    "Outline {:.0} × {:.0} mm added",
                    size[0],
                    size[1]
                ),
                level: Level::Success,
            }],
        }
    }

    fn grid_change(&self, change: GridChange) -> Vec<Effect> {
        let ny = self.with_plan(|p| p.grid.cells[1]).unwrap_or(0);
        // Back to drawer coordinates: the editor's y runs down the screen.
        let to_y = |y: f32, h: f32| (ny as f32 - y - h).round().max(0.0) as u32;
        match change {
            GridChange::Moved { item, x, y } => {
                if let Some(i) = self.index_of(&item) {
                    self.adopt_plan();
                    let to = {
                        let s = self.state.borrow();
                        let p = &s.project.placements[i];
                        Placement { x: x.round().max(0.0) as u32, y: to_y(y, p.cells()[1] as f32), ..p.clone() }
                    };
                    return self.put(i, to);
                }
            }
            GridChange::Resized { item, x, y, w, h } => {
                if let Some(i) = self.index_of(&item) {
                    self.adopt_plan();
                    let to = {
                        let s = self.state.borrow();
                        let mut p = s.project.placements[i].clone();
                        if p.holder.is_none() {
                            p.bin.cells = [w.round().max(1.0) as u32, h.round().max(1.0) as u32];
                        }
                        p.x = x.round().max(0.0) as u32;
                        p.y = to_y(y, p.cells()[1] as f32);
                        p
                    };
                    // Another size is another kind of bin: a copy leaves its content.
                    let content = {
                        let s = self.state.borrow();
                        let all = &s.project.placements;
                        match &to.content {
                            Some(name) if contents::copies_of(all, &[i]).len() > 1 => {
                                Some(contents::unique_name(all, name))
                            }
                            other => other.clone(),
                        }
                    };
                    // Its caption follows a new name, as when a copy is separated.
                    let label = match (&content, &to.content, &to.label) {
                        (Some(new), Some(old), Some(_)) if new != old => Some(new.clone()),
                        _ => to.label.clone(),
                    };
                    return self.put(i, Placement { content, label, ..to });
                }
            }
            GridChange::Created { x, y, w, h } => {
                self.adopt_plan();
                let units = self.with_plan(|p| p.heights.front).unwrap_or(6);
                let cells = [w.round().max(1.0) as u32, h.round().max(1.0) as u32];
                let mut created = Placement::bin(
                    x.round().max(0.0) as u32,
                    to_y(y, cells[1] as f32),
                    BinSpec { cells, units, ..BinSpec::default() },
                );
                // Drawn by hand: a content of its own, staying where it was drawn.
                created.content =
                    Some(contents::unique_name(&self.state.borrow().project.placements, &content_name_of(&created)));
                created.pinned = true;
                let id = item_id(&created);
                self.state.borrow_mut().project.placements.insert(0, created);
                self.changed();
                self.select(vec![id]);
            }
            GridChange::Deleted { items } => {
                let mut gone: Vec<usize> = items.iter().filter_map(|i| self.index_of(i)).collect();
                self.adopt_plan();
                gone.sort_unstable();
                gone.dedup();
                {
                    let mut s = self.state.borrow_mut();
                    for i in gone.into_iter().rev() {
                        if i < s.project.placements.len() {
                            s.project.placements.remove(i);
                        }
                    }
                }
                self.changed();
                self.select(vec![]);
            }
            GridChange::Merge { items } => {
                let mut idx: Vec<usize> = items.iter().filter_map(|i| self.index_of(i)).collect();
                idx.sort_unstable();
                idx.dedup();
                self.adopt_plan();
                let merged = {
                    let s = self.state.borrow();
                    let chosen: Vec<&Placement> = idx.iter().filter_map(|&i| s.project.placements.get(i)).collect();
                    (chosen.len() >= 2 && chosen.iter().all(|p| p.holder.is_none())).then(|| {
                        let x0 = chosen.iter().map(|p| p.x).min().unwrap();
                        let y0 = chosen.iter().map(|p| p.y).min().unwrap();
                        let x1 = chosen.iter().map(|p| p.x + p.cells()[0]).max().unwrap();
                        let y1 = chosen.iter().map(|p| p.y + p.cells()[1]).max().unwrap();
                        let mut merged =
                            Placement::bin(x0, y0, BinSpec { cells: [x1 - x0, y1 - y0], ..chosen[0].bin.clone() });
                        merged.content = Some(contents::unique_name(&s.project.placements, &content_name_of(&merged)));
                        merged.pinned = true;
                        merged
                    })
                };
                if let Some(merged) = merged {
                    let id = item_id(&merged);
                    {
                        let mut s = self.state.borrow_mut();
                        for i in idx.into_iter().rev() {
                            s.project.placements.remove(i);
                        }
                        s.project.placements.insert(0, merged);
                    }
                    self.changed();
                    self.select(vec![id]);
                }
            }
            GridChange::Split { item } => {
                if let Some(i) = self.index_of(&item) {
                    self.adopt_plan();
                    let split = {
                        let mut s = self.state.borrow_mut();
                        match s.project.placements.get(i).cloned() {
                            Some(p) if p.holder.is_none() => {
                                let [w, d] = p.bin.cells;
                                s.project.placements.remove(i);
                                // The pieces are one new content, where the bin stood.
                                let probe = Placement::bin(0, 0, BinSpec { cells: [1, 1], ..p.bin.clone() });
                                let name = contents::unique_name(&s.project.placements, &content_name_of(&probe));
                                for cx in 0..w {
                                    for cy in 0..d {
                                        let bin = BinSpec { cells: [1, 1], ..p.bin.clone() };
                                        let mut piece = Placement::bin(p.x + cx, p.y + cy, bin);
                                        piece.content = Some(name.clone());
                                        piece.pinned = true;
                                        s.project.placements.push(piece);
                                    }
                                }
                                true
                            }
                            _ => false,
                        }
                    };
                    if split {
                        self.changed();
                        self.select(vec![]);
                    }
                }
            }
            GridChange::Selected { mut items } => {
                items.retain(|i| i != "ghost");
                // A bin is set up in the Contents step: picking one goes there.
                if !items.is_empty() {
                    let mut s = self.state.borrow_mut();
                    s.tab = STEP_CONTENTS;
                    s.reached = s.reached.max(STEP_CONTENTS);
                    // The bin's settings take the gallery's place.
                    s.adding = None;
                }
                self.select(items)
            }
            GridChange::Action { item, action } if action == "silhouette" => {
                if let Some(i) = self.index_of(&item) {
                    return self.silhouette(i);
                }
            }
            GridChange::Action { item, action } => {
                if let Some(i) = self.index_of(&item) {
                    let max = self.with_plan(|p| p.heights.max).unwrap_or(u32::MAX);
                    // Like the settings: a change reaches every copy of the content.
                    self.edit_copies(&[i], |p| match action.as_str() {
                        "taller" => set_units(p, (p.bin.units + 1).min(max.max(1))),
                        "lower" => set_units(p, p.bin.units.saturating_sub(1).max(1)),
                        "div_x" => p.bin.dividers[0] += 1,
                        "div_y" => p.bin.dividers[1] += 1,
                        "div_none" => p.bin.dividers = [1, 1],
                        "label_tab" => p.bin.label_tab = !p.bin.label_tab,
                        "scoop" => p.bin.scoop = if p.bin.scoop > 0 { 0 } else { 60 },
                        "lid" => p.lid = !p.lid,
                        "open_front" => p.bin.open_front = !p.bin.open_front,
                        "fingers" => p.bin.finger_cutouts = !p.bin.finger_cutouts,
                        "window" => p.bin.window = p.bin.window.is_none().then(bingrove_core::model::Window::default),
                        "edges" => {
                            let all_off = p.edges.off.iter().all(|&o| o);
                            p.edges.off = [!all_off; 4];
                        }
                        "cutouts_none" => p.bin.cutouts.clear(),
                        id if id.starts_with("holder_") => set_holder(p, &id[7..]),
                        _ => {}
                    });
                }
            }
        }
        Vec::new()
    }
}

impl GuestPanel for DrawerPanel {
    fn new(_id: String, state: Option<String>) -> DrawerPanel {
        let mut state: PanelState = state.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        // A project from before contents: what was set up becomes contents.
        lang::set(&crate::host_info().language);
        state.upgrade();
        DrawerPanel { state: RefCell::new(state), plan: RefCell::new(None) }
    }

    fn render(&self) -> String {
        lang::set(&crate::host_info().language);
        if self.plan.borrow().is_none() {
            self.replan();
        }
        let s = self.state.borrow();
        let plan = self.plan.borrow();
        let current = match &*plan {
            Some(Ok(p)) => Some(p),
            _ => None,
        };
        let mut left = vec![Node::heading("Bingrove"), self.steps(&s, current)];
        let mut middle = Vec::new();
        let mut right = Vec::new();
        match &*plan {
            Some(Ok(p)) => {
                let plate_step = s.tab == STEP_PLATE;
                middle.push(self.grid(&s, p, plate_step));
                middle.push(Node::Label {
                    text: if plate_step {
                        tr(
                            "Die Plattenteile, wie sie fürs Druckbett geschnitten werden.",
                            "The plate pieces, as they are cut for the print bed.",
                        )
                    } else {
                        tr(
                            "Ein Fach anklicken, um es einzustellen; Rechtsklick für das Menü.",
                            "Click a compartment to set it up; right-click for the menu.",
                        )
                    }
                    .into(),
                    style: TextStyle::Small,
                });
                // The plate step shows the plate alone, the others the whole drawer.
                let key = match s.selected_part {
                    Some(i) => format!("part:{i}"),
                    None if plate_step => "plate".to_string(),
                    None => "drawer".to_string(),
                };
                // Round the whole plan the space it is meant for; a single part lies on the bed.
                let frame = match s.selected_part {
                    Some(_) => None,
                    None => bingrove_core::plan::space(&s.project, p).map(|c| c.map(|v| v.map(|x| x as f32))),
                };
                right.push(Node::MeshView {
                    id: "preview".into(),
                    key,
                    revision: s.revision,
                    height: Some(320.0),
                    bed: s.selected_part.map(|_| [s.project.bed.x as f32, s.project.bed.y as f32]),
                    frame,
                    paint: None,
                    overlay: None,
                });
                if s.preview_job.is_some() {
                    let (fraction, what) = s.preview_progress.clone().unwrap_or_default();
                    right.push(Node::Progress {
                        fraction: Some(fraction),
                        text: Some(tf!("Vorschau wird berechnet … {what}", "Computing the preview … {what}")),
                    });
                } else if s.preview.is_none() {
                    // Without an event at opening nothing could start the job yet.
                    right.push(Node::Button {
                        id: "preview".into(),
                        label: tr("Vorschau berechnen", "Compute the preview").into(),
                        primary: false,
                        enabled: true,
                    });
                }
                right.push(Node::Label {
                    text: tf!("Teile ({} Stück zu drucken)", "Parts ({} pieces to print)", p.part_count()),
                    style: meshgrove_plugin_api::ui::TextStyle::Strong,
                });
                right.push(self.parts(&s, p));
                // The whole name and the exact size of the part picked in the table, which
                // a narrow column cuts short.
                right.push(match s.selected_part.and_then(|i| p.parts.get(i)) {
                    Some(b) => Node::Label {
                        text: tf!(
                            "{}\n{} mm · {} Stück · {}",
                            "{}\n{} mm · {} pieces · {}",
                            b.name,
                            size_text(b.size, 2, " × "),
                            b.quantity,
                            if s.project.bed.fits(b.size[0], b.size[1]) {
                                tf!("passt aufs Bett ({})", "fits the bed ({})", s.project.bed.name)
                            } else {
                                tf!("zu groß für {}", "too big for {}", s.project.bed.name)
                            }
                        ),
                        style: TextStyle::Small,
                    },
                    None => Node::Label {
                        text: tr(
                            "Ein Teil anklicken für Name, Maße und Vorschau auf dem Druckbett.",
                            "Click a part for its name, size and a preview on the print bed.",
                        )
                        .into(),
                        style: TextStyle::Small,
                    },
                });
            }
            Some(Err(e)) => left.push(Node::Notice { level: Level::Error, text: e.clone() }),
            None => {}
        }
        if let Some((level, text)) = &s.message {
            left.push(Node::Notice { level: *level, text: text.clone() });
        }
        if s.busy {
            left.push(Node::Progress {
                fraction: None,
                text: Some(tr("Teile werden berechnet …", "Computing the parts …").into()),
            });
        }
        // The form needs about 380 px; a wider first share keeps its labels readable.
        let root = Node::Split {
            vertical: false,
            ratio: 0.36,
            first: Box::new(Node::Scroll { max_height: None, children: left }),
            second: Box::new(Node::Split {
                vertical: false,
                ratio: 0.55,
                first: Box::new(Node::Scroll { max_height: None, children: middle }),
                second: Box::new(Node::Scroll { max_height: None, children: right }),
            }),
        };
        guest::json(&View::new(root))
    }

    fn event(&self, event: String) -> String {
        lang::set(&crate::host_info().language);
        let Ok(event) = serde_json::from_str::<Event>(&event) else { return guest::effects(&[]) };
        let mut effects = match event {
            Event::Changed { id, value } if id.starts_with("mixn:") => {
                self.mix_changed(&id[5..], value.as_f64().unwrap_or(0.0).max(0.0) as u32)
            }
            Event::Click { id } if id.starts_with("mix:") => self.mix_clicked(&id[4..]),
            Event::Changed { id, value } if id == "cells_x" || id == "cells_y" => {
                // A surface's or a wall's cells. Its size in mm follows them as long as it was
                // just the plate's size; a size the user gave stays, so the preview and a
                // warning show where the grid no longer fits it.
                let mut s = self.state.borrow_mut();
                let d = &s.project.drawer;
                let size = [d.width, d.depth];
                let old = s.project.options.cells.unwrap_or(size.map(|v| (v / GRID).floor().max(1.0) as u32));
                let mut cells = old;
                cells[usize::from(id == "cells_y")] = (value.as_f64().unwrap_or(1.0).round().max(1.0) as u32).min(35);
                s.project.options.cells = Some(cells);
                let follows = |axis: usize| (size[axis] - f64::from(old[axis]) * GRID).abs() < 0.05;
                if follows(0) {
                    s.project.drawer.width = f64::from(cells[0]) * GRID;
                }
                if follows(1) {
                    s.project.drawer.depth = f64::from(cells[1]) * GRID;
                }
                drop(s);
                self.changed();
                Vec::new()
            }
            Event::Changed { id, value } if id == "left_tabs" => {
                let mut s = self.state.borrow_mut();
                s.tab = (value.as_u64().unwrap_or(0) as usize).min(STEP_PRINT);
                s.reached = s.reached.max(s.tab);
                Vec::new()
            }
            Event::Changed { id, value } if id.starts_with("sel_") => self.selected_changed(&id[4..], value),
            Event::Click { id } if id == "sel_silhouette" => {
                let first = self.state.borrow().selected_items.first().cloned();
                match first.and_then(|id| self.index_of(&id)) {
                    Some(i) => self.silhouette(i),
                    None => Vec::new(),
                }
            }
            Event::Click { id } if id == "sel_cutouts_none" => {
                self.edit_selected(|p| p.bin.cutouts.clear());
                Vec::new()
            }
            Event::Click { id } if id.starts_with("sel_scoopbtn_") => {
                // A scoop side's button: on when it was off, off when it was on.
                let side = side_of(&id["sel_scoopbtn_".len()..]);
                let first = self.state.borrow().selected_items.first().cloned();
                let on = !first
                    .and_then(|id| self.index_of(&id))
                    .and_then(|i| self.state.borrow().project.placements.get(i).map(|p| p.bin.scoops().contains(&side)))
                    .unwrap_or(false);
                self.edit_selected(|p| {
                    let mut sides = p.bin.scoops();
                    sides.retain(|s| *s != side);
                    if on {
                        sides.push(side);
                    }
                    p.bin.scoop = if sides.is_empty() { 0 } else { p.bin.scoop.max(60) };
                    p.bin.scoop_sides = sides;
                });
                Vec::new()
            }
            Event::Click { id } if id == "step_back" || id == "step_next" => {
                let mut s = self.state.borrow_mut();
                s.tab = if id == "step_next" { (s.tab + 1).min(STEP_PRINT) } else { s.tab.saturating_sub(1) };
                s.reached = s.reached.max(s.tab);
                Vec::new()
            }
            Event::Click { id } if id == "sel_clear" => {
                self.select(Vec::new());
                Vec::new()
            }
            Event::Changed { id, value } if id == "save_to" => {
                self.state.borrow_mut().zip = value.as_str() == Some("zip");
                Vec::new()
            }
            Event::TableSelect { id, row } if id == "contents" => {
                // A content's row: its first copy is picked, and with it all of them.
                let first = row.and_then(|name| {
                    self.with_plan(|p| {
                        p.placements
                            .iter()
                            .find(|q| q.placement.content.as_deref() == Some(name.as_str()))
                            .map(|q| item_id(&q.placement))
                    })
                    .flatten()
                });
                if let Some(id) = first {
                    self.select(vec![id]);
                }
                Vec::new()
            }
            Event::Changed { id, value } if id == "content_name" => {
                self.rename_content(value.as_str().unwrap_or_default())
            }
            Event::Changed { id, value } if id == "content_count" => {
                self.set_count(value.as_f64().unwrap_or(0.0).round().max(0.0) as u32)
            }
            Event::Click { id } if id == "separate" => {
                let first = self.state.borrow().selected_items.first().cloned();
                if let Some(i) = first.and_then(|id| self.index_of(&id)) {
                    self.adopt_plan();
                    contents::separate(&mut self.state.borrow_mut().project.placements, i);
                    self.changed();
                }
                Vec::new()
            }
            Event::Click { id } if id == "arrange" => self.arrange(),
            Event::Changed { id, value } if id == "content_pinned" => {
                let on = value.as_bool().unwrap_or(false);
                let ids = self.state.borrow().selected_items.clone();
                let chosen: Vec<usize> = ids.iter().filter_map(|id| self.index_of(id)).collect();
                if !chosen.is_empty() {
                    self.adopt_plan();
                    // Only a content stays put: a filling bin is laid anew each time.
                    for i in chosen {
                        if let Some(p) = self.state.borrow_mut().project.placements.get_mut(i)
                            && p.content.is_some()
                        {
                            p.pinned = on;
                        }
                    }
                    self.changed();
                }
                Vec::new()
            }
            Event::Click { id } if id == "add_contents" => {
                let units = self.with_plan(|p| p.heights.front).unwrap_or(6);
                let wall = self.with_plan(|p| p.kind == Kind::Wall).unwrap_or(false);
                let mut s = self.state.borrow_mut();
                s.selected_items.clear();
                s.adding = Some(Adding {
                    tab: if wall { "holders" } else { "bins" }.into(),
                    cells: [1, 1],
                    units,
                    count: 1,
                    ..Adding::default()
                });
                Vec::new()
            }
            Event::Click { id } if id == "gallery_close" => {
                self.state.borrow_mut().adding = None;
                Vec::new()
            }
            Event::Click { id } if id.starts_with("tile:") => {
                let tile = id["tile:".len()..].to_string();
                let first = gallery::tile(&tile).and_then(|t| gallery::choices(t).first().map(|(v, _)| v.clone()));
                if let Some(a) = &mut self.state.borrow_mut().adding {
                    a.tile = Some(tile.clone());
                    a.choice = first.unwrap_or_default();
                    if tile == "small" {
                        a.units = 3;
                    }
                }
                Vec::new()
            }
            Event::Changed { id, value } if id.starts_with("gallery_") => {
                if let Some(a) = &mut self.state.borrow_mut().adding {
                    let n = value.as_f64().map(|v| v.round().max(1.0) as u32);
                    match (&id["gallery_".len()..], n, value.as_str()) {
                        ("search", _, Some(t)) => a.search = t.to_string(),
                        ("tab", _, Some(t)) => a.tab = t.to_string(),
                        ("choice", _, Some(t)) => a.choice = t.to_string(),
                        ("w", Some(n), _) => a.cells[0] = n,
                        ("d", Some(n), _) => a.cells[1] = n,
                        ("units", Some(n), _) => a.units = n,
                        ("count", Some(n), _) => a.count = n,
                        _ => {}
                    }
                }
                Vec::new()
            }
            Event::Click { id } if id == "gallery_add" => self.gallery_add(),
            Event::Click { id } if id == "sel_row_add" => self.row_count(true),
            Event::Click { id } if id == "sel_row_del" => self.row_count(false),
            Event::Changed { id, value } => {
                let num = value.as_f64();
                let text = value.as_str().map(str::to_owned);
                {
                    let mut s = self.state.borrow_mut();
                    let o = &mut s.project.options;
                    match (id.as_str(), num) {
                        ("width", Some(v)) => {
                            s.project.drawer.width = v;
                            // A surface or a wall given a new size takes as many cells as it holds.
                            if s.project.options.kind != Kind::Drawer {
                                s.project.options.cells = None;
                            }
                        }
                        ("depth", Some(v)) => {
                            s.project.drawer.depth = v;
                            if s.project.options.kind != Kind::Drawer {
                                s.project.options.cells = None;
                            }
                        }
                        ("height", Some(v)) => s.project.drawer.height = v,
                        ("edge_threshold", Some(v)) => o.edge_threshold = v,
                        ("bins", Some(v)) => s.bins_wanted = v.max(0.0) as u32,
                        ("kind", _) => {
                            o.kind = match text.as_deref() {
                                Some("surface") => Kind::Surface,
                                Some("wall") => Kind::Wall,
                                _ => Kind::Drawer,
                            };
                            if o.kind == Kind::Drawer {
                                o.cells = None;
                            }
                        }
                        ("cover", _) => {
                            let partial = value.as_bool().unwrap_or(text.as_deref() == Some("partial"));
                            o.cover = if partial { Cover::Partial } else { Cover::Exact }
                        }
                        ("magnet_d", Some(v)) => s.project.profile.magnet.d = v,
                        ("magnet_h", Some(v)) => s.project.profile.magnet.h = v,
                        ("hook_gap", Some(v)) => s.project.profile.hook_gap = v,
                        ("detent", Some(v)) => s.project.profile.detent = v,
                        ("model_id", _) => s.model_id = text.unwrap_or_default(),
                        ("model_down", _) => {
                            s.model_down = match text.as_deref() {
                                Some("x") => Down::X,
                                Some("y") => Down::Y,
                                _ => Down::Z,
                            }
                        }
                        ("name", _) => s.project.drawer.name = text.unwrap_or_default(),
                        ("edge_mode", _) => {
                            o.edge_mode = match text.as_deref() {
                                Some("resting") => EdgeMode::Resting,
                                Some("none") => EdgeMode::None,
                                _ => EdgeMode::ToFloor,
                            }
                        }
                        ("align_x" | "align_y", _) => {
                            let a = match text.as_deref() {
                                Some("start") => Align::Start,
                                Some("end") => Align::End,
                                _ => Align::Center,
                            };
                            o.align[usize::from(id == "align_y")] = a;
                        }
                        ("floor", _) => {
                            o.floor = match text.as_deref() {
                                Some("solid") => PlateFloor::Solid,
                                Some("magnets") => PlateFloor::Magnets,
                                _ => PlateFloor::Open,
                            }
                        }
                        ("style", _) => {
                            o.style =
                                if text.as_deref() == Some("full") { PlateStyle::Full } else { PlateStyle::Skeleton }
                        }
                        ("magnets_below", _) => o.magnets_below = value.as_bool().unwrap_or(false),
                        ("hooks", _) => o.hooks = value.as_bool().unwrap_or(text.as_deref() != Some("magnets")),
                        ("screws", _) => o.mount.screws = value.as_bool().unwrap_or(false),
                        ("connectors", _) => o.mount.connectors = value.as_bool().unwrap_or(false),
                        ("skadis", _) => o.mount.skadis = value.as_bool().unwrap_or(false),
                        ("printer", _) => s.project.bed = crate::bed_of(text.as_deref()),
                        ("lists", _) => {
                            s.lists = match text.as_deref() {
                                Some("parts") => ListMode::Parts,
                                Some("beds") => ListMode::Beds,
                                _ => ListMode::Both,
                            }
                        }
                        _ => {}
                    }
                }
                self.changed();
                Vec::new()
            }
            Event::Click { id } if id == "auto" => {
                // Back to the solver: it fills the drawer afresh from the items (or with bins).
                let mut s = self.state.borrow_mut();
                s.project.placements.clear();
                drop(s);
                self.changed();
                Vec::new()
            }
            Event::Click { id } if id == "calibrate" => {
                let mut s = self.state.borrow_mut();
                s.busy = true;
                let target = s.target.as_ref().filter(|_| crate::host_picks_folders()).map(|t| t.0.clone());
                let params = json!({"profile": s.project.profile, "name": s.project.drawer.name, "target": target});
                vec![Effect::StartJobs {
                    jobs: vec![JobSpec {
                        id: "calibration".into(),
                        kind: "calibration".into(),
                        params,
                        label: Some(tr("Kalibrierung", "Calibration").into()),
                    }],
                }]
            }
            Event::Click { id } if id == "pick_target" => vec![Effect::PickFolder {
                id: "target".into(),
                title: Some(tr("Wohin sollen die Dateien?", "Where should the files go?").into()),
            }],
            Event::Click { id } if id == "clear_target" => {
                self.state.borrow_mut().target = None;
                Vec::new()
            }
            Event::FolderPicked { id, target, label } if id == "target" => {
                self.state.borrow_mut().target = Some((target, label));
                Vec::new()
            }
            Event::Click { id } if id == "generate" || id == "generate_zip" => {
                self.adopt_plan();
                let mut s = self.state.borrow_mut();
                s.busy = true;
                let zip = id == "generate_zip";
                let target = s.target.as_ref().filter(|_| !zip && crate::host_picks_folders()).map(|t| t.0.clone());
                let params = json!({"project": s.project, "lists": s.lists, "zip": zip, "target": target});
                vec![Effect::StartJobs {
                    jobs: vec![JobSpec {
                        id: "generate".into(),
                        kind: "generate".into(),
                        params,
                        label: Some("Gridfinity".into()),
                    }],
                }]
            }
            Event::TableSelect { id, row } if id == "parts" => {
                let mut s = self.state.borrow_mut();
                s.selected_part = row.and_then(|r| r.parse().ok());
                s.revision += 1;
                Vec::new()
            }
            Event::Grid { change, .. } => self.grid_change(change),
            Event::JobProgress { job, fraction, message } => {
                if let Some(key) = job.strip_prefix("preview:") {
                    let mut s = self.state.borrow_mut();
                    if s.preview_job.as_deref() == Some(key) {
                        s.preview_progress = Some((fraction, message));
                    }
                }
                Vec::new()
            }
            Event::JobFinished { job, result, error } => match job.strip_prefix("preview:") {
                Some(key) => self.preview_finished(key, error),
                None => self.job_finished(result, error),
            },
            Event::HostChanged { .. } => {
                self.changed();
                Vec::new()
            }
            // Meshgrove 0.8.2 and newer say what became of a bundle; older ones leave the
            // "handed over" line standing.
            Event::BundleFinished { title, outcome } => {
                self.bundle_finished(title, outcome);
                Vec::new()
            }
            // Among the rest: the "preview" button, which only needs an event to happen.
            _ => Vec::new(),
        };
        effects.extend(self.preview_effects());
        guest::effects(&effects)
    }

    fn mesh(&self, key: String) -> Option<MeshData> {
        let s = self.state.borrow();
        let preview = s.preview.clone()?;
        match key.strip_prefix("part:") {
            // A part by index only from the preview of the current plan; the whole drawer may
            // stay the earlier one while the job runs.
            Some(i) => {
                let i: usize = i.parse().ok()?;
                let wanted = self.with_plan(|p| crate::preview::key(p, &s.project.profile))?;
                if wanted != preview {
                    return None;
                }
                crate::preview::read(&preview, Some(i))
            }
            None if key == "plate" => crate::preview::read_plate(&preview),
            None => crate::preview::read(&preview, None),
        }
        .map(Into::into)
    }

    fn snapshot(&self) -> String {
        guest::json(&*self.state.borrow())
    }
}

/// What the panel says after a job: the files went to Meshgrove, which decides about them, and
/// where to look if nothing arrives. Names the setting as Meshgrove's own language does.
fn handed_over(bundle: &meshgrove_plugin_api::Bundle) -> String {
    let files = bundle.files.len();
    let lists = bundle.lists.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", ");
    tf!(
        "{files} Dateien und die Listen {lists} an Meshgrove übergeben. Erscheint nichts in der Bibliothek, unter Einstellungen → Plugins → Bingrove „Dateien in die Bibliothek legen“ erlauben.",
        "{files} files and the lists {lists} handed to Meshgrove. If nothing appears in the library, allow \"Put files into the library\" under Settings → Plugins → Bingrove."
    )
}

/// A part's size as "41.5×83.5×46.4": up to `decimals` places, trailing zeros dropped.
fn size_text(size: [f64; 3], decimals: usize, sep: &str) -> String {
    size.map(|v| {
        let t = format!("{v:.decimals$}");
        if t.contains('.') { t.trim_end_matches('0').trim_end_matches('.').to_string() } else { t }
    })
    .join(sep)
}

/// The panel driven as a user would: it is opened, things are picked, typed and clicked, and
/// what it shows is read back from the view it renders.
#[cfg(test)]
mod tests {
    use super::*;
    use meshgrove_plugin_api::ui::GridChange;

    fn open() -> DrawerPanel {
        DrawerPanel::new("drawer".into(), None)
    }

    fn view(panel: &DrawerPanel) -> Value {
        serde_json::from_str(&panel.render()).unwrap()
    }

    fn send(panel: &DrawerPanel, event: Event) {
        panel.event(serde_json::to_string(&event).unwrap());
    }

    fn change(panel: &DrawerPanel, id: &str, value: Value) {
        send(panel, Event::Changed { id: id.into(), value });
    }

    fn click(panel: &DrawerPanel, id: &str) {
        send(panel, Event::Click { id: id.into() });
    }

    /// Every node of the view, depth first, hidden tabs included.
    fn nodes(v: &Value) -> Vec<&Value> {
        let mut out = Vec::new();
        let mut stack = vec![v];
        while let Some(n) = stack.pop() {
            match n {
                Value::Object(map) => {
                    if map.contains_key("type") {
                        out.push(n);
                    }
                    stack.extend(map.values());
                }
                Value::Array(items) => stack.extend(items),
                _ => {}
            }
        }
        out
    }

    fn by_id<'a>(v: &'a Value, id: &str) -> Option<&'a Value> {
        nodes(v).into_iter().find(|n| n["id"] == id)
    }

    /// The labels of every form row in the view.
    fn labels(v: &Value) -> Vec<String> {
        nodes(v)
            .into_iter()
            .filter(|n| n["type"] == "form")
            .flat_map(|f| f["rows"].as_array().unwrap().iter().map(|r| r["label"].as_str().unwrap().to_owned()))
            .collect()
    }

    /// Selects the first bin of the plan, as a click on it in the grid does.
    fn select_first_bin(panel: &DrawerPanel) -> String {
        let v = view(panel);
        let grid = by_id(&v, "grid").expect("the grid");
        let item = grid["items"][0]["id"].as_str().unwrap().to_owned();
        send(panel, Event::Grid { id: "grid".into(), change: GridChange::Selected { items: vec![item.clone()] } });
        item
    }

    /// The tidy-up rules hold for every kind, also after switching kinds back and forth.
    #[test]
    fn every_kind_shows_tidy_forms() {
        let panel = open();
        for kind in ["wall", "surface", "drawer", "wall", "drawer", "surface"] {
            change(&panel, "kind", json!(kind));
            let v = view(&panel);
            assert_eq!(by_id(&v, "kind").unwrap()["selected"], kind);
            for label in labels(&v) {
                assert!(!label.contains('('), "{kind}: a long label stays: {label:?}");
                assert!(label.chars().count() <= 16, "{kind}: a label longer than 16 letters: {label:?}");
            }
            // A checkbox never shares a row with a field.
            for row in nodes(&v).into_iter().filter(|n| n["type"] == "row") {
                let kinds: Vec<&str> =
                    row["children"].as_array().unwrap().iter().map(|c| c["type"].as_str().unwrap()).collect();
                if kinds.contains(&"checkbox") {
                    assert!(kinds.iter().all(|k| *k == "checkbox"), "{kind}: a checkbox beside a field: {kinds:?}");
                }
            }
            match kind {
                "drawer" => {
                    assert!(by_id(&v, "align_x").is_some_and(|n| n["type"] == "radio"));
                    assert!(by_id(&v, "cells_x").is_none() && by_id(&v, "hooks").is_none());
                }
                "surface" => assert!(by_id(&v, "cells_x").is_some() && by_id(&v, "align_x").is_none()),
                _ => {
                    assert!(by_id(&v, "hooks").is_some_and(|n| n["type"] == "radio"));
                    assert!(by_id(&v, "skadis").is_some() && by_id(&v, "align_x").is_none());
                }
            }
            // The printer and the magnet hole are with the plate now, not on Output.
            assert!(by_id(&v, "printer").is_some() && by_id(&v, "magnet_d").is_some());
        }
    }

    /// Mounting needs a floor: with an open frame its checkboxes are not there at all.
    #[test]
    fn what_needs_a_floor_is_hidden_without_one() {
        let panel = open();
        change(&panel, "floor", json!("open"));
        let v = view(&panel);
        for id in ["screws", "connectors", "magnets_below", "style"] {
            assert!(by_id(&v, id).is_none(), "{id} shows with an open frame");
        }
        change(&panel, "floor", json!("solid"));
        let v = view(&panel);
        for id in ["screws", "connectors", "magnets_below", "style"] {
            assert!(by_id(&v, id).is_some(), "{id} is missing with a floor");
        }
        change(&panel, "screws", json!(true));
        change(&panel, "floor", json!("open"));
        change(&panel, "floor", json!("magnets"));
        assert_eq!(by_id(&view(&panel), "screws").unwrap()["checked"], true, "the choice is kept");
    }

    /// Cells may stay free: the radio sets it, and back again.
    #[test]
    fn the_cells_radio_switches_cover() {
        let panel = open();
        change(&panel, "cover", json!("partial"));
        assert_eq!(panel.state.borrow().project.options.cover, Cover::Partial);
        assert_eq!(by_id(&view(&panel), "cover").unwrap()["selected"], "partial");
        change(&panel, "cover", json!("exact"));
        assert_eq!(panel.state.borrow().project.options.cover, Cover::Exact);
    }

    /// A bin becomes a holder and back; V-slots and rings can be picked from the list.
    #[test]
    fn a_bin_turns_into_each_kind_of_holder_and_back() {
        let panel = open();
        select_first_bin(&panel);
        let v = view(&panel);
        assert_eq!(by_id(&v, "sel_is").unwrap()["selected"], "bin");
        assert!(by_id(&v, "sel_holder").is_none(), "no holder list on a plain bin");
        assert!(by_id(&v, "sel_label_shelf").is_some());

        change(&panel, "sel_is", json!("holder"));
        let v = view(&panel);
        assert_eq!(by_id(&v, "sel_is").unwrap()["selected"], "holder");
        let list = by_id(&v, "sel_holder").expect("the holder list");
        let options = list["options"].as_array().unwrap();
        assert!(options.iter().all(|o| o["label"].as_str().unwrap().contains(" · ")), "grouped: {options:?}");
        for value in ["vslots", "rings"] {
            assert!(options.iter().any(|o| o["value"] == value), "{value} missing");
        }
        assert!(by_id(&v, "sel_label_shelf").is_none(), "bin settings stay with the bin");

        for (holder, field) in [("vslots", "sel_vslot_clear"), ("rings", "sel_ring_d"), ("aa", "sel_hole_d")] {
            change(&panel, "sel_holder", json!(holder));
            let v = view(&panel);
            assert_eq!(by_id(&v, "sel_holder").unwrap()["selected"], holder);
            assert!(by_id(&v, field).is_some(), "{holder}: {field} missing");
            // The selected value is one of the list's own.
            let list = by_id(&v, "sel_holder").unwrap();
            assert!(list["options"].as_array().unwrap().iter().any(|o| o["value"] == holder));
        }

        change(&panel, "sel_is", json!("bin"));
        let v = view(&panel);
        assert_eq!(by_id(&v, "sel_is").unwrap()["selected"], "bin");
        assert!(by_id(&v, "sel_hole_d").is_none());
    }

    /// The wall's holder list offers wall holders only.
    #[test]
    fn a_wall_offers_wall_holders() {
        let panel = open();
        change(&panel, "kind", json!("wall"));
        change(&panel, "cover", json!("partial"));
        // A wall starts empty: draw a part.
        send(&panel, Event::Grid { id: "grid".into(), change: GridChange::Created { x: 0.0, y: 0.0, w: 2.0, h: 2.0 } });
        select_first_bin(&panel);
        change(&panel, "sel_is", json!("holder"));
        let v = view(&panel);
        let list = by_id(&v, "sel_holder").expect("the holder list");
        let values: Vec<&str> =
            list["options"].as_array().unwrap().iter().map(|o| o["value"].as_str().unwrap()).collect();
        assert!(values.iter().all(|v| v.starts_with("wall_")), "{values:?}");
    }

    /// Every holder's settings, drawer and wall: short labels, the rest in hints.
    #[test]
    fn every_holder_has_short_labels() {
        let mut long = Vec::new();
        for kind in ["drawer", "wall"] {
            let panel = open();
            change(&panel, "kind", json!(kind));
            change(&panel, "cover", json!("partial"));
            send(
                &panel,
                Event::Grid { id: "grid".into(), change: GridChange::Created { x: 0.0, y: 0.0, w: 2.0, h: 2.0 } },
            );
            select_first_bin(&panel);
            change(&panel, "sel_is", json!("holder"));
            let v = view(&panel);
            let values: Vec<String> = by_id(&v, "sel_holder").unwrap()["options"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| o["value"].as_str().unwrap().to_owned())
                .collect();
            for holder in values {
                change(&panel, "sel_holder", json!(holder));
                for label in labels(&view(&panel)) {
                    if label.chars().count() > 16 || label.contains('(') {
                        long.push(format!("{kind}/{holder}: {label}"));
                    }
                }
            }
        }
        long.sort();
        long.dedup();
        assert!(long.is_empty(), "{long:#?}");
    }

    /// A drawer's holder on a wall (the kind switched after it was set) stays in the list,
    /// marked, instead of showing as a bare id.
    #[test]
    fn a_holder_of_the_other_kind_stays_in_the_list_marked() {
        let panel = open();
        select_first_bin(&panel);
        change(&panel, "sel_is", json!("holder"));
        change(&panel, "sel_holder", json!("aa"));
        change(&panel, "kind", json!("wall"));
        let v = view(&panel);
        let list = by_id(&v, "sel_holder").expect("the holder list");
        let chosen = list["options"].as_array().unwrap().iter().find(|o| o["value"] == list["selected"]);
        let label = chosen.expect("the chosen holder is in the list")["label"].as_str().unwrap();
        assert!(label.starts_with("Not for a wall · "), "{label}");
    }

    /// The label shelf is one choice: none or a side.
    #[test]
    fn the_label_shelf_is_none_or_a_side() {
        let panel = open();
        select_first_bin(&panel);
        for side in ["front", "left", "none", "back"] {
            change(&panel, "sel_label_shelf", json!(side));
            assert_eq!(by_id(&view(&panel), "sel_label_shelf").unwrap()["selected"], side);
        }
    }

    /// A scoop side's button lights up on a click and goes dark on the next.
    #[test]
    fn scoop_buttons_toggle() {
        let panel = open();
        select_first_bin(&panel);
        let lit = |panel: &DrawerPanel, side: &str| {
            // (An unlit button leaves `primary` out.)
            by_id(&view(panel), &format!("sel_scoopbtn_{side}")).expect("the button")["primary"]
                .as_bool()
                .unwrap_or(false)
        };
        let back = lit(&panel, "back");
        click(&panel, "sel_scoopbtn_back");
        assert_eq!(lit(&panel, "back"), !back);
        click(&panel, "sel_scoopbtn_left");
        assert!(lit(&panel, "left"));
        click(&panel, "sel_scoopbtn_back");
        assert_eq!(lit(&panel, "back"), back);
        assert!(lit(&panel, "left"), "other sides stay");
    }

    /// Angles show degrees, not millimetres.
    #[test]
    fn angles_are_degrees() {
        let panel = open();
        select_first_bin(&panel);
        change(&panel, "sel_window", json!(true));
        assert_eq!(by_id(&view(&panel), "sel_window_angle").unwrap()["unit"], "degrees");
        change(&panel, "sel_is", json!("holder"));
        change(&panel, "sel_holder", json!("row"));
        assert_eq!(by_id(&view(&panel), "sel_row_tilt").map(|n| n["unit"].clone()), Some(json!("degrees")));
    }

    /// The four steps: Next and Back walk them, every step is there to click, and a step
    /// behind the current one that has what it needs is ticked.
    #[test]
    fn next_and_back_walk_the_four_steps() {
        let panel = open();
        let tabs = |panel: &DrawerPanel| {
            let v = view(panel);
            let t = by_id(&v, "left_tabs").unwrap().clone();
            let labels: Vec<String> =
                t["tabs"].as_array().unwrap().iter().map(|t| t["label"].as_str().unwrap().into()).collect();
            (t["selected"].as_u64().unwrap(), labels)
        };
        assert_eq!(tabs(&panel), (0, vec!["1 Space".into(), "2 Plate".into(), "3 Contents".into(), "4 Print".into()]));
        for (step, ticked) in [(1, 1), (2, 2), (3, 3), (3, 3)] {
            click(&panel, "step_next");
            let (selected, labels) = tabs(&panel);
            assert_eq!(selected, step);
            assert_eq!(labels.iter().filter(|l| l.starts_with('✔')).count(), ticked, "{labels:?}");
        }
        click(&panel, "step_back");
        click(&panel, "step_back");
        let (selected, labels) = tabs(&panel);
        assert_eq!(selected, 1);
        // Going back keeps the ticks of the steps that were done; the current one has its number.
        assert_eq!(labels, vec!["✔ Space", "2 Plate", "✔ Contents", "4 Print"], "{labels:?}");
        change(&panel, "left_tabs", json!(3));
        assert_eq!(tabs(&panel).0, 3);
        // Every step but the first has Back, every one but the last Next.
        let v = view(&panel);
        let tab = &by_id(&v, "left_tabs").unwrap()["tabs"];
        for (i, t) in tab.as_array().unwrap().iter().enumerate() {
            let ids: Vec<&str> = nodes(t).into_iter().filter_map(|n| n["id"].as_str()).collect();
            assert_eq!(ids.contains(&"step_back"), i > 0, "step {i}: {ids:?}");
            assert_eq!(ids.contains(&"step_next"), i < 3, "step {i}: {ids:?}");
        }
    }

    /// A bin picked in the plan is set up in step 3, from wherever the user was; "← All
    /// compartments" goes back to filling.
    #[test]
    fn picking_a_bin_opens_the_contents_step() {
        let panel = open();
        select_first_bin(&panel);
        let v = view(&panel);
        assert_eq!(by_id(&v, "left_tabs").unwrap()["selected"], 2);
        assert!(by_id(&v, "sel_is").is_some() && by_id(&v, "sel_clear").is_some());
        click(&panel, "sel_clear");
        let v = view(&panel);
        assert!(by_id(&v, "sel_is").is_none() && by_id(&v, "add_contents").is_some(), "back to the contents");
    }

    /// Print: library or ZIP, and one button for it; the warnings show there.
    #[test]
    fn print_has_one_button_for_library_or_zip() {
        let panel = open();
        change(&panel, "left_tabs", json!(3));
        let v = view(&panel);
        assert!(by_id(&v, "generate").is_some() && by_id(&v, "generate_zip").is_none());
        assert!(by_id(&v, "lists").is_some() && by_id(&v, "calibrate").is_some());
        // The default drawer has narrow margins: its warning is on the Print step.
        let notices = nodes(&v).into_iter().filter(|n| n["type"] == "notice").count();
        assert!(notices > 0, "the plan's warnings");
        change(&panel, "save_to", json!("zip"));
        let v = view(&panel);
        assert!(by_id(&v, "generate_zip").is_some() && by_id(&v, "generate").is_none());
        assert!(by_id(&v, "lists").is_none() && by_id(&v, "pick_target").is_none(), "no library choices for a ZIP");
    }

    /// The plate step shows the plate's pieces over faded, locked bins, and the plate alone in 3D.
    #[test]
    fn the_plate_step_shows_the_pieces() {
        let panel = open();
        click(&panel, "step_next");
        let v = view(&panel);
        let grid = by_id(&v, "grid").unwrap();
        let pieces = grid["zones"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|z| z["id"].as_str().unwrap().starts_with("piece_"))
            .count();
        let plan_pieces = panel.with_plan(|p| p.pieces.len()).unwrap();
        assert_eq!(pieces, plan_pieces);
        // Faded: one grey for all, no badges.
        let items = grid["items"].as_array().unwrap();
        assert!(
            items
                .iter()
                .all(|i| i["color"] == items[0]["color"] && i["badges"].as_array().is_none_or(|b| b.is_empty()))
        );
        assert_eq!(by_id(&v, "preview").unwrap()["key"], "plate");
        click(&panel, "step_next");
        let v = view(&panel);
        assert_eq!(by_id(&v, "preview").unwrap()["key"], "drawer");
        assert!(
            by_id(&v, "grid").unwrap()["zones"]
                .as_array()
                .unwrap()
                .iter()
                .all(|z| !z["id"].as_str().unwrap().starts_with("piece_"))
        );
    }

    /// The plan's contents: (name, size, count).
    fn content_rows(panel: &DrawerPanel) -> Vec<(String, [u32; 2], u32)> {
        panel
            .with_plan(|p| {
                let all: Vec<Placement> = p.placements.iter().map(|q| q.placement.clone()).collect();
                contents::contents(&all).into_iter().map(|c| (c.name, c.cells, c.count)).collect()
            })
            .unwrap_or_default()
    }

    /// A fresh drawer has no contents: it starts from a mix, whose sizes become contents.
    #[test]
    fn an_empty_start_offers_mixes_that_become_contents() {
        let panel = open();
        change(&panel, "left_tabs", json!(2));
        let v = view(&panel);
        assert!(by_id(&v, "contents").is_none(), "no contents yet");
        assert!(by_id(&v, "mix:0").is_some(), "mixes to start from");
        click(&panel, "mix:0");
        let rows = content_rows(&panel);
        assert!(!rows.is_empty());
        // Named by size, and by height where one size comes in two ("3×1 bin, 12u").
        assert!(rows.iter().all(|(name, ..)| name.contains(" bin")), "{rows:?}");
        for (name, size, _) in &rows {
            let units: Vec<u32> = panel
                .state
                .borrow()
                .project
                .placements
                .iter()
                .filter(|p| p.content.as_deref() == Some(name.as_str()))
                .map(|p| p.bin.units)
                .collect();
            assert!(units.windows(2).all(|w| w[0] == w[1]), "{name} {size:?}: one height per content");
        }
        let v = view(&panel);
        let table = by_id(&v, "contents").expect("the contents list");
        assert_eq!(table["rows"].as_array().unwrap().len(), rows.len());
        let cells: u32 = panel.with_plan(|p| p.grid.cells[0] * p.grid.cells[1]).unwrap();
        let used: u32 = panel
            .with_plan(|p| contents::cells_used(&p.placements.iter().map(|q| q.placement.clone()).collect::<Vec<_>>()))
            .unwrap();
        assert_eq!(used, cells, "a mix fills every cell");
    }

    /// Picking a content's row opens it; its copies change together, one can be made separate,
    /// and it can be renamed and counted.
    #[test]
    fn a_content_is_set_up_for_all_its_copies() {
        let panel = open();
        change(&panel, "left_tabs", json!(2));
        click(&panel, "mix:0");
        let (name, _, count) = content_rows(&panel).into_iter().find(|r| r.2 > 1).expect("a content with copies");
        send(&panel, Event::TableSelect { id: "contents".into(), row: Some(name.clone()) });
        let v = view(&panel);
        assert_eq!(by_id(&v, "content_name").unwrap()["value"], name.as_str());
        assert_eq!(by_id(&v, "content_count").unwrap()["value"], f64::from(count));
        // The picked copy is selected in the plan, the others carry a mark.
        let grid = by_id(&v, "grid").unwrap();
        assert_eq!(grid["selected"].as_array().unwrap().len(), 1);
        let marked = grid["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["badges"].as_array().is_some_and(|b| b.iter().any(|b| b == "copy")))
            .count();
        assert_eq!(marked, count as usize - 1);

        change(&panel, "sel_div_x", json!(3));
        let copies = |panel: &DrawerPanel, name: &str| {
            panel
                .state
                .borrow()
                .project
                .placements
                .iter()
                .filter(|p| p.content.as_deref() == Some(name))
                .map(|p| p.bin.dividers)
                .collect::<Vec<_>>()
        };
        assert!(copies(&panel, &name).iter().all(|d| d[0] == 3), "all copies changed");

        click(&panel, "separate");
        let rows = content_rows(&panel);
        let own = format!("{name} 2");
        assert!(rows.iter().any(|r| r.0 == own && r.2 == 1), "{rows:?}");
        change(&panel, "sel_div_x", json!(1));
        assert!(copies(&panel, &name).iter().all(|d| d[0] == 3), "the others keep theirs");
        assert!(copies(&panel, &own).iter().all(|d| d[0] == 1));

        change(&panel, "content_name", json!("Screws"));
        assert!(content_rows(&panel).iter().any(|r| r.0 == "Screws"));
        assert!(panel.state.borrow().project.placements.iter().any(|p| p.label.as_deref() == Some("Screws")));
        // A name taken by another content gets a number.
        change(&panel, "content_name", json!(name.clone()));
        assert!(content_rows(&panel).iter().any(|r| r.0 == format!("{name} 2")), "{:?}", content_rows(&panel));
    }

    /// Fewer copies leave room the plain bins fill; more copies take it back.
    #[test]
    fn counting_copies_down_and_up() {
        let panel = open();
        change(&panel, "left_tabs", json!(2));
        click(&panel, "mix:0");
        let (name, _, count) = content_rows(&panel).into_iter().find(|r| r.2 > 1).unwrap();
        send(&panel, Event::TableSelect { id: "contents".into(), row: Some(name.clone()) });
        change(&panel, "content_count", json!(count - 1));
        assert_eq!(content_rows(&panel).iter().find(|r| r.0 == name).unwrap().2, count - 1);
        change(&panel, "content_count", json!(count));
        assert_eq!(content_rows(&panel).iter().find(|r| r.0 == name).unwrap().2, count);
        // More than fits: as many as find room, and a note.
        let before = content_rows(&panel).iter().find(|r| r.0 == name).unwrap().2;
        change(&panel, "content_count", json!(count + 50));
        assert_eq!(content_rows(&panel).iter().find(|r| r.0 == name).unwrap().2, before, "the grid is full");
        change(&panel, "content_count", json!(0));
        assert!(!content_rows(&panel).iter().any(|r| r.0 == name), "0 takes the content out");
    }

    /// The plan's placements as they are now.
    fn placed(panel: &DrawerPanel) -> Vec<Placement> {
        panel.with_plan(|p| p.placements.iter().map(|q| q.placement.clone()).collect()).unwrap_or_default()
    }

    /// The grid event moving `p` to drawer cell (`x`, `y`): the editor's y runs down the screen.
    fn move_to(panel: &DrawerPanel, p: &Placement, x: u32, y: u32) -> String {
        let ny = panel.with_plan(|p| p.grid.cells[1]).unwrap();
        let change = GridChange::Moved { item: item_id(p), x: x as f32, y: ny as f32 - y as f32 - p.cells()[1] as f32 };
        panel.event(serde_json::to_string(&Event::Grid { id: "grid".into(), change }).unwrap())
    }

    /// A covered drawer (as a new one is) started from a mix, in the Contents step.
    fn mixed() -> DrawerPanel {
        let panel = open();
        change(&panel, "left_tabs", json!(2));
        click(&panel, "mix:0");
        assert!(!content_rows(&panel).is_empty());
        panel
    }

    /// A bin moved by hand stays where it was put when the rest is arranged again; the others
    /// are packed from the back, and nothing vanishes.
    #[test]
    fn a_moved_bin_stays_when_arranging_again() {
        let panel = mixed();
        let rows = content_rows(&panel);
        // The smallest bin to the front left corner, over whatever stands there.
        let small = placed(&panel)
            .into_iter()
            .filter(|p| p.content.is_some())
            .min_by_key(|p| p.cells()[0] * p.cells()[1])
            .unwrap();
        move_to(&panel, &small, 0, 0);
        let moved = placed(&panel).into_iter().find(|p| p.pinned).expect("pinned");
        assert_eq!((moved.x, moved.y), (0, 0), "where it was put");
        assert_eq!(content_rows(&panel), rows, "the bins it landed on made way, none vanished");
        click(&panel, "arrange");
        assert!(placed(&panel).contains(&moved), "moved by hand, kept");
        assert_eq!(content_rows(&panel), rows, "arranging dropped nothing");
        // It shows in the plan, and the box lets it go again.
        let v = view(&panel);
        let item = by_id(&v, "grid").unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == item_id(&moved))
            .cloned()
            .unwrap();
        assert!(item["badges"].as_array().unwrap().iter().any(|b| b == "📌"));
        send(&panel, Event::Grid { id: "grid".into(), change: GridChange::Selected { items: vec![item_id(&moved)] } });
        assert_eq!(by_id(&view(&panel), "content_pinned").unwrap()["checked"], true);
        change(&panel, "content_pinned", json!(false));
        assert!(!placed(&panel).iter().any(|p| p.pinned));
        click(&panel, "arrange");
        assert_eq!(content_rows(&panel), rows);
    }

    /// Dropped onto another bin: the one dropped wins its spot, the other moves next to it.
    #[test]
    fn a_bin_dropped_onto_another_pushes_it_aside() {
        let panel = mixed();
        let rows = content_rows(&panel);
        let all = placed(&panel);
        let contents: Vec<&Placement> = all.iter().filter(|p| p.content.is_some()).collect();
        let (a, b) = (contents[0].clone(), contents[contents.len() - 1].clone());
        let out = move_to(&panel, &b, a.x, a.y);
        let after = placed(&panel);
        if after.iter().any(|p| p.pinned) {
            let b2 = after.iter().find(|p| p.pinned).unwrap();
            assert_eq!((b2.x, b2.y), (a.x, a.y));
        } else {
            assert!(out.contains("no room"), "refused with a note: {out}");
        }
        assert_eq!(content_rows(&panel), rows);
    }

    /// A plain filling bin moved by hand becomes a copy of its kind and stays.
    #[test]
    fn a_moved_filling_bin_becomes_a_content() {
        let panel = open();
        change(&panel, "left_tabs", json!(2));
        let filler = placed(&panel).into_iter().find(|p| p.content.is_none()).expect("a new drawer has filling bins");
        let ny = panel.with_plan(|p| p.grid.cells[1]).unwrap();
        move_to(&panel, &filler, 0, ny - filler.cells()[1]);
        let moved = placed(&panel).into_iter().find(|p| p.pinned).unwrap();
        assert!(moved.content.is_some(), "a content now: {moved:?}");
        click(&panel, "arrange");
        assert!(placed(&panel).contains(&moved), "arranging keeps it");
    }

    /// Every bin stays put: arranging says so instead of doing nothing silently.
    #[test]
    fn arranging_when_everything_stays_put_says_so() {
        let panel = mixed();
        let ids: Vec<String> = placed(&panel).iter().filter(|p| p.content.is_some()).map(item_id).collect();
        send(&panel, Event::Grid { id: "grid".into(), change: GridChange::Selected { items: ids } });
        change(&panel, "content_pinned", json!(true));
        let out = panel.event(serde_json::to_string(&Event::Click { id: "arrange".into() }).unwrap());
        assert!(out.contains("Stays where it is"), "{out}");
    }

    /// A right-click change reaches every copy, like the settings do.
    #[test]
    fn a_menu_change_reaches_every_copy() {
        let panel = mixed();
        let (name, _, count) = content_rows(&panel).into_iter().find(|r| r.2 > 1).expect("a content with copies");
        let one = placed(&panel).into_iter().find(|p| p.content.as_deref() == Some(name.as_str())).unwrap();
        let change = GridChange::Action { item: item_id(&one), action: "div_x".into() };
        send(&panel, Event::Grid { id: "grid".into(), change });
        let copies: Vec<Placement> =
            placed(&panel).into_iter().filter(|p| p.content.as_deref() == Some(name.as_str())).collect();
        assert_eq!(copies.len() as u32, count);
        assert!(copies.iter().all(|p| p.bin.dividers[0] == 2), "{copies:?}");
    }

    /// A user going wild in the plan: moves anywhere (onto bins too), resizes, arrow keys,
    /// pins, counts and arranging, on drawers of a few sizes. The plan stays valid, nothing
    /// vanishes, and what was put by hand stays.
    #[test]
    fn going_wild_in_the_plan_loses_nothing() {
        let mut seed = 0x9e37_79b9_u64;
        let mut rnd = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % u64::from(n.max(1))) as u32
        };
        for (w, d, cover) in
            [(250.0, 305.0, "exact"), (420.0, 336.0, "exact"), (168.0, 210.0, "partial"), (500.0, 400.0, "exact")]
        {
            let panel = open();
            change(&panel, "width", json!(w));
            change(&panel, "depth", json!(d));
            change(&panel, "cover", json!(cover));
            change(&panel, "left_tabs", json!(2));
            click(&panel, "mix:0");
            let [nx, ny] = panel.with_plan(|p| p.grid.cells).unwrap();
            for step in 0..80 {
                let all = placed(&panel);
                assert!(!all.is_empty(), "{w}×{d} step {step}");
                let rows = content_rows(&panel);
                let p = all[rnd(all.len() as u32) as usize].clone();
                let what = rnd(6);
                match what {
                    0 | 1 => {
                        let (x, y) = (rnd(nx), rnd(ny));
                        let out = move_to(&panel, &p, x, y);
                        let fits = x + p.cells()[0] <= nx && y + p.cells()[1] <= ny;
                        if !out.contains("Not there") && fits {
                            let m =
                                placed(&panel).into_iter().find(|q| (q.x, q.y) == (x, y)).expect("where it was put");
                            assert!(m.pinned && m.cells() == p.cells(), "{w}×{d} step {step}: {m:?}");
                        }
                    }
                    2 => {
                        let change = GridChange::Resized {
                            item: item_id(&p),
                            x: p.x as f32,
                            y: ny as f32 - p.y as f32 - p.cells()[1] as f32,
                            w: (1 + rnd(3)) as f32,
                            h: (1 + rnd(3)) as f32,
                        };
                        send(&panel, Event::Grid { id: "grid".into(), change });
                    }
                    3 => {
                        let pinned: Vec<Placement> =
                            all.iter().filter(|q| q.pinned && q.content.is_some()).cloned().collect();
                        click(&panel, "arrange");
                        let after = placed(&panel);
                        for q in &pinned {
                            assert!(after.contains(q), "{w}×{d} step {step}: kept {q:?}");
                        }
                    }
                    4 => {
                        send(
                            &panel,
                            Event::Grid {
                                id: "grid".into(),
                                change: GridChange::Selected { items: vec![item_id(&p)] },
                            },
                        );
                        change(&panel, "content_pinned", json!(rnd(2) == 0));
                    }
                    _ => {
                        if let Some((name, _, count)) = rows.first().cloned() {
                            send(&panel, Event::TableSelect { id: "contents".into(), row: Some(name) });
                            change(&panel, "content_count", json!((count + rnd(3)).saturating_sub(1).max(1)));
                        }
                    }
                }
                // Counting changes the counts and a resize may part a copy from its content;
                // everything else keeps every copy. A filling bin moved by hand is one more.
                let (before, now) =
                    (rows.iter().map(|r| r.2).sum::<u32>(), content_rows(&panel).iter().map(|r| r.2).sum::<u32>());
                if matches!(what, 0 | 1 | 3 | 4) {
                    let filler_moved = what <= 1 && p.content.is_none() && now == before + 1;
                    assert!(now == before || filler_moved, "{w}×{d} step {step} ({what}): {before} copies, now {now}");
                }
                let all = placed(&panel);
                let cover = if cover == "exact" { Cover::Exact } else { Cover::Partial };
                bingrove_core::layout::validate_cover(nx, ny, &all, cover)
                    .unwrap_or_else(|e| panic!("{w}×{d} step {step}: {e}"));
            }
        }
    }

    /// The gallery: tiles, a pick with its kinds, the dashed spot in the plan, and adding.
    #[test]
    fn contents_are_added_from_the_gallery() {
        let panel = open();
        change(&panel, "cover", json!("partial"));
        change(&panel, "left_tabs", json!(2));
        click(&panel, "add_contents");
        let v = view(&panel);
        let tiles = |v: &Value| {
            nodes(v)
                .into_iter()
                .filter_map(|n| n["id"].as_str())
                .filter(|i| i.starts_with("tile:"))
                .map(String::from)
                .collect::<Vec<_>>()
        };
        assert!(tiles(&v).contains(&"tile:plain".to_string()) && !tiles(&v).contains(&"tile:batteries".to_string()));
        change(&panel, "gallery_tab", json!("holders"));
        assert!(tiles(&view(&panel)).contains(&"tile:batteries".to_string()));
        change(&panel, "gallery_search", json!("socket"));
        assert_eq!(tiles(&view(&panel)), ["tile:sockets"]);
        change(&panel, "gallery_search", json!(""));

        click(&panel, "tile:batteries");
        let v = view(&panel);
        let choice = by_id(&v, "gallery_choice").expect("the kinds of batteries");
        assert!(choice["options"].as_array().unwrap().len() >= 6);
        assert!(
            by_id(&v, "grid").unwrap()["items"].as_array().unwrap().iter().any(|i| i["id"] == "ghost"),
            "the dashed spot"
        );
        change(&panel, "gallery_choice", json!("18650"));
        change(&panel, "gallery_count", json!(2));
        click(&panel, "gallery_add");
        let rows = content_rows(&panel);
        let added = rows.iter().find(|r| r.0.contains("18650")).unwrap_or_else(|| panic!("{rows:?}"));
        assert_eq!(added.2, 2);
        let v = view(&panel);
        assert!(by_id(&v, "content_name").is_some(), "the new content is open to set up");
        assert!(by_id(&v, "grid").unwrap()["items"].as_array().unwrap().iter().all(|i| i["id"] != "ghost"));

        // A plain bin of a size.
        click(&panel, "add_contents");
        click(&panel, "tile:plain");
        change(&panel, "gallery_w", json!(2));
        click(&panel, "gallery_add");
        assert!(content_rows(&panel).iter().any(|r| r.0.starts_with("2×1 bin")), "{:?}", content_rows(&panel));
    }

    /// Picking a bin in the plan while the gallery is open leaves the gallery for that bin.
    #[test]
    fn picking_a_bin_leaves_the_gallery() {
        let panel = open();
        change(&panel, "left_tabs", json!(2));
        click(&panel, "mix:0");
        click(&panel, "add_contents");
        assert!(by_id(&view(&panel), "tile:plain").is_some());
        select_first_bin(&panel);
        let v = view(&panel);
        assert!(by_id(&v, "tile:plain").is_none() && by_id(&v, "content_name").is_some());
    }

    /// A wall's gallery has wall parts only.
    #[test]
    fn a_wall_gallery_offers_wall_parts() {
        let panel = open();
        change(&panel, "kind", json!("wall"));
        change(&panel, "left_tabs", json!(2));
        click(&panel, "add_contents");
        let v = view(&panel);
        let tiles: Vec<&str> =
            nodes(&v).into_iter().filter_map(|n| n["id"].as_str()).filter(|i| i.starts_with("tile:")).collect();
        assert!(
            tiles.contains(&"tile:hopper")
                && tiles.iter().all(|t| matches!(&t[5..], "tray" | "hopper") || t[5..].starts_with("wall_")),
            "{tiles:?}"
        );
        click(&panel, "tile:wall_hooks");
        click(&panel, "gallery_add");
        assert_eq!(content_rows(&panel).len(), 1);
    }

    /// A state saved by an older Bingrove (no `version`), on its old tab `tab`.
    fn old_state(project: DrawerProject, tab: usize) -> String {
        let mut state = serde_json::to_value(PanelState { project, tab, ..PanelState::default() }).unwrap();
        state.as_object_mut().unwrap().remove("version");
        state.to_string()
    }

    /// A project saved before contents: the bins someone set up become contents, and so do its
    /// plain bins (they were wanted, arranging must keep them). Its tab opens the same part.
    #[test]
    fn an_old_project_gets_its_contents() {
        let mut project = default_project();
        let mut screws = Placement::bin(0, 0, BinSpec { cells: [1, 1], units: 6, ..BinSpec::default() });
        screws.label = Some("Screws".into());
        let plain = Placement::bin(1, 0, BinSpec { cells: [1, 1], units: 6, ..BinSpec::default() });
        project.placements = vec![screws.clone(), Placement { x: 2, ..screws }, plain];
        let panel = DrawerPanel::new("drawer".into(), Some(old_state(project, 1)));
        assert_eq!(panel.state.borrow().tab, STEP_CONTENTS, "Layout opens Contents");
        let rows = content_rows(&panel);
        assert_eq!(rows.iter().map(|r| (r.0.as_str(), r.2)).collect::<Vec<_>>(), [("Screws", 2), ("1×1 bin", 1)]);
        // Output opens Print; a state of this Bingrove keeps its step.
        let panel = DrawerPanel::new("drawer".into(), Some(old_state(default_project(), 2)));
        assert_eq!(panel.state.borrow().tab, STEP_PRINT);
        let now = serde_json::to_string(&PanelState { tab: STEP_PLATE, ..PanelState::default() }).unwrap();
        assert_eq!(DrawerPanel::new("drawer".into(), Some(now)).state.borrow().tab, STEP_PLATE);
    }

    /// A project of `kind` from before contents with `placements`, opened in the Contents step.
    fn old_project(kind: Kind, placements: Vec<Placement>) -> DrawerPanel {
        let mut project = default_project();
        project.options.kind = kind;
        project.placements = placements;
        DrawerPanel::new("drawer".into(), Some(old_state(project, 1)))
    }

    fn plain(x: u32, y: u32, w: u32, d: u32) -> Placement {
        Placement::bin(x, y, BinSpec { cells: [w, d], units: 6, ..BinSpec::default() })
    }

    /// The bins of a plan: (size, how many).
    fn sizes(panel: &DrawerPanel) -> Vec<([u32; 2], usize)> {
        let mut out: Vec<([u32; 2], usize)> = Vec::new();
        for p in placed(panel) {
            match out.iter_mut().find(|(c, _)| *c == p.cells()) {
                Some((_, n)) => *n += 1,
                None => out.push((p.cells(), 1)),
            }
        }
        out.sort();
        out
    }

    /// Davis's repros: an old wall's plain trays, an old surface's plain bin under a dropped
    /// one and an old full drawer's plain 3×1 bins all stay.
    #[test]
    fn old_projects_keep_their_plain_bins() {
        // A wall: three plain trays and a hook holder; arranging again keeps all four.
        let mut hooks = plain(0, 1, 1, 1);
        set_holder(&mut hooks, "wall_hooks");
        let wall = old_project(Kind::Wall, vec![plain(0, 0, 2, 1), plain(2, 0, 2, 1), plain(4, 0, 2, 1), hooks]);
        assert_eq!(placed(&wall).len(), 4);
        click(&wall, "arrange");
        assert_eq!(placed(&wall).len(), 4, "the trays stay: {:?}", sizes(&wall));
        // A surface: the labelled bin dropped onto a plain one; four bins stay four.
        let mut screws = plain(0, 0, 1, 1);
        screws.label = Some("Screws".into());
        let surface = old_project(Kind::Surface, vec![screws, plain(1, 0, 1, 1), plain(2, 0, 1, 1), plain(0, 1, 1, 1)]);
        let first = placed(&surface).into_iter().find(|p| p.label.is_some()).unwrap();
        move_to(&surface, &first, 1, 0);
        assert_eq!(placed(&surface).len(), 4);
        // A full drawer of plain 3×1 bins: arranging again keeps them 3×1, the parts stay.
        let panel = open();
        let [nx, ny] = panel.with_plan(|p| p.grid.cells).unwrap();
        let rows: Vec<Placement> = (0..ny).flat_map(|y| (0..nx / 3).map(move |k| plain(k * 3, y, 3, 1))).collect();
        let drawer = old_project(Kind::Drawer, rows);
        let before = sizes(&drawer);
        click(&drawer, "arrange");
        assert_eq!(sizes(&drawer), before);
    }

    /// An AI's items without names on a wall: once the plan is taken over (any edit), they are
    /// contents, so arranging keeps them.
    #[test]
    fn requested_items_without_names_are_kept() {
        let mut project = default_project();
        project.options.kind = Kind::Wall;
        let bin = |w, d| bingrove_core::model::ItemRequest {
            name: String::new(),
            quantity: 2,
            what: bingrove_core::model::ItemKind::Bin { cells: [w, d], units: None, dividers: [1, 1] },
        };
        project.items = vec![bin(2, 1), bin(1, 1)];
        let state = PanelState { project, ..PanelState::default() };
        let panel = DrawerPanel::new("drawer".into(), Some(serde_json::to_string(&state).unwrap()));
        assert_eq!(placed(&panel).len(), 4);
        change(&panel, "left_tabs", json!(2));
        click(&panel, "arrange");
        assert_eq!(placed(&panel).len(), 4, "{:?}", sizes(&panel));
        assert!(placed(&panel).iter().all(|p| p.content.is_some()));
    }

    /// Another holder for a content with many copies: none is dropped quietly. They are placed
    /// anew, or, when they do not all fit, nothing changes and the panel says how many.
    #[test]
    fn a_holder_for_every_copy_drops_none_quietly() {
        let panel = mixed();
        let (name, _, count) = content_rows(&panel).into_iter().max_by_key(|r| r.2).unwrap();
        send(&panel, Event::TableSelect { id: "contents".into(), row: Some(name.clone()) });
        let item = panel.state.borrow().selected_items[0].clone();
        send(
            &panel,
            Event::Grid { id: "grid".into(), change: GridChange::Action { item, action: "holder_tape".into() } },
        );
        let after: u32 = content_rows(&panel).iter().filter(|r| r.0 == name).map(|r| r.2).sum();
        let message = panel.state.borrow().message.clone();
        match message {
            Some((Level::Warn, text)) => {
                assert!(text.contains(&format!("of the {count} bins")), "{text}");
                assert_eq!(after, count, "nothing changed");
                assert!(placed(&panel).iter().all(|p| p.holder.is_none() || p.content.as_deref() != Some(&name)));
            }
            _ => assert_eq!(after, count, "every copy kept"),
        }
        // With room made first (the biggest content taken out): every copy becomes a tape holder.
        let panel = mixed();
        let (big, ..) = content_rows(&panel).into_iter().max_by_key(|r| r.2).unwrap();
        send(&panel, Event::TableSelect { id: "contents".into(), row: Some(big) });
        change(&panel, "content_count", json!(0));
        let (name, ..) = content_rows(&panel).into_iter().min_by_key(|r| r.2).unwrap();
        send(&panel, Event::TableSelect { id: "contents".into(), row: Some(name.clone()) });
        let count = content_rows(&panel).iter().find(|r| r.0 == name).unwrap().2;
        let item = panel.state.borrow().selected_items[0].clone();
        send(
            &panel,
            Event::Grid { id: "grid".into(), change: GridChange::Action { item, action: "holder_tape".into() } },
        );
        let tapes = placed(&panel).iter().filter(|p| p.content.as_deref() == Some(&name) && p.holder.is_some()).count();
        assert_eq!(tapes as u32, count, "{:?}", panel.state.borrow().message);
    }

    /// One click selects one bin: the editor's Delete takes that one, not every copy.
    #[test]
    fn delete_takes_the_clicked_bin_only() {
        let panel = mixed();
        let (name, _, count) = content_rows(&panel).into_iter().find(|r| r.2 > 2).unwrap();
        let one = placed(&panel).into_iter().find(|p| p.content.as_deref() == Some(&name)).unwrap();
        send(&panel, Event::Grid { id: "grid".into(), change: GridChange::Selected { items: vec![item_id(&one)] } });
        let v = view(&panel);
        let selected = by_id(&v, "grid").unwrap()["selected"].as_array().unwrap().clone();
        assert_eq!(selected, [json!(item_id(&one))]);
        send(&panel, Event::Grid { id: "grid".into(), change: GridChange::Deleted { items: vec![item_id(&one)] } });
        assert_eq!(content_rows(&panel).iter().find(|r| r.0 == name).unwrap().2, count - 1);
    }

    /// Items asked for and a layout made since: "Lay out automatically" lays them out afresh.
    #[test]
    fn requested_items_can_be_laid_out_again() {
        let mut project = default_project();
        project.items = vec![bingrove_core::model::ItemRequest {
            name: "Screws".into(),
            quantity: 2,
            what: bingrove_core::model::ItemKind::Bin { cells: [2, 1], units: None, dividers: [1, 1] },
        }];
        project.placements = vec![plain(0, 0, 1, 1)];
        let state = PanelState { project, tab: STEP_CONTENTS, ..PanelState::default() };
        let panel = DrawerPanel::new("drawer".into(), Some(serde_json::to_string(&state).unwrap()));
        assert!(by_id(&view(&panel), "auto").is_some(), "offered");
        click(&panel, "auto");
        assert_eq!(placed(&panel).iter().filter(|p| p.cells() == [2, 1]).count(), 2, "the items are laid out");
    }

    /// A separated or resized copy is a content of its own, its caption too; a filling bin
    /// resized to an existing content's size joins it.
    #[test]
    fn a_copy_of_its_own_takes_its_caption_along() {
        let panel = mixed();
        let (name, _, _) = content_rows(&panel).into_iter().find(|r| r.2 > 1).unwrap();
        change(&panel, "left_tabs", json!(2));
        send(&panel, Event::TableSelect { id: "contents".into(), row: Some(name.clone()) });
        change(&panel, "content_name", json!("Parts"));
        let copy = placed(&panel).into_iter().find(|p| p.content.as_deref() == Some("Parts")).unwrap();
        let ny = panel.with_plan(|p| p.grid.cells[1]).unwrap();
        let [w, d] = copy.cells();
        // One cell smaller, where it stands.
        let (nw, nd) = if w > 1 { (w - 1, d) } else { (w, d - 1) };
        let change_size = GridChange::Resized {
            item: item_id(&copy),
            x: copy.x as f32,
            y: (ny - copy.y - nd) as f32,
            w: nw as f32,
            h: nd as f32,
        };
        send(&panel, Event::Grid { id: "grid".into(), change: change_size });
        let resized = placed(&panel).into_iter().find(|p| p.cells() == [nw, nd] && p.pinned).unwrap();
        assert_eq!(resized.content.as_deref(), Some("Parts 2"));
        assert_eq!(resized.label.as_deref(), Some("Parts 2"), "the caption follows");
    }

    /// Counting down keeps the content picked, even when a filling bin takes the picked
    /// copy's cell.
    #[test]
    fn counting_down_keeps_the_content_picked() {
        let panel = mixed();
        let (name, _, count) = content_rows(&panel).into_iter().find(|r| r.2 > 1).unwrap();
        // The last copy is the one that goes: pick it.
        let last = placed(&panel).into_iter().filter(|p| p.content.as_deref() == Some(&name)).last().unwrap();
        send(&panel, Event::Grid { id: "grid".into(), change: GridChange::Selected { items: vec![item_id(&last)] } });
        change(&panel, "content_count", json!(count - 1));
        let id = panel.state.borrow().selected_items[0].clone();
        let picked = placed(&panel).into_iter().find(|p| item_id(p) == id).unwrap();
        assert_eq!(picked.content.as_deref(), Some(name.as_str()));
        assert!(by_id(&view(&panel), "content_name").is_some(), "its name and count still show");
    }

    /// In the plate step the bins are shown, not moved.
    #[test]
    fn bins_are_locked_while_the_plate_is_set_up() {
        let panel = mixed();
        change(&panel, "left_tabs", json!(STEP_PLATE));
        let v = view(&panel);
        let items = by_id(&v, "grid").unwrap()["items"].as_array().unwrap().clone();
        assert!(items.iter().all(|i| i["locked"] == true));
    }

    /// Renaming a content or pinning a bin changes no mesh: the preview key stays.
    #[test]
    fn names_and_pins_need_no_new_preview() {
        let panel = mixed();
        let key = || panel.with_plan(|p| crate::preview::key(p, &panel.state.borrow().project.profile)).unwrap();
        let before = key();
        let (name, ..) = content_rows(&panel)[0].clone();
        send(&panel, Event::TableSelect { id: "contents".into(), row: Some(name) });
        change(&panel, "content_name", json!("Something else"));
        assert_eq!(key(), before);
        change(&panel, "sel_units", json!(3));
        assert_ne!(key(), before, "a height is geometry");
    }

    /// In English a new project is named in English.
    #[test]
    fn a_new_project_is_named_in_the_host_s_language() {
        assert_eq!(open().state.borrow().project.drawer.name, "Drawer");
    }

    /// The labels of the plan's margins, by zone.
    fn margin_labels(v: &Value) -> Vec<(String, Option<String>)> {
        by_id(v, "grid").expect("the grid")["zones"]
            .as_array()
            .map(|zones| {
                zones
                    .iter()
                    .filter(|z| z["id"].as_str().unwrap().starts_with("zone_"))
                    .map(|z| (z["id"].as_str().unwrap().to_owned(), z["label"].as_str().map(str::to_owned)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// An empty wall or surface is 0 % used, not "-0 %" (the sum of no f64 at all is −0).
    #[test]
    fn nothing_used_is_no_negative_zero() {
        let panel = open();
        for kind in ["wall", "surface"] {
            change(&panel, "kind", json!(kind));
            panel.state.borrow_mut().project.placements.clear();
            panel.replan();
            let v = view(&panel).to_string();
            assert!(v.contains("· 0 % used"), "{kind}: how much is used is missing");
            assert!(!v.contains("-0 %"), "{kind}: minus zero percent");
        }
    }

    /// The numbers on the margins stand in strips the bins are drawn over: a strip without
    /// width has none, a narrow one only what it can hold.
    #[test]
    fn margins_are_labelled_where_the_number_fits() {
        let panel = open();
        let label = |v: &Value, id: &str| margin_labels(v).into_iter().find(|(z, _)| z == id).and_then(|(_, l)| l);
        let v = view(&panel);
        // 250 × 305 mm: 19.5 mm left and right, 5 mm in front and behind.
        assert_eq!(label(&v, "zone_L").as_deref(), Some("19.5"), "the sides have no room for the unit");
        assert_eq!(label(&v, "zone_R").as_deref(), Some("19.5"));
        assert_eq!(label(&v, "zone_V").as_deref(), Some("5.0 mm"));
        // 226 mm wide leaves 7.5 mm a side: too narrow to write in.
        change(&panel, "width", json!(226.0));
        assert_eq!(label(&view(&panel), "zone_L"), None);
        for kind in ["wall", "surface"] {
            change(&panel, "kind", json!(kind));
            assert_eq!(margin_labels(&view(&panel)), [], "{kind}: it has no margins");
        }
    }

    /// An English Meshgrove gets English part names, in the table and as files.
    #[test]
    fn parts_are_named_in_the_host_s_language() {
        let v = view(&open()).to_string();
        assert!(v.contains("edgebin_") && !v.contains("randbin_"), "the parts table");
    }
}
