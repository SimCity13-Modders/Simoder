#![forbid(unsafe_code)]

//! Schema 4 editable region-mod format parser, resource-role dictionary and rule ids (ADR-0004).
//!
//! Schema 4 replaces the schema-2/3 retail DBPF carrier layout: a mod is an editable source tree
//! whose runtime package is synthesized at mount. This module is the first slice — the declaration
//! parser and the stateless validation rules — and deliberately does **not** change the existing
//! schema-2/3 loader ([`crate::manifest`], [`crate::region_document`]), synthesize a DBPF, or
//! integrate with the loader; those are later slices.
//!
//! # Directory layout
//!
//! ```text
//! <mod>/
//!   mod.toml                      schemaVersion = 4, contract = "simoder.region"
//!                                 [[regions]] name = "superflat"
//!   regions/<name>/
//!     region.toml                 name, levelNameKey, levelDescriptionKey, icon,
//!                                 [imageSlots] role = "images/…", widthMeters, heightMeters,
//!                                 optional [map] [[map.cities]] / [[map.greatWorks]]
//!     routes.toml                 optional [[roads]]/[[rail]]/[[waterways]]/[[portals]]/[[edgeMarkers]] + [trade]
//!     cities/<city>/
//!       city.toml                 name, nameKey, descriptionKey, icon, widthMeters, heightMeters,
//!                                 rasterWidth, rasterHeight, deposits = ["city.deposits.coal", …],
//!                                 [rasters] role = sidePx
//!   locale/, images/, scripts/    optional, owned by later slices
//! ```
//!
//! Discovery is deterministic: `regions/*/region.toml` in lexical order, every declared region
//! validated independently. An invalid region becomes a [`RegionOutcome::Rejected`] with its rule id
//! and location while its valid sibling regions stay [`RegionOutcome::Valid`]. Mod-level failures
//! (legacy layout, invalid manifest, a forbidden container anywhere in the mod) return
//! [`Schema4Error`].
//!
//! # Rules with stable ids
//!
//! Every rejection carries a [`RuleId`] plus a location (`path` or `path:field`) so logs, the Mods
//! list and CI can cite the same identifier:
//!
//! | [`RuleId`] | stable id | rule |
//! | --- | --- | --- |
//! | [`RuleId::UnknownField`] | `unknown-field` | a manifest/region/city TOML key outside the schema |
//! | [`RuleId::UnknownRole`] | `unknown-role` | a role not in resource dictionary v1 / raster policy v1 |
//! | [`RuleId::BadRasterClass`] | `bad-raster-class` | raster class outside `{1024, 2048, 4096, 8192}`, non-square raster axes, or a policy size mismatch |
//! | [`RuleId::RasterClassMismatch`] | `raster-class-mismatch` | the declared class is not the class the city-extent ladder requires |
//! | [`RuleId::RasterExtentMismatch`] | `raster-extent-mismatch` | a supplied raster file (or decoded block) does not have exactly the declared class extents |
//! | [`RuleId::RasterFormat`] | `raster-format` | a supplied raster is not a bounded lossless 16-bit greyscale single-channel PNG |
//! | [`RuleId::RasterWordRange`] | `raster-word-range` | a decoded raster word is outside `0..=65534` |
//! | [`RuleId::RetiredCityHeight`] | `retired-city-height` | a city ships `height.png`/`height.raster` or declares `[rasters] terrain.height`; city F0 is derived from the region `terrain.png` |
//! | [`RuleId::DisallowedContainer`] | `disallowed-container` | `*.package`, `*.scmod` or `DBPF` magic anywhere in the mod |
//! | [`RuleId::DisallowedEgb`] | `disallowed-egb` | any `*.egb` state file anywhere in the mod: EGB is synthesized from declarations and never an authored mod input |
//! | [`RuleId::RetailNameCollision`] | `retail-name-collision` | a region or city name that collides with a retail region name |
//! | [`RuleId::LegacySchema`] | `legacy-schema` | the schema-2 `region.toon` layout or a schema-2/3 manifest, with a migration message and no fallback |
//! | [`RuleId::RoleKindMismatch`] | `role-kind-mismatch` | a known role used in a slot of another kind |
//! | [`RuleId::InvalidExtent`] | `invalid-extent` | extent outside `{2048, 4096, 8192, 32768}` m or non-square in v1 |
//! | [`RuleId::InvalidManifest`] | `invalid-manifest` | syntax, missing field, bad identifier or bad locale key |
//! | [`RuleId::RegionLayout`] | `region-layout` | declared/discovered region mismatch, folder/name mismatch, or no `region.toml`/cities |
//! | [`RuleId::DuplicateName`] | `duplicate-name` | two declared regions or two cities share a name |
//! | [`RuleId::DuplicateRole`] | `duplicate-role` | a deposit role is listed twice |
//! | [`RuleId::DepositMaskUndeclared`] | `deposit-mask-undeclared` | a `masks/<deposit>.raster` names a deposit role not declared in `city.toml` `deposits` |
//! | [`RuleId::UnsafePath`] | `unsafe-path` | absolute, separator, `..`, symlink/reparse or unsafe asset path |
//! | [`RuleId::Io`] | `io` | filesystem read failure |
//! | [`RuleId::InvalidGreatWork`] | `invalid-great-work` | a `[[map.greatWorks]]` slot is malformed, out of bounds, overlapping, duplicate/colliding or too many |
//! | [`RuleId::InvalidRoadNetwork`] | `invalid-road-network` | authored transport paths (roads, rail, waterways), portals or edge markers are malformed, off the road graph beyond tolerance, or lack `[map]`/a road network |
//! | [`RuleId::InvalidSharedPlot`] | `invalid-shared-plot` | a `shared-plot.toml` declaration cannot bind to the validated region: missing `[map]` or `routes.toml`, unknown/duplicate city or ordered pair, non-finite placement/`pairZ`, control word above `0x70`, `tradeFamily` outside `0..=7`, or Great-Work/component mismatch |
//! | [`RuleId::InvalidTradeRoutes`] | `invalid-trade-routes` | `[trade]` authoring or row consistency is invalid (unknown site/mode, GW row for a non-connected city, bad row links) |
//!
//! # No hex, no containers
//!
//! A mod names roles resolved through `dictionary` and never `TYPE:GROUP:INSTANCE`; unknown roles
//! fail closed naming the role and `dictionary::RESOURCE_DICTIONARY_VERSION`. There is no
//! schema-2/3 accept path here: the installed `region.toon` layout (`region: { id, resources,
//! city, preferredSlot }`) and schema 2/3 manifests are rejected as [`RuleId::LegacySchema`] with a
//! migration message.
//!
//! # Raster contract
//!
//! Schema 4 has two raster sizes that must not be confused: the **authored raster class** (the
//! exact file side of the city's supplied rasters, one of `{1024, 2048, 4096, 8192}` px) and the
//! **policy-derived data-raster side** (`CityDimensionProfile::raster_resolutions`, `side / 8`:
//! `2 km → 256`, `4 km → 512`, `8 km → 1024`, `16 km → 2048`, `32 km → 4096`). The policy stays
//! the single owner of the derived side; the class ladder in `raster` maps that side onto the
//! ADR class domain: the declared class must be the smallest ADR class **at or above** the
//! derived side, so `2/4/8 km → 1024`, `32 km → 4096`; `2048` is the rung for a `16 km` extent
//! (not a v1 extent class) and `8192` is the next rung reserved for a future `64 km` extent. A
//! mismatch is
//! [`RuleId::RasterClassMismatch`] naming the declared class, required class, derived side and
//! policy version. The `[rasters]` role→side table must carry that same authored class for its
//! roles and is still checked against the policy family set (`terrain.water`,
//! `terrain.pollution`, `deposits.ore`, `deposits.oil`). `[rasters] terrain.height` is retired
//! and rejected with [`RuleId::RetiredCityHeight`]: city height comes from the region terrain.
//!
//! **The class ladder applies to city rasters only.** The region-scale
//! `regions/<region>/terrain.png` is always the fixed `4096²` L16 retail region field
//! ([`REGION_TERRAIN_FIELD_PX`]) — not a ladder class — and encodes into the 341 F0 tiles
//! (`f0_pyramid`). It is the single source of city height: each city's F0 payload is derived
//! from the region field at its `[map.cities]` position (aligned 4/8 km boxes are bit-identical
//! crops; off-grid 2 km boxes use bilinear cell centres; no terrain falls back to flat `5696`).
//! A supplied raster (optional `control.png`, `masks/*.png`, and the region-scale `terrain.png`)
//! must be a lossless PNG 16-bit
//! greyscale single-channel image at **exactly** the declared extents. Validation is a
//! bounded header/size read (`png` crate, `136 MiB` file bound, `Grayscale`/`Sixteen` header, no
//! full decode); a mismatch is [`RuleId::RasterExtentMismatch`] naming the file, the declared
//! class and the observed extents, and there is **no rescaling path**. A file that is not a PNG,
//! exceeds the size bound, or is not 16-bit greyscale is [`RuleId::RasterFormat`]. Missing
//! supplied rasters are allowed at this stage: `control.png` and the normal map are derived
//! deterministically when absent; a per-city `height.png`/`height.raster` is a hard
//! [`RuleId::RetiredCityHeight`] rejection, never silently ignored. Word-level validation of a
//! decoded block (`width × height` words, `0..=65534` range) is [`validate_raster_words`], which
//! the synthesizer calls after decoding.
//!
//! **Authored file extension (maintainer decision, 2026-12-15):** raster roles use canonical
//! `.png` files (`terrain.png`, `control.png`, `masks/<kind>.png`; `height.png` is retired) — a
//! file *is* a
//! plain 16-bit greyscale PNG and opens in any image editor. The legacy `.raster` extension is
//! accepted as a **deprecated alias** for the same stems through Alpha 0.4 (removed in 0.5); if
//! both `<stem>.png` and `<stem>.raster` exist for one role the validator fails closed with
//! [`RuleId::AmbiguousRaster`]. The `raster-*` RuleIds and the word "raster" stay as the data
//! concept (a height/mask field is a raster); only the file extension changed.
//!
//! # Derived maps (`control.png`, normal map) — determinism contract
//!
//! When `control.png` or the normal map is absent, the synthesis stage derives it. Derived maps
//! are a pure, versioned function of the declared sources and this contract; they are **never** a
//! second source of truth and are reproducible byte-for-byte:
//!
//! - **Inputs**: the decoded declared rasters of the same city, the city's `widthMeters ×
//!   heightMeters`, and the named algorithm revision only; no clock, RNG, locale, environment,
//!   thread scheduling or filesystem ordering may influence the bytes.
//! - **Order/arithmetic**: row-major, top-left origin, fixed traversal (parallel writes to disjoint
//!   cells only); integer/fixed-point only, explicit border rule, fixed rounding and clamp to
//!   `0..=65534`; a sample depends only on its declared neighbourhood and the revision.
//! - **Versioning/budget**: the algorithm revision is part of the derived-cache key; a class-`N`
//!   16-bit greyscale raster is `N² × 2` bytes (`2/8/32/128 MiB` at `1024/2048/4096/8192²`),
//!   so `4096²` derivation needs `32 + 32 MiB` and `8192²` (`64 km`) is a v2 budget decision.
//!
//! # Global allocation and conflicts
//!
//! A Schema 4 mod declares names and geometry only; `allocation` is the pure Simoder-owned
//! allocator: region-list slots (retail `0..=14` reserved; `region_slots.toon` stays
//! the slot owner via [`AllocationState::region_slots`] / [`RegionFrameworkReport::allocated_region_slots`]),
//! per-city environments/uids and per-region box slots (retail `1026..=1041` reserved), which
//! normally follow from the names of the region and its cities, deterministic order (activation, manifest id, region name; cities by name), and
//! independent per-region allocations. Conflicts are first-wins with a typed [`AllocationConflict`]
//! (winner, loser, contested id, both resolutions) plus the `region-framework regions=… slots=…
//! conflicts=…` line; retail-name/retail-slot collisions have no winner. It also owns
//! [`RETAIL_REGION_NAMES`] and the retail reservations. Loader integration is handled by the loader bridge.
//!
//! # Deposit masks and claim amounts
//!
//! Optional `cities/<city>/masks/<deposit>.png` files declare coal/ore/oil/water deposits.
//! `deposits` owns them: each mask inherits the contract and resolves its file stem through the
//! dictionary (`masks/coal.png` → `city.deposits.coal`; unknown → `unknown-role`, undeclared in
//! `deposits` → `deposit-mask-undeclared`). Absent masks mean "no deposit".
//! [`CitySource::deposit_amounts`] carries per-layer raw statistics and the [`CityDeposits`] summary;
//! [`RatingInput`] is the raw input tuple for the Claim City `0..=5` boundary (retail formula not
//! reverse-engineered; extraction stays vanilla); [`CityDeposits::claim_amounts`] lists non-zero
//! layers only.
//!
//! # In-memory synthesis and derived cache
//!
//! `synthesis` is the pure first slice of the in-memory DBPF synthesizer: [`synthesize_region`]
//! turns a validated [`RegionSource`] and its mod directory into a deterministic entry plan, the
//! DBPF v3 package bytes (shared overlay writer), digest/size, and cache key/receipt. Entries use
//! pinned retail TGIs from the shipped 713-entry SuperFlat package where [`RetailTemplate`] can
//! prove them (region declaration, city height F0, city state, `ui.*` artwork, merged locale
//! table, region F0 tiles), and the Simoder-owned `SMRW`/`SMOD` placeholder for roles without a
//! pinned standalone TGI. City F0 (`city_f0_payload`) is derived from the region `terrain.png`
//! at the city's `[map.cities]` position (aligned 4/8 km boxes are bit-identical crops; off-grid
//! 2 km boxes use bilinear cell centres; absent terrain falls back to flat `5696`); `terrain.png`
//! (fixed `4096²`, authored south-first) also encodes into the 341 region F0 tiles; mod/region/city
//! locale TOML layers merge into one retail locale table
//! (`serialize_locale_table`); `RetailTemplate::for_region` derives `slug = sanitize_slug(name)`
//! and `region_numeric_id = FNV-1a-32(slug)` with [`region_identities`] batch collision checks.
//! EcoGame states are synthesized and gzipped in the shipped v17 shape: the plan emits
//! `region.state` (`encode_region_state(region.width_meters, &region_state_maps())`, byte-exact
//! against the shipped `7439CB9C` at 8 km) and `city.egb`. These are `Delivery::Overlay` entries
//! (cache/overlay split): `SynthesisPlan::package_bytes` serializes only `Delivery::Package`
//! entries, `SynthesizedRegion::states` / `synthesize_generated_states` carry the state bundle for
//! the host overlay at priority 950, and the manifest v3 records each entry's `delivery` plus the
//! bundle `state_digest`. Schema 4 mods never ship authored EcoGame state: the validator rejects
//! any `*.egb` file anywhere in the mod with [`RuleId::DisallowedEgb`], so a validated mod's
//! city's own extent is always synthesized from the 33-layer map table (`city_state_maps`) + a
//! side-generic tail: the 8 km donor shape is byte-exact against `031BDB87` (`encode_donor_city_state`),
//! while 2/4/32 km cities scale the donor unit X/Y positions and the highway corridor and use
//! their own EcoMap/zone side (`encode_synthesized_city_state_for_side`); no-road cities use the
//! scaled donor fallback tail and road-authored cities use the translated road tail
//! (`encode_synthesized_city_state_with_tail_for_side`). Synthesized states stage the
//! Global Resource Bin Table `HasCoal`/`HasOre`/`HasOil` tiers from their deposit EcoMaps.
//! Authored deposit masks (`city.deposits.*` roles in `city.toml`) are source assets, not
//! standalone entries: they are decoded (raster class), resampled to the eco-side map with the pinned
//! 2×2 `sum/4` rule (`masks_downsample`) and carried as the deposit layers of the city state
//! (`0xD779C976`/`0xD74AF22B`/`0x76D10FF2`/`0x0F92DC56`); non-overridden deposits stay `65534`.
//! City state synthesis is side-generic for the supported extents (`2048`/`4096`/`8192`/`32768` m,
//! [`SYNTHESIZED_CITY_STATE_SIDES_METERS`]): the EcoMap and zone sides are `extent / 16`
//! (`128`/`256`/`512`/`2048`), the donor city unit table scales X/Y positions by
//! `extent / 8192` (elevation Z and normalized UV stay fixed), the highway fallback uses
//! `x = side/4`, `y = ±side/2`, and the 19,844-byte city zone stock tail stays side-independent
//! with its Global Resource Bin Table deposit tiers patched from the state maps. 8 km remains the
//! byte-exact shipped anchor (`SYNTHESIZED_CITY_STATE_SIDE_METERS`). No authored state is an
//! input (`disallowed-egb`). Multi-city regions emit per-city F0, state, environment, binding
//! and city-list entries, and downsample the authored `1024²` height class to the policy F0
//! side (`256/512/1024`). Authored portals and non-deposit layer
//! derivations remain open.
//!
//! `mount` is the bridge to the d3d9 loader: [`prepare_schema4_mod`] /
//! [`prepare_schema4_mods`] run load + validate → [`allocate_regions`] over valid regions only
//! (first-wins; rejected regions never claim identities) → [`synthesize_region`] per accepted
//! region, returning a deterministic [`Schema4MountPlan`] with [`MountedRegion`]s (slot, city
//! environment/uid/box, in-memory package bytes/digest/size, generated overlay states, cache key, manifest,
//! planned cache directory),
//! [`FailedRegion`]/[`FailedMod`] reasons and machine-readable `schema4-*` log lines. The derived
//! cache directory is planned only; nothing is written to disk. The d3d9 loader wiring is
//! provided by the loader-bridge helpers below.
//!
//! The loader-bridge helpers sit beside `mount`: [`detect_mod_route`] classifies a mod
//! directory (`Schema4` when `mod.toml` declares `schemaVersion = 4` — even a malformed manifest —
//! `Legacy` for `region.toon`/schema-2/3, `Neither` otherwise); [`region_declaration`] maps a
//! [`RegionSource`] + [`MountedRegion`] onto the loader's
//! [`region_manifest::RegionDeclaration`](crate::region_manifest::RegionDeclaration) (box id = city
//! name, environment = allocated env id, profile from the city extents/rasters, one derived cache
//! label `cache/regions/<mod-id>/<cache-key-digest>/manifest.json`), failing closed on mismatches;
//! [`write_mounted_region_cache`] atomically publishes the receipt-only `manifest.json` into the
//! planned cache directory (no DBPF `.package`/`.scmod` file; containment + reparse/symlink
//! rejection via the shared owners, idempotent on identical content, clean replacement of a stale
//! receipt of our own under the same key, conflict on a foreign/corrupt payload); and
//! [`load_allocation_state`]/[`write_allocation_state`] persist the environment/uid/box pins as
//! strict TOON (`ALLOCATION_STATE_SCHEMA`, `deny_unknown_fields`, bounded, sorted keys; region
//! slots stay with `region_slots.toon`).
//! `cache` owns the source-tree digest, cache key (source +
//! policy/dictionary/synthesizer revisions + allocation binding), derived path
//! `mods/cache/regions/<mod-id>/<cache-key-digest>/`, receipt manifest and supplied-vs-derived
//! digest comparison; nothing is written to disk by this module. The derived path leaf is
//! [`CacheKey::digest_hex`], so any source, revision or allocation change gets a fresh directory.
//! The first pinned native payload encoding
//! lives in `synthesis::tiles`: a `4096²` u16 region height field encodes into the 341-tile F0
//! pyramid (`f0_pyramid`), byte-for-byte checked against the shipped flat-`5696` tiles, with the
//! shipped instance-set and tile digests pinned in tests.

mod allocation;
mod allocation_store;
mod cache;
mod cache_writer;
mod declaration;
mod deposits;
mod dictionary;
mod great_works;
mod mount;
mod network;
mod raster;
pub mod region_upgrade;
mod routing;
mod shared_plot;
mod support;
mod synthesis;
mod trade_routes;
mod transport;
mod validate;

pub use allocation::{
    AllocatedCity, AllocatedRegion, AllocationConflict, AllocationSpace, AllocationState,
    CityAllocationRequest, Claimant, ConflictKind, FIRST_CUSTOM_BOX_SLOT, FIRST_CUSTOM_REGION_SLOT,
    INTERNAL_UNIT_UID_BASE, INTERNAL_UNIT_UID_CITY_OFFSET, INTERNAL_UNIT_UID_STRIDE,
    MAX_ALLOCATABLE_SITE_UID, MAX_CUSTOM_REGION_SLOT, MAX_SITE_UID, NAME_ENVIRONMENT_BASE,
    NAME_REGION_SLOT_BASE, NAME_UID_BASE, REGION_UNIT_SLOT_UID_BASE, REGION_VIEW_BOX_UID_BASE,
    REGION_VIEW_BOX_UID_LIMIT, RETAIL_BOX_SLOT_FIRST, RETAIL_BOX_SLOT_LAST, RETAIL_REGION_NAMES,
    RETAIL_REGION_SLOT_COUNT, RegionAllocationRequest, RegionFrameworkReport,
    SHARED_PLOT_LOW_UID_BLOCK_END, SIMODER_CITY_UID_BASE, SIMODER_ENVIRONMENT_BASE,
    allocate_regions, city_internal_unit_uid_base, great_work_site_uid, great_work_site_uids,
    is_allocatable_site_uid, is_internal_unit_uid, is_region_internal_unit_uid_base,
    is_region_view_box_uid, is_representable_site_uid, is_reserved_id, is_retail_box_slot,
    is_retail_region_slot, is_shared_plot_anchor_low_uid, region_internal_unit_uid_base,
    retail_name_collision, shared_plot_great_work_slot_uid,
};
pub use allocation_store::{
    ALLOCATION_STATE_FILE_NAME, ALLOCATION_STATE_SCHEMA, AllocationStateDocument,
    AllocationStateError, decode_allocation_state, encode_allocation_state, load_allocation_state,
    write_allocation_state,
};
pub use cache::{
    CacheKey, DERIVED_CACHE_SCHEMA, DerivedComparison, DerivedDisagreement, DerivedManifest,
    EntryOrigin, ManifestDerived, ManifestEntry, SYNTHESIZER_REVISION, compare_derived_artifacts,
    compare_supplied_with_derived, derived_cache_directory, sha256_hex, source_tree_digest,
};
pub use cache_writer::{
    CacheWriteError, DERIVED_MANIFEST_FILE_NAME, WrittenCache, write_mounted_region_cache,
};
pub use declaration::{
    DERIVED_CACHE_LABEL_FILE_NAME, DeclarationAdapterError, derived_cache_label, region_declaration,
};
pub use deposits::{
    CityDeposits, ClaimRatings, DepositAmounts, DepositKind, MAX_MASK_DECODE_BYTES,
    RETAIL_MAX_CLAIM_RATING, RatingInput, claim_rating_from_mean, claim_rating_from_words,
    load_city_deposits, summarize_deposit_words,
};
pub use dictionary::{
    NativeIdentity, RESOURCE_DICTIONARY_VERSION, RESOURCE_ROLES, ResourceRole, RoleKind,
    RoleLookupError, UnknownRoleError, resolve_role, resolve_role_kind,
};
pub use great_works::{
    DEFAULT_GREAT_WORK_FOOTPRINT_METERS, DEFAULT_GREAT_WORK_NAME, RegionMapGreatWork,
};
pub use mount::{
    FailedMod, FailedRegion, MountedCity, MountedRegion, RegionFailure, Schema4MountInput,
    Schema4MountPlan, prepare_schema4_mod, prepare_schema4_mods,
};
pub use network::{
    CityPortal, ConnectivityComponent, EDGE_MARKER_BORDER_FRACTION,
    EDGE_MARKER_ROAD_TOLERANCE_METERS, EdgeMarker, EdgeMarkerSource,
    GREAT_WORK_ROAD_TOLERANCE_METERS, PORTAL_DERIVATION_MAX_DISTANCE_METERS,
    PORTAL_ROAD_TOLERANCE_METERS, PortalSource, RegionConnectivity, RegionRoads,
};
pub use raster::{
    MAX_RASTER_DECODE_BYTES, MAX_RASTER_FILE_BYTES, MAX_RASTER_WORD, REGION_TERRAIN_FIELD_PX,
    RasterFileInfo, authored_raster_class_for_extent, authored_raster_class_for_profile,
    validate_raster_file, validate_raster_words,
};
pub use routing::{ModRoute, detect_mod_route};
pub use shared_plot::{
    SharedPlotCityDeclaration, SharedPlotDeclaration, SharedPlotGreatWorkDeclaration,
    SharedPlotMarker, SharedPlotPairDeclaration, SharedPlotPairMarkerDeclaration,
    parse_shared_plot_document,
};
use support::{
    read_strict_text, region_file_label, region_folder_label, scan_disallowed_containers,
};
pub use synthesis::{
    AIR_PORTAL_ID, BOAT_PORTAL_ID, CITY_BOX_HALF_METERS, CITY_BOX_ID, CITY_UNIT_MAP_HALF,
    CONTROLLER_ID, CityUnitInputs, DATA_VIEW_ID, EDGE_MARKER_ATTACH_TOLERANCE_METERS,
    EDGE_MARKER_ID, EDGE_MARKER_INSET_METERS, EDGE_MARKER_UNIT_ID,
    GREAT_WORK_ATTACH_TOLERANCE_METERS, GREAT_WORK_AUX_ID, GREAT_WORK_CITY_LINK_ID,
    GREAT_WORK_CITY_PROXY_ID, GREAT_WORK_SITE_ID, GreatWorkPlacement, IDENTITY_ROTATION,
    MAP_HANDLER_ID, PAIR_MARKER_ID, PORTAL_ATTACHABLE_ENTRIES, PORTAL_ON_ROAD_TOLERANCE_METERS,
    PORTAL_VERTEX_EPSILON_METERS, RAIL_PORTAL_ID, REGION_AUX_NORTH_ID, REGION_AUX_SOUTH_ID,
    REGION_BORDER_BAND_FRACTION, REGION_PLOT_BASE_HALF_METERS, REGION_UNIT_MAP_HALF, REMOTE_AIR_Z,
    REMOTE_BOAT_Z, ROAD_PORTAL_ID, RegionCityPlacement, RegionUnitInputs, SCHEMATIC_UNIT_Z,
    SITE_UID_BIN_KEY, TELEMETRY_ID, TRADE_LINK_TEMPLATE_ID, TRADING_CITY_CONNECTION_ID,
    TRADING_CONFLICT_RADIUS, TRADING_LOCAL_DONOR, TRADING_LOCAL_OFFSET, UNIT_FLAG_POSITION,
    UNIT_FLAG_RESERVED8, UNIT_FLAG_ROTATION, UNIT_FLAG_SCALE, UNIT_TABLE_VERSION, template,
};
pub use synthesis::{
    AIR_PORTAL_POSITION, AUX_NORTH_POSITION, AUX_SOUTH_POSITION, BOAT_PORTAL_POSITION,
    BOAT_PORTAL_ROTATION, CITY_BOX_POSITION, DATA_VIEW_POSITION, EDGE_NORTH_POSITION,
    EDGE_SOUTH_POSITION, MAP_HANDLER_POSITION, RAIL_PORTAL_POSITION, RAIL_PORTAL_ROTATION,
    ROAD_PORTAL_POSITION, ROAD_PORTAL_ROTATION, StateTemplateBlocks, TELEMETRY_POSITION,
    TRADING_POSITION, TRADING_ROTATION, extract_state_template_blocks,
};
pub use synthesis::{
    ANCHOR_EAFB3FE5_BIN_ID, APPROACH_MARKER_ID, CONFLUENCE_GREAT_WORK_AUX_TEMPLATE,
    CONFLUENCE_GREAT_WORK_SITE_TEMPLATE, CONFLUENCE_PAIR_TEMPLATE_SLOTS,
    CONFLUENCE_ROUTE_CONTROLLER_TEMPLATE, CONFLUENCE_SHAPE_TEMPLATE_SLOTS, CONFLUENCE_SINGLETONS,
    INTERCHANGE_MARKER_ID, JUNCTION_MARKER_ID, NORTH_PLOT_AUX_ID, NORTH_PLOT_AUX_Y_OFFSET,
    PAIR_ACTIVE_FLAG_BIN_ID, PAIR_ACTIVE_FLAG_VALUE, PAIR_ACTIVE_MARKER_BIN_ID,
    PAIR_ACTIVE_MARKER_VALUE, PAIR_APPROACH_1_ID, PAIR_APPROACH_2_ID, PAIR_APPROACH_3_ID,
    PAIR_MARKER_FAMILY_BASE, PAIR_MARKER_Z, PAIR_PARTNER_SHADOW_ID, PARTNER_SHADOW_Z_OFFSET,
    PLOT_AUX_Z_OFFSET, ROAD_AUX_TAIL_ID, ROUTE_CONTROLLER_ID, SHARED_PLOT_ANCHOR_ID,
    SINGLETON_CONTROL_W3_6_ID, SOUTH_PLOT_AUX_ID, SOUTH_PLOT_AUX_Y_OFFSET, SharedPlotCapture,
    SharedPlotCity, SharedPlotDescriptor, SharedPlotError, SharedPlotGreatWork, SharedPlotPair,
    SharedPlotPairAux, SharedPlotRoadMarker, SparseUnitTable, is_pair_marker_id,
    pair_marker_family, shared_plot_region_unit_table,
};
pub use synthesis::{
    CASPIAR_TEMPLATE_CATALOG_GROUP, CITY_UNIT_BASE_RECORDS, CITY_UNIT_TEMPLATE_CATALOG_GROUP,
    CITY_UNIT_TEMPLATE_INSTANCE, CITY_ZONES_STOCK_INSTANCE, CONFLUENCE_SHAPE_TEMPLATE_GROUP,
    EGB_STATE_RESOURCE_TYPE, GALLIA_SHAPE_TEMPLATE_GROUP, REGION_ZONES_STOCK_INSTANCE,
    RegionShapeTemplateStates, SHAPE_TEMPLATE_STATES, SIMCITY_DATA_DIR_ENV,
    SIMCITY_DATA_PACKAGE_FILE_NAME, SINGLETON_TEMPLATE_CATALOG_GROUP, SINGLETON_TEMPLATE_INSTANCE,
    StateTemplateSources, TEMPLATE_RECORDS, ZONES_STOCK_CATALOG_GROUP, ZONES_STOCK_TAIL_BYTES,
    clear_game_data_dir, configure_game_data_dir, configured_game_data_dir, confluence_city_states,
    confluence_templates, extract_confluence_city_states, extract_confluence_templates,
    extract_region_shape_templates, extract_state_template_sources, extract_unit_templates,
    region_shape_templates,
};
pub use synthesis::{CITY_ECO_CELL_METERS, CityEcoError, city_eco_layers, eco_lane_to_state};
pub use synthesis::{
    CITY_ENVIRONMENT_INDEX_HASH, CITY_ENVIRONMENT_PROP_INSTANCE, CITY_F0_ANCHOR_CLASS_PX,
    CITY_F0_FLAT_5696_DIGEST, CONTROL_MAP_ALGORITHM, CityBinding, DESCRIPTOR_REGION_ID_HASH,
    DESCRIPTOR_VISIBLE_SIZE_HASH, Delivery, DerivedArtifact, DerivedRole, ED_FIELD_SIDE,
    ED_FIELD_WORDS, ED_INSTANCE_SET_DIGEST, ED_TILE_BYTES, ED_TILE_DONOR_SHA256,
    ED_TILE_DONOR_WORD, ED_TILE_HEADER, ED_TILE_PX, ENV_PROP_INSTANCE, EdTile, EntryRole,
    F0_FLAT_5696_TILE_DIGEST, F0_INSTANCE_SET_DIGEST, F0_TILE_BYTES, F0_TILE_HEADER, F0Pyramid,
    F0Tile, GeneratedState, LOCALE_BOM, LocaleLayer, LocaleScope, NORMAL_MAP_ALGORITHM,
    PYRAMID_LEVELS, PlannedEntry, REGION_DESCRIPTOR_INSTANCE, REGION_FIELD_PX,
    REGION_PROP_GAME_DATA_INSTANCES, REGION_PROP_GROUP, REGION_TERRAIN_ALGORITHM,
    RETAIL_CITY_F0_INSTANCE, RETAIL_CITY_STATE_INSTANCE, RETAIL_CITY_STATE_INSTANCES,
    RETAIL_REGION_STATE_INSTANCE, ROUTES_PAYLOAD_BYTES, RegionIdentity, RegionIdentityError,
    RegionPropError, ResampleError, RetailTemplate, SHARED_ED_GRID, SHARED_TILE_GRID,
    STRUCTURAL_CITY_ENVIRONMENT, STRUCTURAL_CITY_UID, SynthesisBinding, SynthesisError,
    SynthesisPlan, SynthesizedRegion, TILE_PX, TILES_PER_REGION, TileError, WATER_BOUNDS_HASH,
    WATER_BOUNDS_INSTANCE, binding_payload, binding_payload_for_cities, city_environment_payload,
    city_f0_header, city_f0_payload, city_list_payload, city_list_payload_for_cities,
    city_state_instances, eco_word, ed_instance_set_digest, ed_instances, ed_tile_bytes,
    ed_tile_bytes_from_words, ed_tiles_from_field, encode_donor_city_state_with_environment,
    f0_instance_set_digest, f0_instances, f0_pyramid, fnv1a_32, locale_tags, masks_downsample,
    merge_locale_layers, merge_locale_layers_with_aliases, merged_locale_map, neutral_region_props,
    parse_locale_file, plan_region, plan_region_with_binding, region_environment_payload,
    region_identities, region_prop_instances, routes_payload, sanitize_slug,
    serialize_locale_table, synthesize_generated_states, synthesize_region,
    synthesize_region_with_binding, try_patched_region_props, water_bounds_payload,
};
pub use synthesis::{
    CITY_PATH_SET_BYTES, CITY_PATH_SET_SHA256, CITY_STATE_PACKED_BYTES, CITY_STATE_PACKED_SHA256,
    CITY_STATE_RAW_BYTES, CITY_STATE_RAW_SHA256, CITY_STATE_TAIL_BYTES, CITY_UNITS_RAW_BYTES,
    CITY_UNITS_RAW_SHA256, CITY_ZONES_BYTES, CITY_ZONES_SHA256, CITY_ZONES_STOCK_RAW_BYTES,
    CITY_ZONES_STOCK_RAW_SHA256, HIGHWAY_ENTRY_ID, HIGHWAY_FIRST_Y, HIGHWAY_X, HIGHWAY_Z,
    REGION_PATH_SET_BYTES, REGION_PATH_SET_SHA256, REGION_STATE_PACKED_BYTES,
    REGION_STATE_PACKED_SHA256, REGION_STATE_RAW_BYTES, REGION_STATE_RAW_SHA256,
    REGION_STATE_TAIL_BYTES, REGION_ZONES_BYTES, REGION_ZONES_SHA256, REGION_ZONES_STOCK_RAW_BYTES,
    REGION_ZONES_STOCK_RAW_SHA256, ROAD_SEGMENT_METERS, SHIPPED_SIDE_METERS, ZONE_TYPE,
    donor_city_units_raw, donor_city_zones_stock, donor_region_zones_stock,
    encode_donor_city_state, encode_donor_region_state, encode_highway_path_set,
    encode_region_state, encode_region_state_with_environment, encode_zones, gunzip_state,
    gzip_state, region_state_maps,
};
pub use synthesis::{
    CITY_STATE_ENVIRONMENT, CITY_STATE_HEADER_SHA256, CITY_STATE_LAYER_VALUES, CITY_STATE_MAP_SIDE,
    CITY_STATE_MAP_TABLE_SHA256, CITY_STATE_NEXT_UID, CityEcoLayers, DEPOSIT_LAYER_IDS,
    DEPOSIT_ORDER, DepositLayerMasks, FOREST_STATE_LAYER_ID, MAX_AUTHORED_STATE_MAP_WORD,
    REGION_STATE_ENVIRONMENT, REGION_STATE_HEADER_SHA256, REGION_STATE_LAYER_VALUES,
    REGION_STATE_MAP_SIDE, REGION_STATE_MAP_TABLE_SHA256, REGION_STATE_NEXT_UID,
    SOIL_STATE_LAYER_ID, STATE_GAME_ID, STATE_LAYER_COUNT, STATE_LAYER_ORDER, STATE_MAP_VERSION,
    STATE_SCRIPTS_VERSION, STATE_SKILL_HASH, STATE_VERSION, STATIC_OIL_STATE_LAYER_ID,
    STATIC_WATER_STATE_LAYER_ID, SYNTHESIZED_CITY_STATE_SIDE_METERS,
    SYNTHESIZED_CITY_STATE_SIDES_METERS, StateError, StateHeader, StateMap, TERRAIN_STATE_LAYER_ID,
    WATER_DEPTH_STATE_LAYER_ID, WIND_STATE_LAYER_ID, city_state_maps, city_state_maps_with_terrain,
    city_state_maps_with_terrain_and_eco, decode_authored_state_prefix, decode_state_prefix,
    encode_map_table, encode_state_prefix, stock_layer_default,
};
pub use synthesis::{
    CONFLUENCE_CITY_EXTENT_METERS, CONFLUENCE_CITY_MAP_SIDE, CONFLUENCE_CITY_STATE_COUNT,
    CONFLUENCE_CITY_STATE_INSTANCES, CONFLUENCE_CITY_UNIT_COUNTS, CONFLUENCE_CITY_ZONES_BYTES,
    ConfluenceCityBase, ConfluenceCityBootstrap, ConfluenceLayoutError, EP1_APPROACH_MARKER_ID,
    EP1_INTERCHANGE_FOREIGN_ID, EP1_INTERCHANGE_MARKER_ID, EP1_JUNCTION_MARKER_ID,
    EP1_TRADE_HUB_FAMILY_BASE, EP1_TRADE_HUB_FAMILY_LAST, Ep1CityBox, Ep1CityError,
    Ep1CityIdentity, Ep1CityState, match_confluence_city_states, parse_ep1_city_state,
    rewrite_ep1_city_state, validate_confluence_geometry,
};
pub use synthesis::{
    CityRoadEntry, ConnectivityExpectation, ConnectivitySummary, EdgeMarkerLocal, EdgeMarkerSpec,
    EgbError, HighwayEntry, INVALID_SLOT, JUNCTION_OUTSET_METERS, PATH_SET_VERSION,
    PORTAL_JUNCTION_METERS, PORTAL_JUNCTION_MIN_METERS, PathSet, PathSetError, PathSetPath,
    PathSetPointMeta, PathSetRoute, PathSetSegment, PathSetTangentMode, RailSpec, RegionalEgbInput,
    RegionalEgbOutput, RegionalPortal, RoadNetwork, RoadNetworkError, RoadSegment2, RoadSpec,
    RouteUnitUids, StateEgbTail, UnitError, UnitGraphInput, UnitOptions, UnitPlanError, UnitRecord,
    UnitTable, WaterwaySpec, build_regional_egb, build_regional_egb_skipping_city_tails,
    build_shared_plot_region_units, city_box_records, city_unit_table, decode_pathset,
    decode_pathset_prefix, donor_city_units, encode_pathset, map_xy,
    pair_marker_uids_from_unit_table, portal_rotation_for_segments, region_unit_table,
    route_unit_uids_from_unit_table, trade_link_unit_id, trade_pair_family, trade_partner_index,
};
pub use synthesis::{
    DepositBinTiers, HAS_COAL_BIN_ID, HAS_OIL_BIN_ID, HAS_ORE_BIN_ID, HAS_WATER_BIN_ID,
    MAX_GLOBAL_BINS, patch_city_zones_stock_deposit_bins, read_city_zones_stock_deposit_bins,
};
pub use synthesis::{
    SharedPlotCityContext, SharedPlotGreatWorkContext, SharedPlotPlanError, shared_plot_descriptor,
};
pub use synthesis::{
    donor_city_units_for_side, encode_city_state_with_tail, encode_city_state_with_tail_for_side,
    encode_region_state_with_tail, encode_region_state_with_tail_and_environment,
    encode_synthesized_city_state, encode_synthesized_city_state_for_side,
    encode_synthesized_city_state_with_tail, encode_synthesized_city_state_with_tail_for_side,
};
pub use trade_routes::{
    EMPTY_TRADE_TABLE_BYTES, PairScope, RegionGroupScope, RegionTradeRoutes, TRADE_GREAT_WORK_ID,
    TRADE_PAIR_IDS, TRADE_REGION_GROUP_ID, TRADE_REGION_LINK_ID, TRADE_SELF_ID, TRADE_SELF_IN_ID,
    TRADE_TABLE_VERSION, TradeGreatWorkLink, TradeMode, TradePairGroup, TradeRoutesError,
    TradeTable, build_trade_table, decode_trade_routes, encode_trade_routes, is_known_trade_id,
    trade_pair_id, trade_pair_round, validate_trade_rows,
};
pub use transport::{
    DEFAULT_RAIL_Z_METERS, DEFAULT_WATERWAYS_Z_METERS, MAX_TRANSPORT_ORDER, RailClass, RegionRail,
    RegionRoad, RegionWaterway, RoadClass, TRANSPORT_ENTRIES, TRANSPORT_Z_MAX_METERS,
    TRANSPORT_Z_MIN_METERS, TransportEntry, TransportMode, WaterClass, is_portal_attachable_entry,
    transport_entry, transport_entry_by_id, transport_mode_for_entry_id,
};
use validate::{parse_and_validate_manifest, reject_legacy_layout, validate_region};

pub use simoder_core::fnv1_name_hash;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::Path;

use simoder_formats::region_profile::{CityDimensionProfile, RasterResolutions};
use strum::{IntoStaticStr, VariantArray};
use thiserror::Error;

use crate::{assets, config};

/// Extent classes supported per axis: `2 048`, `4 096`, `8 192`, `32 768` m.
pub const SUPPORTED_EXTENT_CLASSES_METERS: [u32; 4] = [2048, 4096, 8192, 32_768];

/// Raster classes supported per axis from v1: `1024`, `2048`, `4096`, `8192` px.
///
/// The declared class is the exact side every raster of that city must have; the loader never
/// rescales. `width` and `height` are kept separate so a rectangular class needs no schema change.
pub const SUPPORTED_RASTER_CLASSES_PX: [u32; 4] = [1024, 2048, 4096, 8192];

/// Maximum rendered length of a declared asset path, in bytes.
const MAX_ASSET_PATH_LEN: usize = 1024;

/// Stable identifier of one Schema 4 validation rule.
///
/// Rule ids are part of the public contract: logs, the Mods list, the validator CLI/MCP and CI cite
/// these strings. Renaming one is a breaking change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "kebab-case")]
pub enum RuleId {
    /// A TOML key outside the schema (enforced by `deny_unknown_fields`).
    UnknownField,
    /// A role not known to the resource dictionary or the data-raster policy.
    UnknownRole,
    /// A raster class outside the supported set, non-square axes, or a policy size mismatch.
    BadRasterClass,
    /// The declared raster class is not the class the city-extent ladder requires.
    RasterClassMismatch,
    /// A supplied raster file or decoded block does not have the declared class extents.
    RasterExtentMismatch,
    /// A supplied raster is not a bounded lossless 16-bit greyscale single-channel PNG.
    RasterFormat,
    /// A decoded raster word is outside the `0..=65534` authored range.
    RasterWordRange,
    /// A city ships a per-city height raster (`height.png`/`height.raster`) or declares
    /// `[rasters] terrain.height`; city F0 is derived from the region `terrain.png` field at the
    /// city's `[map.cities]` position, so the per-city height raster is retired and rejected.
    RetiredCityHeight,
    /// Both `<stem>.png` (canonical) and the deprecated `<stem>.raster` alias exist for one raster role.
    AmbiguousRaster,
    /// A `*.package`, `*.scmod` or `DBPF`-magic file anywhere in the mod.
    DisallowedContainer,
    /// Any `*.egb` state file anywhere in the mod: EGB is synthesized from declarations, never
    /// an authored mod input (a present state is rejected, never accepted or silently ignored).
    DisallowedEgb,
    /// A region or city name that collides with a retail region name.
    RetailNameCollision,
    /// A schema-2 `region.toon` mod or a schema-2/3 manifest; migrated, never accepted.
    LegacySchema,
    /// A known role used in a slot of another kind.
    RoleKindMismatch,
    /// An extent outside the supported classes or non-square in v1.
    InvalidExtent,
    /// `[map].cities` is malformed: unknown/missing/duplicate city or a non-finite coordinate.
    InvalidMapPosition,
    /// A city's region-map box extends outside the region extents.
    MapPositionOutOfBounds,
    /// Two cities' region-map boxes overlap.
    OverlappingMapBoxes,
    /// A `[[map.greatWorks]]` entry is malformed: non-finite coordinate/footprint,
    /// out-of-bounds, overlapping a city or another Great Work, duplicate/colliding id, too many
    /// slots or a site-uid collision.
    InvalidGreatWork,
    /// The authored regional transport network (`routes.toml` roads, rail, waterways, portals or
    /// edge markers) is malformed or inconsistent: out-of-region path point, unknown/missing class,
    /// unsafe/duplicate transport id, invalid/duplicate/partial `order`, invalid `zMeters`,
    /// unknown/duplicate portal city, portal/marker off the road graph, marker outside the 0.96
    /// border band, city with no road, rail/waterways or portals/markers without a road, or a
    /// missing `[map]` when any transport path is authored.
    InvalidRoadNetwork,
    /// The authored `shared-plot.toml` declaration is malformed or does not match the region
    /// (non-finite placement, wrong Great-Work count/id, missing/duplicate city or ordered pair,
    /// missing `[map]`, trade family outside `0..=7`, road-aux tail not exactly two positions).
    InvalidSharedPlot,
    /// The authored `routes.toml` `[trade]` table is malformed: unknown mode/scope/site,
    /// invalid or duplicate trade id/pair/group, a Great Works row without a road network or for a
    /// city not road-connected to the slot, or an inconsistent row.
    InvalidTradeRoutes,
    /// A region-map box width/height is non-positive, non-finite, smaller than the city extent or
    /// larger than the region.
    InvalidMapBox,
    /// Manifest/region/city TOML syntax, required field, identifier or locale-key failure.
    InvalidManifest,
    /// Region discovery/layout mismatch or missing region/city declaration.
    RegionLayout,
    /// Duplicate region or city name.
    DuplicateName,
    /// Duplicate deposit role in one city.
    DuplicateRole,
    /// A deposit mask file names a deposit role not declared in the city's `deposits` list.
    DepositMaskUndeclared,
    /// Unsafe path, symlink, reparse point or disallowed asset-path character.
    UnsafePath,
    /// Filesystem read failure.
    Io,
}

impl RuleId {
    /// Stable kebab-case rule id (`unknown-field`, `legacy-schema`, …).
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

impl fmt::Display for RuleId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A named Schema 4 rejection: stable rule id, location (`path` or `path:field`) and message.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("[{rule}] {location}: {message}")]
pub struct Schema4Error {
    rule: RuleId,
    location: String,
    message: String,
}

impl Schema4Error {
    fn new(rule: RuleId, location: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            rule,
            location: location.into(),
            message: message.into(),
        }
    }

    /// Stable rule id that rejected the input.
    pub const fn rule(&self) -> RuleId {
        self.rule
    }

    /// Location of the failure (`mod.toml`, `regions/<name>/region.toml:widthMeters`, …).
    pub fn location(&self) -> &str {
        &self.location
    }

    /// Human-readable detail; for [`RuleId::LegacySchema`] it contains the migration message.
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// One validated Schema 4 region and its cities.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionSource {
    /// Region identity; equals its folder name under `regions/` and the `[[regions]]` name.
    pub name: String,
    /// Region width in meters (separate axis from [`Self::height_meters`]).
    pub width_meters: u32,
    /// Region height in meters (separate axis from [`Self::width_meters`]).
    pub height_meters: u32,
    /// Locale key resolving the region/level display name.
    pub level_name_key: String,
    /// Locale key resolving the region/level description.
    pub level_description_key: String,
    /// Optional mod-relative icon image path (`region.toml` `icon`).
    pub icon: Option<String>,
    /// UI artwork slots: resource role (`ui.*`) → mod-relative image path.
    pub image_slots: BTreeMap<String, String>,
    /// Authored region-map geometry (`region.toml` `[map]`), validated; `None` keeps the legacy
    /// canonical zero-vector / no-map-metadata behaviour.
    pub map: Option<RegionMap>,
    /// Authored regional road network, portals, edge markers and derived connectivity
    /// (`routes.toml` `[[roads]]`/`[[portals]]`/`[[edgeMarkers]]`); `None` when no road is
    /// authored.
    pub roads: Option<RegionRoads>,
    /// Authored/derived `08068AEE` trade routing spec (`routes.toml` `[trade]`); `None` keeps
    /// the empty 12-byte route table.
    pub trade_routes: Option<RegionTradeRoutes>,
    /// Validated shared-plot region-unit declaration (`regions/<name>/shared-plot.toml`); `None` keeps
    /// the legacy region-unit path. When present, plan synthesis
    /// requires authored roads and replaces the region unit table with the shared-plot builder.
    pub shared_plot: Option<SharedPlotDeclaration>,
    /// Validated cities in lexical folder order.
    pub cities: Vec<CitySource>,
}

/// Authored region-map geometry (`region.toml[map]`).
///
/// Canonical Simoder units: **meters in region space with the origin at the region center**
/// (`+x` east, `+y` north); a city's box is centered on `(xMeters, yMeters)` with
/// `widthMeters x heightMeters` (defaults: the city's extents; an authored box may enlarge the
/// footprint but never shrink it below the city's real terrain extent, so overlapping or
/// out-of-bounds cities cannot be hidden behind smaller boxes). The icon footprint follows the
/// ADR-0004 rule: `city.widthMeters / region.widthMeters` by
/// `city.heightMeters / region.heightMeters`. The retail city-list `F01DE4B1` `Vector2` stores
/// the same center position in canonical region-space metres. The retail declaration rows
/// (`boxes`, `map.cities`, `map.greatWorks`) keep canonical metres for regions up to the launcher's
/// 16 km claim-map frame and are downscaled above it (`round(meters × 16384 / region extent)` for
/// regions larger than 16 km; `696447EA.js` `IsBigMap`/`GetScreenCoord`), matching retail
/// Confluence's 8 km rows; EP1 `boxes`
/// carry only flags+`x`/`y` and no city size, so a box's size is its validated footprint here, not
/// a retail-template field.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionMap {
    /// One entry per city, in the same lexical city order as [`RegionSource::cities`].
    pub cities: Vec<RegionMapCity>,
    /// Authored Great Works slots (`[[map.greatWorks]]`) in declaration order; never cities.
    pub great_works: Vec<RegionMapGreatWork>,
}

/// One city's validated region-map box and derived icon footprint.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionMapCity {
    /// City identity (matches a city folder under `cities/`).
    pub city: String,
    /// Box center X in region-space meters (origin = region center, `+x` east).
    pub x_meters: f64,
    /// Box center Y in region-space meters (origin = region center, `+y` north).
    pub y_meters: f64,
    /// Box width in meters (the authored box, which must be at least the city's `widthMeters`, or
    /// the city's `widthMeters` when omitted).
    pub width_meters: f64,
    /// Box height in meters (the authored box, which must be at least the city's `heightMeters`,
    /// or the city's `heightMeters` when omitted).
    pub height_meters: f64,
    /// Icon footprint width fraction (`city.widthMeters / region.widthMeters`, ADR-0004).
    pub icon_width_fraction: f64,
    /// Icon footprint height fraction (`city.heightMeters / region.heightMeters`, ADR-0004).
    pub icon_height_fraction: f64,
}

/// Authoring anchor point of a city's region-map box (`[[map.cities]].anchor`).
///
/// Vanilla places a city's map position at its **plot centre** (`mid-mid`); that is the default
/// when `anchor` is omitted. The other points are an authoring convenience: the host converts
/// the authored point to the plot centre before validation, synthesis and native-row emission,
/// so the native state is identical to authoring the same centre directly. Map north is `+y`
/// and east is `+x`, so `top-left` is the north-west corner (minimum x, maximum y).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MapAnchor {
    /// The authored point is the plot centre (Vanilla; default).
    #[default]
    MidMid,
    /// The authored point is the north-west corner (left = -x, top = +y).
    TopLeft,
    /// The authored point is the north edge midpoint.
    TopMid,
    /// The authored point is the north-east corner.
    TopRight,
    /// The authored point is the west edge midpoint.
    LeftMid,
    /// The authored point is the east edge midpoint.
    RightMid,
    /// The authored point is the south-west corner.
    BottomLeft,
    /// The authored point is the south edge midpoint.
    BottomMid,
    /// The authored point is the south-east corner.
    BottomRight,
}

impl MapAnchor {
    /// Offset from the authored anchor point to the plot centre for a box of `width` x `height`.
    pub const fn center_offset(self, width: f64, height: f64) -> (f64, f64) {
        let half_w = width / 2.0;
        let half_h = height / 2.0;
        let x = match self {
            Self::TopLeft | Self::LeftMid | Self::BottomLeft => half_w,
            Self::TopMid | Self::MidMid | Self::BottomMid => 0.0,
            Self::TopRight | Self::RightMid | Self::BottomRight => -half_w,
        };
        let y = match self {
            Self::TopLeft | Self::TopMid | Self::TopRight => -half_h,
            Self::LeftMid | Self::MidMid | Self::RightMid => 0.0,
            Self::BottomLeft | Self::BottomMid | Self::BottomRight => half_h,
        };
        (x, y)
    }
}

/// One validated Schema 4 city.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CitySource {
    /// City identity; equals its folder name under `cities/`.
    pub name: String,
    /// City width in meters (separate axis from [`Self::height_meters`]).
    pub width_meters: u32,
    /// City height in meters (separate axis from [`Self::width_meters`]).
    pub height_meters: u32,
    /// Exact raster class of the width axis, one of [`SUPPORTED_RASTER_CLASSES_PX`].
    pub raster_width: u32,
    /// Exact raster class of the height axis, one of [`SUPPORTED_RASTER_CLASSES_PX`].
    pub raster_height: u32,
    /// Validated deposit layers (role and pinned native instance id), in declaration order.
    pub deposits: Vec<DepositLayer>,
    /// Optional mod-relative icon image path (`city.toml` `icon`).
    pub icon: Option<String>,
    /// Locale key resolving the city display name.
    pub name_key: String,
    /// Locale key resolving the city description.
    pub description_key: String,
    /// Optional `role → side px` data-raster table, already checked against the policy.
    pub rasters: BTreeMap<String, u32>,
    /// Raw per-kind deposit amounts computed from the present `masks/*.png` layers.
    ///
    /// Empty when the city ships no masks; a maskless city therefore shows no deposit amounts.
    pub deposit_amounts: CityDeposits,
    /// Validated dimension profile derived from the city extent.
    profile: CityDimensionProfile,
}

impl CitySource {
    /// Validated dimension profile for this city (the single owner of derived sizes).
    pub const fn profile(&self) -> CityDimensionProfile {
        self.profile
    }

    /// Data-raster policy table the city's authored rasters must match exactly.
    pub const fn raster_resolutions(&self) -> RasterResolutions {
        self.profile.raster_resolutions()
    }
}

/// One validated deposit layer: its role name and resolved native identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepositLayer {
    /// Stable dictionary role (for example `city.deposits.coal`).
    pub role: &'static str,
    /// Native deposit-map instance id (for example `0xD779C976` for coal).
    pub instance: u32,
}

/// Result of validating one declared region; one rejection never hides its siblings.
// `RegionSource` is deliberately returned by value from validation and shared by the loader,
// synthesis and offline verifier; boxing it would change that public API for no functional gain.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum RegionOutcome {
    /// The region passed every rule and is playable.
    Valid(RegionSource),
    /// The region failed with a named rule id and location.
    Rejected(RegionRejection),
}

/// Rejection of one region; the rest of the mod stays usable.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("region '{region}': {error}")]
pub struct RegionRejection {
    /// Region folder name the rejection belongs to.
    region: String,
    /// Named rule failure.
    error: Schema4Error,
}

impl RegionRejection {
    fn new(region: impl Into<String>, error: Schema4Error) -> Self {
        Self {
            region: region.into(),
            error,
        }
    }

    /// Region folder name the rejection belongs to.
    pub fn region(&self) -> &str {
        &self.region
    }

    /// Stable rule id that rejected the region.
    pub const fn rule(&self) -> RuleId {
        self.error.rule()
    }

    /// Location of the failure.
    pub fn location(&self) -> &str {
        self.error.location()
    }

    /// Human-readable detail.
    pub fn message(&self) -> &str {
        self.error.message()
    }
}

/// Validated Schema 4 `mod.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionModManifest {
    /// Always [`config::REGION_FORMAT_SCHEMA_VERSION`].
    pub schema_version: i64,
    /// Always [`config::REGION_FORMAT_CONTRACT`].
    pub contract: String,
    /// Declared region folder names in declaration order.
    pub regions: Vec<String>,
}

/// Result of loading a Schema 4 region mod: its manifest and one outcome per region in lexical order.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionMod {
    manifest: RegionModManifest,
    outcomes: Vec<RegionOutcome>,
}

impl RegionMod {
    /// Validated `mod.toml`.
    pub const fn manifest(&self) -> &RegionModManifest {
        &self.manifest
    }

    /// Per-region outcomes in lexical region-name order.
    pub fn outcomes(&self) -> &[RegionOutcome] {
        &self.outcomes
    }

    /// Valid regions in lexical region-name order.
    pub fn valid_regions(&self) -> impl Iterator<Item = &RegionSource> {
        self.outcomes.iter().filter_map(|outcome| match outcome {
            RegionOutcome::Valid(region) => Some(region),
            RegionOutcome::Rejected(_) => None,
        })
    }

    /// Rejected regions in lexical region-name order.
    pub fn rejections(&self) -> impl Iterator<Item = &RegionRejection> {
        self.outcomes.iter().filter_map(|outcome| match outcome {
            RegionOutcome::Rejected(rejection) => Some(rejection),
            RegionOutcome::Valid(_) => None,
        })
    }
}

/// Load and validate a Schema 4 region mod from its directory.
///
/// Mod-level failures (legacy schema-2/3 layout, invalid `mod.toml`, a forbidden container anywhere
/// in the mod) return [`Schema4Error`]. Region-level failures are returned as
/// [`RegionOutcome::Rejected`] entries so one invalid region does not hide the others.
///
/// # Errors
///
/// Returns [`Schema4Error`] naming the rule id and location when the mod cannot be read or its
/// manifest/layout is refused mod-wide. Legacy `region.toon` modules are rejected with
/// [`RuleId::LegacySchema`] and a migration message; no schema-2/3 fallback is attempted.
pub fn load_region_mod(mod_directory: &Path) -> Result<RegionMod, Schema4Error> {
    let metadata = assets::reject_reparse_or_symlink(mod_directory)
        .map_err(|error| Schema4Error::new(RuleId::UnsafePath, "mod", error.to_string()))?;
    if !metadata.is_dir() {
        return Err(Schema4Error::new(
            RuleId::InvalidManifest,
            "mod",
            format!("mod path is not a directory: {}", mod_directory.display()),
        ));
    }
    reject_legacy_layout(mod_directory)?;
    let manifest_text = read_strict_text(mod_directory, config::MOD_MANIFEST_FILE_NAME)?;
    let manifest = parse_and_validate_manifest(&manifest_text, config::MOD_MANIFEST_FILE_NAME)?;
    scan_disallowed_containers(mod_directory)?;
    let outcomes = discover_regions(mod_directory, &manifest)?;
    Ok(RegionMod { manifest, outcomes })
}
fn discover_regions(
    mod_directory: &Path,
    manifest: &RegionModManifest,
) -> Result<Vec<RegionOutcome>, Schema4Error> {
    let regions_dir = mod_directory.join(config::REGION_FORMAT_REGIONS_DIR_NAME);
    let mut discovered: BTreeMap<String, bool> = BTreeMap::new();
    if regions_dir.is_dir() {
        let entries = fs::read_dir(&regions_dir).map_err(|error| {
            Schema4Error::new(
                RuleId::Io,
                config::REGION_FORMAT_REGIONS_DIR_NAME,
                error.to_string(),
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                Schema4Error::new(
                    RuleId::Io,
                    config::REGION_FORMAT_REGIONS_DIR_NAME,
                    error.to_string(),
                )
            })?;
            let path = entry.path();
            let metadata = assets::reject_reparse_or_symlink(&path).map_err(|error| {
                Schema4Error::new(
                    RuleId::UnsafePath,
                    region_folder_label(&entry.file_name().to_string_lossy()),
                    error.to_string(),
                )
            })?;
            if !metadata.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let has_manifest = path.join(config::REGION_FORMAT_REGION_FILE_NAME).is_file();
            discovered.insert(name, has_manifest);
        }
    }
    let declared: BTreeSet<String> = manifest.regions.iter().cloned().collect();
    let mut names: BTreeSet<String> = declared.clone();
    names.extend(discovered.keys().cloned());
    let mut outcomes = Vec::with_capacity(names.len());
    for name in names {
        let location = region_file_label(&name);
        if !declared.contains(&name) {
            outcomes.push(RegionOutcome::Rejected(RegionRejection::new(
                name.clone(),
                Schema4Error::new(
                    RuleId::RegionLayout,
                    region_folder_label(&name),
                    "region folder exists under `regions/` but is not declared in mod.toml \
                     `[[regions]]`",
                ),
            )));
            continue;
        }
        match discovered.get(&name) {
            None => outcomes.push(RegionOutcome::Rejected(RegionRejection::new(
                name.clone(),
                Schema4Error::new(
                    RuleId::RegionLayout,
                    location,
                    "declared region is missing `regions/<name>/region.toml`",
                ),
            ))),
            Some(false) => outcomes.push(RegionOutcome::Rejected(RegionRejection::new(
                name.clone(),
                Schema4Error::new(
                    RuleId::RegionLayout,
                    location,
                    "region folder is missing `region.toml`",
                ),
            ))),
            Some(true) => match validate_region(mod_directory, &name) {
                Ok(region) => outcomes.push(RegionOutcome::Valid(region)),
                Err(error) => {
                    outcomes.push(RegionOutcome::Rejected(RegionRejection::new(name, error)))
                }
            },
        }
    }
    Ok(outcomes)
}
