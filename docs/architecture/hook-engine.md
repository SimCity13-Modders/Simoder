# Hook engine architecture

This document describes the layered architecture that installs and owns native hooks in
`Simoder.exe` 10.3.6.0. It is the engineering record behind the engine-hooks epic
 and the unified-engine task. See
[`hook-api.md`](hook-api.md) for the mod-facing capability and [`region-engine.md`](region-engine.md)
for the region-expansion consumer. `hooks/domains/clock.rs` and `hooks/domains/traffic.rs`
 expose verified `EAWebKit.dll` / `SimCity.exe` seams; generic `PointerSlot` and
`DataSlot` hooks are consumed by Luau mods via `api.hooks` and `api.time`, while high-frequency
native vehicle-tick mods share `SdHostExtV2` / `SdVehicleDtUpdateApi` (`ADR-0006`).

## Layers

1. **Registry and target layer** — `hooks/registry.rs`, `types.rs`, `targets.rs`, `global.rs`.
   Owns the owner model (`Loader`/`Base`/`Script`/`Native` origin + mod id + generation),
   multi-owner chains with no per-owner cap, deterministic ordering `(priority, load_rank, mod_id,
   registration order)` (the host does not configure load rank yet), keyed uniqueness `(owner,
   target, kind, key)`, generation takeover/adoption with rollback, a monotonic generation
   watermark (reset only by owner uninstall or failed-generation handback), fixed `__base`
   base/patch bootstrap records, and first-install/last-uninstall native target lifecycle.
   Registration mutations serialize on a registry mutation lock while the native
   install/uninstall call runs outside the registry state lock (a failed arm leaves the registry
   untouched); publishing a registration rebuilds only the affected target's snapshot in one scan. It
   delegates mechanics to an optional `TargetInstaller`; without one (staging and host tests)
   registrations are `Declared` and dispatch is exercised through a test backend. Mods name
   **targets** (`targets.rs`), which map build-pinned seams to verified call signatures
   (`thiscall`/`stdcall`/`cdecl`, argument/return shapes, stack pop) and fixed-base/loader-only
   policy. Pointer arguments are declared read-only and exposed opaquely. The ten loader-patched
   region entry seams are fixed base nodes: pre/post compose around them while override and block
   are refused. Only script mod capabilities receive `api.hooks`; loader/Base owners are reserved.

1a. **Invocation chain** — `hooks/chain.rs`, `frame.rs`, `layout.rs`, `value.rs`. Per-target
   immutable snapshots are published under a short `admin` mutex; the hot path is lock-free when
   no mod callbacks exist (one `has_mods` load), otherwise a brief `admin` lock clones the active
   snapshot `Arc` and callbacks run with no lock held. Publication and reader cloning share the
   lock, so retired snapshots are reclaimed only after every reader clone is dropped. A hooked
   call borrows a pooled per-thread invocation with inline argument storage, a fixed callback-slot
   table and a reusable fault vector; typed adapters pass a plain function pointer as the base
   body, so dispatch allocates no frame, base or handle objects in steady state. Pre runs
   before the selected body, post after; overrides replace the body while keeping pre/post, the
   last active override wins deterministically, and `next()` reaches lower overrides or the
   original. Invocation frames are per-thread (`GetReturn`, `GetArg`/`SetArg`, `block`, `next`,
   `GetFunction`). A failing pre callback rolls back argument/return and writable self-field
   mutations; post result is preserved on fault; override faults are recorded once with owner
   attribution and fail closed with the ABI neutral return, never falling back to the original.
   Self handles carry an invocation liveness flag and token that are revoked on callback return,
   so a retained Lua `self` cannot touch stale native memory and cannot authorize a forged
   `GetFunction` `this`; pointer arguments are opaque read-only tables and are refused as
   `GetFunction` arguments.

1b. **Language and native bindings** — `hooks_abi.rs` (shared target/record/value projection),
   `hooks_script_bridge.rs` (loader `SeamHooksHost` and callback adapter), `native_hooks.rs` plus
   `vm/native_hooks_js.rs` in `simoder-scripting` (language-neutral seam contract, invocation
   frame/token stack, QuickJS `simoder.hooks` v2), and `hooks_native.rs` plus
   `hooks_native_frame.rs` (optional `SimoderModule_SetHostHooksV1` delivery, C ABI frame
   accessors and bounded JSON metadata). Luau `api.hooks` is built on the same registry through
   `base_bridge/hook_luau.rs` and `base_bridge/hook_bindings.rs`. Script and native callbacks
   carry `OwnerOrigin::Script` or `OwnerOrigin::Native`; no binding owns ordering, policy or
   snapshots. TS/JS `self` handles are bound to an invocation token and revoked on return;
   native frames report only `self_present` and pointer-typed slots fail closed in both bindings.
   Luau `GetFunction` requires the live `self` handle for implicit-`this` targets; TS/JS and
   native V1 restrict it to receiver-free targets and reject pointer arguments.

2. **Seam catalogue** — `hooks/domains/region.rs` (the legacy `hooks/seams.rs` path re-exports it).
   The `RegionSeam` enum declares every qualified `SimCity.exe 10.3.6.0` seam as data:
   `retail_spec()` returns the verified `(rva, prefix)` pair, `is_procedure_entry()` selects the
   entry seams a `Pre`/`Post` hook can wrap, and `install_kind()` gives the registry classification
   (`EntryDetour` for a procedure entry, `OperandPatch` for every other seam). That kind is the
   registry record, not the bytes written: the region engine also installs non-entry seams as
   mid-function E9 stubs with their own stolen-byte prefix (e.g. `EcoGameBounds` at `0x001E_90C4`)
   and loader-owned entry detours (`TerrainRenderScriptInit`, `TerrainForestTopDownTextures`,
   `TerrainPageUpdate`) through its private trampoline/`E9` path; those entry detours keep
   `is_procedure_entry == false`, `SeamAbi::Unknown` and are recorded as loader-only patch records
   rather than mod-hookable base nodes.
   `PATCHED_SEAMS` lists the forty-four loader bootstrap patches;
   `ResolvedRegionSeams::resolve_retail` resolves the whole catalogue fail-closed against the
   loaded module's SHA-256. The count and the four installation shapes are pinned by
   `the_bootstrap_catalogue_matches_the_installed_batch` and
   `the_installed_batch_is_44_text_patches_and_no_retail_data_cell`; the newest mid-function/entry stubs are
   the profile-gated `CollisionAddTerrain` Bullet extents seam (see
   [region-engine.md](region-engine.md#the-physicsblocking-map)) and the compiled
   `CreateVertexShaderCache` terrain-vertex control-map seam and the runtime `D3DXCompileShader`
   grass-billboard compile site (see
   [region-engine.md](region-engine.md#shader-substitution-abi--verified)). A catalogue entry is not necessarily installed: verified-but-unpatched
   anchors (for example the `StampTheMaps` page-unit multiply `StampPageUnit` and the vertical
   height-span `maxScale` setter `TerrainMaxScaleSetter`, whose `2048.0f` span is the authored height
   contract rather than a city dimension) are resolved and
   prefix-checked so their retail behaviour is covered, but they stay out of `PATCHED_SEAMS` and
   must not be reported as installed. `hooks/domains/mod.rs` is where future `clock`, `ui` and
   `resources` catalogues land beside `region`.

3. **Target resolution and build policy** — `hooks/spec.rs`. A seam is expressed as a
   [`TargetSpec`] carrying ordered build [`TargetProfile`]s; each profile binds a
   [`BuildMatcher`] to a resolution chain evaluated by `simoder_core::resolve_symbol`. Resolution
   therefore reuses the verified strategies in `simoder-core` (verified RVA hint, unique masked
   signature, global-pointer signature, string-xref getter, hint-then-fallback) rather than
   re-implementing scanning.

4. **Mechanism primitives** — `win32_pointer_slot.rs` (vtable/IAT slot exchange),
   `win32_ods_hook.rs` (IAT patch for `OutputDebugString`), `win32_eawebkit_debuglog_hook.rs`
   (vtable slot for `EAWebKitClient::DebugLog`), `win32_detour_install.rs` (the single
   entry-detour writer: prologue relocation, sealed stock trampoline and `E9` install, plus
   fail-closed ownership-verified restore for legacy callers), `native_vehicle_hook.rs` (single
   owner of the vehicle `DtUpdate` vtable slot), `hooks/slot_hooks.rs` (clock pointer/data slots),
   and `region_engine/hooks.rs` (loader-owned E9 detours plus trampolines, with prologue relocation
   in `hooks/relocate.rs` and x86 length decoding in `hooks/x86_length.rs`). The typed shipped
   dispatchers live in `hooks/x86/{entry,adapters,fixed_adapters,free_adapters,installer}.rs`:
   fixed-base region entries target the adapter through the loader-owned `E9`; the three free
   entries receive a bootstrap-installed dormant adapter `E9` from `win32_detour_install` after the
   fixed-base batch is written. Runtime mod install/remove only verifies that bootstrap state (no
   code-byte write, no allocation, no restore; a re-pointed or reverted `E9` fails closed). These
   are the *how*; slot and entry mechanisms remain separate owners behind one target installer.

## Build policy

`resolve_target` classifies a loaded module against a spec in three tiers:

| Tier | Condition | Result |
| --- | --- | --- |
| `pinned` | a [`BuildMatcher::Pinned`] profile's SHA-256 matches the module | the declared chain (normally a verified RVA hint) is authoritative; `shifted == false` |
| `shifted` | no pinned SHA matches, but a [`BuildMatcher::Shifted`] profile resolves uniquely | resolved, `shifted == true`, so a caller can log the deviation |
| `unknown` | no profile matched, or none resolved uniquely | [`TargetError`]; the caller must refuse the whole batch |

A profile's chain is evaluated in order and the **first unique match** wins. Any absence or
ambiguity fails closed: `simoder_core::resolve_symbol` already returns `None` for a signature that
matches zero or more than one location, so a `shifted` build is accepted only when every required
seam is unambiguous.

The region catalogue declares only `pinned` profiles today, so live behaviour is unchanged;
`shifted` is exercised by tests and becomes reachable in production only when a domain module
authors a signature/fallback profile for a build it actually supports.

## How to add a seam

1. Add a variant to `RegionSeam` (in `hooks/domains/region.rs`) and its `retail_spec()` entry (a
   verified `(rva, prefix)` pair for the pinned `10.3.6.0` build, prefix length >= 5 bytes).
2. If the loader must patch it at bootstrap, append it to `PATCHED_SEAMS`. An installed procedure
   entry becomes a fixed `base` record owned by `__base`; a non-entry patch becomes a loader-only
   `patch` record.
3. If it is a procedure entry, add it to `is_procedure_entry()`; `install_kind()` and
   `target_spec()` are derived automatically.
4. To expose it to mods, add a `TargetDescriptor` (and any verified layout) in
   `hooks/targets.rs`, with its verified call signature, base policy and allowed kinds; then add
   descriptor/ABI tests.
5. `ResolvedRegionSeams::resolve_retail` and `hooks::spec` tests cover the new seam without any
   engine change — that invariant is asserted by `region_seam_specs_resolve_identically_to_the_direct_hint`.

A signature/fallback profile for a non-pinned build is added by authoring a
[`TargetProfile`] with [`BuildMatcher::Shifted`] and a unique-signature chain, then a test fixture
that resolves it (`shifted_profile_resolves_by_signature_when_no_pinned_sha_matches` is the
template).

## D3D9 device lane (loader-owned, not a seam)

The proxy's `d3d9.dll` surface also owns a COM-vtable lane that is deliberately **outside** the seam
catalogue: in `d3d9_frame.c` the production chunk renderer (`PRODUCTION_CHUNK_RENDERER` in
`device_proxy/mod.rs`, 19 slots) exchanges `IDirect3D9::CreateDevice` on the genuine factory the
proxy returned and then exchanges the device vtable's `Reset` (16), `Present` (17), `CreateTexture`
(23), `CreateRenderTarget` (28), `SetRenderTarget` (37), `Clear` (43), `SetViewport` (47),
`CreateStateBlock` (59), `EndStateBlock` (61), `SetTexture` (65), `DrawPrimitive` (81),
`DrawIndexedPrimitive` (82), `CreateVertexShader` (91), `SetVertexShader` (92),
`SetVertexShaderConstantF` (94), `CreatePixelShader` (106), `SetPixelShaderConstantF` (109) and
`IDirect3DStateBlock9::Apply` (state-block slot 5); the automation-host capture and the runtime-armed
render-capture seam (`diagnostic_seams`) layer on the same table. It is not a `RegionSeam` because there is no verified `SimCity.exe`
RVA to resolve: the objects are created by the system `d3d9.dll` at runtime and every address is
re-verified from the live vtable before a write. The slots are pinned at build time against the SDK
`IDirect3DDevice9Vtbl` layout, which the live game image cross-checks (`[ecx+1A8h]` in its shader
wrapper is slot 106, `CreatePixelShader`), together with the read-only getters the draw capture uses
to describe the frame (`GetRenderTarget` 38, `GetViewport` 48, `GetTexture` 64, `GetVertexShader` 93,
`GetPixelShader` 108).

Mechanically it is a consumer of the one pointer-slot owner
(`win32_pointer_slot::compare_exchange_pointer_slot`, through the frame-capture adapter's slot
registration in `win32_frame_capture.rs`), and it composes with the native frame-capture seam by
calling the slot value it found instead of a retail address it assumes. The adapter stores one
original per method, so a later presentation, render-target bind or texture creation chains that
callable and a second device composes with the first. Consequences for this document's invariants:
the lane adds no `PATCHED_SEAMS` entry and no `.text` patch (the bootstrap batch stays 44), it is not
hookable by a mod, and its own diagnostics live on the `simoder.frame` and `region-load` log sources rather than the
hook registry; a diagnostic mod may install a capture sink on the runtime-armed seam. Since the lane also forwards
`FAILED(result)` from `Present`, `Reset`, `CreateTexture`, `CreateRenderTarget` and the shader
creates to `region_engine::load_diagnostics::emit_dx_failure`
(`region-load stage=dx outcome=fail hresult=0x… reason=dx-resource-failure stage=… resource=…`),
observe-only (no COM calls or allocations in the proxy, `hr < 0` only, one line per key). The
seam-catalogue rules above still govern every `SimCity.exe` hook; the device lane is the precedent
for future runtime-created COM objects.

## Current boundary

- [`InstallKind`] defines the full six-kind vocabulary — `EntryDetour`, `OperandPatch`,
  `DataSlot`, `PointerSlot`, `IatSlot`, `VtableSlot` — and the resolution layer handles all of
  them: code/data kinds resolve to a [`ResolvedLocation::Address`], while the three slot kinds
  resolve to a [`ResolvedLocation::Slot`] (slot address plus the expected original target, verified
  by compare-and-exchange at install time). The region catalogue produces `EntryDetour` and
  `OperandPatch` records; the clock seam uses `PointerSlot`/`DataSlot`, and `DtUpdate` uses the
  `VtableSlot` owned by `native_vehicle_hook`. The slot exchange is wired for the clock and the
  vehicle vtable slot; other slot targets and `IatSlot` remain future work and fail closed.
- The memory primitives are consolidated behind `win32_memory`: one
  `VirtualProtect`/`VirtualAlloc` import surface and one W^X [`PageProtectGuard`].
- Mechanism ownership is split by site, not duplicated: the region engine owns the loader `E9`s
  and trampolines (each fixed-base `E9` points at a dormant typed adapter that
  fast-paths the loader hook and dispatches pre/body/post when mods exist); `win32_detour_install`
  is the single writer for the three free-entry adapters (`UpdatePhysicsMap`, `EntryLaneChoice`,
  SimCity clock callback), which the loader bootstrap installs once immediately after the
  fixed-base batch (one `E9` and one process-lifetime 4 KiB trampoline page per target; at most
  three pages, 12 KiB total). Runtime install/uninstall only verifies or disarms those dormant
  adapters: no code bytes are written or restored, the stock trampoline is never cleared, and a
  foreign or reverted `E9` fails closed with nothing overwritten. `native_vehicle_hook` remains the
  single owner of the `DtUpdate` vtable slot and chains mod hooks around the native subscribers and
  original; `slot_hooks` owns the clock pointer/data slots. Entry installs require the verified
  loader bootstrap batch; `clock.WTF.currentTime` and uncatalogued/unimplemented targets fail
  closed. TypeScript/JavaScript `simoder.hooks` v2 and the additive native `SetHostHooksV1` /
  `hooks.h` surface (delivered through the optional export before `PrepareV2`; Rust declarations in
  `Simoder-SDK/crates/simoder-abi/src/hooks.rs`) are implemented on top of the same registry.
  Custom hook events, `ModReloadDraft` hook staging and same-thread reentrant VM entry remain the
  next increments. The 0b x86 dispatch is compile-checked, host-simulated and live-verified on the
  retail 10.3.6.0 build for `clock.SimCity.appTimeCallback` (pre/post, remove/re-add),
  `cZoningGrid.Init` (pre) and `region.UpdatePhysicsMap` (post/base, cdecl six-argument ABI).
  `region.UpdatePhysicsMap` was initially classified as thiscall/zero-argument and crashed live at
  `0x00BEC1C8`; `84441b7` corrected the ABI to caller-cleaned cdecl with six stack words and the
  live re-test fired `physics-post` without a crash. `cTransportVehicle.EntryLaneChoice` is not
  live-verified: its catalog site stayed `isReady=false` and was never registered or dispatched;
  it remains deferred (same ABI family as the upstream `0x720a60` thiscall EAX/3-word function).
  `cZoningGrid.Shutdown`, free-entry override/block/`GetFunction`/remove-re-add for
  `UpdatePhysicsMap`, clean shutdown/restart, and the native/TS/JS binding paths are host-tested
  only. Live coverage, evidence and the remaining gaps are recorded in
  ignored investigation evidence and `CRASH-UPDATEPHYSICSMAP-20261217.md` (ignored working
  evidence).

- Beta script-function hooks (`simoder-scripting::hooks`: `HookChain`/`HookPolicyRegistry`) are a
  separate script hook model for Lua/TS script functions and are not reachable from `api.hooks`.
  The unwired `CrossVmHookHub` coordinator was removed by
  [ADR-0012](decisions/0012-host-built-mod-api-surface.md) (BND-06). Engine seam hooks have exactly
  one owner protocol and chain runtime
  in `hooks/{registry,chain}.rs`; TypeScript/JavaScript or native engine-seam bindings route onto
  that registry rather than add a third hook model.
- Domain modules exist: `hooks/domains/{clock, region, traffic}` holds per-domain seam catalogues,
  with `clock` (`EAWebKit.dll` time callback & `lastTime`) now implemented alongside `region` and
  `traffic`. A new domain lands as an additive module, never a change to the resolution engine.

## References

- `crates/simoder-core/src/binary_resolver.rs` — resolution strategies and fail-closed uniqueness.
- `docs/architecture/hook-api.md` — the mod-facing `api.hooks` capability.
- `docs/architecture/region-engine.md` — the bootstrap batch and loader-owned detour consumer.
- `crates/simoder-d3d9/src/hooks/x86/` — typed entry adapters, ABI table and target lifecycle.
- internal working repository: (epic), (registry), (post/override + relocation), (memory
  primitives), (unified engine).
