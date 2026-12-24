# MCP DevTool architecture

Status: architecture accepted by the user on 2026-10-15. Implementation and runtime acceptance remain separate. Decision records: [ADR 0001](decisions/0001-mcp-native-devtool.md) and [ADR 0011](decisions/0011-mcp-automation-production-surface.md).

The [U1 internal foundation](runtime-foundation.md) implements generic ownership,
closed admission and window routing. It does not deploy the native MCP mod or
qualify the network/authentication and installed-game paths described here.

## Ownership

The production Simoder core remains one integrated x86 `d3d9.dll`. MCP is a separately installed, explicitly trusted native DevTool mod DLL and a supported production capability; it is not linked into the core and is not a mandatory companion for single-player use. It owns the MCP protocol, transport and tool registry. No MCP/DevTools executable or always-running bootstrap server belongs in the game payload. The production core nevertheless ships the generic automation host surface (semantic table v7, game-operation router, frame capture, consent store, automation scope), so installing and trusting the MCP mod on a release build requires no special Simoder rebuild.

[ADR 0011](decisions/0011-mcp-automation-production-surface.md) records this as an explicit release-surface exception: the generic automation host is product functionality compiled into every build, while the MCP protocol, transport, tool registry and native mod remain an optional DevTools repository.

Simoder supplies generic low-level lifecycle, resource ownership, grants and validated game-operation primitives. `base` remains entirely Luau and supplies public, project-authored facades, lifecycle events and service management. Facades such as `GameManager` describe our abstraction, not published EA source or an assertion that such a Lua class exists in SimCity. No EA code or assets are required in this public API.

The host publishes the semantic host table (`SdSemanticHostApiV2`) at `version = 7` in every
build, including the production x86 `d3d9.dll`. The table carries the baseline callbacks plus
the v4-era game-thread global authoring-mod toggle and read-only
loader snapshot (`eval_ui_js`, `log_message`, `list_mod_tools`,
`invoke_mod_tool`, `set_mod_enabled`, `runtime_snapshot`,
`install_debug_tool_overlay`). A toggle acknowledges the persisted global
setting; region overrides and asynchronous VM initialization determine its
effective behavior. The snapshot reports package state, available scheduler
generations, and script reload progress and errors separately; its component
observations are current but not atomic. A queued action that times out before
starting is canceled; after it starts, a timeout reports an unknown outcome and
must not be automatically retried.

The layout carries optional v6 (`game_operation`) and v7 (`scoped_game_operation`) callback slots
after the baseline fields; this host publishes `version = 7` and populates both callbacks in every
build. `version = 6` is not published by this host, and earlier captures are not retained by the
table. The `game_operation` callback admits named operations
and owns the EAWebKit router; it reuses the bounded owning-thread queue and
returns a refusal for operations that lack a qualified seam or mutation scope.
`scoped_game_operation` adds the owner-bound front-end/status entry. The production DLL includes
this host automation surface, so an installed and trusted MCP DevTool mod negotiates v7 out of
the box; no diagnostic rebuild is required. This is not an authorization: the strict `automation`
scope, owner/client grant, consent store and per-request admission checks still decide every
operation (see below). Every build logs the advertised route catalogue at startup
(`simoder.mcp.probe`, semantic ABI version included) so a live MCP tool catalog can be checked
against the host's own claim. The native module
lifecycle ABI remains v2. See
[the request dispatcher](../../crates/simoder-d3d9/src/game_operations.rs)
and [the host table](../../crates/simoder-d3d9/src/win32_semantic_abi.rs).

The client sends only the members its named operation declares. The host still tolerates an
explicit `null` for an unused member and removes it before the typed decode, but no current client
emits one: the request surface is exactly the declared fields of each operation. `regions` and
`region-details` are plain EAWebKit data queries, so they also work before a city is loaded; those
two routes are the source of the `(regionId, cityId, cityUid)` tuple that an exact sandbox scope
declares or a sandbox-class target resolves. The world inspection routes (`world-units`,
`world-unit`, `zone-lots`, `unit-snapshot`, `get-build-tools`) require a finalized active city and
refuse earlier instead of returning an empty listing.

The built-in MCP tools `simcity_get_world_units`, `simcity_get_world_unit` and
`simcity_get_build_tools` cover the published world inspection surface;
`zone-lots` and `unit-snapshot` are host routes with no dedicated MCP tool. Per-tool
purpose, grant, route/op and live state are maintained in the separate MCP DevTool repository
([Simoder-MCP](https://github.com/SimCity13-Modders/Simoder-MCP): `docs/capability-status.md`
and `docs/tool-inventory.md`).

The `capabilities` reply carries the negotiated operation contract
(`contractVersion: 1`), the unchanged module lifecycle ABI (`moduleLifecycleAbi: 2`) and one
`operations` entry per catalogued operation with `ready` and a concrete `reason` when it is not
ready (`sandbox-unconfigured`, `renderer-not-observed`, `missing-interaction-seam`,
`missing-execution-scope`). A client that does not see a contract version it understands must treat
every owner-bound operation as unavailable instead of dispatching into an unnegotiated surface; the
MCP client enforces that and reports the version it found.

Typed world requests (`build-road`, `assign-zone`, `place-building`) and gestures (`click`, `drag`)
are part of the same owner-bound callback. Admission validates the request before any seam is
consulted: world points must be finite ground-plane coordinates, a gesture must carry a canonical
renderer `captureId` and normalized `0..=1` coordinates, and the interaction step count is bounded.
No build has a qualified background interaction seam yet, so those operations are refused with
`Simoder has no qualified background interaction seam for world mutation` and the ABI result
`CapabilityUnavailable`. They are never approximated with OS-level input, and a `Denied` result is
reserved for a request outside the caller's Sandbox or shape. The seam that would qualify them is a
game-interaction boundary (screen-position raycast plus the active tool's apply step) and needs the
same version/build/call-site/ABI/thread qualification and fail-closed resolution as every other
entry in the seam catalogue; until then the operation stays visibly unavailable.

A region that a mod declares through `region.toon` is registered in Simoder's region engine
(environment, slot assignment, dimension profile) but not in the game's native region catalog.
`GetRegionDetails/<id>` is answered by the game's own session catalog, so a mod-declared region is
not addressable and cannot be loaded; the router reports that boundary explicitly instead of the
generic native "no result" text. The automation sandbox scope (exact city or `sandboxClass`) admits
only a game-created Sandbox region and a claimed box in it.

`allowPromptOutsideScope` (default `true` once the table is armed; aliases `promptOutsideScope`/
`allow_prompt_outside_scope`) lets an out-of-scope `load-city` ask the user in-game instead of the
immediate scope denial; `promptTimeoutSeconds` (`10..=600`, default `120`) is that prompt's
deadline, and a timeout is a denial. `sandbox: false` or `allowPromptOutsideScope: false` keeps the
immediate denial; sandbox-class scope (S1) and exact in-scope targets need no prompt. The core host
owns the trusted consent state and the `pendingConsent` receipt (`consentId, state, action,
regionId, cityId, cityUid, regionName, cityName, requester, reason, scope, deadlineUnix,
remainingMs, decisionReason, revokedReason`); the Simoder-Base consent service renders the modal
and the host consumes the grant once before dispatch. Denied, timed out, revoked and already-consumed
receipts deny; consent never replaces `session.mutate` or widens the action/commit
re-check. The host admission gate (`admit_load`) and the in-memory `ConsentStore` live in
`crates/simoder-d3d9/src/consent.rs`. `win32_game_operations` wires `LoadCity` (optional
`consentId`) before the router packet: an outside-scope load returns the `pendingConsent` JSON in
the reply buffer with `SdResult::Denied` and reserves no game job; resuming with the `consentId`
consumes an allowed grant once and dispatches the consented target under the existing commit
re-check. The admitted city is recorded in the same store so `save-city`, `return-to-menu` and
`close-game` remain allowed while that consent-loaded city is active even though it is outside the
configured Sandbox: the host sends the admitted `consentedTarget` and the router validates
the active city's `(region, city, cityUid)` against it, while a city the host never admitted (or a
mismatched active city) keeps the configured-Sandbox rejection. The exit active-city read prefers
the native `city_readiness_v1` observation (`RegionID`, active box/city id, `ActiveCityUID`) over
the UI-reported `active_region_id`/`active_city_uid` strings, which are empty inside a loaded city
(the Base UI drops its region context outside the main menu, so the old read logged `city=-/-/-`);
the UI identity is only a region+UID fallback and never supplies the box/city id. The
admission is cleared only by positive evidence that the city was left: a finalized in-game
observation naming a different active city/region, a return-to-menu after the admitted city became
active (including through a `loading` sample), a region change away from the admitted region, mod
reload, or a new/non-consent load dispatch. Observing the admitted region itself — or a
menu region preview while the admitted load is in flight — is never treated as a region change.
An empty or partial observation does not reject the admitted city: `admit_exit` accepts the
all-three-id match and the region+UID fallback when the box/city id is unread, and still forwards
the admitted target when no component has been observed yet
(`reason=consented-active-city-unobserved`), leaving the router's live `requireConsentedTarget`
check — all three live ids plus finalized SinglePlayer city — as the authority that fails closed on
any mismatch. A positively observed mismatching active city is denied at the host
(`reason=active-city-mismatch`, clearing the admission) and falls through to the configured-Sandbox
check; the exit allow/deny line names the complete observed or admitted `region/city/uid` triple.
`win32_ui_sync` feeds the native-first UI phase/identity observations to the consent store on
every sync tick so stale consent is revoked, and the decision lines are logged. The DevTools-MCP
`pendingConsent` flow (`simcity_load_city` accepts an
optional `consentId`, returns `result.pendingConsent` and never auto-retries; retrying with
`consentId` polls, and the host consumes the allowed grant and loads in that same call) is wired.
The Simoder-Base modal bridge (`BaseRuntimeHost` `call_mods_ui_consent` +
`consent::BaseConsentPrompt`) opens and polls the S2 `mods-ui.requestConsent`/`consentStatus`/
`revokeConsents` modal from the Base ticks; allowed/denied/region decisions feed the authoritative
core `ConsentStore`, and orphaned Base prompts are revoked. Prompt names come from validated
`regions`/`region-details` router replies cached by `(regionId, cityId)` (`Region {id}`/`City {id}`
fallback only before the first catalog read), never from MCP text. Live validation of the modal
click-through remains S4; Base-side `consumeConsent`/`observeConsentContext` are not invoked by the
pump (the core store is authoritative).

The v6 capture operation delegates to the always-compiled
[D3D9 adapter](../../crates/simoder-d3d9/src/d3d9_frame.c). The ordinary windowed
device path qualifies a capture route after a successful presentation to the
current game-window binding. The renderer copies the primary back buffer only
for one pending request. It releases its staging surfaces before forwarding
the original presentation, then confirms the result against the same window
generation. The requester encodes the sampled RGB data and returns a PNG with
a capture ID, presentation time and source and output dimensions. A stalled,
unsupported or lost renderer returns `no_frame`, and a minimized game window
reports `no_frame` immediately because it cannot present a new frame. This path
reads GPU contents and never falls back to desktop capture. Runtime qualification
on the production x86 host is recorded in the 2026-12-23 MCP acceptance evidence:
capture returned 960x720 frames for a strict-scope consent-loaded city and for an
8 km Sandbox city. The earlier v6 read-only and capture path is unchanged and
still issues no owner-bound session receipt.

Semantic v7 appends an owner-bound entry for front-end actions and operation
status. The controller lends a nonblocking permission callback for the duration
of the native call. The game-thread check requires the active native owner and
a still-current client authorization revision. The host drops the callback
borrow before returning, including timeout paths. After commit, host-owned
status can record a late engine result without touching the controller borrow.
Handles are generation-safe and scoped to the owner and client registration.
The host guards menu entry and intro skip. It also guards loading, saving,
tool selection, camera movement and exit in the locally configured Sandbox
scope. Every admitted request is rechecked immediately before commit: the
effective scope must still be the one the packet was admitted under (the same
exact city or still the Sandbox class), the native owner and client grant must
still be current, and the router re-derives the game's SinglePlayer mode, phase
and active city identity on the owning thread. In a sandbox-class scope the
router also validates the requested load target, or the active city for the
fixed actions, against native region data (`region.sandbox`, a claimed box, a
matching UID, and a unique load target) before dispatch. A city change,
permission revocation, mod reload or a concurrent request therefore fails at
admission or before commit rather than after a partial mutation.

Simoder owns the region, box and UID scope. The scope comes from one of two
declarations: `SIMODER_AUTOMATION_SANDBOX` on the game process, a JSON object
with positive `regionId`, `cityId` and `cityUid` fields, or a strict `automation`
table in `simoder/config.toon`. The environment variable wins when present, is
always exact-city (so an environment target plus a sandbox-class table resolves
to the environment's exact city), and a present but malformed value grants
nothing instead of falling back to the file. The startup probe reports the
effective scope as `sandbox=configured(env)`, `sandbox=configured(config)`,
`sandbox=class(config)` or `sandbox=unconfigured`.

An exact scope names one claimed box of a game-created Sandbox region:

```toon
automation:
  sandbox: true
  regionId: 6
  cityId: 34
  cityUid: 1026
```

A sandbox-class scope admits any game-side Sandbox city that the router can
validate, without hard-coding its identifiers:

```toon
automation:
  sandbox: true
  sandboxClass: true
```

In this mode a `load-city` request must name the complete
`(regionId, cityId, cityUid)` target; a request without `cityUid` is refused.
This table authorizes in-process game mutations, so it is off by default
(`sandbox: false`), rejects unknown fields instead of warning about them, and an
armed scope must either name all three identifiers or set `sandboxClass: true`
with no identifiers. `sandboxClass` without `sandbox: true` fails the load, and
partial identifiers are always an error. Explicit identifiers take precedence
over `sandboxClass`: a table that names a city keeps the exact-city behaviour
even when the allowance is also set. Enabling either form is an explicit
operator decision on the machine that runs the game; it is the configuration
equivalent of the environment variable, not a preference. The configured scope
authorizes the city mutations plus owner-bound region creation and city claim:
`create-sandbox-region` requires a `sandboxClass`-only scope (explicit
identifiers narrow it to one exact city, and `SIMODER_AUTOMATION_SANDBOX` is
always exact), while `claim-city` requires the configured exact region/city
match or a sandbox-class scope. Scope refusals name the exact-city narrowing or
the active and configured identities so the operator can switch to the
`sandboxClass`-only form. The router checks the native mode, UI phase
and city identity before dispatch. In a sandbox-class scope the save, exit, tool
and camera packets carry no fixed city: the router resolves the finalized active
city on the owning thread and validates it as a claimed SinglePlayer Sandbox
city. A request to return to the menu or close the game uses the retail
save-and-quit request and checks the permit and deadline again after the engine
confirms the save. Runtime acceptance on 2026-12-23 covered owner-bound menu entry,
consent-gated city load, frame capture and save-and-close on the production x86
host (both an exact-city scope and `sandboxClass`); the remaining city actions are
covered by route/dispatch tests and are not claimed as separately live-accepted
here. See the
[v7 dispatch implementation](../../crates/simoder-d3d9/src/win32_game_operations.rs).

The `automation` table is the single source of truth for the in-process city scope the native host
may mutate **and** for the native MCP module's `session.mutate` grant.
The native MCP module (`simoder_mcp.dll`) parses the same strict `automation` root table from
`simoder/config.toon`, with the same fields, aliases and validation as `AutomationConfig`
(`AutomationConfig::is_armed` in `simoder-formats`): an armed scope — either the exact
`regionId`/`cityId`/`cityUid` city or `sandboxClass: true` with no identifiers, next to
`sandbox: true` — grants `session.mutate`; a missing table, `sandbox: false` (even with staged
identifiers), a partial/invalid scope, or an unreadable/malformed document denies it and logs
`denied(config-invalid)` at `WARN`. There is no separate MCP grant switch: the retired
`mcp.allowGameActions` table and `SIMODER_MCP_ALLOW_GAME_ACTIONS` override are ignored and never
grant. Existing installs must delete the `mcp:` table from `simoder/config.toon`; an old config
that still carries it keeps loading, and the loader reports `mcp` once as an ignored unknown root
key. The previous split contract — `mcp` gated `session.mutate` while `automation` gated the city —
is gone: one armed `automation` scope now arms both the city and the grant together.

Hosts advertising `ownedCaptureReceipts` also accept `capture-frame` and
`capture-status` through the owner-bound callback. Simoder retains up to 32
metadata receipts for 30 seconds from presentation. Each receipt belongs to a
native owner and client registration and is invalidated by a new window binding,
a resize or a DPI change. Status checks the binding only. Scene and camera
continuity require separately qualified game primitives. Earlier v6 captures
remain available for observation and do not issue a session receipt.

The accepted lifecycle design combines typed events with a managed service scope.
The 2026-10-25 [Beta script extensions](beta-script-extensions.md) additionally
require PreHook/PostHook, OverrideFunction and named cross-mod script interception
with explicit user approval and controlled proxies. This supersedes the earlier
description of those script hooks as merely a possible later convenience API.
It does not replace managed service ownership: a quit callback alone cannot own
cleanup, and arbitrary native-address hooks are outside that extension.
Event names, declarations, ABI and version numbers remain proposed until qualified,
not callable APIs. Existing script onEnable/onTick/onDisable callbacks do not
establish this future service contract.

## Lifetime and singleton

The host reconciles current readiness and delivers sequence-numbered state to late subscribers. Readiness includes safe menu operation; a loaded city is not required for serving permitted menu tools. Admission requires a running game, compatible and enabled base/DevTool, native execution trust, runtime readiness and explicit agent-access opt-in. Authentication and applicable grants are additionally required before catalog or tool access. The initial pairing surface must not provide anonymous tools.

One managed Simoder runtime per machine owns one MCP service generation across installations and Windows sessions. EA App's normal launch restriction is helpful but is not proof of this guard. A secured, version-independent OS owner guard and an in-process state guard must reject duplicate ownership without killing another process or escalating privileges. Exact Windows naming, DACL and owner verification need implementation/security tests. A mutex is not client authentication.

Multiple authorized clients share that one endpoint. Client identity, protocol session and user-selected agent-session lifetime are distinct. ModStudio, HotReload and MCP share authoritative mutation serialization, state revisions and explicit conflict resolution. Epoch, grants and SP/MP/sandbox context are revalidated immediately before commit.

Disable, revocation, reload and orderly quit revoke admission and stale handles, cancel uncommitted work, close the listener and drain safe work before releasing dependencies. Native ownership enforces cleanup even if Luau callbacks fail. No socket thread invokes the VM or game ABI directly. A drain timeout cannot free dependencies still in use or forcibly terminate committed game work: report an indeterminate/faulted outcome and require safe recovery. DllMain must not run service startup or blocking teardown. Process exit closes in-process handles; no external watchdog is required.

No running game means no callable MCP, including launch/diagnostic bootstrap tools. A stale client tool listing is not a server. During migration the old offline bootstrap is a known noncompliant path, not an exception. Reload stages a candidate, quiesces the old owner and replaces its generation without two active listeners. Failed restart must not resurrect old grants.

## Extensible tool registry and trust

Mods may register namespaced tools through a versioned API. Every registration binds host-verified mod identity, generation, bounded schema and required capabilities; duplicate names are rejected. Unload/reload removes owned entries and invalidates stale invocations. Tool registration grants no authority. Request and commit both check authenticated-client grants, owner generation, runtime epoch and operation-specific constraints. Synthetic tool calls cannot approve their own permissions or audit results.

Native mods execute outside the script sandbox. Explicit native trust and publisher/content policy apply; these API controls cannot isolate the process from a malicious native DLL. Tool descriptions and results remain untrusted data. Secrets must not be returned to scripts or ordinary tools; an absolute secrecy guarantee against arbitrary in-process native code is impossible. Full memory dumps retain separate explicit consent.

Native mods register tools through the additive `SdToolApiV2` table (optional `SimoderModule_SetToolApiV2` export) into the same `HostToolRegistry`: the host validates a strict descriptor (<= 64 KiB, <= 32 tools per generation, bounded schema/annotations/grants), fills the `(mod_id, generation)` identity itself, and lists/invokes the result through the existing `list_mod_tools` / `invoke_mod_tool` ABI. `simoder_mcp.dll` needs no server or catalog change and does not hardcode diagnostic tools; the MCP names are `<mod_id>.<name>`. A tool with `requiredGrants: []` is visible and callable once the MCP client has consented (MCP consent is the only client gate; native SHA-256 trust is the code gate), and the diagnostics slice adds no per-tool consent. Registration is accepted only after admission, and quiesce revokes the generation's tools before module code runs; `DrainV2` returns `SD_BUSY` while a tool callback is in flight. Read-only host data is reached through `SdObservationApiV2`, not through the dev_ui game-page bridge. See [native-module-boundary.md](native-module-boundary.md#native-diagnostics-observations-and-tool-registration).

## Network profiles

## Read-only region-load diagnostics

`simcity_get_diagnostics` (read-only, `session.read` only; **never** `session.mutate`) returns the
existing startup/overlay/log/capture fields plus `regionLoadDiagnostics`: the process-local bounded
ring (`32` newest entries) from `region_engine::load_diagnostics`, with the same `kind`/`reason`/
`stage`/`regionId`/`cityUid`/`environment`/`code`/`resource`/`detail` tokens and the exact last
message `line` as the shipped `simoder.region` log contract (`load-result`, `save-scan`,
`state-header`, `environment-decision`, `dx-failure`). A failed `load-result` entry carries the
named `reason` (`unknown-state-environment`, `no-environment-source`,
`saved-declared-environment-mismatch`, `dx-resource-failure`, or `unattributed`), its `environment`
and `detail`; `environment-decision` is the saved/declared mismatch record. It is fed by the
loader's own emissions; the log file is not scraped.

The host route is a read-only Simoder-side operation `{"op":"region-diagnostics"}`: advertised in
`capabilities`, answered by the host dispatcher before the game evaluator (no game mutation, no
sandbox scope, no authorization permit, no session grant beyond the tool's normal read grant),
bounded to 32 entries and far below the 64 MiB MCP response limit. The live MCP host wraps it into
`regionLoadDiagnostics`; a host that does not know the route reports
`{"available":false,"reason":"host-route-unavailable"}` rather than failing diagnostics. The HTTP
response limit and `payload_too_large` fail-closed shape are documented in
[`tool-inventory.md`](https://github.com/SimCity13-Modders/Simoder-MCP) (the separate MCP DevTool repository;
`docs/tool-inventory.md`).

The current loopback HTTP server binds `127.0.0.1:47391` by default (`config.rs:88-101`);
`SIMODER_MCP_BIND` may select another **loopback** address/port and `SIMODER_MCP_TOKEN` (or
`simoder/mcp_token.txt`) supplies the bearer token. Non-loopback addresses are refused at startup
(`http_server.rs:140-151`); the LAN/VPN/`0.0.0.0` rows below are future policy requirements, not an
implemented mode. Accepting this architecture does not enable a listener, change client
configuration or open a firewall now.

| Bind address | Required policy |
| --- | --- |
| `127.0.0.1`, `::1` | Authentication and grants mandatory; plaintext HTTP may be considered only under the validated local authentication profile |
| Specific LAN/VPN/non-loopback address | Explicit network opt-in, TLS and authentication mandatory |
| `0.0.0.0`, `::` | Same requirements, with a clear warning that all interfaces of that address family are included |

The non-loopback profile explicitly extends the earlier local-only Beta architecture. It remains disabled by default and needs separate security/runtime evidence. No automatic firewall rule, UAC, privileged bind, wildcard fallback or silent port change is permitted. Port collision fails with a useful diagnostic. IPv4/IPv6 and dual-stack behavior must be tested separately.

Loopback is not a trusted client identity. Validate Host and Origin as applicable, reject DNS rebinding, use exact allowlists and bounded request/connection/parser/response budgets. TLS requires a verified certificate/hostname trust path; do not disable certificate validation to make a client connect. Certificate provisioning and renewal are unresolved implementation gates, not an approved new dependency or permission expansion.

Transport selection is recorded in [ADR 0003](decisions/0003-mcp-transport-selection.md):
**loopback Streamable HTTP is the only implemented transport and the default**; CLI (in-DLL named
pipe + a dev-only stdio bridge, after ModSettings lands) and Hybrid (`http`/`cli`/`hybrid` selected in
config) are **proposed/deferred and not implemented**. No `mcp.transport` key is parsed today; the
retired `mcp` root stays ignored (`ADR-007`) and `automation` remains the only grant source. Current
transport controls are `SIMODER_MCP_BIND` (loopback only, default `127.0.0.1:47391`) and
`SIMODER_MCP_TOKEN` / `simoder/mcp_token.txt`; endpoint `/mcp`, health `/health`. When ModSettings
lands, the proposed per-mod settings shape (`transport`, loopback `http.bind`, `cli.pipe`) and its
selection/precedence rules are in ADR 0003; they must not be documented as available before Phase 2/3.
MCP revision `2025-06-18` is the baseline compatibility candidate and `2025-11-25` the current
negotiated revision (`config.rs`), not a claim about the latest specification. Exact Codex
compatibility, OAuth profile, secure pairing and certificate provisioning are **NOT_RUN**. OAuth
HTTPS endpoint requirements cannot be waived merely because a listener is loopback; localhost
redirect exceptions do not exempt an entire authorization server. Select and independently audit the
exact interoperable profile before listener deployment. Credentials, audience, client identity,
epochs and revocation must remain bound correctly; persisted login is not a current game grant.

## Migration and acceptance

1. Freeze lifecycle/native-mod ABI, service scopes, registry schemas and auth/network profile; establish real readiness/dispatch sites through source and REA evidence. Prototype direct-client interoperability in controlled fixtures and measure x86 payload size, dependencies, memory and latency. No speculative road/resource ABI calls.
2. Implement generic core ownership, singleton, epochs, grants and bounded dispatch. Audit failure/teardown before game deployment. Do not move MCP protocol/catalog into the permanent core.
3. Implement public Luau base service/event abstractions in an established task-owned repository/unit. Define late subscription, ordering, cancellation and compatibility without EA source.
4. Implement the optional native MCP DevTool and extensible owner-scoped registry. Inventory every legacy tool and schema, marking parity-tested, blocked or explicitly retired. New tools cannot imply unverified capability.
5. After audits and acceptance, migrate packaging/install/client registration; remove legacy MCP/broker executable and offline bootstrap routes from the shipped payload. Preserve separate external authoring tooling. Never run legacy and replacement hosts simultaneously.
6. Validate the exact installed build in the selected SinglePlayer sandbox, preserving backups. Verify menu/city transitions, background operation, shutdown/restart and tool parity. Region restoration remains unproven until separate catalog-closure, quiescence, transaction and durable reload tests pass.

Each L2/L3 unit requires independent audit and explicit human acceptance; architecture approval is not implementation/runtime acceptance. Publication, pushes, additional dependencies, privileges and unrelated PR work are not authorized by this document.

Required negative tests include: game absent; disabled mod or missing base; denied native trust/agent opt-in; no anonymous catalog; duplicate startup and second installation/session; port collision; invalid TLS certificate; non-loopback without TLS; wrong Origin/Host; malformed/oversized/slow requests; expired/wrong-audience/previous-epoch tokens; grant revocation while queued; stale tool owner; conflicting clients; VM failure; disable/reload; abrupt game crash; disconnect after commit without automatic replay. All tests of this proposed architecture are **NOT_RUN** until recorded evidence establishes otherwise.

## References and current baseline

Current implementation: service-mod ownership and the mod-provided tool registry live in
`crates/simoder-mods/src/native_host/` (`tool_registry`, `native_host`), while executable service
supervision belongs to `Simoder-DevTools`. The retired `src/dev/service_manifest.cpp`,
`src/dev/service_supervisor.cpp` and `src/scripting/script_runtime.cpp` baselines established executable
service ownership and bounded script callbacks, not the new native-mod or HTTP contracts; they were
removed under the **Strictly NO Legacy** contract ([release hygiene](release-hygiene.md)). Existing
architecture descriptions of executable services describe that migration baseline.

Primary compatibility references: [MCP transport profile](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports), [MCP authorization profile](https://modelcontextprotocol.io/specification/2025-06-18/basic/authorization), [Codex MCP configuration](https://learn.chatgpt.com/docs/extend/mcp?surface=cli), [Windows kernel object namespaces](https://learn.microsoft.com/en-us/windows/win32/termserv/kernel-object-namespaces). These documents do not establish implementation or runtime compatibility.
