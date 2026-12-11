# Region Engine (`simoder-d3d9::region_engine`)

Runtime mechanism for non-standard city dimensions (`4096 m` … `32 768 m`) isolated per active
city `environment`, while ordinary `2048 m` cities keep the unmodified retail fast path in the
same game session.

`Simoder` owns only the execution mechanism and the ownership/capacity isolation of the native
state it patches. No map layout, height pyramid, or terrain generator is defined here; those are
mod concerns (`Simoder-OpenSCP`, `Simoder-Mod-Examples`).

## Environment profiles

`RegionEnvironmentRegistry` maps `environment_id -> CityDimensionProfile`
(`side_meters`, `eco_side`, `f0_side`, `physics_face`, `control_rt_side`).

- `CityDimensionProfile::new` and `Deserialize` share one validator, so power-of-two bounds and
  the `UpdatePhysicsMap` divisibility rules (`physics_face % eco_side == 0`,
  `control_rt_side % physics_face == 0`) cannot be bypassed.
- Registration is owner-scoped: an `environment_id` belongs to exactly one owner, the per-owner
  set is capped by `MAX_PROFILES_PER_OWNER`, the registry by `MAX_TOTAL_PROFILES`.
- Every mutation re-derives the lock-free `ActiveRegionScalars` and `custom_active` flag from the
  stored state (`refresh_active`), so the x86 fast-path flag can never disagree with the active
  profile after a replace, prune, or unregister.
- Every custom-dimension decision goes through one predicate,
  `RegionEnvironmentRegistry::is_city_custom_active`: a non-vanilla profile is active **and** its
  `environment_id` equals the EGB environment of the most recently initialized `cEcoGame`
  instance (`ActiveRegionScalars::city_environment`, published through the
  `cEcoGame::InitGame` instance gate). The region map view therefore keeps the retail terrain
  constants; see [Two-level custom-dimension gate](#two-level-custom-dimension-gate).
- `replace_owner_profiles(owner, entries)` validates the whole post-replacement set under one
  lock before mutating, prunes the profiles a new generation no longer registers, collapses
  duplicate `environment_id` entries to the last value, and restores vanilla scalars when the
  active profile is pruned.

### Where `environment_id` comes from

`environment_id` is a city's `environment` group — a **32-bit value that already exists in install data**,
not an argument the engine hands to a constructor. Verified sources:

| Source | Evidence |
| --- | --- |
| city save header | `Simoder-OpenSCP/sc-save/src/lib.rs:129-140` (`Header::environment`, `u32`) |
| region state resource | `sc-properties/src/region_state.rs:184-192` (`RegionState::environment`, keyed by its TGI group) |
| editor region catalog | `sc-properties/src/region_bootstrap.rs:102` (`catalog(ep1)`) |

`region_bootstrap::catalog` against a retail `SimCityDataEP1.package` enumerates **15 regions**, each with
its group and site list; `0xB12DE348` matches the value asserted by `region_bootstrap.rs:300`, so the
catalog reads the same identity the rest of the ecosystem uses. A region's site `0` satisfies
`state.environment == group`, while the other sites carry their own city groups — so a declaration's
per-city `environment` compares against the **city** group, never the region group.

Registry keys stay `u64` so the scripted ABI does not change, but the domain is 32-bit: a declaration
cannot legally name an environment outside the game's group space.

`Simoder` learns the active region as the game's `RegionID` **string** (`win32_ui_sync.rs`, fed by
`Simoder-Base/ui/src/applicator/anchors/region-view.ts:87` for the per-region mod context), while
every installed-data source above is keyed by environment group. `RegionState` carries no id or name
of its own, so that mapping is not derived from the resource. The on-disk city saves close the join
for installations that have them: the runtime's native observation of the entered city picks the
city's saves, falling back to the region's, and adopts their environment when the readable saves
agree (see [City saves](#city-saves)). A mod can still drive `activateRegionEnvironment` directly.

### Resolving a city's environment

The loader does not receive the environment group as an argument; it resolves it from installed data in
`simoder-formats`:

1. `region_environment::resolve_city_environment(package, template, site)` looks the template up by the
   display name its metadata declares, selects the site row, and reads that site's state resource.
2. `region_state::environment_from_state_bytes` reads a single state blob through the shared framing and
   returns its big-endian `environment` word.
3. `region_engine::activation::adopt_city_environment` then activates the registered profile, or clears
   the selection when nobody registered that environment.

The third step is the fail-closed one: `activate_environment` alone leaves the previous city's dimensions
in place when the requested environment has no profile, which would silently apply another city's
configuration. Adopting an undeclared environment therefore clears, and reports
`EnvironmentAdoption::VanillaUnregistered` so the caller can log it.

A site id is **not** a city identity — `1026` exists in every template as a slot index — so the pair
(template name, site id) is the key. The template name reaches the loader through
`UiSyncReply::active_region_template`, filled by `Simoder-Base` from `GetRegionDetails`
(`template.name`). The city slot comes from the runtime's native observation (see
[City saves](#city-saves)); the UI-side `UiSyncReply::active_city_uid` is only its fallback, because
the region panel that maps a box to its `uid` is gone once a city is loading.

#### State framing (verified against 24 retail saves)

Both the region package's site state and a city save share one framing, big-endian throughout:

| Offset | Field |
| --- | --- |
| `0` | state version: `17`, `18` or `20` |
| `4` | game id (`0x622B9CD7` in every observed save) |
| `8` | scripts version: `0x1123389E` on version 20, `0x0F5716BC` on version 17 |
| `12` | addon count `N` (`0`, `17`, `18` observed) |
| `16` | `N` addon records, 8 bytes each |
| `16 + 8·N` | **environment group** |
| `environment + 4` | skill count (`1` in every observed save) |
| `environment + 8`, `+ 12` | the single skill record `0xFD8D1022`, `0x0F5716BC` |
| `environment + 16` | saved tick counter |

The addon count, not the version, decides where the environment sits; treating offset 12 as the version
is what makes version-17 saves look like they use a different layout. The skill record is the frame's
anchor: a blob whose skills do not decode as `0xFD8D1022` / `0x0F5716BC` is not a state blob and is
rejected rather than read at a guessed offset. `region_state` owns this framing once; `region_city_state`
reuses it for saves and adds no second copy.

#### City saves

A city's environment is also readable offline from its saved state, which is what makes automatic
adoption possible without asking the UI for it:

```
<Documents>\SimCity\Games\<accountHash>\<regionId>\<cityUid>\state_file_<ticks>_<epochMs>.egb
```

`region_engine::save_root::simcity_save_root` resolves `<Documents>` through `FOLDERID_Documents`
(OneDrive redirection and localized folder names included) and discovers the 16-hex
`<accountHash>` directory instead of hardcoding it; several account directories make the choice
ambiguous, so adoption is skipped rather than reading another account's saves.

`region_city_state::environment_from_city_state` parses the decompressed bytes of that file.
`<regionId>` is the game region id and `<cityUid>` is the slot index described above; the number in the
file name is a tick counter, not an environment.

The loader learns the identity of the city being entered from the runtime's own observation, not from
the UI report. While a city is finalized, `Simoder-Base` probes the game's `ActiveCityUID` and
`RegionID` through `RequestGameData` (`Simoder-Base/ui/src/applicator/phase-observer.ts`) and sends
the pair as `UiSyncReply::city_readiness_v1`; `win32_ui_sync` already receives that packet for the
`engine.city.ready` event. The same packet also chooses the save scope, so a real UI flow that
loses the region panel still adopts the entered city's environment (`MiamiCenter/Simoder#52`, verified
2026-12-10 on retail `10.3.6.0`: the observation named region `8` / city `1027` while the UI-side
region context was `null`).

`save_environments::adoption_scope` applies one fixed order:

1. the observed city — `city_readiness_v1` gives both ids, and a zero id cannot name a save
   directory, so the pair is used only when it is complete;
2. the UI-reported city slot (`UiSyncReply::active_city_uid`), `Simoder-Base`'s
   `gSessionManager.mRegionTarget` / `.mBoxTarget` resolved against `GetRegionDetails`;
3. the region-wide scan when only a region is known;
4. nothing, which adopts nothing and leaves the active environment untouched.

`win32_ui_sync` runs the scan only when that scope changes, never per UI tick. The scope selects one of
the two scans:

- `save_environments::scan_city_environments(save_root, region_id, city_uid)` reads only that city's
  saves. One city may have several saves; they must agree, and disagreement is `Ambiguous`.
- `save_environments::scan_region_environments(save_root, region_id)` is the last resort when no city
  is known. It reads every city directory of the region, so a multi-city region whose saved
  environments differ is `Ambiguous` — precisely the case the city scope resolves.

Both scans report `None` when nothing is readable, `Single(environment)` when the readable saves agree,
and `Ambiguous` when they disagree. Only `Single` calls `adopt_city_environment`, and that adoption
logs one `Info` line naming the environment and the city; absence, ambiguity, and per-save failures
log one `Debug` line with the concrete reason and leave the registry untouched. The scans read at most
64 saves, at most 8 KiB decompressed per save, reject compressed saves above 64 MiB, and never follow
a symbolic link or reparse point out of the save root.


### Selection contract

`activateRegionEnvironment` and `clearRegionEnvironment` are owner-scoped: live `Simoder-Base` may
select or clear any registered environment, while a mod may only select an environment it
registered itself and may only clear a selection it owns. Both calls are refused inside a reload
draft (publication is a transaction) and in a staging host.

This keeps per-environment isolation meaningful — no mod can switch another mod's dimensions — and
it supplies the actuator the runtime path needs: before this rule, selection was reachable only
from `Simoder-Base`, and nothing selected an environment at all.

### Hot-reload publication

`UiStateHost::publish_mod_reload` commits one Luau generation as a single transaction:

1. `RegionEnvironmentRegistry::replace_owner_profiles` validates and commits the staged region
   profiles (the only effect that can reject a draft on its own).
2. `IntegratedSimoderRuntime::replace_mod_authoring_effects` commits windows, keybinds, skip-intro
   and composed UI patches.
3. If step 2 fails, the previous owner profile snapshot is restored, so a rejected reload never
   leaves region profiles, windows, keybinds, or game flags half-applied.

Staging hosts (`allow_external_effects == false`) validate a `registerRegionEnvironment` profile
and return success without touching the process-wide registry, and `getRegionEnvironment` returns
`nil`. A reload draft accepts registrations only from `EngineOwner::Mod(id, generation)` that
matches the draft owner and generation; any other caller is rejected instead of being attributed
to the reloading mod.

Measured reload limits (retail `10.3.6.0`, `8 192 m` city loaded):

- Reloading a mod that has no region declaration is safe: the city keeps running, the `8 192 m`
  selection survives untouched, and the next city reload re-initialises the external grid.
- Reloading the region mod that supplied the startup `region.toon` declaration is **not**
  selection-safe. Step 1 is an exact replacement and the draft holds no profiles of its own —
  region declarations are applied at loader startup only and are never re-staged into a reload —
  so `replace_owner_profiles(owner, [])` prunes the environment and `refresh_active` falls back to
  the vanilla `2 048 m` scalars silently, with no loader line. The in-draft refusal of
  `activateRegionEnvironment` is correct but does not preserve a profile the declaration created:
  the already-loaded city object keeps running, yet the next city load is refused by the game
  (`Unable to load the city at this time`), and no `Adopted environment` or grid `init` line
  appears for it. A restart is required to re-register the declaration and re-select the
  environment; a runtime disable/enable has the same outcome because disabling revokes the owner's
  profiles and re-enabling does not re-apply the startup declaration.

## Mod region declarations (`region.toon`)

A mod ships its declaration as `region.toon` in its root directory, beside `mod.toml`. The name and
extension follow the workspace rule for documents that authorize loader behavior: the strict `.toon`
family (`state.toon`, `native_trust.toon`, `keybinds.toon`) loaded through
`simoder_formats::load_strict_toon`, which owns the 1 MiB bound, the UTF-8 check, and the
symlink/reparse-point rejection. The manifest's TOML is not used for declarations.

```text
region:
  id: superflat
  resources[1]: assets/terrain.package
  city[2]{box,environment,sideMeters}:
    box-a,4096,4096
    box-b,8192,8192
preferredSlot: 15
```

The document is a `deny_unknown_fields` schema (`simoder-mods::region_document`) whose `region` key is
the `RegionDeclaration` parser, so every rule listed for a declaration applies here before the
loader sees anything: non-empty id, non-empty `box`, environment `0` reserved, no duplicate
environment, buildable `CityDimensionProfile`, relative-only resources, and no retail package name.
`preferredSlot` is optional and is a suggestion only: it is honoured only when the position is free
and outside the two retail ranges (see [Region slot assignment](#region-slot-assignment)). The value
is a **region-list position**, not a city environment, a template key, or a dimension.

#### `environment` is a selector, not a package property

A declaration's `city.environment` is the environment group the engine keys the dimension profile by;
it must equal the environment the city's save state reports, which is the environment baked into the
mod's region package (the EcoGame state resource group). The engine cannot change what a package
reports, so two region packages that bake the same city environment cannot both be active: the
registry owns one profile per environment. The installed SuperFlat `4 km`/`8 km`/`32 km` packages are
three builds of the same `OpenSCPHalfCoast` template and all bake `E11F2425` (`3776914469`), so only
one of them can drive a city at a time — see
[One city environment per active mod](#one-city-environment-per-active-mod).

#### Secondary rasters at 32 km are derived, not declared

`sideMeters` alone is enough for every supported size.
`simoder-mods::region_manifest::derive_secondary_sides` scales the vanilla profile by
`side_meters / 2048`:

| Field | Derivation | Ceiling |
| --- | --- | --- |
| `ecoSide` | `128 × k` | `2 048` |
| `f0Side` | `256 × k` | `4 096` |
| `physicsFace` | `256 × k` | `MAX_DERIVED_PHYSICS_FACE = 2 048` |
| `controlRtSide` | `1 024 × k` | `4 096` |

The `physicsFace` ceiling is Simoder policy taken from live measurement, not a retail rule. Before
it existed, the linear value at `32 768 m` was `4 096`, and a city declared that way crashed
deterministically while reading its EcoGame state — access violation at
`SimCity.exe+0x6129E3` (`mov ecx,[edx+8]` with `edx = 0xF4F4F4C0`, so the read targets
`0xF4F4F4C8`), reproduced twice with identical `EIP`/`ESP`/`EBP`. No `Adopted environment` line and
no external zoning-grid `init` appear for that load, so the failure is in retail
`cEcoGame::Read`/`InitGame` before the custom path is reached. The same city with
`physicsFace = 2 048` loads; it provisions the `127 × 127` grid, 16 129 chunks, and restores 248
parcels on save + reload.

At `32 768 m` the derived profile is therefore `ecoSide = 2 048`, `f0Side = 4 096`,
`physicsFace = 2 048`, `controlRtSide = 4 096` — the measured-working combination. The derived
values for `4 096` and `8 192 m` are unchanged (`physicsFace` stays `512` / `1 024`), as is the
vanilla `2 048 m` profile.

The four fields remain optional overrides, so a mod may still declare an explicit profile instead
of the derived one:

```text
city[1]{box,environment,sideMeters,physicsFace,controlRtSide}:
  superflat-city,3776914469,32768,2048,4096
```

That is an explicit override only; no supported side needs it to load.

A mod without a `region.toon` is normal and logs `Debug`; a malformed or invalid document logs one
`Warning` attributed to the mod (source type `MOD`, source name = mod id) with the concrete parser or
file error, and the other mods still load.

### Startup sequence

`region_engine::region_declaration_loader::load_and_apply_region_declarations` owns the pass:

1. read every enabled mod directory (`ModManager::enabled_mod_directories`, activation order) and
   parse the documents that exist;
2. skip a later declaration of an already-declared region id with a `Warning`, and skip a region id
   the `region,slot` grammar cannot represent the same way, so one mod cannot fail another;
3. reject a declaration whose city `environment` an earlier enabled mod already declares, with one
   actionable `Warning` naming the owning mod and region, the environment (decimal and hex) and the
   two resolutions — see [One city environment per active mod](#one-city-environment-per-active-mod);
4. load `simoder/region_slots.toon`; if it exists but cannot be read or parsed, log one `Error` and
   apply nothing (the file is never overwritten from a partial state);
5. assign slots for the whole run with `assign_region_slots` and write the map back through
   `write_atomic` only when it changed; a declared region whose stored slot is a retail region-list
   position is migrated to a free slot in this step and the migrated map is persisted;
6. apply each declaration with `apply_region` and `owner = mod id`, logging `Info` with the mod,
   region id, slot, and city count.

The call chain is `win32_loader.rs` (loader startup) →
`runtime::IntegratedSimoderRuntime::initialize_mods_and_base` (before the mandatory base check, so a
declaration never depends on a packaged script) → `IntegratedSimoderRuntime::apply_region_declarations`
→ `load_and_apply_region_declarations`. Because the decision logic sits in the region engine and the
runtime method, it is exercised off-Windows by `crates/simoder-d3d9/tests/region_declarations.rs`; the
Windows loader call stays a single line. A game with no declarations and no sidecar performs no write
and behaves exactly as before.

Region declarations are read at loader startup only: enabling a mod at runtime applies its
declaration on the next start, and a reload publication never re-applies it (see
[Hot-reload publication](#hot-reload-publication)), so a runtime enable or a reload cannot restore
a selection that a startup declaration created. Removing a declaration does not release its stored
slot, so a region keeps its identity across runs.

### One city environment per active mod

`RegionEnvironmentRegistry` keys exactly one `CityDimensionProfile` per city `environment` and
rejects a second owner. Because the environment is baked into the region package (the EcoGame state
resource group), **two active mods whose packages report the same city environment cannot both
dimension a city**, even if their declarations name different sizes.

The loader therefore rejects the colliding declaration before any slot is assigned or profile is
registered, and logs one `Warning` attributed to the mod. The message names the environment as a
decimal value and as `0x…`, the region and mod that already own it, and both resolutions:

```text
Mod 'simoder.superflat-region-4km': region 'superflat-4km' is rejected: city environment
3776914469 (0xE11F2425) is already driven by region 'superflat' of mod
'simoder.superflat-region'. One city environment can only have one dimension profile, so both
size mods cannot be active at once. Disable all but one of them, or rebuild this mod's package
so it bakes a distinct city environment id, then restart.
```

The first enabled mod wins, deterministically; the rejected declaration is counted by
`RegionDeclarationReport::skipped_colliding_environments`, takes no slot, and registers no profile.
This is a fail-closed diagnostic, not a partial load. The scripted
`registerRegionEnvironment`/`replace_owner_profiles` paths reject the same collision with the same
actionable text.

**Authoring fix:** a mod author who wants two size mods active at once must rebuild each package with
a distinct city environment id. The environment is baked by the region authoring builder
(`sc-properties/src/region_authoring/retail.rs::city_group` = `fnv1_lower("openscp_halfcoast_city_environment")`
for the OpenSCP HalfCoast builder); a distinct value also requires a distinct region-template identity
for the package (template key/name and region group), so the game treats it as a new region instead
of the packaged one. Only then can a size mod declare its own `environment`.

## Region slot assignment

The document never carries a decided slot (`MiamiCenter/Simoder#50` item 3,
`MiamiCenter/Simoder#75`). The loader allocates **one persistent slot per declared region**;
`preferredSlot` only suggests one, and the suggestion cannot force the decision or displace a region
that already occupies the position.

Two retail ranges are held out of reach and owned by `region_engine::region_slots`:

- **region-list positions**: `region_bootstrap::catalog` enumerates 15 installed retail region
  templates in `10.3.6.0`, and the recorded live catalogue lists 14 ACTIVE templates with
  `priorityOrder` `1..=14` plus the tutorial entry. The retail catalogue therefore owns positions
  `0..=14` (`VANILLA_REGION_SLOT_COUNT = 15`, `is_vanilla_region_slot`), and a custom region is only
  allocated from `15` upward;
- **retail city box slots**: retail templates number their boxes `1026..=1041` (Gallia has the
  widest observed template, 16 boxes), so `VANILLA_SLOT_FIRST = 1026`,
  `VANILLA_SLOT_LAST = 1041`, `VANILLA_SLOT_COUNT = 16` (`is_vanilla_slot`).

`is_reserved_slot(slot)` is the single predicate over both ranges — allocation skips it, a
preference is never honoured through it, and stored-slot migration checks it. The sidecar parser
still refuses a line that claims a retail **city box** slot, but accepts a legacy retail
**region-list** position so the next run can migrate it.

`RegionSlotMap::assign` makes the single-region decision and reports `SlotOutcome`:

| Situation | Slot | Outcome |
| --- | --- | --- |
| Free, non-retail preference (e.g. `15`) | the preference | `Preferred` |
| Retail region-list preference (e.g. `9`) | lowest free slot | `Reassigned(ReservedVanillaRegionSlot)` |
| Retail city-box preference (e.g. `1030`) | lowest free slot | `Reassigned(ReservedVanillaSlot)` |
| Preference held by another region | lowest free slot | `Reassigned(SlotTaken)` |
| No preference | lowest free slot | `Reassigned(NoPreference)` |
| Region already stored on a free slot | its stored slot | `Existing` |
| Region stored on a retail position (e.g. `superflat,9`) | lowest free slot, persisted | `Reassigned(VanillaStoredSlot)` |

A reserved, taken, or legacy stored preference is **remapped, not rejected**, and the reason is
reported, so a typo cannot make a region unusable and a stored slot can never keep a mod's region in
a retail position. `MiamiCenter/Simoder#75` is the stored-slot case: the sidecar held
`superflat,9`, and slot `9` is a retail region-list position, so the loader migrates it to `15`, logs
one `Warning` naming the mod, the stored slot and the assigned slot, and persists the migrated map.
A stored slot that is already free and non-retail is never rewritten: re-declaring a region returns
`Existing` and keeps its slot whatever the declaration now suggests.

The loader logs one line for every remap, attributed to the mod:

- `Warning` for a legacy stored retail position (`stored on slot 9 … re-assigned to slot 15`);
- `Info` for a preference the loader did not grant (`assigned slot 15 instead of the suggested one
  (slot 9 is a region-list position owned by a retail region)`).

`region_slot_assignment::assign_region_slots` owns the batch the loader holds. It sorts requests by
region id before allocating, so two regions suggesting the same slot diverge deterministically
(region-id order, never declaration order), and it returns the outcomes in request order. The batch
is all-or-nothing: it validates and assigns on a copy and commits only when every request succeeded,
so an invalid region id, a duplicate region, or an exhausted map leaves the caller's map untouched.

### Persistence

`RegionSlotMap::to_text` writes one `region,slot` line per assignment, ordered by region id, and
`parse_text` restores it. A map therefore always renders the same bytes, and the sidecar is
diff-friendly. `parse_text` rejects the whole file on a malformed line, an id the grammar cannot
represent, a repeated region, a repeated slot, or a retail city box slot; a partially trusted map
would let two regions share a slot on the next run. Storing the sidecar is a document write, not a
new store: the loader uses the shared `simoder-formats::persist::write_atomic`, and reads it through
the shared `simoder_formats::load_strict_text` (same link rejection and size bound, because the body
is the `region,slot` grammar rather than TOON).

The sidecar lives at `simoder/region_slots.toon`, beside `state.toon`, `native_trust.toon`, and
`keybinds.toon`.

`apply_region` reserves the declaration's slot before registering any profile and releases a newly
reserved slot when registration fails, so a rejected declaration leaves neither a slot nor a profile
behind. The startup pass assigns the slot for the whole run first, so a slot already stored for the
region makes `apply_region` report `Existing` and the stored slot is kept.

### Coexistence rules for a region mod

A mod author who installs a region alongside other region mods must satisfy:

1. **Unique region id** — `region.id` keys the `region,slot` sidecar. Two enabled mods declaring the
   same id cannot both apply; the later enabled declaration is skipped with a `Warning`.
2. **Unique city environment** — `city.environment` must match what the mod's region package bakes
   (the EcoGame state resource group) and must not be shared with another enabled mod. Two mods that
   bake the same environment cannot both be active; the later declaration is rejected with the
   actionable diagnostic described in
   [One city environment per active mod](#one-city-environment-per-active-mod). The installed
   SuperFlat packages all bake `3776914469` (`0xE11F2425`), so they are mutually exclusive until they
   are rebuilt with distinct city environments and region-template identities.
3. **`preferredSlot` is a suggestion** — it names a region-list position, not a dimension, template
   key, or environment. Positions `0..=14` belong to the retail catalogue and `1026..=1041` to retail
   city boxes; a value inside either range is remapped to the lowest free position with a logged
   reason, and a legacy stored retail position is migrated on the next startup.
4. **One slot per region, persisted** — the loader owns the decided slot in
   `simoder/region_slots.toon`; a mod cannot pin a slot by declaration, and removing the mod does not
   release the slot.

## Installed native surface (`SimCity.exe 10.3.6.0`)

All seams are resolved fail-closed by `ResolvedRegionSeams::resolve_retail` (`VerifiedHint`
RVA + instruction prefix, retail `.text` SHA-256 check) before the first byte is patched.
Trampolines are emitted `PAGE_READWRITE`, sealed `PAGE_EXECUTE_READ`, and only then are `.text`
jumps written (`with_slot_protection` + `PageProtectGuard`).

| Kind | Seam | Purpose |
| --- | --- | --- |
| entry detour | `cZoningGrid::Init` / `Shutdown` | bind / release the RAII external chunk buffer (see below) |
| entry detour | `TerrainScaleSetter` / `TerrainMaxScaleSetter` | `flatScale` / `maxScale` from the active profile |
| entry detour | `ZoningGridRemoveParcel`, `ZoningGridPointQuery`, `ZoningGridPolyQuery`, `ZoningGridAddOrUpdateParcel`, `ZoningGridParcelQuery` | external `cZoningGrid` chunk dispatch |
| mid-function stub | `EcoGameGrid` | `[esi+44Ch]` `eco_size_x/y` pair |
| mid-function stub | `EcoGameBounds` | `cEcoGame` `PlayArea` mirror feeding the derived `PlayCell` fields |
| mid-function stub | `TerrainPhysicsFace` | Bullet `physicsFace` push — sizes the `u16` raster `UpdatePhysicsMap` samples |
| mid-function stub | `CollisionAddTerrain` | Bullet `AddTerrain` horizontal extents → profile `side_meters / 2` (gated) |
| mid-function stub | `BuildMapBlockingF0Reader` | `PointSampleOriginalHeight` F0 row stride `shl ecx, 8..12` (gated; the variant name records the earlier `BuildMapBlockingGeometry` attribution) |
| mid-function stub | `OriginalHeightSamplerCall` | `PointSampleOriginalHeight` coordinate converter → profile `f0_side` mapping |
| mid-function stub | `MapBoundsTerrainBoundsStage` | terrain bounds-stage `mMapBounds` `[128,128]` pair → profile `(eco_side, eco_side)` |
| mid-function stub | `MapBoundsTerrainMipStage` | terrain mip-size `mMapBounds` pair → profile `(eco_side, eco_side)` terrain map dimensions |
| mid-function stub | `StampHalf` | `StampTheMaps` source lower-left `mPosInRegion - side_meters / 2` |
| mid-function stub | `StampWidth` | `StampTheMaps` source-width bound `side_meters / (2048 << mip)` |
| mid-function stub | `StampAlignX` / `StampAlignY` | `StampTheMaps` `GetOrthoOffset` source widths → profile `side_meters` |
| mid-function stub | `CreatePixelShaderCache` | `copyControlMapToHeightMap` `ps_3_0` substitution |
| `imm32` | `ControlExtentX` / `ControlExtentY` | `SetupOrthoViewForControlMap` extent readers → process-owned `side_meters` |
| `imm32` | `FlatteningSlot730` | `[1.0, 0.0, 1/side, 0.5]` shader constant |
| `imm32` | `CameraConstrainTarget` | `cCameraControllerGlide` constraint (`CAMERA_CONSTRAIN_SCALE`) |
| `imm32` | `TerrainHeightCellUnit` | `cTerrainGfx` height-cell sampler cell read → fixed retail F0 tile extent `2048.0f` |

`StampPageUnit` (`0x0080_A64E`, `mulss xmm2, ds:[00D23738h]`) has **no patch**: it builds the
destination SVT page rect from the mip/tile indices and the page-frame half `[esi+0x252E8]`, which
is fixed `2048 m` page-lattice layout. It stays a verified-but-unpatched anchor and must always
execute the retail multiply; the city dimension reaches only the source-side extents
(`StampHalf`, `StampWidth`, `StampAlignX`/`StampAlignY`) below.

No retail data cell is patched. The three environment cells `[0x00D23738] = 2048.0f`,
`[0x00D037FC] = 1024.0f` and `[0x00D229EC] = -1024.0f` stay at their retail values: they are the
page unit, half extent and page-frame minimum of the fixed `2048 m` terrain-page lattice (see
[The page lattice is not a city dimension](#the-page-lattice-is-not-a-city-dimension)).

`hooks::install_region_engine_hooks` counts the patches it actually writes, so the loader report
in `win32_loader` cannot drift from the installed set. The batch is **27** patches: nine entry
detours, thirteen mid-function stubs (`EcoGameGrid`, `EcoGameBounds`, `TerrainPhysicsFace`,
`CollisionAddTerrain`, `OriginalHeightSamplerCall`, `BuildMapBlockingF0Reader`, the two terrain
`MapBounds` pair readers, `StampHalf`, `StampWidth`, `StampAlignX`/`StampAlignY`,
`CreatePixelShaderCache`) and five `imm32` operands — zero data cells.
The `StampTheMaps` page-unit site is a verified retail anchor, not part of the batch. Installation
is not transactional: a mid-sequence failure keeps the already-written patches and a later attempt
in the same process fails closed with the partial count instead of rebuilding trampolines from
redirected `.text`.

The `.text` writes are not atomic. The installer runs lazily from `Direct3DCreate9` /
`Direct3DCreate9Ex` on a live game thread, so the effective precondition is that the game has not
yet reached the patched terrain/zoning code paths (no city loaded), not that no game thread
exists. That assumption is recorded in the `write_detour_jump` `# Safety` section and belongs to
the runtime-validation stage.

`select_pixel_shader_bytecode` never dereferences the game-owned shader name: it reads exactly
`COPY_CONTROL_MAP_SHADER_NAME.len()` bytes through `win32_hook_util::read_bytes_exact` (address
floor plus `ReadProcessMemory`), and keeps the original bytecode for any unreadable or
non-matching name. The `CreatePixelShaderCache` stub preserves `EFLAGS`, `EAX`, `ECX` and `EDX`
across the gate and the selector call, and restores `ESP` on both branches.

### `PlayArea` and the derived play cell

`cEcoGame::InitGame` copies the global `PlayArea` property (`0x07E0AC05`, the stock
`[-1024,-1024,-1024]..[1024,1024,1024]` box) into the six-float mirror at `cEcoGame+0x41C`, then
derives the play-cell fields at `+0x434`..`+0x448` from that mirror: the origin corner
(`+0x434`..`+0x43C`), the origin plus one cell in X/Y (`+0x440`/`+0x444`) and the retail Z maximum
(`+0x448`). The cell size is therefore `(mirror.max - mirror.min) / [cEcoGame+0x44C]`, i.e.
`PlayArea side / eco_size`. With the eco grid widened for a custom profile but the mirror left at
`±1024 m`, that derivation yields a `4 m` play cell instead of `16 m`, inconsistent with the
authored `16 m` EcoMap/terrain contract; in that state the `8 km` SuperFlat city fails to load
(`SC_CITY_LOAD_FAILED_ERROR 102`, a generic constant).

The `EcoGameBounds` stub replaces the 11-byte store block at `0x001E_90C4`
(`fld [edi]; fstp [esi+434h]; add esp,0Ch`; verified byte-for-byte as
`D9 07 / D9 9E 34 04 00 00 / 83 C4 0C`, with `fld [edi+4]` as the next instruction). The site is
reached only by falling through the property getter call at `0x5E90BF` inside `cEcoGame::InitGame`,
where `esi` is the `this` pointer from the prologue. With a custom profile active the stub writes
the profile-derived `PlayArea` box (`play_area_bounds`, X/Y `±side_meters / 2`, Z `±1024`) into the
`+0x41C` mirror and executes the stolen `[esi+434h]` store plus stack cleanup itself; the retail
derivation that follows then computes the play-cell fields from the widened box, so the cell size
stays `side_meters / eco_side` (`16 m` for the `4 km` and `8 km` profiles). The stub preserves
`EFLAGS`, `EAX` and `ECX`, is stack-neutral on both branches (one `pushfd`, popped once before each
branch's work), and its vanilla branch replays the original 11 retail bytes exactly and never reads
the scalar payload: an unselected profile writes nothing and detours identically to retail.

#### Instance gate: city `cEcoGame` only

Both `EcoGameGrid` and `EcoGameBounds` take the custom branch only when the `cEcoGame` instance
being initialized is the **city** instance. `cEcoGame::Read` stores the EGB environment in
`cEcoGame+0x3D4` (`0x005EDA99`..`0x005EDAA8`) before it calls `InitGame` (`0x005EDB32`), so each
stub compares that field with the active profile's `environment_id` (published in
`ActiveRegionScalars::environment_id`) in addition to the custom-active flag: the high 32 bits of
the profile id must be zero (the EGB field is `u32`) and the low 32 bits must equal
`[esi+0x3D4]`. Any mismatch jumps to the vanilla replay. This is required because the same
`cEcoGame::InitGame` runs for the region game, whose authored state is vanilla `128×128`
(measured environment `0x6BEC5DFF`, three 128-cell maps were rejected by the per-map count check
when a global patch made it expect `512×512`); the region instance now keeps `128×128`/`±1024` and
the city instance (`environment 0xE11F2425`) keeps the profile dimensions.

Verified: with the gate in place, `4 km`, `8 km` and `32 km` cities load and finalize and run with
the external zoning grid dispatched (see
[Runtime validation](#runtime-validation-4-km-8-km-32-km)). A load cannot complete unless the
region instance's own `cEcoGame::Read` accepted its authored `128×128` state, which the global
patch previously rejected. Not yet measured after the gate landed: the derived `PlayCell` and
model-world readouts themselves — the `16 m` `mPlayCell` and `320 m` model-world bound the `8 km`
city should show instead of `4 m`/`80 m`. Loadability is what the runtime pass proves; those two
numbers still need a live read.

#### Two-level custom-dimension gate

The process-wide terrain sites have no `cEcoGame` instance, so they cannot repeat the instance
comparison above. They consult the **same decision** instead: one predicate,
`RegionEnvironmentRegistry::is_city_custom_active`, implemented once in
`region_engine/profile.rs`. It is true only when both levels hold:

1. a non-vanilla `CityDimensionProfile` is selected (`is_custom_active`), and
2. the profile's `environment_id` equals `ActiveRegionScalars::city_environment` — the EGB
   environment of the most recently initialized `cEcoGame` instance — with the profile id's high
   half zero (`u32` EGB field) and `city_environment_known` set (no `InitGame` yet fails closed).

The shared `cEcoGame::InitGame` instance gate is the single writer of that context: on **every**
`InitGame` it stores `[esi+0x3D4]` into `city_environment` and sets `city_environment_known`, with
no other side effect. `cEcoGame::Read` stores the loaded state's EGB environment in that field
(`0x005EDA99`..`0x005EDAA8`) and then calls `InitGame` (`0x005EDB32`), so the city instance publishes
the city environment (`0xE11F2425`, measured) and the region game publishes its own authored
environment (`0x6BEC5DFF`, measured). The emitted stub gate compares exactly these four words, which
makes it the machine-code copy of the same predicate; the two setter detours call the Rust predicate
directly. The region map view, which runs the same terrain stages, therefore reads the retail
`1024.0` flat/max scale, the retail `1 / (1 << mip)` stamp width, the retail `[128,128]` terrain
`MapBounds` pairs, the retail `copyControlMapToHeightMap` bytecode and the untouched retail
environment cells.

| Gate shape | Sites | Region map view |
| --- | --- | --- |
| per-instance (`cEcoGame` environment) | `EcoGameGrid`, `EcoGameBounds` | keeps retail `128×128` / `±1024` |
| process-wide, city-guarded | `TerrainScaleSetter`, `TerrainMaxScaleSetter`, `StampHalf`, `StampWidth`, `StampAlignX`, `StampAlignY`, `CreatePixelShaderCache`, `CollisionAddTerrain`, `MapBoundsTerrainBoundsStage`, `MapBoundsTerrainMipStage`, `OriginalHeightSamplerCall`, `BuildMapBlockingF0Reader` | reads retail values (retail converter, retail `shl ecx, 8`, retail `±1024 m` collision extents) |
| process-wide scalar value (no city guard) | `TerrainPhysicsFace`, `ControlExtentX`, `ControlExtentY`, `FlatteningSlot730`, `CameraConstrainTarget`, `TerrainHeightCellUnit` | still reads the city-scaled (or fixed retail) scalar word |

The six remaining ungated sites are deliberately process-wide: the physics face (`side / 4`), the
two control-map ortho extents, the flattening/camera shader slots and the fixed F0 height-cell unit
are scalar values the loaded city's control map, GPU and physics pipeline consume, and the region
map view was measured to keep working with them (see
[Runtime validation](#runtime-validation-4-km-8-km-32-km)); the control-map ortho and height-cell
unit are the only two whose scalar changed shape. They are the last process-wide residuals;
a runtime region-view pass still has to prove no visible regression. The F0 stride seam was
re-gated with the sampler increment: it used to select the process-wide shift unconditionally, which
was harmless while the converter still produced retail `0..255` coordinates but would have read a
`f0_side`-stride row of a retail `256 × 256` field in a region view, so it now replays
`shl ecx, 8` whenever the city gate is closed.

The added compare instructions grew the reviewed stub byte images; every size is pinned by the
byte-image tests in `tests/region_engine.rs`: `EcoGameGrid` 87 bytes, `EcoGameBounds` 146,
`StampHalf` 64, `StampWidth` 62, `StampAlignX`/`StampAlignY` 62,
`MapBoundsTerrainBoundsStage` 73, `MapBoundsTerrainMipStage` 75, `CreatePixelShaderCache` 74,
`OriginalHeightSamplerCall` 75, the gated F0 row stride 114 and `CollisionAddTerrain` 68. Both
branches of every stub pop the gate's `EAX`/`EFLAGS` and replay the stolen retail bytes exactly when
either level is false. What stays unverifiable offline is ordering: the gate assumes the city's
`cEcoGame::Read`/`InitGame` runs before the terrain stages that consume it, which the runtime cold
start in the frame-contract plan has to measure.

#### The page lattice is not a city dimension

The terrain is a `cTerrainSVT` sparse virtual texture with a **fixed `2048 m` page lattice**:

- the page-cache lookup (`0x007F_2220`) normalises a world position with the hard-coded `1 / 2048`
  float at RVA `0x00DA495C`, so a page is `2048 m` wide regardless of the city side;
- every **retail** `0x03E421F0` F0 tile is `256 × 256` L16 words at `8 m` (`131,092` bytes, row
  stride 256); a custom city authors `f0_side × f0_side` samples (512², 1024² or 4096²) across
  `±side_meters / 2`, and the `PointSampleOriginalHeight` sampler seam maps the world point to that
  field (see [the original-height sampler](#the-original-height-sampler));
- the profile-scaled SVT frame already lives on the SVT object (`+0x252E4` / `+0x252E8`,
  `T = 2H`; measured `16 384 / 8 192` for the `8 km` city), separately from the shared cells;
- the three environment cells `[0x00D23738] = 2048.0f`, `[0x00D037FC] = 1024.0f` and
  `[0x00D229EC] = -1024.0f` are the page unit, the half extent and the page-frame minimum of that
  lattice. The page frame builder (`0x00803070`) stores `min.z = [0x00D229EC]` and
  `max.z = [0x00D037FC]`, the page AABB height decodes as `norm * [0x00D23738] - [0x00D037FC]`
  (`0x00803110` / `0x0080313B`), the node bounds use the same pair and the page vertex builder
  (`0x0080BCC0`) maps page-local coordinates with `coord * [0x00D23738]` into a `2048 m` quad.

Retail only coincides (`side 2048 = page 2048 = T 2048`). An earlier build wrote the city side into
all three cells (`8192.0f` / `4096.0f` / `-4096.0f` for an `8 km` city), which made every page AABB
and quad `4 ×` too large and `-2048 m` off-centre against the fixed page system. Far views still
looked right because the oversized frame enclosed the terrain, but the close-zoom per-page path
(builder mode `2`, page descriptors indexed against the `2048`-based visible-page list) rejected the
pages the frustum selected — `0x00803106` ("index >= visible count") and the four corner-sample
rejections `0x008031A7/31C4/3202/3240 -> 0x008030D3` ("return false") — so chunks disappeared with
zoom and view angle. The cells are therefore **left at retail**; the fix is documented in
`.analysis/svt-zoom-diagnosis.md` and the loader never writes a data cell.

The "double road"/ghost roadbed is a separate, **live** symptom of the same lattice rule on the
write-back side (`.analysis/ghost-roadbed.md`): an earlier build also substituted `side_meters` for
the page unit at `0x0080_A64E`, so `cTerrainPage::StampTheMaps` built a `side_meters`-wide
destination quad against a `2048 m` page and squeezed the city surface — including the roadbed
layer the terrain shader paints from the control map — `4:1` into the page texture. The save and
map package contain no such geometry, so it was regenerated on every page update. The page-unit
site is now a verified-but-unpatched retail anchor and only the source-side extents scale.

The city width reaches only the two `SetupOrthoViewForControlMap` extent readers and the
`cTerrainPage::StampTheMaps` write-back **source** sites:

| Site | Retail | Custom city |
| --- | --- | --- |
| `ControlExtentX` (`0x0028_24E3`, `d9 05 38 37 d2 00`) | `fld [0x00D23738]` | `disp32` redirected to `ActiveRegionScalars::side_meters_f32_bits` |
| `ControlExtentY` (`0x0028_2501`, `d9 05 38 37 d2 00`) | `fld [0x00D23738]` | same process-owned word |
| `StampHalf` (`0x0080_A68A`) | `mPosInRegion - 1024.0f` | gated stub `mPosInRegion - side_meters / 2` |
| `StampWidth` (`0x0080_A6D9`) | source width `1 / (1 << mip)` from the `1.0f` at `0x0080_A6C3` | gated stub loads `side_meters / 2048` then executes the retail divide → `side_meters / (2048 << mip)` |
| `StampAlignX` / `StampAlignY` (`0x0080_A7DF` / `0x0080_A814`) | `GetOrthoOffset` width `2048.0f` | gated stub `side_meters` |
| `StampPageUnit` (`0x0080_A64E`) | destination page rect `× 2048.0f` | **retail, never patched** |

The two control-map readers are the only confirmed city-width readers of `[0x00D23738]` outside the
stamp stubs. Each is a six-byte `fld dword ptr [disp32]`; the loader overwrites only the `disp32`
(instruction offset 2) with the address of the process-owned `side_meters` word, which the active
profile publishes (`2048.0f` for vanilla, `8192.0f` for the `8 km` profile) — the exact redirect
shape the previous live build already carried at both sites (`d9 05 3c 54 11 6e`,
`fld [0x6E11543C]`). The shared cell keeps its retail value, so the page AABB/quad path is untouched
and no reader has to be enumerated.

The `cTerrainGfx` terrain height-cell sampler (`0x007E_F410`) is a separate fixed-extent case: it
turns a world position into a word index of a `256 × 256` L16 F0 tile, normalising by the hard-coded
`1 / 2048` lattice and then multiplying the cached tile coordinate by the cell extent read from
`[0x00D23738]`. The cell is always `2048 m` wide; `TerrainHeightCellUnit` redirects the absolute
operand of `movss xmm3, ds:[00D23738h]` at `0x007E_F41C` to
[`TERRAIN_HEIGHT_CELL_EXTENT`](../../crates/simoder-d3d9/src/region_engine/terrain_page.rs)
(`2048.0f`), a process-owned word, so the sampler is pinned to the retail layout even though the
cell itself is retail too (pinning it made the earlier `side_meters` write harmless and stays as a
fail-closed guarantee). The sampler's own map-relative lattice (`+0x252E4` / `+0x252E8`) stays
profile-derived.

#### The original-height sampler

The second F0 reader is the `PointSampleOriginalHeight` sampler
(`0x007E_FDD0`..`0x007E_FF53`), the ground-height service the RCI/zone placement validation
consumes. It looks up its `0x03E421F0` map in the receiver's map table, converts the world point
with the retail coordinate converter `0x00BF2D60`, indexes the word field with
`row << 8 | column`, and decodes the returned L16 word. Its six direct callers are the five in-loop
ground samples of the placement validator at `0x006F1710` (`0x006F1A21`..`0x006F1E1D`, which
interpolates the zoned rectangle and rejects cells whose sampled height differs from the tool's
reference by more than the configured threshold) and the `0x00BF0490` thunk that samples the tool's
current point (`0x0103E5D8`). The validator's callers are `0x006F29EC` and `0x006F576A`; the latter
gates the run on the thunk result, which is why an invalid ground height suppresses the whole
placement/zone write instead of emitting `cZoningGrid::AddOrUpdateParcel`.

The retail converter has the retail `256 × 256` contract: it divides by the active map half extent
(`divss xmm0, ds:[0103E87Ch]`), applies `* 0.5 + 0.5`, and scales by the shared `255.0f` maximum
(`movss xmm3, ds:[00D02BA4h]`). On an `8 km` city the authored field is `1024 × 1024` samples
across `±4 096 m`, so the retail mapping samples only `0..255` of it — the mismatch upstream traced
to the rejected RCI placement, which matches the hover-works/click-does-not-write symptom recorded
in `.analysis/zone-highlight-diagnosis.md`. Two gated mid-function stubs now carry the profile
mapping, and both read only process-owned scalars the active `CityDimensionProfile` publishes:

| Seam | Retail window | Custom city | Vanilla / region view |
| --- | --- | --- | --- |
| `OriginalHeightSamplerCall` (`0x007E_FEB9`) | `call 0x00BF2D60` | Rust helper maps the point with `original_height_sample_index` over `f0_side` samples across `±side_meters / 2`, saturating out-of-range/NaN coordinates to the field edge | calls the retail converter |
| `BuildMapBlockingF0Reader` (`0x007E_FECA`) | `shl ecx, 8` | shifts by `f0_shift` (`log2(f0_side)`, `8..12`) | replays the retail `shl ecx, 8` |

The helper reads `half_extent_bits` (the profile's `side_meters / 2`, `1024.0f` vanilla) and
`f0_shift` (published from `f0_side`), so a profile change re-targets the same patch bytes and
clearing the profile restores the retail words. The mapping mirrors the retail arithmetic
(`trunc(((world * (1 / half)) * 0.5 + 0.5) * (f0_side - 1) + 0.5)`), so a `2048 m` profile
reproduces the retail sample exactly. What the seam does **not** cover: the height/normal render
targets created by `cTerrainHeightMap::Init` (retail `0x808946` / `0x80899E`) are still retail
`256²`, the other terrain coordinate converters (`0x00BF2DD0`, `0x00BF2E90`, …) keep the retail
maximum because only the sampler's converter call is replaced, and the actual placement/zone
acceptance still has to be measured live on the `8 km` city.


The write-back **destination** is the fixed page lattice and stays retail; the **source** geometry is
gated at four verified byte-for-byte sites. The page-unit multiply `StampPageUnit` (`0x00C0A64E`,
`f3 0f 59 15 38 37 d2 00`) is deliberately not installed: it computes the destination SVT page rect
`idx * (2048 << mip) - H` from the mip/tile indices and `H = [esi+0x252E8]`, so substituting
`side_meters` drew a `side_meters`-wide quad onto a `2048 m` page and squeezed the whole city surface
(including the roadbed overlay) `4:1` into the page texture — the "double road" ghost. `StampHalf`
(`0x00C0A68A`, `f3 0f 10 3d fc 37 d0 00`) moves the source lower-left to
`mPosInRegion - side / 2`, `StampAlignX`/`StampAlignY` (`0x00C0A7DF` / `0x00C0A814`) pass
`side_meters` to the two `GetOrthoOffset` calls, and `StampWidth` (`0x00C0A6D9`,
`f3 0f 5e 44 24 50`) supplies the source-overlap width: the stub loads `side_meters / 2048` from
`ActiveRegionScalars::stamp_cull_width_bits` and then executes the untouched retail
`divss xmm0, [esp+50h]`, so the bound becomes `side_meters / (2048 << mip)` (the city width divided
by the actual page size) and every page overlapping the city is accepted. The retail `1.0f` load at
`0x0080_A6C3` stays untouched because it is dual-use: it is also the width-independent
`U < 1.0` right-edge rejection, so widening it would over-stamp pages on the wrong side. Without the
`StampWidth` stub the retail bound accepts only the central `2048 m` page of an `8 km` city; the
offline page-geometry model in `tests/region_engine.rs` pins both the retail `1`-page and the fixed
`4 × 4 = 16`-page mip-0 set.

The page-lattice contract and the redirects are checked by `tests/region_engine.rs`:
`the_process_owned_side_meters_follow_the_active_profile` covers the vanilla `2048.0f`/`1.0f`/
`1024.0f`/shift-`8` payload, the custom payloads, the profile change re-publication and the retail
restore; `the_installed_batch_is_27_text_patches_and_no_retail_data_cell` pins the `9 + 13 + 5`
mechanism split, asserts no installed seam targets a retail environment cell, and asserts no patch
targets the page-unit site; `control_extent_ortho_readers_redirect_only_the_operand` proves the
byte-exact redirect image at both sites; `stamp_write_back_seams_match_the_checked_in_live_image_slice`
pins every authored RVA, prefix and emitted vanilla replay; and
`the_widened_stamp_bound_accepts_the_full_8km_page_set` models the write-back geometry and asserts
the accepted page set. The loader-patched fail-closed test covers a drifted prefix. The
original-height sampler pair is pinned by
`original_height_sampler_seam_matches_the_checked_in_live_image_slice` (RVA, prefix, converter
target and the retail `255.0f` / half-extent operand cells),
`original_height_sampler_mapping_is_byte_exact_for_4096_8192_and_32768_m` (published bits and
exact sample indices, plus vanilla retail parity) and
`original_height_sampler_is_invisible_for_vanilla_and_the_region_view` (the gate table, the retail
replay and the profile-clear restore).

What still remains after this increment:

- **The page frame/vertex builders themselves** are not re-measured live: the restored retail cells
  are derived from the verified geometry and the diagnosis, not observed in a rendered close-zoom
  frame. The same applies to the new `StampWidth` bound: its byte image and page-set arithmetic are
  verified offline, but a live `8 km` frame has to confirm the full city is stamped and the ghost is
  gone.
- **Compiled RenderScript resources** (`0x0469A3F7` groups) still carry retail `controlMap*`
  dimensions; the runtime `copyControlMapToHeightMap` substitution is the only resource-side fix.
- **The region map view while a custom city is active** must be exercised live, in particular the
  six ungated scalar sites.
- **Physics/collision read-back** (`UpdatePhysicsMap`) has not been re-measured against the widened
  play area. Its cell count and both divisors are already profile-driven (see
  [the physics/blocking map](#the-physicsblocking-map)); the live readback and the Bullet BVH
  dimensions (`0x0077_E940`) still have to be measured.
- **The original-height sampler acceptance** is offline-only: the seam's byte images, gate table and
  mapping are pinned, but whether the `8 km` city's placement/zone validation now accepts a write
  (`AddOrUpdateParcel` / `ParcelQuery` counters moving on click) can only be proven by a live
  launch.
- **D3D9 fallback lane** for the stock/older compiled shader packages (`contour_device.h`:
  device-vtable `CreatePixelShader`/`SetPixelShader` twin cache): not ported, so a package that
  carries the retail `0x0469A3F7` payloads without the r7 rewrites silently keeps the retail
  contour/control-map UVs.
- **Compiled control-map resource lane** for the ghost/UV class: Simoder's existing
  `resource_bridge` surface lane activates when a Schema 3 `simoder.raw-resources` mod declares
  the 12 decompressed retail `0x0469A3F7` payloads; the digest-pinned substitution, the
  `surface-lane-probe` log line and the local `write_surface_mod` generator exist (see
  [the activation contract](#activation-contract-what-a-schema-3-mod-must-declare)). A live launch
  still has to confirm that the mounted overlay's compiled programs actually replace the retail
  ones and that the ghost-scale read side disappears; generating the transform straight from the
  loader's in-memory DBPF build (no mod payload required) would remain a convenience, not an
  activation prerequisite.
- **`cZoningGame` destructor path**: only `cZoningGrid::Shutdown` is detoured; the owner destructor
  that destroys the retail grid object is still retail and must be audited before the ecosystem
  trusts a reload/disable cycle with the external chunk buffer.

#### The physics/blocking map

The physics chain has exactly two city-dependent inputs, and both are profile-driven; the
`UpdatePhysicsMap` procedure itself (`0x00BE_C1B0`) contains no dimension constant.

`UpdatePhysicsMap` samples the CPU control map into a `u16` height raster and is followed by
`SCBvhHeightField::Update` (`0x0077_E940`), which rebuilds the Bullet height field. At entry it
derives two integer strides from runtime fields:

- `0x00BE_C1D5`: `physicsFace / ecoSide` (`edi`), the physics cells per Eco cell;
- `0x00BE_C1F2`: `controlMap4Cpu.width / physicsFace` (`ebp`), the control-map samples per physics
  cell.

The raster side is `physicsFace`, read from the physics height-map object (`[[arg0+0x14]+0xC]`).
That object is sized by the `TerrainPhysicsFace` seam (`0x007F_7BC9`: retail
`push 0; push 100h; call 0x00BE_C970`); the call stores the side at `[raster+0xC]` and
allocates `side² × 2` bytes for the `u16` words at `[raster+0x14]`. The stub pushes the
process-wide `ActiveRegionScalars::physics_face`, so the map's cell count and both strides follow
the profile without a second site. The source raster is the `controlMap4Cpu` texture the compiled
surface lane mounts at `profile.control_rt_side()`; `validate_render_target_strides` already
refuses a lane payload whose plain `controlMap*` records are smaller than, non-square, or not
divisible by `physics_face`, so both `idiv` operands are positive integers by construction. For the
measured `8 192 m` city the derived profile is `physicsFace 1 024` (`8 m` cells) and the deployed
`controlRtSide 2 048`, so `ebp = 2`, the retail control-sample stride. The retail decode constants
(`[0x00DA46D8] = 2048/255`, `[0x00DA46D4] = 2048/255²`, `[0x00CFA0E8] = 65535.0f`, and the runtime
height scale/bias pair `[0x0103E884]`/`[0x0103E888]`) are height encoding, not city dimensions.
`MAX_DERIVED_PHYSICS_FACE = 2 048` stays the derivation clamp, so the `32 768 m` city keeps a
`2 048²` physics map (a `16 m` cell) instead of the linearly derived `4 096`.

The **blocking** half is the `cPhysicsWorld::AddTerrain` call at `0x0068_AC0A` (inside the
`cGraphicsGame` start path `0x0068_A3A0`; the catalogue seam is its
`add esp,18h; lea eax,[esp+28h]` window at `0x0028_ABF1`). It reads two terrain-config `vec3`
properties (`0x094C1884` / `0x094C1885`; retail `(1024, 1024, 2048)` extents and
`(0, 0, -1024)` centre) and hands them to `cPhysicsWorld::AddTerrain`, whose field samples the
extents box at `2 × half_extent / faceSize` (retail `2 × 1024 / 256 = 8 m`). That box is what the
cursor, road and RCI placement raycasts hit, so the retail `±1024 m` extents leave a widened city
with no collision ground outside the centre square — the "cannot build here" / invisible blocking
boundary. The gated `CollisionAddTerrain` stub writes `side_meters / 2` into the extents vector's
`x`/`y` (`[esp+58h]`/`[esp+5Ch]` before the stolen stack cleanup) and replays the retail window
otherwise; the `z` extent and the centre vector stay retail because the vertical play area is the
fixed `±1024 m` box. A profile change re-publishes `half_extent_bits` and clearing restores
`1024.0f`, exactly like the other gated sites.

What the physics seam does **not** prove statically, with the exact sites:

- The **`AddTerrain` callee** is reached through a runtime vtable (`[cPhysicsWorld vtable+0x70]`), so
  the extents/centre interpretation rests on the retail property values, the measured
  `2 × half_extent / face_size` spacing, and the review of the call site; the callee body itself was
  not decompiled in this pass.
- The **Bullet height-field dimensions** are read by `SCBvhHeightField::Update` from the BVH object
  (`[this+0x18]`/`[+0x19]`/`[+0x1C]`/`[+0x1D]`, `0x0077_E940`), not from the raster; the writer of
  those fields was not located statically. That is the remaining "blocking grid cell count" unknown.
- The vertical extent (`A.z = 2048`) and the centre `(0, 0, -1024)` stay retail by design; a
  custom height range is not derived from the profile anywhere in this seam.
- The other blocking/placement ground source, the `cTerrainGfx` F0 tile cache
  (`0x00BE_F410`, four `256 × 256` L16 caches allocated at `0x00BF_0559` and recreated at
  `0x00BF_7BC9`), is the retail `256`-column `0x03E421F0` tile layout; the authored `f0_side` field
  is read through the separate original-height sampler seams above, not through this cache. Its
  `0x0103E87C` half-extent and `0x00D23738` page unit stay retail.
- Live acceptance is unmeasured: whether an `8 km` city can now place/validate across the full
  play area, and whether the Bullet field's voxel count matches, needs a runtime launch.

### `PlayCell`, `mMapBounds`, and the EcoMap expected size

The play-cell derivation inside `cEcoGame::InitGame` consumes the **stored pair** at
`cEcoGame+0x44C` (`cvtsi2ss xmm3,[esi+44Ch]` / `cvtsi2ss xmm4,[esi+450h]`, then
`divss xmm0,xmm3` / `divss xmm1,xmm4` at `0x005E90E1`..`0x005E911B`), not the script `MapBounds`
property and not `flatScale`. The same pair is written earlier in the function at `0x005E8F57`
by `RegionSeam::EcoGameGrid`, whose stub replaces it with `CityDimensionProfile::eco_side` for
a custom profile, so `PlayCell = PlayArea side / eco_side` (`16 m` for the `4 km` and `8 km`
profiles). `flatScale` stays terrain-only and is settled through the `TerrainScaleSetter` /
`TerrainMaxScaleSetter` detours; the vertical bound is the unchanged `PlayArea` Z maximum.

The same `+0x44C` pair is also the **EcoMap expected size**: `cEcoGame`'s vtable slot `+0xB4` is
`0x005E43B0` (`lea eax,[ecx+44Ch]; ret`), and `cEcoMap::Init` (`0x00617740`) copies that pair into
the map object's `[+0x08]`/`[+0x0C]`. The per-EcoMap serialized-cell-count check at `0x0061805C`
compares the stream count against `[map+8] * [map+0Ch]` on the primary `cEcoGame::Read` path
(flag 0; the retry path at `0x005EDD18` passes flag 1 and skips it), so for a custom profile the
expected size is the patched `eco_side²` and the check agrees with the authored `512²` maps rather
than being a second 2048-derived input. The `MapBounds` property (`0x0D4AE7FE = [128,128]`) is
still read directly by two terrain-side readers, `0x005FAFC7` (inside the terrain bounds stage at
`0x005FAD20`) and `0x006F179D` (the mip-size stage that derives the terrain map dimensions). Both
seams resolve the property-id read and patch the following pair copy with a mid-function stub
gated by the two-level [custom-dimension gate](#two-level-custom-dimension-gate), so a custom
**city** builds its terrain bounds and terrain map dimensions from
`CityDimensionProfile::eco_side` instead of the shared script property; the vanilla `2048 m`
fast-path and the region map view both replay the retail `[128,128]` copy byte-for-byte. Whether
those stages run before the city load publishes its context remains the runtime question described
above.

The frame-contract analysis also listed `BuildMapBlockingGeometry` as a `MapBounds` reader. That
candidate is **not** a script-property reader in this build: the `0x0D4AE7FE` dword occurs exactly
twice in the live `10.3.6.0` image, at the two readers above, and the function containing the
`f0` stride seam (`0x007E_FDD0`..`0x007E_FF53`) is the `PointSampleOriginalHeight` F0 sampler,
which obtains its map from its receiver's map table instead of the property. No third `MapBounds`
seam is installed for it; the sampler's own two seams are `OriginalHeightSamplerCall` and
`BuildMapBlockingF0Reader` (see [the original-height sampler](#the-original-height-sampler)).

## Dev-only runtime probe (`engine-hook-probe`)

A probe build (`--features engine-hook-probe`, off in every release profile) installs, beside the
27 bootstrap patches, one `cEcoGame::Read` entry/exit observer, one observer on the per-EcoMap
count check (`0x00618030`), an observer on the big-endian stream reader (`0x008F15A0`) filtered to
the count check's read, 16 conditional-branch markers covering every failure branch in
`cEcoGame::Read`, and five downstream load-stage observers: `SC::cGameAppMode::SendRegionLoadResult`
(`0x00631F80`), `SC::cGameAppMode::EndRegionLoad` (`0x00632C90`), the `MapBounds` property-array
helper (`0x00431870`, filtered to property `0x0D4AE7FE`), the terrain bounds stage containing the
`MapBounds` reader (`0x005FAD20`), and the terrain map builder (`0x006EF430`) that receives the
mip-size stage's computed map dimensions. Each observer sits behind a caller-capture stub that
records the retail return address from `[esp]` before the Rust observer runs. The markers
re-execute the original `0F 8x` condition and only record the branch id when retail would have
taken it, so probe control flow is identical to retail. Records are emitted to the loader log:

- `REGION_ECO_READ this=… result=… failure_site=… failure=… grid=… mirror=… derived=…` — the
  `PlayArea` mirror at `+0x41C`, the derived play-cell fields at `+0x434`, `mMapBounds`, and the
  exact failing check; `result=0` with a named `failure=` means `Read` refused the city.
- `REGION_ECO_MAPCHECK this=… expected=WxH count=… result=…` — the expected EcoMap size and the
  serialized-cell-count check verdict for every map read.
- `REGION_ECO_MAPCOUNT_RAW caller_va=… caller_rva=… count=… ok=…` — the raw big-endian serialized
  cell count the per-map check compares with `width * height` (observed through the generic
  big-endian stream reader `0x008F15A0`, filtered to the check's read at `0x00618041`).
- `REGION_LOAD_RESULT caller_va=… caller_rva=… result=… message_id=…` — the load result posted to
  the front end (`message_id` `10013` success, `100142` fail-add, `10014` generic load fail) and
  the posting code's return address.
- `REGION_END_LOAD caller_va=… caller_rva=… this=… result=… flag=… state=…` — the
  `cGameAppMode::EndRegionLoad` arguments, caller, and post-return `[this+17Ch]/[+180h]/[+1ECh]`
  state.
- `REGION_MAPBOUNDS_READ caller_va=… caller_rva=… count=… values=… ok=…` — the script `MapBounds`
  property values still read by terrain code, with the reading caller.
- `REGION_TERRAIN_STAGE caller_va=… caller_rva=… this=… args=…` — the terrain bounds-stage entry.
- `REGION_ECO_STREAM_HEADER caller_va=… caller_rva=… value=0x… ok=…` — each EGB header field read
  inside `cEcoGame::Read` (version, identity, environment, counts), raw, in stream order.
- `REGION_ECO_INIT caller_va=… caller_rva=… this=… args=(…) fields=(…)` — the parsed header passed
  to `cEcoGame::InitGame` (the arguments of its scripts-object factory) plus the instance's
  scripts/flags/grid fields, so the state family is identified from the stream, not guessed.
- `REGION_TERRAIN_MAP caller_va=… caller_rva=… this=… args=… dims=…` — the computed terrain map
  dimensions the mip-size stage passes to the map builder.
- `engine-hook-probe installed …` — probe installation report.

The module is `region_engine::bounds_probe`; the feature is the existing developer-observation
switch and must not be enabled in the shipped release build. Its authored addresses are
module-relative RVAs (`VA − 0x400000`), because the hook resolver checks a pinned prefix at
`image_base + rva`; a checked-in fixture
(`crates/simoder-d3d9/tests/fixtures/simcity-10.3.6.0-probe-slices.txt`) plus unit tests verify
every authored prefix against the recorded live-image slice, the RVA conversion, each branch
`rel32` target, and a real `VerifiedHint` resolution through the installer's resolver.

### Temporary zoning-grid call counters (`zoning-grid-probe`)

A separate probe build (`--features zoning-grid-probe`, off in every release profile) adds
process-wide call counters to the five `cZoningGrid` consumer detours and to the external
`ExternalZoningGrid` insert/remove entry points. It emits
`ZONING_GRID_PROBE init this=0x… gridSide=… chunks=… bytes=…` when `cZoningGrid::Init` provisions
an external buffer, and at most once per second
`ZONING_GRID_PROBE remove=c/d point=c/d poly=c/d update=c/d parcel=c/d inserts=… removals=… chunkSpan=min..max unplaced_calls=… unplaced_now=… unplaced_max_span=… (calls/dispatched)`
where `c/d` is detour entries and entries that dispatched to the external buffer. The three trailing
counters measure the oversized/unplaced parcel path — the last scenario of `MiamiCenter/Simoder#41`
without a live measurement: `unplaced_calls` counts parcel insertions into the external off-grid
store (a parcel whose AABB span exceeds the `cZoningGrid` cell size `[+0x718]`; a coordinate outside
the finite external grid is not unplaced because the write cell saturates), `unplaced_now` is the
current element count of those stores
(`none` while no external grid is owned), and `unplaced_max_span` is the largest span seen in grid
cells (`none` before the first unplaced insertion). The counters are read-only observations: they
never replace the retail path, and the summary is written to the loader log from
`region_engine::hooks` after the zoning-grid lock is released.

The measured object is the retail `mUnplacedParcels` list at `[cZoningGrid + 0x6E4]`, whose recovered
layout is the same 36-byte chunk-slot header as a grid chunk (element count `+0x6F4`, element vector
`+0x6F8`, with `u32` retail parcel element ids). The probe pins that derivation to ten verified `10.3.6.0` retail
windows: the cell-size threshold `0x0046_1751`, the two oversized `ja` comparisons `0x0046_1760` /
`0x0046_176D` that both branch to `0x0046_2098`, the branch body and its `+0x6E4` insert plus slot
allocation (`0x0046_20B1` / `0x0046_20BD`), `Init`'s header/count zeroing (`0x0046_0911` /
`0x0046_0923`), and the `RemoveParcel` / `ParcelQuery` free paths (`0x0046_0588` / `0x0046_2520`).
The probe installer resolves every anchor through the same build-pinned resolver as the release
seams and refuses the whole installation on any prefix or branch-target mismatch, but it patches
**none** of them. The release bootstrap batch therefore stays exactly **27** `.text` patches (9
detours, 13 mid-function stubs, 5 `imm32` redirects); a probe build installs those same 27 and adds
zero probe patches, and with the feature off neither the counters nor the anchor catalogue is
compiled. The code lives in `region_engine::zoning_grid_probe` and
`region_engine::zoning_grid_probe_sites`; the feature must not be enabled in the shipped release
build.

### Shader substitution ABI — verified

`0x004224E0` was disassembled from the exported live `.text` (see the provenance note below). It
is a thin forwarding wrapper and **not** a container parser:

```text
004224E0  mov  edx,[esp+8]        ; arg2  = out/ppShader
004224E4  mov  eax,ds:[00E738A8h] ; device global
004224E9  mov  ecx,[eax]          ; device vtable
004224EB  push edx                ; arg2
004224EC  mov  edx,[esp+8]        ; re-read -> arg1 = bytecode pointer
004224F0  push edx                ; arg1
004224F1  push eax                ; this
004224F2  mov  eax,[ecx+1A8h]     ; device method
004224F8  call eax
004224FA  xor  ecx,ecx
004224FC  test eax,eax
004224FE  setge cl                ; HRESULT >= 0
00422501  mov  al,cl
00422503  ret
```

Consequences, all now evidenced rather than assumed:

1. **Raw `ps_3_0` token stream, no length prefix.** The bytecode pointer is forwarded verbatim to
   the device method, which is the `CreatePixelShader(pFunction, ppShader)` shape where
   `pFunction` is `const DWORD*` starting at the version token. The `[total_len][token]` container
   modelled by `vftable::inspect_shader_blob` is a resource/capture format only, so returning
   `COPY_CONTROL_MAP_FLOAT32_PS30.as_ptr()` is the correct shape.
2. **No ownership transfer.** The wrapper neither frees nor reallocates the pointer, and D3D9
   copies the program into its own object, so a `'static` `.rdata` static is safe.
3. **No register input contract.** The callee reads only its two stack arguments (`arg1` at
   `[esp+4]`, `arg2` at `[esp+8]`) and immediately overwrites `EDX`; it never reads `ECX` and
   inspects `EFLAGS` only after its own call. Preserving `EFLAGS`/`ECX`/`EDX` in the stub is
   therefore defensive rather than load-bearing — it keeps the detour transparent for callers that
   *do* rely on a `call` not disturbing flags.
4. `add esp,14h` after the call is the caller's own stack cleanup for its pending pushes; the
   wrapper itself ends with a plain `ret`, so the stub's stack shape is unchanged.

### Compiled surface resources (`0x0469A3F7` binary lane)

The `CreatePixelShaderCache` substitution above only covers the one `ps_3_0` program the region
engine intercepts. The **compiled** `0x0469A3F7` resources stay retail-sized in stock SimCity:
the compiled runtime RenderScript `0x40212005`, compiled authored RenderScript `0x40212015`, and
the compiled D3D9 pixel cache `0x40212004` (each in four quality instances `0..=3`). With those
payloads unpatched, `controlMap*` keeps its retail side, so `UpdatePhysicsMap` divides
`controlMap / physicsFace` to a stride of `1` instead of `2` and road footprints stair-step every
`16 m`. This is a resource-space gap, not a `.text` seam, so it is implemented in
`crates/simoder-d3d9/src/resource_bridge/surface_targets.rs` rather than as a new seam.

A Schema 3 `simoder.raw-resources` mod may deliver the **retail** compiled payload for one of the
twelve accepted identities (`TYPE 0x0469A3F7`; groups `0x40212004`, `0x40212005`, `0x40212015`;
instances `0..=3`). `build_in_memory_dbpf_bytes_for_profile` copies every payload verbatim without
an active custom profile and, with one, routes those identities through the digest-pinned lane:

- Each identity pins the retail SHA-256 revisions upstream verified
  (`Simoder-OpenSCP/crates/sc-map/src/runtime_targets.rs`, local commit `ee140d46`); an unlisted
  digest is rejected, so an unknown game build fails closed before a byte is transformed.
- The RenderScript transform rewrites the seventeen named render targets to the profile sides,
  sets control-map mips to `control / 2..32`, switches sampler `s14` in
  `bindCurrentHeightMapAsTarget` from `D3DTEXF_LINEAR` to `D3DTEXF_POINT`, and validates the
  `UpdatePhysicsMap` stride against `profile.physics_face()`.
- The pixel-cache transform runs two passes for a custom profile. The first replaces the 740-byte
  `copyControlMapToHeightMap` slot with the 4-tap `float32` body (preserving the retail `CTAB`),
  rewrites `controlDecalPS` to `1 / side_meters` and `side_meters / 2`, and rewrites the twelve
  lot/overlay UV constants; the verified counts are exactly one decal and twelve UV sites. The
  second is the r7 far-LOD terrain-program pass described below.

#### Activation contract (what a Schema 3 mod must declare)

No retail resource is read from the installation and no compiled resource is synthesized, so the
lane is inert until a Schema 3 `simoder.raw-resources` mod mounts the twelve compiled payloads. The
exact declaration is:

- A mod directory under `<game_root>/mods/<mod-id>/` discovered by `simoder-mods`
  (`ModManager::new` receives `<game_root>/mods`; `config::DEFAULT_MODS_DIR`). `mod.toml` declares
  `schemaVersion = 3`, `contract = "simoder.raw-resources"`, a non-empty
  `requiredCapabilities = ["resource.replace"]` (the `replace` operation requires
  `resource.replace`), the `[metadata]` block (`id`, `name`, `version`; optional `author`,
  `description`), and one `[[resources]]` entry per compiled identity with
  `id = "0469A3F7:<group>:<16-hex instance>"`, `operation = "replace"`, lowercase `sha256`, `size`,
  and a `payload` path under `assets/` (`manifest::raw::parse`, whose path rules are enforced by
  `assets::resolve_safe_relative_path`).
- The payload file is the **RefPack-decompressed retail payload** — exactly what
  `dbpf::Package::read` returns for the retail record, which is what the in-memory mount declares
  and what `verify_surface_source_digest` hashes. `size` is the decompressed byte length and
  `sha256` the digest of those decompressed bytes, not of the on-disk compressed record.
- The twelve accepted identities are `SURFACE_RESOURCE_ENTRIES`: group `0x40212005` (compiled
  runtime RenderScript), `0x40212015` (compiled authored RenderScript), and `0x40212004` (compiled
  D3D9 pixel cache), each with quality instances `0..=3`.
- The mod must not ship transformed bytes. The substitution is profile-dependent
  (`1 / side_meters`, `side_meters / 2`, the render-target sides) and is produced at mount by
  `build_in_memory_dbpf_bytes_for_profile_with_report`; a pre-patched payload fails the digest pin,
  and an already-r7 pixel cache is rejected by `terrain_lod_program_revision` before the pin, so an
  OpenSCP-built package must declare the retail payload and let this lane own the transform.
- Substitution only happens while a non-vanilla `CityDimensionProfile` is active
  (`global_region_registry().active_profile()`, i.e. a custom-dimension region/city). A vanilla
  `2048 m` mount copies every declared payload verbatim and the lane reports itself inert.

Every failure is fail-closed: an unpinned digest, a payload whose retail layout does not match the
verified anchors, or an already-r7 pixel cache makes the builder return an error and
`sync_in_memory_raw_resources` refuses the mount (`In-memory raw-resources sync deferred/failed:
...`) without disturbing the previously mounted overlay.

The carrier depends on one loader behaviour staying as it is: `ModManager` rejects a raw payload
whose digest is in its `known_vanilla_digests` set, but no production caller configures that set
(`with_known_vanilla_digests` has no runtime caller; `ModManager::new` starts empty), so the
digest-pinned retail payloads are accepted. Wiring a vanilla digest set into the runtime would
reject every retail carrier and has to be reconciled with this contract before it ships.

#### Probe (`surface-lane-probe`)

`sync_in_memory_raw_resources` always builds a `SurfaceLaneReport`; a build with the
`surface-lane-probe` feature (off in every release profile) emits one `simoder.surfaces` log line
per mount attempt, before the mount is applied, with the verdict the builder actually produced for
every declared compiled payload:

```text
surface-lane: profile=custom side=8192 m control=2048 px eco=512 px; declared=13 compiled=12 substituted=12 copied=0 rejected=0; [40212005:00000000=substituted(34434B), 40212004:00000000=substituted(6391667B), ...]
```

The line distinguishes the three ways the lane can be silent or refuse work: `compiled=0 ... lane
inactive` (no compiled payload declared), `substituted=0 copied=N` (vanilla mount), and
`rejected=1 ... rejected(reason)` (the mount failed closed; the reason is recorded even though the
builder returns an error). `SurfaceLaneReport` is the single source for the counts, so the log and
the tests cannot drift apart; offline coverage is in the `assembly` unit tests and
`crates/simoder-d3d9/tests/surface_targets.rs`, while
`crates/simoder-d3d9/tests/surface_mount_retail.rs` asserts `substituted=12` on the real retail
payloads (`SIMODER_RETAIL_APP_PACKAGE`) and on a generated mod directory
(`SIMODER_GENERATED_SURFACE_MOD`).

#### Local generator (`write_surface_mod` example)

The payloads are retail content, so the mod cannot be distributed and no payload is checked in. The
dev-only Cargo example `crates/simoder-d3d9/examples/write_surface_mod.rs` (not part of the shipped
`d3d9.dll`) reads the user's `SimCity_App.package`, verifies each of the twelve payloads against the
pinned digest, runs `substitute_surface_resource` as a dry-run proof for the requested profile, then
writes `assets/surface/*.bin` plus `mod.toml`, and finally re-loads the directory through
`simoder_mods::load_mod_definition` before reporting success:

```text
cargo run -p simoder-d3d9 --example write_surface_mod -- ^
  --package C:\Games\SimCity\SimCityData\SimCity_App.package ^
  --out C:\Games\SimCity\mods\simoder.retail-surface
```

`--dry-run` verifies without writing; `--dimensions side,eco,f0,physics,control` selects the profile
used only for the dry-run transform (the written bytes stay the retail payloads, so any custom
profile can substitute them later). Enable the mod when the game is closed and run a probe build to
see the `surface-lane: ... substituted=12 ...` line.

The lane keeps `resource_bridge` as the single owner of resource substitution: it produces bytes
for the existing in-memory DBPF mount and adds no second registry or bridge. Retail `2048 m` mounts
remain byte-identical to the declared payloads. Offline proof lives in
`crates/simoder-d3d9/tests/surface_targets.rs`; a live launch with a substituted compiled family in
a custom city has not been performed yet (no game launch in this lane's evidence).

#### r7 far-LOD terrain programs (`0x40212004`)

Retail far-LOD terrain comes from the `controlMapRT_Mip1..5` `A8R8G8B8` mip chain. A coarse mip
texel's `RG` height is forced to the minimum of its four children as soon as any child carries a
building/road flattening mask, so half-slopes and terrace edges collapse `20–50 m` into craters
once the terrain SVT switches to a coarse tile; narrow ridges erode the same way at distance. The
merged OpenSCP commit `63c4f989` (PR #27, merge `844461a6`, native-8k contract
`2026-12-11-r7`) fixes the program half of this in the compiled pixel cache
(`crates/sc-map/src/native_8k/dataview.rs`, mirrored by
`probes/runtime/native_map_runtime/contour_shader.h`). Simoder's lane is the single owner of that
transformation: `resource_bridge::surface_terrain_lod` rewrites, for each of the four quality
instances, the single `regionStampHeightFromControlPS` program to a 17-tap, 4-axis ridge-preserving
footprint filter over the exact `1024² L16` strata height target (keeping the retail 1-pixel `min`
skirt that matches neighbouring `TileCache` edges), and the four contour data-view programs to
`texel = world / 16 + textureSize / 2 − 0.5` with a `±textureSize * 8` clip (`128 → 2048 m`,
`512 → 8192 m`). Each rewritten program keeps its slot length and its retail `CTAB` bindings; only
the five programs' debugging comments and bodies change. The emitted bodies are pinned by FNV-1a64
fingerprints: the retail stamp stream is `0xCD70_9736_38F5_F396`, the emitted r7 stamp body is
`0x482F_72EC_163B_F2D6`.

The transform is profile-independent (the contour mapping reads the runtime `mTextureSize`
constant), so the lane emits the same r7 programs for every custom city side; only the decision to
substitute is gated on a custom profile. A resource that already carries the r7 programs is
detected by its emitted stamp fingerprint and rejected with a distinct diagnostic before the digest
gate, so an OpenSCP r7 package must declare the retail payloads and the two owners never transform
the same payload. The transform is verified on all four retail quality instances of the local
install: it rewrites only the five programs (`17 601` changed bytes for quality 0, `18 265` for
qualities 1–3) and every emitted contour body matches a pinned fingerprint.

What remains for this class of fix:

- **`F0` pyramid (region `0x03E421F0`)**: the second half of the r7 fix is authored map data, not
  a compiled retail resource or an EXE patch, so no runtime seam is required. The map-build owner
  (`Simoder-OpenSCP` `sc-properties/src/region_write.rs`: `downsample2_ridge_preserving`,
  `authored_heightmap_entries`, plus the retail-style 1-pixel `min` skirt on levels L0–L3) must
  emit it; Simoder must not re-implement it as a second owner. The data path is already in place:
  a Schema 3 mod declares the authored `0x03E421F0` tiles as raw resources and the in-memory mount
  passes them through byte-identically (this lane does not transform that type), so an `8 km`
  package only has to carry the ridge-preserving pyramid.
- **`heightMapMinMax` water LUT (`00B1B104:6BEC5DFF:6E741C4C` property `0xC7394CF1`)**: the sibling
  rebuild (`a58938d0`) is likewise map-build data; the 341 min/max pairs must be recomputed from
  the authored F0 and Simoder has no validator for it yet.
- **`.text` anchors `0x7F441B` / `0x7F728A`** stay verified-but-unpatched on purpose. They are
  `push` sites of constant-buffer slot ids (slot `663` for `CombineEcomapsForActiveLayer`, slot
  `658` for `TerrainSlot658`), not city-size constants, and the r7 contour programs fix the
  data-view mapping from the program side. The r7 commit changes no `.text`, so these anchors need
  no seam while the slot payload keeps being produced by the patched scalars above; a future
  profile that changes the slot payload must revisit them.
- **Live validation still required for the sampler**: the F0 `PointSampleOriginalHeight` call-site
  redirect is implemented (`OriginalHeightSamplerCall` plus the gated row stride, see
  [the original-height sampler](#the-original-height-sampler)), so an authored `f0_side²` F0 field
  is now addressed across the city extent; the paired `cTerrainHeightMap::Init` height/normal
  render-target sizes (retail `0x808946` / `0x80899E`) are still retail `256²`, and whether the
  `8 km` city now accepts a zone/placement write can only be proven by a game launch with the
  overlay mounted. The same launch is required to prove whether D3D9 accepts the substituted r7
  `ps_3_0` bodies and whether the far-LOD craters/ridge loss are actually gone.

### Verification provenance

The retail executable is **packed on disk**: its `.text` has an entropy of `8.0` and none of the
declared instruction prefixes appear in the file bytes, which is why `config.rs` pins a separate
`SUPPORTED_GAME_TEXT_SHA256` and `snapshot_loaded_module` reads live memory. Instruction-level
verification therefore uses the exported live code image produced in the `#31` qualification
(`simoder_export_game_code` artifact
`dc6b7f2ff7325ad131f8206cc235024ad88351a899c0913cc2fe16654c6493a1`, live `.text` at RVA
`0x1000`, size `0x8EC200`) disassembled with MSVC `dumpbin /disasm`.

That pass confirmed 24 of the then-26 declared prefixes byte-for-byte and corrected two that were wrong:
`ZoningGridPolyQuery` (`0x0046_0C10`) and `ZoningGridAddOrUpdateParcel` (`0x0046_1650`) open with
`push ebp; mov ebp, esp; and esp, -16`, not `sub esp, imm8`. Because `resolve_retail` fails closed
on any mismatch, the previous prefixes made the whole bootstrap installation abort.

The write-back seams added later were verified against the decrypted live image
`.analysis/city-load-102/live-image2.bin` (SHA-256
`f48672523a467f63eb0057163a6baced00a03347cda544ff010fe5cd1923c365`, file offset = `va - 0x400000`,
image base `0x400000`): `StampPageUnit` `0x00C0A64E` (the unpatched retail page-unit multiply),
`StampAlignX` `0x00C0A7DF` and `StampAlignY` `0x00C0A814` are unpatched retail instructions in that
image; `StampHalf` `0x00C0A68A` is the stock window recorded against the live unpatched process in
`.analysis/issue31/STATUS.md` (the checked-in image carries the previous engine's `imm32` redirect);
`StampWidth` `0x00C0A6D9` is the reconstructed retail `divss xmm0, [esp+50h]` because the checked-in
image carries the previous engine's `E9` detour at that site. The two control-map ortho readers
`ControlExtentX` `0x0028_24E3` and `ControlExtentY` `0x0028_2501` are likewise reconstructed from the
retail `fld [0x00D23738]` encoding: the checked-in image carries the previous engine's identical
operand redirect at both sites (`d9 05 3c 54 11 6e`), which is the evidence that this redirect shape
is the established mechanism. The three environment cells `0x00D23738` = `00 00 00 45` (`2048.0f`),
`0x00D037FC` = `00 00 80 44` (`1024.0f`) and `0x00D229EC` = `00 00 80 c4` (`-1024.0f`) are the
unpatched live data words, recorded as untouched. All are pinned in
[`tests/fixtures/simcity-10.3.6.0-probe-slices.txt`](../../crates/simoder-d3d9/tests/fixtures/simcity-10.3.6.0-probe-slices.txt).

### Verified but not patched (6 of 33 seams)

These seams are resolved and prefix-checked only. They leave the corresponding retail behaviour
untouched and must not be reported as installed.

| Seam | Why no patch is written |
| --- | --- |
| `TerrainSlot658` | the verified prefix is `push 292h` — a shader constant-buffer **slot id**, not a dimension, so it is city-size independent; the payload written into that slot is not traced here |
| `UpdatePhysicsMap` | both `idiv` operands (`physicsFace / ecoSide` at `0x00BE_C1D5` and `controlMap4Cpu.width / physicsFace` at `0x00BE_C1F2`) are derived from runtime fields the other seams already feed (see [the physics/blocking map](#the-physicsblocking-map)); there is no city constant at the site to substitute |
| `TerrainGfxFillFromProps` | `terrainScale` / `flatScale` property `0xB8F6B4CF` (settled through the scale-setter detours) |
| `ZoningGameInitCall` | `cZoningGame::Init` → `cZoningGrid::Init` call site (verification anchor) |
| `CombineEcomapsForActiveLayer` | slot `663` / textures `0..4` combination |
| `StampPageUnit` | the `mulss xmm2, ds:[00D23738h]` builds the destination SVT page rect from the mip/tile indices and the fixed `2048 m` page lattice (`idx * pageSize - [esi+0x252E8]`); it is layout arithmetic, not a city dimension, and substituting `side_meters` squeezed the city surface 4:1 into the page (the "double road" ghost, `.analysis/ghost-roadbed.md`). The source-side extents are patched instead (`StampHalf`, `StampWidth`, `StampAlignX`/`StampAlignY`) |

Slot `658` was listed in issue #32 item 4 as a site to "swap". It is a **verification anchor rather
than a missing patch**: its retail operand is not a dimension constant, and the payload it receives
is produced by the scalar sites this stage already patches. This is a statement about the
*operand*; the constant-buffer payload written into slot `658` is not traced by this crate, so a
future profile that changes it must revisit the seam. The `EcoGameBounds` store, previously the
other "computed store with no immediate operand" anchor, is now patched (see
[`PlayArea` and the derived play cell](#playarea-and-the-derived-play-cell)).

## `cZoningGrid` external chunk storage and consumer dispatch

Tracked as `MiamiCenter/Simoder#41` (stage 2 of #32); the dispatch is **active**.

`ZONING_GRID_INNER_DISPATCH` is `true`: every consumer detour consults
`global_zoning_grid_manager()` and runs the Rust body when an external buffer exists for the
instance, forwarding to the verified trampoline otherwise.

Provisioned: `cZoningGrid::Init` / `Shutdown` are detoured, so `ZoningGridManager` allocates an
external `(side_meters / 256 - 1)²` chunk buffer (`15×15` … `127×127 = 16 129` slots of 36 bytes)
for a custom profile and deterministically releases it, with world-space coordinates saturated into
the grid bounds (write cells `0..=grid_side - 1`, query cells `0..=grid_side`) by the same mapping
the retail bodies use, and AABB query rectangles computed by `ExternalZoningGrid::query_rect_indices`
instead of indexing outside the grid.

Dispatched: the five inner consumers are detours in the bootstrap batch (`PATCHED_SEAMS`, 27
patches). With no external buffer — every vanilla `2048 m` city — they forward the exact `thiscall`
to the retail trampolines, so the stock inline `7 × 7` chunk array at `[cZoningGrid + 0x00]` keeps
its fast path. The array base is `0x00`, not `0x14`: `49 × 36 = 1764 = 0x6E4` and the constructor
stores the walk terminator at `[esi + 0x6E4]` (`0x0086_0911`), while `+0x14` is the `begin` field
*inside* each 36-byte slot. The data model lives in `region_engine::zoning_grid`
(`ZoningChunkSlot`, `ZoningSlotRecord`, `ChunkSlotStore`, `RasterMasks`).

Recovered for `10.3.6.0` after this section was written:

- Out-of-range coordinates are folded by a **saturating clamp**, not by masking, modulo or
  rejection: `cell = clamp(trunc((c - origin) / step), 0, 6)` for writes (`0x0086_1794`,
  `cmp eax, 6`) and `0..7` for queries (`0x0086_05EF`, `cmp eax, 7`). Negative coordinates land in
  cell `0`; the external grid generalises the high bound to the profile's chunk count
  (`0..=grid_side - 1` for writes, `0..=grid_side` for queries).
- The point-query mask is built from the **sub-cell** offset inside the point's chunk, not from the
  chunk column: `sub = clamp(trunc((c - cell * step) * 1/32), 0, 8)` (`0x0086_067F`,
  `cmp eax, 8`) and `mask = 1 << (8 * sub_x + sub_y)` (`0x0086_06DE`..`0x0086_06F5`, the
  `lea ecx,[esi*8]` at `0x0086_06EA`). The sub-cell X is the high shift dimension, so a chunk
  column `>= 8` cannot zero the mask; only the clamped `sub_x = 8` beyond the last sub-cell shifts
  past bit 63 and makes `__allshl` return zero.
- The point walk is the clipped `2 × 2` `cell - 1 ..= cell` neighbourhood on both axes
  (`0x0086_070B`..`0x0086_07F5`), never `cell + 1`; cells `>= 7` (generalised: `>= grid_side`) are
  skipped because the inline array has seven buckets per axis, so the last spatial unit is covered
  only by the odd quadrant of the last chunk. `PolyQuery` / `ParcelQuery` rasterise the polygon into
  the same spatial cells and walk the same `cell - 1 ..= cell` window per covered cell
  (`0x0086_14A0`..`0x0086_159B`).
- Chunk index is `idx = 7 * cellZ + cellX` (`0x0086_17D9`), one bucket per cell of a `7 × 7` grid.
- Slot layout: `+0x10` element count, `+0x14`/`+0x18`/`+0x1C` begin/end/capacity of an element
  vector; `+0x00`..`+0x0F` hold other head words.
- Element is `0x28` bytes: `+0x00` object id (`-1` = free, `0x0086_0551`), `+0x04` flag, and
  `+0x08 + 8*q` four 64-bit quadrant masks. Occupancy is `1 = taken` (inferred from the query test).
- Insertion (`0x0086_1650`) never ORs bits: it fills all 32 mask bytes with `0xFF` through a
  `memset32` (`0x008F_1C70`, `push 8` dwords, `edi = -1`) and then clips them with `and`, so a
  parcel's shape is produced by subtraction from "fully occupied".

Still not recovered: which retail table name belongs to which of the two insert/query pairs (see the
recovered tables below), and which quadrant slot a given `(cellX & 1, cellZ & 1)` pair maps to.

Consumers that dispatch to the external buffer:

- `ZoningGridRemoveParcel` (`0x0086_0530`)
- `ZoningGridPointQuery` (`0x0086_05A0`)
- `ZoningGridPolyQuery` (`0x0086_0C10`)
- `ZoningGridAddOrUpdateParcel` (`0x0086_1650`)
- `ZoningGridParcelQuery` (`0x0086_20F0`)

### Runtime validation (4 km, 8 km, 32 km)

Measured live on retail `10.3.6.0` with the then-current 22-patch build (the release path now installs 27) (`ZONING_GRID_INNER_DISPATCH = true`,
per-instance environment gate active) and the dev-only
[`zoning-grid-probe`](#temporary-zoning-grid-call-counters-zoning-grid-probe) counters:

| City side | `gridSide` | chunks | external bytes | consumers observed | save + reload |
| --- | --- | --- | --- | --- | --- |
| `4 096 m` | `15` | `225` | `8 100` | `RemoveParcel`, `AddOrUpdateParcel`, `ParcelQuery`, `PointQuery` (100 % dispatched) | grid re-initialised, `64` parcels restored |
| `8 192 m` | `31` | `961` | `34 596` | same four (100 % dispatched) | grid re-initialised, `63` parcels restored |
| `32 768 m` | `127` | `16 129` | `580 644` | same four (100 % dispatched) | grid re-initialised, `248` parcels restored |

- Every observed consumer call on all three sizes dispatched into the Rust `ExternalZoningGrid`
  (`calls/dispatched` identical), and the touched chunk indices stayed inside the external index
  space (`11..221`, `23..953`, `95..16097`), so the vanilla `7 × 7` array was not the target.
- Insertion and removal were proved through the city-reload parcel restore, not through a zoning
  tool: `AddOrUpdateParcel` and `ParcelQuery` restored the saved parcels and `RemoveParcel` freed
  their previous copies, all 100 % dispatched, after `cZoningGrid::Init` had provisioned the grid
  again.
- The vanilla `2 048 m` path stays untouched: a retail city loads with no external grid
  initialisation and its single `AddOrUpdateParcel` call forwards to the retail body
  (`update=1/0`).
- `PolyQuery` is validated live through its own detour entry on the then-`26`-patch build: a
  mouse-driven multi-cell selection produced `poly=1895/1895` (all calls dispatched) while the
  counter previously stayed `0`.
- RCI zoning, bulldoze and multi-chunk parcel placement are validated live on the `8 192 m` city:
  real mouse input produced `inserts=557` (`update=557/557`), `removals=356` (`remove=356/356`) and
  a touched-chunk span of `23..953` across the `961`-chunk grid, all `100 %` dispatched.
- The oversized/unplaced parcel path is instrumented (`unplaced_calls`, `unplaced_now`,
  `unplaced_max_span`); the exercised cities never created such a parcel, so the counters report
  `unplaced_calls=0 unplaced_now=0 unplaced_max_span=none` rather than a reproduced case.
- Remaining user-visible defects of the custom city are tracked outside this dispatch:
  the zone-overlay highlight offset (`MiamiCenter/Simoder#76`) and the control-map ghost /
  invisible blocking geometry (`MiamiCenter/Simoder#77`).

Recovery notes behind the implementation (kept for the next revision of the raster refinement):

1. Slot free-list ABI: each 36-byte slot holds **two** guest vectors plus a shared count —
   `begin`/`end`/`capacity` at `+0x00`/`+0x04`/`+0x08`, the count at `+0x10`, and the element
   vector at `+0x14`/`+0x18`/`+0x1C` — not the intrusive `mSlots`/`mFreeSlots` lists this document
   previously assumed. `0x0086_0840` initialises every slot through `clear` (`0x0062_3440`:
   `end = begin`, `count = 0`) and then empties the element vector, and `+0x0C`/`+0x20` are never
   written by either path. `ZoningChunkSlot` mirrors those offsets field by field; the Rust store
   does not interpret the first vector or the two unwritten words.
2. The six insert/query raster tables (`insertUp0/Up1/Down0/Down1`, `queryUp/Down`) are **recovered**
   for retail `10.3.6.0`: they are four distinct 9-entry tables of 8-byte entries in `.rdata`,
   referenced from six sites in the two insert/query bodies.

   | VA | Entries | Referenced at |
   | --- | --- | --- |
   | `0x00D2BBC0` | `i = 0..8`: `(1 << i) - 1` | `0x0086_1242` (query) |
   | `0x00D2BB70` | `i = 0..8`: `0xFF << i`, the complement of the row above | `0x0086_1341` (query) |
   | `0x00D2BDA0` | `i = 0..16`: `min((1 << i) - 1, 0xFF)` | `0x0086_1A50`, `0x0086_1B46` (insert) |
   | `0x00D2BD18` | `i = 0..8`: `0`; `i = 9..16`: `(1 << (i - 8)) - 1` | `0x0086_1A73`, `0x0086_1B69` (insert) |

   The two paths run at **different resolutions**, which is why the tables are not the same size: the
   query clamps its sub-cell coordinate to `0..8` (`cmp eax, 8`) and indexes nine entries, while
   insertion clamps to `0..16` (`cmp eax, 0x10`) and indexes seventeen — half-sub-cell steps.

   Each entry is read as two dword halves (`[ecx*8 + VA]` and `[ecx*8 + VA + 4]`) and the loop ORs the
   shifted halves into two 64-bit accumulators (`0x0086_11F2`…`0x0086_1267` on the query side,
   `0x0086_19F0`…`0x0086_1AA4` on the insert side) before AND-ing them into a record mask
   (`0x0086_1AAE`…`0x0086_1AC6`). A pair is therefore a span: one table supplies the lower bound, its
   companion the upper one, and their intersection is the rasterised footprint.

   The insert pair is not a "clear mask": `0xD2BD18` is zero only for `i = 0..8` and grows afterwards. Its
   role is the second half of the half-sub-cell resolution, not an outright quadrant clear.

   All table content is now read, not inferred. Which retail name (`insertUp0/Up1/Down0/Down1`,
   `queryUp/Down`) belongs to which of the two pairs is still unconfirmed.
3. The quadrant/mask routing identity (`quadrant = (cellX % 2) | 2 * (cellY % 2)`,
   `bit = 1 << subY << (8 * subX)`) and its `mMaxParcelSize * 0.125` stride, which breaks if the
   chunk span changes while the query constants stay fixed.
4. The `mUnplacedParcels` oversized-parcel branch and its owner-destructor lifetime
   (`cZoningGame` dtor releases `mUnplacedParcels` slots outside `cZoningGrid`).
5. `ParcelQuery`'s hit-limit branch, which also touches `mChunks`/`mUnplacedParcels` directly.

### Parcel element ids and the query output

`PointQuery`, `PolyQuery` and `ParcelQuery` emit **retail lot-parcel element ids**, never chunk or cell
indices. Retail `AddOrUpdateParcel` copies `[cLotParcel + 0x10]` into the chunk element's id word
(`0x0086_1843`..`0x0086_1854`), `PointQuery` copies that word into the caller's buffer
(`0x0086_07AF`..`0x0086_07B5`), and the hover resolver (`0x006E_3AA0`) indexes
`[cZoningGame + 0x54]` by `id * 0x4C`. The create path (`0x006F_0920`) assigns the id as the
parcel-table element index (`[table + slot * 0x4C + 0x10] = slot`), validated against the parallel id
vector at `[cZoningGame + 0x44]`; a save reload re-creates the table and re-registers every parcel
through `AddOrUpdateParcel`, so each restore captures the new live id.

The external store captures the id at insert (`StoredParcel::element_id`) for every dispatched path
that receives the `cLotParcel*`: `AddOrUpdateParcel` (`0x0086_1650`), the `ParcelQuery` restore branch
(`call 0x461650` at `0x0046_211C`) and `RemoveParcel` (which clears it). `PointQuery`/`PolyQuery` have
no parcel pointer — they only receive the grid and query geometry — so they can only emit the value
captured earlier; that is why the capture must happen at insert.

### Raster semantics

A retail insert fills the eight link words with `-1` (`memset32` at `0x008F_1C70`) and clips them by
subtraction from "fully occupied". The raster is a **conservative pre-filter** — it cannot select the
parcel under the cursor by itself — and the retail callers apply a precise geometry test. The Rust
store keeps the `-1` initialization (the insert-table span arithmetic is still unrecovered), but it
also captures each parcel's world-space AABB at insert and uses it as an exact point pre-filter in
`ExternalZoningGrid::point_query`. Without that filter the point query is a pure chunk superset, and
the hover resolver's nearest-visible choice (`0x007E_2C90` over `0x006E_3AA0`) could highlight a
different parcel of the same `2 × 2` window instead of the parcel under the cursor.

The query walk visits chunks **X outer, Z inner** (`0x0086_0720`..`0x0086_07F5`), matching the retail
order exactly; the emitted id order therefore follows the retail walk and its slot order.

### Still open

- Per-record raster mask refinement (the insert-table span arithmetic).
- The meaning of the first guest vector and of the two unused chunk words.
- Runtime validation of the mouse-driven scenarios remains open because the host desktop was
  locked: RCI zoning and bulldoze through the normal tools (only the insert/remove paths behind
  them were proved, through the city-reload parcel restore), a parcel crossing a chunk boundary,
  and an oversized/unplaced parcel. The oversized/unplaced path now has dedicated probe counters
  (`unplaced_calls` / `unplaced_now` / `unplaced_max_span`, see
  [the probe section](#temporary-zoning-grid-call-counters-zoning-grid-probe)) anchored to ten
  verified retail windows, so it can be read from the loader log in-game; the remaining gap is
  creating a live oversized parcel (a zoning-tool commit).
- `PolyQuery` at its own detour entry: the counter stayed `0` on all three sizes while the internal
  poly query ran as the nested step of each dispatched `ParcelQuery`. The detour installation is
  covered by the byte-level tests, but a live multi-cell selection has not been exercised.

## Verification

`crates/simoder-d3d9/tests/region_engine.rs` covers profile validation, registry ownership and
capacity, `replace_owner_profiles` pruning/atomicity, RAII chunk allocation, seam fail-closed
resolution, RenderScript/`ps_3_0` validation, and byte-exact stub emission (including the
`CreatePixelShaderCache` register preservation and the `EcoGameBounds` profile-derived
`PlayArea` box, its exact reviewed stub byte image with per-branch stack balance, its
custom-active guard, its scalar recomputation on activation/clearing, and its byte-identical
retail vanilla replay). The same file pins the `zoning-grid-probe` oversized/unplaced anchors: the
ten anchor RVAs and byte prefixes against the live-image fixture, the encoded `ja`/`call` targets,
fail-closed resolution on a one-byte mismatch, and the rule that no anchor is a seam and the release
batch stays 27 patches. `crates/simoder-d3d9/tests/surface_targets.rs` covers the compiled
`0x0469A3F7` surface lane: the twelve-identity table and its pinned retail digests, rejection of an
unpinned payload, byte-exact RenderScript dimension/sampler rewriting for `4 km`, `8 km`, and
`32 km`, `UpdatePhysicsMap` stride divisibility, and the byte-exact pixel-cache slot, decal, and
twelve UV substitutions together with their fail-closed count checks.
`crates/simoder-d3d9/tests/surface_terrain_lod.rs` covers the r7 far-LOD program pass: the pinned
retail/r7 fingerprints, byte-exact emitted stamp and contour bodies for all four quality-instance
framings, the explicit "nothing outside the five rewritten programs changes" byte diff, the
distinct already-r7 rejection (direct and through the gateway, with no double transform), and the
fail-closed paths for a missing/unknown stamp, wrong contour count, reserved contour registers,
vanilla `2048 m` and unpinned digests. The env-gated
`crates/simoder-d3d9/tests/surface_terrain_lod_retail.rs` proves the same on the four real retail
pixel caches (one stamp plus four contour programs per instance, pinned emitted-body fingerprints,
empty byte diff outside the five programs). Its `resource_bridge`
unit tests keep the vanilla mount byte-identical and the mount fingerprint sensitive to every
substituted dimension. `crates/simoder-d3d9/src/region_engine/save_environments`
unit tests cover the observation-first scope order, the city-scoped and region-wide scans, and the
rule that only one unanimous environment is adopted. The `region_slots` and
`region_slot_assignment` unit tests cover both reserved ranges (`0..=14` and `1026..=1041`), a free
preference being honoured, a retail region-list and a retail city-box preference being remapped with
their reasons, two identical preferences diverging, a legacy stored retail slot being migrated once
(and then reported `Existing`), allocation starting at `15`, the `to_text`/`parse_text` round trip,
and the same request set in two orders producing the same map; `region_apply` tests cover applying a
declaration twice and releasing only a newly reserved slot on failure. `crates/simoder-mods/src/region_document.rs`
unit tests cover the `region.toon` schema, an absent document, an optional `preferredSlot`, an unknown
field, and a declaration rejected by validation (reserved environment, retail package).
`crates/simoder-d3d9/tests/region_declarations.rs` covers the startup pass with real mod directories:
a declaration applied and the sidecar written, a second startup reusing the slot without rewriting the
map, two mods with the same preference diverging and both applying, a retail region-list preference
remapped and persisted with its log line, a legacy `superflat,9` sidecar migrated and persisted with
its `Warning`, two size mods sharing a city environment rejected with the actionable diagnostic
(owning mod and region, decimal and hex environment, both resolutions), a malformed document reported
without blocking another mod, a corrupt sidecar applying nothing and being left intact, an
unrepresentable region id skipped, and a mod without a document logging `Debug` and writing nothing.
`crates/simoder-d3d9/src/base_bridge/bindings.rs` unit tests cover
the reload-draft owner/generation rejection, staging isolation, and per-owner cap;
`tests/ui_bridge_and_base_mods.rs` covers the publish/rollback transaction.
