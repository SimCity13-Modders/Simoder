# Engine hook API

The engine hook API lets a mod participate in qualified native seams without shipping its own
`d3d9.dll`. The loader owns target resolution and the native dispatcher; a mod registers a
catalogued target and a callback or data-slot lease through `api.hooks`.

One module owns the whole lifecycle — `crates/simoder-d3d9/src/hooks/`:

- `domains/{clock,region,traffic}` — build-pinned seam catalogues unified by `EngineSeam`;
- `targets` — mod-facing target descriptors (class/method names, verified calling convention,
  argument/return shape, fixed-base policy, field layouts);
- `registry` — owners, multi-owner chains, deterministic ordering, generation takeover, fixed
  bootstrap nodes, staging and native target lifecycle;
- `chain` — per-target immutable snapshots, per-thread invocation frames, pre/body/post/override
  dispatch, `GetReturn`/`GetFunction`/`next`, fault isolation;
- `frame`, `layout`, `value` — typed values, self fields and closed faults;
- `slot_hooks` — verified clock `PointerSlot` chain trampoline and `DataSlot` atomic accessors;
- `x86` — shipped 32-bit typed entry adapters, loader-entry handshake, bootstrap-installed
  free-entry adapters and target lifecycle (`installer.rs`); its ABI table and dispatch core are
  host-tested;
- `global` — the process-wide registry and its diagnostic observer.

The mechanism stays in the existing primitives (`win32_memory`, `win32_pointer_slot`,
`win32_hook_util`, `win32_trampoline`, region-engine detours); a mod reaches only the registry
(`api.hooks`).

## Target catalogue

Mods name **targets**, not raw seams. A target maps to one qualified `EngineSeam` and adds its
verified ABI metadata and policy. Legacy seam names (`zoningGridInit`, `trafficEntryLaneChoice`,
`clockEaWebKitTimeCallbackSlot`, …) remain accepted aliases.

`api.hooks.targets()` lists hookable targets; `api.hooks.describe(target)` returns the class,
method, seam, install kind, calling convention, stack pop, arguments (name, type, access,
`rePending`), return shape, base policy, block policy, field layout and engineering note. Field
offsets are published as diagnostic metadata only; no offset-based read/write API exists.

The catalogue currently contains:

- Ten fixed-base region entry targets (`cZoningGrid.Init`, `.Shutdown`, `.RemoveParcel`,
  `.AddOrUpdateParcel`, `.PointQuery`, `.PolyQuery`, `.ParcelQuery`,
  `cTerrainGfx.TerrainScaleSetter`, `cGameAppMode.SendRegionLoadResult`, `.EndRegionLoad`).
  They allow `pre`/`post` composition around the loader base body; `override` and `block` are
  refused (`BaseSeamFixed`). `SendRegionLoadResult` is `stdcall`; the other nine are
  `thiscall`.
- Free entry targets: `region.UpdatePhysicsMap` (cdecl void, six positional pointer words `arg0`..`arg5`),
  `cTransportVehicle.EntryLaneChoice` (thiscall EAX, three RE-pending positional words, mutable;
  **not live-verified** — the catalog site reported `isReady=false` and was never registered or
  dispatched; deferred, see live-validation status below),
  and `clock.SimCity.appTimeCallback` (cdecl f64). Free targets allow `pre`, `post`, `override`
  and `block`. `clock.WTF.currentTime` (cdecl f64) is described for diagnostics but its native
  install is fail-closed (see below).
- Slot targets: `clock.EAWebKit.appTimeCallbackSlot` (`PointerSlot`, cdecl f64, overridable),
  `cTransportVehicle.DtUpdate` (`VtableSlot`, thiscall f32, overridable), and
  `clock.EAWebKit.lastTime` (`DataSlot`, `data` leases only).
- Clock slot targets stay available while the loader's dormant `clock.SimCity.appTimeCallback` free-entry
  adapter is armed: the callback site may be the stock `CB_ORIG` template or the adapter (`E9 rel32` + five
  NOPs over bytes 0..10, stock tail 10..100, target verified as the loader-owned hooks-v2 adapter with an
  active bootstrap). Foreign callback bytes or a re-targeted `E9` still make both slot targets report
  `isReady=false`.
- `region.TerrainMaxScaleSetter` is a verified loader-only anchor: it is described for
  diagnostics but refuses every mod hook kind.

Query argument names/types for `PointQuery`, `PolyQuery`, `ParcelQuery` and
`EntryLaneChoice` remain RE-pending; they are exposed positionally with `rePending = true`.
Pointer slots in the query signatures are typed `ptr` and read-only from the verified
region-engine signatures; numeric words stay mutable until RE confirms them.
Unverified non-entry seams (`stampHalf`, `trafficCarPrepassSerial`, …) have no target and are
refused before any code is touched.

### Current native installation boundary

The shipped x86 release installer (`hooks/x86/installer.rs`) arms:

- **Ten fixed-base region entry seams** (`cZoningGrid.{Init,Shutdown,RemoveParcel,
  AddOrUpdateParcel,PointQuery,PolyQuery,ParcelQuery}`, `cTerrainGfx.TerrainScaleSetter`,
  `cGameAppMode.SendRegionLoadResult`, `.EndRegionLoad`): the loader still owns the retail `E9`
  and its trampoline. Each loader `E9` targets a typed x86 dispatcher adapter
  instead of the loader hook directly. The adapter is dormant until target mod nodes exist: it
  fast-paths the loader hook when the target has no mods, and with mods builds the invocation
  frame and runs pre/loader-base/post through the registry. Override and block are refused
  (`BaseSeamFixed`/`BlockNotAllowed`). Removing the last mod leaves the adapter in place
  fast-pathing the loader base; the loader `E9` is never re-pointed by the registry. Fixed-base
  registration requires the loader entry to be active, verified to target the adapter, and the
  loader bootstrap batch to be ready.
- **Three bootstrap-installed dormant free entries**: `region.UpdatePhysicsMap`,
  `cTransportVehicle.EntryLaneChoice`, `clock.SimCity.appTimeCallback`. In the same loader
  bootstrap worker, after the fixed-base batch is written and before readiness is published, each
  verified site (pinned RVA + prefix check, no pre-existing `E9`) receives one hooks-v2 `E9` to its
  typed adapter and one process-lifetime stock-trampoline page through the existing single detour
  writer (`win32_detour_install`). Runtime mod install/remove never patches, restores or reallocates
  these bytes: arming verifies the adapter was installed and its `E9` still targets it; last
  uninstall disarms the target while the adapter stays dormant and fast-paths its stock trampoline;
  reinstall and reload reuse the same adapter, `E9` and page. The per-target `E9` is never restored
  at shutdown either (the loader DLL is pinned and the process is detaching). A target whose
  bootstrap preflight/patch/verify fails is logged and stays unavailable (fail-closed); the other
  free targets and the fixed-base batch are unaffected. They support pre/post/override/block,
  `next() base` and `GetFunction`; registration requires the verified loader bootstrap batch and a
  valid adapter `E9`.
  Allocation is bounded and one-time: at most three 4 KiB executable trampoline pages (12 KiB) for
  process lifetime, reused across every reinstall and reload.
- **`cTransportVehicle.DtUpdate` (vtable slot 8)**: the chain is integrated into the existing
  `native_vehicle_hook` owner of that slot (no second slot writer). With mod nodes it is the
  dispatcher; its base runs the native pre/post subscribers and the original vtable body. The
  slot is restored only when no native subscribers remain and the chain is released. Chain
  installation requires the verified loader bootstrap batch.
- **Clock `PointerSlot` and `DataSlot`**: existing slot path, with their own verified
  SimCity/EAWebKit SHA-256 and slot checks.

Live pre/post base invokers are registered for all ten fixed entries, the three free entries,
`DtUpdate` and the clock slot, so `GetFunction` and override `next()` reach the loader/native
base. `WTF.currentTime` fails closed with an explicit message because its EAWebKit prologue has
ASLR-relocated absolute operands the shared prologue relocator does not rewrite. Uncatalogued
or unimplemented targets fail closed before bookkeeping, leaving no installed record.

There is no diagnostic probe build: the loader bootstrap installs the dormant adapters in every
x86 release build, and mod entry installation requires the verified bootstrap batch. On host/test
builds with no native installer attached, registrations are `declared` and can be dispatched
through the test harness; `isReady` reports native entry targets false without a verified
bootstrap.

This milestone is compile-checked for `i686-pc-windows-msvc` and covered by host-simulated
adapter/registry tests; it has **not** been validated against a running game process.

The loader's own bootstrap batch (`PATCHED_SEAMS`, 44 records) is recorded in the same registry:
the ten loader-patched entry seams become fixed `base` nodes owned by `__base`, and the remaining
thirty-four loader-only `patch` records (nineteen mid-function stubs, three loader-owned entry
detours `TerrainRenderScriptInit`, `TerrainForestTopDownTextures` and `TerrainPageUpdate`,
eleven `imm32` redirects and one IAT slot; the loader entry detours are deliberately not
mod-hookable and keep `SeamAbi::Unknown`) are recorded as non-base patches. Neither is installable
or detachable by a mod.

## Capabilities

`api.hooks` is built for each mod capability (one table per mod generation). The reserved Base
capability receives `api.engine` but **not** `api.hooks`; loader/Base identities cannot register
mod hooks. Records are frozen tables
`{ id, seam, target, kind, key, priority, order, owner, generation, origin, state, active }`.

| Call | Meaning |
| --- | --- |
| `api.hooks.isReady(seamOrTarget)` | Check whether the target seam is verified and ready: region/free/traffic entries require the verified loader bootstrap batch; fixed entries also require the active loader entry, and free entries require a verified bootstrap-installed adapter whose `E9` still targets it (a failed bootstrap or a re-pointed/reverted site reports false); clock slot/data require verified module seams; `clock.WTF.currentTime` is always false. Loader-only anchors can report ready for diagnostics but still refuse every mod hook kind. |
| `api.hooks.targets()` / `describe(target)` | List hookable target names and inspect one target's ABI/layout metadata. |
| `api.hooks.pre(target, key?, fn?, priority?, opts?)` | Register a pre hook; key/callback/priority/options may be positional, with `opts` accepting only `key` and `priority`. |
| `api.hooks.post(...)` | Register a post hook with the same strict argument parsing. |
| `api.hooks.override(target, key?, fn?, priority?, opts?)` | Register an override candidate; default key `override`. |
| `api.hooks.remove(id)` | Remove a hook owned by this capability. |
| `api.hooks.list(target?)` | Records ordered by seam, then registration order (or one target's chain order). |
| `api.hooks.inspect(target)` | Ordered `pre`, `post`, `overrides`, active `winner`, `data`, `base`. |
| `api.hooks.getReturn()` / `setReturn(v)` | Read/replace the current invocation return (or a pre-set value visible to later pre hooks). |
| `api.hooks.getArg(key)` / `setArg(key, v)` | Read/replace one argument by 1-based index or declared name. |
| `api.hooks.block(fallback?)` | Pre only: skip the body; refused on fixed base seams. |
| `api.hooks.next()` | Override only: call the next lower override or the base/original body. |
| `api.hooks.getFunction(target)` | Checked, revision-pinned handle to the selected body bypassing pre/post. When an override is active it selects the winner; capture it before adding an override to pin the base body. Targets with an implicit `this` require a live `self` handle from an active callback as the first argument; raw integers and forged/expired tokens are rejected. |
| `api.hooks.read(id)` / `write(id, value)` | Atomic `f64` read / finite write on an owned `data` lease. |
| `api.hooks.ensure(id)` | Re-verify a live `PointerSlot` still points to our chain trampoline. |
| `api.hooks.install({ seam/target, kind, handler?, key?, priority? })` | v1-compatible declaration form; `pre`/`post` may be declaration-only, `override` on a callable target needs a handler, `data` acquires a lease. |
| `api.hooks.version` | Contract version (`2`). |

SuperBLT-style aliases are provided on the same table: `PreHook`, `PostHook`,
`OverrideFunction`, `GetReturn`, `GetFunction`, `GetArg`, `SetArg`, `Next`, `Block`.

TypeScript/JS mods receive the same v2 table as `simoder.hooks` (see below). The Luau-only
surface is `read`, `write`, `ensure` and the v1-compatible `install` declaration/lease form.

### TypeScript/JavaScript (`simoder.hooks`)

A TypeScript/JS mod's QuickJS VM gets `simoder.hooks` v2 through `vm/native_hooks_js.rs`; the
loader side is `hooks_script_bridge.rs`. Both sit on the same registry, target catalogue and
fault policy as Luau, so ordering, fixed-base refusal, adoption and neutral-return rules are
identical.

Supported calls: `version`, `targets`, `describe`, `isReady`, `pre`, `post`, `override`,
`remove`, `list`, `inspect`, `getReturn`, `setReturn`, `getArg`, `setArg`, `block`, `next`,
`getFunction`, and the SuperBLT aliases (`PreHook`, `PostHook`, `OverrideFunction`, `GetReturn`,
`GetFunction`, `GetArg`, `SetArg`, `Next`, `Block`). Registration takes
`(target, key?, fn, { priority?, key? }?)`; the key defaults to the kind name, and unknown
options, duplicate keys, malformed key types and non-integer priorities are rejected.

- Callbacks receive `(self, ...args)`. `self` is a plain object with `getField(name)` and
  `setField(name, value)` methods; direct property access is not provided. The handle is bound to
  the current invocation token and is revoked when the callback returns, so a handle saved by a
  callback throws `self handle expired` when used later (even inside a later callback on the same
  thread).
- `getArg`/`setArg` accept a declared argument name or a 1-based positional index. `self` field
  names and argument names are validated against the target descriptor.
- Pointer-typed slots are opaque: they are never converted to JS numbers. Reading a pointer
  argument/return/field throws and faults the callback closed; no numeric value can be written
  into a pointer slot.
- `getFunction(target)` is limited to targets without an implicit receiver
  (`hasImplicitThis === false`) and rejects pointer arguments; targets with an implicit `this`
  throw because no live self token is available to a free-standing call. `next()` always uses the
  active invocation frame.
- A callback whose VM is busy or retired faults fail closed; pre faults are isolated and override
  faults use the target's neutral return, never the original body.
- `read`/`write`/`ensure`/`install` data leases and `api.hooks.events` are not exposed to JS in
  this milestone. Cross-mod events remain `simoder.events` / `api.engine`.

### Native modules (`SimoderModule_SetHostHooksV1` / `Native/hooks.h`)

An admitted native module may optionally export `SimoderModule_SetHostHooksV1` beside
`SimoderModule_SetHostExtV2`. After delivering `SdHostExtV2` and before `PrepareV2`, the host
delivers the owner-scoped `SdHostHooksV1` table; a non-`SD_OK` return fails admission. The header
and `SdHostHooksV1` are additive: the ABI 2.0 baseline and `SdHostExtV2` stay unchanged.
Matching Rust declarations live in the `Simoder-SDK` repository (`Simoder-SDK/crates/simoder-abi/src/hooks.rs`), with
`export_module! { host_hooks: ... }` emitting the optional export.

`SdHostHooksV1` exposes `register_hook(owner, kind, target, key, priority, callback, user,
out_hook_id)`, `unregister_hook(owner, id)` and bounded UTF-8 JSON metadata calls (`list_targets`,
`describe_target`, `list_hooks`, `inspect_target`; responses are capped at 256 KiB and
`SD_BUFFER_SMALL` reports the required length). Hooks register as `OwnerOrigin::Native`, so
ordering, fixed-base refusal (`SD_DENIED`), generation adoption and fault isolation are the
registry's.

A callback receives a stack-owned `SdHookFrame` with `get_arg`, `set_arg`, `get_return`,
`set_return`, `block`, `next`, `get_field` and `set_field`. `self_present` only reports whether a
receiver or verified field layout exists; the receiver address is not exposed. Pointer-typed
slots fail closed with `SD_DENIED`. The accessors accept only the exact host-owned frame address
that is active on the invoking thread; copied, forged, retained and cross-thread frame pointers
are rejected, and the frame header is poisoned after the callback returns. V1 has no caller
token, so a later invocation reusing the same stack address presents a new live frame. `DrainV2` success (or a
failed preparation) uninstalls the owner's hooks; retiring an older generation while a newer one
is live retires every record below the newest live generation, and retiring the last live
generation removes all records for the module rather than resurrecting callbacks adopted from
already-retired generations. `GetFunction`, data leases, custom events and implicit-receiver calls
are not part of `SdHostHooksV1`.

## Callback contract

Callbacks run synchronously on the invoking thread. A callback receives `(self, ...args)`:

- `self` is an invocation-scoped handle while the callback runs:
  - Luau receives a field handle when the target has an implicit receiver (a declared layout or a
    non-zero receiver, including implicit-`this` targets with a zero receiver); otherwise `nil`.
    It exposes named fields (`self.originX`, `self.getField(name)`, `self.setField(name, value)`)
    from the verified partial layouts; only declared fields are accessible and raw offset access
    is disabled. A retained Luau `self` table is revoked when its callback returns: reads and
    writes then fail instead of touching stale native memory.
  - TS/JS receives a plain object with `getField(name)` and `setField(name, value)` methods (no
    direct property access), bound to the callback's invocation token and revoked on return;
    using a saved handle later throws `self handle expired`, even inside a later callback on the
    same thread.
  - Native modules receive a stack-owned `SdHookFrame` whose `self_present` only reports whether
    a receiver or verified field layout exists; field access goes through `get_field`/
    `set_field`, never a receiver address.
- Positional arguments are typed values. Pointer-typed values are opaque and are never exposed as
  numbers: Luau exposes a read-only marker table and rejects replacement or `GetFunction` use;
  TS/JS throws when reading or writing a pointer slot; native `SdHostHooksV1` returns `SD_DENIED`.
  No script or native consumer can construct or fabricate a pointer argument.
- `GetFunction`: Luau targets with an implicit `this` require the live `self` handle from an
  active callback as the first argument; raw integer addresses, forged tokens and expired handles
  are rejected, and a handle captured before later hook mutations is stale. TS/JS and native
  `SdHostHooksV1` restrict `GetFunction` to receiver-free targets (`hasImplicitThis === false`) and
  reject pointer arguments; native V1 does not expose `GetFunction`.
- Return from `pre` sets only the block fallback (and makes it visible to later pre hooks through
  `getReturn`); a successful body result wins, and a body fault or missing return uses the target's
  neutral return, not the pre return.
- Return from `post` to replace the current result; return nothing to keep it. Return from
  `override` to replace the body result, or call `next()` to run the next lower override/base.
  `block()` is valid only from a pre callback; it returns an error from post/override.
- A failing or invalid pre callback rolls back both argument/return mutations and writable
  self-field mutations (shared chain, all languages). Override faults use the target's neutral
  return, never the original; live clock `PointerSlot` override faults return neutral `0.0`.
- Use `setArg`/`setReturn` for explicit mutation; `getReturn` observes the current value.

### SuperBLT mapping

| SuperBLT | Simoder |
| --- | --- |
| `PreHook(object, func, id, fn)` | `PreHook(target, key, fn)`; pre-return is a block fallback (not an early return, and not a body-failure fallback). `block()` is the explicit skip-body extension (free targets only). |
| `PostHook` | `PostHook(target, key, fn)`; non-nil replacement updates current return, later posts see it. |
| `OverrideFunction` | `OverrideFunction(target, fn)` or `override(target, key, fn)`; pre/post remain active; deterministic last-wins winner; earlier overrides remain reachable through `next()`. |
| `GetFunction` | `GetFunction(target)`; Luau implicit-`this` targets call it with the live `self` of the current callback, while TS/JS and native V1 refuse implicit-receiver targets. Expires when the target revision changes or the body/owner is retired. |
| `GetReturn` | `GetReturn()` reads the current thread's innermost invocation frame (never a global current-hook variable). |
| custom hooks | Not wired in this milestone; engine events remain `api.engine`. |

## Kinds

- **`pre`** — runs before the body; may mutate self/arguments, set a fallback, or block. A failing
  or invalid pre callback is isolated: its argument/return and writable self-field mutations are
  discarded (native receiver bytes restored) and the next pre hook runs.
- **`post`** — runs after a successful body or an allowed pre block; may inspect/replace the
  current return. A failing or invalid post callback preserves the current result.
- **`override`** — replaces the selected body while keeping pre/post. Missing return on a
  non-void target or a callback fault fails the invocation with the target's neutral return, never
  runs the original as a fallback, and skips post hooks. On the live clock `PointerSlot`, an
  override fault returns neutral `0.0`; the stock callback runs only as the base body (and for a
  re-entrant slot call, or when the chain is not installed). The stock `next()`/base invoker is
  resolved on demand (verified probe before first install, cached after a successful install) and
  returns an explicit `TargetUnavailable` fault when no verified stock callback is available,
  never a silent zero. Fixed loader base seams refuse override. Multiple override candidates are
  ordered deterministically; earlier candidates are inactive contenders reachable through
  `next()`, not failures.
- **`data`** — shared typed atomic read/write lease over a verified `DataSlot`. Multiple owners
  may hold leases; writes are finite `f64` stores and last-writer-wins. Removing a lease never
  restores the cell (it is game memory).
- **`patch` / `base`** — loader-only records; never installable or detachable by a mod.

## Ownership, ordering and limits

- **No per-owner cap** and no per-seam owner conflict: any number of owners (and any number of
  keyed hooks per owner) may chain on the same target.
- Uniqueness is `(owner mod_id + origin, target, kind, key)`. Re-registering the same key in the
  same generation updates the record in place; a newer generation adopts matching keys (keeping
  the id and live detour) and records the previous callback/priority for rollback. A stale
  generation is refused.
- Deterministic order is `(priority, load rank, mod id, registration order)`. Pre/post run
  ascending; the last active override is the winner. `set_mod_load_order` configures the load
  rank, but the current host does not call it yet; absent configuration falls back to lexical mod
  id.
- Origin distinguishes loader (`__base`), reserved Base, script mods and native mods in the owner
  model. The reserved Base origin is a model placeholder, not a live hook producer: no producer
  registers hooks under it (a Base capability is refused `api.hooks`, see below). A mod cannot
  claim the loader or reserved Base identity; only script mod capabilities receive `api.hooks`.
- The generation watermark is monotonic: removing a newer generation's hooks does not let a
  superseded generation install again. A failed-generation `uninstall_generation` handback and
  `uninstall_owner` (disable/unload) are the explicit paths that lower/reset it.
- A capability installs and removes only its own hooks; foreign removal is refused.
- `uninstall_owner` removes every generation/origin of a mod; `uninstall_generation` resolves one
  generation and hands adopted records back to the previous generation unchanged.
- Native target lifecycle is first-install/last-uninstall: the first mod node on a target invokes
  the native installer; adding or removing later nodes only publishes a new immutable chain
  snapshot. A failed native install rolls back. A failed native uninstall keeps the record so the
  registry never disagrees with the process: for fixed-base and free entries the adapter is never
  removed (it stays dormant and fast-paths its loader/stock base); for free entries a re-pointed or
  reverted `E9` fails the disarm (nothing is overwritten and the record stays), and for clock slot/
  `DtUpdate` slot the existing restore failure keeps the record. Runtime uninstall never restores a
  free-entry `E9` or clears its stock trampoline, so an in-flight adapter call always keeps its
  base and no runtime code byte is rewritten.

## Lifecycle states

| State | Meaning |
| --- | --- |
| `declared` | Validated and recorded; no native installer is attached to this registry (staging/host tests). |
| `installed` | The attached native installer accepted the target, so the dispatcher is live. |
| `bootstrap` | Fixed loader base node or loader-only patch; listed, not detachable. |

## Fail-closed dispatch and threading

- The chain fast path is lock-free: one atomic `has_mods` check when no mod callbacks exist.
  Otherwise a short `admin` mutex critical section clones the active immutable snapshot `Arc`, and
  callbacks run with no lock held. Publication and reader cloning use the same lock, so a retired
  snapshot is dropped only after every reader that could observe it has cloned or released its
  reference; readers never dereference a raw snapshot pointer.
- Invocation frames are per-thread; `GetReturn`/`GetArg`/`next` address the innermost active
  frame. Hook registration/removal from inside an active dispatch on the same thread is refused
  with `ReentrantMutation`.
- Nested override/next depth and nested `dispatch_with`/`invoke_function` entry are both capped
  per thread (`MAX_HOOK_DEPTH = 8`); exceeding either fails closed with `DepthExceeded`.
- A Luau callback is invoked only when its VM mutex is immediately available; if the VM is busy or
  retired, the callback faults fail closed. Pre/post faults are isolated; an override fault fails
  the invocation with the neutral value. No asynchronous queueing of synchronous hook callbacks.
- A faulting or invalid callback never crashes the game side: errors are attributed and reach the
  `simoder.hooks` diagnostic log; override faults use the ABI neutral return (0 / 0.0).

## Reload and staging

On the Base Luau hot-reload path (`ModReloadDraft`), a live capability consults the reload-draft
slot on every call. While a draft is open, hook `install`/`remove` are refused: a candidate later
rejected must not leave a hook or a removal behind. **A Base mod that declares hooks during
`onEnable` therefore cannot be hot-reloaded in this stage**; the previous generation's hooks stay
live and the reload is rejected. A rejected reload leaves the previous generation's
runtime-installed hooks in place. A **successful** reload publishes the new generation first, then
retires the previous generation's non-adopted hooks on a best-effort basis. While the draft is
open, the new generation cannot remove the previous generation's records, and records it adopts
remain owned by it; after publication the retirement loop removes the non-adopted ones. Retirement
is a descending loop over older generations: it processes at most 64 generations per publish, stops
when a failed native uninstall makes no progress, and logs a failed uninstall while keeping its
record. A superseded callback can therefore remain installed until a later uninstall or reload
succeeds, and a retirement failure does not roll back the publication; any generations beyond the
64-generation bound remain for a later pass. Staging hook declarations inside `ModReloadDraft` is
still deferred. TS/JS staging is separate (below): its scheduler registers the candidate generation
against the shared registry and retires older generations on commit.

A staging candidate (script validation) gets a private registry: declarations validate target,
kind, key, policy and ownership without touching the process registry.

The TS/JS scheduler publishes the new generation, then retires older generation hooks on commit
(`retire_older_generation_hooks`; adopted records owned by the new generation are preserved). The
loop is bounded the same way: at most 64 older generations per commit, descending, stopping when a
pass makes no progress (for example a failed native uninstall), and any kept record is not
force-removed: the registry reports the refusal to its observer, so a superseded callback can stay
installed until a later uninstall succeeds. The scheduler hands adopted records back when a staged
commit fails or is aborted (`uninstall_generation`), and removes the owner's hooks on `remove_mod`
and `shutdown` (`uninstall_owner`). Base Luau hot reload also calls
`retire_older_generation_hooks` after a successful publish: a failed reload keeps the old
generation's runtime hooks, a successful reload retires the superseded generations on the same
bounded best-effort terms. The native hook host (`hooks_native.rs`) uses the same 64-generation
bounded retirement loop.

## Deferred in this milestone

- `ModReloadDraft` staging of hook declarations; a mod that registers hooks during `onEnable`
  still blocks Base Luau hot reload. Runtime hooks of a replaced generation are retired best-effort
  after a successful reload (bounded loop; see Reload and staging above); a failed reload keeps the
  old generation.
- Custom hook events under `api.hooks.events`; cross-mod events remain `simoder.events` /
  `api.engine`.
- JS data leases (`read`/`write`/`ensure`/`install`) and native `GetFunction`/data leases in
  `SdHostHooksV1`.
- `GetFunction` for TS/JS or native targets with an implicit receiver (refused today; Luau supports
  implicit-`this` only with a live self token) and for pointer arguments. Native V1 frames are
  stack-owned, accepted only while their exact host address is active on the invoking thread, and
  poisoned after each callback; the ABI has no caller token, so a later invocation reusing the
  same stack address presents a new live frame.
- Same-thread reentrant VM entry for nested script callbacks; busy/off-lane callbacks fail closed.
- Raw offset access (named fields only).
- `clock.WTF.currentTime` native installation (fail-closed; use the clock slot or SimCity
  callback target), `region.TerrainMaxScaleSetter` (loader-only), and targets with no wired
  dispatcher (fail closed).
- Live runtime validation of the 0b x86 dispatch is partial. Verified live on retail 10.3.6.0
  (runs 3–6, region 53/98 and 52/96): loader-bootstrap installation of the three dormant free-entry
  adapters, runtime install/remove with no code-byte writes, `clock.SimCity.appTimeCallback`
  pre/post and remove/re-add, `cZoningGrid.Init` pre, and `region.UpdatePhysicsMap` post/base
  (cdecl six-argument ABI). The first `UpdatePhysicsMap` live attempt crashed at `0x00BEC1C8`
  because the layer had classified it as thiscall/zero-argument; commit `84441b7` fixed the ABI and
  the re-test fired `physics-post` without a crash. Still unverified live: `EntryLaneChoice`
  (catalog site stayed `isReady=false`; deferred, not live-claimed), `cZoningGrid.Shutdown`,
  `UpdatePhysicsMap` override/block/`GetFunction`/remove-re-add, clean shutdown/restart, and the
  native/TS/JS binding paths. Residual gaps are tracked in ignored investigation evidence and
  are not claimed as complete live acceptance.
