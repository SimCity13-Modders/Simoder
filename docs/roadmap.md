# Simoder Roadmap

Beta scope update, 25 October 2026:
[script API extensions](architecture/beta-script-extensions.md) are a required
functional stream. They cover PreHook/PostHook, OverrideFunction, GetFunction,
GetReturn, custom events, user-approved controlled references/proxies between mods,
DelayedCalls with two clocks, Utils and localization with explicit fallbacks.
The document contains the H-001–H-014 decision register, the implementation plan and
the acceptance criteria. This extends the Beta goal without automatically changing the
scope of ongoing U4/U5 work or claiming that those APIs are ready. The new synchronous
cross-VM mechanism requires an isolated PoC and an independent audit before production
implementation. The other dated statuses below keep their historical scope.

Reference state: **15 October 2026.**

The goal is a public Beta covering the loader, the required `base`, OpenSCP/ModStudio,
optional DevTools and a documented mod authoring and testing process. The roadmap
organizes agreed goals and dependencies. It is not approval to implement, publish,
change permissions or start all the listed work.

We do not set release dates before qualifying the key game-engine capabilities.
Progress is measured by closed criteria, evidence, audit and human acceptance.

## Current state

| Area | State |
| --- | --- |
| Refactor and repository separation | Many sub-stages accepted; further integration and verification remain part of the plan. |
| U1 — runtime foundation | Implemented and accepted after the R21 audit; checkpoint `97e5d66`. |
| U2a — shared DLL/base/SDK contract | Current stage; preparation and independent audit have been approved. |
| U3 — Base in Luau | U3 update: 19 October 2026; the remaining original entries keep the reference state of 15 October 2026. Qualification of the isolated [U3 host profile](architecture/u3-host-profile.md): Core 41, SDK 5, full DevTools 13, both complete installation packages, eight clone checks and the final evidence stage have independently confirmed PASS. The final whole-U3 review, checkpoints/rebind and explicit user acceptance of all of U3 remain open; this is not game qualification or production deployment. |
| `base` manager architecture | Agreed; it does not imply implemented managers, tasks or cross-VM transport. |
| Native MCP as a DevTool mod | Architecture accepted; migration of the existing implementation remains to be done. |
| OpenSCP upstream pull request 7 | Parked pending an upstream owner decision. |
| Public Beta | Goal; not currently ready for release. |

U1 provides the internal ownership, generation, permission, stop and dispatch
mechanisms. It is not a public SDK, a ready `base`, a production authentication
provider or confirmation that the full MCP migration works in a real game.

## Responsibility boundaries

| Component | Target responsibility |
| --- | --- |
| Simoder | One integrated x86 `d3d9.dll`: verified low-level operations, identity/permission/thread/lifetime enforcement. |
| Simoder-Base | Entirely original Luau: semantic APIs, manager singletons, mod-bound facades, tasks, events, UI and mod cooperation. |
| Simoder-SDK | Canonical declarations and documentation for public contracts, plus conformance tests against the implementation. |
| DevTools | Optional developer mods. MCP owns the protocol, transport and tool catalogue; REA remains a separate host tool. |
| OpenSCP / ModStudio | `.package` conversion, resource inspection and mod project editing, following upstream rules. |
| Workspace / Authoring | Environment assembly, external compilers, builds and IDE integrations; workstation tools do not become game-installation dependencies. |

Native mod DLLs are a separate trust category and have no script sandbox isolation.
An optional DLL mod does not change the single-loader-library principle.

## Main implementation path

```mermaid
flowchart LR
    U1[U1: accepted foundation] --> U2a[U2a: contracts and audit]
    U2a --> U2b[U2b: native modules]
    U2b --> U3[U3: Base in Luau]
    U3 --> U4[U4: native MCP]
    U4 --> U5[U5: installation and cutover]
    U5 --> U6[U6: in-game qualification]
    U6 --> B[Full Beta criteria]
    F[Mod format, resources, OpenSCP, UI, languages] --> B
    D[Documentation, workspace, CI/CD and updates] --> B
    B --> S[Beta Stabilization: NO Legacy and full audit]
    S --> RC[Release Candidate: feature freeze and regressions]
    RC --> G[GitHub and public Beta]
```

Stages U2–U6 describe the foundation and MCP migration. They alone do not cover the
Beta scope: the functional streams described below must also meet their acceptance
criteria. Parallel work requires separately approved scope and file owners.

### U2a — shared DLL/base/SDK contract

- Verify the current VM, scheduler, lifecycle and safe operation-execution sites.
- Resolve where the authoritative `base` lives and the transport between isolated VMs.
- Define mod-bound facades, snapshots, tasks, callbacks, `await` and their cleanup.
- Agree caller identity, generations, permission revocation and region/city context expiry.
- Define the dependency graph and the behavior of critical and optional modules.
- Fit the minimal ABI to these requirements without copying Core into mods.

**Completion condition:** a coherent contract, a map of existing capabilities and gaps,
conformance/negative cases, independent audit and explicit acceptance before implementation.

### U2b — native module contract and support

- Implement the approved ABI, owner registration, prepare/admit/stop/drain and error handling.
- Enforce DLL trust, x86 architecture, versions, integrity and safe dependency resolution.
- Verify path/dependency replacement, incompatible exports, reload and retention of executing code.
- Use synthetic test DLLs; do not add an MCP server or new game operations yet.

**Completion condition:** positive and negative tests, preserved U1 regressions,
audit and acceptance. A missing ready `base` or authorization provider must not be
bypassed by a production test switch.

### U3 — Base implementation in Luau

- Create the proper package/repository and an original singleton manager registry.
- Provide local mod facades without shared mutable globals or cross-VM pointers.
- Implement tasks, events, snapshots, context propagation and proper callback scheduling.
- Provide automatic generation cleanup, stale-handle invalidation and controlled startup/rollback.
- Tie SDK declarations, documentation and examples to actual behavior.

**Completion condition:** API and isolation conformance evidence, reload and dependency-failure
tests, audit and acceptance. Coverage of individual game domains grows in separate
sub-stages; the existence of a registry does not mean a complete game API.

### U4 — migrate the existing MCP into a DevTool mod

- Move MCP responsibility into an optional native mod that uses `base` and the proper DLL primitives.
- Preserve and verify existing tools, their schemas, results and limits.
- Provide a singleton, game-bound lifecycle and no callable MCP when the game is off.
- Qualify authentication, agent consent, access revocation and client interoperability.
- MCP transport selection: [ADR 0003](architecture/decisions/0003-mcp-transport-selection.md) — loopback HTTP now (the only implemented transport); CLI after ModSettings, Hybrid later (proposed, not implemented).
- Expose address/port configuration; non-loopback listening requires explicit opt-in, TLS and separate security evidence.
- Agree tool-catalogue extensibility through mods while enforcing their identity and permissions.

**Completion condition:** a documented compatibility matrix for existing tools,
transport and client qualification, dependency/size measurements and audit. A schema
test does not replace confirmation of the operation result in the game. The extension
interface requires its own contract; it must not bypass authorization.

### U5 — packaging, installation and cutover to the new architecture

- Separate installable mods from host tools and optional authoring tooling.
- Keep external compiler support without bundling compilers into the loader, MCP or OpenSCP.
- Provide the required `base` bootstrap: a missing dependency forces a visible console and an installation process with user consent.
- Switch client configuration and packages only after compatibility is confirmed.
- Remove superseded executable MCP/DevBridge service paths and offline bootstrap; do not keep a hidden fallback.

**Completion condition:** installation, uninstallation, update and recovery work in a
controlled environment; authoring loses no functionality; old and new servers do not
run in parallel. Active configuration requires the proper consent.

### U6 — real-game qualification and MCP autonomy

- Confirm menu/city, background operation, reload, close, restart and game failure.
- Run tool tests in the selected SinglePlayer sandbox, preserving results and save copies.
- Enforce SP/MP detection; do not assume Multiplayer region restoration is possible.
- Verify the real backup, restore and region reload procedure.
- Perform a clean-game installation and documentation walkthrough, including MCP client connection.

**Completion condition:** repeatable evidence of operation with exactly identified game
and component versions. Sandbox removal and full dumps require separate consent.
The EA App allows one game instance — CI and agents must reserve the same resource.

## Parallel streams required for Beta

| Stream | Scope and completion criterion | Main dependencies |
| --- | --- | --- |
| Mod format and resources | Readable format, vanilla references and separate changes; standard `.png`/`.glb` assets; verified addition of new resources, not just value overrides. | Engine discovery, DLL, SDK, OpenSCP. |
| `.package` conversion | Multi-mod diff against the correct vanilla, conflict selection and field editing before export; export to `SimCity/mods` and a prompt to enable; authoring project outside published content. | Format, references, upstream-compatible OpenSCP. |
| Conversion completeness | Representative mods: overrides, new behavior, new assets and conflicts. Every format/type allowed for export must have working loader support. | Category inventory and in-game tests. |
| ModStudio and reloading | `SimCity/mods` by default, other locations too; editing while the game runs; manual reload and HotReload/FileWatcher; override without reloading the region where technically safe; game-UI refresh after a mod change, including data refetch and automatic visual-layer refresh after a file save, including adding and referencing images. | Loader, resource API, shared queue and state versioning, UI contract and safe reconstruction/invalidation of views and visual resources. |
| Conflicts and profiles | Fast load ordering and selective choice of changes; shared game and ModStudio configuration; default profiles and region-bound sets. | `base`, format, synchronization and explicit conflict resolution. |
| Save compatibility | Exact content versions and identifiers in region snapshots; missing-dependency blocking; approved copy-based migration, backup and verified rollback. | Content catalogue, profiles, restore qualification. |
| Luau, JavaScript and TypeScript | Complete documented APIs; qualification of the JS engine and TS → JS compilation without installing Node.js. | SDK, `base`, isolation and DLL size measurements. |
| Mod UI and configuration | Compositional UI API; mod section in the three game menus and region settings; mod configuration through API; replacement and removal of the overlay from production Beta. | Verified UI primitives, `base`, interaction tests through MCP. |
| Mod cooperation | Explicit dependency discovery and integration registration, e.g. BusLine in RoadBuilder; no impersonation by passing another mod's facade. | Identity, managers and cooperation contract in `base`. |
| Security and diagnostics | Required/optional permissions, restricted mode, separate DLL trust, generation-based DEV/REGULAR error isolation; bounded default diagnostics, full dump only with separate consent. | DLL, `base`, MCP, denial and access-revocation tests. |
| Updates | Simoder/mod versioning, abstract updater and GitHub adapter for Beta; system credential store; publisher signature independent of source trust. | Manifests, trust, update/rollback procedure and region validation. |
| Workspace, examples and documentation | Separate CLI composing the environment from artifacts or dev sources, simple cloneable templates, working DevTools and authoring; indexed APIs/skills and declaration-to-code conformance. | Extracted repositories, pinned versions and canonical SDK. |

We do not export unchanged EA assets. Vanilla resources are references.
Conversion that cannot be done under this restriction ends with a clear refusal;
that exclusion alone does not block Beta. It is not a waiver from building the
reference mechanism or supporting technically supported mod categories.

Complete UI APIs, arbitrary roads/procedural assets, a JS sandbox and region
restoration require engine evidence. They are not ready merely because they appear
in the roadmap.

## Acceptance demonstrator: RoadBuilder + BusLine

This is an integration test of the whole ecosystem, not a separate UI demo:

1. The agent creates RoadBuilder in Luau and the BusLine integration in TS/JS through public APIs.
2. The mod generates a custom road: lanes, directions, widths, speeds and surroundings.
3. It uses new models/textures and cooperating UI extensions.
4. MCP confirms interactions, construction, preset saving and actual road use by the simulation.
5. Save and reload preserve the required resources, versions and configuration.
6. Changes and disable/reload have documented effects and safe limits.

### UI HotReload acceptance criterion

HotReload covers not only mod code and data, but also the observable game UI. After a
change is accepted and a file is saved, the following are required:

- refetch current data used by the view, without leaving an old snapshot looking current;
- refresh the view structure and state without restarting the game, and where a verified engine contract requires it, without reloading the region;
- reload changed styles, layouts, materials and other visual elements in a Vite + React-like model: saving a file triggers a change visible in the running UI;
- add a new image/texture, load it correctly and use it by reference in the UI or mod resource;
- an explicit refresh result and safe fallback: an error, unsupported type or stale reference must not leave a partially applied view or corrupt the active generation.

The scope does not mean unconditional refresh of any state copied by the game. Every such
boundary must be detectable, documented and verified; if safe refresh requires rebuilding
a specific panel or object, HotReload must perform that rebuild or explicitly report the
limitation.

The agent works autonomously through MCP after receiving the proper consent. Unnecessary
player intervention is a run blocker. Computer Use may independently confirm the result,
but does not replace missing MCP tools. Human audit also evaluates mod quality and runtime
problems missed by the agent.

## Infrastructure and public release

To close the Beta scope we use a private working repository and a runner on the same
computer as the game. Published main-channel artifacts and the ability to build a dev
version from sources must form a reproducible workspace. After the environment is set up,
ordinary work must be possible offline; installation and updates may require network access.

Before public Beta:

- finish and accept the repository refactor and regressions;
- close all mandatory Beta functionality and blockers;
- prepare signed manifests, publisher trust and secure updates;
- verify CI/artifact/Release limits and distribution size, without Git LFS;
- reproduce a clean workspace and installation following the documentation;
- move the stable workflow to GitHub/GitHub Actions and verify it there;
- provide automatic PR review while keeping local audit and explicit L2/L3 acceptance;
- publish versioned APIs, formats, examples, native-mod instructions and environment requirements.

Windows is the game/runtime target platform; supported configurations require real tests.
Proton/Linux remains a separate experimental qualification. The private SimCity Launch Fix
is not part of the public distribution.

**Public Beta starts the API and format compatibility commitment.**
The prototype/alpha does not need to maintain migrations for obsolete formats, but that
does not waive current validation, security or save protection.

## Beta Stabilization / Legacy Elimination and Release Candidate

Agreement of 17 October 2026: cleanup runs in every migration stage; superseded code is
removed in the stage that takes over its responsibility. Temporary remnants require the
owner, reason and removal stage to be recorded in ignored investigation evidence.

After the scope **and the implementation of required Beta functionality** are confirmed,
before creating a Release Candidate we perform a consolidated cleanup and an independent
full audit: DRY/SOLID, repository boundaries, dead code, security, lifecycle, dependencies,
configurations, documentation and actual distribution contents.

**Strictly NO Legacy is a condition for entering RC.** Merely disabling an old path with a
flag or removing it from the package is not enough. U3 does not close this gate for U4/U5
or for overlay replacement. The detailed scope and classification rules are defined in the
[release hygiene contract](architecture/release-hygiene.md).

After the audit and acceptance we freeze RC features and run the full regression, clean
installation and autonomy demonstrator against the exact candidate. Material fixes require
appropriate tests, another independent audit and updated evidence. Publication still
requires separate authorization; parked work is not unblocked.

## Beta completion gate

- [ ] U2a–U6 have the required evidence, audits and acceptance; no hidden old MCP architecture fallback remains.
- [ ] Before RC, Beta Stabilization / Legacy Elimination is closed: Strictly NO Legacy and an independent full audit of the exact source set, dependencies and distribution, with the required human acceptance.
- [ ] The exact Release Candidate after feature freeze passed regressions; material fixes have current tests and independent audit.
- [ ] The required `base`, Luau/JS/TS scripts and native DLLs have working SDK-conformant contracts.
- [ ] OpenSCP/ModStudio, conversion, new resources, UI, HotReload, conflicts and profiles meet the described criteria.
- [ ] Region versioning, dependencies, backup and proper migration/rollback procedures are verified.
- [ ] RoadBuilder + BusLine pass the autonomy, simulation and save/load test.
- [ ] Clean installation, workspace, documentation, diagnostics, consent and updates pass qualification.
- [ ] GitHub/Actions and public artifacts have confirmed integrity and the proper distribution scope.
- [ ] The project owner explicitly accepts the release; publication has separate authorization.

## Roadmap maintenance

After every accepted stage we update the status and the evidence link. We do not check
off an item based on a build, API declaration or synthetic test alone. Scope and schedule
changes remain explicit decisions; audits and raw evidence are kept in ignored investigation
evidence, and the maintained plan is in this document.

Source documents: [repository ownership](architecture/repository-ownership.md),
[Base architecture](architecture/base.md), [MCP migration](architecture/mcp-devtool.md),
[U1 foundation](architecture/runtime-foundation.md),
[compatibility](architecture/compatibility.md).

## Beta crash handler and extended diagnostics

Additional required Beta scope: a crash window with a report, call stack, sensitive-data
redaction and buttons to copy the report and open the report/log directories. Extend logging
with verified engine channels (including stderr, if used) and the frontend/engine bridge.

[Diagnostics scope, decisions and plan](architecture/crash-diagnostics.md). Separate discovery
will compare a variant without an additional EXE against a helper process; an exception to the
DLL distribution rule is not yet approved. Plan a separate audited stage before U6
qualification, and include diagnostic requirements in U3 planning already. The Beta gate
covers tests of the crash window, stacks, data redaction and logging channels.
