# MCP DevTool architecture

Status: architecture accepted by the user on 2026-10-15. Implementation and runtime acceptance remain separate. Decision record: [ADR 0001](decisions/0001-mcp-native-devtool.md).

The [U1 internal foundation](runtime-foundation.md) implements generic ownership,
closed admission and window routing. It does not deploy the native MCP mod or
qualify the network/authentication and installed-game paths described here.

## Ownership

The production Simoder core remains one integrated x86 `d3d9.dll`. MCP is an optional native DevTool mod DLL, installed and explicitly trusted separately; it is not a mandatory companion to the core. It owns the MCP protocol, transport and tool registry. No MCP/DevTools executable or always-running bootstrap server belongs in the game payload.

Simoder supplies generic low-level lifecycle, resource ownership, grants and validated game-operation primitives. `base` remains entirely Luau and supplies public, project-authored facades, lifecycle events and service management. Facades such as `GameManager` describe our abstraction, not published EA source or an assertion that such a Lua class exists in SimCity. No EA code or assets are required in this public API.

The optional semantic host table supports a size-checked v4 extension for a
game-thread global authoring-mod toggle and a read-only loader snapshot. A toggle
acknowledges the persisted global setting; region overrides and asynchronous VM
initialization determine its effective behavior. The snapshot reports package
state, available scheduler generations, and script reload progress and errors
separately. Its component observations
are current but not atomic. A queued action that times out before starting is
canceled; after it starts, a timeout reports an unknown outcome and must not be
automatically retried. Older tables remain supported without these callbacks.

The diagnostic `simoder-d3d9/game-automation` feature adds a size-checked v6
callback to the semantic table. The callback admits named operations and owns
the EAWebKit router. It reuses the bounded owning-thread queue and returns a
refusal for operations that lack a qualified seam or mutation scope. The
production feature set keeps the callback disabled. The native module lifecycle
ABI remains v2. See [the request dispatcher](../../crates/simoder-d3d9/src/game_operations.rs)
and [the host table](../../crates/simoder-d3d9/src/win32_semantic_abi.rs).

The v6 capture operation delegates to the optional
[D3D9 adapter](../../crates/simoder-d3d9/src/d3d9_frame.c). The ordinary windowed
device path qualifies a capture route after a successful presentation to the
current game-window binding. The renderer copies the primary back buffer only
for one pending request. It releases its staging surfaces before forwarding
the original presentation, then confirms the result against the same window
generation. The requester encodes the sampled RGB data and returns a PNG with
a capture ID, presentation time and source and output dimensions. A stalled,
unsupported or lost renderer returns `no_frame`. This path reads GPU contents
and never falls back to desktop capture. Runtime qualification in the game is pending.

Semantic v7 appends an owner-bound entry for front-end actions and operation
status. The controller lends a nonblocking permission callback for the duration
of the native call. The game-thread check requires the active native owner and
a still-current client authorization revision. The host drops the callback
borrow before returning, including timeout paths. After commit, host-owned
status can record a late engine result without touching the controller borrow.
Handles are generation-safe and scoped to the owner and client registration.
The host guards menu entry and intro skip. It also guards loading, saving,
tool selection, camera movement and exit in the locally configured Sandbox.
Simoder owns the region, box and UID scope. The router checks the native mode,
UI phase and city identity before dispatch.
A request to return to the menu or close the game uses the retail save-and-quit
request and checks the permit and deadline again after the engine confirms the save.
Runtime acceptance of the city actions is pending. See the [v7 dispatch implementation](../../crates/simoder-d3d9/src/win32_game_operations.rs).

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

## Network profiles

The user can configure the port and exact bind address. Default is loopback; network binding is explicit opt-in. Accepting this architecture does not enable a listener, change client configuration or open a firewall now.

| Bind address | Required policy |
| --- | --- |
| `127.0.0.1`, `::1` | Authentication and grants mandatory; plaintext HTTP may be considered only under the validated local authentication profile |
| Specific LAN/VPN/non-loopback address | Explicit network opt-in, TLS and authentication mandatory |
| `0.0.0.0`, `::` | Same requirements, with a clear warning that all interfaces of that address family are included |

The non-loopback profile explicitly extends the earlier local-only Beta architecture. It remains disabled by default and needs separate security/runtime evidence. No automatic firewall rule, UAC, privileged bind, wildcard fallback or silent port change is permitted. Port collision fails with a useful diagnostic. IPv4/IPv6 and dual-stack behavior must be tested separately.

Loopback is not a trusted client identity. Validate Host and Origin as applicable, reject DNS rebinding, use exact allowlists and bounded request/connection/parser/response budgets. TLS requires a verified certificate/hostname trust path; do not disable certificate validation to make a client connect. Certificate provisioning and renewal are unresolved implementation gates, not an approved new dependency or permission expansion.

Direct Streamable HTTP is the chosen transport direction. MCP revision `2025-06-18` is the initial compatibility candidate, not a claim about the latest specification. Exact Codex compatibility, OAuth profile, secure pairing and certificate provisioning are **NOT_RUN**. OAuth HTTPS endpoint requirements cannot be waived merely because a listener is loopback; localhost redirect exceptions do not exempt an entire authorization server. Select and independently audit the exact interoperable profile before listener deployment. Credentials, audience, client identity, epochs and revocation must remain bound correctly; persisted login is not a current game grant.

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
