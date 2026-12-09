# AI engineering operating standard

Version: 1.1. Scope: Simoder ecosystem. This documentation package is authorized independently of the proposed product architecture. Explicit human acceptance records govern the approved architecture and task scope. A proposal alone does not authorize implementation or activation of changed instructions. English is canonical; communicate with this user in Polish.

Start with [policy](policy.md), then load only the relevant skill. Skills are in [the canonical project skill directory](../../../.dsh/skills/); repository-local `.agents/` and `.codex/` trees are consumer projections and must not be edited as source. Canonical Codex roles are in [the role payload](codex-agents/); consumer .codex/agents copies are projections. These files do not grant OS permissions, register external services or implement the future CI acceptance verifier.

| Task | Skill | Role |
| --- | --- | --- |
| Scope/risk/acceptance and orchestration | simoder-engineering | simoder-coordinator |
| Evidence-based discovery | simoder-discovery | simoder-explorer |
| Native ABI/hook uncertainty | simoder-reverse-engineering | Existing REA when verified, otherwise simoder-researcher |
| Authorized bounded implementation | simoder-implementation | simoder-worker |
| Independent review | simoder-audit | simoder-auditor and simoder-security-auditor |
| Game acceptance through MCP | simoder-runtime-validation | simoder-runtime-tester |
| Maintain targeted documentation | simoder-knowledge | simoder-documentation |
| Exact state transfer | simoder-handoff | coordinator/recipient |

Read [delegation](delegation.md) for existing specialists such as REA, [audit scopes](audit-scopes.md) for evidence obligations, [definition of done](definition-of-done.md) for blocking MUST vs non-blocking SHOULD quality gates and Stop-Line criteria, [lifecycle](lifecycle.md) for gates and [contracts](contracts.md) for records. [Repository boundaries](repository-boundaries.md) prevent changing runtime/tool ownership accidentally. [Provider qualification](providers.md) distinguishes discoverable configuration from tested behavior. [Controls](controls.md) records what is currently enforceable.

Typical invocation: `Use $simoder-engineering for this task; delegate native ABI discovery to an available REA specialist and request independent audit before human acceptance.` No model override is required.

Project-scoped discovery does not automatically install these files into sibling repositories. From a sibling, explicitly supply this directory and its own applicable policies. Future workspace composition can install compatible copies through SAFE_ADD after approval. Do not overwrite sibling instructions.


Version 1.1 uses approved LARGE stage boundaries (for example U4/U5): one living STATUS/decisions, one final REPORT and independent final audit. Smaller labels remain task/test IDs. See lifecycle/contracts for early approved local validation, runner reuse, changed-effect pre-review and final human acceptance. Public API/architecture/user documentation updates at every size.
