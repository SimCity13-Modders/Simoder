# Simoder Alpha-0.4.0

Release body for the `v0.4.0` line. Nothing here is published by writing this file: the artifacts and
hashes below identify the candidate that was built and exercised locally, and the tag remains a
separate, explicit step.

## What this line adds

### Regions and cities can be declared by a mod

- A mod carries `region.toon` in its directory: the region id, its resources, and one entry per city
  with its `box`, `environment` and `sideMeters`. Optional `ecoSide`/`f0Side`/`physicsFace`/
  `controlRtSide` overrides are validated against the same `CityDimensionProfile` rules as the API,
  so an impossible profile is rejected when the file is read rather than when the city loads.
- The loader assigns every declared region a **persistent slot** and keeps it in
  `simoder/region_slots.toon`. A declaration may suggest a slot; it cannot force one. A suggested
  slot that is taken, that belongs to the retail region-list positions (`0..=14`), or that belongs
  to the retail city box slots (`1026..=1041`), is remapped with the reason logged; a slot stored
  before the region-list range existed (for example `superflat,9`) is migrated to a free slot and
  the sidecar is rewritten. Re-running the game then reuses the stored slot without rewriting the
  file.
- Two region mods can only coexist if their packages bake **distinct city environments**. The
  environment is a property of the region package, not of the declaration, and the engine keys one
  dimension profile per environment; a second enabled mod that declares an environment already in
  use is rejected with an actionable warning (owner, environment, and the two resolutions) instead
  of a partial load. The installed SuperFlat `4 km`/`8 km`/`32 km` packages all bake `E11F2425`,
  so only one of them can be active at a time until they are rebuilt with distinct environments and
  region-template identities.
- A broken declaration is reported against the mod that owns it and does not stop other mods. A
  corrupt slot file is reported and **nothing is applied** — the file is left untouched instead of
  being overwritten with a partial state.

### A city's environment activates the profile a mod registered for it

- Simoder reads the environment from the **city's own saved state** on disk, not from the region
  name, and activates the dimension profile a mod registered for that environment.
- This happens without a hotkey and without an INI entry. The identity of the city comes from the
  loader's own observation of `regionId` + `cityUid`, with the UI report and a whole-region scan as
  fallbacks; a missing identity never clears an existing selection.
- Fail-closed: if nobody registered that environment, the previous city's dimensions are cleared and
  vanilla dimensions apply. A mod can deliberately register the vanilla profile; that is a legal
  selection.

### Mod lifecycle

- Scripted mods now receive `onTick` and `onDisable` with the same interrupt budget as other hooks,
  and a sandboxed `print` reaches the attributed mod log. Before this line a mod could register an
  environment and still appear silent.
- One failing mod is reported and isolated; the other mods keep ticking and loading.

### Developer tooling (not shipped in the game installation)

- The UI Inspector gained `click`, `dispatch` and `eval_js` operations with declared MCP tools and a
  manifest contract test. They exist because native game UI ignores posted mouse messages and a
  covered window cannot be screenshotted.
- The MCP devtool captures the game window without taking focus: when a visible window covers the
  game rectangle, the failure names those windows instead of returning somebody else's image. A
  click no longer requires a fresh screenshot.

## Fixes

- The reported region template is read from `GetRegionDetails`' `template.name` (the top-level field
  never exists), so environment resolution is no longer silently disabled.
- A malformed inspector tool manifest no longer removes every inspector tool silently: the manifest
  is parsed and cross-checked by tests.

## Installation

1. Replace `d3d9.dll` beside `SimCity.exe` with the artifact below. It is the only file this
   repository installs into the game.
2. `Simoder-Base` and the optional devtool mod version themselves; both must be `0.4.0` for this
   line. Earlier Base builds do not report the region template.
3. Restart the game. The loader reads `region.toon` and `region_slots.toon` at startup, so a mod
   change needs a restart.

## Candidate artifacts

| File | SHA-256 |
| --- | --- |
| `d3d9.dll` (12 000 256 bytes, built from `a0aea14`, `i686-pc-windows-msvc`, release) | `8562442becdcd405364913929f4e2e563c6b9345497d561538eb6499061631aa` |

A published release also carries `SHA256SUMS.txt` and `licenses.zip`; see
[releases.md](releases.md). No release was published as part of preparing this note.

## Known limitations

- Zoning outside the vanilla footprint does **not** work in this line. The retail zoning grid is
  located and probeable behind the `engine-hook-probe` feature, but inner dispatch is off.
- Environment adoption happens at the end of a city load (`finalizing`), so engine hooks use the
  adopted profile from the moment of activation rather than from the first frame of the city that is
  loading. Moving the trigger to city selection in the region view is open work.
- A region whose template the installed catalogue does not know resolves to no environment and needs
  an explicit declaration.
- Visual acceptance of the developer tools in a running game is a manual step; the click-through is
  not automated in CI.

## What was verified

- Workspace gates on the tagged tree: `cargo test --workspace` (361 tests), `cargo clippy
  --all-targets -D warnings`, `cargo doc --workspace --no-deps`, `cargo check --target
  i686-pc-windows-msvc`.
- Live, retail `10.3.6.0`: a declared region applied on its preferred slot with the slot file
  created; a city's environment adopted a mod-registered 4096 m profile
  (`Adopted environment 0x80ED9B57 … activated its registered 4096-m profile`) and the engine
  reported `side=4096`. The vanilla fail-closed path was observed on the same installation.
