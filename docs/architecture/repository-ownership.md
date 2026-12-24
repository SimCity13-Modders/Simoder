# Repository ownership and extraction status

The accepted architecture separates runtime, high-level API, developer mods,
authoring tools, SDK declarations, examples and workspace composition. A folder
rename does not establish an independent repository or compatible package.

| Repository | Responsibility and current status |
| --- | --- |
| Simoder | Shipped x86 runtime DLL: low-level host integration, native game adapters, engine seams, native module ABI v2 host, automation host and enforced low-level primitives. Per [ADR-0012](decisions/0012-host-built-mod-api-surface.md) it builds the generic `api.*` tables for Base-hosted Luau in every build: host-built `api.renderer`, `api.settings`, `api.props`, `api.symbols`, `api.engine`, `api.hooks`, `api.time`, `api.keybinds`, `api.uiActions` and `api.assets`, plus the Base-served `api.ui`, `api.interfaces`, `api.windows`, `api.devTools` and `api.i18n` facades attached by the host. Standalone Luau/JS/TS VMs use the `simoder.*` namespace; `api.renderer`/`api.uiActions` are Base-hosted only in Alpha 0.4 (standalone parity pends a Product Owner decision). Interface resolution is two-tier: Base `mod-interfaces` owns Base-Luau exports, the host `InterfaceRegistry` owns standalone interfaces, and the host bridge resolves Base exports for external callers. Internal implementation headers are not a stable native-mod ABI. |
| Simoder-OpenSCP | Separate upstream-compliant application/ModStudio fork; owns conversion and resource inspection. Maintained separately; ownership does not claim complete replacement feature parity. |
| Simoder-Base | Entirely Luau, project-authored public lifecycle/UI abstractions, UI presentation/composition and Base-only policy; [accepted manager and mod API design](base.md). It consumes the host's generic `api.*` tables for Base-hosted Luau; its `mod-interfaces` service is the authoritative broker for Base-Luau-to-Base-Luau exports, while the host `InterfaceRegistry` owns standalone interfaces and the host bridge resolves Base exports for external callers ([ADR-0012](decisions/0012-host-built-mod-api-surface.md) §8). An implemented standalone package in its own repository, versioned by its own `mod.toml`. |
| Simoder-DevTools-MCP | Separate source owner of the MCP protocol, transport, tool registry and the native `simoder_mcp.dll` ABI v2 DevTool mod (public repository name `Simoder-MCP`). The host-side native MCP path is implemented: Simoder's native module ABI v2 host and the generic automation host are in the production DLL, and the separately installed, trusted mod is the supported production MCP surface. DevTools consumes an explicit clean pinned checkout. |
| Simoder-DevTools | Offline workspace assembly (`simoder-workspace`), Base packaging and pin verification, and developer tooling. Separate repository; consumed through pinned artifacts rather than implicit sibling lookup. |
| Simoder-DevTools-Authoring | Authoring CLI, lifecycle checker, templates and editor snippets. Its TS-to-JS compiler is shared with the sibling Simoder runtime checkout; the older Node adapter remains used by the Base UI development build. |
| Simoder-DevTools-Diagnostics | Diagnostic mod target; current MCP/REA paths provide existing diagnostic operations. Standalone PE/memory probe products are retired; no claim of complete MCP PE feature parity. |
| Simoder-DevTools-REA | Separate optional host wrapper, reviewed evidence schema and integration guide for externally installed REA. Provider-neutral source ownership only; not third-party REA itself, a provider-specific adapter, or the native Diagnostics mod. DevTools consumes a clean pinned checkout and preserves ordinary `Reverse/` installation. |
| Simoder-SDK | Canonical Luau, TypeScript/JavaScript and native ABI v2 declarations, contracts matrix and conformance tests in a separate repository (SDK 0.4.0; its manifest pins Simoder `89f1c8f9…` and Simoder-Base `e056acd4…`). It declares the standalone `simoder.*` surface, the host-built `api` tables for Base-hosted Luau (renderer, symbols, settings, props, hooks, uiActions), the additive native tables including `Native/diagnostic_seams.h`, and a declaration-only Rust `simoder-abi` crate; the host, Base and authoring tools consume it. Broad `Simoder::Core` implementation is not this SDK. |
| Simoder-Mod-Examples | First physical extraction: four existing example projects, new local Git history, independent source/package tests and original notices. No RoadBuilder/BusLine implementation is claimed. |
| Simoder-Engineering | Separate canonical source repository for the shared engineering policy documents and skills. Machine-readable schema, composition and conformance tooling remain planned; the documents do not implement those tools. |
| Simoder-Workspace | Planned standalone workspace CLI repository. The current offline workspace CLI (`simoder-workspace`) lives in `Simoder-DevTools`; no separate repository is claimed yet. |
| Simoder-Adapter-Codex | Separate canonical source repository for nineteen Codex files (eight skills, eight agent definitions and three routing/provider documents), plus seven read-only Engineering projections bound by an exact dependency lock. |
| Simoder-Adapter-Claude | Planned provider-specific integration; no implemented or qualified Claude adapter is claimed. |

Original DevTools history and published `dirty` checkpoints remain recoverable
reference. Extracted components start new histories. Active DevTools consumes the
example package only through an explicit prepared checkout pinned in its own lock
file; neither this repository nor DevTools performs an implicit sibling lookup or
fetch. Omitting that optional dependency omits examples from the DevTools assembly
rather than copying a second authoritative source tree.

Authoring and Examples retain exact SDK-derived declaration artifacts for offline
source-checkout editor/compiler compatibility. Their SDK locks identify one
canonical revision and payload hashes; these copies must not evolve separately.
Authoring validates vendored hashes during its own build validation and optionally
checks an explicit clean canonical SDK checkout. Examples runs the equivalent
provenance check in its package tests. This is prepared-source integrity, not
signed publisher trust. SDK refreshes require compatibility regression and audit.

Package/source extraction does not prove game compatibility, native mod loading,
HTTP/TLS interoperability or public release readiness. Further cutovers need
dependency closure, regression/parity evidence and independent audit. Game data,
private converted projects and investigation evidence must not enter examples,
published packages or the SDK. The original mod notices remain required under MIT.

The prototype/alpha does not require format/API migration support. The first
real Beta release establishes the backwards-compatibility baseline; see
[compatibility policy](compatibility.md). Retaining current input validation,
integrity and permission checks is independent of historical format support.

Engineering and Adapter-Codex compose 26 source files. Their initial inactive
snapshots and semantic correction ancestry remain historical provenance. The
reviewed 35-file activation in Simoder, including consumer-specific projections,
was explicitly accepted by the user. That acceptance does not activate another
consumer or approve future payload changes: each needs exact-content review and
explicit human acceptance. Source manifests, provenance and Engineering locks
identify content; they do not grant instruction trust or permissions. This
ownership reference changes no active policy or agent configuration.
