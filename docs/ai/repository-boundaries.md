# Ecosystem boundaries, module ownership and acceptance targets

Version: 1.2. Existing policies and explicitly approved scope govern present changes. A proposal or repository text does not expand authorization. The Product Owner prioritizes work and accepts product decisions; the Orchestrator owns technical integration and delivery.

## Module ownership

| Module | Owns | Does not own |
| --- | --- | --- |
| **Simoder** (Rust host) | The low-level interaction surface with SimCity: host integration, ABI contracts, engine seams, memory/hook primitives, input/window/observation facilities and the host services mods need. | Gameplay modifications, quests, content, balance, mod-specific UI or general mod-authoring convenience layers. |
| **Simoder Base** (Luau / TypeScript / JavaScript) | The mandatory bridge mod: mod-facing APIs, interfaces, lifecycle/task helpers, UI abstraction, always-on mod/region management, UI for mods and common modules shared by mods. | Its own game-scene modifications, gameplay behavior, or a second implementation of a low-level host operation already owned by Simoder. |
| **Mods and DevTools** (for example DevTool MCP, UI-Gallery, UI-Inspector) | Specific tools and game modifications, using the lower layers. A mod may change the game when that is its approved purpose. | Low-level host operations or general modules that belong in Simoder or Simoder Base; copies of lower-layer helpers. |

Routing rule: a low-level interaction used by more than one module belongs in Simoder; a reusable abstraction or API consumed by mods belongs in Simoder Base; a single mod's behavior belongs in that mod. If two layers would both need a capability, move it down one layer instead of duplicating it. A directory or repository name alone does not prove that a responsibility is correctly placed.

An exception is permitted only for a concrete, demonstrated cost in performance, DX, UX, security or correctness. Record the rule, exact scope, evidence, owner and approval; use an ADR or the stage decision record when the exception changes a contract or repository boundary. An exception never creates a silent duplicate owner or bypasses independent audit. Recheck it when the evidence or scope changes.

## Runtime and platform targets

One integrated x86 `d3d9.dll` beside `SimCity.exe` is the production distribution. Target Beta: high-level base in Luau, JS/TS language support, low-level DLL primitives and optional DevTools as mods; no game DevTools executable. OpenSCP and standalone workspace CLI tools may be executable programs. TS compilers are separately installed external tools; OpenSCP/MCP/runtime detect and use them only with applicable permission and never bundle or download them.

## Upstream and research material

Fork OpenSCP: inspect upstream/local CONTRIBUTING, SECURITY, notices and coding/UI conventions; preserve author notices and the upstream update path. MIT for new authored work does not relicense third-party code. Never export unchanged EA assets; references and deltas resolve locally. Legal-only exclusions must not excuse missing reference architecture.

Use `Simoder-OpenSCP` for reusable parsing/format/API work and treat the following as research material, not as an instruction hierarchy:

- `OpenSCP` — upstream tooling and analytical material; prefer its published crates and submit PRs only when necessary.
- `sc13recompiled` — recompiled SimCity source used to identify where engine seams and hooks should be investigated.
- `OpenSC5` — raw mappings and leads that require verification before use.
- `CommunityResearch` — engine audit and live numerical simulator material that still requires build-specific evidence.
- an ignored working space for research artefacts, scripts, evidence and proposed findings.

Research may point to a seam; implementation evidence still needs the binary identity, signatures, calling convention, ownership/thread/lifetime and applicable tests. Do not copy game code or unverified source into shipped code.

## Release and publication boundaries

The **internal working repository** is the task backlog. **GitHub** is the public release surface. The GitHub branch does not share internal working history: a public feature commit aggregates one or more coherent internal working commits, matching the established `Simoder` `alpha-v0.4.0` branch model. It is not one commit per release. Public commit messages and Git metadata contain no internal issue/PR IDs or URLs, internal repository paths, secrets or private evidence paths; the tree must match the audited internal working content at the declared sync point. History sanitization never scrubs tracked content: issue references embedded in source comments are separate content-hygiene work in the working repository, needing their own audited change before export. Record the public-to-internal mapping privately in ignored release evidence.

Never push internal working history to GitHub. Preserve existing public history unless an explicitly approved rewrite applies. Fork/rewrite of an existing public branch requires a backup, tree verification and a lease-protected force push. Release publication and closing a tracked task remain explicit Product Owner decisions. GitHub Actions must verify first-party code and external pull requests; a workflow file alone is not enforcement, and missing CI coverage must be reported rather than claimed.

## Acceptance targets

Beta runtime acceptance requires separately tested Windows 10/11 and one verified game build/DLC set; Linux experimental and Linux/macOS tool verification cannot be inferred. RoadBuilder Luau plus BusLine TS, arbitrary valid roads, simulation, UI presets, cross-mod integration and save/reload are required and unproven until executed.

MCP is local, authenticated and explicitly enabled; use a designated sandbox and ask for an existing region or create one after preparation approval. Unknown SP/MP context blocks mutation; multiplayer needs separate scope. Preserve results by default; deletion is explicit. Background semantic interaction must not steal focus/input. Computer Use is only independent verification in an autonomy run, never the primary automation. Region-copy tests do not protect against already-authorized external effects.

Every implementation has an independent nonauthor audit before acceptance. All applicable `MUST` findings must be fixed or carry an explicit Product Owner exception; every `SHOULD` finding must be fixed, deferred with accepted rationale/owner/re-evaluation trigger, or rejected with evidence. No open finding is silent. Audit negotiation and disposition are defined in [contracts](contracts.md).
