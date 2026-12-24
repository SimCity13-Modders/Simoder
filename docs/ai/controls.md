# Control and enforcement register

Version: 1.2. Snapshot for documentation package; no protected acceptance verifier/CI implementation supplied.

| ID | Control | Current mechanism | Enforcement/verification |
| --- | --- | --- | --- |
| CTL-001 | Scope and dirty-work preservation | Human instruction plus agent procedure | AGENT_ENFORCED; per-task inspection needed |
| CTL-002 | OS/files/network restrictions | Host sandbox and tool approvals | Provider-native; actual session boundary only; don't infer alternate tool coverage |
| CTL-003 | Independent nonauthor audit and finding disposition | Separate role, finding registry and evidence | AGENT_ENFORCED; role alone not isolation; `MUST` fixed or Product Owner exception, every `SHOULD` dispositioned |
| CTL-004 | Product Owner decisions and manual verification | Explicit human/Product Owner message tied to reviewed content | Procedural currently; cryptographic local/CI verifier NOT_IMPLEMENTED |
| CTL-005 | Same-content rebase mapping | Compare task-owned final content to audited baseline | Procedure; automated protected verifier NOT_IMPLEMENTED |
| CTL-006 | API/runtime safety | Source/tests and approved sandbox tests | Scope-specific results only; not established by docs |
| CTL-007 | Instruction provenance | Approve exact external instruction content | AGENT_ENFORCED; no automatic trusted-document parser |
| CTL-008 | Knowledge links/skill syntax | Bundled skill validator and package inspection | Structural validation only; semantic audit separate |
| CTL-009 | Internal/GitHub release separation | Internal working repository, sanitized public feature commits, private mapping in ignored release evidence | PROCEDURE; no automated export verifier supplied; explicit publication/rewrite consent required |
| CTL-010 | GitHub Actions for first-party and external PR verification | Required repository workflow | NOT_IMPLEMENTED in this instruction change; workflow presence alone is not enforcement |
| CTL-011 | Protected instruction/agent-configuration changes | Explicit Product Owner approval of proposed content plus independent security/knowledge validation | AGENT_ENFORCED; `/learn` and command follow-ups may only propose; no self-approval or automatic publication |

Required unresolved deterministic controls must block claims of verified enforcement; do not disable the test or relabel missing control PASS. Reporting these gaps is compatible with using the procedural standard now.


Stage-scale records and runner reuse are procedures under [lifecycle](lifecycle.md), not new enforcement or authority. Exact executed content and actual failures/`NOT_RUN` remain visible. Protected instruction updates require independent security and knowledge validation; record any required Product Owner acceptance separately.
