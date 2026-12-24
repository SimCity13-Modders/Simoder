# Base runtime host

Status: current live design. The runtime host for `Simoder-Base` is `BaseRuntimeHost` in
`crates/simoder-d3d9/src/base_bridge/mod.rs`. It is an embedded sandboxed `mlua` Luau runtime
that boots the separately installed Base package (`mods/simoder.base`) and runs sandboxed
Luau mods against it. Earlier notes describing a private pin-inventory source host are
historical and superseded; they are not part of the implemented host.

## Boot and identity

- `BaseRuntimeHost::start_from_base_dir` reads the non-symlink `.luau` script tree under
  `base_dir/scripts` (`init.luau`, `services/ui-manager.luau`, `services/mods-ui.luau` and the
  rest of the package) and boots `Simoder-Base` in the embedded VM;
  `start_from_script_map` boots the same host from an explicit canonical script map for tests.
- The Base package is loaded through the runtime's base mod definition and its reserved
  `simoder.base` identity. The reserved Base identity cannot be claimed by an ordinary mod;
  the Base VM and ordinary mod VMs are separate sandboxed Luau environments and do not share
  mutable globals or native pointers.
- Each VM generation receives native capabilities through immutable closure groups. The Base
  VM can use the host-private `__simoder_base.{ui, mods, keybinds, renderer}` admin tables;
  ordinary mods do not receive the private Base tables or the loader identity.

## Per-mod host API

For every admitted Base-hosted Luau mod generation, `BaseRuntimeHost::build_mod_api_table` builds
and attaches a frozen per-mod `api` table and passes it to the mod's `onEnable(api)` callback. Per
[ADR-0012](decisions/0012-host-built-mod-api-surface.md), `api.*` is the host-built per-mod surface
for Base-hosted Luau in every build: host-built `api.renderer`, `api.settings`, `api.props`,
`api.symbols`, `api.engine`, `api.hooks`, `api.time`, `api.keybinds`, `api.uiActions` and the
per-mod `api.assets` facade, plus the `api.ui`, `api.interfaces`, `api.windows`, `api.devTools` and
`api.i18n` per-mod facades served by `Simoder-Base` services (`ui-manager`, `mod-interfaces`,
`window-manager`, `dev-tools`, `i18n`) and attached by the host. Calls are bound to the mod's
verified identity and current generation; a replaced or disabled generation is rejected as stale.
Standalone Luau/JS/TS VMs do not receive the full `api` table; they use the `simoder.*` namespace
(`simoder.settings`, `simoder.symbols`, `simoder.props`, `simoder.events`, `simoder.interfaces`,
`simoder.time`; JS/TS also expose `simoder.delayedCalls` and `simoder.engine`). For all-runtime
parity (Product Owner decision of 2026-12-24, re-audit R-05), standalone VMs also receive a frozen
global `api` object with `api.renderer` and `api.uiActions`, and the same tables as
`simoder.renderer`/`simoder.uiActions`; native modules receive the equivalents through
`SdRendererApiV1`/`SdUiActionsApiV1` (`Native/host_ext.h`). The remaining `api.*` tables are
Base-hosted only. Base owns UI presentation/composition and Base-only policy; it does not
re-implement the host-built tables.

`api.props` and the Base UI share the runtime's authoritative `GlobalPropHost`; `api.hooks`
uses the shared hook registry; `api.engine` carries the engine-event subscriptions owned by this
Base VM generation. The host also runs the `Mods` UI transport (`ui-manager`/`mods-ui`), keybind
dispatch, app-window requests and the region-declaration/load path through the Base backend.

### Generic UI action requests (`api.uiActions`)

`api.uiActions` (version `1`, frozen) is the host's generic mod-requested UI action/state
primitive for Base-hosted Luau mods (BND-11):

- `set(actionId, enabled)` records or withdraws one owner-bound boolean request. `actionId` must
  match `[A-Za-z0-9_.:-]{1,64}`; any other shape is rejected. The host never interprets an
  identifier or contains game-specific behavior.
- `get(actionId)` returns the effective aggregate state across active mods.
- Requests are committed atomically on reload (via `ModReloadDraft`), cleared on disable/revoke,
  and exposed to the Base applicator in the UI sync packet as `uiActions: { "<actionId>": true }`
  (omitted when empty). The legacy `api.game.setSkipIntro` table and `skipIntro` packet field were
  removed.
- Action semantics are a Base-owned closed set. The `intro.skip` action and the intro-skip
  presentation (`cLauncher3D.mSkipIntroMovie` / curtain handling) live entirely in Simoder-Base's
  applicator; the host only transports the request.

### Cross-mod interface ownership (BND-04)

Interface ownership is host-registry-authoritative with a Base compatibility broker
([ADR-0012](decisions/0012-host-built-mod-api-surface.md) §8).
`simoder-scripting::InterfaceRegistry` is the authoritative cross-mod interface registry for
standalone Luau/JS/TS/native runtimes; standalone VMs use it through `ScriptScheduler`. The Base
Luau host shares the registry handle: `wrap_base_interfaces_facade` mirrors every non-empty Base
`api.interfaces.export` into it under owner/name/version/method metadata (unnamed legacy exports
under `default`; empty legacy exports stay Base-local), and reload staging/rejection retires or
restores those entries. Simoder-Base's `mod-interfaces` service remains a Base-Luau broker for
`export`, `get`, `whenAvailable`, local closures, caller generations and waiters, retaining a local
store/version view for Base-to-Base callers. The host resolves an external JS/TS/native request for
a Base-owned interface by querying the host registry first and then calling Base
`mod-interfaces.get` through `base_bridge::resolve_luau_interface`/`call_luau_interface`; that
fallback serves Base-local/legacy entries not mirrored in the host registry. Convergence to one
store remains a follow-up decision.

## Host↔Base service contract (BND-10)

The host reads a private service surface from `Simoder-Base`'s `__simoder_base_exports.services`
table. This is a versioned contract (`BASE_SERVICE_CONTRACT_VERSION = 1` in
`crates/simoder-d3d9/src/base_bridge/contract.rs`) and **not** a mod-facing API:

| Service | Required methods | Host use |
| --- | --- | --- |
| `mods-ui` | `tick`, `refresh`, `requestConsent`, `consentStatus`, `revokeConsents` | UI tick, refresh, consent modal bridge |
| `keybind-dispatcher` | `register`, `dispatch`, `beginReload`, `revokeMod` | keybind bind/dispatch, reload, revoke |
| `mod-interfaces` | `forMod`, `get`, `beginReload`, `revokeMod` | interface facade/reload/revoke and external JS/TS bridge |
| `ui-manager` | `forMod`, `beginReload`, `revokeMod`, `stageReloadPatches` | per-mod UI facade and staged reload |
| `window-manager` | `forMod`, `beginReload`, `revokeMod` | per-mod app-window facade and reload |
| `dev-tools` | `forMod`, `beginReload`, `revokeMod` | per-mod DevTools registration facade |
| `i18n` | `forMod` | per-mod localization facade |

`BaseRuntimeHost::start_inner` validates the complete table immediately after the Base `init`
module's `onEnable` runs and before the host is admitted. A missing service or non-function method
fails startup with a `host-Base service contract v1 violation: ...` error naming every missing
entry. Changing a service or method name requires updating `BASE_SERVICE_CONTRACT`, the version,
this table and the Base package together; the `contract_tests` in `base_bridge/contract.rs` pin
the contract shape and failure diagnostics.

## Lifecycle, reload and guards

- `onEnable`, `onTick(deltaSeconds)` and `onDisable` are retained per admitted mod generation and
  driven from the host tick. `tick_ui`/`refresh_ui` advance Base UI synchronization and redraw.
- Reload uses a separate staging host (`stage_mod_for_reload`) and a `ModReloadDraft` that
  accumulates native effects (app windows, keybinds, UI patches, region profiles, PROP commands)
  and commits them only on publication; a failed candidate does not replace the live generation.
- Region-declaring mods fail closed on script hot reload (`REGION_HOT_RELOAD_REFUSED`): disabling
  and re-enabling the mod (or restarting) applies a changed region declaration. The guard runs
  before scripts are read, staged or executed so the live profile is preserved.
- `shutdown` stops the Base VM and its generation-owned resources; Base UI failure leaves runtime
  mods and the game running without that UI.

## Bounds and diagnostics

Luau execution runs in the sandboxed VM with the manifest memory budget (Base: 8 MiB, 2 ms
callback budget), the workspace VM allocation caps and the aggregate declaration budget. Base
lifecycle failures are reported through the existing bounded log pipeline; this host adds no
crash handler, memory dump, upload or automatic diagnostic redaction claim. See
[Base runtime](base-runtime.md) for the private U3 runtime contract and
[Base architecture](base.md) for the layer ownership rules.
