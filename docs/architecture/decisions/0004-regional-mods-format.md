# ADR-0004: Regional mods — schema 4 editable region format

- **Status:** Partially implemented — T1 (2026-12-15): the declaration parser, strict types and resource dictionary v1 live in `crates/simoder-mods/src/schema4`; T3 (2026-12-15): the raster class ladder, exact-extent L16 validation and derived-map contract live in `schema4/raster.rs` + `schema4/validate.rs`; T2 (2026-12-15): the Simoder-owned slot/env/uid/box allocation, first-wins conflict reports and the canonical retail catalogue live in `schema4/allocation/`; T4 (2026-12-15): the deposit-mask validation and per-city claim amounts live in `schema4/deposits.rs`; T5 (first slice, 2026-12-15): the pure in-memory DBPF synthesis and derived-cache contract live in `schema4/synthesis.rs` + `schema4/cache.rs` (Simoder-owned `SMRW`/`SMOD` entry identities); T5b-1 (`2026-12-15`): the retail TGI parity table pinned from the shipped package + OpenSCP authoring lives in `schema4/synthesis/retail.rs`; T5b-2 (`2026-12-15`, first slice): the pinned F0 tile-pyramid encoder lives in `schema4/synthesis/tiles.rs` (the encoding plan and decisions are in ignored investigation evidence: region `terrain.png` = the fixed 4096² field, ED donor-derived in v1, slug/region-id allocation); T5b-2 continuation (`2026-12-15`): the region terrain rule, city F0 payload, locale merge/serializer, F0 wiring into the plan (353 entries) and the identity allocation (`sanitize_slug` + `fnv1a_32` + collision check) are implemented in `schema4/synthesis/{tiles,locale,retail,plan}.rs`; T5b-2c (`2026-12-15`): the EGB v17 state header + 33-layer map-table encoder (byte-exact against the shipped city/region states) and `city_state_maps` (deposit layers + stock baselines) live in `schema4/synthesis/state.rs`; T5b-2d (`2026-12-15`): the state tail writer (highway path set, zones, gzip), the donor asset and the **full-state byte-exact parity** (historical; donor assets removed by the 2026-12-23 T3 amendment) for both shipped EGB records, plus the `city.egb` state synthesis in the plan, live in `schema4/synthesis/{state_tail,state_donor}.rs` + `plan.rs`; T5b-2e (`2026-12-15`): the deposit-mask → eco-side `2×2 sum/4` resample (`schema4/synthesis/resample.rs`), the deposit layers as the city state maps (standalone `city.deposits.*` entries removed), the 8 km city-state gate and the `region.state` synthesis (`EntryRole::RegionState`, `encode_region_state`) are wired; T5b-3a (`2026-12-15`): the one-call mount preparation pipeline (`prepare_schema4_mod` / `prepare_schema4_mods` → `Schema4MountPlan` with load → allocate → synthesize and first-wins conflict logs) lives in `schema4/mount.rs`; T5b-3b-1 (`2026-12-15`): the loader bridge — mod routing (`schema4/routing.rs`), the `RegionDeclaration` adapter (`schema4/declaration.rs`), the strict allocation-state codec (`schema4/allocation_store.rs`) and the derived-cache writer (`schema4/cache_writer.rs`) — is in `crates/simoder-mods/src/schema4/`; T5b-3b-2 (`2026-12-15`): `region_declaration_loader` mounts schema-4 region mods end-to-end (routing, allocation state, `prepare_schema4_mods`, receipt-only derived cache (`manifest.json`, no persisted `.package`) + declaration + `apply_region`, in-memory package mount from `DeclaredRegionPackage`, sidecar/`allocation-state.toon` persistence) with the legacy `region.toon` path unchanged; T5b-3c (`2026-12-15`): the schema-4 fresh-city template fallback (`declare_schema4_template`: template = region name, sites = city uids, env alias `0x6BEC5DFF`) and the profile-side bootstrap overlay for the synthesized region state are wired in the loader; T5b-2f (`2026-12-15`): the non-8 km donor tail was proven not side-scalable from the available evidence, so a synthesized city state stays 8 km in v1 (`SYNTHESIZED_CITY_STATE_SIDE_METERS = 8192`, actionable `UnsupportedCityStateSide` hint; an authored `city.egb` remains the non-8 km path), while the side-generic EcoMap prefix and the 4 km region state are pinned and tested; T5b-2g (`2026-12-15`): the ED tile family (341 `0x03E421ED` entries, identical donor payload `0x00FF00FF` lanes, `SHARED_ED_GRID` instances, transmitted as `region.ed.<INSTANCE>`) is emitted in the plan (terrain plan now 693 entries); T5b-2h (`2026-12-15`): the three derivable structural entries — routes (12 zero bytes), template binding (128 B) and city list (120 B) — are emitted byte-exact for the shipped identity (plan now 696 entries; 694 = shipped 713 − 19 classified: 16 donor region props + 1 city env prop + 2 framework-owned UI registries); T5b-2i (`2026-12-15`): the 15 donor region props + region env + city env props are emitted byte-exact for the shipped identity (donor asset `region_props_donor.bin`, water bounds rebuilt from the authored 4096² field, identity patched on the descriptor) — plan **713** entries, 711/713 shipped-matched, only the 2 framework-owned UI registries remain. Still open: ED lane derivation from schema-4 layers, region EcoMap layer derivations, multi-city state instances, authored portals/units, city control/normal, declaration binary parity, threading allocated env/uid into binding/city list, T6–T13, the live game verification, and the schema-2 migration. T11 (2026-12-15): the maintained format reference [region mods format](../../formats/region-mods.md) and authoring guide [region authoring guide](../../guides/region-authoring.md) document the implemented schema-4 format, validator, allocation, synthesis, cache and loader truthfully, including the explicit v1 limits.
- **Status update (2026-12-15, consolidation):** L16 PNG raster encoding, dictionary v1 + 30 `RuleId`s (29 at the 2026-12-15 consolidation; `retired-city-height` added by the R6c amendment below) and the single-validator surfaces (loader / CLI / host-side MCP) are **decided and implemented**; region-owned entry parity is 711 of 713 shipped entries (713-entry plan; only the 2 framework-owned UI registries unemitted); T9 hot-reload guard and T8 multi-city pins landed. See [Decisions recorded after the first draft (2026-12-15)](#decisions-recorded-after-the-first-draft-2026-12-15); the remaining open list is recorded there and in [ADR-0005](0005-regional-mods-framework.md#implementation-status-2026-12-15).
- **Date:** 2026-12-12 (amended 2026-12-12: one mod may declare **several regions**; region and city extents are expressed as independent **width and height** so rectangular support needs no schema change).
- **Tracks:** the no-raw-`.package` region-mod rule (Alpha-0.4.0), unpacked assets, the region/city declaration epic and the SuperFlat proof region. Requirements: maintainer decision 12.12.2026, items 1–9, 11, 12, 19, 21, 22, 24 plus the amendment (multi-region, language freedom, future-proof extents).

## Context

A region mod must define a whole region: multi-city layout, terrain, resource deposits, icons/descriptions, and road/rail/water connectivity (item 1, item 4). Today the installed SuperFlat mods deliver that as an opaque retail container:

```text
mods/simoder.superflat-region/
  mod.toml          schemaVersion = 2, format = "simoder.authoring"
  region.toon       resources[1]: assets/superflat.package   (73,814,875 B)
                    city[1]{box,environment,sideMeters,controlRtSide}
                    preferredSlot: 9
  assets/superflat.package   retail DBPF, 713 entries
  scripts/init.luau          calls api.engine.activateRegionEnvironment(3776914469)
```

The 4 km (`72,247,160 B`) and 32 km variants are the same shape. Schema 3 (`simoder.raw-resources`, [resource-projects](../../resource-projects.md)) is not a fix: it stores `TYPE:GROUP:64-bit-INSTANCE` plus a SHA-256 payload path, so it still requires hex identities and binary payloads, which items 6 and 7 forbid.

Forced constraints from the runtime contract ([region-engine](../region-engine.md)):

- the loader opens a declared region **package**, `region_manifest::derive_secondary_sides` derives the dimension profile from `sideMeters`, and a city's `environment` is a group **baked into** that package, so an author-chosen environment is a globally unique declaration today;
- a city's height field is L16 words (`z = word / 65535 * 2048 - 1024`), sized `f0_side²` (retail `256²`; custom `512²`/`1024²`/`4096²`) across `±side_meters / 2`; the region SVT is a 341-tile `4096² × 8 m` pyramid plus a `128²` ED field;
- deposit maps are per-city state maps with native ids `0xD779C976` coal, `0xD74AF22B` ore, `0x76D10FF2` oil, `0x0F92DC56` water, values `0..=65534` (`sc-map` `EcologyLayer`), and the retail claim-city card only carries derived 0–5 rating scores;
- UI artwork slots are `*_IsometricMap` (generated `1280 × 720`), `*_LoadingBackDrop`, `BrowseSellSheet_*`, `thumb-*`; author images are accepted at `1..=4096 px` per side.

## Decision

**Schema 4 is an editable source tree whose runtime DBPF is synthesized at mount.** A mod folder is the distribution format; no container is authored, shipped or hand-edited, and Simoder builds the bytes the engine consumes in memory (item 7, item 9). **One mod may declare one or many regions**; the manifest is a list, not a single-region descriptor, so a region pack, a themed set and a multi-region showcase are the same kind of mod and need no separate contract.

### Directory layout

```text
<mod-id>/
  mod.toml                      schemaVersion = 4, contract = "simoder.region"
                                [[regions]] entries name the declared region folders
  scripts/                      optional mod code in any supported language
                                (Native, Luau, TS, JS) — see "Mod code" below
  locale/<locale>.toml          optional mod-wide text; a region may override it
  images/                       optional mod-wide artwork; a region may override it
  regions/<region-name>/
    region.toml                 region name, level name/description keys, icon/image slots,
                                widthMeters, heightMeters
    terrain.png              region-scale height field (authored south-first; single source of city F0)
    routes.toml                 highways (with exits), rail, water connections
    cities/<city-name>/
      city.toml                 widthMeters, heightMeters, raster classes, deposits, icon, locale keys
      control.png            optional; derived when absent
      masks/<deposit>.png    optional deposit layers (coal, ore, oil, water)
      city.egb                  optional opaque bootstrap, schema declared
    locale/<locale>.toml        region-local text, merged over the mod-wide table
    images/                     region-local icons, loading backdrop, thumbnails
```

Discovery is deterministic: `regions/*/region.toml` in lexical order, every declared region validated independently, and one invalid region does not hide the others — the mod lists the failed region with its rule id while its valid regions stay playable (ADR-0005 error surfacing).

### Mod code: any supported language

Region data is declarative, but a region mod is a normal mod: it may ship **Native, Luau, TypeScript or JavaScript** code (the same four kinds ADR-0005 allows, with the same trust rules — a purely declarative/Luau/TS/JS mod is an ordinary mod, a native part keeps the DLL trust flow). The language choice is per mod, not per region, and code may read/operate on any of the mod's declared regions; it gets no extra authoring privileges over the manifest. Authoring never *requires* code: a data-only region mod is valid, and code never declares globals (slots, environments, uids) — Simoder does.

### Names, not hex — the interpretation layer

A mod names **roles** (`terrain.height`, `city.deposits.coal`, `ui.thumb`, …), never `TYPE:GROUP:INSTANCE`. Simoder resolves a role through a versioned **resource dictionary** (the item-6 interpretation layer) that holds the native identities and their per-role layout rules. The dictionary is loader-owned and versioned with the loader; an unknown role is a validation error that names the role and the dictionary version, never a silent fallback. A named `raw` escape hatch (dictionary key only, still no hex in the mod) is allowed for future native resources; it is validated against the same dictionary.

The dictionary is **not built from zero**. The community tool **SimCityPak** already displays names for many game `TYPE:GROUP:INSTANCE` values, so the research task must establish where those names come from, their licence/attribution, the coverage of the resources a region mod needs, and whether Simoder adopts the table, regenerates its own from the installed game data, or uses SimCityPak only as cross-validation. Whatever the outcome, the public roles stay Simoder-owned and stable; build-dependent friendly names may follow the game build, and unknown identities fail closed with the role and identity spelled out.

### Globally unique declarations belong to Simoder

The mod declares, per region: region **name**, region **widthMeters** and **heightMeters**, and per city: city **name**, **widthMeters** and **heightMeters**, city **raster classes**, and region-space city **position** and **box size**. It does **not** declare a region-list slot, a city environment group, a city uid or a box slot. Simoder allocates those deterministically (activation order, then manifest id) and reports every collision; the existing `region_slots.toon` sidecar remains the slot owner. This removes `preferredSlot` and `city.environment` from authoring and makes item 5 and item 25 possible: a mixed-size region needs a distinct environment per city, which only the synthesizer can bake. Allocations are per region, so one mod declaring several regions receives several independent allocations and no region can shadow another.

**Future-proof extents:** every extent in the format is a `width × height` pair from the first version. A square region or city is simply `width == height`; v1 acceptance (ADR-0005 DoD) only requires square support, but an engine that later accepts rectangular regions/cities needs **no schema change** — the validator relaxes the `width == height` rule and the synthesizer already receives both axes.

### Rasters: four classes, exact match, never scaled

Control, normal and deposit rasters (and the historical per-city height/terrain raster, retired by the R6c amendment below) use one per-city **raster class per axis**, each axis from `1024`, `2048`, `4096`, `8192` px. In v1 the two axes must be equal (square rasters), but the manifest and every rule keep them separate, so a future rectangular class needs no schema change. Every raster of that city, supplied or derived, must have exactly the declared `width × height`: `1024 → 1024`, `2048 → 2048` (item 8c, item 12). The validator rejects any mismatch, naming the file, the declared class and the observed extents; there is no rescaling path in the loader. All rasters are lossless, single-channel unless documented, `0..=65534` for height/deposit words. Normal and control maps may be author-supplied or **derived**, deterministically, when absent. **Decided (2026-12-15): lossless 16-bit greyscale (`L16`) PNG** — 16-bit single-channel greyscale (big-endian samples), exact extents, no rescaling, words `0..=65534`, 136 MiB file cap; authored class ladder 2/4/8 km → `1024` px and 32 km → `4096` px; region terrain fixed `4096²`; policy family `terrain.height`, `terrain.water`, `terrain.pollution`, `deposits.ore`, `deposits.oil` with policy side `side/8` (`RASTER_POLICY_VERSION`). Implementation: `schema4/raster.rs` + `validate.rs` + `simoder-formats::region_profile`; normative table in the [region mods format](../../formats/region-mods.md#rasters). This closes "chosen format recorded in ADR-0004". **R6c amendment (below):** the per-city height raster is retired — `cities/<city>/height.png`/`height.raster` and `[rasters] terrain.height` are rejected with `retired-city-height`; city F0 is derived from the region `terrain.png` at the city's `[map.cities]` position (aligned 4/8 km boxes are bit-identical crops, off-grid 2 km boxes use bilinear cell centres, absent terrain falls back to flat `5696`), and the T3 class ladder applies to the remaining supplied city rasters (`control.png`, `masks/*.png`).

### Supplied vs derived

Derived artifacts (synthesized DBPF, derived normals/control maps, downsampled region pyramid, cache receipts) are written under `mods/cache/regions/<mod-id>/<cache-key-digest>/` (leaf = the full `CacheKey::digest_hex`, covering source tree, policy/dictionary/synthesizer revisions and the allocation binding), mirroring the existing TypeScript cache (`mods/cache/typescript`). Cache content is never authoritative and never distributed; the author's sources are the only inputs. An author may supply a derived artifact explicitly; when both exist, a digest comparison reports the difference instead of silently preferring one. A stale receipt of our own under the same key is replaced cleanly; a foreign/corrupt payload stays a fail-closed conflict.

### The no-package rule

The validator rejects, anywhere in a mod folder: a file named `*.package`, `*.scmod` or any DBPF-magic (`D B P F`) content, an archive that contains one, and any undeclared binary blob above the size bound. The only declared opaque classes are the city bootstrap/EGB and derivatives explicitly listed in `city.toml` with a `format`, `schema` and size bound (item 8f). Everything else is text (`TOML`, `TOON`), raster, image or script — openable in the editor, Blender or Photoshop appropriate to its type (item 7). Existing schema-2 `.package` region mods are rejected with a migration message; the compatibility path is an authoring migration, not a runtime fallback. **Status (2026-12-15):** enforced as `disallowed-container` for `*.package`, `*.scmod` or DBPF magic anywhere in the mod; schema-2/3 carriers are refused on the schema-4 route with `legacy-schema` and still load on the legacy path until removal. **Amendment (2026-12-22, EGB-removal WP4):** the previous `city.egb` opaque authored class is removed — Schema 4 mods never ship any `*.egb` state file, and the validator refuses one anywhere in the mod with `disallowed-egb`; runtime EGB is synthesized from declarations only.

### Mixed sizes and region-map icon geometry

A region declares `widthMeters × heightMeters`; its cities declare independent `widthMeters × heightMeters` extents from the supported classes (`2048`, `4096`, `8192`, `32768 m` per axis; v1 requires square), constrained by the region size and non-overlap. The region-map icon is **derived**, never authored in pixels: footprint = `city.widthMeters / region.widthMeters` by `city.heightMeters / region.heightMeters`, so a `2048 m` city in a `16384 m` region draws at one eighth of the region map on each axis (item 25). The validator enforces containment and non-overlap in region space as axis-aligned rectangles and rejects a city whose extent is not one of the supported classes. **Status (2026-12-15):** v1 validates square extents from `{2048, 4096, 8192, 32768}` m per region and per city independently (a city need not equal its region extent) and rejects rectangular `widthMeters × heightMeters` with `invalid-extent`. **Region-map geometry (T8 map-geometry slice, 2026-12-15):** authored `region.toml` `[map]` + `[[map.cities]]` (box center in canonical region-space meters, origin at the region center; optional box `widthMeters`/`heightMeters` defaulting to city extents; one entry per city) is validated (`invalid-map-position`, `invalid-map-box`, `map-position-out-of-bounds`, `overlapping-map-boxes`) and emitted as a canonical `simoder.region.map.v1` declaration **`mapGeometry`** object (renamed from `map` so the retail `map` template field keeps its shape — Create Game fix, same day) plus the single-city city-list `F01DE4B1` `Vector2` center position; the footprint rule above is emitted as `map.cities[].icon` width/height fractions. Absent `[map]` keeps the previous zero-vector behaviour and `(0,0)` retail defaults (the `map.cities[].z` value is the per-city derived `anchor_z` since R6c; see the R6c amendment below). Optional `[[map.cities]] anchor` modes (default `mid-mid` = Vanilla box centre) are an authoring convenience that validation converts to the box centre; see the R6c amendment below. **Region-map footprint invariant (2026-12-15):** a city's map box is its real terrain extent — an authored `widthMeters`/`heightMeters` may only enlarge the footprint (a smaller box is `invalid-map-box`), the bounds and overlap checks use the real effective footprint, touching edges stay allowed, and the examples place multi-city layouts in a 32 km region (the smallest v1 square extent class that fits 8 km cities; the 4×4 template grid then has 8 km cells). **Region declaration metadata (Create Game fix, 2026-12-15):** `region.declaration` (`0A98EAF0:<catalog>:4529F96F`) is a retail-template **superset** — the legacy OpenSCPHalfCoast metadata shape is mirrored (`boxes` with `isClaimed`/`isFriend`/`isTutorial` strings and x/y, `height`/`width` 4, `key` = catalog group decimal, `localizedName`, `map` `{cities:[{uid,x,y,z:<anchor_z>}], greatWorks:[]}` (the `z` was fixed `-870` in the legacy/retail rows; since the R6c amendment it is each city's derived `anchor_z`), `name`, default `postcard`, `priority_order` 15 after retail 1..14, `status:"ACTIVE"`) alongside the Simoder fields (`schema`, `levelNameKey`, `levelDescriptionKey`, `widthMeters`, `heightMeters`, `icon`, `imageSlots`, `mapGeometry`); identity-derived differences (key, uid, priority_order) vs the legacy clone are documented in [Region declaration metadata](../../formats/region-mods.md#region-declaration-metadata-retail-template--simoder-fields). Retail `boxes` unit normalization is unpinned (canonical meters/region-center chosen; retail x/y rounded whole units); multi-city package emission of the city-list/binding remains open for non-8 km city states and in-game region-view icon rendering (CityBox/3D markers) remains open; launcher claim-map/resume-map city-icon scaling is implemented in `region_engine::map_icon_scale` (2026-12-20 amendment below) (T10 `MixedSizes`/`AxesMixed` are still validation-only; see [Region-map geometry and icons](../../formats/region-mods.md#region-map-geometry-and-icons-map) and [Not implemented in v1](../../formats/region-mods.md#not-implemented-in-v1-explicit-limits)).

### Compatibility and versioning

`mod.toml` carries `schemaVersion = 4` and `contract = "simoder.region"`, and lists the declared regions. A loader that does not know schema 4 refuses the mod with a named message; a mod that does not know the loader's dictionary version is refused with the role that failed. Region identity is the region **name**; the synthesized environment and assigned slot are derived from it, so save compatibility depends on the name and the city name staying stable, not on numbers. A save that meets a changed region/size/channel set is the save-compat decision of [ADR-0005](0005-regional-mods-framework.md), never a silent reinterpretation. **Status (2026-12-15):** allocated environment/uid/box/slot values persist in `region_slots.toon` + `allocation-state.toon` in the runtime state directory; deleting the sidecars reallocates from the bases, and old legacy-env saves (e.g. `0xE11F2425`) do not load as the same city. The ADR-0005 save-compatibility/migration flow is **not implemented**; schema-2/3 carriers remain on the legacy path until removal.

### Validator is the single rule source

All rules above live in one validator, exposed as CLI and MCP (ADR-0005 §7), and the loader runs the same crate at load. The rule set: schema and dictionary resolution, per-region manifest discovery and unique region names, exact raster extents and formats, word ranges, region/city extent classes (width and height held separately, equal in v1), containment and non-overlap, unique city names within a region (never retail region names, item 2), no-package scan, locale fallback completeness, opaque-class declaration, derived-cache key validity, route endpoints inside the region. Rule ids are stable so logs, the Mods list and CI cite the same identifier.

## Alternatives and consequences

| Alternative | Assessment |
| --- | --- |
| Keep the `.package` carrier (schema 2/3) | Rejected: item 7; it hides every resource behind retail DBPF and bypasses validation |
| Schema 3 raw-resources payloads for region data | Rejected: hex identities plus binary payloads still violate "every file editable" (item 6) |
| OpenSCP compiles sources to a shipped container | Rejected: only moves the blob one step; editing would again require OpenSCP (item 19) |
| Loader synthesizes DBPF from editable sources at mount (selected) | Needs a synthesis path that reproduces the verified 713-entry package and the `region_write` pyramid; no new retail-data claims |
| Author declares slot/environment explicitly | Rejected: those are globally unique declarations (item 5) and the current collision behaviour |

Consequences: the 73–105 MB carriers become source trees plus a cache; the load path gains an in-memory synthesis stage next to `resource_bridge`'s existing in-memory mount; one mod may ship several regions (multi-region packs, mixed-size showcases and themed sets are ordinary mods), and the manifest, allocator and validator are all list-shaped from the start; image/raster formats and engine-side class mapping need the research spike; the SuperFlat mods and Mod Studio authoring must migrate before schema 4 can be the default. This ADR changes no code and does not claim parity with OpenSCP's branch-level multi-city region compiler (`openscp.retail-region/2026-12-11-r1`, local branch only).

## Tracking

Implementation workstreams (all `Alpha-0.4.0` unless stated): T1 schema-4 parser/dictionary · T2 Simoder-owned globals · T3 raster contract · T4 deposits · T5 in-memory synthesis · T6 validator · T7 failure surfacing · T8 mixed sizes · T9 hot reload · T10 examples · T11 docs · T12 OpenSCP import/export (`Alpha-0.5.0`) · T13 Wiki (`Alpha-0.5.0`). The migration of the installed SuperFlat carriers is tracked with the legacy schema-2/3 migration work.

Cross-repository implementation is listed in [ADR-0005 §Cross-repository tracking](0005-regional-mods-framework.md#cross-repository-tracking): SDK declarations (`Simoder-SDK`), Base services (`Simoder-Base`), authoring CLI (`Simoder-DevTools-Authoring`), examples (`Simoder-Mod-Examples`), MCP consumption (`Simoder-DevTools-MCP`), Engineering publication (`Simoder-Engineering`), OpenSCP import/export (`Simoder-OpenSCP`).

### Decisions recorded after the first draft (2026-12-15)

This section records the decisions that the first draft left as candidates/open, matching the
shipped code and docs. The historical text above is preserved; where it names a candidate (e.g.
PNG as "current candidate"), this section is authoritative. Normative format tables:
[region mods format](../../formats/region-mods.md); workflow:
[region authoring guide](../../guides/region-authoring.md); engine:
[region engine](../region-engine.md).

- **Raster encoding — DECIDED: `L16` PNG.** Lossless 16-bit greyscale PNG (single channel,
  big-endian samples), exact declared extents, no rescaling, words `0..=65534`, file cap 136 MiB.
  Authored T3 class ladder: `2/4/8 km → 1024 px`, `32 km → 4096 px` (since R6c it applies to
  supplied `control.png`/`masks/*.png`; city height is derived from the region terrain); region `terrain.png` is
  fixed `4096²` (`REGION_TERRAIN_FIELD_PX`); data-raster policy family `terrain.height` (retired
  as a supplied city role by R6c; the policy entry still sizes the derived F0),
  `terrain.water`, `terrain.pollution`, `deposits.ore`, `deposits.oil` with policy side `side/8`
  (`RASTER_POLICY_VERSION`, `CityDimensionProfile::raster_resolutions`); mask roles inherit the
  same rules. Implementation: `schema4/raster.rs`, `schema4/validate.rs`,
  `simoder-formats::region_profile`; shipped anchors in `schema4/tests` (`schema4_region_rasters`,
  `schema4_deposits`, `schema4_rules`). Closes "chosen format recorded in ADR-0004".
- **Resource dictionary v1 + 30 `RuleId`s + one validator.** Dictionary version 1 holds 11 roles
  (7 synthesis-owned `terrain.*`/`ui.*` + 4 `city.deposits.*` state-map instances); every rejection
  carries one of 30 stable kebab-case `RuleId`s (`unknown-field`, `unknown-role`,
  `bad-raster-class`, `raster-class-mismatch`, `raster-extent-mismatch`, `raster-format`,
  `raster-word-range`, `retired-city-height`, `disallowed-container`, `retail-name-collision`, `legacy-schema`,
  `role-kind-mismatch`, `invalid-extent`, `invalid-manifest`, `region-layout`, `duplicate-name`,
  `duplicate-role`, `deposit-mask-undeclared`, `unsafe-path`, `io`, `invalid-map-position`, `invalid-map-box`, `map-position-out-of-bounds`, `overlapping-map-boxes`, `ambiguous-raster`; `disallowed-egb` added by the 2026-12-22 amendment; `retired-city-height` added by the R6c amendment; current total 30 rules). One owner:
  `simoder-mods::schema4::load_region_mod`. Surfaces: loader (`prepare_schema4_mods` → log lines /
  `Schema4MountPlan`), CLI `simoder-convert inspect --mods <dir> [--json]`
  (`simoder.convert.schema4-inspect.v1`; exit 0/1/2), host-side MCP `simoder-authoring-mcp`
  (`region_validate`, stdio JSON-RPC 2.0; same report + top-level `valid`). Parity tests:
  `schema4_rule_matrix` (30/30 negative+positive), `schema4_surface_parity` (loader ↔ validator),
  `inspect_schema4_parity` (CLI ↔ validator), `mcp_protocol` (MCP ↔ validator). Reference:
  [Validator surfaces](../../formats/region-mods.md#validator-surfaces-single-rule-source).
- **Region-owned entry parity — 711/713 shipped entries; 713-entry plan.** A complete 8 km
  single-city fixture plans 713 entries: 341 region F0 + 341 region ED + 11 region/city entries +
  3 structural (routes, template binding, city list) + 17 runtime region/env property entries. 711 match
  shipped entries; the 2 unemitted are the framework-owned global UI registry overrides
  (`67771F5C:40464200:{696447EA,7CCC548C}` — not region entries). The plan also carries 2
  non-shipped icon placeholders (`region.icon`/`city.icon`). **Declaration payloads are canonical
  JSON** (`simoder.region.declaration.v1`), not retail binary; **ED tiles are donor flat lanes**
  (`0x00FF00FF`, `SHARED_ED_GRID`, 341 entries); **neutral region props** are extracted at runtime from installed
  `SimCity_RegionTerrain0.package` (`00B1B104:0xC2A9C48F:*`; 14 props) with identity patching
  (region numeric id / side / groups) and generated flat-5696 water bounds; no embedded donor
  asset remains (T3 amendment, 2026-12-23). Reference: [Synthesis and entry plan](../../formats/region-mods.md#synthesis-and-entry-plan).
- **Authored raster extension — `.png` canonical, `.raster` deprecated alias (amendment,
  2026-12-15).** T3 chose `.raster` only to keep data rasters visibly distinct from UI
  `images/*.png`; the file content is a plain 16-bit greyscale PNG, and the non-standard extension
  broke intuitive editing in any image editor. The authored extension is now canonical **`.png`**
  (`terrain.png`, `eco.png`, `control.png`, `masks/<kind>.png`; a per-city `height.png`/`height.raster`
  is retired by the R6c amendment below); `images/*.png` stay UI images.
  The legacy `.raster` extension is accepted as a **deprecated alias** for the same stems through
  Alpha 0.4 (removed in 0.5); both `<stem>.png` and `<stem>.raster` present for one role fails
  closed with the new RuleId `ambiguous-raster` (23 → 24). `[rasters]` role→side,
  `rasterWidth`/`rasterHeight`, the T3 class ladder, word range and the `raster-*` RuleIds are
  unchanged ("raster" remains the data concept), except that `[rasters] terrain.height` and a
  per-city height file are rejected with `retired-city-height` by the R6c amendment;
  `simoder-convert migrate` and the T10 examples
  emit `.png` names. Reference: [Rasters](../../formats/region-mods.md#rasters),
  [guide](../../guides/region-authoring.md#editing-raster-files-plain-png).
- **T9 hot-reload guard — decided fail-closed until region reload lands.** The Luau reload entry
  refuses any mod whose root declares a region (legacy `region.toon` or schema-4 `mod.toml`,
  including malformed manifests) with the named reason `REGION_HOT_RELOAD_REFUSED`, before
  staging/execution/profile replacement; the live generation and declared profile stay.
  Non-region mods keep hot reloading. Matrix:
  [hot-reload matrix](../../guides/region-authoring.md#hot-reload-matrix-t9). Region reload
  itself remains. **Status (2026-12-23):** region declarations are now re-applied in-session
  when the enabled region-declaring mod set changes (Mods menu enable/disable,
  `simoder_set_mod_enabled`, Refresh), and the launcher template cache is refreshed; the script-edit
  reload guard stays fail-closed, with disable→enable (or restart) as the in-session edit path.
  Live row demonstrations pending.
- **Allocated env/uid threading into synthesis — crash fix (2026-12-15).** The synthesized
  identity is the **allocated** per-city binding (`SynthesisBinding`/`CityBinding`:
  `environment`/`city_uid`), fed by mount/allocation through
  `plan_region_with_binding`/`synthesize_region_with_binding` (default bases
  `SIMODER_ENVIRONMENT_BASE` for the environment and `REGION_VIEW_BOX_UID_BASE` (`1026`) for the
  first city uid; legacy high pins keep `0x534D0000+`). The city state
  header env, city F0 TGI group (`03E421F0:<allocated env>:8238C400`), city environment prop group
  (`00B1B104:<allocated env>:494F8678`), city-list env/uid, binding uid and declaration
  `map.cities[].uid` all use the allocated values; the region state env stays
  `REGION_STATE_ENVIRONMENT` (`0x6BEC5DFF`). `STRUCTURAL_CITY_ENVIRONMENT` is now
  `SIMODER_ENVIRONMENT_BASE`, not the shipped donor `0xE11F2425`; the shipped constant remains only
  in the shipped-identity parity path (`encode_donor_city_state`, shipped env `0xE11F2425` + uid
  `1026`), which stays byte-exact. `CacheKey`/`CacheKey::allocation` and `DerivedManifest`
  (`allocation_binding`) include the binding so env/uid changes re-synthesize; a stale receipt
  under the same source-digest directory is a fail-closed `Conflict` (clear the cache directory).
  Root cause of the live crash: the fresh city's saved state declared the shipped donor env
  `0xE11F2425` while the loader registered `0x534D0000` → `state-header reject code=102
  unknown-state-environment` → retail fallback → native crash `0xC0000005`; the fresh-city state
  now saves under the allocated env and resolves the registered 8 km profile. Evidence:
  ignored investigation evidence; reference
  [Region declaration metadata](../../formats/region-mods.md#allocated-identity-threading-into-synthesis).
 - **Region-scope group = derived per-region environment (2026-12-22; supersedes the fixed
   `0x6BEC5DFF` interim of 2026-12-15).** `RetailTemplate::region_group()` returns
    `fnv1_lower(region_numeric_id)`; region F0 tiles, region ED tiles, the 15 neutral region props,
   the region environment prop, the region descriptor, the region state header environment and the
   region alias all use that group. The shipped identity coincidentally resolves to `0x6BEC5DFF`
   (`fnv1_lower("1840525230")`), so shipped-identity parity stays byte-exact; `for_region("superflat")`
   derives `0x99305B2D` and `for_region("confluence-s4")` derives `0xA6EBE957`. The earlier fixed-group
   workaround keyed every region under `0x6BEC5DFF`, which broke non-shipped regions; the derived
   group fixes both the shipped and custom terrain lookups. The region state TGI stays
   catalog-keyed (`08068AED:<catalog>:7439CB9C`, header env = derived group); the descriptor
   numeric id (`0x4EE97F5B`, String8) keeps the schema-4 numeric id (`fnv1a_32("superflat")` =
   `"3877869323"`); catalog/declaration, city-list, binding and city-scope groups (allocated env/uid)
   are unchanged. (The authored `region.egb`/`city.egb` rewrite described here was removed from the
   mod input surface on 2026-12-22 — see the amendment below; `schema4-synthesis-v8` re-keys
   affected caches. Evidence: and
   ignored investigation evidence; reference
   [Allocated identity threading into synthesis](../../formats/region-mods.md#allocated-identity-threading-into-synthesis).
- **Create Game presentation — UI artwork + locale tile-name aliases (2026-12-15).** The Create
  Game tile/presentation uses the four `ui.*` artwork slots (`2F7D0004:0:<fnv1_lower(rule)>` for the
  declared template: `ui.isometricMap` → `{template}_IsometricMap` = shipped `473C0D98` 28,708 B
  1280×720; `ui.thumb` → `thumb-{template}` = `21F2F3A5` 92,655 B; `ui.loadingBackdrop` →
  `{template}_LoadingBackDrop` = `F7011803`; `ui.browseSellSheet` → `BrowseSellSheet_{template}` =
  `5803C18E`). `simoder-convert migrate` extracts the legacy PNGs verbatim (hash rule fixed from
  FNV-1a to the legacy FNV-1 lowercased rule), writes `images/*.png` + `[imageSlots]`, and the
  SuperFlat example carries them; synthesis emits `UiImage` entries at the retail TGIs and the
  source digest includes them. Map preview renders `ui.isometricMap` (its absence caused the blank
  preview/"no resources on the map" state); the tile icon is `ui.thumb`; `greatWorks`/`boxes` stay
  metadata geometry. Tile name: the merged region locale table
  (`0A98EAF0:02FABF01:<fnv1_lower(template)>`) now emits the canonical keys plus retail-compatible
  aliases `{slug}_region_name`/`{slug}_region_description`/`{slug}_city_name`/
  `{slug}_city_description` and the region name itself (legacy keys are `fnv1_lower` of those
  `<slug>_*` names: `0x384614f4`/`0x2d9fdcc1`/`0x944da9f3`/`0xffed1a1c`), so the tile shows "Half
  Coast" instead of an empty label. `region.icon`/`city.icon` remain non-retail pass-through
  assets. Evidence: ignored investigation evidence; reference
  [UI artwork and Create Game presentation](../../formats/region-mods.md#ui-artwork-and-create-game-presentation-imageslots-locale-tile-name).
- **EcoData (ED) authoring — `eco.png` (2026-12-15).** Optional `regions/<region>/eco.png` is an
  RGB8 PNG (`R=soil`, `G=forest`, `B=groundwater`) on the fixed `2048²` ED field (`SHARED_ED_GRID`
  16×16 tiles × 128² A8R8G8B8 words; fixed like the 4096² F0 field for every region extent). The
  synthesis maps it to ED words (`0x00RRGGBB`, A=0) and encodes the 341 `03E421ED:6BEC5DFF` tiles
  (mip pyramid, 2×2 channel `sum/4`); absent = donor flat soil `0x00FF00FF` (shipped look;
  backward-compatible). A flat donor eco reproduces the shipped ED bytes exactly; flat forest
  `(0,255,0)` → `0x0000FF00` (grass cut/fill like Vanilla; the shipped SuperFlat's donor soil is
  the brown-dirt look). `region.eco` is an implicit region raster role (like `region.terrain`; no
  dictionary/version change) using the existing `raster-format`/`raster-extent-mismatch`/
  `ambiguous-raster` RuleIds (no new RuleId; then-current count 24, current total 30 including `retired-city-height` added by the R6c amendment). `simoder-convert migrate` extracts
  legacy ED tiles → `eco.png` (round-trip verified; donor flat → flat soil);
  `RegionExampleSuperFlat` overrides to flat forest, the 6 synthetic examples omit eco (donor
  default). Source digest/cache includes `eco.png`. Tests: `schema4_eco` (validation, donor parity,
  forest words, pattern lanes + mips, absent default, 2/4/8 km extents, determinism + DBPF
  round-trip), loader fresh-city ED from eco, convert migration round-trip. Evidence:
  ignored investigation evidence; reference
  [Rasters](../../formats/region-mods.md#rasters).
- **T8 multi-city pins (synthesis pending).** Retail evidence (RT0/RT1/EP1): city F0
  `03E421F0:<cityEnv>:0x8238C400` (constant instance; 130/130 retail city F0 entries; payload at
  policy f0 side), city-state instance pool `RETAIL_CITY_STATE_INSTANCES` (16 entries;
  `08068AED:<catalog>:<pool[i]>`; region state `7439CB9C`), multi-city binding key/uid arrays and
  city-list array shape. **Implemented (T8 slice):** per-city F0/state/binding/city-list/env
  emission, city F0 derived from the region `terrain.png` at the policy side (R6c; previously the T3 class→F0 downsample), the per-city state pool, and `stock_layer_default`
  non-8 km state maps. **Not implemented:** synthesized non-8 km city-state tail (donor
  units/highway/zones need side scaling; authored `city.egb` required) and 16 km region state;
  claim-map coordinate normalization and the claim-card Zoom crop were added by the 2026-12-18
  amendment below, and launcher region-map city-icon scaling by the 2026-12-20 amendment;
  per-city env/uid binding is threaded for single-city and built per-city by the
  declaration/plan builders; in-game region-view CityBox/3D markers remain open. Multi-city
  examples are mountable when the non-8 km cities carry authored states. Details in
  `schema4/synthesis/retail.rs` Rustdoc + guide limits.

- **T8 launcher region-map city-icon scaling (2026-12-20).** *Approved request:* the Product
  Owner asked that a custom region's city marker reflect the real city size, and specifically that
  an 8 km city in an 8 km region cover the whole region map (the owner's requirement: the city
  tile should fill the whole region); the PO confirmed the scaling visible in game and asked to leave the task open for
  refinement. *Decision:* the ADR-0004 footprint fractions are applied to the launcher map marker
  by `region_engine::map_icon_scale`, installed from the existing Simoder-owned claim overlay:
  `0.125` keeps retail `100x64`, larger footprints interpolate linearly to the map target (later
  replaced by exact proportional sizing in below), and a region-filling city (`1.0` on both
  axes) matches and aligns with the `IsometricMap` image;
  partial markers keep the retail plate anchor. Only templates with a footprint row are patched;
  retail maps are not touched, and custom-map redraw removes city markers only while temporarily
  suppressing `CreateGreatworkIcon`, so `map-icon-greatworks` cylinders/names stay at retail size
  and are not duplicated. Footprints live on `simcity.__simoderMapIconFootprints`, so a later
  overlay evaluation with changed extents refreshes existing and fresh custom maps. A follow-up PO
  request asked for custom high-resolution markers: an 8 km version with more, smaller
  towers, a compact 4x4 city version, and an enlarged unclaimed-city icon based on Vanilla. The
  adapter now points the hidden marker image at three host-owned 1000x562 PNG resources
  (`crates/simoder-d3d9/assets/`, original vector art rasterised with ArtCraft VectorCraft 0.26.0;
  provenance there): `simoder-map-icon-city-claimed-8k` (45 isometric blocks) for claimed cities
  above 4096 m, `simoder-map-icon-city-claimed-4x4` (21 blocks) for claimed cities up to 4096 m,
  and `simoder-map-icon-city-new-upscaled` (vanilla-style empty plate) for unclaimed markers. The
  overlay embeds only their resource names and derives `Graphics/RegionMaps/<variant>.png` from
  the stock path (prefix preserved); `map_icon_art` builds one uncompressed DBPF v3 overlay
  (`2F7D0004:0:fnv1_lower(name)` TGIs) mounted in RAM with the custom region packages
  (`simoder://region-host/map-icons`, priority 875, below the package; any mount failure is
  non-fatal and falls back to retail marker art: pre-registration failures release cleanly, a
  false `RegisterDatabase` parks that optional DB pointer as indeterminate, never retires it and
  skips further icon mounts until restart, so region packages are unaffected and at most one
  optional DB is parked), so the claim-overlay 256 KiB cap is not
  consumed by art and no file is written to `SimCityData`. The hidden image source/width/height
  are restored after each marker draw. Retail templates, zero-footprint fallbacks, `map-icon-city-abandoned`
  (the other state `DrawCityIcons` selects) and Great Works keep retail artwork; the unreachable
  `map-icon-city-broken` id is never selected by `DrawCityIcons`. Only the stock
  `Graphics/RegionMaps/map-icon-city-claimed.png` / `map-icon-city-new.png` paths (optionally
  under a URL/file prefix) use the built-in art; a mod pointing those ids at another source
  (including another directory with the same basename) keeps that source scaled by the same
  rule, while a same-path replacement can opt out with `simcity.__simoderMapIconArt = false`.
  Custom-art markers are translucent at rest so the city terrain stays visible beneath them: the
  image starts at `CUSTOM_ICON_IDLE_OPACITY` (0.45) and, while the marker set is hovered, its
  opacity lerps linearly over `CUSTOM_ICON_OPACITY_LERP_MS` (180 ms) to
  `CUSTOM_ICON_HOVER_OPACITY` (0.88, inside the requested 85-90% range); mouse-out lerps back.
  Retail, abandoned, Great Works, mod-supplied and fallback markers keep full opacity and their
  original hover behaviour. When a custom-art marker's city is selected, the launcher draws its
  `<template>_<uid>_Zoom` city picture; the marker image is hidden
  (`CUSTOM_ICON_SELECTED_OPACITY = 0.0`) and that zoom slice is enlarged to the marker's footprint
  target (sizes updated by below: 8k 1000x562, 0.5 500x281, 0.25 250x141; same aspect stretch as the marker), centred on the selected city (including the full-region alignment offset), so only the
  city isometric projection remains visible. Leaving the selection (`HideZoomSlice`) restores the
  marker at idle opacity; selecting another city restores the previous marker and hides the new
  one. Retail, fallback, mod-supplied and opt-out markers keep the retail 250x175 zoom slice and
  are never hidden.
  The claim overlay caches the generated script and fingerprint by registry content plus
  host-overlay availability (`content_fingerprint` + `overlay_cache_signature`), so an
  availability change rebuilds the script; the 256 KiB cap now budgets only registry rows/footprints
  and fails closed when exceeded.
  *Ownership/boundary departure:* Simoder region-engine owns this Schema 4 launcher adaptation
  (registry overlay + marker sizing) because the overlay is already Simoder-owned host integration
  and Simoder Base has no `DrawRegionMap`/`CreateCityIcon` adapter; scope is limited to marker
  sizing for custom templates plus the built-in map-icon artwork and its host overlay mount
  (original Simoder vector art, not copied retail bytes; region package synthesis unchanged).
  Owner: Simoder region-engine; approval: PO request 2026-12-20.
  *Evidence:* unit tests in `region_engine::map_icon_scale` (19), `map_icon_art` (3), and
  `claim_ratings` (14) (footprint scaling; 8k/4x4/unclaimed paths and extents; stock-path,
  mod-source, opt-out and other-state paths; overlay contains the three 1000x562 PNGs at the
  expected TGIs; content-fingerprint/overlay-cap tests); i686 release build; prior live `8ktest`
  (`superflat`, 8 km in 8 km) resume map at the 1000x562 target where `IsometricMap` and
  `map-icon-city-claimed` both measure `x=182 y=129 w=1000 h=562`; independent audits
  ignored investigation evidence (M1/M2 fixes in the follow-up commit),
  `AUDIT-156.md` (offline conditional pass; live matrix NOT_RUN), and `AUDIT-156-VARIANTS.md`
  (rev-5 conditional pass; rev-6 V9 optional-mount failure path fixed in rev 7; V1 live gate). Simoder MCP became available late in the session, but the
  running game was another session's active city on deployed build `4F96112E…`; the candidate
  (`E4C082A7…`) was not deployed and live verification is still NOT_RUN. *Still
  open:* live verification of the mounted icon resources and the 8k/4x4/unclaimed markers,
  in-game region-view 3D markers (CityBox),
  live claim-map/Great-Works/retail/multi-size verification, `abandoned` art, and
  author-supplied icon overrides.

- **T8 proportional region-map marker sizing (2026-12-22).** *Approved request:* the PO
  reported that the markers still looked absolute rather than following the real city and region
  sizes: an 8 km city occupies 100% of an 8 km region, 50% of a 16 km region and 25% of a 32 km
  region, and the icon had to adapt to that ratio. *Decision:* replace the `0.125` retail anchor
  and linear interpolation with exact per-axis footprint sizing in
  `region_engine::map_icon_scale`: above the vanilla `0.125` footprint a custom-template marker
  target is `round(mTargetWidth * widthFraction)` by `round(mTargetHeight * heightFraction)` from
  the validated Schema 4 city and region extents. An 8 km city covers 100% of the `1000x562` map
  in an 8 km region, 50% (`500x281`) in a 16 km region and 25% (`250x141`) in a 32 km region; a
  4 km city in an 8 km region (50%) is `500x281`; non-square footprints scale width and height
  independently (a mixed `0.125 x 0.5` footprint is `125x281`). *PO F1 decision (2026-12-22):*
  a marker whose width and height footprints are both at or below the vanilla `0.125` (2 km in a
  16 km region or smaller) keeps the retail `100x64` marker untouched (retail art, full opacity,
  no hover or selection behaviour); zero on either axis or a non-positive effective target
  (after falling back to the 1280x720 isometric template) is the same retail fallback. Retail
  templates (no footprint row) remain untouched. Selected `_Zoom` slices follow the proportional
  marker target (`500x281`, `250x141`), with the same full-region alignment offset and retail
  250x175 behaviour for fallback/mod/opt-out/retail markers. `simoderIconScale` and
  `VANILLA_CITY_FOOTPRINT_COMPLEMENT` are removed in favour of `simoderIconTarget` and
  `simoderIconScaleNeeded`; `VANILLA_CITY_FOOTPRINT_FRACTION = 0.125` remains the retail
  threshold.
  *Evidence:* unit tests in `region_engine::map_icon_scale` (30) cover `city_footprint`
  (8/16/32 km and non-square extents), proportional targets above 0.125 (`0.5`, `0.25`, `0.5x0.25`,
  `0.125x0.5`), vanilla/smaller retail fallback (`0.125`, `0.0625`) and zero/single-axis
  fallback, missing map target falling back to the 1280x720 template then retail, dense 8 km
  claimed art at a quarter footprint (`250x141`), selection `250x141`/`500x281`, vanilla/smaller
  selection staying retail and not hiding, and the retail/fallback/mod/opt-out paths; i686 release
  candidate; live MCP evidence in ignored investigation evidence.

- **T14 regional connectivity format + EGB synthesis (2026-12-17/18).** Optional
  `[[map.greatWorks]]` slots in `region.toml` (unique `id`, display `name` default
  `Region_GreatWorks_Empty`, centre, reserved footprint default 2048 m) and optional
  `regions/<region>/routes.toml` (`[[roads]]`, `[[rail]]` and `[[waterways]]` polylines in region-page
  metres with symbolic classes resolved through one entry table: roads `highway`/`connector`/`bridge`/
  `ramp`/`access`/`stub`/`city-spur`/`great-works-access`, rail `rail-a`..`rail-d`, water
  `water-a`..`water-c`; optional global `order` and per-path `zMeters`; `[[portals]]`,
  `[[edgeMarkers]]`, `[trade]` auto/explicit/none) are authored and validated fail-closed.
  EcoPathSet path-entry ids are a separate native-identity namespace with no `symbol_dictionary`
  category: `schema4::transport::TRANSPORT_ENTRIES` owns them, mod files stay symbolic and fail
  closed on unknown classes. `order` is global, all-or-none and unique across modes; `zMeters`
  defaults are road `-846`, rail `-858` (low-path convention; retail rail mean ~`-824`) and water
  `-863` (retail water mean `-863.12`). Legacy roads-only (`highway`/`connector`) authoring
  reproduces the pre-transport path-set bytes (committed golden pin on base `efdd21df`). Great Work site uids are owned by `schema4::allocation`: a
  region reserves its slot uids after its city uids in the global city-uid space (default binding:
  first city uid + city count + slot index; Vanilla Caspiar cities `1026..=1031`, slots `1032`,
  `1033`). Default unpinned city and Great Work site uids are low **region-view box uids** starting
  at `REGION_VIEW_BOX_UID_BASE = 1026` and staying below the native `kResourceRegionalBoxUniqueID`
  clamp `1_000_000`, so the region view keys CityBox/Great Work proxy `0x29BFE583` bins (live
  overlay-fix region 76; default-high → clamped `1000000` → missing city/GW markers on Poznan
  region 89). Existing high (`0x534D0000+`) pins stay high and clamped (no silent remap); a
  batch containing a shared-plot region reserves `[1024, SHARED_PLOT_LOW_UID_BLOCK_END)` for its
  generated table uids and starts other regions at `SHARED_PLOT_LOW_UID_BLOCK_END`; multi-region
  batches never collide; pinned/allocated site uids must fit the EGB `i32`
  bin and stay below the reserved internal-unit namespace (`1..=0x5FFF_FFFF`, refused as
  `uid-range` otherwise); `0x6000_0000..=0x7FFF_FFFF` holds the slot-owned internal EGB unit uids
  (`0x6000_0000 + region slot * 512`; region/city sub-blocks; region slots cap at `0x000F_FFFF`,
  refused as `region-slot-range`) so adjacent regions never share a region/city EGB unit uid
  (A2/B load fix). Connectivity is a planar road graph
  (shared vertices plus X-crossing/T-junction splits; **portal attachability is one predicate** —
  only `highway`/`connector`, `bridge`, `ramp`, `stub` (and the unlisted upstream tunnel
  `F77CACD0`) host portals, so an authored portal on `access`/`city-spur`/`great-works-access` is
  rejected at validation rather than deferred to synthesis; **1 m authored-portal tolerance** to a
  portal-attachable road matching EGB attach; derived portals use the nearest portal-attachable
  road within 4096 m; 512 m Great Works/edge-marker attach tolerance;
  0.96 border band for edge markers, auto-derived from road endpoints; the city edge-marker trail
  follows every road class and its rotation follows the exit-trail segment toward the city border).
  Synthesis emits retail
  `map.greatWorks`, additive `mapGeometry.greatWorks` (v1 unchanged without slots), the big-endian
  `08068AEE` trade table (symbolic sites resolved to allocated uids; row uids from the first free
  uid after the region's site uids; canonical order for auto and explicit authoring; binding
  `0x19F5C77C` unchanged; empty table stays 12 zero bytes), and — when roads are authored — the
  region/city EGB tails (EcoPathSet v6 with roads, rail and waterways in one deterministic order
  — global `order` or declaration order roads/rail/waterways — in region coordinates and per-city
  `-origin` translation, each path keeping its native entry id,
  regional Tier R1 units (since the R5 amendment below: one `0x8C9C3F0F` plot anchor + two plot
  auxiliaries per city) with a Great Works `0x0EAA3965` site + two `0xDA9FC2BA` support units per
  slot, city boxes/proxies/links, `RoadPortal` and edge-marker units; `plan_region`/mount select
  `UnitOptions::minimal()`, `full()` stays a library/verifier option). Every declared slot gets
  regional site/support units; only attached slots get marker links, connectivity and trade rows.
  New RuleIds: `invalid-great-work`, `invalid-road-network`, `invalid-trade-routes` (then-current counts; the current validator exposes 30 rules, including `retired-city-height` from the R6c amendment, verified by `schema4_rule_matrix` 30/30).
  Authored-EGB city states skip the synthesized per-city tail (`RegionalEgbOutput::cities:
  Vec<Option<StateEgbTail>>`, `RegionCityPlacement.authored_egb`) but are augmented with one
  CityBox per region city (allocated uid in `0x29BFE583`, existing CityBoxes replaced, connections
  remapped, maps/path set/zones and other units preserved); non-EGB bytes remain opaque and a
  malformed recognized EGB fails closed (`augment_authored_city_egb`, historical — removed by the T3 amendment, 2026-12-23). Synthesized cities require their
  portal road to reach their own box border (fail-closed `MissingEdgeMarker`). Great Work site uids
  are reserved by the allocator and stable for later region additions; inserting a region before an
  existing Great Works region may shift its site uids (persisted site-uids deferred; owner lead,
  trigger before multi-region Great Works authoring / ADR-0005 save compatibility). Downstream
  consumers (offline verifier/DevTools) rebuild against the changed public allocation/plan API.
  Reference: [Regional road network, portals, Great Works and routes](../../formats/region-mods.md#regional-road-network-portals-great-works-and-routes-routestoml).
- **T8 claim-map frame, claim-card Zoom and CityBox region view (2026-12-18, 7).**
  Launcher `696447EA.js` (`IsometricMapController`) maps template `map.cities`/`boxes`/
  `map.greatWorks` x/y over a 2048-unit canvas and scales big maps by 0.125 (`IsBigMap`), i.e. the
  claim map is a 16 km UI frame. Schema 4 keeps canonical region-space metres for regions up to
  16 km (2/4/8/16 km, scale 1) and emits `round(meters × 16384 / regionExtent)` only when the
  region is larger than 16 km (32 km ×0.5); scaling smaller regions into the 16 km frame made an
  apparent 8 km region's positions miss their regional anchors and fall back to city 0.
  `mapGeometry`, the city-list `F01DE4B1` and the EGB keep canonical region-space metres. The
  city-list group derives from the
  region descriptor numeric id (retail anchor: Sawyer numeric `257367589` → region group
  `0xBC357A2B`, city list `0xCB1D7B64`; shipped `1840525230` → `0x6BEC5DFF`/`0xA53A3CF6`), so
  descriptor and city list stay paired for custom ids. Per-city claim-card Zoom
  (`{template}_{uid}_Zoom`, retail 350×245) is `city.icon` when authored, else a 350×245
  alpha-weighted bilinear crop of `ui.isometricMap` (city fractional footprint around the city's
  `[map]` centre; content box = region extent), else a 350:245 crop of `ui.thumb`/
  `ui.browseSellSheet` resized to 350×245. Region-view other-city items
  need CityBox `0xEAD38A03` units with the `0x29BFE583` bin in the loaded city state plus the
  registry `mCityDefaultData`; region cluster markers cannot feed `regionViewUnits` (since the R5
  amendment below, road-authored region site-0 states carry `0x8C9C3F0F` plot anchors and plot
  auxiliaries as a parity prerequisite; their effect on native city selection / F0 matching is
  **not established** — see ignored investigation evidence),
  and an authored
  `city.egb` is augmented with CityBox ×N by synthesis (`augment_authored_city_egb`, historical — removed by the T3 amendment, 2026-12-23) rather
  than bypassing the tail; Tier C2 links for interactions remain separate. Synthesizer revision
  v6 integrates the T8 claim-map/Zoom and CityBox changes (both branches had claimed v5 with
  different derived bytes). Evidence: ignored investigation evidence; tests
  `schema4_claim_map`; reference
  [Region-map geometry and icons](../../formats/region-mods.md#region-map-geometry-and-icons-map).
**Amendment (2026-12-22, EGB-removal WP4): no authored `.egb` in Schema 4 mods.** Schema 4 mods
never ship authored EcoGame state: `region.egb`/`city.egb` are removed from the authoring surface
and the validator rejects any `*.egb` file anywhere in the mod folder with the stable rule
`disallowed-egb` (`RuleId::DisallowedEgb`), naming the mod-relative file. The rejection is
mod-wide and fail-closed: a present `.egb` is never accepted, silently ignored or replaced by a
synthesis fallback. Declarations (`region.toml`, `city.toml`, rasters, `routes.toml`) remain the
single canonical input; `region.state` and `city.egb` entries are always synthesized from them
(side-generic 2/4/8/32 km, road-authored and donor-fallback tails). Earlier paragraphs describing
authored `region.egb`/`city.egb` acceptance, pass-through or CityBox augmentation are superseded.
Tests: `schema4_rule_matrix` (30/30 negative+positive), `schema4_authored_region`,
`schema4_egb_plan`; docs: [region mods](../../formats/region-mods.md#rule-ids),
[authoring guide](../../guides/region-authoring.md).

**Amendment (2026-12-23, EGB-removal WP7/T3a): authored EGB paths and donor assets removed.**
The dead authored-EGB input branches and helpers (`authored_region.rs`, `authored_city.rs`,
`RegionCityPlacement.authored_egb`, `augment_authored_city_egb`, `rewrite_authored_region_egb*`,
`patch_authored_egb_deposit_bins`, authored-prefix encoders) and the tracked donor assets
`state_donor.bin`/`region_props_donor.bin` are removed from the source, not merely rejected.
Shipped-shape state blocks are built at runtime from installed EP1 states (base unit records from
`08068AED:EE6D27AF:031BDB89`, the trailing 19,844-byte city/region zones stock tails from
`08068AED:DACB5A49:031BDB87`/`:7439CB9C`) and the neutral region properties are extracted at
runtime from `SimCity_RegionTerrain0.package` (`00B1B104:0xC2A9C48F:*`, with the four
instance-scoped arrays emptied) plus the generated flat-5696 water-bounds table; no EA state or
property bytes are tracked. Native EGB save readers (including `65535` map words and sparse unit
tables) and the in-memory state writers remain. `SYNTHESIZER_REVISION` stayed `v11` at that stage
(bumped to `v12` by the R5 amendment below) because real game-data outputs were byte-identical to
the pre-removal donors. Earlier paragraphs describing
authored-EGB acceptance, augmentation or required authored non-8 km states remain historical
rationale only; side-generic 2/4/8/32 km synthesis and declaration-only inputs are the current
contract. Evidence: ignored investigation evidence (`REPORT-EGB-REMOVAL.md`,
`AUDIT-FINAL-EGB-REMOVAL.md`).

**Amendment (2026-12-23, Poznan R5): road-authored region plot anchors and plot auxiliaries.**
Road-authored region site-0 unit tables replace the cluster-marker Tier R1 families
(`0xCF251A6B`/`0xD804F93F`/`0xDD4FA6FA`) with one `0x8C9C3F0F` shared-plot anchor per city
(uid = city uid, position `[x, y, anchor_z]` with `anchor_z` = the city's plot-anchor terrain
`word / 32 - 1024` — at R5 taken from the city's `height.png` centre; since the R6c amendment below,
the centre word of the F0 field derived from the region `terrain.png` — identity rotation, flags 14, ctrl `[0,0,0xFFFFFFFF,0]`, 22 retail bins:
17 fixed values, four deposit claim ratings, `0xEAFB3FE5 = 0`) and two plot auxiliaries per city
(`0x752D7FDD` at `[x, y - 4000, anchor_z + 800]`, `0x133D5E11` at `[x, y + 4000, anchor_z + 800]`,
flags 14, ctrl `[0,0,0xFFFFFFFF,3]`, connected to their anchor). Each anchor connects to its
component Great-Work site/aux units and its plot auxiliaries (and to its Tier R2 pair markers when
`UnitOptions::full()`); the Great-Work site/aux graph and pair-marker behaviour are unchanged.
The 155-bin `0x7C69400A` route controller and approach/junction/interchange markers of the full
Confluence layout are not emitted by the road-authored path (residual). `SYNTHESIZER_REVISION`
is bumped to `v12`; the cluster-marker Tier R1 wording above is historical for road-authored
regions. Evidence: ignored investigation evidence §6,
`POZNAN-R3/RV-FOOTPRINTS.md` §4, `POZNAN-R5/ANCHORS-IMPL.md`.

**Amendment (2026-12-24, Poznan R6c): city height derives from region terrain; per-city
`height.png` retired.** The region `terrain.png` (fixed `4096²` L16, 8 m/px, authored south-first)
is the single source of city height. A per-city `cities/<city>/height.png`/`height.raster` and a
`city.toml` `[rasters] terrain.height` entry are both rejected with the new rule
`retired-city-height` (`RuleId::RetiredCityHeight`, 30 rules; both `.png` and `.raster` present is
also `retired-city-height`, not `ambiguous-raster`). City F0 is derived from the region field at
the city's plot centre (`[map.cities]` after `anchor` conversion) over the city extents at the
policy F0 side (`extent / 8`): an aligned 4 km/8 km box is a bit-identical region crop, an
off-grid 2 km box (e.g. Suchy Las `-3300, 7500`) is bilinearly interpolated at cell centres and
rounded half up, and absent `terrain.png` falls back to the shipped flat `5696` field (`-846 m`).
The derived F0 feeds the city F0 entry, the city-state terrain EcoMap and the plot-anchor
elevation `anchor_z` = its centre word (`[side/2, side/2]`, `word / 32 - 1024`; flat `5696` →
`-846`); `anchor_z` is the `0x8C9C3F0F` plot anchor `z` and the plot-auxiliary base (`+ 800`), and
MetaData `map.cities[].z` is that per-city `anchor_z` float instead of the fixed `-870`.
Shared-plot regions keep their declared/EP1 anchor Z for both the plot anchor and MetaData `z`.

**Optional `[[map.cities]] anchor` (authoring convenience).** `(xMeters, yMeters)` is the plot
centre by default (`mid-mid`, Vanilla). The other modes are `top-left`, `top-mid`, `top-right`,
`left-mid`, `right-mid`, `bottom-left`, `bottom-mid`, `bottom-right`; map north is `+y`, west is
`-x`, so `top-left` is the north-west corner and `top-left (x, y)` converts to centre
`(x + w/2, y - h/2)` using the effective box size. Validation converts the authored point to the
centre before every check and synthesis step, so all downstream consumers (`mapGeometry`, city
list `F01DE4B1`, EGB placement, city F0 crop/anchor `z`, retail rows) see the centre and
`mid-mid` native state is unchanged; `anchor` itself is not emitted. An unknown mode is
`invalid-manifest`; a non-finite converted centre is `invalid-map-position`.

**Orientation.** Authored `terrain.png` is south-first (row 0 = south edge, matching the engine
F0 order); region F0 encoding is row-preserving (the 341 F0 tiles and the water-bounds rebuild
keep that order), and city F0 is a south-first crop. City-state EcoMap terrain/water-depth and
forest/soil layers are also stored south-first (same row order as F0/`eco.png`; a row-reversed
terrain EcoMap renders the city mirrored against the region, breaking river continuity at the
plot boundary), and authored deposit masks/static water-oil bases are copied unchanged in their
authored order. (An earlier R6c WIP row-reversed region F0; that was withdrawn before this
amendment, so region F0 stays row-preserving.)

**City-state `DATA_VIEW` region-spacing (v13).** The city unit table now places `DATA_VIEW`
(`0x9085E5AC`) at the own city's region centre `[x, y]` (keeping its donor `z`/rotation) instead of
the donor city-local `(1600, -1856)` offset; keeping the local offset made native region view
place the plot at `anchor - DATA_VIEW`. This matches the retail/EP1 city states.

`SYNTHESIZER_REVISION` is bumped `v12` → `v13` (anchor modes, region-spaced `DATA_VIEW`) → `v14`
(height-raster removal and region-derived city terrain) → `v15` (south-first city-state EcoMap
layers: terrain, water depth, forest and soil), so affected caches invalidate. The stock
2 km selected-city box and hard terrain cut at city borders remain native plot-footprint
behaviour; these R6c parity changes (anchor `z`, `DATA_VIEW`) are not claimed to fix them. Source:
`schema4/synthesis/city_terrain.rs` (aligned crop, off-grid bilinear, flat fallback, invalid-field
unit tests), `plan.rs`, `unit_tables.rs`, `validate.rs` (`MapAnchor`), `raster.rs`, `cache.rs`;
`schema4_city_height` (derivation, anchor/MetaData `z`, state EcoMap orientation) and
`schema4_cache_writer` (v15) pin the contract.

- ** hex→name research — reference only; dictionary v1 stays frozen.** The installed community
  tool SimCityPak 0.4.0.0 ships a static SQLite database (`database_main.s3db`, 25 FileTypes /
  11 Groups / 11,321 Instances / 464 Properties) with **no license or attribution file** and no
  game-build hash, not read from game resources → **reference-only, not bundled/imported**.
  Source-backed names were added to the
  [Hex→name reference](../../formats/region-mods.md#hexname-reference-simcitypak-community-translations--pinned-evidence):
  FileTypes 7/9 emitted types; 5 core + 16 region props + 2 deposit-map IDs + 5 `2k_terrain_*`
  family instances; hashed groups 0/6 and the 13 pinned property hashes are absent; missing names
  stay hex / fail-closed (names are never parsed from manifests). No import/generator task is needed
  for the current dictionary v1 surface; a per-build dictionary v2 proposal (`{build_hash,
  game_version, entries:{type,group,instance,role,friendly_name,source,verified}}` with stable roles,
  SimCityPak as verification) is recorded in the research report
  (ignored investigation evidence).

**Open list after the T14 consolidation (2026-12-18):** synthesized non-8 km city states; ED
lane derivation; derived control/normal maps and `terrain.water`/`terrain.pollution` readers;
declaration binary parity (canonical JSON vs retail binary); T7 failure surfacing in the Mods list;
T12/T13 (OpenSCP import/export, wiki); legacy schema-2/3 carrier removal/migration;
region reload + toggle path + live game verification; claim-map/Zoom live captures and
region-view other-city units (CityBox ×N / Tier C2); T14 live Tier 0–3 verification (trade-vs-road gating, Great Works access,
edge-marker/non-8 km road behaviour). Cross-repository status:
[ADR-0005 § Implementation status](0005-regional-mods-framework.md#implementation-status-2026-12-15).
