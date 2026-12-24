# Native module host boundary

This page describes how Simoder loads and supervises trusted native `.dll` mods over host `ABI v2`. It is
implemented and wired into the x86 loader: startup calls `scan_and_load_native_mods` after the mandatory
`simoder.base` check ([win32_loader.rs](../../crates/simoder-d3d9/src/win32_loader.rs), `run_bootstrap_worker`),
and admission goes through `NativeModuleHost` ([native_host/mod.rs](../../crates/simoder-mods/src/native_host/mod.rs)).
The runtime pieces are:

- `win32_native.rs` ([crates/simoder-d3d9/src/win32_native.rs](../../crates/simoder-d3d9/src/win32_native.rs)) —
  manifest scan, SHA-256 pinning, trust lookup, staging, `LoadLibraryExW`, export resolution and admission;
- `runtime.rs` ([crates/simoder-d3d9/src/runtime.rs](../../crates/simoder-d3d9/src/runtime.rs)) — mandatory Base
  validation/readiness and `NativeModuleHost` ownership (`load_and_admit_native_module`, `shutdown_native_module`);
- `native_host/mod.rs` and `native_trust.rs` ([crates/simoder-mods/src/native_host/mod.rs](../../crates/simoder-mods/src/native_host/mod.rs),
  [crates/simoder-mods/src/native_trust.rs](../../crates/simoder-mods/src/native_trust.rs)) — lifecycle state machine,
  retained-image budgets, and the strict `native_trust.toon` store;
- `native_host_ext.rs`, `native_host_ext/lifecycle.rs` and `win32_semantic_abi.rs`
  ([crates/simoder-d3d9/src/native_host_ext.rs](../../crates/simoder-d3d9/src/native_host_ext.rs),
  [crates/simoder-d3d9/src/native_host_ext/lifecycle.rs](../../crates/simoder-d3d9/src/native_host_ext/lifecycle.rs),
  [crates/simoder-d3d9/src/win32_semantic_abi.rs](../../crates/simoder-d3d9/src/win32_semantic_abi.rs)) — owner registry
  (`SdHostExtV2`, stable `SdObservationApiV2`/`SdToolApiV2` tables, admission/quiesce gates, `owner_identity`),
  the C08 `SdLifecycleApi` and the semantic host table;
- `hooks_native.rs`, `native_mod_tools.rs` and `native_observation.rs`
  ([crates/simoder-d3d9/src/hooks_native.rs](../../crates/simoder-d3d9/src/hooks_native.rs),
  [crates/simoder-d3d9/src/native_mod_tools.rs](../../crates/simoder-d3d9/src/native_mod_tools.rs),
  [crates/simoder-d3d9/src/native_observation.rs](../../crates/simoder-d3d9/src/native_observation.rs)) — optional
  owner-scoped `SdHostHooksV1` native seam-hook table, `SdToolApiV2` MCP tool registration with per-owner
  in-flight guard, and `SdObservationApiV2` read-only diagnostics providers.

Native `.dll` code runs unrestricted in the game process; trust gates and host API checks are not a sandbox.
`simoder.base` is mandatory for all mods, including native modules ([runtime.rs](../../crates/simoder-d3d9/src/runtime.rs), `initialize_mods_and_base`).

## Startup and admission flow

1. `boot` creates `ModManager` and sets `NativeModuleHost` to `Starting` with `SD_READY_RUNTIME` ([runtime.rs](../../crates/simoder-d3d9/src/runtime.rs), `boot`).
2. If mods are enabled and `mods/simoder.base` is missing, `prompt_and_bootstrap_base` ([win32_console.rs](../../crates/simoder-d3d9/src/win32_console.rs))
   opens a console and asks `[Y/N]` to download the latest `Simoder-Base` GitHub release (falling back to the
   `main` branch zip). `N`/anything else exits the process (`ExitProcess(0)`); a download or extraction failure
   exits with code 1. The prompt runs only when the `mods/simoder.base` directory is absent; when mods are
   disabled (`config.toon` `enabled = false`) no prompt is shown and native admission is skipped.
3. `initialize_mods_and_base` validates `mods/simoder.base` through `load_base_mod_definition` (Schema 2,
   reserved `metadata.id = "simoder.base"`), requires a `[scripts]` table with `language = "luau"` and a
   readable, non-empty entrypoint ([runtime.rs](../../crates/simoder-d3d9/src/runtime.rs)).
   On success it sets `base_ready = true` and `NativeModuleHost` to `Ready` with `SD_READY_RUNTIME | SD_READY_MENU`;
   on failure (or `config.toon` `enabled = false`) `base_ready` stays `false` and the host stays `Starting`.
   The same call initializes `ModManager`, which restores enabled mods from `simoder/state.toon`.
4. `scan_and_load_native_mods` runs once per boot, after `initialize_mods_and_base` ([win32_loader.rs](../../crates/simoder-d3d9/src/win32_loader.rs),
   `run_bootstrap_worker`). It scans the `mods` root in sorted directory order, rejects symlink/reparse entries,
   skips `cache`, and skips Schema 4 region mod directories (which have no `[native]` table; a stray `.dll` there
   logs a warning). Other directories are parsed with the generic Schema 2/3 manifest loader.
5. For a valid `[native]` declaration, `try_admit_native_mod` first verifies the DLL with `read_verified_pe32`
   (PE32/x86, source size, SHA-256). A read/PE failure logs `Refused '<entry>': …` and registers the candidate as
   `Failed`; a mismatch against the manifest `sha256` pin in this pass logs `manifest sha256 mismatch against disk
   bytes for '<entry>'` (also `Failed`; a pin mismatch found earlier during manifest validation instead skips the
   package with `Skipped mod directory`). No load is attempted on either failure. Otherwise the candidate is
   registered (initially `PendingApproval` with the computed SHA-256) and `native_trust.toon` is consulted:
   an approved decision (or a successful `autoApproveNativeUpdates` write) stages, loads, queries, prepares and
   admits the module; an explicit `denied` decision sets `Denied`; no decision stays `PendingApproval` and waits
   for the in-game `Mods` UI.
6. `scan_and_load_native_mods` does not read `state.toon` and is not driven by `ModManager`'s ON/OFF toggle.
   `ModManager` still discovers the directory, but the Mods UI snapshot separates `nativeMods` from
   `authoringMods` ([runtime.rs](../../crates/simoder-d3d9/src/runtime.rs), `mods_ui_snapshot`). Native trust is
   handled by the separate `Mods` → `Native DLLs` tab through `mods.list` / `approveNative` / `denyNative` /
   `revokeNative` ([base_bridge/bindings.rs](../../crates/simoder-d3d9/src/base_bridge/bindings.rs);
   [win32_ui_sync.rs](../../crates/simoder-d3d9/src/win32_ui_sync.rs), `Win32ModsBackend`).

## Package format (`mod.toml` `[native]`)

A native module is a Schema 2 authoring package (`schemaVersion = 2`) declared in `mods/<dir>/mod.toml`;
the DLL is a relative file inside the same package. Only the Schema 2 authoring format accepts `[native]`
(`simoder.authoring`, or `simoder.native-devtool` for DevTools packages); Schema 4 region manifests have no
native table, and Schema 3 raw-resource manifests do not declare one. The parser rejects unknown fields
([manifest/authoring.rs](../../crates/simoder-mods/src/manifest/authoring.rs), `NativeDto` / `AuthoringManifestDto`).

```toml
schemaVersion = 2
format = "simoder.authoring"

[metadata]
id = "author.native-mod"
name = "Native Mod"
version = "1.0.0"

[native]
entry = "module.dll"          # alias: module; must end in .dll and resolve inside the mod directory
abi = 2                        # alias: contractVersion; optional, default 2; must equal host ABI major 2
abiMinor = 1                   # alias: contractMinor; optional, default 0, max 1
sha256 = "<lowercase 64 hex>"  # optional integrity pin; validated against the on-disk DLL at manifest load
```

- `[native]` must be accompanied by at least one authoring payload (`[[patches]]`, `[[assets.*]]`, `[scripts]`,
  `[dev_ui]` or `[native]`); a native-only mod is valid.
- `abi`/`abiMinor` are pre-load manifest declarations validated at parse time; the runtime negotiation itself
  uses the DLL's exported `QueryV2` (and optional `QueryV2Ex`) descriptors.
- The entry path is resolved with the shared safe-relative-path helper, rejects `..`/absolute escapes, and
  requires a plain non-symlink file. `sha256`, when present, is checked against the file during manifest
  validation; a mismatch makes the package fail manifest loading (the directory is skipped with a
  `Skipped mod directory` warning). When omitted, the host still hashes the file for trust pinning.
- The `simoder.base` directory is reserved (`RESERVED_BASE_MOD_ID`) and uses `load_base_mod_definition`; the
  other reserved directory (`cache`) is skipped by both scanners.

## Trust, approval and updates

- Trust decisions live in `simoder/native_trust.toon`, a strict TOON document (`#[serde(deny_unknown_fields)]`)
  with entries `mod_id`, `dll`, `sha256`, `decision = approved | denied`; `set_decision` replaces the entry for
  that `mod_id` ([native_trust.rs](../../crates/simoder-mods/src/native_trust.rs)).
- A decision is matched by **both** `mod_id` and the exact DLL SHA-256 (`decision_for`); changing the DLL bytes
  invalidates the previous approval. Approval is explicit consent for unrestricted native code.
- `approveNative(mod_id, sha256)` re-reads and re-hashes the DLL, refuses if the bytes changed
  (`DLL SHA-256 changed on disk`), persists `approved`, then stages and admits the module
  ([win32_native.rs](../../crates/simoder-d3d9/src/win32_native.rs), `approve_and_load_native_mod`).
  `denyNative` persists `denied`; `revokeNative` calls `shutdown_native_module(owner, false)` (quiesce + drain)
  and, only when that returns `SD_OK`/`SD_STALE`, removes the owner from the admitted list and records `denied` /
  status `Denied` (`Revoked by user in Mods UI`). On `SD_BUSY` (in-flight tool callback) or any other non-`SD_OK`
  result it returns `Err` and leaves the owner, trust decision and candidate status unchanged so the user can
  retry; see [Lifecycle, budgets and failure semantics](#lifecycle-budgets-and-failure-semantics).
- `autoApproveNativeUpdates = true` (root of `simoder/config.toon`, default `false`) automatically approves
  a changed DLL only when there is no decision for the new hash **and** an earlier `approved` entry exists for
  the same `mod_id` and `dll` entry ([native_trust.rs](../../crates/simoder-mods/src/native_trust.rs), `permits_update`;
  [win32_native.rs](../../crates/simoder-d3d9/src/win32_native.rs), `try_admit_native_mod`). An explicit `denied`
  decision for the new hash is never auto-approved, and a changed DLL entry/name still needs fresh approval.
- **Update procedure:** replace the DLL (and `mod.toml`) while the game is closed, start the game, then approve
  the new SHA-256 in `Mods` → `Native DLLs` (or enable `autoApproveNativeUpdates`). Native modules are not
  hot-reloaded: `scan_and_load_native_mods` runs once at boot and no file watcher re-scans native packages.
  The Mods UI Refresh button calls `host.mods.refresh` (`ModManager::refresh`) to discover authoring/script mod
  directories added while the game is running; it does not re-scan native DLL packages. Region declarations
  are re-applied in-session when the enabled region-declaring mod set changes: enabling/disabling a
  region mod in the Mods menu (or `simoder_set_mod_enabled`) applies or unloads its declaration, profiles,
  templates and streamed packages, refreshes the launcher template cache, and keeps slot/allocation pins for a
  later re-enable. A missing active region-declaring mod retired by Refresh is marked `Missing` and unloaded
  by the same refresh. Ordinary mod toggles do not re-run the declaration pass.
  An `Active` module cannot be reloaded or replaced in-session. For a **non-active** candidate (`PendingApproval`,
  `Denied`, `Failed`), changing files on disk does not re-scan, but a later `approveNative` re-hashes the current
  bytes: a hash mismatch refreshes the candidate's `sha256` and status to `PendingApproval` and returns an error
  (`DLL SHA-256 changed on disk`); after the UI refreshes, a second approve with the new hash can stage, load and
  admit the replacement in-session — subject to Ready host, trust/budget checks, and no non-drained generation for
  the same `mod_id` (otherwise `Conflict`). A running `Active` module is never swapped this way.
- A failed trust-store read at startup logs a warning and falls back to an empty store, so every candidate is
  `PendingApproval` (fail closed); unreadable bytes, malformed entries, non-SHA-256 digests and symlinks are
  rejected by `NativeTrustStore::load`. On `approveNative`/`denyNative`/`revokeNative`, a trust-store load error
  falls back to an empty store (`unwrap_or_default`) before saving; a save error is returned to the caller.
- Statuses reported to the UI: `pending-approval`, `active`, `denied`, `failed` (with a diagnostic)
  ([types.rs](../../crates/simoder-mods/src/types.rs), `NativeModStatus`).

## Loading and trust profile

Trust and content checks happen **before** `LoadLibraryExW`; the loader then uses `LOAD_LIBRARY_SEARCH_SYSTEM32`
and an absolute staged path ([win32_native.rs](../../crates/simoder-d3d9/src/win32_native.rs), `stage_and_admit_native_dll`).

Checks the host actually performs:

- directory entry: reject symlink/reparse points; DLL file: regular file, non-empty, at most 16 MiB
  (`MAX_NATIVE_SOURCE_DLL_BYTES`); SHA-256 over the on-disk bytes;
- PE32 validation (`Pe32Image::parse` in [pe.rs](../../crates/simoder-d3d9/src/pe.rs)): file size bounds, COFF
  machine x86, 32-bit optional-header magic, non-empty and bounded section count, section raw payload inside the
  file, no 32-bit RVA overflow; `SizeOfImage` becomes `mapped_image_bytes`;
- explicit `(mod_id, sha256)` trust approval; matching manifest `sha256` when declared;
- staging under `simoder/native-staging/<mod_id>-<sha256[..16]>/<dll file name>`: `create_dir_all` on the stage
  directory, a reparse/symlink check of that directory, then `fs::write` of the staged file, then a
  reparse/symlink check of the staged file, then re-read and SHA-256 comparison. The write therefore happens
  **before** the staged-file reparse check, the staging path is predictable, and there is no `create_new`/
  no-follow/hard-link check or retained read lease; the re-read/re-hash and the subsequent `LoadLibraryExW` are
  separate path-based operations;
- required exports are resolved with `GetProcAddress` after load; a module missing any required `SimoderModule_*V2`
  export is refused with `Refused '<entry>': missing required SimoderModule_*V2 exports`;
- host budgets: 8 retained images, 64 MiB aggregate mapped image bytes, 16 MiB source DLL, 128 generations,
  64 lifecycle subscriptions per owner ([native_host/mod.rs](../../crates/simoder-mods/src/native_host/mod.rs)).

What the current host does **not** enforce: the documented stricter loading target (no entry point, no TLS,
resources, bound/delay imports or CLR metadata; named `kernel32.dll` imports only; no CRT) is an authoring
target, not a loader rejection. `Pe32Image` records the entry point but admission does not reject non-zero entry
points, TLS, import tables or CLR metadata, and imports are not resolved/verified by the host. Fixture DLLs use
`/NOENTRY /NODEFAULTLIB /MANIFEST:NO`. A failed `LoadLibraryExW` fails that module only; scanning continues for
later directories.

Loaded images are never unloaded (`FreeLibrary` is not called on admission paths). A module whose exports are
missing after `LoadLibraryExW` has already been mapped by Windows and stays mapped; retained-image accounting
does not include such a mapping because the host records it only after export resolution succeeds.

Finite process bounds are eight retained image slots, 64 MiB of declared mapped
image space, 16 MiB per source file, 128 logical generations/staging attempts and
64 native lifecycle subscriptions per generation. Image metadata, pinned file
bytes and retained host state also consume bounded storage outside mapped-image
accounting. These are conservative admission ceilings, not measured performance
or a qualified Beta workload. Fixture builds lower the image count to two and
exercise exhaustion; the hook, observation and tool tables described below are delivered by this host.
Exhaustion requests a process restart before another image executes. Existing U1 quotas are unchanged.

## Exports and host tables (current host projection)

Canonical declarations are owned by `Simoder-SDK/Native`; this page summarises the host projection, not the
header layout.

| Export | Requirement | Host behaviour |
| --- | --- | --- |
| `SimoderModule_QueryV2` | required | called with host major `2` and a `56`-byte descriptor (`version = 2`); layout, `host_version = 2`, `base_contract_version = 1` and zero reserved fields are checked (`validate_compatible`); contract SHA-256 is an audit identity, and a different digest logs one warning and is accepted by major/minor |
| `SimoderModule_QueryV2Ex` | optional | probed; if exported, called with `2` and a `56`-byte `version = 1` descriptor; `abi_major = 2`, `abi_minor <= 1`, `min_host_minor <= 1`, `feature_bits = 0` are required; no ABI 2.1 feature is negotiated |
| `SimoderModule_SetHostExtV2` | optional | delivered **first**, before `SetHostHooksV1`/`SetDiagnosticSeamsV1`/`SetObservationApiV2`/`SetSettingsApiV2`/`SetToolApiV2`/`PrepareV2`, with a stable owner-scoped `SdHostExtV2` (`version = 1`); a non-`SD_OK` result fails preparation; provides attributed `log_message` (UTF-8, max 4096 bytes), owner-scoped host-managed `query_mod_path` (`mod dir`, `config dir`, `logs dir`, `game root`, `mod id`), and the shared `cTransportVehicle::DtUpdate` hook chain |
| `SimoderModule_SetHostHooksV1` | optional | delivered after `SetHostExtV2` and before `SetDiagnosticSeamsV1`/`SetObservationApiV2`/`SetSettingsApiV2`/`SetToolApiV2`/`PrepareV2` with a stable owner-scoped `SdHostHooksV1` (`version = 1`; x86 `40`, x64 `64` bytes); a non-`SD_OK` result fails preparation. Registers `Pre`/`Post`/`Override` callbacks as `OwnerOrigin::Native` and exposes bounded target/hook metadata plus an invocation-frame accessor table; receiver/pointer layouts stay opaque and pointer slots fail closed (`SD_DENIED`). See [hook-api.md](hook-api.md#native-modules-simodermodule_sethosthooksv1--nativehooksh) and [hook-engine.md](hook-engine.md) |
| `SimoderModule_SetDiagnosticSeamsV1` | optional | delivered after `SetHostHooksV1` and before `SetObservationApiV2`/`SetSettingsApiV2`/`SetToolApiV2`/`PrepareV2` with a stable owner-scoped `SdDiagnosticSeamsV1` (`version = 1`); a non-`SD_OK` result fails preparation. Arms the inert runtime diagnostic seams (owner-gated layer-scaling override mask and the render-target/texture/draw capture sink with owner-gated readback primitives); see [ADR-0014](decisions/0014-diagnostic-seams.md) and the [runtime-armed section](region-engine.md#runtime-armed-diagnostic-seams-flg-06) |
| `SimoderModule_SetObservationApiV2` | optional | delivered after `SetDiagnosticSeamsV1` and before `SetSettingsApiV2`/`SetToolApiV2`/`PrepareV2` with a stable owner-scoped `SdObservationApiV2` (`version = 1`, x86 `20` bytes); a non-`SD_OK` result fails preparation. Read-only owner-checked observations (`host-status`, `region-load`, `surface-lane`, `runtime`, `logs`); see [Native diagnostics observations and tool registration](#native-diagnostics-observations-and-tool-registration) |
| `SimoderModule_SetSettingsApiV2` | optional | delivered after `SetObservationApiV2` and before `SetToolApiV2`/`PrepareV2` with a stable owner-scoped `SdSettingsApiV2` (`version = 1`, x86 `32` bytes, x64 `48` bytes); a non-`SD_OK` result fails preparation. Own-mod persisted settings (`get_settings`, `set_settings`, `patch_settings`, `reset_settings`); see [mod-settings.md](../mod-settings.md) |
| `SimoderModule_SetToolApiV2` | optional | delivered after `SetSettingsApiV2` and before `PrepareV2` with a stable owner-scoped `SdToolApiV2` (`version = 1`, x86 `20` bytes); a non-`SD_OK` result fails preparation. Owner/generation-scoped native MCP tool registration through `HostToolRegistry`; see [Native diagnostics observations and tool registration](#native-diagnostics-observations-and-tool-registration) |
| `SimoderModule_PrepareV2` | required | receives the `SdHostApiV2` table (`32` bytes on x86, `version = 2`) published at a stable owner-scoped address after the optional extension setters; a non-`SD_OK` result fails preparation |
| `SimoderModule_AdmitV2` | required | called with the owner handle only when `base_ready` is true and `lifecycle_state == Ready`; a non-`SD_OK` result quiesces/drains the generation and returns the module's result |
| `SimoderModule_QuiesceV2` | required | called with the owner handle while the runtime holds the `native_host` mutex; no-op returning `SD_OK` when the generation is already `Drained`; module code runs under that mutex (see [Locking and re-entrancy](#locking-and-re-entrancy)) |
| `SimoderModule_DrainV2` | required | called with the owner handle while the runtime holds the `native_host` mutex; returns the module's non-`SD_OK` result (for example `SD_BUSY`) with the generation left `Stopping` and retained; once a drain has returned `SD_OK`, a later `drain_module` early-returns `SD_OK` without calling the module again (vehicle/owner cleanup and subscription deactivation already ran in the successful `drain_v2` callback); no unload follows `SD_OK` |

`query_mod_path` is owner-scoped and allowlisted by kind, but it is **not** existence- or canonicalization-
verified: `SD_PATH_MOD_DIR` is the parent directory of the resolved DLL entry (the package directory for the
usual root-level `entry`, but the DLL's parent for a nested entry), `SD_PATH_CONFIG_DIR` is
`<data_root>/config` (the host does not create it; settings live in `<data_root>/config.toon`),
`SD_PATH_LOGS_DIR` is `<data_root>/logs`, `SD_PATH_GAME_ROOT` is the game root, and `SD_PATH_MOD_ID` is the
mod id. A stale/inactive owner returns `SD_STALE`; an unknown kind returns `SD_INVALID`.

`SdHostApiV2` fields in the current host ([win32_native.rs](../../crates/simoder-d3d9/src/win32_native.rs), `prepare_v2`):

- `lifecycle_api_ptr` — **non-NULL**; points to the static `SdLifecycleApi` table (`snapshot`, `subscribe_current`,
  `unsubscribe`) implemented in [native_host_ext/lifecycle.rs](../../crates/simoder-d3d9/src/native_host_ext/lifecycle.rs).
  Snapshots carry the header, global host epoch/sequence/revision counters, lifecycle state and readiness flags
  (`SD_READY_RUNTIME`, `SD_READY_MENU`, and `SD_READY_CITY` toggled by the active city identity; host-set only — a
  module cannot assert readiness). The table implements the `Native/abi_v1.h` C08 lifecycle contract (admission,
  in-flight tracking, self/callback `SD_BUSY`, outside-thread drain, owner-deactivation cleanup):
  `subscribe_current` registers a per-owner
  subscription (maximum 64 per owner; `SD_RESOURCE_LIMIT` beyond that), writes the handle before delivering the
  current state synchronously, and returns `SD_STALE` (with the out handle cleared) if admission closed before the
  initial snapshot could run. Delivery goes through a per-subscription admission flag and in-flight counter with no
  host lock held while the callback runs. `unsubscribe` issued from inside any lifecycle callback on the calling
  thread (self-unsubscribe included) returns `SD_BUSY` without changing admission; an `unsubscribe` from another
  thread closes admission first and blocks until every in-flight callback for that subscription has returned, then
  removes it and returns `SD_OK` — no callback for that subscription can run after `SD_OK`. Unknown or removed
  handles return `SD_STALE`. Owner deactivation closes admission, drains in-flight callbacks and removes that
  owner's subscriptions before returning. Notification snapshots skip subscriptions whose admission closed before
  delivery; nested notifications are safe. See [Lifecycle subscription semantics (C08)](#lifecycle-subscription-semantics-c08).
- `semantic_api_ptr` — **non-NULL**; points to the host semantic table (`win32_semantic_abi.rs`), published as
  `version = 7` in every build, including the production `d3d9.dll`. The layout carries the
  baseline callbacks (`eval_ui_js`, `log_message`, `list_mod_tools`, `invoke_mod_tool`, `set_mod_enabled`,
  `runtime_snapshot`, `install_debug_tool_overlay`) plus `game_operation` (v6) and
  `scoped_game_operation` (v7) slots; both are populated at version 7. The table is not a sandbox
  and does not grant an agent session; operations still require the armed runtime scope, current
  client grant and consent.
- `dispatch_api_ptr`, `credential_api_ptr` — **NULL**.

The five required lifecycle exports are `QueryV2`, `PrepareV2`, `AdmitV2`, `QuiesceV2`, `DrainV2`; the host
additionally probes optional `QueryV2Ex`, `SetHostExtV2`, `SetHostHooksV1`, `SetDiagnosticSeamsV1`,
`SetObservationApiV2`, `SetSettingsApiV2` and `SetToolApiV2` (`resolve_abi_v2_callbacks`). Optional
extension tables are delivered before `PrepareV2` in the order `SetHostExtV2` → `SetHostHooksV1` →
`SetDiagnosticSeamsV1` → `SetObservationApiV2` → `SetSettingsApiV2` → `SetToolApiV2`; each setter is
optional independently, and a non-`SD_OK` result from any delivered setter fails preparation and
deactivates the owner.
`QueryV3` is not probed by this host.

## Native diagnostics observations and tool registration

`SdObservationApiV2` (schema version 1, x86 size `20`) carries the owner handle and one
`observe(owner, kind, request, out_buf, out_cap, out_len)` callback. Every call checks that
`owner` is a registered, active native owner; requests are UTF-8 JSON objects bounded to `8 KiB`,
responses are bounded to `256 KiB`, and `out_len` always receives the required length (`BufferSmall`
when the caller buffer is too small). Observations are read-only, thread-safe, never call the game
or EAWebKit thread, and need no sandbox scope, permit or MCP grant. The always-compiled slice-1
kinds are:

- `host-status`: host version, verified game build assessment (once the loader publishes it),
  host feature availability (`gameAutomation` reports `true` because the automation host is
  always compiled; `eawebkitInspector` reflects the x86 target; `diagnosticSeams` reports runtime
  arming state and no probe feature flags), resource-bridge
  readiness and the observation limits/kinds. The
  build assessment's `textSha256`/`verifiedText` are the **raw on-disk** `.text` digest and its
  retail pin (`SUPPORTED_GAME_DISK_TEXT_SHA256`); only `verifiedFile` gates hook installation, while
  `verifiedText` is diagnostic. `SUPPORTED_GAME_TEXT_SHA256` is the separate loaded/relocated host
  compatibility pin matching `simoder_scripting::RETAIL_SIMCITY_TEXT_SHA256` and is not reported
  here;
- `region-load`: the existing bounded `load_diagnostics` ring snapshot (capacity `32`);
- `surface-lane`: the always-on bounded compiled-surface lane ring (`surface_observation`, capacity
  `8`, newest mount attempts oldest-to-newest, including failed/rejected builds; see
  [region-engine.md](region-engine.md));
- `runtime`: the bounded `ModsUiSnapshot` projection plus script/reload statuses and
  `activeRegionId`; it never returns raw `config.toon`, `native_trust.toon`, state files or tokens.
  `activeRegionId` is the existing UI-reported `IntegratedSimoderRuntime::active_region()`; it is
  nullable and can be `null` for a loaded city because Base drops region context outside the main
  menu (see `engine_observations.rs`), so it is not a native city-identity or load-state signal;
- `logs`: a host-owned bounded tail/search of `<owner logs dir>/sc13modloader.log` (last `1 MiB`,
  newest `200` matches, each line clipped to `1024` scalar values), with optional `contains`,
  `source`, `level` and `modId` filters; the request cannot select a path. Selected lines are
  pre-budgeted at `96 KiB` raw, then the complete escaped/serialized JSON response is capped at
  `240 KiB` by dropping oldest selected lines, staying below the `256 KiB` envelope even for
  control characters, quotes, backslashes and emoji.

**Trusted-owner caveat (module obligation):** `owner` in both tables is a host-issued trusted
module identifier, not a capability token bound to the delivered table. Callbacks are shared host
statics, so the host validates only that `owner` names a registered active (for tools: admitted and
non-quiescing) owner and derives the owner identity from its own registry. Native modules execute
unrestricted code in-process — native SHA-256 trust, not this check, is the security boundary and
the host does not sandbox modules. Each module must pass the handle delivered to its own table;
passing another active module's handle misattributes observations/tools to that owner and delays
that owner's revocation.

`SdToolApiV2` (schema version 1, x86 size `20`) carries the owner handle and one
`register_tool(owner, descriptor, handler, user, out_tool)` callback. The host derives
`mod_id`/`generation` from its own owner registry; the module cannot supply identity. A strict
descriptor (unknown fields rejected, `<= 64 KiB`, `<= 32` tools/generation, schema objects,
bounded annotations/grants) is registered in `HostToolRegistry` under `(mod_id, generation)` and is
discovered by `simoder_mcp.dll` through the existing `list_mod_tools`/`invoke_mod_tool` ABI with
no MCP server or catalog change. Registration is accepted only after the host marks the owner
admitted (immediately before the module's `AdmitV2`), so a module registers and can probe
`observe("host-status")` from inside `AdmitV2`. Duplicate names, oversized descriptors, the
per-generation cap and stale/quiescing owners fail explicitly (`Conflict`, `ResourceLimit`,
`Stale`).

The per-generation descriptor caps (`32` tools, `64 KiB` descriptor, `16 KiB` schema) bound one
module, not the aggregate list: several modules can collectively exceed the MCP external tool-list
cap (`256 KiB`), in which case the external list is omitted/truncated by the MCP list path. The
host does not impose an aggregate descriptor-byte cap in slice 1; operators must keep the total
declared external tool list below the MCP cap.

Tool handlers run on the MCP caller thread, not the game thread; callbacks must be thread-safe,
bounded and must not panic across the FFI boundary. The host holds an in-flight count per owner:
`QuiesceV2` stops new registrations/invocations and revokes the generation's tools before invoking
module quiesce code, while callbacks already running may finish; `DrainV2` returns `Busy` until the
in-flight count is zero and otherwise deactivates the owner and clears residual tools. If cleanup
after a failed admission hits `Busy`, the runtime queues that owner and retries quiesce/drain
before the next native admission and at shutdown; while the failed generation remains
`Stopping`, re-preparing the same `mod_id` reports `Conflict` until the retry drains it. Shutdown
calls `retry_pending_native_drains` first and re-queues `Busy` admitted owners; revoke calls
`shutdown_native_module(owner, false)` once and returns `Err` on `Busy`/other without removing the
owner or recording `denied`, so the user retries after the callback finishes (see
[Lifecycle, budgets and failure semantics](#lifecycle-budgets-and-failure-semantics)). A tool callback's success response is UTF-8 JSON
(`<= 256 KiB`); another non-zero `SdResult` carries a UTF-8 error message surfaced to the MCP
client. `requiredGrants: []` tools are visible to any consented MCP session; MCP client consent and
native-mod SHA-256 trust remain the only approval gates.

## Locking and re-entrancy

- `runtime.rs` keeps one `Mutex<NativeModuleHost>` (`self.native_host`). `load_and_admit_native_module` holds that
  mutex across `prepare_module` and `admit_module` ([runtime.rs](../../crates/simoder-d3d9/src/runtime.rs)):
  every module entry point — `QueryV2`, optional `QueryV2Ex`, optional `SetHostExtV2`/`SetHostHooksV1`/
  `SetDiagnosticSeamsV1`/`SetObservationApiV2`/`SetSettingsApiV2`/`SetToolApiV2`, `PrepareV2`, `AdmitV2`,
  and the quiesce/drain calls triggered by a
  failing admit — executes while the mutex is held on the calling thread. `shutdown_native_module` holds the
  same mutex across `QuiesceV2`/`DrainV2`.
- Callers that take the mutex are the bootstrap worker (initial scan), the game/UI thread (`approveNative`, which
  loads/admits, and `revokeNative`, which shuts down, through `mods.*`), and the loader-shutdown path.
  `denyNative` only records trust/candidate state and does not enter the native host. The SDK promise for `PrepareV2` is only that it runs outside
  **loader/manager** locks (`Simoder-SDK/Native/native.h:66`); it does not promise exclusion from the host's
  `native_host` mutex, and this host does hold that mutex.
- Consequently a module callback that calls back into host admission/revocation/shutdown (`approveNative`,
  `revokeNative`, `shutdown_native_module`, or waits on a thread that needs the `native_host` mutex) can deadlock;
  long-running callbacks also block revocation and shutdown. `revokeNative` on a `Busy` drain returns an error
  rather than dropping the owner; retry after the in-flight tool/hook callback finishes.
- Host-ext and lifecycle callbacks (`log_message`, `query_mod_path`, `snapshot`, `subscribe_current`,
  `unsubscribe`) use the owner/subscription state in `native_host_ext.rs` and do not acquire the `native_host`
  mutex; they take short `OWNERS`/`SUBSCRIPTIONS` locks. A lifecycle state callback runs with **no** host lock
  held: `SUBSCRIPTIONS` is released before the callback, and the runtime calls `sync_lifecycle_state` /
  `set_city_ready` only after dropping `native_host` (`runtime.rs:1211-1217`, `1260-1266`, `1282-1288`, `791`).
  `SetHostExtV2`/extension setters/`PrepareV2` may therefore call these host callbacks without contending on `native_host`.
  Callbacks must not block or mutate host state; `unsubscribe` from inside a callback returns `SD_BUSY` instead of
  waiting or closing admission (see next section).
- Observation, tool and hook callbacks also do not take `native_host`: observation and `register_tool` calls
  validate the owner through `OWNERS`/the tool registry; tool handlers run on the MCP caller thread with the
  per-owner in-flight guard; `SdHostHooksV1` metadata/registration calls take the native-hook/registry locks and
  hook callbacks run on the engine/thread that invokes the target. Do not call back into admission/revocation/
  shutdown from these callbacks either (same `native_host` deadlock and in-flight `SD_BUSY` rules).

## Lifecycle subscription semantics (C08)

[native_host_ext/lifecycle.rs](../../crates/simoder-d3d9/src/native_host_ext/lifecycle.rs) implements the SDK
`Native/abi_v1.h` C08 lifecycle contract (admission, in-flight tracking, self/callback `SD_BUSY`, outside-thread
drain, owner-deactivation cleanup). The separate `Native/conformance.md` C08/BASE007 row also names ordered
transition sequencing and an overflow mailbox; those items remain U3 / NOT_RUN and are not implemented or tested
by this host revision. Per-subscription state is an admission flag (`Open` /
`Closed`) plus an `in_flight` counter, guarded by the `SUBSCRIPTIONS` mutex and a `Condvar`; a thread-local stack
tracks handles whose callback is executing on the current thread.

- **Admission and delivery.** Each delivery re-checks admission under `SUBSCRIPTIONS`, increments `in_flight`,
  copies the callback/user pair, releases the lock, and only then invokes the module callback. A pending
  notification snapshot therefore skips a subscription that was unsubscribed (or whose owner deactivated) before
  its turn, and no lock is held across the callback. `SdState` snapshots are stack values valid only for the call.
- **Self / callback unsubscribe (`SD_BUSY`).** Any `unsubscribe` issued while a lifecycle callback is executing on
  the calling thread — self-unsubscribe from the synchronous `subscribe_current` callback or from a notification
  callback, and cross-subscription unsubscribe — returns `SD_BUSY` immediately without closing admission or
  waiting. This enforces "no blocking/mutating reentry" and makes a self-unsubscribe deadlock impossible; the
  subscription stays active and can be unsubscribed later from a non-callback thread.
- **Outside-thread unsubscribe drains.** A non-callback `unsubscribe` marks the subscription `Closed` first, then
  waits on the condvar until `in_flight` reaches zero, removes the entry, and returns `SD_OK`. Callbacks already
  past admission finish before `SD_OK`; no callback for that subscription can start after admission closed, so
  none runs after `unsubscribe` returns. A handle already removed by a concurrent unsubscribe or deactivation
  returns `SD_STALE` (concurrent unsubscribes of the same handle: one `SD_OK`, the other `SD_STALE`).
- **Owner deactivation.** `deactivate_native_owner` marks the owner inactive under `OWNERS`, then
  `close_owner_subscriptions` closes admission for all of that owner's subscriptions, drains every in-flight
  callback (except callbacks active on the deactivating thread itself, which only matters if deactivation were
  ever invoked from inside a lifecycle callback), removes the entries, and returns. A concurrent `subscribe_current`
  either completes registration before deactivation and is drained, or observes the inactive owner and returns
  `SD_STALE`. `deactivate_native_owner` also runs native seam-hook cleanup before marking the owner inactive and
  revokes residual tools after the lifecycle drain; observation/tool table allocations stay retained for the
  process lifetime. After deactivation, snapshots and unsubscribes for that owner return `SD_STALE`.
- **Handles, limits and nested notifications.** Handles are `(monotonic slot, owner generation)` and are never
  reused, so an old handle never aliases a newer subscription. The per-owner limit is 64 (`MAX_NATIVE_SUBSCRIPTIONS_PER_GEN`);
  the 65th open subscription returns `SD_RESOURCE_LIMIT` and publishes no handle, and a freed slot can be reused
  by a new subscription with a fresh handle. The notification path is re-entrant-safe: if `sync_lifecycle_state`
  / `set_city_ready` runs again on the same thread while a callback is executing (host-internal functions, not
  exposed to module callbacks; the unit test drives this directly), the reentrant delivery increments `in_flight`
  a second time and drains correctly.
  Callbacks must not block or mutate lifecycle state; `subscribe_current`/`snapshot` do not deadlock from inside a
  callback because no host lock is held.

## Lifecycle, budgets and failure semantics

- The host keeps one `NativeModuleHost`; per-generation states are `Prepared` → `Active` → `Stopping` → `Drained`
  ([native_host/mod.rs](../../crates/simoder-mods/src/native_host/mod.rs), `NativeModuleScopeState`); host
  lifecycle states are `Cold`, `Starting`, `Ready`, `Stopping`, `Stopped`, `Faulted` (`SdLifecycleState`).
- `prepare_module`: validates registration (`module_id` format, source/mapped sizes, trust flag, expected == observed
  SHA-256); rejects a second non-drained generation for the same `module_id` (`Conflict`); enforces generation and
  retained-image/mapped-byte budgets (`RestartRequired`); records the retained image before querying; calls
  `QueryV2`, optional `QueryV2Ex`, then `PrepareV2`; a failed query/descriptor check leaves the retained-image
  entry recorded, and a failed `PrepareV2` also leaves a `Drained` generation behind.
- `admit_module` checks readiness **first**: `!base_ready || lifecycle_state != Ready` → `SD_NOT_READY` (so
  `Starting`, `Stopped`, or a Base-not-ready host returns `NotReady` before any owner lookup). It then returns
  `Stale` for a missing owner, `Invalid` for a generation that is not `Prepared`, `Conflict` for another `Active`
  generation of the same `module_id`, else calls `AdmitV2`. On a non-`SD_OK` module admit it calls
  `QuiesceV2`/`DrainV2` and returns the module's result; the generation ends `Drained` when that drain returns
  `SD_OK`, otherwise `Stopping` with `module_drained_once = false`.
- `load_and_admit_native_module` first calls `retry_pending_native_drains`, then chains prepare + admit under
  the mutex. If admit fails it calls `quiesce_module`/`drain_module`; when the drain returns `SD_BUSY` the owner
  is queued in `pending_native_drains` and retried before the next admission and at shutdown
  (`retry_pending_native_drains`; still-busy owners stay queued, completed/failed retries are dropped), while
  other results are dropped. While a failed generation remains `Stopping`, a new admission of the same `mod_id`
  returns `Conflict`. The admit error is returned to the caller ([runtime.rs](../../crates/simoder-d3d9/src/runtime.rs)).
- `quiesce_module`: no-op `SD_OK` if already `Drained`; otherwise marks the generation `Stopping` and calls
  `QuiesceV2`, returning its result. The Windows callback (`quiesce_v2`) first quiesces the owner's tools
  (`native_mod_tools::quiesce_owner`: stops new registrations/invocations and revokes the generation's tools) and
  runs vehicle-hook cleanup after the module call.
- `drain_module`: `SD_OK` if already `Drained`; if `Active`/`Prepared`, marks `Stopping` and calls `QuiesceV2`
  (result ignored); if the module has not already drained successfully, calls `DrainV2` and propagates **any**
  non-`SD_OK` result (for example `SD_BUSY`); on `SD_OK` sets `module_drained_once`, state `Drained`, and the
  Windows callback (`drain_v2`) calls `quiesce_owner` and `drain_gate` (returns `SD_BUSY` while a tool callback is
  in flight) before `DrainV2`; on `SD_OK` it runs vehicle-hook cleanup and calls `deactivate_native_owner`, which
  cleans native seam hooks, marks the owner inactive/admission-closed, closes admission and drains/removes that
  owner's lifecycle subscriptions, then revokes residual tools and clears tool-registry state (observation/tool
  table allocations stay retained). While `DrainV2` returns non-`SD_OK`,
  the generation stays `Stopping`, the owner stays active, lifecycle subscriptions remain registered, and
  `query_mod_path`/`log_message` remain usable.
- **Revocation returns `Err` on a failed drain.** `revoke_native_mod` calls `shutdown_native_module(owner, false)`.
  On `SD_OK`/`SD_STALE` it removes the owner from `ADMITTED_NATIVE_OWNERS`, records `denied` in
  `native_trust.toon`, and sets the candidate to `Denied`/`owner = None` (`Revoked by user in Mods UI`). On
  `SD_BUSY` (in-flight tool callback) it returns `Err` (`Native mod has an in-flight tool callback; retry
  revocation after it finishes`); any other non-`SD_OK` result returns `Err` (`Native mod did not drain cleanly
  (...); retry revocation`). In both error cases the owner keeps its `OWNERS` entry, admitted-list membership,
  tools and subscriptions; the trust decision and candidate status are not updated, and the generation remains
  `Stopping` until the user retries revocation (a later `approveNative` for the same `mod_id` returns `Conflict`
  while it is not `Drained`). A trust-store save error returns `Err` before the candidate status update.
- **Shutdown retries queued cleanup; `Busy` owners stay queued.** `shutdown_admitted_native_owners` first calls
  `retry_pending_native_drains` (the failed-admission queue), then `try_lock`s the admitted-owner list: if the
  lock is contended it skips every owner silently (no log and no retry of admitted owners; pending retries were
  already attempted and the list is left intact). It drains the list and calls `shutdown_native_module(owner, true)`
  once per owner: owners whose drain returns `SD_BUSY` are pushed back onto the admitted list; owners returning
  any other non-`SD_OK` result are removed from the list and not retried. `shutdown_native_module` sets the host
  to `Stopped` (and, after dropping the mutex, syncs lifecycle state to `Stopped`) only when that owner's drain
  returns `SD_OK`; a `QuiesceV2` failure alone is ignored. With zero admitted owners — or when `try_lock` is
  contended — `shutdown_native_module` is never called, so this path alone does not mark the host `Stopped`.
  A busy owner's generation stays `Stopping` with its subscriptions/owner state live; retries happen on the next
  admission or shutdown (no timer), and revocation can be retried by the user once the in-flight callback ends.
- Every image, failed preparation and borrowed host table stays retained to process exit; a restart is required
  to release retained images or exhausted budgets (`RestartRequired`).
- Admission after a valid Base is not guaranteed by exports/descriptors alone: `prepare_module` can still return
  `Invalid` (registration), `Denied` (trust/hash), `Conflict` (non-drained generation), `RestartRequired`
  (budgets) or `Version`; `admit_module` can return `NotReady`, `Stale`, `Invalid`, `Conflict` or the module's own
  `AdmitV2` result; `QueryV2`/`QueryV2Ex`/`PrepareV2` failures also reject the generation. `SD_NOT_READY` is the
  readiness check above (host not `Ready` — including `Starting` before Base validation and `Stopped` after a
  successful shutdown — or `base_ready` false because Base is missing/invalid or mods are disabled); there is no
  separate "qualified base provider" prerequisite.

## What the host does and does not do (ABI v2)

| Area | Host |
| --- | --- |
| Discovery | scans `mods/` at boot (`scan_and_load_native_mods`); generic Schema 2/3 manifests with `[native]`; skips `cache`, Schema 4 dirs and symlink/reparse entries |
| Trust | strict `native_trust.toon`, exact `(mod_id, sha256)`; UI approve/deny/revoke via `mods.*`; optional `autoApproveNativeUpdates`; revoke returns `Err` on `Busy`/other and keeps the owner for retry (see Lifecycle) |
| Base requirement | mandatory for all mods, including native; with mods enabled, missing `mods/simoder.base` triggers the console bootstrap prompt; invalid Base leaves `base_ready = false` and `AdmitV2` returns `SD_NOT_READY`; `SD_NOT_READY` also applies while the host is `Starting` or `Stopped` |
| Manifest / config | `[native]` entry/abi/abiMinor/sha256 (`abi` defaults to 2); `config.toon` `enabled` and `autoApproveNativeUpdates`; native admission is not controlled by `state.toon` or `ModManager` ON/OFF |
| Lifecycle | `QueryV2`, optional `QueryV2Ex`, `PrepareV2`, `AdmitV2`, `QuiesceV2`, `DrainV2`; `NativeModuleHost` state machine and budgets; ABI lifecycle exports run under the `native_host` mutex; `SdLifecycleApi` implements the `abi_v1.h` C08 lifecycle contract (self/callback unsubscribe `SD_BUSY`, outside-thread unsubscribe drains in-flight callbacks before `SD_OK`, owner deactivation drains/removes subscriptions and cleans hooks/tools); `conformance.md` C08/BASE007 ordered-sequence/overflow-mailbox remains U3/NOT_RUN; failed-admission cleanup `Busy` is queued/retried, shutdown re-queues `Busy` owners, revoke returns `Err` on `Busy`/other |
| Host tables | non-NULL `SdLifecycleApi` and semantic table (v7 in every build; game-operation slots populated); optional `SdHostExtV2`, `SdHostHooksV1`, `SdDiagnosticSeamsV1`, `SdObservationApiV2`, `SdSettingsApiV2` and `SdToolApiV2` delivered before `PrepareV2` in that order; `dispatch` and `credentials` NULL; `QueryV3` not probed |
| Paths / logging | `query_mod_path` is owner-scoped/kind-checked but not existence-verified: DLL parent as mod dir, `<data_root>/config` (not created), `<data_root>/logs`, game root, mod id; `log_message` routed with `MOD` source id; file sink `simoder/logs/sc13modloader.log` ([logging.md](../logging.md)) |
| Hot reload | **not supported** for native DLLs; no watcher/re-scan after boot; `host.mods.refresh` (`ModManager::refresh`) discovers authoring/script mods added while running (retiring missing active authoring mods and reconciling Luau/raw resources even on error), not native packages; region declarations are re-applied on enable/disable/refresh (a missing active region mod retired by Refresh is marked `Missing` and unloaded — profiles unregistered, templates/packages removed, slot/pins kept — and the launcher template cache is refreshed; script hot reload of a region-declaring mod stays refused); Base/scripts/dev_ui have their own reload paths |
| Update | close game, replace DLL/manifest, restart; new SHA-256 → `PendingApproval` (or auto-approve when previously approved for same mod+dll). For an `Active` candidate, `approveNative` is a no-op returning `Ok` without re-reading files. For a non-active candidate, changed bytes refresh to `PendingApproval` on a failed approve and can be admitted in-session after a second approve/UI refresh; if a prior generation for that `mod_id` is not `Drained`, that attempt fails with `Conflict` (an Active module is never swapped in-session) |
| Unload | **never**; revoke attempts quiesce/drain once; `OK`/`Stale` removes the owner and records `denied`; `Busy`/error returns `Err` and keeps the owner, tools and subscriptions for retry; images and host tables stay mapped until process exit |
| Strict PE profile | not enforced beyond PE32/x86, size/section bounds and SHA-256; entry point/TLS/imports/CLR are not rejected |

## Diagnostics and logs

Diagnostic lines use the central loader log (`LogSourceType::Loader`/`Mod`), source names `simoder.native-host`,
`simoder-d3d9`, or the module `mod_id`, and land in `simoder/logs/sc13modloader.log`. The console bootstrap
prompt writes only to its allocated console (`CONOUT$`); refusal or download/extraction failure exits the
process before any bootstrap log write. `simoder/logs/proxy-bootstrap.log` (`BOOTSTRAP_LOG_RELATIVE_PATH`)
receives the initialized-runtime summary, the `proxy.disabled` marker message, and `Bootstrap error: …` from
the loader worker (`win32_loader.rs`, `append_bootstrap_log`). Representative native lines:

- `Discovered mod '<id>' (version=…, scripts=…, native=…)` and `Skipped mod directory '<dir>': …`;
- `Native DLL '<entry>' (sha256=<hex>) registered as PendingApproval for in-game Mods UI consent`;
- `Automatically approved native DLL update '<entry>' (sha256=<hex>)`;
- `Native DLL '<entry>' (sha256=<hex>) denied by native_trust.toon`;
- `Refused '<entry>': …` and `manifest sha256 mismatch against disk bytes for '<entry>'`;
- `Admitted native module '<mod_id>' (entry='<entry>', slot=…, gen=…, sha256=…`;
- `NativeModuleHost rejected admission for '<entry>': …` / `Refused '<entry>': …`;
- `Mandatory 'simoder.base' check failed (…); native module admission blocked (SdResult::NotReady)`.

## Ownership and verification

- Declaration authority: `Simoder-SDK/Native` (`native.h`, `native_ex.h`, `host_ext.h`, `compatibility.md`,
  `native-compat.json`) in the [Simoder-SDK](https://github.com/SimCity13-Modders/Simoder-SDK) repository. The
  updated native declarations and `examples/minimal-native` are on the SDK integration branches
  (`agent/hooks-v2-abi` and `agent/c08-sdk`) and publish to the repository when those branches merge; this host
  tree does not vendor them. The baseline contract digest is pinned
  as `SD_CONTRACT_SHA256_HEX` in [native_host/mod.rs](../../crates/simoder-mods/src/native_host/mod.rs).
- Reference example: `Simoder-SDK/examples/minimal-native` (exports the five required calls plus optional
  `QueryV2Ex`, built as `i686-pc-windows-msvc`); it is not yet on the public `main` branch in this checkout.
- Tests: [native_compat.rs](../../crates/simoder-d3d9/tests/native_compat.rs) loads real SDK fixture DLLs
  (`Simoder-SDK/tests/native-compat` or `SIMODER_SDK_COMPAT`) through prepare/admit/quiesce/drain for ABI 2.0 and
  2.1 and rejects bad pins/unknown majors; [native_host_and_tools.rs](../../crates/simoder-mods/tests/native_host_and_tools.rs)
  covers host policy, budgets, failed-admission `Busy` retry, ABI 2.1 descriptors and decoupled tool registries
  (`8 passed, 1 ignored` requiring a retail package); [native_trust.rs](../../crates/simoder-mods/tests/native_trust.rs)
  covers `[native]` manifest parsing and trust persistence/update policy; `native_scan_policy` covers Schema 4
  routing; [hooks_native_tests.rs](../../crates/simoder-d3d9/src/hooks_native_tests.rs) and
  [hook_bindings_tests.rs](../../crates/simoder-d3d9/src/base_bridge/hook_bindings_tests.rs) cover the native seam-hook
  table/frames and JS bindings; [renderer_shader_capability.rs](../../crates/simoder-mods/tests/renderer_shader_capability.rs)
  and [mods_refresh.rs](../../crates/simoder-d3d9/tests/mods_refresh.rs) cover shader-capability ownership and Refresh
  rescan (`4 passed`, `1 passed`); [native_host_ext/tests.rs](../../crates/simoder-d3d9/src/native_host_ext/tests.rs)
  covers snapshot/path/table stability plus tool/observation table publication and admission gates,
  and [native_host_ext/lifecycle_tests.rs](../../crates/simoder-d3d9/src/native_host_ext/lifecycle_tests.rs) covers
  the C08 lifecycle contract: self-unsubscribe `SD_BUSY` from the synchronous `subscribe_current` callback and from
  notification callbacks, outside-thread unsubscribe draining an in-flight initial or notification callback before
  `SD_OK` with no later delivery, pending-snapshot cancellation, nested notifications, cross-subscription callback
  unsubscribe `SD_BUSY`, stale/removed handles, owner-deactivation drain and multi-owner isolation, and the
  64-subscription limit and concurrent double-unsubscribe (`SD_OK` + `SD_STALE`); `tests.rs` also holds the
  initial-callback drain test (`native_host_ext` host tests: 16 passing on x64; `hooks_native` lib tests 6 passing;
  `simoder-d3d9` also `cargo check --tests` for `i686-pc-windows-msvc`).
- Boundaries: Simoder owns loading, trust, storage, admission and the low-level host API; Simoder-Base owns the
  Mods/trust UI and the mandatory Base package; Simoder-DevTools-MCP is an optional native DevTool mod
  (`simoder.devtools.mcp`); see [MCP DevTool](mcp-devtool.md) and [ADR 0001](decisions/0001-mcp-native-devtool.md).

## Evidence map (paths and line numbers in this tree)

| Claim | Code / test |
| --- | --- |
| Native scan runs at boot after Base validation | `win32_loader.rs:382-420`; `crates/simoder-d3d9/src/native_scan_policy.rs:1-40` |
| Base bootstrap console prompt, `[Y/N]`, exit codes, mods-enabled condition | `win32_loader.rs:382-384`; `win32_console.rs:432-621` (refusal `520-529`, download `584-597`, extract `601-617`); disabled-marker log `win32_loader.rs:529-531` |
| Bootstrap log contents | `win32_loader.rs:529-539`, `611-620`; `crates/simoder-crash/src/config.rs:22` |
| Base validation sets host readiness | `runtime.rs:1182-1300` (`1211-1217` Starting, `1259-1266` Ready, `1282-1288` failure) |
| Scan, `[native]` parsing, trust decision, auto-approve, staging and admission | `win32_native.rs:377-529`, `544-735`, `736-819`, `820-851`, `852-897`, `899-976`, `978-1002`, `1004-1053` |
| `[native]` manifest schema, defaults, aliases and validation | `manifest/authoring.rs:148-165`, `443-490`; `types.rs:741-780`; tests `tests/native_trust.rs` |
| Trust store, exact `(mod_id, sha256)` and update policy | `native_trust.rs:47-136`; tests `tests/native_trust.rs` |
| Mods UI trust actions; approve/deny/revoke; authoring-mod refresh rescan (native admission boot-time; region declarations re-applied on enable/disable/refresh) | `base_bridge/bindings.rs:743-855`; `base_bridge/mod.rs:315-336`, `449-470`; `win32_ui_sync.rs:169-250`, `2156-2215`; `runtime.rs:1277-1415`; `win32_native.rs:736-897`; `base_bridge/mods_refresh_tests.rs:1-122`; `tests/mods_refresh.rs:24-216`; `tests/region_runtime_refresh.rs`; `region_engine/region_template_refresh.rs` |
| `NativeModuleHost` states, budgets, prepare/admit/quiesce/drain | `native_host/mod.rs:59-72`, `332-342`, `405-450`, `484-654`; tests `tests/native_host_and_tools.rs:94-302`, `tests/native_compat.rs:199-303` |
| Locking: exports called under `native_host` mutex; shutdown under same mutex; lifecycle state callbacks run without host locks | `runtime.rs:1304-1363`, `1211-1217`, `1260-1266`, `1282-1288`, `791`; `win32_native.rs:217-373`; `native_host_ext/lifecycle.rs:145-225`, `269-286`; SDK `Native/native.h:66` |
| Revoke `Err` on `Busy`/other; failed-admission queue/retry; shutdown `try_lock`/`Busy` retained/zero-owner `Stopped` behavior | `win32_native.rs:361-373`, `852-897`; `runtime.rs:1330-1363`; tests `native_host_and_tools.rs:94-151` |
| Host lifecycle table behavior (C08 admission/in-flight/drain, self-unsubscribe `SD_BUSY`, global counters) | `native_host_ext/lifecycle.rs:145-225` (delivery), `226-297` (state + owner close/drain), `301-436` (snapshot/subscribe/unsubscribe/table); tests `native_host_ext/lifecycle_tests.rs:24-595`, `native_host_ext/tests.rs:290-362` |
| Owner registry, admission/quiesce gates and stable extension tables | `native_host_ext.rs:152-424` (`deactivate_native_owner` `238-254`, `tool_api_v2_ptr` `267`, `observation_api_v2_ptr` `278`, `mark_native_owner_admitted` `312`, `owner_identity` `373`, `has_other_active_owner` `386`, `max_active_owner_generation` `397`); tests `native_host_ext/tests.rs:206-289` |
| Native seam-hook table, metadata and frame accessors | `hooks_native.rs:125-260` (table `125`, stable table `200`, cleanup `225`, adoption/retirement `253`); `win32_native.rs:241-257`; tests `hooks_native_tests.rs`, `hook_bindings_tests.rs` |
| Observation/tool tables, registration/in-flight guards and diagnostics providers | `native_observation.rs:21-306` (`build_observation_api_v2` `60`), `native_mod_tools.rs:34-761` (`build_tool_api_v2` `97`, `in_flight_count` `235`, `drain_gate` `248`, `revoke_owner_tools` `306`, `quiesce_owner` `328`, `on_owner_deactivated` `338`); `win32_native.rs:258-285`, `324-350`; tests `native_host_and_tools.rs:232-302`, `renderer_shader_capability.rs:13-133` |
| `query_mod_path` values and validation scope | `native_host_ext.rs:188-241`, `429-474`; tests `native_host_ext/tests.rs:17-63` |
| Staging write/check order | `win32_native.rs:978-1002` |
| Exports, `QueryV2Ex`, `SetHostExtV2`/`SetHostHooksV1`/`SetDiagnosticSeamsV1`/`SetObservationApiV2`/`SetSettingsApiV2`/`SetToolApiV2`, host tables | `win32_native.rs:132-145`, `246-369` (delivery order), `1074-1130` (resolution); `native_host/mod.rs:236-328`; `native_host_ext.rs:93-162`, `258-334`, `476-487`; `native_host_ext/lifecycle.rs:301-436` |
| Semantic table version and pointer | `win32_semantic_abi.rs:97-149`, `468-486` |
| PE32 checks and size bounds | `pe.rs:111-191`; `win32_native.rs:899-920`; `native_host/mod.rs:60-72` |
| Native admission independent of `state.toon` / ON-OFF; authoring list excludes native IDs | `runtime.rs:571-620`; `manager/mod.rs:662-700`; `win32_native.rs:377-529` |
| Loader shutdown drains admitted owners, re-queues `Busy`, marks `Stopped` only on `SD_OK` | `win32_loader.rs:175-196`; `win32_native.rs:361-373`; `runtime.rs:1330-1363` |
| ABI 2.0/2.1 fixture lifecycle | `tests/native_compat.rs:199-303` |
