# ADR-0008: Native-8K OpenSCP runtime vs generic Simoder scaling

- **Status:** **Accepted** — the PO accepted the generic-scaling direction on 2026-12-18: generic
  Simoder scaling, no OpenSCP native-8K runtime adoption; native-8K data import deferred as
  recommended. D17–D20 were accepted ~13:40. Documentation-only: no runtime code changes in this
  ADR; implementation status is cited per item.
  **Amendment 2026-12-24:** the speculative CS-1 layer-streaming skeleton (Decision item 3) was
  removed because no production lane consumed it (HYG-01); chunked page-atlas streaming is not
  implemented. Re-evaluation trigger: an approved chunked-layer design that names a production
  consumer and its VRAM/performance acceptance criteria.
- **Date:** 2026-12-18
- **Tracks:** the strategic scaling decision; relates to the region format/framework, layer-variant,
  8 km scaling, renderer and chunk-streaming workstreams; continues the shader/VS work tracked
  through the ghost, 8K scaling and layer-probe workstreams.
- **Supersedes nothing.** It records the accepted answer to the strategic question and dispositions
  its VS, RT-convention and data-import items; the PO decisions, accepted and remaining, are listed
  under "PO decisions — accepted and remaining".
- **Evidence baseline (2026-12-18):** ignored investigation evidence is uncommitted and mutable, so
  revisions/dates are named where used. OpenSCP facts use the pinned OpenSCP checkout at `0a5b3f8`
  and the 2026-12-12 OpenSCP findings. PO decisions D1–D5 (2026-12-18 ~13:15) and **PO D17–D20**
  (2026-12-18 ~13:40), `MOD-RESOURCE-API.md` **Revision 3 / v2** (2026-12-18; it predates the
  D17–D20 acceptance and does not itself record it), `SAVE-FOOTPRINT-ADDENDUM.md` (2026-12-18),
  `OVERLAY-INVENTORY.md` (Revision 2, 2026-12-18), and the D17–D20 next-step plans (E1/registry vs
  E3 feasibility; D20 PoC plan) are the evidence baseline.

## Context

### What "native 8K" actually is

OpenSCP's native-8K path is a **map generator plus its own D3D9 runtime**, not a scaling mode for an
existing or imported map. The generator (public `fluffy-open-scp` repository, `crates/sc-map/src/native_8k/`,
contract `openscp.native-8k/2026-12-13-r11`) builds an 8192 × 8192 m city with 512 × 512 simulation
fields (16 m cells) from an editor project. SCMOD publication embeds `payload/runtime/d3d9.dll` and
`payload/runtime/OpenSCP-map-runtime.ini` under `org.openscp.native-8k`; the installer binds them to
`SimCity/d3d9.dll` and `SimCity/OpenSCP-map-runtime.ini` (R11 x86 runtime SHA-256
`266b7278…46880`; OpenSCP `crates/scmod-install/src/native_8k.rs` and
`crates/sc-map/src/native_8k/README.md`).

The runtime is itself a D3D9 proxy: it hooks `IDirect3D9::CreateDevice` and the device vtable's
`CreatePixelShader`/`SetPixelShader`, lazily compiles "8K twin" shaders, and swaps them only while
the authored 8K city is active. Its contour rewrite changes `world/2048 + 0.5` and the `±1024` clip
to `world/16 + textureSize/2 - 0.5` with a `±textureSize * 8` clip, reserving unused `r31`/`c223`,
preserving CTAB/slots and rejecting repeat application (`native_8k/dataview.rs`,
ignored investigation evidence §2.3–2.4). It requests 1024² height/normal targets and retains
512² physics/control grids (`native_8k/README.md`). The rewrite is pixel-shader only: no
vertex-shader rewrite exists in the native-8K generator or runtime, because the map is produced from
scratch by OpenSCP's pipeline rather than adapted from a 2048 m save (ignored investigation evidence
§2.4).

### Why the native-8K runtime cannot coexist with Simoder

1. **One `d3d9.dll` slot, two proxies.** Simoder's production distribution is one integrated x86
   `d3d9.dll` ([release hygiene](../release-hygiene.md)): the production D3D9 device proxy, the hook
   engine/seams, the region engine and the mod host all live in that module. The native-8K installer
   replaces `SimCity/d3d9.dll` with the OpenSCP runtime. Choosing that runtime means removing Simoder;
   running both would require merging two device proxies and two shader owners, which is neither
   supported nor testable in our evidence.
2. **Same shader families, two owners.** Simoder's compiled `0x0469A3F7` lane already owns the r7
   five-program transform (the retail stamp plus four contour pixel programs) in
   `resource_bridge::surface_terrain_lod`: it emits pinned r7 bodies, is profile-independent because
   the contour mapping reads the runtime `mTextureSize`, and rejects an already-r7 payload so exactly
   one owner transforms it ([r7 far-LOD programs](../region-engine.md#r7-far-lod-terrain-programs-0x40212004)).
   Simoder reserves PS `c218..c222` and leaves `c223` untouched for r7 contour; its VS lanes reserve
   `c254`/`c255`
   ([spare-uniform lane](../region-engine.md#worlduv-spare-uniform-lane),
   [universal creation-time transform](../region-engine.md#unified-100-chunk-based-d3d9-renderer-chunk_renderer--device_proxy)).
   OpenSCP's runtime reserves `r31`/`c223` and patches the same contour programs at device level.
   Running both would double-patch the same bytecode, collide on reserved registers and race the
   twin cache against mount-time substitution; our resource lane deliberately fails closed on
   pre-patched payloads.
3. **The useful part is already ported; the claimed VS gap is not in their runtime.** Simoder's data
   lane carries the same upstream family: the seventeen RenderScript render-target side rewrites,
   `copyControlMapToHeightMap`, sampler `s14` and decal/lot UV constants
   ([compiled surface resources](../region-engine.md#compiled-surface-resources-0x0469a3f7-binary-lane)),
   the r7 five-program far-LOD transform, and per-city spare-uniform plus creation-time `vs_3_0`/
   `ps_3_0` retargeting (reserved banks `c254`/`c255` and `c218..c222`; 52 world-UV PS sites
   (13 programs × 4 instances) + 4 world-clip sites and 176 VS programs verified offline across the
   four quality instances). "Native-8K does not patch VS" is therefore not a capability to import:
   their generated map never needs retail-VS retargeting, while Simoder's generic VS lane covers
   arbitrary authored/imported cities without their proxy.
4. **Gate ownership would sit outside Simoder's contract.** Simoder uses two documented gates.
   **Runtime** shader/terrain seams (for example the universal creation-time `CreateVertexShader`/
   `CreatePixelShader` retarget, the shadow-VS override and the region UV/path seams) use the
   two-level city gate, with the four regional terrain seams (`TerrainHeightRtSide`,
   `TerrainNormalRtSide`, `CollisionAddTerrain`, `TerrainRegionGridScale`) as documented profile-level
   exceptions: while a custom profile remains selected during the region map view or a Vanilla
   `2048 m` city, they keep the profile values ([two-level custom-dimension
   gate](../region-engine.md#two-level-custom-dimension-gate)). **Mount-time compiled resource
   substitutions** — r7 five-program, 17-target RenderScript, pixel cache and compiled spare-uniform
   payloads — are **profile-gated**: substitution happens at mount only while a non-vanilla
   `CityDimensionProfile` is active, and a vanilla `2048 m` mount copies every declared payload
   verbatim ([compiled surface resources](../region-engine.md#compiled-surface-resources-0x0469a3f7-binary-lane);
   [r7 far-LOD programs](../region-engine.md#r7-far-lod-terrain-programs-0x40212004); `surface_targets.rs`
   lines 22–23/35; `region-engine.md` lines 2820–2826/2927–2929). OpenSCP's runtime relies on its own
   documented active-map gate and a device twin cache; although OpenSCP documents that gate, it would
   add a second gate outside Simoder's diagnostics and replay contract.

## Decision (accepted by the PO, 2026-12-18)

**Simoder does not adopt the OpenSCP native-8K runtime and does not "hand-scale" a 2 km map. It
scales the runtime and data by the declared city side, with one profile and one owner per layer and
shader family.** The PO accepted this direction on 2026-12-18; the numbered commitments below
are the accepted technical direction, and the open follow-ups are listed under "PO decisions —
accepted and remaining".

1. **One profile derives data, UV, density and render targets.** `CityDimensionProfile` (side
   `2048..=32768 m`) derives `eco_side = side / 16`, `f0_side = side / 8`, `height_rt_side = side / 8`
   and `physics_face` (linear scaling of 256, capped at the measured-working 2048), while
   `layer_resolutions` is the single render-target policy. Authored data rasters use one
   8 m/px density family (`RasterFamily`, `RASTER_POLICY_VERSION = 1`); the loader never rescales
   authored data (ADR-0004). The quality anchor is Vanilla's 2 m/px control/grass and 1 m/px roadbed
   through 8 km; the decal family matches control through 8 km; `MAX_LAYER_RT_SIDE = 8192` clamps
   with a named log. Per-city `layerVariant` defaults by side (`quality` 2/4 km, `balanced`
   8/16 km, `minimal` 32 km; v1 authored extent classes are `{2048, 4096, 8192, 32768}` m, so 16 km is
   a policy row prepared for a future class), an explicit declaration wins, formats stay 4 B/px, and a
   default 1024 MiB VRAM budget falls back to Vanilla with a WARN instead of failing the load
   ([layer-resolution policy](../region-engine.md#layer-resolution-policy)).
2. **Simoder's lanes own the shader and resource rewrites, not an external proxy.** Mount-time
   spare-uniform retargeting (: `c254`/`c255`; terrain, grass-billboard and ground-decal
   world→UV), the r7 far-LOD five-program transform, RenderScript/target-side/s14/copy-control/
   decal-UV transforms, the universal creation-time `vs_3_0`/`ps_3_0` transform (`c218..c222`, `c223`
   kept for r7) and the shadow-VS identity override all live in the production device proxy /
   resource lane. The **runtime** shader/terrain seams use the two-level city gate, with the four
   regional terrain seams listed in Context item 4 as documented profile-level exceptions. The
   **mount-time compiled resource substitutions** (r7, 17-target RenderScript, pixel cache, compiled
   spare-uniform payloads) are **profile-gated** (active non-vanilla profile only; a vanilla `2048 m`
   mount copies declared payloads verbatim) and idempotent for already-retargeted programs while
   rejecting pre-patched payloads.
3. **Chunk-ready contracts are frozen now; streaming is not claimed yet.** The native page lattice
   is `2048 m` = `128 × 128` EcoMap cells at 16 m/cell; the production proxy drives the `256 m`
   chunk renderer and per-family page tables (control/decal/grass/road) while reserving PS
   `c218..c222` (`c223` for r7 contour), VS `c250..c255` and samplers `s7/s8/s9`. Chunked
   page-atlas streaming is not implemented: the earlier pure-CPU CS-1 skeleton
   (`LayerStreamingPolicy`/`LayerPageGrid`/`PageAtlas`, `layer-streaming` feature) was removed as
   speculative on 2026-12-24 because no production lane consumed its plan (HYG-01). Future
   overlay/page work must keep the existing world→UV contracts in
   [region-engine.md](../region-engine.md) and the reserved banks.
4. **City overlays and custom resource maps are Simoder's own contracts, not a runtime
   swap.** Overlay data is full-extent at 16 m/cell for 2/4/8/16 km; the 2 km-centre render symptom
   is a stage-1 fix (see open items), and custom-map persistence/API is the stage-2 design in
   `MOD-RESOURCE-API.md` Revision 3/v2 (2026-12-18) with the save/footprint evidence in
   `SAVE-FOOTPRINT-ADDENDUM.md` (2026-12-18). PO D1–D5 direction is set (D1 simulation
   influence must be possible; D2 footprint/feed; D3 separate `layers.toml`, rendering out; D4
   game-save-first; D5: the PROP workstream owns read/write and this workstream consumes it); this ADR does not re-open
   those directions or default to sidecar-first persistence. The stage-2 direction (D1–D5,
   D17–D20) is accepted; the Option B owner split/D9 and first-slice scope remain open under PO item 2.
5. **Native-8K data import is a separate, optional data-only question, not part of the runtime
   direction.** It may be evaluated only as a data-source/schema compatibility question —
   OpenSCP-generated map data consumed through Simoder's formats and raw-resource contracts, never
   their `d3d9.dll`. The shader recipe it relies on is already in our lanes, so no runtime dependency
   is implied. It is deferred as recommended until the chunked-layer workstream delivers and the PO asks for
   OpenSCP-generated maps in Simoder; this disposition does not alter the runtime decision.

### Rejected alternatives

- **Adopt or layer the OpenSCP native-8K runtime:** rejected — one `d3d9.dll` slot, two shader
  owners, two device proxies (Context above).
- **Adopt native-8K render-target sizes as the 8 km default** (1024² height/normal, 512²
  physics/control): rejected as default. Height/normal 1024² at 8 km already matches our
   `height_rt_side = side / 8`; but 512² control/physics is 16 m/px, 8× coarser than the
   Vanilla-density anchor (4096² control at 8 km quality/balanced, `physics_face` 1024 at 8 km) and
   would regress the roadbed/embankment masks that the layer-resolution policy fixed. Memory is
   managed by the layer-variant budget (`balanced` 507.3 MiB and `minimal` 106.3 MiB full 8 km
   17-record sets at 4 B/px) and later by chunking. A lower-than-minimal profile would be a new variant with its own measurements and
  PO approval, not an imported runtime convention.
- **Manual 2→8 km upscaling:** rejected — authored data is never rescaled by the loader (ADR-0004);
  data, UV and RT sides all derive from the declared city side.

### Consequences

- **One owner per lane.** Simoder keeps ownership of the 17-target/RenderScript family, r7 far-LOD,
  spare-uniform/universal VS/PS retargeting and the chunk-ready page/constant contract; changes to
  OpenSCP's native-8K shader recipe must be ported into these lanes, not installed as a second runtime.
- **No `d3d9.dll` dependency on OpenSCP.** The distribution stays one integrated x86 `d3d9.dll`; users
  do not install the OpenSCP runtime or `OpenSCP-map-runtime.ini` to use custom city sizes.
- **OpenSCP r7 packages must declare retail payloads.** The single-owner rule rejects pre-r7
  payloads; native-8K data can enter only as data/schema, never as a pre-transformed runtime payload.
- **16/32 km stay gated/blocked** by the 128 MiB state-resize cap and (at 32 km) the 1024 MiB VRAM
  budget; lifting either is a separate PO/architecture decision. Chunked layer streaming alone would
  not raise the state-resize cap.
- **Follow-up obligations remain separate.** stage-1 overlay/UV fixes, stage-2 API/persistence
   (host primitive + Base API; D9; **D17–D20 accepted direction**, with implementation/feasibility in
   the E1/registry-vs-E3 feasibility work and the D20 PoC plan), seam B and future chunked-layer
   streaming slices are owner-routed work; the PO's acceptance of the direction does not approve
   their implementation.
- **Budgets stay explicit gates.** Default 1024 MiB layer budget with Vanilla fallback; explicit 32 km
  `quality` (2041.2 MiB full set) falls back; a lower-than-minimal RT profile would need a new
  variant with its own measurements.

## Proven vs unproven/open

### Proven

- **4/8 km custom pipeline:** 4/8 km live load/finalize and 8 km live runs/captures for the
  UV/decal/roadbed and paired height/normal RTT work (the H6/H7 seams are live-verified on 8 km
  *East Shore*); and 4/8/32 km city load, external zoning-grid dispatch and save/reload runtime
  validation (32 km with `physics_face = 2048`, `controlRt = 4096`; the linear 4096 value crashes,
  hence the cap) ([runtime validation](../region-engine.md#runtime-validation-4-km-8-km-32-km),
  [r7 far-LOD programs](../region-engine.md#r7-far-lod-terrain-programs-0x40212004)).
- **Side/variant policy:** 4/8/16/32 km derivation, clamps, variants, budgets and tests in
  `region_profile`/`layer_resolutions`; by-side default variant accepted 2026-12-15.
- **Shader/resource coverage (offline):** r7 five-program rewrite on all four retail quality
  instances with pinned fingerprints and single-owner rejection of pre-patched payloads; universal
  transform inventory across 2,376 PS / 6,781 VS programs with 52 world-UV PS sites (13 programs ×
  4 instances) plus 4 world-clip sites and 176 VS programs retargeted, with 0 SM 3.0 legality
  errors; reserved banks verified free offline (PS `c218..c222`, samplers `s7..s9`; `c223` rejected
  for VS because six programs per instance read it).
- **Chunk-ready seams:** `256 m` chunks / `2048 m` pages, page tables and reserved constants (the
  speculative CS-1 layer-streaming skeleton was removed on 2026-12-24; no page-atlas streaming is in
  the tree).
- **Overlay data and saves (built-in maps):** data contract full-extent at 16 m/cell for 2/4/8/16 km
  (16 km is a policy row with `2048²` mask class); deposit masks authored `1024²` (2/4/8 km) or
  `4096²` (32 km), resampled `2×2 sum/4` to `eco_side`. verified 8 km saves carry all 35/36
  maps at `512²` (raw ≈36.75–37.80 MB) and 128² border cells persist (border 512/512; non-uniform
  corners); 2/4/16 km save/edge, 16/32 km bootstrap and custom maps remain open
  (2026-12-18 evidence;
  `OVERLAY-INVENTORY.md` §0/§3.3, Rev 2).
- **Measured VRAM (partial):** an 8 km `balanced` run bound 107.4 MiB of distinct A8R8G8B8 render
  targets (139.7 MiB companion); draw capture confirmed live 4096² RTs (3 × 192 MiB) and 3×1024²
  R32F height/normal targets (12 MiB). The full 17-record set figures (507.3 MiB for 8 km `balanced`;
  747.3 MiB for 8 km `quality`) are not directly verified: the diagnostic capture (formerly
  `rt-dump`) caps at 64 MiB/surface and
  128 MiB/frame, refuses R32F/A16B16G16R16F/D24S8 and 8192², exhausts its 16-target budget on
  menu/scene targets before the 4096² control family bound at city init, and never dumps mips
  (ignored investigation evidence, 2026-12-15).

### Unproven / open

- **16 km:** not a v1 authored extent class (`{2048, 4096, 8192, 32768}` m; `region-mods.md`); the
  policy table defines it (`2048²` mask class, `balanced` 558.3 MiB full set) but there is no live
  validation. A region-state resize at `eco_side = 1024` needs ≈132 MiB for the 33-map authored
  bootstrap state (35/36-map saved states ≈144 MB raw; `SAVE-FOOTPRINT-ADDENDUM.md` §1.5), above the
  128 MiB `MAX_RESIZED_STATE_BYTES` cap (`simoder-formats::region_city_state::resize.rs:40`, re-used
  by `resource_bridge::region_bootstrap.rs:49`), so the overlay fails closed to authored bytes
  (warning; the package mounts unchanged). Full 16 km is open.
- **32 km full custom layers:** load/finalize/zoning was demonstrated (runtime validation), but
  the current authored-region EGB/overlay path cannot resize the site-0 state to `eco_side = 2048`
  (≈528 MiB for the 33-map authored state; ≈576 MB for 35/36-map saved states; both > 128 MiB cap →
  warning, package mounted unchanged, authored layout + retail fallback), and explicit `quality` at
  32 km (2041.2 MiB full set) exceeds the 1024 MiB budget and falls back to Vanilla. The immediate
  blockers are the state-resize cap and VRAM budget, not only layer streaming: chunked layer
  streaming does not itself raise the state-resize cap. Full 32 km overlays need an explicit gate,
  a higher state budget/alternative overlay-state path, and/or chunked/streamed layers (Q9;
  `OVERLAY-INVENTORY.md` §4 R8, §3.3, §6.3, §10.4 Q9, Rev 2).
- **City overlays:** stage-1 first slice implemented offline on 2026-12-18: the R2 `combinedContourMapRT` split to `ecoSide` (`combinedEcoMapRT` keeps the
  decal side) with `LayerResolutions::contour_rt_side`, compiled RenderScript RT table, UTF-8
  `combinedContourMap` token and `layer-resolutions contour=` updated, plus budget/test/doc updates.
  Full-city visual coverage is **not live-verified**; the PO game stays untouched and the live pass
  runs after it closes. The 2 km-centre symptom is multi-source; evidence status per
  `OVERLAY-INVENTORY.md` §4 (Rev 2, 2026-12-18):
  - **Evidenced mechanisms:** **R1** retail contour clip/UV (`±1024` / `/2048`), fixed by r7 only when
    the compiled `0x0469A3F7` surface lane and `simoder.retail-surface` carrier are mounted; **R7**
    that activation dependency (PO run's activation is Q4); **R5** `EcoGameBounds` widens the mirror
    for its consumers; **R6** residual ±1024 sites in wind arrows, UnitZones rings and building bars
    (outside the contour lane); **R8** 16/32 km static/bootstrap limits.
  - **Risk to test (not a confirmed cause):** **R9** (region page writeback) is a border/isolation risk
    [H] that must be covered by the planned isolation tests (`OVERLAY-INVENTORY.md` §8.3/§9.4; stage-1
    design input); stage 1 is design-only.
  - **R2 (implemented offline, live pending):** `combinedContourMapRT` was sized by the decal policy
    (`4096` at 8 km quality) while r7/upstream expect `ecoSide` (`512` = 16 m/cell, `mTextureSize`
    follows the RT side). The first slice splits it and logs `contour=512`; live A/B must confirm
    full-city extent/density.
  - **Remaining live probes:** **R3** `combineEcoMapsForLayers` producer constants `1/8192` and
    `1/2048` (the retail authored payload already carries `1/8192` near the node; probe the runtime
    graph); **R4** sticky data-view half-span cache at `0x830800` (load 2 km then 8 km); plus the
    `REGION_UV skipped` initial-mount race — the fingerprint includes spare-uniform readiness and
    remounts after the deferred upload; the live log must show `REGION_UV mounted`/`source=city-scope`
    or the upload/remount path failed. See §4.2 for confirmed vs unknown and §10.4 for Q1–Q12.
  - **Stage 2, design only — no implementation or live verification:** `MOD-RESOURCE-API.md`
    **Revision 3 / v2** (2026-12-18; it predates the D17–D20 acceptance and does not itself
    record it) recommends Option B: thin pure-CPU Simoder host `simoder-layers` + Simoder Base
    `resource-layers`/`api.layers` + mod-owned gameplay; host placement is open **D9**. PO **D1–D5
     direction is set** (D1 simulation influence must be possible; D2 footprint/feed; D3 `layers.toml`,
     rendering out; D4 game-save-first; D5: the PROP workstream owns read/write and consumes it), and **D17–D20
    were accepted at ~13:40**:
    - **D17 (E1/EGB custom-map route, registry, fallback) — accepted direction.** E2 (appending extra
      EGB records) stays ruled out; do not repurpose `E3BFCDDD`/`9730F3B6`/`E38DE978`. **E1**
      (`MapEntry 40E0C200:<id>` + loader-owned entry registry) only after proof of injection, safe
      active-city write and round-trip; **E3 sidecar** remains the path until E1 is proven; built-ins
      never use sidecar. E1 details still to define: ID namespace, registry surviving mod-disable,
      per-rule 8-map cap, safe write preserving 35/36 IDs/count/sums/`map_version`/tail.
    - **D18 (sidecar policy/UX) — accepted.** Until E1: explicit warning/approval,
      `persistence="sidecar"` or auto-fallback with diagnostics, strict base/city binding,
      fail-closed, user note that state is not in the game save, reset, no silent fallback; **65535
      preservation remains to be decided** (with D7/D8 value-range policy).
    - **D19 (per-instance PROP scope) — option A.** The PROP workstream supports per-instance live read/write/override
      (`scope="instance"`, `instance=buildingRef`), required for location-dependent effects
       (fertile soil / water tower); B-prime only as fallback if it rejects option A.
    - **D20 (first seam-B target / PoC) — WaterTower + Sanitizer.** PO PoC suggestion: **WaterTower**
      +10% output/efficiency at +15% upkeep; **Sanitizer** returns water to the ground as well as to
       the pipes; PROP/native mapping and per-instance (D19 A) acceptance plan are in the D20 PoC plan —
      formulas are not guessed.
     **Next steps:** the D20 PoC plan and the E1/registry-vs-E3 feasibility work. Real
    v20 map counts are base **35**, +addons=18 → **36** (33 = v17/scripts `257365692`). D3 is closed
    and D6 confirmed; open items are **D9**, **D7/D8** (mismatch/value-range/rollback incl. **65535
    preservation**; fallback crash durability), **D10–D16**, the first-slice A/B/C scope, and the
     plans. D17–D20 are accepted direction, not open choices. The PROP workstream remains the sole PROP
     owner: its scope is full PROP read/write (currently a scalar-float implementation), not
    scalar-only. No EGB custom-map backend should be built before E1 proof.
- **Chunk streaming:** feasibility (ignored investigation evidence,
  2026-12-13) is conditional for stage B, high-risk for C and unsupported by current evidence for
  disk streaming/D; a 128×128 region is many cities, so per-city VRAM is driven by the 32 km
  single-city ceiling, not region size. No page-atlas streaming is in the tree: the speculative CS-1
  skeleton was removed on 2026-12-24 (HYG-01). The chunk renderer's camera feed, per-chunk producer
  pass redirection, `s7/s8/s9` consumer emission and coarse fallback population are staged next.
- **Native-8K data import:** not evaluated or implemented; deferred as a separate optional data-only
  question (does not affect the accepted runtime direction).
- **Live enumeration of every universal retarget:** offline coverage is complete over the four
  quality instances; r7's five-program substitution and the universal retargets are not enumerated
  per family in a live run — live confirmation relies on the production proxy logs and captures
  (the paired height/normal RTT and F0 seams are the live-verified parts).

## PO decisions — accepted and remaining

**Already accepted by the PO:** the generic-scaling direction on 2026-12-18 (generic Simoder scaling with the
existing shader/resource lanes, **no OpenSCP native-8K runtime adoption**; native-8K data import
deferred as recommended), plus D17–D20 at ~13:40. The open decisions below remain.

1. **16/32 km stage-1 scope (Q9).** Explicitly gate and message 16/32 km overlays now, or fund
   (a) a higher state budget / alternative overlay-state path to lift the 128 MiB
   `MAX_RESIZED_STATE_BYTES` cap (33-map authored states ≈132/528 MiB; 35/36-map saved states
   ≈144/576 MB) and/or (b) chunked/streamed overlay layers (not yet designed). Chunked layer
   streaming alone does **not** raise the state-resize cap, and explicit 32 km `quality` (2041.2 MiB
   full set) exceeds the 1024 MiB budget. Recommendation: explicit gate + message now; fund chunked
   streaming after stage 1 is accepted; decide the state-budget/alternative overlay-state path
   separately if 16/32 km overlays are wanted.
2. **Stage-2 owner, plans, remaining decisions and first-slice scope.** Approve Option B's owner
   split — thin pure-CPU Simoder host `simoder-layers` + Simoder Base `resource-layers`/`api.layers` —
   and **D9** host placement. Approve the first slice and PO requirements **A**
   (consumption/replenishment + PROPs coordination), **B** (cross-region isolation) and **C** (save
   correctness at city/region borders). Approve/route the D17–D20 next-step plans: the E1
   `MapEntry 40E0C200:<id>` injection/loader-registry/safe-write/round-trip feasibility vs E3
   sidecar) and the D20 PoC plan (WaterTower +10% output/+15% upkeep, Sanitizer water to
   ground, per-instance D19 option A mapping and acceptance evidence). D17–D20 are already accepted
   direction (see open items): E2 stays ruled out, E1 is gated on proof, E3 sidecar is the path until
   then, built-ins never use sidecar, and per-instance work is D19 option A. Decide the remaining
   open items: **D7/D8** (mismatch/rollback policy, **65535 preservation** and value-range policy,
   fallback crash durability) and **D10–D16** as needed. D3 is closed and D6 confirmed; inputs are
   `MOD-RESOURCE-API.md` Revision 3/v2 (predates D17–D20), `SAVE-FOOTPRINT-ADDENDUM.md`, and
   PO D17–D20 (~13:40).
3. **Lower-RT/memory profile.** Keep the current layer-resolution policy and variant defaults (recommended), or approve a new
   explicit lower-density variant (e.g. native-8K-style 512² control/physics, 16 m/px at 8 km, 8×
   coarser than the Vanilla anchor) with its own VRAM/quality measurements? No default change is
   recommended here, and this is independent of the accepted runtime/data-import direction.

## Evidence map

| Claim | Evidence |
| --- | --- |
| native-8K = generated 8192² map + bundled `d3d9.dll`/ini runtime; PS-only twin cache; 1024² height/normal + 512² physics/control; `r31`/`c223` | OpenSCP at `0a5b3f8` (`crates/sc-map/src/native_8k/README.md`, `crates/scmod-install/src/native_8k.rs`, `probes/runtime/native_map_runtime/`) and the 2026-12-12 OpenSCP findings §2.3–2.4; |
| Two D3D9 proxies; device vtable proxy; universal transform and reserved banks | [device proxy / chunk renderer](../region-engine.md#unified-100-chunk-based-d3d9-renderer-chunk_renderer--device_proxy); [spare-uniform lane](../region-engine.md#worlduv-spare-uniform-lane); ignored investigation evidence (HEAD `6d6a696`); [release hygiene](../release-hygiene.md) |
| r7 five-program transform, single owner, profile independence | [r7 far-LOD programs](../region-engine.md#r7-far-lod-terrain-programs-0x40212004); ignored investigation evidence (2026-12-12) §2.3 |
| Gate taxonomy: runtime seams per-city gated (four terrain profile exceptions); mount-time compiled substitutions profile-gated | [two-level custom-dimension gate](../region-engine.md#two-level-custom-dimension-gate); [compiled surface resources](../region-engine.md#compiled-surface-resources-0x0469a3f7-binary-lane) (`region-engine.md` lines 2820–2826); [r7 far-LOD programs](../region-engine.md#r7-far-lod-terrain-programs-0x40212004) (`region-engine.md` lines 2927–2929); `surface_targets.rs` lines 22–23, 35 |
| Ported upstream resource family (17 targets, `s14`, `copyControlMap`, UV) | [compiled surface resources](../region-engine.md#compiled-surface-resources-0x0469a3f7-binary-lane); OpenSCP at `0a5b3f8` (`crates/sc-map/src/runtime_targets.rs`) |
| Layer density, variants, clamps, VRAM budgets | [layer-resolution policy](../region-engine.md#layer-resolution-policy); 2026-12-15 VRAM measurement evidence; layer-variant default evidence; |
| 4/8/32 km runtime validation and 32 km physics cap | [runtime validation](../region-engine.md#runtime-validation-4-km-8-km-32-km); `region_manifest.rs::MAX_DERIVED_PHYSICS_FACE`; |
| State-resize 128 MiB cap and 16/32 km block | `simoder-formats::region_city_state::resize::MAX_RESIZED_STATE_BYTES` (`crates/simoder-formats/src/region_city_state/resize.rs:40`; re-used by `resource_bridge::region_bootstrap.rs:49`); ignored investigation evidence §1.5 (2026-12-18); `OVERLAY-INVENTORY.md` §4 R8, §3.3, §6.3, §10.4 Q9 (Rev 2, 2026-12-18); |
| 2 km overlay mechanisms and status; open Q1–Q12 | ignored investigation evidence §4 R1–R9, §4.2, §6.3, §10.4 Q1–Q12 (Rev 2, 2026-12-18); ignored investigation evidence §1 (2026-12-18); |
| Chunk streaming feasibility (CS-1 skeleton removed) | 2026-12-13 chunk-streaming feasibility evidence §0; the speculative CS-1 skeleton was removed on 2026-12-24 because no production lane consumed it (HYG-01); |
| stage-2 API, persistence, PROPs and PO decisions (D7–D16 open; D1–D5 + D17–D20 set; D17–D20 outside D7–D16; E1–E3) | `MOD-RESOURCE-API.md` **Revision 3 / v2** (2026-12-18; predates the D17–D20 acceptance) §0.1–0.4, §8, §10, §11, §12; `SAVE-FOOTPRINT-ADDENDUM.md` (2026-12-18) §0–§1; (PO D1–D5 ~13:15; **PO D17–D20 ~13:40**); the D20 PoC plan and E1/E3 feasibility work; |

## Related

- [Region engine](../region-engine.md) — normative runtime contract.
- [OpenSCP native-8K runtime vs generic Simoder scaling](../region-engine.md#openscp-native-8k-runtime-vs-generic-simoder-scaling)
  — accepted relation section (ADR-0008 Accepted, 2026-12-18).
- [ADR-0004](0004-regional-mods-format.md) — schema 4 rasters, no loader rescaling, world extents.
- [ADR-0005](0005-regional-mods-framework.md) — runtime framework, per-city gate and layer variant.
- [Region mods format](../../formats/region-mods.md) and [region authoring](../../guides/region-authoring.md).
