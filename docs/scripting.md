# Source mods and Luau scripting

A folder containing `mod.toml` is an editable source mod. Place it under
`SimCity/mods/<name>/`, enable it in the overlay, edit its files in Mod Studio or
another editor, review the pending generation and choose **Apply validated reload**.
The current implementation executes script-only source mods. A project containing
native resource additions/replacements is compiled and validated, but activation
of the entire project remains blocked until the game's resource-manager API is verified.

```toml
schemaVersion = 2
format = "simoder.authoring"

[metadata]
id = "author.example"
name = "Example"
author = "Author"
version = "1.0.0"
description = "Editable source mod"

[scripts]
language = "luau" # or "typescript"
entry = "scripts/main.luau" # scripts/main.ts for TypeScript
memoryMiB = 8
budgetMs = 2
```

The schema is shared with Simoder-OpenSCP. Script-only projects require no resource
lock. Resource projects retain `.simoder/resources.lock.toml` and originals.
Mod Studio lists `.luau`, `.ts` and `.d.ts` files and saves them with the same
revision checks as property documents. **Build native resources** exports the
classic native package. The loader compiles Luau in-process and compiles TypeScript
in an isolated worker using the installed Simoder DLL. No Node.js installation or
developer service is needed to load TypeScript script mods.

## Lifecycle and host API

`[scripts] language` selects the host that runs a source mod:

| Language | Host | Lifecycle |
| --- | --- | --- |
| `luau` | `Simoder-Base`'s sandboxed `mlua` VM, one module table and module cache per mod | `onEnable(api)` once, `onTick(deltaSeconds)` once per `Simoder-Base` UI tick, `onDisable()` on disable and clean shutdown |
| `typescript`, `js` | the shared script scheduler | `onEnable`, `onTick`, `onDisable` on the scheduler's 20 Hz turns |

An entry returns a table with optional `onEnable(api)`, `onTick(deltaSeconds)` and
`onDisable()` functions. TypeScript entry modules export those functions.

A Luau mod's `onEnable(api)` runs once per enable, and once per `Simoder-Base` Lua
generation after a Base reload. It runs on the live host, not in a candidate: a syntax or
initialization error rejects that mod alone, is logged as a warning, and the other enabled
mods still load. Enablement is the manager's `state.toon` order, so a script-only mod
without UI patches is enabled through the same path as a mod that declares them.
`onTick` receives wall-clock seconds since that host's previous mod tick and is
interrupted after the per-callback budget (`2 ms` by default). A callback that raises is
logged and keeps its generation loaded; the remaining mods still tick. `onDisable()` runs
before the mod's capabilities are revoked, so it can clear an engine selection it made.
A hot-reload publishes a fresh generation atomically and does not call the old
generation's `onDisable`.

A hot-reload candidate is staged in a detached host and published only after it validates;
its registration messages are buffered until then. Syntax errors, initialization errors,
budget exhaustion, stale previews and changed inputs preserve the existing active
generation. A successful reload creates a fresh module table: local variables and module
state reset. There is no automatic persistent-state migration.

Each mod has its own module table and module cache inside its host VM. Local modules use
`require("./helper")`, relative to the requiring file. They are compiled together, loaded
from memory, cached per mod and checked for cyclic imports. Traversal outside `scripts/`
and filesystem/package/native-library loading are rejected. A sandboxed Luau mod's `print`
is forwarded to the attributed mod log (at most 2 048 bytes per call) because it has no
Developer Console of its own. TypeScript modules are bundled into JavaScript and executed
in a separate QuickJS VM.

| API | Meaning |
| --- | --- |
| `simoder.apiVersion` | `1` |
| `simoder.modId` | Current mod identity |
| `simoder.log(message)` | Attributed mod log, at most 2,048 bytes per message |
| `simoder.time()` | Elapsed monotonic wall time, **not** game simulation time |
| `simoder.hasCapability(name)` | Script capabilities; `game.props.read`/`game.props.write` from the attached host policy, `game.props.instance` when a live host is attached, plus the legacy `game.props.float` bound-host alias |
| `simoder.props.get(target, property, opts?)` | Typed observation with tagged `value`/`vanilla`, or nil/null |
| `simoder.props.set(target, property, value, opts?)` | Validate and queue a typed tagged `{ kind, value, array? }` override |
| `simoder.props.clear(target, property, opts?)` | Validate and queue removal of this mod's scripted override for the addressed scope |
| `simoder.props.apply(batch)` | Atomically validate and queue `{ op, target, property, value?, opts? }` entries (max 256) |
| `simoder.props.inspect(target)` | Typed property catalog for one PROP resource |
| `simoder.props.instances()` | Frozen copied array of live placed-building snapshots (`buildingRef`, `unitId`, `uid`, `entryIndex`, `target`, `position`, `mapUv`) |
| `simoder.props.getFloat/getInt32/getUInt32/getBool/getString/getKey/getVector2/getVector3/getVector4/getColorRgb/getColorRgba` | Typed read helpers returning scalar observations |
| `simoder.props.setFloat/setInt32/setUInt32/setBool/setString/setKey/setVector2/setVector3/setVector4/setColorRgb/setColorRgba` | Typed scalar override helpers |
| `simoder.props.clearFloat(target, property, opts?)` | Definition override clear helper |

The table describes the isolated script VM used by `simoder-build --check` and the
`simoder` global that JavaScript, TypeScript, TSX and JSX mods use at runtime. A `Simoder-Base`-hosted Luau mod
does not receive that global: its entry receives the host-assembled `api` table (`api.engine`,
`api.hooks`, `api.renderer`, `api.settings`, `api.props`, `api.symbols`, `api.time`,
`api.windows`, `api.keybinds`, `api.interfaces`, `api.assets`, `api.uiActions`, `api.i18n`,
`api.devTools`, `api.ui`), and `print` is its log channel. Per
[ADR-0012](architecture/decisions/0012-host-built-mod-api-surface.md), the generic `api.*` tables
are host-built for Base-hosted Luau, while standalone Luau/JS/TS VMs use the `simoder.*`
namespace; `api.renderer` and `api.uiActions` are installed only for Base-hosted Luau in Alpha 0.4,
and all-runtime parity pends a Product Owner decision. Simoder-Base owns UI
presentation/composition and Base-only policy (for example the `intro.skip` action behind
`api.uiActions`).
See [hook engine architecture](architecture/hook-engine.md) for `api.hooks` and the host extension surfaces.

`api.renderer` is the mod-facing shader-pack facade (`status`, `packs`, `programs`, `inspect`,
`errors`, `select`, `reload`, `refresh`). It requires `renderer.shader` in the mod manifest and is
owner-bound for mutations; failures return `nil, reason`. See
[renderer bridge: host-built `api.renderer`](architecture/renderer-bridge.md#host-built-apirenderer-and-host-private-renderer).

`api.props` is the matching frozen, host-built PROP table for Base-hosted Luau mods
(`version = 1`, `capabilities`, `get`, `inspect`, `instances`, `set`, `clear`,
`apply` and the typed helpers). Calls return `value, nil` on success and
`nil, reason` on failure.
It shares the authoritative `GlobalPropHost` and PROP codec with the QuickJS
`simoder.props` surface, so Luau, JavaScript, TypeScript, TSX and JSX mods observe
and mutate the same definition state and ephemeral per-instance overrides with
identical validation. Manifest
`requiredCapabilities = ["props.read", "props.write"]` gates the calls; standalone
compilation stages a detached host with no PROP capabilities. See
[PROP scripting API](script-prop-api.md) for the full contract, typed helpers,
`{ kind, value, array? }` values, live status (`active`, `liveApplied`,
`livePending`, `liveFailed`), HotReload atomicity, canonical
`<city_gen>:<slot>:<stamp>:<uid>` building references, `scope = "instance"`
overrides, and `StaleContext`/`InstanceNotFound` semantics.

`simoder` and builtin library tables are read-only. `io`, OS process execution,
`package`, `loadstring`, `getfenv`, `setfenv` and unrestricted `debug` are absent.
Luau is a new Simoder scripting layer; vanilla JavaScript remains an ordinary
native game resource and is not translated into Luau.

The background scheduler targets 20 Hz for JavaScript and TypeScript mods. `onTick`
receives time elapsed since that mod's previous callback. A round-robin cycle has a
five-millisecond soft aggregate budget; one callback can exceed that aggregate by its
individually configured limit. Default callback limit is 2 ms (configurable 1–20 ms),
enforced by Luau's interrupt hook; the same per-callback budget bounds a Base-hosted
Luau mod's `onTick` and `onDisable`. It does not preempt a currently running native
library function.
VM allocations are capped at 8 MiB by default (2–64 MiB), and the sum of declared
budgets, including staged reload VMs, cannot exceed 128 MiB. Host messages and
module inventories have separate bounds. A failed tick stops that script and
appears in the overlay/DevBridge snapshot; it does not roll back unrelated PROP patches.
Callbacks run on a loader-owned thread. PROP commands publish after successful
callbacks, outside the VM lock, through the validated typed PROP command path.
See [PROP scripting API](script-prop-api.md) for names, transactions and observation limits.

## Engine events for Luau, JavaScript and TypeScript mods

The `onEnable(api)` argument exposes the read-only `api.engine` capability.
`api.engine.version` is the payload contract version. In version 1,
`api.engine.events()` lists the semantic IDs supported by the running build.
Use that list before subscribing, since an event can be unavailable even when
its ID is recognized by the loader.

JavaScript and compiled TypeScript expose the same versioned notification surface
as `simoder.engine`. The current mod generation owns each subscription.
QuickJS delivers notifications during the scheduler's normal turns. Each mod
receives at most one engine callback per turn, within the mod's callback budget.

```luau
local M = {}

function M.onEnable(api)
    if api.engine.version ~= 1 then
        return
    end
    for _, id in ipairs(api.engine.events()) do
        if id == "engine.loading.stage" then
            api.engine.subscribe(id, function(event)
                print("Loading stage:", event.stage)
            end)
        end
    end
end

return M
```

`subscribe(id, callback)` returns a token. `unsubscribe(token)` returns
`true` only when it removes a subscription owned by that mod generation.
Disabling a mod or successfully replacing its generation retires the old
callbacks. A failed replacement leaves the previous subscriptions active.
Callbacks run in subscription order during the host's script turn. Pending
callbacks carry over to the next turn if the shared budget is exhausted.
Keep callbacks short. An error in one callback does not abort delivery to
other subscribers.

| Semantic ID | Callback payload |
|---|---|
| `engine.loading.stage` | `{ event = "loading-stage", stage = string }`, including `launcher-panels`, `launcher-data` and `region-terrain` |
| `engine.loading.progress` | `{ event = "loading-progress", progress = { kind = "indeterminate" } }` or a measurement with `kind = "determinate"`, `completed` and `total` |
| `engine.game.loaded` | `{ event = "game-loaded" }` after the game UI accepts the engine's load-completion notification |
| `engine.city.ready` | `{ event = "city-ready", cityId, cityUid, regionId }` when the selected game view confirms finalization and identifies the city |
| `engine.region.updated` | `{ event = "region-updated" }` when the game UI receives a region update notification. The event carries no region ID or list of changes. |
| `engine.simulation.beats` | `{ event = "simulation-beats", count = number }` for consecutive beat notifications accepted by the game UI |
| `engine.resources.overlay-mounted` | `{ event = "resource-overlay-mounted" }` after successful registration of Simoder's in-memory overlay |
| `engine.resources.overlay-unmounted` | `{ event = "resource-overlay-unmounted" }` after successful detachment during resource synchronization |
| `engine.resources.overlay-uncertain` | `{ event = "resource-overlay-uncertain", operation = "register" }` or `operation = "unregister"` when the resource bridge cannot confirm ownership and requires a restart |

The overlay events describe transitions attempted by Simoder's native resource
bridge. Replacing an overlay emits an unmount followed by a mount when both
operations succeed. A synchronization with no database change emits no event.

The game-loaded, region-update and simulation-beat events require a
compatible Base UI bundle and the EAWebKit bridge. They report the selected
view's dispatch when it is available. View changes can interrupt delivery.
A beat batch counts received notifications and carries no absolute tick,
simulation clock, or loading percentage.

The city-ready event is available with Base bundles that report city
readiness. The first confirmed city and a change of city both emit it.
Repeated observations and missing data do not emit it again. The same city
can emit again after an observed loading or menu transition establishes
that it was no longer ready.

The host selects subscribers when it admits an observation to the script
queue. Pending callbacks are never reassigned to a new mod generation.
An observation still waiting at the source can reach a fresh subscription.
Progress observations can coalesce between script turns. If the native queue
fills, it evicts older observations. If the Base delivery queue fills, it skips
incoming observations. The host logs a warning in either case.
The loader advertises `engine.loading.progress` with a Base bundle that
reports launcher work. The panel stage measures the three controllers the
launcher waits for. The data stage measures settled entries in the current
batch, including tolerated failures of optional entries. When a measurement
is unavailable, the event carries indeterminate progress. City loading
currently has no verified work counter or ETA.

With city readiness available, `engine.loading.stage` reports `complete`
after a confirmed ready city. Older compatible bundles can report
`complete` from the engine notification. Closing the loading view alone
does not establish completion.

## Compilation, cache and installation

The DLL statically links the Luau compiler and interpreter. Script-only Luau
mods compile in-process on the owned lifecycle worker, outside the render thread.
No external Luau worker or Node.js installation is required for those mods.

TypeScript script mods are compiled by the shared Rust compiler in Simoder and
`simoder-build`. Native-resource authoring remains a separate DevTools workflow.
The TypeScript compiler checks syntax and module resolution, but does not check
types. Local TS/TSX imports are restricted to `scripts/`; TSX may also import
the installed Simoder-Base JSX runtime. Dynamic `import()` and nonliteral
`require()` are currently rejected during compilation.
For non-ASCII characters, import paths must match the spelling and case of the
corresponding file names, including on Windows.

```text
mods/MyMod/mod.toml
mods/MyMod/scripts/...
mods/cache/typescript/<source-fingerprint-and-key-id>/
  generation.json
  script.js
  script.js.map
```

The runtime TypeScript cache keys the source snapshot, compiler version and
installed Base JSX runtime. A staged directory is published atomically; cache
artifacts are checked against an authenticated descriptor before reuse. Changed
inputs are checked again before the candidate generation is published.
`simoder-build` has its own generation descriptor and cache layout.

The runtime scans script packages on bounded background workers and polls for
stable edits when HotReload is enabled. Commit revalidates the candidate inputs.
The TypeScript worker receives only explicit standard handles and is contained in
a kill-on-close Windows job with a 30-second timeout and process memory limit.
Compilation does not execute mod-owned `tsconfig` plugins or package scripts.

`simoder-build.exe --check <mod-folder>` explicitly executes script-only lifecycle
callbacks in a bounded standalone VM for diagnostics. Normal compilation does not
execute scripts. The standalone check does not provide a game simulation or asset APIs.

Build the integrated runtime for `i686-pc-windows-msvc`. Copy selected example
mods into `mods/` and enable them explicitly. Source maps are retained in cache;
automatic remapping of runtime traceback lines to TypeScript is not implemented.

## Verification and remaining integration boundary

## Cross-mod collaboration (`simoder.events`, `simoder.interfaces`, `simoder.proxy`)

Mods written in Luau, JavaScript, TypeScript, TSX, and JSX can collaborate without
importing files from another mod's directory:

- `simoder.events`: `register(name, { version?, description?, expectsReturn? })`,
  `subscribe(ownerModId, name, fn)`, `unsubscribe(token)`, and `emit(name, payload?)`.
- `simoder.interfaces`: `register(name, version, methodsObj)`,
  `has(ownerModId, name, minVersion?)`, and `get(ownerModId, name, minVersion?)`.
  Calls are synchronous, share the active `InvocationFrameStack` time budget and
  re-entry depth limit, and retire automatically when the owning mod hot-reloads or disables.
- `simoder.proxy(obj)`: allocates a host-owned mutable proxy node in `ProxyArena`
  that can be read and mutated across Luau and QuickJS VM boundaries while preserving
  generation safety.
- `simoder.delayedCalls`: `add(id, delaySeconds, fn, { clock?, onNoCity? })` and
  `remove(id)` schedule scheduler-owned timers retired automatically on HotReload.
- `api.uiActions` (Base-hosted Luau mods): frozen `set(actionId, enabled)` / `get(actionId)`
  generic owner-bound UI action requests. The host only transports boolean requests in the
  `uiActions` sync payload; action semantics (for example `intro.skip`) are Base-owned.

Automated tests cover compilation, cache handling, cross-mod collaboration, and script
lifecycle using synthetic fixtures. Actual in-game loading and reload must be verified separately.

The six Project Agua resources compile into `mods/cache` and pass payload hash
validation. This confirms source compilation and preservation of their native
data. It does not confirm resource registration, renderer ownership, asset cache
invalidation or game script reinitialization. The shared `GlobalPropHost` emits
typed `PropertyFile` edits through the in-memory `0x00B1B104` DBPF overlay
(`resource_bridge`, priority 1000). On verified x86 `SimCity.exe 10.3.6.0` it
verifies `GetResourceManager`, the live `IResourceManager` vtable slot `+0x18`
matching `Manager::ReloadResource` (`RVA 0x0051_79E0`), and the
`OnDatabaseRecordChanged` prologue (`RVA 0x0005_E240`) before invoking that
`cdecl` callback on the game thread; retail then enqueues `0xF62ADF` for
asynchronous `cAppSystem::HandleMessage` → `Manager::ReloadResource` dispatch, so
targets remain honest `livePending` with a `reloadDispatched` counter/log while
the priority-1000 DBPF overlay serves opens. Per-instance PROP overrides
(`scope = "instance"`) use the read-only game-thread building feed and a verified
`cEcoUnit::ApplyRule` (`RVA 0x0022_0950`) detour that scales the three mapped
local resource bins and promotes `livePending` to `liveApplied` only after the
hook applies a positive delta. Added resources, textures, models and native
JavaScript remain separate integration boundaries; no guessed ABI is called and
no partial source project is reported as active.

Reference: [Luau sandbox and interruption](https://luau.org/sandbox/).
