# Lessons

- A PR goes out when the agreed whole is built, not after its first phase: offering the
  Meshgrove PR after phase 0 of the overhaul was premature (2026-11-27).
- A screenshot from a fresh test home misses what the user's own state does: egui remembered
  the parts table's column widths from the old build, so the table filled in my test and not
  for the user. Test once with state carried over from the installed build (2026-11-27).
- "Neat" means using the room there is: a cap on field width left half a wide panel empty.
  Check layouts at the widths the user really works at (wide panes too), not only one
  (2026-11-27).
- "Move by hand, then arrange" broke in the user's first try: tests had moved a bin into a
  free cell only. For anything the user drags or rearranges, test it as a random walk of
  moves onto other items, plain ones and odd spots, with invariants (nothing vanishes, what
  was placed stays, the layout stays valid), and replay the user's own saved state
  (2026-11-28).
