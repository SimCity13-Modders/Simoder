# ADR-0014: Runtime-armed diagnostic seams and the separate diagnostic mod

## Status

Accepted. Product Owner decision of 2026-12-24 (relayed through the Orchestrator): Simoder exposes
inert hooks/seams that alone change nothing in the game; a separate diagnostic mod uses them for
profiling and diagnostics; compile-time diagnostic feature flags are not acceptable for product
functionality (audit finding FLG-06, implemented). The host half is implemented and verified; the
follow-up diagnostic-mod slice 2 (seam consumer, `layer_scaling`/`hook_profile`/`render_capture` tools
and the ported `rt_dump` policy/encoding/write) is implemented and committed in
`Simoder-DevTools-Diagnostics` (commit `4d048f68`, 2026-12-24; decisions recorded in that
repository's `rust/DECISIONS.md` ADR-008/ADR-009). The mod's pinned x86 DLL is
`bc82db213f3e1b2df7137581439a8d11d2f82a784a4c7f650e44706721097b32` (983,552 bytes), matching the
committed root `mod.toml` pin and the staged `dist/simoder.diagnostics/` package; live in-game /
MCP capture validation remains NOT_RUN.

## Context

Simoder shipped six developer-only Cargo features on `simoder-d3d9`: `engine-hook-probe`,
`zoning-grid-probe`, `layer-probe`, `surface-lane-probe`, `rt-dump` and `layer-streaming`. Each one
was off in the default release build, so the shipped `d3d9.dll` behaved differently from any build
used to diagnose it, and the maintained documentation taught building a different DLL
(`--features …`) for diagnostics. The Product Owner requires that no compile-time flag be needed
for any Simoder functionality and that the release artifact is the one default-feature build
([ADR-0011](0011-mcp-automation-production-surface.md)). At the same time, diagnostic machinery is
not product behavior: it must not add work, hooks or file output to a normal session, and its
policy, token vocabulary, selection and encoding are not host responsibilities.

## Decision

1. **No diagnostic probe features.** `engine-hook-probe`, `zoning-grid-probe`, `layer-probe`,
   `surface-lane-probe`, `rt-dump` and `layer-streaming` are removed from `simoder-d3d9` (and
   `simoder-formats/rt-dump` and the `simoder-d3d9/rt-dump` `tools/diagnostics` config table are
   removed). There is no `--features` diagnostic build; the production artifact is built with
   `cargo build --release --target i686-pc-windows-msvc -p simoder-d3d9 --offline`. A stale
   `--features rt-dump`/`engine-hook-probe`/… build now fails loudly instead of producing a
   partially instrumented DLL.
2. **Generic inert seams in the host.** `crates/simoder-d3d9/src/diagnostic_seams.rs` owns the
   additive `SdDiagnosticSeamsV1` table, delivered through the optional
   `SimoderModule_SetDiagnosticSeamsV1` export (like the existing `SdHostHooksV1`,
   `SdObservationApiV2` and `SdToolApiV2` tables). The table is owner-scoped and retained for the
   process lifetime; `deactivate_native_owner` disarms every seam its owner armed. Every seam is
   inert until armed:
   - **Layer-scaling override.** `region_engine::layer_probe` keeps only the generic `LayerFamily`
     set (ten stable mask bits), the process-wide override mask and the `disabled` predicate read
     by the PS/VS/RenderScript transforms. `set_layer_overrides(mask)`,
     `clear_layer_overrides()` and `layer_overrides()` are owner-gated and conflict with another
     owner's arming. The host reads no probe file or environment variable; default mask `0` enables
     every family. Token vocabulary, parsing, policy and reporting belong to the diagnostic mod.
   - **Render-target/texture/draw capture seam.** `d3d9_frame.c` compiles the raw D3D9 readback and
     event shims in every build, gated by `simoder_capture_armed` (0 when disarmed, every callback
     pointer null). `install_render_capture(sink)` validates an owner-scoped
     `SdRenderCaptureSinkV1` table (header, owner, the seven required surface callbacks, optional
     draw-capture pair with its record-layout handshake) and installs the sink callbacks;
     `uninstall_render_capture` and owner teardown call `simoder_d3d9_capture_disable`. The sink's
     callbacks call owner-gated host primitives (`read_surface`, `read_texture`, `release_surface`,
     `release_texture`) synchronously on the render thread. The host owns no dump scheduling,
     capture-target selection or capture-budget policy, DXT decoding or capture-file writing; capture PNG
     encoding lives in the diagnostic mod. The host's own `png` dependency remains for MCP
     game-frame capture (`renderer_frame.rs`) and mod-raster handling, not for the diagnostic sink.
   - **Native hook profiling.** The existing `SdHostHooksV1` table already exposes inert
     `pre`/`post`/`override` hooks on the catalogued seam targets (`cZoningGrid` consumers,
     `SendRegionLoadResult`/`EndRegionLoad`, `UpdatePhysicsMap`, traffic and clock seams). A
     diagnostic mod registers hooks there for call profiling; the host adds no second hook
     mechanism.
   - **Always-on read-only observations.** `host-status`, `region-load`, `surface-lane`, `runtime`
     and `logs` remain the read-only surface; `host-status.features.diagnosticSeams` reports
     `layerScalingArmed`, `layerScalingMask` and `renderCaptureArmed`. No probe feature flag is
     published.
3. **Separate diagnostic mod owns probe policy.** `Simoder-DevTools-Diagnostics` is the owner of
   diagnostic tools, token parsing, profiling policy, capture selection/encoding/output and
   probe-specific tests. It consumes the inert host seams (`SdDiagnosticSeamsV1`, `SdHostHooksV1`,
   `SdHostExtV2`, `SdObservationApiV2`) through its native ABI v2 exports and remains optional: with
   the mod absent or untrusted, the host seams stay disarmed and gameplay is unchanged. Installing or
   trusting a diagnostic mod is what enables diagnostics; the mod must not change gameplay.
   Slice 2 (`Simoder-DevTools-Diagnostics`, commit `4d048f68`, 2026-12-24) exports the optional
   `SimoderModule_SetHostExtV2`, `SimoderModule_SetHostHooksV1` and
   `SimoderModule_SetDiagnosticSeamsV1` setters, keeps the five slice-1 observation tools read-only,
   and adds three runtime-armed tools: `layer_scaling` (kebab layer tokens mapped to the host mask),
   `hook_profile` (pre/post counters on the five `cZoningGrid` seams; counts only, never writes
   arguments/returns) and `render_capture` (arms the ported `rt-dump` plan, selection, DXT decode,
   PNG encode and output under `<host logs dir>/rt-dump/` plus `draw-capture.txt`). Ownership,
   teardown and capture gating are covered by mod tests; with no seam table delivered the three tools
   fail closed with `SD_CAPABILITY_UNAVAILABLE` and slice-1 behavior is unchanged.
4. **Removed probe capabilities and their replacements.**
   - `engine-hook-probe`: the probe-only gate-decision slots, caller-capture and failure-marker
     stubs, `cEcoGame::Read`/EcoMap count-check/load-stage/terrain observers, the
     `CollisionAddTerrain` extents probe, `bounds_probe`/`collision_probe`/`zoning_probe` and the
     `win32_engine_hook_probe` save-reader instrumentation are deleted. Production keeps the
     always-on `region-gate`/`region-load` diagnostics and the 44-patch release bootstrap; a
     diagnostic mod can profile the same catalogued hooks via `SdHostHooksV1`.
   - `zoning-grid-probe`: the temporary call/dispatch counters, unplaced/off-grid counters, retail
     anchor catalogue and probe log lines are deleted. The five `cZoningGrid` consumers remain
     catalogued, mod-hookable targets; the `cZoningGrid` production storage/dispatch is unchanged.
   - `layer-probe`: file-driven UV switches become the runtime layer-scaling override seam above.
   - `surface-lane-probe`: the duplicate `simoder.surfaces` log line is removed; the always-on
     `surface-lane` observation ring (and the diagnostic mod's `get_surface_lane` tool) carries the
     same rendered report.
   - `rt-dump`: the Cargo feature, `diagnostics` config table, `texpresso` dependency and the
     pure-Rust `rt_dump/**` policy/encoding modules are removed from the host. The host keeps the
     generic runtime-armed capture seam and raw readback; the C capture symbol names retain the
     historical `rt_dump` prefix for ABI continuity. The removed `rt_dump/**` policy/encoding
     sources were migrated into the diagnostic mod.
   - `layer-streaming`: the speculative CS-1 skeleton is removed (HYG-01); no production lane
     consumed it.
5. **Diagnostics stay bounded and opt-in.** The seam table is a `#[repr(C, packed(4))]` ABI with
   compile-time size/offset assertions for x86 and the x64 host-test build. An owner cannot arm a
   seam on another owner's behalf; installing capture validates every required callback and rejects
   a malformed layout; teardown disarms capture on every path. A runtime-armed session is the
   operator's deliberate choice; a normal session has no probe work.

## Residuals (explicit)

- **Diagnostic-mod slice 2 and the `rt-dump` port are committed and pinned, but live in-game/MCP
  capture validation remains NOT_RUN.** `Simoder-DevTools-Diagnostics` carries the seam consumer
  (`ffi/seams.rs`), the three runtime-armed tools, the ported
  `plan.rs`/`pixels.rs`/`sink.rs`/`draw.rs` policy and a driver wired to the host seam; its commit
  `4d048f68` refreshed the root `mod.toml` pin and staged package to `bc82db21…` (983,552 bytes). Mod
  tests cover layer mask, profiler, capture arm/stop, teardown and the ported plan/PNG/DXT/draw
  policy. Remaining release follow-up: build and live-validate the pinned x86 artifact in game and
  through MCP capture (NOT_RUN here).
- **Explicit rt-dump port residuals:** the former `SIMODER_RT_DUMP`/`SIMODER_DRAW_CAPTURE*`
  environment overrides and the `simoder/config.toon` `diagnostics` table are not read; tool
  arguments replace them with the same defaults (`textureNameHints` is not exposed because no
  texture-name source exists). Draw capture no longer installs its own `DrawPrimitive`/
  `DrawIndexedPrimitive` vtable hooks in the mod; the host's C shim forwards and gathers
  `NativeDrawRecord` and delivers it through the sink's optional `draw_frame`/`draw_sink` pair with the
  332/480-byte layout handshake. The sink's atomic publish has one local owner in the mod (`sink.rs`)
  because the standalone mod does not depend on `simoder_formats`.
- **SDK declaration follow-up:** `Simoder-SDK/Native/diagnostic_seams.h` declares
  `SimoderModule_SetDiagnosticSeamsV1`, `SdDiagnosticSeamsV1`, `SdRenderCaptureSinkV1` and
  `SdRenderCaptureControlV1` (with x86 size/offset asserts); `Native/README.md`, the root `README.md`
  and `sdk-manifest.json` hashes include it. The baseline ABI version and `SD_CONTRACT_SHA256_HEX`
  are unchanged by the additive table; consumers pinning the SDK manifest must refresh their copy,
  and the Rust `simoder-abi` crate does not yet wrap this table.
- **Retired instrumentation that has no exact generic equivalent:** the `engine-hook-probe` failure
  branch markers/flags (per-branch `cEcoGame::Read` evidence) and the `zoning-grid-probe`
  oversized/unplaced counters are not re-created by the generic seams; restoring them requires a new
  generic observation or a diagnostic-mod hook/observation proposal. The `unplaced` counter's retail
  anchors were removed with the probe.
- **Historical naming:** `d3d9_frame.c` and `diagnostic_seams.rs` keep the `simoder_d3d9_rt_*`/
  `rt_dump_*` C identifiers and `simoder.rt-dump`/`simoder.draw-capture` log-source names for
  continuity; they no longer denote a Cargo feature. Historical changelog entries and the
  `region-engine.md` evidence narrative still mention the retired probes historically.
- **CI and dependency notices:** the release/CI build already uses default features; CI must not add
  `--features` probe builds. The diagnostic mod's slice-2 tests and its 32-bit packaging pin were
  updated in `4d048f68`. `texpresso` (DXT decoding) moved to the diagnostic mod and is no longer in
  the host dependency tree; the host still links `png` for MCP game-frame capture
  (`renderer_frame.rs`) and mod-raster handling, so `png` remains in the host
  `THIRD_PARTY.md`/`THIRD_PARTY_NOTICES.md`, while the diagnostic mod carries its own notices for
  `texpresso` and `png`.

## Alternatives

| Alternative | Assessment |
| --- | --- |
| Keep probe Cargo features and exempt them from the no-compile-flag rule | Rejected by the Product Owner: the release artifact would still differ from the diagnostic build and the rule would stay ambiguous. |
| Keep probe logic in the host behind runtime switches | Rejected: policy/encoding/profiling would remain host code and a second diagnostic surface; the host would keep pulling probe dependencies and tests. |
| Give the diagnostic mod its own detour/IAT writer | Rejected: the memory, pointer-slot and detour primitives have one owner in Simoder; a second writer is a defect. The mod uses the inert seam and hook tables instead. |
| Delete all probe capability without replacement | Rejected by the Product Owner: the host exposes inert seams and the separate diagnostic mod replaces the probes; the rt-dump move is recorded above. |

## Consequences

- The default release build has zero probe behavior, zero probe Cargo features and zero probe
  dependencies; `cargo check`/`cargo test` always exercise the diagnostic-capable host.
- Probe snapshots and capture evidence are produced only from a separately installed, trusted
  diagnostic mod; a normal install sees no diagnostic artifacts.
- Documentation must describe the seams and the diagnostic mod, never a probe `--features` build.

## References

- [ADR-0011: MCP automation host as a production surface](0011-mcp-automation-production-surface.md)
- [ADR-0009: Release-enabled renderer bridge](0009-renderer-bridge-release-surface.md)
- [Region engine](../region-engine.md) — Runtime-armed diagnostic seams
- `crates/simoder-d3d9/src/diagnostic_seams.rs`, `src/region_engine/layer_probe.rs`,
  `src/d3d9_frame.c`, `src/hooks_native.rs`, `src/native_observation.rs`
- `Simoder-SDK/Native/diagnostic_seams.h` — additive seam ABI declaration
- `Simoder-DevTools-Diagnostics` — diagnostic mod owner
- `Simoder-DevTools-Diagnostics` `rust/DECISIONS.md` — ADR-008/ADR-009 for the diagnostic seam consumer and rt-dump port
- Audit finding FLG-06 in the Alpha 0.4 ecosystem audit
