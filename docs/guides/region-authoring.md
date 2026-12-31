# Authoring a Schema 4 region mod

This guide walks through authoring a Schema 4 region mod for Simoder: a folder of editable files
(TOML declarations, PNG rasters, images and locale tables) that the runtime synthesizes into the
DBPF package the engine consumes at startup. The full contract — every field, rule id, role,
raster rule, cache and allocation detail — is in [the region mod format reference](../formats/region-mods.md).
Architecture: [region engine](../architecture/region-engine.md),
[ADR-0004](../architecture/decisions/0004-regional-mods-format.md),
[ADR-0005](../architecture/decisions/0005-regional-mods-framework.md).

Status: the format, validator, allocation, synthesis, derived cache and startup loader are
implemented for the 8 km SuperFlat shape and for 2/4/8/32 km declarations (city states synthesize
from the declarations; mods never ship an authored `city.egb`);
items marked **not implemented** below are limits of the current code, not promised features.

**Runtime game-data requirement (T3, 2026-12-23):** region synthesis extracts its shipped-shape
state blocks from installed `SimCityDataEP1.package` and its 14 neutral region props plus generated
flat-5696 water bounds from installed `SimCityData/SimCity_RegionTerrain0.package`; there is no
embedded donor fallback. Running without usable game data fails closed with typed errors naming the
missing TGI and scanned directory. See [Runtime game-data inputs (T3)](../formats/region-mods.md#synthesis-and-entry-plan).

## Tools

The authoring/validation CLI lives in the **`Simoder-DevTools`** repository
(`Simoder-DevTools/crates/simoder-convert`), not in the runtime distribution:

| command | purpose |
| --- | --- |
| `simoder-convert migrate --mod <legacy-region-mod> --out <schema-4-mod> [--json <report.json>]` | convert a legacy region mod (`region.toon` + `assets/*.package`) into an editable Schema 4 tree |
| `simoder-convert inspect --mods <schema-4-mod>... [--json <report.json>]` | validate a Schema 4 mod folder with the runtime loader's own validator (`simoder-mods::schema4::load_region_mod`) |

Run them from the `Simoder-DevTools` checkout (`cargo run --release --bin simoder-convert -- …`).
`inspect` needs no game installation; it exits `0` when every mod and region is valid, `1` when any
region is rejected or a mod has a mod-level refusal, `2` for usage errors. The JSON report lists
per-region `RuleId`, location and message plus each city's extents, raster class, derived profile,
deposits, `[rasters]` and roles. Legacy `.package` inputs are inspected by the legacy conversion
mode (they need `--vanilla`); the two input kinds cannot be mixed in one invocation.

## Start from the shipped SuperFlat mod (recommended)

The installed legacy 8 km SuperFlat region (`<mods>/simoder.superflat-region/`: `region.toon` +
`assets/superflat.package`) migrates into a complete editable tree:

```powershell
cargo run --release --bin simoder-convert -- migrate `
  --mod C:\Games\SimCity\mods\simoder.superflat-region `
  --out C:\mods\simoder.superflat-region-schema4 `
  --json C:\mods\superflat-migration.json
```

`migrate` verifies every extraction round-trip before writing and validates the emitted tree with
the single validator. The output contains:

- `mod.toml` (`schemaVersion = 4`, `contract = "simoder.region"`, `[[regions]] name = "superflat"`),
  `regions/superflat/region.toml` and `regions/superflat/cities/superflat-city/city.toml`;
- `terrain.png` — the `4096²` L16 region field assembled from the shipped F0 mip0 tiles; it is
  the single source of city height: each city F0 is derived from it at the city's `[map.cities]`
  position (the migrated 8 km SuperFlat city rebuilds the shipped city F0 entry byte-for-byte
  from the flat `5696` field), and `f0_pyramid` reproduces all 341 shipped F0 tiles;
- `masks/coal.png`, `masks/ore.png` — non-zero deposit state maps resampled `512 → 1024` by
  nearest `2×` replication (the exact inverse of the runtime `2×2 sum/4` downsample);
- `images/map.png`, `images/loading-backdrop.png`, `images/browse-sell-sheet.png`,
  `images/thumb.png` — the shipped UI artwork passed through unchanged (`imageSlots` in
  `region.toml`);
- `locale/en.toml` — the four pinned shipped values mapped to the canonical keys the migrated
  TOMLs use: `region.superflat.name` = "Half Coast", `region.superflat.description` = "An
  eight-kilometre coast with one city.", `city.superflat-city.name` = "East Shore",
  `city.superflat-city.description` = "A highway crosses the eastern half.".

The migration report (`--json`) lists mapped/skipped/unmapped legacy entries, written file digests
and observed anchors (template `OpenSCPHalfCoast`, city uid `1026`, legacy city env `0xE11F2425`,
region env `0x6BEC5DFF` — the legacy shipped anchor, which is also what
`fnv1_lower("1840525230")` derives for the shipped identity; Schema 4 derives each custom
region's group from its numeric id). `city.egb` is deliberately omitted: the runtime
synthesizes the city state from the declarations at mount. An authored `region.egb` or `city.egb`
is **not** a Schema 4 input — the validator rejects any `*.egb` file in the mod with
`disallowed-egb` (see [States](../formats/region-mods.md#synthesis-and-entry-plan)); the
converted tree carries declarations, rasters, images and locale only. A per-city `height.png` is
**not** part of a valid Schema 4 tree either: per-city height rasters are retired and rejected with
`retired-city-height`; remove `height.png` if an older migration wrote one and author the relief in
`terrain.png` instead. The legacy merged locale table
stores only `fnv1` hashes of the authored key
strings; the four shipped hashes are pinned anchors, any other hash is **never guessed** — it is
reported verbatim under `localeTodos` for you to map into `locale/<tag>.toml`.

A migrated tree is an ordinary Schema 4 mod: edit the TOMLs/rasters/locale, then validate with
`inspect`, then place it under `<game>/mods/<mod-id>/` and enable it in the Mods menu. Enabling
applies the region (and refreshes the Play/Create lists) without a restart; an edited tree is
re-applied by disabling and re-enabling the mod (or by restarting the game).

### Installing and enabling a Schema 4 region mod

Place the mod tree at `<game>/mods/<mod-id>/` (for example
`C:\Games\SimCity\mods\simoder.schema4-superflat\`). The **directory name is the mod id**:
`state.toon` keys enabled mods by it, the Mods list shows it, and the region loader receives
`(mod_id, directory)` from the manager. A Schema 4 `mod.toml` needs only `schemaVersion = 4`,
`contract = "simoder.region"` and `[[regions]]` — there is no `[metadata]`/`[scripts]` block and no
extra manifest field for installation; the display name defaults to the directory id and
version/author are empty defaults.

Enable the mod by adding its id to the `enabled` list in `<game>/simoder/state.toon` (or through
the Mods list). `ModManager` recognises the Schema 4 route with the same route detector as the
loader and enrols the directory without running the generic schema-2/3 manifest parser; a
malformed Schema 4 `mod.toml` is still enrolled so the validator can attribute
`invalid-manifest` to the mod (the Mods list shows `Failed` with the reason, T7). Schema-2/3 and
legacy `region.toon` mods keep the generic discovery unchanged. Region-declaring mods still
require a restart to (re)load (T9 reload guard). Full contract:
[Discovery and installation](../formats/region-mods.md#discovery-and-installation).

### Fresh-city / Create Game template

The declared region template (`region.declaration` metadata `0A98EAF0:<catalog>:4529F96F`) carries
the retail template shape (`boxes`, `height`/`width`, `key`, `localizedName`, `map`
`{cities:[{uid,x,y,z}], greatWorks:[]}`, `name`, `postcard`, `priority_order`, `status`) alongside
the Simoder fields; this is what makes the game's Create Game template list recognise and list the
declared region (`simflat`/SuperFlat was the live case: `declared region template ... resolves 1
city environment(s)` plus the retail template row). The city uid in `map.cities` is the canonical
structural uid matching the fresh-city template/allocation (it normally follows from the region and
city name; legacy high pins keep `0x534D0000+`); `priority_order` is 15 (after the
retail rows 1..14); optional `[map]` positions feed both `mapGeometry` (exact meters) and the
retail `boxes`/`map.cities`/`map.greatWorks` x/y (rounded, in the launcher's claim-map units:
region-space metres unchanged up to 16 km and downscaled by `16384 / regionExtent` only for
larger regions, `32 km x0.5`). See
[Region declaration metadata](../formats/region-mods.md#region-declaration-metadata-retail-template--simoder-fields).

## Manual minimal 8 km scaffold

The quickest reliable starting point is a migrated tree; the manual shape of a single 8 km region
is:

```text
<mods>/example.region/
  mod.toml
  regions/example/
    region.toml
    terrain.png                4096² L16 PNG region field — single source of city height
    locale/en.toml
    cities/example-city/
      city.toml
      masks/coal.png           optional 1024² L16 PNG deposit mask
  images/map.png, thumb.png, loading-backdrop.png, browse-sell-sheet.png
```

Minimal declarations (all keys are camelCase; unknown keys are rejected):

```toml
# mod.toml
schemaVersion = 4
contract = "simoder.region"

[[regions]]
name = "example"
```

```toml
# regions/example/region.toml
name = "example"
levelNameKey = "region.example.name"
levelDescriptionKey = "region.example.description"
widthMeters = 8192
heightMeters = 8192

[imageSlots]
"ui.thumb" = "images/thumb.png"
"ui.isometricMap" = "images/map.png"
"ui.loadingBackdrop" = "images/loading-backdrop.png"
"ui.browseSellSheet" = "images/browse-sell-sheet.png"
```

```toml
# regions/example/cities/example-city/city.toml
name = "example-city"
nameKey = "city.example-city.name"
descriptionKey = "city.example-city.description"
widthMeters = 8192
heightMeters = 8192
rasterWidth = 1024
rasterHeight = 1024
deposits = ["city.deposits.coal"]
```

```toml
# locale/en.toml — canonical keys matching the declarations above
"region.example.name" = "Example"
"region.example.description" = "An example region."
"city.example-city.name" = "Example City"
"city.example-city.description" = "An example city."
```

Raster files:

- `terrain.png` is always `4096²` (the retail region F0 field at 8 m/px) and is the **single
  source of city height**: each city's F0 is derived from the crop at its `[map.cities]` position
  (see [Height, orientation and plot-anchor elevation](#height-orientation-and-plot-anchor-elevation-r6c)).
  A per-city `height.png`/`height.raster` and `[rasters] "terrain.height"` are retired and
  rejected with `retired-city-height`. `control.png` and deposit masks are `1024²` 16-bit
  greyscale PNGs at the 8 km authored class (`2/4/8 km → 1024`; `32 km → 4096`). Values are 16-bit
  height words in `0..=65534`; `5696` is the shipped flat water/plain level. The runtime never
  rescales rasters: the file side must equal the declared class (or the fixed `4096²` for region
  terrain). `[rasters]` is optional and only declares the remaining policy roles (`terrain.water`,
  `terrain.pollution`, `deposits.ore`, `deposits.oil`); leave `terrain.height` out.
- `control.png` is optional at the same class (`1024²`); when absent it is recorded as a derived
  artifact (derived control/normal synthesis is **not implemented** in v1). Do not ship `city.egb`:
  the runtime synthesizes a side-generic state for the city's extent (2/4/8/32 km) and emits one
  CityBox per region city so the region view lists every city. Any `*.egb` file in the mod is
  rejected by the validator with `disallowed-egb` (no authored-state accept path or fallback).
- Deposit masks are optional and only for roles listed in `deposits`; a mask without a declaration
  is `deposit-mask-undeclared`. Deposit amounts and the Claim City rating input are derived from
  the masks; the retail `0..=5` rating formula itself is not reverse-engineered here.
- Images and icons are PNG files at the referenced mod-relative paths; v1 passes the bytes through
  without re-encoding. The shipped UI art is 1280×720 and larger; keep files at ordinary texture
  sizes.
- No `.package`, `.scmod` or `DBPF`-magic file may live anywhere in the mod
  (`disallowed-container`); no `*.egb` state file may live anywhere in the mod (`disallowed-egb`);
  region/city names must not collide with retail region names.

### Editing raster files (plain PNG)

Authored data rasters are ordinary **16-bit greyscale PNGs** (`L16`) under canonical `.png`
names — the fixed region `terrain.png` (`4096²`, the single source of city height), optional
`control.png` and `masks/<kind>.png`. Open and edit them with any
image editor (GIMP/Photoshop/Krita: 16-bit greyscale, no alpha), ImageMagick or a script; keep the
exact declared extents (`1024²` for an 8 km class, `4096²` for region terrain) and values
`0..=65534` — there is no rescaling. `images/*.png` are UI artwork, not data rasters. The legacy
`.raster` extension is still accepted as a deprecated alias for the same stems through Alpha 0.4
(removed in 0.5); if both `<stem>.png` and `<stem>.raster` exist for one role the validator fails
with `ambiguous-raster` — keep the `.png`. `simoder-convert migrate` and the T10 examples write
`.png` names.

### Height, orientation and plot-anchor elevation (R6c)

**The region `terrain.png` is the single source of city height.** A city has no height raster of
its own: a `cities/<city>/height.png`/`height.raster` file or a `city.toml`
`[rasters] "terrain.height" = 1024` entry is rejected with `retired-city-height`
(`RuleId::RetiredCityHeight`). Delete the file/entry and author the relief in `terrain.png` at the
city's region-map position.

- **City F0 derivation:** the decoded `4096²` L16 `terrain.png` (8 m/px, south-first rows) is
  sampled at the city's plot centre (the `[map.cities]` position after `anchor` conversion;
  `(0, 0)` when `[map]` is absent) over the city extents at the policy F0 side (`extent / 8`: `256` for 2 km, `512` for 4 km, `1024`
  for 8 km). Each F0 cell centre maps to a continuous region pixel-centre index: an aligned 4 km
  or 8 km city is a **bit-identical region crop**, while an off-grid 2 km city (for example Suchy
  Las at `-3300, 7500`) is bilinearly interpolated at cell centres and rounded half up. Without a
  `terrain.png`, every city keeps the shipped flat `5696` field (`-846 m`).
- **Consumers:** the derived F0 feeds the city F0 payload (`terrain.height` entry), the city-state
  terrain EcoMap (same south-first row order), and the plot-anchor elevation `anchor_z` =
  the derived F0 centre word (`[side/2, side/2]`, `word / 32 - 1024`; flat `5696` → `-846`).
  `anchor_z` is the `0x8C9C3F0F` plot anchor's `z` and the basis of the two plot auxiliaries
  (`anchor_z + 800`); MetaData `map.cities[].z` is that per-city `anchor_z` float, replacing the
  old fixed `-870` (shared-plot regions use their declared/EP1 `anchorZ` for the plot anchor and
  MetaData `z`).
- **Orientation:** authored `terrain.png` and the region F0 tiles encoded row-preserving from it
  stay **south-first** (row 0 = south edge, matching the engine F0 sampler); city F0 is a
  south-first crop. City-state EcoMap terrain and water-depth layers keep that south-first row
  order; authored deposit masks and static water/oil base layers are copied unchanged; `eco.png`
  is south-first and its forest/soil/water-table EcoMaps keep the same row order.
- **Related region-view parity (R6c/v13):** the city-state `DATA_VIEW` unit (`0x9085E5AC`) is
  region-spaced at the own city's centre (instead of the donor-local offset). The R5/R6c anchor,
  `anchor_z` and region-spaced `DATA_VIEW` changes are parity work: they do not make the native
  stock 2 km selected-city box or the hard terrain cut go away (the box is native plot-footprint
  sizing).

### EcoData (`eco.png`) — terrain material / road cut/fill

The terrain material (the EcoData/ED lanes the renderer uses for road cut/fill) is an optional
`regions/<region>/eco.png`: an **RGB8** PNG, **2048²** (the fixed ED field; 4 m/px at 8 km), with
**R=soil, G=forest/tree density, B=groundwater** (shipped A8R8G8B8 `0x00RRGGBB`, A=0). Omit it for
the shipped default: flat soil (`R=255, G=0, B=255` → `0x00FF00FF`), which keeps the shipped
cut/fill material and no authored tree density. The engine treats `G` as **forest/tree density**
(tree particles and the per-page top-down canopy map), not as a grass colour; grass is derived
from the soil and groundwater lanes (`sqrt(soil * groundwater)`). For a flat grass template
without trees keep `G=0`; the donor lanes `(255, 0, 255)` give full grass
(`sqrt(255*255) = 255`) and zero tree density. `(0, 0, 0)` gives no grass mixture (dry ground), so
it is not a green template. `(0, 255, 0)` → `0x0000FF00` means flat forest with tree density
255 — it is **not** a grass colour and leaves dense canopy patches on un-stamped/outer 2048 m
pages. `RegionExampleSuperFlat` now carries the donor flat-soil `eco.png`; the 6 synthetic
examples omit `eco.png` → the same donor soil default. No validator warning is emitted for a non-zero `G` because the
format cannot distinguish an intentional forest from a grass template; the author chooses the
lanes. Wrong extents fail `raster-extent-mismatch`;
non-RGB8/wrong depth fails `raster-format`; `.raster` is a deprecated alias (`ambiguous-raster` when
both exist); `region.eco` is an implicit region raster role (like `region.terrain`), and the ED
tiles stay `03E421ED:<regionGroup>:<inst>` ×341 (`0x6BEC5DFF` for the shipped identity; derived
per region). `simoder-convert migrate` extracts the legacy ED tiles
into `eco.png` (legacy donor flat → flat soil, round-trip verified).

The same `eco.png` also drives synthesized city-state **forest** (`0x1D52BE3E`, G lane),
**soil** (`0x28F896A4`, R lane) and **groundwater/water-table** (`0x0F92DC56`, B lane; mirrored
into static water `0xF99E6CEA`) EcoMaps: each city's box is cropped from the field at its `[map]`
position in the same south-first row order (columns stay west→east),
downsampled to the 16 m/px state grid (`side = extent / 16`), and each lane byte `v` scaled to
`min(v × 257, 65534)` (`0 → 0`, `255 → 65534`). In-city tree density and grass material
`sqrt(soil × groundwater)` therefore match the region ED field outside the plot. Authored water
deposit masks still supply the claim-card water rating; they reach the state water layers only when
`eco.png` is absent. Without `eco.png` (or with the flat donor `(255,0,255)`) synthesized cities
keep the stock forest `0` / soil `65534` / water-table `65534` maps. EP1 Confluence-matched cities
keep their retail forest/soil/water maps.

### UI artwork and Create Game preview

Create Game shows the declared template with its **name**, **tile thumbnail** and **map preview**
from the region's UI artwork entries. Put plain PNGs under `images/` and list the four `ui.*` roles
in `region.toml`:

```toml
[imageSlots]
"ui.isometricMap" = "images/map.png"               # map preview (shipped: 1280×720)
"ui.thumb" = "images/thumb.png"                    # tile thumbnail/icon (shipped: 512×512)
"ui.loadingBackdrop" = "images/loading-backdrop.png" # loading backdrop (shipped: 512×512)
"ui.browseSellSheet" = "images/browse-sell-sheet.png" # browse/sell sheet (shipped: 512×512)
```

The PNGs are passed through verbatim and emitted at `2F7D0004:0:<fnv1_lower(rule)>` for the
declared template (`thumb-<region>`, `<region>_IsometricMap`, `<region>_LoadingBackDrop`,
`BrowseSellSheet_<region>`); `images/*.png` are UI artwork, not data rasters, and `region.icon` /
`city.icon` are not used by Create Game. The selected city on the claim map gets its own
`{template}_{uid}_Zoom` picture (retail 350x245): authored `city.icon = "images/city.png"` if
present, otherwise a 350x245 crop of `ui.isometricMap` around that city `[map]` footprint (so a
single 8 km city in an 8 km region shows the whole region block), with a resized `ui.thumb` /
`ui.browseSellSheet` fallback. The migrated SuperFlat example carries the four shipped
PNGs (`images/map.png` 28,708 B, `images/thumb.png` + `loading-backdrop.png` +
`browse-sell-sheet.png` 92,655 B each); `simoder-convert migrate` extracts them from a legacy
package (`2F7D0004:0`, FNV-1 lowercased rule hash) and writes `[imageSlots]` automatically.

**Tile name:** define `levelNameKey`/`levelDescriptionKey` (e.g. `region.<name>.name` /
`.description`) and the matching keys in `locale/<tag>.toml` (e.g. "Half Coast"). Schema 4 emits the
canonical keys plus retail-compatible aliases (`{slug}_region_name`, `{slug}_region_description`,
`{slug}_city_name`, `{slug}_city_description`, and the region name itself) into the merged region
locale table, so the tile label resolves for custom templates. **Preview:** the blank map /
"no resources on the map" state means `ui.isometricMap` is missing; the preview renders that PNG
(the shipped map asset bakes in the Rail/Road markers). `boxes`/`map`/`greatWorks` stay metadata
geometry (`greatWorks: []` is fine, or authored slots as above) in the launcher's claim-map units
(canonical metres up to 16 km, `16384 / regionExtent` downscale above); `postcard` keeps the
default missing-template URL. Artwork determines the visual
city plots/region diorama; custom-template city markers are scaled by the claim overlay to the
city's real footprint fraction (`city extent / region extent`) on both axes: an 8 km city covers
the whole 1000x562 region map in an 8 km region (100%), 500x281 in a 16 km region (50%) and
250x141 in a 32 km region (25%); a 4 km city in a 32 km region (12.5%) is 125x70 and a 2 km city
there (6.25%) is 63x35 (4 km in a 16 km region = 250x141); a marker with a zero footprint on
either axis keeps the retail 100x64 marker, while retail templates keep the
fixed retail marker;
the claim-card Zoom crop is derived from `ui.isometricMap`, so author a 1280x720 isometric map
whose content spans the region extent for a faithful city preview.

## Validate / inspect loop

```powershell
cargo run --release --bin simoder-convert -- inspect --mods C:\mods\example.region --json C:\mods\example-inspect.json
```

Fix every reported region: each rejection carries the stable rule id, location and message (for
example `[bad-raster-class] regions/example/cities/example-city/city.toml:rasterWidth`, or
`[raster-extent-mismatch] …/regions/example/terrain.png`, or
`[retired-city-height] regions/example/cities/example-city/height.png`). One rejected region does
not hide its siblings. Use
the rule table in [the format reference](../formats/region-mods.md#rule-ids) to resolve
`legacy-schema`, `retail-name-collision`, `unknown-role`, `retired-city-height`,
`disallowed-container`, etc.

For a legacy installed region (`region.toon` + `.package`), the same validator reports
`legacy-schema` with a migration message: run `migrate` instead of hand-editing.

## What happens at mount

1. Start the game. The loader enumerates `<game>/mods/*` and routes each mod: schema-4 mods
   (`mod.toml` `schemaVersion = 4`) go through the schema-4 path; legacy `region.toon`/schema-2/3
   mods keep the legacy loader path; anything else is skipped.
2. Schema 4: load + validate + allocate (`region_slots.toon` + `allocation-state.toon` in the
   runtime state directory) + synthesize in one batch (`prepare_schema4_mods`). Failures are logged
   and never abort siblings or legacy mods.
3. Each mounted region publishes its receipt-only manifest to the derived cache
   `<mods>/cache/regions/<mod-id>/<cache-key-digest>/manifest.json` (no `.package` file is written
   or required; the derived package stays in memory and is mounted through an in-memory stream),
   builds the loader declaration (`box = city name`, allocated environment, profile from
   extents/rasters, resource label = that manifest) and registers it through the existing region
   apply path. The allocated slot is
   persisted in `region_slots.toon`; env/uid/box pins in `allocation-state.toon`.
4. Fresh-city fallback: template name = region name, city sites = allocated city uids, city
   environments = allocated environments, region environment alias = derived
   `RetailTemplate::region_group` = `fnv1_lower(region_numeric_id)` (the synthesized regional
   state environment; `0x6BEC5DFF` for the shipped identity). The profile-side bootstrap overlay
   is prepared when provable.

Mount runs at startup and is **re-applied in-session** when the enabled region-declaring mod set
changes: enabling a region mod in the Mods menu (or `simoder_set_mod_enabled`) applies its
declaration and mounts its package, and disabling unloads it (profiles/templates/packages) while
keeping slot/allocation pins so a re-enable restores the same identity. Ordinary mod toggles do
not re-run the pass. Live script-edit hot-reload of a region-declaring mod re-reads and strictly
validates its declaration fail-closed: malformed declarations are refused with
`REGION_HOT_RELOAD_REFUSED`, valid declarations with no active city or no structural change to the
currently loaded city apply live without pruning profiles, and structural changes to the currently
loaded city keep the active profile untouched in memory while staging `pending_next_load`
(`REGION_RELOAD_PENDING_NEXT_LOAD`) for the next city load or return to menu; full package
re-synthesis and template remounting still run on disable→enable or restart. See the
[hot-reload matrix](#hot-reload-matrix-t9).

Cache behaviour: the first mount of a given source tree writes package + receipt; an identical
remount reuses them without rewriting; editing *any* file under the mod changes the source digest
and therefore the cache directory; old digest directories are not deleted automatically (cleanup is
manual). A different package/receipt under the same key fails closed (`Conflict`) and is never
overwritten; a corrupt/incomplete cache is reported rather than silently replaced. The cache is
derived data — the source tree is the only source of truth, so deleting the cache directory is
always safe.

Watch the logs for `schema4-mount mods=… regions=… mounted=… failed=…`, `schema4-region-mounted
region=<mod>:<region> slot=<n> …`, `schema4-conflict …`, `schema4-mod-failed …`,
`schema4-region-failed …` and the mod-attributed `applied schema-4 region '<region>' on slot <n>`.

### Hot-reload matrix (T9)

Schema 4 and legacy `region.toon` declarations are applied at startup, re-applied in-session
when the enabled region-declaring mod set changes (Mods menu enable/disable, `simoder_set_mod_enabled`,
Refresh), and evaluated through **hybrid live hot-reload** on Luau script/declaration reloads
(`evaluate_region_hot_reload` in `simoder-d3d9/src/base_bridge/region_reload.rs`, enforced at
`BaseRuntimeHost::reload_luau_mod` and committed atomically by
`RegionEnvironmentRegistry::commit_region_reload`).

| Change | Class | Behaviour today | Named status / refusal surface | Evidence |
| --- | --- | --- | --- | --- |
| text, locale, icons, script logic, deposit view in a mod **without** a region declaration (e.g. `simoder.ui_gallery`; schema-2/3 `mod.toml` with no `region.toon`) | hot | **Supported**: the new Luau generation is staged, validated and published; previous generation's effects are replaced; the active region is untouched | — | unit + integration tests (`region_reload_decision` allow; `reload_luau_mod` publishes on a non-region script mod); live demonstration pending |
| malformed or invalid region manifest (`region.toon`, schema-4 `mod.toml` / region / city TOML, symlink/reparse point, forbidden container, allocation conflict, or cross-owner environment collision) | fail-closed refusal | **Refused before staging**: live generation, callbacks, active/declared profiles and any existing `pending_next_load` stay untouched; nothing is executed or published; zero fallback to `2048 m` | `REGION_HOT_RELOAD_REFUSED: mod '<id>' (<legacy region.toon\|schema-4 mod.toml>) failed validation: <detail> - live generation and region profiles are kept` — returned as the reload error and logged as `Luau generation rejected: REGION_HOT_RELOAD_REFUSED: …` | unit + integration tests (`region_reload.rs`, `tests/region_reload_guard.rs`) |
| valid region-mod reload while **no city of this mod is loaded** (menu, region view, or another mod's city) | hybrid live hot-reload | **Applied live**: the reloaded declaration profiles (`declared_custom = true`, preserved aliases/identities) and the new Luau generation publish atomically; declared profiles are never pruned | `RegionReloadStatus::AppliedLive` (queryable via `RegionEnvironmentRegistry::region_reload_status` and Luau `api.engine.getRegionReloadStatus`) | unit + integration tests (`region_reload.rs`, `profile.rs`, `tests/region_reload_guard.rs`) |
| valid region-mod reload while **its city is loaded — session-safe changes** (scripts, locale, metadata, icons, or profiles of *other* non-loaded cities/regions only) | hybrid live hot-reload | **Applied live**: new Luau generation and updated non-active declarations apply live while the currently loaded city's profile and `ActiveRegionScalars` stay completely intact (zero silent degradation to `2048 m`) | `RegionReloadStatus::AppliedLiveSessionSafe` | unit + integration tests (`reload_state.rs`, `region_reload.rs`, `tests/region_reload_guard.rs`) |
| valid region-mod reload while **its city is loaded — structural change to the active city** (`widthMeters`/`heightMeters`, `environment_id`, `ecoSide`/`f0Side`/`physicsFace`/`controlRtSide`/`layerVariant`, raster dimensions, `region_environment`, or removal of the active city / declaration file) | deferred (`pending_next_load`) | **Active city preserved + staged for next load**: the currently loaded city's profile and scalars stay untouched in memory, the new Luau generation publishes consistently (or rolls back atomically on script/publish failure), and the updated declaration is staged as `pending_next_load` and promotes automatically on return to menu (`clear_city_scope`), next city load (`adopt_load_dispatch_decision`), or city switch | `REGION_RELOAD_PENDING_NEXT_LOAD: mod='<id>' generation=<n> declaration=<kind> active_city=<city> preserved_side=<m>m changed_fields=[…] …` — emitted as a `Warning` to the diagnostic log and exposed as `RegionReloadStatus::PendingNextLoad` via host registry and Luau `api.engine.getRegionReloadStatus` (promoting to `PromotedOnNextLoad` on transition) | unit + integration tests (`reload_state.rs`, `profile.rs`, `bindings.rs`, `tests/region_reload_guard.rs`) |
| mounted terrain, EGB, routes, boxes, full package synthesis | enable/disable | **Applied live on toggle**: toggling the mod ON re-reads the declaration, reuses stored slot/allocation pins, validates/allocates/synthesizes and mounts the in-memory package; toggling OFF unregisters declaration-owned profiles, clears staged `pending_next_load`, and retires packages while keeping pins; the launcher template cache refreshes so Play/Create lists update | — | `tests/region_runtime_refresh.rs`, `tests/region_reload_guard.rs`; live demonstration pending |
| JS/TS script reload of a mod with a region declaration | hot | JS/TS reload never publishes a Luau reload draft, so it cannot prune region profiles; full declaration synthesis changes apply via disable→enable or restart | — | code path (`replace_javascript` / `publish_javascript`) |

Notes:

- Toggling a region mod off/on (disable → enable) runs `refresh_region_declarations_after_mod_change`
  directly (re-synthesizing packages, templates, and launcher cache). The hybrid live hot-reload
  planner covers the script/declaration reload path (`win32_ui_sync` → `reload_luau_mod` →
  `publish_mod_reload`).
- The region-scoped Mods modal's per-region override (`setRegionModEnabled`) still gates scripts
  and raw resources for that region only; region declarations follow the global enabled set
  (Installed Mods / `state.toon`).
- Live demonstration of each row in-game is **pending**: the table reflects unit/integration tests
  plus code inspection, not a live city run.
- Re-synthesizing mounted DBPF terrain/EGB/route/box payloads still uses disable→enable or a
  restart; live hot-reload updates scripts, session-safe profiles, and stages active-city
  structural profile updates cleanly for the next city load without silent dimension fallback.

## Save compatibility

Schema 4 allocates city environments/uids and box slots rather than reading them from the mod
(`legacy env 0xE11F2425` in a legacy save is not the schema-4 environment): the allocated city
environment, uid and box slot and the region slot of a new map follow from the names of the region and
its cities, so they are the same on every PC. See
[Numbers from the names](../formats/region-mods.md#numbers-from-the-names) for the ranges and for the
maps that get local numbers instead. Uids stay below the native `1_000_000` clamp (legacy high pins
`0x534D0000+` are kept).
Region slots are capped at `0x000F_FFFF`; each slot owns a reserved internal EGB unit-uid block
(`0x6000_0000 + slot * 512`, region-state and city-state halves), so internal unit uids are derived
from the slot rather than persisted — moving a region to another slot re-synthesizes its package
(the cache key includes the slot) and gives its EGB unit uids the new block. City/Great Work site
uids are never allocated above `0x5FFF_FFFF`; `0x6000_0000..=0x7FFF_FFFF` is reserved for those
internal unit uids and the allocator refuses a pinned site uid or region slot that would enter it
(`uid-range` / `region-slot-range`).
The values persist in `region_slots.toon` (slots) and `allocation-state.toon` (env/uid/box) in the
runtime state directory, so keeping `<mod-id>`, the region name, the city names **and** the sidecar
files stable keeps the allocated ids stable across restarts. Deleting the sidecars gives
every map new numbers, which saved cities don't match when the map had local ones. Also, **old
saves whose city environment is a legacy value do not load as the
same city**; there is no automatic save migration (ADR-0005 save-compat rules are not implemented in
v1), and no silent reinterpretation is performed. Renaming a region/city or changing its extent is
a save-compat change.

## Trust

Mods are untrusted input. Validation rejects unknown fields and unsafe paths (absolute paths,
separators, `..`, symlinks/reparse points), bounds every read (TOON ≤ 1 MiB, rasters ≤ 136 MiB,
bounded decode/word checks), and refuses any `.package`/`.scmod`/`DBPF` container anywhere in the
mod. The mod tree is never executed; nothing is written into the mod or the game installation —
only the derived cache under `<mods>/cache/regions/…` and the runtime state sidecars.

## Migrating from schema 2/3 (deprecated carrier)

Schema 2/3 region mods (a `region.toon` declaration plus a retail `.package` carrier, or a
schema-2/3 `simoder.*` manifest) are the **deprecated** carrier: schema 4 refuses them with
`legacy-schema` and a migration message; the legacy loader path keeps installed carriers working
until they are migrated. Simoder ships no legacy-package → schema-4 writer; the supported path is
`Simoder-DevTools` `simoder-convert migrate`:

- `region.toon` + `assets/*.package` → editable tree (TOMLs, height/terrain/masks/images, locale
  from the pinned anchors; no `*.egb` is written — the runtime synthesizes states).
- Multi-city legacy declarations (`city[2]…`) migrate to per-city folders; a city's F0 is located
  by its environment group (`03E421F0:<cityEnv>:*`, exactly one distinct instance required);
  missing city F0/state fails closed and writes no tree.
- Todo items are never guessed: unpinned locale hash keys go to `localeTodos`; unmapped legacy
  entries (ED tiles, props, bindings, city list, UI registries, route map) are listed in the report
  — the runtime re-synthesizes the state/ED families it owns.


## Authoring region-map positions and icons

A region map layout is optional. Add a `[map]` table to `region.toml` with one
`[[map.cities]]` entry per city when you want cities placed on the region map and the icon
footprint computed:

```toml
[map]
[[map.cities]]
city = "city-one"
xMeters = -2048.0      # authored anchor point in region-space meters; origin = region center, +x east, +y north
yMeters = 2048.0
# optional authoring anchor (default "mid-mid": the point above is the box center). Other modes:
# top-left, top-mid, top-right, left-mid, right-mid, bottom-left, bottom-mid, bottom-right
# (top = +y north, left = -x west; e.g. top-left (x, y) -> centre (x + w/2, y - h/2)).
# anchor = "top-left"
# optional box override: may enlarge the footprint, never shrink it below the city extent
# (defaults: the city's widthMeters/heightMeters):
# widthMeters = 2048.0
# heightMeters = 2048.0
```

Rules: every city needs exactly one entry. **Authoring anchor (`anchor`, optional, R6c):**
`(xMeters, yMeters)` is the plot centre by default (`anchor = "mid-mid"`, Vanilla: the point is the
box centre). The other eight modes let you author a corner or edge point instead: `top-left`,
`top-mid`, `top-right`, `left-mid`, `right-mid`, `bottom-left`, `bottom-mid`, `bottom-right`; map
north is `+y` and west is `-x`, so `top-left` is the north-west corner `(min x, max y)`. Validation
converts the authored point to the box centre using the effective box size (`widthMeters`/
`heightMeters`, defaulting to the city extents): left modes add `+width/2`, right modes
`-width/2`, top modes `-height/2`, bottom modes `+height/2` — for example `top-left (x, y)` →
centre `(x + w/2, y - h/2)`. Every downstream consumer (bounds/overlap checks, `mapGeometry`,
city-list `F01DE4B1`, EGB placement and the city F0 crop/anchor `z`) uses the converted centre, so
authoring the same centre directly gives the same native state; `anchor` itself is not emitted.
An unknown mode fails as `invalid-manifest`; a non-finite converted centre is `invalid-map-position`.
**A city's box is its real terrain extent:** the box
defaults to the city's `widthMeters`/`heightMeters`; an authored `widthMeters`/`heightMeters` may
enlarge the box but must not be smaller than the city extent (`invalid-map-box`). Cities in one
region must not share area, so the bounds and overlap checks use that real (effective) footprint:
boxes must be positive, finite and inside the region (origin at region center, so
the converted centre satisfies `|x| + footprint/2 <= region.widthMeters/2`) and must not overlap each other (touching
edges are fine, e.g. adjacent 8 km cells). A small authored box cannot hide an overlap or an
out-of-bounds placement. Validation reports `invalid-map-position`, `invalid-map-box`,
`map-position-out-of-bounds` or `overlapping-map-boxes` accordingly. Absent `[map]` keeps the old
behaviour (no map metadata; city-list position zero). The icon footprint uses the ADR-0004 rule —
width fraction `city.widthMeters / region.widthMeters`, height fraction
`city.heightMeters / region.heightMeters` — and is written to the declaration JSON as
`mapGeometry.cities[].icon`; the same footprint scales the launcher region-map city marker to
`round(mTargetWidth * widthFraction)` x `round(mTargetHeight * heightFraction)` for every positive
footprint (an 8 km city in an 8 km region = 1000x562, in 16 km = 500x281, in 32 km = 250x141; a
4 km city in a 16 km region = 250x141 and in a 32 km region = 125x70; a 2 km city in a 32 km
region = 63x35; a marker with a zero footprint on either axis keeps the retail 100x64 marker; a
region-filling city aligns with the map frame; partial markers stay
on the retail plate anchor; see
[Icon scaling](../formats/region-mods.md#region-map-geometry-and-icons-map)). Retail templates
are not resized. The retail
`map`/`boxes` template fields always carry the retail
shape (x/y from the box centre after anchor conversion rounded to whole units, else 0; `z` = the
city's derived plot-anchor elevation `anchor_z` float, or `-846` without `terrain.png`), so the declared
template is listed in Create Game; see
[Region declaration metadata](../formats/region-mods.md#region-declaration-metadata-retail-template--simoder-fields).
Retail `boxes` units are not pinned, so Schema 4 uses canonical meters with the origin at the
region center. Multi-city region-package emission (per-city F0/state entries, state pool, binding,
city-list positions) is wired and non-8 km city states synthesize side-generically from the
declarations (no authored `city.egb`; any `*.egb` is rejected with `disallowed-egb`). See
[Region-map geometry and icons](../formats/region-mods.md#region-map-geometry-and-icons-map).

Examples (`Simoder-Mod-Examples`): the script-generated trees declare `[map]` — single-city
examples at the centre `(0, 0)` (`OneCity8k`, `GeneratedRelief`, each region of `MultiRegion`);
`MixedSizes` uses a real 2/4 km physical layout (default boxes); `ThreeCities` and `AxesMixed`
use 32 km regions because their validation-only city extents cannot fit non-overlapping in an
8 km region (`ThreeCities`: three 8 km cities in three cells of the central 2×2 block at
`(-4096,4096)`, `(4096,-4096)`, `(-4096,-4096)`; `AxesMixed`: 8 km highland at `(-4096,4096)` +
4 km lowland at `(4096,-4096)`; default boxes, touching edges allowed). 32 km is the smallest v1
square extent class that fits them; its 4×4 template grid has 8 km cells (an 8 km city is one
cell, icon fraction `0.25`) and the central cells keep the centres within ±8192 m, the launcher
region-map coordinate range. A 24×8 km row is non-square and 16×16 km needs an extent class
(`16384`) that v1 does not admit. `RegionExampleSuperFlat` (migrated by `simoder-convert migrate`)
omits `[map]` because the legacy metadata has no map layout.

## Authoring Great Works, roads, portals and trade routes

Great Works, the regional transport network (roads, rail and waterways) and the `08068AEE` trade
table are authored alongside `[map]`: `[[map.greatWorks]]` in `region.toml` and an optional
`regions/<region>/routes.toml`. They are validated and emitted as the Great Works declaration
metadata (`map.greatWorks`, `mapGeometry.greatWorks`), the trade table (`region.routes`), and —
when roads are authored — the region/city EGB state tails (site-0 and per-city EcoPathSet v6
transport network, portals, edge markers, regional/city units) with regional Tier R1 + core city
units by default (plot anchors + two plot auxiliaries per city, Great Works site/support units).
**List every junction as an explicit vertex in the road polylines**: EGB welds
shared vertices only; the format validator also planarizes implicit crossings/T-junctions, but
synthesis fails closed when the two graphs disagree. EGB splits the emitted EcoPathSet path at
each junction automatically (a road may pass through a junction in one polyline; see
[Path-set encoding](../formats/region-mods.md#regional-road-network-portals-great-works-and-routes-routestoml)),
so you do not need to author each arm as a separate road. The examples below mirror Fixture A of the
regional-connectivity design (ignored investigation evidence).

### Great Works

Add `[[map.greatWorks]]` after the `[[map.cities]]` entries (the `[map]` table and all city
entries are required when slots exist). A Great Work is **not a city**: do not add a city folder,
city-list row or binding entry for it.

```toml
[map]
[[map.cities]]
city = "a1"
xMeters = -12288.0
yMeters = 12288.0
# ... the other cities ...

[[map.greatWorks]]
id = "gw1"                  # optional unique site id (default gw1, gw2, ...); used by routes.toml
# name = "Region_GreatWorks_Empty"   # optional display placeholder (this is the default)
xMeters = -4096.0
yMeters = 4096.0
# widthMeters = 2048.0      # optional reserved footprint (default 2048 m, square)
# heightMeters = 2048.0
```

Slots need finite coordinates, a positive footprint inside the region, and must not overlap any
city box or each other (touching edges are allowed); `id` is unique and cannot equal a city name;
there is at most one slot per city. The slot's numeric site uid is
allocated like a city uid and normally follows from the region name and its index (a shared-plot
region uses its retail slot uid `1024 + city count + 3`), so never hard-code it — the verifier
derives it from the
binding. Errors are `invalid-great-work`. See
[Regional road network, portals, Great Works and routes](../formats/region-mods.md#regional-road-network-portals-great-works-and-routes-routestoml).

### Roads, rail, waterways, portals and edge markers (`routes.toml`)

`regions/<region>/routes.toml` authors the region-page transport network (metres, origin at the
region centre, `+x` east, `+y` north): `[[roads]]` for the road graph, optional additive
`[[rail]]`/`[[waterways]]` paths, plus portals, edge markers and `[trade]`:

```toml
# A vertical spine from the south border to the north border, with explicit junction vertices.
[[roads]]
id = "b-spine"
class = "highway"           # highway (default) | connector | bridge | ramp | access | stub | city-spur | great-works-access
order = 0                    # optional 0..=4095, unique across roads + rail + waterways (all-or-none)
zMeters = -846.0             # optional per-path elevation (-4096..=4096 m; default road elevation)
points = [[6144.0, 0.0], [6144.0, 4096.0], [6144.0, 16384.0]]

[[roads]]
id = "b-gw1-spur"           # runs from the spine through the GW1 site
class = "great-works-access"
order = 1
points = [[6144.0, 4096.0], [-4096.0, 4096.0]]

# Optional additive rail / waterway paths (each requires >= 1 [[roads]] entry and [map]).
[[rail]]
id = "rail-north"
class = "rail-a"            # rail-a | rail-b | rail-c | rail-d
order = 2
points = [[2048.0, 0.0], [2048.0, 16384.0]]

[[waterways]]
id = "channel"
class = "water-a"           # water-a | water-b | water-c
order = 3
points = [[-2048.0, -16384.0], [-2048.0, 0.0]]

# Optional; without entries the portal is derived from the nearest road.
[[portals]]
city = "b2"
xMeters = 6144.0
yMeters = 4096.0

# Optional; road endpoints in the 0.96 border band derive markers automatically.
# [[edgeMarkers]]
# xMeters = -10240.0
# yMeters = -16384.0

[trade]
mode = "auto"
pairScope = "all"           # all 15 city pairs (Vanilla-like); "connected" keeps only road-reachable pairs
```

Authoring tips and rules:

- **List explicit vertices at every junction** (T-junctions and crossings): EGB synthesizers weld
  shared vertices; the format graph also splits segments geometrically at crossings/T-junctions, so
  either way validation connectivity is identical, but explicit vertices keep the EGB graph in sync.
  You do **not** need to split a road into separate arms at a junction: EGB emits the path set as
  one path per junction-delimited chain, splitting any polyline that passes through a junction
  . The authored road geometry and connectivity are unchanged.
- **Road classes:** road points must lie inside the region; consecutive points must be distinct;
  every path needs at least two points. `class` is a symbolic name resolved through the one entry
  table (`schema4::transport::TRANSPORT_ENTRIES`) to its pinned native EcoPathSet entry id:
  `highway` `017A430A` (default), `connector` `017A430A` (legacy alias), `bridge` `4CB8F48E`,
  `ramp` `5203387D`, `access` `173E62C1`, `stub` `7BCA0112`, `city-spur` `6F3F4505`,
  `great-works-access` `BFE01791`. Every road class participates equally in road connectivity,
  the edge-marker trail, Great Work attachment and trade, but **only portal-attachable classes**
  (`highway`/`connector`, `bridge`, `ramp`, `stub`) can host a portal; `access`, `city-spur` and
  `great-works-access` cannot. Unknown classes are `invalid-road-network`. EcoPathSet path-entry
  ids have no `symbol_dictionary` category: `schema4::transport::TRANSPORT_ENTRIES` is their
  single owner (mod files stay symbolic, raw hex is confined to the table, tests and docs).
- **Rail and waterways (`[[rail]]`, `[[waterways]]`):** additive EcoPathSet-only paths with a
  required `class`: `rail-a` `7B7A0394`, `rail-b` `6F140E38`, `rail-c` `C24E2FF4`, `rail-d`
  `5509DDA9`; `water-a` `04F90CCD`, `water-b` `F2C46AA3`, `water-c` `B6D30176`. These are Simoder
  authoring role names mapped from the Confluence 69 entries (not EA-official semantics). Rail
  and water paths share the transport path coordinate/point/id rules, require at least one `[[roads]]`
  entry and `[map]`, and never affect road connectivity, portals, edge markers, Great Work
  attachment or trade.
- **Curved ramps and grade-separated overpasses:** a road polyline with three or more points is
  emitted as a Smooth Catmull-Rom curve (two points are a straight segment), so ramp arcs and
  slip roads need their intermediate vertices authored. For an overpass, keep the highway
  continuous and author a straight `bridge` deck whose endpoints sit on either side of the
  crossing (`bridge` z about 8 m above the highway); do **not** add a vertex at the crossing,
  because shared 2D vertices weld. Author the two ramp arms between the highway attach vertices
  and a far-side node, and keep at least one intermediate vertex on each arc. Dry (land) bridges
  are valid. Per-path `zMeters` is constant, so a climbing approach is a chain of pieces with
  stepped elevations rather than a continuously graded single path. The committed synthesis
  test `dry_overpass_with_curved_ramps_keeps_the_highway_crossing_unwelded` pins this contract.
- **`order` and `zMeters`:** `order` (optional, `0..=4095`) is unique across **all** transport
  paths (roads + rail + waterways), can mix modes, and is all-or-none: if one path declares it,
  every path must. Without `order`, paths emit roads → rail → waterways in declaration order; with
  `order`, paths emit sorted by `order` (useful for retail-order conversion, where
  `path_slot == order` when every path is a junction-free chain). `zMeters` (optional, finite,
  `-4096..=4096`) is a per-path constant elevation: roads default to the road elevation (`-846`),
  rail to `-858` (a convention for the low Confluence rail paths; the retail rail mean is about
  `-824`), waterways to `-863` (retail Confluence water mean `-863.12`). It sets the EcoPathSet
  vertices, and the RoadPortal `z` / city edge-marker `z` resolve from their attached road /
  exit-trail path (falling back to the road elevation when the path omits `zMeters`); Great Work,
  CityBox and other ground-unit `z` stays the road elevation, while region plot anchors use each
  city's derived F0 centre terrain (`anchor_z`, `word / 32 - 1024`; flat `-846` without region
  terrain). Shared 2D
  junction vertices take the first emitted
  path's `z`; per-point elevation is not authorable.
- **Portals:** one per city when a road network is authored. Portals attach only to a
  **portal-attachable** road class (`highway`/`connector`, `bridge`, `ramp`, `stub`). Authored
  `[[portals]]` must lie inside the region within **1 m of a portal-attachable road segment or
  vertex**; a portal on `access`, `city-spur` or `great-works-access` is rejected with a clear
  `invalid-road-network` message naming the road class (validation and synthesis share the same
  predicate, so a valid declaration never fails portal attachment at plan time). A portal within
  1 m of an attachable road is accepted even when a non-attachable road is closer, and binds to the
  attachable component. Omit `[[portals]]` to derive the portal as the perpendicular foot of the
  city's map-box centre on the nearest **portal-attachable** road (allowed up to 4096 m away); a
  closer non-attachable road is skipped. A city with no portal-attachable road within 4096 m is
  `invalid-road-network`. In Fixture A the GW1 spur passes through B2's box, so author
  `[[portals]]` explicitly when you need the DESIGN spine portal `(6144, 4096)`.
- **Great Works attach by proximity:** a slot joins the road component when its centre is within
  512 m of a road (no dedicated endpoint needed; the spur ends at the slot centre).
- **Edge markers / external access:** road **endpoints** in the outer 0.96 border band
  (`|x| >= 0.96 * width/2` or `|y| >= 0.96 * height/2`; 15728.64 m for a 32 km region) derive
  markers automatically. Add `[[edgeMarkers]]` (0.96 band, within 512 m of a road) for a road
  that crosses the border without ending there. A component with a marker reaches the outside
  (`city_reaches_external` / `great_work_reaches_external`).
- **Synthesized city border reach:** each **synthesized** city's portal road must reach that
  city's own box border (`widthMeters/2`, `heightMeters/2`) so an edge marker can be placed 80 m
  inside the border. The marker walk follows the portal road through **every road class**
  (`access`, `stub`, `city-spur`, `great-works-access` included) from the portal to the nearest
  degree-1 chain endpoint, then places the marker 80 m inside the first border crossing; a chain
  that stays wholly inside the box fails closed at plan/mount with `MissingEdgeMarker` (`city N
  has no road edge-marker placement: its portal road does not reach the city box border`). Run the
  road to the city border. Mods cannot ship an authored `city.egb` to exempt a city (the validator
  rejects any `*.egb` with `disallowed-egb`). The marker **rotation** follows the exit-trail
  segment carrying the marker toward the city border (any road class), so a bent `access` exit
  turns the marker along its own exit heading; row 1 (`+Y`) is the outward tangent.
- **Highway junction:** let a `city-spur` or `access` piece leave the highway outside the city border,
  put the `[[portals]]` entry on that node, and have a crossing of three `stub` pieces 800 m or more
  along the highway. Bought power and water have only been seen to arrive with this layout; see
  [Highway junction and road portal](../formats/region-mods.md#highway-junction-and-road-portal).
- **Disconnecting a city** (negative control): shorten/detach its spine inside the region rather
  than omitting roads — a detached spine component still gives the city a portal, but no path to
  other cities/Great Works; if its endpoints are not in the border band it also loses external
  access.

### Trade routes (`[trade]`)

The trade table is derived from connectivity by default when roads are authored:

```toml
[trade]
mode = "auto"                    # default
pairScope = "connected"          # "connected" = road-reachable pairs only; "all" = every pair
regionGroup = "greatWorkConnected"   # "greatWorkConnected" | "all" | "none"
```

- `auto` emits self (`CCCCCCC2`) and region-link (`AAAAAAA2`) rows for every city; pair rows
  (`B1..B8`) grouped by `i XOR j` over city order (six cities reproduce Vanilla's grouping:
  `B1` = adjacent pairs, `B2..B7` cross pairs); Great-Works rows (`DDDDDDD2`) only for cities
  road-connected to that slot; and `EEEEEEE2` rows over the cities connected to at least one Great
  Work by default. `pairScope = "connected"` needs roads (it is rejected without them); without
  roads `pairScope = "all"` emits self/region-link and all-pairs `B` rows only.
- A pair table can list pairs the road graph does not connect (`pairScope = "all"`): that is the
  Fixture A1 table used to test whether the engine gates trade by road; Fixture A2 uses
  `pairScope = "connected"`.
- For exact rows use `mode = "explicit"` with `selfSites`/`regionSites` (default all cities),
  `[[trade.pairGroups]]` (`tradeId` in `B1..B8`, `pairs` of city names),
  `[[trade.greatWorkLinks]]` (`work` = Great Work id, `cities` road-connected to it; requires
  a road network) and `[[trade.regionGroups]]`. `mode = "none"` emits the empty 12-byte table.
  Explicit rows are normalized to the same canonical order as auto output (city order, B ids
  ascending, pairs normalized to city order, Great Work order, groups sorted by city ranks), so
  author listing order does not change the table.


## Limits to know before authoring

- ED lanes come only from an authored `eco.png` (donor flat `0x00FF00FF` when absent); there is no
  automatic derivation from `terrain.png` to groundwater/forest/soil lanes. Authored
  `eco.png` also feeds the synthesized city-state forest/soil EcoMaps (see "EcoData (`eco.png`)").
  City height is derived only from the region `terrain.png` (no per-city `height.png`; the file and
  `[rasters] terrain.height` are rejected with `retired-city-height`).
- City states synthesize side-generically for 2/4/8/32 km: no-road cities use the scaled donor
  fallback tail, road-authored cities the translated transport tail (roads, rail and waterways);
  mods never ship `city.egb` (any `*.egb` is rejected with `disallowed-egb`).
  Shared-plot regions with the five-city EP1 Confluence layout are Confluence-shaped and REQUIRE
  the runtime EP1 bootstrap states; the declaration must keep the retail/EP1 city anchors,
  `anchorZ`, `routeControllerZ`, Great Work, destination-hub portals, pair markers/`pairZ` and
  approach/junction/interchange/`roadAuxTail` markers unchanged or planning fails closed
  (`SynthesisError::Ep1CityBootstrap`); terrain/deposit/static-base overrides are applied (the
  bootstrap forest/soil/wind maps stay) and `city.egb` is
  still never authored. Region road curves/rail/water shapes are not compared, so custom road
  shapes that keep each portal at its EP1 destination hub stay compatible.
- **Transport scope:** `[[rail]]`/`[[waterways]]` are additive EcoPathSet paths only and require
  at least one `[[roads]]` entry and `[map]`; rail/water-only regions are rejected
  (`invalid-road-network`). The symbolic entry table covers only the pinned Confluence 69 entries
  (other retail entries such as the tunnel `F77CACD0` are not authorable yet). `zMeters` is one
  constant elevation per path (no per-point z); the RoadPortal z and city edge-marker z resolve
  from their attached road / exit-trail path, while Great Work, CityBox and other ground-unit z
  stays the road elevation, region plot anchors use each city's derived F0 centre terrain
  (`anchor_z`), and
  a shared 2D junction takes the first emitted path's
  elevation; keep
  rail/water elevation distinct from road elevation at a shared XY to keep the crossing separate.
  Rail/water border-band endpoints never derive edge markers or make a road component external.
  `order` preserves path order (`path_slot == order` only when every path is a junction-free
  chain; junction splits emit consecutive arms). Schema 4 still allows one `RoadPortal` per city,
  so the retail Confluence four-portals-per-city and rail/boat/air portals are not expressible.
  Shared-plot regions matching the five EP1 Confluence city states keep each city's EP1 city
  path set; the region state carries the full transport network and generic cities carry the
  translated full network.
- Synthesized cities with a road that does not reach their own box border fail closed at
  plan/mount (`MissingEdgeMarker`, see [Roads, rail, waterways, portals and edge markers](#roads-rail-waterways-portals-and-edge-markers-routestoml));
  mods cannot exempt a city with an authored `city.egb` (rejected with `disallowed-egb`). Great Work site
  uids are stored like city uids, so other regions don't move them.
- Multi-city regions are declared/validated/allocated and **synthesize per city** (T8): per-city
  F0 `03E421F0:<cityEnv>:8238C400` at the policy side `side/8` (derived from the region
  `terrain.png` crop at the city's `[map.cities]` position; see R6c above), per-city state under
  the 16-entry pool
  `08068AED:<catalog>:<pool[i]>` (region state `7439CB9C`), per-city `city.environment` props,
  a multi-city template binding and city list with `[x,y]` positions, and icon fractions in
  `mapGeometry`. An all-8 km multi-city region synthesizes its states; a mixed-size region
  (e.g. `2×2k + 3×4k`) synthesizes end to end from the declarations.
- Region EcoMap layers (ground/wind/water/forest), control/normal derived maps and the two
  framework-owned UI registry overrides remain donor-derived or unsynthesized. Authored Great
  Works metadata, roads/rail/waterways, portals/edge markers and the `08068AEE` trade table are
  validated and emitted; when roads are authored EGB synthesis also emits the region/city
  EcoPathSet tails and
  regional/city units (Great Works site/support units for every slot, plot anchors + two plot
  auxiliaries per city, city boxes,
  proxies/links, portals, trade links, edge markers, one highway junction per city;
  `plan_region`/mount select `UnitOptions::full()`).
  Mods without roads keep the donor corridor bytes. Every synthesized city state carries one
  CityBox per region city (allocated uid in the `0x29BFE583` bin) so the region view lists every
  city; an authored `city.egb` is not a mod input (any `*.egb` is rejected with `disallowed-egb`).
- **Native region-view box/cut:** the region-view plot border/hover/pick box is built by the
  native `SC::cToolRegion::CreateRegionUnitBorderEffects` from the region EcoGame's retail 2 km
  `PlayArea` transformed by the city's plot anchor. Schema 4 now carries each city's real
  footprint on the `0x8C9C3F0F` anchor as a uniform scale (`2 km` 1.0 with no scale flag, `4 km`
  2.0, `8 km` 4.0, `32 km` 16.0), so the drawn/clickable plot follows the city extent; 2 km
  anchors stay byte-identical to retail. The hard terrain cut at city borders remains native
  behaviour; per-city anchor `z` (MetaData `map.cities[].z`) and region-spaced city-state
  `DATA_VIEW` (R6c) are separate parity changes. Live confirmation of the region-view plot sizes
  on a rebuilt DLL is still required.
- Region-map geometry/icons: authored `[map]` positions/boxes are implemented and emitted
  (declaration `map`/`boxes`/`greatWorks` in the launcher's claim-map units: canonical metres up
  to 16 km, `16384 / regionExtent` downscale above; canonical `mapGeometry` + city-list `Vector2`
  in region-space metres, icon footprint fractions,
  per-city claim-card Zoom from `city.icon` or a `ui.isometricMap` crop); see
  [Authoring region-map positions and icons](#authoring-region-map-positions-and-icons). Still
  open: live claim-map/region-view evidence with the normalized positions and derived Zoom, and
  pixel-level artwork/engine icon parity (the diorama is author-supplied; the launcher draws
  fixed-size markers). `region.icon` remains a pass-through placeholder.
- A stale static `000_*.package` left in `SimCityData\` by pre-streaming builds is reported by the
  loader as a **read-only `Warning`** naming the file (it is not the game's region list and can
  shadow a vanilla region); the loader never deletes or moves game files. Back the file up
  outside `SimCityData\` and restart — see the repair procedure in the
  [region engine repair section](../architecture/region-engine.md#the-slot-sidecar-is-not-the-games-region-list).
- Complete locale coverage is not enforced: only authored keys are merged into the locale table.
- Validator surfaces exist in `Simoder-DevTools`: the CLI (`simoder-convert inspect`) and the
  host-side MCP server (`simoder-authoring-mcp`, tool `region_validate`, stdio JSON-RPC 2.0) both
  return the single validator's findings. Region-declaration failures also reach the Mods list:
  `ModsUiSnapshot.regionFailures` / `authoringMods[].regionFailure` carry a bounded reason and the
  Mods list shows a `Failed` badge with it (schema-4-only mods without a `ModManager` record get a
  failure card); the loader log and report carry the same per-mod attribution (T7 offline). The
  in-game UI row, the native "Unable to load the city" dialog (not replaced) and the save-version
  mismatch decision flow remain for the live pass / ADR-0005 §6.

See also: [region mod format reference](../formats/region-mods.md),
[region engine](../architecture/region-engine.md), [mod input validation](../mod-input-validation.md),
[ADR-0004](../architecture/decisions/0004-regional-mods-format.md),
[ADR-0005](../architecture/decisions/0005-regional-mods-framework.md).
