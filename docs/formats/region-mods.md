# Schema 4 region mod format (`simoder.region`)

Schema 4 is Simoder's editable region-mod format: a mod is a **source tree** — TOML declarations,
PNG rasters, images and locale tables — and the runtime DBPF package the engine consumes is
synthesized in memory at mount ([ADR-0004](../architecture/decisions/0004-regional-mods-format.md)).
There is no authored `.package` carrier. This page documents what the implemented code in
`crates/simoder-mods/src/schema4` and the d3d9 startup loader accepts and produces; every
"not implemented" note is deliberate, not a roadmap promise.

Implementation owners: `simoder-mods::schema4` (parser, rules, allocation, synthesis, cache, mount
preparation, loader bridge), `simoder-formats::symbol_dictionary` (single-owner canonical symbol
dictionary; `schema4/dictionary.rs` delegates to it) and
`simoder-d3d9::region_engine::region_declaration_loader` (startup enrollment). Authoring workflow:
[region authoring guide](../guides/region-authoring.md).

## Directory layout

```text
<mods>/<mod-id>/
  mod.toml                            schemaVersion = 4, contract = "simoder.region"
                                      [[regions]] name = "<region>"
  regions/<region>/
    region.toml                       name, levelNameKey, levelDescriptionKey, icon,
                                      [imageSlots], widthMeters, heightMeters
    terrain.png                    optional authored 4096² L16 region field (region F0, 8 m/px,
                                   south-first rows); the single source of city F0, state terrain
                                   EcoMap and plot-anchor elevation (encoded row-preserving into F0)
    eco.png                        optional authored 2048² RGB8 EcoData (ED) field:
                                   R=soil, G=forest/tree density, B=groundwater (default donor;
                                   also feeds synthesized city-state forest/soil EcoMaps)
    locale/<tag>.toml                 optional flat locale keys
    cities/<city>/
      city.toml                       name, nameKey, descriptionKey, icon, widthMeters,
                                      heightMeters, rasterWidth, rasterHeight, deposits,
                                      [rasters]
      control.png                  optional class² L16 control field
      masks/<coal|ore|oil|water>.png      optional class² L16 deposit masks
  images/...                          PNG artwork referenced by icon/imageSlots
  locale/<tag>.toml                   optional mod-scope locale keys
```

A per-city `height.png`/`height.raster` is **retired** and rejected with `retired-city-height`:
city height is derived from the region `terrain.png` at the city's `[map.cities]` position (see
[City height from region terrain (R6c)](#city-height-from-region-terrain-r6c)).

**No authored EcoGame state in a mod.** Schema 4 mods never ship `*.egb` files: the runtime EGB
state is synthesized from the declarations, rasters and routes. Any `.egb` file anywhere in the
mod (including `regions/<r>/region.egb` or `cities/<c>/city.egb`) is rejected mod-wide with
`disallowed-egb`; it is never accepted, silently ignored or replaced by a fallback.

A shared-plot region (the retail Confluence shape: 157 region unit records in 158 slots) may carry
`regions/<r>/shared-plot.toml`, a strict declaration of city anchors/controllers, road markers, ordered
pair approaches (per-pair marker height `pairZ`; default `230.0`, retail 69 uses `231.5`/`243.5`) and
road-aux tails, and Great Work binding. When present, the plan hook synthesizes the region unit table
from that declaration instead of the road-authored plot-anchor path; it requires a validated `[map]` and
`routes.toml`, binds every declared city/Great Work to the region, and fails closed with
`invalid-shared-plot` on any mismatch (including a missing `[map]`/`routes.toml`, a non-finite `pairZ`
or a pair control word above `0x70`). The document is an authoring/conversion artifact (a test-support
converter turns the retail extract into TOML); it contains no EA unit-record bytes or raw unit-family
ids. Without the file the road-authored path emits the minimal plot-anchor landing: one `0x8C9C3F0F`
anchor per city (uid = city uid, absolute `[x, y, anchor_z]`, 22 retail bins) and two plot auxiliaries
per city (`0x752D7FDD` south at `y - 4000`, `0x133D5E11` north at `y + 4000`, both `anchor_z + 800`).
`anchor_z` is the city's derived F0 centre (`word / 32 - 1024`, flat `-846` without region terrain).
See [Rule ids](#rule-ids).
**Confluence shape requires the EP1 city seed (fail closed).** A shared-plot region with five
cities, five 2 km boxes, five `[map.cities]` rows and one Great Work is Confluence-shaped, and its
plan REQUIRES the five runtime EP1 bootstrap city states from `SimCityDataEP1.package`
(`0xEE6D27AF`, instances `031BDB87`/`031BDB86`/`031BDB89`/`031BDB88`/`021BDA2E`): extraction, the
bijective CityBox match and the geometry checks below must succeed, otherwise planning fails with
`SynthesisError::Ep1CityBootstrap` (`EP1 city bootstrap failed: ...`) naming the city, layout, pair
or marker. Missing ratings or a zone deposit-tier/anchor disagreement also fail closed. Only
genuinely non-Confluence regions keep the generic synthesized city states and mask-projected
anchor ratings: a region without a shared-plot declaration, or a shared-plot region whose city
count or box extent differs from the five 2 km boxes. Every shared-plot region must declare
exactly one Great Work (`[[greatWorks]]` and one `[[map.greatWorks]]` slot), so any other Great
Work count is validation-rejected (`invalid-shared-plot`) rather than falling back.

The EP1 states keep retail-local geometry: CityBox/trade-hub/portal/Great-Work-proxy/marker
positions are city-local offsets from the own city centre, marker and portal Z values are absolute
region metres, and the data view is region-spaced. The plan therefore validates the declaration
against that geometry before using the states:

- declared city centres must equal the EP1/retail Confluence anchor positions and `anchorZ` must
  equal the EP1 anchor Z (translated layouts fail closed);
- `routeControllerZ` must equal the EP1 per-city route controller Z;
- the declared Great Work position must equal the EP1 Great Work derived from each state's
  `0x32324E80` proxy offset + city anchor (`(-1536,2560) + (4220,213) = (2684,2773)` for city
  1026);
- every resolved route portal must sit at the city's EP1 destination hub (derived from the trade-hub
  `0x4109A3C8..CF` site bin and its connected road portal `0xA70FD2CA`); custom portal placement
  fails closed;
- shared-plot pairs must match the EP1 trade hub family, `pairZ`/hub Z, and the road/rail/boat
  marker positions and rotations (`marker1`/`marker2`/`marker3`); the air portal must be the
  destination anchor + `700` m;
- approaches (`E5B99030`), junctions (`CDC29DB0`), the single interchange marker
  (`30360939`/`34BC8B2A`) and `roadAuxTail` (`53EC1697`) must match the EP1 positions/rotations.

Residual limits: region-level road polylines (curves, rail and water paths) are not embedded in the
EP1 city states and are not compared, so custom road shapes that keep every portal at their EP1
destination hub stay compatible; the EP1 EcoPathSet, zones bytes and portal rotations stay retail.
Beyond the validated anchor position/`anchorZ` and `routeControllerZ` (controller X/Y stay at the
anchor), the Great Work fields `zMeters`, `rotation`, `accessPosition`, `accessRotation` and
`componentCities`, the shared-plot pair/aux control words (`controlWord1`, `shadowControlWord1`),
city `active` (anchor `EAFB3FE5` and pair destination flags) and controller/anchor non-Z fields are
declaration-owned: the region units take them from the declaration without comparison against the
EP1 city-state `0x32324E80` proxy or `0x8C214A11` link (position, rotation or Z). A declaration
that changes only `zMeters`, `rotation`, `accessPosition` or `accessRotation` therefore still
plans, while those EP1 city-state proxy/link units keep their retail values (the rewrite rebinds
uids, the header identity, the data view and overridden maps only). Validating these fields against
the EP1 proxy/link is deferred (owner: schema4 synthesis; trigger: when Great Work city-state/proxy
divergence matters or authoring exposes these fields). In the tracked EP1 data the proxy Z equals
`zMeters` and the link position (after the anchor offset) equals `accessPosition`; the synthetic
fixture instead places the link at the Great Work centre with identity rotations, so proxy/link
divergence and GW rotation matching are a known test gap. Only the v17 bootstrap states are used (a
played v20 state is not).

The rewrite keeps the bootstrap-only forest/soil/wind and unmasked deposit/static base maps (a
Confluence region's authored `eco.png` does not replace the bootstrap retail forest/soil maps),
preserves the raw highway path set and zones stock tiers, overrides authored terrain and mask-backed
deposits (water depth is always recomputed), allocates site/unit uids through the plan's city
identity, relocates the data view to the declared centre, and copies the EP1 region-anchor retail
deposit ratings into the shared-plot anchors. The per-city synthesized state tails are not built or
gated for EP1-matched cities (the region table and region EcoPathSet are still built). Cost on the
dev machine (debug): cold extraction ~0.41 s (one provider open for shape + five city states; baseline
~0.42 s) and a 5-city plan ~1.7 s (baseline ~1.76 s); non-Confluence shared-plot regions extract only
the three shape states.
`schema4_ep1_plan --ignored bench_ep1_plan_cost` prints the measurement.

Discovery is lexical and deterministic. `mod.toml` lists the regions; `regions/*/region.toml` must
match the declaration (missing, stray and mismatched folders fail with `region-layout`). Each
region is validated independently: one rejected region is reported as a per-region outcome while
its valid sibling regions stay usable. Mod-level failures (bad manifest, legacy layout, a
forbidden container anywhere in the mod) refuse the whole mod.

`<mod-id>` is the mod folder name; on mount it addresses the derived cache and the allocation pins.
Data-raster files use the canonical `.png` extension (`terrain.png`, `eco.png`, `control.png`,
`masks/<kind>.png`); a per-city `height.png`/`height.raster` is retired and rejected with
`retired-city-height`. The legacy `.raster` extension is a deprecated alias accepted through Alpha
0.4 (both present → `ambiguous-raster`; see [Rasters](#rasters)). `images/*.png` are UI images.

## `mod.toml`

```toml
schemaVersion = 4
contract = "simoder.region"

[[regions]]
name = "superflat"
```

- Required: `schemaVersion = 4`, `contract = "simoder.region"`, one or more `[[regions]]` names.
  One mod may declare **several regions**; each region is allocated and synthesized independently.
- Unknown keys are rejected (`unknown-field`); TOML syntax, missing fields, invalid identifiers or
  locale keys fail with `invalid-manifest`.
- A `region.toon` file, a schema-2 `simoder.authoring` manifest or a schema-3 `simoder.raw-resources`
  manifest has **no accept path** and is rejected with `legacy-schema` and a migration message.

## `region.toml`

| key | type | rule |
| --- | --- | --- |
| `name` | string | must equal the `regions/<name>/` folder and the `[[regions]]` entry; never a retail region name |
| `levelNameKey`, `levelDescriptionKey` | string | non-empty locale keys (≤ the shared locale-key length bound) |
| `icon` | string? | optional mod-relative PNG asset path |
| `[imageSlots]` | table role → path | optional; roles must be dictionary `ui.*` roles; paths are safe mod-relative asset paths |
| `widthMeters`, `heightMeters` | integer | one of `{2048, 4096, 8192, 32768}`; **square in v1** (axes are separate fields so a future rectangular extent needs no schema change) |

Retail region names are reserved (`retail-name-collision`); the canonical catalogue is
`RETAIL_REGION_NAMES` in `schema4/allocation/retail.rs`.

## `city.toml`

| key | type | rule |
| --- | --- | --- |
| `name` | string | equals the `cities/<name>/` folder; unique in the region; never a retail region name |
| `nameKey`, `descriptionKey` | string | non-empty locale keys |
| `icon` | string? | optional mod-relative PNG asset path |
| `widthMeters`, `heightMeters` | integer | one of `{2048, 4096, 8192, 32768}`; square in v1 |
| `rasterWidth`, `rasterHeight` | integer | exact T3 authored class of every supplied city raster (`control.png`, `masks/*.png`; see [Rasters](#rasters)); values outside `{1024, 2048, 4096, 8192}` → `bad-raster-class`; a class other than the extent ladder's required class → `raster-class-mismatch` |
| `deposits` | array of role strings | optional; `city.deposits.coal|ore|oil|water`; duplicate → `duplicate-role`; unknown → `unknown-role` |
| `[rasters]` | table role → side px | optional; roles are the policy family `terrain.water`, `terrain.pollution`, `deposits.ore`, `deposits.oil`; `terrain.height` is retired and rejected with `retired-city-height`; every side must equal the authored class; unknown role → `unknown-role`; wrong side → `bad-raster-class` |

A city with no mask files has no authored deposits; a declared `deposits` role without a matching
`masks/<kind>.png` contributes no layer.

## Rasters

Two sizes are kept distinct:

- **authored raster class** — the exact file side in pixels of supplied city rasters
  (`control.png`, `masks/*.png`; a per-city height raster is retired); one of
  `{1024, 2048, 4096, 8192}` per axis (`SUPPORTED_RASTER_CLASSES_PX`). The region-scale
  `terrain.png` is fixed `4096²` and is not a ladder class.
- **policy-derived data-raster side** — `CityDimensionProfile::raster_resolutions` (`side / 8`):
  `2 km → 256`, `4 km → 512`, `8 km → 1024`, `16 km → 2048`, `32 km → 4096`
  (`RASTER_POLICY_VERSION` in `simoder-formats::region_profile`; the policy stays the single owner
  of derived sizes).

The **T3 class ladder** requires the authored class to be the smallest ADR class at or above the
policy-derived side:

| extent | policy side | required authored class |
| --- | --- | --- |
| `2048 m` | `256` | `1024` |
| `4096 m` | `512` | `1024` |
| `8192 m` | `1024` | `1024` |
| `32768 m` | `4096` | `4096` |

`2048` is the rung if a `16384 m` extent is admitted; `8192` is reserved for a future `65536 m`
extent. `v1` extent classes are `{2048, 4096, 8192, 32768}` m, so `1024 px` serves `2/4/8 km` and
`4096 px` serves `32 km`.

Supplied rasters:

| file | side | content |
| --- | --- | --- |
| `cities/<city>/control.png` | city class² | optional authored control map (absent = recorded as derived artifact; see [Synthesis](#synthesis-and-entry-plan)) |
| `cities/<city>/masks/<kind>.png` | city class² | optional deposit masks for declared `deposits` roles (stem maps through the dictionary: `masks/coal.png` → `city.deposits.coal`) |
| `regions/<region>/terrain.png` | fixed `4096²` | optional authored region field at 8 m/px, south-first rows: the single source of city F0, state terrain EcoMap and plot-anchor elevation; encoded row-preserving into the 341 region F0 tiles and the water-bounds rebuild |
| `regions/<region>/eco.png` | fixed `2048²` | optional authored EcoData (ED) RGB8 field (`R=soil`, `G=forest/tree density`, `B=groundwater`; 4 m/px at 8 km) encoded into the 341 region ED tiles and, for synthesized city states, cropped into the city's forest/soil EcoMaps; absent = donor flat soil ED and stock forest `0` / soil `65534` city defaults |

Format: static lossless PNG, `Grayscale`/`Sixteen` (16-bit single channel, big-endian samples),
at **exactly** the declared extents (`RasterExtentMismatch` otherwise; there is no rescaling path).
Validation reads the header/size bound (`136 MiB` file bound, no full decode); a non-PNG, oversize
or wrong-format file is `raster-format`. Decoded block words are checked as `width × height` words
in `0..=65534` (`raster-word-range`); the synthesizer calls `validate_raster_words` after decoding.
Mask files that name a role not declared in `deposits` are `deposit-mask-undeclared`.

Authored EcoGame state (`*.egb`) is **not** a Schema 4 input: any `.egb` file in the mod folder
is refused mod-wide with `disallowed-egb` (see [Rule ids](#rule-ids)). The
`region.state` and `city.egb` entries are consequently always synthesized from the declarations;
there is no authored-state accept or fallback path.

**Authored file extension: canonical `.png` (maintainer decision, 2026-12-15).** A raster role's
file *is* a plain 16-bit greyscale PNG: open it in any image editor (GIMP, Photoshop, Krita,
ImageMagick, a script) — the canonical names are `terrain.png`, `eco.png`, `control.png` and
`masks/<kind>.png`; a per-city `height.png`/`height.raster` is retired (`retired-city-height`),
and `images/*.png` remain UI images, never data rasters. The legacy `.raster`
extension is accepted as a **deprecated alias** for the same stems through Alpha 0.4 (removed in
0.5); a migrated/older tree keeps working unchanged for the remaining roles. If both `<stem>.png`
and `<stem>.raster` exist for one role, validation fails closed with `ambiguous-raster` (keep the
`.png`). `rasterWidth`/`rasterHeight`, the T3 class ladder, word range `0..=65534` and the `raster-*`
RuleIds are unchanged — "raster" is the data concept, only the file extension changed — except
that a per-city height file and `[rasters] terrain.height` are retired with `retired-city-height`.
`simoder-convert migrate` and the T10 examples emit `.png` names.

**Region terrain is fixed `4096²`** — the retail region F0 field at 8 m/px — and is not a ladder
class (`REGION_TERRAIN_FIELD_PX`). It encodes row-preserving (south-first rows, matching the
engine F0 order) into the 341-tile F0 pyramid and is the single height source for every city F0,
state terrain EcoMap and plot-anchor elevation.

### City height from region terrain (R6c)

**The region `terrain.png` is the single source of city height.** A city no longer ships a
height raster: a file `cities/<city>/height.png` or `cities/<city>/height.raster` and a
`city.toml` `[rasters] "terrain.height"` entry are both rejected with `retired-city-height`
(`RuleId::RetiredCityHeight`). Remove the file/entry and author the relief in the region
`terrain.png` at the city's `[map.cities]` position.

- **Derivation:** the decoded fixed `4096²` L16 region field (south-first rows, 8 m/px) is sampled
  at the city's plot centre (the `[map.cities]` position after `anchor` conversion; `(0, 0)` when
  `[map]` is absent) over the city extents at the policy F0 side (`extent / 8`: `256` for 2 km, `512` for 4 km, `1024` for 8 km).
  Each F0 cell centre maps to a continuous region pixel-centre index; an aligned 4 km/8 km box is a
  bit-identical region crop, while an off-grid 2 km box (for example Suchy Las at `-3300, 7500`)
  samples bilinearly and rounds half up. Without any `terrain.png` the city keeps the shipped flat
  `5696` F0 field (`-846 m`).
- **Consumers of the derived field:** city F0 (`terrain.height` entry), the synthesized city-state
  terrain EcoMap, and the plot-anchor elevation `anchor_z` = the centre word (`[side/2, side/2]`)
  of the derived F0 converted with `word / 32 - 1024` (flat `5696` → `-846`). `anchor_z` is the
  `0x8C9C3F0F` plot-anchor `z` and the basis of the two plot auxiliaries (`anchor_z + 800`);
  MetaData `map.cities[].z` is that per-city `anchor_z` float instead of the old fixed `-870`; a
  shared-plot region uses its declared/EP1 `anchorZ` for both the plot anchor and MetaData `z`.
- **Orientation:** the authored `terrain.png` is **south-first** (row 0 = south edge), matching the
  engine city F0 sampler; region encoding keeps that row order for the 341 region F0 tiles and the
  water-bounds rebuild, and the city F0 crop is south-first. City-state EcoMap terrain,
  water-depth, forest, soil and water-table layers keep the same **south-first** row order as F0/`eco.png`
  (a row-reversed terrain EcoMap renders the city mirrored against the region and breaks river
  continuity at the plot boundary); authored deposit masks and static water/oil base layers are
  copied unchanged (see [States](#synthesis-and-entry-plan)).
- **Validation order:** `[rasters] terrain.height` is rejected while validating `city.toml`; a
  supplied per-city height file is rejected while validating supplied city rasters (both
  `height.png` and `height.raster` present is also `retired-city-height`, not `ambiguous-raster`).

**EcoData (`eco.png`) — road cut/fill terrain material.** Optional `regions/<region>/eco.png` is an
RGB8 PNG with the shipped ED lane mapping: **R=soil, G=forest/tree density, B=groundwater** (A=0 →
A8R8G8B8 word `0x00RRGGBB`; shipped donor flat `0x00FF00FF` = R=255/G=0/B=255 soil; authored
`(0,255,0)` = `0x0000FF00` = R=0/G=255/B=0 flat forest, i.e. tree density 255). Exact extents are the fixed **2048² ED field** (`SHARED_ED_GRID` 16×16 tiles × 128²
words = 2048² = 4 m/px at 8 km; fixed like the 4096² F0 field for every region extent — the ED
instance grid is fixed at 341 tiles). Wrong extents → `raster-extent-mismatch`; non-RGB8/wrong depth
or invalid PNG → `raster-format`; `eco.png` + legacy `eco.raster` both present → `ambiguous-raster`
(the `.raster` alias alone is accepted). `region.eco` is the implicit region raster role (parallel
to `region.terrain`, not a `[rasters]`/dictionary role — dictionary v1 stays 11 roles; the existing
raster RuleIds are reused; then-current count 24, current total 30 including `retired-city-height`). Absent `eco.png` = donor flat soil ED
(shipped look; existing trees unchanged). The 6 synthetic examples omit `eco.png`;
`RegionExampleSuperFlat` carries the donor flat-soil `(255,0,255)` (forest/tree density 0). The
engine's terrain shader treats soil and groundwater as the grass/dirt mixture
(`grassAmount = sqrt(soil * groundwater)`) and the green channel as tree density (tree particles
and the per-page top-down forest canopy map): a non-zero `G` therefore authors trees/forest, not a
green grass colour, and on un-stamped region pages the raw ED forest lane is what the canopy bake
reads. A template intended as smooth grass without trees must keep `G=0`; the previous SuperFlat
`(0,255,0)` value was fixed to donor `(255,0,255)`.

**City-state forest/soil/water-table (`0x1D52BE3E` / `0x28F896A4` / `0x0F92DC56`).** For synthesized
(non-EP1) city states, authored `eco.png` also supplies the city's forest (green lane), soil (red
lane) and groundwater/water-table (blue lane) EcoMaps: the
city's box is cropped from the fixed 2048² south-first field in the same south-first row order
(columns stay west→east), finer eco pixels are downsampled to the
16 m/px state grid (`side = extent / 16`; `k × k` 2×2 `sum / 4` passes for `k = 32768 / region
extent`), and each lane byte `v` maps to `min(v × 257, 65534)` (`0 → 0`, `255 → 65534` — the same
`0..=65534` scale as the stock soil `65534` / forest `0` defaults). The crop origin is the nearest
eco pixel boundary to the city's west/north extent edge, so 16 m-aligned `[map]` positions crop
exactly. The blue lane supplies the water-table (`0x0F92DC56`) and static-water (`0xF99E6CEA`) state
maps, so in-city grass `sqrt(soil × groundwater)` matches the region ED field outside the plot;
authored water deposit masks still drive the claim-card water rating (`ClaimRatings::from_city`)
and reach the state water layers only when `eco.png` is absent. Without `eco.png` — or with the
flat donor `(255,0,255)`, which maps to `soil = 65534`, `forest = 0`, `groundwater = 65534` — the
synthesized maps keep the stock defaults; terrain, coal/ore/oil deposits and the other static
layers are unchanged. EP1 Confluence-matched bootstrap states keep their retail
forest/soil/water maps (the rewrite does not override them).

## Rule ids

Every rejection carries a `RuleId` plus a location (`path` or `path:field`). Rule ids are the
public contract cited by logs, the Mods list, the DevTools validator
(`simoder-convert inspect`) and CI; renaming one is a breaking change. Mod-level failures return a
mod error (no region outcomes); region-level failures are per-region `RegionOutcome::Rejected`.

| stable id | `RuleId` | meaning | typical location |
| --- | --- | --- | --- |
| `unknown-field` | `UnknownField` | a TOML key outside the schema (`deny_unknown_fields`) | `mod.toml`, `regions/<r>/region.toml`, `.../city.toml` |
| `unknown-role` | `UnknownRole` | role not in resource dictionary v1 / raster policy v1 | `.../city.toml` `[rasters]`/`deposits`, `region.toml:imageSlots.<role>`, `masks/<kind>.png` |
| `bad-raster-class` | `BadRasterClass` | class outside `{1024, 2048, 4096, 8192}`, non-square raster axes, or a `[rasters]` policy size mismatch | `city.toml:rasterWidth`/`:rasterHeight`, `city.toml:rasters.<role>` |
| `raster-class-mismatch` | `RasterClassMismatch` | declared class is not the one the extent ladder requires | `city.toml:rasterWidth`/`:rasterHeight` |
| `raster-extent-mismatch` | `RasterExtentMismatch` | supplied raster file or decoded block does not have the declared class extents | `.../control.png`, `.../masks/<kind>.png`, `regions/<r>/terrain.png`, `regions/<r>/eco.png` |
| `raster-format` | `RasterFormat` | supplied raster is not a bounded lossless 16-bit greyscale single-channel PNG | raster file |
| `raster-word-range` | `RasterWordRange` | decoded raster word outside `0..=65534` | raster file |
| `retired-city-height` | `RetiredCityHeight` | a city ships a per-city height raster (`height.png`/`height.raster`, or both) or declares `[rasters] terrain.height`; city F0 is derived from the region `terrain.png` | `.../cities/<city>/height.png`, `.../city.toml:rasters.terrain.height` |
| `ambiguous-raster` | `AmbiguousRaster` | both `<stem>.png` (canonical) and the deprecated `<stem>.raster` alias exist for one raster role | `.../control.png`, `regions/<r>/terrain.png`, `regions/<r>/eco.png`, `.../masks/<kind>.png` |
| `disallowed-container` | `DisallowedContainer` | `*.package`, `*.scmod` or `DBPF` magic anywhere in the mod | mod-relative file path |
| `disallowed-egb` | `DisallowedEgb` | any `*.egb` state file anywhere in the mod (for example `region.egb`/`city.egb`); EGB is synthesized from declarations, never an authored mod input | mod-relative file path |
| `retail-name-collision` | `RetailNameCollision` | region or city name collides with a retail region name | `region.toml:name`, `city.toml:name` |
| `legacy-schema` | `LegacySchema` | schema-2 `region.toon` layout or schema-2/3 manifest; migration message, no fallback | `region.toon`, `mod.toml` |
| `role-kind-mismatch` | `RoleKindMismatch` | a known role used in a slot of another kind | `region.toml:imageSlots.<role>`, `city.toml:...` |
| `invalid-extent` | `InvalidExtent` | extent outside `{2048, 4096, 8192, 32768}` m or non-square in v1 | `region.toml:widthMeters`/`:heightMeters`, `city.toml:widthMeters`/`:heightMeters` |
| `invalid-map-position` | `InvalidMapPosition` | `[map].cities` names an unknown/duplicate city, omits a city, has a non-finite coordinate, or its anchor-converted centre is non-finite | `region.toml:map.cities[i].city`, `:map.cities[i].xMeters`, `:map.cities[i].anchor` |
| `invalid-map-box` | `InvalidMapBox` | map box width/height is non-positive, non-finite, **smaller than the city's real extent**, or larger than the region | `region.toml:map.cities[i].widthMeters`/`:heightMeters` |
| `map-position-out-of-bounds` | `MapPositionOutOfBounds` | a city map box (its real extent / effective footprint) extends outside the region extents | `region.toml:map.cities[i].xMeters`/`:yMeters` |
| `overlapping-map-boxes` | `OverlappingMapBoxes` | two city map boxes (their real extents / effective footprints) overlap (touching edges are allowed) | `region.toml:map.cities[i].xMeters`/`:yMeters` |
| `invalid-great-work` | `InvalidGreatWork` | `[[map.greatWorks]]` slot malformed: non-finite coordinate/footprint, non-positive/oversized footprint, out of region, overlapping a city box or another slot, duplicate/colliding id, empty name, more slots than cities, or default site uids outside the EGB site bin | `region.toml:map.greatWorks[i].<field>` |
| `invalid-road-network` | `InvalidRoadNetwork` | `routes.toml` road/portal/edge-marker authoring invalid: malformed/out-of-region road, non-distinct consecutive points, unknown/duplicate portal city, authored portal more than 1 m off the road graph, edge marker off the road graph beyond 512 m, edge marker outside the 0.96 border band, city with no road within 4096 m, portals/edge markers without roads, or roads without `[map]` | `regions/<r>/routes.toml:roads[i].…`, `:portals[i].…`, `:edgeMarkers[i].…` |
| `invalid-road-network` | `InvalidRoadNetwork` | `routes.toml` road/portal/edge-marker authoring invalid: malformed/out-of-region road, non-distinct consecutive points, unknown/duplicate portal city, authored portal on a non-portal-attachable road class or more than 1 m from a portal-attachable road, edge marker off the road graph beyond 512 m, edge marker outside the 0.96 border band, city with no portal-attachable road within 4096 m, portals/edge markers without roads, or roads without `[map]` | `regions/<r>/routes.toml:roads[i].…`, `:portals[i].…`, `:edgeMarkers[i].…` |
| `invalid-trade-routes` | `InvalidTradeRoutes` | `[trade]` authoring invalid: unknown mode/scope/site, field used outside its mode, `auto` + `pairScope="connected"` without roads, non-B pair trade id, duplicate pair/self/link/region-group city, Great Works link without a road network or to a non-road-connected city, or row-consistency failure on a built/decoded table | `regions/<r>/routes.toml:trade…` |
| `invalid-shared-plot` | `InvalidSharedPlot` | `regions/<r>/shared-plot.toml` cannot bind to the validated region: missing `[map]` or `routes.toml`, unknown/duplicate city, missing/duplicate ordered city pair, unknown city or Great Work, mismatched component city, non-finite placement/rotation/`pairZ`, `controlWord1`/`shadowControlWord1` above `0x70`, `tradeFamily` outside `0..=7`, or a Great Work id that does not match `[[map.greatWorks]]` | `regions/<r>/shared-plot.toml` (`:routes` when `routes.toml` is missing) |
| `invalid-manifest` | `InvalidManifest` | TOML syntax, missing field, bad identifier or bad locale key | `mod.toml`, `region.toml`, `city.toml` |
| `region-layout` | `RegionLayout` | declared/discovered region mismatch, folder/name mismatch, missing `region.toml` or no cities | `mod.toml`, `regions/<r>` |
| `duplicate-name` | `DuplicateName` | two declared regions or two cities in a region share a name | `mod.toml`, `city.toml:name` |
| `duplicate-role` | `DuplicateRole` | deposit role listed twice | `city.toml:deposits` |
| `deposit-mask-undeclared` | `DepositMaskUndeclared` | `masks/<kind>.png` names a deposit role not declared in `city.toml` `deposits` | `.../masks/<kind>.png` |
| `unsafe-path` | `UnsafePath` | absolute path, separator, `..`, symlink/reparse point or unsafe asset path | path field / file path |
| `io` | `Io` | filesystem read failure | file path |

## Validator surfaces (single rule source)

The rule table above has exactly **one implementation owner**: `simoder-mods::schema4::load_region_mod`
(parser, strict types, rule ids, locations, messages and lexical region ordering). No surface keeps
a second copy of the rules; the loader, the CLI and any future MCP tool call it and expose its
findings. Finding shape everywhere: stable kebab-case `RuleId`, location (`path` or `path:field`),
human-readable message, and deterministic ordering (mod-level error, or regions in lexical region
name order with valid regions and rejected regions in the same order).

| surface | entry point | findings shape | evidence |
| --- | --- | --- | --- |
| **loader** (startup mount) | `simoder-d3d9` startup loader → `simoder-mods::schema4::prepare_schema4_mods` → `load_region_mod` | `Schema4MountPlan`: `failed_mods` (`FailedMod { mod_id, rule, location, message }`) and validation `failed` regions (`FailedRegion { region_id, failure: RegionFailure::Validation(rejection) }`); logged as `schema4-mod-failed mod=… rule=… location=…` and `schema4-region-failed region=<mod>:<region> reason=validation rule=<id> …` | `crates/simoder-mods/tests/schema4_surface_parity.rs` (loader bridge ↔ validator: valid, retail collision, malformed manifest, bad raster class, undeclared mask, disallowed container, legacy schema, mixed valid+invalid; rule/location/message/order identical) |
| **CLI** | `simoder-convert inspect --mods <schema-4-mod> [--json <report.json>]` in `Simoder-DevTools` | JSON schema `simoder.convert.schema4-inspect.v1`: `mods[].{valid, error:{rule,location,message}?, regions[].{region, valid, error?}}`; exit `0` valid, `1` any rejected region or mod-level error, `2` usage | `Simoder-DevTools/crates/simoder-convert/tests/inspect_schema4_parity.rs` (CLI ↔ validator on 9 shared fixtures incl. mixed valid+invalid: findings, ordering, validity and exit code identical) |
| **MCP** (host-side) | `simoder-authoring-mcp` stdio JSON-RPC 2.0 server in `Simoder-DevTools`: `initialize`, `tools/list`, `tools/call` `region_validate` with `{ "path": "<mod directory>" }` | `tools/call` result: `structuredContent` = the `simoder.convert.schema4-inspect.v1` report (same fields/findings/order as `inspect --json`) plus a top-level `valid` boolean; `content[0].text` = the same JSON; `isError: true` only for unreadable/invalid paths or transport errors (findings are a successful call with `valid: false`) | `Simoder-DevTools/crates/simoder-authoring-mcp/tests/mcp_protocol.rs` (protocol handshake/`tools/list`/`tools/call`, valid + invalid + mixed fixtures: findings equal `load_region_mod` and `inspect_schema4_mods`; readable path errors; bounded lines; read-only tree snapshot) |

Shared parity fixture shapes across the two implemented surfaces: valid, retail-name collision,
malformed manifest (mod-level `invalid-manifest`), bad raster class, undeclared deposit mask,
disallowed container (mod-level), legacy `region.toon` (mod-level `legacy-schema`), unknown role,
and a mixed mod with one valid + one rejected region (lexical order preserved).

**MCP `region_validate` — implemented host-side (option a).** The in-game `Simoder-DevTools-MCP`
crate (`Simoder-DevTools-MCP/crates/simoder-mcp`, a native DevTool `.dll`, ABI v2, `cdylib`) remains game-session routed
and is unchanged. The mod-path tool lives in the new host-side crate
`Simoder-DevTools/crates/simoder-authoring-mcp` (`simoder-authoring-mcp` binary): a stdio
JSON-RPC 2.0 MCP server (`initialize`, `tools/list`, `tools/call`) that takes `{ "path": "<mod
directory>" }` and reuses `simoder_convert::inspect_schema4_mods` (which calls
`simoder_mods::schema4::load_region_mod` — the same validator, no second rule copy). No game
session or Simoder runtime is required; the tool is read-only and bounded (max path
`MAX_PATH_BYTES = 4096`, max request line `MAX_LINE_BYTES = 1 MiB`, symlink/reparse roots rejected
before reading). Run it from a `Simoder-DevTools` checkout:

```powershell
cargo run -p simoder-authoring-mcp --offline
# then send newline-delimited JSON-RPC, e.g.:
# {"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"region_validate","arguments":{"path":"C:\\mods\\example"}}}
```

`structuredContent` is the CLI report contract (`simoder.convert.schema4-inspect.v1`: `schema`,
`validator`, `roleDictionaryVersion`, `mods[].{path,modName,valid,declaredRegions,regions[]…,error?}`
+ top-level `valid`); findings are identical to `simoder-convert inspect --json` and to
`load_region_mod`. `isError: true` is returned only for path/transport errors (missing path, file
instead of directory, symlink root, malformed arguments), never for validator findings.

**CI note.** The `Simoder-Mod-Examples` CI (`.github/workflows/ci.yml`) runs offline Python checks
only (`tests/test_examples.py`, `tests/test_sdk_provenance.py`); it cannot build `simoder-convert`
because the sibling `Simoder-DevTools` checkout and Rust toolchain are not available in that
workflow. The validator CLI run on the examples is documented and scripted there instead:
`python scripts/validate_schema4_examples.py --check-generate` (after building `simoder-convert`
from a sibling `Simoder-DevTools` checkout; see that repository's README). No example CI job was
added, so the workflow cannot break when the sibling checkout is absent.

## Resource-role dictionary v1

Dictionary version **1** (`RESOURCE_DICTIONARY_VERSION`, `RESOURCE_ROLES`). The authoritative
static tables live in
[`simoder-formats::symbol_dictionary`](../../crates/simoder-formats/src/symbol_dictionary/mod.rs);
`schema4/dictionary.rs` delegates its public roles and deposit IDs to that module (ADR-0010:
[canonical symbol dictionary](../architecture/decisions/0010-canonical-symbol-dictionary.md)).
A mod names roles; it never writes `TYPE:GROUP:INSTANCE`.

The canonical symbol dictionary (`SYMBOL_DICTIONARY_VERSION`) is version **2** and is separate
from this role table: `RESOURCE_DICTIONARY_VERSION` stays **1**, so Schema 4 role diagnostics and
derived-cache keys are unchanged. The T3 runtime-extraction resources and properties described
below are canonical symbols in the same single-owner module.

| role | kind | native identity |
| --- | --- | --- |
| `terrain.height` | terrain raster | synthesis-owned |
| `terrain.water` | terrain raster | synthesis-owned |
| `terrain.pollution` | terrain raster | synthesis-owned |
| `city.deposits.coal` | deposit map | state map `deposit.coal` (`0xD779C976`) |
| `city.deposits.ore` | deposit map | state map `deposit.ore` (`0xD74AF22B`) |
| `city.deposits.oil` | deposit map | state map `deposit.oil` (`0x76D10FF2`) |
| `city.deposits.water` | deposit map | claim-card water rating; state water-table layer `0x0F92DC56` when `eco.png` is absent (with `eco.png`, `0x0F92DC56`/`0xF99E6CEA` follow the blue groundwater lane) |
| `ui.thumb` | UI image | synthesis-owned (retail `2F7D0004:0:<fnv1(template_rule)>`) |
| `ui.isometricMap` | UI image | synthesis-owned (same family) |
| `ui.loadingBackdrop` | UI image | synthesis-owned (same family) |
| `ui.browseSellSheet` | UI image | synthesis-owned (same family) |

An unknown role fails closed naming the role and dictionary version. Region/city `icon` fields
are asset paths, not `[imageSlots]` roles; the planner records them as `region.icon` / `city.icon`
roles. `region.icon` keeps the Simoder-owned placeholder TGI; `city.icon` is exported as the
retail claim-card city image (`2F7D0004:0:<fnv1({template}_{uid}_Zoom)>`, see
[Claim-card city image](#claim-card-city-image-template_uid_zoom)); without an authored icon the
planner derives a `city.zoom` entry from `ui.isometricMap` (fallback `ui.thumb`/
`ui.browseSellSheet`). `terrain.height`, `terrain.water`,
`terrain.pollution`, `deposits.ore` and `deposits.oil` are the data-raster policy family; in the
Schema 4 city `[rasters]` table, `terrain.height` is retired and rejected with
`retired-city-height` (`terrain.water`, `terrain.pollution`, `deposits.ore` and `deposits.oil`
remain accepted policy roles). The supplied-file reader in v1 covers `masks/*.png`
(`deposits.*`) and the region `terrain.png` (which derives every city's `terrain.height` F0);
`terrain.water`/`terrain.pollution` have no supplied-file reader yet (derivation open).

### T3 runtime-extraction symbols (canonical v2)

The T3 extraction inputs are canonical symbols in
[`simoder-formats::symbol_dictionary`](../../crates/simoder-formats/src/symbol_dictionary/mod.rs):

- `prop.resource.cape_trinity.*` names the fourteen neutral region props read from installed
  `SimCity_RegionTerrain0.package` group `0xC2A9C48F` (retail CapeTrinity): `ore_brushes`,
  `forest_brushes`, `terrain_editor`, `soil_brushes`, `desirability_brushes`, `tessendorf_water`,
  `heightmap_brushes`, `region_descriptor`, `forest_map_min_max`, `desirability_two_brushes`,
  `oil_brushes`, `coal_brushes`, `water_table_brushes`, `grass`.
- `prop.region_brush.effect_keys`, `effect_transforms`, `effect_time`, `effect_seed`,
  `effect_intensity`, `target_heightmap`, `resolution` and `map_type` name the brush/effect fields
  read from those props; `effect_keys`, `effect_transforms`, `effect_time` and `effect_intensity`
  are the four instance-scoped arrays emptied by neutral extraction.
- `prop.region.forest_map_min_max`, `prop.region.height_half_range`, `prop.region.sea_level` and
  `prop.region.full_extent` name the verified forest-bounds table and descriptor scalars.

`type.egb_state` names the `0x08068AED` state type. The three EP1 state-template TGIs
(`08068AED:EE6D27AF:031BDB89`, `08068AED:DACB5A49:031BDB87`, `08068AED:DACB5A49:7439CB9C`) and
the unverified inner hashes (for example `D2F669EC`, the unnamed `2FFD7EED`/`FD3D2ED9` tuning
fields, and descriptor subresource keys) remain raw-hex low-level inputs: `RESOURCE_SYMBOLS` is
PROP-only and there is no state-template resource category yet (FIN-05 gap).

### Hex→name reference (SimCityPak community translations + pinned evidence)

Role ids and `TYPE:GROUP:INSTANCE` values above are the contract; this table is a **documentation-only**
name reference, never parsed from manifests. Sources are marked:
**SimCityPak** = the community-maintained static SQLite name database shipped with SimCityPak 0.4.0.0
(`database_main.s3db`: 25 FileTypes, 11 Groups, 11,321 Instances, 464 Properties; no game-build
hash/version; user-extensible `database_user.s3db`; not read from game resources); **Simoder**
= names pinned by our retail evidence (ignored investigation evidence probes of RT0/RT1/EP1/Game) where
SimCityPak has no entry. "—" means the hex is absent from SimCityPak (unknown there; do not guess).
SimCityPak names are translated only as reference: their semantics are unverified against a build,
and the database is **not bundled** (no license/attribution file ships with the local install; any
future import needs upstream license/attribution review —).

| Hex | Kind | Name (source) | Notes / our pinned use |
| --- | --- | --- | --- |
| `03E421F0` | type | Greyscale Map (16-bit) — SimCityPak | F0 tiles and city F0 payload |
| `03E421ED` | type | Greyscale Map (32-bit) — SimCityPak | ED tiles (SimCityPak name; our ED payload is the flat donor lane) |
| `0A98EAF0` | type | JSON File — SimCityPak | region declaration metadata; locale table (`0A98EAF0:02FABF01:<fnv1(template)>`) |
| `00B1B104` | type | Property File — SimCityPak | region props, template bindings, city list |
| `67771F5C` | type | Javascript File — SimCityPak | the two framework-owned global UI registries (not emitted) |
| `2F7D0004` | type | PNG File — SimCityPak | `ui.*` artwork / icon image TGIs |
| `0469A3F7` | type | C++ File — SimCityPak | UI template TGIs recognized in the retail inventory (not emitted by v1) |
| `08068AED` | type | — (Simoder: EGB state) | city/region state EGB entries; not in SimCityPak FileTypes |
| `08068AEE` | type | — (Simoder: routes) | region route-map entries; not in SimCityPak FileTypes |
| `4529F96F` | instance | Template — SimCityPak | region declaration metadata (`0A98EAF0:<catalog>:4529F96F`) |
| `2B9C480C` | instance | CITIES — SimCityPak | city-list payload (`00B1B104:<cityListGroup>:2B9C480C`) |
| `8238C400` | instance | 2k_terrain_ground — SimCityPak | constant city F0 instance (`03E421F0:<cityEnv>:8238C400`) |
| `6F9F6AB3` | instance | kMapIDSoilLayer — SimCityPak | constant key in the city-list `9F2F9B65` array (`Key(6F9F6AB3, type 0, group D7EF2862)`) |
| `prop.resource.region_descriptor` (`51E7A18D`) | instance | REGION — SimCityPak | region descriptor prop (`00B1B104:<regionGroup>:51E7A18D`) |
| `prop.resource.region_environment` (`494F8678`) | instance | environment — SimCityPak | region/city environment prop (`00B1B104:<regionGroup>:494F8678`) |
| `prop.resource.region_water_bounds` (`6E741C4C`) | instance | heightmapminmax — SimCityPak | region prop (same 16-instance set as `51E7A18D`) |
| `prop.resource.cape_trinity.tessendorf_water` (`2FFD7EED`) | instance | TessendorfWater — SimCityPak | region prop |
| `prop.resource.cape_trinity.terrain_editor` (`0A20698B`) | instance | Terraineditor — SimCityPak | region prop |
| `prop.resource.cape_trinity.heightmap_brushes` (`3BABB8DB`) | instance | brushes — SimCityPak | region prop |
| `prop.resource.cape_trinity.forest_map_min_max` (`59504252`) | instance | forestmapminmax — SimCityPak | region prop |
| `prop.resource.cape_trinity.ore_brushes` (`02843A04`) | instance | oreecomapbrushes — SimCityPak | region prop |
| `prop.resource.cape_trinity.forest_brushes` (`06F082FB`) | instance | forestecomapbrushes — SimCityPak | region prop |
| `prop.resource.cape_trinity.soil_brushes` (`196FC73D`) | instance | soilecomapbrushes — SimCityPak | region prop |
| `prop.resource.cape_trinity.desirability_brushes` (`277BD429`) | instance | desirabilityecomapbrushes — SimCityPak | region prop |
| `prop.resource.cape_trinity.desirability_two_brushes` (`6682666B`) | instance | desirabilitytwoecomapbrushes — SimCityPak | region prop |
| `prop.resource.cape_trinity.oil_brushes` (`9B2BB418`) | instance | oilecomapbrushes — SimCityPak | region prop |
| `prop.resource.cape_trinity.coal_brushes` (`AD03BA05`) | instance | coalecomapbrushes — SimCityPak | region prop |
| `prop.resource.cape_trinity.water_table_brushes` (`AE71A653`) | instance | Watertableecomapbrushes — SimCityPak | region prop |
| `prop.resource.cape_trinity.grass` (`FD3D2ED9`) | instance | grass — SimCityPak | region prop |
| `deposit.coal` (`D779C976`) | instance | kMapIDCoalDeposit — SimCityPak | dictionary `city.deposits.coal` state map (cross-check) |
| `deposit.ore` (`D74AF22B`) | instance | kMapIDOreDeposit — SimCityPak | dictionary `city.deposits.ore` state map (cross-check) |
| `8BC81EC2` / `6E3E5FA6` / `7631505B` / `8DD2FE42` / `B37AC9DD` | instance | 2k_terrain_zeros / 2k_terrain_coaldeposit / 2k_terrain_oredeposit / 2k_terrain_oilreservoir / 2k_terrain_Region — SimCityPak | retail terrain-layer map instances; exact mapping to emitted F0 layers is **not pinned** (open) |
| `7439CB9C` | instance | — (Simoder: region state) | region state instance (`type.egb_state` `08068AED:<catalog>:7439CB9C`) |
| `F9B19BD3` | instance | — (Simoder: routes instance) | empty route-map payload key (`08068AEE:<catalog>:F9B19BD3`) |
| `031BDB87`, `031BDB86`, `031BDB89`, `031BDB88`, `021BDA2E`, `021BDA2F`, `021BDA2C`, `021BDA2D`, `021BDA2A`, `021BDA2B`, `021BDA28`, `021BDA29`, `021BDA26`, `021BDA27`, `051BDEE7`, `051BDEE6` | instance | — (Simoder: per-city state pool) | `RETAIL_CITY_STATE_INSTANCES` (T8; single-city uses index 0) |
| `6BEC5DFF`, `95F4AEF0`, `A53A3CF6`, `77FA899E`, `D7EF2862`, `6E741C4C` | group | — (Simoder: region/catalog/template groups) | derived FNV-1a groups (`region`, template binding, city list, catalog/template, city-list key group, water bounds); SimCityPak `Groups` holds only eleven small-id menu/UI/region-name rows (Menu Item, User Interface, Descriptors, Agent Type Descriptor(?), LittleGorge, EdgeWaterBay, Tundra, Confluence, Sawyer, Tutorial, LakeshoreTies) and none of our hashed groups |
| `prop.city_list.uids` (`0543BC96`), `prop.city_list.environments` (`16B7B1EF`), `prop.city_list.constant_key` (`9F2F9B65`), `prop.city_list.zero_float` (`C0B13E7E`), `prop.city_list.positions` (`F01DE4B1`), `prop.region.numeric_id` (`4EE97F5B`), `prop.region.visible_size` (`5E3D16DF`), `FB7A85A0` (unmapped), `prop.binding.routes` (`19F5C77C`), `prop.binding.state_keys` (`46066280`), `prop.binding.city_uids` (`46066281`), `prop.binding.template_metadata` (`F240A8CA`), `prop.binding.sentinel_key` (`F9F3E7BE`) | property | — (Simoder evidence names) | city-list arrays (uids / envs / keys / flags / positions), region descriptor numeric id / visible size / city-list key, binding routes/state/uid/metadata/sentinel keys; **none** of our pinned property hashes is in SimCityPak `Properties` |

Coverage of the v1 plan/recognized identities: SimCityPak names **7 of the 9** types we emit or
recognize (`03E421F0`, `03E421ED`, `0A98EAF0`, `00B1B104`, `67771F5C`, `2F7D0004`, `0469A3F7`) and
state/routes types are absent; of our emitted/recognized instances it names the 5 core ones
(`4529F96F`, `2B9C480C`, `8238C400`, `6F9F6AB3`, `51E7A18D`/`494F8678` plus the 16 region-prop
instances) but none of the city-state pool, region-state, routes, pool groups or any of the 13
pinned property hashes. Adoption for now: names are **reference only** in this table; dictionary v1
is frozen for this reference table, while the separate canonical symbol dictionary is v2 and
carries the T3 runtime-extraction symbols above from pinned game-data/OpenSCP evidence (no
SimCityPak data is imported). Unknown TGIs still stay hex (fail-closed). A future broader pass may
attach these reference names as documentation metadata after a license/attribution review and a
build/version pinning decision (research note: ignored investigation evidence).

## Deposit masks, claim amounts and rating input

- Optional `cities/<city>/masks/<kind>.png` files (`kind` ∈ `coal`, `ore`, `oil`, `water`)
  declare deposits; each mask inherits the T3 format and must have the city's authored class.
- `CitySource::deposit_amounts` carries per-layer raw statistics (`total`, `nonzero`, `cells`,
  `max`, `mean`, `coverage_percent`); `CityDeposits::claim_amounts` lists only layers with a
  non-zero amount (a maskless city shows no amounts).
- `RatingInput` (`DepositAmounts::rating_input` / `CityDeposits::rating_inputs`) is the raw tuple
  for the retail **Claim City** `0..=5` rating boundary. The retail rating formula is **not**
  reverse-engineered here; extraction stays vanilla and the integer `0..=5` mapping belongs to the
  UI/catalogue boundary. A layer with `total == 0` has no amount (rating `0`).
- In the synthesized package deposit maps live inside the city state EGB (state map ids above),
  not as standalone entries; a mask's eco-side map comes from the authored class raster by the
  pinned `2×2 sum/4` downsample (`masks_downsample`; 8 km: class `1024 → eco 512`).
- **Claim-card ratings overlay **: the retail Claim City card reads
  only the launcher/game UI registry `simcity.kRegionalDefaultCityInfo` (`0..=3` strings per
  resource), which has no row for custom templates. The host keeps only the raw data provider
  (`region_engine::claim_ratings`): at the Schema 4 mount the loader records one raw template row
  per applied region with the template name, raw region/city locale keys, allocated city uid, the
  four resource ratings, the ADR-0004 icon footprint and the Card's rail/shipping access flags.
  A rating is `DepositAmounts::claim_rating` — `0` for no layer or `total == 0`, otherwise
  `round(3 × mean / 65534)` clamped to `1..=3` (a flat full mask is `3`; a sparse/varied mask is
  `1`/`2`). This is a documented Simoder projection, not the retail formula. Access is derived from
  region data: `rail` when an authored `[[rail]]` path intersects the city plot (region-map centre
  expanded by the city's declared extents) and `shipping` when an authored `[[waterways]]` path
  intersects it (`region_engine::claim_ratings::city_transport_access`); no city name is
  special-cased and a region with no roads/map keeps both false.
  The host publishes that raw payload in the UI sync packet's `claimOverlay` field (bounded
  template/city caps: `SIMODER_CLAIM_OVERLAY_MAX_TEMPLATES` sets the template cap, default 256,
  clamped to `1..=4096`, and at most 4096 city rows are retained; omitted on retail/Vanilla
  runs). **Simoder-Base UI owns the presentation**:
  `ui/src/applicator/anchors/claim-overlay.ts` composes the `<template>.json!0x…` locale references,
  the retail row shape, `regionLoadingImage` (`{template}_LoadingBackDrop.png`, the filename the
  loading screen passes verbatim to `SetWindowImage`), and merges the row into
  `simcity.kRegionalDefaultCityInfo` on each sync tick. Retail rows are never overwritten (a key is
  assigned only when absent or stamped with the Base overlay marker), a missing registry fails
  closed without throwing, and a missing/empty payload is a quiet no-op.
  The same Base application repairs a missing `mRegionData.mCityDefaultData` (the game UI reads the
  row at `ReceiveRegionData`; a region data response can arrive before the custom row exists on the
  page) from the merged row for `mRegionTypeName`, so region-view names and city switching survive
  a page replacement. **Residual:** the region-map city icon footprint/art/zoom adapter
  (`region_engine::map_icon_scale`) is still injected by the host through the generic EAWebKit
  evaluation primitive; moving that adapter into Base UI is the BND-07 follow-up.

## Derived cache

Derived artifacts are never authoritative and never distributed; the source tree is the only
input.

- **Layout**: `<mods>/cache/regions/<mod-id>/<cache-key-digest>/` containing only `manifest.json`
  (`DERIVED_MANIFEST_FILE_NAME`) — the cache is **receipt-only**: the derived DBPF package is
  synthesized in memory and is never persisted as a `.package`/`.scmod` file. The directory leaf is
  the full `CacheKey::digest_hex`, not the bare source digest, so a synthesis-contract change gets a
  fresh directory. The writer re-derives the planned directory and refuses mismatch, escapes,
  symlinks/reparse points and anything outside the mods directory
  (`cache_writer::write_mounted_region_cache`).
- **Cache key** (`CacheKey`): `source_tree_digest` + `SYNTHESIZER_REVISION`
  (`schema4-synthesis-v15`, covering the T8 multi-city slice, the v3 claim-card city image, the
  T14 authored-road EGB synthesis with junction-split path sets, the 16 km claim-map
  normalization + `ui.isometricMap`-derived claim-card Zoom, city Global Resource Bin Table
  deposit tiers (`HasCoal`/`HasOre`/`HasOil`) and region plot-anchor deposit bins,
  per-city environment map indices and the derived region group/env, the T2 cache/overlay split
  with overlay-delivered state entries and receipt schema v4 (receipt-only derived cache), the
  removal of the authored `.egb` input surface (`disallowed-egb`), and `v11`: the shared-plot
  region-unit builder + declaration-aware anchors, authored-height terrain EcoMap, derived
  water-depth/static water-oil base layers, the edge-marker placement fix, the road/rail/water
  transport network emission, and the Confluence EP1 bootstrap city states + anchor ratings;
  `v12`: road-authored region plot anchors + plot auxiliaries and per-city plot-anchor `z`;
  `v13`: optional `[[map.cities]] anchor` modes and region-spaced city-state `DATA_VIEW`
  (`0x9085E5AC` at the city centre);
  `v14`: per-city `height.png`/`[rasters] terrain.height` removed — city F0, state terrain
  EcoMap, `anchor_z` and MetaData `map.cities[].z` derive from the region `terrain.png` at the
  city's `[map.cities]` position; `v15`: city-state EcoMap terrain, water-depth, forest and soil
  layers stored south-first, matching F0/`eco.png` and the region river/relief) +
  `RASTER_POLICY_VERSION` +
  `RESOURCE_DICTIONARY_VERSION` +
  **allocation binding** (`allocation=cities=<name>:<env>:<uid>;…`, `SynthesisBinding::cache_string()`
  via `CacheKey::for_source_with_allocation`). The source digest covers every regular file under
  the mod directory in sorted relative-path order (path, byte length, content), so editing any
  raster, mask, TOML or image changes the key; the allocation field makes an allocated env/uid
  change re-synthesize even when the source tree is unchanged; no timestamp, clock, environment or
  absolute path participates.
- **Manifest receipt** (`manifest.json`, schema `simoder.region-cache.v4`): schema, source digest,
  cache key, revisions, **`allocation_binding`** (the per-city allocated env/uid the package was
  built for; the same value also enters `cache_key`), the digest/size of the in-memory derived
  package (metadata only; no package bytes are stored), planned entries (role, TGI, size, SHA-256)
  and derived-capable artifacts with supplied/derived digests.
- **Invalidation**: changing any source file, policy/dictionary/synthesizer revision or the
  allocation binding changes the cache key and therefore the directory; the writer does not delete
  old key directories (cleanup is manual/open). Existing entries are idempotent: matching receipt
  bytes are not rewritten (a cache hit). A missing receipt is completed by a later mount.
- **Stale receipt vs foreign conflict**: under the same key, an existing `manifest.json` that parses
  as a `DerivedManifest` with our schema, source digest and cache key but differs from the expected
  receipt is a stale receipt of our own (an older synthesis output whose revision was not bumped, or
  an interrupted replacement); the writer replaces it cleanly (atomic receipt write) and the region
  applies without a manual cache delete. A retired v3 receipt of ours under the same key is healed
  the same way, deleting the retired `region.package` only when it matches that v3 receipt's own
  digest/size; a `.package` that cannot be proven ours is left untouched and reported as a
  fail-closed `Conflict`. Any other differing payload — an unparseable/foreign receipt, a different
  schema/source/key, or a corrupt payload — stays a fail-closed `Conflict` (expected/actual digests)
  and is left untouched; remove the conflicting files to recover. An older-layout directory (for
  example a bare source-digest leaf from before cache schema v2) is simply ignored by the new key.
- **Supplied vs derived**: when a normally derived artifact is authored (`control.png`,
  `terrain.png`), `compare_supplied_with_derived` reports a digest disagreement instead of
  silently preferring either side.

Region-list slots and allocation pins are **not** in this cache: they live in the runtime state
directory (`region_slots.toon`, `allocation-state.toon`; see [Allocation](#allocation-slots-environments-uids-box-slots)).

## Allocation (slots, environments, uids, box slots)

A Schema 4 mod declares names and geometry only; slots, city environments, city uids and box
slots are Simoder-owned and allocated deterministically (`schema4/allocation`). A map normally gets
[numbers from its names](#numbers-from-the-names); the table shows the local numbers that it gets
otherwise.

| identity | space | allocation |
| --- | --- | --- |
| region-list slot | `0..=14` retail reserved (`RETAIL_REGION_SLOT_COUNT = 15`) | from `FIRST_CUSTOM_REGION_SLOT = 15` upward, capped at `MAX_CUSTOM_REGION_SLOT = 0x000F_FFFF` |
| city `environment` group | retail env ids reserved | unique per city from `SIMODER_ENVIRONMENT_BASE = 0x534D0000` |
| city uid | reserved internal-unit namespace; low box ids stay below the native region-view clamp | unique per city in the low region-view box range from `REGION_VIEW_BOX_UID_BASE = 1026` (or `SHARED_PLOT_LOW_UID_BLOCK_END = 16384` in a batch containing a shared-plot region), up to `REGION_VIEW_BOX_UID_LIMIT = 1_000_000`; legacy high pins (`0x534D0000+`) are preserved |
| city box slot | `1026..=1041` retail reserved | per region from `FIRST_CUSTOM_BOX_SLOT = 1042` upward |

Order is **activation order, then manifest id, then region name**; cities inside a region are
ordered by name. Allocations are per region: one mod declaring several regions receives independent
allocations and no region shadows another. Box slots are per region; region slots, environments and
uids are globally unique across the batch (a shared-plot region reserves
`[1024, SHARED_PLOT_LOW_UID_BLOCK_END)` for its table, so other regions start their low uids at
`SHARED_PLOT_LOW_UID_BLOCK_END`).

### Numbers from the names

The game needs numbers for a region and its cities. Online play needs every PC to give a map the same
ones, whatever other maps it has, so they follow from the region name and the city names.

- A number is `start + SHA-256("simoder-region-numbers-v1/<region>/<item>") mod size`, with the first
  eight bytes of the hash read big-endian. `<item>` is `region` (region slot,
  `16384..0x000F_0000`), `city/<name>` or `great-work/<index>` (uids, `100000..1000000`). When two
  items of one map get the same uid, the later one takes the next; cities by name come first. A
  city's environment is `0x5350_0000` plus its uid, and its box slot is its uid.
- **Some maps get local numbers instead**, from the table above, and can differ between PCs:
  - a map that this PC numbered before in another way; cities people already play stay as they are;
  - a map that needs a number that another map on this PC has, also one that was removed. For two maps
    with ten uids each the chance is about 1 in 9,000;
  - a map with `shared-plot.toml`. Add that file before the first release: a PC that already gave
    the map numbers from its names refuses it (`shared-plot-uid`).
- Local numbers are stored too, so a city or map that is added later doesn't move existing cities or
  Great Works (a shared plot's Great Work follows its city count). A map with `shared-plot.toml` needs
  fixed uids from 1026 up, so a PC where local maps already have those refuses it
  (`shared-plot-uid`). An older Simoder version doesn't know the stored Great Work uids and gives those sites
  new ones when it runs after this version.
- A city name can't start with `great-work.` (`invalid-manifest`).
- The log line `schema4-region-mounted` ends with `numbers=name` or `numbers=local`. A server must
  still compare the numbers and the map itself: two unrelated maps with the same names get the same
  numbers.
- After a release, don't change the names of the region and cities or the order of the Great Works.
  A city that is added later doesn't change the others, unless two uids of the map clash.
- Whether the game accepts region slots and uids this high in every situation has not been tested.

### Conflicts and persistence

Conflicts are explicit and **first-wins**: the earlier claim keeps its allocation and stays active;
the losing region is `Failed` with a typed `AllocationConflict` (winner, loser, contested id, both
resolutions). `ConflictKind` ids: `region-name`, `retail-name`, `retail-slot`, `region-slot`,
`region-slot-range`, `box-slot`, `environment`, `city-uid`, `uid-range`, `shared-plot-uid`.
Retail-name, retail-slot, `region-slot-range` and `shared-plot-uid` collisions have no winner (the
region is refused; the retail position stays untouched). Nothing is silently remapped into a retail
range and no retail environment/uid/box is ever written. The report line is
`region-framework regions=<n> slots=<n> conflicts=<n>`.

**Reserved internal EGB unit-uid namespace:** `0x6000_0000..=0x7FFF_FFFF` is never allocated as a
city or Great Work site uid (`uid-range` when pinned there). It holds the EGB unit uids that are not
site uids (region auxiliaries/pair markers and city telemetry, controller, trade links, portals and
edge markers): each region slot owns a 512-uid block, region-state internal uids at
`0x6000_0000 + slot * 512 + 0..256` and city-state internal uids at `+256..512`. The mount path
passes the allocated region slot in `SynthesisBinding::region_slot` and rebases those internal uids
after table construction; site uids and every site bin stay unchanged, and `next_uid = max(uid) + 1`.
This is required because the game retains region-state unit uids across region switches: when a
second region's region unit reuses a uid from the first region (previously the old
`max(site uid) + 1` allocation ran into the next region's allocated city uids), the second load
fails with `SC_CITY_LOAD_FAILED_ERROR 102` before any city instance opens. Default-binding callers
without a region slot keep the legacy `max(site uid) + 1` internal allocation (fixtures/tests only).

Persistence:

- `region_slots.toon` (runtime state dir) is the slot owner: `region,slot` lines ordered by region
  id. A pinned free slot is kept; a stored retail slot is migrated to a free custom slot; a slot
  held by another region is reported as `SlotTaken` and the region is reassigned by the existing
  slot policy.
- `allocation-state.toon` (runtime state dir; schema `simoder.schema4.allocation-state.v1`, strict
  TOON, `deny_unknown_fields`) pins `environments`, `cityUids` and `boxSlots` as
  `"<region>/<city>" → id` maps. `cityUids` also has the Great Work uids of maps without a shared
  plot, as `"<region>/great-work.<index>"`. Region slots are **not** stored there (they stay
  with `region_slots.toon`). Writes are atomic and changed-only.
- Unreadable `region_slots.toon` → one error, nothing is assigned/applied. Unreadable or malformed
  `allocation-state.toon` → one error; the schema-4 batch is skipped (no assignment), legacy
  declarations still apply and the bad file is not overwritten.

### Allocated identity threading into synthesis

The synthesis identity is the **allocated** per-city environment and uid, not the shipped donor
identity. `SynthesisBinding`/`CityBinding` (per city: `city`, `environment`, `city_uid`) is
threaded through `plan_region_with_binding` / `synthesize_region_with_binding`; the mount path
feeds the allocation report's values (`MountedCity.environment` / `MountedCity.city_uid`), while
`plan_region`/`synthesize_region` default to the canonical bases (`SIMODER_ENVIRONMENT_BASE` /
`REGION_VIEW_BOX_UID_BASE`, `+ city index`; Great Work uids follow the default low allocation,
shared-plot at `1024 + N + 3`). The same values are written consistently:

| artifact | allocated value |
| --- | --- |
| synthesized city state (`city.egb`) header | `environment = allocated city env` (e.g. `0x534D0000`), `next_uid = 1063` |
| city F0 height entry (`03E421F0:<env>:8238C400`) | group = allocated city env |
| city environment prop (`00B1B104:<env>:494F8678`) | group = allocated city env |
| city-list property (`0543BC96…`) | env + uid = allocated city env/uid |
| template binding (`00B1B104:95F4AEF0:…`) | uid = allocated city uid |
| region declaration `map.cities[].uid` | allocated city uid (decimal string) |
| region state (`7439CB9C`), region env prop, region F0/ED tiles | region state header env and region-scope TGI group = derived region group (`fnv1_lower(region_numeric_id)`; `0x6BEC5DFF` for the shipped identity); catalog group unchanged |

**Region-scope group is the derived region environment `RetailTemplate::region_group` =
`fnv1_lower(region_numeric_id)`.** Every region-scope entry uses that per-region group: region F0
tiles (`type.raster16` `03E421F0:<regionGroup>:<instance>` ×341), region ED tiles (`type.raster32`
`03E421ED:<regionGroup>` ×341), the 14 runtime neutral region props + generated flat-5696 water
bounds + region env prop (`type.prop` `00B1B104:<regionGroup>:*` ×16), and the region descriptor
(`prop.resource.region_descriptor` `00B1B104:<regionGroup>:51E7A18D`). The region state TGI stays
catalog-keyed (`type.egb_state` `08068AED:<catalog>:7439CB9C`) with header env `<regionGroup>`. This matches the retail invariant that a region's site-0 EGB
header environment equals the unique region group of its F0/ED tiles and props (15/15 EP1
regions). The shipped OpenSCPHalfCoast identity (`1840525230`) hashes to `0x6BEC5DFF`
(`fnv1_lower("1840525230")`); `for_region("superflat")` derives numeric id `"3877869323"` and
group `0x99305B2D`, and `for_region("confluence-s4")` derives `0xA6EBE957`. The fixed
`REGION_STATE_ENVIRONMENT` (`0x6BEC5DFF`) is only the shipped/donor identity constant, not the
region group for other regions: a single shared donor group let the first mounted flat package
shadow every other region's terrain (multi-region collision). The region descriptor numeric
id (`prop.region.numeric_id` `0x4EE97F5B`, String8) carries the schema-4 numeric id (`fnv1a_32(slug)` decimal for custom
regions); the shipped-identity parity path constructs `RetailTemplate` explicitly with template
`OpenSCPHalfCoast`, slug `openscp_halfcoast` and numeric id `1840525230`, so its group stays
`0x6BEC5DFF`; catalog/declaration, city-list, binding, city environment/uid derivations are
unchanged.

 live crash fix (fresh city saved its state with the shipped donor env
`0xE11F2425` → `state-header reject code=102 unknown-state-environment` → retail fallback → native
crash `0xC0000005`): the fresh city's saved state header now declares the allocated env that the
loader registered, so save/load resolves the same 8 km profile. The shipped-identity parity path
(explicit shipped `RetailTemplate` identity, env `0xE11F2425`, uid `1026`, `encode_donor_city_state`)
is preserved byte-exact for the shipped package anchors. The binding is part of the cache key and
receipt (`allocation_binding`), so env/uid changes re-synthesize; v1 threads the single-city
binding end-to-end (multi-city binding is per-city in the declaration/plan builders, package
emission still gated).

## Synthesis and entry plan

`plan_region` / `synthesize_region` turn a validated region into a deterministic entry plan and a
DBPF v3 package (shared overlay writer `simoder-formats`), plus digests and the cache receipt.

**Runtime game-data inputs (T3, 2026-12-23).** Region synthesis reads installed game data at
plan time; no donor assets are embedded. Shipped-shape state blocks come from `SimCityDataEP1.package`
(`08068AED:EE6D27AF:031BDB89` base records for the 12 base city-unit families plus two generated
`0x22DD0345` edge markers; the trailing 19,844-byte city/region stock tails from
`08068AED:DACB5A49:031BDB87` / `:7439CB9C`). The 15 region-prop entries are 14 neutral props
extracted from `SimCityData/SimCity_RegionTerrain0.package` (`00B1B104:0xC2A9C48F:*`) plus the
generated flat-5696 water-bounds map. Missing or incomplete data fails closed with typed errors
(`SynthesisError::State(StateError::GameDataUnavailable)`, `SynthesisError::RegionProps` /
`RegionPropError::Unavailable`, `SynthesisError::Ep1CityBootstrap`) naming the missing TGI and scanned
directory. The derived cache stays receipt-only: no `.package`/DBPF bytes are persisted.

Entry roles, in canonical `(role, city)` order:

| role | origin | TGI |
| --- | --- | --- |
| `region.declaration` | synthesized metadata JSON | retail template metadata (`0A98EAF0:<catalog>:4529F96F`) |
| `region.state` | synthesized 128² v17 EGB (gzip; env = derived region group) | retail region state (`08068AED:<catalog>:7439CB9C`) |
| `region.routes` | authored/derived `08068AEE` trade table from `routes.toml` `[trade]`/connectivity (12 zero bytes when no routes are authored; see [Trade routing table](#trade-routing-table-08068aee)) | retail routes (`08068AEE:<catalog>:F9B19BD3`, bound by template property `0x19F5C77C`) |
| `city.declaration` | synthesized metadata JSON | Simoder-owned `SMRW`/`SMOD` placeholder |
| `city.egb` | Confluence-layout shared-plot regions: runtime EP1 bootstrap city state rewritten with the allocated city identity and declared terrain/mask overrides; otherwise synthesized at the city's extent (gzip; 8 km donor-shape anchor; side-generic and road-authored tails) | retail city state (`08068AED:<catalog>:031BDB87`, single-city; EP1 Confluence bootstrap `0xEE6D27AF` instances `031BDB87`/`031BDB86`/`031BDB89`/`031BDB88`/`021BDA2E`) |
| `terrain.height` | derived city F0 payload from the region `terrain.png` crop at the city's `[map.cities]` position (flat `5696` without terrain) | retail city F0 (`03E421F0:<cityEnv>:8238C400`, single-city) |
| `terrain.control` | supplied `control.png` (absent: derived artifact only) | Simoder-owned placeholder |
| `region.terrain.<INSTANCE>` × 341 | `terrain.png` → `f0_pyramid` tiles | retail F0 tiles (`03E421F0:<regionGroup>:<instance>`, `SHARED_TILE_GRID` layout; derived `RetailTemplate::region_group`, `0x6BEC5DFF` for the shipped identity) |
| `region.ed.<INSTANCE>` × 341 | authored `eco.png` → fixed 2048² field → ED tiles; absent = donor ED payload (`ed_tile_bytes`) | retail ED tiles (`03E421ED:<regionGroup>:<instance>`, `SHARED_ED_GRID` layout) |
| `ui.thumb`, `ui.isometricMap`, `ui.loadingBackdrop`, `ui.browseSellSheet`, `region.icon`, `city.icon`, `city.zoom` | supplied PNG pass-through (`city.zoom` is derived: a 350×245 crop of `ui.isometricMap`, or a resized `ui.thumb`/`ui.browseSellSheet` fallback) | `ui.*` retail PNG TGIs for the four UI slots; `city.icon`/`city.zoom` → the retail claim-card city image (`2F7D0004:0:<fnv1({template}_{uid}_Zoom)>`); placeholder for `region.icon` |
| `locale.<tag>` | merged `locale/<tag>.toml` layers | retail locale table (`0A98EAF0:02FABF01:<fnv1(template)>`) |

Community-translated names for these TGIs/instances (with sources and coverage) are in
[Hex→name reference](#hexname-reference-simcitypak-community-translations--pinned-evidence).

Retail identity is derived by `RetailTemplate` (`for_region(name)` policy: template = region name,
slug = sanitized region name, region id = region name; the shipped `OpenSCPHalfCoast` /
`openscp_halfcoast` / `1840525230` were authored separately). Roles without a pinned standalone
retail TGI use the Simoder-owned `SMRW`/`SMOD` placeholder (instance = first four SHA-256 bytes of
the role). City-scoped donor TGIs are emitted per city (T8): `terrain.height` is
`03E421F0:<cityEnv>:8238C400` (constant instance, one per allocated city environment),
`city.egb` is `08068AED:<catalog>:<pool[i]>` (pinned per-city state pool for multi-city;
single-city = `031BDB87`), each city has its own `00B1B104:<cityEnv>:494F8678` environment prop,
and the multi-city template binding/city list carry every city's state key/uid/environment/
region-map position. Each city also carries its claim-card city image (`city.icon` when authored,
else `city.zoom` derived from the region `ui.isometricMap`, with `ui.thumb` /
`ui.browseSellSheet` as resized fallbacks) under the retail `<template>_<uid>_Zoom` TGI; only
`region.icon` remains a placeholder `UiImage` entry.

Families:

- **F0 region terrain** (`terrain.png` authored): the fixed `4096²` L16 authored field is
  south-first and encoded row-preserving into 341 tiles (`SHARED_TILE_GRID`; mip0 = grid, coarse
  level `l` = `grid ^ (4-l)`), verified byte-for-byte against the shipped package, and the
  water-bounds table is rebuilt from the same field. The authored south-first field also derives
  each city's F0 payload, state
  terrain EcoMap and plot-anchor elevation (see [City height from region terrain](#city-height-from-region-terrain-r6c)).
  If `terrain.png` is absent, `region.terrain` is recorded as a derived artifact
  (`schema4.region-terrain.v1`), the region F0 family is **not emitted** in v1 (the plan then has
  341 ED tiles + region/city entries; derived region F0 synthesis is open), and every city F0
  falls back to the flat `5696` field (`anchor_z` `-846`).
- **ED ground-field / terrain material** (always): 341 tiles `0x03E421ED` on `SHARED_ED_GRID`
  (disjoint from F0), group = derived region group (`RetailTemplate::region_group`; `0x6BEC5DFF`
  for the shipped identity). With `eco.png` authored, the fixed `2048²` RGB8 field is
  mapped to A8R8G8B8 words (`R=soil`, `G=forest/tree density`, `B=groundwater`) and encoded into the 341 tiles
  (mip0 = 16×16 × 128² crops; coarse levels 2×2 channel `sum/4`); a flat donor eco reproduces the
  shipped donor bytes exactly (`ed_tile_bytes()`: 20-byte header `[0,128,128,2,65536]` + `128² ×
  0x00FF00FF` LE; instance-set digest `c75abf22…`, payload digest `70bdf0d8…`), and authored
  `(0,255,0)` gives `0x0000FF00` words (R=0 soil, G=255 forest/tree density, B=0 groundwater; not
  a grass-colour lane). Without `eco.png` the donor flat payload is emitted unchanged.
- **States (EGB, gzip; synthesized v17)**: region state = 128² × 33 maps + tail + zones (env =
  derived region group; `0x6BEC5DFF` for the shipped identity). Without an authored road network
  the tail is the donor corridor (empty unit table, donor highway path set, `next_uid = 0`; 4 km
  region highway segment count follows `side / 256`, zones stay 128 rows). With roads the region
  tail is the authored EcoPathSet v6 region network in region coordinates plus the regional unit
  table (Tier R1: one `0x8C9C3F0F` plot anchor per city with uid = city uid, `[x, y, anchor_z]`,
  identity rotation, flags 14, ctrl `[0,0,0xFFFFFFFF,0]` and 22 retail bins — four deposit claim
  ratings, `0xEAFB3FE5 = 0`, 17 fixed values; two plot auxiliaries per city, `0x752D7FDD` at
  `[x, y - 4000, anchor_z + 800]` and `0x133D5E11` at `[x, y + 4000, anchor_z + 800]`, flags 14,
  ctrl `[0,0,0xFFFFFFFF,3]`, connected to their anchor; one `0x0EAA3965` Great Works site + two
  `0xDA9FC2BA` support units per slot; two Tier R2 `0x98222E38..3F` pair markers
  per road-connected city pair, see [Trade links](#trade-links-between-cities)), connected by slot; `next_uid = max(uid) + 1`; on
  the mount path the non-site internal uids come from the region slot's reserved block, see
  [Allocation](#allocation-slots-environments-uids-box-slots)).
  `anchor_z` is the centre word (`[side/2, side/2]`) of the city's derived F0 field converted with
  `word / 32 - 1024` (so it follows the city's `[map.cities]` position and the region `terrain.png`;
  flat `5696` → `-846`; a shared-plot region keeps its declared/EP1 anchor Z for the plot anchor
  and MetaData `map.cities[].z`). The 155-bin
  `0x7C69400A` route controller and approach/junction/interchange markers of the full Confluence
  layout are not emitted by the road-authored path (residual; see
  ignored investigation evidence).
  City state = 33 maps at the city's own side + tail + zones, deposit layers from the authored
  masks by `2×2 sum/4` downsample, forest/soil from the authored region `eco.png` crop when
  present, other layers stock defaults. Without roads the city tail is the
  scaled donor fallback (unit table, highway path set); with roads it is the whole authored network
  translated by `-city origin` (EcoPathSet v6) plus the city unit table (city boxes, Great Works
  proxies/links, trading hub, road portal, local portals, trade links, edge markers, highway
  junction; `next_uid = max(uid) + 1`;
  non-site internal uids from the slot's reserved city sub-block on the mount path). The
  city-state `DATA_VIEW` unit (`0x9085E5AC`) is region-spaced at the own city's centre
  (`[x, y]`, R6c/v13) instead of the donor city-local offset, matching retail/EP1 states and
  aligning the native region view with the plot anchor.
  **Stock city EcoMap defaults come from the single shipped 33-layer table** (`STATE_LAYER_ORDER` +
  `CITY_STATE_LAYER_VALUES`, position-aligned; `stock_layer_default` derives from it, no
  hand-listed match): `0x6F9F6AB3` (position 19) = `5695` — the terrain EcoMap layer the renderer
  reads — `0xCC5539CC/0xCC5539CD` = 32372, `0xCC7A0AE4/0xCC7A0AE5` = 32500,
  `0x138EB1EF`/`0xF99E6CEA`/`0x28F896A4` = 65534; deposit layers default FULL `65534` and are
  replaced by authored masks; the region state uses its own `REGION_STATE_LAYER_VALUES` table.
  When `eco.png` is authored, synthesized city states replace the stock forest `0x1D52BE3E` (`0`)
  and soil `0x28F896A4` (`65534`) layers with south-first maps cropped from the city's box in the
  field (columns west→east, same south-first rows as `eco.png`, 16 m/px, `min(v × 257,
  65534)`; see the EcoData paragraph in [Rasters](#rasters));
  `city_state_maps_with_terrain_and_eco` keeps water/terrain/deposit/static layers unchanged.
  EP1-matched bootstrap states keep their retail forest/soil maps. The
  authored terrain and water-depth EcoMap layers are **south-first** (row 0 = south edge), the
  same row order as the city F0 payload, authored `terrain.png` and the row-preserving region F0
  tiles: live city renders match the region river/relief only with this order, while the
  row-reversed layer renders the city mirrored against the region. `city_state_maps_with_terrain(_and_eco)`
  writes `0x6F9F6AB3` and the derived `0xAB4A0EA0` in the input row order, and deposit/static-base
  masks are copied unchanged. The
  synthesized city state header declares the **allocated city environment** (`0x534D0000+`, e.g.
  `0x534D0000` for the first city), not the shipped donor constant `0xE11F2425` (the
  shipped-identity parity path keeps `encode_donor_city_state` with the shipped env).
  **City state synthesis is side-generic for the supported extents** (`2048`, `4096`, `8192`,
  `32768` m; `SYNTHESIZED_CITY_STATE_SIDES_METERS`): the EcoMap/zone side is `extent / 16`
  (`128`/`256`/`512`/`2048`), the no-road fallback scales the donor unit X/Y positions by
  `extent / 8192` (elevation Z and normalized map UV stay fixed) and the highway corridor
  (`x = side/4`, `y = ±side/2`, `side/256` segments), and the 19,844-byte city zone stock tail
  stays side-independent with its `HasCoal`/`HasOre`/`HasOil` bins patched from the maps;
  road-authored cities use the translated road tail at the same side. The 8 km fallback is the
  exact donor tail (`scale = 1`); an extent outside the supported set fails closed with
  `UnsupportedCityStateSide`.
  **No authored state input:** the validator rejects any `*.egb` file anywhere in the mod with
  `disallowed-egb` before synthesis; the plan always synthesizes the region and city states from
  the declarations, so there is no authored-state preference, opaque pass-through or fallback.
  The state entries are synthesized and delivered (see [Delivery](#synthesis-and-entry-plan)).
  Unit templates for the regional and city unit tables are not shipped in the repository: the
  Great-Works site/aux, cluster/pair marker, city proxy/link and regional link records are read at
  runtime from installed `SimCityData/SimCityDataEP1.package` via the shared
  `simoder_formats::game_data::GameDataProvider` (TGIs `08068AED:C240A090:{7439CB9C,031BDB87,031BDB89}`),
  cached per configured `SimCityData` directory. Without configured/usable game data, road/Great
  Works synthesis fails closed with `GameDataUnavailable`; regions without roads do not request
  templates. See `tools/region_units/README.md`.
- **Entry count**: 341 F0 + 341 ED + region/city entries. A region with authored `terrain.png`,
  `control.png`, region+city icons, two UI images, a locale table and an 8 km synthesized city
  state plans **693** entries (341 + 341 + 11 region/city entries: region/city declarations, region
  state, city state, derived height (city F0), control, two icons, two UI images, locale). Optional assets change the
  count: no `terrain.png` → 351 (341 ED + 10); the migrated SuperFlat tree (4 UI images, no
  icons, no `control.png`) differs accordingly. The shipped package has 713 entries; the route
  map is synthesized (authored/derived `[trade]` or the 12-byte empty table), the donor props,
  binding and city list are synthesized, and only the two framework-owned UI registry overrides
  (`67771F5C:40464200:*`) are not region entries.
- **Locale**: `locale/<tag>.toml` files at mod, region and city scope are flat TOML string maps;
  later scopes override earlier ones for the same key; tags are merged into one table per tag.
  Keys referenced by `region.toml`/`city.toml` are validated syntactically only; v1 does not
  require that every referenced key exist in a locale file (missing keys are not an error; only
  existing locale layers are merged). The merged table is the BOM + JSON `fnv1(key) → text` retail
  format, keyed by `fnv1a_32` of the authored locale key.
- **Determinism**: no clock, RNG, environment, locale or map-iteration order influences the bytes;
  repeated synthesis produces identical plan/package/manifest/cache key.

## UI artwork and Create Game presentation (`[imageSlots]`, locale tile name)

The Create Game tile uses the declared template metadata (`region.declaration`), the region's
merged locale table (`0A98EAF0:02FABF01:<fnv1_lower(template)>`) and the four `ui.*` artwork entries
(`2F7D0004:0:<fnv1_lower(rule name)>`, FNV-1 over the lowercased rule name =
`simoder_core::fnv1_name_hash`; the template is the region name, so `for_region("superflat")` emits
`thumb-superflat` etc.):

| `[imageSlots]` role | rule name → legacy instance | legacy PNG (size, dims) | purpose |
| --- | --- | --- | --- |
| `ui.isometricMap` | `{template}_IsometricMap` → `473C0D98` | 28,708 B, 1280×720 | map preview on the Create Game screen (the map/resource area) |
| `ui.thumb` | `thumb-{template}` → `21F2F3A5` | 92,655 B, 512×512 | tile thumbnail/icon |
| `ui.loadingBackdrop` | `{template}_LoadingBackDrop` → `F7011803` | 92,655 B, 512×512 | loading backdrop |
| `ui.browseSellSheet` | `BrowseSellSheet_{template}` → `5803C18E` | 92,655 B, 512×512 | browse/sell sheet |

`simoder-convert migrate` extracts the four legacy `2F7D0004:0` PNGs verbatim (the legacy hash rule
is FNV-1 lowercased, not FNV-1a) and writes `images/map.png`, `images/thumb.png`,
`images/loading-backdrop.png`, `images/browse-sell-sheet.png` plus `[imageSlots]`; synthesis passes
each PNG through as a `UiImage` entry at its `ui.*` TGI (the source digest includes the images, so
edits re-synthesize). `images/*.png` are UI artwork, never data rasters. `region.icon`/`city.icon`
are separate pass-through assets with no retail artwork slot (the shipped package has only the four
`ui.*` slots) and are not used by Create Game.

**Map preview and resources.** The blank preview (the game's "No resources on map" message) and the Rail/Road legend
with no map content were caused by the missing `ui.isometricMap` artwork (the migrated tree had no
`images/` and `imageSlots: {}`); the preview renders the `ui.isometricMap` PNG (the shipped asset
already bakes the isometric map with its transport markers), and the tile icon comes from
`ui.thumb`. `boxes`/`map`/`greatWorks` remain metadata/selection geometry: Schema 4 emits the
retail template shape (`boxes` legacy single box x/y, `map.cities` allocated uid/x/y and derived
plot-anchor `z` = `anchor_z`,
`greatWorks` from authored `[[map.greatWorks]]` slots, else `[]`); retail rows may carry
`Region_GreatWorks_Empty` markers, but the preview does not
require them. `postcard` stays the default missing-template URL; shipped templates use the same URL
and rely on `ui.thumb`/`ui.isometricMap`.

### Claim-card city image (`{template}_{uid}_Zoom`)

When a city on the region map is clicked, the launcher draws the city's **Zoom slice** at the city
position (`IsometricMapController.GetZoomSliceID` / `DrawZoomSlice` in
`67771F5C:40464200:696447EA`: `<template>_<uid>_Zoom.png`, preloaded at
`kZoomSlice = {width:250, height:175}` and drawn by `CreateCenteredSVGImage` at the image's
natural size). The game's asset service resolves the path to the UI PNG
`2F7D0004:0:fnv1_lower("{template}_{uid}_Zoom")` — retail packs carry a **350×245 isometric city
picture** per city, e.g. `CapeTrinity_1026_Zoom` = `2F7D0004:00000000:6C4E0B2B` (350×245,
transparent background, the city block filling the frame). Without that resource the image fails
to load and EAWebKit shows the blue "?" placeholder over the city site.

Synthesis emits one claim-card city image per allocated city at that retail TGI, in this order:

1. authored `city.toml icon = "images/city.png"` → the city picture (`city.icon` entry), passed
   through unchanged; author it at **350×245** for retail-like framing (other sizes are drawn in
   the launcher's 250×175 Zoom slot, so a different aspect is squashed);
2. otherwise a **derived crop of `ui.isometricMap`** (`city.zoom` entry): the map's
   non-transparent content box is treated as the region extent, the city centre from `[map]`
   (or `(0, 0)` without `[map]`) is placed at `(0.5 + x/regionWidth, 0.5 - y/regionHeight)`, and
   the crop is the city's fractional footprint (`city.widthMeters/region.widthMeters` by
   `city.heightMeters/region.heightMeters`), expanded to the 350:245 aspect and resampled
   (alpha-weighted bilinear) to 350×245. An 8 km city in an 8 km region therefore fills the Zoom
   with the whole region block; multi-city regions crop each city's area of the map;
3. otherwise a centred 350:245 crop of `ui.thumb`, then `ui.browseSellSheet`, resized to 350×245
   (`city.zoom` entry) — a square 512×512 thumbnail is cropped, not squashed; a mod with no
   artwork at all keeps the retail "?" baseline.

The derived crop assumes the isometric map draws the region across its content box (as the
SuperFlat diorama does); authors wanting a different city framing supply `city.icon` (350×245).
`simoder-convert migrate` has no legacy source for per-city Zoom slices (the legacy converter
extracts only the four `ui.*` images); authors can add `icon` to a `city.toml` to give a city its
own claim-card picture. The synthesizer revision is `schema4-synthesis-v15` (v7 populates the city
Global Resource Bin Table deposit tiers `HasCoal`/`HasOre`/`HasOil` and region plot-anchor
deposit bins; v8 derives the region group/env from the region numeric id and writes each
city's 0-based city-list index into its `494F8678` environment prop `1B53D525`; v9 is
the T2 cache/overlay split: EcoGame state entries are `Delivery::Overlay` and no longer
serialized into the derived package, and receipt schema v3 records per-entry delivery plus the
bundle `state_digest` (receipt schema v4 makes the derived cache receipt-only: `manifest.json`
only, no persisted `.package`); v10 removes the authored `.egb` input surface, rejecting any `*.egb`
with `disallowed-egb`; v11 covers the shared-plot/transport/EP1 payloads: shared-plot region units
and declaration-aware anchors, height-driven terrain EcoMap, water-depth/static water-oil bases,
edge-marker placement, road/rail/water transport paths and the EP1 bootstrap city states/anchor
ratings; v12 replaces road-authored region cluster markers with the retail plot anchors + plot
auxiliaries and derives anchor `z` from each city's plot-anchor terrain; v13 adds optional
`[[map.cities]] anchor` modes and the region-spaced city-state `DATA_VIEW` (`0x9085E5AC` at the
city centre); v14 removes per-city
`height.png`/`[rasters] terrain.height` and derives city F0, state terrain EcoMap, `anchor_z`
and MetaData `map.cities[].z` from the region `terrain.png` at the city's `[map.cities]`
position; v15 keeps the city-state EcoMap terrain/water-depth/forest/soil rows south-first to
match F0/`eco.png`), so cached derivations invalidate.

**Tile name (locale).** The UI resolves the tile label from the region's merged locale table using
the template/region display keys. The legacy table keys are `fnv1_lower("{slug}_region_name")` =
`0x384614f4` (`openscp_halfcoast_region_name`), `{slug}_region_description` = `0x2d9fdcc1`, and
`{slug}_city_name`/`{slug}_city_description` = `0x944da9f3`/`0xffed1a1c`. Schema 4 emits the
canonical keys (`region.<name>.name`/`.description`, `city.<city>.*`) **and** retail-compatible
aliases — `{slug}_region_name`, `{slug}_region_description`, `{slug}_city_name`,
`{slug}_city_description`, and the region name itself (`localizedName`/`name`) — all carrying the
resolved display text. For the migrated SuperFlat region that makes the tile show "Half Coast"
(`localizedName: "superflat"` alone has no dictionary entry → empty label). Retail rows such as
`SC_Hinsara`/`CapeTrinity` resolve through the game's own UI localization dictionary; custom
templates resolve through the merged region table aliases..

## Region declaration metadata (retail template + Simoder fields)

The `region.declaration` entry (`0A98EAF0:<catalog>:4529F96F`) is the metadata JSON the game's
`RegionTemplates` table reads for the Create Game template list. A template is only listed when
this JSON carries the **retail template shape**; the legacy OpenSCPHalfCoast metadata
(`0A98EAF0:77FA899E:4529F96F`, 406 B plain JSON in the legacy DBPF v3 package) appeared in Create
Game because of it. Schema 4 therefore emits a **retail superset**: the exact legacy field
names/types below plus the Simoder fields (`schema`, `levelNameKey`, `levelDescriptionKey`,
`widthMeters`, `heightMeters`, `icon`, `imageSlots`, and `mapGeometry` when `[map]` is authored).
 (Create Game fix).

| field | value (mirrored vs identity-derived) | source |
| --- | --- | --- |
| `boxes` | `[{"isClaimed":"false","isFriend":"false","isTutorial":"false","x":<int>,"y":<int>}]` — one per city; `x`/`y` = authored `[map]` box center converted from canonical region-space metres to retail claim-map units (`round(meters × scale)`: scale `1` for regions up to 16 km, `16384 / regionExtent` only above 16 km — `32 km ×0.5`; `2/4/8 km` unchanged) and rounded to integers, else `0`/`0` | **mirrored** shape from EP1 metadata (flags are strings, `isFriend` not `isFriendOnly`; EP1 `boxes` carry only flags+`x`/`y` — no `width`/`height`/`uid`; the launcher pairs each box with the `map.cities[].uid` of the same index) |
| `height`, `width` | `4`, `4` grid cells | **mirrored** from legacy/retail rows (4×4 template grid) |
| `key` | decimal `retail.catalog_group()` = `fnv1("{slug}_template_resources")` — the catalog group of the `0A98EAF0:<catalog>:4529F96F` entry (legacy shipped `"2012907934"`) | identity-derived (same derivation as the metadata TGI; legacy clone's key was the cloned template's group) |
| `localizedName` | region name (`retail.template`) — legacy `OpenSCPHalfCoast` | identity-derived (name/localizedName mirrored as equal strings) |
| `map` | `{"cities":[{"uid":"<uid>","x":<int>,"y":<int>,"z":<float>}],"greatWorks":[{"name":<name>,"x":<int>,"y":<int>}]}` — `uid` = allocated city uid from the synthesis binding (`SynthesisBinding`; default first-city `SIMODER_CITY_UID_BASE` = `"1397555200"`, matching the fresh-city template/allocation report); x/y = the city's `[map]` box centre (after `anchor` conversion) in retail claim-map units (`round(meters × scale)`: `1` up to 16 km, `16384 / regionExtent` above 16 km), else `0`/`0`; `z` = the city's derived plot-anchor elevation `anchor_z` (float: centre word of its derived F0, `word / 32 - 1024`; flat `-846` without `terrain.png`), replacing the old fixed retail `-870`; `greatWorks` = authored `[[map.greatWorks]]` in declaration order (empty without slots), EP1 `{name, x, y}` shape, no uid/z, x/y converted the same way | shape/`greatWorks` **mirrored**; `z` derived per city from terrain; uid identity-derived (legacy clone used `"1026"`); Great Works rows identity-ordered; claim-map coordinates follow the launcher contract |
| `name` | region name (`retail.template`) | identity-derived (legacy `OpenSCPHalfCoast`) |
| `postcard` | `http://s3.amazonaws.com/sc-euwest1-prod-global/images/region_templates/missing_region_template.png` | **mirrored** legacy/retail default (authored icon is not used as a postcard URL) |
| `priority_order` | `15` | **inferred/documented** — retail rows occupy `1..=14`; Schema 4 places the declared template after them (the legacy OpenSCP clone used `1`, which also listed) |
| `status` | `"ACTIVE"` | **mirrored** legacy/retail |
| `schema` | `"simoder.region.declaration.v1"` | Simoder field |
| `widthMeters`, `heightMeters` | region extents in meters (`8192` for the SuperFlat migration) | Simoder fields |
| `levelNameKey`, `levelDescriptionKey` | region locale keys (`region.<name>.name` / `.description`) | Simoder fields |
| `icon`, `imageSlots` | authored mod-relative icon path/null; `{'ui.*': path}` map | Simoder fields |
| `mapGeometry` | T8 authored map geometry (`schema: "simoder.region.map.v1"`, `unit: "meters"`, `origin: "region-center"`, `cities[{city,xMeters,yMeters,widthMeters,heightMeters,icon{widthFraction,heightFraction}}]`, plus the additive `greatWorks[{id,name,xMeters,yMeters,widthMeters,heightMeters,siteUid}]` array only when `[[map.greatWorks]]` slots are authored), only when `[map]` is authored | Simoder field (renamed from `map` to keep the retail `map` shape); `greatWorks` is additive in v1 (absent for mods without Great Works) |

The field set is deterministic (sorted keys) and `boxes`/`map.cities` stay aligned with the
region's cities in lexical order. `[map]` positions are exact canonical region-space metres in
`mapGeometry`, the city-list `F01DE4B1` and the EGB; the retail `boxes`/`map` x/y and
`map.greatWorks` x/y are emitted in the launcher's claim-map units: canonical metres unchanged
for regions up to the 16 km (`±8192` map unit) big-map frame (`2/4/8 km ×1`) and downscaled by
`16384 / regionExtent` only above 16 km (`32 km ×0.5`), rounded to integers (`round(meters ×
scale)`). The 16 km frame is the retail identity anchor and 16 km is not an allowed Schema 4
region class; scaling smaller regions up (`8 km ×2`) made cities miss their regional anchor and
fall back to the first region city. Without `[map]`
the retail fields keep `(0,0)` x/y and use the derived `anchor_z` at the region centre as `z`
(`-846` without `terrain.png`). Multi-city declaration metadata,
`mapGeometry`, binding and city-list emission are wired; non-8 km city states synthesize from the
declarations (side-generic fallback or road-authored tail; no `*.egb` is shipped by the mod).

## Region-map geometry and icons (`[map]`)

Optional authored region-map layout for the cities of a region (T8).
Every city needs its map box when `[map]` is present; omitting `[map]` keeps the previous behaviour
(no `map` key in the declaration JSON, zero-vector city-list positions, validation unchanged).

```toml
[map]
[[map.cities]]
city = "city-one"          # must be a city of this region; one entry per city
xMeters = -2048.0          # authored anchor point X in region-space meters (origin = region center)
yMeters = 2048.0           # authored anchor point Y; by default the point is the box center
# anchor = "mid-mid"      # optional authoring anchor point: mid-mid (default), top-left, top-mid,
#                           # top-right, left-mid, right-mid, bottom-left, bottom-mid, bottom-right
# Optional box override; defaults are the city's widthMeters/heightMeters:
# widthMeters = 2048.0
# heightMeters = 2048.0

# Optional Great Works slots (not cities); see "Regional road network, portals, Great Works and routes":
# [[map.greatWorks]]
# id = "gw1"                 # optional unique id (default gw1, gw2, …)
# name = "Region_GreatWorks_Empty"
# xMeters = -4096.0
# yMeters = 4096.0
# widthMeters = 2048.0       # optional reserved footprint (default 2048 m)
# heightMeters = 2048.0
```

- **Units and origin (canonical Simoder):** meters in region space, origin at the region center,
  `+x` east, `+y` north; `(xMeters, yMeters)` is the box center, the box spans
  `x ± widthMeters/2`, `y ± heightMeters/2`. `widthMeters`/`heightMeters` default to the city's
  extents and must be positive, finite and no larger than the region extents.
  **A city's box footprint is its real terrain extent:** an authored
  `widthMeters`/`heightMeters` may enlarge the footprint (reserved map area) but must not be
  smaller than the city's `widthMeters`/`heightMeters` — a smaller box is `invalid-map-box`,
  because a fake small footprint would hide an overlapping or out-of-bounds city. The bounds and
  pairwise overlap checks use the effective footprint (the authored box, or the city extents when
  omitted; always at least the real extent), so cities in one region never share terrain area.
- **Authoring anchor (`anchor`, optional, R6c):** `(xMeters, yMeters)` is by default the box
  **centre** (`anchor = "mid-mid"`, Vanilla). The other eight modes let an author write a corner or
  edge point instead: `top-left`, `top-mid`, `top-right`, `left-mid`, `right-mid`, `bottom-left`,
  `bottom-mid`, `bottom-right`; map north is `+y` and west is `-x`, so `top-left` is the north-west
  corner `(min x, max y)`. Validation converts the authored point to the box centre with the
  effective box size (`widthMeters`/`heightMeters`, defaulting to the city extents): left modes
  add `+width/2`, right modes `-width/2`, top modes `-height/2` (north is `+y`), bottom modes
  `+height/2` — for example `top-left (x, y)` → centre `(x + w/2, y - h/2)`. All downstream uses
  (bounds/overlap checks, `mapGeometry`, city-list `F01DE4B1`, EGB placement, city F0 crop and
  anchor `z`) receive the converted centre, so authoring the same centre with `mid-mid` and with
  another anchor produces the same native state; `anchor` itself is not emitted. An unknown mode
  fails TOML parsing as `invalid-manifest`; a non-finite converted centre is `invalid-map-position`.
- **Retail evidence and the unit anchor:** the launcher claim map
  (`696447EA.js` `IsometricMapController`) maps template `map.cities`/`boxes`/`map.greatWorks`
  x/y linearly over a `2048`-unit canvas (`mDefaultMapWidth/Height`), and `IsBigMap` switches
  **every** coordinate to `kScaleDown = 0.125` when any `|x|` or `|y|` exceeds `1024`
  (`GetScreenCoord`: `screen_x = e/2048 · x·0.125 + e/2 + leftEdge`, `screen_y = -e/2048 · y·0.125 + e/2`).
  The big-map frame is therefore a fixed **16 km** (`±8192` map units) frame — matching the
  16 km visible region of retail templates (EP1 city positions lie within ±8192, e.g. Caspiar
  `y = 6016`; RT0 `F01DE4B1` examples `[-5632, 6560]`, `[1024, 0]`/`[0, -6144]`). EP1
  `0A98EAF0:<catalog>:4529F96F` declarations carry `boxes` with `x`/`y` + claim/tutorial flags
  only (no `width`/`height`/`uid`); the launcher pairs boxes with `map.cities[].uid` by index
  (`RemapTemplateToRegion`) and the game generates the runtime `GetRegionDetails` boxes. Schema 4
  authors canonical region-space metres and emits the retail rows in the launcher's claim-map
  units: `round(meters × scale)` per axis with `scale = 1` for extents at or below 16 km
  (`2/4/8 km ×1`) and `scale = 16384 / regionExtent` only above 16 km (`32 km ×0.5`; 16 km is the
  retail identity anchor but is not an allowed region class). Keeping canonical metres for
  regions up to 16 km makes each city's claim-map row match its regional anchor; doubling 8 km
  rows (`8 km ×2`) made cities fall back to the first region city. `mapGeometry`,
  the city-list `F01DE4B1` and the region EGB keep canonical region-space metres.
- **City-list group mapping:** `F01DE4B1` is the region's city list
  (`00B1B104:<city_list_group>:2B9C480C`). Retail derives the group from the region descriptor
  numeric id (`prop.region.numeric_id` `0x4EE97F5B`): `citylist_group = fnv1_lower("00000000_citylist_" + numericId) | 0x80000000`.
  Pinned with RT0 Sawyer: region group `0xBC357A2B = fnv1_lower("257367589")` and city list
  `0xCB1D7B64 = fnv1_lower("00000000_citylist_257367589") | 0x80000000`; the shipped SuperFlat
  anchor (`1840525230`) yields region group `0x6BEC5DFF` and city list `0xA53A3CF6`. Schema 4
  emits the region descriptor numeric id (`region_numeric_id` = `FNV-1a-32(slug)` decimal for
  custom regions) and derives the city-list group from the same id, so the engine's descriptor →
  city-list lookup (`MakeCityListGroupID`) pairs them; the earlier "BC357A2B mismatch" was the
  retail region-group/numeric-id relation, not a Schema 4 city-list defect.
- **Emission:** the canonical region declaration JSON gains a `mapGeometry` object only when `[map]`
  is authored: `{"schema":"simoder.region.map.v1","unit":"meters","origin":"region-center","cities":
  [{"city":…,"xMeters":…,"yMeters":…,"widthMeters":…,"heightMeters":…,"icon":{"widthFraction":…,
  "heightFraction":…}}]}` with every `xMeters`/`yMeters` already converted from `anchor` to the
  box centre (the retail `map` key always carries the retail template shape — see
  [Region declaration metadata](#region-declaration-metadata-retail-template--simoder-fields)).
  The city-list `F01DE4B1` `Vector2` stores the box center
  `[xMeters, yMeters]` in canonical region-space metres (the engine terrain frame; retail equals
  the 16 km UI frame only at retail's 16 km extent), for the single-city and ordered multi-city
  `(uid, env, [x, y])` city list.
- **Icon scaling:** the ADR-0004 footprint rule is applied to the authored icon: fractions are
  `city.widthMeters / region.widthMeters` (width) and `city.heightMeters / region.heightMeters`
  (height) — independent of an explicit box override — and emitted as `mapGeometry.cities[].icon`
  (`map.cities[]` itself carries only `{uid,x,y,z}`); the same fractions are carried by the
  in-memory claim-overlay city row. The claim overlay installs an ES5 adapter (`simoder-d3d9`
  `region_engine::map_icon_scale`) in the launcher UI that wraps
  `simcity.cMyGamesUIHandler.DrawRegionMap` and patches only map instances whose template name has
  a footprint row (`CreateCityIcon`). Every marker with a **positive** width and height footprint
  is sized in exact proportion to its real footprint in the region on both axes: the target is
  `round(mTargetWidth * widthFraction)` by `round(mTargetHeight * heightFraction)`, with no
  retail anchor, floor or `0.125` cutoff (the 2026-12-22 `0.125` cutoff was removed on
  2026-12-25: in a 32768 m region the 4096 m city fraction is exactly `0.125`, so the cutoff drew
  the 4x4 Swarzędz/Luboń plates at the same retail `100x64` size as the 2x2 Suchy Las/Komorniki
  plates). An 8192 m city fills an 8192 m region (100%) and covers the whole `1000x562` region
  map; the same city in a 16384 m region (50%) is `500x281`, in a 32768 m region (25%)
  `250x141`; a 4096 m city in an 8192 m region (50%) is `500x281`, in a 16384 m region (25%)
  `250x141`, in a 32768 m region (12.5%) `125x70`; a 2048 m city in a 32768 m region (6.25%) is
  `63x35` (so the 4x4 plate is twice the linear size of the 2x2 plate and the 8x8 plate is the
  largest). Non-square cities/regions scale each axis independently (a mixed `0.125 x 0.5`
  footprint is `125x281`). A zero footprint on either axis (or a non-positive effective target,
  after the map target falls back to the 1280x720 isometric template) keeps the retail `100x64`
  marker and skips custom art, opacity and selection behaviour.
  A region-filling marker (`fraction >= 1.0` on both axes) is shifted down by the launcher plate's
  `-25*(mTargetHeight/720)` transform offset so it aligns with the `IsometricMap` image (not 20 px
  above it at the usual 562 px map height); partial-footprint markers stay on the retail plate
  anchor shared by plate, avatar, name and zoom slice. Retail templates are not patched or
  redrawn. The adapter applies to the claim map and the resume/region-overview maps, patches an
  overview map that already exists, and redraws only city markers on custom maps:
  `CreateGreatworkIcon` is temporarily suppressed around `DrawCityIcons`, so existing
  `map-icon-greatworks` cylinder images and names stay in place and are not duplicated, and the
  cylinders remain at their retail 50x50 size. Footprints are stored on
  `simcity.__simoderMapIconFootprints`; a later overlay evaluation with changed extents updates
  that object and redraws already-patched custom maps, so the first evaluation's closures do not
  pin stale sizes. For custom markers the adapter temporarily points the hidden image at
  host-owned 1000x562 PNG resources and restores its original source, width and height after the
  marker is drawn, so the tiles stay crisp instead of stretching the 140x90 retail rasters. The
  artwork (`crates/simoder-d3d9/assets/`; original vector sources rasterised with ArtCraft
  VectorCraft 0.26.0, provenance in that folder) has three variants:
  `simoder-map-icon-city-claimed-8k` (45 smaller isometric tower blocks) for claimed cities whose
  larger extent is above 4096 m, `simoder-map-icon-city-claimed-4x4` (21 blocks) for claimed
  cities up to 4096 m, and `simoder-map-icon-city-new-upscaled` (vanilla-style empty plate) for
  unclaimed markers. The overlay derives `Graphics/RegionMaps/<variant>.png` from the stock path
  (URL/file prefix preserved); `region_engine::map_icon_art` mounts the three PNGs as a host-owned
  `2F7D0004:0:fnv1_lower(name)` DBPF overlay in RAM together with the custom region packages, so
  no file is written to `SimCityData` and the claim-overlay 256 KiB cap budgets only registry
  rows/footprints. Retail templates, zero-footprint fallbacks, `map-icon-city-abandoned` (the other
  state `DrawCityIcons` selects) and Great Works keep the retail artwork; `map-icon-city-broken` is never
  selected by `DrawCityIcons`. Only the stock `Graphics/RegionMaps/map-icon-city-claimed.png`
  and `map-icon-city-new.png` paths (absolute URL or file prefix allowed) use the built-in art; a
  mod that points those ids at another source, including another directory with the same
  basename, keeps that source scaled by the same rule. To keep a same-path replacement of the
  retail artwork, set `simcity.__simoderMapIconArt = false` before the map is drawn. Custom-art
  markers are translucent at rest (`CUSTOM_ICON_IDLE_OPACITY = 0.45`) so the city terrain stays
  visible; on marker hover their image opacity lerps linearly over 180 ms to
  `CUSTOM_ICON_HOVER_OPACITY = 0.88` and lerps back on mouse-out. Only markers using the built-in
  host artwork are dimmed; retail, abandoned, Great Works, mod-supplied and fallback markers keep
  full opacity. When a custom-art marker's city is selected, the marker image is hidden
  (`CUSTOM_ICON_SELECTED_OPACITY = 0.0`) and the selected city's `<template>_<uid>_Zoom` slice is
  enlarged to the marker's footprint target (1.0 1000x562, 0.5 500x281, 0.25 250x141, 0.125
  125x70, 0.0625 63x35; the same aspect stretch as the marker) and centred on it (with the same
  full-region alignment
  offset), so only the city isometric projection is visible; leaving the selection restores the
  marker at idle opacity. Retail/fallback/mod/opt-out markers keep the retail 250x175 zoom slice
  and are never hidden.
  The overlay retry policy is configurable per process through `SIMODER_MAP_ICON_RETRY_MS`
  (`10..=5000`, default 250 ms), `SIMODER_MAP_ICON_REAPPLY_MS` (`50..=60000`, default 2000 ms) and
  `SIMODER_MAP_ICON_MAX_ATTEMPTS` (`1..=255`, default 40); values are re-read on each UI sync tick.
  `region.icon`/`city.icon`/
  `imageSlots` remain `UiImage` entries under the retail UI-artwork TGIs; in-game region-view 3D
  markers (CityBox) are a separate surface.
- **Validation (fail-closed):** when `[map]` is present every city must have exactly one entry
  (`invalid-map-position` for unknown/duplicate/missing cities, non-finite coordinates or malformed
  map tables, or a non-finite anchor-converted centre); boxes must be positive/finite, at least the city's real extent and no larger than
  the region (`invalid-map-box`); a footprint extending outside the region is
  `map-position-out-of-bounds`; overlapping footprints are `overlapping-map-boxes` (touching edges
  are allowed, so adjacent 8 km cells at `±4096` in a 32 km region validate). Rules are checked in
  city order; the first violation is reported. TOML syntax/unknown keys inside `[map]` follow the
  ordinary `invalid-manifest`/`unknown-field` rules.

## Regional road network, portals, Great Works and routes (`routes.toml`)

T14 adds optional **regional transport authoring** at region level,
aligned with ADR-0004's `routes.toml` directory-layout intent. `routes.toml` is optional; without
it a mod keeps the previous behaviour (empty 12-byte route map, no transport network/portals/
edges, retail `map.greatWorks` empty). `routes.toml` authors the full regional transport network:
`[[roads]]` (the road graph), additive `[[rail]]` and `[[waterways]]` EcoPathSet paths, plus
`[[portals]]`, `[[edgeMarkers]]` and `[trade]`. Every path class is a symbolic name resolved
through one entry table (`schema4::transport::TRANSPORT_ENTRIES`) to its pinned native EcoPathSet
entry id; mod files never contain raw hex ids. When `routes.toml` authors a road network,
format validation derives connectivity and emits the declaration metadata plus the `08068AEE`
trade table, and EGB synthesis emits the site-0 and per-city state tails: the EcoPathSet v6
transport network (roads, rail and waterways in one deterministic path order, split at road
junctions as today, see *Path-set encoding* below; site-0 in region coordinates; each synthesized
city state carries the whole network shifted by `-city origin`), `RegionRoads` portals as
`RoadPortal` units, city-state edge markers, and regional/city units
(Regional Tier R1 plot anchors + plot auxiliaries + Great Works site/support units, plus core city
units; `plan_region`/mount select `UnitOptions::full()`, which adds the
Tier R2 pair markers and Tier C2 other-city trade links; `UnitOptions::minimal()` leaves them out). Great Works centres attach to the road component when
within 512 m; every declared slot gets a regional `0x0EAA3965` site unit and two `0xDA9FC2BA`
support units (unattached slots get no marker links), and every city unit table carries a
`0x32324E80` proxy for every slot plus a `0x8C214A11` link only for slots attached to that city's
component; connectivity, edge-marker links and trade rows exist only for attached slots. Authored
roads require explicit vertices at every junction because EGB welds shared vertices only (see
below).

### Great Works (`[[map.greatWorks]]`)

Optional entries in `region.toml` `[map]`, alongside `[[map.cities]]` (so `[map]` and its city
entries are required when Great Works are declared). Great Works are **not cities**: no city
folder, city-list row, binding state key, city environment or city state entry.

```toml
[[map.greatWorks]]
id = "gw1"                        # optional unique authoring id; default "gw1","gw2",... (1-based)
name = "Region_GreatWorks_Empty"  # optional display placeholder; default Region_GreatWorks_Empty
xMeters = -4096.0                 # slot centre X (region-page metres; origin = region center, +x east)
yMeters = 4096.0                  # slot centre Y (+y north)
widthMeters = 2048.0              # optional reserved footprint width (default 2048 m)
heightMeters = 2048.0             # optional reserved footprint height (default 2048 m)
```

- **Site uid:** owned by the allocator: each region reserves its slot uids after its city uids in
  the global city-uid space, so a batch never reuses a city or slot uid across regions. For a new
  map they [follow from its names](#numbers-from-the-names) (default binding of the verifier and
  tests: `first city uid + city count + slot index`, Vanilla Caspiar cities `1026..=1031`, slots
  `1032`, `1033`). Validation stores the default-binding value (`REGION_VIEW_BOX_UID_BASE + count
  + index`) and rejects default uids outside the allocatable EGB site range
  (`1..=MAX_ALLOCATABLE_SITE_UID = 0x5FFF_FFFF`; `0x6000_0000..=0x7FFF_FFFF` is reserved for
  internal unit uids); synthesis consumes `SynthesisBinding::great_work_uids` and fails closed on
  a missing, colliding or non-allocatable binding. Pinned city uids outside the range refuse that
  region (`uid-range`).

  **Default low region-view box uids:** the native region view reads a city-state unit's
  `0x29BFE583` site bin through `kResourceRegionalBoxUniqueID` and clamps values at or above
  `REGION_VIEW_BOX_UID_LIMIT = 1_000_000` to the `1000000` placeholder, then keys
  `mRegionViewItems`/`mBoxes`/`mGreatWorksRegional` by that amount (see the region-view limits).
  Every city uid and Great Work site uid of an unpinned map therefore stays below the limit: uids
  that follow from its names lie in `100000..1000000`, local ones start at
  `REGION_VIEW_BOX_UID_BASE = 1026`, and a shared-plot Confluence gets `1026..=1030` with
  Great Work `1032` even on a fresh allocation state (no pre-seeded pins). A region with an
  existing high (`0x534D0000+`) city pin is a legacy region: its pins are kept and its remaining
  uids stay high (behaviour-compatible; its region view remains clamped; no silent remap).
  **Shared-plot rules:** a shared-plot region requires the retail region-unit slot uid
  `1024 + slot` (`shared_plot_great_work_slot_uid`; Great Work slot `N+3`, Confluence `1032`),
  and its anchors stay in `1026..=1024 + N + 2`. Its table hard-wires the Great Work slot and
  generates regular/tail slot uids from `1024 + N + 4` upward (slot 9 route controller at `1033`),
  so an occupied slot uid, a Great Work count other than one, or a low anchor uid outside the
  retail anchor range refuses the region with a typed `shared-plot-uid` conflict (no winner); it
  never substitutes the next low uid. Because those generated uids occupy the low block
  `[1024, SHARED_PLOT_LOW_UID_BLOCK_END)`, any batch containing a shared-plot region starts every
  other region's low uids at `SHARED_PLOT_LOW_UID_BLOCK_END = 16384` (F-11: a non-shared low
  region can never equal a generated shared-plot uid, e.g. slot 13 `1037`). Occupied low uids are
  skipped; default low allocation needs no persisted pins.
  City uids and Great Work slot uids are pinned in `allocation-state.toon`, so other regions don't
  move them.
- **Validation (`invalid-great-work`):** finite coordinates; positive finite footprint no larger
  than the region; footprint inside the region; no overlap with any city's effective map box or
  another slot (touching edges allowed); safe unique `id` disjoint from city names; non-empty
  `name` within `MAX_FIELD_LEN`; at most one slot per city; default site uids representable in the
  EGB site bin (global collision-freedom is enforced by allocation and `SynthesisBinding`).
- **Emission:** retail template metadata `map.greatWorks` = `[{name, x, y}]` (EP1 shape;
  integers, declaration order); `mapGeometry.greatWorks` (additive in
  `simoder.region.map.v1`, emitted only when slots exist so mods without Great Works keep
  identical `mapGeometry` bytes) = `[{id, name, xMeters, yMeters, widthMeters, heightMeters,
  siteUid}]`.
- **Units/EGB:** regional unit table emits one `0x0EAA3965` site unit (`uid = allocated site_uid`)
  and two `0xDA9FC2BA` support units per declared slot, attached or not (unattached slots connect
  only to their support units and have no marker/trade/connectivity links); each city unit table
  carries one `0x32324E80` proxy per slot, and attached slots also get an `0x8C214A11` link.

### `routes.toml`: roads, rail, waterways, portals, edge markers and `[trade]`

`regions/<region>/routes.toml` is optional. When it authors any transport path (roads, rail or
waterways), portals or edge markers, `[map]` must be present (city positions give the region page
frame). Strict camelCase; unknown keys are `unknown-field`; TOML errors are `invalid-manifest`.

```toml
# Road polyline in region-page metres (origin = region centre, +x east, +y north).
[[roads]]
id = "a-spine"                 # optional unique safe identifier
class = "highway"              # optional: highway (default) | connector | bridge | ramp | access | stub | city-spur | great-works-access
order = 0                      # optional 0..=4095, unique across all transport paths
zMeters = -846.0               # optional per-path elevation (-4096..=4096 m)
points = [[-10240.0, -16384.0], [-10240.0, 16384.0]]   # >= 2 distinct consecutive points

# Additive rail / waterway EcoPathSet paths (each requires >= 1 [[roads]] entry and [map]).
[[rail]]
id = "rail-north"
class = "rail-a"               # required: rail-a | rail-b | rail-c | rail-d
order = 15
zMeters = -858.0
points = [[-10240.0, 16384.0], [-10240.0, 0.0]]

[[waterways]]
id = "channel"
class = "water-a"              # required: water-a | water-b | water-c
order = 16
points = [[-10240.0, -8192.0], [-10240.0, -16384.0]]

# Optional per-city RoadPortal (region coords); one entry per city.
[[portals]]
city = "a1"                    # must name a city of the region
xMeters = -10240.0
yMeters = 12288.0

# Optional explicit border edge markers (region coords; 0.96 border band, within 512 m of a road).
[[edgeMarkers]]
xMeters = -10240.0
yMeters = -16384.0

[trade]
mode = "auto"                  # "auto" (default) | "explicit" | "none"; see below
pairScope = "connected"        # auto: "connected" (default) | "all"
regionGroup = "greatWorkConnected"  # auto: "greatWorkConnected" (default) | "all" | "none"
```

- **Coordinates and geometry:** region-page metres, same origin/axes as `[map]`; road points must
  be inside the region. A road is a polyline; consecutive points are segments. The validator builds
  a **planar graph**: shared vertices connect, and segments are additionally split at proper
  X-crossings and at any road vertex lying on another segment (T-junctions / collinear endpoints;
  geometric tolerance `1e-6` m, node identity quantised to 1 mm). Connected components are
  deterministic. **EGB synthesis welds shared vertices only, so authors must list every junction
  as an explicit vertex in the road polylines** (Fixtures A/B do). The format graph also accepts
  implicit crossings/T-junctions for validation/connectivity, but synthesis then fails closed
  (`SynthesisError::RegionalEgb` / `RoadNetworkError::ConnectivityMismatch`) rather than emitting
  a road graph whose actual connectivity disagrees with `RegionConnectivity`.
- **Road classes (one symbolic-to-native entry table):** every road class participates equally in
  road-graph connectivity, the edge-marker trail, Great Work attachment and trade, and each keeps
  its pinned native EcoPathSet path entry id: `highway` `017A430A` (default; retail
  `highway_ground`, 9 Confluence 69 paths), `connector` `017A430A` (legacy authoring alias, no
  distinct native entry), `bridge` `4CB8F48E` (retail `highway_bridge`, 2), `ramp` `5203387D`
  (retail `connector_ramp`, 4), `access` `173E62C1` (retail `access_piece`, 8), `stub` `7BCA0112`
  (retail `connection_stub_128m`, 3), `city-spur` `6F3F4505` (retail `city_entry_spur_region`, 1),
  `great-works-access` `BFE01791` (retail `greatworks_access_spur`, 1). Unknown classes fail closed
  with `invalid-road-network`. **Portal attachability is narrower:** only `highway`/`connector`,
  `bridge`, `ramp` and `stub` (the single-owner `transport::is_portal_attachable_entry` predicate,
  including the unlisted upstream tunnel `F77CACD0`) can host a `[[portals]]` entry or a derived
  portal; `access`, `city-spur` and `great-works-access` stay full road segments for connectivity
  and the edge-marker trail but cannot host a portal.
  **Curves and dry overpasses:** a multi-vertex path is emitted with Smooth Catmull-Rom tangents
  by the path-set encoder, so curved ramps need at least one interior vertex (two points stay
  straight). A grade-separated overpass is authored as a continuous highway plus a `bridge` deck
  spanning the crossing mid-segment with a different `zMeters` (for example +8 m) and no shared
  vertex at the crossing; explicit ramp arm vertices attach the deck's far side to the highway.
  The synthesis test `dry_overpass_with_curved_ramps_keeps_the_highway_crossing_unwelded` covers
  a dry bridge crossing unwelded with multi-vertex ramp arcs; validation/planning reconcile the
  crossing as grade-separated rather than an at-grade junction.
  **Ownership:** EcoPathSet path-entry ids are a separate native-identity namespace —
  `simoder-formats::symbol_dictionary` / ADR-0010 define no path-entry category, so
  `schema4::transport::TRANSPORT_ENTRIES` is the single owner. Raw hex stays confined to that
  provenance table, tests and this document; `routes.toml` remains symbolic and fails closed on
  unknown classes. A future dictionary category can replace the table without changing authoring.
- **Rail and waterway classes (`[[rail]]`, `[[waterways]]`):** additive EcoPathSet-only paths;
  they never enter the road graph, connectivity, portals, edge markers, Great Work attachment or
  trade. `class` is required: `rail-a` `7B7A0394` (retail `rail_a`, 11), `rail-b` `6F140E38` (12),
  `rail-c` `C24E2FF4` (6), `rail-d` `5509DDA9` (7); `water-a` `04F90CCD` (retail `water_a`, 10),
  `water-b` `F2C46AA3` (4), `water-c` `B6D30176` (3). These names are **Simoder authoring roles**
  assigned to the Confluence 69 rail/water entries (OpenSCP `sc-map` labels them
  `RAIL_GROUND`/`RAIL_BRIDGE`/`RAIL_TUNNEL`/`RAIL_TRESTLE` and `SHIPPING_SHORE`/`SHIPPING_MAIN`;
  `B6D30176` has no upstream name), not EA-official semantics. Rail and water paths require at
  least one `[[roads]]` entry and `[map]`; they share the transport path coordinate/point/id rules and
  use the same `order` and `zMeters` fields. Rail/water endpoints in the 0.96 border band never
  derive edge markers or mark a component external; only road endpoints and `[[edgeMarkers]]` do.
- **Global `order` and `zMeters`:** `order` is optional; when declared it must be in `0..=4095`,
  unique across **all** transport paths (roads + rail + waterways) and present on every path
  (all-or-none). It can mix modes, so a converted retail path set keeps its retail path order
  (`path_slot == order` when every path is a junction-free chain; a path that splits at an
  interior junction emits its consecutive arms at that position). Without `order`, paths emit in
  declaration order: roads, then rail, then waterways. `zMeters` is an optional per-path constant
  elevation in metres (`-4096..=4096`, finite): roads default to the road graph elevation
  (`HIGHWAY_Z = -846`), rail to `-858`, waterways to `-863`. Default basis: `-863` is the retail
  Confluence 69 water mean (`-863.12` m); `-858` for rail is a Simoder convention for the low
  Confluence rail paths (the retail rail mean is about `-824` m because bridge/trestle paths sit
  higher), not a retail-wide average. It applies to every EcoPathSet
  vertex of that path. The RoadPortal `z` resolves from the attached road path at the portal and
  the city edge-marker `z` from its exit-trail path at the marker (both fall back to
  `road_elevation` when the path omits `zMeters`); Great-Work, CityBox and other ground-unit `z`
  stays `road_elevation`; region plot anchors use each city's derived F0 centre
  terrain (`anchor_z`, `word / 32 - 1024`; flat `-846` without region terrain), and per-point
  elevation is not authorable. Shared 2D
  vertices weld within one transport mode and
  take the first emitted path's `z`, so differing per-path elevations never disconnect a junction.
- **Path-set encoding (native road-curve contract):** EGB emits each authored road, rail or
  waterway polyline as one or more EcoPathSet v6 paths, splitting it into a separate path at
  every interior vertex whose welded point degree is not 2 for that mode. Every emitted path is
  therefore a chain whose interior vertices have exactly two incident half-edges. This is
  required by the engine's road curve builder (`0x60d640` with end-ring walker `0x60a0e0`): it
  advances to the next segment only when the ring walk across a path interior takes exactly one
  step and the next segment has the same `path_slot`, and it still returns the declared segment
  count when curve writing stops early, so an unsplit through-junction path left uninitialized
  curves and hung the load. Split arms keep the authored route's entry id (all classes,
  including rail/water paths); `path_slot` equals the path index, segments and point rings keep
  insertion order, and Smooth tangents are generated per emitted path (chord at path endpoints,
  central difference inside). Shared 2D vertices weld within one transport mode (roads with
  roads, rail with rail, water with water); the first emitted path's `z` wins for the shared
  point. A rail/water crossing at the same XY with a different elevation stays a separate point;
  the upstream `sc-map` encoder still welds identical 3D points across modes, so keep rail/water
  elevation distinct from road elevation at a shared XY if a crossing must stay separate. Authors
  list junction vertices explicitly in the road polyline and do not need to split arms: a single
  polyline passing through a junction and the same arms authored as separate polylines in the
  same order produce the same path set. The v6 wire encoding itself is delegated to the upstream
  `sc-map` crate (`encode_paths_smooth` for Smooth tangents, `encode_paths` for Chord), pinned to
  the workspace's public `fluffy-open-scp` revision; this crate supplies
  input validation with route/vertex locations, mode-aware 2D canonicalisation, the junction
  split, and the decoder. **Roads-only byte identity:** legacy `highway`/`connector` authoring
  (no rail/water paths, no new fields) reproduces the pre-transport path-set bytes; a committed
  test pins the base `efdd21df` region/city EcoPathSet SHA-256.
- **Portals (one RoadPortal per city when a road network is authored):**
  - authored `[[portals]]` must lie inside the region and within **1 m of a portal-attachable road
    segment or vertex** (`PORTAL_ROAD_TOLERANCE_METERS` = 1.0 m plus a 1e-6 f64 epsilon;
    `highway`/`connector`, `bridge`, `ramp`, `stub`). A portal on `access`, `city-spur` or
    `great-works-access` is rejected with `invalid-road-network` naming the road class, instead of
    passing validation and failing synthesis; a portal within 1 m of an attachable road is accepted
    even when a non-attachable road is closer, and attaches to the attachable component. EGB
    synthesis uses the same single-owner predicate and its own 1.001 m f32 tolerance (1 m plus a
    1 mm rounding margin), so every portal validation accepts is also accepted by synthesis (a
    portal 1..512 m off the road is `invalid-road-network`);
  - default when omitted: perpendicular foot of the city's `[[map.cities]]` centre on the nearest
    **portal-attachable** road, provided that road is within **4096 m**
    (`PORTAL_DERIVATION_MAX_DISTANCE_METERS`); the portal attaches to that road's component. A
    non-attachable road closer to the centre is skipped; a city with no portal-attachable road
    within 4096 m is `invalid-road-network` (author a portal-attachable road or an explicit
    portal);
  - the RoadPortal unit's `z` is the elevation of the attached portal-attachable road path at the
    portal (interpolated along the nearest attachable segment; `road_elevation` when that path
    omits `zMeters`, and the welded point elevation when the portal sits on a shared junction
    vertex). Great Work, CityBox and other ground units keep `road_elevation`; the region plot
    anchor uses the city's derived F0 centre terrain (`anchor_z`, `word / 32 - 1024`).
- **Great Work attachment:** a slot attaches to the road component when its centre is within
  **512 m** (`GREAT_WORK_ROAD_TOLERANCE_METERS`) of the graph; otherwise it is reported unattached
  (`great_work_component == None`), has no trade rows and does not appear in connectivity. A slot
  therefore never needs its own road endpoint; a road through/beside it attaches it (Caspiar slots
  sit 101–119 m from a road node).
- **Edge markers and external access:** a component is **external** when at least one marker
  attaches to it. Authored `[[edgeMarkers]]` must lie in the outer border band — `|x| >= 0.96 *
  regionWidth/2` or `|y| >= 0.96 * regionHeight/2` (`EDGE_MARKER_BORDER_FRACTION = 0.96`; for
  `32768 m` that is `15728.64 m` from the centre) — and within **512 m**
  (`EDGE_MARKER_ROAD_TOLERANCE_METERS`) of the road graph. Road polyline **endpoints** in the band
  derive markers automatically (the Vanilla `0x22DD0345` endpoint convention); authored markers
  replace a derived marker at the same position. A road crossing the border without ending there
  needs an explicit marker.
- **Synthesized city border reach (fail-closed synthesis check):** every **synthesized** city's
  portal road must reach that city's own box border (the road trail from the portal exits the city
  box half extents `[widthMeters / 2, heightMeters / 2]`) so EGB can place its `0x22DD0345` edge
  marker 80 m inside the border. The marker walk starts at the portal's nearest portal-attachable
  road segment and follows **every road class** (including `access`, `stub`, `city-spur` and
  `great-works-access`) through degree-2 vertices to the nearest degree-1 chain endpoint; a
  multi-branch junction is not a chain endpoint. A Confluence-style hub whose road leaves the city
  box through an access piece, or a stub plus city spur entering the box, therefore still places
  its marker; a short portal road whose chain stays wholly inside the box fails. This is a
  synthesis check, not a validation rule: such a road passes `invalid-road-network` validation but
  fails `plan_region`/mount with `MissingEdgeMarker` (`regional EGB synthesis failed: city N has
  no road edge-marker placement: its portal road does not reach the city box border`). Author the
  road to the city border. Schema 4 mods cannot ship an authored `city.egb` (`disallowed-egb`), so
  every city's portal road is subject to this check. Marker **rotation** follows the exit-trail
  segment carrying the marker toward the city border (any road class), so a bent `access`/
  `city-spur`/`great-works-access` exit turns the marker along its own exit heading and an outside
  portal points from the marker back toward the border entry; row 1 (`+Y`) is the outward tangent.
  Marker **elevation** is that carrying exit-trail segment's path `z` at the marker (interpolated
  along the segment; `road_elevation` when the path omits `zMeters`), so a marker on a non-attachable
  `city-spur`/`access` exit follows that exit's elevation instead of the portal's road elevation.
- **Connectivity API:** `RegionRoads::connectivity` (`RegionConnectivity`) exposes
  `components()`, `component_count()`, `city_component(city)`,
  `great_work_component(index)`, `city_reaches_city(from, to)`,
  `city_reaches_great_work(city, index)`, `great_work_reaches_city`,
  `great_work_reaches_great_work`, `city_reaches_external(city)`,
  `great_work_reaches_external(index)`, `connected_cities_of_great_work(index)`,
  `great_works_reachable_from(city)`, `cities_reachable_from(city)` and
  `reachable_city_pairs()`. `ConnectivityComponent` lists `roads`, `cities`,
  `great_works` and `has_external`. `RegionRoads` also exposes `roads`
  (`RegionRoad { id, class, points, order, z_meters }`), `rail` (`RegionRail { id, class, points,
  order, z_meters }`), `waterways` (`RegionWaterway`), `portals` (`CityPortal { city, x_meters,
  y_meters, source }` in `[[map.cities]]` order) and `edge_markers` (`EdgeMarker { x_meters,
  y_meters, source }`; authored first, then derived), plus `portal_for(city)`, `roads_of_class`,
  `rail_of_class` and `waterways_of_class`. `schema4::transport` exports the entry table
  (`TRANSPORT_ENTRIES`, `TransportEntry`, `TransportMode`, `transport_entry`,
  `transport_entry_by_id`, `transport_mode_for_entry_id`), the class enums (`RoadClass`,
  `RailClass`, `WaterClass`, `entry_id()`), the path elevation/order constants and the `order`/
  `zMeters` bounds. These are the EGB-consumption contract for site-0/city-state EcoPathSet
  emission, RoadPortal units and edge markers.
- **Validation (`invalid-road-network`):** missing `[map]` with any transport path; a path with
  fewer than two points, non-finite/out-of-region point, non-distinct consecutive points, unknown
  or missing class (`rail`/`waterways` require `class`), unsafe or duplicate `id` (unique across
  roads + rail + waterways), `order` outside `0..=4095`, duplicate `order`, partial/all-or-none
  `order`, or non-finite/out-of-range `zMeters`; unknown/duplicate portal city or a
  non-finite/out-of-region portal, an authored portal on a non-portal-attachable road class
  (`access`, `city-spur`, `great-works-access`) or one off the portal-attachable graph; a city
  with no portal-attachable road within 4096 m; rail/waterways,
  portals or edge markers without a road; edge marker out-of-region/outside the 0.96 band/off-road/
  duplicate.

### Trade routing table (`08068AEE`)

The retail state table `08068AEE:<catalog>:F9B19BD3` (bound by template property `0x19F5C77C`,
which still points at the same TGI) is the trade-package routing table. Wire format (big-endian,
verified 15/15 against `SimCityDataEP1.package`):

```text
u32be version = 0
u32be n;  n × (lookupUID, outUID, tradeID, targetSite)
u32be m;  m × (sourceSite, inTradeID, outUID, outTradeID, sourceSite)
```

An empty table is 12 zero bytes (version 0, n = 0, m = 0); mods without route/trade authoring keep
that byte-identical payload.

Trade ids (closed set): `0xCCCCCCC2` self/region connection (`TRADE_SELF_ID`); `0xAAAAAAA2`
per-city region link; `0xB1111112`…`0xB8888882` pairwise `B1..B8`; `0xDDDDDDD2` Great Works
(`TRADE_GREAT_WORK_ID`); `0xEEEEEEE2` region group. The retail self-special second row uses
`inTradeID = 2`.

`[trade]` modes:

- **`auto`** (default; also used when a road network is authored and `[trade]` is omitted):
  `CCCC` + `AAAA` rows for every city; `B` rows over the pair set (`pairScope =
  "connected"` default = road-reachable city pairs only; `pairScope = "all"` = every city pair,
  Vanilla Caspiar's all-pairs table) grouped by round `r = i XOR j` over 0-based city indices
  (`r > 8` folds into `B8`; six cities reproduce Caspiar's grouping exactly — `B1` =
  adjacent pairs, `B2..B7` cross pairs); `DDDD` rows for each Great Work over its
  road-connected cities only; `EEEE` rows over `regionGroup` cities
  (`greatWorkConnected` default = cities connected to at least one Great Work, `all`, or
  `none`).
- **`explicit`**: `selfSites` (default all cities, `CCCC` rows), `regionSites` (default all
Sites are **symbolic** (city names and Great Work `id`s), resolved at synthesis to the allocated
binding uids. Row uids (`lookupUID == outUID`) are allocated sequentially from the first free uid
after the region's site uids (`max(city uids ∪ Great Work site uids) + 1`, skipping every site
uid): `A` rows in city order, then `B` rows (group order, pair order, first city row then second
city row), then `E` rows (group order, city order); self rows use the city uid and Great Works
rows use the allocation-owned slot uid (`SynthesisBinding::great_work_uids`). This keeps
the allocation authoritative: local low box uids start at `REGION_VIEW_BOX_UID_BASE = 1026`,
  legacy high pins keep `0x534D0000+`, and mods never read retail uids.

Deterministic emission order: first rows = self (city order) → `D` (Great Work order, connected
cities in city order) → `A` (city order) → `B` (pair-group order, pair order, first then second)
→ `E` (group order, city order); second rows grouped by city order and sorted by trade id
ascending (`0x2` self-special, `AAAA`, `B1..B8`, `CCCC`, `DDDD`, `EEEE`). Every self
city carries both retail self rows `(city, 2, city, CCCC, city)` and `(city, CCCC, city, CCCC,
city)`. **Explicit mode is normalized to this same order** regardless of author listing order:
`selfSites`/`regionSites`/`cities` in city order; `B` groups in ascending `B1..B8` order with
pairs normalized to city order and sorted by city rank; `D` links in Great Work order with cities
in city order (multiple links for one slot merge); `E` groups with cities in city order and groups
sorted lexicographically by city-rank sequence.
Deterministic emission order: first rows = self (city order) → `D` (Great Work order, connected
cities in city order) → `A` (city order) → `B` (pair-group order, pair order, first then second)
→ `E` (group order, city order); second rows grouped by city order and sorted by trade id
ascending (`0x2` self-special, `AAAA`, `B1..B8`, `CCCC`, `DDDD`, `EEEE`). Every self
city carries both retail self rows `(city, 2, city, CCCC, city)` and `(city, CCCC, city, CCCC,
city)`.

Row validation (`validate_trade_rows`, public; runs on every built table and usable by the offline
verifier): first rows `lookupUID == outUID`, known trade id, `targetSite` a city; non-GW
`outUID`s unique; `DDDD` rows only for a Great Work slot and a city road-connected to it
(multiple `DDDD` first rows share the slot uid, one per connected city, as in Vanilla); second
rows `sourceSite == last field`, known trade ids, `(outUID, outTradeID)` resolves to a first row
(`DDDD` resolves to the slot row for the source city; `inTradeID = 2` self rows resolve to the
`CCCC` self row for the source), and `(sourceSite, inTradeID)` resolves to a first-row target
for non-self rows; every first row is referenced by a second row. `decode_trade_routes` /
`encode_trade_routes` / `TradeTable::{encode,decode}` implement the wire format with strict
version/length/row-count bounds (≤ 4096 rows).

Authoring validation (`invalid-trade-routes`): unknown mode/scope, fields used outside their
mode, `mode = "auto"` with `pairScope = "connected"` when no road network is authored (there is
no connectivity to derive road-reachable pairs from; use `pairScope = "all"` or author `[[roads]]` —
without roads `all` emits self/region-link and all-pairs `B` rows with no `D`/`E` rows, and
omitting `[trade]` keeps the empty 12-byte table), unknown/duplicate sites, pair `tradeId` not in
`B1..B8`, self-pair, duplicate unordered pair, empty pair group, unknown Great Work, Great Works
link without a road network or to a non-road-connected city, duplicate link, empty/duplicate
region-group city.

**Fixtures A/B reference counts** (see ignored investigation evidence):
Fixture A1 (`pairScope = "all"`, 6 cities / 2 Great Works) → 50 first / 56 second rows; Fixture A2
(`pairScope = "connected"`) → 26 / 32 rows (`B1` only: the 3 cluster pairs); Fixture B → 66 / 72
rows; Fixture B2 (T2 top spine detached, `y 4096..12288`) → 52 / 58 rows (T2 has no `B`/`D`/`E`
rows; E covers 5 cities).

### Limits of the format slice

- **EGB synthesis is wired when roads are authored** (`plan_region`/`plan_city`): the region state
  carries the authored EcoPathSet v6 transport network (roads, rail and waterways) in region
  coordinates plus the regional unit table (Great Works site/support units for every slot, cluster
  plot anchors with 22 retail bins and two plot auxiliaries per city; Tier R1), and each synthesized
  city state carries the whole network translated by
  `-city origin` plus the city unit table (city boxes, Great Works proxies/links, trading hub, road
  portal, local portals, trade links, edge markers, highway junction). Mods without roads keep the donor corridor bytes. Every
  city state is synthesized; nothing authored is bypassed or passed through (any `*.egb` in the mod
  is rejected with `disallowed-egb`). `plan_region`/mount select `UnitOptions::full()`
  (Tier R2 pair markers and Tier C2 trade links included).
- <a id="trade-links-between-cities"></a>**Trade links between cities:** a pair of cities is keyed
  by the XOR of their binding indices, `family = (xor + 4) % 8`. Both cities link to each other with
  `0x4109A3C8 + family` (XOR 1..7 = `CD`, `CE`, `CF`, `C8`, `C9`, `CA`, `CB`), and the region state
  holds two `0x98222E38 + (family ^ 1)` pair markers, one per direction, each connected to its own
  city anchor and to the other marker. A pair with an XOR of 8 or more gets no link. Retail regions
  of up to seven cities follow this table; larger retail regions do not always.
- <a id="highway-junction-and-road-portal"></a>**Highway junction and road portal:** every city state
  with an authored road gets one highway junction (`0xCDC29DB0`). The zone tools stay locked in a city
  without one. Regions without `routes.toml` get none.
  - *Road with an entry node* (exactly one `highway`/`stub` piece meets exactly one
    `access`/`city-spur` piece that leads into the city, on or outside the city border): the junction stands on that node, and
    the RoadPortal unit moves out along the highway, outside the city border: to the first crossing
    (three `stub` pieces, two of them straight on) at 800 m or more by road. A highway without such a
    crossing gets the unit on a portal-attachable road piece about 900 m by road from the junction,
    never on a piece that touches it; that has not been tried in the game. The authored or derived portal still decides the entry road, connectivity and
    the edge marker. In 145 retail first states all 172 junctions stand on such a node, and all 484
    border units are 812 m or more from it.
  - *Any other road*, or a highway of less than 800 m beyond the node: the RoadPortal stays at the
    portal and the junction stands on the entry road 60 m outside the city border (nearer or on the
    border when the road ends sooner). No retail state does this. The zone tools open, but power and
    water bought from another city may not arrive.
- **Rail and waterways are additive only:** they require at least one `[[roads]]` entry and `[map]`;
  a rail/water-only transport network is rejected (`invalid-road-network`). They contribute paths
  only — no rail/boat/air portal units, no road connectivity, no trade rows, and their border-band
  endpoints never derive edge markers or make a road component external.
- **Elevation is per path, not per point:** `zMeters` is one constant elevation for all vertices of
  a path; per-point z is not authorable. A RoadPortal's `z` resolves from the attached road path at
  the portal and a city edge marker's `z` from its exit-trail path at the marker (falling back to
  the road elevation, `HIGHWAY_Z = -846` for regions, when that path omits `zMeters`); Great Work,
  CityBox and other ground-unit `z` stays the road elevation, while region plot anchors use each
  city's derived F0 centre terrain (`anchor_z`, `word / 32 - 1024`). Defaults are road
  `-846`, rail `-858` (a convention for the low
  Confluence rail paths; the retail rail mean is about `-824` m), and water `-863` (the retail
  Confluence water mean is `-863.12` m). At a shared 2D junction the first emitted path's
  elevation wins, so a
  per-path mean-z conversion keeps connectivity but flattens the junction to that first path's
  elevation. Distinct modes with identical 3D coordinates are welded by the upstream `sc-map`
  point table; keep rail/water elevations different from road elevation where a crossing must stay
  separate.
- **Entry table is the pinned Confluence 69 set:** the eight road symbols (seven native entries
  plus the `connector` alias), four rail symbols and three water symbols above are the only
  accepted classes. Other retail transport entries (for example the tunnel `F77CACD0`, absent from
  Confluence 69) are not authorable yet and fail closed as unknown classes. EcoPathSet path-entry
  ids have no `symbol_dictionary` category; `schema4::transport::TRANSPORT_ENTRIES` is their single
  owner and mod files stay symbolic.
- **Retail path order:** `order` preserves the authored path order, and `path_slot == order` when
  every path is a junction-free chain. A road polyline that passes through a junction is still
  split into consecutive arms at that position, so its later paths take later slots; convert
  retail paths already split at junctions to keep exact slot indices.
- **Confluence EP1 bootstrap cities keep their EP1 city path set:** a shared-plot region matching
  the five EP1 Confluence city states keeps each city's runtime EP1 EcoPathSet in the city state
  (existing EP1 behavior); the region state carries the full 81-path transport network, and
  generic (non-bootstrap) cities carry the full network translated by `-city origin`.
- **One road portal per city:** the retail Confluence four-road-portals-per-city (one per ordered
  pair, at destination hubs) and rail/boat/air portals remain outside Schema 4; a converted
  region can only author one portal per city (the retail destination hub).
- The trade table is a routing table only; whether the engine gates trade/commuters by the physical
  road graph is still open (Fixture A1 vs A2).
- Collinear overlapping road segments are not merged: their shared endpoints connect (nodes weld),
  but no overlap-length topology is inferred.
- Portals must be unique per city and within 1 m of a portal-attachable road (`highway`/`connector`,
  `bridge`, `ramp`, `stub`); `access`, `city-spur` and `great-works-access` cannot host a portal.
  Every city of a road-authored region needs a portal-attachable road within 4096 m, so a
  deliberately road-less city is not representable while a road network is authored (disconnect a
  city by detaching its road, as in Fixture B2).
- Synthesized cities whose portal road does not reach their own box border fail closed at
  plan/mount (`MissingEdgeMarker`, see `routes.toml` above); mods cannot exempt a city with an
  authored `city.egb` (the validator rejects any `*.egb` with `disallowed-egb`).

## Discovery and installation

A Schema 4 region mod is installed as `<game>/mods/<mod-id>/`; the **directory name is the mod
id** — it is the key in `state.toon`'s `enabled` list, the id shown in the Mods list and the
`mod_id` handed to the region loader (`ModManager::enabled_mod_directories()` → region
declaration pass). The Schema 4 `mod.toml` carries only `schemaVersion = 4`,
`contract = "simoder.region"` and `[[regions]]`; there is no `[metadata]`/`[scripts]`/patch block
and no extra install field. Display metadata defaults to the directory name (`version = "0.0.0"`,
empty author); the Mods list and `regionFailures` carry the real region status.

`ModManager` discovery consults the shared route detector (`schema4::detect_mod_route`) **before**
the generic schema-2/3 manifest parser: a Schema 4 directory becomes a manager candidate with the
`ModPayload::Schema4` marker (no generic asset/vanilla validation, no generic parser), so
`set_enabled`/`state.toon` restore/`enabled_mod_directories()` treat it like any other enabled mod
and the region loader receives it at startup and on every live declaration re-apply. A malformed Schema 4 `mod.toml` (still detected by
the tolerant `schemaVersion = 4` scan) is enrolled too — the validator reports `invalid-manifest`
(or the appropriate `RuleId`) through the region declaration pass and the Mods list `Failed`
surface (T7); discovery never logs `Skipped mod directory` for a Schema 4 route. Schema-2/3 mods
and legacy `region.toon` mods keep the generic parser unchanged.

The startup has a second scan for native modules (`win32_native.rs`
`scan_and_load_native_mods`, which looks for `[native]` DLL declarations in schema-2/3 manifests
and logs `Discovered mod`/`Skipped mod directory`). It uses the same Schema 4 route check and
**skips Schema 4 directories before the generic parser** with a `Debug` line; Schema 4 has no
`[native]` declaration, so no native module is loaded for it (a directory that happens to contain
`.dll` files gets one accurate `Warning` saying Schema 4 has no `[native]`, never the generic
manifest parse error). A malformed Schema 4 manifest is skipped by this native scan as well and is
reported by the validator (`invalid-manifest`) through the ModManager/region-loader and Mods-list
paths. Native module loading for schema-2/3 mods is unchanged.

The discovery fingerprint for a Schema 4 mod is a bounded tree digest over `mod.toml` plus the
sorted source files (regular files only; symlinks/reparse points refused; ≤2048 files,
≤256 MiB), so edits show up as pending changes and trigger hybrid live hot-reload (session-safe
edits apply live; structural active-city edits stage `pending_next_load`; malformed declarations
fail closed with `REGION_HOT_RELOAD_REFUSED`).

## Loader behaviour and mount preparation

At startup the d3d9 loader (`crates/simoder-d3d9/src/region_engine/region_declaration_loader.rs`)
routes each enrolled mod through `schema4::detect_mod_route`:

- `Schema4` (`mod.toml` declaring `schemaVersion = 4`, even a malformed manifest → mod error with a
  stable rule id) → schema-4 batch, activation order = enrolled order;
- `Legacy` (`region.toon`, schema-2/3 manifest) → the existing legacy declaration path, unchanged;
- `Neither` → debug skip.

`prepare_schema4_mods` loads + validates + allocates + synthesizes; the plan's `schema4-*` lines are
relayed (`info` for summary/mounted, `warning` for conflicts/failures, mod-attributed where the line
names a mod): `schema4-mount mods=… regions=… mounted=… failed=… failed_mods=… conflicts=… slots=…`,
`schema4-region-mounted region=<mod>:<region> slot=<n> cities=[…] package=<sha> bytes=<n> cache=<sha>
numbers=<name or local>`,
`schema4-conflict …`, `schema4-mod-failed mod=… rule=… location=…`, `schema4-region-failed …`.
Failures never abort sibling regions or the legacy path. A `FailedMod` is a mod that could not be
loaded (manifest/layout/legacy); a `FailedRegion` is an allocation/conflict failure.

Per mounted region the loader: writes the receipt-only derived cache (`write_mounted_region_cache`,
mods dir = parent of the mod root; `manifest.json` only, no `.package`); reloads the region source
and builds the loader `RegionDeclaration` (`box = city name`, `environment = allocated env`,
profile from extents/rasters, resource label
`cache/regions/<mod-id>/<cache-key-digest>/manifest.json`), seeds the allocated slot (the applied
slot must equal `MountedRegion.slot`) and applies it through the existing `apply_region`
registration; records a `DeclaredRegionPackage` carrying the in-memory derived package bytes
(`DeclaredRegionPackageSource::Memory`, mounted through an in-memory stream, never read back from a
cache file) and the derived cache label. Fresh-city fallback is declared from the schema-4 identity: template = region
name, city sites = allocated city uids, city environments = allocated environments, region
environment alias = `RetailTemplate::region_group` (the synthesized regional site-0 EGB
environment, derived per region from its numeric id; `0x6BEC5DFF` for the shipped identity); the
profile-side bootstrap overlay is prepared when provable and attached.

The loader runs at startup and is **re-applied in-session** when the enabled region-declaring mod
set changes: enabling a region-declaring mod in the Mods menu (or MCP
`simoder_set_mod_enabled`) re-reads its declaration, reuses its stored slot/allocation pins, mounts
its declared package through the streaming bridge, and refreshes the launcher's `RegionTemplates` /
`PlayingRegions` caches so Play/Create Game lists update without a restart. Disabling the mod
unregisters its declaration-owned profiles and retires its mounted packages; the slot and
allocation pins stay so re-enabling restores the same identity, and region saves are never deleted.
Ordinary mod toggles do not re-run the declaration pass. The region-scoped Mods modal's per-region
override still gates scripts/raw resources only; declarations follow the global enabled set.

Editing a mounted schema-4 tree's *script* or declaration uses the hybrid live hot-reload path
(`evaluate_region_hot_reload` → `RegionEnvironmentRegistry::commit_region_reload`): malformed
declarations fail closed before staging with `REGION_HOT_RELOAD_REFUSED`; valid declarations with
no active city or session-safe edits apply live without pruning declared profiles; and structural
edits to a currently loaded city keep the live city profile untouched while staging
`pending_next_load` (`REGION_RELOAD_PENDING_NEXT_LOAD`) for the next city load or return to menu.
Disable→enable (or a restart) re-runs full package synthesis and template remounting; the full
behaviour matrix is in the
[authoring guide hot-reload matrix](../guides/region-authoring.md#hot-reload-matrix-t9). The
installed `region.toon` carriers remain supported by the legacy path until migrated; the schema-4
path never reads legacy declarations.

## Trust and limits

Mods are untrusted: manifests reject unknown fields; asset paths are allowlisted mod-relative
paths (no absolute paths, separators, `..`, symlinks/reparse points); reads are bounded (TOON
documents ≤ 1 MiB, asset path ≤ 1024 bytes, raster file ≤ 136 MiB, decode/word bounds, state map
budgets); a `.package`/`.scmod`/`DBPF` container anywhere in the mod is refused (`disallowed-container`);
nothing is written next to source files except the derived cache (containment-checked, never inside
a SimCity installation).

## Versioning and compatibility

- Format: `schemaVersion = 4`, `contract = "simoder.region"`. A loader that does not know schema 4
  refuses the mod with a named message; an unknown dictionary role is refused with the role and
  dictionary version (`unknown-role`).
- Versioned contracts: `RESOURCE_DICTIONARY_VERSION = 1`, `RASTER_POLICY_VERSION` (raster policy),
  `SYNTHESIZER_REVISION = "schema4-synthesis-v15"` (v8: derived region group/env and the per-city
  0-based map index in the city environment prop `1B53D525`; v9: T2 cache/overlay split
  with overlay-delivered EcoGame state entries and receipt schema v3; v10: authored `.egb` input
  surface removed, `disallowed-egb`; v11: shared-plot region units/anchors, terrain/water-depth/
  static-base maps, edge-marker fix, road/rail/water transport and EP1 bootstrap city states;
  v12: road-authored region plot anchors + plot auxiliaries and per-city plot-anchor `z`;
  v13: optional `[[map.cities]] anchor` modes and region-spaced city-state `DATA_VIEW`; v14:
  per-city `height.png`/`[rasters] terrain.height`
  removed and city F0/state terrain/`anchor_z`/MetaData `map.cities[].z` derived from the region
  `terrain.png`; v15: south-first synthetic city-state EcoMap terrain/water-depth/forest/soil),
  derived cache schema `"simoder.region-cache.v4"` (receipt-only: `manifest.json`, no persisted
  `.package`), allocation-state schema
  `"simoder.schema4.allocation-state.v1"`.
  The optional `regions/<r>/routes.toml` document is additive (absent = previous behaviour);
  `mapGeometry` stays `"simoder.region.map.v1"` with the additive `greatWorks` array only when
  slots exist; the `08068AEE` table version word is `0`.
- Legacy schema 2/3 (`region.toon`, schema-2 `simoder.authoring`, schema-3 `simoder.raw-resources`)
  has no accept path on the schema-4 route (`legacy-schema`, migration message); the legacy loader
  path still reads installed legacy region mods. Schema-2/3 are the **deprecated carrier**; the
  migration path is the DevTools `simoder-convert migrate` (legacy region mod → editable schema-4
  tree; see [authoring guide](../guides/region-authoring.md)). Simoder itself ships no
  legacy-package migration writer.
- Save compatibility: region identity is the region name; city names and the allocated
  environment/uid/box values are persisted in `region_slots.toon` / `allocation-state.toon`.
  Keeping the mod id, region name, city names and sidecars stable keeps the allocated ids stable;
  deleting the sidecars gives every map new numbers, which saved cities don't match when the map
  had local ones. Fresh cities synthesized by Schema 4 now save
  their state under the allocated city environment, matching the registered profile
  and declared template; old saves whose city environment is a legacy value (e.g. `0xE11F2425`) do
  not match the allocated schema-4 environment and do not load as the same city. ADR-0005 save-compatibility/migration rules are **not implemented** in v1; no silent
  reinterpretation is performed.
- Multi-region: supported end-to-end at the declaration/validation/allocation/synthesis level; each
  region is allocated and synthesized independently. **Multi-city synthesis (T8) is wired** for the
  per-city identity/structural entries: one F0 (`03E421F0:<cityEnv>:8238C400`) and one state
  (`08068AED:<catalog>:<pool[i]>`, 16-entry pool; region state `7439CB9C`) per city, per-city
  `city.environment` props, a multi-city template binding (state keys + uids) and city list
  (uid/env/region-map `Vector2` positions), city F0 derived from the region `terrain.png` crop at
  the city's `[map.cities]` centre (policy F0 side `256/512/1024`), icon fractions in
  `mapGeometry`, and per-city state maps at the
  city's eco side (`128/256/512`) with `stock_layer_default` for non-8 km, and side-generic city
  states (scaled donor fallback or road-authored tail) at the city's own eco side; no `*.egb` is
  shipped by the mod. Multi-city examples are mountable under that state
  policy; live create/save/load verification is pending.

## Not implemented in v1 (explicit limits)

- Authored `eco.png` (`2048²` RGB8) now drives all 341 ED pyramid tiles (`0x03E421ED`), the
  per-city forest/soil EcoMap layers, and the region `59504252` (`forestMapMinMax` / `0xEFE654C7`)
  culling LUT (absent `eco.png` preserves the neutral CapeTrinity zero table and donor ED fill).
  Authored `[[rail]]` intersecting a city plot relocates and rotates `RAIL_PORTAL_ID`
  (`0xA30B4F58`) onto the city-local rail entry; multi-city and mapped regions without
  `routes.toml` synthesize Tier R1 plot anchors (`0x8C9C3F0F`) in `region.state` and `N` low-UID
  CityBoxes (`0xEAD38A03`) per city state (preserving shipped single-city donor byte parity, which now
  applies only to a locally numbered map with city uid `1026`).
- Derived F0 terrain synthesis when `terrain.png` is absent (derived artifact recorded, no F0
  entries; city F0 entries fall back to the flat `5696` field); derived control/normal map
  synthesis (artifacts recorded, no derived entries).
- `terrain.water` / `terrain.pollution` supplied-file readers and region EcoMap layer derivations.
- Synthesized non-8 km city states are implemented (`2048`/`4096`/`8192`/`32768` m): scaled donor
  fallback tail for no-road cities and the translated road tail for road-authored cities; live
  A/B verification is pending.
- Region-map geometry/icons: authored `[map]`/`[[map.cities]]` is implemented —
  validation, canonical `simoder.region.map.v1` metadata, city-list `F01DE4B1` `Vector2`
  (world metres), ADR-0004 icon fractions, retail `boxes`/`map.cities`/`map.greatWorks`
  emitted in the launcher's claim-map units (`1` up to 16 km, `16384 / regionExtent` above),
  per-city claim-card Zoom (`city.icon`,
  else a 350×245 crop of `ui.isometricMap`, else a resized `ui.thumb`/`ui.browseSellSheet`), and
  launcher region-map city-marker scaling to the footprint (`region_engine::map_icon_scale`;
  claim map and resume/region-overview maps; upscaled custom markers use the mounted
  8k/4x4/unclaimed icon variants, while retail templates, `map-icon-city-abandoned` and
  `map-icon-greatworks` cylinders stay retail/author-supplied). `region.icon` remains a
  placeholder pass-through. Still open / needs evidence: live verification of the mounted icon
  resources and markers, in-game region-view 3D markers (CityBox) and region-view captures, live
  claim-map and multi-size/Great-Works/retail region verification, art for the remaining upscaled
  state `abandoned` plus author-supplied icon overrides.
- Not yet pinned by live evidence: whether the engine gates trade/commuters by the physical road
  graph (Fixture A1 vs A2), connector entry encoding for custom maps, and whether a Great Works
  slot needs a road node within a specific distance (format default: 512 m attach tolerance).
- Authored EcoGame state is not a Schema 4 mod input: the validator rejects any `*.egb` file with
  `disallowed-egb`, so there is no authored-state bypass, opaque pass-through or CityBox
  augmentation accept path from a mod. Every city state is synthesized; cities with roads use their
  own per-city box half extents (`widthMeters / 2`, `heightMeters / 2`) for the edge-marker walk
  and non-8 km city states are side-generic (`encode_synthesized_city_state_for_side`).
- Region-view other-city items: the in-game region view (`7CCC548C.js`
  `cRegionViewUIHandler.PreloadData`/`UpdateRegionViewList`) creates items from
  `regionViewUnits` joined with the `0x29BFE583` bin (`kResourceRegionalBoxUniqueID`) and needs
  `mCityDefaultData`. CityBox units (`0xEAD38A03`, one per region city with the `0x29BFE583`
  bin = city uid) exist only in **city-state tails** (Vanilla Caspiar: 6 per city state, none in
  region site-0), so region cluster markers cannot feed the region view; road-authored region
  site-0 states now carry `0x8C9C3F0F` plot anchors (uid = city uid) and plot auxiliaries as a
  parity prerequisite for the native anchor graph / region-view plot targets (R5; see
  ignored investigation evidence §6). The native region-view plot border/hover/pick box
  (`SC::cToolRegion::CreateRegionUnitBorderEffects`, guest `0x100b905c0`) is the region EcoGame's
  single retail 2 km `PlayArea` transformed by the anchor's world transform, so the host now
  carries each city's real footprint as the anchor's uniform scale: `max(box_half_x,
  box_half_y) / 1024` (`2 km` 1.0, `4 km` 2.0, `8 km` 4.0, `32 km` 16.0) with
  `UNIT_FLAG_SCALE` only when the scale is not 1.0, so 2 km anchors stay byte-identical to the
  retail record. Shared-plot anchors (5×2 km Confluence shape) stay scale 1.0. Live confirmation
  of the drawn border/hover box and click footprint on a rebuilt DLL is still required — the
  native border effect must honour the source-transform scale, and the hard terrain cut at city
  borders remains native; R6c's per-city anchor `z` (MetaData `map.cities[].z`) and
  region-spaced `DATA_VIEW` are separate parity changes. Synthesized road cities
  emit CityBox ×N; an authored `city.egb` is rejected by the validator (`disallowed-egb`), so
  no mod-supplied state can carry its own CityBox units. `plan_region`/mount emit
  `UnitOptions::full()` (C2/R2 included).
  The `0x29BFE583` bin of every CityBox and Great Work proxy must be a region-view box id below
  `1_000_000`; allocation keeps new maps below it, so fresh
  regions key their city/GW items, names, buttons and claim ratings in the region view (live:
  Confluence region 76 with pinned low uids `1026..=1030`, Great Work `1032`; the earlier Poznan
  region 89 with default high `0x534D0009..=0x534D_0010` uids had every CityBox/GW-proxy bin clamp
  to `1000000` and showed no city or Great Work markers). Legacy regions with high pins keep
  them and stay clamped (no silent remap); their markers require a fresh region. A batch with a
  shared-plot region reserves the low block `[1024, SHARED_PLOT_LOW_UID_BLOCK_END)` so other
  regions cannot collide with generated shared-plot regular uids (F-11); a shared-plot table
  whose generated uids exceed that block is a recorded residual. Regions without authored
  `routes.toml` have no regional EGB and keep the donor fallback city tail (one donor CityBox per
  city state), so multi-city region-view items require authored roads (Poznan ships `routes.toml`);
  that road-less fallback remains a residual.
- City pairs whose binding indices have an XOR of 8 or more (regions of nine or more cities) get no
  trade link or pair marker: there are only seven link ids.
- Locale fallback completeness (missing locale keys are not an error); the locale table only merges
  what is authored.
- Save compatibility/migration (ADR-0005); hybrid live hot-reload of region-declaring mods is
  implemented (fail-closed `REGION_HOT_RELOAD_REFUSED` on invalid declarations, live apply when no
  active city or session-safe, `REGION_RELOAD_PENDING_NEXT_LOAD` staging on structural active-city
  edits; full mounted package re-synthesis uses disable→enable or restart); failure surfacing in
  the Mods list (T7) is implemented (`Simoder-Base` `f5e3546`/`5d3c4de` — `FAILED` badge + reason,
  `regionFailures` fallback card);
  examples (T10, in `Simoder-Mod-Examples`); OpenSCP import/export (T12). The validator surfaces are
  complete: loader, CLI (`simoder-convert inspect`) and host-side MCP (`simoder-authoring-mcp`).

Related: [region authoring guide](../guides/region-authoring.md),
[region engine](../architecture/region-engine.md), [ADR-0004](../architecture/decisions/0004-regional-mods-format.md),
[ADR-0005](../architecture/decisions/0005-regional-mods-framework.md),
[mod input validation](../mod-input-validation.md).
