# Simoder Rust Definition of Done (DoD)

Extends the base workspace standard ([definition-of-done.md](../../../.dsh/skills/simoder-audit/references/definition-of-done.md)) for all crates inside `Simoder/crates/*`.

---

## Rust `MUST` Checklist (Blocking)

1. **Edition, Unsafe Policy & Runtime Panic Hygiene**
   - Target Rust `edition = "2024"`.
   - Enforce `#![forbid(unsafe_code)]` at crate root by default; only `simoder-d3d9` (Win32 DLL / COM / IAT/detour FFI boundaries) may isolate `unsafe` to minimal audited submodules with an explicit `// SAFETY:` invariant block immediately above every `unsafe` block/fn.
   - Zero `.unwrap()` / `.expect()` on untrusted, I/O, FFI, or user/mod-provided inputs inside `crates/**` (only test code, unreachable verified compile-time constants, or post-checked bounds with clear justification).

2. **Reuse (`Simoder-OpenSCP` + `crates.io` Catalog) & DRY**
   - Never reimplement parsers, path sanitizers, locale tags, synchronization wrappers, or arena keys already covered by `simoder-core`, `simoder-formats`, `Simoder-OpenSCP` (`PropertyFile`, `Rw4File::parse`, `LocaleItem`, `dbpf::MemoryPackage`, `sc_properties::PROPERTY_RESOURCE_TYPE`, `sc_format::probe`, etc.), or [rust-crate-catalog.md](../../../.dsh/skills/simoder-implementation/references/rust-crate-catalog.md).
   - Win32/COM access uses the `windows-sys` binding family already in the dependency graph. Hand-written `extern "system"`/`#[link]` declarations are a defect; one binding family per shipped artifact.
   - One owner for recurring plumbing: durable atomic write, strict persisted-document load, reparse/symlink rejection, path containment, wide-string conversion. A second copy in another module or crate is a defect — see the catalog's "Check what you already have".
   - Unify parallel engines or backends behind shared wrappers/enums/helpers (`ScriptVm`, `LuauResultExt`/`JsResultExt`, centralized lock helpers via `parking_lot::Mutex`) rather than duplicating logic; one subscriber table and one hook-dispatch engine, not one per subsystem.
   - Every persisted document that authorizes behavior (`mod.toml` schemas 2/3, trust store) uses `#[serde(deny_unknown_fields)]`; every `#[repr(C)]` type crossing the native-module ABI carries a compile-time `size_of` assertion.
   - Enforce known crate safety invariants (`rquickjs` without `rust-alloc`/`allocator`, `set_memory_limit` outside `context.with`, x86 `bindgen`, and `mlua` `SerializeOptions` preserving Lua `nil`).

3. **Balanced Modularity, SOLID & Strong Domain Types**
   - Respect the anti-over-modularization rule: no tiny speculative files (< ~150 lines without a domain boundary like `config.rs`/`lib.rs`) and no single-impl traits without an active test/host boundary (`PropObserver`, `SchedulerTickSink`).
   - Split multi-domain modules or test suites exceeding ~500–600 lines along cohesive domain seams (`manifest/{mod,authoring,raw}.rs`, `vm/cross_vm/{mod,proxy}.rs`, `tests/common/mod.rs` + themed `tests/*.rs`).
   - Model finite state machines and variants as single-source `enum`s (`strum` where serialized/parsed) rather than coupled `Option<T>` flags (`make illegal states unrepresentable`).

4. **Contract-Respecting YAGNI & Distribution Boundary**
   - Remove genuinely dead functions, unused fields, unreferenced dependencies, and redundant legacy compatibility shims while preserving public APIs required by approved `docs/architecture/*.md` contracts and roadmap stages. `#[allow(dead_code)]` on a parsed-and-discarded field, or production logic reachable only from its own tests, is dead code.
   - Production boundary intact: `Simoder` produces one integrated x86 `d3d9.dll` beside `SimCity.exe`; zero MCP server, CLI tools, or example mods inside `Simoder`.
   - Developer/authoring surfaces that must ride in the shipped DLL (UI inspector windows, dev overlay, native DevTool manifest format) sit behind a Cargo feature that is off in the release profile, or they belong to `Simoder-DevTools`. Measure the shipped graph (`cargo tree -p simoder-d3d9 --target i686-pc-windows-msvc -e normal`) before adding GUI/tooling dependencies; a second Windows binding family is a cost, not a convenience.

5. **Rustdoc & Complete Verification Gate (`--offline`)**
   - Public modules, structs, enums, traits, functions, and errors documented with idiomatic Rustdoc (`//!` and `///` using `[`Type`]` intra-doc links); zero Doxygen tags or references to legacy `.cpp`/`.hpp`/`.py` helpers; zero `TODO`/`FIXME` placeholders.
   - Maintained docs describe code that exists: no architecture document names a module absent from `crates/**`, every relative link in `docs/` resolves, and no document describes a build system the repository does not use. Documentation touched by the task is corrected in the same change. Known pre-existing violations are recorded debt (the 2026-12-09 reuse/architecture audit lists nine dead links and six absent components) — do not add new ones, and fix the ones in the documents you touch.
   - All commands below MUST pass cleanly *after the final edit*:
     - `cargo test --workspace --offline`
     - `cargo check --workspace --target i686-pc-windows-msvc --offline` (plus `cargo test -p <crate> --target i686-pc-windows-msvc --offline` for runtime/FFI/VM crates)
     - `cargo doc --workspace --no-deps --offline` (0 warnings / 0 broken intra-doc links)
   - Report which of these actually ran. A clean `cargo check` alone is not verification, and a workflow file is not CI enforcement.

---

## `SHOULD` (Non-Blocking) & Review Verdict

- Stylistic cleanups, minor combinator rewrites, or opportunistic refactors below `MUST` threshold are logged as `SHOULD` only and **must not** fail an audit (`PASS`) or trigger unapproved code churn ("Good Enough" Stop-Line).
- Every review verdict explicitly states per-crate **`PASS`** or **`FAIL`**, citing `MUST` blockers vs `SHOULD` suggestions with exact `file:line` references.
