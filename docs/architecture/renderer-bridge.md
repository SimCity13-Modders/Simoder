# Renderer bridge and shader packs

Status: Phase A+B+C implemented on `agent/137-renderer-hot` (commit `cf21ddc`); Phase D
(the host-built `api.renderer` table for Base-hosted mods, host-private `renderer` and PoC
integration) and the A137-C audit fixes
(M06/M07/M08, S02/S11/S12/S13) are implemented on `agent/137-renderer-base` (2026-12-17). This document describes
only the surface that exists in the current source tree. The release-gating decision is recorded in
[ADR-0009](decisions/0009-renderer-bridge-release-surface.md). Sections marked **Not yet implemented**
describe planned or deferred work that must not be treated as available.

## Scope and ownership

Simoder owns the low-level renderer bridge in the shipped `d3d9.dll`: pack discovery, strict
validation, HLSL compilation/cache, program identity/catalogue, creation-time shader override,
live alias-based hot-swap at the Present boundary, Reset/device lifecycle and bounded status/ledger state.
The bridge is compiled into every Windows build, including the
release build; it has no Cargo feature gate (`crates/simoder-d3d9/src/lib.rs`, `src/renderer_bridge/`).

The mod-facing `api.renderer` table is host-built for Base-hosted Luau mods
(`base_bridge/renderer_bindings.rs`) and, for all-runtime parity per the Product Owner decision of
2026-12-24, installed by `simoder-scripting` for standalone Luau/JS/TS VMs (global `api.renderer`,
`simoder.renderer` alias) and by `script_host_api`/`native_renderer` for native modules
(`SdRendererApiV1`); the Base-private `renderer` table is host-owned. Simoder-Base does not
re-implement it. See [current provider and ownership status](#host-built-apirenderer-and-host-private-renderer).
Authoring tools, renderer events/UI and example mods
remain separate repositories/stages (see **Not yet implemented**). External native `.dll` modules keep their existing
explicit trust flow (`native_trust.toon`); the shader-pack capability below does not change it.

## Pack sources and trust

Two roots are discovered at bootstrap, after the ModManager has restored enabled mods and off the
D3D9 render thread (`win32_loader.rs` → `renderer_bridge::runtime::bootstrap`):

| Root | Owner | Trust |
| --- | --- | --- |
| `<data_root>/shader-packs/<pack-id>/` | `None` (standalone) | The host-owned data root; a valid strict pack placed there is accepted. |
| `<mods_root>/<mod_id>/shader-packs/<pack-id>/` | `mod_id` | Only for an **enabled** mod whose `mod.toml` declares the closed `renderer.shader` capability. |

- There is no `allowlist.toml` and no separate trusted-mod/SHA consent prompt for shader packs.
  Enabling a mod that declares `renderer.shader` is the consent decision; the host still validates
  every pack strictly and fails closed to retail.
- Authoring manifests (Schema 2) declare `requiredCapabilities = ["renderer.shader"]`; Schema 3
  raw-resources manifests use the same `requiredCapabilities` set. A pack-only authoring mod (one
  with no other payload) is accepted when it declares `renderer.shader`; the host then discovers
  its `shader-packs/` directory. The capability lives in the closed `RuntimeCapability` set
  (`crates/simoder-mods/src/types.rs`).
- An enabled mod with a `shader-packs/` directory but without the capability is ignored and reported
  as a `BRIDGE error` diagnostic; a disabled mod's packs are never discovered.
- Discovery is bounded to `MAX_PACKS = 512` pack records (loaded or rejected); packs beyond the
  bound are recorded as rejected (with their owning mod) instead of being silently dropped. Roots are scanned in
  order: standalone first, then enabled mod roots in stable mod-id order (`ModManager::mod_directories`),
  not activation order. Duplicate pack ids keep the first discovery and emit a duplicate warning.
- Mod-owned packs are authorized **live**, not only at bootstrap: the bridge resolves currently
  effective mods (global enablement plus region overrides) and each mod's current
  `renderer.shader` capability on discovery, `select`, `reload`, `refresh`, `validate`, `inspect`
  and the 750 ms watcher tick. Disabling a mod, losing the capability or changing the active region
  revokes its packs immediately: the active pack is dropped from `activePack` as soon as
  reconciliation observes the revocation (so new creations get retail before any swap), and a Clear
  is staged or kept pending to restore existing override handles at Present (retried if that swap
  fails). Authorization reconciliation runs on every watcher tick even when the live roots are
  unchanged and immediately filters revoked packs. `paths.mod_roots` advance only on a successful
  refresh commit, so a failed authorization refresh is retried on the next tick. A mod enabled after
  bootstrap is discovered by the next refresh or watcher tick; the Luau mod-lifecycle pass also
  reconciles renderer authorization **before** loading newly enabled mods or unloading disabled
  ones, so the host-built `api.renderer.select` in `onEnable` resolves the mod's own pack on that pass when no
  other pack is active, and a disabled mod's pack is revoked before `onDisable` clears its
  selection. The game-thread refresh is not serialized with watcher/hot-reload commits yet: while
  another pack is active, a concurrent watcher commit can defer discovery past `onEnable`. The
  mod's refresh-and-retry fallback can still select when no other owner holds the active pack;
  otherwise the next watcher tick rediscovers the pack, but `onEnable` is not re-run until the mod
  is re-enabled (deferred follow-up; the primary enable path has live evidence in the
  audit).
- Bootstrap parses and validates manifests, paths, digests and limits, and loads the HLSL source
  bytes into memory. It does **not** compile HLSL; compilation happens on `select`, `reload`,
  `refresh`, `validate` and the automatic hot-reload poller, all off the render thread.
- Bootstrap admits the bridge only when the runtime is enabled and the on-disk executable matches
  `SUPPORTED_GAME_FILE_SHA256` (`BuildAssessment::verified_retail_file`). The pack pin is canonical:
  `game_file_sha256 = SUPPORTED_GAME_FILE_SHA256` and
  `game_text_sha256 = SUPPORTED_GAME_TEXT_SHA256`, the build-verified canonical **loaded** `.text`
  digest. The retail executable is packed on disk, so the raw on-disk `.text` digest retained on
  `pe::BuildAssessment::text_sha256` for diagnostics differs from the loaded digest; it is not
  logged or serialized by itself and is never used as a pack pin or compared with
  `pack.game_text_sha256`. An unverified file or a
  disabled runtime leaves the bridge disabled (`BRIDGE disabled
  reason=unverified-build-or-runtime-disabled`).

## Pack manifest v1 (`pack.toml`)

Every document is strict: unknown fields at any level are rejected, digests are lowercase
64-character SHA-256 hex, and `schema` must be `1`. The pack directory name must equal `pack.id`.

```toml
schema = 1
[pack]
id = "terrain-tint"
name = "Terrain Tint"
version = "0.1.0"
game_build = "10.3.6.0"
game_file_sha256 = "<64 lowercase hex>"
game_text_sha256 = "<64 lowercase hex>"

[[overrides]]
[overrides.target]
stage = "ps"            # ps | vs
match = "baseline"      # baseline (default) | input
sha256 = "<64 lowercase hex>"
bytes = 576
# role = "terrain-ps"   # optional advisory token, never used for matching
# id = "ps3:<16 hex>:<bytes>"  # optional computed-id consistency check
[overrides.payload]
kind = "hlsl"           # the only v1 payload kind; compiled bytecode is never shipped in a pack
source = "shaders/main.hlsl"
entry = "main"
sha256 = "<64 lowercase hex of the source file>"
```

Validation rules (`renderer_bridge/manifest.rs`, `pack.rs`):

- `pack` pins `game_build`, `game_file_sha256` and `game_text_sha256` to the verified retail build;
  they are compared with the canonical build pin passed by the loader (`SUPPORTED_GAME_FILE_SHA256`
  plus the build-verified canonical loaded `.text` digest `SUPPORTED_GAME_TEXT_SHA256`). The raw
  on-disk `.text` digest is retained for diagnostics only, never a pin. An unverified file or a
  disabled runtime never bootstraps
  packs.
- `overrides` has `1..=256` entries by default (`SIMODER_RENDERER_MAX_OVERRIDES_PER_PACK`, ceiling
  8192; the 256 KiB manifest budget remains the primary bound). Target keys `(stage, match,
  sha256, bytes)` and optional target ids must be unique.
- `target.sha256` is the SHA-256 of the selected full program stream (`baseline` or `input`);
  `target.bytes` is its exact byte length, 4-byte aligned and within `8..=32768`. Optional `role`
  is advisory (`1..=64` printable ASCII); optional `id` must be `<ps3|vs3>:<16 lowercase hex>:<bytes>`
  and is checked against the observed display id when present.
- `payload.kind` is only `hlsl`; `source` is a normalized relative POSIX path under `shaders/` ending
  in `.hlsl`; `entry` is an HLSL identifier (max 64 characters); `sha256` must match the source bytes.
- The pack tree may contain only `pack.toml` and regular files under `shaders/`. Symbolic links and
  Windows reparse points are rejected at the root and every entry. The payload path is also
  resolved through `simoder_mods::resolve_safe_relative_path`, so traversal, absolute paths,
  backslashes, colons, wildcards and trailing dot/space components are refused.
- File names are read through bounded reads and the manifest/payload SHA-256 values are verified
  before a pack is marked loaded.

### Limits

| Limit | Value |
| --- | --- |
| Pack id | `[a-z0-9][a-z0-9._-]{0,63}` (`MAX_PACK_ID_LEN = 64`) |
| Manifest | `MAX_MANIFEST_BYTES = 256 KiB` |
| Pack tree | `MAX_PACK_TOTAL_BYTES = 8 MiB` over `MAX_PACK_FILES = 2048` files |
| Pack directory entries / discovery warnings | `MAX_PACK_ENTRIES = 4096` entries in one tree; `MAX_DISCOVERY_WARNINGS = 256` |
| Loaded HLSL payload memory | Repeated sources share one `Arc<[u8]>`; unique payloads per pack stay within the 8 MiB tree limit and globally within `MAX_TOTAL_LOADED_PAYLOAD_BYTES = 64 MiB` (overflow rejects the pack) |
| HLSL source | `MAX_PAYLOAD_BYTES = 1 MiB` per override |
| Compiled program | `MAX_PROGRAM_BYTES = 32 KiB`; target/compiled length also 4-byte aligned, ≥ 8 bytes |
| Overrides per pack | `MAX_OVERRIDES_PER_PACK = 256` |
| Packs | `MAX_PACKS = 512` discovered pack records; over-limit packs are recorded as rejected, not silently ignored |
| Source path / entry / role | 256 bytes / 64 characters / 64 characters |
| Tracked shader handles | `MAX_HANDLES = 1024`; every tracked handle is kept until a new device is created. The ledger reserves one slot per program whose Clear would need a baseline handle (`entries + clear_needed <= 1024`); creation-time overrides are applied only when that reserve and the baseline budget fit. Retail handles beyond the limit (including the Clear reserve) are untracked (`handle-ledger-full`); overrides are never applied untracked |
| Retained baseline bytecode | `MAX_RETAINED_BASELINE_BYTES = 16 MiB` across tracked programs. A program whose baseline cannot be retained gets no creation-time override, and a live swap/Clear skips restoring it with a warning instead of blocking the swap |
| Live alias table | `MAX_SHADER_ALIASES = 1024` entries (static C table, no allocation/lock) |
| Hot-reload poll | `HOT_RELOAD_POLL_MS = 750`; `HOT_RELOAD_SETTLE_SCANS = 2` matching content scans |

Count limits are capability bounds and are configurable per process (values read once at first
use, invalid values fall back to the default, accepted values clamp to the safety ceiling shown):

| Count limit | Default | Environment override | Ceiling |
| --- | --- | --- | --- |
| `MAX_PACKS` | 512 | `SIMODER_RENDERER_MAX_PACKS` | 8192 |
| `MAX_OVERRIDES_PER_PACK` | 256 | `SIMODER_RENDERER_MAX_OVERRIDES_PER_PACK` | 8192 |
| `MAX_PACK_FILES` | 2048 | `SIMODER_RENDERER_MAX_PACK_FILES` | 131072 |
| `MAX_PACK_ENTRIES` | 4096 | `SIMODER_RENDERER_MAX_PACK_ENTRIES` | 262144 |
| `MAX_PROGRAMS` | 65536 | `SIMODER_RENDERER_MAX_PROGRAMS` | 1048576 |
| `MAX_CATALOGUE_PAGE` | 4096 | `SIMODER_RENDERER_MAX_CATALOGUE_PAGE` | 65536 |

Byte budgets (`MAX_MANIFEST_BYTES`, `MAX_PACK_TOTAL_BYTES`, `MAX_PAYLOAD_BYTES`,
`MAX_TOTAL_LOADED_PAYLOAD_BYTES`, `MAX_RETAINED_BASELINE_BYTES`) and `MAX_HANDLES`,
`MAX_SHADER_ALIASES`, `MAX_PROGRAM_BYTES` stay fixed safety bounds. Over-limit packs are recorded
as rejected records owned by their mod (reported through status/tools), not silently dropped.

The C adapter (`d3d9_frame.c`) and Rust share one owner for cross-language limits and the shadow
bank register table: `crates/simoder-d3d9/src/shared_limits.h`. C includes the header directly and
`build.rs` parses it into the Rust constants (`renderer_bridge::limits` owns the pack/catalogue
environment overrides; `MAX_HANDLES`/`MAX_SHADER_ALIASES`/shadow bounds come from that header).
The structural parity test is `renderer_bridge::tests::limits_parity`.

## Program identity and catalogue

The bridge matches program **content**, not names or creation order (`renderer_bridge/program.rs`):

- The authoritative key is `SHA-256` over the full SM3 program stream from the version token
  through `END` (inclusive), together with `stage` and exact byte length.
- `FNV-1a64` over the same bytes is display-only: `ps3:<16 lowercase hex>:<bytes>` or
  `vs3:<16 lowercase hex>:<bytes>`.
- Every observed creation records both the **input** stream (bytes passed by the game before
  built-in transforms) and the **baseline** stream (bytes after the built-in `device_proxy`
  transforms). A pack target with `match = "baseline"` (default) matches the baseline; `match =
  "input"` matches the input. Baseline is checked before input.
- Advisory `role` hints and `markers` are derived from embedded DBUG/CTAB identifiers and known
  program-body matchers (for example `copy-control-map`, `terrain-control-uv`, `ground-decal`,
  `shadow-frustum`, `sky`, `lighting`, `decal`, `road-mask`, `stamp`, `contour`, `terrain-ps`,
  `grass`). They are never used for matching.
- Recorded program names from the game's shader cache are not used as identifiers; prior live
  evidence shows those records carry values such as `SP_Graphics/...` or `-`.
- Non-SM3 programs are not intercepted: `measure_shader_dwords` in `device_proxy/native.rs` accepts
  only `vs_3_0`/`ps_3_0`; such programs neither enter the catalogue nor can be targeted.

The bounded run catalogue (`renderer_bridge/catalogue.rs`, max `MAX_PROGRAMS = 65_536`, no persistence)
keeps for each baseline identity: display id, stage, bytes, SHA-256, FNV, input identity, markers
(max 24, length 48), roles, creation count, first present ordinal, shadow flag and the last
override state (`active` or `failed`). It is the authoring source for pack target `sha256`/`stage`/
`bytes` values. `programs` returns at most 4096 entries per page (default 50); status counts are
complete. Only the first `MAX_PROGRAM_LOG_LINES = 64` new programs emit `BRIDGE program` lines.

## Creation-time override path

1. `device_proxy/native.rs::cb_create_vertex_shader` / `cb_create_pixel_shader` runs after
   `measure_shader_dwords`, shadow classification and the built-in `ChunkRendererRuntime`
   transform. It passes the input and baseline streams to `renderer_bridge::runtime::select_override`.
2. The bridge computes both identities, updates the catalogue and, when an active generation exists
   and the baseline is not a previously failed target, returns the matching compiled bytecode only
   if the handle can be tracked, aliased and later cleared: the ledger needs a free slot plus the
   reserved Clear headroom, and the baseline must already be retained or fit the 16 MiB retention
   budget. Otherwise the creation keeps retail, `overrideSkips` increments and `BRIDGE
   override-skipped` is logged (bounded); no untracked override handle is ever created.
3. The Rust callback returns a `#[repr(C)] ShaderSelection` (`baseline`, `override_bytes`, lengths,
   `is_shadow`, reserved) to `d3d9_frame.c`; the C and Rust sides pin the layout with compile-time
   `sizeof`/`size_of` assertions.
4. `d3d9_frame.c::proxy_create_vertex_shader` / `proxy_create_pixel_shader` try, in order: the
   **override**, the built-in **baseline**, and the original game **function**. A D3D9 rejection of
   the override therefore falls back to the built-in transform (or retail when baselines are equal),
   never silently dropping the built-in transform. Only final failure reaches `notify_dx_failure`.
5. After a successful creation the C proxy calls `on_shader_created(device, stage, handle, origin,
   `override_hr`, `is_shadow)`. `origin` is `function`, `baseline` or `override`; `override_hr` is
   negative when an override was attempted and rejected. The Rust ledger records the handle, stage,
   program id, origin, shadow flag and override HRESULT; a reused COM address is detached from
   every other tracked program first (see **Present-boundary swap, ledger and Reset**).

**Nested `Create*Shader` guard (A137-S02).** The C top-level proxy holds the thread-local
`simoder_in_proxy_call` guard across the selection callback, every overwrite/baseline/function
`original(Create*Shader)` attempt and the `notify_shader_created` callback; a re-entrant nested
`Create*Shader` arriving while the guard is non-zero is forwarded directly to the saved original
without selection, shadow/alias bookkeeping or Rust notification. Therefore the single-slot Rust
`LAST_SHADER_PROGRAM` TLS cannot be overwritten between the selection decision and
`cb_shader_created`, and a nested create cannot consume or misattribute the outer handle's program
identity. Failure reporting (`notify_dx_failure`) runs after the guard is released so top-level
create failures remain visible.

Failure handling:

- A rejected override marks the baseline identity as failed and emits `BRIDGE create-fallback`; the
  same target is skipped on later creations until `select`/`reload`/`refresh`/a successful swap or
  hot reload clears failed targets.
- `on_device_created` clears the handle ledger (handles belong to the device that created them).
  `on_reset_before` keeps the ledger, the C alias table and bridge-owned handles: a D3D9 `Reset`
  resets device state and `D3DPOOL_DEFAULT` resources but preserves shader objects, and live
  evidence shows the game does not call `Create*Shader` again after its startup Reset. The active
  generation is kept, so new creations receive creation-time overrides and tracked handles stay
  aliasable across Reset. Game-owned handles are never released by the bridge. See **Live
  hot-swap, Reset and hot reload** below.
- A baseline/override scratch buffer stays valid until the C proxy's top-level original
  `Create*Shader` call returns; the guard documented above prevents nested proxy re-entry from
  overwriting it or notifying Rust.
- `on_shader_created` is called only for SM3 programs that produced a non-null COM handle. When the
  bridge is disabled or not bootstrapped, the callbacks return no override and the game path is
  unchanged; the ledger and catalogue are not populated.

## Live hot-swap, Reset and hot reload (Phase C)

`select`, `reload`, `refresh` and automatic hot reload compile/load off the core lock and stage a
pending generation (`pendingAction`, `pendingPack`, `pendingGeneration`, `pendingHot`), which
becomes active only at the next `Present` boundary. Authorization revocation is fail-closed and
immediate for new creations: reconciliation drops `activePack` as soon as it sees an unauthorized
owner and keeps a Clear pending (retried at Present if its swap fails).

### C proxy alias path

- The D3D9 proxy hooks `SetPixelShader` (vtable slot 107, `D3d9HookSlot::SetPixelShader` = 19,
  `D3D9_HOOK_SLOT_COUNT = 20`) in addition to `SetVertexShader`; `Create*Shader` interception and
  the 19-entry callback table are unchanged (no new callback was needed).
- A static C alias table (`MAX_SHADER_ALIASES = 1024`, `simoder_shader_alias`) maps historical
  created handles to the current handle for the same program. There is no allocation or lock on
  the hot path: an empty table is one count check, and a fixed 4096-slot open-addressed index keyed
  by `(stage, from)` resolves each hop in O(1) expected time. The index rebuilds lazily after a
  table mutation and keeps first-wins ordering for duplicate keys, so chained/cyclic translation,
  stage separation, the eight-hop bound, fail-closed batch replacement and address-reuse cleanup
  keep their previous semantics.
- `proxy_set_vertex_shader` and `proxy_set_pixel_shader` translate alias sources to their current
  target before calling the saved original. `ApplyStateBlock` re-translates the bound shaders after
  a successful apply when aliases exist; `Present` translates them after the pending-swap callback.
  `Get*Shader` keeps returning the raw D3D handle, and `Set*ShaderConstantF` uses the current
  translated shadow handle. Non-proxy/internal calls (`simoder_in_proxy_call != 0`) bypass
  translation.
- Public C helpers used by the Rust swap executor on the render thread:
  `simoder_d3d9_proxy_create_shader` (calls the saved original, records shadow VS, clears stale
  aliases), `simoder_d3d9_proxy_replace_shader_aliases` (validates and commits the whole table
  atomically), `simoder_d3d9_proxy_release_shader` (forgets aliases, removes shadow entry and
  releases one handle), plus single-alias/clear exports. All return explicit failure; aliases are
  never silently dropped.
- Shadow-frustum VS tracking is maintained across swaps: helper-created shadow handles are
  recorded, the alias batch promotes old shadow handles to the new target, and the fixed 8-entry
  shadow ledger evicts entries that are neither current nor the new handle. After translation the
  shadow identity is re-asserted against the translated bound handle. When more than 8 historical
  shadow handles are live without promotion, classification of the oldest may be lost; current and
  promoted handles are retained.

### Present-boundary swap, ledger and Reset

- `on_present_before` uses a lock-free fast path (one relaxed atomic ordinal increment) when no
  pending generation exists. When pending, the core lock is taken to plan and commit the swap; the
  long work (pack I/O, HLSL compile, cache I/O, live authorization resolution) always happens
  outside the lock, including `validate` and the automatic hot-reload path (which resolves live
  roots/manifests before `prepare_reload_with_roots` and again before committing).
- The plan derives, from the ledger and the pending target generation: override handles to create
  (or reuse when the current bytecode SHA-256 already equals the target), baseline handles to create
  when clearing or when a target compiled to baseline bytes, and the full alias batch mapping every
  historical handle of every tracked program to its current handle. The ledger reserves one free
  slot for every program whose Clear would need a baseline handle, so a Clear fits by construction;
  a program whose baseline bytes were not retained is skipped with a `BRIDGE swap-skip` warning
  rather than blocking the swap. The plan rejects when the 1024-handle/Clear-reserve limit would be
  exceeded or the alias batch exceeds `MAX_SHADER_ALIASES`, or when the ledger contains no current
  handle for a tracked program.
- Execution creates handles through the C helpers, commits the alias batch, records each
  bridge-owned handle with origin/bytecode SHA-256, and only then publishes the new active
  generation and clears failed targets. Any creation or alias failure releases handles created by
  this attempt and leaves the previous generation, ledger and alias table untouched;
  `BRIDGE swap-rejected` is logged and recorded in the error ring. A failed **Clear** fails closed:
  `activePack` is already dropped (revocation) or is dropped on the failure, and the Clear remains
  pending so the next Present retries it (`BRIDGE clear-retry`); new creations get retail in the
  meantime. A failed activation when no previous active generation exists likewise falls back to a
  retried Clear; a failed reload/switch with a previous active generation keeps that generation.
- The ledger retains every handle created by the game or bridge for a tracked program until a new
  device is created (`MAX_HANDLES = 1024`), with origin (`function`/`baseline`/`override`), shadow
  flag, bridge-owned flag and baseline bytecode (up to `MAX_RETAINED_BASELINE_BYTES = 16 MiB`).
  Historical handles are never released while the game might still hold them; aliases keep
  referencing them across `Reset` until a new device is created.
  Creation-time overrides require a ledger slot plus Clear headroom and a retained/fitting baseline;
  otherwise the creation stays retail (`overrideSkips`, bounded `BRIDGE override-skipped` log).
  Reusing a COM address for a new creation detaches it in both layers: C `note_created_shader`
  forgets stale aliases/shadow classification, Rust `HandleLedger::record` removes the address from
  every other tracked program (promoting the previous handle, or dropping the program and releasing
  its retained baseline bytes), and `build_alias_entries` projects the same detachment before
  building the replacement alias table so a cross-program alias cannot be reintroduced.
- `on_reset_before` leaves the active generation, pending generation, ledger and C alias table
  intact and releases no shader handle. D3D9 `Reset` preserves shader objects (only device state and
  `D3DPOOL_DEFAULT` resources are reset); live evidence on the startup Reset shows 533 tracked
  handles and zero `Create*Shader` calls afterwards, so clearing on Reset left the first
  Present-boundary swap with `handles=0 aliases=0`. The C side resets only the conservative
  shadow-VS ledger on Reset. `on_device_created` clears the ledger (a new device invalidates its
  handles) and the C side clears shadow/alias state; a handle address reused by a later creation is
  detached in both layers. The retained active generation survives both paths.
- Status adds `pendingAction`, `pendingPack`, `pendingGeneration`, `pendingHot`, counters `swaps`,
  `hotReloads` and `overrideSkips`, and `handleDetails` (`count`, `trackedPrograms`,
  `retainedBaselineBytes`, and up to 64 handle records without raw pointers; `bridgeOwned` is a
  per-handle field, not a top-level `handleDetails` field). `reloads`/`refreshes` count completed
  swaps (and a completed refresh with no active pack), not rejected pending generations;
  `presentOrdinal` follows the lock-free Present fast path, and `firstPresent` uses the same
  ordinal. An override is reported `active` only while the tracked current handle actually is an
  override with the target's compiled bytecode SHA-256.

### Automatic hot reload

- A dedicated `simoder-shader-hot-reload` thread starts after bootstrap (independent of `dev_mode`
  and EAWebKit). Every `HOT_RELOAD_POLL_MS = 750` ms it first evaluates live mod authorization
  (`authorization_tick`, which reconciles even when the live roots are unchanged) and then
  fingerprints the active pack root: SHA-256 over the sorted regular-file paths and contents.
  The walker rejects the root and every entry through `simoder_formats::reject_reparse_or_symlink`,
  bounds entries (`MAX_PACK_ENTRIES`) and files/bytes (`MAX_PACK_FILES`/`MAX_PACK_TOTAL_BYTES`), and
  reads each file through the shared `pack::read_bounded_bytes` helper (no unbounded `fs::read`).
- Two consecutive matching content scans (`HOT_RELOAD_SETTLE_SCANS = 2`) are required; a changed
  value resets the candidate. The tracker advances its baseline only when the watcher acknowledges
  an action (staged, or attempted and rejected as invalid); an edit settled while a pending swap
  exists is not acknowledged and is retried on later polls instead of being forgotten. A stable
  change compiles off-lock and stages a hot pending generation; the next Present swaps it. A
  compile/load error leaves the previous generation active and records `hot-reload-rejected`. If
  the active pack root disappears for two scans, a hot Clear is staged.
- Manual `select`/`reload`/`refresh` take precedence. The hot-reload and automatic authorization
  refresh commits are conditional under the lock: they are discarded/deferred when any pending
  generation appeared (manual or automatic) or when the active generation token (id, owner, root,
  generation) changed while compiling; automatic refresh also re-resolves/reconciles live roots
  before committing. A deferred authorization refresh leaves `mod_roots` unadvanced so the next
  watcher tick retries after the manual pending action applies. Known edges: a source edit made
  before the first baseline scan is treated as baseline (no reload until a later change); a manual
  reload of unchanged content can be followed by one no-op hot reload (generation increments, no
  handle churn); if the active pack changed identity before the watcher's first scan, the current
  on-disk content becomes the new baseline; hot reload only polls the active pack root and does not
  remount surface resources or re-run mount-lane transforms.

## HLSL compilation and cache

Compilation uses the game's loaded `d3dx9_43.dll` export `D3DXCompileShader` in-process on a
non-render thread (`renderer_bridge/hlsl.rs`; x86 Windows production build; host x64 uses the
fail-closed `UnavailableCompiler`, while host tests inject a deterministic fake compiler):

- The real call resolves `GetModuleHandleA("d3dx9_43.dll")` + `GetProcAddress("D3DXCompileShader")`,
  uses the documented ten-argument `__stdcall` frame, passes no defines, include handler or constant
  table, sets `Flags = 0`, derives the profile from the target stage (`ps_3_0`/`vs_3_0`), and
  validates the entry as an identifier (`[A-Za-z_][A-Za-z0-9_]*`). HLSL `#include`/`#define`
  injection is not supported in v1.
- `ppShader` and `ppErrorMsgs` are read as `ID3DXBuffer` through their COM vtable and released;
  compiler error text is sanitized to a single bounded line (at most 1024 characters plus a
  trailing ellipsis) before logging or returning.
- Compiled output is validated before use (`renderer_bridge/program.rs::validate_program_bytes`):
  4-byte alignment, length 8..=32768, matching stage version token (`ps_3_0`/`vs_3_0`), and the
  shared SM3 legality checker (`ps30_legality_error`/`vs30_legality_error` — framing, `END` last,
  declaration ordering and one constant register per instruction). The real `Create*Shader` call is
  the final authority at override creation.
- Compilation errors reject the `select`/`reload`/`refresh`/`validate` operation; the previous
  active generation stays selected and no invalid bytecode is published.

### Cache

Cache location: `<data_root>/cache/shader-packs/<pack-id>/<fingerprint>/` containing `program.bin`
(raw SM3 token stream) and `entry.json` (`schema = "simoder.shader-cache"`, `version = 1`, `stage`,
`entry`, `source_sha256`, `bytecode_sha256`, `bytes`) (`renderer_bridge/cache.rs`).

- `fingerprint` is the SHA-256 of: cache format marker, pack id, payload source SHA-256, D3DX profile,
  entry, `flags=0`, compiler identity and cache version.
- A cache hit is accepted only after the descriptor matches the requested stage/entry/source digest
  and size, the bytecode SHA-256 matches, and the program passes stage/version/SM3 validation. Any
  mismatch or corruption is a cache miss and the authoritative pack source is recompiled.
- Writes use a same-directory staging directory and rename; every existing cache path component
  from `<data_root>/cache` through `<data_root>/cache/shader-packs`, pack and entry directories to
  the files rejects symbolic links/reparse points before read, write, replace or delete. A cache
  read/write failure is logged as a warning and compilation proceeds from source rather than
  publishing invalid data or failing a valid pack.
- `reload` re-reads the active pack from disk and reuses the cache by content fingerprint. `refresh`
  rediscovers packs, removes/invalidates the active pack's cache namespace, and recompiles from
  source. `validate` re-reads and compiles (using the cache) without activating a pack.
- Cache integrity relies on SHA-256 descriptor/bytecode verification and D3D legality; like the
  TypeScript cache it is disposable, but it does not use a per-session keyed MAC in this phase.
  Only compiled output is cached; packs never distribute compiled bytecode.

## Active selection, reload and refresh

Selection is in memory only; no configuration key or persisted active-pack file exists. With no
selected pack the bridge is retail (`bootstrapped` may be true while `activePack` is null).

| Operation | Behaviour |
| --- | --- |
| `select(packId)` | Compiles/caches the already-loaded in-memory pack source (it does **not** re-read disk; use `reload`/`refresh` after editing a pack) and stages a new pending generation for the next Present. `select(null)` stages a pending Clear. Mod-owned packs are owner-bound in the bridge API; host tools act as host/admin. |
| `reload` | Re-reads the active pack root from disk, rebuilds using the cache and stages it; an invalid edit or unauthorized owner leaves the previous generation active. |
| `refresh` | Re-resolves live mod authorization, rediscovers packs from standalone plus authorized mod roots, invalidates the active pack's cache and recompiles it; an invalid active pack or compile error leaves the previous generation active. If the active pack disappeared, a pending Clear is staged. Manual refresh commits roots/packs and replaces pending state; the automatic watcher refresh defers to a manual pending generation and checks the active token. The active selection stays bound to its owner/root (a same-id pack from another root does not silently replace it). |
| `validate` | Re-reads and compiles one discovered pack without activating it; returns compiled target summaries or a concrete failure. Annotated mutating (idempotent, non-destructive) because it writes the shader cache and records failures in the error ring. |

Compilation, pack I/O, cache I/O, live authorization resolution and validation/build work run
outside the core lock; only job preparation and the short commit take the lock, so a slow HLSL
compile never blocks shader creation or frames on the render thread. The calling lane waits for
its own compile: a `select`/`reload`/`refresh` call on the game/UI lane, including the authorization
reconciliation before mod enable/disable, compiles there. With no active pack that reconciliation
is discovery-only; a live-root change while another pack is active may recompile that pack on the
calling lane (deferred optimization; see the audit). A generation is immutable (`Arc<Generation>`), and
a new generation increments the monotonic generation number when committed as pending. The
previously active generation remains visible in `activePack` until the Present swap succeeds, or
until authorization revocation drops it immediately (see below).

Selection/reload/refresh/validation/inspection re-evaluate live mod authorization for mod-owned
packs: owner-disabled or capability-removed packs are dropped from the discovered list and cannot be
selected; an active pack whose owner lost authorization is dropped immediately and a Clear is staged
or retried. The bridge runtime is split into
`runtime/{mod,authorization,core,transition,plan,projection,global}.rs` (paths/live roots,
state/observation/lifecycle, Present transition/commit/reconciliation, off-lock
compile/execute/validate, host JSON projections, singleton and entry points). Override status in
`status`/`programs` is derived at projection time from the current active generation, the
failed-target set and the actual current override handle/bytecode digest, so clear/switch/reload/
refresh and skipped/limited targets never report stale `active` or `failed` overrides.

## Host-built `api.renderer` and host-private `renderer`

**Current provider and ownership (Alpha 0.4, ADR-0012, revised 2026-12-24).** The Simoder host
builds the `api.renderer` table in `base_bridge::renderer_bindings` and passes it in the per-mod
`api` table to each Base-hosted Luau mod's `onEnable(api)`, alongside `api.hooks`/`api.engine`,
`api.settings`, `api.props` and `api.symbols`. Standalone Luau and JavaScript/TypeScript VMs
receive the same frozen table as global `api.renderer` (and `simoder.renderer`) from
`simoder-scripting::vm::api_extensions`; native modules receive `SdRendererApiV1` from
`native_renderer.rs`. Calls in every runtime are owner-bound and gated by the live manifest
`renderer.shader` capability; standalone/native host requests share `script_host_api::renderer_request`
and the `renderer_bridge::runtime` owner-bound operations. The renderer bridge capability itself is
release-enabled in every build. Simoder-Base owns UI presentation/composition and Base-only
policy/aliases; it does not build a second `api.renderer` facade.

Base-hosted Luau mods receive a frozen `api.renderer` table (version `1`) built by
`base_bridge::renderer_bindings` alongside `api.hooks`/`api.engine`. The Base VM itself can use the
host-private `__simoder_base.renderer` table, which is admin-scoped (no mod owner, no capability
gate). A Base host path that does not build the mod API table has no `api.renderer`; the example mod
checks for its absence and stays at retail.

### Capability and owner binding

- Every mod call checks the mod's **live admitted manifest** for the closed `renderer.shader`
  capability (`ModManager::mod_has_capability`) and that its Base generation is still admitted
  (`EngineEventLuauRegistry`). Missing capability, a replaced/disabled generation, or a legacy
  manifest returns `nil, reason` without touching bridge state. `status`, `packs`, `programs`,
  `inspect`, `errors`, `select`, `reload` and `refresh` are all gated consistently.
- Mutations are owner-bound in the bridge runtime (`select_pack(Some(mod_id), ...)`,
  `reload_active(Some(mod_id))`, `refresh_packs(Some(mod_id))`):
  - `select(packId)` may activate only a pack owned by the calling mod; standalone and other-mod
    packs are denied. A mod may activate its own pack even when another pack is currently active
    (enabling a mod with `renderer.shader` is its consent to apply its own pack).
  - `select(nil)` stages a Clear only when the active pack belongs to the calling mod or no pack is
    active; a foreign active pack is denied.
  - `reload()` and `refresh()` are allowed only when the active pack belongs to the calling mod
    (or, for `refresh`, when no pack is active). They never replace, clear or silently switch a
    foreign active pack.
  - `inspect(id)` exposes only the calling mod's own pack; `status`, `packs`, `programs` and
    `errors` are read-only global projections (another mod's active pack/owner is visible but
    cannot be mutated).
  - The host-private `__simoder_base.renderer` table has no owner and may inspect/select/reload/
    refresh any pack; Base services/UI may use it as host admin.
- Enablement and capability are also re-evaluated by the bridge watcher; disabling a mod or
  removing `renderer.shader` revokes its packs, drops the active pack immediately and stages/retries
  a Clear independently of Base. `api.renderer` calls do not bypass that gate.

### Methods and result convention

All fallible methods return either `(table, nil)` on success or `(nil, reason)` on failure (the
`__simoder_base` host convention); `pcall`-based callers see `ok, value, reason`. Returned values
are fresh JSON-to-Lua tables (JSON `null` fields are absent/nil). The API table and `version` are
frozen.

| Method | Arguments | Result | Notes |
| --- | --- | --- | --- |
| `status()` | none | status table | Same fields as the host `simoder.renderer.status` tool, including `pending*`, `handleDetails` and `lastError`. |
| `packs()` | none | `{ packs = [...] }` | Discovered packs (loaded/rejected), no filesystem paths. |
| `programs(filter?)` | optional `{ offset?, limit? }` | `{ total, offset, limit, programs, activePack }` | `offset` non-negative integer (default 0); `limit` 1..=4096 (default 50); invalid values return `nil, reason`. |
| `inspect(id)` | pack id string | pack report | Owner-scoped, read-only, no compile: loaded packs include manifest/name/version/hash/targets; rejected packs return `status = "rejected"` and a sanitized `reason`; unknown/foreign/unauthorized packs return `nil, reason`. |
| `errors()` | none | `{ errors = [...] }` | Bounded recent bridge error ring. |
| `select(packId?)` | own pack id or `nil`/absent | status table | Stages a pending select/Clear for the next Present; `pendingPack`/`pendingAction` describe the staged state. Denied with `nil, reason` for foreign/unknown/unauthorized packs or a foreign active pack on clear. |
| `reload()` | none | status table | Re-reads/recompiles the mod's own active pack and stages a pending reload; foreign active pack, no active pack, missing capability or compile error return `nil, reason` and leave the previous generation active. |
| `refresh()` | none | status table | Rediscovers packs from live authorized roots; with no active pack it only refreshes discovery; with the mod's own active pack it invalidates/recompiles and stages it. A foreign active pack is denied, so refresh cannot silently replace another mod's selection. |

### Threading, staging and limits

- Base calls are synchronous on the Base VM lane (never the render thread). Pack I/O, cache I/O,
  HLSL compilation, live authorization and validation run outside the bridge core lock, but the
  calling Base lane waits for them; `refresh` on an active pack recompiles from source (cache
  invalidated), so a call can take as long as real HLSL compilation.
- `select`/`reload`/`refresh` stage a pending generation; `activePack`/`generation` change only at
  the next Present boundary (authorization revocation drops `activePack` immediately as a
  fail-closed exception). The returned status is the current status with `pending*` populated.
  The example mod's warning that `select` succeeded while status still reports the old active pack
  reflects this staging and is expected on the first frame.
- There are no renderer events/subscriptions, no Base UI panel, no per-pack consent prompt, and no
  Base-level hot reload of mod scripts; `refresh` is the explicit re-discovery call. A Base reload
  of the mod generation recreates the frozen API table and the old generation is rejected as stale.
- `inspect` is read-only; validation with compile/cache writes remains the host
  `simoder.renderer.validate` tool (annotated mutating, idempotent, non-destructive).

### Example mod and installation

The external `Simoder-Mod-Examples/examples/FilmicGradeShader` mod (`metadata.id = "simoder.filmic-grade"`,
`requiredCapabilities = ["renderer.shader"]`, pack
`shader-packs/filmic-grade/`) selects `filmic-grade` from `onEnable(api)` and clears with
`api.renderer.select(nil)` from `onDisable`. Installation is a normal authoring mod copy:

1. Copy the mod directory under `<mods_root>/` (for example `<mods_root>/FilmicGradeShader/`); the
   directory name is arbitrary, while `mod.toml`'s `metadata.id` (`simoder.filmic-grade`) is the
   mod identity. The pack directory name must still equal `pack.id` (`filmic-grade`).
2. Enable `simoder.filmic-grade` (Mods UI or `simoder.set_mod_enabled`); the manifest must still
   declare `renderer.shader`. On the next authorization tick/bootstrap the host discovers
   `<mod_dir>/shader-packs/filmic-grade/` as a mod-owned pack.
3. On enable Base calls `onEnable`; `api.renderer.select("filmic-grade")` stages the pack and the
   next Present swaps existing handles. Disabling runs `onDisable` (which clears the mod's own
   selection) and the live authorization gate revokes the pack/active override.

Pack payload SHA-256 values were checked against the manifest files at authoring time. The mod
README in `Simoder-Mod-Examples` documents `api.renderer` as required, Phase C live hot-swap as
verified, and the `onEnable` refresh-and-retry fallback. Live enable/disable while the city is
loaded (authorization refresh before `onEnable`, two active overrides, before/after pixels, clear
on disable) was verified on 18.12.2026; the evidence is kept in
ignored investigation evidence (ignored working data, not committed). Broader
acceptance across third-party packs, failed-pack fallback and hot reload still requires a runtime
acceptance run.

## Logging (`simoder.renderer`)

All bridge diagnostics use source type `LOADER`, source name `simoder.renderer`, and the existing
logging pipeline (`simoder/logs/sc13modloader.log` plus the optional console sink). See
  [logging.md](../logging.md) for the line list and bounds. Lines start with `BRIDGE` and cover
init/disabled, pack rejections, first-seen programs, override match/skip, target misses, create
fallback, selection/reload/refresh, pending/swap/swap-rejected/clear-retry/swap-skip, hot-reload
outcomes/deferral, authorization changes, Reset/rollback, cache/compile failures and tool
registration failure. Per-program lines are capped at 64, target-miss/override-skip lines at 16,
discovery warnings at 32, and the recent error ring at 32 entries (each at most 512 characters).

## Host MCP tools (`HostToolRegistry`)

At loader bootstrap (before native-mod scanning) the host registers eight tools in the decoupled
`HostToolRegistry` under owner `simoder.renderer`, generation 1 (`renderer_bridge/tools.rs`). They are
exposed through the existing external mod-tool bridge (`list_mod_tools`/`invoke_mod_tool`, available
in the release semantic host API); no DevTools-MCP repository change is required.

| Tool | Arguments | Annotations | Behaviour |
| --- | --- | --- | --- |
| `simoder.renderer.status` | none | read-only | Active pack/owner/generation, counters, pack/program/handle counts, last error. |
| `simoder.renderer.packs` | none | read-only | Discovered packs with loaded/rejected status and ownership (no paths). |
| `simoder.renderer.programs` | `offset` ≥0, `limit` 1..=4096 (default 50) | read-only | Bounded catalogue page (`total`, `offset`, `limit`, `programs`, `activePack`). |
| `simoder.renderer.errors` | none | read-only | Bounded recent error ring. |
| `simoder.renderer.validate` | `packId` string | mutating, idempotent, non-destructive | Re-reads/compiles one pack without activating it; writes cache/error ring. |
| `simoder.renderer.select` | `packId` string or null/absent | mutating, non-destructive | Compiles and activates a pack (or clears to retail); previous selection stays on failure. |
| `simoder.renderer.reload` | none | mutating, idempotent, non-destructive | Re-reads and recompiles the active pack. |
| `simoder.renderer.refresh` | none | mutating, non-destructive | Rediscovers packs and recompiles the active pack with cache invalidation. |

Every tool requires only the always-granted `session.read` grant; none requires `session.mutate`, and
there is no per-tool consent prompt beyond MCP installation/session consent. Host tools pass no mod
  owner, so they can select any discovered pack; the mod-facing `api.renderer` path uses the
owner-bound runtime entry points (`select_pack(Some(mod_id), ...)`), and Base itself may use the
admin host-private `__simoder_base.renderer` table.

The `status` result contains: `schema`, `bootstrapped`, `activePack`, `activeOwner`, `generation`,
`manifestSha256`, `overridesCompiled`, counters (`creations`, `overrides`, `targetMisses`,
`createFallbacks`, `reloads`, `refreshes`, `swaps`, `hotReloads`, `overrideSkips`), `packs` (`total`, `loaded`,
`rejected`), `programs` (`total`, `activeOverrides`, `failedOverrides`, `failedTargets`), `handles`,
`handleDetails` (`count`, `trackedPrograms`, `retainedBaselineBytes`, and up to 64 records with
per-handle `bridgeOwned` and no raw COM pointer values), `pendingAction`, `pendingPack`,
`pendingGeneration`, `pendingHot`, `presentOrdinal` and `lastError`. `packs`/`programs` omit
filesystem paths: rejected
reasons are sanitized relative to the pack root (`<path>`), and error-ring entries do not carry
absolute host paths. Raw COM pointers are never exposed. Because the host registers tools under
owner `simoder.renderer`, that mod ID is reserved and rejected by mod manifest validation.

## Verification status

- `cargo test -p simoder-d3d9 --lib --offline` (**583 passed / 2 ignored**) covers the pure host
  paths (manifest/pack/path/digest/limits, shared payloads, cache hit/tamper/refresh/
  intermediate-component checks, baseline/input matching, failed-target retry, reload/refresh
  fail-closed behaviour, live mod authorization revocation/enable, off-lock validation jobs,
  derived catalogue override status, sanitized rejection reasons, ledger/catalogue bounds,
  pending/Present swap/rollback/reset and tool registration) plus host-built `api.renderer`/host
  `renderer` Lua tests with a fake compiler and seeded cache. The A137-C recovery regressions cover
  off-lock hot-reload live-root resolution, immediate revocation/clear retry after injected
  create/alias/plan failures, reconcile with unchanged roots, ledger-full and baseline-exhausted
  behaviour, game- and bridge-created COM address reuse, production fast-path `presentOrdinal`/
  `firstPresent`, deferred automatic commits, watcher edit retention, fork/root reparse rejection
  and lock-free counter semantics. The live-PoC build-pin regression
  (`verified_retail_bootstrap_pins_loaded_text_not_raw_disk_digest`,
  `disabled_or_unverified_build_is_not_admitted`) proves a verified retail assessment carrying the
  packed raw on-disk `.text` digest still admits the bridge with the loaded `.text` pin and accepts
  the canonical PoC pack, while unverified or disabled builds are not admitted.
  `cargo test -p simoder-mods --test renderer_shader_capability --offline` covers the
  `renderer.shader` manifest capability,
  reserved owner rejection and live ModManager capability lookup (including revocation on
  refresh).
- `cargo check -p simoder-d3d9 --target i686-pc-windows-msvc --offline` compiles the real D3DX9
  module and the updated C proxy; the C callback table and `ShaderSelection` layout are pinned by
  compile-time assertions. The nested-`Create*Shader` guard fix (A137-S02) is code-reviewed and
  compile-checked on i686; there is still no C execution harness for the proxy (A137-S10).
- The real `d3dx9_43!D3DXCompileShader` call, live MCP tool discovery, in-game creation-time
  override/fallback, live alias translation/swap, reload/refresh, Clear/reselect and the Filmic
  Grade mod's host-built `api.renderer.select` path are live-verified on the 10.3.6.0 retail build
  (region 52/96; artifact `6C7CCACC…`, 17.12.2026): the startup Reset retains 63 tracked handles,
  the swap creates 2 override handles and 2 aliases, both target programs (1480 B `filmicMapPS`,
  952 B `hejlToneMapPS`) report `override.status=active`, and Clear/reselect plus reload/refresh
  keep `activeOverrides=2`; A/B captures show the warm grade. There is still no C execution
  harness for the proxy (A137-S10); the shadow-VS C list is conservatively cleared on Reset
  and reconstructed lazily (A137-S21, deferred follow-up). Host tests exercise the bridge logic
  with a fake compiler and fake COM operations, not D3DX9; `refresh` on an active pack cannot
  complete on a host without D3DX and is covered only for discovery/denial paths there.

## Not yet implemented

The following are deliberately outside Phase A+B+C+D and are **not** provided by the current code:

- **Renderer events/subscriptions, Base UI/panel integration, per-pack consent prompts and Base-side
  hot reload of mod scripts.** `api.renderer` exposes request/response methods only; there is no
  renderer event stream, no Mods UI capability/consent surface, no pack installer and no `validate`
  method in Base (validation remains the host tool). A Base mod reload creates a new frozen table
  and rejects the old generation as stale.
- **Declarative bytecode/constant patches and texture overrides.** Pack v1 accepts only `hlsl`;
  there is no `patch` or PNG/texture payload kind, no texture upload/override path and no VRAM
  budgeting beyond the pack/program byte limits.
- **Precompiled bytecode in packs.** Deliberately not accepted: HLSL source is the working mod and
  compiled output lives only in the disposable cache; native `.dll` mods remain the only compiled
  mods.
- **Mods UI integration for packs.** There is no capability display/consent UI, no pack installation
  helper, and no automatic copy of a mod's `shader-packs/` outside the mod directory; enabled mod
  directories are read in place. Standalone packs are read from the host data root.
- **DevTools CLI / offline compiler / live inspector**, A/B tooling, and the graphics PoC mod. These
  belong to `Simoder-DevTools` / the PoC repository and follow the host module.
- **Mount-lane refresh/remount and non-SM3 coverage.** `refresh` rebuilds bridge generations and
  invalidates the shader cache only; it does not remount compiled surface resources or re-run
  mount-lane transforms. SM2/other shader models are not intercepted. Role/name hints are advisory
  and there is no precomputed offline role catalogue shipped with the DLL.
- **Automatic discovery of newly added packs outside the watcher tick; hot-reload rename handling.**
  The watcher polls the active pack root and live mod authorization every 750 ms; adding a pack to
  a standalone root is picked up by `refresh` (or by a refresh triggered by an authorization change
  tick), not by hot reload. `SetPixelShader`/`SetVertexShader` alias lookup is a bounded linear scan; a very
  large historical handle set increases per-Set cost. Per-creation SHA-256/FNV hashing remains
  unmeasured against real city-load traces.
- **Live acceptance evidence.** Real D3DX9 compilation in-game, live MCP tool listing/invocation,
  visible pack effect, failed-pack fallback and hot-reload behaviour still require the runtime
  acceptance run. The Filmic path (enable/disable while the city is loaded, two active overrides
  and a measured before/after pixel shift) was verified on 18.12.2026; evidence is in
  ignored investigation evidence (ignored working data).
