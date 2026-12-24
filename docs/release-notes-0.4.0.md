# Simoder Alpha-0.4.0

Release body for the `v0.4.0` line. Nothing here is published by writing this file: the artifacts and
hashes below identify the Alpha 0.4 release candidate on the `alpha-v0.4.0` branches, and tagging or
publishing a GitHub Release remains a separate, explicit step. Public `main` is intentionally still
at its pre-release commit until the Product Owner approves the release.

## What this line adds

### Regions and cities declared by a mod (Schema 4)

- A Schema 4 region mod declares its region, cities, environment, extents and rasters in plain
  `region.toml` / `city.toml` plus lossless PNG fields; the runtime loader validates, allocates and
  synthesizes the region at startup. Declared regions get persistent slots in
  `simoder/region_slots.toon`; conflicting environments and broken declarations fail closed per mod
  without stopping other mods.
- Enabled/disabled region mods apply live without a restart; `simoder-convert` migrates legacy
  packages to Schema 4. The published Examples set ships the migrated 8 km **SuperFlat** example and
  the region-engine/environment probes; the unfinished Poznań region is not published.
- Region-view city/Great Work markers, portal/edge-marker elevation, authored EcoMaps and the
  region terrain as the single city-height source are covered by the full changelog.

### All-runtime API parity: `api.renderer` / `api.uiActions` (R-05)

- Base-hosted Luau, standalone Luau, standalone JavaScript/TypeScript and native modules share the
  same renderer and generic UI-action contract: `api.renderer` (`status`, `packs`, `programs`,
  `inspect`, `select`, `reload`, `refresh`, `errors`; `renderer.shader` capability-gated) and
  owner-bound `api.uiActions.set/get` plus the `simoder.renderer`/`simoder.uiActions` aliases.
- Native modules consume `SdRendererApiV1` / `SdUiActionsApiV1` from the host extension table; the
  SDK pins the parity matrix and the cross-repository verifier checks standalone host source.

### Host-owned mod updates + Base update UI

- Simoder owns update transport, trust and installation behind an abstract `UpdateProvider` and a
  concrete `GitHubProvider`: allowlisted `SimCity13-Modders/*` repositories, release ZIP assets with
  a trusted SHA-256 (GitHub asset digest or checksum asset), staging, safe extraction, manifest-id
  validation and atomic swap/rollback. Plans are one-shot and expire after 10 minutes.
- `Simoder-Base` restores the Provider contract, update service, Mods UI update cards, manual
  release-notes modal and locales while performing no download/extraction/installation itself. The
  old Base self-install path remains removed (R-01); Core `simoder` and commit-channel updates are
  check-only and Core updates ship with the release package.

### Diagnostics, automation and mods

- Probe Cargo features and host layer-streaming remain removed; runtime-armed diagnostic seams stay
  in the host. Slice 2 and the `rt-dump` capture port live in the separate Diagnostics mod
  (`layer_scaling`, `hook_profile`, `render_capture` plus five read-only tools).
- The production MCP automation host (semantic table v7) is compiled into every build; the MCP
  server supports session/lifecycle, region, renderer, settings, UI inspection and capture tools.
- `Simoder-SkipIntro` v1.1.0 automates the Base `intro.skip` UI action via `api.uiActions`; the
  skip capability and `simcity_skip_intro` MCP tool remain available without the mod.

## Fixes and hardening

- Removed the Base updater/installer (R-01) and restored updates through the host-owned service.
- Added canonical-symbol-first handling, configurable decal cap, dynamic region declarations and
  dictionary-first examples; removed the retired per-city height source and legacy EGB paths.
- Corrected documentation truthfulness, release hygiene, ownership boundaries and CI coverage across
  the ecosystem; link/hygiene/docs checks pass on every Alpha branch.
- All SimCity13-Modders repositories are MIT-licensed and carry the shared sponsor file
  (`.github/FUNDING.yml`, `ko_fi: miamicenter`).

## Installation (Alpha candidate)

1. Build or download `d3d9.dll` for the candidate below and replace the file beside `SimCity.exe`;
   it is the only file this repository installs into the game.
2. Install `Simoder-Base`, `Simoder-UI-Gallery` and `Simoder-SDK` from their `alpha-v0.4.0` branches.
   Enable `Simoder-SkipIntro` only if automatic intro skipping is wanted (the MCP tool works without it).
3. Optional developer tools: `Simoder-DevTools` (converter, packager), MCP, Diagnostics and REA from
   their Alpha branches/releases.
4. Start SimCity. Review the known limitations below before using this candidate as a release.

## Candidate artifacts

| File | SHA-256 |
| --- | --- |
| `d3d9.dll` (18,895,360 bytes; `i686-pc-windows-msvc`, release; built from the Alpha 0.4 release code; this release-notes commit adds documentation only) | `6B8C9E21C884EE87B16EF15E5B57FAF0A124B8A46125B5A3493ACAD3FC0B8876` |

A published release also carries `SHA256SUMS.txt` and `licenses.zip`; see `releases.md`. No tag or
GitHub Release was published as part of preparing this note.

## Known limitations

- **Live re-acceptance of the final artifact is NOT_RUN.** The previous R-05 artifact (`74DAA1F3…`)
  was live-accepted for entry, intro skip, city load, UI/capture, save and R-05 runtime parity; the
  final candidate adds the host-owned update service and test/CI fixes. The running game instance
  still had the prior DLL loaded when this candidate was built, and no MCP restart action exists.
- **Update flow live NOT_RUN:** GitHub release install with a real ZIP asset + digest has not been
  exercised live; provider selection, digest mismatch, check-only channels, staging/swap/rollback and
  Base UI actions are covered by unit/contract tests. Core and commit-channel updates are check-only.
- **Diagnostics slice 2 live NOT_RUN:** `layer_scaling`, `hook_profile` and `render_capture` are
  offline-verified; live readback/hook/render capture remains to be run.
- **MCP world interaction tools are unavailable:** `simcity_click`, `simcity_drag`,
  `simcity_build_road`, `simcity_assign_zone`, `simcity_place_building` remain `missing-interaction-seam`;
  camera movement, tool selection, build-tool inspection, world/session/region/UI tools are available.
  Tracked as an Alpha follow-up.
- The Poznań region is not published; only the SuperFlat example and region probes are in Examples.
- Zoning outside the vanilla footprint and environment adoption at city-load finalization remain
  open as recorded in the changelog. Developer-tool visual acceptance is manual.

## What was verified

- Alpha CI runs on public branches: Simoder `51655756761`, SDK `51655789793`, Examples `51655801325`,
  MCP `51655811635`, DevTools `51643644528` — all green (x64/x86 clippy + tests, x86 release build,
  docs check, SDK contracts, Examples tests/provenance, MCP tests, DevTools clippy/docs/tests).
- Simoder host update module unit tests (8), Base Node suite (67) and Base Luau/packager suites pass.
- Local live acceptance of R-05 artifact `74DAA1F3…`: enter game, skip intro via Base `intro.skip`,
  load city (region 114 Poznań R7f, box 404, uid 16386), UI/capture, save/return; standalone JS and
  Base-hosted Luau `api.renderer`/`api.uiActions` parity observed. Final artifact live re-run pending.
