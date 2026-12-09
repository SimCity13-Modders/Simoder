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

### Verified but not patched (12 of 26 seams)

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
| `ZoningGridRemoveParcel`, `PointQuery`, `PolyQuery`, `AddOrUpdateParcel`, `ParcelQuery` | `cZoningGrid` inner dispatch — see the stage boundary below |
| `CombineEcomapsForActiveLayer` | slot `663` / textures `0..4` combination |

`PlayArea` bounds and slot `658` were listed in issue #32 item 4 as sites to "swap". They are
**verification anchors rather than missing patches**: their retail operands are not
dimension constants, and the values they consume are produced by the scalar sites this stage
already patches. This is a statement about the *operands*; the wider derivation chain
(`PlayCell = (max − min) / eco_size`, and the constant-buffer payload written into slot `658`)
is not traced by this crate, so a future profile that changes those derivations must revisit
these seams.

## `cZoningGrid` external chunk storage — stage boundary

Tracked as `MiamiCenter/Simoder#41` (stage 2, `blocked_by` #32).

`ZONING_GRID_INNER_DISPATCH` is `false` in this stage.

Provisioned: `cZoningGrid::Init` / `Shutdown` are detoured, so `ZoningGridManager` allocates an
external `(side_meters / 256 - 1)²` chunk buffer (`15×15` … `127×127 = 16 129` slots of 36 bytes)
for a custom profile and deterministically releases it, with oversized world-space AABB queries
clamped by `ExternalZoningGrid::query_rect_indices` instead of indexing outside the grid.

Deferred: the five inner consumers still execute their retail bodies over the stock inline
`7 × 7` chunk array at `[cZoningGrid + 0x14]`. The verified structural facts are that
`cZoningGrid::Shutdown` walks `0x31 = 49` slots with `add esi, 24h` and that `cLotParcel` stores
its `mChunkId`/`mSlot` as full 32-bit integers, so a `127 × 127` index space fits; **how**
out-of-range coordinates are folded into those 49 slots (clamp, mask, or quadrant selection) is
not traced here, and that is exactly why a faithful redirect cannot be inferred:

- `ZoningGridRemoveParcel` (`0x0086_0530`)
- `ZoningGridPointQuery` (`0x0086_05A0`)
- `ZoningGridPolyQuery` (`0x0086_0C10`)
- `ZoningGridAddOrUpdateParcel` (`0x0086_1650`)
- `ZoningGridParcelQuery` (`0x0086_20F0`)

Why this is not flipped yet — redirecting them faithfully needs retail facts that are not
recovered for `10.3.6.0`:

1. Chunk slot and free-list ABI (the `mSlots`/`mFreeSlots` intrusive lists inside each 36-byte
   chunk) that insertion/removal link through.
2. The six insert/query raster tables (`insertUp0/Up1/Down0/Down1`, `queryUp/Down`) used to
   rasterise a parcel's four corners into 64-bit quadrant masks; only development-build copies
   are known.
3. The quadrant/mask routing identity (`quadrant = (cellX % 2) | 2 * (cellY % 2)`,
   `bit = 1 << subY << (8 * subX)`) and its `mMaxParcelSize * 0.125` stride, which breaks if the
   chunk span changes while the query constants stay fixed.
4. The `mUnplacedParcels` oversized-parcel branch and its owner-destructor lifetime
   (`cZoningGame` dtor releases `mUnplacedParcels` slots outside `cZoningGrid`).
5. `ParcelQuery`'s hit-limit branch, which also touches `mChunks`/`mUnplacedParcels` directly.

A partial or re-derived implementation would silently corrupt parcel state, so the stage keeps
the retail bodies and reports the boundary instead. Consequence for mods: a custom-dimension citykeeps every non-zoning seam working, but its zoning parcels are still mapped through the vanilla
`7 × 7` chunk index. Flipping `ZONING_GRID_INNER_DISPATCH` (and updating this document plus
`tests/region_engine.rs::zoning_grid_inner_dispatch_is_explicitly_deferred`) is the acceptance
gate for the follow-up stage.

## Verification

`crates/simoder-d3d9/tests/region_engine.rs` covers profile validation, registry ownership and
capacity, `replace_owner_profiles` pruning/atomicity, RAII chunk allocation, seam fail-closed
resolution, RenderScript/`ps_3_0` validation, and byte-exact stub emission (including the
`CreatePixelShaderCache` register preservation). `crates/simoder-d3d9/src/base_bridge/bindings.rs` unit tests cover
the reload-draft owner/generation rejection, staging isolation, and per-owner cap;
`tests/ui_bridge_and_base_mods.rs` covers the publish/rollback transaction.
