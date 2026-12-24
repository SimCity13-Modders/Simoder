# AI engineering operating standard

Version: 1.2. Scope: Simoder ecosystem. This documentation package is authorized independently of the proposed product architecture. Explicit Product Owner acceptance records govern the approved architecture and task scope. A proposal alone does not authorize implementation or activation of changed instructions. English is canonical; communicate with this user in Polish.

Start with [policy](policy.md), then load only the relevant skill. Skills live in the canonical `skills/` tree of the `Simoder-Engineering` repository; the DeepSeek Harness `simcity-ecosystem` bundle provides the canonical agent roles. The repository-local `.agents/` and `.codex/` trees and `docs/ai/codex-agents/` are legacy Codex projections kept for reference; do not edit them as source or treat them as current DSH definitions. These files do not grant OS permissions, register external services or implement the future CI acceptance verifier.

| Task | Skill | DSH role |
| --- | --- | --- |
| Scope, risk, Product Owner interaction and team orchestration | simoder-engineering | `simoder` (Orchestrator) |
| Module ownership and justified exceptions | simoder-ecosystem-boundaries | Orchestrator and all implementers |
| Host/runtime low-level implementation | simoder-implementation | `simoder-rust` |
| Bridge, APIs and mod-facing UI implementation | simoder-implementation | `simoder-base` |
| Specific mods and developer tools | simoder-implementation | `simoder-devtools` |
| Evidence-based discovery | simoder-discovery | `simoder-explorer` |
| Native ABI/hook uncertainty | simoder-reverse-engineering | Existing REA when verified, otherwise `simoder-researcher` |
| Independent review | simoder-audit | `simoder-auditor` and `simoder-security-auditor` |
| Game acceptance through MCP | simoder-runtime-validation | `simoder-runtime-tester` |
| Maintain targeted documentation | simoder-knowledge | `simoder-documentation` |
| Exact state transfer | simoder-handoff | Orchestrator/recipient |
| Internal repository → GitHub release sanitization | simoder-release-hygiene | Orchestrator |

Read [delegation](delegation.md) for existing specialists such as REA, [audit scopes](audit-scopes.md) for evidence obligations, [definition of done](definition-of-done.md) for blocking `MUST` versus dispositioned `SHOULD` gates and Stop-Line criteria, [lifecycle](lifecycle.md) for gates, [contracts](contracts.md) for records and [repository boundaries](repository-boundaries.md) for module ownership and release separation. [Provider qualification](providers.md) distinguishes discoverable configuration from tested behavior. [Controls](controls.md) records what is currently enforceable.

Typical invocation: `Use the Simoder Orchestrator preset for this task; delegate module work to the owning specialist and request an independent audit before acceptance.` Use `/grill-me` when material ambiguity remains and `/learn` after a milestone to turn recurring failures into durable rules. No model override is required.

Canonical agent instructions and tooling (skills, presets, bundle, `AGENTS.md`, DoD, shared policy, commands) are protected configuration: changing them requires explicit Product Owner approval of the proposed content plus independent security/knowledge validation. A `/learn` run or generated command follow-up may propose such changes but cannot self-approve, publish or commit them.

Project-scoped discovery does not automatically install these files into sibling repositories. From a sibling, explicitly supply this directory and its own applicable policies. Future workspace composition can install compatible copies through SAFE_ADD after approval. Do not overwrite sibling instructions.

Version 1.2 uses approved LARGE stage boundaries (for example U4/U5): one living STATUS/decisions, one final REPORT and an independent final audit. Smaller labels remain task/test IDs. Every implementation receives a nonauthor audit; all `MUST` findings must be fixed or explicitly excepted by the Product Owner, and every `SHOULD` must be fixed, deferred with accepted rationale/owner/re-trigger, or rejected with evidence. See lifecycle/contracts for early approved local validation, runner reuse, changed-effect pre-review and the Product Owner's decision/manual-verification role.
