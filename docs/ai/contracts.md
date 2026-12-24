# Stage, handoff, audit and report contracts

Version: 1.2. Procedural Markdown contracts, not machine-enforced schemas. Scale records to actual risk; populated private evidence belongs in ignored investigation evidence for the stage. No secrets or full transcript dumps.

## Living STATUS and decisions

One STATUS/decisions record per approved LARGE stage (for example U4/U5): goal, scope/allowed paths, baseline and relevant dirty-work disposition, risk/criteria, authorization references, current phase, ownership, completed/remaining work, check results/evidence, blockers and next action. Include toolchain/profile/dependency identity and resource/budget limits where relevant. Use small labels as task/test IDs in this record; do not create mandatory microplans or acceptance dossiers per function/fix/commit.

Decisions retain stable IDs, statement/rationale, proposed/accepted/superseded/unresolved status, material consequences and actual approval reference. Requirements trace to implementation, executed evidence, findings and stage acceptance. Agent recommendations are not human decisions; record answers to `grill-me` questions and manual Product Owner checks here.

## Handoff

An ordinary delegate handoff is a message with goal, ownership/allowed paths, current evidence and next action. Add baseline, existing work, criteria, permitted effects, resources/budget, unavailable tools and stop conditions only as relevant to safe execution. No mandatory new file. Receiver verifies current state/permissions; a message transfers neither credentials nor authority. Durable resumption state stays in the stage STATUS.

## Final audit and finding registry

One independent final audit per LARGE stage (and a proportionate independent audit for every implementation) records auditor identity/independence, applicable scopes, exact baseline/candidate content, actual source/diff/tests reviewed, findings, verdict `PASS`/`FAIL`/`BLOCKED`, limitations and unverified checks. One nonauthor may cover all competent scopes; additional specialists only when needed. Protected instruction changes require independent `AUD-SECURITY` and `AUD-KNOWLEDGE` validation. Re-audit substantive fix diffs, results and affected integration, retaining unchanged evidence; no numbered dossier per routine revision.

Keep one current finding registry with stable IDs, scope/severity/location, evidence, failure scenario/impact, confidence, remediation/disposition, status and verification. The independent auditor owns the registry, verdict and classification; implementers and the Orchestrator may add their response/evidence but must not rewrite auditor findings or verdicts. Preserve historical raw failures/logs and disposition history. A required case failure keeps the overall batch `FAIL`; unavailable/unexecuted checks remain `NOT_RUN`/`BLOCKED`. Compact machine evidence may store exact inputs/source/image identities, commands, outcomes and links to raw logs; no parallel canonical JSON final report.

## Finding negotiation and disposition

An implementer may contest a finding, but must supply concrete counterevidence rather than preference: the rule or contract, code/evidence that satisfies it, measurements, tests or an approved justification. The auditor re-evaluates and records `MUST` or `SHOULD` classification and validity. The auditor cannot waive a `MUST`; the implementer cannot approve their own exception.

Every finding has exactly one final disposition:

| Disposition | Meaning | Required authority |
| --- | --- | --- |
| `FIXED` | The candidate now satisfies the rule and the fix was verified. | Auditor verification. |
| `DEFERRED` | The finding is accepted as temporary technical/product debt with rationale, owner and re-evaluation trigger. | For `SHOULD`: auditor and Orchestrator. For `MUST`: explicit Product Owner exception. |
| `REJECTED` | The finding is invalid or no longer applies, with evidence. | Auditor decision. |

An unresolved technical dispute goes to the Orchestrator; if the Orchestrator authored the audited scope, it goes to a nonauthor independent auditor or the Product Owner. An unresolved scope, product or `MUST` exception decision goes to the Product Owner. The disagreement and decision are recorded in the registry. Reviewing a finding is not permission to edit the audited implementation.

## Human acceptance and exceptions

When human acceptance is explicitly requested or otherwise required, bind it to stage/criteria, independent audit, reviewed content, decision and date. Record in the stage STATUS or REPORT; no separate mandatory dossier. Manual verification requested from the Product Owner is recorded with steps, observed result and date; until then it is `NOT_RUN`. Transcript consent is procedural evidence until a protected verifier exists; do not fabricate hashes as human signatures or claim CI verification. A user action request authorizes its specific semantic change, not unrelated effects or self-issued final acceptance.

Exceptions record affected rule, rationale/evidence, exact scope, owner/authorized approver, expiry when relevant and approval reference. No exception bypasses higher restrictions or permits author self-approval. Relevant debt keeps identity, impact, owner, resolution conditions and status; do not expand work to unrelated debt.

## Final REPORT

One current final REPORT per LARGE stage: identity/outcome; approved scope/criteria; changes and baseline/final content; actual checks/coverage; findings/disposition; blockers/risks; assumptions/dependencies/environment; evidence links; remaining work and `NOT_RUN`. Keep implementation completeness, verification, human acceptance and release authorization distinct. Do not duplicate verbose histories per minor step; preserve original raw evidence and prior records rather than deleting them to fit this format. Routine smaller work uses proportionate existing records and normal documentation updates.

## Release mapping

For an approved GitHub release, the ignored release-mapping record for the branch keeps the public commit(s), internal working-repository source commit(s), tree hashes, audit reference, sanitization check result and publication decision. Public commit messages and Git metadata carry only the technical change, never internal task references/links, internal repository paths, secrets or private evidence paths. Sanitization transforms messages/metadata, not tracked content; content hygiene is a separate audited change. The mapping is private evidence, not a maintained document or public commit artifact.
