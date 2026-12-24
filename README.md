# Simoder

[![Download Latest (Nightly)](https://img.shields.io/github/actions/workflow/status/SimCity13-Modders/Simoder/ci.yml?branch=main&label=Download%20latest%20(nightly)&logo=githubactions&logoColor=white)](https://nightly.link/SimCity13-Modders/Simoder/workflows/ci/main/simoder-windows-x86.zip)
[![Download Latest Release](https://img.shields.io/github/v/release/SimCity13-Modders/Simoder?label=Download%20latest%20release&logo=github)](https://github.com/SimCity13-Modders/Simoder/releases/latest)
[![Star](https://img.shields.io/github/stars/SimCity13-Modders/Simoder?style=social)](https://github.com/SimCity13-Modders/Simoder/stargazers)

**Simoder** is an in-game mod loader, runtime host, and declarative UI composition platform for **SimCity (2013)** and **Cities of Tomorrow**, written in Rust (`edition = "2024"`). Its production distribution is a single integrated 32-bit x86 `d3d9.dll` proxy placed beside `SimCity.exe` — forwarding Direct3D 9 calls to Windows and initializing Simoder safely after graphics creation, outside `DllMain`, after validating the exact PE32 retail game build.

## Dependencies & Requirements

- **Game**: SimCity (2013) / Cities of Tomorrow (`10.3.6.0`, 32-bit x86 Windows retail build)
- **Required Base Mod**: [Simoder-Base](https://github.com/SimCity13-Modders/Simoder-Base) (`mods/simoder.base`) — pure-Luau semantic layer & in-game `Mods` UI. Required for **all** mods, including `ABI v2` native `.dll` modules: Base validation gates native admission (`AdmitV2` returns `SD_NOT_READY` without it), and with mods enabled, if `mods/simoder.base` is missing Simoder opens a console `[Y/N]` prompt to download the official release (refusing exits the game).
- **Building from source (optional)**: Rust toolchain with `x86_64-pc-windows-msvc` (host tests) and `i686-pc-windows-msvc` (32-bit `d3d9.dll` runtime target)

## Installation

1. Close SimCity completely.
2. Download `d3d9.dll` from the **Release** or **Nightly** badge above (or build `target/i686-pc-windows-msvc/release/simoder_d3d9.dll` and rename it to `d3d9.dll`).
3. Copy `d3d9.dll` next to `SimCity.exe` (`<SimCity Install>\SimCity\d3d9.dll`).
4. Install [Simoder-Base](https://github.com/SimCity13-Modders/Simoder-Base) into `<SimCity Install>\mods\simoder.base\`.
5. Place any user mods into `<SimCity Install>\mods\<mod-folder>\` and launch SimCity normally.

```text
<SimCity Install>/
  SimCity/SimCity.exe
  SimCity/d3d9.dll            # Simoder integrated x86 proxy runtime
  mods/simoder.base/          # Required Simoder-Base Luau UI & services
  mods/<user-mod>/mod.toml    # Installed user mods
  mods/<native-mod>/          # Native mod: mod.toml + declared .dll
  simoder/config.toon         # Generated runtime settings
  simoder/state.toon          # Generated mod activation order
  simoder/native_trust.toon   # SHA-256 trust decisions for native DLL / dev_ui mods
  simoder/native-staging/     # Staged copies of approved native DLLs (re-hashed before load)
  simoder/logs/               # Diagnostic logs
  simoder/crashes/            # Redacted crash reports
```

## Native modules (ABI v2)

Native `.dll` mods are trusted separately from script/authoring mods and run unrestricted machine code
outside the sandbox. They use the same mandatory Base installation as every other mod.

A native package is a Schema 2 authoring directory with a `[native]` table (`simoder.authoring`, or
`simoder.native-devtool` for DevTools packages; Schema 4 region and Schema 3 raw-resource manifests have no
`[native]` table):

```toml
schemaVersion = 2
format = "simoder.authoring"

[metadata]
id = "author.native-mod"
name = "Native Mod"
version = "1.0.0"

[native]
entry = "module.dll"          # alias: module; relative .dll path inside the mod directory
abi = 2                        # alias: contractVersion; optional, default 2; must equal host major 2
abiMinor = 1                   # optional, default 0, max 1; alias: contractMinor
sha256 = "<lowercase 64 hex>"  # optional integrity pin; mismatch fails manifest loading
```

**Trust.** Trust is per `(mod_id, exact DLL SHA-256)` in `simoder/native_trust.toon`; any byte change
invalidates it. At startup, an unapproved DLL that passes manifest loading, PE32/size checks and the optional
pin check is registered as `pending-approval` (DLL validation failures appear as `failed`; a manifest `sha256`
mismatch skips the package at manifest load); approve or deny it in **Mods → Native DLLs** (Simoder-Base `Mods` UI).
Approval re-hashes the DLL on disk, persists `approved`, then stages, loads and admits it. Revocation makes a
best-effort `QuiesceV2`/`DrainV2` call, records `denied`, and drops the module from the shutdown list; the drain
result is not surfaced or retried. If the module returns `SD_BUSY` or an error, its generation stays `Stopping`
and its lifecycle subscriptions/host-ext state may remain live, and re-approval in the same session fails with
`Conflict` (see the boundary page).
To opt in to automatic approval of updates to previously approved native DLLs, add
`autoApproveNativeUpdates: true` at the root of `simoder/config.toon` and restart the game. The default is
`false`. Initial approval is still required, and a denied hash or a changed DLL entry is not approved
automatically. This option trusts future code changes for an approved mod and DLL name; Dev UI scripts are
unaffected.

**Update and restart.** Native modules are not hot-reloaded, loaded images are never unloaded, and the native
scan runs once per game start. To update: close the game, replace the DLL/manifest, start the game, then
approve the new SHA-256 in **Mods → Native DLLs** (or rely on `autoApproveNativeUpdates`). An `Active` module
cannot be swapped in-session. For a non-active candidate, a disk change is noticed only when `approveNative`
re-hashes it and refreshes the candidate to `pending-approval` (that first approve fails); a second approve after
the UI refreshes can stage and admit the new bytes in-session if the host is ready and no non-drained generation
exists for that `mod_id` (otherwise `Conflict`).

**Exports and host API.** A module exports the five ABI v2 lifecycle calls (`SimoderModule_QueryV2`,
`SimoderModule_PrepareV2`, `SimoderModule_AdmitV2`, `SimoderModule_QuiesceV2`, `SimoderModule_DrainV2`); the
host also probes optional `SimoderModule_QueryV2Ex` (ABI 2.1 negotiation only) and `SimoderModule_SetHostExtV2`.
`AdmitV2` runs only after `mods/simoder.base` validates; without a valid Base the host stays not ready and
rejects admission with `SD_NOT_READY`. The host passes a non-NULL lifecycle API and semantic table; `dispatch`
and `credentials` are NULL. The ABI v2 lifecycle exports (`QueryV2`, `PrepareV2`, `AdmitV2`, `QuiesceV2`,
`DrainV2`) run while the host holds its `native_host` mutex (the loader/manager locks are not held); do not call
back into host admission/revoke/shutdown from a callback. The lifecycle table implements the `abi_v1.h` C08
lifecycle contract (admission/in-flight/drain/self-unsubscribe `SD_BUSY`/owner cleanup; the separate
`conformance.md` C08/BASE007 ordered-sequence/overflow-mailbox items remain U3/NOT_RUN): callbacks
must not block or mutate host state, `unsubscribe` from inside a callback (including self-unsubscribe) returns
`SD_BUSY`, an `unsubscribe` from another thread closes admission and waits for in-flight callbacks before
`SD_OK` so none runs afterwards, and owner deactivation closes, drains and removes that owner's subscriptions.
See [docs/architecture/native-module-boundary.md](docs/architecture/native-module-boundary.md)
for the exact surface, lock scope, loading profile and limits, and the
[Simoder-SDK](https://github.com/SimCity13-Modders/Simoder-SDK) repository for declarations (`Native/README.md`)
and the `examples/minimal-native` starting point (the updated Native package and example are on the SDK
integration branch, not yet on the public `main` branch in this checkout).

**Logs.** Discovery, trust and admission lines go to `simoder/logs/sc13modloader.log`; look for sources
`simoder.native-host`, `simoder-d3d9` or the mod's `metadata.id` (`Admitted native module`, `PendingApproval`,
`Automatically approved native DLL update`, `NativeModuleHost rejected admission`). The `[Y/N]` bootstrap prompt
writes only to its console; `simoder/logs/proxy-bootstrap.log` records the runtime-init summary, the
`proxy.disabled` marker message and `Bootstrap error: …` (not the prompt text). See [docs/logging.md](docs/logging.md).

**Limits.** The loader accepts PE32 x86 DLLs up to 16 MiB and checks SHA-256 plus bounded PE/section data; it
does not currently reject entry points, TLS, import tables or CLR metadata, and there is no CRT/import
allowlist. The staging path is predictable and the staged file is written before its reparse/symlink check;
there is no read lease or hard-link check. Module entry points run under the host `native_host` mutex;
revoke/shutdown drains are best-effort and not retried, and lifecycle state callbacks run without host locks and
must not block or mutate host state. Trust is explicit consent, not a sandbox. The boundary page lists the full
loading and lifecycle limits.

---

## Crate Architecture

| Crate | Responsibility |
| --- | --- |
| `simoder-core` | Core identifiers (`Tgi`), GlassBox FNV-1 hashing, IDA byte-signature scanner, runtime PROP table patching, producer-side path redaction, and the bounded `DiagnosticLogPipeline`. |
| `simoder-formats` | Binary and text codecs reusing `Simoder-OpenSCP` (`dbpf`, `sc-properties`, `rw4`, `sc-format`), `serde_toon` (`config.toon` / `state.toon`), and `oxilangtag` BCP-47 locale resolution. |
| `simoder-mods` | Mod discovery, Schema 2 (`simoder.authoring`) and Schema 3 (`simoder.raw-resources`) validation, `PatchRegistry`, DBPF overlay packaging, `ABI v2` `NativeModuleHost`, `HostToolRegistry`, `KeybindRegistry`, and `NativeTrustStore`. |
| `simoder-scripting` | Dual-engine `ScriptVm` (`Luau` via `mlua` and `JavaScript` ES2020 via `rquickjs`), `ScriptScheduler`, `PreHook`/`PostHook`/`OverrideFunction`, cross-VM proxies, `DelayedCalls`, and `Utils`. |
| `simoder-crash` | Controlled Beta crash handler, SHA-256 build-verified stack symbolication, Win32 crash report dialog, 14-channel Backend <-> Frontend `EAWebKit` bridge observer (`BridgeTime`), and `SLDelta` v4 / `cEcoGame` rule telemetry. |
| `simoder-d3d9` | 32-bit x86 `d3d9.dll` proxy export table (`ordinals 16..=38`), PE32 retail build verifier (`goblin`), COM vftable/shader validation, Win32 UI dispatch & `EAWebKit` bridge, `Simoder-Base` host, and `IntegratedSimoderRuntime`. |

## Build & Verification

Simoder targets Rust `edition = "2024"` and verifies both 64-bit host tests and the 32-bit Windows game target:

The workspace format crates (`dbpf`, `sc-properties`, `rw4`) and `sc-map` pin one public
OpenSCP git revision; the first build on a clean machine needs network access or a populated
Cargo git cache (later builds can be `--offline`). The pin is temporary until OpenSCP
publishes the map/transport crate on crates.io; see `docs/changelog.md`.

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --target i686-pc-windows-msvc -- -D warnings
cargo test --workspace
cargo test --workspace --target i686-pc-windows-msvc
cargo doc --workspace --no-deps
cargo build --release --target i686-pc-windows-msvc -p simoder-d3d9
```

## Ecosystem & Repository Policy

- **[Simoder-Base](https://github.com/SimCity13-Modders/Simoder-Base)** — Required pure-Luau semantic layer and in-game `Mods` / `Keybinds` UI.
- **[Simoder-SDK](https://github.com/SimCity13-Modders/Simoder-SDK)** — Canonical Luau, TypeScript/JS, and C/C++ `ABI v2` declarations.
- **[Simoder-MCP](https://github.com/SimCity13-Modders/Simoder-MCP)** — Optional native `ABI v2` MCP DevTool mod (`simoder_mcp.dll`) for AI-assisted live inspection and automation.
- **[Simoder-DevTools](https://github.com/SimCity13-Modders/Simoder-DevTools)** — Offline workspace CLI (`simoder-workspace`) and packager tools.
- **[Simoder-Mod-Examples](https://github.com/SimCity13-Modders/Simoder-Mod-Examples)** — Reference example mods for Luau, Base API, PROP, and TOML.

Authored Rust code enforces `#![forbid(unsafe_code)]` outside minimal audited Win32 FFI boundaries and follows [docs/ai/definition-of-done.md](docs/ai/definition-of-done.md). Original source is licensed under [MIT](LICENSE); third-party dependencies retain their notices in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
