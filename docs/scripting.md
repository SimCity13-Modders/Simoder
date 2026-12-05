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

An entry returns a table with optional `onEnable()`, `onTick(deltaSeconds)` and
`onDisable()` functions. TypeScript entry modules export those functions.
Initialization and `onEnable` run in a candidate VM. Their messages are buffered
until the mod is committed. Syntax errors, initialization errors, budget exhaustion,
stale previews and changed inputs preserve the existing active generation.
Successful reload creates a fresh VM: local variables and module state reset.
There is no automatic persistent-state migration.

Each mod owns a separate Luau VM. Local Luau modules use `require("./helper")`,
relative to the requiring file. They are compiled together, loaded from memory,
cached per VM and checked for cyclic imports. Traversal outside `scripts/` and
filesystem/package/native-library loading are rejected. TypeScript modules are
bundled into JavaScript and executed in a separate QuickJS VM.

| API | Meaning |
| --- | --- |
| `simoder.apiVersion` | `1` |
| `simoder.modId` | Current mod identity |
| `simoder.log(message)` | Attributed mod log, at most 2,048 bytes per message |
| `simoder.time()` | Elapsed monotonic wall time, **not** game simulation time |
| `simoder.hasCapability(name)` | Script capabilities; `game.props.float` when bound to the loader's registry/cache host |
| `simoder.props.getFloat(resource, property)` | Copied historical scalar-float observation or nil |
| `simoder.props.setFloat(resource, property, value)` | Queued owner-scoped absolute float override |
| `simoder.props.clearFloat(resource, property)` | Queued removal of this mod's scripted override |

The current JavaScript/TypeScript host supports lifecycle callbacks, logs and
the generation asset snapshot. Its PROP commands and delayed game actions are
not available yet; the PROP entries above describe the Luau host.

`simoder` and builtin library tables are read-only. `io`, OS process execution,
`package`, `loadstring`, `getfenv`, `setfenv` and unrestricted `debug` are absent.
Luau is a new Simoder scripting layer; vanilla JavaScript remains an ordinary
native game resource and is not translated into Luau.

The background scheduler targets 20 Hz. `onTick` receives time elapsed since that
mod's previous callback. A round-robin cycle has a five-millisecond soft aggregate
budget; one callback can exceed that aggregate by its individually configured
limit. Default callback limit is 2 ms (configurable 1–20 ms), enforced by Luau's
interrupt hook. It does not preempt a currently running native library function.
VM allocations are capped at 8 MiB by default (2–64 MiB), and the sum of declared
budgets, including staged reload VMs, cannot exceed 128 MiB. Host messages and
module inventories have separate bounds. A failed tick stops that script and
appears in the overlay/DevBridge snapshot; it does not roll back unrelated PROP patches.
Callbacks run on a loader-owned thread. PROP commands publish after successful
callbacks, outside the VM lock, through the existing verified float patch path.
See [PROP scripting API](script-prop-api.md) for names, transactions and observation limits.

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

Automated tests cover compilation, cache handling, cross-mod collaboration, and script
lifecycle using synthetic fixtures. Actual in-game loading and reload must be verified separately.

The six Project Agua resources compile into `mods/cache` and pass payload hash
validation. This confirms source compilation and preservation of their native
data. It does not confirm resource registration, renderer ownership, asset cache
invalidation or game script reinitialization. The verified game hook still mutates
only existing scalar float PROP values. Full PROP structure edits, added resources,
textures, models and native JavaScript need verified stream/resource registration,
allocator/destructor, cache release and safe-thread boundaries. No guessed ABI is
called and no partial source project is reported as active.

Reference: [Luau sandbox and interruption](https://luau.org/sandbox/).
