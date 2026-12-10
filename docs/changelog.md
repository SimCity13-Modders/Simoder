# Changelog

Product version `0.4.0`. The crate version in the workspace root and the release tag `v0.4.0`
are the same line; component repositories version themselves (see [releases.md](releases.md)).

## Unreleased — 0.4.0 (alpha)

### Region and city declarations

- A region is declared in a mod manifest by its template-independent name, its owner, and the
  cities it claims; every city carries the environment it drives and a
  [`CityDimensionProfile`](../crates/simoder-formats/src/region_profile.rs) for its side length,
  eco-building limit, field budget and shader budget. Declarations are validated when they are
  read: relative-only resources, no traversal, retail package names refused, and a city may not
  silently copy a vanilla environment.
- `CityDimensionProfile` lives in `simoder-formats` and refuses impossible combinations at
  construction (`try_from`), so an invalid profile never reaches the engine.
- The manifest parser lives in `simoder-mods` (`region_manifest.rs`) because a manifest is a mod
  authoring document, not a file-format.

### City environment resolution

- `simoder-formats::region_state` reads a city's environment from the tail of its saved state
  (gzip header, addon count, last four bytes) instead of guessing from the region.
- `simoder-formats::region_environment` resolves the environment a *stock* city uses from the
  installed region package by template name and city slot. The city slot (`1026`, `1027`, …) is a
  position inside a template, not an identity: it repeats in every region.
- The engine adopts the environment a city reports, and clears the previous selection when that
  environment has no registered profile, so entering an undeclared city falls back to vanilla
  dimensions instead of the previous city's.

### Zoning grid

- The engine locates the retail zoning chunk grid and its slot layout (two vectors per slot plus a
  count, 36 bytes per slot), and can log the observed layout behind the `engine-hook-probe`
  feature. Inner dispatch is **not** enabled in `0.4.0`; larger cities therefore do not yet write
  zoning outside the vanilla footprint.

### Limits of this alpha

- A region whose template the installed catalogue does not know resolves to no environment; it
  needs an explicit declaration.
- Environment adoption is driven by the runtime's own observation of the entered city, with the
  UI-reported slot and then the region-wide scan as fallbacks. The identity hand-off is verified per
  component and by the recorded retail payload shape, but a real adoption line in a running game's
  log is still a manual acceptance step.
