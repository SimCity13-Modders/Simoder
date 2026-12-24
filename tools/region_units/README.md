# Runtime Caspiar unit-template extraction

The region synthesizer uses twelve shipped Caspiar EGB unit records as structural templates for
Great-Works units, cluster/pair markers, region auxiliaries and the regional link family. Simoder
does **not** ship those EA bytes. They are extracted at runtime from the player's installed
`SimCityData` package; only the template requirements (family ids, variants, source state
instances, unit slots) and verification digests are committed.

The former tracked `region_units.bin` asset, its `RGN1` block format and the
`REGION_UNIT_TEMPLATES_ASSET` / `REGION_UNIT_TEMPLATES_SHA256` constants were removed under the
Product Owner's no-EA-distribution decision. This directory now holds an independent verification
tool instead of a generator.

## Runtime implementation

| Piece | Location |
| --- | --- |
| Shared SimCityData index/resource reader (`GameDataProvider`) | `crates/simoder-formats/src/game_data.rs` |
| Region extraction, directory configuration, Caspiar TGI selection | `crates/simoder-mods/src/schema4/synthesis/game_data.rs` |
| Lazy process-wide template cache and `template()` lookup | `crates/simoder-mods/src/schema4/synthesis/units.rs` |
| Runtime configuration with `<game_root>/SimCityData` | `crates/simoder-d3d9/src/win32_loader.rs` (beside the UI game-asset configuration) |
| Offline/test override | `SIMODER_SIMCITY_DATA_DIR` environment variable or `configure_game_data_dir` |

`GameDataProvider::open_data_dir` indexes every `*.package` under `SimCityData` recursively (depth 4,
skipping symlinks and `mods` / `simoder` / `simcityuserdata` / `saves` / `backup` / `backups` / `cache`
directories), ranked EP1 > DLC >
graphics > game > other, and serves exact-TGI, `(type, instance)` and `instance` lookups through
bounded file-backed reads with RefPack decompression. No disk writes and no retained file mappings.
The region extractor looks up the three Caspiar TGIs through the provider, inflates each
gzip-compressed EGB state, decodes its header/map prefix with
`decode_state_prefix`, parses the leading unit table with `UnitTable::parse_prefix` and copies
the required record after verifying its unit id. Extracted records stay in process memory; nothing
is written to disk.

### Source states and TGIs

All three states live in `SimCityDataEP1.package` under type `08068AED` and Caspiar catalog group
`C240A090`. Other EP1 region groups reuse the same state instance ids with different world data, so
matching is by type + group + instance:

| Logical source | TGI | Raw EGB bytes | SHA-256 |
| --- | --- | --- | --- |
| `region` | `08068AED:C240A090:7439CB9C` | 2,500,336 | `78fb1df2b19cd2102d34579ea7409edbf928aee7c39de2cfb49e6ddd7e85daf1` |
| `city_87` | `08068AED:C240A090:031BDB87` | 2,384,524 | `48f6f0f6d126b27cbe786994e90c3dc120369a074e84e9aed78a6698cde4c56b` |
| `city_89` | `08068AED:C240A090:031BDB89` | 2,385,292 | `25276f5f2aed0dffe2571d8bba375d3e06c07e983347e0a1441333fed93b4650` |

`tools/region_units/verify_runtime_extraction.py` re-derives the state sizes and hashes from the
installed EP1 package (it prints only resource ids, slots, sizes and SHA-256 digests, and writes no
files).

### Required template records

| # | Family | Variant | Source | Slot | Raw bytes | Purpose |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | `0x0EAA3965` | 0 | `region` | 8 | 550 | Great Works site unit |
| 2 | `0xDA9FC2BA` | 0 | `region` | 154 | 1,070 | Great Works aux unit (two per Great Work) |
| 3 | `0xCF251A6B` | 0 | `region` | 2 | 374 | Region cluster marker, component without a Great Work |
| 4 | `0xCF251A6B` | 1 | `region` | 3 | 374 | Cluster marker variant 1 |
| 5 | `0xD804F93F` | 0 | `region` | 4 | 382 | Cluster marker, component holding Great Work 0 |
| 6 | `0xD804F93F` | 1 | `region` | 5 | 382 | Cluster marker variant 1 |
| 7 | `0xDD4FA6FA` | 0 | `region` | 6 | 382 | Cluster marker, component holding another Great Work |
| 8 | `0xDD4FA6FA` | 1 | `region` | 7 | 382 | Cluster marker variant 1 |
| 9 | `0x98222E3C` | 0 | `region` | 52 | 4,862 | Tier R2 in-cluster pair marker |
| 10 | `0x32324E80` | 0 | `city_87` | 8 | 198 | City-side Great Works proxy |
| 11 | `0x8C214A11` | 0 | `city_89` | 36 | 1,090 | City-side Great Works link |
| 12 | `0x4109A3C8` | 0 | `city_87` | 31 | 7,670 | Trade-link family template (`0x4109A3C8..CD`) |

Synthesis clones each template and deterministically patches the site bin (`0x29BFE583`),
transforms/positions, uids and connection slots (see `units.rs` and `unit_tables.rs`); layout and
semantics are verified by `verify_runtime_extraction.py` against the installed game data.

The table is committed as `TEMPLATE_RECORDS` in `game_data.rs`; the raw record byte lengths and
SHA-256 digests are verification pins in `verify_runtime_extraction.py` (digests only, never
record bytes). The tool checks each extracted record against them, and the real-data Rust test
in `schema4_egb_pathset.rs` re-encodes each extracted record with its source slot and checks the
same raw-record SHA-256 pins.

## Shared extraction module and follow-up consolidation

Existing SimCityData readers before the shared provider: `GameUiAssetProvider` in
`simoder-d3d9/src/app_windows/game_assets/mod.rs` (full index, ranking, file-backed read; CSS/fonts/
layouts/JS consumers) and `locate_debug_tool_base_package` in `simoder-d3d9/src/win32_ui_sync.rs`
(manual `*.package` scan + `Package::open`); other `Package::open`/`MemoryPackage` uses
(package metadata policy in `simoder-mods/src/overlay.rs`, debug-tool overlay in
`simoder-mods/src/native_host/tool_registry.rs`, explicit package paths in
`region_declaration_loader.rs`, in-memory resource bridge overlays) are not directory extractors.

The shared `simoder_formats::game_data::GameDataProvider` was introduced in the lowest crate that owns DBPF;
`simoder-mods` consumes it first (the region template extractor), while `simoder-d3d9` only records the
configured game-data path at startup. `GameUiAssetProvider` was intentionally not moved or modified (no crate-boundary
change without an ADR); its follow-up migration should delegate index/rank/read to
`GameDataProvider` while keeping UI-specific CSS/font/layout caches and warmup in d3d9.
The same follow-up should move `locate_debug_tool_base_package` onto the provider (or a shared
base-package locator), wire control-map/region loaders that read `SimCityData` to the same provider,
and decide whether the process-wide configured provider lives in `simoder-formats` or is injected by
the host. UI bulk iteration/size APIs can be added when that migration happens; they are not
needed by the region extractor today.

## Failure and fallback behaviour

- If no `SimCityData` directory is configured, the directory does not exist, contains no
  `*.package` files, or lacks one of the three Caspiar TGIs, template loading fails closed with
  `UnitError::GameDataUnavailable` naming the missing TGI(s) and the configuration knob.
- Corrupt/unreadable packages or invalid EGB/unit-table data fail with
  `UnitError::GameData` (or `GameDataUnavailable` when no package can be opened).
- The shared provider preflights each DBPF/DBBF header before opening it (index count at most
  `MAX_PACKAGE_INDEX_ENTRIES = 262_144`, index range inside the file), checks every indexed
  entry's `offset + stored_len` against the file length, and caps stored and declared decompressed
  resources at `64 MiB` before allocating; a corrupt header/index makes that package unreadable
  (`NoReadablePackages` when none opens), while a resource read violation returns `ReadFailed` /
  `UnitError::GameData`.
- Regions without authored roads do not request templates, so they still synthesize without game
  data. Synthesizing roads/Great Works without installed game data is an error, never a silent
  placeholder.
- Extraction is lazy and cached per effective `SimCityData` path. Changing the configured directory
  invalidates the cache; failures are not cached.

## Verification

The repository's Python verification tool independently parses the DBPF package, inflates the three
EGB states, parses their unit tables and checks all twelve records against the pins above. It only
prints TGI/state/slot/size/SHA-256 data and never writes files:

```powershell
python tools/region_units/verify_runtime_extraction.py
# or: python tools/region_units/verify_runtime_extraction.py --package-dir C:\Games\SimCity\SimCityData
```

Rust tests:

- `crates/simoder-formats/tests/game_data.rs` covers the shared provider (ranking, exact vs
  type/instance lookup, scan policy, open/read errors, file-backed read after package removal).
- `crates/simoder-mods/tests/schema4_egb_state.rs` pins the full synthesized EGB state hashes when
  real installed/fixture game data is available; the pins reproduce byte-for-byte through runtime
  extraction (no embedded asset).
- `crates/simoder-mods/tests/schema4_egb_pathset.rs` verifies the twelve extracted templates, their
  encode/parse round-trips and (with real game data) the raw-record SHA-256 pins.
- `crates/simoder-mods/tests/schema4_game_data.rs` verifies extraction ordering, missing/corrupt
  game-data errors and cache invalidation.
- `crates/simoder-mods/tests/common/game_data.rs` configures real game data when present (the
  `SIMODER_SIMCITY_DATA_DIR` environment variable or the installed `C:\Games\SimCity\SimCityData`
  directory) and otherwise synthesizes a tiny DBPF package with authored, non-EA template records at
  the same TGIs/slots, plus the synthetic state-tail and region-property sources used by the
  shipped-shape state writers. No tracked EA state, property or unit-template bytes are required;
  the former `state_donor.bin`/`region_props_donor.bin` assets are gone. Force the clean-checkout path
  on a machine with the game installed:

```powershell
$env:SIMODER_TEST_FORCE_SYNTHETIC = "1"
cargo test -p simoder-mods --offline
```

## Licence and distribution disposition

No EA unit bytes are committed in this directory or in `crates/simoder-mods` for these templates.
At runtime the records are read from the user's own game installation and kept in memory, mirroring
the UI game-asset provider; they are not redistributed. `THIRD_PARTY_NOTICES.md` documents the
EA-game-data exclusion. The shipped-shape state blocks (city unit-table base records and the
city/region zones stock tails) and the neutral region properties are likewise extracted at runtime
from installed game data (EP1 `08068AED` states and `SimCity_RegionTerrain0` `00B1B104` properties)
and kept in memory; no donor assets are tracked.
