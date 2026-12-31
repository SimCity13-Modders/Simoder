# Changelog

Product version `0.4.0`. The crate version in the workspace root and the release tag `v0.4.0`
are the same line; component repositories version themselves (see [releases.md](releases.md)).

**Historical note.** Entries below retain the development history, including the former
`simoder-d3d9/game-automation` development feature and feature-gated test builds. That feature was
removed in the Alpha 0.4 production-MCP change recorded in "Production MCP: automation host surface
in every build" below and in [ADR-0011](architecture/decisions/0011-mcp-automation-production-surface.md).
The five developer probe features (`engine-hook-probe`, `zoning-grid-probe`, `layer-probe`,
`surface-lane-probe`, `rt-dump`) were removed by FLG-06 and replaced by runtime-armed inert seams
plus a separate diagnostic mod ([ADR-0014](architecture/decisions/0014-diagnostic-seams.md));
`layer-streaming` was removed as speculative under HYG-01. The production automation host
(semantic table v7, both callbacks) is compiled into every build, and the single default release
command builds the release DLL. Historical feature-build mentions are kept for history and are not
current build instructions.

## Unreleased — 0.4.1 (fix)

### Security and dependency maintenance

`tao` 0.38.1 moves the windowing stack's GTK dependencies to `gtk` 0.19 and `glib` 0.22.11,
clearing GHSA-wrw7-89jp-8q8g. `lru` resolves to 0.16.4, clearing GHSA-rhfx-m35p-ff5j.
EAWebKit view selection now stores the chosen context in `Option` instead of a nullable
raw-pointer sentinel, and the CodeQL-flagged test failure messages no longer echo unit or
city UID values, clearing those `rust/access-invalid-pointer` and
`rust/cleartext-logging` findings.

### Version in the DLL, the crash report and the log

`d3d9.dll` has name, version, description and licence under Properties > Details. The crash report
has a `Simoder Version` line, in the text and in the JSON, and the start line in the log names the
version. All of them come from the version in the workspace `Cargo.toml`. Older crash reports stay
readable.

### Highway junction and trade links for every connected city pair

**Problem.** In road-authored regions the zone tools stayed locked after the player joined the
highway, because no synthesized city state held a highway junction (`0xCDC29DB0`). Trade links also
broke in road components of more than two cities: the two cities of a pair used different link ids,
one city could hold the same id twice, and the region state had no pair markers for them.

**Fix.**

- Every city state with authored roads gets one junction. Where a city spur or access piece leaves
  the highway, it stands on that node, and the road portal moves out to the first crossing at 800 m or more
  (`RoadNetwork::highway_entry`), as in the retail first states. With the two units close together,
  most bought power did not reach the buildings of a new city. A road without such a node gets the junction 60 m
  outside the city border, or nearer when the road ends sooner, and keeps its portal
  (`RoadNetwork::highway_junction`); bought power and water may not arrive there. Synthesis fails
  with `MissingHighwayJunction` if there is no place for it.
- Link id, region pair marker and trade-table round now all follow the XOR of the two binding
  indices (`trade_pair_family`), and every road-connected pair gets its two pair markers. The
  portal hub leads to the `CD` neighbour, or to the first connected city.
- A region anchor lists only its own pair markers, after its plot auxiliaries.
- The region upgrade leaves the junction and the road portal of saved cities alone; a full reset or a
  new region brings them. If a link in any saved city
  clashes with the new ids, the whole region keeps its links and gets no new links or pair
  markers. A full reset gives such a region the new links. Without one, a city that is first
  founded later in such a region starts with the new ids while its neighbours keep the old ones.
- The region upgrade gives added units uids that the save doesn't use yet; they could repeat the uid
  of a unit made during play. It matches portals by place, because the game rewrites
  their site bin, and it adds the connections from saved units to the new ones.

**Verification.** The `simoder-mods` and `simoder-formats` tests pass, including four that failed
before this change. The junction and road-portal places, and the marker layout for one city pair,
were tried in the live game by patching the states outside Simoder: in one new city, 243 of 249
buildings got bought power and 243 bought water. The game's carriers needed up to 55 ticks there. A
patched copy of an existing city did not load, for an unknown reason. **Not yet proven live:** states made by this code, a highway without a crossing,
regions with every pair linked, and an upgraded save. The `REGION_A_FULL`, `CITY_A_FULL_0` and
`CITY_B_FULL_0` SHA-256 pins in `schema4_egb_state` only run with installed game data and must be
refreshed there.

**Cache.** `SYNTHESIZER_REVISION` bumps `schema4-synthesis-v17` → `v18`, and
`REGION_UPGRADE_SYNTHESIS_VERSION` 3 → 4.

### Region-view city plots follow the real city footprint (Poznań 4/8 km)

**Context.** After the claim-map plate fix, the Product Owner reported that in the 3D region view
the city plot/footprint for Poznań (8 km) and Swarzędz (4 km) was still the retail 2 km square,
while the 2 km cities (Suchy Las/Komorniki) looked right. The claim map was verified correct in
the deployed DLL (`F29CD8C1…` contains `simoderIconTarget` and no `simoderIconScaleNeeded`;
`po-claim-map.png` shows the 250x141 / 125x70 / 63x35 plates), so the remaining defect is the
region-view plot, not the claim plate or hit area.

**Root cause.** The native region-view plot border/hover/pick box is built by
`SC::cToolRegion::CreateRegionUnitBorderEffects` (guest `0x100b905c0`) from the region EcoGame's
single retail 2 km `PlayArea` (`SCToolRegion.cpp:2426-2437`) transformed by the region unit's
world transform (`RegionalTransformToBoxTransform`, `:2239`; `SCEcoUtilities.cpp:952-987` copies
the anchor transform and adjusts only translation). Road-authored plot anchors (`0x8C9C3F0F`)
were emitted with flags 14 and scale 1.0, so every city's plot and `mRegionUnitBounds` pick box
were the 2 km retail square. The mod's `region.toml`/`city.toml` extents and the host's
`mapGeometry` already carried the real sizes; no per-city extent reached the region-view unit.

**Fix.** The road-authored region plot anchor now carries its city's real footprint on the unit's
uniform scale: `units::UnitRecord::apply_region_plot_scale` sets
`max(box_half_x, box_half_y) / REGION_PLOT_BASE_HALF_METERS` (`1024` m) and sets
`UNIT_FLAG_SCALE` only when the factor is not 1.0. A `2 km` anchor keeps flags 14 and scale 1.0
(byte-identical to retail); `4 km` cities carry 2.0, `8 km` 4.0 and `32 km` 16.0.
`unit_tables::region_unit_table` applies this to every `0x8C9C3F0F` anchor; shared-plot anchors
(5×2 km Confluence shape, which has no per-city extent fields) stay scale 1.0. Plot auxiliaries,
Great Work sites, CityBoxes, the claim map and the `map.png` frame are unchanged.

**Verification.** `schema4_region_view_uids` (the 32 km 8/4/4/2/2 Poznań-shape fixture) asserts
the 2 km anchors keep flags 14/scale 1.0 and the 4 km/8 km anchors carry `UNIT_FLAG_SCALE` with
scale 2.0/4.0; `schema4_egb_plan` asserts the 4 km single-city anchor scale 2.0; focused
`schema4_region_view_uids`/`schema4_multicity`/`schema4_transport_synthesis`/`schema4_egb_plan`/
`schema4_egb_shared_plot` = 28 passed. Full `simoder-mods` suite and `cargo doc -p simoder-mods
--no-deps` (`RUSTDOCFLAGS=-D warnings`) and `cargo check -p simoder-mods --target
i686-pc-windows-msvc` pass (see the task record). Live region-view verification on a rebuilt DLL
is required: the native border-effect mesh must honour the anchor's source-transform scale
(the `mRegionUnitBounds` pick box is transformed by the same scale). No MCP live session and no
claim-map change in this pass.



### A map gets the same numbers on every PC

Region slots, city uids, box slots, environments and Great Work uids of custom maps were given out in
install order, so two PCs could number the same city differently. They now follow from the names of
the region and its cities. Maps that a PC already numbered keep their numbers, and so does a map that
clashes with another one: it gets local numbers as before, and is never refused for it. Great Work
uids are now stored as well, so a city or map that is added later no longer moves them.
`schema4-region-mounted` ends with `numbers=name` or `numbers=local`. No new key in `region.toml`.
See [region-mods.md](formats/region-mods.md#numbers-from-the-names). Covered by unit tests; not run
in the game, which has not been shown to accept numbers this high.

### Crash window without PowerShell

The crash window opens in its own process as before, but that process is now `rundll32.exe` with this
`d3d9.dll` (entry `SimoderCrashReportW`), like the TypeScript compiler worker. It shows the existing
native window with the copy, crash folder, logs and close buttons. Before, Simoder wrote
`crash-viewer.ps1` and started a hidden PowerShell with `-ExecutionPolicy Bypass`; on a PC that
blocks PowerShell no window appeared. When the crash folder can't be written, "Open Crash Folder"
opens the fallback folder that holds the report. The buttons can be reached with Tab, and the two
folder buttons no longer hold the window's lock while a folder opens.

### City-state water table derives from `eco.png` groundwater (Poznań R9)

**Context.** PO playtest screenshots on the deployed 0.4.1 build showed the Komorniki plot
ground olive/tan (and dry) in both city view and the active plot square of region view, while the
surrounding region was green; no such square appeared at Luboń/Poznań. The active plot — in city
view and in region view — is drawn from the city state's EcoMaps, while pages outside it use the
region ED field. R6l derived the city's forest (`0x1D52BE3E`, `eco.png` G lane) and soil
(`0x28F896A4`, R lane) from the authored field, but the city's water-table/groundwater EcoMap
(`0x0F92DC56`, the combined EcoMap's blue lane feeding `grassAmount = sqrt(soil × groundwater)`)
still came from the authored water **deposit** mask. The region ED field carries the full
groundwater lane (`B = 255`), while the Poznań water masks are 22.9 % mean for Komorniki/Suchy Las,
61 % Swarzędz and 91.6 % Poznań/Luboń. Predicted in-plot grass: Komorniki `sqrt(0.78 × 0.23) =`
0.42 against 0.88–0.89 outside; Luboń/Poznań 0.80 against 0.83 (visually identical) — matching the
PO screenshots. Forest/soil crops already match the region ED field (the only difference is the
16 m half-pixel crop rounding at the plot edge).

**Fix.** `eco_state::city_eco_layers` now also returns the blue lane as
`CityEcoLayers::groundwater` (south-first, `min(v × 257, 65534)` like forest/soil);
`state::city_state_maps_with_terrain_and_eco` writes it into the water-table layer (`0x0F92DC56`)
and its static-water mirror (`0xF99E6CEA`) when `eco.png` is authored, before the deposit-mask
branch. With `eco.png` present the state water layers therefore equal the region ED groundwater
lane and in-city grass `sqrt(soil × groundwater)` matches the region. The authored water deposit
masks still drive the claim-card water rating (`ClaimRatings::from_city`, unchanged) and keep the
state water layers when no `eco.png` is authored; absent eco and donor-flat `(255,0,255)` keep the
stock `65534` water-table defaults (donor-flat state maps are unchanged). Note the consequence:
the in-game water table now follows `eco.png` B (full in the Poznań mod, matching the README's
"full groundwater lane" design) instead of the deposit rating; a mod that wants scarce water in
the state must lower the `eco.png` blue lane (and region ED) as well.

**Tests.** New `schema4_eco_state` cases assert the water-table and static-water layers equal the
blue lane (`200 → 51400`) and that an authored water mask (mean 15000, claim rating 1) never
reaches the state water layers when `eco.png` is present; unit tests in `eco_state` cover the
blue lane in the 1:1 and 4×4 downsample crops; `schema4_state` and `schema4_cache_writer` stay
green. **Pre-existing failures on this base (not introduced here):**
`schema4_eco::absent_eco_keeps_the_donor_ed_default` and
`schema4_eco_state::flat_donor_eco_synthesizes_the_same_plan_as_absent_eco` fail because the
neutral installed `59504252` (`forestMapMinMax`) payload is not the all-zero table the e860e52c
tests assumed (the neutralization only clears the four region-brush arrays), while a donor-flat
`eco.png` rebuilds 341 × `[0.0, 0.0]` from the flat ED tiles; the plan diff is isolated to that
one region property.

**Cache.** `SYNTHESIZER_REVISION` bumps `schema4-synthesis-v16` → `v17`; a fresh region (or
cleared derived cache) is required to pick up the new city-state water layers.

**Docs.** `docs/formats/region-mods.md` (city-state EcoMap section, orientation, role table),
`docs/guides/region-authoring.md` (orientation + EcoData section), `state.rs`/`eco_state.rs`/
`cache.rs` rustdoc and the `eco_state` unit-test fixtures describe the blue-lane derivation and
the claim-rating/state-layer split.

### 3D region-view roads, ramps and rail restored for mixed-size regions (Poznań R8)

**Context.** The native 3D region view draws the authored regional highway/ramp/rail network from
the regional site-0 EcoPathSet only when the site-0 state keeps the retail **128-side** region
layout. R3's mixed-size fix bound the site-0 state to the largest city profile and upscaled it to
512 so `cEcoMap::Read` accepted the 8 km city; region 89 (128-side, 14 units, 772 paths) rendered
roads and rail, while regions 91/93/94/95/114 (512-side) showed terrain and plot markers without
any transport. The PO reported the missing ramps after loading the region.

**Fix.** For a mixed-size region that contains a `2 km` (`128`-side) city profile,
`region_site0_side` now keeps the retail 128-side regional layout instead of upscaling to the
largest city profile. The region environment alias is provisioned on every city profile of that
region, and `prepare_shared_alias_site_state` previews the matching `2 km` profile for the
site-0 read when a larger city profile is active; the next accepted city environment restores the
active profile. Regions without a 2 km profile keep the existing largest-profile binding and
upscale. A fresh region (for example `Poznan R8`) is required because already-saved 512-side
site-0 states keep their layout.

**Verification.** `schema4_region_loader` mixed-size fixture: 128-side site-0 kept, no
`side=128->512` bootstrap overlay, nine unit-table records (three anchors + six plot auxiliaries)
and the EcoPathSet tail preserved, alias shared by all three profiles. New
`shared_alias_site_state_tests` cover an 8 km active city opening a 128-side mixed region through
the 2 km profile and the fail-closed no-2 km case. Live region-view acceptance of the fresh region
is required from the Product Owner (no MCP session available in this pass).

### Proportional claim-map plates for 4 km and 2 km cities in the 32 km Poznań region

**Context.** The Product Owner reported on the Poznań Create Game / claim map that Swarzędz
(4 km) drew the same green city plate as Suchy Las and Komorniki (2 km), while Poznań (8 km) was
the largest; the 4x4 plate had to be twice the linear size (four times the area) of the 2x2 plate
and proportional to the real footprints.

**Root cause.** The 2026-12-22 `0.125` retail-fallback cutoff in
`crates/simoder-d3d9/src/region_engine/map_icon_scale.rs` (`VANILLA_CITY_FOOTPRINT_FRACTION` /
`simoderIconScaleNeeded`) treated every footprint at or below `0.125` as vanilla. In the 32 km
Poznań region a 4 km city is exactly `4096/32768 = 0.125`, so Swarzędz and Luboń kept the retail
`100x64` marker untouched and the 2 km cities (`0.0625`) fell below it and stayed at the same
`100x64` size; only Poznań (`0.25`) scaled to `250x141`. The mod data and `mapGeometry` fractions
were correct (`8/4/4/2/2 km` → `0.25/0.125/0.125/0.0625/0.0625`); the defect was host-only.

**Fix.** Removed the `0.125` cutoff (`simoderIconScaleNeeded`,
`VANILLA_CITY_FOOTPRINT_FRACTION`) and the claim overlay now sizes every custom-template marker
with a positive width and height footprint in exact proportion to its real footprint:
`round(mTargetWidth * widthFraction)` × `round(mTargetHeight * heightFraction)` on both axes. On
the `1000x562` claim map target the 32 km region draws 8 km / 4 km / 2 km cities as `250x141` /
`125x70` / `63x35` (4x4 = 2 × 2x2 linear; 8x8 is the largest); the same fractions scale to
`320x180` / `160x90` / `80x45` when the effective target is the 1280x720 isometric template.
Zero-footprint / non-positive-target markers and retail templates keep the retail `100x64`
marker. The `map.png` 1280x720 claim-frame mapping, the invisible `mCityPlates` anchor boxes,
clickable marker hit areas (the marker image rect, now following the proportional size and
centred on the same anchors), Great Works `50x50` markers, the full-region alignment offset,
custom-art variants, 45% idle / 88% hover opacity and selection zoom slices are unchanged. Docs
updated: ADR-0004 (T8 2026-12-25 amendment, supersedes the positive-footprint part of the PO F1
decision), `region-mods.md`, `region-authoring.md`.

**Verification.** `cargo test -p simoder-d3d9 --lib --offline map_icon_scale`: 35 passed, 0
failed (new `poznan_32km_claim_map_plates_are_proportional_for_8k_4x4_and_2x2_cities` and
`claim_frame_1280x720_target_keeps_the_poznan_plates_proportional`; replaced
`vanilla_or_smaller_footprints_stay_retail_and_do_not_hide_on_selection` with
`small_footprints_scale_and_hide_their_zoom_slice_on_selection`). Full `simoder-d3d9 --lib`:
904 passed, 5 ignored, 0 failed; `region_declarations` integration 11/11; `schema4_claim_map`
(simoder-mods, claim-frame/mod-data mapping) 6/6. `cargo check -p simoder-d3d9 --target
i686-pc-windows-msvc --offline`, `cargo doc -p simoder-d3d9 --no-deps --offline` with
`RUSTDOCFLAGS=-D warnings` and
`cargo fmt --check -p simoder-d3d9` pass. Offline before/after composites on the current
`map.png` claim frame are in the ignored evidence directory; live Create Game / claim-map
verification on the rebuilt DLL is required from the Product Owner (no MCP live session in this
pass).
 
 ### 3D region-view roads, ramps and rail restored for mixed-size regions (Poznań R8)
 
diff --git a/docs/formats/region-mods.md b/docs/formats/region-mods.md
--- a/docs/formats/region-mods.md
++ b/docs/formats/region-mods.md
@@ -1145,16 +1145,18 @@
   in-memory claim-overlay city row. The claim overlay installs an ES5 adapter (`simoder-d3d9`
   `region_engine::map_icon_scale`) in the launcher UI that wraps
   `simcity.cMyGamesUIHandler.DrawRegionMap` and patches only map instances whose template name has
-  a footprint row (`CreateCityIcon`). A marker whose width and height footprints are both at or
-  below the vanilla `0.125` (a 2048 m city in a 16384 m region, or anything smaller) keeps the
-  retail `100x64` marker untouched: retail art, full opacity, no hover or selection behaviour
-  (PO decision for). Above `0.125` on either axis the marker is sized in exact proportion
-  to its real footprint in the region on both axes: the target is
  a footprint row (`CreateCityIcon`). Every marker with a **positive** width and height footprint
  is sized in exact proportion to its real footprint in the region on both axes: the target is
   `round(mTargetWidth * widthFraction)` by `round(mTargetHeight * heightFraction)`, with no
-  retail anchor. An 8192 m city fills an 8192 m region (100%) and covers the whole `1000x562`
-  region map; the same city in a 16384 m region (50%) is `500x281`, in a 32768 m region (25%)
  retail anchor, floor or `0.125` cutoff (the 2026-12-22 `0.125` cutoff was removed on
  2026-12-25: in a 32768 m region the 4096 m city fraction is exactly `0.125`, so the cutoff drew
  the 4x4 Swarzędz/Luboń plates at the same retail `100x64` size as the 2x2 Suchy Las/Komorniki
  plates). An 8192 m city fills an 8192 m region (100%) and covers the whole `1000x562` region
  map; the same city in a 16384 m region (50%) is `500x281`, in a 32768 m region (25%)
   `250x141`; a 4096 m city in an 8192 m region (50%) is `500x281`, in a 16384 m region (25%)
-  `250x141`. Non-square cities/regions scale each axis independently (a mixed `0.125 x 0.5`
  `250x141`, in a 32768 m region (12.5%) `125x70`; a 2048 m city in a 32768 m region (6.25%) is
  `63x35` (so the 4x4 plate is twice the linear size of the 2x2 plate and the 8x8 plate is the
  largest). Non-square cities/regions scale each axis independently (a mixed `0.125 x 0.5`
   footprint is `125x281`). A zero footprint on either axis (or a non-positive effective target,
   after the map target falls back to the 1280x720 isometric template) keeps the retail `100x64`
   marker and skips custom art, opacity and selection behaviour.
@@ -1194,8 +1196,9 @@
   host artwork are dimmed; retail, abandoned, Great Works, mod-supplied and fallback markers keep
   full opacity. When a custom-art marker's city is selected, the marker image is hidden
   (`CUSTOM_ICON_SELECTED_OPACITY = 0.0`) and the selected city's `<template>_<uid>_Zoom` slice is
-  enlarged to the marker's footprint target (8k 1000x562, 0.5 500x281, 0.25 250x141; the same
-  aspect stretch as the marker) and centred on it (with the same full-region alignment
  enlarged to the marker's footprint target (1.0 1000x562, 0.5 500x281, 0.25 250x141, 0.125
  125x70, 0.0625 63x35; the same aspect stretch as the marker) and centred on it (with the same
  full-region alignment
   offset), so only the city isometric projection is visible; leaving the selection restores the
   marker at idle opacity. Retail/fallback/mod/opt-out markers keep the retail 250x175 zoom slice
   and are never hidden.
diff --git a/docs/guides/region-authoring.md b/docs/guides/region-authoring.md
--- a/docs/guides/region-authoring.md
++ b/docs/guides/region-authoring.md
@@ -329,10 +329,11 @@
 (canonical metres up to 16 km, `16384 / regionExtent` downscale above); `postcard` keeps the
 default missing-template URL. Artwork determines the visual
 city plots/region diorama; custom-template city markers are scaled by the claim overlay to the
-city's real footprint fraction (`city extent / region extent`): an 8 km city covers the whole
-1000x562 region map in an 8 km region (100%), 500x281 in a 16 km region (50%) and 250x141 in a
-32 km region (25%); a marker at or below 0.125 on both axes (2 km in 16 km or smaller) or with a
-zero footprint on either axis keeps the retail 100x64 marker, while retail templates keep the
city's real footprint fraction (`city extent / region extent`) on both axes: an 8 km city covers
the whole 1000x562 region map in an 8 km region (100%), 500x281 in a 16 km region (50%) and
250x141 in a 32 km region (25%); a 4 km city in a 32 km region (12.5%) is 125x70 and a 2 km city
there (6.25%) is 63x35 (4 km in a 16 km region = 250x141); a marker with a zero footprint on
either axis keeps the retail 100x64 marker, while retail templates keep the
 fixed retail marker;
 the claim-card Zoom crop is derived from `ui.isometricMap`, so author a 1280x720 isometric map
 whose content spans the region extent for a faithful city preview.
@@ -530,10 +531,11 @@
 width fraction `city.widthMeters / region.widthMeters`, height fraction
 `city.heightMeters / region.heightMeters` — and is written to the declaration JSON as
 `mapGeometry.cities[].icon`; the same footprint scales the launcher region-map city marker to
-`round(mTargetWidth * widthFraction)` x `round(mTargetHeight * heightFraction)` above the vanilla
-0.125 footprint (an 8 km city in an 8 km region = 1000x562, in 16 km = 500x281, in 32 km =
-250x141; a marker at or below 0.125 on both axes or with a zero footprint on either axis keeps
-the retail 100x64 marker; a region-filling city aligns with the map frame; partial markers stay
`round(mTargetWidth * widthFraction)` x `round(mTargetHeight * heightFraction)` for every positive
footprint (an 8 km city in an 8 km region = 1000x562, in 16 km = 500x281, in 32 km = 250x141; a
4 km city in a 16 km region = 250x141 and in a 32 km region = 125x70; a 2 km city in a 32 km
region = 63x35; a marker with a zero footprint on either axis keeps the retail 100x64 marker; a
region-filling city aligns with the map frame; partial markers stay
 on the retail plate anchor; see
 [Icon scaling](formats/region-mods.md#region-map-geometry-and-icons-map)). Retail templates
 are not resized. The retail

### 128-side regional site-0 state restored after the engine's save (Poznań R8)

**Context.** The engine's own save at the active larger city profile rewrites the regional site-0
state (`<save_root>/<region>/0/state_file_*.egb`) at that profile's side (512 at 8 km) with **no
units and no paths**. Fresh region 115 was synthesized and loaded with the retail 128-side layout
(24 units, 1038 paths; `side=128->128`), and after the Product Owner's first city save the file was
36 × `512` maps with `units=0, paths=0`; the next load therefore had no regional transport.

**Fix.** The startup declaration pass now performs a fail-closed repair
(`region_declaration_loader::repair_stale_region_site0_states` over
`save_environments::repair_stale_site0_states`): for each declared region whose generated
region-bootstrap overlay carries the retail `128`-side regional site-0 state with transport, a
saved site-0 state at a larger side whose validated unit table and EcoPathSet are both empty is
treated as stale and replaced atomically with the generated `128`-side state (the stale bytes are
kept as `<name>.stale-site0.bak`; the replacement is re-read to confirm the `128` layout). A saved
`128`-side state, a profile-side save that still carries transport (for example an older build's
512-side state), retail, regions without a generated 128-side state and a `None` save root are
untouched. The repair runs at startup and on every region-declaration refresh and logs
`region-site0-repair outcome=restored|untouched region=<id> env=0x… state=<file> [backup=<file>]`.
A stale region (including region 115) is recovered on the next launch without manual edits; older
512-side saves with transport keep their layout and still need a fresh region for 128-side
region-view transport.

**Verification.** New `simoder-formats` `state_transport` probe unit tests (units/live paths,
transport-less tail, truncated tail refused); `simoder-d3d9` `site0_repair` unit tests (stale 512
empty restored + backup, 512 with transport kept, 128 kept, non-128/non-transport sources ignored,
only the newest matching state repaired); new `schema4_region_loader` save-rewrite-reload round
trip: fresh 128-side site-0 → engine 512-side empty rewrite → startup repair → 128-side layout and
9 units/paths restored → 8 km active shared-alias read previews the 2 km profile → older 512-side
state with transport is left untouched. Live acceptance of a fresh region across two sessions
remains with the Product Owner (no MCP session in this pass).


### Diagonal outside-portal spur edge-marker entry (Poznań routes, Komorniki)

**Context.** The smoothed in-plot route network gives the 2 km Komorniki city a diagonal outside-to-inside portal spur: the portal sits 66 m west of the plot and the spur enters through the west border while its y coordinates stay inside the plot's y range. Region synthesis then failed closed with `regional EGB synthesis failed: city 0 has no road edge-marker placement: its portal road does not reach the city box border`.

**Fix.** `box_entry` in `crates/simoder-mods/src/schema4/synthesis/road_network.rs` now performs a proper slab intersection: entry is the maximum of the per-axis lower crossings and exit the minimum of the upper crossings. The previous form took the minimum of every border crossing, so an axis that started inside the box could produce a negative time and reject a diagonal outside-to-inside spur. The axis-aligned outside-portal cases keep their existing entry.

**Verification.** New unit test `box_entry_accepts_diagonal_spur_entering_one_axis_while_inside_the_other` (diagonal Komorniki case, horizontal entry, and a spur that misses the box); `road_network` tests 9/9 and a temporary plan run on the installed Poznań mod returns `PLAN OK` (no synthesis error). The fix is host-side and needs the rebuilt DLL with the current mod routes; live region load remains to be verified by the Product Owner.

## Unreleased — 0.4.0 (alpha)

### Host-owned mod updates with Base update UI (Alpha 0.4 release blocker)

- **Host update service:** `crates/simoder-d3d9/src/mod_updates.rs` owns update transport, trust and installation behind an abstract `UpdateProvider` trait and a concrete `GitHubProvider`. The allowlist is `SimCity13-Modders/*`; release ZIP assets require a trusted SHA-256 from the GitHub asset digest or a checksum asset (no digest means manual download only). Downloads are staged beside the mods directory, extracted with the existing safe archive reader, validated by manifest id and swapped atomically with rollback; install plans are one-shot and expire after 10 minutes.
- **Scope limits:** the `simoder` Core runtime and the `commit` channel are check-only; Core updates ship with the release package (`d3d9.dll` + restart). Third-party repositories outside the allowlist are not auto-installed.
- **Base update UI:** `Simoder-Base` restores the abstract Provider + inheriting `GitHubProvider` contract, `auto-updater`, Mods UI update cards, manual release-notes modal and locales. Base performs no download, extraction or installation; it calls the private `__simoder_base.updates` capability table.
- **Supersedes R-01:** the old Base self-install path remains removed; the update capability is restored through the host-owned service. The update API is a private Base host capability and does not change the public SDK ABI.

### All-runtime API parity: `api.renderer` and `api.uiActions` (R-05)

- Standalone JavaScript/TypeScript VMs and native modules now receive the same `api.renderer` and `api.uiActions` surfaces as Base-hosted Luau: `renderer.shader` authorization, `status/packs/programs/inspect/select/reload/refresh/errors`, owner-bound generic UI actions, and `simoder.renderer` / `simoder.uiActions` aliases for standalone scripts.
- Native modules receive `SdRendererApiV1` / `SdUiActionsApiV1` through the host extension table; the SDK documents the parity matrix and the cross-repository verifier covers standalone host source extraction.

### Alpha 0.4 release readiness

- **Diagnostics moved to a separate module:** probe Cargo features and host layer-streaming remain removed; runtime-armed seams (`SdDiagnosticSeamsV1`/`SdHostHooksV1`) stay in the host, and slice 2 plus the `rt-dump` capture port live in `Simoder-DevTools-Diagnostics` (8 tools: 5 read-only + `layer_scaling`, `hook_profile`, `render_capture`). Diagnostics live verification is tracked separately.
- **SkipIntro:** the Base `intro.skip` UI action and MCP `simcity_skip_intro` remain available without any mod. `Simoder-SkipIntro` v1.1.0 was updated to automate `api.uiActions.set("intro.skip", true)` on enable; legacy `api.game.setSkipIntro` is only a fallback for pre-0.4 builds.
- **Licensing and sponsorship:** every SimCity13-Modders repository carries an MIT `LICENSE` and the shared `.github/FUNDING.yml` sponsor file (`ko_fi: miamicenter`); Simoder, SDK, Examples, MCP, DevTools, Base, UI-Gallery, SkipIntro, UI-Inspector, Diagnostics and Authoring are aligned for Alpha 0.4.
- **CI:** Simoder, SDK, Examples, MCP and DevTools verify the Alpha branches with real Alpha dependency checkouts; the final candidate artifact is `6B8C9E21…` (18,895,360 bytes). Known live gaps are recorded in `release-notes-0.4.0.md` (final-artifact live re-acceptance and update-install flow; MCP world-interaction tools).

### Hard-limit follow-up: dynamic region declarations, configurable decal cap, dictionary-first examples (LMT-09/10/12/16)

- **Dynamic region declarations (LMT-16):** removed the fixed declaration caps. `DeclaredRegionTemplates` (templates and per-template city sites), `RegionEnvironmentRegistry` (per-owner and global profiles), the reload draft (`registerRegionEnvironment` staging), `region.toon` `resources`, the allocation-state pin count and the bootstrap state-resource scan are all dynamic collections with no 64/256/512/4096 count ceiling. Fail-closed/owner semantics are unchanged; the strict TOON document byte ceiling (`TOON_MAX_FILE_BYTES`), `MAX_DECLARED_PACKAGE_BYTES` and the packed state byte budgets (`MAX_PACKED_STATE_BYTES`/`MAX_TOTAL_PACKED_STATE_BYTES`) are the actual exhaustion bounds. Removed `TemplateLimit`/`SiteLimit`/`TooManyResources`/`TooManyPins` error variants and the cap constants. Stress tests cover >64 templates/sites/profiles/resources and >256 state resources.
- **Configurable decal cap (LMT-12):** `MAX_DECAL_RT_SIDE` (`4096 px`) is now the default for the decal / ground-detail family. `SIMODER_MAX_DECAL_RT_SIDE` (`DECAL_RT_CAP_ENV`, `configured_decal_rt_cap`, `decal_rt_cap_from`; `CityDimensionProfile::layer_resolutions_with_decal_cap`) overrides it, clamped to `512..=8192` (`MIN_DECAL_RT_SIDE..=MAX_LAYER_RT_SIDE`, the D3D9 texture ceiling) and rounded to a power of two. `LayerResolutions` exposes `decal_cap` and `layer-resolutions` logs `decalCap=`; the D3D9 safety clamp is preserved.
- **Dictionary-first examples (LMT-09):** `region-mods.md` and the loader/assembly tests reference canonical `simoder_formats::symbol_dictionary` names (`type.egb_state`, `type.prop`, `type.raster16`, `type.raster32`, `type.png`, `type.cpp`, `deposit.*`, `prop.resource.region_environment`, `prop.region.numeric_id`, `prop.binding.*`, `prop.city_list.*`) through lookup helpers; raw hex remains only as a marked low-level reference or for unmapped/synthetic fixtures.
- **Neutral example IDs (LMT-10):** remaining personal-username example mod IDs and personal-path redaction fixtures across tests/source moved to `example.*` and `C:\Users\alice\...`; tracked personal-username occurrences are 0.

### Diagnostic probe features removed; runtime-armed seams and diagnostic-mod ownership (FLG-06)

- **Removed Cargo features:** `engine-hook-probe`, `zoning-grid-probe`, `layer-probe`,
  `surface-lane-probe` and `rt-dump` are gone from `simoder-d3d9`; `layer-streaming` was removed by
  HYG-01. `simoder-formats/rt-dump`, the `diagnostics` config table and the host `texpresso`
  dependency are gone, so the default release build has no probe behavior and no probe dependency.
  The stale `--features` diagnostic commands in maintained docs are replaced by the single default
  release build.
- **Runtime-armed generic seams:** `crates/simoder-d3d9/src/diagnostic_seams.rs` exposes the
  owner-scoped `SdDiagnosticSeamsV1` table (`SimoderModule_SetDiagnosticSeamsV1`): a renderer
  layer-scaling override mask (host keeps `LayerFamily` and the default-all-enabled predicate; no
  host probe file/env read), a generic render-target/texture/draw capture sink over the raw D3D9
  readback/event shims (`simoder_capture_armed`, disarmed by default), and owner-gated readback
  primitives. `deactivate_native_owner` disarms every seam its owner armed. Native hook profiling
  uses the existing `SdHostHooksV1` catalogued targets; always-on `surface-lane`/`region-load`/
  `host-status` observations remain. `host-status.features.diagnosticSeams` reports the runtime
  arming state instead of probe feature flags.
- **Probe paths removed:** the engine-hook-probe gate slots, caller-capture/failure-marker stubs,
  `cEcoGame::Read`/load-stage/terrain observers, collision-extents probe and save-reader probe; the
  zoning-grid probe counters, unplaced counters and retail anchors; the surface-lane duplicate log
  line; the layer-probe file reader/parser/reporting; and the rt-dump dump planner/encoder/writer
  modules (migrated into `Simoder-DevTools-Diagnostics`).
- **Docs:** [ADR-0014](architecture/decisions/0014-diagnostic-seams.md) records the decision and its
  explicit residual (diagnostic-mod migration of the rt-dump policy/encoding and the new seam
  consumer is a follow-up); ADR-0011 item 4 and the region-engine/logging/hook-engine sections
  describe the runtime-armed seams instead of probe builds.

### Windows UI binding-family exception: AppWindows stay in release (HYG-21, ADR-0013)

- **Recorded the Product Owner exception** in
  [ADR-0013](architecture/decisions/0013-windows-ui-binding-family-and-appwindows.md):
  user-facing AppWindows, the WebView2/`tao`/`wry` runtime and the EAWebKit inspection transport
  used by the UI Inspector product path remain in the release artifact (no release-off feature).
  The UI Inspector product path was not disabled.
- **One first-party binding family documented and asserted:** first-party Win32/COM calls use
  `windows-sys 0.61` only; `windows 0.62`/`webview2-com` are transitive UI-toolkit internals
  and must not be declared directly. New integration test
  `crates/simoder-d3d9/tests/ui_binding_family.rs` checks the direct dependency set, the single
  `windows-sys 0.61` family and the release-enabled (non-optional) `tao`/`wry` dependencies.
- **Docs:** `docs/architecture/dev-ui-app-window-bridge.md` replaces the unqualified "no
  developer mode or optional Cargo feature is required" wording with the ADR-0013 exception and
  the runtime opt-in gate (`inspection = true`, approved `dev_ui` source + digest, no network
  listener). Developer-only diagnostic probes are handled separately under FLG-06 (runtime-armed
  seams; the five compile-time probe features and `layer-streaming` are removed).
- **Not changed:** no Cargo binding-family migration; `tao`/`wry`/WebView2 remain in the
  shipped graph by decision.

### Remove speculative layer-streaming skeleton (HYG-01)

- **Removed** the inert `surface_streaming` module (`crates/simoder-d3d9/src/resource_bridge/surface_streaming/**`:
  `LayerStreamingPolicy`/`StreamingMode`/`LayerRule`, `LayerPageGrid`, `PageResidency`, `PageAtlas`,
  `StreamingLayers`/`StreamingPlan`) and the `layer-streaming` Cargo feature. No shipping lane consumed
  the plan — only tests called the chunked planner — while `LayerResolutions` was already the
  production render-target contract, so static layer resolution is unchanged.
- **Docs:** `docs/architecture/region-engine.md` drops the CS-1 streaming plan section,
  [ADR-0008](architecture/decisions/0008-native-8k-vs-generic-scaling.md) item 3 records the removal
  (chunked page-atlas streaming is not implemented; re-evaluation requires an approved design with a
  named production consumer), and ADR-0011's probe list no longer names `layer-streaming`.
- **Tests:** the removed module's unit tests (`surface_streaming/tests.rs`, 14 tests) were deleted
  with it; no other test referenced the module.

### City height derives from region terrain; per-city `height.png` retired (Poznan R6c)

**Context.** A city shipped its own `height.png` at the T3 class and declared `[rasters] "terrain.height"`;
the synthesizer downsampled that per-city file to the F0 payload while the region `terrain.png` separately
fed the region F0 tiles. A city could therefore disagree with the region terrain it sits in, and the R5
plot-anchor `z` read yet another source (the city `height.png` centre).

**Contract (R6c).** The region `terrain.png` (fixed `4096²` L16, 8 m/px, south-first rows) is now the single
source of city height:

- A per-city `cities/<city>/height.png`/`height.raster` and a `city.toml` `[rasters] terrain.height` entry
  are rejected with the new `RuleId::RetiredCityHeight` (`retired-city-height`, 30th rule). Both `.png` and
  `.raster` present for the height stem is also `retired-city-height`, not `ambiguous-raster`. `rasterWidth`/`rasterHeight`,
  `[rasters] "deposits.*"`/other policy roles, `control.png` and deposit masks keep their T3 class jobs.
- City F0 is derived from the region field at the city's `[map.cities]` plot centre (after `anchor`
  conversion) over the city extents at the policy F0 side (`extent / 8`: 256/512/1024): an aligned 4 km or 8
  km box is a bit-identical region crop; an off-grid 2 km box (Suchy Las `-3300, 7500`) is bilinearly
  interpolated at cell centres and rounded half up. Absent `terrain.png` falls back to the shipped flat
  `5696` field.
- `anchor_z` = the centre word (`[side/2, side/2]`) of the derived F0, `word / 32 - 1024` (flat `5696` →
  `-846`). It is the `0x8C9C3F0F` plot anchor's `z` and the base of the two plot auxiliaries (`anchor_z + 800`);
  MetaData `map.cities[].z` is now that per-city `anchor_z` float instead of the fixed `-870`. Shared-plot
  regions keep their declared/EP1 anchor Z for the plot anchor and MetaData `z`. The derived F0 also feeds the synthesized city-state terrain
  EcoMap.
- **Orientation:** authored `terrain.png` (south-first rows) is encoded row-preserving into the 341 region
F0 tiles and the water-bounds rebuild; city F0 stays south-first. City-state EcoMap terrain/water-depth
and forest/soil layers also keep the south-first row order of F0/`eco.png` (a row-reversed terrain
EcoMap rendered the city mirrored against the region and broke river continuity at the plot
boundary); authored deposit masks/static water-oil bases are copied unchanged. (An earlier R6c WIP
row-reversed region F0; that was withdrawn before this entry, so region F0 remains row-preserving.)

**Related R6 WIP changes in the same revision.** `[[map.cities]]` gains optional `anchor` (`mid-mid`
default, Vanilla; `top-left`, `top-mid`, `top-right`, `left-mid`, `right-mid`, `bottom-left`, `bottom-mid`,
`bottom-right`; north = `+y`, west = `-x`, so `top-left (x, y)` → centre `(x + w/2, y - h/2)`). Validation
converts the authored point to the box centre before every check and synthesis step, so `mapGeometry`, the
city-list `F01DE4B1`, EGB placement, the city F0 crop/anchor `z` and the retail rows all use the same centre
and `mid-mid` native state is unchanged; `anchor` is not emitted (unknown value → `invalid-manifest`;
non-finite converted centre → `invalid-map-position`). The synthesized city-state `DATA_VIEW` (`0x9085E5AC`)
is placed region-spaced at the own city's centre `[x, y]` instead of the donor city-local offset, matching
retail/EP1 states (keeping the donor local offset placed the native region-view plot at `anchor - DATA_VIEW`).

**Not claimed fixed.** The stock 2 km selected-city box and hard terrain cut at city borders remain native
plot-footprint behaviour; the R5 anchors, R6c per-city `anchor_z`/MetaData `z` and region-spaced
`DATA_VIEW` are parity changes and do not show those native behaviours fixed.

**Cache.** `SYNTHESIZER_REVISION` bumps `schema4-synthesis-v12` → `v13` (anchor modes, region-spaced
`DATA_VIEW`) → `v14` (height-raster removal and region-derived city terrain) → `v15` (south-first
city-state EcoMap terrain, water-depth, forest and soil layers), so cached derivations invalidate.

**Tests.** New unit tests in `schema4/synthesis/city_terrain.rs` cover aligned 8 km/4 km bit-identical
crops, off-grid 2 km bilinear cell-centre sampling, the flat `5696`/`-846` fallback and the invalid-field
error; `schema4_city_height` covers region-crop/bilinear F0, plot-anchor and MetaData `z`, and the
south-first state EcoMap; `schema4_rule_matrix` covers `retired-city-height` (30/30 rules) and
`schema4_cache_writer` pins `schema4-synthesis-v15`. Test fixtures previously authoring `height.png` or
`[rasters] terrain.height` were migrated to the region `terrain.png` (the old shape is now rejected with
`retired-city-height`).

**Docs.** `docs/formats/region-mods.md` (directory layout, `[rasters]`, R6c height/orientation section, rule
table, entry plan, states, metadata `map.cities[].z`, `anchor`, cache/versioning),
`docs/guides/region-authoring.md` (migration/scaffold/city example, raster requirements, R6c section, map
anchor, limits), `docs/architecture/decisions/0004-regional-mods-format.md` (raster contract, rule count,
R6c amendment), `docs/architecture/region-engine.md` (Schema 4 raster-policy note) and cache rustdoc
describe the new contract.

### Region-view plot anchors and plot auxiliaries for road-authored regions (Poznan R5)

**Context.** A road-authored region site-0 state emitted only Tier R1 cluster markers
(`0xD804F93F` for the GW0 component; 5 for Poznan) plus Great Works site/support units — 14 units
for region 93 `Poznan R4` — while Confluence/Gallia retail region states carry the `0x8C9C3F0F`
shared-plot anchor family (uid = city uid, absolute position). This change replaces the road
cluster markers with anchors + two plot auxiliaries as a **parity prerequisite** for the native
anchor graph, `mRegionUnitsLookup` and region-view plot targets (ignored investigation evidence
`ANCHORS-CONTRACT.md` §6, `POZNAN-R3/RV-FOOTPRINTS.md` §4). The route-controller/approach families
of the full 157-record layout need a 155-bin table and stay omitted (residual).

**Not claimed fixed by this change (PO R5, 2026-12-23).** The PO-reported stock 2 km selected-city
box and hard terrain cut at city borders are **not** shown to be caused by missing anchors:
`POZNAN-R5/R5-REGIONVIEW-ANALYSIS.md` finds the box is native plot-footprint sizing (anchors carry
no extent; R3 draws the same rectangle for 2 km and 8 km cities; `mapGeometry` was ignored), the
strongest cut candidate is MetaData `map.cities[].z = -870` against per-city terrain (`-858`,
`-864`, `-858`, `-835`, `-861`), and R4 city F0 already matched. Live region 94 with anchors still
reports city `mRegionUnitsLookup.regionalUnitRef = null` and the native selected-Poznan highlight
was not capturable from MCP, so selection/F0 effects are **unverified**. The stock-size box and the
hard cut remain open (R5b: REA of native plot extent / MetaData z A/B pilot).

**Fix.** `unit_tables::region_unit_table` now emits one `0x8C9C3F0F` anchor per city in binding
order (uid = city uid, position `[x, y, anchor_z]`, identity rotation, flags 14, ctrl
`[0,0,0xFFFFFFFF,0]`, the 22 retail anchor bins shared with the shared-plot builder: 17 fixed
values, the four deposit claim ratings and `0xEAFB3FE5 = 0` for fresh generic regions), the
unchanged Great-Works site + two support units per slot, two plot auxiliaries per city after the
Great-Works block (`0x752D7FDD` at `[x, y - 4000, anchor_z + 800]`, `0x133D5E11` at
`[x, y + 4000, anchor_z + 800]`, flags 14, ctrl `[0,0,0xFFFFFFFF,3]`, connected to their anchor),
and the unchanged Tier R2 pair markers when `UnitOptions::full()`. Anchor connections list their
pair markers (when present), component Great-Work site/aux units and the two plot auxiliaries;
the Great-Work site/aux graph and the Tier R2 pair-marker graph are unchanged. The cluster
marker families/constants are removed from the road-authored path; `region_unit_table` for the
Poznan shape emits **24 units**: 5 anchors (uids = city uids), 3 Great-Work sites, 6 Great-Work
aux (`next_uid` base after the anchors/GW block), 10 plot aux (`2 × 5`). The 155-bin
`0x7C69400A` route controller and approach/junction/interchange markers are not emitted
(residual).
**Anchor Z.** `RegionCityPlacement` gains `anchor_z`, set in `plan.rs::region_city_placements`
from each city's `height.png` centre word via `word / 32 - 1024` (no extra rounding; fallback
`HIGHWAY_Z = -846` when the raster is missing/ambiguous/undecodable, so the existing city height
error still fails closed). For the Poznan mod: Poznan `-858`, Swarzedz `-861`, Suchy Las `-835`,
Komorniki `-858`, Lubon `-864` (the city raster centre; the region `terrain.png` sample at
Lubon's origin is `-863` — a 1 m resampling difference). `regional_egb::build_regional_egb`
validates and copies `anchor_z` (non-finite is `EgbError::NonFiniteCityAnchorZ`).
*(R6c update: the per-city `height.png` source was retired; `anchor_z` now comes from the region `terrain.png` crop, and shared-plot regions use their declared/EP1 `anchorZ` for the plot anchor and MetaData `z`.)*
**Cache.** `SYNTHESIZER_REVISION` bumps `schema4-synthesis-v11` → `schema4-synthesis-v12` because
every road-authored region state changes bytes.
**Tests.** New/updated exact-layout assertions in `schema4_egb_tables` (anchor family, uid,
position/z, 22 bins incl. deposit ratings/EAFB3FE5, plot-aux positions/connections, no cluster
markers), `schema4_region_view_uids` (5-city 8/4/4/2/2 km shape with real height centres: anchor
z values, uid = city uid, 24 units, plot aux, GB-aux, no cluster markers),
`schema4_deposit_bins_152`, `schema4_egb_plan`, `schema4_egb_plan_143`, `schema4_egb_fixtures`,
`schema4_egb_fixtures_b`, `schema4_egb_state` (new A/B region state pins), `schema4_mount`,
`schema4_region_unit_uids`, `schema4_transport_unit_z`, `schema4_cache_writer`;
`simoder-d3d9` `schema4_region_loader` mixed-size fixture expects 3 anchors + 6 plot aux.
**Docs.** `docs/formats/region-mods.md`, `docs/guides/region-authoring.md`, ADR-0004 (R5
amendment) and cache rustdoc describe the plot-anchor landing, its anchor `z` source, the omitted
route controller and the v12 revision. Evidence: ignored investigation evidence
(`ANCHORS-IMPL.md`), `POZNAN-R3/RV-FOOTPRINTS.md` §4, `ANCHORS-CONTRACT.md` §6.

### Portal and edge-marker elevation follows the attached road path (Poznan playtest)

- **Fix:** the `RoadPortal` (`0xA70FD2CA`) and city edge-marker (`0x22DD0345`) unit `z` were forced
  to the global `road_elevation` (`HIGHWAY_Z = -846`). Once roads carry per-path `zMeters`, that
  left them up to 16–20 m above their terrain-following roads, unlike retail Confluence/Gallia
  portals (whose `z` equals the road path `z`) and OpenSCP authoring (portals and edge markers on
  path vertices). `RoadNetwork::portal_elevation` now interpolates the nearest portal-attachable
  road path at the portal, and `RoadNetwork::edge_marker` uses the exit-trail segment's path `z`
  at the marker; both fall back to `road_elevation` when the path omits `zMeters`, so existing
  `-846` outputs and donor byte pins are unchanged. CityBox, Great-Work proxy/link and Great
  Work site/support units keep `road_elevation` (`-846`); region cluster-marker units emitted at
  that stage kept it too (road-authored region anchors now use the region-terrain-derived anchor
  centre, see the R6c entry above).
- **Tests:** new `schema4_transport_unit_z` (portal and edge-marker `z` on a pathed highway and
  city-spur, `-846` fallback without `zMeters`, region ground unit and CityBox `-846` at that
  stage) and
  `road_network` unit tests for portal and exit-trail elevation resolve; path-set, table, plan and
  transport-synthesis suites stay green.
- **Docs:** `docs/formats/region-mods.md`, `docs/guides/region-authoring.md` and the transport
  module rustdoc now state that `zMeters` sets path vertices, portal and edge-marker `z` follow
  their attached road / exit-trail path, and other ground units keep `road_elevation`.

### City-state forest/soil EcoMaps derive from authored `eco.png` (Poznan R4)

**Orientation update (R6l):** the crop below originally reversed eco rows into north-first order; forest/soil now keep the south-first on-disk order (see the R6c entry at the top).

- **Fix:** synthesized city states kept the stock forest `0x1D52BE3E` = `0` / soil
  `0x28F896A4` = `65534` maps even when the region authored an `eco.png`, so inside a city plot
  the ground was smooth green with no trees while the region ED field just outside the plot had
  the authored OMT wood/tree density — a hard forest/ground-material cut at the city border (PO R4
  Swarzedz, 4 km city in a 32 km region). `plan_region` now passes the decoded fixed `2048²` field
  to each synthesized city: `eco_state::city_eco_layers` crops the city's box at the `[map]`
  position (16 m/px, `side = extent / 16`), reverses the south-first eco rows into native
  north-first EcoMap order (columns west→east), box-downsamples finer eco grids with the pinned
  2×2 `sum / 4` rule (`k = 32768 / region extent`), and maps each byte lane `v` to
  `min(v × 257, 65534)` (`0 → 0`, `255 → 65534`). Forest uses the eco green lane; soil the red
  lane. Water, terrain, deposit and static layers are unchanged, and `city_state_maps_with_terrain`
  keeps its existing behaviour.
- **Unchanged defaults / parity:** no authored `eco.png` keeps stock forest `0` / soil `65534`;
  the flat donor eco `(255, 0, 255)` maps to the same values, so the whole plan (ED tiles + all 33
  city state maps) is byte-identical to a mod without `eco.png` (SuperFlat parity). EP1
  Confluence-matched bootstrap states keep their retail forest/soil maps.
- **Tests:** new `schema4_eco_state` (Swarzedz-like 32 km/4 km fixture — north-first crop,
  west→east columns and `257`-scale asserted cell-by-cell; no-eco defaults; flat donor plan
  equality) and `eco_state` unit tests (lane scaling, 32 km 1:1 crop, 8 km 4×4 downsample, invalid
  crops fail closed); `schema4_state`, `schema4_ep1_plan`, `schema4_synthesis` and `schema4_eco`
  stay green.
- **Docs:** `docs/formats/region-mods.md` (EcoData + city-state EcoMap paragraphs, ED table row),
  `docs/guides/region-authoring.md` (eco section) and the `synthesis/state.rs`/`tiles.rs`/`synthesis.rs`
  comments now state that forest/soil derive from authored `eco.png` (and when defaults apply).

### Region mod enable/disable applies live without a restart

- **Fix:** region declarations were only read by the startup loader, so enabling a region mod in
  the in-game Mods menu (or `simoder_set_mod_enabled`) persisted `state.toon` and showed the mod
  active while its region, templates and package stayed absent until a game restart. The Mods
  backend now re-applies the declaration pass when the enabled region-declaring mod set changes:
  enabling mounts the declared package and refreshes templates/claim rows; disabling unregisters
  the declaration-owned profiles and retires the mounted packages while keeping the slot and
  allocation pins for a later re-enable. Ordinary mod toggles remain a no-op for region state, and
  a still-enabled mod whose declaration fails keeps its previous profiles and reports the failure.
- **UI:** the retail launcher caches `RegionTemplates`/`PlayingRegions` at preload, so the running
  page would not list a newly mounted region. A bounded, fail-closed `region_template_refresh`
  script re-queries both through the game's own `Client.RequestGameData` binding, updates the
  launcher's caches and re-renders the Create Game carousel; region saves are never deleted.
- **Unchanged:** hot reload of a region-declaring mod's script remains refused with
  `REGION_HOT_RELOAD_REFUSED`; disable→enable (or restart) is the supported in-session edit path.
  The region-scoped Mods modal's per-region override still gates scripts/raw resources only.
- **Tests:** `region_runtime_refresh` covers enable → disable → re-enable, plain-mod toggle no-op,
  Refresh retiring a removed region mod, and the rendered template-resolution/package/profile
  state; `region_template_refresh` covers reply parsing, retry state/bounds and script invariants;
  `region_reload_guard` and `mods_refresh` stay green.

### Mixed-size region site-0 state side and region-alias ownership (Poznan playtest)

- **Root cause:** `bootstrap_intent` picked the regional site-0 state's `eco_side` from the first
  city in alphabetical order when no city extent equals the region extent. A 32 km mixed-size
  region (2/4/8 km cities, e.g. Poznan) therefore mounted its synthesized 128-side site-0 state
  unchanged while the engine expected 512 for the active 8 km city; `cEcoMap::Read` refused the
  state and the engine rebuilt an empty 512-side region state (0 units, 0 paths), so the 3D region
  view lost its region unit table (city/Great Work region units). In addition,
  `declare_schema4_template` provisioned the region environment alias on every city environment,
  so a mixed-size region's alias was shared across three profiles
  (`state_environment_owner` returned `None`) and the instance gate fell back to the active
  city's profile instead of opening on the region alias.
- **Fix:** `region_site0_side` selects the site-0 profile as the city profile whose extent equals
  the region extent, else the common profile when every city shares one, else the largest city
  profile; `bootstrap_intent.region_side` and the site-0 overlay upscale use it, and
  `declare_schema4_template` provisions the region alias only on city environments of that
  profile. Uniform-profile regions (Confluence-style 2 km, 8 km SuperFlat, shared-plot) keep
  aliasing every city environment and every existing side; mixed regions keep their region units
  when the largest city (e.g. 8 km Poznan) is active. A smaller-size city activation in a mixed
  region opens on the region alias at the region's site-0 side: in fresh region 91 the region gate
  matched the alias at 512×512 while the active city's own profile gate reported its expected
  128×128, and the 512-side site-0 state was read as-is and not rewritten (8 km -> 2 km -> 8 km:
  14 units/64 paths preserved, region view still 5 city boxes and 3 Great Work icons). No per-load
  site-0 resize is performed for the smaller city.
- **Tests:** `schema4_region_loader` (new
  `a_mixed_size_region_binds_its_site0_state_to_the_largest_city_profile` with a road-authored
  32 km 2/4/8 km fixture asserting side 128->512, alias owner, and preserved cluster units +
  EcoPathSet; 10/10), `region_bootstrap` 15 passed/1 ignored, `city_scope_gate` 8/8.

### Production MCP: automation host surface in every build (DX/AX)

- **Removed the `simoder-d3d9/game-automation` Cargo feature and its diagnostic-only split.**
  The host automation surface (semantic host table v7, owner-bound game-operation router, D3D9
  frame capture, consent store, automation scope) is now compiled into every build, including the
  production x86 `d3d9.dll`. Installing and trusting the separate MCP DevTool mod on a release
  build no longer requires a special Simoder rebuild or a second artifact; there is one production
  DLL and one build command.
- **Runtime opt-in remains the security boundary.** The automation table is off by default
  (`sandbox: false`), rejects unknown fields, and requires an explicit `automation` scope in
  `simoder/config.toon` (or `SIMODER_AUTOMATION_SANDBOX`); mutations additionally require the
  current owner/client grant, consent-store decisions and per-request admission checks. Compile-
  time feature absence was not a security boundary. MCP protocol/transport/tools and the native
  MCP DLL remain in `Simoder-DevTools-MCP`; no DevTools executable or MCP server enters Simoder.
- **Developer/authoring probes stay optional (superseded).** At this point `rt-dump`,
  `engine-hook-probe`, `surface-lane-probe`, `zoning-grid-probe` and `layer-probe` were still
  off-by-default Cargo features, and `rt-dump` enabled only shader/decoder readback support (not
  an automation feature); `layer-streaming` was removed as speculative (see the HYG-01 entry
  above). All five probe features were later removed under FLG-06 (see the "Diagnostic probe
  features removed" entry above and [ADR-0014](architecture/decisions/0014-diagnostic-seams.md)).
- **Diagnostics and docs.** Host status keeps reporting `features.gameAutomation: true` on every
  build (the automation host is present); the route-catalogue probe runs on every startup so a
  live MCP catalog can be checked against the host claim. ADR-0001, `mcp-devtool.md`,
  `native-module-boundary.md`, `hook-engine.md`, `region-engine.md` and the DevTools-MCP native
  session guide now describe the single production build semantics.
  **Migration:** remove `--features game-automation` from local build scripts and CI; the default
  release build now includes the automation host. The `game-automation` feature name no longer
  exists, so a stale flag fails the build loudly instead of silently producing a reduced artifact.

### T3 runtime-extraction symbol dictionary follow-up (FIN-05)

- **Canonical dictionary v2:** `SYMBOL_DICTIONARY_VERSION` is 2. Added the fourteen neutral
  region-prop source TGIs under `prop.resource.cape_trinity.*` (retail CapeTrinity group
  `0xC2A9C48F`; T3 extracts them from `SimCity_RegionTerrain0.package`) and the verified inner
  fields: `prop.region_brush.effect_keys`/`effect_transforms`/`effect_time`/`effect_seed`/
  `effect_intensity`, `target_heightmap`, `resolution`, `map_type`, `prop.region.forest_map_min_max`
  (`0xEFE654C7`) and the descriptor scalars `prop.region.height_half_range`/`sea_level`/`full_extent`.
  The four instance-scoped arrays emptied by neutral extraction are now named and typed (Key,
  Transform, Float, Float).
- **Schema 4 unchanged:** `RESOURCE_DICTIONARY_VERSION` remains 1 (role table, derived-cache keys
  and role diagnostics unchanged). Canonical version 2 changes the symbol/script API version and
  canonical dictionary diagnostics; there is no synthesis or extraction behavior change.
- **Unmapped gaps:** `type.egb_state` names `0x08068AED`, but the three EP1 state-template TGIs
  (`EE6D27AF:031BDB89`, `DACB5A49:031BDB87`, `DACB5A49:7439CB9C`) have no state-template resource
  category (`RESOURCE_SYMBOLS` is PROP-only) and remain documented raw-hex extraction inputs;
  unverified inner hashes (`D2F669EC`, unnamed `2FFD7EED`/`FD3D2ED9` tuning fields, descriptor
  subresource keys) stay unmapped rather than guessed.
- **Tests/docs:** `symbol_dictionary_tests` (unique names/IDs, reverse lookups, namespaces),
  `schema4_t3_symbols` (coverage vs `REGION_PROP_GAME_DATA_INSTANCES`, cleared arrays, real-data
  field types gated on `using_real_game_data`), updated version assertions, ADR-0010, format
  reference, script API and extraction module docs.

### EGB removal WP7/T3a: donor assets and authored-EGB paths removed

- **No tracked EA donor assets:** `state_donor.bin` and `region_props_donor.bin` are deleted;
  no donor-derived state or property bytes remain in the repository. The shipped-shape blocks
  are built at runtime from the user's installed game data through the shared
  `simoder_formats::GameDataProvider` and kept in process memory: the 14-record city unit
  table is normalized from `08068AED:EE6D27AF:031BDB89` base records (12 base families from
  slots 0,1,2,9,12,13,26,27,28,29,30,37) plus two generated `0x22DD0345` edge markers; the
  city/region zones stock tails are the trailing 19,844 bytes of
  `08068AED:DACB5A49:031BDB87`/`:7439CB9C`; the 14 neutral region props are extracted from
  `SimCity_RegionTerrain0.package` `00B1B104:0xC2A9C48F:<instance>` (parse, empty the four
  instance-scoped arrays `0x02A907B5`/`0x02A907B6`/`0x03A23F97`/`0x03DD8E5A`, canonical
  re-encode) and the flat-5696 water-bounds fallback is generated (15 region-prop entries total). Extraction is cached per
  configured data directory and fails closed with typed errors naming every missing TGI and
  the scanned directory; there is no embedded fallback.
- **Authored EGB dead code removed:** `authored_region.rs`, `authored_city.rs`, the authored
  `region.egb`/`city.egb` plan branches and CityBox augmentation, `patch_authored_egb_deposit_bins`,
  `encode_authored_state_prefix`, and their superseded test helpers/assertions are removed.
  Native EGB save readers (`65535` map words, sparse unit tables, v17/v18/v20) and the in-memory
  state writers remain; deleting the writers stays gated on proof that the native engine can
  create/claim/load without `08068AED` (T3b, not this stage).
- **Byte parity unchanged:** the generated donor blocks reproduce the former asset SHA-256
  pins (`a73b942e…` city units, `caab199d…` city stock, `8faac666…` region stock) and the full
  shipped city/region state pins; the 14 extracted props plus generated water bounds reproduce their shipped anchors
  (`f81e12d7…` water bounds). A per-entry SHA baseline over installed Confluence (733 entries,
  package `14c80dc3…`) and synthetic single/multi/Confluence plans showed 1900/1900 T3A-HASH
  lines identical before/after both real and synthetic runs. `SYNTHESIZER_REVISION` remains
  `schema4-synthesis-v11`.
- **Synthetic fixtures:** `tests/common/game_data.rs` builds the authored synthetic DBPF with
  the EP1 base state, the two zone-stock states and the 14 neutral region props; real-EA
  digest assertions stay gated on `using_real_game_data()`. `simoder-d3d9` shares that single
  fixture owner via `tests/common/mod.rs` (`#[path]`) and configures it in
  `schema4_region_loader`; no EA bytes are committed.
- **Tests:** `schema4_structural` 4, `schema4_region_props` 1, `schema4_state_tail` 6,
  `schema4_egb_state` 6, `schema4_egb_tables` 8, `schema4_egb_pathset` 12, `schema4_egb_plan` 5,
  `schema4_egb_plan_143` 3, `schema4_deposit_bins_152` 6, `schema4_synthesis` 11,
  `schema4_mount` 11, `schema4_multicity` 6, `schema4_cache_writer` 9, `schema4_loader_bridge` 5,
  `schema4_surface_parity` 3, `schema4_game_data` 1, `schema4_authored_region` 2,
  `schema4_authored_citybox` 5, `schema4_rule_matrix` 1, `schema4_ep1_city` 6,
  `schema4_ep1_plan` 5+1 ignored, `schema4_transport` 9, `schema4_transport_synthesis` 10,
  `schema4_claim_map` 6, `schema4_eco` 7, `schema4_connectivity` 9, `schema4_trade_routes` 8,
  `schema4_tiles` 7, `schema4_region_format` 9, `schema4_region_rasters` 8, `schema4_region_rules` 7,
  `simoder-mods --lib` 37; synthetic (`SIMODER_TEST_FORCE_SYNTHETIC=1`) repeats the state/EGB/plan/
  structural/region-prop/mount/synthesis suites; `simoder-d3d9` `schema4_region_loader` 9,
  `region_bootstrap` 15+1 ignored, `region_declarations` 11, `region_reload_guard` 3 real and
  synthetic. Stale package-count assertions in `schema4_great_works`/`schema4_map_geometry`/
  `schema4_raster_extension` now compare against `Delivery::Package` entries (overlay states are
  not in the DBPF package), and the pre-existing `schema4_region_loader` terrain assertion now
  expects the authored zero height field.
- **Docs/notices:** `THIRD_PARTY_NOTICES.md`, `tools/region_units/README.md`, ADR-0004 and this
  changelog record the runtime sources and the resolved debt; T3a removes the dead
  authored input paths and donor assets while T3b remains documented as gated.

### Region-view city and Great Work markers for default-key regions

- **Root cause (Poznan playtest, PO feedback 2026-12-23):** the region view creates its city and
  Great Work items from the active city-state CityBox (`0xEAD38A03`) and Great Work proxy
  (`0x32324E80`) units: `7CCC548C.js` `PreloadData`/`UpdateRegionViewList` query each
  `regionViewUnits` entry's `0x29BFE583` bin through `kResourceRegionalBoxUniqueID`, use the
  returned amount as `mRegionViewItems` key / `mRegionalBoxID`, and then look up
  `mRegionData.mBoxes`, `mCityDefaultData.cities`, `mRegionUnitsLookup` and `mGreatWorksRegional`.
  Native `GB::ReadBins` clamps bin values at or above `1_000_000` to `1000000`. The units were
  present in every Poznan city state (five CityBox slots `2..=6`, bins = city uids
  `1397555209..=1397555213`; three GW proxies slots `7..=9`, bins = GW uids
  `1397555214..=1397555216`; region site-0 had five `CLUSTER_GW0`, three `GW_SITE` and six
  `GW_AUX` records), and their relative positions were correct, but the default allocation base
  `0x534D_0000` put every site uid at or above the clamp. Every city/GW bin queried as `1000000`,
  collapsing all eight region-view items onto one key while `mBoxes` stayed keyed by the real
  `1397555209..` uids, so the region view showed terrain/roads but no city markers, buttons,
  labels or Great Work markers. The claim card worked because the launcher/claim overlay uses the
  allocated uid directly, not the clamped bin. This is the high-uid custom-region clamp gap
  recorded in `NATIVE-STATE-PATH.md` §2 U6 and the earlier fresh-allocation gap; the region-view
  Great Work fix (above) only covered retail-pinned low-uid regions.
- **Fix:** unpinned city uids and Great Work slot uids are now allocated by default in the native
  region-view box range from `REGION_VIEW_BOX_UID_BASE = 1026` up to
  `REGION_VIEW_BOX_UID_LIMIT = 1_000_000` (globally unique within the batch): a fresh five-city
  three-Great-Work region gets cities `1026..=1030` and slots `1031..=1033`; a fresh shared-plot
  Confluence gets `1026..=1030` and Great Work `1032` without pre-seeded pins (closing the
  fresh-allocation gap). City environments stay at `SIMODER_ENVIRONMENT_BASE = 0x534D0000` and
  internal EGB unit uids stay in `0x6000_0000 + slot * 512`. A region with an existing high
  (`0x534D0000+`) city pin is a legacy region: its pins are kept, its remaining city/Great Work
  uids stay high, and its region view stays clamped (behaviour-compatible, no silent remap). When
  a batch contains a shared-plot region, the low block `[1024, SHARED_PLOT_LOW_UID_BLOCK_END =
  16384)` is reserved for its table (anchors, Great Work, generated regular/tail/singleton uids)
  and every other region starts its low uids at `16384`, so a non-shared low region can never
  equal a generated shared-plot uid (F-11: e.g. Confluence slot 13 `1037`). The default
  `SynthesisBinding::defaults_for`, structural city-list/binding payloads, trade-table defaults
  and Great Work validation placeholders all follow the same low default; `SIMODER_CITY_UID_BASE`
  remains exported as the legacy high base for old pins.
- **Offline evidence:** ignored investigation evidence decodes save region 89
  (`<save>/89/0` + five city states): CityBox/GW-proxy bins and region cluster/GW-site uids are
  the high allocated uids `1397555209..=1397555216`; `GB::ReadBins` clamp to `1000000` was
  verified live on the earlier region-75 probe (`0x29BFE583` bin `1397555209` → query `1000000`;
  region 76 with low `1026..=1030` + `1032` resolved every item). No live deploy or PID 37608
  interaction was performed for this change; a fresh region is required to verify live because
  existing high pins are preserved.
- **Docs/contract:** [region mods](formats/region-mods.md) allocation table, site-uid and
  region-view sections; [region authoring](guides/region-authoring.md) save-compatibility/Great
  Work site-uid notes; [ADR-0004](architecture/decisions/0004-regional-mods-format.md) default
  uid base; allocation module/site-uid rustdoc.
- **Tests:** `schema4_allocation` 26/26 (fresh default `1026..` cities and `1031..=1033` slots;
  fresh shared-plot `1026..=1030` + `1032` with a non-shared region at `16384..`; legacy high-pin
  region keeps high siblings; low-pin slot placement and anchor-range/occupancy refusals).
  `schema4_shared_plot_low_uid` 3/3 (fresh shared-plot mount now low `1026..=1030` + `1032`);
  `schema4_region_view_uids` (new) checks fresh mount CityBox/GW-proxy `0x29BFE583` bins and
  region cluster/GW-site uids stay below the clamp for a five-city three-Great-Work region.
- **Residuals:** legacy high-pinned regions stay clamped (a fresh region is required; no silent
  remap); a shared-plot table whose generated uids exceed `SHARED_PLOT_LOW_UID_BLOCK_END` is
  outside the reserved block; regions without `routes.toml` keep the donor fallback city tail
  (one donor CityBox per city state), so multi-city region-view items require authored roads.

### City EcoMap terrain and water-depth rows are north-up (Poznan dock/bridge feedback) — superseded by R6c/R6l

**Superseded.** The north-first row reversal described below was withdrawn in R6l: live city renders showed the reversed terrain EcoMap mirrored against the region F0/ED (river discontinuity at the plot boundary), so synthesized city-state EcoMap terrain, water-depth, forest and soil layers are **south-first** again (see the R6c entry at the top of this changelog).

- **Root cause:** authored `height.png`/`terrain.png` and the city F0 payload are south-first
  (row 0 = south, matching the engine F0 sampler), but native city-state EcoMap layers are
  north-first: EP1 bootstrap `0x6F9F6AB3` equals a north-up height raster.
  `city_state_maps_with_terrain` copied the south-first words directly into `0x6F9F6AB3` and
  derived `0xAB4A0EA0` (`max(0, 4880 - terrain)`) from them, so the rendered terrain and water
  were mirrored in y against F0, routes and dock SnapPoints. Deposit masks and the static water/oil
  base layers are authored north-first and were already correct.
- **Host (`simoder-mods`):** `city_state_maps_with_terrain` now reverses the rows of the F0
  south-first terrain words for the terrain and water-depth EcoMap layers only; F0, region F0/ED
  rasters and the north-first masks are unchanged. The EP1 bootstrap overlay path consumes the same
  builder output, so its declared terrain and water depth are north-up as well.
- **Docs/contract:** [region mods](formats/region-mods.md) stock city EcoMap paragraph documents
  the F0 south-first vs EcoMap north-first row order.
- **Tests:** `schema4_state::city_state_maps_apply_authored_terrain_layer` (row reversal, water
  depth from north-up terrain, masks not reversed);
  `schema4_ep1_plan::city_ecomap_terrain_is_north_up_while_f0_stays_south_first` (end-to-end
  row-banded height: F0 stays south-first, EcoMap terrain/water-depth north-up).

### Claim-card rail/shipping access from region transport data (Poznan feedback)

- **Host (`simoder-d3d9`):** the claim overlay (`region_engine::claim_ratings`) no longer hard-codes
  `rail: "false"` / `shipping: "false"`. `city_transport_access` derives them from the validated
  region data: a city's plot box (region-map centre expanded by its declared width/height) gets
  `rail: "true"` when an authored `[[rail]]` path intersects it (mapped OSM rail or a planned
  `rail-b` access spur, so all five Poznan cities), and `shipping: "true"` when an authored
  `[[waterways]]` path intersects it (the Warta through Poznan and Lubon only). No city name is
  special-cased; regions without roads or map entries keep `"false"`. The overlay content
  fingerprint includes both flags so a cache/registry refresh picks up transport changes, and
  `simcity_get_region_metadata` exposes the resolved booleans beside each city's deposits.
- **Tests:** `claim_ratings` adds a QuickJS registry assertion for mixed rail/shipping rows and a
  geometry test covering segments crossing a plot with both endpoints outside, route/plot misses,
  boundary contact and both-indicator access; the existing overlay and full `simoder-d3d9` lib
  tests stay green.

### Region-view Great Work site uids stay in the native box-id range

- **Root cause:** the native region view resolves a city-state unit's `0x29BFE583` site bin
  through `kResourceRegionalBoxUniqueID` and clamps values at or above `1_000_000` to the
  `1000000` placeholder. Retail Confluence binds its Great Work slot to the retail region-unit uid
  `1032` (slot 8, `1024 + slot`), so `mRegionViewItems`/`mRegionUnitsLookup` key `1032`,
  `mConnectedUnits` and the GW highlight ring resolve; the allocator instead handed a retail-pinned
  region the Simoder namespace uid `0x534D_0009` (`1397555209`), which clamped to `1000000`
  (GW item key `1000000`, `regionalUnitRef:null`, ring drawn at a fallback spot).
- **Fix:** low-uid regions (every city uid below `REGION_VIEW_BOX_UID_LIMIT = 1_000_000`) allocate
  their Great Work slot uids in the same low box-id range. Shared-plot regions use the retail
  region-unit slot uid `1024 + slot` (`shared_plot_great_work_slot_uid`; Confluence `N=5`,
  Great Work slot `N+3 = 8` → `1032`) and refuse the region (`shared-plot-uid`) if that slot
  uid is occupied, the Great Work count is not one, or a low anchor uid falls outside the retail
  anchor range `1026..=1024 + N + 2` (the next low uid `1033` is the table's slot 9 route
  controller, so substituting it would duplicate a uid and fail synthesis); other low-uid regions
  take the next free box uids after their city uids (Caspiar six-city `1026..=1031` → `1032`,
  `1033`) and never fall back to the Simoder range. **Pin precondition:** the allocator does not
  pin retail city uids itself; low uids require persisted low pins (the installed
  `allocation-state.toon` pins `confluence-s4/city-1026..=city-1030`). With a fresh allocation
  state a shared-plot region takes the `SIMODER_CITY_UID_BASE` namespace, so the region view
  still clamps it (fresh-allocation gap, owner: lead). Unpinned/custom regions keep the existing
  `SIMODER_CITY_UID_BASE` allocation and its tests.
- **Live A/B (2026-12-23, regions 69 vs 75):** retail VanillaTest 69 keys `1026..=1030, 1032` with
  `lookup[1032] = {local 7,0; regional 8,0}` and the GW ring centred on the GW icon; mod
  ConfluenceReal 75 (pre-fix, build `267d8062`) keyed `1000000` with `regionalUnitRef:null` and
  the ring unprojecting to world ≈`(-8, 8241)` (the nominal fallback point `(0, 8192)`). A fresh
  OverlayProbe region (76, game-automation build `51428098`, which also carries the EP1 and
  transport merges) verified the fix live: `mRegionViewItems` keys `1026..=1030, 1032`,
  `lookup[1032] = {local 7,0; regional 8,0}`, `mGreatWorksRegional[1032]` / `mGreatWorksLocal[7,0]`,
  `mConnectedUnits` includes `1032`, the ring is drawn on the GW icon/terrain (the `(0, 8192)`
  fallback location is empty sea) and the pre-fix ghost city-box outlines are gone. The ghost
  outlines were present in pre-EP1 region 75 and absent in fresh region 76; because region 76 also
  includes the EP1/transport changes, that attribution is empirical and not an isolated A/B.
- **Docs/contract:** [region mods](formats/region-mods.md) site-uid and region-view sections;
  the high-uid custom-region clamp remains recorded as a gap.
- **Tests:** `schema4_allocation` (`low_pinned_shared_plot_great_work_takes_the_retail_slot_uid`,
  `low_pinned_shared_plot_refuses_an_occupied_retail_slot_uid`,
  `low_pinned_shared_plot_refuses_an_anchor_outside_the_retail_anchor_range`,
  `low_pinned_non_shared_plot_great_works_take_the_next_free_low_uids`,
  `low_pinned_non_shared_plot_great_work_never_falls_back_to_the_simoder_range`,
  `shared_plot_requires_exactly_one_great_work`,
  `shared_plot_great_work_slot_uid_rejects_a_later_index`,
  `low_uid_exhaustion_reports_the_region_view_box_limit`);
  `schema4_shared_plot_low_uid` (allocated low-uid plan: 157 records/158 slots, slot 8 uid 1032,
  slot 9 route controller uid 1033, next_uid 1183; mount `shared_plot` flag wiring, occupied-uid
  refusal and fresh-allocation gap; colliding GW/anchor uid fails closed in the unit table).

### Regional transport contract: road entry classes, rail and waterways

- **Road classes (`[[roads]]` `class`):** the single symbolic→native table
  `schema4::transport::TRANSPORT_ENTRIES` now pins all seven Confluence 69 road entries: `highway`
  (`017A430A`, default), `bridge` (`4CB8F48E`), `ramp` (`5203387D`), `access` (`173E62C1`), `stub`
  (`7BCA0112`), `city-spur` (`6F3F4505`) and `great-works-access` (`BFE01791`). `connector` stays
  a legacy alias encoding as `017A430A`; mod files never carry raw hex ids and unknown classes fail
  closed as `invalid-road-network`. Every road class participates equally in road-graph
  connectivity, the edge-marker trail, Great Work attachment and trade, and entry ids survive into
  the region and city EcoPathSet path records (they no longer collapse to `017A430A`). **Portal
  attachability is one predicate** (`transport::is_portal_attachable_entry`): only
  `highway`/`connector`, `bridge`, `ramp` and `stub` can host a `[[portals]]` entry or a derived
  portal; `access`, `city-spur` and `great-works-access` stay full road segments but cannot host
  a portal. EcoPathSet entry ids are owned by `schema4::transport::TRANSPORT_ENTRIES` (no
  `symbol_dictionary` path-entry category exists; `routes.toml` stays symbolic).
- **Rail and waterways:** new additive `[[rail]]` (`rail-a` `7B7A0394`, `rail-b` `6F140E38`,
  `rail-c` `C24E2FF4`, `rail-d` `5509DDA9`) and `[[waterways]]` (`water-a` `04F90CCD`, `water-b`
  `F2C46AA3`, `water-c` `B6D30176`) sections with `id`/`class`/`points`. Names are Simoder
  authoring roles mapped from the Confluence 69 entries (documented as such; not EA-official
  semantics). They require at least one `[[roads]]` entry and `[map]`, use the transport path
  coordinate/point/id rules, and never affect road connectivity, portals, edge markers, Great Work attachment,
  trade or unit tables.
- **Global `order` and per-path `zMeters`:** `order` (`0..=4095`, optional, unique across
  roads + rail + waterways, all-or-none, may mix modes) preserves retail path order so a
  converted Confluence set emits paths in exact `path_slot == order` order when every path is a
  junction-free chain; without `order` paths emit roads → rail → waterways in declaration order.
  `zMeters` (`-4096..=4096`, finite, optional) is a per-path constant elevation: roads default to
  the road graph elevation (`-846`), rail to `-858`, waterways to `-863`. Default basis: `-863` is
  the retail Confluence 69 water mean (`-863.12` m); `-858` for rail is a Simoder convention for
  the low rail paths (retail rail mean ~`-824` m because bridge/trestle paths sit higher). Shared
  2D vertices weld
  within one mode and take the first emitted path's `z`; portal/edge-marker/Great Work/unit z stays
  the road elevation (per-point z is not authorable).
- **Synthesis:** `RoadNetwork::from_transport` (and `RoadNetwork::from_roads` wrapper) welds roads
  by 2D XY within the road mode and rail/water only within their own mode, emits all paths in
  order with exact native entry ids, smooth tangents and city `-origin` translation, and keeps
  `RegionRoads`, `RegionalEgbInput` and the `plan.rs` hook carrying `rail`/`waterways`/`order`/
  `zMeters`. Roads-only `highway`/`connector` mods without the new fields stay byte-identical and a
  committed test pins the base `efdd21df` region/city EcoPathSet SHA-256. The city edge-marker trail
  follows **every road class** (including `access`/`stub`/`city-spur`/`great-works-access`),
  so Confluence-style hubs whose road leaves the box through an access piece or a stub + city spur
  place their edge markers. Marker **rotation** follows the exit-trail segment carrying the marker
  toward the city border (any class), so a bent non-attachable exit uses its own heading instead of
  a distant attachable segment's; an outside portal points back toward the border entry.
- **Validation (`invalid-road-network`):** missing `[map]` with any transport path; rail/waterways
  without a road; unknown/missing class; unsafe or duplicate id across all three sections; points
  with fewer than two entries, non-finite/out-of-region coordinates or duplicate consecutive points;
  `order` outside `0..=4095`, duplicate `order` or partial (non-all-or-none) `order`; non-finite or
  out-of-range `zMeters` (synthesis `from_transport` re-checks the same order range/uniqueness and
  z bounds through shared rules). Authored `[[portals]]` must lie within 1 m of a
  **portal-attachable** road segment/vertex: a portal on `access`, `city-spur` or
  `great-works-access` is rejected with `invalid-road-network` naming the class; a derived portal
  uses the nearest portal-attachable road within 4096 m (closer non-attachable roads are skipped).
  Rail/water border-band endpoints never derive edge markers or mark a component external.
  Existing edge-marker/trade validations are unchanged.
- **Confluence 69 coverage:** a local 81-path proposal (28 road, 36 rail, 17 water; retail order
  0–14 road, 15–31 water, 32–67 rail, 68–80 road; one out-of-region water point clamped to the
  region boundary) validates and plans end to end — region state and all five generic 2 km city
  states carry 81 paths in retail order with the retail entry histogram; EP1-bootstrap shared-plot
  cities keep their runtime EP1 city path set (existing behavior). One destination-hub road portal
  per city remains the contract; the retail four-portals-per-city and rail/boat/air portals remain
  gaps.
- **Tests:** `schema4_transport` (9 tests: classes/entry-table/isolation, global and in-section
  duplicate `order`, `zMeters`, ids, geometry, road requirement, authored portal attachability on
  every class, derived portal selection/skip) and `schema4_transport_synthesis` (10 tests: mixed
  13-path order/entry/z/translation, rail/water unit invariance, all-class `from_transport` + city
  translation, junction/order/2D-weld, error cases incl. z bounds and in-section duplicates,
  roads-only pre-transport golden bytes, rail/water border-band isolation, direct
  `check_connectivity` portal attachability, conditional local Confluence 81-path validate+plan).
  New `schema4_ep1_plan` test builds a committed synthetic 81-path (28 road / 36 rail / 17 water,
  all 14 entries, retail order 0..=80) Confluence-shaped region and asserts the region state
  carries 81 paths while the five EP1 city states keep their bootstrap path counts; the installed
  Confluence test still asserts the installed 81-path region plan. Unit tests pin the entry-table
  provenance (`retail_role`/`open_scp_name`/counts), the single-owner portal predicate, the edge-marker
  walk through `access`/`stub` and `city-spur`, bent-access rotation and outside-portal rotation.
  Existing `schema4_connectivity`,
  `schema4_egb_fixtures`, `schema4_egb_fixtures_b`, `schema4_egb_pathset`,
  `schema4_egb_pathset_native`, `schema4_egb_state`, `schema4_egb_plan_143`,
  `schema4_rule_matrix`, `schema4_trade_routes`, shared-plot/EP1 suites stayed green.
- **Docs:** [region mods](formats/region-mods.md), [region authoring](guides/region-authoring.md)
  and ADR-0004 document the entry table, classes, `order`/`zMeters`, elevation limitation and
  remaining gaps.

### Derived region cache is receipt-only — no `.package` in cache

- **Breaking (cache/product):** the Schema 4 derived cache no longer persists a DBPF
  `region.package`. `<mods>/cache/regions/<mod-id>/<cache-key-digest>/` holds only `manifest.json`
  (`DERIVED_CACHE_SCHEMA` = `simoder.region-cache.v4`); the synthesized package is rebuilt in
  memory by synthesis and mounted from memory (`DeclaredRegionPackageSource::Memory` through
  `InMemoryIStream`), never read back from a cache file. No `.package`/`.scmod` file is written,
  cached or required by the derived-cache path.
- **Migration:** a retired v3 cache of ours under the same key is healed by removing its
  `region.package` only when the file matches the v3 receipt's own digest/size, then writing the
  v4 receipt; an unproven `.package` under the active key stays a fail-closed `Conflict`. Older
  key/layout directories remain untouched and unread.
- **Declaration/resource label:** `derived_package_label`/`DERIVED_PACKAGE_NAME` are replaced by
  `derived_cache_label`/`DERIVED_CACHE_LABEL_FILE_NAME`, naming `…/manifest.json`.
- **Tests:** `schema4_cache_writer` (8), `schema4_mount`, `schema4_synthesis`, `schema4_loader_bridge`,
  d3d9 `schema4_region_loader` and `region_bootstrap` cover receipt-only layout, no-`.package`
  proof, v3 migration and in-memory mounting.

### Shared-plot region-unit declarations (EGB removal WP1/WP2)

- **Declarations replace authored region unit data:** a shared-plot region may ship a strict
  `regions/<r>/shared-plot.toml` (city anchors/controllers, road markers, ordered pair approaches
  with per-pair marker height `pairZ`, road-aux tails, Great Work binding). The plan hook
  (`synthesis/shared_plot_plan.rs`) turns it into a `SharedPlotDescriptor` and replaces the region
  unit table with the WP1 shared-plot builder; it requires a validated `[map]` and `routes.toml`,
  binds every city/Great Work to the region and fails closed with the new rule `invalid-shared-plot`
  (`RuleId::InvalidSharedPlot`). Pair-marker Z is carried per ordered pair (`pairZ`; default
  `230.0`, retail 69 `231.5`/`243.5`), so the builder no longer assumes a single height. The
  declaration contains no EA unit-record bytes or raw unit-family ids; the retail-extract-to-TOML
  converter is test/authoring support (`tests/common/shared_plot_extract.rs`), not shipped in
  `simoder-mods`. Regions without the file keep the legacy path.
- **WP1 fix:** the singleton slot hole is absolute slot 153 only; small shapes stay contiguous.
- **Tests:** `schema4_egb_shared_plot` (4) and `schema4_egb_shared_plot_plan` (5 + 1 ignored) cover
  the tracked EA-byte-free Confluence-5 declaration → plan hook → 157-record/158-slot manifest
  parity in CI, per-pair marker Z (230.0/231.5/243.5), declaration validation (missing `[map]`/
  `routes.toml`, `pairZ`, control-word range) and a 1-city plan hook. The retail-69
  extract→declaration round-trip test is `#[ignore]`d and requires the local ignored
  ignored investigation evidence (NOT_RUN in CI);
  run it with `SIMODER_WRITE_SHARED_PLOT_FIXTURE=1` to regenerate the tracked fixtures.
  `schema4_rule_matrix` covers `invalid-shared-plot` (29 RuleIds).

### EP1 runtime city bootstrap states for Confluence shared-plot regions

- **Confluence shape requires the EP1 seed (fail closed):** a shared-plot region with five cities,
  five 2 km boxes, five `[map.cities]` rows and one Great Work is Confluence-shaped; planning now
  REQUIRES the five runtime **EP1 bootstrap city states** from the installed
  `SimCityDataEP1.package` (`0xEE6D27AF`, instances `031BDB87`/`031BDB86`/`031BDB89`/`031BDB88`/
  `021BDA2E`, retail city order 1026..=1030). Missing/invalid extraction, an unmatched or ambiguous
  CityBox layout, missing anchor ratings/zone tiers or a moved Great Work fail closed with
  `SynthesisError::Ep1CityBootstrap` naming the city/layout/pair/marker; the old fallback for
  near-matching Confluence layouts is removed. Only genuinely non-Confluence regions keep the
  generic synthesized city states and mask-projected anchor ratings: a region without a shared-plot
  declaration, or a shared-plot region whose city count or box extent differs from five 2 km boxes.
  Every shared-plot region must declare exactly one Great Work (`[[greatWorks]]` plus one
  `[[map.greatWorks]]` slot), so any other Great Work count is validation-rejected
  (`invalid-shared-plot`) rather than falling back. Non-shared-plot regions are unchanged.
- **Applicability geometry (fail closed):** declared city anchors must equal the EP1/retail
  Confluence anchor positions and `anchorZ`; `routeControllerZ` must match the EP1 route
  controller; the declared Great Work must equal the EP1 Great Work derived from each state's
  `0x32324E80` proxy + city anchor (`(-1536,2560) + (4220,213) = (2684,2773)` for city 1026);
  every resolved route portal must be the city's EP1 destination hub; shared-plot pairs must match
  the EP1 trade hub family, `pairZ`/hub Z and the road/rail/boat marker positions+rotations;
  approaches (`E5B99030`), junctions (`CDC29DB0`), the single interchange (`30360939`/`34BC8B2A`)
  and `roadAuxTail` (`53EC1697`) must match the EP1 markers. Translated layouts, custom portals, a
  moved Great Work position, and changed anchor/controller/pair/marker Z fail closed. Residual
  limits: region-level road polylines (curves, rail and water paths) are not embedded in the EP1
  city states and are not compared, so custom road shapes that keep every portal at its EP1
  destination hub stay compatible; the EP1 EcoPathSet, zones bytes and portal rotations stay
  retail. Beyond the validated anchor position/`anchorZ` and `routeControllerZ`, Great Work fields
  (`zMeters`, `rotation`, `accessPosition`, `accessRotation`, `componentCities`), pair/aux control
  words, city `active`/anchor `EAFB3FE5` and controller/anchor non-Z fields are declaration-owned
  and built into the region units without comparison against the EP1 city-state `0x32324E80`
  proxy or `0x8C214A11` link; a declaration changing only `zMeters`/`rotation`/`accessPosition`/
  `accessRotation` still plans while those city-state units stay retail. Validation against the EP1
  proxy/link is deferred (owner: schema4 synthesis; trigger: Great Work city-state/proxy divergence
  matters or authoring exposes these fields). Tracked EP1 data has proxy Z == `zMeters` and link
  position == `accessPosition`; the synthetic fixture puts the link at the Great Work centre, a
  known test gap. Only the v17 bootstrap states are used (a played v20 state is not).
- **Rewrite:** the state header environment/ticks/next_uid, site bins and CityBox/internal unit uids
  take the plan's allocated city/site identities (reserved city uid block or an unreserved
  consecutive base), the region-spaced data view moves to the declared city centre, authored
  terrain and mask-backed deposits/static bases override the bootstrap maps, and water depth is
  always recomputed as `max(0, 4880 - terrain)`. Bootstrap-only layers (forest, soil, wind and
  unmasked deposits/static bases), the raw highway path set and the zones stock tiers are kept.
- **Anchors and zone tiers:** shared-plot anchors of a matched city take its EP1 region-anchor
  retail deposit ratings (coal, ore, oil and the anchor-only water rating); each state's zones
  Global Resource Bin deposit tiers are cross-checked against the anchor coal/ore/oil ratings and a
  mismatch fails closed.
- **Extraction, cost and skipped tails:** the five city states are parsed only for Confluence-shaped
  regions (`confluence_city_states`/`confluence_templates`; non-Confluence shared-plot regions load
  only the three shape states); the Confluence plan reads shape + city states through one provider
  open and skips the per-city synthesized tail construction/gates that the EP1 states replace (a
  1027 destination hub outside its 2 km box plans without the discarded edge-marker gate). Measured
  on the dev machine in debug: cold extraction ~0.41 s (baseline ~0.42 s with the states bundled
  unconditionally), best-of-5 plan ~1.7 s on the synthetic 5x2 km fixture (baseline ~1.76 s; the
  33-map encode/gzip dominates); `schema4_ep1_plan --ignored bench_ep1_plan_cost` prints the numbers.
- **Code layout and cache:** EP1 logic is split into
  `synthesis/ep1_city/{mod,parse,layout,geometry/{mod,ports,markers},rewrite}.rs` (parsing, layout
  matching, geometry applicability, rewrite); `global_bins::city_zones_stock_slice` is the single
  owner of zones framing. `SYNTHESIZER_REVISION` is bumped to `schema4-synthesis-v11` covering the
  payload changes since v10: shared-plot region units + anchor declarations, height-driven terrain
  EcoMap, water-depth/static water-oil bases, edge-marker placement, the transport road/rail/water
  network emission, and these EP1 city states/anchor ratings.
- **Tests:** `schema4_ep1_city` (real/synthetic extraction, missing/corrupt-state fail-closed,
  match/rewrite, reordered declared cities, unmapped-uid rejection) and `schema4_ep1_plan`
  (end-to-end EP1 plan with the transport routes, 12 fail-closed layout/geometry mutation cases,
  4-city non-Confluence fallback with mask-projected anchors, installed Confluence mod validation +
  plan, ignored perf benchmark); the synthetic `schema4_game_data` package builds 37/38-unit city
  states and EP1 region anchors/controllers/road-aux from the tracked declaration.

### Authored `.egb` removed from Schema 4 mods (EGB removal WP4)

- **Breaking (format surface):** Schema 4 mods never ship authored EcoGame state. The validator now
  rejects any `*.egb` file anywhere in the mod folder (including `regions/<r>/region.egb` and
  `cities/<c>/city.egb`) mod-wide with the new stable rule `disallowed-egb` (`RuleId::DisallowedEgb`),
  naming the mod-relative file and explaining that state is synthesized from declarations. A
  present `.egb` is never accepted, silently ignored or replaced by a fallback; declarations
  (`region.toml`, `city.toml`, rasters, `routes.toml`) remain the canonical input and 2/4/8/32 km
  city states synthesize from them.
- **Tests:** `schema4_rule_matrix` covers `disallowed-egb` and `invalid-shared-plot` (29 RuleIds); `schema4_authored_region`
  and `schema4_egb_plan` assert validator rejection for `region.egb`/`city.egb`; schema4 fixtures
  (`synthesis`, `eco`, `claim_map`, `multicity`, `loader_bridge`, `egb_plan_143`, d3d9
  `schema4_region_loader`) no longer ship authored `.egb` files.
- **Docs:** [region mods](formats/region-mods.md), [region authoring guide](guides/region-authoring.md)
  and ADR-0004 describe the declaration-only state input and the `disallowed-egb` rule.
- **Cache:** `SYNTHESIZER_REVISION` is bumped to `schema4-synthesis-v10` so caches produced while
  authored `.egb` state was still accepted are re-keyed; derived bytes for mods without `.egb` are
  unchanged.

### Per-city terrain F0 selection via the city environment map index

- **Fix:** each city environment prop (`00B1B104:<city env>:494F8678`) now writes the city's
  0-based index in canonical city-list order into `1B53D525` (`prop.city_environment.value`,
  Int32) instead of a constant `0`. Native `cTerrainGfx` setup (RVA `0x007F0B40`) reads that
  field from the active city environment as the city terrain map index, so the constant `0` made
  every multi-city custom region render city 0's F0/terrain tile (for example Confluence
  1026/Brakeman) for every loaded city while physics/HUD used the loaded city; retail Confluence
  carries `0..4` for its five city environment groups. `city_environment_payload` now takes the
  city index and `SYNTHESIZER_REVISION` is bumped to `schema4-synthesis-v8`, re-keying affected
  multi-city caches.
- **Tests:** `schema4_multicity` asserts each emitted `city.environment` payload decodes
  `1B53D525` to its city-list index; the single-city parity digests are unchanged (index `0`).
- **Region group derivation and authored state conversion:** `RetailTemplate::region_group()`
   now derives the region-scope group as `fnv1_lower(region_numeric_id)` (the shipped identity
   still resolves to `0x6BEC5DFF` because `fnv1_lower("1840525230")` coincides), so region F0/ED
   tiles, region props, the region descriptor, region state headers and aliases follow each
   custom region instead of one fixed group. (The authored `region.egb`/`city.egb` conversion
   described here was removed from the mod input surface by the EGB-removal WP4 change above:
   any `*.egb` in a mod is now rejected with `disallowed-egb`; see [region mods](formats/region-mods.md).)
   `schema4-synthesis-v8` covers these derived-byte changes as well as the F0 index.
- **Claim-map coordinates:** retail declaration `boxes`, `map.cities` and
   `map.greatWorks` x/y now keep canonical region-space metres for regions up to the launcher's
   16 km frame (`2/4/8 km x1`; the previous fixed-frame formula scaled every extent by
   `16384 / regionExtent`, doubling an 8 km region) and downscale by `16384 / regionExtent` only
   above 16 km (`32 km x0.5`), rounded to integers. The 16 km frame is the retail identity anchor;
   scaling 8 km coordinates x2 made cities miss their regional anchor and fall back to the first
   region city. `mapGeometry`, the city-list `F01DE4B1` and the region EGB keep canonical metres.
   Tests: `schema4_claim_map`.

### Region-map marker sizes proportional to the real city/region footprint

- **Fix:** custom-template region-map markers above the vanilla footprint now follow the city's
  real footprint fraction of the region instead of the anchored linear rule: the target is
  `round(mTargetWidth * widthFraction)` by `round(mTargetHeight * heightFraction)` per axis, with
  no retail anchor on those axes. An 8 km city in an 8 km region (100%) covers the `1000x562`
  map; in a 16 km region (50%) it is `500x281`; in a 32 km region (25%) `250x141`; a 4 km city
  in an 8 km region (50%) is `500x281`; non-square city/region footprints scale each axis
  independently (a mixed `0.125 x 0.5` footprint is `125x281`). Per PO decision, a marker whose
  width and height footprints are both at or below `0.125` (2 km in a 16 km region or smaller)
  keeps the retail `100x64` marker untouched (retail art, full opacity, no hover or selection
  behaviour); a zero footprint on either axis, or a non-positive effective target (after the map
  target falls back to the 1280x720 isometric template), is the same retail fallback. Retail
  templates (no footprint row) are still untouched. The selected `_Zoom` slice follows the
  proportional marker target (`500x281`, `250x141`), and retail/fallback/mod/opt-out markers keep
  the retail `250x175` zoom slice. `simoderIconScale` and `VANILLA_CITY_FOOTPRINT_COMPLEMENT` are
  replaced by `simoderIconTarget` and `simoderIconScaleNeeded`; `VANILLA_CITY_FOOTPRINT_FRACTION =
  0.125` remains the retail threshold.
- **Tests:** `map_icon_scale` (30) covers `city_footprint` for 8/16/32 km and non-square extents,
  proportional targets above 0.125 (`0.5`, `0.25`, `0.5x0.25`, `0.125x0.5`), vanilla/smaller
  retail fallback (`0.125`, `0.0625`) and zero/single-axis fallback, missing map target falling
  back to the 1280x720 template then retail, dense 8 km claimed art at a quarter footprint
  (`250x141`), selection `250x141`/`500x281`, vanilla/smaller selection staying retail and not
  hiding, and the retail/fallback/mod/opt-out paths.

### Shared region alias scope isolation, city-phase restoration and state-block constant re-assert

- **Render/stamp gate split:** the four `cTerrainPage::StampTheMaps` write-back stubs
  (`StampHalf`, `StampWidth`, `StampAlignX`, `StampAlignY`) now emit the new
  `stubs::emit_render_city_gate` instead of sharing `emit_city_gate` with the state/tile-read
  stubs. The render gate accepts the active custom profile's own environment, its unique alias,
  and its declared-region alias published in the new
  `ActiveRegionScalars::render_alias_environment` word, including the shared donor alias
  `0x6BEC5DFF` and a fresh `128`-side region state. `RegionEnvironmentRegistry::refresh_active`
  owns that scalar and clears/re-derives it on every active-profile change or clear; it never
  re-publishes `alternate_environment_id`, changes `active_env`/`city_scope`/`CHUNK_SPACE`/
  `REGION_UV`, or opens the state-read gate for the shared alias (the fail-closed
  `SharedAliasSiteLayout::Retail` behavior for `saved_side == 128` is unchanged). The state-read
  stubs keep their exact gate bytes; `emit_city_gate` is unchanged. `CreatePixelShaderCache` also
  stayed a profile-armed cold selector and `OriginalHeightSamplerCall` stayed on the state gate
  (placement coordinate converter, not render-only). Compile-time size/offset assertions pin the
  `ActiveRegionScalars` layout (128 bytes; gate words at `96/104/112/116/120`).
- **Forest top-down render-target invalidation:** `region_engine::forest_rt` owns the
  pure dirty-marking decision and a context generation bumped by
  `adopt_state_environment_from_state_header` on every `cEcoGame::InitGame`. Two verified
  loader-owned entry detours (`TerrainForestTopDownTextures`, RVA `0x007F_FEF0`; `TerrainPageUpdate`,
  RVA `0x0080_C0C0`) mark active `cTerrainPage` dirty bytes (`page+0x54`, Windows live-code offset):
  the forest pass applies a pending context generation once, and the page-update detour marks a
  page leaving load stage `7`, so `cTerrainPage::Update` drives stage `9 → 5 → StampTheMaps → 8 →
  clearing EcoMapUpdate` and a recycled slot can never keep a stale canopy. The steady-state
  forest pass performs no memory reads; the page-update hot path is one direct read of
  `[this+0x44]` with no `ReadProcessMemory` syscall. The one-shot page-list walk uses the live
  `[*(this+0xF4)+0x23440]` layout with bounded reads and a 64-node guard, is gated on the custom
  profile flag, and logs `REGION_FOREST rebake generation=<n> pages_marked=<m>` only on an applied
  context generation. Both seams are added to the catalogue (`PATCHED_SEAMS` 44, catalogue 51)
  and the live-image fixture.
- **EcoData channel documentation:** `docs/formats/region-mods.md`,
  `docs/guides/region-authoring.md`, the `tiles.rs`/`plan.rs`/`raster.rs` comments and the
  related tests now state the proven engine semantics — `G` is forest/tree density (tree particles
  and the per-page top-down canopy map), while the grass mixture is derived from soil and
  groundwater. The encoding contract is unchanged; the current SuperFlat example's authored
  `(0,255,0)` is fixed to the donor flat-soil lanes `(255,0,255)` (soil 255, groundwater 255,
  forest/tree density 0) so un-stamped/outer 2048 m region pages render smooth grass without
  canopy patches, with no validator behavior change; the example's `PROVENANCE.md` and README
  record the corrected ED mapping.
- **Shared donor alias:** `RegionEnvironmentRegistry` now detects a declared-region alias
  provisioned on more than one profile (the shared Schema-4 site-0 group; shipped `0x6BEC5DFF`,
  now derived per region — see) as
  ambiguous: `state_environment_owner`/`state_environment_is_custom` return `None`/`false` for it,
  the active profile publishes no `alternate_environment_id` for it, and
  `prepare_region_bootstrap_overlay` skips resizing site-0 states so no region is upscaled to
  another region's `eco_side`. The declaration pass now registers every legacy and Schema-4
  profile/alias before preparing **any** bootstrap overlay (two-pass mounting), so the first
  region in a multi-region batch can no longer mount a `128 → 512` overlay for the shared alias.
  `adopt_state_environment_from_state_header` logs
  `region-alias layout=shared-retail … expected_side=retail profile=shared` and returns without
  touching the active city's profile/scope/side/UV/chunk space for fresh/retail or non-active
  states; an existing profile-side site-0 state (`active-region-state`, saved side > 128) opens the
  shared-alias gate at its serialized side (`prepare_shared_alias_site_state`, `site0=profile-active`
  for the already-active matching profile or `site0=profile-provisioned` when no city is active)
  without changing the city scope, `CHUNK_SPACE` or `REGION_UV`, and the next city `InitGame`
  clears the temporary alternate. `NewestRegionState` never opens a shared alias, so a fresh
  `MixedSizes` region cannot pick up another region's 8 km state. A genuine single-region legacy
  alias (exactly one profile) keeps the existing overlay/adoption behavior. Re-initializing the
  already-active city re-arms `ChunkWorldSpace::City` and its spare-uniform scope.
- **Overlay clips:** `surface_terrain_lod` now emits the r7 contour clip as
  `add r0.xy, -c222.zzzz, v1` (`c222.z = side/2`) instead of `±c10.xy * 8`, so both the universal
  `ps30` `-c222.z` clip and the compiled `terrainDataView*` contour family clip strictly at the
  active city half-extent for `2/4/8/16/32 km` cities. Legacy r7 payloads with the old clip are
  still recognized as already patched.
- **State-block constant re-assert:** `proxy_apply_state_block` now notifies Rust via the
  new `on_state_block_applied` callback (callback table 20 pointers, size assertion on both sides);
  `ChunkRendererRuntime` re-arms `constants_dirty` so the next draw/present re-uploads VS
  `c250..=c255` and PS `c218..=c222` after a state-block replay restores stale constants.
- **`region_uv` pending readiness and city-phase restoration hardening:**
  `UploadSchedule` tracks the deferred City scale as pending readiness (so the first surface mount
  no longer falls back to `spare-uniform-upload-unavailable` retail shaders), `region_uv` uploads
  only while `ChunkRendererRuntime` is in `City` space and drops a pending City upload on
  `RegionView`/`Menu`; the UI phase classifier restores `ChunkWorldSpace::City` and re-defers the
  matching spare-uniform scope on `ingame.hud`/`ingame.options`/`city`. All three state-block hook
  slots remain opted in by the production mask regardless of shadow capture.
- **Tests:** `tests/region_engine.rs` render/stamp-gate open/retail-fallback/decoded-stub geometry,
  forest invalidation seam prefixes against the fixture, shared-alias isolation and existing saved site-0 gate opening
  without scope/CHUNK_SPACE/REGION_UV clobber, fresh `NewestRegionState` staying retail and an
  active 4 km city ignoring the shared alias; `/lib` `region_engine::forest_rt` context-switch and
  density-1 → density-0 slot-recycle dirty-marking tests; `tests/schema4_region_loader.rs` two-pass batch
  overlay skip (SuperFlat 8 km + MixedSizes 4 km); `tests/region_bootstrap.rs` shared-alias
  overlay skip; `save_environments` shared layout; `ui_patch_host` phase classification;
  `region_uv` pending readiness; `tests/surface_terrain_lod.rs`
  `-c222.z` clip across `2/4/8/16/32 km` sizes.

### Full-city data-view overlays: contour UV contract + R6 Swarm wind bounds

- **Fix (`simoder-d3d9` surface lane):** `ContourUvMode` in
  `resource_bridge::surface_terrain_lod` fixes the `REGION_UV` ↔ `R7_CONTOUR_UV` double-scaling bug
  (`FUN_00bf70e0`/`cTerrainDataView` slot 658). When the mount pass retargeted the terrain vertex
  programs (`SpareUniformOutcome::Patched`), the vertex UV is already `world / side + 0.5`, so
  `ContourUvMode::RegionUvScaled` now preserves the retail `mad r0.xy, v0.zw, c10.xy, c0.yy`
  instruction verbatim (exact `16 m/cell` across the full city) and emits only `R7_CONTOUR_DEF` +
  `R7_CONTOUR_CLIP` (`±c10.xy * 8`; updated to `-c222.z` in). The deferred-upload fallback
  (`SpareUniformOutcome::Skipped`) keeps `ContourUvMode::RetailVertexUv` with `R7_CONTOUR_UV`.
  `patch_surface_shader_library_for_mount` returns the terrain outcome and
  `substitute_surface_resource_with_control_side` selects the mode automatically;
  `terrain_lod_program_revision` recognizes both rewritten contour modes as r7 so an
  already-patched payload is always rejected before a second transform (including cross-mode).
- **R6 Swarm wind bounds (`resource_bridge::swarm_wind`):** expands the three retail Swarm
  collections `EA5118B0:40804300..40804302:622B9CD7` (`DistributeComponent` type 13 v5
  `source_size = 1024` at `+18`; `Swarm::cMapResource` type 0 v0 six `135`-byte records with
  `±1024` at `+21`) to `±side_meters / 2` for custom cities (`side_meters > 2048`), reusing
  `sc_properties::swarm::SwarmCollection::parse` and `dbpf::Package`, caching the stock TGIs once
  per process in a `OnceLock`, preserving mod overrides, and leaving Vanilla/menu/region view
  untouched. The REA-verified vertical/packing sites `0x008173F2`/`0x00817525`
  (`cGraphicsCityBoxBoundary` Z-min `-1024`), `0x00833D89`/`0x00833D9E`
  (`cRadialVisualization` vertical `±1024`) and `0x0081A11A` (`cSimpleAnims` `s4.11` fixed-point
  packing `2048.0f`) are **not** patched.
- **Tests:** `surface_terrain_lod` covers both `ContourUvMode` bodies, preserved retail UV,
  widened clip, malformed-stream fail-closed and cross-mode idempotency; new `tests/swarm_wind.rs`
  covers synthetic `1024 → 4096` expansion, `SwarmCollection` round-trip, canonical package
  builder output and negative fail-closed cases (half `<= 1024`, NaN/∞, bad versions/counts,
  drifted source size/bounds).

### City EGB Global Resource Bin Table deposit tiers

- **Synthesis (`simoder-mods`):** synthesized city states and authored `city.egb` states now
  populate the **Global Resource Bin Table** deposit tiers `HasCoal` (`0x5A068F86`), `HasOre`
  (`0x4FAD14C9`) and `HasOil` (`0x6AAD3F41`) (`0..=3`) by projecting the state's coal/ore/oil
  deposit EcoMaps through the shared `claim_rating_from_words` helper; the zones stock walker
  parses all four zone remainders structurally and patches zero authored bins while preserving
  nonzero donor bins and surrounding bytes. The per-city ratings are mirrored onto region cluster
  marker unit bins (`HasWater` included) so region view and the "Coal under your city" unlock
  agree with the city state.
- **Tests:** `crates/simoder-mods/tests/schema4_deposit_bins_152.rs` covers synthesized 8 km
  states (full/partial/zero/maskless maps), authored EGB zero-bin patching and preservation,
  region cluster-marker ratings, and fail-closed zones-stock/global-bin parsing.

### High-resolution city map icons: 8k, 4x4 and unclaimed

- **Fix:** the retail `map-icon-city-claimed.png` and `map-icon-city-new.png` are 140x90 rasters,
  so upscaled custom markers produced visible pixelation. Three built-in 1000x562 PNG artworks
  now cover custom markers (source SVG and provenance in `crates/simoder-d3d9/assets/`; original
  vector art rasterised with ArtCraft VectorCraft 0.26.0 and 64-colour posterised with the
  original alpha kept): 45 smaller tower blocks for claimed 8 km/large cities, 21 blocks for
  claimed 4x4 cities (larger extent up to 4096 m), and a vanilla-style empty plate for unclaimed
  cities. `region_engine::map_icon_art` packs them into one uncompressed DBPF v3 overlay
  (`2F7D0004:0:fnv1_lower(name)`), mounted in RAM after the custom region packages at priority
  875 (below the package so a package same-TGI override wins; any mount failure is non-fatal,
  logs a warning and falls back to retail marker art; a false `RegisterDatabase` parks the
  optional DB pointer as indeterminate rather than releasing or retiring it and skips further
  icon mounts until restart, so region packages are unaffected and at most one optional DB is
  parked)
  (no file written to `SimCityData`; retail sessions never mount it). The claim overlay embeds
  only the resource names and temporarily points the hidden marker image at
  `Graphics/RegionMaps/simoder-map-icon-city-*.png`, restoring source/width/height afterwards.
  Retail templates, zero-footprint fallbacks, `map-icon-city-abandoned` (the other state `DrawCityIcons`
  selects) and Great Works keep retail artwork; `map-icon-city-broken` is never selected. Only the stock `map-icon-city-claimed.png`/`map-icon-city-new.png` paths (optional
  URL/file prefix) use the built-in art; a mod pointing those ids at another source (including a
  same-basename directory) keeps it scaled by the same rule, and a same-path replacement can set
  `simcity.__simoderMapIconArt = false` before the map is drawn. Custom-art markers start
  translucent (`CUSTOM_ICON_IDLE_OPACITY = 0.45`) so terrain shows through; hovering a marker
  lerps its image opacity linearly over 180 ms to `CUSTOM_ICON_HOVER_OPACITY = 0.88` and mouse-out
  lerps back; retail/abandoned/Great Works/mod/fallback markers keep full opacity. When a custom
  marker's city is selected, the marker image is hidden (`CUSTOM_ICON_SELECTED_OPACITY = 0.0`) and
  the city's isometric `_Zoom` slice is enlarged to the marker footprint target (sizes now follow
  the exact footprint ratio from: 8k 1000x562, 0.5 500x281, 0.25 250x141; centred with the
  full-region offset), so only the city projection is visible; leaving the selection restores the
  marker at idle opacity. Retail/fallback/mod/opt-out markers keep the retail 250x175 zoom slice.
  `ClaimCityOverlay` now carries
  `city_extent_meters`; footprints encode `[widthFraction, heightFraction, variant]`. The claim
  overlay caches its script by registry content plus host-overlay availability
  (`content_fingerprint` + `overlay_cache_signature`), and its 256 KiB
  cap now budgets only registry rows/footprints.
- **Tests:** `map_icon_scale` (30; see for the proportional footprint rule) covers 8k/4x4/unclaimed paths and extents, hidden-image
  restoration, stock-path/boundary/case detection, mod-source/opt-out/other-state behavior,
  host-overlay-unavailable fallback, footprint refresh, idle/hover opacity lerp with
  retail/mod/opt-out/abandoned/non-overlay full-opacity checks and direct-attr fallback
  (no animate / throwing animate), and selection: selected custom icons hide while their Zoom
  slice is enlarged to the footprint target (8k 1000x562, 0.5 500x281, 0.25 250x141 per, city switch,
  hover suppression, deselect restore); retail/fallback/opt-out/mod/non-overlay markers keep
  250x175 and never hide; `map_icon_art` (3) validates the three 1000x562 PNGs and the mounted overlay
  TGIs/payloads; `claim_ratings` (14) covers footprints with variants, content fingerprint/cache signature
  and overlay size limits.

### Region-map city icon scaling to the city footprint

- **Fix:** custom-template city markers on the launcher region map (`map-icon-city-claimed/new/`
  `abandoned`, retail 100x64) now scale with the ADR-0004 footprint instead of staying fixed.
  The claim overlay wraps `simcity.cMyGamesUIHandler.DrawRegionMap`, patches only map instances
  whose template has a footprint row, and sizes each marker from the city/region extents (new
  `region_engine::map_icon_scale`; `ClaimCityOverlay` carries the footprint). `0.125` (2048 m in
  16384 m) kept the retail size and larger custom sizes scaled linearly to the launcher map target
  (anchor rule later replaced by exact proportional sizing in), so an 8192 m city in an
  8192 m region covers the whole region map. A region-filling marker
  (`1.0` on both axes) is shifted down by the plate transform offset so the filled target aligns
  with the region artwork; partial-footprint markers stay on the retail plate anchor (shared by
  plate, avatar, name and zoom). Retail templates are not patched or redrawn. A custom map redraw
  removes only city markers and temporarily suppresses `CreateGreatworkIcon` around
  `DrawCityIcons`, so existing `map-icon-greatworks` cylinders and names stay in place and are not
  duplicated. Footprints live on `simcity.__simoderMapIconFootprints`; a later overlay evaluation
  with changed extents refreshes existing and fresh custom maps. The upscaled claimed marker
  uses the built-in high-resolution art described above; other states and mod-supplied artwork
  sources are scaled with the same rule.
- **Tests:** `region_engine::map_icon_scale` covers footprint math, the 8 km =
  1000x562 target, vanilla/custom sizes, the linear anchor formula (replaced by the proportional rule), full-region alignment vs the
  partial plate anchor on a real Raphael-shaped set, Great Works preservation, retail maps not
  patched/redrawn, existing-map redraw, changed-footprint refresh, placeholder-safe template
  names, missing controller and idempotence; `claim_ratings` tests verify the emitted script
  carries the footprints and still merges the registry rows. Live `8ktest` resume-map evidence:
  the marker measured 1000x562 at the same x/y as the 1000x562 IsometricMap image (was 100x64
  centred inside it).

### Clock slot/data seams while the clock free-entry adapter is armed (audit follow-up)

- **Fix:** `clock.EAWebKit.appTimeCallbackSlot` (`PointerSlot`) and `clock.EAWebKit.lastTime` (`DataSlot`)
  now resolve when Simoder's bootstrap free-entry adapter is armed at `SimCity.exe+0x6419A0`. The adapter
  covers bytes 0..10 with `E9 rel32` + five NOPs and leaves the stock `CB_ORIG` tail at 10..100, so the
  retail byte check rejected the site and `isReady` stayed false for both slot targets. `clock` now accepts
  the stock template or that adapter shape and verifies the `E9` target is the loader-owned bootstrap
  adapter through the existing hooks-v2 ownership checker (exact target + active bootstrap); foreign
  bytes, a wrong tail or a wrapped/re-targeted `E9` still fail closed.
- **Why:** the pure-Luau `sc13.stuck-load-fix` post hook fixed the startup latch, but its two-phase
  `lastTime` unlatch needs the DataSlot lease; without this fix `simcity.hooks.isReady('clock.EAWebKit.lastTime')`
  was false and the mod logged that the latch reset was unavailable.
- **Tests:** `hooks::domains::clock` covers stock/adapter acceptance, wrong-tail/non-`E9` refusal, adapter
  target decoding (including a wrapped negative `rel32`), and `resolve_retail` with the adapter shape;
  the live loader-ownership check is exercised on the i686 build and the loader-owned path is covered by
  `x86` host tests.

### Custom-template loading backdrop image

- **Fix:** the custom-template claim/registry overlay now sets `regionLoadingImage` to
  `{template}_LoadingBackDrop.png` instead of an empty string. The loading screen
  (`SetRegionByKey` in `67771F5C:40464200:696447EA`) reads
  `kRegionalDefaultCityInfo[template].regionLoadingImage || kDefaultBackDrop` verbatim and does
  not append a suffix; the value names the template's `ui.loadingBackdrop` asset
  (`2F7D0004:0:fnv1_lower("{template}_LoadingBackDrop")`). The empty value previously fell back to
  the retail mountain backdrop.
- **Tests:** `claim_ratings::tests::loading_image_matches_the_ui_loading_backdrop_asset_rule`
  checks the filename against the emitted TGI for `mixedsizes`, `threecities`, `superflat` and
  `OpenSCPHalfCoast`; `overlay_script_merges_custom_template_and_never_touches_retail` asserts
  the injected registry value.
- ** follow-up (not changed here):** region-view city markers are built from `0xEAD38A03`
  CityBox units in city-state tails with the allocated city uid in the `0x29BFE583` bin, not from
  region-state cluster markers. The QA Mixed authored `city.egb` files carry no CityBox and need
  multi-city CityBox units (or non-8 km synthesis); tracked with //.

### Data-view contour side split for full-city overlays

- **Host (`simoder-d3d9`) + formats (`simoder-formats`):** `combinedContourMapRT` no longer follows
  the decal / ground-detail policy (`2048/4096 px` at `4/8 km` quality). It is the data-view contour
  map consumed by the four `terrainDataView*` programs, whose r7 rewrite maps
  `texel = world/16 + mTextureSize/2 - 0.5` and clips at `±mTextureSize*8` using the runtime
  `mTextureSize` (which follows the RT side; later moved the clip to the active-city `c222.z`).
  `LayerResolutions::contour_rt_side` now stays at the
  declared `ecoSide` (`16 m/cell`; `128/256/512/1024/2048` at `2/4/8/16/32 km`) under every variant;
  `combinedEcoMapRT` keeps the derived decal side for decals and lot/overlay UVs. At `8 km` quality
  this restores the contour target from `4096²` to `512²` (the r7/upstream contract) and reduces
  the projected full set by `63.0 MiB` (`747.3 MiB`), `15.0 MiB` for `balanced` (`507.3 MiB`) and
  `3.0 MiB` for `minimal` (`106.3 MiB`); the four-base-layer RGBA8/RGBA32F figures are unchanged.
- **Lanes:** the compiled RenderScript rewrite (`surface_targets`), the UTF-8
  `combinedContourMap` token rewrite (`renderscript`) and the `layer-resolutions` log line (new
  `contour=` field, e.g. `decal=4096 contour=512`) share the one `LayerResolutions` owner. The
  compiled lane's `combinedEcoMapRT` / `combinedContourMapRT` mapping and the R7 byte contract are
  unchanged. `combinedContourMap` dimensions now use `ecoSide`; `controlMap*` dimensions keep the
  control side and `R32F` format.
- **`REGION_UV skipped` diagnosis:** those two lines are the mount-before-deferred-upload race: on a
  UI-initiated city load the first raw-resource mount can run a tick before the render thread flushes
  the deferred `c254..=c255` city-scope upload, so the terrain/ground VS retarget is skipped for
  that mount and the fingerprint folds in spare-uniform readiness so the next UI sync tick rebuilds
  and remounts. The r7 contour rewrite is independent of that gate; the overlay extent blocker is
  the contour RT side above. Live verification must confirm `REGION_UV mounted`/`source=city-scope`
  after the skip and full-city overlay extent; the PO game was not touched by this change.
- **Tests:** `simoder-formats` region-profile policy/memory/allocation tests and `simoder-d3d9`
  `surface_targets`, `surface_targets_retail`, `surface_mount_retail`, `surface_terrain_lod`,
  `surface_terrain_lod_retail`, `region_engine`, `vram_budget` and library tests pass offline. Live
  coverage (2 km/4 km/8 km, edge/corner, switch, save/reload) remains pending the PO game close.

### T8 claim-map frame, claim-card Zoom and CityBox region-view findings (7)

- **Claim-map coordinate normalization (`simoder-mods`):** the retail launcher
  (`696447EA.js` `IsometricMapController`) maps template `map.cities`/`boxes`/`map.greatWorks`
  x/y over a 2048-unit canvas and scales big maps by 0.125 (`IsBigMap`), i.e. the claim map is a
  fixed 16 km frame. Synthesis now emits the retail declaration rows normalized by
  `round(meters * 16384 / regionExtent)` (32 km x0.5, 8 km x2; the 16 km identity frame is the
  retail anchor, not an allowed region class) while `mapGeometry`, the city-list `F01DE4B1`
  `Vector2` and the EGB keep canonical region-space metres (terrain placement). `map.greatWorks`
  x/y use the same frame in `map` and `mapGeometry.greatWorks`.
- **Claim-card Zoom (`synthesis/city_image.rs`, integrated synthesizer revision `schema4-synthesis-v6`):**
  retail `{template}_{uid}_Zoom` is a 350x245 isometric city block drawn at the selected city.
  Authored `city.icon` is passed through; otherwise a 350x245 alpha-weighted bilinear crop of
  `ui.isometricMap` (content box = region extent, city centre from `[map]`, crop = city fractional
  footprint) is emitted, with a 350:245 crop/resize of `ui.thumb` then `ui.browseSellSheet` as
  fallback. An 8 km city in an 8 km region now previews the whole region block instead of the old
  grass screenshot squashed into the 250x175 Zoom slot.
- **City-list group mapping pinned:** retail Sawyer numeric `257367589` -> region group
  `0xBC357A2B` and city list `0xCB1D7B64`; shipped `1840525230` -> `0x6BEC5DFF`/`0xA53A3CF6`;
  Schema 4 keeps descriptor `4EE97F5B` = `region_numeric_id` and derives the city-list group from
  the same id (the "BC357A2B mismatch" was the retail region-group/numeric-id relation).
- **Region-view other cities — findings, not changed here:** `7CCC548C.js`
  `cRegionViewUIHandler` builds items from `regionViewUnits` joined with the `0x29BFE583` bin
  (CityBox `0xEAD38A03`, one per region city, present only in city-state tails — Vanilla Caspiar:
  6 per city state, none in region site-0) and needs registry `mCityDefaultData`; region cluster
  markers cannot feed it. Authored `city.egb` is augmented with CityBox ×N by below, so
  MixedSizes gets CityBox ×5 without manual injection; Tier C2 links for interactions remain separate
  (or use non-8 km synthesis); switching
  `plan_region`/mount from `UnitOptions::minimal()` to C2/R2 is a separate audited change.
- **Tests:** new `schema4_claim_map` (6: 8/32 km normalization, great-work normalization, derived
  Zoom, per-city multi-city Zoom colours, authored icon + resized fallback, city-list group
  anchors); updated `schema4_map_geometry`/`schema4_great_works`/`schema4_multicity` for the
  16 km frame; `cargo test -p simoder-mods` + lib unit tests green (see
  ignored investigation evidence). **Not yet live-verified** — the game was running for the
  PO QA and was not touched; claim-map/region-view captures remain for the lead live pass.

### Authored `city.egb` CityBox augmentation for region view

- **Synthesis (`simoder-mods`):** region-view city items/buttons are built from CityBox units
  (`0xEAD38A03`, `0x29BFE583` bin = city uid) in the **city-state** EGB tail. Synthesized 8 km
  city tails already emitted one CityBox per region city, but an authored `city.egb` (required
  for 2/4 km cities, e.g. MixedSizes) was passed through opaquely: installed non-8 km states carry
  only their telemetry unit, so multi-city regions showed no other cities/buttons. Synthesis
  now augments a recognized authored EGB state (gzip, or raw v17/v18/v20 prefix) with one CityBox
  per region city: bin and record uid = the allocated city uid, relative position `other - own`,
  own city `width/2` map half. Existing `0xEAD38A03` records are replaced and connections to them
  remapped (old bin-1026 donor box → own city's CityBox); every other authored unit, all maps,
  the authored EcoPathSet and zones are preserved, and the header `next_uid` is recomputed.
  Non-EGB bytes stay opaque (`Ok(None)`); recognized EGB that fails to decode/rewrite fails closed
  (`SynthesisError::AuthoredCityEgb`). The augmentation runs for any region with an authored
  `city.egb` (one CityBox for a single-city region; N for a multi-city region) and is
  deterministic, with no new files or game bytes. Tier C2 other-city trade links are not added by
  this change (CityBox is the region-view item prerequisite; C2 follows if live interaction needs
  it).
- **API:** `schema4::augment_authored_city_egb` / `AuthoredCityEgbError` (also usable by staging
  tools), `schema4::city_box_records` shared by `city_unit_table` and authored-state augmentation.
- **Cache:** integrated `SYNTHESIZER_REVISION = schema4-synthesis-v6` (the branch bumped v4 → v5,
  but T8 `05d6b5b` independently claimed v5 with different derived bytes; the integration commit
  re-keys the combined T8+CityBox output as v6), so authored-EGB derived caches re-key even without
  a source change.
- **Tests:** `schema4_authored_citybox` (5 tests: injection/preservation, old CityBox replacement +
  connection remap, opaque/malformed encodings, raw encoding, single city + out-of-range/duplicate
  uid failures) and the MixedSizes plan test in `schema4_egb_plan_143` now uses valid v17 EGB
  states and asserts CityBox ×5, allocated uids, relative positions, telemetry preservation and
  byte-identical maps/path set/zones. Known limits: non-8 km synthesized city states remain open
  (authored `city.egb` still required); live region-view validation is pending after deploy
  staging.

### Runtime renderer pack authorization on mod enable/disable

- **Host (`simoder-d3d9`):** `sync_luau_authoring_mods` now reconciles renderer shader-pack
  authorization before loading or unloading Luau authoring mods. Enabling a mod while the game is
  running previously let `onEnable` call `api.renderer.select` before the background watcher had
  discovered the newly authorized pack, so the immediate select failed with `unknown shader pack`
  and the pack stayed inactive until a later refresh or restart. In the common case (no other pack
  active), an enabled mod now sees its pack in `onEnable`, and a disabled mod's pack is revoked
  before `onDisable` clears its selection. The game-thread authorization refresh is not yet
  serialized with the watcher and hot-reload commits: while another pack is active, `onEnable`
  select is best-effort and the watcher discovers the pack on its next tick (deferred follow-up).
- **Cleanup:** removed the duplicate `is_owner_active` helper; `owner_is_active` is the single
  helper for lifecycle, observation, hooks and vehicle callbacks.
- **Tests:** `renderer_bridge::tests::recovery::authorization_tick_discovers_newly_authorized_pack_before_select` now also asserts that the immediate owner-bound `select_pack` succeeds and stages `pendingAction=select`; the sync-pass ordering itself is evidenced by the live enable/disable log sequence.

### Native lifecycle C08 conformance and integration reconciliation

- **Host (`simoder-d3d9`):** `SdLifecycleApi` implements the `Native/abi_v1.h` C08 lifecycle contract in
  `crates/simoder-d3d9/src/native_host_ext/lifecycle.rs`: per-subscription admission and in-flight
  counting; `unsubscribe` from inside a lifecycle callback (self-unsubscribe included) returns
  `SD_BUSY` without closing admission; an outside-thread `unsubscribe` closes admission and waits for
  in-flight callbacks before returning `SD_OK`, so no callback for that subscription runs afterwards;
  owner deactivation closes admission, drains in-flight callbacks and removes that owner's
  subscriptions; stale or removed handles return `SD_STALE`; the per-owner limit is 64
  (`SD_RESOURCE_LIMIT`); nested notifications are safe and no host lock is held while a callback runs.
  State lives in `native_host_ext/lifecycle.rs` with `native_host_ext.rs` owning the owner registry
  and stable tables; focused test modules live in `native_host_ext/{tests,lifecycle_tests,test_support}.rs`.
  **Scope (S-01):** the claim covers the `abi_v1.h` lifecycle contract (admission, in-flight tracking,
  self/callback `SD_BUSY`, outside-thread drain, owner-deactivation cleanup); the separate
  `Native/conformance.md` C08/BASE007 ordered-transition sequencing and overflow-mailbox items remain
  U3 / NOT_RUN and are not implemented or tested by this host revision.
  **Integration reconciliation (merge of `agent/alpha-0.4-integration` `affc3e8`):** kept the C08
  lifecycle module alongside `owner_identity` (u64), admission/quiesce gates, stable
  `SdObservationApiV2`/`SdToolApiV2` tables, hooks/observation/tool delivery order (`SetHostExtV2` →
  `SetHostHooksV1` → `SetObservationApiV2` → `SetToolApiV2` → `PrepareV2`), cleanup-retry / revoke-`Err`
  / shutdown `Busy`-requeue behavior, native hooks and Refresh round 2; `deactivate_native_owner` now
  cleans seam hooks before the C08 drain and revokes residual tools after it while retaining observation/tool
  table allocations.
- **Tests:** 16 `native_host_ext` host tests pass on x64 (11 C08 lifecycle tests including concurrent
  double-unsubscribe, 5 host-table/owner/initial-callback tests including tool/observation admission
  gates); `native_host_and_tools` 8 passed/1 ignored,
  `renderer_shader_capability` 4 passed, `mods_refresh` 1 passed, `hooks_native` lib 6 passed;
  `cargo check -p simoder-d3d9 --tests --target i686-pc-windows-msvc --offline` passes.
- **Docs:** [native-module-boundary.md](architecture/native-module-boundary.md) adds
  [Lifecycle subscription semantics (C08)](architecture/native-module-boundary.md#lifecycle-subscription-semantics-c08),
  moves **Native diagnostics observations and tool registration** out of Package format, adds
  `SetHostHooksV1`/`SetObservationApiV2`/`SetToolApiV2` rows and delivery order, rewrites the
  revoke/shutdown/failed-admission cleanup section to the behavior, qualifies C08 scope per S-01,
  records Refresh scope (authoring/script only; native boot-time; region startup-only) and refreshes
  the ABI v2 host matrix and evidence map; [README.md](../README.md) updates exports/limits/C08 scope.
- **SDK (separate repo, commit on `agent/c08-sdk`):** removed the C08 caveat from `CONTRACTS.md`,
  `Native/README.md` and `Native/compatibility.md`; `contracts-matrix.json` remains `supported`
  (PO decision: fix host C08 + tests rather than add a `partial` status); `sdk-manifest.json` hashes
  refreshed for the two changed `Native/` docs; `contracts-matrix.json` stays `supported`; the
  host exports (hooks, observation, tool) are recorded as delivered by the reconciled host, and the C08
  claims are qualified to the `abi_v1.h` lifecycle contract (C08/BASE007 remains U3/NOT_RUN).

### Mods UI Refresh rescans authoring/script mods through `host.mods.refresh`

- **Fix:** the Mods UI Refresh button previously only re-read the in-memory snapshot, so a mod
  directory copied into `mods/` while the game was running never appeared until restart. The
  host now exposes `host.mods.refresh` (`ModsActionBackend::refresh_mods` →
  `ModManager::refresh`); Simoder-Base's `mods-ui` `refresh_mods` action calls it before
  `fetchSnapshot()` and surfaces failures in `feedbackMsg`, while keeping `autoUpdater.checkAll`
  and `syncPatches(true)`. The Win32 backend mirrors the toggle post-steps (`LUAU_MODS_DIRTY` +
  `sync_raw_resources_on_game_thread`) even when refresh returns an error, because a missing
  active authoring mod can be retired before state persistence fails; newly discovered mods still
  enter `Inactive` (Refresh never enables). **Scope:** Refresh covers authoring/script mods and
  their sandboxed Luau/raw-resource state; region declarations remain startup-only, so a
  missing active region-declaring mod is marked `Missing` in the manager/UI while its region
  package/profile stays mounted until restart, and native DLL discovery/admission remains
  boot-time (Refresh does not rescan or unload native DLLs).
- **Tests:** host `mods_refresh` integration test adds a valid authoring mod directory after boot
  and proves `refresh_mods` exposes it as `inactive` in `mods_ui_snapshot`; an ignored end-to-end
  regression (reproducible with an updated `SIMODER_BASE_DIR` and `--ignored`) clicks Refresh in
  the real Simoder-Base modal; `base_bridge::mods_refresh_tests` covers the error path where a
  missing active mod is retired before persistence fails and the reconciliation hook still runs;
  a `bindings.rs` unit test proves `host.mods.refresh` maps backend success/failure to
  `{ ok, error }`;
  Simoder-Base `tests/services.luau` drives the footer Refresh event and asserts
  `hostMods.refresh` runs before the snapshot that renders the new card, error feedback appears,
  old-host fallback and thrown-error paths still refresh the snapshot/updater, and
  `autoUpdater.checkAll` receives the refreshed authoring list.

### ADR-0008: native-8K OpenSCP runtime vs generic Simoder scaling — accepted by the PO (2026-12-18)

- **Decision record (Accepted):** [ADR-0008](architecture/decisions/0008-native-8k-vs-generic-scaling.md)
  records the accepted direction: Simoder keeps generic scaling and **does not adopt the OpenSCP
  native-8K runtime** (one `d3d9.dll` slot/two proxies; the useful contour/stamp rewrite is already
  owned by the r7, RenderScript/17-target/s14/copy-control/decal-UV, spare-uniform and universal
  `vs_3_0`/`ps_3_0` lanes, and OpenSCP's runtime patches no VS). It documents the accepted relation in
  [region-engine.md](architecture/region-engine.md#openscp-native-8k-runtime-vs-generic-simoder-scaling).
  **The PO accepted the direction on 2026-12-18**; native-8K data import is deferred as recommended
  (a separate optional data-only
  question). It also records the 2 km overlay evidence
  state (R1/R6/R7 evidenced; R2/R3/R4 hypotheses pending Q1/Q2/Q5), the 4/8/32 km proven vs 16/32 km
  open status, and the state-resize blocker (`MAX_RESIZED_STATE_BYTES = 128 MiB`: 33-map authored
  states ≈132/528 MiB; 35/36-map saves ≈144/576 MB; 32 km `quality` 2089.2 MiB > 1024 MiB budget).
- **PO decisions:** **accepted** — the direction (2026-12-18; generic scaling, no OpenSCP runtime
  adoption; data import deferred) and **D17–D20** (~13:40: E1 only after proof, E3
  until then, built-ins never sidecar; D18 sidecar policy; D19 option A per-instance; D20
  WaterTower/Sanitizer PoC). **Still requested:** 16/32 km gate now vs higher state budget / CS-2+
  chunking; stage-2 owner split (host `simoder-layers` + Base; **D9**), first-slice A/B/C scope,
  approve/route the E1/registry-vs-E3 feasibility work and the D20
  WaterTower+Sanitizer PoC plan), and remaining **D7/D8** (incl. 65535 preservation) + D10–D16;
  lower-RT profile. Inputs: PO D1–D5 (~13:15) and **D17–D20 (~13:40)** on
  2026-12-18, status updates 13:27/13:29, `MOD-RESOURCE-API.md` Revision 3/v2 (predates
  D17–D20 acceptance), `SAVE-FOOTPRINT-ADDENDUM.md`.

### Region-state unit transform flags — profile-side overlay for unit-bearing regions

- **Fix:** `walk_state_tail` treated the unit transform payload as always starting with a
  two-float prefix. Flags select the payload without a prefix: `0x0001` scale (1 float),
  `0x0002` rotation (9), `0x0004` position (3) and `0x0008` reserved (0); saved city states carry
  `0x000c`/`0x0008` (3/0 floats) and region site-0 states `0x000e` (12). The wrong count shifted
  bin/connection reads and rejected unit-bearing region states (the four fixture packages at byte
  2163394), so `prepare_region_bootstrap_overlay` skipped the 128→512 upscale. The overlay now
  applies to all four fixture region packages (4/4), and all 35 copied real region/city saves
  from regions 90–94 walk and agree with the full `sc-properties` reader (35/35).
- **Old saved states are not rewritten:** the overlay changes only the mounted package-authored
  site-0 state during the create flow. Existing saved 128 region states, and previously poisoned
  512 states, are left byte-identical and are not healed. Delete the old fixture saves (regions
  67–69 and the later fixture saves 70–94 in the test profile) and create fresh regions for the
  live matrix; exact save paths are recorded in the followups note.
- **Tests:** real-like `0x000e`/`0x000c`/`0x0008` unit fixtures cross-checked against
  `sc_properties::region_state::read_state`; a 12-unit/33-map `region_bootstrap` test asserting
  `side=128->512`; the ignored real-save walk also compares `state_map_sides`.
- **Follow-ups (unchanged):** `LAST_DISPATCHED_REGION` 15 s TTL/active region through hub re-init,
  alias-owner lowest-env resolution and return-to-menu/hub readiness remain /
  follow-ups.

### `sc-map` path-set encoder dependency

- **Single encoder owner from public upstream:** `simoder-mods` now depends on the public `sc-map`
  crate (`https://github.com/Fluffy-SC2013/fluffy-open-scp`, pinned to rev
  `0a5b3f8a31ec41c0fe7c1cb16f140da6d348af02`, version `0.12.0`). `encode_pathset` keeps local input
  validation with route/vertex locations and the junction split, then delegates the v6 wire
  encoding to `sc_map::transport::encode_paths_smooth` (Smooth) or `encode_paths` (Chord) on the
  split path arms; upstream `sc-map`'s `map.routes.splitAtJunction` guard now backs the same native
  contract. Output bytes are unchanged: donor 8 km corridor pins, Fixture A/B path sets and
  full-state raw/gzip pins remain identical to `59d84cd`. Upstream authoring limits surface as
  typed errors: `TooManyBranches` (more than four half-edges at a welded point), `LimitExceeded`
  (more than 4,096 emitted paths or 65,536 route vertices after splitting) and
  `ScMapRejected { code }` (for example a finite coordinate whose tangent overflows `f32`).
  `sc-map` and its path crates `sc-properties`, `dbpf` and `rw4` are declared at workspace level
  under `[workspace.dependencies]` (four entries sharing the same URL and rev) and
  `simoder-mods` uses
  `sc-map.workspace = true`. The workspace format crates (`dbpf`, `sc-properties`, `rw4` in
  `simoder-core`, `simoder-formats` and `simoder-d3d9`) therefore use the same git source instead
  of a second crates.io copy: `Cargo.lock` carries one copy of each (4193 -> 4160 lines) and the
  duplicate crate graph is gone. `sc-format` stays a crates.io 0.12.0 dependency (zero-dependency,
  not pulled by `sc-map`). This pin is temporary until OpenSCP publishes a crates.io map/transport
  crate, at which point the four git entries are replaced by registry versions. The git dependency
  is fetched once (first build needs network unless cargo's git cache is populated).
  The pinned rev is upstream source ahead of the published crates.io 0.12.0 crates (30 files
  across `dbpf`/`rw4`/`sc-properties`), so this is not a byte-identical source swap: in the
  called paths, `sc_properties::locale::parse_locale_items` now tolerates raw TAB bytes inside
  JSON strings (an upstream bug report), so `decode_mod_locale_resource` accepts raw-TAB locale payloads
  that 0.12.0 rejected; the other called APIs are unchanged (some uncalled region/map helpers
  changed). `simoder-scripting` test `locale_resource_decode_accepts_raw_tab_inside_json_strings`
  pins the accepted raw-TAB behaviour.
- **Tests:** `pathset_encoder_enforces_branch_and_sc_map_limits` covers the degree-4 boundary,
  degree-5 rejection, the 4,097-path and 65,537-vertex limits and `map.routes.invalidTangent`;
  native-walk, fixture, state and donor-corridor pins pass unchanged. The raw-TAB locale
  regression above passes with the unified git pin.
### audit follow-ups: synthesizer revision v4 (SH-1), contract tests (SH-3), evidence correction

- **Cache revision (`SH-1`):** `SYNTHESIZER_REVISION` is bumped `schema4-synthesis-v3` →
  `schema4-synthesis-v4`. `v4` covers the T14 authored-road EGB synthesis (region/city EcoPathSet
  road networks, portals, edge markers and units) and the junction-split path encoding, whose
  derived payloads changed since `v3`; authored-road mods therefore get a fresh cache key/directory
  instead of sharing bytes with older receipts. `cache.rs` history/doc comments, the
  `docs/formats/region-mods.md` cache-key, claim-card and versioning sections, and the
  `schema4_synthesis` revision-bump tests are corrected (`schema4-synthesis-next` for a future
  revision). Existing stale-own receipt replacement in the cache writer remains as a safety net;
  no test pinned the old literal key.
- **Tests (`SH-3`):** `schema4_egb_pathset_native.rs` gains three contract regressions: a pure
  closed loop (start = end at a degree-2 point, one 4-segment path that walks fully), a route that
  revisits an interior junction twice (`A→B→C→B→D` → three paths, native walk fills all), and
  byte-identical encoding of a single through-junction polyline versus the same arms authored as
  separate polylines (Smooth and Chord; T and multi-segment arm shapes).
- **Evidence:** `ISSUE-143-PATHSET.md` and the `EGB-FORMAT.md` addendum no longer
  claim retail path records are globally ascending by start segment: `7439CB9C` is not (path 41
  starts at 24 after path 40 at 150; path 46 at 7; path 53 at 162; reverse/non-contiguous chains
  such as path 2 start 6 end 2 count 5 and path 34 start 144 end 138 count 7); city states do
  ascend. Ascending contiguous chains are our encoder's valid subset, not a native requirement.
### Adjacent-region EGB unit-uid collision — A2/B live load failure

- **Fix:** EGB internal unit uids (region auxiliaries/pair markers and city telemetry, controller,
  trade links, portals, edge markers) were allocated from `max(site uid) + 1`. That range ran into
  the **next** region's allocated city/Great Work uids, while its region-state units reuse those
  city uids: A1 (`0x534D000D..18` internal) overlapped A2's cities (`0x534D0015..1C`) and A2's
  internal (`0x534D001D..20`) overlapped B's cities. The game retains region-state unit uids across
  region switches, so after A1 loaded, A2 and B failed with `SC_CITY_LOAD_FAILED_ERROR 102` right
  after the region-instance gate (`profile-inactive`, bootstrap region state) and returned to the
  menu. Fix: site uids are unchanged; `0x6000_0000..=0x7FFF_FFFF` is now reserved for internal unit
  uids and each custom region slot owns a 512-uid block (`0x6000_0000 + slot * 512`: region-state
  `+0..256`, city-state `+256..512`). The mount path binds the allocated slot through
  `SynthesisBinding::region_slot`; `build_regional_egb` rebases internal uids after unit-table
  construction, preserving site uids, site bins and connections, with `next_uid = max(uid) + 1`.
  The allocator refuses pinned site uids in the reserved namespace (`uid-range`), region slots above
  `MAX_CUSTOM_REGION_SLOT = 0x000F_FFFF` (`region-slot-range`), and the default Great Work formula
  plus `SynthesisBinding` validate against `MAX_ALLOCATABLE_SITE_UID = 0x5FFF_FFFF`. The binding
  cache string includes `region_slot`, so moving a region to another slot re-synthesizes its
  package. Default-binding callers (`region_slot: None`) keep the legacy integer range (tests and
  library fixtures only). **Regions created before this fix keep the old internal uids in their
  saved states; recreate fixture regions (or delete their save directories) to load with the new
  packages.**
- **Tests:** new `schema4_region_unit_uids.rs` builds Fixture A twice with A1/A2 live identities
  (slots 20/21) and asserts every region/city unit uid is disjoint and internal uids lie in each
  slot's block; guards bad bases and reserved site uids. `schema4_mount.rs` adds
  `adjacent_mounted_regions_use_disjoint_internal_unit_uids` over two routed regions.
  `schema4_allocation.rs` covers reserved site uids, region-slot range and block arithmetic. Full
  `simoder-mods` suite plus re-synthesized live-fixture packages (A1/A2/B) were checked; live load
  verification is left to the lead.

### EcoPathSet paths split at junctions for the native road-curve builder

- **Fix (load hang with authored road networks):** EGB synthesis emitted one EcoPathSet path record
  per authored road polyline, so a road passing through a T/X junction kept a multi-segment path
  across a degree-3/4 ring. The native road-curve builder (`0x60d640` with ring walker `0x60a0e0`)
  continues to the next segment only when the end-ring walk across a path interior takes exactly one
  step and the next segment shares the path's `path_slot`; when that fails it stops writing curves
  but still returns the declared curve count, so the sampler read uninitialized curves and spun on
  NaNs (`loadGame` never reached `region-load`). `encode_pathset` now splits every route at each
  interior vertex whose welded road degree is not 2: each arm is its own path with
  `path_slot =` path index, inherits the route's `entry_id`, and gets its own Smooth tangents
  (chord endpoints, central difference inside); points, segments, ring order and Chord tangents are
  unchanged. A single polyline through a junction now encodes like separate arm polylines; the
  shipped corridor and donor bytes are unchanged. Fixture A/B path sets (A 1,132 B / 7 paths,
  B 2,816 B / 21 paths), their city translations and full-state raw/gzip pins are updated in the
  same change; `schema4_egb_pathset.rs` round-trip and `schema4_egb_fixtures*.rs` contract checks
  cover the new counts. Downstream fixture pins in Simoder-Mod-Examples must
  be regenerated from the new encoder (including the SHA/length table).
- **Tests:** new `schema4_egb_pathset_native.rs` models the native ring walk and curve builder in
  Rust and asserts every path fills all declared curves for a T-junction, an X-junction with two
  entry ids, a route through two junctions, a degree-2 interior vertex, an end-to-end route join, a
  closed loop with a branch and Chord tangents; it also proves an unsplit through-junction path
  fills only 1 of 3 curves. `assert_graph_contract` and `assert_city_path_translation` now run the
  native-contract check on every fixture path set.

### Regional roads, portals, Great Works and trade routes — format + EGB synthesis

- **Great Works authoring:** optional `[[map.greatWorks]]` slots (`id`, `name`, centre, reserved
  footprint) in `region.toml`, validated fail-closed (`invalid-great-work`). Site uids are owned by
  the allocator: each region reserves its slot uids after its city uids in the global city-uid
  space (default binding: first city uid + city count + slot index), so multi-region batches never
  collide; site uids outside the EGB `i32` site bin are refused (`uid-range` / `invalid-great-work`).
  Synthesis emits retail `map.greatWorks` `{name, x, y}` and the additive `mapGeometry.greatWorks`
  (v1 unchanged when no slots exist).
- **Regional road network:** optional `regions/<region>/routes.toml` authors road polylines
  (`highway`/`connector`), per-city portals, explicit border edge markers and `[trade]`
  (`auto`/`explicit`/`none`). Validation (`invalid-road-network`, `invalid-trade-routes`)
  builds a deterministic planar road graph (shared vertices plus X/T-junction splits), derives
  portals (perpendicular foot of the city box centre on the nearest road, 4096 m reach) and edge
  markers (road endpoints in the 0.96 border band). Authored portals must lie on the road within
  **1 m** (matching the EGB `RoadPortal` attach tolerance; a portal 1..512 m off-road is now
  refused at validation instead of failing only at synthesis); Great Works and edge-marker attach
  tolerance is 512 m.
- **Trade table:** `08068AEE` is emitted from symbolic sites (city names, Great Work ids) with
  allocated row uids (from the first free uid after the region's site uids) and deterministic
  canonical ordering: self/region-link rows for every city, pairwise `B1..B8` rows
  (`pairScope = "connected"` by default), Great Works `DDDD` rows and region-group `EEEE` rows;
  explicit authoring is normalized to the same canonical order regardless of listing order;
  `pairScope = "connected"` requires roads (`pairScope = "all"` works without them: self/A/B only);
  mods without routes keep the 12-zero-byte table. `build_trade_table`, `validate_trade_rows` and
  the wire codec are public for the offline verifier. `trade_routes` is split into
  `trade_routes/{mod,authoring,build,rows,codec}.rs`; `routes.toml` uses the same strict
  symlink/reparse rejection as the other manifests (a dangling symlink is refused).
- **EGB synthesis:** when roads are authored, `plan_region`/`plan_city` emit the site-0
  and per-city state tails from the authored network: EcoPathSet v6 road paths (region + each city
  shifted by `-origin`), `RoadPortal` and city-state edge-marker units, regional Tier R1 units
  (Great Work `0x0EAA3965` + two `0xDA9FC2BA` support units for **every** slot, attached or not;
  cluster markers) and core city units; `UnitOptions::full()` adds Tier R2 pair markers and
  other-city trade links (a library/offline-verifier option; plan/mount always select `minimal()`).
  EGB synthesis welds shared vertices only, so road polylines must list every junction as an
  explicit vertex; the validator also planarizes implicit crossings/T-junctions, and synthesis
  fails closed (`SynthesisError::RegionalEgb`) when the two graphs disagree. Mods without roads
  keep the donor corridor bytes; an authored `city.egb` stays opaque. The `0x19F5C77C` binding
  key/TGI is unchanged. Three new RuleIds (27 total).
  An authored `city.egb` also skips the synthesized per-city state tail (portal rotation, edge
  marker, city path set and city unit table) while the city stays in the region path set,
  connectivity and cluster markers; `RegionalEgbOutput::cities` is now
  `Vec<Option<StateEgbTail>>` (`None` for authored-EGB cities), `RegionCityPlacement` carries
  `authored_egb`, and `city_unit_table` refuses an authored-EGB city with
  `UnitPlanError::AuthoredEgbCity`. A synthesized city's portal road must reach its own box border;
  a short stub validates but `plan_region`/mount fails closed with `MissingEdgeMarker` (authored
  `city.egb` cities are exempt) — documented as a synthesis check like explicit junction vertices.
  The validator's portal band is `1.0 m + 1e-6` f64 and the EGB attach tolerance `1.001 m` f32
  (1 mm parity margin). Great Work slot uids are reserved after a region's city uids and are
  stable when later regions are added; a region inserted before an existing Great Works region can
  shift its slot uids (city uids stay pinned) — persistence in the allocation state is deferred
  (owner lead; trigger before multi-region Great Works authoring / ADR-0005 save compatibility).
  Downstream code (offline verifier/DevTools) must be rebuilt against the new public API:
  `RegionAllocationRequest.great_work_count`, `AllocatedRegion`/`MountedRegion`/
  `SynthesisBinding.great_work_uids`, `build_trade_table(..., &[u32])`, `great_work_site_uid(_uids)`
  returning `Option`, `set_site_uid` returning `Result`, `RegionCityPlacement.box_half_meters` and
  `authored_egb`, and `encode_highway_path_set` may return `InvalidPathSet`.
  Reference: [Regional road network, portals, Great Works and routes](formats/region-mods.md#regional-road-network-portals-great-works-and-routes-routestoml);
  authoring guide: [region authoring](guides/region-authoring.md#authoring-great-works-roads-portals-and-trade-routes).
- **Tests:** `schema4_great_works`, `schema4_connectivity`, `schema4_trade_routes` (Fixtures
  A1/A2/B/B2 row counts, derived portals/markers, T/X splitting, validation/wire negatives, portal
  on-road 1 m vs plan, multi-region Great Work uid allocation, explicit authoring normalization,
  auto-without-roads rules) and the 27-rule matrix.

### Runtime extraction of Caspiar unit templates — remove `region_units.bin` (S-08)

- **No embedded EA bytes:** the tracked `region_units.bin` asset (11,432 B, 12 gzip-packed Caspiar
  EGB unit records) was removed together with `REGION_UNIT_TEMPLATES_ASSET`,
  `REGION_UNIT_TEMPLATES_SHA256`, the `RGN1` loader and
  `tools/region_units/build_region_units_asset.py`. The twelve template requirements (family id,
  variant, source state instance, unit slot) remain in source as `TEMPLATE_RECORDS` in
  `schema4/synthesis/game_data.rs`.
- **Runtime extraction:** `game_data::extract_unit_templates` looks up the three Caspiar TGIs
  (`08068AED:C240A090:7439CB9C`, `:031BDB87`, `:031BDB89`) through the shared
  `GameDataProvider` (exact TGI; EP1 ranks above DLC/graphics/game/other packages), inflates the
  gzip EGB states, parses the header/maps/unit table (`decode_state_prefix` +
  `UnitTable::parse_prefix`) and copies the required records into a lazy process-wide cache keyed
  by the effective `SimCityData` directory. `simoder-d3d9` configures `<game_root>/SimCityData`
  at loader startup beside the UI game-asset configuration; offline tools/tests use
  `configure_game_data_dir` or `SIMODER_SIMCITY_DATA_DIR`.
- **Shared extraction module:** new `simoder_formats::game_data::GameDataProvider` in
  `crates/simoder-formats/src/game_data.rs` is the shared SimCityData reader: recursive `*.package`
  scan (depth 4, ignored dirs/symlinks), EP1 > DLC > graphics > game > other ranking, exact-TGI /
  `(type, instance)` / `instance` lookup, bounded file-backed reads with RefPack
  decompression, no disk writes and no retained mappings. The region extractor consumes it instead
  of a private scanner; `GameUiAssetProvider` and `locate_debug_tool_base_package` are not moved
  here (no crate-boundary/UI change without an ADR) and their migration to the shared provider is
  documented as follow-up in `tools/region_units/README.md`.
- **Audit fixes (S-08 re-audit):** (1) `win32_loader` now calls
  `configure_game_data_before_region_declarations` **before** `initialize_mods_and_base` and
  independently of `is_base_ready()`, so a region with roads/Great Works no longer fails startup
  with `GameDataUnavailable` before the directory is recorded; a new
  `tests/schema4_game_data_startup.rs` regression pins the call order and absence of a base-ready
  gate. (2) `GameDataProvider` preflights every DBPF/DBBF header before `Package::open` (magic,
  reserved word, `index_count <= MAX_PACKAGE_INDEX_ENTRIES = 262_144`, index range inside the
  file), checks every indexed `offset + stored_len` against the file length before admission, and
  enforces `MAX_RESOURCE_STORED_BYTES` / `MAX_RESOURCE_DECOMPRESSED_BYTES` (64 MiB each) before
  allocating or RefPack-decoding; corrupt packages are skipped as unreadable and corrupt reads
  return typed `ReadFailed` (`tests/game_data.rs` adds crafted huge-index/huge-size DBPF cases).
  (3) `extract_unit_templates(None)` resolves the configured/`SIMODER_SIMCITY_DATA_DIR` directory
  as documented (`schema4_game_data.rs` now covers it). (4) ignored-directory names are matched
  only on components below the scanned SimCityData root, in the shared provider and the
  `GameUiAssetProvider` copy (both covered by tests under an ancestor named `mods/cache`).
  (5) EA-byte and shared-provider wording in the changelog/`THIRD_PARTY_NOTICES.md`/tools README is
  narrowed to the removed unit-template asset with explicit debt; the shared provider is
  described as consumed by `simoder-mods` (d3d9 only configures its path).
- **Failure behaviour:** missing configuration, missing packages or missing Caspiar TGIs fail
  closed with `UnitError::GameDataUnavailable` naming the missing TGIs; corrupt packages or
  invalid EGB/unit data fail with `UnitError::GameData`. Regions without authored roads never
  request templates and still synthesize without game data. A reconfigured directory invalidates
  the cache; failures are not cached.
- **Parity evidence:** runtime extraction from installed `SimCityDataEP1.package` reproduces the
  prior full-state byte pins (`schema4_egb_state.rs`) exactly; the extracted records match the
  previous asset's twelve raw-record SHA-256 pins and are verified independently by
  `tools/region_units/verify_runtime_extraction.py` (now a verification tool, no generator, no
  EA output). `tests/common/game_data.rs` uses installed/ignored game data when present and
  otherwise synthesizes a small DBPF package with authored non-EA template records, so the
  unit-template tests pass without the removed `region_units.bin` EA asset
  (`SIMODER_TEST_FORCE_SYNTHETIC=1` forces that path); the separate tracked donor assets
  `state_donor.bin` and `region_props_donor.bin` were unchanged debt at that stage
  (resolved by WP7/T3a above), so that change did not claim the repository was free of every
  donor-derived EA byte.
- **Docs/notices/tests:** `tools/region_units/README.md`, `THIRD_PARTY_NOTICES.md` and the EGB
  section of `docs/formats/region-mods.md` describe the runtime source and fallback; new
  `schema4_game_data.rs` covers extraction ordering, errors and cache invalidation.
- **Remaining debt at that stage (resolved by WP7/T3a above):** `state_donor.bin` and
  `region_props_donor.bin` were also donor-derived EA data; they were intentionally unchanged in
  that scope and documented in `THIRD_PARTY_NOTICES.md` for the follow-up Product Owner decision.
- **Tests:** `cargo test -p simoder-mods --offline` (all integration suites + unit tests) with
  both installed game data and `SIMODER_TEST_FORCE_SYNTHETIC=1`.
### Installable diagnostics host surface (DevTools Diagnostics slice 1)

- **Always-on compiled-surface lane ring:** `resource_bridge::surface_observation` records every
  in-memory raw-resource mount attempt (capacity `8`, including failed/rejected builds) without the
  `surface-lane-probe` feature; the feature-gated log line remains unchanged in this slice.
- **Additive native host tables:** optional `SimoderModule_SetObservationApiV2` (`SdObservationApiV2`)
  exposes owner-checked read-only `host-status`, `region-load`, `surface-lane`, `runtime` and `logs`
  observations (8 KiB request / 256 KiB response bounds); optional `SimoderModule_SetToolApiV2`
  (`SdToolApiV2`) lets a trusted native mod register strict, bounded MCP tools into
  `HostToolRegistry` under host-derived `(mod_id, generation)` identity with generation revocation
  and an in-flight drain guard (`DrainV2` returns `SD_BUSY` until callbacks finish).
- **No baseline ABI or MCP server change:** `SdHostApiV2`, `SdHostExtV2`,
  `SD_CONTRACT_SHA256_HEX`, `simoder_mcp.dll` and its catalog are unchanged; external tools reach
  MCP through the existing `list_mod_tools` / `invoke_mod_tool` ABI. SDK declarations,
  `export_module!`, layout/export tests, host observation/tool tests, docs (`native-module-boundary`,
  `region-engine`, `logging`, `mcp-devtool`) and the native ABI contract were updated. No game launch,
  install or live verification was run by the implementer; live verification is performed by the
  lead and recorded outside the repository.
- **Build assessment fix (`verifiedText`):** `pe.rs::assess()` now compares `BuildAssessment::text_sha256`
  (raw on-disk `.text` bytes) against the dedicated `SUPPORTED_GAME_DISK_TEXT_SHA256`
  (`21f990de…` for retail `10.3.6.0`), so a genuine retail executable reports both
  `verifiedFile:true` and `verifiedText:true` in `host-status`. Only `verifiedFile` gates hook
  installation; `verifiedText` is diagnostic. `SUPPORTED_GAME_TEXT_SHA256` (`d187c192…`) is the
  separate loaded/relocated host compatibility pin (equal to
  `simoder_scripting::RETAIL_SIMCITY_TEXT_SHA256`; production host code does not read it, and
  runtime snapshots use the scripting constant). Added hermetic digest-comparison coverage plus an
  explicitly ignored retail-executable test for verified and tampered copies.
- **`runtime.activeRegionId` semantics documented:** the field is the existing UI-reported
  `IntegratedSimoderRuntime::active_region()` and may be `null` for a loaded city because Base drops
  its region context outside the main menu; it is not a load-state or native city-identity signal.
  No runtime semantics changed.
- **Post-audit host remediation (M-01 + SHOULDs):** the `logs` observation now drops oldest selected
  lines until the complete escaped/serialized JSON response fits `240 KiB` (raw pre-budget stays
  `96 KiB`), so control characters, quotes, backslashes and emoji cannot exceed the `256 KiB`
  observation bound. Rejected `surface-lane` reasons are clamped to at most `160` characters
  including the ellipsis; `DrainV2` uses a shared `drain_gate`, and failed native admissions whose
  cleanup drain is `Busy` are queued and retried before the next admission and at shutdown. Docs
  now state the actual full-file hook gate, the loaded-pin role, the trusted owner obligation, the
  declared-vs-effective `profile.controlRtSide` distinction and the aggregate MCP tool-list cap.
  Hermetic digest-comparison and Busy/admission-retry tests were added; the 14 pre-existing rustdoc
  warnings are unchanged (none in `pe.rs` or the slice-1 modules).

### `copyControlMapToHeightMap` multi-mod selection

- **Selector:** `RegionEnvironmentRegistry::copy_control_runtime_control_side` replaces
  `copy_control_runtime_profile` and resolves the session-published `control_map_rt_side` (the
  largest declared custom city side): a custom published city scope, an armed active profile, or
  any declared/registered non-vanilla profile selects it, and a cold compile before profiles/mount
  selects it from the resolved declaration pre-scan. Several declared profiles (`4 km + 8 km`,
  `8 km + 8 km`) no longer fail as `ambiguous` when a custom side is published; an unresolved
  pre-scan or Vanilla-only session keeps `no-profile`, and a `2 km` custom profile publishes
  `1024` and maps to the existing `vanilla` skip.
- **Compiled-surface lane:** the in-memory resource mount resolves the same published side through
  `RegionEnvironmentRegistry::published_control_map_rt_side` and threads it through
  `build_in_memory_dbpf_bytes_for_profile_with_session_side`,
  `substitute_surface_resource_with_control_side` and
  `patch_control_map_renderscript_with_control_side`, and includes it in the mount fingerprint. A
  `4 km` city in a `4 km + 8 km` session now gets the published `4096` control side on both the
  runtime selector and the compiled pixel-cache/RenderScript lane (matching the RenderScript
  control-map family it actually samples); a published `1024` keeps retail bytes.
- **Tests:** multi-profile resolver matrix (one profile, 4+8 km both orders, 8+8, 4+4, 2 km
  custom, unresolved/Vanilla-only), selector-level validated `4096` pointer/body, dual-lane
  RenderScript and compiled pixel-cache `4096` body tests, and fingerprint sensitivity to the
  session-published side.

### Region layout invariant: cities must not overlap

- **Validator gap:** a city's region-map box footprint is its real terrain extent; authored
  `[map]` `widthMeters`/`heightMeters` smaller than `city.widthMeters`/`heightMeters` used to be
  accepted (`validate_region_map` checked bounds and pairwise overlap against the authored box
  size, so the 3-city example's `2560 m` boxes hid three overlapping `8×8 km` cities in an
  `8×8 km` region). `validate_region_map` now rejects undersized authored boxes
  (`invalid-map-box`) and uses `max(authored, city extent)` in the bounds and overlap checks
  (touching edges stay allowed; `[map]` absent is unchanged).
- **Examples:** `RegionExampleThreeCities` / `RegionExampleAxesMixed` now use the admitted
  `32768 m` extent (4×4 grid of `8 km` cells): the three `8 km` cities in the central 2×2 block
  (`north (-4096, 4096)`, `east (4096, -4096)`, `south (-4096, -4096)`; default boxes, icon
  fraction 0.25) and `AxesMixed` (`highland (-4096, 4096)` 8 km + `lowland (4096, -4096)` 4 km).
  `mixedsizes` already tiled its `8 km` region without overlap.
- **Limits:** admitted square extents are `{2048, 4096, 8192, 32768}`; a `256×256 km` region
  (1,024 `8 km` cities) is not achievable with the fixed 4096² terrain / 2048² ED grids, the
  16-city state pool, the 64 declared sites, the 512 MiB package cap and the launcher's 2048²
  region map (±8192 m); the multi-city / chunk-rendering testbed steps are 16×16 → 32×32 → 64×64 km.

### Consent-aware save and exit read the complete active-city identity (follow-up)

- A consent-allow load of an out-of-scope city could be followed by a rejected
  `simcity_save_city` / `simcity_return_to_menu` (`no-consented-city`, `active-city-mismatch`):
  the admitted region's first in-city observation was treated as a region change against the
  stale menu region and revoked the admission, the exit raced the async UI-sync readiness tick,
  and `observed_city_identity` discarded `cityId` (the deny record hard-coded `city_id: 0`).
- `observed_city_identity` now returns `(regionId, cityId, cityUid)`; `exit_active_identity`
  prefers the native triple and falls back to UI region+UID when the box id is unread;
  `observe_context` keeps the admission through empty/partial observations, the admitted
  region's own observation and a menu preview during a load in flight, and clears it on in-game
  mismatch, a region change away, return-to-menu from in-game or after the admitted city was
  active (including through loading) and a new load dispatch. `admit_exit` allows all-id match
  or region+UID fallback, forwards unobserved identity to the router's live
  `requireConsentedTarget` check, and denies a positive mismatch with the observed triple.

### T8 live fix: the declared `2 km` (retail-side) custom city loads

- **Root cause:** the Schema 4 `2 km` city class derives the retail `2048 m` dimensions
  (`eco 128`, `f0 256`, `physics 256`, `control 1024`), so `CityDimensionProfile::is_vanilla()`
  classified its registered environment as vanilla: load-dispatch logged
  `city-scope custom=false env=0x534D0004 side=2048 source=load-dispatch reason=environment-adopted`,
  the instance-gate adopter cleared the selection, the target city's `InitGame` rejected with
  `region-gate kind=instance decision=retail reason=profile-inactive env=0x534D0004 profile=0x00000000`
  and the load ended in `SC_CITY_LOAD_FAILED_ERROR 102`. The authored 2 km state needs the
  profile-derived `PlayArea`/map-bounds overrides that only the open gate writes. The cross-city
  env churn in the multi-city region is the engine's own region load order (region state, every
  other city instance, then the target) and is benign.
- **Fix (`region_engine`, `simoder-d3d9`):** `apply_region` registers each declared city through
  `RegionEnvironmentRegistry::register_declared_city_profile`; `RegisteredProfile::declared_custom`
  makes `is_custom() = declared_custom || !is_vanilla()`, driving `refresh_active`
  (`custom_active`), `adopt_state_environment_with_layout`, the new
  `state_environment_is_custom`, the instance-gate adopter (`accepted`/alias layout) and
  `region_bootstrap`'s alias overlay. A declared 2 km city adopts its profile and logs
  `city-scope custom=true env=0x<env> side=2048` (`reason=environment-adopted` /
  `reason=instance-gate-adoption`). A plain registered `CityDimensionProfile::vanilla()` selection
  and unregistered vanilla 2 km cities keep the retail path. Dimension-dependent rendering/resource
  lanes stay retail for the 2 km class: `layer_resolutions()` keeps the retail table, the in-memory
  resource mount copies payloads verbatim (dimension-vanilla profile filtered), and the
  shadow-frustum override / `pathsTopDown` veto are skipped at `side <= 2048`.
- **Tests:** `declared_2km_custom_city_in_a_multi_city_region_adopts_its_profile` (declared
  `8/4/2 km` region loop, target 2 km profile/scope/scalars, 4/8 km unchanged, declared + unregistered
  vanilla 2 km retail unchanged) and
  `declaration_adapter_translates_authored_raster_class_to_policy_sides_for_4km_and_2km_cities`
  (authored `[rasters]` class 1024 → policy sides 512 at 4 km / 256 at 2 km in
  `DeclaredCitySpec`; unit test for the T8 declaration-adapter fix committed in `312e664`).
  Live 2 km load is the lead's step.

### Control-map RT boot ordering fix

- **Root cause:** the control family (`controlMapRT`/`controlMapRT2`/`controlMap4Cpu`/`controlMapDepth`)
  was created at the Vanilla-default `1024²` on an `8 km` city because the `4096` side publish landed
  after the D3D9 device attach and the first render-target-manager loop; the city load re-created the
  RTs from those descriptors without re-registering them. `shader_ps30.rs` constants and
  `layer_resolutions` remain unchanged (they were already `4096`).
- **Ordering fix:** the declaration pass now pre-publishes the declared control side from the cheap
  Schema 4 `city.toml` extent pre-scan before validation/package synthesis
  (`RegionEnvironmentRegistry::pre_publish_declared_control_map_rt_side`, `schema4_declared_city_sides`),
  and the first `CreateDevice` completion holds the device's return to the game until the pre-scan
  resolves (`await_control_map_rt_side_before_device`, bounded `1500 ms`, fail-closed log + current
  side on timeout). `2 km` stays `1024²`, `4 km` is `2048²`, `8 km` is `4096²` at `2 m/px`.
- **Diagnostic:** the `ControlMapRtSide` stub records the side resolved for each control-family
  record; the present path emits one bounded
  `control-map-rt-created side=<created> expected=<expected>` line per distinct pair.
- **Tests:** `control_map_boot::tests::*` (2/4/8 km expected-side table, pre-publish-before-profile
  ordering, device-gate wait/timeout fail-closed, bounded created-vs-expected reporter),
  `region_declaration_loader::declared_side_tests::*` (extent table and Schema 4-only pre-scan), and
  `stubs::gate_probe_tests::control_map_rt_side_stub_overrides_only_the_tagged_records` (the emitted
  stub records the resolved side). Live verification (8 km dump → 3×`4096²` control family) is the
  lead's; see ignored investigation evidence.

### Concrete load-failure reasons on the failed `load-result` record

- **Concrete load-failure UI alert (requirement 4):** the failed `load-result` now also publishes
  `LoadFailureAlert` (`load_diagnostics::load_failure_alert` / `latest_load_failure`) as
  `ModsUiSnapshot.loadFailure` (`reason`, `code`, `messageId`, `hint`, optional refusal `detail`,
  `regionId`, `cityUid`, `environment`, monotonic `sequence`). `Simoder-Base`'s `mods-ui` renders
  the dismissible `load_failure_modal` on `modal.overlay` with the concrete reason/code/hint and
  ids, so a failed load no longer ends only on the generic retail `10014` dialog; `add-failed`
  names `result=3`/`100142`, `unattributed` names that no cause was observed, and a successful
  `load-result` clears the alert (Vanilla/retail stays quiet). Base `locs/en.toon` + `pl.toon`
  carry the alert labels; `tests/services.luau` covers quiet success, concrete alert, dismiss,
  re-open on a newer failure and recovery.
- **Gap:** a failed load's last `region-load` line and ring entry were
  `stage=load-result outcome=failed result=1 message_id=10014 code=102 ids=region=…` with ring
  `reason=failed` even when the loader already knew the cause (the pending custom-size refusal,
  the absent/unregistered state-header environment); the saved/declared mismatch existed only as
  `city-scope pending`/`region-profile:` lines with no `102` mapping, hint or ring entry, and
  `LoadFailureReason::SavedDeclaredMismatch` was never emitted.
- **Load-result attribution:** `PendingLoadCause` + `state_header_failure_cause` +
  `load_result_line_with_cause` (`region_engine::load_diagnostics`): the `cEcoGame::InitGame`
  state-header adopter stores the cause for the load epoch **without logging it** (`env=0` →
  `no-environment-source`; unregistered env → `unknown-state-environment` with `registered=…`; a
  custom-size refusal adds `state_side=`/`retail_side=`), and `emit_load_result_line` consumes it
  only for a failed result: `reason=<token> env=<0x…|none> [state_side= retail_side=]
  [registered=…] ids=… detail="…"`. No observed cause → `reason=unattributed`; `ok`/`add-failed`
  never carry a failure reason. A successful retail fallback stays quiet (unchanged).
- **Mismatch record:** `environment_mismatch_line` / `emit_environment_mismatch` emit bounded
  `region-load stage=environment-decision outcome=warn code=102
  reason=saved-declared-environment-mismatch saved=0x… declared=0x… ids=region=… [city=…]
  detail="…"` (one per `(saved, declared, region, city)`; ring `kind=environment-decision`).
  `declared` exists only for a declared mod region template, so vanilla/retail saves never reach
  it.
- **Tests:** `state_header_failure_cause_names_absent_and_unregistered_environments`,
  `load_result_failure_names_the_pending_cause_or_stays_unattributed`,
  `failed_load_result_consumes_the_pending_cause_into_the_ring`,
  `refused_custom_state_forced_load_result_names_the_cause`,
  `environment_mismatch_record_names_saved_declared_code_and_hint`; existing refusal/ring/
  `load_result_line` tests updated for `reason=unattributed`. Gate: d3d9 lib 476/2, `--features
  game-automation`, x64+i686 check, clippy `--all-targets -- -D warnings` (`--no-deps` while other
  crates dirty), `git diff --check`.
- **Docs:** `docs/logging.md` ("Concrete failure reason on a failed `load-result`", "Saved/declared
  environment mismatch record", ring kinds, refusal line), `docs/architecture/region-engine.md`
  (shipped diagnostics paragraph, ring kinds, refusal, WARN scope).

### GPU/shader hardening after the BSOD audit

- `ps_3_0` injection now passes `validate_ps30_program` (framing, `ps_3_0` version, SM3 opcode
  allowlist/operand counts, `dcl`/`def` ordering, required `texld`, instruction bound) plus
  `inspect_shader_blob` before `CreatePixelShaderCache`; failure logs `REGION_SHADER reject …` and
  falls back to the game's original bytecode. Corrupted-blob and valid-blob unit tests added.
  System `IDirect3DShaderValidator9` remains anchored at the device `CreatePixelShader` wrapper
  (the CPU cache detour has no device pointer).
- Independent per-patch kill-switch `SIMODER_DISABLE_SHADER_PATCH` (one substitution off, region
  engine still on); pure switch tests.
- Layered render-target VRAM budget (`region_engine::vram_budget`, default **1024 MiB**, env
  `SIMODER_RT_VRAM_BUDGET_MIB`): 4/8/32 km quality estimates `202.6`/`810.3`/`2089.2 MiB` (control
  family `64`/`256`/`1024 MiB`); a `32 km` profile falls back to vanilla with WARN
  `city-scope vram-budget fallback=vanilla …`; over/under/boundary/override tests + activation
  fallback test.
- In-memory DBPF overlay bounded at **64 MiB** (`assembly::MAX_OVERLAY_BYTES`) for both declared and
  mounted payload totals; oversize refusal test added.
- Docs: `region-engine.md` hardening section/table, WARN log vocabulary; gates: d3d9 lib + feature
  tests, x64/i686 checks, clippy `--all-targets -- -D warnings` clean, `git diff --check`.

### MCP grant single source: `session.mutate` derives from `automation`; `mcp.allowGameActions` retired

- **Core (`simoder-formats`):** removed `McpConfig` and the `mcp` root table from `LoaderConfig` /
  `ToonBootstrapConfig`; `mcp` is now a non-functional unknown root key (reported once as ignored,
  never a grant). `automation` is the single source: its strict schema/validation already forces
  the exact city or sandbox class, and the new public `AutomationConfig::is_armed` predicate is the
  contract the native MCP module mirrors for `session.mutate`. The seeded `config.toon` never
  advertised `mcp`; an old config that still has it stays loadable and the loader logs
  `Unknown 'config.toon' key 'mcp' ignored`.
- **Native MCP module (`Simoder-DevTools-MCP`, coordinated change in `simoder-mcp`):**
  `grants.rs` parses the shared strict `automation` root table with identical fields, aliases and
  validation; an armed scope grants `session.mutate`, while a missing table, `sandbox: false`, a
  partial/invalid scope, or an unreadable/malformed document denies fail-closed
  (`WARN denied(config-invalid)`). The `mcp.allowGameActions` read and
  `SIMODER_MCP_ALLOW_GAME_ACTIONS` override are retired; the retired `mcp` table alone never grants.
  The startup line reports `game-actions=configured(automation)` / `disabled(default)`.
- **Migration:** existing installs delete the `mcp:` table from `simoder/config.toon` and drop
  `SIMODER_MCP_ALLOW_GAME_ACTIONS` from launchers;
  `automation: {sandbox: true, regionId, cityId, cityUid}` or
  `automation: {sandbox: true, sandboxClass: true}` is the only switch needed. Old configs keep
  loading; `mcp` is reported as ignored.
- **Tests:** `simoder-formats` 44 lib + 18 integration (retired `mcp` ignored/unknown, `is_armed`
  predicate, strict `automation`); `simoder-mcp` unit tests (exact/class automation granted;
  missing/`sandbox: false`/invalid denied; legacy `mcp` never grants; malformed/oversized/non-UTF-8
  config fail closed).

### MCP consent bridge: Base modal pump + catalog-derived names + MCP e2e pending/allow test

- **Base modal bridge (core):** `base_bridge` adds `BaseRuntimeHost::call_mods_ui_consent` and the
  `consent::BaseConsentPrompt` impl (`requestConsent`/`consentStatus`/`revokeConsents`); the
  authoritative `ConsentStore` adds bridge accessors (`pending_bridge`, `attach_bridge_id`,
  `apply_bridge_state`, `orphaned_bridge_ids`) and `pump_store_bridge`; `win32_game_operations::
  pump_consent_bridge` runs after the three Base ticks in `win32_ui_sync`; allowed/allow-region/
  denied/timeout/revoked/consumed Base decisions feed `ConsentStore::resolve`/timeout, orphaned
  prompts are revoked, and the core deadline stays authoritative. 3 pure pump tests with a fake
  port (open/poll/allow→consume→dispatch, region/deny/timeout, orphan revoke + retry open).
- **Catalog names:** `ConsentNameCache` (in `consent.rs`) caches validated region/city names from
  `regions`/`region-details` router replies keyed `(regionId, cityId)`; `game_operations::dispatch`
  feeds the cache after the game-thread read and the ABI admission uses cached names with the
  `Region {id}`/`City {id}` fallback only when absent; unsafe/partial names are skipped (test).
- **MCP e2e:** `tests/live_backend_tests.rs` adds `load_city_pending_consent_polls_then_dispatches_
  once_without_auto_retry` (pending → poll → allow → consume → dispatch, one host call per tool
  call, no auto-retry) and `load_city_consent_denial_is_a_readable_failure` (denial text, no
  pendingConsent, no retry).
- Gate: core `--lib --features game-automation` **478 passed / 2 ignored**; default check ✓; i686
  `--features game-automation` ✓; MCP **47 lib + integration (19 live_backend)**; clippy `-D
  warnings` clean; `git diff --check` clean. No live/game run; Base modal click-through +
  real-catalog name display remain S4.

### MCP consent wiring (partial): `pendingConsent` MCP flow + session-store prune; Base modal bridge pending

- **DevTools-MCP:** `simcity_load_city` accepts optional `consentId`; `NativeSessionRequest`
  carries it; the load-city packet includes `consentId`; a `SdResult::Denied` reply carrying the
  15-field `pendingConsent` JSON is returned as `result.pendingConsent` (state `pending`, no
  dispatch); retrying the same call with `consentId` polls while pending, consumes the allowed
  grant once and dispatches in that same call; denied/timeout/revoked/consumed stay readable tool
  errors; the tool never auto-retries the mutation. Tool schema + `docs/native-session.md`
  updated; `pending_consent_from_error` unit tests (47 lib passed, integration unchanged; clippy
  `-D warnings` clean).
- **Core:** `observe_consent_context` prunes per-session `CONSENTS` stores whose native owner is no
  longer active (owner generation end/unload) before forwarding the observation; ABI contract
  unchanged. Gate: `--features game-automation --lib` 474 passed / 2 ignored; default + i686
  checks pass; `git diff --check` clean.
- **Still open:** the Simoder-Base modal bridge pump (`BaseRuntimeHost` + `BaseConsentPrompt`
  adapter called from the `win32_ui_sync` Base ticks; anchors in
  ignored investigation evidence) and catalog-derived region/city names (fallback
  `Region {id}`/`City {id}` remains). Until the Base bridge lands, `pendingConsent` is returned but
  no in-game modal opens and the prompt ends by timeout/native deny. No live/game run.

### MCP consent wiring (partial): host ABI gate + MCP prompt-key parity; Base bridge and MCP poll pending

- **MCP grant parser (`Simoder-DevTools-MCP`, must-fix):** `grants.rs` `AutomationTable` now accepts
  the prompt keys (`allowPromptOutsideScope` default `true`; aliases `promptOutsideScope`/
  `allow_prompt_outside_scope`; `promptTimeoutSeconds` default `120`, `10..=600`, alias
  `prompt_timeout_seconds`) with the host's strict validation, so configs using them no longer deny
  `session.mutate`; the keys never change the grant decision. Tests: `simoder-mcp` 45 lib +
  integration pass, clippy `-D warnings` clean.
- **Host ABI (`win32_game_operations.rs`):** `ScopedOperation::LoadCity` accepts optional
  `consentId`; per-session `ConsentStore` map keyed by `(owner, session)`; outside-scope
  `load-city` calls `consent::admit_load` before the router packet. A pending receipt is written as
  the `PendingConsent` JSON in the reply buffer with `SdResult::Denied` and no game job is reserved or
  enqueued; a resumed allowed `consentId` is consumed once and dispatches the consented exact target
  (in-scope/sandbox-class unchanged; denied/timeout/revoked/consumed return the gate's denial); the
  existing commit-time `authorize` (`effective` scope, permit, view) stays. `win32_ui_sync` feeds
  `observe_consent_context(phase, region, cityUid)` from the UI observation so stale consent is
  revoked and decision lines are logged (`simoder.consent`).
- **Still pending (S3c):** the Simoder-Base modal bridge (`mods-ui.requestConsent`/`consentStatus`/
  `consumeConsent`/`revokeConsents` through the Base call bridge; `consent::BaseConsentPrompt` trait
  seam is in `consent.rs` — until wired, the host does not open the modal and only a native
  cancel/deny resolves a pending prompt) and the DevTools-MCP `pendingConsent` poll/consume tool
  flow (load-city returns/polls the receipt, consumes via the host route, never auto-retries).
- Tests: `simoder-d3d9 --lib --features game-automation` 474 passed / 2 ignored (new
  `load_city_accepts_optional_consent_id_for_resume`; 11 `consent::tests`); default lib 429 passed;
  default + game-automation i686 checks pass; `git diff --check` clean. No live/game run.

- **Native-host scan follow-up:** the separate `win32_native.rs` scan (the native `.dll` host
  scan that logged `Skipped mod directory 'simoder.schema4-superflat': manifest TOML parse
  error: unknown field 'contract'` on the live startup even though the ModManager discovery
  mounted the mod) now routes Schema 4 dirs before the generic parser:
  `native_scan_policy::native_scan_disposition(dir)` (shared `detect_mod_route`) →
  `Schema4Region` logs one Debug line and is skipped before the native-hosting scan; a stray
  `.dll` in a Schema 4 dir gets one accurate Warning (`no [native] declaration, so no native
  module is loaded`); malformed Schema 4 manifests stay handled by the validator
  (`invalid-manifest`); native `.dll` discovery/trust, `simoder.base` and schema-2/3 handling are
  untouched. Tests: `native_scan_policy` 2/2 (valid/malformed Schema 4, schema-2, legacy
  `region.toon` + schema-2, empty dir). Docs: `region-mods.md` "Discovery and installation"
  native-host scan paragraph. Gate: d3d9 lib 458/2 (+ game-automation 508/2), x64+i686 check,
  clippy `-D warnings` clean, doc link check 62/62.

### 8 km fill: `roadMaskPS` height-map UV retargeted to the active side

- **Root cause of the fill geometry/resolution reports on the custom 8 km city** (the earth
  overlapping the road deck at ramp ends/loop curves and the visible "schodki" at level +2, Vanilla
  2 km clean): the runtime `roadMaskPS` fill profile samples the height map as
  `worldPosition.xy * flatteningExpansion.zz + flatteningExpansion.ww`, and the engine-supplied
  `flatteningExpansion` global keeps the retail `2048 m` UV scale on a custom side — so the
  8 km city read the wrong footprint/fill height. The RenderScript patch rescales
  `controlMap`/`combinedContourMap`/grass consumers but did not touch the `roadMaskPS` UV pair.
  (`terrain.control`/`terrain.normal` are planned-but-not-generated derived artifacts on both
  sides — not the delta; the control RT is A8R8G8B8, not R32F, with `B` as the cut weight.)
- **Fix:** `patch_control_map_renderscript` now rewrites both `roadMaskPS` height-map UV lines'
  `flatteningExpansion.zz`/`.ww` pair to the active side's literals — `(1.0 / 8192.0)` and `(0.5)`
  for 8 km, `(1.0 / 4096.0)` for 4 km; a partial/unexpected spelling fails the patch closed. The
  metre/vertical constants stay independent of the side and are deliberately unchanged:
  `flatteningExpansion.x` hull (`1.0` from slot 730), `distMeter = flatteningExpansion.x * 8` (the
  height map is 8 m/px at both 256²/2048 m and 1024²/8192 m), `flattenTolerance 12.0` /
  `lerpTolerance 16.0`, vertical `* 2048`/`+1024`/`/2048`; the Vanilla 2 km path (control side 1024)
  returns the source byte-identical. `RenderScriptPatchResult::flattening_rewrites` counts the
  rewrites; the mount probe reports `flattening=…`.
- **Tests:** `region_engine::renderscript::tests::roadmask_flattening_uv_is_retargeted_to_the_city_side`
  (8192 → the literals in both lines, the metre constants and the VS `.x` unchanged, Vanilla
  unchanged, 4096 → `1.0 / 4096.0`), `roadmask_flattening_partial_uv_line_fails_closed`; existing
  renderscript/assembly tests green. Gate: d3d9 lib 471/2; game-automation 525/2; x64+i686 check;
  clippy `--all-targets -- -D warnings` (default + game-automation); `git diff --check`.
- **Docs:** `region-engine.md` (the retarget + why the metre constants stay); note
  ignored investigation evidence.

### rt-dump: fail-closed native-contract handshake + bounded shader copies

- **Root cause (bisected):** at `f08ceb0` `d3d9_frame.c::copy_{vertex,pixel}_shader_prefix` passed
  `copy=min(size,256)` to `GetFunction` on a 256-byte stack buffer; D3D9 writes the whole shader
  regardless of `*pSizeOfData`, so the first bound shader >256 B overran the stack → BEX/AV at
  startup (splash draw). The fix landed in `b73c001` (malloc scratch bounded by 65 536 B, prefix
  capped at 256, draw-slot ownership moved to `device_proxy/native`); post-`b73c001` logs show
  `simoder.draw-capture Armed … source=config` and the rt-dump surface dump running. The old
  `win32_frame_capture.rs` draw-slot table was replaced there as well.
- **Hardening:** the native/Rust contract is pinned in one handshake —
  `simoder_d3d9_draw_capture_init(frame, sink, record_size, prefix_bytes, max_shader_copy_bytes)`
  with a C compile-time static assert (prefix ≤ max copy ≤ 65 536), Rust
  `MAX_SHADER_PREFIX_BYTES = 256` / `MAX_SHADER_COPY_BYTES = 65_536`, and the record-size check;
  any mismatch logs one `draw capture unavailable reason=native-contract-mismatch …` line and
  disarms the capture (never crashes the game).
- **Tests:** `rt_dump::draw::tests::native_draw_shader_copy_bounds_are_pinned_for_the_handshake`;
  pre-existing rt-dump test dead-code/constant lints fixed. Gate: feature-set x64+i686
  `cargo check`; lib 469 / game-automation 523 / feature-set 600 passed (2 ignored); clippy
  feature-set `--all-targets -- -D warnings`; `git diff --check`. Build:
  `cargo build -p simoder-d3d9 --release --target i686-pc-windows-msvc --features
  game-automation,engine-hook-probe,rt-dump --offline`.
- **Docs:** `logging.md` (`draw capture unavailable reason=…`), `region-engine.md`; note
  ignored investigation evidence.

### Consent exit: the active city comes from the native observation, not the Base UI strings (follow-up)

- **Live (build `5F8585BD`):** the consent load worked (`allow scope=city`, `region-load ok ids=region=46`)
  but the exit still denied: `action=exit city=-/-/- decision=deny reason=active-city-mismatch` → the
  old `requireActiveSandbox`. Root: the exit read used `runtime.active_region()`/`active_city_uid()`
  — the Simoder-Base UI-reported strings, empty inside a loaded **retail** city
  (`city-scope custom=false`); the native `city_readiness_v1` observation (`RegionID`/`ActiveCityUID`,
  (46, 1026) in the live session) was already available from `win32_ui_sync` →
  `engine_observations::observe_city`.
- **Fix:** `engine_observations::observed_city_identity()` (latest `CITY_READINESS.last_ready`);
  `game_operations::exit_active_identity(native, ui_region, ui_city_uid)` — native identity
  authoritative, UI strings fallback; `win32_game_operations` feeds it into `admit_exit`. With the
  native (46, 1026) matching the admitted city, the exit logs `mcp-consent id=… action=exit
  city=46/70/1026 decision=allow reason=consented-active-city scope=city` → consented router packets
  → the JS `requireConsentedTarget`. No-consent stays `no-consented-city`; a mismatched active
  identity denies and clears the admission; the configured exact-sandbox path is untouched. The city
  grant (`scope=city` from the modal Allow) and `region-session` are both recorded from the grant.
- **Tests:** `game_operations::tests::exit_active_identity_prefers_the_native_observed_city` (native
  (46,1026) with empty UI strings → (46,1026); native beats stale UI 44/1397555200; UI fallback;
  invalid → none); `consent::tests::city_grant_exit_resolves_the_native_active_city_and_allows`
  (city grant → resume → loading/city; empty read reproduces the observed deny; native identity →
  allow with `scope=city`; mismatch denied/cleared); the tests retained. Gate: d3d9 lib
  469/2; game-automation 523/2; `region_engine` 52/52; x64+i686 check; clippy `--all-targets -- -D
  warnings` (default + feature); `git diff --check`.
- **Docs:** `mcp-devtool.md`, `logging.md`; note ignored investigation evidence.

### Consent-allowed exit: return-to-menu/save/close accept the consented active city

- **Live (build `3E60B2EF`):** after the user allowed an out-of-scope load (region 46 `VanillaTests`
  / "Trinity Point", consent `c1`, `region-session`), `simcity_return_to_menu` was rejected with
  `The active SinglePlayer city is outside the configured Sandbox.` The string is embedded JS in
  `d3d9.dll` (`game_operation_router.js::requireActiveSandbox`): `SaveCity`/`ReturnToMenu`/
  `CloseGame` route `sandbox_router_packet` to the configured Sandbox 44/66/1397555200 while the
  active city is the consent-loaded 46/70/1026 (the `sandboxClass` path also runs
  `verifySandboxCity`, which an out-of-scope city fails).
- **Fix (d3d9):** `consent.rs` adds `AdmittedCity` recorded when `admit_load` dispatches via a
  consent grant (city or region-session auto-allow), cleared on non-consent/in-scope loads,
  return-to-menu/mod-reload revocation, public `revoke_all`, and when the observed active
  city/region differs outside `loading`; `ConsentStore::admit_exit(phase, region, cityUid, now)`
  returns the admitted target only when active `(region, cityUid)` match and logs `mcp-consent
  id=… action=exit city=<r>/<c>/<uid> decision=allow reason=consented-active-city
  scope=<city|region-session>` (or `deny reason=no-consented-city|active-city-mismatch`).
  `game_operations.rs` adds `is_exit_operation()`, `consented_router_packet(target)`
  (`{op:"save-city"|"return-to-menu"|"close-game","consentedTarget":target}`) and
  `consented_exit_save(target)`; the existing `router_packet`/`prepare_exit_save` are unchanged.
  `win32_game_operations.rs` reads the active `(region, cityUid)` + phase, calls `admit_exit`,
  flushes the consent logs and uses the consented packets only when matched.
  `game_operation_router.js` adds `requireConsentedTarget` (SinglePlayer finalized active city ===
  `consentedTarget`); save/save-before-exit/return/close use it only when `packet.consentedTarget`
  is present, else keep `requireActiveSandbox`/`verifySandboxCity`. Unconsented/unloaded cities keep
  the old rejection; configured exact-scope packets unchanged.
- **Tests:** `consent::tests::consent_loaded_city_allows_exit_and_revokes_on_return_or_change`
  (allow-region → resume consume → loading/ingame → exit allowed + allow line; city change
  clears/rejects; fresh consent → return-to-menu revokes; no-consent deny line; configured-sandbox
  city not admitted via `admit_exit`); `game_operations::tests::consented_exit_packets_carry_the_admitted_target`
  (save/return/close/save-before-exit shapes, non-exit `None`, configured packet untouched). Gate:
  d3d9 lib 469/2; game-automation 521/2; `region_engine` 52/52; x64+i686 check; clippy
  `--all-targets -- -D warnings`; `git diff --check`.
- **Docs:** `mcp-devtool.md`, `logging.md`; note ignored investigation evidence.

### Cold-compile identity by bytecode body

- **Live (20:38 build `574f609`):** the record diagnostics showed idx 0..5 = `SP_Graphics/…`
  (`match=none`) and no copy-hinted record → the copy PS record was not reached by name. Locating
  evidence: in the q0 `0x40212004` payload the stock 120-byte `RETAIL_COPY_CONTROL_INSTRUCTIONS`
  body occurs exactly once at offset **5844768**, inside a **740-byte compiled slot** at
  `5844148..5844888` (body at slot `+620..+740`, after the CTAB/comment block
  `controlMapSampler`/`ps_3_0`/HLSL compiler string); the ASCII `copyControlMapToHeightMap` at
  76098 is a separate name/table entry (with `0x19` length + DBUG header), not the
  `SP_Graphics/…` cache-record name. The selector already receives `orig_bytecode` (= `esi`, the
  compiled program pointer pushed at the seam), so identity can be content-based regardless of
  record name/order.
- **Fix:** `shader_ps30.rs` adds `COPY_CONTROL_MAP_STOCK_BODY` (re-export of
  `RETAIL_COPY_CONTROL_INSTRUCTIONS`), `COPY_CONTROL_MAP_PROGRAM_SLOT_LEN = 740`, and
  `copy_control_map_program_kind(program, control_rt_side)` → `Some("stock")` if the retail
  120-byte body is in the sample, `Some("patched")` if the first 120 bytes of the canonical neutral
  4-tap body for the active side are present (already-substituted pixel cache; side-specific),
  else `None`. `hooks.rs::select_pixel_shader_bytecode` resolves the control side first, reads up
  to 740 bytes at `orig_bytecode` via `read_bytes_exact`, and matches on **name OR bytecode
  body**; the 160-byte record + name-at-any-offset remains as fallback/diagnostics. Record
  diagnostics are bounded at the first 64 cache records plus any record with `copy`/`Copy` hint,
  name match or bytecode match (max 96 lines/process), format `REGION_SHADER copyControlMap record
  idx=… ptr=… read=… match=… bytecode=<none|stock|patched|unread> name="<record name>" bytes=[…]`;
  on a match the existing `REGION_SHADER copyControlMap path=runtime body=neutral-4tap
  control_rt_side=<4096|8192>` fires. The balanced stub, declared-profile resolution and
  the control-side check unchanged.
- **Tests:** `copy_control_map_program_is_identified_by_its_bytecode_body` (stock 120 B at
  `+620..740` → `stock`; canonical 4-tap first 120 B at `+620..740` → `patched`; 8192 side rejects
  the 4096 body; unrelated program → `None`; existing record-layout/name tests retained). Gate:
  d3d9 lib 469/2; game-automation 519/2; `region_engine` 52/52; x64+i686 check; clippy
  `--all-targets -- -D warnings`; `git diff --check`.
- **Docs:** `region-engine.md`, `logging.md`; note ignored investigation evidence.

### Cold-compile shader record: the ASCII name at record+0x14

- **Live (20:34 build `8f6fcfa`):** the name observation at the hook showed the record at
  `0x184A0008` = a `0x150`-byte cache record (array `0x00E7D898`, stride `0x150`): a 20-byte header
  (`01 00 00 00`, uninit `CD`s, pointer-ish `0x00952D98`, `E7 00 00 00`, `06 00 08 00`) then the
  **ASCII NUL-terminated shader name at record+0x14** (`SP_Graph…` = record). 's
  UTF-16-at-base inference was wrong: the `0x008F1420` 0x40-byte read/word-swap is a different
  record field, not the name at offset 0. Seam unchanged: `0x00548EBB` (`CreatePixelShaderCache`)
  is the only name-based PS cache loader; `0x4F36C4` is the pool drain (`EBX` = 0x10 counter);
  `0x5458CD` the shader-set builder (out-slot + bytecode, no name); `D3DXCompileShader` is the
  runtime VS wrapper → `select_compiled_shader`, not copy. The copy record comes later in the same
  loop; the previous fixed-offset/once checks were silent for it.
- **Fix:** `copy_control_map_name_offset(record)` scans the first `96` bytes for the **exact** ASCII
  `copyControlMapToHeightMap\0` at **any offset** (plus the 26-code-unit UTF-16 form LE/BE at any
  offset for other shapes); prefix/suffix/case/length variants reject. The selector reads one
  96-byte record sample at `EBX` via `read_bytes_exact`, matches via that offset, and logs bounded
  `REGION_SHADER copyControlMap record idx=<n> ptr=0x… read=<ok|failed> match=<none|0x14>
  bytes=[first 48 hex] ascii="…"` for the **first six records and any record containing `copy`/
  `Copy`** (max 16 lines/process). On match the existing `REGION_SHADER copyControlMap path=runtime
  body=neutral-4tap control_rt_side=4096` fires; `skip reason=name` stays bounded once. The
  balanced stub, declared-profile resolution and the control-side check unchanged.
- **Tests:** `native_record_name_is_ascii_after_the_twenty_byte_header` (live 20-byte header +
  `SP_Graph` → `None`; name at `+0x14` → `Some(0x14)`; extra-`CD` `+0x15` → `Some(0x15)`; ASCII/
  UTF-16 at offset 0; extended/case reject); existing name-predicate test retained. Gate: d3d9 lib
  469/2; game-automation 519/2; `region_engine` 51/51; x64+i686 check; clippy
  `--all-targets -- -D warnings`; `git diff --check`.
- **Docs:** `region-engine.md` (record layout + any-offset match), `logging.md` (record
  diagnostics); note ignored investigation evidence.

### Cold-compile shader name is a UTF-16 wide record

- **Live (20:26 build `1694ba0`):** the selector ran but logged `skip reason=name`. Root cause
  (disassembly of `CreatePixelShaderCache` `0x00548DA0`): `EBX` at `0x00548EBB` is the 0x150-byte
  shader-cache record base whose first `0x40` bytes are a **32-WCHAR UTF-16 name** — the record
  array `0xE7D898`, stride `0x150`; `0x00548E40 lea ebx,[eax+ecx]`; `0x008F1420` reads
  `2*0x20 = 0x40` bytes into `EBX` and byte-swaps every 16-bit word (stream UTF-16BE → record
  UTF-16LE) — not an ASCII 32-byte buffer; the selector compared the first 26 bytes against ASCII
  and failed at byte 1. The ASCII `copyControlMapToHeightMap` in the `0x40212004` payload (offset
  76098, preceded by `0x19` length + DBUG header) is a bytecode/comment name, not the record name;
  no on-disk UTF-16 copy exists. The PS helper `0x004224E0` has three callers — only `0x00548EBB`
  (the cache loader) passes a name record; `D3DXCompileShader` is the runtime vertex
  compiler wrapper, not the copy PS; the vertex twin `0x0054B887` uses the identical `0x008F1420`
  0x20-WCHAR read. No new hook is needed: the copy PS cold load is the `0x548EBB` seam once the
  name matches.
- **Fix:** `is_copy_control_map_shader` accepts the ASCII name+NUL **or** the exact
  26-UTF-16-code-unit name+NUL in **LE or BE** (`[byte,0]` / `[0,byte]`), exact only (no
  prefix/suffix/case/length tolerance); added `_LEN` (26) / `_WIDE_LEN` (52) constants. The
  selector reads both the 26-byte ASCII and the 52-byte wide overlays via `read_bytes_exact`,
  accepts either; on the first failed name check logs one bounded `REGION_SHADER copyControlMap
  name ptr=0x… read=<ok|failed> ascii=<bool> wide=<bool> bytes=[…] ascii="…"` (first 32 bytes hex +
  printable), then the existing `skip reason=name`.
- **Tests:** `shader_name_predicate_requires_the_exact_native_name` covers the 32-WCHAR LE record
  (with the 64-byte record tail sliced), BE, wrong case, and the existing
  missing/extended/trailing/truncated rejects; `x86_stub_emitters` unchanged green. Gate: d3d9 lib
  469/2; game-automation 519/2; `region_engine` 50/50; x64+i686 check; clippy
  `--all-targets -- -D warnings`; `git diff --check`.
- **Docs:** `region-engine.md` (the UTF-16 record name + the seam facts), `logging.md` (the name
  observation line); note ignored investigation evidence.

### Cold-compile stub stack balance — startup crash fix

- **Live (20:17:56, build `c6da160`):** the game APPCRASHed at the cold start
  (`SimCity.exe 0xc0000005`, "unknown module" = the emitted stub memory; log ends at
  `CHUNK_SHADER vs_retargeted total=16`). Root cause: the ungated `createPixelShaderCache` stub's
  entry `9C 50 58 9D` (`pushfd; push eax; pop eax; popfd`) was net-zero, so the tail
  `5A 59 9D` (`pop edx; pop ecx; popfd`) consumed the `orig_bytecode` slot / shifted `ESP` and
  `[esp+0Ch]` addressed `out_shader` instead of `orig_bytecode` → the original call's wrapper args
  and return path were corrupt. The old gated stub only survived because its closed gate took the
  balanced retail branch (`pop eax; popfd` + orig call); the custom path's imbalance was latent.
- **Fix (`emit_create_pixel_shader_stub`):** the entry now saves all four words across the selector
  — `9C 50 51 52` (`pushfd; push eax; push ecx; push edx`) — the arg/update slots are recomputed
  for four saved words (`push dword ptr [esp+10h]` forwards `orig_bytecode`, `mov [esp+10h], eax`
  updates the entry slot), and the tail `5A 59 58 9D` (`pop edx; pop ecx; pop eax; popfd`) pops
  exactly the four saved words, restoring entry `EFLAGS`/`EAX`/`ECX`/`EDX` before
  `call orig_create_ps_va`; at the original call `ESP=S`, `[S]=selected bytecode`,
  `[S+4]=out_shader`, and the appended `jmp back` resumes the caller cleanly. Selector/profile
  logic from unchanged; no gate. The `d3dxCompileShader` stub was checked —
  separately balanced (`push ebp/mov ebp`, 10 `__stdcall` args, `push eax` HRESULT + `push ppShader`,
  selector, `add esp,4`, `pop eax`, `leave; ret 28h`), untouched.
- **Tests:** `x86_stub_emitters` pins the entry saves `9C 50 51 52`, the `[esp+10h]` offsets
  (`FF 74 24 10` / `89 44 24 10`, no `0Ch`), the tail `5A 59 58 9D`, the selector call at 9, the
  original call at 25, the 30-byte length and the absence of an active/city scalar compare;
   profile tests (3) and the existing suite green. Gate: d3d9 lib 469/2; game-automation 519/2;
  `region_engine` 50/50; x64+i686 check; clippy `--all-targets -- -D warnings`; `git diff --check`.
- **Docs:** `region-engine.md` (stack-balance note); note ignored investigation evidence.

### Cold compile: runtime copy-control resolution via the declared profile

- **Live (20:11 load of `d23d02f`):** the fix did not fire — no `REGION_SHADER copyControlMap
  path=runtime` line. At the cold shader compile (20:11:27–28) the declared profile is registered
  (20:11:26 mount) but `active_env`/city scope are not (20:11:33 arm, 20:11:56 scope), so
  `active_profile()` and the old `custom_active` stub gate both rejected.
- **Fix:** `profile.rs` adds `DeclaredCustomProfile { None, Single(profile), Ambiguous }`,
  `declared_custom_profile()` (sole registered non-vanilla profile; vanilla ignored; several →
  ambiguous) and `copy_control_runtime_profile()` with precedence: published city scope decides
  (custom → owning profile; published non-custom → `Err("vanilla")`, so a vanilla city keeps the
  original) → armed active profile → sole declared/registered profile (cold compile) →
  `no-profile`/`ambiguous`. `hooks.rs::select_pixel_shader_bytecode` resolves through it, checks the
  name (`name`) and control side (`vanilla`), installs the canonical neutral 4-tap body (4096/8192)
  and logs `REGION_SHADER copyControlMap path=runtime body=neutral-4tap control_rt_side=<n>`; every
  original-bytecode decision logs one bounded `REGION_SHADER copyControlMap skip
  reason=<no-profile|name|vanilla|ambiguous>` per reason (Info, `simoder.region`).
  `emit_create_pixel_shader_stub` is now **ungated** at the cold seam (no `custom_active`/
  `city_environment_known` compare; EFLAGS/EAX/ECX/EDX preserved) — the selector is the single
  decision point.
- **Tests:** `profile::copy_control_profile_tests` (cold compile with city scope + active env None
  picks `Single(Balanced)`/`Ok`; published non-custom scope → `vanilla`; custom scope/armed → `Ok`;
  two declared → `ambiguous`; empty/vanilla-only → `no-profile`); `x86_stub_emitters` updated for
  the ungated 31-byte cold selector; existing tests green. Gate: d3d9 lib 469/2; game-automation
  519/2; `region_engine` 50/50; x64+i686 check; clippy `--all-targets -- -D warnings`;
  `git diff --check`.
- **Docs:** `region-engine.md` (cold timeline + declared-profile resolution), `logging.md`
  (skip reasons); note ignored investigation evidence.

### Cut/fill mound geometry: the runtime copy-control compile was city-gated (stock body + POINT) — profile-gated cold compile

- **Live (15.12.2026 ~19:55):** the roadbed cut/fill mounds (the "mounds"/subbase) at bridge-ramp
  junctions are visibly **bigger** on the Schema-4 8 km than on a Vanilla 2 km city. Not density
  (2 m/px control + 8 m/px height in both) and not the decode constants: the runtime-compiled
  `copyControlMapToHeightMap` is created **before** `cEcoGame::InitGame` publishes the city env, and
  `CreatePixelShaderCache` was city-gated → the cold compile was rejected → the runtime copy stayed
  the **retail stock body** while the RenderScript had already switched `s14` to `D3DTEXF_POINT` →
  the stock body sampled **nearest-neighbour** instead of Vanilla's `LINEAR` bilinear → the fill's
  height jumped at the texel edge. On the pre-`5ab3bb1` build the retired 4-sample runtime body also
  averaged only `R` (flat `h=0.5 → 127/255 → −4.02 m`; fill `+4.5 m → 128/255 → +4.02 m` → mound
  8.04 m vs stock 4.53 m, **1.77×**).
- **Decode (pinned by `canonical_body_matches_stock_height_geometry_and_retired_4sample_does_not`):**
  stock 120 B = `def c0 = (1/255, 1/4096, 0, 0)` + one `texld` + `mad R + G/255` + `mad −B/4096` →
  `h = R + G/255 − B/4096` on the `A8R8G8B8` RG-split control data (`R = floor(h*255)/255` coarse
  8.031 m, `G` fine 0.0315 m, `B` road weight) writing normalized `h` to the R32F height map; the
  canonical neutral 4-tap decodes the identical `h_i` per texel (`def c1 = (1.0, 1/255, −1/4096, 0)`)
  and bilinearly blends with `c2.z = 0`/den 1 — algebraically **identical** to stock (only the
  stock's 8-bit channel interpolation RG wrap ≤ ~4 m differs).
- **Fix:** `emit_create_pixel_shader_stub` uses `emit_profile_gate` (no city-env compare/reject log);
  `select_pixel_shader_bytecode` falls back to the armed `active_profile()` only while no city scope
  is published (a published non-custom scope keeps the original bytecode) → the selector installs
  the canonical neutral 4-tap body for the active control side and logs `REGION_SHADER
  copyControlMap path=runtime body=neutral-4tap control_rt_side=<4096|8192>`; `s14` `POINT` now
  pairs with the manual bilinear → the runtime geometry equals Vanilla stock. Body/owner, RG-wrap
  fix, neutral road weight, 4096/8192 parameterisation, validation and kill-switch unchanged.
- **Tests:** the geometry test (stock vs canonical equality, `c1`, `B` cut, retired 1.77× mound);
  `x86_stub_emitters` updated to the profile-gated stub (no `city_environment_known` compare;
  selector called from the cold branch); existing shader/stub tests pass; `schema4_region_loader`
  clippy `as_chunks` fix (test-only). Gate: d3d9 lib 466/2; game-automation 516/2;
  `region_engine` 50/50; x64+i686 check; clippy `--all-targets -- -D warnings`; `git diff --check`.
- **Docs:** `region-engine.md` "Cold compile and geometry "; note ignored investigation evidence.

### EcoData (`eco.png`) authoring — road cut/fill terrain material

- **Live (15.12.2026 ~19:50):** the Schema-4 SuperFlat's road cut/fill ("podbudowa") terrain rendered as
  brown dirt while a Vanilla region renders it as grass. Root (material, not density): the ED tiles
  `03E421ED:6BEC5DFF` ×341 are the donor flat A8R8G8B8 `0x00FF00FF` (R=soil 255, G=forest 0,
  B=groundwater 255); the shipped SuperFlat's eco is soil, a Vanilla region's is forest/grass.
- **Format:** optional `regions/<region>/eco.png` — static **RGB8**, exact fixed **2048²** ED field
  (`SHARED_ED_GRID` 16×16 × 128² words; the same 2048² eco is accepted for 2/4/8 km regions; 16 km is
  not a v1 region extent); lanes **R=soil, G=forest, B=groundwater** → A8R8G8B8 `0x00RRGGBB`
  (donor flat `(255,0,255)` = `0x00FF00FF`, flat forest `(0,255,0)` = `0x0000FF00`). Absent =
  the current donor soil ED (backward compatible). `region.eco` is an implicit region raster role
  parallel to `region.terrain` (dictionary v1 unchanged, 11 roles); existing raster RuleIds are
  reused (`raster-format`, `raster-extent-mismatch`, `ambiguous-raster` — `eco.png` + deprecated
  `eco.raster`) — no new RuleId, matrix count stays 24; the source digest/cache includes `eco.png`.
- **Synthesis:** `ED_FIELD_SIDE`/`ED_FIELD_WORDS`, `eco_word`, `EdTile`, `ed_tile_bytes_from_words`,
  `ed_tiles_from_field` (mip0 16×16 crops; coarse 2×2 per-channel `sum/4`); the plan resolves
  `eco.png` (or the alias) → field → tile bytes by instance; absent → the donor `ed_tile_bytes()`.
  A donor-flat eco reproduces every shipped tile byte-identically (`ED_TILE_DONOR_SHA256`); a forest
  eco emits all 341 `0x0000FF00`; a pattern eco maps lanes + mip quadrants.
- **Migration:** `simoder-convert migrate` extracts the legacy `03E421ED:<regionEnv>` mip0 → the
  2048² field, verifies all 341 tiles round-trip via `ed_tiles_from_field`, emits RGB8 `eco.png`
  (R=word>>16, G=word>>8, B=word); the shipped donor flat → flat soil `(255,0,255)` byte-exact;
  fixtures include the full ED set; `eco.png` mapped, ED no longer unmapped.
- **Examples:** `RegionExampleSuperFlat` re-migrated (eco flat soil) then overridden to **flat forest**
  2048² RGB8 (`15,385 B`, SHA-256 `ed554c88…`) so the "flat forest box" renders the grass fill like
  Vanilla; PROVENANCE/README updated; the six synthetic examples omit `eco.png` → donor soil
  default (documented). Validator 7/7 + both negatives exit 0.
- **Tests:** `tests/schema4_eco.rs` 7/7 (donor-flat parity/instance set/DBPF round-trip/determinism;
  forest words; quadrant pattern lanes + coarse root; absent default; format/extent/ambiguity/alias
  validation; 2/4/8 km extents; tiles API); `schema4_region_loader` fixture authors a forest eco and
  asserts 341 ED under `0x6BEC5DFF` with forest words + header; convert tests decode `eco.png`
  (2048² RGB8 flat soil) and rebuild all 341 donor tiles byte-for-byte; `schema4_tiles` ED anchors
  unchanged. Gate: mods full suite; d3d9 lib 465/2; game-automation 515/2;
  `schema4_region_loader` 6/6; convert tests; examples validator 7/7 + negatives; x64+i686 check;
  clippy `--all-targets -- -D warnings`; doc link check 71/71; `git diff --check`.
- **Docs:** `region-mods.md` (layout + Rasters table + "EcoData (`eco.png`) — road cut/fill terrain
  material" + ED synthesis bullet), `region-authoring.md` (EcoData authoring), ADR-0004 bullet,
  README/PROVENANCE; note ignored investigation evidence.

### Copy-control shader: one neutral 4-tap RG-decode body for both the pixel-cache and runtime paths

- **Live (15.12.2026 ~19:30):** the roadbed/sub-base fill bleed returned at bridge-ramp junctions on the
  Schema-4 city while `ced2cd7`'s pixel-cache 4-tap weight neutralisation (`def c2.z` 7.0 → 0.0) was in
  the build. Root: a **second** `copyControlMapToHeightMap` replacement body existed — the runtime
  **4-sample** body (`shader_ps30.rs::COPY_CONTROL_MAP_FLOAT32_PS30`: `def c0 = 0.25×4`, `def c1..c4`
  = ±1/4096 offsets, 4×texld average, direct float32 RG, no RG-decode, no road weight; ±1/4096
  hardcoded for control side 4096) returned by the runtime detour
  `hooks::select_pixel_shader_bytecode`. The ±1-texel box average (±2 m at 2 m/px) blurred the fill's
  raised height onto the road edge.
- **Fix — one owner:** `region_engine::shader_ps30` now owns the canonical **neutral 4-tap RG-decode
  body** (34 instructions / 144 DWORDs = 4-byte version token + 572-byte body), parameterised per
  control side: `def c0 = side, -0.5, 0.5, 1/side` (4096 at 8 km, 8192 at 16 km), `def c1 = 1.0,
  1/255, -1/4096, 0` (RG decode), `def c2 = 1/side, 0.0, 0.0, 1.0` with **`c2.z = 0.0` neutral road
  weight**; the old 4-sample body, the 0.25 constant and c3/c4 defs are removed. **Both paths** use
  it: the pixel-cache lane (`surface_shader_cache`) inserts `copy_control_map_instruction_bytes(side)`
  into the 740-byte slot (the static `PATCHED_COPY_CONTROL_INSNS` table and its byte patching are
  removed); the runtime selector (`hooks::select_pixel_shader_bytecode`) uses
  `copy_control_map_control_side_for_runtime` + a per-side `validated_copy_control_map_ptr(side)`
  (cached; vanilla 1024 / non-matching or unreadable name → original; `shader_patch_enabled()`
  kill-switch unchanged). The validator allowlist is extended to the canonical body's SM3 opcodes
  (`mov`/`mad`/`rcp`/`dp3`/`lrp`/`frc`); `validate_ps30_program` + `validated_ps30_bytes` still run
  on every produced program.
- **Observability:** the runtime substitution logs once per side `REGION_SHADER copyControlMap
  path=runtime body=neutral-4tap control_rt_side=<n>`; the pixel lane already logs `REGION_UV
  mounted` — together they name the live path (both now emit identical body bytes for 4096/8192).
- **Tests:** `shader_ps30` (accepted for 2048/4096/8192 with the c0/c1/c2 values, `c2.z=0`, RG decode,
  no 0.25/c3/c4; corrupted-blob rejection; kill-switch); `runtime_body_equals_pixel_cache_body_for_4096_and_8192`
  (byte-identical instruction body; sides differ); runtime selection decision; `surface_shader_cache`
  16 pass; shader integration test updated (34 instructions). Gate: d3d9 lib 465/2; game-automation
  515/2; x64+i686 check; clippy `--all-targets -- -D warnings`; `git diff --check`.
- **Docs:** `region-engine.md` (single copy-control body, both paths, control-side parameterisation,
  stale 4-sample wording replaced), `logging.md` (runtime-path line), ignored investigation evidence.
- **Residual (pre-existing):** `cargo test -p simoder-d3d9 --test region_engine` has 10 failures
  comparing a raw `Quality` profile with the registry-resolved `Balanced` at 8 km — tracked separately.

### Terrain fix: stock city EcoMap defaults cover every shipped layer (`0x6F9F6AB3` = 5695 terrain layer)

- **Live symptom (15.12.2026):** the fresh 8 km city (region 44) rendered **no terrain** — the visible
  "ground" was the map bottom ("bedrock") with z-fighting. Region F0/ED/city F0/region state/props
  were byte-equal to the legacy package; the `balanced`/`quality` variants and the `ced2cd7`
  copy-shader weight were ruled out (A/B captures identical).
- **Root cause** (raw city-state comparison, ignored investigation evidence): the
  34,648,108 B city state differed from the shipped donor by the env word (`0x10`: `E11F2425` →
  `534D0000`) plus **one 512² layer** at raw offset `0x130016E`: shipped flat `0x163F` (5695) vs
  schema-4 `0x0000`. That layer is **`0x6F9F6AB3`** (`STATE_LAYER_ORDER[19]`,
  `CITY_STATE_LAYER_VALUES[19] = 5695` = the shipped flat terrain height 5696−1; the terrain EcoMap
  layer the renderer reads) — 0 instead of 5695 collapsed the terrain to the map bottom.
  `synthesis/state.rs::stock_layer_default` was a hand-listed match **missing `0x6F9F6AB3`** →
  `_ => 0`; the shipped-identity parity passed because it uses the donor raw, while the production
  `city_state_maps(eco_side, &masks)` rebuild produced 0.
- **Fix:** `stock_layer_default(id)` now derives from the single shipped source —
  `STATE_LAYER_ORDER` position → `CITY_STATE_LAYER_VALUES` (position 19 → 5695; 0xCC5539CC/CD →
  32372; 0xCC7A0AE4/E5 → 32500; 0x138EB1EF/0xF99E6CEA/0x28F896A4 → 65534; unknown → 0) — so no layer
  can be missed; `city_state_maps` keeps the deposit special-case (authored mask else 65534); the
  region state (`REGION_STATE_LAYER_VALUES`) is unchanged.
- **Tests:** `schema4_state` (`stock_layer_default(0x6F9F6AB3) == 5695`; all 33 layers match
  `CITY_STATE_LAYER_VALUES`; `city_state_maps(512, empty)` equals the 33 flat shipped values;
  masked case expects 5695); new `schema4_state_tail::production_city_state_rebuild_matches_the_shipped_donor_layers`
  (production rebuild vs shipped donor raw: all 33 maps equal, terrain 5695, raw identical except
  the env at `0x10`; shipped `encode_donor_city_state` SHA/byte pins unchanged);
  `schema4_synthesis` (synthesized city state's 0x6F9F6AB3 layer = 5695; determinism + DBPF
  round-trip); `schema4_region_loader` (cached fresh-city state decodes 0x6F9F6AB3 side 512, all
  5695, env 0x534D0000). Gate: mods full suite; d3d9 lib 463/2; game-automation 513/2;
  `schema4_region_loader` 6/6; x64+i686 check; clippy `-D warnings`; doc link check 70/70;
  `git diff --check`.
- **Docs:** `region-mods.md` States paragraph — stock city EcoMap defaults come from the single
  shipped 33-layer table (`0x6F9F6AB3` = 5695 terrain layer, other baselines, deposits 65534/masks,
  region table); note ignored investigation evidence.

### Quiet vanilla retail-size saves in the unknown-environment diagnostics (false-positive WARN fix)

- **Live evidence (15.12.2026, 19:01):** a normal vanilla 2 km city load (Tutorial region 1, city 2,
  uid 1026, env `0xB1AFB935`) logged `[WARN] region-load stage=save-scan outcome=warn code=102
  reason=unknown-save-environment env=0xB1AFB935 registered=0x534D0000,0x6BEC5DFF` and then loaded
  normally through the retail fallback (`city-scope custom=false env=0xB1AFB935 side=2048
  reason=environment-unregistered`) — a false alarm: the registry holds only mod-registered envs,
  so every vanilla city env was "unknown".
- **Fix (`region_engine`):** `save_environments` passes the save root to
  `warn_unknown_saved_environment`, which now skips an unknown env unless the matching saved city
  state is custom-sized (`saved_state_is_custom` — reuses the existing bounded
  `saved_city_states_for_environment` + `unknown_custom_state_side` scan, scope-filtered, no second
  reader). Retail-size (`first_map_side == 128`) and map-less states stay quiet: no
  `unknown-save-environment` WARN or ring entry; the `city-scope custom=false … reason=
  environment-unregistered` INFO explains the normal fallback. Custom-size stale saves keep the
  existing WARN + ring. The adopter no longer calls `warn_rejected_state_environment`: custom-size
  unknown envs keep the `099f11e` refusal (`outcome=refuse … state_side=512 retail_side=128` +
  ring + forced `load-result failed result=1 message_id=10014`); retail-size/map-less unknown envs
  fall back quietly; registered envs are accepted. The legacy `outcome=reject` vocabulary stays in
  `load_diagnostics` for the contract/tests (`#[allow(dead_code)]`).
- **Tests:** `retail_and_mapless_unknown_environments_are_quiet_in_save_scans`,
  `custom_size_unknown_environment_warns_and_registered_environment_is_unaffected`; existing
  refusal/forced-result tests unchanged. Gate: d3d9 lib 463/2, `--features game-automation` 513/2,
  x64+i686 check, clippy `--all-targets -- -D warnings` (`--no-deps` while other crates dirty),
  `git diff --check`.
- **Docs:** `docs/logging.md` "WARN scope " (save-scan + state-header WARN scope, quiet
  retail/map-less fallback, registered unaffected), `docs/architecture/region-engine.md` "WARN
  scope (false-positive fix)".

### Region-scope TGI group fixed to `0x6BEC5DFF` (terrain) + Create Game UI artwork, tile name and preview

> **Superseded by (2026-12-22):** the region-scope group is now derived per region as
> `fnv1_lower(region_numeric_id)`; the shipped identity still resolves to `0x6BEC5DFF`, and
> `for_region("superflat")` now keys region F0/ED/props/state under `0x99305B2D`.

- **Terrain bug (live):** the fresh 8 km schema-4 city loaded with the custom profile (`city-scope
  custom=true … side=8192 … profile_env=0x534D0000 variant=balanced`, `saved=0x534D0000`, no crash)
  but the terrain was glitched: grey ground, no world physics, build only in places. Package
  comparison (legacy vs schema-4) showed the **region-scope** entries keyed by the derived region
  group `0x99305B2D` (= `fnv1(fnv1a("superflat"))`) instead of the fixed region environment
  `REGION_STATE_ENVIRONMENT` = `0x6BEC5DFF` the engine mounts (`region-bootstrap … env=0x6BEC5DFF`,
  `region-alias … alias=0x6BEC5DFF`): region F0 `03E421F0:99305B2D` ×341, region ED
  `03E421ED:99305B2D` ×341, props `00B1B104:99305B2D` ×16 (legacy: all under `0x6BEC5DFF`) → the
  engine/game lookups under `0x6BEC5DFF` find nothing. **Fix:** `RetailTemplate::region_group()`
  returns the fixed `REGION_STATE_ENVIRONMENT` (`0x6BEC5DFF`); region F0/ED/props (incl.
  `494F8678`/`51E7A18D`) are keyed by `0x6BEC5DFF` (no entry uses `0x99305B2D`); the region state
  stays catalog-keyed (`08068AED:<catalog>:7439CB9C`, header env `0x6BEC5DFF`); descriptor
  `0x4EE97F5B` keeps the schema-4 numeric id; city F0 / env prop stay at the allocated `0x534D0000`;
  catalog/city-list/binding derivations unchanged. Shipped-identity parity is byte-exact (the
  shipped `fnv1("1840525230")` coincided with `0x6BEC5DFF`). Tests: new
  `schema4_synthesis::region_scope_entries_use_the_fixed_region_environment_group`; loader fixture
  authors `terrain.png` and asserts the engine lookups under `0x6BEC5DFF` find 341 F0 + 341 ED + 16
  props and zero under `0x99305B2D`; parity test updated.
- **Create Game presentation (UI artwork):** role↔legacy-instance mapping confirmed — the UI image
  instances are `fnv1_name_hash` of the retail rule keys (type `0x2F7D0004`, group 0):
  `ui.isometricMap` = `OpenSCPHalfCoast_IsometricMap` → `473C0D98` (28,708 B, 1280×720);
  `ui.thumb` = `thumb-OpenSCPHalfCoast` → `21F2F3A5` (92,655 B, 512×512); `ui.loadingBackdrop` =
  `OpenSCPHalfCoast_LoadingBackDrop` → `F7011803` (92,655 B, 512×512); `ui.browseSellSheet` =
  `BrowseSellSheet_OpenSCPHalfCoast` → `5803C18E` (92,655 B, 512×512; the three 92,655 B PNGs are
  byte-identical). **Bug:** `simoder-convert migrate` hashed the UI instances with `fnv1a_32`
  instead of `fnv1_name_hash`, so the real legacy artwork was never found → no `images/` /
  `imageSlots`. Fixed + re-migrated (legacy package SHA-256 `79ccf121…`): the SuperFlat example now
  ships `images/{map,thumb,loading-backdrop,browse-sell-sheet}.png` + `[imageSlots]`; the synthesis
  emits `UiImage` entries at `2F7D0004:0:<fnv1_lower(rule)>` for the declared template
  (`thumb-superflat`, `superflat_IsometricMap`, …); the source digest includes the images. The
  blank preview / "no resources" / Rail+Road legend was the missing `ui.isometricMap` PNG (the
  shipped 1280×720 asset bakes the map + markers); the tile icon is `ui.thumb`; `greatWorks: []` and
  the legacy boxes suffice; the `postcard` default URL stays; `region.icon`/`city.icon` are not used
  by Create Game. The loading backdrop is now a customizable authored image (`ui.loadingBackdrop`).
- **Tile name:** the retail locale table keys are `fnv1_lower("{slug}_region_name")` etc. (legacy
  `0x384614f4`, `0x2d9fdcc1`, `0x944da9f3`, `0xffed1a1c`); the migrated table only had the canonical
  keys and `localizedName: "superflat"` had no entry → empty label. `plan.rs` now emits
  retail-compatible **aliases** (`{slug}_region_name`, `{slug}_region_description`,
  `{slug}_city_name`, `{slug}_city_description`, the region name itself) alongside the canonical
  keys, so the tile resolves "Half Coast" through `localizedName`/legacy key hashes; the
  declaration metadata is unchanged (legacy parity intact).
- **Tests/docs:** `merged_locale_table_carries_retail_compatible_tile_name_aliases` + explicit
  2F7D0004 TGI/PNG assertions; migrator UI tests to `fnv1_name_hash`; SuperFlat PROVENANCE updated
  (mapping, sizes/digests, hash-fix note); `region-mods.md` new "UI artwork and Create Game
  presentation" section + region-scope group paragraph/table; guide "UI artwork and Create Game
  preview"; ADR-0004 bullet; README. Gate: mods full suite (synthesis 10/10), d3d9 lib 461/2
  (+ game-automation 511/2), `schema4_region_loader` 6/6, convert tests green, examples validator
  7/7 + negatives, x64+i686 check, clippy `-D warnings` clean (mods, d3d9, convert), doc link check
  70/70, `git diff --check`.

### Allocated city env/uid threaded into synthesis (fresh-city crash root cause)

- **Root cause of the fresh-city crash:** the synthesized city state header declared the *shipped*
  donor environment (`CITY_STATE_ENVIRONMENT = 0xE11F2425`) and the city-list/binding/props used
  the shipped/derived identity, while the mount registers the *allocated* env (`0x534D0000`,
  `SIMODER_ENVIRONMENT_BASE`) + region alias `0x6BEC5DFF`. A fresh city created from the declared
  `superflat` template therefore saved its state with `0xE11F2425` → `unknown-state-environment`
  → retail fallback → native crash (the crash guard in the previous entry now refuses that save
  cleanly).
- **Fix (`SynthesisBinding`/`CityBinding` in `schema4/synthesis.rs`):** per city `(city,
  environment, city_uid)`; `defaults_for` = `SIMODER_ENVIRONMENT_BASE`/`SIMODER_CITY_UID_BASE +
  index`; `bind_for` validates every region city exactly once; `cache_string` =
  `cities=<name>:<env>:<uid>;…`. `plan_region_with_binding`/`synthesize_region_with_binding` are
  the mount path (`mount::prepare_loaded` builds the binding from
  `allocated.cities[].environment/city_uid`); `plan_region`/`synthesize_region` wrappers keep the
  existing callers. New `encode_donor_city_state_with_environment(maps, env)`; the shipped
  `encode_donor_city_state` (shipped env `0xE11F2425`, header SHA/byte pins) is unchanged and
  `STRUCTURAL_CITY_ENVIRONMENT = SIMODER_ENVIRONMENT_BASE` (`0x534D0000`).
- **Consistency:** city state header env, city F0 TGI group (`03E421F0:<allocated env>:8238C400`),
  city environment prop (`00B1B104:<allocated env>:494F8678`), city-list env/uid, binding uid and
  the declaration `map.cities[].uid` all use the allocated identity; the region state env stays
  `REGION_STATE_ENVIRONMENT` (`0x6BEC5DFF`), region env prop/region F0/ED unchanged; an authored
  `city.egb` passes through opaquely (author-owned header env).
- **Cache:** `CacheKey.allocation` (`CacheKey::for_source_with_allocation`; digest includes
  `allocation=`), `DerivedManifest.allocation_binding`; an allocation change gives a new key/package
  digest; a stale receipt under the same source-digest dir fails closed (`Conflict` — clear the
  cache dir; documented in `region-mods.md` Derived cache).
- **Tests:** `schema4_synthesis` (city state header env `0x534D0000`, F0 TGI group, cache key) +
  new `allocated_binding_threads_environment_and_uid_into_the_synthesized_identity` (custom
  env/uid; region state env unchanged; F0/env-prop groups; city-list/binding/declaration uid; cache
  key/receipt; re-synthesis on binding change; determinism + DBPF round-trip; defaults; shipped
  encoder still `0xE11F2425`); `schema4_structural` city env prop TGI allocated; `schema4_state`
  shipped SHA pins passing; `schema4_region_loader` fresh-city assertions (cached manifest
  `allocation_binding`, package city state header env == registered profile env `0x534D0000` !=
  `0xE11F2425`, F0 `03E421F0:534D0000:8238C400`, env prop `00B1B104:534D0000:494F8678`,
  binding/city-list/declaration uid/env, region state env `0x6BEC5DFF`). Gate: mods full suite,
  d3d9 lib 461/2 (+ game-automation 511/2), `schema4_region_loader` 6/6, x64+i686 check, clippy
  `-D warnings` clean (mods, d3d9), doc link check 68/68, `git diff --check`.
- **Docs:** `region-mods.md` "Allocated identity threading into synthesis" table + crash note,
  Derived cache key/receipt/invalidation, city state env, declaration uid row, save-compat note;
  ADR-0004 crash-fix bullet. Multi-city package emission stays gated.

### Crash guard: unknown-environment custom-size save must not fall back to retail

- **Incident (live, 2026-12-15):** a fresh city's saved state carried an unregistered environment
  (`0xE11F2425`; synthesis root cause fixed separately by the allocated-env threading); the loader
  rejected the state header, cleared the custom profile and the game loaded the 8 km state under
  vanilla 2 km dimensions → native crash `0xC0000005` at `0x00706AA8` (crash handler captured it).
- **Guard (`region_engine`):** when the state-header environment is unregistered + non-zero AND
  the matching saved city state's first EcoMap side is not retail (`!= 128`), the loader now
  **refuses** the load instead of clearing into a retail load: dedicated WARN `region-load
  stage=state-header outcome=refuse code=102 reason=unknown-state-environment env=0x… state_side=512
  retail_side=128 ids=region=… city=… detail="custom-size state under an unregistered environment;
  retail fallback refused because loading it under vanilla dimensions is unsafe"` + diagnostics-ring
  entry + pending refusal. The refusal is forwarded through the shipped `SendRegionLoadResult` /
  `EndRegionLoad` observers (`result=1`, `LOAD_REFUSED_RESULT_CODE`, already-failed preserved) so
  the game takes its load-failure dialog (`10014` + telemetry `102`) instead of entering the city;
  `region-load stage=load-result outcome=failed result=1 message_id=10014 code=102 ids=region=…
  city=…` is recorded in log + ring. The existing adoption still clears the unknown env's scope
  (`city-scope custom=false … reason=instance-gate-cleared`; no stale custom/retail scope published).
  The state-header carries only version/addons/environment, so the guard resolves the saved city
  state's first EcoMap side from disk (`saved_city_states_for_environment`, bounded region/city/save
  scan, reparse/size limits, no guess on unreadable saves).
- **Unchanged fallbacks:** retail-size (`128`) / map-less / registered env → existing retail
  fallback (`outcome=reject` diagnostics); no refusal → previous `ok`/failure behaviour.
- **Tests:** `unknown_custom_state_guard_refuses_only_custom_size_unknown_environments` (exact
  `E11F2425` + 512/1024 refuse; 128/None/registered/absent fallback),
  `refused_custom_state_records_ring_pending_and_forced_failure_result`,
  `saved_city_state_scan_finds_custom_size_states_for_the_unknown_environment`; existing
  region_engine/activation/vram_budget tests green. Gate: d3d9 lib 461/2 (+ game-automation 511/2),
  x64+i686 check, clippy `-D warnings` (d3d9; `--no-deps` used while the concurrent schema-4 slice
  was dirty), `git diff --check`.
- **Docs:** `region-engine.md` (shipped-diagnostics guard paragraph), `logging.md` "Unknown-
  environment custom-size refusal" (exact refusal + forced load-result records + fallback scope).

### Authored rasters are canonical `.png` (maintainer decision) — `.raster` deprecated alias, `ambiguous-raster` RuleId

- **Maintainer decision (UX):** the authored raster files are plain 16-bit greyscale PNGs; the
  `.raster` extension was a T3 choice for role separation only and breaks intuitive editing in any
  software. Canonical authored names are now `regions/<region>/terrain.png` (fixed 4096²),
  `cities/<city>/height.png` (required when no `city.egb`), `cities/<city>/control.png` (optional)
  and `cities/<city>/masks/<kind>.png` (optional → `city.deposits.<kind>`). `images/*.png` remain
  UI images (never data rasters); the role comes from the path/name + declarations.
- **Content contract unchanged:** L16 16-bit greyscale PNG, exact extents, values `0..=65534`, T3
  class ladder, `[rasters]`, `rasterWidth`/`rasterHeight`, the `raster-*` RuleIds and "raster" as
  the data concept; a non-L16 file at a `.png`/alias role still fails `raster-format`; a missing
  height reports the existing missing-asset error now naming `height.png` (or the alias);
  unknown/undeclared masks keep `unknown-role`/`deposit-mask-undeclared` for both extensions.
- **Backward compatibility:** the legacy `.raster` extension is accepted as a **deprecated alias**
  for the same stem through Alpha 0.4 (removed in 0.5 — documented); when both `<stem>.png` and
  `<stem>.raster` exist for one role, validation fails closed with the new RuleId
  **`ambiguous-raster`** (23→24; location = canonical `.png`, message names both).
  Implementation: `schema4/raster.rs` (`AuthoredRasterFile`, `AmbiguousRasterFiles`,
  `resolve_authored_raster`, `ambiguous_raster_error`); region (`terrain`) + city (`height`,
  `control`) validators accept `.png` or the alias and reject both; `schema4/deposits.rs` groups
  `.png`/`.raster` masks by stem (canonical preferred, both → ambiguous, case-insensitive suffix);
  `synthesis/plan.rs` resolves terrain/height/control/masks (ambiguity → `SynthesisError::Raster`,
  missing height names `height.png`); `mod.rs` rule + Rustdoc; `synthesis.rs`/`cache.rs` docs.
- **Migrator / examples / tests:** `simoder-convert migrate` emits `.png` names (PROVENANCE paths,
  tests, `docs/package-conversion.md`); all 7 T10 examples renamed (28 `.raster` files → `.png`;
  scripts/README/validator updated, validator 7/7 + both negatives); new
  `tests/schema4_raster_extension.rs` 5/5 (canonical `.png`, legacy alias, both → `AmbiguousRaster`
  for height/terrain/mask, 8-bit/RGB → `RasterFormat`, mask roles); rule matrix closure 24;
  Simoder-mods/d3d9 fixtures migrated. Gate: mods full suite, d3d9 lib 458/2 (+ game-automation
  508/2), `schema4_region_loader` 6/6, convert tests, examples validator, x64+i686 check, clippy
  `-D warnings` clean (mods, d3d9, convert), doc link check 67/67, `git diff --check`.
- **Docs:** `region-mods.md` layout + Rasters table + extension paragraph ("plain PNG openable in
  any editor; `.raster` deprecated alias; both → `ambiguous-raster`; `images/*.png` UI only"),
  RuleId table + counts 24; `region-authoring.md` "Editing raster files (plain PNG)" (GIMP/
  ImageMagick/script, extents/values, alias/ambiguity) + scaffold/validate paths; ADR-0004
  amendment bullet (T3 rationale kept; `.png` canonical, `.raster` alias removed in 0.5;
  `ambiguous-raster` 23→24). `.raster` alias removal is a 0.5 task.

### Create Game template fix — schema-4 declaration metadata is a retail-template superset

- **Live blocker:** the maintainer's "Create Game" template selection did not list the declared
  schema-4 template (`superflat`): the game's `RegionTemplates` export returned our declaration row
  with Simoder fields only (`schema`/`name`/`widthMeters`/`heightMeters`/`levelNameKey`/
  `levelDescriptionKey`/`icon`/`imageSlots`), while the retail rows carry the retail template
  shape (`boxes`, `height`/`width` grid, `key`, `localizedName`, `map`, `postcard`,
  `priority_order`, `status`). The legacy `OpenSCPHalfCoast` template was visible because its
  metadata entry (`0A98EAF0:77FA899E:4529F96F`, 406 B JSON) was retail-shaped; the schema-4
  declaration JSON replaces that entry.
- **Fix (`plan.rs`):** the declaration metadata JSON is now the exact legacy retail shape **plus**
  the Simoder fields. Retail fields mirrored from the extracted legacy JSON: `boxes`
  (`{isClaimed:"false", isFriend:"false", isTutorial:"false", x, y}` — legacy string flags, no
  box width/height/uid; x/y = authored `[map]` centre rounded to whole units, else 0/0), `height`/
  `width` 4/4, `key` = `retail.catalog_group().to_string()` (metadata catalog group, legacy
  `"2012907934"`), `name`/`localizedName` = region name, `map` = `{"cities":[{"uid":
  "<STRUCTURAL_CITY_UID+index>","x":…,"y":…,"z":-870}],"greatWorks":[]}`, `postcard` = legacy
  default URL, `priority_order` 15 (retail rows 1..14), `status:"ACTIVE"`. Kept: `schema`,
  `levelNameKey`, `levelDescriptionKey`, `widthMeters`, `heightMeters`, `icon`, `imageSlots`.
  Identity-derived values are documented (key = `for_region` catalog group; city uid = canonical
  structural uid, not legacy `"1026"`; `priority_order` 15 vs legacy 1).
- **`map` collision resolved:** the T8 authored geometry is now `mapGeometry`
  (`simoder.region.map.v1` unchanged, emitted only when `[map]` is authored); the retail `map` is
  always present. Absent `[map]`: retail defaults (0,0)/z=-870, no `mapGeometry`, zero-vector city
  list. Multi-city-safe; package city-list/binding emission still gated by the multi-city blockers.
- **Tests:** `schema4_map_geometry` 5/5 (`mapGeometry` + retail fields/boxes/map/key/uid/priority/
  postcard; absent-map defaults; new `migrated_superflat_declaration_mirrors_the_retail_template_
  shape` embeds the exact legacy 406 B JSON); `schema4_synthesis` 7/7. Gate: full mods suite,
  `simoder-convert` tests, examples validator 7/7 + negatives, doc link check, x64+i686 check,
  clippy `-D warnings` clean, `git diff --check`.
- **Docs:** `region-mods.md` "Region declaration metadata (retail template + Simoder fields)"
  table (mirrored vs identity-derived, Create Game requirement, legacy extraction, `mapGeometry`);
  `region-authoring.md` "Fresh-city / Create Game template"; ADR-0004 status bullet. If the
  template still does not list in Create Game after the rebuild, the next probe is the live retail
  row expectations (box `isFriend` vs `isFriendOnly`/`width`/`height`/`uid`, non-empty
  `greatWorks`).

### default layer variant by city side (maintainer decision) + allocation/rt-dump notes

- **Default variant resolver (implemented):** when a city declares no explicit `layerVariant`, the
  variant resolves by city side: **2048/4096 m → quality; 8192/16384 m → balanced; 32768 m →
  minimal**; any other side fails closed with the existing `RegionProfileError::InvalidSideMeters`.
  The real explicit knob is per-city `city[].layerVariant` (region.toon / `DeclaredCitySpec`), not a
  `renderer.*` field; an explicit value (including `quality`) stays the source of truth and is
  validated by the existing typed error. `simoder-formats`: `default_layer_variant_for_side`,
  `LayerVariantSource { Default, Config }`, `layer_variant_source()`, `resolved_layer_variant()`,
  `resolve_layer_variant()`; `RawCityDimensionProfile.layer_variant` is now optional (omitted →
  default source; explicit → config source). The stored raw default stays `Quality` with
  `source=default`, so the `vram_budget` tests are unchanged; `RegionEnvironmentRegistry::
  register_profile`/`replace_owner_profiles` materialize the effective variant (preserving
  `source=default`) into the active profile, `layer_resolutions()`, the budget and the
  render/chunk/hook paths; explicit declarations pass through unchanged. After `city-scope`, a
  final custom adoption logs on `simoder.region` Info: `layer-variant side=<m>
  variant=<quality|balanced|minimal> source=<default|config>`; a `vram-budget` fallback logs
  `city-scope … reason=vram-budget` and no final variant line. Defaults stay custom under the
  1024 MiB limit: 4 km quality 202.6 MiB, 8 km balanced 522.3 MiB, 16 km balanced 618.3 MiB, 32 km
  minimal 133.3 MiB; an explicit `quality` at 32 km (2089.2 MiB) still exceeds the budget and falls
  back to vanilla. Schema-4 declarations pass `None` (no explicit variant in v1) so the side
  default applies. Tests: formats resolver (all sides + invalid sides + explicit override/wins);
  d3d9 activation (defaults for 4/8/16/32 km — custom, effective variant, published profile,
  budget OK; explicit override — 8 km quality custom, 32 km quality falls back; log-line helper);
  `a_32_km_profile_falls_back…` now uses explicit quality; existing `vram_budget` tests untouched;
  `region_manifest` 14, `schema4_loader_bridge` 4. Docs: `region-engine.md` (resolver table,
  override, log line, budget outcomes), `logging.md` "Layer variant resolution ", ADR-0005
  status bullet. Open from: formats/packing/mips, allocation/rt-dump measurement and
  tiling/atlas (no allocation measurement claimed).

### T8 map geometry + schema-4 region-mod discovery fix (live finding)

- **Map geometry (maintainer-approved direction):** optional `region.toml` `[map]` + `[[map.cities]]`
  entries `{ city, xMeters, yMeters, widthMeters?, heightMeters? }` (box override defaults to the
  city extents; every city exactly once when `[map]` is present). Canonical Simoder units: **meters
  in region space, origin at region center, +x east / +y north**, `(xMeters, yMeters)` = box center;
  retail evidence (`F01DE4B1` positions within ±region/2, EP1 `boxes`) is recorded but the exact
  retail unit normalization is unpinned → canonical meters chosen and flagged (no byte-parity
  claim). Icon scaling = the ADR-0004 footprint rule `city.widthMeters/region.widthMeters` ×
  `city.heightMeters/region.heightMeters` on the city extents, independent of the box override.
  Absent `[map]` → previous behaviour (declaration JSON unchanged, zero-vector city list).
  **New RuleIds (19→23):** `invalid-map-position` (unknown/duplicate/missing city, non-finite
  coord, malformed map), `invalid-map-box` (non-positive/non-finite/oversized box),
  `map-position-out-of-bounds`, `overlapping-map-boxes` (touching allowed); rule matrix 23/23
  positive+negative; docs RuleId table + ADR-0004 19→23. **Emit:** declaration JSON `map:
  {"schema":"simoder.region.map.v1","unit":"meters","origin":"region-center","cities":[{city,
  xMeters,yMeters,widthMeters,heightMeters,icon:{widthFraction,heightFraction}}]}` only when `[map]`
  is authored; city-list `F01DE4B1` `Vector2` = `[xMeters, yMeters]` for the single-city plan; new
  `city_list_payload_for_cities(retail, &[(uid, env, [x, y])])` is multi-city-safe (arrays aligned
  per city; the old `city_list_payload` delegates with `[0,0]`). Tests: new
  `tests/schema4_map_geometry.rs` 4/4; rule matrix 23/23; examples validator 7/7 + negatives green;
  doc link check 62/62. T10 examples not yet given `[map]` positions (documented follow-up); engine
  icon placement/pixel rescale stays open.
- **LIVE BUG FIX — schema-4 region mods were skipped by ModManager discovery** (found on the new
  core build with the migrated `RegionExampleSuperFlat` at `mods/simoder.schema4-superflat` enabled):
  startup logged `Skipped mod directory ... manifest TOML parse error`, `state.toon regression ...
  entries not restored`, `Persisted mod ... is unavailable`; the region loader enrolls only
  `mod_manager.enabled_mod_directories()`, so the schema-4 mod never mounted live (the
  loader-bridge tests passed via manual enrolment). Root: `manager/discovery.rs::probe_directory`
  fed the schema-4 `mod.toml` (`schemaVersion = 4` / `contract = "simoder.region"` / `[[regions]]`)
  to the generic schema-2/3 parser. Fix (manager-side, no runtime change): `ModPayload::Schema4
  (Schema4ModData)` marker; `manifest::load_schema4_candidate(directory)` — id = **directory name**
  (state.toon / region-loader key; `simoder.base` rejected), name = id, version `0.0.0`, empty
  author, no `[metadata]`/scripts/payload/asset/vanilla validation; only unreadable/unsafe paths
  fail (symlink/reparse root, non-UTF-8 dir name, missing/oversized manifest); malformed TOML is
  still returned as a candidate so the validator attributes `invalid-manifest`; deterministic
  `schema4_tree_fingerprint` over `mod.toml` + sorted regular source files (path+content; symlinks
  refused; ≤2048 files / ≤256 MiB); `probe_directory` checks
  `schema4::detect_mod_route(directory).is_schema4()` before the generic parser and skips generic
  asset/vanilla validation; the manager treats it like a region mod (`set_enabled` → Active,
  `enabled_mod_directories()` includes it in order, `state.toon` persist/restore, no
  skip/regression warning, T7 failures still attributed, T9 guard unchanged, schema-2/3 + legacy
  `region.toon` unchanged). Tests: new `tests/manager_schema4_discovery.rs` 2/2 + new e2e
  `manager_discovery_enrols_schema4_mods_for_the_region_loader` in `tests/schema4_region_loader.rs`
  (6/6: real ModManager + state.toon + `enabled_mod_directories()` → `load_and_apply_region_
  declarations`: valid mod mounts, malformed sibling `invalid-manifest`, no `Skipped mod directory`
  log). Docs: `region-authoring.md` "Installing and enabling a Schema 4 region mod";
  `region-mods.md` "Discovery and installation".
- Gate: full mods suite, formats 46, d3d9 lib 456/2 (+ game-automation 506/2), x64 + i686 check,
  clippy `-D warnings` clean (mods + d3d9), doc link check 62/62, `git diff --check`.

### hex→name research — SimCityPak reference-only, dictionary v1 frozen, name table added

- **Data:** SimCityPak 0.4.0.0 (`database_main.s3db` 504,832 B + `database_user.s3db`) is a static
  community-maintained SQLite database (25 FileTypes / 11 Groups / 11,321 Instances / 464
  Properties) with no game-build hash and **no license/attribution file**, not read from game
  resources → **reference-only, not bundled/imported**.
- **Mapping** added to `docs/formats/region-mods.md` "Hex→name reference (SimCityPak community
  translations + pinned evidence)": FileTypes 7/9 emitted/recognized types named — `03E421F0`
  Greyscale Map (16-bit), `03E421ED` Greyscale Map (32-bit), `0A98EAF0` JSON File, `00B1B104`
  Property File, `67771F5C` Javascript File, `2F7D0004` PNG File, `0469A3F7` C++ File (retail-only
  `2F4E681B` RW4, `2F4E681C` Raster, `03E421EC` 8-bit, `08068AEB` ER2 rule); instances — `4529F96F`
  Template, `2B9C480C` CITIES, `8238C400` 2k_terrain_ground, `6F9F6AB3` kMapIDSoilLayer, `51E7A18D`
  REGION, `494F8678` environment, 16 region props (`6E741C4C` heightmapminmax, `2FFD7EED`
  TessendorfWater, `0A20698B` Terraineditor, `3BABB8DB` brushes, `59504252` forestmapminmax,
  `02843A04` oreecomapbrushes, `06F082FB` forestecomapbrushes, `196FC73D` soilecomapbrushes,
  `277BD429` desirabilityecomapbrushes, `6682666B` desirabilitytwoecomapbrushes, `9B2BB418`
  oilecomapbrushes, `AD03BA05` coalecomapbrushes, `AE71A653` Watertableecomapbrushes, `FD3D2ED9`
  grass), `D779C976` kMapIDCoalDeposit / `D74AF22B` kMapIDOreDeposit (match dictionary v1
  deposits), 2k terrain family (`8BC81EC2` zeros, `6E3E5FA6` coaldeposit, `7631505B` oredeposit,
  `8DD2FE42` oilreservoir, `B37AC9DD` Region). **Absent** (→ "—", Simoder evidence names): types
  `08068AED` (EGB state), `08068AEE` (routes); instances `7439CB9C` (region state), `F9B19BD3`
  (routes), the 16-city state pool `031BDB87…051BDEE6`; the hashed groups `6BEC5DFF/95F4AEF0/
  A53A3CF6/77FA899E/D7EF2862/6E741C4C`; all 13 pinned property hashes.
- **Coverage:** FileTypes 7/9; instances 5 core + 16 region props + 2 deposit map IDs + 5
  `2k_terrain_*` family; hashed groups 0/6; pinned properties 0/13.
- **Adoption decision** (ADR-0004 + docs): reference only; dictionary v1 frozen; names never parsed
  from manifests; unknown TGI stay hex/fail-closed; no DB bundling until upstream
  license/attribution review; a per-build dictionary v2 proposal (`{build_hash, game_version,
  entries:{type,group,instance,role,friendly_name,source,verified}}` with stable roles; prefer a
  game-resource-derived dictionary + SimCityPak as verification) is recorded. No code/role/TGI/
  error-message changes.
- Research report: ignored investigation evidence (source/license/coverage/
  format/import plan/risks; copy of ignored investigation evidence). Docs:
  `region-mods.md` (+66 lines) + ADR-0004 decision + pointer from the synthesis table; link check
  58/58; `git diff --check` clean.

### (T15): ADR 0003 — MCP transport selection (loopback HTTP now, CLI next, Hybrid later)

- New `docs/architecture/decisions/0003-mcp-transport-selection.md` (status: **accepted by the
  maintainer (2026-12-15)**): (1) loopback Streamable HTTP remains the only implemented transport and
  the Alpha-0.5 default (current limits/behaviour unchanged: `127.0.0.1:47391/mcp` + `/health`,
  `SIMODER_MCP_BIND` loopback-only, `SIMODER_MCP_TOKEN`/`simoder/mcp_token.txt`, bootstrap
  `abi.rs:579-678`, `httparse`, 32 MiB frame / 64 MiB response + `-32002`, `wait_for_peer_close`);
  (2) CLI is accepted as a **new future transport**: in-DLL named-pipe server (current-user ACL,
  remote rejected, bounded framing) feeding the same `McpServerEngine::handle_raw_frame`/
  `McpAuthManager`/catalog + a thin dev-only `simoder-mcp-cli` stdio bridge in DevTools-MCP (outside
  the game payload, never launches the game), deferred until ModSettings + a parity matrix;
  (3) Hybrid deferred after CLI: both share one engine/auth/host/owning-thread queue, each request
  dispatched once, per-transport session namespaces, `mcp.transport = http|cli|hybrid` (default
  `http`; `cli` starts no listener); (4) ordering Phase 1 HTTP (done) → Phase 2 CLI after →
  Phase 3 config selection + Hybrid.
- Auth/grants/consent: the pipe ACL is containment not authentication; every CLI request still
  passes client identity/token/consent/epoch/`McpGrant`; `session.mutate` derives solely from
  `automation` (ADR-007); the `mcp` root stays retired/ignored; the `pendingConsent`/`consentId`
  flow is transport-agnostic; cross-transport session isolation; Quiesce/Drain closes the pipe.
- Config/ModSettings: no `mcp.transport` is parsed today; `SIMODER_MCP_BIND`/`SIMODER_MCP_TOKEN`
  remain temporary controls; proposed per-mod settings (post)
  `simoder/mod-settings/simoder.devtools.mcp/settings.toon` with strict
  `mcp: { transport, http: { bind }, cli: { pipe } }`; durable-config vs dev-env precedence is an
  explicit Phase 2/3 decision; transport settings are not authority grants.
- Deploy/cold start: no new game-installed exe; HTTP cold start (`simoder-cold-start`) unchanged;
  the CLI bridge is a DevTools-side program; no offline MCP when the game is absent; U5 legacy
  removal unaffected. Plan/anchors for Phase 2 (extract the transport-agnostic frame/auth seam from
  `http_server.rs`, add `transport/{mod,pipe}.rs` + `simoder-mcp-cli`, parity tests) and Phase 3
  (ModSettings reader in `abi.rs` admission, transport selection/Hybrid tests) recorded in the ADR.
- Docs: `docs/architecture/mcp-devtool.md` corrected (non-loopback rows are future policy; server
  rejects non-loopback at `http_server.rs:140-151`), links ADR 0003, documents only current env
  controls and marks CLI/Hybrid/`mcp.transport` proposed; `docs/roadmap.md` U4 links ADR 0003.
- Gate: relative-link check over ADR 0003 + `mcp-devtool.md` + `roadmap.md` → all resolve;
  `git diff --check` clean; no code/Cargo/test changes. can start Phase 2 only after and the
  ADR approval.

### (T12): audited capability status table for the 43 built-in MCP tools + stale-doc corrections

- New `Simoder-DevTools-MCP/docs/capability-status.md`: every `BuiltinToolId` (43 tools) with
  `Tool | Purpose | Grant | Route/op | State` — purpose from the definitions, grant from
  `required_grant()`, route/op from `game_operation()` or the host callback/local path, state =
  `ToolDisposition` + `read-only|mutating`, `host-local|live-host`, `route-gated`, `scoped`,
  `host-callback`, `host-fallback`; known-gaps section included.
- Sync test `tests/catalog_matrix.rs::capability_status_table_matches_catalog_tools_grants_and_
  dispositions` parses every row and asserts exact 5 columns, non-empty purpose/route, row set ==
  `BuiltinToolId::VARIANTS`, `Grant == required_grant().as_str()`, first state token ==
  `disposition().label()` (no duplicates/unknowns); the existing matrix stays green.
- Doc corrections (no tool/catalog/route behaviour changed): broken `mcp-devtool.md` link
  (a broken sibling-repository relative path was corrected); `native-session.md` stale load-scope
  claim replaced (code `automation_scope::resolve_scope`: `SIMODER_AUTOMATION_SANDBOX` authoritative
  when set (exact), else `simoder/config.toon` `automation` exact/sandbox-class, plus the consent
  flow for outside-scope loads); README env precedence note; `mcp-devtool.md` protocol note updated
  (`2025-06-18` baseline + `2025-11-25` current negotiated); `tool-inventory.md` gained the missing
  read-only diagnostics row (`regionLoadDiagnostics`, `session.read` only, `host-route-unavailable`
  fallback) + links to the per-tool table; `zone-lots`/`unit-snapshot` noted.
- Audit result: all `simcity_*`/`simoder_*` tokens in the five audited docs resolve to
  catalog/retired names; no documented tool absent from the catalog, no catalog tool missing from
  the docs; every `game_operation()` op is backed by core `ROUTED`/`AUTHORIZED_ROUTES`/
  `SANDBOX_ROUTES`/`MISSING_SCOPE`/`MISSING_SEAM`/`CAPTURE_FRAME`; protocol/ABI version claims
  verified against code.
- Gaps recorded (no code change): core advertises `zone-lots` and `unit-snapshot` with no dedicated
  MCP tool (host routes only — adding tools is a catalog change); `capture-status`/
  `operation-status` are multiplexed in `simoder_get_game_operation`; live acceptance still pending
  for the owner-bound mutation routes and the D3D9 capture adapter.
- Gate: MCP tests all green (lib 52, catalog_matrix 6 incl. the new test, framing 3, protocol 5,
  capture 2); MCP clippy `--all-targets -- -D warnings` clean; doc audit (unknown tool names none,
  all relative links resolve); `git diff --check` clean both repos.

### T7 Base failure-card regression test + T8 icon/region-map geometry pin (evidence + explicit gap)

- **T7 follow-up (Simoder-Base `tests/services.luau`)**: new Mods UI regression block — failure
  snapshot (`authoringMods`: `mod-a` with `regionFailure` + clean `mod-b`; `regionFailures`: `mod-a`
  and a schema-4-only `{modId="schema4-only", region="region-b", rule="invalid-manifest", reason}`)
  asserts `auth_card_mod-a` renders a danger `statusFailed` badge + bounded reason, `auth_card_mod-b`
  has no failure badge/text, the `region_failure_schema4-only` card renders with its badge+reason,
  and the modal renders; a clean snapshot after `refresh()` has no failure cards/badges/old text and
  `auth_card_mod-b` still renders. Validated via `simoder-base-packager` `base_tests`
  `luau_dag_runner_and_services_suites_pass_in_real_luau_vm` → 1 passed (Luau 0.654 VM). No
  `scripts/**` change.
- **T8 pin (retail evidence)**: city-list `F01DE4B1` `Vector2` = per-city region-map position aligned
  with the city arrays (RT0 16-city `[-5632, 6560], [-3184, 3472], …`; 2-city `[1024, 0], [0, -6144]`).
  EP1 metadata `0A98EAF0:<catalog>:4529F96F` (15 entries, 1014–5106 B) is **EA RefPack** (`10 FB`
  header) compressed JSON, not plain/zlib — first entry `0x984B977B` contains `"boxes": [ { "x":
  -153…, "y": 2560, "width": 1024, "height": …, "uid": … } ]` (`MemoryPackage::read` decodes it;
  manual index `es=28`, base `len-(cnt*28+8)`). Open anchor: exact `boxes` unit normalization vs
  `visibleSize` (16384 for 16 km) and the 2 km F0 256² is not pinned. Icons: authored
  `region.icon`/`city.icon`/`imageSlots` PNGs are emitted as supplied `EntryRole::UiImage { role }`
  entries under `RetailTemplate::ui_artwork(role)` TGIs and listed by authored path in the canonical
  `simoder.region.declaration.v1` JSON; no pixel rescale/footprint/position is computed.
- **Feasibility verdict**: not emittable from current metadata without guessing — `region.toml`/
  `city.toml` carry extents + icon/image-slot paths only; the canonical declaration JSON has no
  `boxes`/`map.cities`; the single-city city-list `Vector2` is the canonical zero vector; deriving a
  grid from extents alone would be a new authored layout policy/schema that could disagree with game
  placement. The footprint rule (`city.widthMeters/region.widthMeters` ×
  `city.heightMeters/region.heightMeters`) stays a recorded requirement, not an emitted artifact.
- Docs: `docs/formats/region-mods.md` "Not implemented in v1" icon/geometry bullet expanded (source
  has no map positions; authored icons as `UiImage` + declared paths; retail `F01DE4B1`/EP1 `boxes`
  evidence; no scaling/footprint emit; new map-cities/box schema + allocation policy needed; zero
  vector for single-city; ADR-0004 footprint rule link); `docs/guides/region-authoring.md` limits
  bullet updated for authors. Note ignored investigation evidence.
- Remaining: icon scaling/map boxes need an authored `map.cities[]`/box schema + allocation-
  position policy + EP1 RefPack box-unit decode; multi-city blockers unchanged
  (`t8-multicity-pinning.md`); T7 live DoD of stays open.

### T7 offline slice: region failures attributed in the loader report, Mods UI snapshot and Mods list

- **Core contract** (`region_declaration_loader.rs`): new `RegionDeclarationFailure { mod_id, region?,
  rule, message }` (message bounded `MAX_FAILURE_MESSAGE_CHARS = 480`; `reason` = `[rule] region
  'x': message`) + `RegionDeclarationReport::failures`; populated for legacy rejected `region.toon`
  (`region-declaration`), non-persistable id (`region-id`), duplicate region (`region-name`),
  colliding environment (`environment`), schema-4 `failed_mods` (`RuleId`) and failed regions
  (validation `RuleId`/location/message; allocation/synthesis → `region-failure` + log line); the
  wrapper `load_and_apply_region_declarations` calls `finalize_failures()` so any unapplied
  region-declaring mod without a record gets one generic `region-declaration` entry (covers early
  returns and later cache/apply failures); ordered refusal-then-candidate, one record per failing
  mod.
- **Runtime/UI contract** (`runtime.rs`): `RegionUiFailure { mod_id, region, rule, reason }`
  (camelCase `modId/region/rule/reason`; reason bounded `MAX_REGION_FAILURE_REASON_CHARS = 512`);
  `ModsUiSnapshot.region_failures` (`regionFailures`) + `AuthoringModUiRecord.region_failure`
  (`regionFailure`, attached by mod id; other mods stay `None`); failures stored by
  `apply_region_declarations` (`record_region_declaration_failures`) and cleared by a later clean
  pass.
- **Simoder-Base `mods-ui.luau`**: fetches `regionFailures`, render key includes `regionFailure`/`R`
  entries, authoring + region-view cards show a danger `Failed` badge + reason, schema-4-only mods
  (no ModManager record) get a `region_failure_<modId>` card; mod script state and other mods are
  unaffected.
- **Player-facing**: the native "Unable to load the city" dialog is untouched (not faked); the
  offline-reachable reasons are the existing loader log lines (`schema4-mod-failed`/
  `schema4-region-failed`/per-mod warnings), the `region-load` diagnostics ring/codes and the
  Mods-list `Failed` + reason; save-version mismatch = native dialog + log reason; no custom
  dialog/auto backup/migration (ADR-0005 §6 open) — documented.
- Tests: new in-crate `region_engine/region_failure_surface_tests.rs` 3/3 — legacy corrupt
  `region.toon` → `region-declaration` + schema-4 malformed `region.toml` → region `bad`, rule
  `invalid-manifest` (pass completes, 2 records); UI bounding/truncation (UTF-8 `…`, ≤512), attach
  only to the failing mod, camelCase wire keys; runtime snapshot `regionFailures` (schema-4-only +
  legacy) and clear on empty pass. Base Luau VM: `simoder-base-packager` `base_tests` runner+services
  → 1 passed (existing ModsUi modal boot/render); no new Base rendering assertion for the failure
  card (noted follow-up).
- Docs: `docs/architecture/region-engine.md` new `### Failure surfacing (T7)` (log/report/
  Mods-list/native-dialog/save-mismatch boundaries + live pending); `docs/guides/region-authoring.md`
  limits updated; `docs/logging.md` unchanged (no new message ids).
- Gate: `cargo test -p simoder-d3d9 --offline --lib` 453 passed / 2 ignored; x64 + i686 checks clean;
  clippy `--lib --tests` clean; `--features game-automation` check clean; doc link check 57/57 in 6
  files; `git diff --check` clean in Simoder and Simoder-Base.
- Remaining: live in-game DoD of (Mods row, refused-region attempt, save-mismatch pair/backup
  path); save-compat decision flow/migration; Base failure-card regression test; legacy later-stage
  failures carry the generic `region-declaration` reason while schema-4 failures carry exact rule
  ids.

###: MCP loopback HTTP transport on audited `httparse`

- `Simoder-DevTools-MCP` `8d8e8f7`: the loopback HTTP transport parses request lines/headers with
  audited `httparse` 1.10.1 (offline registry; checksum-locked `6dbf3de…`) and chunk sizes with
  `httparse::parse_chunk_size`; MCP limits unchanged (8 KiB line, 32 KiB head, 64 headers, 32 MiB
  body, 64 MiB response); `Content-Length` must be ASCII digits with identical duplicates accepted
  and conflicting/non-numeric/empty rejected as 400 `Malformed Content-Length` (previously
  silently 0/last-wins); same 400/431/413 shapes; 64 MiB `payload_too_large` + `wait_for_peer_close`
  preserved; new malformed/chunked/content-length unit tests; transport regressions green; docs
  `tool-inventory.md` transport note. Follow-up anchor: chunked body decoding/trailers stay
  MCP-local (no audited body decoder checked offline).

### Read-only MCP diagnostics surface: `regionLoadDiagnostics` from the core ring

- Core `region_engine::load_diagnostics::LoadDiagnosticRing` (capacity **32**, oldest evicted,
  monotonic `sequence`) records every emitted `region-load` record from the release loader —
  `load-result` (`emit_load_result_line`), `save-scan` (`warn_unknown_saved_environment`),
  `state-header` (`warn_rejected_state_environment`), `dx-failure` (`emit_dx_failure`) — with
  `kind/reason/stage/regionId/cityUid/environment/code/resource/detail/line/sequence`; `line` is
  the exact log-contract message, the structured tokens mirror its `key=value` fields
  (`stage=create-texture`, `code=102`, `code=0x…`); the log file is never scraped.
- Route/ABI: `{"op":"region-diagnostics"}` added to the core `ROUTED` set (advertised in
  `capabilities`, ready in readiness), handled by `game_operations::dispatch` **before** the game
  evaluator → `{"ok":true,"result":{"available":true,"capacity":32,"count":≤32,"entries":[…]}}`;
  no game call, no sandbox scope/permit, no `session.mutate`; bounded (< 64 KiB asserted, far below
  the 64 MiB response cap). MCP `simcity_get_diagnostics` (existing tool id, no new catalog
  disposition) calls it and exposes `regionLoadDiagnostics`; an older host without the route returns
  `{"available":false,"reason":"host-route-unavailable"}` instead of failing diagnostics. Existing
  fields are unchanged.
- Tests: core ring snapshot serialization/bound + DX stage/resource/code/detail tests; route test
  with a panicking evaluator (`region_diagnostics_route_is_read_only_bounded_and_never_uses_the_
  game_router`); advertised-route/readiness tests updated; MCP fake-host test
  `diagnostics_surface_is_read_only_and_exposes_the_region_load_ring` (session with only
  `session.read`, one host call, all contract fields, no mutation); catalog matrix green.
- Docs: `docs/architecture/region-engine.md` ring+route+field; `docs/architecture/mcp-devtool.md`
  read-only diagnostics section (no `session.mutate`); `docs/logging.md` ring-not-a-channel +
  exact line; MCP `docs/tool-inventory.md` row/limits, `docs/native-session.md`.
- Gate: core lib **450/2**, game-automation lib **500/2**; x64 + i686 checks (default + feature);
  clippy `--all-targets -- -D warnings` clean on default/game-automation/i686; MCP tests all green
  + clippy clean; `git diff --check` clean in both repos. Live not run (in-game MCP offline):
  rebuild/redeploy the MCP and core, call `simcity_get_diagnostics` in a city; the ring is populated
  by x86 loader emissions only.

### ADR-0004/0005 consolidation (L16 PNG decision, parity, T6/T8/T9) + read-only stale `000_*.package` WARN

- **ADR-0004** (amended in place, history preserved): Rasters — **L16 PNG DECIDED** (16-bit single-channel greyscale, exact extents, no rescaling, words `0..=65534`, 136 MiB cap; T3 2/4/8 km → 1024, 32 km → 4096; fixed 4096² region terrain; policy family + `side/8`) — closes the "chosen format recorded in ADR-0004" DoD item of; mixed sizes/icon geometry (v1 square/independent extents, `invalid-extent`; containment/non-overlap + icon scaling NOT implemented); no-`.package` rule (`disallowed-container`, only opaque `city.egb`, legacy `legacy-schema`); compatibility/versioning. New "Decisions recorded after the first draft (2026-12-15)": L16 PNG decision; dictionary v1 (11 roles) + 19 `RuleId`s + single validator + loader/CLI/host-side-MCP surfaces + parity/rule-matrix tests; parity **711/713 shipped** (713-entry plan = 341 F0 + 341 ED + 11 region/city + 3 structural + 17 donor/env props; 2 framework-owned UI registries unemitted; 2 icon placeholders; canonical JSON declarations; ED donor lanes; donor props asset); T9 guard `REGION_HOT_RELOAD_REFUSED`; T8 pins (`0x8238C400`, `RETAIL_CITY_STATE_INSTANCES`, binding/city-list shapes) + blockers; updated open list; cross-links to format/guide/region-engine/ADR-0005.
- **ADR-0005**: status bullet + new "Implementation status (2026-12-15)" (per-decision §1–§10 table: implemented/partial/pending + evidence; actual validator surface names — CLI `simoder-convert inspect` exit 0/1/2 + `simoder.convert.schema4-inspect.v1`, host-side `simoder-authoring-mcp` `region_validate`, superseding the draft `simoder validate`/host-MCP wording; WARN; T10 examples truth incl. the analytic-relief DEM; live DoD pending) + open list.
- ** read-only WARN** (new pure `crates/simoder-d3d9/src/region_engine/stale_static_packages.rs`): `scan_stale_static_packages` (regular files directly in `SimCityData` matching `000_*.package`, case-insensitive, sorted/deduped, ≤4096 entries, no recursion/symlink follow, missing/non-dir → empty), `stale_static_package_warning` (named line: file + "not the game's region list" + stale-deploy shadow warning + + "never deletes, moves or renames game files" + manual repair pointer), `warn_stale_static_packages` (one `Warning` per file, `LogSourceType::Loader`, context `simoder.region`; Windows-runtime log sink, no-op in unit/host builds; returns count). Call site: one line in `win32_loader.rs` after the startup summary (`&paths.game_root.join("SimCityData")`); exported via `region_engine/mod.rs`; never writes/deletes/moves/renames. Docs: `docs/architecture/region-engine.md` read-only WARN paragraph before the manual repair procedure; `docs/guides/region-authoring.md` limits bullet + repair link.
- Tests: module unit tests 4/4 — stock/other files/`100_*.package`/directory `000_directory.package` ignored, uppercase `.PACKAGE` matched + sorted; missing/non-dir → empty; warning wording needles; directory snapshot byte-identical before/after (read-only).
- Gate: `cargo test -p simoder-d3d9 --offline --lib` 450 passed / 2 ignored (stale 4/4 after re-export); check x64 + i686 clean; `clippy --all-targets -- -D warnings` clean; doc link check 55 links / 6 files resolve; `git diff --check` clean. remains open for live validation (fresh start with a stale `000_*.package` → WARN; manual move → retail list restored; MCP offline in this session); T7, reload/toggle, multi-city synthesis and icon geometry remain open as listed.

### T6 MCP surface: host-side `region_validate` MCP server over the single validator

- New DevTools crate `crates/simoder-authoring-mcp` (commit `e6a29ff`): bounded newline-delimited
  JSON-RPC 2.0 stdio MCP (`initialize`/`ping`/`tools/list`/`tools/call`; notifications silent incl.
  `notifications/initialized`; errors -32700 parse / -32600 invalid request / -32601 unknown method /
  -32602 bad params/unknown tool/extra args; `MAX_LINE_BYTES = 1 MiB`; protocol version
  echo-or-`2025-06-18`). Tool `region_validate` takes `{ "path": string }` (strict, no extra
  properties): path checks before reading (non-empty, ≤ 4096 bytes, no NUL, symlink_metadata:
  missing → readable `cannot inspect`, symlink/reparse root rejected, non-dir → `not a directory`),
  then `simoder_convert::inspect_schema4_mods` → `simoder_mods::schema4::load_region_mod` (the
  single validator, no second rule copy). Report = `simoder.convert.schema4-inspect.v1` fields +
  top-level `valid` boolean; `structuredContent` = report JSON (same as `content[0].text`);
  `isError: false` for validator findings (valid or not), `isError: true` readable text only for
  path/transport errors; read-only (no writes/processes). The in-game `Simoder-DevTools-MCP` DLL is
  unchanged.
- Tests: `tests/mcp_protocol.rs` 5/5 — shared parity fixtures (valid, malformed manifest, retail
  collision, bad raster class, undeclared mask, disallowed container, mixed): report minus `valid`
  == `inspect_schema4_mods` JSON, top-level `valid` == `report.is_valid()`, findings
  rule/location/message/order == `load_region_mod`, mod tree byte-identical before/after;
  handshake/ping/tools-list/notification/error matrix; path errors; `MAX_LINE_BYTES+1` line →
  -32700 with surrounding requests answered; real stdio child end-to-end. Clippy clean; convert
  suites green.
- Docs: `docs/formats/region-mods.md` "Validator surfaces (single rule source)" table — MCP row now
  implemented (host-side crate, run command, JSON contract, error semantics, parity test; decision
  paragraph rewritten as implemented option (a)); `docs/guides/region-authoring.md` limits;
  DevTools `docs/package-conversion.md` — parity note + new "Host-side MCP: `region_validate`"
  section. Limits: one mod per call (CLI still multi-mod); stdio-only local trust (no HTTP/auth);
  echo-or-default protocol negotiation; tools capability only. The three surfaces (loader, CLI,
  host-side MCP) now return the same findings.

###: `capture_window` large-response transport — complete delivery verified, limits documented

- The production fix is already in the MCP module (`c532e8d` "deliver large MCP responses
  completely"): `handle_connection` waits for the peer close after `serve_connection`
  (`wait_for_peer_close`) so the client acknowledges the full `Content-Length` before the socket
  drops; `frame_jsonrpc_response` delivers ≤ 64 MiB verbatim and replaces larger bodies with a
  complete small error (`code:-32002`, `data.error:"payload_too_large"`, `observedBytes`,
  `limitBytes`). Root cause of the old "128 KiB" symptom: the pre-fix teardown returned
  immediately, Windows aborted the close with the multi-MB body still queued, the client read only
  the first socket buffer (131,072 B) then ECONNRESET — not a 128 KiB constant and not the core
  reply buffer (request frame 32 MiB, JSON-RPC response 64 MiB, ABI capture reply 4 MiB).
- New: transport regression for a > 64 MiB synthetic capture over real loopback HTTP (HTTP 200,
  exact `Content-Length`, complete typed `-32002`/`payload_too_large` JSON, `id` preserved, no
  ECONNRESET) + exact response-limit boundary unit test (body at the limit delivered verbatim;
  limit−1 returns the typed error with id/observed/limit); `docs/native-session.md` documents the
  complete large delivery + bounded peer-close wait, the 64 MiB JSON-RPC response limit and the
  separate 4 MiB ABI `capture-frame` reply cap. Live in-city `simcity_capture_window` on the
  rebuilt/deployed MCP remains for validation.

### MCP consent host side: automation prompt keys, consent state, `pendingConsent` receipt, outside-scope admission gate

- Strict `automation` gains `allowPromptOutsideScope` (bool, default `true` once the table is armed;
  aliases `promptOutsideScope`/`allow_prompt_outside_scope`) and `promptTimeoutSeconds` (u16, default
  `120`, accepted `10..=600`, out of range is a `ConfigValidation` error). `AutomationConfig::
  allows_prompt_outside_scope` + `DEFAULT/MIN/MAX_PROMPT_TIMEOUT_SECONDS` are public; `is_armed`
   is unchanged. `automation_scope` publishes the `PromptPolicy` with the scope.
- New `crates/simoder-d3d9/src/consent.rs` (`game-automation`): `ConsentStore` — in-memory, one
  pending, bounded (32 records / 64 decision lines), no persistence; states `Pending → Allowed |
  Denied | Timeout | Revoked → Consumed`; `ConsentScope::{None, City, RegionSession}`; `request`/
  `status`/`resolve`/`consume`/`observe_context`/`revoke_all`/`expire`/`stop`/`take_decision_lines`;
  fail-closed spec validation (ids, names ≤ 80 without control/`<`/`>`, requester allowlist, reason
  ≤ 160, timeout, phase: load on `main.menu`, save/exit on `ingame.*`/`city`); city grant one-shot,
  region-session grant `(regionId, action)`; wrong-target consume revokes all (`grant-mismatch`);
  timeout is deny-by-default; revoke on city/region/return-to-menu/loading/invalid phase/mod
  reload; decision log `mcp-consent id=… action=load city=6/35/1027 decision=allow|deny reason=…
  scope=…`.
- `PendingConsent` serializes exactly the 15 camelCase fields (`consentId, state, action, regionId,
  cityId, cityUid, regionName, cityName, requester, reason, scope, deadlineUnix, remainingMs,
  decisionReason, revokedReason`); the JSON key set is test-pinned. The admission gate
  `admit_load(...) -> Dispatch | Pending(receipt) | Denied(reason)`: sandbox-class (S1) and exact
  in-scope targets dispatch unchanged; prompt disabled/unarmed keeps the historical denial; outside
  scope returns the pending receipt (idempotent poll, busy-other); resuming with `consentId`:
  pending → Pending, allowed → consume-once → Dispatch, denied/timeout/revoked/consumed → denial
  reasons; region-session auto-allow consumes and dispatches without a modal; **no Dispatch before
  consume**; the commit re-check (mode/phase/identity/permit/`session.mutate`) is unchanged.
- Tests: `simoder-formats` 44 lib (3 ignored) + 19 integration; `simoder-d3d9 --lib` 429 passed / 2
  ignored and `--features game-automation --lib` 473 passed / 2 ignored (11 new `consent::tests`:
  receipt keys, S1/exact unchanged, prompt-disabled, pending/poll/allow/consume/single-use/replay,
  deny/timeout, city/region/menu revoke + region-session, mismatch, phase gating, invalid specs,
  stop, policy); i686 check default + game-automation; `git diff --check` clean.
- **S3b follow-up:** the host ABI wiring (`win32_game_operations` + `LoadCity.consentId`) and the
  MCP `AutomationTable` prompt-key parity landed in the S3b entry above; the Simoder-Base modal
  bridge and the DevTools-MCP poll/consume flow remain S3c. No live/game run; modal rendering and
  real prompts remain S4.

### Schema 4 T5b-2i: donor region props + region/city env props — plan 713 (region-owned entry parity complete)

- **Pinned** (OpenSCP `terrain_entries` + `water_bounds.rs`, decoded shipped props): every donor prop key
  is instance-only (`type = 0`, `group = 0`), so no donor identity leaks in the 15 donor payloads;
  only `51E7A18D` is identity-patched (`4EE97F5B` String8 = `region_numeric_id`, `5E3D16DF` Int32 =
  width meters; the other 32 fields are donor data); `6E741C4C` water bounds are rebuilt from the
  authored 4096² field (`0xC7394CF1`: 341 × `Vector2([min/65535, max/65535])`, mip0-first
  `MipXYToIndex` order, min/max over the encoded F0 tile words; no authored field → the shipped
  flat-5696 map is kept); region env `494F8678` = `"environment"` (String8 flags `0x800D`), `false`,
  key `{51E7A18D, type 0, region_group}`; city env `494F8678` = `0`, key `{51E7A18D, type
  00B1B104, region_group}`.
- **Donor asset** `synthesis/region_props_donor.bin` (8,300 B; 15 records / 8,176 payload bytes; u32
  count + per-record instance/length/payload; `include_bytes!` like `state_donor.bin`); builders in
  `synthesis/region_props.rs` (`patched_region_props`, `water_bounds_payload`,
  `region_environment_payload`, `city_environment_payload`); all 17 payloads reproduce the shipped
  bytes **byte-for-byte** for the shipped identity (SHA-256 anchors per prop: descriptor `0d637d26…`,
  water bounds `f81e12d7…`, region env `d08fb534…`, city env `bded72c6…`).
- **Emission:** `EntryRole::RegionProp { instance }` → `region.prop.<INSTANCE>` (16: 15 donor +
  region env `494F8678`, TGI `00B1B104:<region_group>:<instance>`, always emitted) and
  `EntryRole::CityEnvironment` → `city.environment` (TGI `00B1B104:<city_group>:494F8678`,
  single-city gate, multi-city placeholder). The plan captures `region_field` from the authored
  `terrain.raster` for water bounds; the identity remap covers any custom region (`region_numeric_id`,
  side, groups). The 2 icon placeholders stay; plan **713** = 711 shipped-matched + 2 icons; shipped
  713 − 2 framework-owned UI registries = 711.
- Tests: `tests/schema4_structural.rs` 3 (new `the_region_props_and_environment_props_reproduce_the_
  shipped_anchors` — all 17 SHA-256 anchors, donor instance set, flat-5696 water bounds == no-field
  default — plus the plan test: 370 entries, 16 `region.prop.*` + `city.environment` TGIs/payloads vs
  builders, deterministic plan, DBPF round-trip); `schema4_synthesis` 7 updated (713/371 + 16 region
  props + city env); mount/cache/state suites dynamic counts green; schema-4 total **88**, all green;
  clippy clean.
- **Gap:** only the 2 framework-owned UI registries (`67771F5C:40464200:*`, 868 KB / 3.38 MB retail
  override JS) remain — owned by the UI-registration slice; they are never region entries. Region
  entry parity is complete (711/713). Declaration binary parity and threading the allocated env/uid
  into binding/city list remain open as before.

### Schema 4 T5b-2h: structural entries — routes, template binding and city list (696-entry plan; 19 shipped entries classified)

- **TGI diff:** shipped 713 vs the prior 693-entry plan → 22 non-tile entries uncovered: 19 `00B1B104`
  props (16 region-group + template binding + city list + city env), the routes entry
  `08068AEE:77FA899E:F9B19BD3`, and 2 UI registries `67771F5C:40464200:*`; the plan also carried
  2 non-shipped icon placeholders.
- **Emitted** (new `EntryRole::{RegionRoutes, TemplateBinding, CityList}` + builders in
  `schema4/synthesis/structural.rs`, using the shared `simoder-formats` property encoder):
  - `region.routes` → `08068AEE:<catalog>:F9B19BD3`, 12 zero bytes (SHA-256 `15ec7bf0…`);
  - `region.template-binding` → `00B1B104:95F4AEF0:<binding_instance>`, 128 B (`e4126855…`) —
    5 properties: routes TGI, `[region_state, city_state]`, uids `[0, uid]`, metadata TGI, catalog
    sentinel;
  - `region.city-list` → `00B1B104:<city_list_group>:2B9C480C`, 120 B (`ae887b7d…`) — 5 properties:
    uid string (String8 array stride 16), env, pinned donor city-list key `9F2F9B65`, zero float,
    zero vector2.
  For the shipped identity (`RetailTemplate::new("OpenSCPHalfCoast", "openscp_halfcoast",
  "1840525230")`, uid 1026, env `0xE11F2425`) the builders reproduce the shipped bytes
  byte-for-byte (test-verified).
- **Mapping:** `retail_identity` — routes always; binding and city list use the single-city gate
  (multi-city falls back to placeholders); the canonical v1 binding/city-list values are
  `STRUCTURAL_CITY_UID` (`SIMODER_CITY_UID_BASE`, `0x534D0000`, first-city policy) and
  `STRUCTURAL_CITY_ENVIRONMENT` (`CITY_STATE_ENVIRONMENT`, `0xE11F2425`, the synthesized state
  header env), with template-derived groups. Threading the actual allocated env/uid into
  `plan_region` is the open identity anchor.
- **Remaining 19 shipped entries (not guessed):** 16 × `00B1B104:6BEC5DFF:*` donor-derived region
  props — descriptor `51E7A18D` (528 B), env `494F8678` (56 B), two Vector2 brush maps
  `59504252`/`6E741C4C` (2,748 B each), 13 terrain/resource props (148–286 B); OpenSCP clones the
  retail Cape Trinity props and patches fields, and Simoder has no donor prop asset/patch table yet.
  One city env prop (`E11F2425:494F8678`, 36 B) is structurally derivable but references the
  unpinned descriptor → not emitted (no dangling key). The 2 UI registry JS entries (868 KB /
  3.38 MB) are **framework-owned** global retail-override registries, never region entries.
  Counts: 696 = 694 shipped-matched emitted + 2 icon placeholders; shipped 713 − 19 = 694.
- Tests: `tests/schema4_structural.rs` (2) — shipped anchor parity (TGIs, lengths, SHA-256s,
  deterministic builders) + plan emission (TGIs/payloads vs builders, deterministic repeat, DBPF
  round-trip of the 353-entry minimal plan); `schema4_synthesis` 7 updated (696/354, structural
  TGI/payload assertions); mount/cache/state suites dynamic counts green; schema-4 total **87**,
  all green; clippy clean.
- Open: donor region prop asset/patch table (16 region props + descriptor, then the city env prop);
  UI registries belong to the framework/UI-registration slice; thread the allocated env/uid into
  synthesis for binding/city list; declaration binary parity stays out of scope.

### Schema 4 T5b-2g: ED tile family — donor payload, 341 entries and instance-set parity

- **Pinned from the shipped package:** the 341 `03E421ED:6BEC5DFF:*` entries carry **identical**
  payloads (one distinct SHA-256 `70bdf0d8…`): 65,556 B = 20-byte header BE `[0,128,128,2,65536]` +
  128² × `0x00FF00FF` LE (format 2 ground-field lanes). Instances come from the OpenSCP
  `SHARED_ED_GRID` (disjoint from `SHARED_TILE_GRID`) with the same pyramid rule
  (`mip0 = grid`, coarse `^ (4 - level)`): 341 = 256 + 64 + 16 + 4 + 1; the instance-set digest
  `c75abf22…` equals the shipped ED set.
- **Implemented:** `synthesis/tiles.rs` — `SHARED_ED_GRID`, `ED_TILE_HEADER`,
  `ED_TILE_DONOR_WORD = 0x00FF00FF`, compact donor reconstruction `ed_tile_bytes()` pinned by
  `ED_TILE_DONOR_SHA256`, `ed_instances()`, `ed_instance_set_digest()`;
  `synthesis.rs` — `EntryRole::RegionEd { instance, level, x, y }` (role `region.ed.<INSTANCE>`,
  region-scoped); `retail.rs` — `RETAIL_ED_TYPE = 0x03E421ED`; `plan.rs` — emits all 341 ED entries
  (`EntryOrigin::Synthesized`, `ed_tile_bytes()`) after the F0 block for every region
  (donor-derived, independent of the F0 field).
- **Counts:** terrain fixture **352 → 693** (341 F0 + 341 ED + 11 region/city); derived-artifact
  fixture (no terrain field) **10 → 351**; the 8 km/4 km region-state expectations, mount/cache/
  locale/deposits/state suites are unchanged.
- **Tests:** `schema4_tiles` 7 (+1: ED layout/payload anchors — 341 instances, mip0 256, formula
  vs `SHARED_ED_GRID`, digest `c75abf22…`, ED∩F0 ∅, length 65,556, header, all words `0x00FF00FF`,
  `sha256 == 70bdf0d8…`, determinism); `schema4_synthesis` 7 (693/341 counts, ED
  type/group/instances/payload, derived plan 351; DBPF round-trip + determinism now cover 693
  entries); schema-4 total **85**, all green; clippy clean.
- Open: ED **lane derivation** from schema-4 layers (v1 uses the flat shipped donor payload
  `0x00FF00FF` — exact for the shipped flat 8 km regions; non-uniform ground fields need the
  groundwater/forest/soil derivation + per-tile pyramid); the remaining unmapped structural entries
  (props/bindings/city list/UI registries/route map); `tests/schema4_synthesis.rs` is 671 lines —
  split is a SHOULD on the next touch.

### Schema 4 T5b-2f: non-8 km donor tail not side-scalable — 8 km gate kept with an actionable hint; 4 km region state pinned

- **Finding:** the non-8 km donor tail is **not** side-scalable from the available evidence: no 4/32 km
  SuperFlat packages exist on disk (only the 8 km mod; no ignored investigation evidence), the OpenSCP
  `bootstrap.rs::encode` writes only the telemetry unit (no starters/edge markers) and its
  side-dependent `paths()`/`zones()` copy the donor stock tails verbatim, `retail.rs` authoring is
  8 km-shaped (`SITE = 1026`, 8192 m), `region_state/authoring.rs::assemble_new_city*` takes
  explicit starter positions while `GOLDEN_STARTERS`/`is_golden_half_coast` require `half == 4096`
  and edge markers sit at `(2048, ±4096)`; no caller supplies non-8 km starter positions and the
  city/region zone stock tails are opaque 8 km donor bytes. Scaling would be a guess with no shipped
  state to validate, so the gate stays: a synthesized city state is 8 km (`8192 m`) in v1, and an
  authored `city.egb` remains the supported non-8 km path (opaque pass-through; `region.state`
  still synthesizes).
- `SYNTHESIZED_CITY_STATE_SIDE_METERS = 8192` (re-exported, used by the plan);
  `UnsupportedCityStateSide(4096)` now explains the reason and the resolution: a pinned 8 km donor
  shape, an authored `city.egb` for non-8 km, and that the donor unit table / zone stock tail are
  8 km evidence not side-scalable until a 4/32 km donor tail is pinned.
- **Pinned non-8 km pieces:** the city EcoMap prefix is side-generic (4 km: 33 × 256² maps, prefix
  `52 + 33·(256²·4 + 16) = 8,651,332 B`; 2 km: 2,163,268 B), decode round-trips, gzip is
  deterministic and the deposit resample applies; `encode_donor_city_state(non-8 km maps)` fails
  closed with `UnexpectedLayerLayout`, and the 8 km donor blocks keep their length/SHA anchors. The
  4 km region state (128² maps + 16-segment highway path set 1,380 B / 17 points + 128-row zones +
  donor tail) decodes, is smaller than 8 km and gzips deterministically; the 32 km prefix formula is
  documented (33 × 2048² ≈ 553 MB, not materialized in tests).
- Tests: `schema4_state_tail` 4 (+2), `schema4_synthesis` 7 (+1); schema-4 total **84**, all green;
  i686 check + clippy clean. Follow-up to lift the gate: pin a 4/32 km donor EGB (or author
  non-8 km starter/zone tail data); non-8 km region highway geometry beyond 8 km is linear
  extrapolation (`x = side/4`, `first_y = -side/2`, only 8 km shipped-anchored).

### Layer memory budget truth: `allocated=` full RT set alongside the `memory=` model floor

- The `layer-resolutions` line now carries both budgets, both computed from one record-count source
  and one arithmetic helper (`LayerResolutions::layer_target_bytes`): `memory=` stays the existing
  **model floor** (assumes `controlMapRT2` shrink + one grass target; value and semantics unchanged)
  and the new `allocated=` is the **full 17-record RT set** adding `controlMapRT2` +
  `grassXYColorRT`: `682.3 → 810.3 MiB` at 8 km quality; full `202.6 / 810.3 / 2089.2 / 2089.2` vs
  model `170.6 / 682.3 / 1577.2 / 1577.2` at 4/8/16/32 km. Record constants
  (`LAYER_CONTROL_COLOUR_TARGETS = 3`, `LAYER_GRASS_TARGETS = 2`, `LAYER_ROAD_TARGETS = 1`,
  `LAYER_DECAL_TARGETS = 2`, `controlMapDepth` when `has_depth_targets`, control/depth mips) live in
  `simoder-formats::region_profile`; `layer_allocated_bytes()` is the new accessor.
- No default `layerVariant`, resolution or format change. `allocated=` is policy arithmetic from the
   analysis, not a live measurement — the allocation-measurement (rt-dump/device-lane) slice
  and the default-variant resolver remain open, and the default-variant choice is a maintainer
  decision.
- Tests: `layer_resolution_memory_estimate_matches_the_documented_sum` (8 km model 682.3 /
  allocated 810.3, the `+ (control² + grass²) × 4` identity, the exact log line) and
  `layer_variant_table_covers_every_side_in_pixels_density_and_memory` (model + allocated tables for
  all variants at 4/8/16/32 km); `cargo test -p simoder-formats --offline` 44 + 18 passed, d3d9 lib
  429 passed, i686 check clean. Docs `region-engine.md` log examples + budget table updated.

### Schema 4 T5b-3c: fresh-city template fallback and profile-side overlay for schema-4 regions

- Mapping pinned: the template display name is the region name (`RetailTemplate::for_region(region)`,
  T5b-1 policy — no separate display-name field in `region.toml`); city sites are the allocated
  `MountedCity::city_uid` (the `site` id equals the `<cityUid>` save directory, matching the shipped
  site 1026); city environments are the allocated environments; the region env alias is
  `REGION_STATE_ENVIRONMENT` `0x6BEC5DFF` (the synthesized regional site-0 EGB header env and the
  shipped region state/template env; a single owner to update if the region state ever gets a
  per-template group).
- `region_declaration_loader`: the legacy `declare_template_rows` is split into
  `declare_package_templates` (package metadata via `template_environments`, behaviour unchanged) +
  `prepare_bootstrap_overlay`; a new `declare_schema4_template(mod_id, mounted, registry, templates,
  logs, timestamp)` declares `templates.declare(name = region name, &[(city_uid, env)])` and calls
  `registry.provision_environment_alias(mod_id, city_env, 0x6BEC5DFF)` with the same Ok/Debug,
  `Duplicate`/`TemplateLimit`/`SiteLimit` Warning and `UnregisteredEnvironment` Debug handling; the
  schema-4 apply path calls it plus `prepare_bootstrap_overlay`.
- **Finding:** `prepare_region_bootstrap_overlay` *does* succeed for schema-4 packages — the
  synthesized region state (env `0x6BEC5DFF`, side 128, 33 maps, SHA-256 `4681b39f…`) upscales
  128→512 (`83c9e95b…`) and attaches as `DeclaredRegionPackage.bootstrap_overlay` (Info log
  `prepares a profile-side regional state: env=0x6BEC5DFF side=128->512 maps=33`); the earlier
  T5b-3b-2 note claim of `None` is corrected.
- Tests: `tests/schema4_region_loader.rs` (5) — the happy path asserts
  `declared_templates().len() == 1`, `resolve("superflat", Some(0x534D0000))` → `Resolved`, unknown
  site/template fail-closed, `state_environment_owner(0x6BEC5DFF)` → `(0x534D0000, 8192)`,
  `registered_environment_ids()` contains `0x6BEC5DFF`; a legacy template named `OpenSCPHalfCoast`
  keeps its rows/sites/alias while the schema-4 region applies, with the duplicate-template Warning
  (`first declaration wins`). `--test region_declarations` 11/11, `--test region_engine` 50/50;
  i686 check clean.
- `region_declaration_loader.rs` is now ~1,300 lines — the split is a SHOULD on the next touch.

### Schema 4 T5b-3b-2: d3d9 startup loader mounts schema-4 region mods end-to-end

- `region_declaration_loader` (`load_and_apply_region_declarations`): each enrolled mod routes via
  `detect_mod_route` — `Schema4` regions are collected in enrolled (activation) order, `Legacy`
  keeps the `region.toon` path byte-for-byte, `Neither` keeps the Debug skip; a malformed `mod.toml`
  that still declares schema 4 routes to schema 4 and reports a mod-attributed
  `schema4-mod-failed … rule=invalid-manifest`. The legacy path runs first and unchanged; the
  schema-4 batch then loads the env/uid/box pins from `runtime_state_dir/allocation-state.toon`
  and seeds `state.region_slots` from the post-legacy sidecar (`slots.assignments()`). Unreadable /
  malformed pins log one `[ERROR] failed reading allocation-state.toon…; no schema-4 region is
  applied`, skip schema-4, keep legacy applying and leave the bad file untouched.
- One `prepare_schema4_mods` call; `plan.logs` are relayed through the diagnostic pipeline (summary
  and `schema4-region-mounted` Info; conflicts/failures Warning; lines carrying `mod=` or
  `region=<mod>:` are mod-attributed, the rest loader-attributed). Counters: failed mods →
  `rejected_declarations`; `Environment` conflict → `skipped_colliding_environments`; `RegionName`
  conflict → `skipped_duplicate_regions`; others → `rejected_declarations`.
- Per mounted region: `write_mounted_region_cache(mod_root.parent(), mounted)` publishes the cached
  `region.package` + `manifest.json`; `load_region_mod` + `region_declaration` build the loader
  declaration; the slot is seeded (`slots.assign(region, Some(mounted.slot))`) so the applied slot
  equals `MountedRegion.slot` and cannot be reassigned; the cached package opens through the
  existing `open_declared_package`, `apply_region` registers it, and a `DeclaredRegionPackage
  { mod_id, region_id, resource: derived label, path: cached package, bootstrap_overlay }` is
  emitted; template fallback + bootstrap overlay are shared with the legacy path through
  `declare_template_rows`. The sidecar is written only when schema-4 seeding changed it;
  `allocation-state.toon` is written atomically, changed-only, deterministically, for applied
  regions only; write failures log Error and never abort.
- Tests: new `tests/schema4_region_loader.rs` (4) — synthetic 8 km schema-4 fixture (16-bit PNG
  `height.raster` 1024²): applied slot 15, city `c1` env `0x534D0000`, profile
  8192/512/1024/1024/4096, sidecar `superflat,15`, pins, cached package parses via
  `MemoryPackage::parse`, manifest digests/size, log lines, second pass `Existing` with no
  rewrite; mixed valid+duplicate+legacy+broken fixture; unreadable pins; legacy-only. Regressions:
  `--test region_declarations` 11/11, `--test region_engine` 50/50; i686 check clean.
- Gaps documented for the next slice: `declared_templates` is empty for schema-4 packages (the
  fresh-city template fallback needs the schema-4 → retail metadata mapping); the bootstrap overlay
  is `None` for synthetic packages (their state is already at the profile side); cross-path env
  collisions rely on the `apply_region` registry failure; `region_declaration_loader.rs` is now
  1,149 lines — split is a SHOULD on the next touch.

### Schema 4 T5b-3b-1: simoder-mods loader bridge — routing, declaration adapter, allocation-state codec, derived-cache writer

- `schema4/routing.rs` (new): `ModRoute { Schema4, Legacy, Neither }` + `detect_mod_route(mod_root)`
  (read-only, never fails): a valid `mod.toml` with `schemaVersion = 4` → Schema4, 2/3 → Legacy,
  else a `region.toon` → Legacy, else Neither; a malformed `mod.toml` that still declares
  `schemaVersion = 4` routes to Schema4 so the mount reports `FailedMod` with a stable `RuleId`
  instead of a silent "no declaration".
- `schema4/declaration.rs` + `RegionDeclaration::new(region_id, resources, cities:
  Vec<DeclaredCitySpec>)` (reusing the existing `TryFrom<Raw…>` validation): builds the loader's
  declaration from a `RegionSource` + `MountedRegion` — region id, the derived package label
  (`cache/regions/<mod-id>/<source-digest>/region.package`), city boxes from city names, the
  allocated environment id and the profile from the city extents (`[rasters]`/`layerVariant`
  mapped); fail-closed `DeclarationAdapterError` (`RegionMismatch`, `CitySetMismatch`,
  `UnsupportedShape`, `InvalidLabel`, `Declaration`); documented gaps (label is mods-root-relative,
  the numeric box slot is not representable in the string box id, the region slot stays in
  `MountedRegion.slot`).
- `schema4/allocation_store.rs`: strict TOON persistence of the allocation pins
  (`AllocationStateDocument { schema, environments, cityUids, boxSlots }`, `deny_unknown_fields`,
  schema `simoder.schema4.allocation-state.v1`, file `allocation-state.toon`, max 4096 pins, keys
  `"<region>/<city>"`, sorted deterministic order); region slots stay with the `region_slots.toon`
  owner; `encode`/`decode`/`load`/`write` via the existing strict TOON loader and atomic writer;
  typed errors (`Io`, `Format`, `Schema`, `TooManyPins`, `InvalidPinKey`).
- `schema4/cache_writer.rs`: `write_mounted_region_cache(mods_directory, &MountedRegion)` publishes
  `region.package` + `manifest.json` atomically; re-derives the planned cache path and refuses
  mismatch/`..`/escape; reparse-checks the mods directory, every existing ancestor and existing
  targets; validates digest/cache-key consistency; idempotent on an identical package+receipt;
  a different package or receipt under the same key is a `Conflict` (expected/actual digests, file
  untouched); a Windows directory junction ancestor is refused with nothing written through it.
- Tests: `tests/schema4_loader_bridge.rs` (4) + `tests/schema4_cache_writer.rs` (4); schema-4 total
  **81**, all green; i686 check + clippy clean.
- Follow-up T5b-3b-2: the d3d9 loader enrollment — `detect_mod_route` → `prepare_schema4_mods`
  (global state via `load_allocation_state` + `region_slots.toon`) → `write_mounted_region_cache` →
  `region_declaration` → the existing `apply_region`/package mount path; the legacy path is
  unchanged.

### Shipped D3D9 load-failure attribution: the device lane reports the failing COM call HRESULT

- The loader-owned device lane (`device_proxy/*` + `d3d9_frame.c`) now forwards `FAILED(result)` from
  `Present`, `Reset`, `CreateTexture`, a new `CreateRenderTarget` wrapper (vtable slot 28, hook slot
  18) and the shader creates (`CreateVertexShader`/`CreatePixelShader`) to one observer
  (`chunk_renderer/runtime.rs`) → `load_diagnostics::emit_dx_failure`. `D3D9_HOOK_SLOT_COUNT` is 19
  and `PROXY_CALLBACK_COUNT` 18 (`D3D9_HOOK_SLOT_COUNT`/`PROXY_CALLBACK_COUNT`/C size asserts stay
  in sync); the proxy stays observe-only (no COM calls or allocations, `simoder_in_proxy_call == 0`,
  `hr < 0` only) and no `RegionSeam`/`SimCity.exe` patch is added — the device lane remains the
  single D3D9 COM owner (catalogue 48 / `PATCHED_SEAMS` 41 unchanged).
- `load_diagnostics`: `DxStage` (present, reset, create-texture, create-render-target,
  create-shader), `dx_hresult_name` (`0x8876017C` D3DERR_OUTOFVIDEOMEMORY, `0x88760868`
  D3DERR_DEVICELOST, `0x88760869` D3DERR_DEVICENOTRESET, `0x8876086A` D3DERR_NOTAVAILABLE,
  `0x8876086C` D3DERR_INVALIDCALL, `0x8007000E` E_OUTOFMEMORY, else `0x%08X`),
  `LoadFailureReason::DxResourceFailure` (code 102, message 10014, stage `dx`), and a bounded
  16-entry `(load epoch, stage, hresult, width, height, format, pool)` ledger. One `Warning` per key:
  `region-load stage=dx outcome=fail hresult=0x8876017C reason=dx-resource-failure
  stage=create-render-target resource=create-render-target:4096x4096:fmt21:pool0 code=102
  detail="D3DERR_OUTOFVIDEOMEMORY"` (Present/Reset/shader → `resource=n/a`; the COM create calls
  carry no TGI — dims/format/pool only). Accepted loads stay silent.
- The load-result path itself (`SendRegionLoadResult`/`EndRegionLoad` callers `0x632E9C`, `0x6378B5`,
  `0x637FC1`, `0x63811E`, `0x63818E`) carries no HRESULT — they pass game-state results 1/3/0 — so
  DX attribution comes from the device lane, not from a load-result hook.
- Two Rust-emitted stages complete the D3D attribution: `stage=upload` from the spare-uniform
  `SetVertexShaderConstantF` upload in `region_uv` (`resource=upload:side=<n>m`; HRESULT from
  `device_proxy::native::upload_vs_constants_hr` or the direct-vtable fallback; a failed upload
  logs `REGION_UV skipped … upload-failed` plus the `region-load stage=dx` line) and
  `stage=shader-compile` from the final `D3DXCompileShader` HRESULT in the compile IAT stub
  (`region_engine/d3dx_iat.rs`, `resource=shader-compile:site=iat:src=<n>B`; `hr >= 0` keeps the
  bounded probe path). Both share the bounded ledger, FAILED-only rule and `102`/`10014` mapping;
  C `DX_STAGE_*` stay 0..4, callback count 18 / slots 19 / catalogue 48 / `PATCHED_SEAMS` 41
  unchanged.
- Tests: `load_diagnostics` 16, `device_proxy` 5, d3d9 lib 429 passed / 2 ignored; i686 check +
  `engine-hook-probe` i686 check clean; C proxy compiled with warnings as errors.
- Residual: the COM/IAT calls carry no TGI, so resource naming stays stage-specific
  (dims/format/pool, side, site/src); no further DX stages are planned.

### Schema 4 T5b-3a: mount preparation pipeline (load → allocate → synthesize)

- `schema4/mount.rs` (new): `prepare_schema4_mod(mod_root, activation_order, &AllocationState)` and
  `prepare_schema4_mods(&[Schema4MountInput], &AllocationState)` → `Schema4MountPlan { mounted,
  failed, failed_mods, allocation, state, logs }`. Pipeline: `load_region_mod` → only valid regions
  enter `allocate_regions` (rejected regions never claim a slot/env/uid/box) → `synthesize_region`
  per accepted region → `apply` to the allocation state. The batch is ordered by
  `(activation_order, mod_id)`; mod-level load failures become `FailedMod` without aborting
  siblings; duplicate region names and cross-mod env/uid/box pins resolve first-wins; a
  synthesis-failed region clears its allocation pins so nothing stale is persisted.
- `MountedRegion { mod_id, region_id, activation_order, slot, cities: [MountedCity { city,
  environment, city_uid, box_slot }], cache_directory, package, package_digest, package_size,
  cache_key, manifest, log_line }`; `FailedRegion { failure: Validation(RegionRejection) |
  Allocation(AllocationConflict) | Synthesis(SynthesisError) }`; the planned cache directory comes
  from `derived_cache_directory` (nothing is written on disk).
- Stable `key=value` logs: `schema4-mount mods=… regions=… mounted=… failed=… failed_mods=…
  conflicts=… slots=…`; `schema4-mod-failed mod=… rule=…`; `schema4-conflict rule=… winner=… loser=…
  resolution="…"`; `schema4-region-failed region=… reason=<validation|allocation|synthesis> …`;
  `schema4-region-mounted region=… slot=… cities=[city:ENV:UID:BOX,…] package=… bytes=… cache=…`.
- Tests: `tests/schema4_mount.rs` (9) — one-region happy path (slot 15, env/uid `0x534D0000`, box
  1042, digest/cache/manifest, planned-only cache dir, persisted pins), multi-region independent
  allocation, duplicate region across mods (winner mounted, loser `Failed(Allocation)` with
  `region-name` conflict, no pin), retail-name collision (sibling mounts), zero valid regions,
  cross-mod env and uid pin collisions, rerun determinism with persisted state, mod-level
  legacy-schema failure, synthesis failure after allocation. Schema-4 total **73**, all green;
  i686 check + clippy clean.
- Follow-up T5b-3b: the d3d9 loader consumes `Schema4MountPlan` (packages, slot/city identities,
  `region_slots.toon` from `plan.state.region_slots` / `allocation.allocated_region_slots()`, the
  planned cache dir); cross-batch region-name conflicts rely on persisted pins/state.

### Schema 4 T5b-2e: deposit-mask resample, deposit state-map wiring, region-state plan role

- `schema4/synthesis/resample.rs` (new): `masks_downsample(mask, class_px, eco_side)` repeats the
  pinned 2×2 box `sum / 4` truncation (`tiles::downsample2`, now the single shared owner)
  `class / eco` times: 8 km `1024 → 512`, 4 km `1024 → 256` (two passes), 32 km `4096 → 2048`;
  `ResampleError::{InvalidLength, InvalidRatio}`; values stay in `0..=65534`, a single peak
  `65534 → 16383 → 4095`.
- **Deposits:** the state map is the native carrier — the standalone `city.deposits.*` entries and
  `EntryRole::DepositMask` are removed. Mask PNGs remain validated T3 source assets that are
  decoded, resampled and carried as the city state deposit layers
  (`0xD779C976`/`0xD74AF22B`/`0x76D10FF2`/`0x0F92DC56`); non-overridden deposits stay `65534`, a
  city with no masks keeps the stock FULL maps; an authored `city.egb` stays the authoritative
  opaque pass-through. Fixture: coal `[100, 200, 300]` → cells 0,1 = 75, 75; ore `[10]` → cell 0 =
  2; the decoded state maps equal `city_state_maps(512, masks)`; gzip/prefix deterministic.
  **8 km gate:** absent `city.egb` + a non-8 km city → typed
  `StateError::UnsupportedCityStateSide` (the donor units/`GOLDEN_STARTERS`/zone tail is 8 km
  evidence) until authored `city.egb` or unit/zone scaling lands. Plan counts: 352 with terrain
  (341 tiles + 11 entries), 10 without.
- **Region state:** new `EntryRole::RegionState` (`region.state`, TGI
  `08068AED:77FA899E:7439CB9C`); `region_state_maps()` = 33 donor flat `128²` layers
  (`REGION_STATE_LAYER_VALUES`; terrain lives in the F0 tiles, region EcoMaps use donor values —
  not pinned to the 4096² field); `encode_region_state(side_meters, maps)`; the 8 km result equals
  the shipped raw `9046484f…` (2,187,344 B) and gzip `4681b39f…` (17,349 B);
  `encode_donor_region_state` is its 8 km wrapper; the plan emits the gzip `region.state` entry
  (`Synthesized`). Non-8 km region sides: segments `side / 256`, highway `x = side / 4`,
  `first_y = -side / 2` extrapolated (documented; only 8 km anchored) with `128²` maps/zones.
- Tests: `tests/schema4_resample.rs` (4), `schema4_retail_parity.rs`, `schema4_state_tail.rs`,
  `schema4_synthesis.rs` updated; schema-4 total **64**, all green; i686 check + clippy clean.
- Open: non-8 km city state (unit/zone scaling vs per-class donor template), region EcoMap layer
  derivations from the 4096² field (ground/wind/water/forest), multi-city state instances, authored
  portals/units, ED/control/normal/routes, and the d3d9 mount wiring (T5b-3). Split candidates:
  `plan.rs` 604 and `state.rs` 649 lines.

### Schema 4 T5b-2d: EGB state tail writer, full-state byte-exact parity, city-state synthesis in the plan

- `schema4/synthesis/state_tail.rs` (new): `encode_highway_path_set` (OpenSCP `bootstrap.rs:58–115` —
  32 segments / 33 points at 8 km, `0x017A430A`, prev/next formula, point data, path record, groups;
  city tangents vs region `2 × segments`); `encode_zones` (`[4,4,3,0,0x79D35EC4,side]` + rows +
  donor stock tail); `gzip_state`/`gunzip_state` (deterministic gzip, header
  `1f8b08000000000000ff`, the `flate2` workspace dep added directly to `simoder-mods`).
- `schema4/synthesis/state_donor.rs` + `state_donor.bin` (31,379 B gzip asset, `include_bytes!`):
  city units 16,220 B with telemetry `0x484E6E46`, the 11 `GOLDEN_STARTERS` and 2 edge
  `0x22DD0345`; city/region zone stock tails 19,844 B each (they differ; both pinned).
- **Full-state byte-exact parity** vs the shipped EGB records: city raw 34,648,108 B SHA-256
  `3cc05999…` and gzip 62,231 B `05c1da5e…`; region raw 2,187,344 B `9046484f…` and gzip 17,349 B
  `4681b39f…` — all equal to the shipped `031BDB87` / `7439CB9C`; path-set SHAs `e28aa116…` /
  `00f98304…`, zone SHAs `b1a1fe23…` / `c88386b2…`. A synthetic deposit-mask state (coal/oil
  overrides) encodes deterministically, decodes back to the same maps, the donor tail stays
  unchanged and the gzip round-trips; layout/side errors fail closed.
- **Plan wiring:** `city.egb` absent → synthesized donor-shape v17 city state (eco side from
  `derive_secondary_sides(width_meters).0`, 512 at 8 km; stock maps via
  `city_state_maps(eco, empty)`; `encode_donor_city_state` → `gzip_state`; origin `Synthesized`,
  TGI `city_state()`, 62,231 B); an author-supplied `city.egb` stays an opaque pass-through.
- **Lead decision (to implement next):** the authored T3-class deposit mask (1024² at 8 km) is
  resampled to the eco-side state map (512) by the same deterministic **2×2 box `sum/4` truncation**
  as the F0 pyramid (repeat `class / eco` passes); until that lands, `city.deposits.*` still emit
  the mask PNG entries and the synthesized state uses the stock FULL deposit maps.
- Tests: `tests/schema4_state_tail.rs` (2), `tests/schema4_synthesis.rs` (6); schema-4 total **60**,
  all green; i686 check clean.
- Open: non-deposit layer derivations (ground/wind/water-depth/forest), region-state plan role,
  unit authoring for non-8 km sides, authored portals, donor asset → template loader,
  ED/control/normal/routes/multi-city.

### Schema 4 T5b-2c: EGB v17 state header + 33-layer map-table encoder (byte-exact)

- `schema4/synthesis/state.rs` (new): `StateHeader` (v17/18/20, `shipped_city`/`shipped_region`),
  `StateMap { id, side, values }`, `DepositLayerMasks`, `StateError`; `encode_state_prefix` /
  `encode_map_table` / `decode_state_prefix` (validates versions, counts, square maps, values
  `0..=65534` and the stored `u64` BE sum; returns the tail offset). The layout plan is in
  ignored investigation evidence: 52-byte v17 header (version 17, game `0x622B9CD7`, scripts
  `257365692`, addons 0, env `E11F2425`/`6BEC5DFF`, skills 1, ticks 0, next_uid `1063`/0, maps
  33, mv 4), per-map `id | count | u32 values | u64 BE sum` with 16-byte overhead, the layer
  order, and the tail (units 14/0 + `GOLDEN_STARTERS` + telemetry `0x484E6E46`, EcoPathSet v6
  `0x017A430A` with 32/33 segments for 8 km, zones `[4,4,3,0,0x79D35EC4,side]`).
- `city_state_maps(side, masks)`: 33 layers in `STATE_LAYER_ORDER`; deposit layers take the authored
  mask words (non-overridden deposits are FULL 65534); the stock baselines follow the OpenSCP
  `retail.rs` (`CC5539CC/CD=32372`, `CC7A0AE4/E5=32500`, `138EB1EF/F99E6CEA/28F896A4=65534`);
  deposit map ids `0xD779C976`/`0xD74AF22B`/`0x76D10FF2`/`0x0F92DC56`.
- Byte-exact anchors against the shipped states: reconstructing the flat city prefix gives header
  SHA-256 `f0eaed…` and map-table `b09bce…` (52 + 34,603,536 B); the region gives `251e73…` /
  `162090…` (52 + 2,163,216 B); `decode_state_prefix` round-trips the shipped city (`512²` × 33)
  and region (`128²` × 33) states.
- Tests: `tests/schema4_state.rs` (3) — header/table encoding, byte-exact reconstructions, decode
  round-trip; schema-4 total **57**, all green.
- Still placeholders: `city.egb` opaque pass-through, `city.deposits.*` plan wiring (until the tail
  writer lands), the state tail (units/EcoPathSet/portals/edge `0x22DD0345`/zones, gzip packaging),
  the non-deposit ground/wind/water-depth/forest layer derivations, multi-city state instances,
  ED/control/normal/routes.

### Schema 4 T5b-2 (continuation): region terrain rule, city F0, locale merge, F0 wiring, identity allocation

- **Region terrain rule (a):** the region `terrain.raster` is the fixed `4096²` L16 field
  (`REGION_TERRAIN_FIELD_PX = 4096` in `schema4/raster.rs`); the T3 class ladder stays for the
  *city* rasters only (validation, fixtures and docs updated).
- **ED (b):** donor-derived / open in v1 (documented; no ED entries emitted yet); an authored
  derivation needs the lane semantics and is a later slice.
- **Identity allocation (c):** `RetailTemplate::for_region` — template = the region name as
  authored; `slug = sanitize_slug(name)` (lowercase, non-alphanumeric runs → `_`, trimmed, empty →
  `region`); `region_numeric_id = fnv1a_32(slug)` decimal; `region_identities(&[&str])` checks
  slug / numeric-id / catalog-group collisions and returns a typed `RegionIdentityError`; the
  shipped anchors keep the explicit `RetailTemplate::new("OpenSCPHalfCoast", "openscp_halfcoast",
  "1840525230")`.
- **City F0:** anchor `03E421F0:E11F2425:8238C400`; the shipped 20-byte header is
  `[0, 1024, 1024, 7, 2097152]` + the L16 LE body (flat-5696 digest `a54ce7…`);
  `city_f0_header`/`city_f0_payload` validate the T3 class and word range; the plan decodes
  `height.raster` (T3 class) into the city F0 payload; single-city uses the donor `8238C400`,
  multi-city keeps the documented placeholder.
- **Locale:** the shipped 194-byte table payload is reproduced byte-for-byte by
  `serialize_locale_table`; `merge_locale_layers` precedence Mod < Region < City (cities by name),
  overrides and sorted keys; flat TOML locale files (`parse_locale_file`); the plan emits one
  `locale.<tag>` entry; more than one locale tag is a typed `LocaleSet` error (v1: one table per
  template). The per-city `cities/<c>/locale/` layer is a documented T5b-2 extension beyond the
  ADR layout.
- **F0 wiring:** `region.terrain.<INSTANCE>` 341 tile entries (type `03E421F0`, region group,
  instances from `SHARED_TILE_GRID`); the plan fixture is 353 entries (341 + 12), unique TGIs, DBPF
  round-trip, manifest 353; absent terrain yields the derived artifact only; `decode_l16_png`
  moved to `raster.rs` (`MAX_RASTER_DECODE_BYTES = 64 MiB`, `MAX_MASK_DECODE_BYTES` alias).
- Tests: `tests/schema4_locale.rs` (3), `schema4_tiles.rs` (6), `schema4_retail_parity.rs` (3),
  `schema4_synthesis.rs`, `schema4_region_rasters.rs` updated; schema-4 total **54**, all green.
- Open for the next slices: the EGB v17 writer + inner deposits/EcoPathSet/units/portals/edge
  markers, the ED lanes, city control/normal, the routes 12-zero entry, multi-city F0/state
  instances, multi-locale packaging.

### Schema 4 T5b-2: native-encoding plan + pinned F0 tile-pyramid encoder

- `schema4/synthesis/tiles.rs` (new): `f0_pyramid(&[u16])` encodes a 4096 × 4096 u16 region height
  field into the retail 341-tile F0 pyramid (`0x03E421F0` in the region group): a 20-byte header
  `[0, 256, 256, 7, 131072]` BE + 256² u16 LE per tile, 2×2 `sum / 4` truncation downsampling
  across the 5 levels, mip0 tile instances from `SHARED_TILE_GRID` and coarse level `l` instances
  `^ (4 - l)`; `TileError` for length/word range `0..=65534`. Parity anchors from the shipped
  `superflat.package`: the 341 F0 instance set digest `94168a…` equals the shipped set, a flat-`5696`
  field reproduces every shipped F0 tile byte-for-byte (digest `2ccdf5…`), the ED set digest
  `c75abf…` is recorded.
- The encoding plan is in ignored investigation evidence (anchors + open questions): EGB v17
  city 34,648,108 B (33×512²×4 + tables) / region 2,187,344 B (33×128²×4); inner deposit maps
  (`0xD779C976`/`0xD74AF22B`/`0x76D10FF2`/`0x0F92DC56`); EcoPathSet v6; `GOLDEN_STARTERS` 11 units
  incl. `0x4109A3CD`/`0xA70FD2CA`; telemetry `0x484E6E46`; portals/edge `0x22DD0345`; ED 128² u32
  lanes; locale table; city F0; routes 12 zero bytes; multi-city instance formula; slug/region-id
  allocation.
- Lead decisions for the tile wiring (implemented in the T5b-2 continuation): the **region
  `terrain.raster` is the fixed 4096² L16 field** (the retail region F0 pyramid; the T3 class ladder
  remains for the *city* rasters); the **ED family is donor-derived in v1** (the retail/OpenSCP
  anchors; an authored ED derivation needs the lane semantics and is a later slice); the
  **slug = the deterministic sanitized lowercase name** (template = the region name), the
  **region numeric id = a stable FNV-1a 32-bit over the slug** (collision-checked).
- Tests: `tests/schema4_tiles.rs` (4) — pyramid encoding, instance-set digest parity, flat-5696
  byte-for-byte parity, error paths; schema-4 total 48, all green.
- Still placeholders: `region.terrain` wiring to the F0 tiles, ED family, city F0/state, deposits,
  locale merge, routes, control/normal, icons, multi-city instances.

### Schema 4 T5b-1: retail TGI parity from the shipped region package

- `schema4/synthesis/retail.rs` (new): the retail identity table pinned from the shipped
  `superflat.package` (713 entries, DBPF v3; parsed into ignored investigation evidence)
  and the OpenSCP authoring code (`Simoder-OpenSCP/.../region_authoring/retail.rs`), each formula
  citing its anchor: `region.declaration` → `0A98EAF0:77FA899E:4529F96F`, `terrain.height` (city
  F0) → `03E421F0:E11F2425:8238C400`, `city.egb` (city state) → `08068AED:77FA899E:031BDB87`,
  region state → `08068AED:77FA899E:7439CB9C`, `ui.isometricMap`/`loadingBackdrop`/`browseSellSheet`/
  `thumb` → `2F7D0004:0:fnv1(<template>_… )`, merged locale table → `0A98EAF0:02FABF01:fnv1(template)`,
  template binding → `00B1B104:95F4AEF0:fnv1(slug_template_binding)`, city list → `00B1B104:…:2B9C480C`,
  city environment prop → `00B1B104:…:494F8678`, routes → `08068AEE:77FA899E:F9B19BD3` (12 zero bytes;
  the real EcoPathSet v6 lives inside the city state).
- `RetailTemplate::{template, slug, region_numeric_id}`: the shipped template (`OpenSCPHalfCoast`),
  slug (`openscp_halfcoast`) and region id (`1840525230`) are OpenSCP-authored values; the schema-4
  policy (`for_region`) derives all three from the region name (ADR-0004 "Region/template identity
  is the region name"). City-scoped donor instances apply only to a single-city region; a
  multi-city region falls back to the placeholder until T5b-2's per-city instance formula.
- `synthesis/plan.rs` uses the retail identity where pinned and keeps the Simoder-owned
  `SMRW`/`SMOD` placeholder for the unpinned roles (deposit masks, locale/control/terrain raster
  payloads, region SVT/F0/ED tile families, icons, per-city instances) — those native encodings are
  T5b-2. UI registries `67771F5C:40464200` are retail-override JS (framework-owned, not per-region).
- Tests: `tests/schema4_retail_parity.rs` (2) reproduce every shipped anchor TGI/group; the
  synthesis test expectations updated to the retail identities; schema-4 total 44, all green.

### Schema 4 T5 (first slice): in-memory DBPF synthesis + derived-cache contract

- New pure `simoder_mods::schema4::synthesis` + `schema4::cache`: `plan_region` → deterministic entry
  plan; `synthesize_region` → in-memory DBPF v3 bytes + digest/size + `CacheKey` + `DerivedManifest`
  (no disk writes, no `.package` read). Fixed `(role, city)` order: `region.declaration` /
  `city.declaration` (canonical JSON incl. `claimAmounts`), `terrain.height` (required
  `height.raster`), `terrain.control` (supplied or derived artifact), `region.terrain`,
  `terrain.normal` (always derived — no v1 authored filename), `city.deposits.<kind>` (present
  masks + dictionary `native_instance`), `ui.<slot>` / `region.icon` / `city.icon`, `locale.*`,
  `city.egb` pass-through.
- Entry identities use the Simoder-owned `SMRW`/`SMOD` namespace (`RAW_ASSET_TYPE_ID`/
  `MOD_ASSET_GROUP_ID`) + a SHA-256 instance over role/city/native id — no guessed retail TGIs.
  The package is written through the existing `simoder_formats::build_resource_overlay`
  (`dbpf 0.12 write_uncompressed_overlay`) with fixed header/index fields (zeroed timestamps,
  package-info omitted); a test reads the bytes back through `MemoryPackage` and compares every
  payload. No `Cargo.toml` change, no new deps.
- Derived cache: `source_tree_digest` (sorted path + size + content SHA-256), `CacheKey` = source +
  `RASTER_POLICY_VERSION` + `RESOURCE_DICTIONARY_VERSION` + `SYNTHESIZER_REVISION`,
  `derived_cache_directory` = `mods/cache/regions/<mod-id>/<source-digest>/` (path-safety validated,
  nothing written), `DerivedManifest` (deterministic JSON, digest, `record_derived_digest`),
  `compare_derived_artifacts` / `compare_supplied_with_derived` (a mismatch is reported, never
  silently preferred).
- Tests: `tests/schema4_synthesis.rs` (5) — entry plan, in-memory round-trip, determinism, cache
  key stability/change, derived/supplied mismatch; schema-4 total 42 (8 allocation + 5 deposits + 9
  format + 8 rasters + 7 rules + 5 synthesis), all green.
- Follow-up T5b: the retail TGI table/parity (the shipped 713-entry package), native state-map/SVT
  and derived-map encodings, derived digest, and the d3d9 mount wiring.

### Schema 4 T4: deposit masks validation and per-city claim amounts

- New pure `simoder_mods::schema4::deposits` module (single owner of the deposit-mask handler; T3's
  supplied-raster validation no longer touches `masks/`): `masks/<deposit>.raster` inherits the T3
  raster contract (declared class extents, 16-bit greyscale single-channel PNG, no rescaling,
  `0..=65534`), bounded full decode (`MAX_MASK_DECODE_BYTES = 64 MiB`; max supported class 4096² =
  32 MiB), word-range and role/declaration checks. Rules: `unknown-role` (mask stem is not a
  `city.deposits.*` dictionary role — names role + dictionary v1), new
  `deposit-mask-undeclared` (mask role not listed in `city.toml` `deposits`), inherited
  `raster-extent-mismatch`/`raster-format`/`raster-word-range`. Absent masks are allowed; a
  declared role without a mask contributes no layer.
- `DepositAmounts { kind, role, native_instance, cells, total, nonzero, min, max }` with `mean()`,
  `coverage_percent()`, `has_amount()`, `rating_input()`, and `CityDeposits` aggregates
  (`layer(kind)`, `total()`, `nonzero()`, `cells()`, `coverage_percent()`, `rating_inputs()`,
  `claim_amounts()` — non-zero layers only; native ids come only from the T1 dictionary).
  `CitySource::deposit_amounts` is wired from `validate_city`.
- Claim-city 0..=5 input contract documented: the raw `RatingInput` tuple; no-mask/zero-total →
  no claim amount, rating 0; the retail formula is not reverse-engineered and retail extraction is
  unchanged.
- Tests: `tests/schema4_deposits.rs` (5) — valid masks, undeclared mask, unknown role, extent
  mismatch, word range, sums/coverage/rating input; 16-bit big-endian samples confirmed by a
  synthetic round-trip; schema-4 total 37 (8 allocation + 5 deposits + 9 format + 8 rasters + 7
  rules), all green.

### Schema 4 T2: Simoder-owned slot/env/uid allocation and conflict reports

- New pure `simoder_mods::schema4::allocation` module: a Schema 4 mod declares names and geometry
  only; Simoder allocates deterministically — region-list slot from `15` (retail `0..=14` reserved;
  the `region_slots.toon` sidecar remains the slot owner, `AllocationState::region_slots` carries
  the existing map, pinned slots are kept), per-city environment and city uid from the Simoder
  namespaces (`0x534D_0000` base, `0` reserved), city box slot per region from `1042` (retail
  `1026..=1041` reserved). Order: activation order, then manifest id, then region name; cities by
  name; allocations are per region (a multi-region mod gets independent allocations, box counters
  restart per region, region slots/envs/uids are globally unique) and stale state values stay
  occupied and are skipped.
- Typed first-wins conflicts (`ConflictKind` ids `region-name`, `retail-name`, `retail-slot`,
  `region-slot`, `box-slot`, `environment`, `city-uid`) with winner/loser names and ids plus both
  resolutions; duplicate conflicts are reported only among the current requests (non-requested
  state entries reserve values); `RegionFrameworkReport::log_line()` =
  `region-framework regions=<n> slots=<n> conflicts=<n>`. `apply()` preserves stale sidecar entries.
- The retail catalogue (`RETAIL_REGION_NAMES` + retail slot reservations) moved to the canonical
  owner `schema4/allocation/retail.rs`; the parser/validator call the same retail-name check.
- Tests: `tests/schema4_allocation.rs` (8) — deterministic allocation, two/multi-region
  independence, collisions, stability; schema-4 total 32 (8 allocation + 9 format + 8 rasters + 7
  rules), all green. Follow-ups: loader integration (T5/T6), conflict UX in the Mods list.

### City-load diagnostics: release `SendRegionLoadResult`/`EndRegionLoad` seam

- `RegionSeam::SendRegionLoadResult` (RVA `0x00231F80`) and `RegionSeam::EndRegionLoad` (RVA
  `0x00232C90`) added as procedure entries; `PATCHED_SEAMS` is now 41 (catalogue 48; ten detours,
  nineteen stubs, eleven `imm32`, one IAT). The shipped build installs the two entry detours and
  forwards to the pinned trampolines; the probe build keeps its caller-capture
  `REGION_LOAD_RESULT`/`REGION_END_LOAD` observers and counts the two sites toward its batch;
  probe RVA/prefix constants now derive from the catalogue entries (single source).
- `load_diagnostics::emit_load_result_line` + a bounded 16-entry `(load epoch, region, result)`
  ledger emits one `region-load stage=load-result outcome=ok|add-failed|failed result=…
  message_id=10013|100142|10014 code=none|102 ids=region=…` line per load/result (`0` Info,
  others Warning; the EndRegionLoad forward of the same result is deduped; accepted state-header
  loads stay silent). City id stays on the save-scan WARN. The DX/HRESULT attribution is a separate
  slice (needs a `Present`/`Reset` or resource-create anchor).
- Pinned seam totals updated across `hooks/tests`, `hooks/spec`, `d3dx_compile`, `region_engine`
  (resolved 48, `PATCHED_SEAMS` 41, detour split 10/19/11/1), `region_paths_veto` and
  `rt_dump_off_by_default`.

### City-load diagnostics: specific reason instead of generic 102

- `region_engine::load_diagnostics` maps the retail `SendRegionLoadResult` result codes to the
  front-end messages (`0 -> 10013`, `3 -> 100142`, any other -> generic `10014` with
  `SC_CITY_LOAD_FAILED_ERROR 102`) and maps the concrete `102` causes to stable `reason=` tokens,
  stages, telemetry/message ids and fixing hints (`unknown-state-environment`,
  `unknown-save-environment`, `no-environment-source`, `saved-declared-environment-mismatch`,
  `state-read-rejected`).
- The save-environment scan now emits a bounded startup `WARN` when a save's environment is not in
  the registered list: `region-load stage=save-scan outcome=warn code=102
  reason=unknown-save-environment env=0x… registered=0x…,0x… ids=region=… city=… detail="…"` (one per
  `(region, city, environment)`); the shipped `cEcoGame::InitGame` state-header adopter emits the
  release-path `region-load stage=state-header outcome=reject …` line for an unknown or absent state
  environment. Accepted loads and deliberate retail replays stay silent.
- `RegionEnvironmentRegistry::registered_environment_ids()` exposes the registered profile and
  region-alias environment ids. `region_engine::load_diagnostics` is public so the MCP diagnostics
  surface can quote the same code map; no MCP/DevTools or UI text change is in this slice.
- Tests cover the result/message/102 map, every failure reason, unknown versus absent save
  environments, bounded registered-list formatting, the per-city WARN ledger, the release-path
  state-header line, and the alias-aware registered list. The `SendRegionLoadResult`/`EndRegionLoad`
  release seam still needs the two `RegionSeam` catalogue entries (follow-up; probe-only for now).

### Schema 4 T3: raster contract — class ladder, exact-extent L16 validation, derived maps

- The class ladder: the policy stays the owner of the derived side (`height = side/8`); the
  declared RDF class is the **smallest ADR class ≥ the derived side** (`authored_raster_class_for_profile`):
  2/4/8 km → `1024`, 16 km → `2048`, 32 km → `4096` (`8192` reserved for a future 64 km). A
  mismatch is the stable `raster-class-mismatch` rule naming the declared/required class, the city
  side, the derived side and policy v1; `[rasters]` role→side must carry the same class and policy
  family (unknown role → `unknown-role`, wrong side → `bad-raster-class`).
- `schema4/raster.rs`: exact-extent validation of supplied rasters (`validate_raster_file`,
  `validate_raster_words`, `RasterFileInfo`, `MAX_RASTER_FILE_BYTES = 136 MiB`,
  `MAX_RASTER_WORD = 65534`) — lossless single-channel 16-bit PNG greyscale read via the bounded
  `png` header/size path (no new dependencies/FFI); rules `raster-format`,
  `raster-extent-mismatch` (names file, declared class and observed extents — never rescaled) and
  `raster-word-range` (65535 rejected). Auto-checked present files: `regions/<r>/terrain.raster`,
  city `height.raster`, optional `control.raster`, `masks/*.raster`; absent files are allowed
  (control/normal derived, masks optional).
- Derived-map contract in the module Rustdoc: a pure, versioned function, fixed row-major order,
  integer/fixed-point arithmetic, border rule, `0..=65534` range, cache-key revision and budgets
  (working note ignored investigation evidence).
- Tests: `tests/schema4_region_rasters.rs` (8) — synthetic PNG fixtures, class ladder, extents,
  word range; schema-4 total 24 tests (9 format + 8 rasters + 7 rules), all green.

### Schema 4 T1: editable region-mod declaration parser, strict types and resource dictionary

- New `simoder_mods::schema4` module: `load_region_mod()` parses the schema-4 editable source tree
  (`mod.toml` `schemaVersion = 4`, `contract = "simoder.region"`, `[[regions]]`,
  `regions/<name>/region.toml`, `cities/<city>/city.toml`) into validated
  `RegionModManifest` / `RegionSource` / `CitySource` / `DepositLayer` types with strict DTOs
  (`deny_unknown_fields`); deterministic `regions/*/region.toml` discovery in lexical order;
  per-region independent validation (`RegionOutcome::Valid` / `Rejected` with rule id + location);
  multi-region and per-axis `widthMeters × heightMeters` extents from v1.
- Loader-owned resource-role dictionary v1 (11 ADR-0004 roles: `terrain.height` / `terrain.water` /
  `terrain.pollution`, `city.deposits.{coal,ore,oil,water}` with their native identities,
  `ui.{thumb,isometricMap,loadingBackdrop,browseSellSheet}`) — zero hex in mods; an unknown role
  names the role and the dictionary version. The dictionary is public so the DevTools converter can
  reuse the single owner.
- Stable `RuleId` set: `unknown-field`, `unknown-role`, `bad-raster-class`, `disallowed-container`
  (`.package` / `.scmod` / DBPF magic anywhere in the mod), `retail-name-collision`, `legacy-schema`
  (the schema-2 `region.toon` layout is rejected with a migration message, no fallback and no
  schema-2/3 accept path), `role-kind-mismatch`, `invalid-extent`, `invalid-manifest`,
  `region-layout`, `duplicate-name`, `duplicate-role`, `unsafe-path`, `io`.
- Tests: `crates/simoder-mods/tests/schema4_region_format.rs` (9) and
  `schema4_region_rules.rs` (7) cover a positive and a negative case per rule; the existing
  schema-2/3 modules are unchanged.
- Follow-ups: runtime DBPF synthesis (T5), loader integration, T3 raster contract cross-check
  (: the declared raster class vs the policy-derived side), T4 deposits, the migrator
  , opaque-blob size bound and the DevTools schema-4 converter.

### `rt-dump`: refused sampled textures no longer consume the distinct budget

- The `SetTexture` sampling phase checked the 32-distinct-texture cap before the static
  band/format/pool selection and pushed every refused texture (below `textureMinSide`, unsupported
  format, unreadable pool) as a counted entry. At `textureMinSide: 1024` the first 32 distinct
  sampled textures were therefore small 256² UI textures, the cap filled, and the 2048² control map,
  the height/normal maps and the 8192² `regionCityRoads` mask were never sampled (the earlier probe
  captured only the render-target phases). A statically refused texture is now remembered so the
  same pointer is not re-evaluated every frame, but it is refused before the cap check and only
  accepted textures spend one of the 32 slots; the 33rd accepted texture still fails with the
  `TextureBudget` refusal. Test `refused_sampled_textures_do_not_consume_the_distinct_budget`.
- Render-target texture readback in the sampling phase now uses `GetSurfaceLevel(0)` +
  `GetRenderTargetData` into a system-memory surface of the source format (a multisampled target is
  resolved with `StretchRect` first) instead of `StretchRect` into an `A8R8G8B8` surface, which
  failed at runtime for every sampled render-target texture; the record keeps the source format and
  only `A8R8G8B8`/`X8R8G8B8` are decoded. Live probe at 8 km: the composed control map is captured
  as `settex-2048x2048-a8r8g8b8-014.png` (digest `8889e5c8…`, identical to the render-target dump),
  plus the 2048² region road/height mask (RG = world height, B = road mask, full 8 km layout) and the
  4096×2048 sprite atlas. `D3DFMT_R32F` render-target textures still fail at the sysmem staging
  creation (no offscreen-plain R32F surface), so the height/normal maps stay unreadable by this
  diagnostic.

### Region-paths road-mask producer UV

- `patch_surface_renderscript` now rewrites the `regionCityPaths` node (`0x5825_640C`) world→UV
  command pair (`1/2048` + `0.5`) to `1/side` on custom profiles: the block is derived from the
  payload (unique `regionCityPaths` record bounded by the next `RenderGlobalShadows` record),
  exactly one retail `1/2048`+`0.5` pair must fall inside it, and only the four `1/2048` bytes are
  replaced (4 km → `1/4096`, 8 km → `1/8192`, 16 km → `1/16384`, 32 km → `1/32768`; length
  preserved; vanilla mount never reaches it; missing/duplicated/out-of-block pair fails closed).
  The rewrite covers the eight compiled graphs (`0x40212005`/`0x40212015`, q0–q3) and mounts
  cleanly at 8 km (`REGION_UV mounted …`); it is dormant while the `pathsTopDown` program node is
  vetoed for custom cities (`REGION_PATHS skipped program=pathsTopDown … source=graph-veto`). The
  consumer family label stays `region-paths:unavailable reason=no-shader-def-anchor` — the only
  pinned consumer (`regionDecalSetupSHParams`, `s0 = regionCityRoads`) is already on `1/side`
  through `c218.x` and `RegionDecalTransformScale`. Three stale retail-gated graph/mount test
  assertions (32 km physics-stride check, `variant=` mount line, r7 `f0_side` argument) were
  corrected so the retail test runs pass again.

### Terrain fill stays out of the road at bridge↔ramp junctions (neutral copy-shader weight)

- The custom-city `copyControlMapToHeightMap` replacement (port of the OpenSCP 4-tap `float32`
  body, `surface_shader_cache.rs`) neutralises its road-corridor weight `1 + 7 * B` (`def c2.z`
  `7.0` → `0.0`): the ×8 dominance of road/fill texels (`B = 1`) inside the bilinear pulled the
  fill's height onto the road edge and raised a terrain strip above the ramp at a bridge↔ramp
  junction. With the neutral `1 + 0 * B` bilinear the fill stays beside/below the road (A/B on the
  East Shore 8 km ramp: `ab-neutral-weight-8km-ramp.png` vs `ab-weight-7x-8km-ramp-before.png` in
  ignored investigation evidence). The 4-tap `float32` RG decode and the `s14` `D3DTEXF_POINT`
  stay, so the `R`/`G` wrap spikes are still removed; the retail Vanilla copy has no road weight,
  so the neutral bilinear matches Vanilla's cut/fill behaviour.

### Control-map density = the retail Vanilla 2 m/px (4096 @ 8 km)

- The retail Vanilla control map is `1024 px` over `2048 m` = **2 m/px** (the OpenSCP retail
  `WIDTHS` table `controlMapRT = 1024` and the anchor). The round-7 "256 px / 8 m/px"
  reading was the mod's own Vanilla-only seam, not the retail, so the earlier 8 m/px default is
  corrected: `DEFAULT_CONTROL_MAP_METERS_PER_PIXEL` **2** and
  `ActiveRegionScalars::vanilla().control_map_rt_side` = `2048 / 2` = **1024**. The
  `ControlMapRtSide` seam now sizes the `8 km` engine control map to **4096²** (`2 m/px`, RGBA8
  64 MiB per target; the layer estimate `682.3 MiB` quality), the Vanilla-only session to
  the retail `1024²`, and the RenderScript graph records (`layer_resolutions().control_rt_side`
  = `side/2` = `4096` at `8 km`) agree with the seam — the installed `region.toon controlRtSide
  2048` is only a floor. `renderer.controlMapMetersPerPixel` remains the global override
  (`4`/`8` coarsen, `1` refines, every city incl. Vanilla); `layerVariant` chooses the per-city
  preset. The near height/normal maps stay the retail `8 m/px` (`256²` at `2 km`, `1024²` at
  `8 km`).
- The sampled `2048²` region height/road mask is the `regionCityTopDownTexture` composition, not the
  `8192²` `regionCityRoads` record; the mask's `4 m/px` size remains a VRAM item.

### Near terrain height/normal RT density for custom cities: Vanilla 8 m/px

- **Measured Vanilla baseline** (rt-dump of the Vanilla city *Riverbend*, `2048 m`, region 30 /
  city 38 / uid 1030: ignored investigation evidence): the height/normal targets bind
  `256²` R32F — **8 m/px** (the retail `cTerrainHeightMap::Init` replay); the scene HDR is
  `1024×768`, the sprite atlas `4096×2048`, the LUTs `128²`. The project target for the enlarged
  map is that same Vanilla resolution; the control-map density is the
  retail `2 m/px` (`1024 px` over `2048 m`, see the entry above — the round-7 `256²` control
  reading was the mod's own Vanilla-only seam).
- `CityDimensionProfile::height_rt_side()` is the **Vanilla `8 m/px`** density (`side_meters / 8`:
  4 km → 512, 8 km → 1024, 16 km → 2048, 32 km → 4096), equal to `f0_side`, and is the `H6`/`H7`
  `cTerrainHeightMap::Init` height/normal RTT side; retail `2 km` replay stays `256²`; the
  `f0_side` / `f0_shift` F0 lane and the r7 `regionStampHeightFromControlPS` target keep the same
  density; one `REGION_HEIGHT_RT height_normal_side=… side=… meters_per_px=… f0_side=…` line per
  side change.
- An intermediate `4 m/px` setting (`2048²` at `8 km`) was tried and reverted: its live A/B at the
  bridge→ramp fill mound left the mound unchanged (the road-mask fill `roadMaskBridgeSetup` —
  `RG = road height − 0.1`, `B = 1`, copy `deck − 0.6` — is the cause, not the height-mesh
  sampling; ignored investigation evidence); it sharpened normals/steep-slope material
  with no far-LOD seams, so a denser near height map remains a quality option, not the
  default.

### MCP sandbox-class admission

- `automation.sandboxClass: true` (with `automation.sandbox: true` and no identifiers) admits any
  game-side Sandbox city: the router still validates the concrete target against native region data
  (`region.sandbox`, claimed box, unique target, `uid == latest`), the commit re-check compares the
  effective scope, and `save-city`/`return-to-menu`/`close-game`/`select-tool` operate on the
  validated active city. Explicit `regionId`/`cityId`/`cityUid` keep the previous exact-city
  behaviour byte-for-byte (ids win over the class), `sandboxClass` without `sandbox: true` fails the
  load, partial identifiers always fail, and `SIMODER_AUTOMATION_SANDBOX` stays exact-city. The
  scope probe now distinguishes `class(config)` from `configured(config)`.
- Live check: an MCP `simcity_load_city` for the Vanilla Sandbox city (*Riverbend*, region 30 /
  city 38 / uid 1030) loaded through the UI Play transition with `REGION_DECAL extents side=2048`
  and `city-scope custom=false … reason=environment-unregistered` (all region gates replayed
  retail, no custom constants leaked), the class `save-before-exit` returned to the menu, and
  switching back to the custom East Shore city restored `REGION_DECAL extents side=8192
  half=4096 …`, `city-scope custom=true`, and `terrain:18,ground-decal:9`.
- The DevTools-MCP follow-up is a `cityUid` completion for class-mode loads (the MCP host already
  accepts any claimed Sandbox city); deriving `session.mutate` from `automation` remains the
  separate single-source decision.

### Region-decal / understructure extent retarget at custom city sizes

- **Symptom**: the beige understructure / "nasyp" layer (the region-decal pass, `cRegionDecals`) was
  still built and projected with the retail `±1024 m / 2048 m` box at `8 km`: `cRegionDecals`
  reads its own extent family, not the shared control extent cell `0x00D23738` — the ±half clip
  cells `0x00D229EC`/`0x00D037FC`, a separate `.rdata` `2048.0f` (`0x00D2B5BC`) for the box z and a
  shared `1/1024` normaliser (`0x00D2A4B0`). The region-decal VS has no `1/2048` literal (its
  world→UV comes from the CPU-uploaded `regionDecalInfo` matrices), and the existing
  `ground-decal:9`/`c254` retarget covers only the nine compiled lot/bridge ground revisions — so
  the layer spanned only the central 2 km box and mis-projected against the 8 km world.
- **Change**: six new `RegionSeam` imm32 redirects installed after `resolve_retail`, driven by
  process-owned `ActiveRegionScalars` words (retail values on Vanilla, menu and RegionView):
  `RegionDecalBoxDepth` (`0x0044_3401`, z max `side_meters`), `RegionDecalBoxMin`
  (`0x0044_340C`, `negative_half_extent`), `RegionDecalBoxMax` (`0x0044_3414`, `half_extent`),
  `RegionDecalTransformOffset` (`0x0044_379A`, `half_extent`), `RegionDecalTransformMatrixOffset`
  (`0x0044_38FB`, `half_extent`) and `RegionDecalTransformScale` (`0x0044_38DB`,
  `inv_half_extent = 2/side`, matching the region-decal PS `c218.x = 2/side`). The new scalars
  `negative_half_extent_bits`/`inv_half_extent_bits` are published in `apply(profile)` and cleared
  with the city scope (`-1024 / 1/1024 / 1024 / 2048 / 2048` at retail; `-4096 / 1/4096 / 4096 /
  8192 / 8192` at 8 km). No retail data cell is written (`0x00D2A4B0` is shared with
  `0x003E_EDF3`; `0x00D2B5BC` and `0x00D23738` stay untouched). One bounded
  `REGION_DECAL extents side=<m> half=<h> z=<2h> inv_half=<f>` line is emitted per side change.
  Bootstrap batch grows 33 → 39 patches (8 detours + 19 stubs + 11 imm32 redirects + 1 IAT slot)
  and the catalogue 40 → 46 seams; the pre-existing seam-count drift in the tests and docs is
  reconciled in the same change.
- **Tests**: the six seams pin the exact live-image windows and `imm32_offset() == 4`, redirect
  only their operand, target the mapped process-owned word (never a retail cell), keep the vanilla
  words bit-equal to retail, and publish the 4 km / 8 km / clear scalar values;
  `region_decal_extent_seams_redirect_only_their_operands` plus the scalar and seam-count tests
  pass (`cargo test -p simoder-d3d9 --offline --lib` → 413 passed, 2 ignored; `--test region_engine`
  → 50 passed). Any residual sampled-mask scale mismatch belongs to the separate fail-closed
  `region-paths` lane.

### MCP `load-city` follows the UI Play transition (camera fly-in and save-restored UI state)

- **Symptom**: `simcity_load_city` loaded the city, but the camera stayed at the far default view
  with `UI view phase -> 'ingame.hud' (recovered=true)` and no loading screen; the same load
  initiated through the game UI animated the camera from a high approach to the city view
  (`distance` 4317 → 2632) and restored the save's UI/data state (e.g. the road data-layer glow).
- **Change**: the `load-city` game-operation router handler now mirrors
  `cMyGamesController.PlayClaimedBox` after the unchanged admission checks
  (`requireSinglePlayerMenu` / `verifySandboxCity` / `verifyUniqueLoadTarget`): it enters the
  native `LOADING` scene (`cLauncher3D.ShowLoadingScreen()`, fallback
  `GotoSceneState(mSceneStates.LOADING)`), waits the UI's `kLoadPause` (500 ms), then posts
  `loadGame/<id>` through `scrui.PostGameCommand(scrui.BuildCommand([...]))`. When the launcher or
  scrui bindings are unavailable it falls back to the previous `client.PostGameCommand` call.
  The admission contract is unchanged.
- **Evidence**: logs show the UI sequence `ingame.options` → `instance-gate-adoption` →
  `startLoadingScreen` + `loadGame/24` → `UI view phase -> 'loading'` → `ingame.hud
  (recovered=false)` → `UnlockCamera`, and the camera samples 4317 → 2632; the bare MCP command
  emitted only `city-scope source=load-dispatch` + `ingame.hud (recovered=true)`.

### Mod state persistence merges writes and reports startup shrink

- `state.toon` writes merge the on-disk enabled list with the in-memory activation order and
  remove only the IDs named by the operation (`ModManager::enable`/`disable`, a confirmed removed
  folder), so toggling one mod or a transient restore failure can never drop other enabled or
  hand-added entries. Startup keeps unavailable/failed persisted IDs in `state.toon` and emits one
  `WARN` naming the entries not restored; an unreadable `state.toon` is left untouched. Each write
  logs `state.toon saved by ModManager::<op> (<N> entries)`. Rollback after a registry publish
  failure restores the exact pre-write list.
- Tests cover toggle merge + log lines, manual-entry restart, startup shrink warning and the
  unreadable-state case (`crates/simoder-mods/tests/state_persistence.rs`); `docs/mod-lifecycle.md`
  documents the contract.

### Native MCP grant table accepted by the strict config schema

- `config.toon` now carries a strict `mcp` table (`allowGameActions` / `allow_game_actions`,
  `deny_unknown_fields`) in `LoaderConfig`, so the loader no longer reports the native MCP module's
  own grant declaration as an unknown key nor drops it from the parsed document. `automation`
  remains the single source for the city scope the native host may mutate; winning `session.mutate`
  from `automation` and retiring `mcp.allowGameActions` is the `Simoder-DevTools-MCP` follow-up
  documented in `docs/architecture/mcp-devtool.md`. Seeded configs omit the table while it is at
  its default.

### Console mute: no idle mute work and no logger busy-spin without a console sink

- With an empty `developerConsole.mute` list, `drain_batch_inner` now skips every per-record mute
  check and the `muteInFile` filter (the `ConsoleMuteSink::is_active()` fast path was dead), so an
  absent mute list keeps the unmuted cost profile exactly. `win32_console::drain_once` only treats
  a due `console-mute` summary as drained work when a console sink exists; previously a
  configured rule list with no console (disabled console, `CONOUT$` failure) left the summary
  un-consumed and the logger worker spun without parking.

### Renderer `controlMapMetersPerPixel` and the engine control-map render-target side

- **Symptom**: the ground/AO layer is 4× coarser than Vanilla on the 8 km city. The live draw
  capture shows the terrain AO PS (`applyTerrainAOToWorld` s0) and the terrain PS (`terrainPS` s2)
  sampling a `512×512` control map: `16 m/px` over `8192 m`, while Vanilla is `512 px` over
  `2048 m` = `4 m/px`. A stack probe on the RT-manager transition pinned the sampled texture to the
  render-graph `controlMapRT` record (tag `0x092C_FE28`) registered by the render-target-manager
  loop `0x0048_B7D0` at the retail `512×512` size; the graph's rewritten RT records
  (`controlMapRT` → `4096`) never reached that creation because the in-memory surface overlay
  mounts after the launcher graph has already built its runtime RT set.
- **Change**: a new global renderer setting, `renderer.controlMapMetersPerPixel`
  (`1 | 2 | 4 | 8`, default `4` = Vanilla; validated in `RendererConfig::resolve`, applied with
  every preset and to every city, Vanilla included). `ResolvedRendererConfig::control_map_side`
  computes `side_meters / m/px` (clamped to `8192`); the registry publishes
  `max(2048 m, largest declared custom side) / m/px` into
  `ActiveRegionScalars::control_map_rt_side` (`512` for a Vanilla-only session at the default,
  `2048` at `8 km`, `4096` at `2 m/px`). A new tag-matched mid-function seam
  (`RegionSeam::ControlMapRtSide`, RVA `0x0008_B8CC`, `0x1e` stolen bytes, patch) compares the
  RT record tag with `0x092C_FE28` (`controlMapRT`) and replaces the resolved `w`/`h` with the
  scalar; the remaining RT records and every other context replay the retail bytes, and the
  manager's reuse check re-creates the RT when the side changed. The seam is not city-gated (the
  setting is global); Vanilla's content extent/UV stay retail (`2048 m` at `4 m/px` → `512²` in a
  Vanilla-only session).
- **Control↔region round-trip and control-map depth (`controlMapRT2`, `controlMap4Cpu`,
  `controlMapDepth`)**: the control-map generation script does not keep the live map alone — a
  `region↔control` pair stores the control map into two retail `512 px` sibling records
  (`controlMapRT2` tag `0x99D4_18CA`, `controlMap4Cpu` tag `0x1E53_E618`) and loads it back, and
  the road / lot-base layer draws are depth-tested against `controlMapDepth` (tag `0x7EED_4E85`,
  retail `512 px`). With only `controlMapRT` resized, the round-trip resolved the whole control
  content to `16 m/px` on the `8 km` city (the road cut/fill and the lot-base/control corridor
  stayed at the retail width while the sampled texture got finer), and the depth surface was
  smaller than the `2048 px` control-map viewport so the fresh layer content could not land. The
  same `ControlMapRtSide` stub now matches all four control-family tags, so the round-trip is
  one-to-one and the layer render has a matching depth surface; the live draw capture shows the
  `region↔control` store/load pair at `2048×2048` instead of `512×512`.
- **Live evidence**: at the default `4 m/px` the draw capture shows `controlMapRT` at
  `2048×2048` (`4 m/px`, the Vanilla texel density) sampled by the AO and terrain shaders; with
  `controlMapMetersPerPixel: 2` it is `4096×4096`; the Vanilla test city (region 30, *Riverbend*)
  loads with `city-scope custom=false` and renders without a crash. The log emits
  `control-map-rt: side=…px density=… m/px reference=…m (largest declared custom city, default 2048 m)`.
- **Tests**: `renderer_config::tests::control_map_density_defaults_to_vanilla_and_overrides_every_preset`,
  `region_engine::activation::tests::control_map_rt_side_follows_the_largest_declared_city_and_density`,
  `region_engine::stubs::gate_probe_tests::control_map_rt_side_stub_overrides_only_the_tagged_records`,
  and the seam catalogue counts (`PATCHED_SEAMS` 33, `RegionSeam::VARIANTS` 40).

### Terrain retarget fallback remount after a UI city reload

- **Symptom**: after returning to the main menu and loading the city again from the game's own UI,
  the terrain and ground-decal vertex programs stayed retail (`REGION_UV mounted side=8192
  families=terrain:0/18-retail,ground-decal:0/9-retail`, `REGION_UV skipped side=8192
  reason=spare-uniform-upload-unavailable`) while the `REGION_UV side=8192 … source=city-scope`
  upload landed 0.6 s later. The game-UI load publishes its scope from `cEcoGame::InitGame`
  (state-header adoption), which defers the `c254..=c255` upload to the render thread; the
  in-memory raw-resource mount of the same load ran a tick before the flush and built the pixel
  cache with the retail multipliers. The mount fingerprint (declared resources + profile) then
  cached those bytes for the whole city scope, so the terrain and ground-decal `vs_3_0` programs
  kept the retail `world / 2048` control-map UV at 8 km (4× off) and the cut/fill lookup missed
  the road.
- **Change**: `compute_resources_fingerprint` now includes the spare-uniform readiness of the
  active city profile (`compute_resources_fingerprint_with_spare_uniform`). A mount built while
  the upload is pending is not cached as final: the next UI sync tick after the upload is recorded
  rebuilds the overlay with the `c254..=c255` multipliers and remounts it (`REGION_UV mounted …
  terrain:18,ground-decal:9`). The load-dispatch path publishes and uploads before the mount and
  is unchanged.
- **Tests**: `resource_bridge::assembly::tests::fingerprint_tracks_the_spare_uniform_readiness`.

### Shadow-matrix value capture and VS `shadowFrustumInfo` identity override

- **Symptom**: the active 8 km shadow layer stays 4× magnified because the sun-shadow apply's only
  city-scale input is the CPU-uploaded `worldToLight` 4×4 and `shadowFrustumInfo` banks (no program
  carries a city-scale literal). The live capture pinned the owner: the VS `shadowFrustumInfo` bank
  is retail `(1,1,1,1)` but 8 km `(-0.7154, -0.2837, -0.6379, 0.0)`, while the PS banks are identical.
- **Change**: a value-only capture plus a gated VS value override. `d3d9_frame.c` adds a
  `shadow_const_capture` callback and a `shadow_override_capture` callback (the production proxy
  callback table grows from 16 to 17 function pointers, `size_of`-asserted on both the C and Rust
  sides), a `SetVertexShader` slot, and returns the shadow-VS match through the vertex-shader-create
  callback. While a custom city scope is armed, a matched bank is copied into a bounded 16-float
  stack buffer and forwarded to Rust; and when the **bound** vertex shader is the `shadowFrustumInfo`
  VS and the uploaded `start=0 count=1` value is not already retail identity,
  `SetVertexShaderConstantF` forwards `(1,1,1,1)` instead of the engine's city-scaled frustum value.
  The FNV-1a64 `0xCD50971691DB75D7` match is the single Rust site
  (`shadow_capture::is_shadow_frustum_vs`), self-verified by an embedded-retail-bytes unit test
  (the real 760-byte token stream plus three other `vs_3_0` programs), so the C side only records the
  handle. `region_engine/shadow_capture.rs` labels the bank, logs the first value per city-load
  epoch, folds later repeats into one summary, emits one `shadow-override … reason=retail-identity`
  line per epoch, and one process-lifetime `shadow-vs record=matched|missed count=N` line proving
  whether the shadow handle was recorded. The vanilla / menu / region-view `Set*ShaderConstantF`
  path stays zero-allocation.
- **Predicate**: PS `start=3 count=4` (`worldToLight` c3..c6), PS `start=3 count=1`
  (`shadowFrustumInfo`), VS `start=0 count=1` (`shadowFrustumInfo`), from the shadow apply programs'
  CTABs. The override gate is the bound VS, not the raw `(start=0, count=1)` upload, because 1086
  non-shadow `vs_3_0` programs also bind `c0` with `count==1`. No shadow render target is resized
  (ignored investigation evidence §H).
- **Tests**: `crates/simoder-d3d9/src/region_engine/shadow_capture.rs` (predicate, hex formatting,
  per-epoch rate-limit, oversized-bank refusal, vanilla/custom gating, override predicate, and the
  embedded-retail-bytes hash match against the real shadow VS and three other VS programs) and
  `device_proxy/mod.rs` (callback-table size pin).

### State-block shadow override (`IDirect3DStateBlock9::Apply`)

- **Symptom**: the upload-time and `SetVertexShader`-time identity overrides never fired on the live
  8 km city. The engine restores the bound shadow VS by replaying a recorded D3D9 state block, which
  drives `SetVertexShader`/`SetVertexShaderConstantF` state directly in the driver and never calls
  the device vtable slot, so the bound-VS gate stayed `false` at upload time.
- **Change**: the proxy now hooks `IDirect3DStateBlock9::Apply` (state-block vtable slot 5) through
  `CreateStateBlock`/`EndStateBlock`, the two state-block factories on the device vtable. After
  forwarding the replay byte-for-byte, a custom city (`shadow_capture_active`) re-queries
  `GetVertexShader`; when the bound shader is a recorded `shadowFrustumInfo` VS handle it uploads the
  retail `(1,1,1,1)` identity to `c0` through the saved original `SetVertexShaderConstantF` and
  reports one `shadow-override` line per city-load epoch. The upload-time override stays as a
  secondary. Vanilla / menu / region-view never reach the hook (the gate flag is `custom`-only).
- **Slots**: three new managed slots (`ApplyStateBlock`, `CreateStateBlock`, `EndStateBlock`) bring
  the proxy to 18 slots; the device-vtable `offsetof` pins grow to 21 and add the one
  `IDirect3DStateBlock9Vtbl::Apply` pin. The callback table stays 17 function pointers (no new
  callback; `on_shadow_override` is reused).
- **Tests**: `device_proxy/mod.rs` (18-slot bijection, state-block vtable-index pin, callback-table
  size pin) and `region_engine/shadow_capture.rs` (unchanged predicate/gating and per-epoch
  rate-limit).

### Shadow VS matcher: FNV-1a64 set + `shadowFrustumInfo` comment fallback

- **Symptom**: the live 8 km run logged `shadow-vs record=matched count=1` but never
  `shadow-override`. The offline compiled caches (`b2-carrier` and `data-level-shader-8192`, all four
  `0x40212004` quality payloads) hold exactly one byte-identical `shadowFrustumInfo` VS (FNV-1a64
  `0xCD50971691DB75D7`), so the single-hash matcher recorded only that one `CreateVertexShader`
  handle; the actually-bound VS at draw time was a runtime-recompiled variant whose full-token hash
  drifted (different DBUG/CTAB comment bytes), so its handle was never recorded and the bound-VS gate
  stayed `false`.
- **Change**: `shadow_capture::is_shadow_frustum_vs` now checks an FNV-1a64 **set**
  (`SHADOW_FRUSTUM_VS_FNV1A64_SET`, one member for the byte-identical four quality instances) and ORs
  in a structural `contains_comment("shadowFrustumInfo")` fallback that walks the SM 3.0 token
  stream's comment tokens — so any recompiled shadow VS that still embeds the DBUG/CTAB name is
  admitted. The override paths (upload-time, `SetVertexShader`-time, and the `Apply` re-assert) are
  unchanged.
- **Tests**: `region_engine/shadow_capture.rs` pins the set, and adds a synthetic comment-token
  fallback positive (recompiled shadow VS with a drifted hash) plus negatives (`materialColor`, a
  corrupted `shadowFrustumInfX` name, and a byte-corrupted embedded name).

### Fresh custom region creation: the mounted region state is upscaled to the profile side

- **Symptom**: creating a new SuperFlat region still ended in `SC_CITY_LOAD_FAILED_ERROR 102`
  right after `loadGame/<newCityId>`, because the create-region flow copies the mounted package's
  regional site-0 state into the new region's save directory and that authored state is the retail
  `v17`, 33-map, `128×128` layout, while the engine reads it with the custom profile's `512×512`
  dimensions once its environment is accepted as the profile's region alias.
- **Transform**: `simoder_formats::region_city_state::resize_state_maps` rewrites **only** the
  serialized EcoMap records of a decompressed EcoGame state: nearest-neighbour resampling by the
  power-of-two side ratio, the serialized cell count set to `eco_side²`, and each map checksum
  recomputed (64-bit on map-table version `4`, `i32` on `3`). The header (version, game id, scripts
  version, addons, environment, skills, ticks), every unit and the whole path-set tail are copied
  verbatim, so the state's identity and regional content do not change. The result is re-walked
  before it is returned (every map side and checksum re-checked, preserved tail compared
  byte-for-byte); an unsupported target side, a bad checksum, a truncated tail or an over-budget
  resize is a typed error. The transform is idempotent: an already profile-side (or map-less) state
  is returned byte-identical. The `128 MiB` resized-state bound covers the `4 km` and `8 km`
  profiles; a profile whose `eco_side` would need a larger decompressed region state (the `32 km`
  profile's `2048`-side maps) is refused, keeping the authored layout and the region instance's
  retail fallback.
- **Mount**: `resource_bridge::region_bootstrap::prepare_region_bootstrap_overlay` runs during the
  declaration pass, while the package is already mapped and the declaration's region alias is
  provisioned, and stores a small in-memory DBPF overlay on
  `DeclaredRegionPackage::bootstrap_overlay`. `sync_declared_region_packages` mounts it above the
  package (`priority = 950`, between the declared package's `900` and the raw-resource overlay's
  `1000`) on the game thread, so the create flow copies a profile-side state and the region
  instance's `cEcoMap::Read` accepts it. One `region-bootstrap: mounted profile-side regional state
  env=0x… side=128->512 maps=… sha=<authored>-><resized>` line records the served bytes. Failures
  log one `Warning` and mount the package unchanged (fail closed, never guessed bytes).
- **Gating**: the overlay is built only for state resources whose environment is a **non-vanilla
  profile's provisioned region alias**. A vanilla registry, an environment without a profile and a
  city state (the profile's own environment) produce no overlay, so vanilla and `RegionView` byte
  streams are unchanged. Regions created by earlier builds keep the shipped
  `alias_state_layout`/`StateEnvironmentLayout::AliasBootstrap` path: their `128×128` site-0 state is
  still read retail, and the city state still opens the profile.
- **Tests**: `simoder-formats` resize contract (`v17`/`v18`/`v20`, map versions `3`/`4`, upscale and
  downscale, header/tail preservation, independent `sc-properties` reader acceptance, idempotence,
  byte-identical no-op, unsupported targets, corrupt checksum, truncated/foreign tail, size bound);
  `crates/simoder-d3d9/tests/region_bootstrap.rs` (planner gating incl. vanilla/no-profile/city-state
  cases, overlay identity, malformed and truncated state fail-closed, declaration-pass wiring and
  log line, plus an ignored `SIMODER_REGION_PACKAGE` check of the installed package: regional state
  `0x6BEC5DFF`, 33 maps, `128→512`).

### Fresh custom region creation: region bootstrap stays retail until the city state opens the profile

- **Symptom**: `create new SuperFlat region → claim/start its city` failed with
  `SC_CITY_LOAD_FAILED_ERROR 102` immediately after `loadGame/<id>`, even though the instance gate
  opened (`decision=open match=alias env=0x6BEC5DFF`) and the city scope was adopted. Loading an
  existing `8 km` city worked.
- **Root cause**: a newly created custom region's site-0 state is the package's retail `v17`,
  33-map, `128×128` bootstrap (environment `0x6BEC5DFF`), while a saved custom region's site-0
  state is `v20`, 36 maps, `512×512` (the nearest-neighbour upscale of that bootstrap). The alias
  gate opened the region instance with the profile's `512×512` dimensions, so
  `cEcoMap::Read`'s serialized-cell-count check (`0x0061805C`) compared `16 384` serialized cells
  with `262 144` expected and `cEcoGame::Read` returned before the city state was read. The fresh
  city state was already correct (`0xE11F2425`, `512×512` maps); the failing read was the region
  instance. The `0x14`/`0x11` header difference is the game's save rewrite (`v20`/18 addons/36 maps
  vs the `v17` bootstrap), not a creation-time env/dimension mix-up.
- **Fix**: `region_engine/save_environments` now reads the site-0 state layout
  (`simoder_formats::region_city_state::city_state_layout`) with the same bounded save walk.
  The `cEcoGame::InitGame` state-header adopter resolves the alias layout before adopting: a
  freshly written `128×128` alias state wins for a create/entry bootstrap, otherwise the active
  region's site-0 state (or its absence → template bootstrap) decides. The new
  `RegionEnvironmentRegistry::adopt_state_environment_with_layout`
  (`StateEnvironmentLayout::AliasBootstrap`) keeps only the fresh alias read retail (clearing the
  profile scalars and stale scope while keeping the registered profile for the following city
  instance); saved `512×512` alias states still open the custom gate as before. An unresolved save
  root keeps the previous alias behavior. A production `region-alias layout=… state_side=…
  expected_side=… source=…` line names the evidence so a retry without `engine-hook-probe` shows
  which layout was chosen; the fresh region then logs `region-gate … decision=retail
  reason=profile-inactive` and the city instance `decision=open match=profile`.
- **Tests**: `simoder-formats` layout reader (fresh `v17`/128, saved `v20`/512, `256`, map-less,
  unsupported/truncated tables) and a real-save cross-check against the full state reader; the
  save-layout resolver matrix (fresh bootstrap with stale active region, saved state, active
  region without site-0 state, freshness boundary, other environment, unresolved save root, newest
  save per site); and the profile adoption matrix (fresh region instance retail → city instance
  custom, saved alias still custom, vanilla/unknown fail closed).

### Compiled grass-billboard, height-map lookup and grass-mask-blur world UVs

- The compiled `0x40212004` surface cache still had three retail `vs_3_0` world-UV families that the
  creation-time transform did not cover, leaving 4×-magnified dark/grass and bridge-support ground
  layers on a custom `8 km` city:
  - the six compiled `terrainRegionDefaultOutputVS` grass-billboard programs write `topDownUV` with
    `mad oT#.xyzw, ..., 1/2048, 0.5`; the billboard matcher only accepted `.xy` and missed them. It
    now accepts `.xyzw` and retargets them to `c255.z/.w`; the compiled ground matcher still requires
    `.xy`, so the 9-anchor mount patch is unchanged.
  - six `copyLotUVsColors`/`copyLotUVsColorsNonInstanced` revisions, three `copyZoneUVsNormals`
    revisions with the height-match fragment and `grassSliceVS` sample `HeightMapVS` at a temporary
    `mad r#.xyzw, world, cInv.xxyy, cHalf.zzyy`; the retail `1/2048` read the central `2 km` of the
    world-mapped height map with 4× magnification. The creation-time transform retargets that `mad`
    to `c255.x/.y`.
  - the four `GrassMaskBlur9x9_Y_VS` programs build their grass-mask UV with
    `mad r#.xyzw, world.xyxy, cInv.yyxx, cHalf.wwzz` + `mul oT#, r#.zwzw, cHalf.wwww`; the transform
    retargets the `mad` to `c255.x/.y` and the companion `mul` to the `1.0` component of the same
    `DEF`.
- All rewrites are length-preserving, keep at most one constant register per instruction, leave the
  shared `1/2048` `DEF`, vertical height decode and page-local `terrainHeightMapUV` shapes
  untouched, fail closed on a reserved-register collision/ambiguity/malformed stream, and are
  idempotent with already-retargeted bytes.
- The terrain-occlusion (`writeDebugVolI`/`applyTerrainAOToWorld`) PS was already covered by the
  universal PS transform; the compiled cache contains no `parallelLight2ShadowInvApply` world-UV
  program.
- Offline verification across all four quality instances: `6 781` VS parses, `176` retargeted
  (`72` terrain control-map + `36` ground-decal + `24` compiled grass-billboard +
  `16` grass-mask-blur `mad`/`mul` + `28` height-map lookup; `2 376` PS unchanged at `52`), `0`
  SM 3.0 legality errors; new synthetic and byte-pinned `q0` tests cover each family.

### Unified 100% Chunk-Based D3D9 Renderer & Production Device Proxy

- **Production D3D9 Device Proxy & `rt-dump` BEX fix:**
  - Promoted `d3d9_frame.c` + new `device_proxy` module to the single production COM vtable owner
    for all 14 managed `IDirect3D9` / `IDirect3DDevice9` slots (`CreateDevice`, `Reset`, `Present`,
    `CreateTexture`, `SetRenderTarget`, `Clear`, `SetViewport`, `SetTexture`, `DrawPrimitive`,
    `DrawIndexedPrimitive`, `CreateVertexShader`, `SetVertexShaderConstantF`,
    `SetPixelShaderConstantF`, `CreatePixelShader`) with compile-time `offsetof` ABI checks,
    lock-free `[AtomicUsize; 14]` hot-path dispatch, and thread-local re-entrancy guards.
  - Fixed startup BEX crash in `rt-dump`: `copy_vertex_shader_prefix` /
    `copy_pixel_shader_prefix` now allocate a bounded temporary buffer (capped at 64 KiB) before
    calling D3D9 `GetFunction`, preventing stack buffer overruns past the 256-byte prefix buffer,
    and registered the previously missing `SLOT_SET_TEXTURE` slot.
  - Migrated `region_uv` to prefer `device_proxy::native::active_device()`, upload via the proxy
    slot, and avoid duplicate `Reset` slot patching.
- **Unified `256 m` Chunk Renderer (`chunk_renderer`):**
  - Added the unified `256 m × 256 m` chunk grid, per-layer `PageTableImage`, dual-ring Near
    (`1.0 m/px`) / Mid (`2.0 m/px`) $O(1)$ VRAM model, toroidal window fallback parameters,
    Render-Distance Fog curve, nearest-first dirty-chunk queue, decoupled `controlMap4Cpu` physics
    contract (`UpdatePhysicsMap`), and render-thread atomic zero-restart `switch_world_space`
    covering Vanilla `2 km`, custom `4/8/16/32 km`, and `RegionView`. Live runtime wires universal
    creation-time VS/PS uniform retargeting, reserved constant-bank protection/upload on the render
    thread, and GPU `PageTable` lifecycle/reset teardown; producer pass-redirection into Near/Mid
    atlases and live camera residency feed follow once producer passes are pinned via `rt-dump`.
- **Universal creation-time `vs_3_0` / `ps_3_0` transform (`shader_bytecode/ps30.rs`):**
  - Verified offline across all 4 retail `0x40212004` quality payloads (`2 376` PS → `52` retargeted:
    `52` world-UV + `4` horizontal `±1024` clip, intentionally skipping the 8 vertical-Z
    `roadMaskBridge`/`Tunnel` shaders; `6 781` VS → `108` retargeted: `72` terrain control-map on
    `c255` + `36` ground-decal on `c254`, leaving page-local `terrainHeightMapUV` untouched; `0`
    legality errors; `0` collisions on `s7`/`s8`/`s9` and `c218..=c222` / `c250..=c255`), plus
    runtime `regionDecal*` `1/1024 → c218.x`.
- **Renderer presets + `custom` in `config.toon` (`simoder-formats`):**
  - Added `renderer:` table with `preset: low | balanced | high | ultra | custom` and validated
    x86-safe bounds for `renderDistanceChunks`, `nearRingChunks`, `fogMode`, `fogStartPercent`,
    `fogEndPercent`, `vramBudgetMiB`, `chunksPerFrameBudget`, and `nearDecalHighRes`.
- **Vanilla `2 km` `StampTheMaps` SSE/x87 ABI fix, streaming `region.toon` package mount, and `8 km` bridge embankment fidelity (`H6`/`H7`):**
  - Wrapped the three Rust `extern "C"` gate callback slots (`STATE_ENVIRONMENT_ADOPTER_SLOT`,
    `INSTANCE_GATE_REJECT_LOG_SLOT`, `CITY_GATE_REJECT_LOG_SLOT`) in 29-byte `fxsave`/`fxrstor`
    trampoline thunks so calling `log_city_gate_reject` on Vanilla `2 km` cities never clobbers
    live `XMM0..XMM7` registers inside `cTerrainPage::StampTheMaps` (which previously suppressed
    road/bridge/tree control-map stamping on Vanilla cities).
  - Updated `clear_city_scope()` to also clear the active environment scalars so leaving a custom
    city immediately restores vanilla `2048 m` / `256²` scalars before the next city loads.
  - Added streaming file-backed `IStream` (`StreamBacking::File`) mounting for enabled
    `region.toon -> resources[]` `.package` files into `IResourceManager` (`priority = 900`),
    eliminating static `000_*.package` files in `SimCityData\` with zero 32-bit VA copy overhead.
  - Installed paired `cTerrainHeightMap::Init` height/normal RTT seams (`TerrainHeightRtSide` at
    RVA `0x0080_8946` and `TerrainNormalRtSide` at RVA `0x0080_899E`, seams 31 & 32) sizing
    `currentHeightMap` and `currentNormalMap` to `profile.f0_side()` (`1024²` at `8 km`,
    preserving vanilla `8 m/px` strata density instead of `4×`-coarser `256²` = `32 m/px`),
    dynamically matched `PATCHED_COPY_CONTROL_INSNS` (`copyControlMapToHeightMap`) to
    `control_rt_side` (`4096²` at `8 km`), and matched `R7_STAMP_BODY` `c0.z` to `f0_side`.
    Live-verified on both `8 km` *East Shore* (sharp embankments, no far-LOD depression, zero
    center-map ghost decals, clean `8 km -> Menu -> 8 km` reload) and Vanilla `2 km` *Riverbend*.

### Compiled ground-decal world→UV scale (follow-up)

- The combined surface family (`combinedEcoMapRT`/`combinedContourMapRT`) was sized from the city
  side, but the **compiled** lot/bridge ground vertex programs still wrote its `topDownUV` at the
  retail `worldPosition.xy / 2048 + 0.5`, which magnified the ground decal content across a custom
  city (the maintainer's "ground under bridge supports looks enlarged"). The compiled `0x40212004`
  payloads carry nine such `vs_3_0` programs per quality instance (three cached copies of three
  lot/bridge ground revisions) with one anchored `mad oT#.xy, <world>.xyxy, cInv, cHalf` each.
  - The mount-time pixel-cache transform now retargets those anchors at a second reserved
    register, `c254` (verified read/written by **no** program of the four retail payloads):
    `mad oT#.xy, <world>, c254.x, c254.y` — length-preserving, no inserted `def`, one constant
    register per instruction, the retail `1 / 2048` `DEF` untouched. It fails closed unless the
    payload frames exactly 9 ground-decal programs with 9 retail anchors, rejects an already
    retargeted payload and refuses a program that defines or reads `c254` elsewhere.
  - The one per-city `SetVertexShaderConstantF` call now uploads **two contiguous** registers,
    `c254 = [1 / side_meters, 0.5, 0, 0]` and `c255 = [1 / side_meters, 0.5, 1 / side_meters, 0.5]`,
    so the ground-decal, terrain and runtime billboard families share the same lifecycle (one call
    per city scope, one re-upload after `Reset`, retail `1 / 2048` for vanilla/menu/region view).
  - The `REGION_UV`/`REGION_UV mounted` lines gain `ground-decal:<n>` (or
    `ground-decal:0/<n>-retail` when the upload is unavailable) and
    `registers=c254.x/y,c255.x/y/z/w`. The runtime RenderScript source line remains covered by the
    existing text lane; this change covers the precompiled payload copy.
  - Tests pin the synthetic anchor shape/counts, legality and idempotency, the two-register upload
    payload for `2048`/`4096`/`8192 m`, and that the terrain `.zw` and ground `.xy` families never
  overlap. See [region-engine.md](architecture/region-engine.md).

### Region-switch gate diagnostics

- The `engine-hook-probe` build now names **why** a region load gate replayed retail and what the
  per-map count check compared, so the remaining `SC_CITY_LOAD_FAILED_ERROR 102` on a
  switch/load of another custom region can be attributed instead of inferred from `result=0`. The
  two instance-gate stubs (`EcoGameGrid`, `EcoGameBounds`) and the two terrain `MapBounds`
  city-gate stubs are emitted through new `emit_*_probe` variants that store the environment they
  compared, one `lock inc` counter per taken branch and a small `GateRejectReason` code; the
  shipped emitters take no probe addresses, so the release stub byte images are unchanged and stay
  pinned by the existing byte-exact tests. The probe decoding lives in
  `region_engine::bounds_probe`.
- `REGION_ECO_READ` gains `gate_reason=` (`none`, `env-mismatch`, `non-u32-env`,
  `profile-inactive`, `city-context-unknown`) plus the per-read `mapchecks=`/`mapcheck_failures=`
  aggregate. `REGION_ECO_MAPCHECK` gains `observed_count=`, `profile_side=`, `variant=`,
  `reason=` and `decision=`, classifying a refused map as `count-mismatch` (serialized count
  differs from `width × height`), `dims-unsupported` (the map object is not the active profile's
  `eco_side`), `count-unobserved`, `dims-unreadable` or `check-refused`. One new
  `REGION_GATE this=… kind=instance|city gates=… open=… retail=… env=… env_hi=… match=… expected_dim=…
  expected_count=… observed_count=… profile_side=… variant=… decision=… reason=…` line is emitted at
  most once per gate flavour per `cEcoGame::Read`; repeated invocations are folded into the
  counters, so the probe stays one line per event and never spams per map or per gated site.
  Behaviour, patch counts and the release build are unchanged; the feature is developer-only.
  See [region-engine.md](architecture/region-engine.md#runtime-armed-diagnostic-seams-flg-06).

### Production gate-replay diagnostics

- The **shipped** build at that time (the former `game-automation` feature enabled, no
  `engine-hook-probe`; since the Alpha 0.4 production-MCP change the automation host is compiled into
  every build and the feature no longer exists) logs why a custom-dimension
  gate replayed retail, which is the missing reason behind `SC_CITY_LOAD_FAILED_ERROR 102` on a
  custom SuperFlat city (including a freshly created one): the probe-only diagnostics cannot be used
  for user tests because the probe `cEcoGame::Read` observer crashes on that path.
- Every production instance-gate and city-gate stub gained a ten-byte
  `pushad ; pushfd ; call dword ptr [slot] ; popfd ; popad` logger call on its **retail-replay
  branch only**, after the branch restored the entry `EAX`/`EFLAGS`; the `InitGame` state-header
  adopter logs one acceptance line per load. The new bytes are deliberate and re-pinned by the
  byte-exact emitter tests. The reason is derived in Rust (`region_engine::gate_log`) from the same
  live gate words the emitted stub compares, so the stub carries no reason operand.
- New `Info` lines on `simoder.region`:
  `region-gate kind=instance|city decision=retail reason=profile-inactive|city-context-unknown|non-u32-env|env-mismatch
  env=0x… env_hi=0x… profile=0x… alias=0x… expected_dim=WxH observed_count=unobserved`, and
  `region-gate kind=instance decision=open match=profile|alias …` for a successful gate. A monotonic
  load epoch plus a bounded ledger keep it to one line per gate kind and reason per load (one
  acceptance line per load), so the dozens of city-gated sites cannot spam. The per-map
  count/dimension reasons remain `engine-hook-probe`-only (`REGION_ECO_MAPCHECK`); production prints
  `observed_count=unobserved` explicitly instead of guessing.
- Tests cover every reachable rejection reason, the once-per-load rejection/acceptance rate limit,
  the open path emitting no rejection line, and the new production byte images. See
  [region-engine.md](architecture/region-engine.md).

### Draw-level capture for the residual city ghost

- The `rt-dump` developer build gains a draw capture that records what the surface dump cannot: the
  pass and programs behind a residual layer. It is armed by the strict `diagnostics.dumpDrawCalls`
  switch plus `diagnostics.drawCallMinSide` (default `1024`) and `diagnostics.drawCallFrames`
  (default `300`), because the EA app/updater launch path does not inherit the environment; the
  `SIMODER_DRAW_CAPTURE`, `SIMODER_DRAW_CAPTURE_RT_MIN` and `SIMODER_DRAW_CAPTURE_FRAMES` variables
  override the table for a direct launch, and any present `SIMODER_DRAW_CAPTURE*` value wins while a
  malformed one leaves the capture disarmed instead of falling back to the file. When armed it
  exchanges `IDirect3DDevice9::DrawPrimitive` (vtable slot 81) and `DrawIndexedPrimitive` (slot 82)
  through the existing pointer-slot owner, forwards the original call first, then records one CSV row
  per distinct draw state: presentation ordinal, draw kind and counts, render target
  pointer/width/height/`D3DFORMAT`, viewport, vertex and pixel program pointer with bytecode length
  and FNV-1a digest, and every sampler stage holding a 2D texture (`index:pointer:WxH:D3DFMT_*`).
  Rows are de-duplicated by that state; repeats appear in the closing summary instead of the file.
  The window and side filter follow the two knobs above; at most 20000 rows are
  written to `<game_root>/simoder/logs/draw-capture.txt`, flushed once per presentation and closed
  with a `# end` summary. The `Armed` log line reports `source=config` or `source=env`. The hook
  changes no state, creates no resource, forwards arguments and the return value unchanged, and is
  compiled out of every build without the feature; the surface dump,
  its `diagnostics` table and its budgets are untouched. This is developer instrumentation only: the
  0-sampler `SetTexture` capture cannot attribute the ghost because the engine binds through state
  blocks, and this phase identifies the producing pass and consumer programs directly. See
  [region-engine.md](architecture/region-engine.md#runtime-armed-diagnostic-seams-flg-06) and
  [logging.md](logging.md#developer-render-diagnostics).

### Decal / ground-detail layer resolution follows the city side

- The combined surface family (`combinedEcoMapRT`, `combinedContourMapRT`, the ground material map
  the `controlDecalPS` and lot/overlay-UV programs sample) no longer keeps the declared `ecoSide`.
  On the custom `8 km` city that fixed side was `512 px` (`16.0 m/px`), four times coarser than the
  terrain control family, which is what made decals around bridge supports look blocky/patchy.
  `CityDimensionProfile::layer_resolutions` now sizes it from the city side and the per-city
  `LayerVariant`: `max(declared ecoSide, side / decal divisor, 512)` clamped to `4096 px` and the
  variant cap, with `quality` (`side / 2`, the default) matching the terrain density through `8 km`,
  `balanced` `side / 4` and `minimal` `side / 8`. The declared `ecoSide` remains a minimum, never a
  downgrade. The existing 17-record compiled RenderScript rewrite lane
  (`resource_bridge::surface_targets`) applies the side; the vanilla `2048 m` mount stays
  byte-identical and fail-closed. The lot/overlay UV family has no render target of its own and
  follows the decal side (`1 / side_meters` shader constants), so it adds no VRAM.
- Projected layer memory (`quality`/`balanced`/`minimal` at `8 km`) grows from
  `556.3`/`364.3`/`71.3 MiB` to `682.3`/`394.3`/`77.3 MiB` — the exact
  `2 × (decal² - 512²) × 4 B` of the two combined targets; the `4096 px` decal cap bounds the
  `16 km`/`32 km` increase to the same `+126.0 MiB` instead of `+511.5 MiB`. The variant budgets
  stay ordered (`minimal < balanced < quality` at every side) and the `layer-resolutions` log line
  now reports `decal=`/`lot-uv=` plus the new clamp/raise labels. True per-chunk decal pages remain
   CS-3; this change fixes the global decal side those pages will tile.
  See [region-engine.md](architecture/region-engine.md#layer-resolution-policy).

### Dynamic per-chunk layer streaming — CS-1 skeleton (not active; removed 2026-12-24)

- **Removed 2026-12-24 (HYG-01):** the inert CS-1 skeleton below had no production consumer and was
  deleted together with the `layer-streaming` feature; chunked page-atlas streaming is not in the
  tree (see the HYG-01 entry under Unreleased and ADR-0008 item 3). The entry below is historical.
- The design skeleton for dynamic per-chunk layers (CS-1) lands as
  `crates/simoder-d3d9/src/resource_bridge/surface_streaming/`: a pure-CPU
  `LayerStreamingPolicy` model (static | chunked, per-family rules for control, eco, grass, road,
  decal and lot-UV), a `LayerPageGrid` world↔page resolver, and a bounded LRU `PageResidency` /
  `PageAtlas` with byte accounting. A static policy reproduces today's `LayerResolutions` sides
  verbatim and creates no page atlas; the default `StreamingLayers` facade always plans the static
  mode, so **runtime behaviour is unchanged**. Chunked planning is compiled behind the
  `layer-streaming` Cargo feature (off in every release profile) and is inert even when enabled: no
  D3D9 call or engine lane reads the plan until CS-2. (The CS-1 section in
  `region-engine.md` was removed with the skeleton on 2026-12-24.)

### Muted console logs from `config.toon`

- `developerConsole` accepts a `mute` list so repetitive console spam can
  be suppressed without hiding it from the diagnostic file. Each rule matches an exact `source`
  (`GAME`/`LOADER`/`MOD`), an exact `module` (`LogRecord::source_name`) and/or a literal
  `textPrefix` on the message; `levels` defaults to `debug` and may only add `info`, so `WARN` and
  `ERROR` are never muted. The list is capped at 32 rules and each field at 64 bytes, and a
  malformed rule (unknown field, no match field, empty/oversized field, bad level) fails the parse
  naming the field while unknown keys beside `mute` still warn like every console preference.
  Suppression runs in the console path only: `simoder/logs/sc13modloader.log` keeps every record
  unless the opt-in `muteInFile: true` is set. Matching is a short exact/prefix comparison loop
  with no regex; each rule counts its matches and the console gets one bounded
  `console-mute rule=<index> matched=<count>` summary line per 1000 suppressions and once at
  shutdown. The documented example mutes
  `[GAME] [EAWebKit::GameEvent] [DEBUG] ReceiveGameEventFromClient(...)`; see
  [logging.md](logging.md#muting-noisy-logs).

### Region road-network ghost in the custom city distance view

- The custom-city distance view no longer draws the grey region road-network overlay
  . The region RenderScript graph is data-driven, so the fix is
  the runtime node veto retail itself uses: a new counted seam 30 (`TerrainRenderScriptInit`, RVA
  `0x0080_27C0`) wraps the terrain RenderScript initializer, runs the retail body unchanged, and
  then disables the `pathsTopDown` program node (`0x0686_B304`) through
  `graph->[vtbl+0x3C](nodeId, false)` on the `fnv1("scmain")` graph. The gate is city-scoped and
  fail-closed: a vanilla city, the menu and the region map view never read or write the graph, every
  pointer of the retail pattern is checked before use, and a failed check skips the veto with a
  `REGION_PATHS veto=false reason=…` line. The success line
  `REGION_PATHS skipped program=pathsTopDown node=0x0686B304 source=graph-veto side=<m>` is bounded
  to one per `(node, city side)`. The compiled graph payloads, the carrier and the packages stay
  byte-identical (the earlier compiled-graph edit is superseded by this runtime path); the
  containment fallback `USE_PATHS_PASS_FALLBACK` targets the whole `paths` pass
  (`0xAD52_D3EB`) and is documented as opt-in only.
- The `regionCityRoads` **consumer** family of the spare-uniform lane is reported as
  `region-paths:unavailable` and stays retail. The layer name
  occurs only inside the runtime RenderScript graphs, which bind the mask by resource id
  `0x9AB28805` to whole passes; no compiled `vs_3_0`/`ps_3_0` program of the pinned `0x40212004`
  library names it, so no consumer instruction can be anchored without guessing. The mount line
  appends `region-paths:unavailable` and the pass emits one
  `REGION_UV region-paths=unavailable side=<m> reason=no-shader-def-anchor` line; no program bytes
  are rewritten for the family.

### City-scoped custom transforms (regression fix)

- Custom transforms are **city-scoped; vanilla cities always take the retail path**
  . A profile armed at startup with `activateRegionEnvironment` no longer
  opens the custom path by itself: every resource, shader and data-lane substitution now consults
  `RegionEnvironmentRegistry::active_city_scope_profile`, which is published by the load-time city
  decision from the entered city's saved environment (or its declared region template) and cleared
  when no city is loading. Switching between two custom cities of different sizes re-applies the
  entered city's profile and re-mounts the in-memory data lane; returning to the menu or loading a
  vanilla city restores the retail bytes. The decision emits one `city-scope custom=<bool> ...`
  line per change.
- The city scope is now published **before the engine creates the city's shaders, render targets and
  mounted resources**, from the native `load-city` dispatch that resolves the configured target city
  (saved environment first, declared region template second), so a custom city's first load is full
  quality instead of taking the retail path until a later UI tick. The UI observation stays as an
  idempotent confirmation/fallback: it never clears a scope the dispatch already published for the
  same city, and a genuinely late adoption re-mounts and logs `city-scope remount`. An identity that
  cannot be resolved before creation fails safe to the retail path with a `city-scope pending` line,
  so custom constants never leak into a vanilla city.

### Terrain control-map UV scale through a reserved spare uniform

- The terrain `vs_3_0` control-map `1 / 2048` scale is a compiler-folded program-local `def`, so
  the per-city value cannot be uploaded over it; the compiled cache is also created before any
  city exists, so the creation-time seam cannot apply it. The mount lane now retargets the anchored
  world-position `mad` of every compiled terrain revision to the reserved spare constant register
  `c255` (`c255.x` = `1 / side_meters`, `c255.y` = `0.5`) and the host uploads that pair with
  `IDirect3DDevice9::SetVertexShaderConstantF` once per city-scope publication and once after
  `IDirect3DDevice9::Reset`. Vanilla, the menu and the region view
  upload the retail `1 / 2048`, so a pixel cache that stays patched in memory renders exactly like
  retail. `c255` is reserved by an inventory of all four digest-pinned retail `0x40212004`
  instances (no `vs_3_0` program reads or writes it); the issue's `c223` candidate is rejected
  because six programs per instance read it. The lane fails closed: an unverified build, an
  unavailable/unreadable device, a reserved-register collision in a program, or a failed upload
  leaves the terrain multipliers retail and logs `REGION_UV skipped`, so nothing ever samples an
  uninitialised constant.
- The same spare register now also carries the runtime-authored grass billboard in `c255.z`
  (`1 / side_meters`) and `c255.w` (`0.5`): the `D3DXCompileShader` seam repoints the billboard
  anchor at those components instead of inserting a `def`, so a program compiled once still
  follows the per-city upload. The one `SetVertexShaderConstantF` payload is
  `[1 / side_meters, 0.5, 1 / side_meters, 0.5]`, and the `REGION_UV` / mount lines name the filled
  registers and families (`terrain:18,billboard:runtime,decal:1,lot-uv:12`). The compiled-payload
  `worldSpaceBatchedTangent1`/`texcoord7` family was left unpatched by that change because the
  evidence then framed no stream with that anchor shape; the later ground-decal pass above covers
  the nine cached compiled ground programs and its RenderScript **source** line is already rescaled
  before compilation.

### Per-city VRAM layer variants

- A city may now choose a cheaper VRAM profile with the optional `layerVariant` declaration
  (`quality` default, `balanced`, `minimal`). The variant replaces only
  the layer density divisors and per-dimension cap (`balanced`: every family capped at `4096 px`,
  roadbed `2.0 m/px`; `minimal`: `side / 4`, capped at `2048 px`), never a render-target format.
  `quality` is byte-identical to the previous policy and stays the default; `balanced` is the
  documented memory trade-off (accepted road-density reduction) and `minimal` the weak-GPU
  fallback. The declaration is strict: an unknown variant is rejected with an error naming
  `layerVariant` and the allowed values. The city-scope `layer-resolutions` line now leads with
  `variant=` and the projected layer memory, and the policy is recomputed from `(side, variant)` on
  every adoption, so a variant change re-mounts the overlay. The `controlMapRT2` shrink and mask
  packing the design also lists remain follow-ups blocked on live binding evidence (S5).
  The mount probe line (`surface-lane: profile=custom … variant=…`, `renderScript=… variant=…`)
  reports the variant that produced the mounted counts, and its offline tests assert the
  variant-aware shape.

### Region and city declarations

- A mod declares its region in `region.toon` in its root directory: a strict, unknown-field-rejecting
  TOON document with the region's template-independent name, its resources, and the cities it claims;
  every city carries the environment it drives and a
  [`CityDimensionProfile`](../crates/simoder-formats/src/region_profile/mod.rs) for its side length,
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

- The declared region's own environment group is provisioned as an alternate id on its city
  profiles. A cold `loadGame` reads the region state before the city state, and that state carries
  the region group baked by the declaring package (not the city environment the declaration
  registers), so the `cEcoGame::InitGame` instance gate previously replayed retail `128×128` and
  the per-map count check rejected the custom `512×512` state (`SC_CITY_LOAD_FAILED_ERROR 102`).
  `region_declaration_loader` now reads `TemplateEnvironments::region` from the declared package
  and `RegionEnvironmentRegistry::provision_environment_alias` accepts either id for the active
  profile; a foreign or corrupt environment still keeps the retail replay.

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

### Compiled surface and terrain vertex shaders

- The in-memory `0x40212004` compiled-shader lane retargets the terrain `vs_3_0` control-map UV
  scale into a spare component of the constant register the anchored `mad` reads for the six
  revisions that keep one, leaving the shared `1 / 2048` `DEF` (and therefore every page-local
  grid/height UV) untouched. A `vs_3_0` instruction may read only one constant register, so the
  other twelve revisions are left retail by this length-preserving pass.
- A new sealed `CreateVertexShaderCache` native seam (RVA `0x0014_B8FB`, the vertex twin of
  `CreatePixelShaderCache`) completes those twelve: it inserts a `def` carrying both
  `1 / side_meters` and the `0.5` offset immediately after the comment chain and points both
  constant operands of the world-position control-map `mad` at that one register, so the rewritten
  program is legal `vs_3_0`. It is idempotent for the six programs the in-memory lane already
  patched, and it re-validates every rewrite (framing, declaration ordering, one constant register
  per instruction) before publishing it, forwarding the retail program with a
  `REGION_VS30 forwarded-retail reason=…` line if a rewrite ever fails. The shader seams are part
  of the 29-patch bootstrap batch (eight detours, fifteen mid-function stubs, five `imm32`
  redirects, one IAT pointer slot, no retail data cell).
- A new sealed `D3DXCompileShader` native seam (RVA `0x0002_2DD4`, VA `0x0042_2DD4`) covers the
  programs no shader cache holds: the runtime-authored grass billboard is HLSL-compiled by the
  wrapper `0x0042_2D60`, which calls `d3dx9_43!D3DXCompileShader` and then performs the device
  `CreateVertexShader` inline. The stub replaces the compiler callee, replays the verified
  ten-argument `__stdcall` frame (`ret 0x28`; `ppShader` is argument index 7), and retargets the
  compiler-folded `1 / 2048` billboard multiplier through the compiler's `ID3DXBuffer` — in place for
  a spare-component retarget, or through a fresh `D3DXCreateBuffer` that replaces `ppShader` and
  releases the retail buffer for the inserted-`def` form. The billboard matcher now accepts any
  `oT#` TEXCOORD index, `r0..r11`/`v0..v15` multiplicands and both same-register constant component
  pairs; a stream whose multiplier is a uniform rather than a `DEF` is forwarded with
  `reason=uniform-1/2048-multiplier` instead of a guess. Every intercepted attempt (including a
  failed compile, a non-`vs_3_0` stream and a not-yet-armed profile) produces at most one bounded
  `REGION_D3DXCOMPILE seen …` line, 128 distinct programs / 256 lines per process, followed by one
  `probe-summary` line when the bound is reached.
- A new sealed `D3dxCompileShaderIat` seam (image RVA `0x008E_E88C`) exchanges the single
  `d3dx9_43!D3DXCompileShader` import-address-table slot both compile wrappers call, so the pixel
  wrapper `0x0042_2E20` at `0x0042_2E94` — the far-LOD sun-shadow path no call-site seam covers — is
  reached as well. It is fail-closed: the loader resolves the loaded `d3dx9_43.dll`, requires the live
  slot to equal that module's `GetProcAddress("D3DXCompileShader")` result (recorded identity: module
  base + export RVA `0xE5FDB`, ordinal 14), and leaves the slot untouched with both pointers named on
  any mismatch; the two wrapper call-site prefixes are pinned log-only. The swap uses the shared
  pointer-slot writer (transient `VirtualProtect`, 4-byte write, restored protection) and no game code
  byte changes. This first commit is probe-only: the `__stdcall` stub forwards the untouched
  ten-argument frame (`ret 0x28`, `HRESULT` in `EAX`) and logs one bounded
  `REGION_D3DXCOMPILE iat seen profile=… entry=… src_len=… src_fnv=… hr=… blob_size=… blob_fnv=… decision=observed`
  line per distinct compiled program (same 128 programs / 256 lines budget plus one `probe-summary`);
  it rewrites no shader byte.
- The layer-resolution policy now targets the **vanilla quality anchor**: vanilla renders a
  `2048 m` city with `1024 px` control/grass (`2.0 m/px`) and a `2048 px` roadbed (`1.0 m/px`),
  and every custom family matches that density. `CityDimensionProfile::layer_resolutions` derives
  `control = max(declared controlRtSide, side / 2)`, `grass = side / 2`, `roadbed = side` and keeps
  the declared `ecoSide`, power-of-two and clamped to the documented D3D9 `8192 px` ceiling
  (`16 km` clamps the roadbed; `32 km` clamps all three, with the resulting `m/px` and quality loss
  logged). A `region.toon` declaration is a **minimum, never a downgrade**: a coarser
  `controlRtSide` is raised to the policy side and reported as `raised=control`. Vanilla `2048 m`
  keeps the retail table byte-identically. A custom profile arms with one
  `layer-resolutions side=… control=… eco=… grass=… road=… memory=… clamp=… raised=…` line carrying
  the full table and the `RGBA8`/`RGBA32F` budgets (`8 km`: `385.0 MiB`/`1540.0 MiB` before the
  control mips). This is a deliberate quality-over-memory change; optimization stays a later slice.
  The game-created shadow/decal layers are not represented in `LayerResolutions` yet and are listed
  as follow-ups in [region-engine.md](architecture/region-engine.md#layer-resolution-policy).
- The authored **data** rasters of a custom region now have the same kind of owner:
  `CityDimensionProfile::raster_resolutions` resolves `terrain.height`, `terrain.water`,
  `terrain.pollution`, `deposits.ore` and `deposits.oil` from one documented density (`8 m/px`,
  anchored on the retail F0 `256²`/`2048 m` tile; `u16` for the terrain fields, `u8` for deposits),
  power-of-two and clamped to the `8192` policy ceiling (never reached by the supported sides). The
  five-family budget is `2.0 MiB` at `4 km`, `8.0 MiB` at
  `8 km`, `32.0 MiB` at `16 km` and `128.0 MiB` at `32 km`. Retail `2048 m` reproduces the retail
  `256²` height raster exactly, so a vanilla mount stays byte-identical. A `region.toon` city may
  declare an optional `rasters` map (role → side in pixels); a side the policy does not derive is
  refused at parse time with a typed error naming the role, declared size, expected size and policy
  version, and the loader logs the expected `raster-resolutions side=… policy=1 … memory=…` table per
  applied city. Emitting those rasters at the policy sizes is an OpenSCP authoring change tracked as
  a follow-up; schema 4 reuses the same policy function. See
  [region-engine.md](architecture/region-engine.md#data-raster-resolution-policy-authored-package).

### Developer diagnostics

- The `rt-dump` diagnostic gains a `SetTexture` sampling phase for the residual custom-city
  road-network ghost: it exchanges device vtable slot 65 through the same pointer-slot owner that
  already owns `Present`/`SetRenderTarget`/`CreateTexture`, forwards the bind first, and then copies
  the texture. A `D3DUSAGE_RENDERTARGET` texture is converted through
  `GetSurfaceLevel(0)` + `StretchRect` into a system-memory `A8R8G8B8` surface; a plain texture keeps
  the existing `LockRect` + `texpresso` path. The copy is synchronous and retains no COM reference,
  de-duplicated by pointer plus presentation; distinct sampled textures are capped at **32**,
  sampled-texture dumps at **64**, one copy at **256 MiB** and the phase at **512 MiB** total with a
  one-line drop warning. New strict knobs: `diagnostics.dumpSetTextures` (default `false`, arms the
  phase) and `diagnostics.textureNameHints` (default empty; recorded, but no name source exists so
  the manifest states names are unavailable). `textureMinSide` now defaults to `256` so the
  `1024`/`2048`/`4096`/`8192` sampled layers are captured. `index.txt` gains a `sampler` column and
  the `settexture` phase; sampled PNGs use the `settex-` prefix. Developer-only (Cargo feature
  `rt-dump`, never in a release build); the production device-hook lane is tracked in the renderer bridge workstream.
  Enable with `diagnostics.dumpSetTextures: true` (or `SIMODER_RT_DUMP=1`) and see
  [region-engine.md](architecture/region-engine.md#runtime-armed-diagnostic-seams-flg-06).
- The `rt-dump` diagnostic (developer-only Cargo feature `simoder-d3d9/rt-dump`, off in every release
  profile) now decodes `D3DFMT_DXT1`/`DXT2`/`DXT3`/`DXT4`/`DXT5` textures to RGBA8 instead of refusing
  them, so mask and decal surfaces that were skipped during the custom-city ghost investigation are
  dumped as PNGs. Block decoding belongs to the `texpresso` crate (v2, pure Rust `BC1`/`BC2`/`BC3`),
  declared as an optional dependency of the `rt-dump` feature only: a default or release build
  compiles and links no decoder. The render thread still copies raw bytes; expansion happens on the
  writer thread. Enable and tune the dump exactly as before (`diagnostics.dumpRenderTargets` /
  `dumpTextures` in `simoder/config.toon`, override `SIMODER_RT_DUMP`, knobs `skipFrames`,
  `minFramesBetween`, `snapshotsPerTarget`, `texturesPerTarget`, `textureMinSide`, `textureMaxSide`);
  see [region-engine.md](architecture/region-engine.md#runtime-armed-diagnostic-seams-flg-06).
- Refusal lines now name the observed `D3DFORMAT` number together with its `D3DFMT_*` constant where
  known (e.g. `D3DFORMAT 75 (D3DFMT_D24S8)`), and the completion line adds a per-format observation
  counter. The `index.txt` manifest describes each dump with the `D3DFMT_*` name and, for textures,
  the usage, pool, mip levels and an FNV-1a 64-bit digest of the decoded RGBA level-0 image, so a dump
  can be correlated with the game's resource-registration log and with other dumps of the same
  content.

### Native module host boundary

- The native host publishes its `SdHostExtV2` and base `SdHostApiV2` tables from stable,
  owner-scoped allocations instead of stack temporaries. A module may retain those pointers
  until `DrainV2`; `SetHostExtV2` records the address and `AdmitV2`/the vehicle-tick path may
  dereference it later. The ownership rule is now explicit: host-owned tables are valid for the
  module lifetime and retained to process exit, and modules must not retain a pointer past
  `DrainV2`. This fixes the deterministic `0xCCCC0006` access violation at startup when a
  module read a recycled stack frame for `SdHostExtV2.vehicle_dt_update`.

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
