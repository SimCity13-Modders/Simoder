# Architecture

The [release hygiene contract](architecture/release-hygiene.md) defines continuous
cleanup, Strictly NO Legacy, independent full engineering audit and Beta Release
Candidate entry criteria. Current migration baselines below are not Beta exemptions.

See [repository ownership](architecture/repository-ownership.md) for the accepted
separation of responsibilities and actual extraction status. Internal source
libraries, future public SDKs and optional example packages are distinct boundaries.
The [native module boundary](architecture/native-module-boundary.md) documents
the qualified DLL profile, canonical SDK declarations and DevTools fixture scope.
The [current U3 Base Luau host profile](architecture/u3-host-profile.md) records
the supported alpha presentation, qualification and remaining acceptance limits.
The [region engine](architecture/region-engine.md) documents per-`environment`
city dimension profiles, the installed `10.3.6.0` detours and operand patches, and
the explicitly deferred `cZoningGrid` inner-consumer stage boundary.
The [engine hook API](architecture/hook-api.md) documents the mod-facing
`api.hooks` capability: hookable seam shapes, `pre`/`post`/`override` kinds,
ownership, limits, lifecycle states, and the staging boundary.

The [manager ownership integration proposal](architecture/manager-owner-integration-contract.md)
and [immutable candidate contract](architecture/captured-candidate-contract.md)
separate isolated qualification from production cutover. The proposed
[VM/scheduler publication contract](architecture/scheduler-publication-contract.md)
defines typed reservations, lock ordering and deferred retirement; its new
publication protocol requires implementation and independent verification.
The proposed [manager persistence/shutdown contract](architecture/manager-persistence-shutdown-contract.md)
distinguishes requested disk intent, logical commit, pending cache settlement and
completed resource closure. It records source gaps and staged qualification;
it does not activate production startup or replace current teardown behavior.

## Runtime flow

```text
EA App launches SimCity.exe
    -> Windows loads the colocated d3d9.dll
    -> the proxy forwards the D3D9 exports to the system d3d9.dll
    -> the single-owner bootstrap worker starts IntegratedSimoderRuntime
    -> exact-build gate over the game image and its loaded .text
    -> config/state load, mod discovery, region declarations, Base UI host
```

`IntegratedSimoderRuntime` lives in `crates/simoder-d3d9/src/runtime.rs` and unites
`simoder-core`, `simoder-formats`, `simoder-mods`, `simoder-scripting` and
`simoder-crash` inside the one `d3d9.dll`. The Win32 resolver, background bootstrap
and teardown live in `win32_loader.rs`; export forwarding lives in `proxy_ffi.rs`;
the build gate is pinned by `SUPPORTED_GAME_FILE_SHA256` and
`SUPPORTED_GAME_TEXT_SHA256` in `crates/simoder-d3d9/src/config.rs` and checked by
`pe.rs` before any hook is installed. Rejection of an unverified build leaves
ordinary graphics forwarding available.

## Mod pipeline

`ModManager` owns discovery, typed `mod.toml` definitions, lifecycle transitions,
persistence and UI snapshots. It owns one `PatchRegistry`, which publishes an
immutable `PatchRegistrySnapshot`: patches grouped by target TGI, ordered by the
owner's activation sequence, plus `PatchConflict` entries when two owners change
the same `(Tgi, property_id)`. Different properties of the same resource are not a
conflict.

`apply_patch_sequence` reduces one resource's operations deterministically.
`apply_float_operation` implements the finite scalar operations `set`, `add`,
`subtract`, `multiply` and `divide`, and rejects division by zero and non-finite
results. The verified write primitive is `simoder_core::patch_runtime_float`: it
checks the 24-byte `RuntimePropertyRecord` vector (count and strictly ascending
ids), the scalar-float metadata word, and the expected bit pattern before writing
the replacement bits. A mismatched live table or unexpected value is reported, not
overwritten.

The registry and the write primitive are exercised by workspace tests. This line
does not install a PROP deserializer hook, so the runtime does not patch a live
game-owned property table yet. The script scheduler reports queued
`ScriptPatchCommand`s to its host sink, and the d3d9 sink currently accepts them
without applying them.

## Component boundaries

- `simoder-d3d9`: the `d3d9.dll` proxy and forwarding table, PE32 build gate,
  single-owner bootstrap, Win32 loader/teardown, engine hook registry and seams,
  region engine, EAWebKit bridge, Base UI host, app windows and developer UI.
- `ModManager` (`crates/simoder-mods/src/manager/`): discovery, typed definitions,
  lifecycle, persistence and UI snapshots.
- `PatchRegistry` (`crates/simoder-mods/src/patch_registry.rs`): active ownership,
  activation sequence, conflict metadata and immutable generations.
- `overlay` (`crates/simoder-mods/src/overlay.rs`): DBPF v3 mod overlay packaging,
  mount-location precedence and TGI/menu-clone reference rewriting.
- `ui_patch`, `keybinds`, `state_store`, `native_host` (`crates/simoder-mods/`):
  compositional UI patches, keybinding registry, persisted activation state, and
  the trusted native-module host with its `native_trust.toon` decisions.
- `simoder-scripting`: the embedded Luau (`mlua`) and QuickJS (`rquickjs`) VMs,
  the script scheduler, the PROP reducer, and the Beta cross-mod surfaces
  (`events`, `interfaces`, `proxy`, `delayedCalls`).
- `simoder-core`: game-independent TGI, hashing, signature and runtime
  property-table logic, plus logging primitives.
- `simoder-formats`: config, strict TOON and persisted-document helpers, region
  profile/state/city-state parsing, built over `dbpf`, `rw4`, `sc-properties` and
  `sc-format`.
- `simoder-crash`: crash handling, build-verified symbolication, consent gating,
  and the `bridge_observer` / `engine_telemetry` observers.
- `simoder-typescript`: the local TypeScript/ESM bundling used before a module
  reaches the QuickJS host.
- UI: `Simoder-Base` composes the in-game HTML UI inside EAWebKit; `simoder-d3d9`
  provides the bridge and window host.

`ModManager` does not parse game memory, implement engine hooks, render UI or own
log sinks.

## Patch and registry invariants

Activation sequence determines deterministic patch order. Every registered
resource block carries its stable owner ID and sequence. Same-TGI/same-property
changes are recorded as conflicts; different properties of the same resource are
not.

Disabling never reverses arithmetic. Each result is recomputed from the base value
plus the currently active ordered patches, in the registry's activation order. A
registry publication is a new immutable generation; readers hold the snapshot they
began with, so an in-flight plan cannot observe a half-applied generation.

Runtime writes touch only `value_bits` after verifying the table structure,
record identity, metadata/type, bounds and arithmetic validity. The compare-before-
write rule is the safety boundary: a table whose bits no longer match the value the
plan was computed from is reported, not overwritten.

ON/OFF and active-mod removal publish a new registry generation; a mod's
`mod.toml` is reread immediately before ON so an edit made while OFF takes effect
without a manual Refresh.

## Threading and ownership

- `ModManager` serializes discovery and lifecycle with its own mutex.
- `PatchRegistry` serializes writers with an `RwLock` and publishes immutable
  reader snapshots.
- `DiagnosticLogPipeline` is a bounded queue; `start_global_logger` drains batches
  on one background thread and is the only file/console sink.
- The EAWebKit page, Base UI host and app windows stay on the window thread; UI
  snapshots are copied before dispatch.

Explicit runtime shutdown closes admission and verifies owned callbacks and scopes
have drained before disabling hooks and releasing optional services. Hook
trampolines and the process-retained machine owner remain until process exit; a
stopped runtime requires a restart. A busy drain retains dependencies for retry.
Hook retirement is shared with failed initialization. Process exit also releases
OS job handles; orderly shutdown and abrupt process teardown are distinct paths and
both need lifecycle coverage.

## Graceful degradation

- unknown game fingerprint or ambiguous signature: no engine hook is installed;
- malformed/duplicate mod: that entry is `Failed`; other mods continue;
- UI host or bridge failure: runtime mods and the game continue without that UI;
- DeveloperConsole failure: file logging continues;
- unsafe resource layout/type/value: that resource remains unchanged;
- a mod whose source no longer matches its candidate: the published generation is
  retained and the change is reported.

Conversion and resource inspection belong to the OpenSCP fork. The obsolete
standalone validation/conversion and probe executables are retired. Supported
scripts run in the sandboxed Luau and QuickJS hosts. Arbitrary machine-code
patching and unverified resource registration are not supported runtime
capabilities.

## Optional AI DevBridge boundary

DevBridge is a separate developer-service process owned by Simoder-DevTools, not
linked into `d3d9.dll`. The broker validates same-user pipe access, executable
identity and Windows session. EA/SimCity targets must pass the configured identity
checks. Coordinate actions require a fresh capture identity and unchanged client
geometry. The service inherits the owning game's integrity level; it is not a
separately elevated watcher.

UI Automation invocation is preferred when the pointed element exposes
`InvokePattern`; CEF and DirectX surfaces use foreground input subject to bridge
policy. UAC secure-desktop interaction and arbitrary process targeting remain
unavailable. Game-close actions must target the verified game session through the
explicit bridge command. Closing the game releases the loader's job ownership and
terminates its developer services. Readiness negotiation and graceful service
shutdown remain separate acceptance work.

## Deployment and optional authoring

The runtime is one production DLL with statically linked dependencies, including
Luau compilation. No executable bundle is extracted. Examples and developer
toolchains belong to DevTools. The TypeScript script compiler is embedded in the
runtime and re-launches the loaded DLL as an isolated, memory-limited worker
process; native-resource authoring tools remain separately installed.

Installed current manifests use `mod.toml`. The runtime rejects a directory that
still contains a retired `mod.toon` or `project.toml` beside it; migrating those
formats is DevTools work. Raw-resource integrity validation does not imply
registration or replacement capability in the game. See
[resource contracts](resource-projects.md) and
[stable input validation](mod-input-validation.md).

## Accepted MCP migration target

The [MCP DevTool architecture](architecture/mcp-devtool.md) and
[ADR 0001](architecture/decisions/0001-mcp-native-devtool.md) record the accepted
native-mod, base lifecycle and network-profile direction. The MCP DevTool and its
native mod belong to `Simoder-DevTools-MCP`; the game-only MCP contract is not an
exception for this repository. Implementation and runtime acceptance remain
separate from architecture approval.
