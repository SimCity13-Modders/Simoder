# ADR-0007: Generic PointerSlot Override and DataSlot Hooks

## Status

Accepted — Alpha 0.4.

## Context

When porting `sc13-stuck-load-fix` to pure Luau, an initial design placed `precisionFix` and the
`unlatch` state machine inside Simoder (`clock_engine` + `api.clock`). That leaked mod-specific
bugfix policy into the host runtime, reducing the Luau mod to a configuration toggle.

## Decision

Keep **Simoder** strictly responsible for **safe, fail-closed hook mechanisms** and **generic host
primitives**, while **Luau mods** implement the actual bugfixes:

1. **`hooks::domains::clock` (`ClockSeam`)**:
   - Exposes verified `ClockEaWebKitTimeCallbackSlot` (`InstallKind::PointerSlot`, `SeamAbi::CdeclF64`)
     and `ClockEaWebKitLastTime` (`InstallKind::DataSlot`, `DataSlotType::F64`), fail-closed against
     `RETAIL_SIMCITY_EXE_SHA256`, `RETAIL_EAWEBKIT_DLL_SHA256`, `CB_ORIG`, and `WTF::currentTime`
     ASLR relocation checks.
     - *Amendment 2026-12-19:* the callback-site check accepts the stock `CB_ORIG` template or the
       loader's bootstrapped free-entry adapter (`E9 rel32` + five NOPs over bytes 0..10, stock tail
       10..100, target verified as the loader-owned hooks-v2 adapter with an active bootstrap), because the
       loader arms that adapter at
       bootstrap and the slot seams must remain usable while it is present; foreign bytes still fail closed.
2. **Generic `api.hooks` Extensions (`base_bridge::hook_bindings` + `hooks::slot_hooks`)**:
   - `api.hooks.isReady(seam)`: checks whether the target module is loaded and passes verification.
   - `api.hooks.install({ seam, kind = "override", handler })` for `PointerSlot` seams: atomically
     CAS-swaps the slot onto a pinned `extern "C" fn() -> f64` trampoline invoking the Luau
     `handler` with non-blocking `try_lock`, thread-local re-entrancy guard, and finite-value
     fallback.
   - `api.hooks.install({ seam, kind = "data" })` + `api.hooks.read(id)` / `write(id, value)`:
     owner-checked, 8-byte aligned `AtomicU64` accessors for `DataSlot` seams.
   - `api.hooks.ensure(id)`: re-applies a `PointerSlot` override if the game overwrites it.
3. **Generic `api.time` (`base_bridge::time_bindings`)**:
   - Exposes `api.time.unixSeconds()` (computed from `GetSystemTimeAsFileTime` using integer `u64`
     and SSE2 `f64::from(u32)`, immune to Direct3D9's 24-bit x87 precision) and
     `api.time.monotonicSeconds()`.

## Consequences

- `Simoder` contains **zero** knowledge of x87 precision bugs or EAWebKit timer unlatching.
- `sc13.stuck-load-fix` is a 100% pure-Luau mod (`schemaVersion = 2`, no `[native]`, no `.dll`, no
  Native Trust prompt) implementing both the high-precision time callback and the two-phase unlatch
  state machine directly in Luau.
- Future mods targeting other verified `PointerSlot` or `DataSlot` seams reuse the same `api.hooks`
  contract without modifying `Simoder`.
