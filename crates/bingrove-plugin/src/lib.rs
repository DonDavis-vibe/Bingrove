//! Bingrove as a Meshgrove plugin.
//!
//! - Tools for the AI: `options` (what there is), `plan` (a drawer planned, no geometry, fast)
//!   and `generate` (everything written and handed over as a bundle with print lists).
//! - Panel "drawer": the drawer's form, the plan as a grid, the parts list and a 3D preview;
//!   "Generieren + Druckliste" runs the export as a job and puts the files into the library.
//! - Opens `*.gridfinity.json` project files in the panel.

mod gallery;
mod lang;
mod panel;
mod preview;

use bingrove_core::export::{self, ExportOptions, FileKind, PROJECT_FORMAT, ProjectFile};
use bingrove_core::grid::PlanError;
use bingrove_core::model::{
    Align, Cover, DrawerProject, DrawerSpec, EdgeMode, ItemKind, Kind, Mount, PlateFloor, PlateOptions, PlateStyle,
};
use bingrove_core::plan::Plan;
use bingrove_core::presets::Preset;
use bingrove_core::profile::Profile;
use meshgrove_plugin_api::guest::{self, Guest, PluginError, ToolOutput};
use meshgrove_plugin_api::ui::Effect;
use meshgrove_plugin_api::{
    Bundle, BundleFile, BundleItem, BundleList, FileType, ListKind, Manifest, PanelDef, Permission, ToolDef,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::lang::{tf, tr};

pub(crate) struct Bingrove;

/// What goes on the print lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ListMode {
    /// One list "<name> – Teile": every STL with its quantity.
    Parts,
    /// One list "<name> – Print beds" ("Druckbetten" in German): the 3MF of every bed.
    Beds,
    /// Both lists.
    #[default]
    Both,
}

/// The arguments of `plan` and `generate`: a project, a few fields flattened for the AI.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct DrawerArgs {
    pub name: String,
    pub width: f64,
    pub depth: f64,
    pub height: f64,
    /// Fill a known drawer instead of giving sizes: "250x305" or "435x330".
    pub preset: Option<String>,
    pub items: Vec<bingrove_core::model::ItemRequest>,
    pub placements: Vec<bingrove_core::model::Placement>,
    /// How many bins the drawer should have; the evenest mix of sizes that fits is laid out.
    pub bins: Option<u32>,
    /// `drawer` (default) or `surface`: a plate that is the grid itself, bins only where put.
    pub kind: Option<Kind>,
    /// Fewer cells than the size holds (a surface: its size in cells).
    pub cells: Option<[u32; 2]>,
    /// `exact` (default for drawers) or `partial`: cells may stay free.
    pub cover: Option<Cover>,
    pub edge_threshold: Option<f64>,
    pub edge_mode: Option<EdgeMode>,
    pub align: Option<[Align; 2]>,
    pub magnets: bool,
    /// The plate's floor: `open`, `solid` or `magnets` (overrides `magnets`).
    pub floor: Option<PlateFloor>,
    /// Screws and connectors; both need a floor.
    pub mount: Option<Mount>,
    /// The floor's style: `skeleton` (default) or `full`.
    pub style: Option<PlateStyle>,
    /// Magnet pockets in the underside of the plate (needs a floor).
    pub magnets_below: bool,
    /// A wall plate's hooks (default on).
    pub hooks: Option<bool>,
    pub printer: Option<String>,
    pub lists: ListMode,
}

/// The plan of `project`, its parts named in the current language ([`lang::set`]).
pub(crate) fn plan(project: &DrawerProject) -> Result<Plan, PlanError> {
    bingrove_core::plan::plan_in(project, lang::english())
}

impl DrawerArgs {
    pub(crate) fn project(&self) -> Result<DrawerProject, PluginError> {
        lang::set(&crate::host_info().language);
        let mut project = DrawerProject::default();
        if let Some(preset) = &self.preset {
            let p = Preset::get(preset)
                .ok_or_else(|| PluginError::Invalid(format!("no preset {preset:?}; options lists them")))?;
            project.drawer.width = p.plate.drawer[0];
            project.drawer.depth = p.plate.drawer[1];
            project.drawer.name = p.name.clone();
            project.placements = p.placements.clone();
        }
        if self.width > 0.0 {
            project.drawer.width = self.width;
        }
        if self.depth > 0.0 {
            project.drawer.depth = self.depth;
        }
        project.drawer.height = self.height;
        if !self.name.trim().is_empty() {
            project.drawer.name = self.name.trim().to_string();
        }
        if !(42.0..=1500.0).contains(&project.drawer.width) || !(42.0..=1500.0).contains(&project.drawer.depth) {
            return Err(PluginError::Invalid("width and depth must be between 42 and 1500 mm".into()));
        }
        if self.items.len() > 100 || self.placements.len() > 300 {
            return Err(PluginError::Invalid("at most 100 items and 300 placements".into()));
        }
        if !self.placements.is_empty() {
            project.placements = self.placements.clone();
        }
        project.items = self.items.clone();
        // The sets carry German titles, engraved on the holder: in English take them translated.
        for item in project.items.iter_mut().filter(|_| lang::english()) {
            if let ItemKind::Holder { holder, set, .. } = &mut item.what
                && let Some(found) = set.as_deref().and_then(|id| bingrove_core::catalog::set(id, true))
            {
                *holder = Some(found.holder);
                *set = None;
            }
        }
        project.options = PlateOptions {
            kind: self.kind.unwrap_or_default(),
            cells: self.cells,
            cover: self.cover.unwrap_or_default(),
            edge_threshold: self.edge_threshold.unwrap_or(10.0),
            edge_mode: self.edge_mode.unwrap_or_default(),
            align: self.align.unwrap_or_default(),
            floor: self.floor.unwrap_or(if self.magnets { PlateFloor::Magnets } else { PlateFloor::Open }),
            mount: self.mount.unwrap_or_default(),
            style: self.style.unwrap_or_default(),
            magnets_below: self.magnets_below,
            hooks: self.hooks.unwrap_or(true),
            ..PlateOptions::default()
        };
        project.bed = bed_of(self.printer.as_deref());
        if let Some(bins) = self.bins.filter(|b| *b > 0)
            && project.placements.is_empty()
            && project.items.is_empty()
        {
            let d = &project.drawer;
            let (grid, _) =
                bingrove_core::grid::Grid::new([d.width, d.depth], &project.options, &project.profile.magnet)
                    .map_err(|e| PluginError::Invalid(e.to_string()))?;
            let (h, _) = bingrove_core::solver::heights(d.height, &grid);
            let mix = bingrove_core::suggest::suggest(grid.cells, bins, 1).into_iter().next().ok_or_else(|| {
                PluginError::Invalid(format!(
                    "no even way to make {bins} bins out of a {} x {} grid; try a number nearby",
                    grid.cells[0], grid.cells[1]
                ))
            })?;
            project.placements = bingrove_core::suggest::place(grid.cells, &mix, h).unwrap_or_default();
        }
        Ok(project)
    }
}

/// The printer bed, from Meshgrove's printers: the named one, else the main one, else the default.
pub(crate) fn bed_of(printer: Option<&str>) -> bingrove_core::model::BedSpec {
    let info = crate::host_info();
    let chosen = match printer {
        Some(name) => info.printers.iter().find(|p| p.name.eq_ignore_ascii_case(name)),
        None => info.printers.first(),
    };
    match chosen {
        Some(p) => bingrove_core::model::BedSpec {
            name: p.name.clone(),
            x: f64::from(p.bed[0]),
            y: f64::from(p.bed[1]),
            z: f64::from(p.bed[2]),
            ..Default::default()
        },
        None => Default::default(),
    }
}

/// What the AI gets back from `plan`.
pub(crate) fn plan_result(plan: &Plan) -> Value {
    json!({
        "summary": format!(
            "{}: {} x {} cells, {} parts ({} pieces), {:.0}% of the plate usable",
            plan.name, plan.grid.cells[0], plan.grid.cells[1], plan.parts.len(), plan.part_count(), plan.usable_area()
        ),
        "text": bingrove_core::text::ascii_plan(plan),
        "grid": plan.grid,
        "split": plan.split,
        "heights": plan.heights,
        "placements": plan.placements.iter().map(|p| &p.placement).collect::<Vec<_>>(),
        "parts": plan.parts,
        "warnings": plan.warnings,
        "repairs": plan.repairs,
    })
}

/// Runs the export into `out` (below `/out`) and describes it as a bundle for the library,
/// into the folder `target` the user chose (a panel's token) or the import library.
pub(crate) fn generate(
    project: &DrawerProject,
    lists: ListMode,
    out: &std::path::Path,
    target: Option<&str>,
) -> Result<(Plan, export::ExportReport, Bundle, Value), PluginError> {
    // Files, folders and lists are named in Meshgrove's language.
    lang::set(&crate::host_info().language);
    let plan = plan(project).map_err(|e| PluginError::Invalid(e.to_string()))?;
    let opts = ExportOptions { assembly: false, english: lang::english(), ..ExportOptions::default() };
    let report = export::export(&plan, project, out, opts, &|done, total, what| {
        guest::host::progress(done as f32 / total.max(1) as f32, what);
    })
    .map_err(|e| PluginError::Failed(e.to_string()))?;
    let bundle = bundle(&plan, &report, lists, target);
    let result = json!({
        "summary": bundle.summary,
        "files": report.files,
        "beds": report.beds,
        "warnings": plan.warnings,
        "text": bingrove_core::text::ascii_plan(&plan),
    });
    Ok((plan, report, bundle, result))
}

/// Where a bundle goes: below the folder the user chose (`target`, a token from Meshgrove's
/// chooser) in a folder of its own named `name`, or `Gridfinity/<name>` in the import library.
fn place(bundle: &mut Bundle, name: &str, target: Option<&str>) {
    match target {
        Some(token) => {
            bundle.target = Some(token.to_owned());
            bundle.folder = Some(name.to_owned());
        }
        None => bundle.folder = Some(format!("Gridfinity/{name}")),
    }
}

pub(crate) fn bundle(plan: &Plan, report: &export::ExportReport, lists: ListMode, target: Option<&str>) -> Bundle {
    lang::set(&crate::host_info().language);
    let name = &plan.name;
    let mut out = Bundle {
        title: format!("Gridfinity {name}"),
        summary: Some(tf!(
            "{} Teile ({} Stück) und {} Druckbetten für eine {:.0} × {:.0} mm große Fläche",
            "{} parts ({} pieces) and {} print beds for a {:.0} × {:.0} mm space",
            plan.parts.len(),
            plan.part_count(),
            report.beds,
            plan.grid.plate[0] + 1.0,
            plan.grid.plate[1] + 1.0
        )),
        tags: vec!["Gridfinity".into(), "Bingrove".into()],
        ..Bundle::default()
    };
    place(&mut out, name, target);
    for f in &report.files {
        let note = match f.kind {
            FileKind::Part => plan
                .parts
                .iter()
                .find(|p| p.name == f.path)
                .map(|p| format!("{} ×, {:.1} × {:.1} × {:.1} mm", p.quantity, p.size[0], p.size[1], p.size[2])),
            FileKind::Inlay => Some(tf!(
                "Schrift zu {}: im Slicer als Teil desselben Objekts laden und in einer zweiten Farbe drucken \
                 (in den Druckbetten schon so angelegt)",
                "Text of {}: load it in the slicer as a part of the same object and print it in a second colour \
                 (the print beds have it so already)",
                bingrove_core::names::inlaid(&f.path)
            )),
            FileKind::Bed => Some(tr("Druckbett, Teile fertig angeordnet", "Print bed, parts laid out").into()),
            FileKind::Assembly => Some(tr("Zusammenbau zum Anschauen", "The assembly, to look at").into()),
            FileKind::Project => Some(
                tr(
                    "Bingrove-Projekt, in Meshgrove mit Bingrove öffnen",
                    "Bingrove project, open it with Bingrove in Meshgrove",
                )
                .into(),
            ),
        };
        let tags = match f.kind {
            FileKind::Bed => vec![tr("Druckbett", "Print bed").into()],
            _ => vec![],
        };
        out.files.push(BundleFile { path: f.path.clone(), tags, note, ..BundleFile::default() });
    }
    let items = |kind: FileKind| -> Vec<BundleItem> {
        report
            .files
            .iter()
            .filter(|f| f.kind == kind)
            .map(|f| BundleItem { path: f.path.clone(), quantity: f.quantity.max(1) })
            .collect()
    };
    if lists != ListMode::Beds {
        out.lists.push(BundleList {
            name: format!("{name} – {}", tr("Teile", "Parts")),
            kind: ListKind::Print,
            items: items(FileKind::Part),
        });
    }
    if lists != ListMode::Parts && report.beds > 0 {
        out.lists.push(BundleList {
            name: format!("{name} – {}", tr("Druckbetten", "Print beds")),
            kind: ListKind::Print,
            items: items(FileKind::Bed),
        });
    }
    out
}

fn drawer_schema(with_lists: bool) -> Value {
    let mut props = json!({
        "name": {"type": "string", "description": "name of the drawer, used for folder and list names"},
        "width": {"type": "number", "description": "inner width of the drawer in mm (x, left to right)"},
        "depth": {"type": "number", "description": "inner depth in mm (y, front to back)"},
        "height": {"type": "number", "description": "inner height in mm; 0 if unknown (bins then get 6 units)"},
        "preset": {"type": "string", "description": "a known drawer instead of sizes: see options"},
        "kind": {"type": "string", "enum": ["drawer", "surface", "wall"], "description": "drawer (default): an insert filling the drawer's inner size; surface: a plate that is the grid itself (cells x 42 mm, no margins) on a bench, desk or shelf of width x depth, cells stay free unless used; wall: a plate on a wall (depth = the wall's height, height = how far parts may reach out), parts hang on hooks in every cell (wall bins, hoppers, the wall_* holders and sets)"},
        "hooks": {"type": "boolean", "description": "wall only: a hook in every cell that wall parts hang on (default true); false: parts hold by magnets alone and any bin fits"},
        "cells": {"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2, "description": "grid cells [x, y]; for a drawer fewer than fit; for a surface or wall leave it out to get as many as width x depth hold (more than that is taken as asked and warned about: the plate then sticks out)"},
        "cover": {"type": "string", "enum": ["exact", "partial"], "description": "exact (default): bins cover every cell, gaps are filled; partial: cells may stay free (the plate shows). A surface is always partial"},
        "bins": {"type": "integer", "description": "how many compartments (bins) the drawer should have, when nothing else is asked for: the evenest mix of bin sizes that tiles the grid is laid out, tall at the back"},
        "items": {"type": "array", "description": "what should go in; the solver places them (tall at the back) and fills the rest with bins", "items": {
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "quantity": {"type": "integer", "default": 1},
                "kind": {"type": "string", "enum": ["object", "bin", "tape", "holder"], "description": "object: size [x, y, z] mm of a thing to hold; bin: cells [w, d] and optional units (7 mm each); tape: od (roll diameter), stacks [nx, ny], height (rolls per stack); holder: a holder from options.holders (holes for batteries/pens, bits, troughs for lying things) with count"},
                "holder": {"type": "object", "description": "for kind holder: {kind: holes, item: {item: aa|aaa|c|d|cell18650|cell21700|custom, d, h}, shape: round|hex|square, depth, pitch, count: [nx, ny]} or {kind: bits} or {kind: troughs, diameter, length, handle, count} or {kind: tape, od, stacks, height} or {kind: slots, width, depth, pitch, count} or {kind: row, rows: [[{d, label}, ...], ...], stepped, shape, title, pegs: quarter|three_eighths|half (square pegs for sockets)} (sizes engraved) or {kind: cradles, slots: [{width, length, label}, ...], angle, stepped, title} (sloped beds for lying tools) or {kind: vslots, slots: [{width, depth, label}, ...], closed_end, ramp, title} (V-slots for pliers, wrenches) or {kind: rings, d, height, count: [nx, ny], label} (bottles, cans, spools); a row may have tilt (degrees, holes leaning back); for a wall: {kind: wall_holes, d, depth, shape, count: [across, rows], tilt (top away from the wall), through (open below), title} or {kind: wall_cradles, slots: [{d, depth, label}, ...], angle (top towards the wall), stepped, title} (bars leaning in sockets) or {kind: wall_vslots, slots: [{width, depth, label}, ...], length, closed_front, title} (pliers jaws down) or {kind: wall_hooks, arms, gap (between arms; 0 spreads them), reach, tip, arm_w, thick, saddle (one wide arm, for cables), title} or {kind: wall_quivers, tubes: [{d, depth, label}, ...], wall, open_bottom, title} (thin tubes for long things); see options.holders for presets"},
                "set": {"type": "string", "description": "for kind holder instead of holder: a set of sizes from options.sets, e.g. sockets_1_4_mm, drills, hex_keys"},
                "count": {"type": "integer", "description": "for kind holder: how many things it must hold; the footprint follows"},
                "size": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3},
                "clearance": {"type": "number", "default": 2},
                "cells": {"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2},
                "units": {"type": "integer"},
                "dividers": {"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2},
                "od": {"type": "number"}, "stacks": {"type": "array", "items": {"type": "integer"}}, "height": {"type": "integer"}
            },
            "required": ["kind"]
        }},
        "placements": {"type": "array", "description": "an exact layout instead of items: bins by cell (x from left, y from front, cell 0 0 front left) with cells [w, d], units, dividers [dx, dy], label_tab + label_side (back|front|left|right), scoop (percent) + scoop_sides, open_front, hopper (on a wall: a storage bin with a low front and sides sloping up towards the wall), finger_cutouts (notches in the divider walls), window {width, angle} in the front wall, label_text (engraved on the label shelf, else on the front), lid (a push-on lid is printed too), lid_label (lid text, inlaid as a second body for a second colour; default label_text); anything that overlaps is moved, gaps are filled", "items": {
            "type": "object",
            "properties": {
                "x": {"type": "integer"}, "y": {"type": "integer"},
                "cells": {"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2},
                "units": {"type": "integer"},
                "dividers": {"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2},
                "label_tab": {"type": "boolean"}, "scoop": {"type": "integer", "description": "finger scoop in percent, 0 none"},
                "label": {"type": "string", "description": "what goes in"},
                "cutouts": {"type": "array", "description": "pockets for particular things, cut into a solid insert; see options.cutouts", "items": {"type": "object"}}
            },
            "required": ["x", "y", "cells", "units"]
        }},
        "edge_threshold": {"type": "number", "description": "margins at least this wide (mm) become edge zones that bins reach into; default 10"},
        "edge_mode": {"type": "string", "enum": ["to_floor", "resting", "none"], "description": "to_floor (default): edge bins reach the drawer floor, no supports; resting: they rest on the solid plate margin (needs supports); none: no edge bins at all, the margins stay solid plate and every bin is 42 n"},
        "align": {"type": "array", "items": {"type": "string", "enum": ["start", "center", "end"]}, "minItems": 2, "maxItems": 2, "description": "where the grid sits along x and y when the leftover is split: center (default), start (left/front wall), end"},
        "magnets": {"type": "boolean", "description": "plate with a floor and magnet holes under every cell corner"},
        "floor": {"type": "string", "enum": ["open", "solid", "magnets"], "description": "the plate: an open frame (default), a solid floor, or a floor with magnet holes; screws and connectors need a floor"},
        "mount": {"type": "object", "properties": {"screws": {"type": "boolean"}, "connectors": {"type": "boolean"}, "skadis": {"type": "boolean"}}, "description": "screws: countersunk M4 holes at the outer corner pads of every piece (on a wall in the middle of the corner cells), to fasten the plate; connectors: dovetail tabs between the pieces (one piece is laid onto the other's tab); skadis (wall only): pockets in the top edge and printed hooks that hang the plate on an IKEA Skadis board"},
        "style": {"type": "string", "enum": ["skeleton", "full"], "description": "the floor: skeleton (default, a cross cut out of every cell, light) or full (stiffer)"},
        "magnets_below": {"type": "boolean", "description": "magnet pockets in the underside of the plate, for steel surfaces; needs a floor"},
        "printer": {"type": "string", "description": "one of the user's printers (its bed splits the plate); default the main one"}
    });
    if with_lists {
        props["lists"] = json!({"type": "string", "enum": ["parts", "beds", "both"], "description": "print lists to make: parts (STL with quantities), beds (3MF per bed) or both (default)"});
    }
    json!({"type": "object", "properties": props})
}

impl Guest for Bingrove {
    type Panel = panel::DrawerPanel;

    fn manifest() -> String {
        guest::json(&Manifest {
            id: "bingrove".into(),
            name: "Bingrove".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            // Built with API 0.3 for the folder chooser, which is used only where the host has
            // it (`host_picks_folders`): the plugin still runs on Meshgrove 0.9 and 0.10.
            api: MANIFEST_API.into(),
            description: "Gridfinity drawer inserts that use the whole drawer: baseplate, bins and edge bins planned from the drawer's size, generated as STL and 3MF, put on print lists.".into(),
            authors: vec!["Davis (German Redneck Engineering)".into()],
            homepage: Some("https://github.com/DonDavis-vibe/Bingrove".into()),
            permissions: vec![Permission::AiTools, Permission::Bundles, Permission::LibraryRead],
            panels: vec![PanelDef { id: "drawer".into(), title: "Bingrove".into() }],
            file_types: vec![FileType {
                pattern: "*.gridfinity.json".into(),
                description: "A Bingrove drawer".into(),
                ..FileType::default()
            }],
            memory_mb: Some(2048),
            ..Manifest::default()
        })
    }

    fn list_tools() -> String {
        guest::json(&[
            ToolDef {
                name: "options".into(),
                description: "What Bingrove knows: drawer presets, the user's printers, profiles, defaults and the item kinds plan and generate accept. Call it first.".into(),
                input_schema: json!({"type": "object", "properties": {}}),
                bundles: false,
            },
            ToolDef {
                name: "plan".into(),
                description: "Plans a Gridfinity insert for a drawer without making files: grid and margins, which margins become edge zones, the plate pieces for the printer, the bins (placed from items or checked from placements), the parts list and warnings, plus a text plan to show the user. Fast; iterate here, then call generate.".into(),
                input_schema: drawer_schema(false),
                bundles: false,
            },
            ToolDef {
                name: "generate".into(),
                description: "Makes the planned insert: one STL per part, a 3MF per print bed and a project file, and hands them to Meshgrove as a bundle (folder Gridfinity/<name>, print lists). Takes the same arguments as plan.".into(),
                input_schema: drawer_schema(true),
                bundles: true,
            },
        ])
    }

    fn call_tool(name: String, args: String) -> Result<ToolOutput, PluginError> {
        match name.as_str() {
            "options" => {
                let info = crate::host_info();
                let presets: Vec<Value> = Preset::all()
                    .iter()
                    .map(|p| json!({"name": p.name, "description": p.description, "drawer": p.plate.drawer, "cells": p.plate.cells()}))
                    .collect();
                Ok(guest::tool_output(
                    &json!({
                        "presets": presets,
                        "printers": info.printers,
                        "profiles": Profile::builtin().iter().map(|p| &p.name).collect::<Vec<_>>(),
                        "defaults": PlateOptions::default(),
                        "grid_mm": bingrove_core::spec::GRID,
                        "unit_mm": bingrove_core::spec::UNIT,
                        "item_kinds": ["object: size [x, y, z] mm", "bin: cells [w, d], units", "tape: od, stacks [nx, ny], height", "holder: holder {kind: holes|bits|troughs|tape|slots|row|cradles|vslots|rings|wall_holes|wall_cradles|wall_vslots|wall_hooks|wall_quivers, ...} or set (from sets) and count"],
                        "kinds": {"drawer": "an insert filling a drawer's inner size", "surface": "a bench or desk plate that is the grid itself", "wall": "a plate on a wall; parts hang on hooks, wall holders and wall_* sets belong there, bins become open wall bins"},
                        "holders": bingrove_core::catalog::catalog(),
                        "sets": bingrove_core::catalog::sets(),
                        "cutouts": ["box: at [x, y], size [w, d], depth", "cylinder: at [x, y], d, depth", "polygon: points [[x, y], ...], clearance, depth (mm from the bin's front-left corner)"],
                        "limits": {"drawer_mm": [42, 1500], "items": 100, "placements": 300},
                    }),
                    None,
                ))
            }
            "plan" => {
                let args: DrawerArgs = guest::parse(&args)?;
                let project = args.project()?;
                let plan = plan(&project).map_err(|e| PluginError::Invalid(e.to_string()))?;
                Ok(guest::tool_output(&plan_result(&plan), None))
            }
            "generate" => {
                let args: DrawerArgs = guest::parse(&args)?;
                let project = args.project()?;
                // A tool's bundle has no folder chosen by the user: it goes to the import library.
                let (_, _, bundle, result) = generate(&project, args.lists, std::path::Path::new("/out"), None)?;
                Ok(guest::tool_output(&result, Some(&bundle)))
            }
            _ => Err(PluginError::Invalid(format!("no tool {name:?}"))),
        }
    }

    fn run_job(kind: String, params: String) -> Result<String, PluginError> {
        match kind.as_str() {
            "generate" => {
                #[derive(Deserialize)]
                struct Params {
                    project: DrawerProject,
                    #[serde(default)]
                    lists: ListMode,
                    /// Everything as one ZIP to save anywhere, instead of into the library.
                    #[serde(default)]
                    zip: bool,
                    #[serde(default)]
                    target: Option<String>,
                }
                let p: Params = guest::parse(&params)?;
                if !p.zip {
                    let (_, _, bundle, result) =
                        generate(&p.project, p.lists, std::path::Path::new("/out"), p.target.as_deref())?;
                    return Ok(guest::json(&json!({"bundle": bundle, "result": result})));
                }
                // Into a folder of its own, emptied first, so nothing of an earlier run comes along.
                let dir = std::path::Path::new("/out/zip");
                let _ = std::fs::remove_dir_all(dir);
                let (plan, report, _, result) = generate(&p.project, p.lists, dir, None)?;
                let slug = export::slug(&plan.name);
                let bytes = export::zip(dir, &plan, &report, &slug, lang::english())
                    .map_err(|e| PluginError::Failed(e.to_string()))?;
                let path = format!("/out/{slug}.zip");
                std::fs::write(&path, bytes)?;
                Ok(guest::json(&json!({"zip": path, "name": format!("{slug}.zip"), "result": result})))
            }
            "calibration" => {
                #[derive(Deserialize)]
                struct Params {
                    #[serde(default)]
                    profile: Profile,
                    #[serde(default)]
                    name: String,
                    #[serde(default)]
                    target: Option<String>,
                }
                let p: Params = guest::parse(&params)?;
                let (bundle, result) = calibration(&p.profile, &p.name, p.target.as_deref())?;
                Ok(guest::json(&json!({"bundle": bundle, "result": result})))
            }
            "preview" => {
                #[derive(Deserialize)]
                struct Params {
                    project: DrawerProject,
                    key: String,
                }
                let p: Params = guest::parse(&params)?;
                let parts = preview::compute(&p.project, &p.key)?;
                Ok(guest::json(&json!({"key": p.key, "parts": parts})))
            }
            _ => Err(PluginError::Invalid(format!("no job {kind:?}"))),
        }
    }

    fn open_file(name: String, bytes: Vec<u8>) -> Result<String, PluginError> {
        let file: ProjectFile = serde_json::from_slice(&bytes)?;
        if file.format != PROJECT_FORMAT {
            return Err(PluginError::Invalid(format!("{name} is not a Bingrove project")));
        }
        let state = panel::PanelState::from_project(file.project);
        Ok(guest::effects(&[Effect::OpenPanel { panel: "drawer".into(), state: Some(guest::json(&state)) }]))
    }
}

/// Writes the calibration pieces below `/out` and describes them as a bundle, in a folder
/// "Calibration" ("Kalibrierung" in German).
pub(crate) fn calibration(profile: &Profile, name: &str, target: Option<&str>) -> Result<(Bundle, Value), PluginError> {
    use bingrove_core::geom::calibration;
    lang::set(&crate::host_info().language);
    let dir = std::path::Path::new("/out");
    let parts = calibration::parts(profile);
    let mut files = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let name = if lang::english() { calibration::english_name(&part.name) } else { part.name.clone() };
        guest::host::progress(i as f32 / parts.len() as f32, &name);
        let mesh = part.mesh().map_err(|e| PluginError::Failed(e.to_string()))?;
        export::save_stl(dir, &name, &mesh).map_err(|e| PluginError::Failed(e.to_string()))?;
        files.push(name);
    }
    let word = tr("Kalibrierung", "Calibration");
    let list = if name.trim().is_empty() { format!("Bingrove {word}") } else { format!("{name} – {word}") };
    let mut bundle = Bundle {
        title: format!("Bingrove {word}"),
        summary: Some(tf!(
            "Magnetloch-Leiter {:.1}–{:.1} mm und Passungstest mit {} Bins",
            "Magnet hole ladder {:.1}–{:.1} mm and a fit test with {} bins",
            profile.magnet.d - 0.3,
            profile.magnet.d + 0.3,
            calibration::FIT_GAPS.len()
        )),
        files: files.iter().map(|f| BundleFile { path: f.clone(), ..BundleFile::default() }).collect(),
        tags: vec!["Gridfinity".into(), "Bingrove".into(), word.into()],
        lists: vec![BundleList {
            name: list,
            kind: ListKind::Print,
            items: files.iter().map(|f| BundleItem { path: f.clone(), quantity: 1 }).collect(),
        }],
        ..Bundle::default()
    };
    place(&mut bundle, word, target);
    let result = json!({"files": files, "profile": profile});
    Ok((bundle, result))
}

/// The plugin API the manifest names: what Bingrove needs everywhere. Newer things are used
/// only where the host speaks them.
const MANIFEST_API: &str = "0.2.0";

/// What Meshgrove tells about itself (language, printers, API). The native tests have no
/// Meshgrove: they get an English host speaking API 0.3, without printers.
pub(crate) fn host_info() -> meshgrove_plugin_api::manifest::HostInfo {
    #[cfg(test)]
    {
        meshgrove_plugin_api::manifest::HostInfo { language: "en".into(), api: "0.3.0".into(), ..Default::default() }
    }
    #[cfg(not(test))]
    {
        guest::info()
    }
}

/// Whether Meshgrove lets the panel choose a library folder (`pick_folder`, API 0.3, Meshgrove
/// 0.12) and puts bundles with a `target` there; older ones would skip the effect and drop the
/// files into the import library.
pub(crate) fn host_picks_folders() -> bool {
    api_picks_folders(&crate::host_info().api)
}

/// Whether a host speaking plugin API `api` ("0.3.0") has the folder chooser.
fn api_picks_folders(api: &str) -> bool {
    let mut parts = api.split('.').map(|p| p.trim().parse::<u32>().unwrap_or(0));
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    major > 0 || minor >= 3
}

/// A fresh drawer for the panel.
pub(crate) fn default_project() -> DrawerProject {
    lang::set(&crate::host_info().language);
    DrawerProject {
        drawer: DrawerSpec { name: tr("Schublade", "Drawer").into(), width: 250.0, depth: 305.0, height: 100.0 },
        bed: bed_of(None),
        ..DrawerProject::default()
    }
}

meshgrove_plugin_api::export_plugin!(Bingrove);

#[cfg(test)]
mod tests {
    use meshgrove_plugin_api::guest::Guest;

    /// A set has a German title, engraved on the holder: an English Meshgrove (the tests' host)
    /// gets it in English, from the AI's tools and from the panel's gallery.
    #[test]
    fn sets_carry_english_titles() {
        let args: super::DrawerArgs = serde_json::from_value(serde_json::json!({
            "name": "Tools", "width": 435.0, "depth": 330.0, "height": 100.0,
            "items": [{"name": "Pliers", "kind": "holder", "set": "pliers"}],
        }))
        .unwrap();
        let plan = super::plan(&args.project().unwrap()).unwrap();
        let names: Vec<&str> = plan.parts.iter().map(|p| p.name.as_str()).collect();
        assert!(names.iter().any(|n| n.starts_with("holder_vslots_Pliers_")), "{names:?}");
        let mut pens = crate::gallery::template("wall_quivers", "set:wall_quiver_pens", [1, 1], 6, "x").holder.unwrap();
        assert_eq!(pens.title_mut().unwrap().as_deref(), Some("Pens"));
    }

    /// Meshgrove refuses a plugin whose tools break its limits (a schema over 8 KiB, for one),
    /// so every description added to the schemas has to fit.
    #[test]
    fn the_tools_fit_meshgrove_s_limits() {
        let tools: Vec<meshgrove_plugin_api::ToolDef> = serde_json::from_str(&super::Bingrove::list_tools()).unwrap();
        for t in &tools {
            println!("{}: {} bytes", t.name, t.input_schema.to_string().len());
        }
        meshgrove_plugin_api::manifest::check_tools("bingrove", &tools).unwrap();
    }

    /// The manifest names API 0.2, so Meshgrove 0.9 and 0.10 still load the plugin; the folder
    /// chooser of 0.3 is used only where the host has it.
    #[test]
    fn the_manifest_asks_for_api_0_2() {
        let manifest: meshgrove_plugin_api::Manifest = serde_json::from_str(&super::Bingrove::manifest()).unwrap();
        assert_eq!(manifest.api, "0.2.0");
    }

    #[test]
    fn only_meshgrove_0_12_and_newer_choose_folders() {
        for (api, picks) in
            [("0.1.0", false), ("0.2.0", false), ("0.3.0", true), ("0.4.1", true), ("1.0.0", true), ("", false)]
        {
            assert_eq!(super::api_picks_folders(api), picks, "{api:?}");
        }
    }

    /// A bundle goes below the folder the user chose, in a folder of its own, or into
    /// Gridfinity/<name> in the import library.
    #[test]
    fn a_bundle_goes_where_the_user_chose() {
        let mut b = meshgrove_plugin_api::Bundle::default();
        super::place(&mut b, "Werkbank", None);
        assert_eq!((b.target.as_deref(), b.folder.as_deref()), (None, Some("Gridfinity/Werkbank")));
        super::place(&mut b, "Werkbank", Some("3f9a0c11d2e4b567"));
        assert_eq!((b.target.as_deref(), b.folder.as_deref()), (Some("3f9a0c11d2e4b567"), Some("Werkbank")));
    }
}
