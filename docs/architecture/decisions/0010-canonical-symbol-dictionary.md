# ADR-0010: Canonical Symbol Dictionary (HEX to Names)

- **Status:** Accepted — Product Owner decisions D2 (dotted `snake_case` naming) and D3 (fail-closed
  reserved namespaces) locked for Phase 1. The single-owner static
  dictionary is implemented in
  [`simoder-formats::symbol_dictionary`](../../../crates/simoder-formats/src/symbol_dictionary/mod.rs);
  Schema 4 delegates to it from
  [`schema4/dictionary.rs`](../../../crates/simoder-mods/src/schema4/dictionary.rs).
- **Date:** 2026-12-18.
- **Tracks:** (canonical symbol dictionary); legal/provenance rule from
  [ADR-0004](0004-regional-mods-format.md) and.

## Context

Mod manifests, declarative patches, Luau `api.props`, and QuickJS `simoder.props` previously
required every readable identity to be re-declared in each project's `mod.toml`
(`[symbols.resources]` / `[symbols.properties]`) or written as raw `TYPE:GROUP:INSTANCE` /
`0xXXXXXXXX` hexadecimal. Schema 4 owned a separate `ResourceRole` table with deposit instance
IDs, while PROP tests and documentation pinned verified building definitions and property hashes
that had no shared name owner. Authors had to copy hex identities between projects, and a typo
failed only as an unknown alias or malformed TGI.

Provenance and legal constraints are non-negotiable: SimCityPak's community SQLite database is
not bundled or imported (no upstream license/attribution file; semantics unverified against a
build), EA tables are not copied, and no hex identity may be invented or guessed. Every canonical
entry must come from an identity already verified and pinned in this repository.

## Decision

1. **Single source of truth.** `crates/simoder-formats/src/symbol_dictionary/` owns the static
   versioned dictionary (`SYMBOL_DICTIONARY_VERSION = 2`; the Schema 4 role table and
   `RESOURCE_DICTIONARY_VERSION` stay at 1): `SCHEMA4_ROLES`, `DEPOSIT_SYMBOLS`,
   `FILE_TYPE_SYMBOLS`, `RESOURCE_SYMBOLS`, and `PROPERTY_SYMBOLS` in `catalog.rs`; typed entries
   and `SymbolLookupError` in `types.rs`; reverse-lookup diagnostic formatters in `format.rs`; and
   lookup/reverse-lookup/reservation/iterator functions in `mod.rs`. `simoder-mods::schema4`
   delegates its existing public `RESOURCE_ROLES` / `RESOURCE_DICTIONARY_VERSION` / `resolve_role`
   surface to this module with zero duplicated hex tables, so Schema 4 manifests and tests remain
   unchanged.
2. **D2 — naming convention.** New canonical symbols use dotted `snake_case`
   (`building.water_tower`, `building.sanitizer`, `prop.upkeep_cost`, `prop.water.production`,
   `prop.water.min_output`, `deposit.coal`, `type.prop`, `type.egb_state`, `type.routes`, …).
   Existing Schema 4 role names (`terrain.height`, `terrain.water`, `terrain.pollution`,
   `city.deposits.coal`, `city.deposits.ore`, `city.deposits.oil`, `city.deposits.water`,
   `ui.thumb`, `ui.isometricMap`, `ui.loadingBackdrop`, `ui.browseSellSheet`) are preserved
   verbatim so no existing Schema 4 manifest or test breaks.
3. **D3 — fail-closed collisions.** Canonical namespaces are reserved: `building.`, `prop.`,
   `deposit.`, `terrain.`, `city.`, `ui.`, `type.`. A manifest `[symbols.resources]` or
   `[symbols.properties]` entry that matches a canonical symbol or starts with any reserved prefix
   fails closed with a typed `ModError::ManifestValidation` naming the symbol and dictionary
   version. Mod-local aliases without those prefixes (`sanitizer`, `water_tower`, `operatingCost`,
   `mymod.custom_tower`) remain valid.
4. **Legal provenance (ADR-0004).** Each table entry carries a `SymbolProvenance` that
   maps to repository paths/tests/docs where the identity is already pinned (`PropHostTests`,
   `Schema4Dictionary`, `Schema4Synthesis`, `T3RuntimeExtraction`, `RegionFormatReference`).
   SimCityPak data is never bundled or imported; unverified hex IDs, semantics, or property types
   are deliberately omitted rather than guessed.
5. **Resolution order and type safety.** Scripting resolves a resource by per-mod
   `[symbols.resources]` alias first, then the canonical dictionary, then raw `Tgi` parsing; a
   property resolves by per-mod `[symbols.properties]` alias first, then the canonical dictionary
   (carrying its declared `PropType` so read/write type validation applies automatically), then raw
   `0x...` hexadecimal. Declarative `[[patches]]` targets and `[[patches.properties]]` may name
   canonical symbols directly without duplicating `[symbols.*]`. Unknown symbolic lookups fail
   naming `SYMBOL_DICTIONARY_VERSION`.
6. **Observability enrichment.** `PropEntryInspection` carries optional `symbol: Option<String>`
   (projected into Luau/JS `inspect()` entries when known) and `BuildingInstanceSnapshot` carries
   optional `target_symbol: Option<String>` (projected as `targetSymbol` when known); unknown IDs
   omit the field instead of inventing a name.
7. **Mandatory name-first policy.** All future APIs, implementations, error messages, diagnostic
   formatters, and documentation that accept, emit, or display SimCity identities MUST accept the
   canonical symbol first as the documented primary interface. Raw hex (`TYPE:GROUP:INSTANCE`,
   `0xXXXXXXXX`) remains an explicit escape hatch or diagnostic fallback, never the primary
   authoring surface. Adding a canonical symbol requires a pinned repository provenance entry, the
   matching lookup/reverse-lookup test, and a `SYMBOL_DICTIONARY_VERSION` bump when the table
   changes. **Version 2** adds the verified T3 runtime-extraction symbols from the CapeTrinity
   neutral region-prop group (`prop.resource.cape_trinity.*`, the `prop.region_brush.*` fields,
   `prop.region.forest_map_min_max` and the descriptor height/sea-level/extent scalars). The
   Schema 4 role table is unchanged, so `RESOURCE_DICTIONARY_VERSION` stays 1 and existing role
   diagnostics and derived-cache keys do not change.

## Consequences

- Mods can address verified buildings, properties, deposits, and file types by canonical name with
  no `[symbols.*]` block; existing per-mod aliases and raw hex continue to work unchanged.
- Shadowing a canonical namespace fails at manifest load instead of silently redefining a
  host-owned name.
- `schema4/dictionary.rs` keeps its public API and error text ("resource dictionary v1") while its
  table is owned by `simoder-formats::symbol_dictionary`; Schema 4 manifests get no schema bump.
- The dictionary is intentionally smaller than community tables: an identity enters only with
  in-repository verified evidence and clear semantics/type, and unknown identities stay raw hex.
- Diagnostic helpers (`format_tgi_with_symbol`, `format_property_with_symbol`,
  `format_type_with_symbol`) append the canonical symbol when known and stay raw hex otherwise.

## Verification

- `crates/simoder-formats/tests/symbol_dictionary_tests.rs`: unique canonical names/IDs across all
  tables, dotted `snake_case` + reserved-prefix checks, reverse-lookup round-trips for every entry,
  `SymbolLookupError` naming `SYMBOL_DICTIONARY_VERSION`, formatter known/unknown outputs, and
  reserved-name decisions for mod-local aliases.
- `crates/simoder-mods/tests/symbol_dictionary_manifest.rs`: declarative canonical-symbol patch
  targets/properties without `[symbols.*]`, canonical type/identity mismatch rejection, and D3
  fail-closed rejection for canonical names and reserved prefixes.
- `crates/simoder-mods/tests/schema4_t3_symbols.rs`: the dictionary covers exactly the fourteen T3
  region-prop extraction TGIs, the cleared-array/brush/descriptor property symbols match extracted
  payloads (real-data gated), and the EGB type symbol is present while the state-template TGIs
  remain documented raw-hex gap entries.
- `crates/simoder-d3d9/src/base_bridge/symbol_dictionary_tests.rs`: Luau `api.props` and QuickJS
  `simoder.props` read/write/inspect/instances parity using canonical names with an empty manifest
  symbol catalog, automatic `PropType` validation, `symbol` / `targetSymbol` projection, and D3
  fail-closed manifest rejection.
- Schema 4 surface parity and existing Schema 4 tests confirm the delegated dictionary keeps
  `RESOURCE_DICTIONARY_VERSION = 1`, all 11 roles, and the original error messages.
