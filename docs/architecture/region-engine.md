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

Region declarations are read at loader startup only: enabling a mod at runtime applies its declaration
on the next start. Removing a declaration does not release its stored slot, so a region keeps its
identity across runs.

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
| detour | `TerrainPhysicsFace` | Bullet `physicsFace` push |
| detour | `BuildMapBlockingF0Reader` | `f0` stride `shl ecx, 8..12` |
| detour | `StampWidth` | `StampTheMaps` `divss` width |
| detour | `CreatePixelShaderCache` | `copyControlMapToHeightMap` `ps_3_0` substitution |
| `imm32` | `StampHalf`, `ControlExtentX`, `ControlExtentY` | `stampHalf` / `controlExtent` operands |
| `imm32` | `FlatteningSlot730` | `[1.0, 0.0, 1/side, 0.5]` shader constant |
| `imm32` | `CameraConstrainTarget` | `cCameraControllerGlide` constraint (`CAMERA_CONSTRAIN_SCALE`) |

`hooks::install_region_engine_hooks` counts the patches it actually writes, so the loader report
in `win32_loader` cannot drift from the installed set. Installation is not transactional: a
mid-sequence failure keeps the already-written patches and a later attempt in the same process
fails closed with the partial count instead of rebuilding trampolines from redirected `.text`.

The `.text` writes are not atomic. The installer runs lazily from `Direct3DCreate9` /
`Direct3DCreate9Ex` on a live game thread, so the effective precondition is that the game has not
yet reached the patched terrain/zoning code paths (no city loaded), not that no game thread
exists. That assumption is recorded in the `write_detour_jump` `# Safety` section and belongs to
the runtime-validation stage.

`select_pixel_shader_bytecode` never dereferences the game-owned shader name: it reads exactly
`COPY_CONTROL_MAP_SHADER_NAME.len()` bytes through `win32_hook_util::read_bytes_exact` (address
floor plus `ReadProcessMemory`), and keeps the original bytecode for any unreadable or
non-matching name. The `CreatePixelShaderCache` stub preserves `EFLAGS`, `ECX` and `EDX` across
the flag test and the selector call, and restores `ESP` on both branches.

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

### Verification provenance

The retail executable is **packed on disk**: its `.text` has an entropy of `8.0` and none of the
26 declared prefixes appear in the file bytes, which is why `config.rs` pins a separate
`SUPPORTED_GAME_TEXT_SHA256` and `snapshot_loaded_module` reads live memory. Instruction-level
verification therefore uses the exported live code image produced in the `#31` qualification
(`simoder_export_game_code` artifact
`dc6b7f2ff7325ad131f8206cc235024ad88351a899c0913cc2fe16654c6493a1`, live `.text` at RVA
`0x1000`, size `0x8EC200`) disassembled with MSVC `dumpbin /disasm`.

That pass confirmed 24 of 26 declared prefixes byte-for-byte and corrected two that were wrong:
`ZoningGridPolyQuery` (`0x0046_0C10`) and `ZoningGridAddOrUpdateParcel` (`0x0046_1650`) open with
`push ebp; mov ebp, esp; and esp, -16`, not `sub esp, imm8`. Because `resolve_retail` fails closed
on any mismatch, the previous prefixes made the whole 14-patch installation abort.

### Verified but not patched (7 of 26 seams)

These seams are resolved and prefix-checked only. They leave the corresponding retail behaviour
untouched and must not be reported as installed.

| Seam | Why no patch is written |
| --- | --- |
| `EcoGameBounds` | the verified prefix is `fld dword ptr [edi]; fstp dword ptr [esi+434h]; add esp,0Ch` — a computed store with **no immediate operand**, so there is nothing to patch here; the patchable inputs of `PlayArea` are the `StampHalf`, `ControlExtentX/Y` and `TerrainScaleSetter`/`TerrainMaxScaleSetter` sites above |
| `TerrainSlot658` | the verified prefix is `push 292h` — a shader constant-buffer **slot id**, not a dimension, so it is city-size independent; the payload written into that slot is not traced here |
| `UpdatePhysicsMap` | `physicsFace / ecoSide` and `controlMap / physicsFace` divisors, both fed by patched scalars |
| `TerrainGfxFillFromProps` | `terrainScale` / `flatScale` property `0xB8F6B4CF` (settled through the scale-setter detours) |
| `CollisionAddTerrain` | Bullet `AddTerrain` call site in `cGraphicsGame::StartGame` |
| `ZoningGameInitCall` | `cZoningGame::Init` → `cZoningGrid::Init` call site (verification anchor) |
| `CombineEcomapsForActiveLayer` | slot `663` / textures `0..4` combination |

`PlayArea` bounds and slot `658` were listed in issue #32 item 4 as sites to "swap". They are
**verification anchors rather than missing patches**: their retail operands are not
dimension constants, and the values they consume are produced by the scalar sites this stage
already patches. This is a statement about the *operands*; the wider derivation chain
(`PlayCell = (max − min) / eco_size`, and the constant-buffer payload written into slot `658`)
is not traced by this crate, so a future profile that changes those derivations must revisit
these seams.

## `cZoningGrid` external chunk storage and consumer dispatch

Tracked as `MiamiCenter/Simoder#41` (stage 2 of #32); the dispatch is **active**.

`ZONING_GRID_INNER_DISPATCH` is `true`: every consumer detour consults
`global_zoning_grid_manager()` and runs the Rust body when an external buffer exists for the
instance, forwarding to the verified trampoline otherwise.

Provisioned: `cZoningGrid::Init` / `Shutdown` are detoured, so `ZoningGridManager` allocates an
external `(side_meters / 256 - 1)²` chunk buffer (`15×15` … `127×127 = 16 129` slots of 36 bytes)
for a custom profile and deterministically releases it, with oversized world-space AABB queries
clamped by `ExternalZoningGrid::query_rect_indices` instead of indexing outside the grid.

Dispatched: the five inner consumers are detours in the bootstrap batch (`PATCHED_SEAMS`, 19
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

Still not recovered: the six raster tables themselves — the available dump is code-only, so the
`0xD2BBC0`-family contents are inferred from `__allshl` call sites rather than read — and which
quadrant slot a given `(cellX & 1, cellZ & 1)` pair maps to.

Consumers that dispatch to the external buffer:

- `ZoningGridRemoveParcel` (`0x0086_0530`)
- `ZoningGridPointQuery` (`0x0086_05A0`)
- `ZoningGridPolyQuery` (`0x0086_0C10`)
- `ZoningGridAddOrUpdateParcel` (`0x0086_1650`)
- `ZoningGridParcelQuery` (`0x0086_20F0`)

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
- Runtime validation on `4 km`, `8 km`, and `32 km` cities: insert/remove, chunk-boundary movement,
  the three queries, an oversized parcel, save/load, and mod hot-reload.

## Verification

`crates/simoder-d3d9/tests/region_engine.rs` covers profile validation, registry ownership and
capacity, `replace_owner_profiles` pruning/atomicity, RAII chunk allocation, seam fail-closed
resolution, RenderScript/`ps_3_0` validation, and byte-exact stub emission (including the
`CreatePixelShaderCache` register preservation). `crates/simoder-d3d9/src/region_engine/save_environments`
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
