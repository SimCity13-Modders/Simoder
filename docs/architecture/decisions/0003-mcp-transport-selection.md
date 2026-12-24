# ADR 0003: MCP transport selection — loopback HTTP now; CLI and Hybrid deferred

Date: 2026-12-15. Status: **accepted by the maintainer (2026-12-15)**. Scope: `Simoder-DevTools-MCP`
(`simoder_mcp.dll`), `docs/architecture/mcp-devtool.md`, future `ModSettings`/`mcp.transport`.
Related work: T15 (this transport decision), dependent on the T13 CLI transport and T14 ModSettings work.
Implementation status at this record: **loopback Streamable HTTP is the only implemented transport;
CLI and Hybrid do not exist in code and must not be documented as available** until their phases land.

## Context

- The MCP protocol, transport, catalog and tool registry belong to the optional native mod
  `simoder_mcp.dll` (`ADR 0001`, `Simoder-DevTools-MCP` ADR-001/002). The core stays one `d3d9.dll`;
  no MCP/DevTools executable or offline bootstrap waits in the game payload (`U5`).
- Today's transport is a loopback Streamable HTTP server hosted in the DLL:
  `DEFAULT_MCP_HTTP_BIND = 127.0.0.1:47391` (`config.rs:88-104`), endpoint `/mcp` (+ `/health`),
  bootstrapped in `abi.rs:579-678` with `SIMODER_MCP_BIND` (loopback only; non-loopback is rejected at
  `http_server.rs:140-151` because plaintext HTTP without TLS is forbidden), the bearer token from
  `SIMODER_MCP_TOKEN` or `simoder/mcp_token.txt`, and one consented loopback session
  (`DEFAULT_LOOPBACK_SESSION_ID`). Request heads are parsed by `httparse` 1.10.1 and bodies are
  bounded (`32 MiB` frame, `64 MiB` response with `-32002 payload_too_large`; exact `Content-Length`;
  `wait_for_peer_close` teardown).
- Authorization is transport-independent in principle: `McpServerEngine::handle_raw_frame` /
  `handle_jsonrpc` (`protocol.rs:110,129`) own the JSON-RPC protocol/catalog; `McpAuthManager`
  enforces client identity, explicit consent, token epoch, `McpGrant` (`session.read`,
  `session.mutate`, `world.inspect`, `mods.control`, `memory.analysis`, `ui.input`,
  `openscp.diagnostics`; MCP ADR-005/007). `session.mutate` derives **only** from the armed
  `automation` table in `simoder/config.toon` (`ADR-007`); the legacy `mcp` root is ignored and never
  grants. The consent prompt/`pendingConsent` flow and game operations are transport-agnostic.
- The T13 CLI transport work asks for a CLI transport (stdio/named pipe) and a config-selected
  `mcp.transport = "http" | "cli" | "hybrid"`. ModSettings (T14: per-mod settings under
  `simoder/mod-settings/<modId>/settings.toon`, native/Luau/JS API) is its dependency and did not
  exist when this ADR was recorded; the CLI transport is softly dependent on it, and this ADR is
  its prerequisite.
- The capability table (`docs/capability-status.md`) documents 43 built-in tools and their
  grants/routes/states. Any new transport must serve that same catalog with identical behavior,
  errors and limits.

## Decision

1. **Loopback Streamable HTTP is the only enabled MCP transport for Alpha 0.5.** Keep its current
   behavior and limits unchanged; no CLI or Hybrid mode is enabled or advertised.
2. **CLI is accepted as a future, new transport — not a return of the retired executable baseline.**
   Its implementation is deferred until ModSettings exists and owns transport configuration,
   and until a transport-parity contract is implemented and tested. The CLI profile is a **named pipe
   served by the in-game `simoder_mcp.dll`** plus a thin dev-only stdio bridge executable in the
   `Simoder-DevTools-MCP` distribution; no DevTools executable enters the game payload and the bridge
   never launches the game.
3. **Hybrid (`http` + `cli`) is deferred until after CLI is qualified.** When it lands, both
   transports share one `McpServerEngine`, one `McpAuthManager`/consent gate, one catalog and one
   owning-thread dispatch/operation registry; config selects `http` (default), `cli`, or `hybrid`.
4. **Ordering:** Phase 1 — HTTP (implemented, current); Phase 2 — CLI behind ModSettings and
   parity tests; Phase 3 — `mcp.transport` selection and Hybrid. Until Phase 3, the only transport
   controls are the existing loopback `SIMODER_MCP_BIND` and `SIMODER_MCP_TOKEN`; there is no
   `mcp.transport` key and no CLI/Hybrid endpoint.

## Options and trade-offs

| Option | Assessment |
| --- | --- |
| **Loopback HTTP now (selected)** | Implemented, tested (framing, 192 KiB/1.5 MiB/65 MiB, `httparse`, 64 MiB cap), multi-client with one endpoint, works with current MCP Streamable HTTP clients and `simoder-cold-start`. Costs: a loopback listener/port, bearer token + consent/grant gate, and clients need the URL/token. |
| CLI now (stdio or named pipe) | Removes the port and suits clients that spawn a process; but the in-game DLL cannot own client stdio (EA launches the game), so it needs an in-process pipe server plus a separate bridge executable, ACL/token/session design, parity tests and ModSettings for selection. Implementing it before ModSettings exists would recreate a second config contract (`mcp` root) that `ADR-007` just removed. Deferred. |
| Hybrid now | Maximum client flexibility, but doubles transports before either CLI parity or config ownership exists and adds session-namespace/mutation-dedup/teardown testing. Deferred to Phase 3. |
| Legacy child-exe stdio / offline bootstrap | Rejected by `ADR 0001`/`U5`: separate `.exe` services and callable MCP without the game are retired; a new CLI must stay a transport into the running in-game mod. |

## CLI profile analysis (future, not implemented)

- **Reach into the core.** A separate CLI process cannot call the in-process `SdHostApiV2` table.
  The CLI adapter therefore lives **inside `simoder_mcp.dll`**: when `transport = cli|hybrid`, the DLL
  creates a current-user-scoped named pipe (`\\.\pipe\simoder-mcp-…`, remote clients rejected, explicit
  owner/user DACL, no `Everyone`, server-created pipe instance, bounded frame read/write) and feeds
  frames to the same `McpServerEngine::handle_raw_frame` path used by HTTP. A thin
  `simoder-mcp-cli` (DevTools distribution only, outside the game payload) bridges client
  stdin/stdout JSON-RPC to that pipe; it never launches the game and exits with a typed error when
  the pipe is absent. Framing/limits mirror HTTP: `32 MiB` request, `64 MiB` response with the same
  `payload_too_large` error, exact message boundaries.
- **Auth, grants, consent, sessions.** The pipe ACL is same-user containment, **not** client
  authentication: every request still passes `McpAuthManager` (client identity, token digest,
  explicit user consent, runtime epoch, per-tool `McpGrant`) and the host's own permit/scope checks.
  `session.mutate` remains derived solely from `automation` (`ADR-007`); there is no CLI-specific
  grant or silent local bypass. The consent flow (`pendingConsent`/`consentId`) is unchanged because
  it is part of the tool contract, not the transport. Sessions stay bound to client registration,
  owner generation and epoch; CLI sessions should be namespaced per transport so an HTTP
  `Mcp-Session-Id` or bearer token cannot silently resume a CLI session (and vice versa). Quiesce/
  Drain close the pipe and invalidate sessions exactly like HTTP; a stale pipe must not survive a
  mod reload or a stopped game.
- **Parallel clients / Hybrid.** Both transports share one engine/auth/host and one owning-thread
  queue/operation registry. Each request is dispatched once; the transport does no automatic
  retry or duplicate dispatch. Two clients issuing the same mutation are two distinct requests and
  remain serialized/validated by the host (no cross-transport mutation deduplication is invented;
  partial/unknown outcomes keep the existing “observe before retry” contract). Catalog, grants,
  limits and error mapping must be identical across transports, proven by a parity matrix over the
  `BuiltinToolId` set and error/limit cases before Hybrid is enabled.

## Configuration and ModSettings

- Transport is a **setting, not an authority grant**: `automation` stays in `simoder/config.toon`
  (ADR-007); the retired `mcp` root stays ignored. Transport selection belongs in the per-mod settings
  owned by `ModSettings` (for `simoder.devtools.mcp`, proposed
  `simoder/mod-settings/simoder.devtools.mcp/settings.toon`, strict schema, no unknown fields):
  ```toon
  mcp:
    transport: "http"        # "http" (default) | "cli" | "hybrid"; only "http" is implemented
    http:
      bind: "127.0.0.1:47391" # loopback only; non-loopback still needs TLS/opt-in (ADR 0001)
    cli:
      pipe: "simoder-mcp"     # optional stable pipe name; current-user ACL; not implemented
  ```
  Proposed rule: `transport = "cli"` starts no HTTP listener (no port); `http`/`hybrid` keep the
  loopback listener; non-loopback bind remains rejected until the TLS/OAuth gate is audited.
  `SIMODER_MCP_BIND`/`SIMODER_MCP_TOKEN` remain debug/bootstrap overrides until ModSettings lands; an
  explicit precedence rule (config as the durable source, environment only as a bounded dev override)
  must be fixed in the Phase 2/3 implementation and tests. **Today none of this schema is parsed**;
  `docs/architecture/mcp-devtool.md` must describe it as proposed/not implemented.
- Dependency: the CLI transport cannot start its config plumbing before ModSettings; Phase 2 may implement the pipe
  transport with a temporary test-only selection seam, but the user-facing `mcp.transport` selection
  and its docs land only with ModSettings.
- **Status note:** the `ModSettings` persistence and API foundation now exists
  (`docs/mod-settings.md`: `simoder/mod-settings/<modId>/settings.toon`, native/Luau/JS APIs and the
  `mod-settings-*` MCP routes). The `mcp.transport` CLI/Hybrid parsing described above is still
  deferred to the CLI transport work; no `mcp.transport` key is read today.

## Deployment, launch and cold start

- No new game-installed executable: `simoder_mcp.dll` stays in `mods/simoder.devtools`; the CLI bridge
  is a DevTools-side program (like `simoder-cold-start`/`simoder-background-observer`), not part of
  the game payload. Direct HTTP clients keep working unchanged.
- HTTP cold start remains `simoder-cold-start` (launch/discover endpoint + token + report blocks);
  CLI would use the same launch observation plus pipe discovery/connection, and would never create
  an offline MCP when the game is absent. Legacy MCP/broker executables stay removed (`U5`).
- Port conflicts/firewall stay scoped to the loopback HTTP profile; the CLI profile adds no listener.

## Implementation plan and anchors (no code change in this ADR slice)

- **Phase 1 (current, complete):** `Simoder-DevTools-MCP/crates/simoder-mcp/src/{http_server.rs,
  protocol.rs, auth.rs, config.rs, abi.rs}`; checks in `tests/http_response_framing_tests.rs`,
  `tests/http_server_tests.rs`, `tests/catalog_matrix.rs`; docs `docs/tool-inventory.md`,
  `docs/capability-status.md`, `docs/native-session.md`.
- **Phase 2 (after ModSettings, CLI):** extract a transport-agnostic frame/auth/dispatch seam from
  `http_server.rs` around `McpServerEngine::handle_raw_frame` (no behavior change to HTTP); add
  `transport/{mod,pipe}.rs` (Windows named pipe + ACL + bounded framing) and `simoder-mcp-cli` in the
  DevTools workspace (stdio ↔ pipe bridge, no launch); reuse `McpAuthManager`/consent/grants and
  capability catalog; add parity tests (catalog, grants, consent, 32/64 MiB limits/error mapping,
  Quiesce/Drain teardown) on x64/i686; update `docs/capability-status.md` with per-transport state
  only when implemented.
- **Phase 3 (Hybrid + config):** ModSettings reader for `simoder.devtools.mcp` settings (strict
  schema, `transport` default `http`), start the selected transport(s) in `abi.rs` admission, share
  one engine; tests for parallel HTTP+CLI clients, no duplicate dispatch, session isolation, grant
  revocation across transports, `transport=cli` no-port, `http` default behavior unchanged; update
  `mcp-devtool.md` transport/config table, `tool-inventory.md`, `capability-status.md`, changelog.
- **Out of scope for this ADR:** implementing CLI or Hybrid, named-pipe code, `ModSettings`,
  TLS/OAuth/non-loopback networking, legacy executable transports, live/game validation.
- **Related anchors:** `config.rs:88-120` (bind/token/paths), `http_server.rs:129-180` (bind/start),
  `abi.rs:579-678` (bootstrap), `protocol.rs:110-129` (engine entry), `auth.rs` (`McpGrant`/gate),
  `grants.rs` (`automation`-derived `session.mutate`, ADR-007), `docs/capability-status.md`.

## Consequences

- The current HTTP implementation remains the supported contract; no portless option exists yet and
  no `mcp.transport` config is read. Documentation must keep CLI/Hybrid marked proposed/not
  implemented to avoid describing nonexistent components.
- Phase 2/3 add a pipe server, ACL/framing/session work, a dev-only bridge executable, ModSettings
  dependency and parity test matrix; they do not change the core ABI, grants source or catalog.
- Open until approved/implemented: explicit user approval of this decision; ModSettings path/schema
  for MCP settings; pipe name/ACL/session-namespace details; environment-vs-config precedence;
  Hybrid client identity and parallel-mutation test evidence; cold-start CLI acceptance.
