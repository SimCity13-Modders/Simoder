# ADR-0009: Release-Enabled Renderer Bridge and Shader-Pack Capability

## Status

Accepted — Product Owner decision 2026-12-17. Phase A+B (host bridge,
creation-time override, strict HLSL packs, cache and host tools) are implemented on
`agent/137-renderer-bridge` (commit `a28c9ef`); Phase C (live alias-based hot-swap, Reset cleanup,
hot reload and the A+B audit MUST/SHOULD fixes) is implemented on `agent/137-renderer-hot`
(commit `cf21ddc`); Phase D (owner-bound `api.renderer` built by the host for Base-hosted Luau
mods, host-private `renderer` and the Filmic Grade example integration) is implemented on
`agent/137-renderer-base`; all-runtime parity for `api.renderer`/`api.uiActions` was implemented on
2026-12-24 per the Product Owner decision on re-audit R-05 (standalone Luau/JS/TS global `api`
object, `simoder` aliases, native `SdRendererApiV1`/`SdUiActionsApiV1`). Authoring tools,
renderer events/UI and further graphics example work remain later stages. The A137-C audit fixes
(M06/M07/M08, S02/S11/S12/S13) — off-lock hot-reload authorization, fail-closed/retried Clear,
address-reuse detachment, nested-create guard, deferred automatic commits, bounded hot-reload
scans and lock-free ordinal/counter semantics — are implemented on the same branch. This ADR records the release-surface exception; implementation details live in
[the renderer bridge architecture](../renderer-bridge.md).

## Context

The original renderer-bridge proposal and implementation plan described the renderer bridge as a developer
surface behind a non-release Cargo feature, with an allowlisted pack directory and a separate
trusted/SHA consent discussion. The Product Owner subsequently decided (recorded in the proposal
§4b and the implementation plan §7):

- the renderer bridge must be **available in release**, not dev-only;
- it is a normal mod capability, `renderer.shader`: enabling the mod is the consent decision, with
  no separate trusted-mod/SHA consent for shader packs;
- mods supply **HLSL source** in a shader pack; HLSL is hot-compiled into a cache analogous to the
  TypeScript cache, so source code is the working mod and external native `.dll` modules remain the
  only compiled mods;
- guardrails remain: allowlisted pack roots, strict manifests and digests, size/count/VRAM limits,
  SM3 validation plus real `Create*Shader`, atomic selection swap, bounded ledger and fail-closed
  fallback to retail;
- MCP is agentic-first: consent covers MCP installation itself, modules/mods register tools through
  `HostToolRegistry` (as UI-Inspector does), with no per-tool consent;
- declarative patches and texture overrides are optional; the visible-graphics PoC mod follows the
  shader module as a separate mod/repository.

Repository rules otherwise keep developer surfaces that ride in the shipped DLL behind a Cargo
feature that is off in release (or place them in DevTools). The Product Owner approved an explicit
exception for the shader-pack pipeline so mods can change visible graphics in production without a
compiled mod. The release build is the default-feature `cargo build --release --target
i686-pc-windows-msvc -p simoder-d3d9`; there is no `--features` flag, so a feature-gated bridge would
not exist in the shipped DLL.

## Decision

1. **Release-enabled host module.** `simoder-d3d9::renderer_bridge` is compiled into every Windows
   build with no Cargo feature gate and is initialized by the loader after the ModManager restores
   enabled mods. The bridge is an ordinary host service of the shipped `d3d9.dll`, not a developer
   probe.
2. **Trust through the mod capability and allowed roots.** Shader packs come from two allowed roots:
   standalone packs under `<data_root>/shader-packs/<id>/`, and mod-owned packs under
   `<mods_root>/<mod_id>/shader-packs/<id>/` for an enabled mod whose `mod.toml` declares the closed
   `renderer.shader` capability. Mod authorization is re-evaluated live (enablement, region
   override and capability) on discovery/refresh/select/reload/validate and the watcher tick, so
   disabling a mod or removing the capability revokes its packs and clears an active override from
   it: the active pack is dropped immediately (new creations get retail) and a Clear is staged or
   retried until it restores existing handles; a failed authorization refresh is retried on the
   next tick because roots advance only on a committed refresh. There is no `allowlist.toml` and no separate trusted-mod/SHA consent
   prompt for packs. Native `.dll` trust (`native_trust.toon`) is unchanged and remains the only
   compiled-mod exception.
3. **Strict source packs, fail closed.** Pack v1 is HLSL source only (`hlsl` payloads; no compiled
   bytecode in packs). Every manifest is strict (`deny_unknown_fields`), pins the verified game
   build/file/text SHA-256, contains unique digests/limits, and only permits path-safe files under
   `pack.toml` and `shaders/**`. Invalid packs are rejected with a bounded diagnostic; no pack or no
   selection leaves the retail/built-in path untouched.
4. **Override at creation and live through the proxy, with fallback.** The override is applied in
   `device_proxy` after all built-in transforms and before `CreateVertexShader`/`CreatePixelShader`.
   The C proxy tries `override → baseline → function`; D3D9 rejection marks the target failed and
   falls back to the built-in baseline/retail. HLSL is compiled in-process off the render thread
   through `d3dx9_43!D3DXCompileShader` and cached under `<data_root>/cache/shader-packs/`; the
   compiled program is validated for SM3 legality and finally by the real `Create*Shader`.
   Creation-time overrides are applied only when the handle can be tracked, aliased and later
   cleared (ledger slot plus Clear reserve, and retained/fitting baseline); otherwise retail is
   kept. The C top-level create holds the re-entrancy guard across every original attempt and
   nested creates forward without selection/notification, so the single-slot Rust creation TLS
   cannot be overwritten or misattributed. Reused COM addresses are detached from every prior
   tracked program in both C and the Rust ledger/alias projection.
5. **Bounded release diagnostics and host tools.** The bridge emits bounded `BRIDGE` lines on the
   `simoder.renderer` log source (`LOADER` type) and exposes status/packs/programs/errors/validate/
   select/reload/refresh through `HostToolRegistry` under owner `simoder.renderer`. Every tool
   requires only the always-granted `session.read` grant; none requires `session.mutate` or a
   per-tool consent prompt. MCP installation/session consent covers access, and the tools are
   available through the existing external mod-tool bridge without a DevTools-MCP repository change.
6. **Ownership amended by ADR-0012 (2026-12-24, revised).** Simoder owns the low-level bridge,
   its guardrails and the generic host-built `api.renderer` table for Base-hosted Luau mods;
   [ADR-0012](0012-host-built-mod-api-surface.md) accepts that table as product surface in every
   build for Base-hosted Luau, together with the other host-built interface-only API tables
   (`api.settings`, `api.props`, `api.symbols`, ...). `api.renderer` is installed for
   standalone Luau/JS/TS VMs (global `api.renderer` and `simoder.renderer`) and native modules
   (`SdRendererApiV1`) per the Product Owner decision of 2026-12-24; all-runtime parity is
   implemented and covered by deterministic host tests. Simoder-Base owns UI presentation/composition and
   Base-only policy/aliases, not a second `api.renderer` facade; authoring/validation CLI, live
   inspector and the graphics PoC belong to Simoder-DevTools / a separate mod repository. Events,
   permissions and UI remain outside Phase D. The `renderer.shader` capability is declared in the
   existing closed `RuntimeCapability` set and authoring/raw-resources manifests; the renderer
   bridge release surface is accepted as a product capability, and the mod-facing `api.renderer`
   table is available to every runtime: Base-hosted Luau (`onEnable(api)`), standalone Luau/JS/TS
   (global `api.renderer`/`simoder.renderer`) and native modules (`SdRendererApiV1`).
7. **Phased delivery.** Phase A+B deliver discovery/validation, HLSL compile/cache, program
   catalogue, creation-time override and host tools. Phase C adds `SetPixelShader`, the C alias
   table, Present-boundary swap, Reset/device lifecycle (Reset preserves shader objects and the
   tracked handles; a new device clears them) and automatic hot reload.
   Phase D adds the mod-facing `api.renderer` table built by the host for Base-hosted Luau mods,
   standalone Luau/JS/TS VMs and native modules (standalone/native parity since 2026-12-24;
   capability-gated, owner-bound, synchronous off-render requests with `nil, reason` failures)
   and the Base-private
   `__simoder_base.renderer` admin table;
   the external Filmic Grade example consumes `api.renderer.select`. Renderer events/UI,
   patches/textures, DevTools CLI and live acceptance remain outside this phase. The A137-C fixes
   keep hot reload and automatic authorization refresh off the core lock and defer them to manual
   pending swaps; a settled edit skipped while pending is retried.

## Consequences

- The production DLL now contains a mod-facing shader-override surface. Release hygiene is preserved
  by strict validation, bounded memory/log/ledger limits, fail-closed fallback and no execution of
  arbitrary native code; the exception is narrow to shader packs and is traceable to this ADR.
- Enabling a mod that declares `renderer.shader` is a security-relevant action: it permits that mod
  to supply HLSL that the host compiles and applies at shader creation. The Product Owner accepted
  this as normal mod capability consent; there is no additional per-pack prompt.
- Pack authors must pin content observed from a live run (the host catalogue) and the verified game
  build; a game update or a different baseline (for example a changed `layer-probe` family or mount
  transform) makes a target miss rather than guessing. `match = "input"` is available where the
  author needs to target the pre-built-in stream.
- Pack-only mods may declare `renderer.shader` without another authoring payload; the capability
  declaration and enabled state are the trust gate, and the host still validates the pack.
- A selected pack becomes active at the next Present boundary and also affects already-created
  handles through the alias table; selection/reload/refresh/hot reload stage a pending generation
  so the previous generation stays intact on activation/switch failure. Authorization revocation
  is the fail-closed exception: the active pack drops immediately for new creations and a failed
  Clear stays pending for retry, while new creations stay retail. Host-reset hooks retain tracked
  handles and bridge-owned shader handles across `Reset` (D3D9 shader objects survive it); a new
  device clears the ledger. Game-owned handles are never released by the bridge.
- Adding a new release surface requires the usual independent audit, tests and truthful maintained
  documentation; [release hygiene](../release-hygiene.md) and the repository `AGENTS.md` rules
  otherwise remain in force. If the Product Owner later requires a per-pack trusted/SHA consent or
  an allowlist, that decision supersedes this ADR.
- The TypeScript-style cache is disposable; pack sources are authoritative and compiled output is
  never distributed in a pack. The shader cache currently relies on digest/descriptor verification
  and D3D legality rather than a per-session keyed MAC.

## References

- [Renderer bridge architecture](../renderer-bridge.md)
- [Logging: `simoder.renderer`](../../logging.md)
- [Release hygiene](../release-hygiene.md)
- [MCP DevTool architecture](../mcp-devtool.md)
- Product Owner decision of 2026-12-17 on the Alpha 0.4 renderer-bridge release surface.
