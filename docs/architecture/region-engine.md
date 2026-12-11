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
preferredSlot: 7
```

The document is a `deny_unknown_fields` schema (`simoder-mods::region_document`) whose `region` key is
the `RegionDeclaration` parser, so every rule listed for a declaration applies here before the
loader sees anything: non-empty id, non-empty `box`, environment `0` reserved, no duplicate
environment, buildable `CityDimensionProfile`, relative-only resources, and no retail package name.
`preferredSlot` is optional and is a suggestion only.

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
3. load `simoder/region_slots.toon`; if it exists but cannot be read or parsed, log one `Error` and
   apply nothing (the file is never overwritten from a partial state);
4. assign slots for the whole run with `assign_region_slots` and write the map back through
   `write_atomic` only when it changed;
5. apply each declaration with `apply_region` and `owner = mod id`, logging `Info` with the mod,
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

## Region slot assignment

The document never carries a decided slot (`MiamiCenter/Simoder#50` item 3). The loader allocates
**one persistent slot per declared region**; `preferredSlot` only suggests one, and the suggestion
cannot force the decision.

A city slot is a position inside a region template, not a city identity: the same `1026` exists in
every retail template. Retail `10.3.6.0` templates number their boxes `1026..=1041` (Gallia has the
widest observed template, 16 boxes), so a custom region may only take a slot outside that range. The
range is owned by `region_engine::region_slots`:

- `VANILLA_SLOT_FIRST` = `1026`, `VANILLA_SLOT_LAST` = `1041`, `VANILLA_SLOT_COUNT` = `16`;
- `is_vanilla_slot(slot)` is the single reserved predicate — allocation skips it, the sidecar parser
  refuses a line that claims such a slot, and a preference is never honoured through it.

`RegionSlotMap::assign` makes the single-region decision and reports `SlotOutcome`:

| Situation | Slot | Outcome |
| --- | --- | --- |
| Free, non-retail preference | the preference | `Preferred` |
| Retail preference (e.g. `1030`) | lowest free slot | `Reassigned(ReservedVanillaSlot)` |
| Preference held by another region | lowest free slot | `Reassigned(SlotTaken)` |
| No preference | lowest free slot | `Reassigned(NoPreference)` |
| Region already in the map | its stored slot | `Existing` |

A reserved or taken preference is **remapped, not rejected**, and the reason is reported, so a typo
cannot make a region unusable. A stored assignment is never rewritten: re-declaring a region returns
`Existing` and keeps its slot whatever the declaration now suggests.

`region_slot_assignment::assign_region_slots` owns the batch the loader holds. It sorts requests by
region id before allocating, so two regions suggesting the same slot diverge deterministically
(region-id order, never declaration order), and it returns the outcomes in request order. The batch
is all-or-nothing: it validates and assigns on a copy and commits only when every request succeeded,
so an invalid region id, a duplicate region, or an exhausted map leaves the caller's map untouched.

### Persistence

`RegionSlotMap::to_text` writes one `region,slot` line per assignment, ordered by region id, and
`parse_text` restores it. A map therefore always renders the same bytes, and the sidecar is
diff-friendly. `parse_text` rejects the whole file on a malformed line, an id the grammar cannot
represent, a repeated region, a repeated slot, or a retail slot; a partially trusted map would let
two regions share a slot on the next run. Storing the sidecar is a document write, not a new store:
the loader uses the shared `simoder-formats::persist::write_atomic`, and reads it through the shared
`simoder_formats::load_strict_text` (same link rejection and size bound, because the body is the
`region,slot` grammar rather than TOON).

The sidecar lives at `simoder/region_slots.toon`, beside `state.toon`, `native_trust.toon`, and
`keybinds.toon`.

`apply_region` reserves the declaration's slot before registering any profile and releases a newly
reserved slot when registration fails, so a rejected declaration leaves neither a slot nor a profile
behind. The startup pass assigns the slot for the whole run first, so a slot already stored for the
region makes `apply_region` report `Existing` and the stored slot is kept.

## Installed native surface (`SimCity.exe 10.3.6.0`)

All seams are resolved fail-closed by `ResolvedRegionSeams::resolve_retail` (`VerifiedHint`
RVA + instruction prefix, retail `.text` SHA-256 check) before the first byte is patched.
Trampolines are emitted `PAGE_READWRITE`, sealed `PAGE_EXECUTE_READ`, and only then are `.text`
jumps written (`with_slot_protection` + `PageProtectGuard`).

| Kind | Seam | Purpose |
| --- | --- | --- |
| detour | `cZoningGrid::Init` / `Shutdown` | bind / release the RAII external chunk buffer (see below) |
| detour | `TerrainScaleSetter` / `TerrainMaxScaleSetter` | `flatScale` / `maxScale` from the active profile |
| detour | `EcoGameGrid` | `[esi+44Ch]` `eco_size_x/y` pair |
| detour | `EcoGameBounds` | `cEcoGame` `PlayArea` mirror feeding the derived `PlayCell` fields |
| detour | `TerrainPhysicsFace` | Bullet `physicsFace` push |
| detour | `BuildMapBlockingF0Reader` | `f0` stride `shl ecx, 8..12` |
| detour | `MapBoundsTerrainBoundsStage` | terrain bounds-stage `mMapBounds` `[128,128]` pair → profile `(eco_side, eco_side)` |
| detour | `MapBoundsTerrainMipStage` | terrain mip-size `mMapBounds` pair → profile `(eco_side, eco_side)` terrain map dimensions |
| detour | `StampPageUnit` | `StampTheMaps` page unit `mulss xmm2, [0xD23738]` → profile `side_meters` |
| detour | `StampHalf` | `StampTheMaps` half extent `movss xmm7, [0xD037FC]` → profile `side_meters / 2` |
| detour | `StampAlignX` / `StampAlignY` | `StampTheMaps` `GetOrthoOffset` width arguments → profile `side_meters` |
| detour | `CreatePixelShaderCache` | `copyControlMapToHeightMap` `ps_3_0` substitution |
| data cell | `ControlExtentCell` (`0x00D23738`) | environment-scoped `2048.0f` → `side_meters` (ortho extents, terrain-page unit) |
| data cell | `StampHalfCell` (`0x00D037FC`) | environment-scoped `1024.0f` → `side_meters / 2` (half extent) |
| `imm32` | `FlatteningSlot730` | `[1.0, 0.0, 1/side, 0.5]` shader constant |
| `imm32` | `CameraConstrainTarget` | `cCameraControllerGlide` constraint (`CAMERA_CONSTRAIN_SCALE`) |

`hooks::install_region_engine_hooks` counts the patches it actually writes, so the loader report
in `win32_loader` cannot drift from the installed set. The batch is **24** patches: nine detours,
eleven mid-function stubs, two `imm32` operands and two environment-scoped data cells. Installation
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
`InitGame` it stores `[esi+0x3D4]` into `city_environment`, sets `city_environment_known`, and then
calls `on_city_environment_published` so the environment-scoped data cells follow the same
transition. `cEcoGame::Read` stores the loaded state's EGB environment in that field
(`0x005EDA99`..`0x005EDAA8`) and then calls `InitGame` (`0x005EDB32`), so the city instance publishes
the city environment (`0xE11F2425`, measured) and the region game publishes its own authored
environment (`0x6BEC5DFF`, measured). The emitted stub gate compares exactly these four words, which
makes it the machine-code copy of the same predicate; the two setter detours and the registry's
data sink call the Rust predicate directly. The region map view, which runs the same terrain
stages, therefore reads the retail `1024.0` flat/max scale, the retail `1 / (1 << mip)` stamp width,
the retail `[128,128]` terrain `MapBounds` pairs, the retail `copyControlMapToHeightMap` bytecode and
the restored retail dimension cells.

| Gate shape | Sites | Region map view |
| --- | --- | --- |
| per-instance (`cEcoGame` environment) | `EcoGameGrid`, `EcoGameBounds` | keeps retail `128×128` / `±1024` |
| process-wide, city-guarded | `TerrainScaleSetter`, `TerrainMaxScaleSetter`, `StampPageUnit`, `StampHalf`, `StampAlignX`, `StampAlignY`, `CreatePixelShaderCache`, `MapBoundsTerrainBoundsStage`, `MapBoundsTerrainMipStage`, `ControlExtentCell`, `StampHalfCell` | reads retail values |
| process-wide scalar value (no city guard) | `TerrainPhysicsFace`, `BuildMapBlockingF0Reader`, `FlatteningSlot730`, `CameraConstrainTarget` | still reads the city-scaled scalar word |

The four remaining ungated sites are deliberately process-wide: the physics face (`side / 4`), the
F0 stride and the flattening/camera shader slots are scalar values the loaded city's GPU and physics
pipeline consume, and the region map view was measured to keep working with them (see
[Runtime validation](#runtime-validation-4-km-8-km-32-km)). They are the last process-wide residuals;
a runtime region-view pass still has to prove no visible regression.

The added compare instructions and the data context callback grew the reviewed stub byte images;
every size is pinned by the byte-image tests in `tests/region_engine.rs`: `EcoGameGrid` 100 bytes,
`EcoGameBounds` 159, `StampPageUnit` 66, `StampHalf` 66, `StampAlignX`/`StampAlignY` 62,
`MapBoundsTerrainBoundsStage` 73, `MapBoundsTerrainMipStage` 75, `CreatePixelShaderCache` 74. Both
branches of every stub still pop the gate's `EAX`/`EFLAGS` (and the callback pops its own saved
`EAX`/`ECX`/`EDX`/`EFLAGS`) and replay the stolen retail bytes exactly when either level is false.
What stays unverifiable offline is ordering: the gate assumes the city's
`cEcoGame::Read`/`InitGame` runs before the terrain stages that consume it, which the runtime cold
start in the frame-contract plan has to measure.

#### Environment-scoped dimension cells and the frame write-back

The remaining frame defects are not code branches with a dimension operand: two retail **data
cells** define the world extent every terrain path reads, and the `cTerrainPage::StampTheMaps`
write-back derives its geometry from them.

| Value | Cell | Readers used by the frame path | Custom value |
| --- | --- | --- | --- |
| control-map extent / page unit / align width | `0x00D23738` (`2048.0f`) | `0x006824E3` / `0x00682501` ortho extents; `0x00C0A64E` page unit; `0x00C0A7DF` / `0x00C0A814` `GetOrthoOffset` widths | `side_meters` |
| half extent | `0x00D037FC` (`1024.0f`) | `0x00C0A68A` `mPosInRegion - half` lower-left; terrain-page base offset | `side_meters / 2` |

`region_engine/environment_cells.rs` owns the decision as a pure state machine:
`EnvironmentDataPatch::install` verifies the live pair against `2048.0f` / `1024.0f` and fails
closed on any mismatch (the installer reads the two cells through `ReadProcessMemory` before the
first `.text` byte, so a moved cell installs nothing at all), and `EnvironmentDataPatch::sync` writes
the pair only on a real context transition. A duplicate request is a no-op, which matters because
both the registry's data sink and the `cEcoGame::InitGame` context callback request the sync; a
region-map or vanilla context writes the verified retail pair back, so a custom city's extents can
never leak into a later vanilla session. `region_engine/hooks.rs` is the single caller that writes
the cells (through the shared page-protection owner) and refuses a second install.

The write-back geometry itself is gated at its three fixed-former sites, all verified byte-for-byte
against the live `10.3.6.0` image: `StampPageUnit` (`0x00C0A64E`, `f3 0f 59 15 38 37 d2 00`) scales
the page unit by the profile `side_meters`, `StampHalf` (`0x00C0A68A`,
`f3 0f 10 3d fc 37 d0 00`) moves the lower-left corner to `mPosInRegion - side / 2`, and
`StampAlignX`/`StampAlignY` (`0x00C0A7DF` / `0x00C0A814`, `d9 05 38 37 d2 00`) pass `side_meters` to
the two `GetOrthoOffset` calls. The retail `divss xmm0, [esp+50h]` stays untouched: it normalises the
write-back to `1 / (1 << mip)`, so the covered world width is `side_meters * (1 << mip) / (1 << mip)`
= `side_meters` instead of the fixed `2048 m` centre. The previous build overrode that divisor with
`divss xmm0, side_meters`, which is why `StampWidth` is now a verified-but-unpatched anchor rather
than an installed patch.

The cells and the write-back are checked by `tests/region_engine.rs`:
`environment_data_cells_fail_closed_and_track_the_city_context` covers the mismatched-anchor refusal,
the single write per transition, the duplicate-apply no-op and the retail restore;
`profile_mutations_republish_the_environment_cell_targets` covers the registry sink and the
region-map/pre-`InitGame` retail context; `stamp_write_back_seams_and_cells_match_the_checked_in_live_image_slice`
pins every authored RVA, prefix and emitted vanilla replay to
[`tests/fixtures/simcity-10.3.6.0-probe-slices.txt`](../../crates/simoder-d3d9/tests/fixtures/simcity-10.3.6.0-probe-slices.txt).

What still remains after this increment:

- **`[0x00D229EC] = -1024.0f`** is *not* read by `StampTheMaps`. The only live-image reference is a
  separate terrain-page vertex builder (`0x00C0BCF1`/`0x00C0BCF9`/`0x00C0BD01` loads
  `-1024.0f`/`1024.0f`/`2048.0f` together); it is not part of this patch set and its world-space
  vertex quad is a residual frame question. The `-1024` written back by `StampTheMaps` is the
  `[0x00D037FC]` half, which is covered.
- **The seven `cTerrainPage::StampTheMaps` call sites / winding** are not re-measured live: the
  covered world width and half extent are derived from the verified geometry, not observed in a
  rendered frame.
- **Compiled RenderScript resources** (`0x0469A3F7` groups) still carry retail `controlMap*`
  dimensions; the runtime `copyControlMapToHeightMap` substitution is the only resource-side fix.
- **The region map view while a custom city is active** must be exercised live, in particular the
  four ungated scalar sites and the twenty-odd terrain-page readers of the patched data cells.
- **Physics/collision read-back** (`UpdatePhysicsMap`) has not been re-measured against the widened
  data cells.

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
already-patched `f0` stride seam (`0x007E_FDD0`..`0x007E_FF53`) obtains its map from its receiver's
map table instead of the property. No third seam is installed for it.

## Dev-only runtime probe (`engine-hook-probe`)

A probe build (`--features engine-hook-probe`, off in every release profile) installs, beside the
24 bootstrap patches, one `cEcoGame::Read` entry/exit observer, one observer on the per-EcoMap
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
`ZONING_GRID_PROBE remove=c/d point=c/d poly=c/d update=c/d parcel=c/d inserts=… removals=… chunkSpan=min..max (calls/dispatched)`
where `c/d` is detour entries and entries that dispatched to the external buffer. The counters are
read-only observations: they never replace the retail path, and the summary is written to the loader
log from `region_engine::hooks` after the zoning-grid lock is released. The module is
`region_engine::zoning_grid_probe`; the feature must not be enabled in the shipped release build.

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
- The pixel-cache transform replaces the 740-byte `copyControlMapToHeightMap` slot with the 4-tap
  `float32` body (preserving the retail `CTAB`), rewrites `controlDecalPS` to `1 / side_meters` and
  `side_meters / 2`, and rewrites the twelve lot/overlay UV constants. The verified counts are
  exactly one decal and twelve UV sites; anything else is rejected.

The lane keeps `resource_bridge` as the single owner of resource substitution: it produces bytes
for the existing in-memory DBPF mount and adds no second registry or bridge. Retail `2048 m` mounts
remain byte-identical to the declared payloads. Offline proof lives in
`crates/simoder-d3d9/tests/surface_targets.rs`; live validation of a substituted compiled family in
a custom city is tracked in `.analysis/` and has not been performed yet.

### Verification provenance

The retail executable is **packed on disk**: its `.text` has an entropy of `8.0` and none of the
31 declared instruction prefixes appear in the file bytes, which is why `config.rs` pins a separate
`SUPPORTED_GAME_TEXT_SHA256` and `snapshot_loaded_module` reads live memory. Instruction-level
verification therefore uses the exported live code image produced in the `#31` qualification
(`simoder_export_game_code` artifact
`dc6b7f2ff7325ad131f8206cc235024ad88351a899c0913cc2fe16654c6493a1`, live `.text` at RVA
`0x1000`, size `0x8EC200`) disassembled with MSVC `dumpbin /disasm`.

That pass confirmed 24 of the then-26 declared prefixes byte-for-byte and corrected two that were wrong:
`ZoningGridPolyQuery` (`0x0046_0C10`) and `ZoningGridAddOrUpdateParcel` (`0x0046_1650`) open with
`push ebp; mov ebp, esp; and esp, -16`, not `sub esp, imm8`. Because `resolve_retail` fails closed
on any mismatch, the previous prefixes made the whole bootstrap installation abort.

The five write-back/data seams added later were verified against the decrypted live image
`.analysis/city-load-102/live-image2.bin` (SHA-256
`f48672523a467f63eb0057163a6baced00a03347cda544ff010fe5cd1923c365`, file offset = `va - 0x400000`,
image base `0x400000`): `StampPageUnit` `0x00C0A64E`, `StampAlignX` `0x00C0A7DF`, `StampAlignY`
`0x00C0A814` are unpatched retail instructions in that image; `StampHalf` `0x00C0A68A` is the stock
window recorded against the live unpatched process in `.analysis/issue31/STATUS.md` (the checked-in
image carries the previous engine's `imm32` redirect); `ControlExtentCell` `0x00D23738` =
`00 00 00 45` (`2048.0f`) and `StampHalfCell` `0x00D037FC` = `00 00 80 44` (`1024.0f`) are the
unpatched live data words. All are pinned in
[`tests/fixtures/simcity-10.3.6.0-probe-slices.txt`](../../crates/simoder-d3d9/tests/fixtures/simcity-10.3.6.0-probe-slices.txt).

### Verified but not patched (9 of 33 seams)

These seams are resolved and prefix-checked only. They leave the corresponding retail behaviour
untouched and must not be reported as installed.

| Seam | Why no patch is written |
| --- | --- |
| `TerrainSlot658` | the verified prefix is `push 292h` — a shader constant-buffer **slot id**, not a dimension, so it is city-size independent; the payload written into that slot is not traced here |
| `UpdatePhysicsMap` | `physicsFace / ecoSide` and `controlMap / physicsFace` divisors, both fed by patched scalars |
| `TerrainGfxFillFromProps` | `terrainScale` / `flatScale` property `0xB8F6B4CF` (settled through the scale-setter detours) |
| `CollisionAddTerrain` | Bullet `AddTerrain` call site in `cGraphicsGame::StartGame` |
| `ZoningGameInitCall` | `cZoningGame::Init` → `cZoningGrid::Init` call site (verification anchor) |
| `CombineEcomapsForActiveLayer` | slot `663` / textures `0..4` combination |
| `ControlExtentX` / `ControlExtentY` | the two `fld [0xD23738]` ortho readers; covered environment-scoped by `ControlExtentCell` (a code override would be a second owner and would leak the custom value into the region map view) |
| `StampWidth` | the retail `divss xmm0, [esp+50h]` normalises the write-back to `1 / (1 << mip)`; with `StampPageUnit` scaled to `side_meters` the covered world width is already `side_meters`, so overriding the divisor over-scaled the stamp |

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
for a custom profile and deterministically releases it, with oversized world-space AABB queries
clamped by `ExternalZoningGrid::query_rect_indices` instead of indexing outside the grid.

Dispatched: the five inner consumers are detours in the bootstrap batch (`PATCHED_SEAMS`, 22
patches). With no external buffer — every vanilla `2048 m` city — they forward the exact `thiscall`
to the retail trampolines, so the stock inline `7 × 7` chunk array at `[cZoningGrid + 0x00]` keeps
its fast path. The array base is `0x00`, not `0x14`: `49 × 36 = 1764 = 0x6E4` and the constructor
stores the walk terminator at `[esi + 0x6E4]` (`0x0086_0911`), while `+0x14` is the `begin` field
*inside* each 36-byte slot. The data model lives in `region_engine::zoning_grid`
(`ZoningChunkSlot`, `ZoningSlotRecord`, `ChunkSlotStore`, `RasterMasks`).

Recovered for `10.3.6.0` after this section was written:

- Out-of-range coordinates are folded by a **saturating clamp**, not by masking or modulo:
  `cell = clamp(trunc((c - origin) / step), 0, 6)` for writes (`0x0086_1794`, `cmp eax, 6`) and
  `0..7` for queries. Negative coordinates land in cell `0` instead of being rejected.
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

Measured live on retail `10.3.6.0` with the then-current 22-patch build (the release path now installs 24) (`ZONING_GRID_INNER_DISPATCH = true`,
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
- `PolyQuery` is **not** validated at its own detour entry: its counter stayed `0` on all three
  sizes while the internal poly query ran as the nested step of each dispatched `ParcelQuery`. The
  detour installation is covered by the byte-level tests, but a live multi-cell selection has not
  been exercised — the host desktop was locked, so mouse buttons never committed.
- RCI zoning, bulldoze, a parcel crossing a chunk boundary and an oversized/unplaced parcel are
  likewise still unvalidated; see [Still open](#still-open).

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

### Raster semantics

A retail insert fills the eight link words with `-1` (`memset32` at `0x008F_1C70`) and clips them by
subtraction from "fully occupied", so a record matches every non-zero query mask. The raster is
therefore a **conservative pre-filter** and the caller still applies the precise geometry test. The
Rust store keeps that initialization, which preserves query results; refining the masks with the
insert tables is a performance optimisation, not a correctness requirement.

### Still open

- Per-record raster mask refinement (the insert-table span arithmetic).
- The meaning of the first guest vector and of the two unused chunk words.
- Runtime validation of the mouse-driven scenarios remains open because the host desktop was
  locked: RCI zoning and bulldoze through the normal tools (only the insert/remove paths behind
  them were proved, through the city-reload parcel restore), a parcel crossing a chunk boundary,
  and an oversized/unplaced parcel.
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
retail vanilla replay). `crates/simoder-d3d9/tests/surface_targets.rs` covers the compiled
`0x0469A3F7` surface lane: the twelve-identity table and its pinned retail digests, rejection of an
unpinned payload, byte-exact RenderScript dimension/sampler rewriting for `4 km`, `8 km`, and
`32 km`, `UpdatePhysicsMap` stride divisibility, and the byte-exact pixel-cache slot, decal, and
twelve UV substitutions together with their fail-closed count checks. Its `resource_bridge`
unit tests keep the vanilla mount byte-identical and the mount fingerprint sensitive to every
substituted dimension. `crates/simoder-d3d9/src/region_engine/save_environments`
unit tests cover the observation-first scope order, the city-scoped and region-wide scans, and the
rule that only one unanimous environment is adopted. The `region_slots` and
`region_slot_assignment` unit tests cover the reserved predicate over `1026..=1041`, a preferred slot
being honoured, two identical preferences diverging, a reserved preference being remapped with its
reason, re-assignment reporting `Existing`, the `to_text`/`parse_text` round trip, and the same
request set in two orders producing the same map; `region_apply` tests cover applying a declaration
twice and releasing only a newly reserved slot on failure. `crates/simoder-mods/src/region_document.rs`
unit tests cover the `region.toon` schema, an absent document, an optional `preferredSlot`, an unknown
field, and a declaration rejected by validation (reserved environment, retail package).
`crates/simoder-d3d9/tests/region_declarations.rs` covers the startup pass with real mod directories:
a declaration applied and the sidecar written, a second startup reusing the slot without rewriting the
map, two mods with the same preference diverging and both applying, a malformed document reported
without blocking another mod, a corrupt sidecar applying nothing and being left intact, an
unrepresentable region id skipped, and a mod without a document logging `Debug` and writing nothing.
`crates/simoder-d3d9/src/base_bridge/bindings.rs` unit tests cover
the reload-draft owner/generation rejection, staging isolation, and per-owner cap;
`tests/ui_bridge_and_base_mods.rs` covers the publish/rollback transaction.
