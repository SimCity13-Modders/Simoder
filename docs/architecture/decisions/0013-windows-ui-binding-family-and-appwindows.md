# ADR-0013: Windows UI binding family and release-enabled AppWindows

## Status

Accepted. Approved by the Product Owner on 2026-12-24 (decision recorded by the Lead in the
Alpha 0.4 remediation stage) as the exception required by audit finding HYG-21. It does not
relax the platform rule for any other surface.

## Context

The platform rule requires one binding family per shipped artifact (`windows-sys` for
first-party Win32/COM) and developer/authoring surfaces to sit behind a Cargo feature that is off
in release. HYG-21 found two deviations in the shipped `simoder-d3d9` graph:

- `tao` / `wry` pull `windows 0.62` and `webview2-com` into the release dependency graph
  alongside the direct `windows-sys 0.61` family, and
- the user-facing AppWindow surface (WebView2 mod/Dev UI windows, GameRpc bridge and the EAWebKit
  inspection transport used by the UI Inspector product path) ships in release without an
  optional Cargo feature; `docs/architecture/dev-ui-app-window-bridge.md` documented that no
  developer mode or feature is required.

The Product Owner decision keeps WebView2/`tao`/`wry` and AppWindows in the release artifact:
AppWindows are user-facing product capability (mod/Dev UI windows and the UI Inspector product
path), and gating them off in release would remove an approved product surface. The UI Inspector
product path must not be disabled without explicit Product Owner approval.

## Decision

1. **AppWindows and their WebView2 runtime stay in the release artifact.** `tao`, `wry` and
   `webview2-com` remain dependencies of the shipped Windows `d3d9.dll`; there is no
   release-off feature for user-facing AppWindows or for the UI Inspector product path.
2. **First-party Win32/COM calls use exactly one binding family: `windows-sys 0.61`.** The
   `windows 0.62` crate and `webview2-com` are transitive implementation dependencies of the
   UI toolkit (`tao`/`wry`); first-party host code must not declare or call them directly. Any
   new first-party Win32/COM call uses `windows-sys`; the one-family rule is enforced by
   review and by the dependency assertions in `crates/simoder-d3d9/tests/ui_binding_family.rs`.
3. **Developer-only diagnostic probes are not gated by this exception.** The five diagnostic
   probe features (`rt-dump`, `engine-hook-probe`, `surface-lane-probe`,
   `zoning-grid-probe`, `layer-probe`) are removed from the compile-time feature surface under
   the FLG-06 decision and move to runtime-armed diagnostic seams; `layer-streaming` was removed
   as speculative (HYG-01). The EAWebKit inspection transport remains part of the UI Inspector
   product path and stays runtime opt-in: only an AppWindow explicitly opened with
   `inspection = true` through Base, backed by an approved mod `dev_ui` source with a verified
   digest, can attach a session; there is no network listener.
4. **Docs describe the real surface.** `docs/architecture/dev-ui-app-window-bridge.md` states the
   exception, the one first-party binding family and the runtime opt-in gate instead of claiming
   "no developer mode" without qualification.

## Alternatives and consequences

| Alternative | Assessment |
| --- | --- |
| Gate AppWindows + `tao`/`wry` behind a release-off Cargo feature | Rejected by the Product Owner: AppWindows and the UI Inspector are user-facing product capability; a compile-time split would remove them from release and contradict the release surface. |
| Replace `tao`/`wry` with a `windows-sys`-only WebView2 host | Rejected for this release: large rewrite with no product value; the first-party call rule is preserved by forbidding direct `windows`/`webview2-com` use. |
| Keep the exception undocumented | Rejected: HYG-21 requires an explicit Product Owner exception and truthful docs. |

- The release graph contains two `windows` crate versions that are *not* two first-party binding
  families: `windows-sys 0.61` is the host binding family; `windows 0.62`/`webview2-com`
  are UI-toolkit internals. The test asserts no direct `windows`/`webview2-com` dependency in
  `simoder-d3d9/Cargo.toml`, a single direct `windows-sys` version, and no `windows-sys`
  version split across workspace manifests.
- Release validation must keep exercising the default release build, which contains AppWindows
  and the automation host; no special feature build is required.
- The exception is narrow: it applies to AppWindows/UI toolkit and the UI Inspector product path,
  not to other developer/authoring surfaces.

## References

- [ADR-0009: Release-enabled renderer bridge](0009-renderer-bridge-release-surface.md) — prior
  product-surface exception for a release-enabled capability.
- [ADR-0011: MCP automation host as a production surface](0011-mcp-automation-production-surface.md)
  — prior product-surface exception.
- [Dev UI overlay and AppWindow game bridge](../dev-ui-app-window-bridge.md)
- [Release hygiene](../release-hygiene.md)
- `crates/simoder-d3d9/Cargo.toml` (Windows UI dependencies and `windows-sys` features)
- `crates/simoder-d3d9/tests/ui_binding_family.rs` (binding-family assertions)
