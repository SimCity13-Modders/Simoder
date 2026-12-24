# ADR-0005: Regional mods — runtime framework

- **Status:** Proposed, not implemented. No region synthesizer, validator, deposit-view, ownership allocator or save-compat flow described here exists in the tree; the cited existing mechanisms are named with their paths, the proposed ones are labelled.
- **Status update (2026-12-15):** Partially implemented — validator + loader/CLI/host-side MCP surfaces, allocation, synthesis/cache/loader bridge, T9 hot-reload guard and T8 pins landed; region reload, save-compat flow, T7 failure surfacing landed in `Simoder-Base` (`f5e3546`/`5d3c4de`), T12/T13 and live verification remain open. See [Implementation status (2026-12-15)](#implementation-status-2026-12-15).
- **Layer-variant default (2026-12-15):** the maintainer accepted default-by-side resolution — `quality` at 2048/4096 m, `balanced` at 8192/16384 m, `minimal` at 32768 m — with explicit per-city `layerVariant` still winning; the pure resolver and activation/budget wiring are documented in [region-engine](../region-engine.md). No region format or variant-content change.
- **Date:** 2026-12-12
- **Tracks:** the 0.4 gate, the ghost blocker, region reload, load diagnostics and the region format/framework workstreams. Requirements: maintainer decision 12.12.2026, items 1–5, 10, 13–20, 22, 23, 25.

## Context

The runtime half of a regional mod already has verified ground to build on:

- `region.toon` is read **once at loader startup** by `region_engine::region_declaration_loader`; declarations are never re-staged into a reload, and reloading the mod that supplied the startup declaration prunes its profiles, after which the game refuses the next city load with no `region-profile:` line (measured, [region-engine](../region-engine.md#hot-reload-publication));
- `RegionEnvironmentRegistry` keys one `CityDimensionProfile` per city `environment`, owner-scoped; two packages baking the same environment cannot both be active;
- slots live in `simoder/region_slots.toon` and are loader-owned; retail region-list and city-box ranges are reserved;
- mod lifecycle states, `Failed`, diagnostics and `Changed→OFF→ON` are defined in [mod-lifecycle](../../mod-lifecycle.md); Luau, TS (compiled to `mods/cache/typescript`) and JS (QuickJS) are first-class mod languages;
- deposit data is per-city state maps with `0..=65534` values; the retail claim-city card exposes only derived 0–5 rating scores per city;
- failures surface as generic engine errors today, and the Mods list has a failure state that region validation does not use.

## Decision

### 1. Mod kinds and trust

A region mod may be Native, Luau, TS or JS (item 14), and a purely declarative region mod is an ordinary mod. Native code keeps the existing DLL trust flow; declarative, Luau, TS and JS mods get no extra trust (item 22). A native part is an optional accelerator and must never be required for a region to load or validate.

### 2. Simoder owns globally unique declarations

The region mod declares names and geometry only (ADR-0004). Simoder allocates, at load, the region-list slot, per-city environment group, per-city uid/box slot, region/template identity and any other global registration, deterministically from activation order then manifest id. **First-wins with an explicit, user-visible report**: the losing mod enters `Failed` in the Mods list with a reason naming the winner and both resolutions (disable one / rename), one `Warning` names the same facts, and the region is refused. No silent remap, no retail override (item 2, item 5; replaces the earlier `preferredSlot` and `city.environment` behaviour).

### 3. Activation and hot-reload matrix

| Surface | Reload class |
| --- | --- |
| Region/city names, descriptions, locale text, UI icons and images | Hot-reloadable through the existing asset/UI path |
| Luau / TS / JS region logic, diagnostics, overlay panels | Hot-reloadable through the existing script reload path |
| Deposit totals and creation-view amounts (recomputed from masks) | Hot-reloadable view refresh; masks themselves are not |
| Region terrain SVT, F0/ED pyramids, city EGB, routes, city boxes | Requires region/city reload |
| Synthesized DBPF mount and its derived cache | Requires region/city reload |
| Region declaration (`region.toon` today, region manifest in schema 4), dimension profiles, slot map, baked environments | Requires game restart; measured unsafe to reload |
| Anything that changes save-relevant content identity | Requires migration before load; never hot |

This table is normative and ships in the authoring guide; "hot reload as complete as possible" (item 10) means everything in the top three rows must work, and the bottom three rows must be documented as restart/reload-only rather than attempted.

### 4. Deposit visibility and runtime data path

The authored deposit masks are the authority. The validator/compiler computes per-city totals and coverage from them and puts the amounts in the region catalog data that the creation view reads, so the "Claim city" panel shows actual amounts (item 13), with the existing retail rating semantics kept alongside. Simoder may add its own overlay surfacing the raw totals when the retail card schema cannot carry them. Runtime extraction and consumption are unchanged vanilla behaviour: a city extracts and consumes the whole deposit as today (item 11); the framework adds no simulation rule.

### 5. Validation and error surfacing

One validator (ADR-0004) is also the load-time gate. Failure classes:

1. **Invalid mod/region** — log names file, field and rule id; the Mods list shows the mod `Failed` with the reason; loading that region is refused with an explicit player message; the game is not blocked and other regions stay playable (item 16).
2. **Valid mod, engine load failure** — the load result carries a specific code/stage/object/reason, not the generic `SC_CITY_LOAD_FAILED_ERROR 102`.
3. **Conflict** — the §2 report.

No partial activation: a region either fully validates and mounts or is refused.

### 6. Save compatibility

A save records the region name, per-city name/environment/side and the content version. On load, a mismatch produces a player-visible message with the concrete reason and an explicit decision (cancel, or back up the save and load), never a silent fallback to vanilla dimensions (item 15). Migration is offered when the change is derivable (e.g. locale/label change); otherwise the load is refused naming the version pair. A missing region dependency blocks that save with a named reason, not a generic failure.

### 7. Validator surfaces

The validator is a CLI and an MCP tool over the same rule crate and rule ids: `simoder validate <mod>` (human output, `--json`, exit code 0 valid / 2 invalid) and an MCP `region_validate` operation returning the same findings. The loader, examples CI and authoring all call it; no rule may exist only in the loader, the CLI or the docs (item 17).

### 8. OpenSCP import/export contract

OpenSCP may **import** schema-4 folders and **export** editable sources from an existing region (item 20, recommended not required): the mapping uses the shared resource dictionary, the receipt records region/city identities, and the export never writes a `.package`. Simoder neither requires OpenSCP nor grows a second authoring implementation; conversion is one-way with a receipt and is the migration path for the current schema-2 carriers.

### 9. Examples, CLI and tooling

Examples live in the existing examples repository: SuperFlat 8k, a generated Grayscale Poznan region, a single-city 8k region, a 3-city same-size region and a 4-city mixed region (`2 × 2k + 3 × 4k`) (item 19). All are authored, validated and cached **without OpenSCP**; the CLI scaffolds, validates, builds the cache and prints the derived config.

### 10. Definition of done

Runtime acceptance for a region v1: the whole 8k city is covered (Water view shows water across the city, not only the vanilla quarter where the ghost is), the ghost roadbed is gone, deposits appear in the creation view with amounts, icon and description render, save/load round-trips, and `2/4/8/32 km` show no regressions. Validation refusals, conflict reports and hot-reload limits are demonstrated; the validator agrees with the loader on every rule.

## Alternatives and consequences

| Alternative | Assessment |
| --- | --- |
| Keep author-declared slot/environment | Rejected by item 5; current collisions are silent |
| Resolve conflicts by user choice at load | More UI, still leaves a losing region unexplained; first-wins plus report is deterministic and testable |
| Re-stage region declarations on reload | Rejected: measured to prune the active profile and refuse the next city load; region reload is the workstream that must make it fail closed |
| Validator only in OpenSCP | Rejected by item 17: authors without OpenSCP need the single rule source |
| Ship the region as native-only | Rejected by item 14 and item 22; declarative/Luau/TS/JS mods must be enough |

Consequences: the framework is startup-bound for region structure this release (restart documented, safety in 0.5.0); regional errors become user-visible states that the Mods list and load refusal must render; the deposit view and mixed-size icon geometry need a UI pass; multiplayer is explicitly out of scope — private-server support is a separate future integration, not 0.4 (item 3); and the `4/8/32 km` runtime acceptance conflicts with the current 0.5.0 scope of the 4/8/32 km runtime workstream, which the maintainer must re-milestone or narrow (see the working backlog in ignored investigation evidence).

## Tracking

Implementation tasks: format-side workspaces, runtime synthesis/validator/surfacing/mixed-size/hot-reload, examples/docs, OpenSCP import/export and Wiki. Dependencies include the no-`.package` carrier rule, the ghost blocker, engine load diagnostics, reload safety, and the declarations/unpacked-assets/SuperFlat workstreams.

## Implementation status (2026-12-15)

This section supersedes the decision wording above where the shipped implementation renamed or
scoped a deliverable; the historical decision text is preserved. Format contract and rule tables:
[ADR-0004](0004-regional-mods-format.md), [region mods format](../../formats/region-mods.md);
authoring workflow: [region authoring guide](../../guides/region-authoring.md); engine:
[region engine](../region-engine.md).

| Framework decision | Status (2026-12-15) | Evidence |
| --- | --- | --- |
| §1 Mod kinds / no opaque `.package` carrier | **Implemented**: Schema 4 source tree + `disallowed-container`; legacy schema-2/3 still on the legacy path; migration via DevTools `simoder-convert migrate` | `schema4/validate.rs`, `schema4/routing.rs`, migration tests in `Simoder-DevTools` |
| §2 Simoder-owned unique declarations (slots/env/uid/boxes) | **Implemented**: first-wins allocation, typed conflicts, sidecars `region_slots.toon` + `allocation-state.toon` (schema `simoder.schema4.allocation-state.v1`) | `schema4/allocation/`, `allocation_store.rs`, `schema4_mount`/`schema4_rule_matrix` tests |
| §3 Activation and hot-reload matrix | **Partially implemented**: T9 fails closed — reloading a region-declaring mod (legacy `region.toon` or schema-4 `mod.toml`) is refused with `REGION_HOT_RELOAD_REFUSED` before staging, keeping the live generation/profile; non-region hot classes reload; region reload not implemented; matrix ships in the [authoring guide](../../guides/region-authoring.md#hot-reload-matrix-t9) | `base_bridge/region_reload.rs`, `base_bridge/reload.rs`, `tests/region_reload_guard.rs`, `docs/guides/region-authoring.md` |
| §4 Deposit visibility / runtime data path | **Implemented (authoring side)**: deposit masks validated, claim amounts + rating input computed; runtime extraction/consumption stays vanilla; retail `0..=5` rating formula not reverse-engineered | `schema4/deposits.rs`, `schema4_deposits` tests |
| §5 Validation and error surfacing | **Partially implemented**: single validator + all surfaces below + loader log lines (`schema4-mod-failed`, `schema4-region-failed`, `region-framework`, `REGION_HOT_RELOAD_REFUSED`); **T7** Mods-list failure surfacing **implemented** (`Simoder-Base` `f5e3546`/`5d3c4de`: `FAILED` badge + `[rule] region '…': reason` on the Installed Mods card, `regionFailures` fallback card, `base_tests` regression). **Stale-package warning:** loader emits a read-only `Warning` for non-stock `000_*.package` in `SimCityData` (names the file, "not the game's region list" pointer; never deletes/moves — see [region engine](../region-engine.md#the-slot-sidecar-is-not-the-games-region-list)) | `schema4/validate.rs`, `region_declaration_loader.rs`, `region_engine/stale_static_packages.rs`, `docs/architecture/region-engine.md` |
| §6 Save compatibility | **Not implemented**: allocated ids persist in sidecars (stable while mod id/region/city names + sidecars stay); old legacy-env saves do not load as the same city; no save migration/silent reinterpretation | `schema4/allocation_store.rs`, guide "Save compatibility" |
| §7 Validator surfaces | **Implemented (all three)**: single rule source `simoder-mods::schema4::load_region_mod`; loader (`prepare_schema4_mods`); CLI `simoder-convert inspect --mods <dir> [--json]` (`simoder.convert.schema4-inspect.v1`, exit 0 valid / 1 findings / 2 usage); host-side MCP `simoder-authoring-mcp` `region_validate` (stdio JSON-RPC 2.0; same report + top-level `valid`; read-only, no game session). Parity tests: `schema4_surface_parity`, `inspect_schema4_parity`, `mcp_protocol`; rule matrix 19/19. Note: the decision text's `simoder validate`/host-MCP placement is superseded by the CLI and host-side crate names above | [validator surfaces](../../formats/region-mods.md#validator-surfaces-single-rule-source), `Simoder-DevTools/crates/simoder-authoring-mcp` |
| §8 OpenSCP import/export contract | **Pending**: T12; OpenSCP still authors the donor assets; schema-4 examples are authored without OpenSCP (T10) | ADR-0004 tracking, `Simoder-Mod-Examples` |
| §9 Examples, CLI and tooling | **Partially implemented**: 7 Schema 4 examples (T10) + deterministic generator + validator script in `Simoder-Mod-Examples`; CLI inspect/migrate; host-side MCP `region_validate`; 8 km single-city mountable shape, multi-city validation-only; generated-relief example uses an analytic DEM (Grayscale Poznan DEM absent from ignored investigation evidence) | `Simoder-Mod-Examples/README.md`, `scripts/validate_schema4_examples.py`, `docs/package-conversion.md` |
| §10 Definition of done | **Partially**: format/validator/allocation/synthesis/cache/loader/T9 guard/T8 pins tested offline; live DoD rows (in-game matrix, 2×2k+3×4k load + save/load round-trip, ghost; claim-map/region-view icon evidence) pending — in-game MCP was offline in this session; launcher region-map city-icon scaling is live-verified on the 8k `superflat` resume map (2026-12-20) | ignored investigation evidence notes, T10 README status table |

**Open list (2026-12-15):** region reload + toggle path; multi-city synthesis (T8 pins
landed — synthesis blocked on non-8 km state/downsample/env-uid-position/group-mapping); ED lane
derivation; derived control/normal; `terrain.water`/`terrain.pollution` readers; routes/portals/units
authoring; T12/T13; declaration binary parity; region-map in-game region-view icon geometry /
mixed-size containment (launcher marker scaling is implemented; verification/refinement open);
legacy schema-2/3 carrier removal; live game verification.

## Cross-repository tracking

The format/framework work is split across repositories; each owns one responsibility so no logic is duplicated:

| Repository | Task |
| --- | --- |
| `Simoder` | runtime, validator, synthesis, mixed-size/hot-reload/errors |
| `Simoder-SDK` | canonical schema-4 declarations, resource dictionary, validator rule index, ModSettings API |
| `Simoder-Base` | Luau services: regions facade, hot-reload events, deposit/claim data, settings manager |
| `Simoder-DevTools-Authoring` | authoring CLI without OpenSCP (scaffold/validate/build/install/migrate) |
| `Simoder-Mod-Examples` | the five schema-4 examples plus the multi-region pack |
| `Simoder-DevTools-MCP` | `region_validate` plus region/city metadata and per-mod settings operations, consuming the host contract only |
| `Simoder-Engineering` | provider-neutral docs, repository boundaries, roadmap stream and agent config publication |
| `Simoder-OpenSCP` | schema-4 import/export and carrier migration (mirror of the format contract) |

Ordering: Simoder format tasks define the contract; SDK/Base/Authoring follow; MCP consumes the finished contract; Engineering publishes the decisions; OpenSCP imports/exports after the format is stable.
