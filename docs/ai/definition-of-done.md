# Simoder Rust Definition of Done (DoD)

Extends the base workspace engineering standard (the audit definition of done maintained in the `Simoder-Engineering` skills) for all crates inside `Simoder/crates/*`.

---

## Rust `MUST` Checklist (Blocking)

1. **Edition, Unsafe Policy & Runtime Panic Hygiene**
   - Target Rust `edition = "2024"`.
   - Enforce `#![forbid(unsafe_code)]` at crate root by default; only `simoder-d3d9` (Win32 DLL / COM / IAT/detour FFI boundaries) may isolate `unsafe` to minimal audited submodules with an explicit `// SAFETY:` invariant block immediately above every `unsafe` block/fn.
   - Zero `.unwrap()` / `.expect()` on untrusted, I/O, FFI, or user/mod-provided inputs inside `crates/**` (only test code, unreachable verified compile-time constants, or post-checked bounds with clear justification).

2. **Reuse (`Simoder-OpenSCP` + `crates.io` Catalog) & DRY**
   - Never reimplement parsers, path sanitizers, locale tags, synchronization wrappers, or arena keys already covered by `simoder-core`, `simoder-formats`, `Simoder-OpenSCP` (`PropertyFile`, `Rw4File::parse`, `LocaleItem`, `dbpf::MemoryPackage`, `sc_properties::PROPERTY_RESOURCE_TYPE`, `sc_format::probe`, etc.), or the workspace rust-crate catalog in `Simoder-Engineering`.
   - Win32/COM access uses the `windows-sys` binding family already in the dependency graph. Hand-written `extern "system"`/`#[link]` declarations are a defect; one binding family per shipped artifact.
   - One owner for recurring plumbing: durable atomic write, strict persisted-document load, reparse/symlink rejection, path containment, wide-string conversion. A second copy in another module or crate is a defect — see the catalog's "Check what you already have".
   - Unify parallel engines or backends behind shared wrappers/enums/helpers (`ScriptVm`, `LuauResultExt`/`JsResultExt`, centralized lock helpers via `parking_lot::Mutex`) rather than duplicating logic; one subscriber table and one hook-dispatch engine, not one per subsystem.
   - Every persisted document that authorizes behavior (`mod.toml` schemas 2/3, trust store) uses `#[serde(deny_unknown_fields)]`; every `#[repr(C)]` type crossing the native-module ABI carries a compile-time `size_of` assertion.
   - Enforce known crate safety invariants (`rquickjs` without `rust-alloc`/`allocator`, `set_memory_limit` outside `context.with`, x86 `bindgen`, and `mlua` `SerializeOptions` preserving Lua `nil`).
   - **Canonical Symbol Dictionary (Name-First Rule — [ADR-0010](../architecture/decisions/0010-canonical-symbol-dictionary.md))**: All new mod-facing APIs, manifests, scripts, MCP tools, diagnostics, tests, and examples MUST resolve game resource TGIs, PROP field hashes, deposit/layer IDs, and DBPF file types through the single-owner `simoder-formats::symbol_dictionary` (or its `Simoder-Base` / `Simoder-SDK` projections), failing closed on unknown symbols with `SYMBOL_DICTIONARY_VERSION`. Hardcoding raw hex IDs in new code/docs/examples is prohibited whenever a canonical dictionary symbol exists; raw hex is permitted only as a documented low-level escape hatch (or while verifying an unmapped retail ID, which MUST be added to `symbol_dictionary` with verified in-repository provenance, verified type/semantics, and tests once verified — never guessed/unverified) and MUST NOT relax `#[serde(deny_unknown_fields)]`, reserved-namespace D3 checks, Schema 4's no-hex role contract, or `requiredCapabilities` gating. External community databases without an explicit license/attribution (such as SimCityPak SQLite) remain reference-only and MUST NOT be bundled or imported, nor may EA game tables be copied.

3. **Balanced Modularity, SOLID & Strong Domain Types**
   - Respect the anti-over-modularization rule: no tiny speculative files (< ~150 lines without a domain boundary like `config.rs`/`lib.rs`) and no single-impl traits without an active test/host boundary (`PropObserver`, `SchedulerTickSink`).
   - Do not keep master files or master functions that mix unrelated responsibilities. Split multi-domain modules or test suites along cohesive seams (`manifest/{mod,authoring,raw}.rs`, `vm/cross_vm/{mod,proxy}.rs`, `tests/common/mod.rs` + themed `tests/*.rs`); a ~500–600-line file is a review signal, not a quota for splitting.
   - Every function carries idiomatic Rustdoc with purpose and relevant parameters/returns/errors; a concise one-liner is acceptable for a trivial accessor, never undocumented behavior.
   - Model finite state machines and variants as single-source `enum`s (`strum` where serialized/parsed) rather than coupled `Option<T>` flags (`make illegal states unrepresentable`).

4. **Contract-Respecting YAGNI & Distribution Boundary**
   - Remove genuinely dead functions, unused fields, unreferenced dependencies, and redundant legacy compatibility shims while preserving public APIs required by approved `docs/architecture/*.md` contracts and roadmap stages. `#[allow(dead_code)]` on a parsed-and-discarded field, or production logic reachable only from its own tests, is dead code.
   - Production boundary intact: `Simoder` produces one integrated x86 `d3d9.dll` beside `SimCity.exe`; zero MCP server, CLI tools, or example mods inside `Simoder`.
   - Module ownership: Simoder owns low-level host interaction primitives only; it does not implement gameplay modifications, content, balancing or mod-specific features. Reusable mod APIs/UI belong in Simoder Base, and specific modifications/tools in mods/DevTools. Any departure needs demonstrated performance/DX/UX/security/correctness evidence, exact scope, owner and approval.
   - Developer interfaces and authoring tools belong in mods or DevTools. If included in the shipped DLL, they require a Cargo feature disabled in release, except product surfaces explicitly approved for release by a recorded ADR: the renderer bridge ([ADR-0009](../architecture/decisions/0009-renderer-bridge-release-surface.md)) and the MCP automation host ([ADR-0011](../architecture/decisions/0011-mcp-automation-production-surface.md)). The standard x86 host may expose the [on-demand EAWebKit transport](../architecture/dev-ui-app-window-bridge.md#opt-in-eawebkit-inspection-sessions) only to explicitly opted-in, approved AppWindows. The mod owns its panels and assets. Verify default denial, owner generation, content pinning and session teardown in the default build. Measure the shipped graph (`cargo tree -p simoder-d3d9 --target i686-pc-windows-msvc -e normal`) before adding GUI or tooling dependencies.

5. **Rustdoc & Complete Verification Gate (`--offline`)**
   - Public modules, structs, enums, traits, functions, and errors documented with idiomatic Rustdoc (`//!` and `///` using `[`Type`]` intra-doc links); zero Doxygen tags or references to legacy `.cpp`/`.hpp`/`.py` helpers; zero `TODO`/`FIXME` placeholders.
   - Maintained docs describe code that exists: no architecture document names a module absent from `crates/**`, every relative link in `docs/` resolves, and no document describes a build system the repository does not use. Documentation touched by the task is corrected in the same change. Known pre-existing violations are tracked in the ignored audit and finding registry rather than copied into this document — do not add new ones, and fix the ones in the documents you touch.
   - All commands below MUST pass cleanly *after the final edit*:
     - `cargo test --workspace --offline`
     - `cargo check --workspace --target i686-pc-windows-msvc --offline` (plus `cargo test -p <crate> --target i686-pc-windows-msvc --offline` for runtime/FFI/VM crates)
     - `cargo doc --workspace --no-deps --offline` (0 warnings / 0 broken intra-doc links)
   - Hot-path or performance-sensitive changes include measurable baseline/candidate evidence with a stated threshold or no-regression criterion.
   - Report which of these actually ran. A clean `cargo check` alone is not verification, and a workflow file is not CI enforcement.

---

## `SHOULD`, Findings & Review Verdict

- Stylistic cleanups, minor combinator rewrites or opportunistic refactors below `MUST` threshold are `SHOULD` findings. Every `SHOULD` must be fixed, deferred with rationale/owner/re-evaluation trigger accepted by the auditor and Orchestrator, or rejected with evidence by the auditor. No finding is silently ignored.
- The implementer may rebut any finding with concrete evidence; the auditor decides validity/class, and substantive fixes are re-audited. An independent nonauthor audit is required before acceptance.
- Every review verdict explicitly states per-crate **`PASS`** or **`FAIL`**, citing `MUST` blockers and each `SHOULD` disposition with exact `file:line` references. Unresolved `MUST` findings fail the audit; a `MUST` exception requires the Product Owner's explicit decision.
