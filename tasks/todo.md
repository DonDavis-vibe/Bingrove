# Bingrove panel overhaul: build plan

Agreed on the Review Desk on 2026-11-27 (rounds `bingrove-concepts` and `bingrove-mix`): the
"mix" concept, with four steps **Space → Plate → Contents → Print**, a contents list as step 3,
and "click a bin, its settings appear". All eight tidy-up rules apply. Mockups:
`.review/bingrove-mix/mockups/m*.html`.

## Phase 0: Meshgrove draws forms tidily ✔ (Meshgrove PR, host only)

No new plugin API: every plugin gets it, old Bingrove and Texgrove included.

- [ ] All forms in one panel part share one label column, the widest label among them. Today
      each form measures its own labels (`plugin_view.rs` `form`/`form_grid`).
- [ ] A form's value column has one field width, `min(room, 240 px)`. Text inputs, number
      inputs, dropdowns and segmented choices all fill it. Today a number input is a narrow
      drag value, a text input takes the whole width, and a dropdown is 80–240 px.
- [ ] Inputs in one form cell share the field width; short labels like "×" or "mm" keep their
      own size. So `259.0 × 302.8 × 100.0 mm` lines up with the fields above it.
- [ ] Segmented choices (`Radio`) fill the field width with equal segments and fall back to
      wrapped buttons only when the segments can't fit.
- [ ] Optional: a dropdown choice with an empty value is drawn as a group heading, so the holder
      kinds can be grouped.
- [ ] `docs/plugins.md`: describe the form layout rules.
- [ ] Branch from `main` (not from the open PRs), test with Texgrove and Bingrove as they are,
      before/after pictures on the desk, then a PR.

## Phase 1: tidy-up rules on today's panel ✔ (Bingrove, quick win)

- [ ] The Project tab becomes one form with section headings (no more two forms). Short labels,
      with explanations as a hint row under the field.
- [ ] Checkboxes one per line, under one label ("Add").
- [ ] Segmented rows for 2–4 options: kind, grid position, plate type, floor, magnets, scoop
      sides, holes/pegs, library/ZIP. Dropdowns stay only for long lists.
- [ ] Sizes and pairs in one row with ×. Angles in `Unit::Degrees` (five fields show mm today).
- [ ] Hide what doesn't apply instead of greying it out (floor style with an open frame,
      mounting without a floor).
- [ ] A Bin/Holder switch on top of a bin's settings. The holder list holds every kind
      (V-slots and rings are missing today) and is grouped by how the tool sits.
- [ ] Move printer and magnet hole to the plate settings; on a wall, hook play and latch too.
- [ ] The parts table: it fills the column's width (Meshgrove does that from phase 0 on), with
      columns that fit what they show (the part's name gets the room, size, quantity and bed
      stay narrow) and the bed check in signs that show everywhere (✔ instead of ✓).
- [ ] Language: in English everything is named in English, in German in German: the default
      name (Drawer / Schublade), the print lists (Parts, Print beds / Teile, Druckbetten), the
      file notes and the calibration folder (Calibration / Kalibrierung).
- [ ] Build, install, desk round with pictures.

## Phase 2: the four steps (Bingrove) ✔

- [ ] `Tabs` become the steps Space / Plate / Contents / Print, with a ✓ once a step has what it
      needs. Back and Next at the end of each step, and every step stays clickable.
- [ ] Each step shows only its own settings. Today's summary, warnings and the four buttons
      under the tabs move to the step they belong to.
- [ ] Step 2: the plan fades the bins and shows the plate pieces; the 3D shows the plate alone.
- [ ] Step 4, Print: what you get, Library or ZIP as a choice with one Generate button, the
      destination, print lists, calibration pieces, and all plan warnings in one place.
- [ ] Build, install, desk round.

## Phase 3: contents (Bingrove core + panel + AI tools) ✔

- [ ] Model: a project holds **contents**: a name, a bin or holder spec, and a count. Each
      placement points at its content and may be pinned (placed by hand). This grows from
      today's `items` (`ItemRequest`: name, quantity, kind).
- [ ] Old project files (`*.gridfinity.json`) still open: identical placements become one
      content.
- [ ] Arranging: the planner places the unpinned copies of every content; pinned ones stay.
      "Arrange again" re-packs. + and − add or remove a copy.
- [ ] Panel step 3:
      - [ ] An empty start offers mix suggestions (today's Layout tab), which become contents.
      - [ ] The contents list with counts and a fill bar.
      - [ ] Editing a content changes all its copies; "Make the selected one separate" splits
            one off.
      - [ ] Clicking a bin in the plan opens its content with that bin selected.
- [ ] The gallery: picture tiles (`Image` with an id, small PNGs built into the plugin), with
      All / Bins / Holders / Tool sets tabs and a search box. Then size and count, and a dashed
      preview in the plan (a locked grid item).
- [ ] AI tools: `bingrove_plan` and `bingrove_generate` accept contents. Today's `items` keep
      working.
- [ ] Tests in `bingrove-core`: migration, arranging with pinned bins, splitting off, counts.
- [ ] Build, install, desk round.

## Every phase

- Before a desk round: extensive testing like a user would (every path, odd and extreme values,
  switching kinds back and forth, undo, reopening projects), and fix what breaks first.
- Branches: Meshgrove on Rec0iL/MeshGrove (fork), Bingrove on a fork Rec0iL/Bingrove, PRs to
  DonDavis-vibe. Nothing is pushed without the user's OK.

## Notes for the PRs

- The parts' file names stay German (randbin_…, wandplatte_…, halter_…, deckel_…, …_schrift.stl),
  also in English: the user left renaming them to the maintainer (DonDavis-vibe) to decide.
  Folders, bed and assembly files, lists, notes and the ZIP's print list follow the language.

## Review

- Phase 0 (Meshgrove forms): agreed on the desk on 2026-11-28 after one round of fixes
  (fields fill, checkboxes one per line, tables fill).
- Phase 1 (tidy rules in Bingrove): agreed on the desk on 2026-11-28, 11 of 11.
- Phase 2 (four steps): agreed on the desk on 2026-11-28, 6 of 6.
- Phase 3 (contents): agreed on the desk on 2026-11-28, 10 of 10 after one fix (moving by
  hand and "Arrange again" lost bins; now a dragged bin wins its spot and nothing is dropped).

(filled in after each phase)
