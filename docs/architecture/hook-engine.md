# Hook engine architecture

This document describes the layered architecture that installs and owns native hooks in
`Simoder.exe` 10.3.6.0. It is the engineering record behind the engine-hooks epic
(`MiamiCenter/Simoder#43`) and the unified-engine task (`#68`). See
[`hook-api.md`](hook-api.md) for the mod-facing capability and [`region-engine.md`](region-engine.md)
for the region-expansion consumer.

## Layers

1. **Policy registry** — `crates/simoder-d3d9/src/hooks/registry.rs`, `types.rs`, `global.rs`.
   Owns validation, per-seam ownership (one hook per seam), the `Pre`/`Post`/`Override`/`Patch`
   participation kinds, the per-mod budget, generation takeover, bootstrap recording, and
   rollback. It delegates mechanics to an optional `HookInstaller`; until the detour layer lands,
   registrations stay `Declared` and are never reported as live.

2. **Seam catalogue** — `hooks/domains/region.rs` (the legacy `hooks/seams.rs` path re-exports it).
   The `RegionSeam` enum declares every qualified `SimCity.exe 10.3.6.0` seam as data:
   `retail_spec()` returns the verified `(rva, prefix)` pair, `is_procedure_entry()` selects the
   entry seams a `Pre`/`Post` hook can wrap, and `install_kind()` gives the registry classification
   (`EntryDetour` for a procedure entry, `OperandPatch` for every other seam). That kind is the
   registry record, not the bytes written: the region engine also installs non-entry seams as
   mid-function E9 stubs with their own stolen-byte prefix (e.g. `EcoGameBounds` at `0x001E_90C4`).
   `PATCHED_SEAMS` lists the twenty-five loader bootstrap patches;
   `ResolvedRegionSeams::resolve_retail` resolves the whole catalogue fail-closed against the
   loaded module's SHA-256. A catalogue entry is not necessarily installed: verified-but-unpatched
   anchors (for example the `StampTheMaps` page-unit multiply `StampPageUnit`) are resolved and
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
   (vtable slot for `EAWebKitClient::DebugLog`), and `region_engine/hooks.rs` (E9 detours plus
   trampolines, with prologue relocation in `hooks/relocate.rs` and x86 length decoding in
   `hooks/x86_length.rs`). These are the *how*; they are not yet unified behind one installation
   kind (see the current-boundary note below).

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
2. If the loader must patch it at bootstrap, append it to `PATCHED_SEAMS`; the registry records it
   as a `Patch` record owned by `__base`.
3. If it is a procedure entry, add it to `is_procedure_entry()`; `install_kind()` and
   `target_spec()` are derived automatically.
4. `ResolvedRegionSeams::resolve_retail` and `hooks::spec` tests cover the new seam without any
   engine change — that invariant is asserted by `region_seam_specs_resolve_identically_to_the_direct_hint`.

A signature/fallback profile for a non-pinned build is added by authoring a
[`TargetProfile`] with [`BuildMatcher::Shifted`] and a unique-signature chain, then a test fixture
that resolves it (`shifted_profile_resolves_by_signature_when_no_pinned_sha_matches` is the
template).

## Current boundary

- [`InstallKind`] defines the full six-kind vocabulary — `EntryDetour`, `OperandPatch`,
  `DataSlot`, `PointerSlot`, `IatSlot`, `VtableSlot` — and the resolution layer handles all of
  them: code/data kinds resolve to a [`ResolvedLocation::Address`], while the three slot kinds
  resolve to a [`ResolvedLocation::Slot`] (slot address plus the expected original target, verified
  by compare-and-exchange at install time). The region catalogue produces only `EntryDetour` and
  `OperandPatch` (it writes no retail data cell); `DataSlot`, `PointerSlot`, `IatSlot` and
  `VtableSlot` are the mechanism primitives the cross-module seams will use. The installer dispatch
  that turns a `Slot` into a patched vtable/IAT pointer and the first cross-module seam
  (`EAWebKit.dll` clock, `#68`) are the next boundary.
- The memory primitives are consolidated behind `win32_memory` (`#61`): one
  `VirtualProtect`/`VirtualAlloc` import surface and one W^X [`PageProtectGuard`].
- Mechanism primitives are not yet routed through a single installation dispatcher; the region
  engine, IAT and vtable hooks each own their patch site directly. Unifying them behind
  `InstallKind` (turning a resolved [`ResolvedLocation::Slot`] into a patched pointer via
  compare-and-exchange) is the remaining `#68` increment, on top of the now-consolidated
  `win32_memory` primitives.
- Domain modules exist: `hooks/domains/{region, …}` holds per-domain seam catalogues, with
  `region` as the first. A new domain (e.g. the `clock` seam for `EAWebKit.dll`) lands as an
  additive module beside `region`, never a change to the resolution engine.
- The compiled-shader-cache stubs' selectors rewrite the compiled `ps_3_0` / `vs_3_0` `def`
  constants of the control-decal, data-view overlay and terrain control-map families from the
  process-owned profile scalars. That is a data/consumer extension of already-installed stubs, not a
  new mechanism: `region_engine::shader_constants` is the single owner of the byte transform and of
  the pixel/vertex name lists. Both cache wrappers are now covered — the pixel seam
  (`CreatePixelShaderCache`, `RVA 0x0014_8EBB`, `0x0042_24E0` → `+0x1A8`) and its vertex sibling
  (`CreateVertexShaderCache`, `RVA 0x0014_B8FB`, loader `0x0014_B7E0`, `0x0042_24B0` → `+0x16C`) —
  so the terrain vertex programs that compute the control-map UV are reachable (see
  `docs/architecture/region-engine.md` for what remains: the non-name-keyed create call sites and
  the unmatched cached vertex names).

## References

- `crates/simoder-core/src/binary_resolver.rs` — resolution strategies and fail-closed uniqueness.
- `docs/architecture/hook-api.md` — the mod-facing `api.hooks` capability.
- `docs/architecture/region-engine.md` — the bootstrap batch and detour consumer.
- Gitea: `#43` (epic), `#47` (registry), `#48` (post/override + relocation), `#61` (memory
  primitives), `#68` (unified engine).
