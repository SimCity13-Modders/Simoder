# Changelog

Product version `0.4.0`. The crate version in the workspace root and the release tag `v0.4.0`
are the same line; component repositories version themselves (see [releases.md](releases.md)).

## Unreleased — 0.4.0 (alpha)

### Region and city declarations

- A mod declares its region in `region.toon` in its root directory: a strict, unknown-field-rejecting
  TOON document with the region's template-independent name, its resources, and the cities it claims;
  every city carries the environment it drives and a
  [`CityDimensionProfile`](../crates/simoder-formats/src/region_profile.rs) for its side length,
  eco-building limit, field budget and shader budget. The optional `preferredSlot` is a suggestion
  only. Declarations are validated when they are read: relative-only resources, no traversal, retail
  package names refused, and a city may not silently copy a vanilla environment.
- `CityDimensionProfile` lives in `simoder-formats` and refuses impossible combinations at
  construction (`try_from`), so an invalid profile never reaches the engine.
- The document parser lives in `simoder-mods` (`region_document.rs`, over `region_manifest.rs`)
  because a declaration is a mod authoring document, not a file-format.
- The loader owns the slot: `region_engine::region_slot_assignment` assigns one persistent slot per
  declared region, honouring a suggested slot only when it is free and outside both retail ranges —
  the retail region-list positions `0..=14` and the retail city box slots `1026..=1041`. A reserved,
  taken, or legacy stored retail suggestion is remapped with a typed reason instead of rejected, and
  each region reports `Preferred`, `Reassigned` or `Existing`. A sidecar written before the
  region-list range existed (e.g. `superflat,9`) is migrated to a free slot, logged once, and
  persisted. `RegionSlotMap` stores the choice as `region,slot` text ordered by region id.
- `region_engine::region_declaration_loader` closes the loop at loader startup: every enabled mod's
  `region.toon` is read, slots are assigned for the whole run, `simoder/region_slots.toon` is written
  only when it changed, and each declaration is applied with `owner = mod id`. A mod without a
  document is normal, a malformed one is reported against its mod without blocking the others, a
  duplicate region id keeps the first enabled mod, and an unreadable sidecar applies nothing and is
  left intact.
- A declaration whose city environment an earlier enabled mod already declares is rejected with one
  actionable `Warning` (owning mod and region, decimal and hex environment, both resolutions) instead
  of a partial load. One environment can only have one dimension profile; the installed SuperFlat
  `4 km`/`8 km`/`32 km` packages all bake `3776914469` (`0xE11F2425`), so only one size mod can be
  active until they are rebuilt with distinct city environments and region-template identities.

### City environment resolution

- `simoder-formats::region_state` reads a region state resource's `environment`
  group from its bounded decompressed prefix instead of guessing from the region
  name, and `simoder-formats::region_city_state` reads the same framing from a
  city's saved `state_file_*.egb` so the loader can adopt the environment a city
  actually uses.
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

- Region declarations are read at loader startup only: enabling a mod at runtime applies its
  declaration on the next start, and removing a declaration does not release its stored slot.
- Two region mods whose packages bake the same city environment cannot both be active; the later
  declaration is rejected with an actionable diagnostic. Coexistence needs a per-mod package rebuild
  with a distinct city environment id and region-template identity.
- A region whose template the installed catalogue does not know resolves to no environment; it
  needs an explicit declaration.
- Environment adoption is driven by the runtime's own observation of the entered city, with the
  UI-reported slot and then the region-wide scan as fallbacks. The identity hand-off is verified per
  component and by the recorded retail payload shape, but a real adoption line in a running game's
  log is still a manual acceptance step.
