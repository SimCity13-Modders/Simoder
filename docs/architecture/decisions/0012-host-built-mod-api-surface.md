# ADR-0012: Host-built generic mod API surface and ownership of Base interfaces, UI actions and services

## Status

Accepted — Product Owner decision 2026-12-24, recorded for the Alpha 0.4 audit-remediation
line. It amends [ADR-0009](0009-renderer-bridge-release-surface.md) §6 (renderer facade ownership)
and resolves audit findings BND-01, BND-02, BND-03, BND-05, BND-06, BND-10 and BND-11.
**Revised 2026-12-24 after the final re-audit** to correct factual claims about the implemented
surface (BND-04, BND-05, BND-11 and implementation status). It supersedes the earlier
layer-ownership wording in [base.md](../base.md) and [base-host.md](../base-host.md) where it
assigned every mod-facing facade exclusively to Simoder-Base.

## Context

The Alpha 0.4 ecosystem-boundary audit found that the shipped DLL built generic mod-facing API
tables (`api.renderer`, `api.settings`, `api.props`, `api.symbols`, `api.engine`, `api.hooks`,
`api.time`, `api.interfaces`, `api.windows`, `api.i18n`, `api.devTools`, `api.keybinds`,
`api.ui`, `api.uiActions`) for Base-hosted Luau mods, while maintained architecture text (including
ADR-0009 §6) described those APIs as Simoder-Base-owned. The same architecture text also described
public interfaces/events/timers as Base-owned. In practice:

- a mod runtime may be standalone (Luau, JavaScript/TypeScript, or a native mod consuming the
  native API) and does not necessarily run Simoder-Base at all; standalone VMs currently expose
  the `simoder.*` namespace (`simoder.settings`, `simoder.symbols`, `simoder.props`, `simoder.events`,
  `simoder.delayedCalls`, `simoder.time`, `simoder.interfaces`, ...);
- the generic tables are interfaces/data/primitives that do not change game behavior themselves —
  they expose the host's low-level operations, schemas and observation state;
- UI element catalogues, presentation, composition and policy (including the intro-skip
  presentation and the Claim City UI row) belong to Simoder-Base;
- diagnostic/profiling probes are optional developer surfaces consumed by a separate diagnostic
  mod, not user-facing mod API.

Assigning these generic table facades to Base would force every runtime to depend on Base and
would leave standalone JS/TS/Luau mods without the documented API. Moving them into Base would
also duplicate host primitives and create a build-time split of product functionality, contrary
to the ADR-0011 direction for the automation host.

## Decision

1. **Host-built generic API tables are product surface in every build.** When an API exposes only
   interfaces, data, observation or low-level primitives and does not itself implement game
   behavior, the host builds and exposes the frozen per-mod table in every build for Base-hosted
   Luau mods; standalone Luau/JS/TS VMs receive the host equivalent through their `simoder.*`
   namespace. The tables remain owner-bound, capability-gated where applicable, frozen, and built
   from the same host storage/observation contracts. **Implementation status (Alpha 0.4, revised
   2026-12-24):** all-runtime parity for `api.renderer` and `api.uiActions` is implemented per the
   Product Owner decision on re-audit R-05. Base-hosted Luau receives the full host-built `api`
   table in `onEnable(api)`; standalone Luau and JavaScript/TypeScript VMs receive a frozen global
   `api` object with `api.renderer` and `api.uiActions` (and `simoder.renderer`/`simoder.uiActions`
   aliases) built by `simoder-scripting::vm::api_extensions` over `script_host_api`; native modules
   receive the equivalents through `SdRendererApiV1` and `SdUiActionsApiV1` (`Native/host_ext.h`).
   Renderer calls are owner-bound and require the manifest `renderer.shader` capability; UI actions
   are generation-scoped. Deterministic tests cover standalone Luau/JS parity, capability denial,
   staged/discarded actions and native table validity; the final live acceptance exercises the
   Base-hosted path and the standalone/native paths are covered by deterministic host tests and
   the merged build.
2. **BND-01 resolved: accept the host-built `api.renderer`; all-runtime parity implemented.**
   The renderer bridge release surface of ADR-0009 is a host capability; the host builds the
   owner-bound, capability-gated `api.renderer` table for Base-hosted Luau mods, and the same
   frozen table for standalone Luau/JS/TS VMs (global `api.renderer`, `simoder.renderer` alias) and
   native modules (`SdRendererApiV1`). Simoder-Base does not own or re-wrap `api.renderer`; it may
   expose its own convenience helpers only as documented aliases over the host table. The Product
   Owner approved implementation of R-05 on 2026-12-24; ADR-0009 §6 is amended accordingly.
3. **BND-02 resolved: accept the host-built renderer/settings/symbols/props tables for Base-hosted
   Luau and host equivalents for standalone VMs.** `api.settings`, `api.symbols`, `api.props` and
   `api.renderer` are built from the same host storage/observation contracts; standalone VMs expose
   `simoder.settings`, `simoder.symbols`, `simoder.props` and `simoder.engine`. The storage
   contracts remain owned by `simoder-formats` (`mod_settings`, `symbol_dictionary`) and the
   observation/primitives by the host; Base remains a thin consumer/alias where it exposes the same
   tables and owns any Base-only policy on top.
4. **BND-03 resolved: host i18n fallback/interpolation primitives may stay as API; Base owns
   policy.** Bounded locale/dictionary lookup, the explicit fallback chain and interpolation
   primitives are inert data/lookup services exposed by the host for all runtimes and may stay in
   the DLL. Locale policy, mod-facing `api.i18n` composition, presentation and defaults belong to
   Simoder-Base; the host does not implement locale policy beyond the documented primitive. Base's
   own `interpolate` helper is a policy helper over the primitive, not a second host service.
5. **BND-05 resolved: host bounded timer/event primitives, Base public policy.** The host owns the
   bounded generic scheduler/event substrate (`simoder.delayedCalls` with real-time and
   simulation-pause clocks, and `simoder.events`/`simoder.engineEvents` subscription and emission
   across VMs, implemented in `simoder-scripting::delayed_calls` / `events` and wired into the
   existing script scheduler). These are inert scheduling/notification primitives for every
   runtime and do not implement mod-specific or gameplay behavior. Simoder-Base owns the public
   project-authored Luau event/timer API policy and presentation built on top of those primitives
   (see [beta-script-extensions.md](../beta-script-extensions.md)); the current Alpha 0.4 Base does
   not yet expose a public event/timer facade, and the host primitives are the only implemented
   layer. There is no second scheduler or second host hook authority.
6. **UI presentation and composition belong to Simoder-Base.** UI element catalogues, layout/CSS
   composition, the Claim City presentation row, mods UI, consent modal and intro-skip behavior
   are Base/mod responsibilities. The host exposes only generic, inert primitives: declarative
   patch transport, read-only game asset access, EAWebKit evaluation transport and generic UI
   action/state requests. Base may patch or wrap game page objects to implement its presentation
   and routing policy (for example `cCurtainUIHandler` intro presentation, Claim City `SelectCity`
   routing and the `cUIManager` input guard). The Product Owner approved the explicit scope/owner
   record for the region-map routing and input-guard interception on 2026-12-24 (re-audit R-17,
   decision D-2): these two interceptions are an approved, documented Base-side exception; the host
   exposes only generic inert primitives and Base owns the presentation/routing policy.
7. **Diagnostic/profiling is an inert host seam plus a separate diagnostic mod.** The host may
   expose inert observation hooks/seams and bounded diagnostic events; it does not ship a
   user-facing diagnostic product. A separate diagnostic mod consumes those seams. Developer probe
   features are no longer compiled behind Cargo features: the production automation host is the
   recorded exception in [ADR-0011](0011-mcp-automation-production-surface.md), diagnostic seams
   are runtime-gated and off by default, and `dev-ui-overlays` is the only remaining off-by-default
   developer Cargo feature (ADR-0015).
8. **BND-04 correction: host registry authority with a Base compatibility broker.** The host
   `simoder-scripting::InterfaceRegistry` is the authoritative cross-mod interface registry for
   standalone Luau/JS/TS/native runtimes; standalone VMs use it through `ScriptScheduler`. The
   Base Luau host shares that registry handle (`base_bridge::wrap_base_interfaces_facade`): every
   non-empty Base `api.interfaces.export` is mirrored into the host registry under its owner/name/
   version/method set (legacy unnamed exports use the canonical `default` name; empty legacy
   exports stay Base-local), and reload staging/rejection retires or restores those entries.
   Simoder-Base's `mod-interfaces` service remains a Base-Luau broker for `export`, `get`,
   `whenAvailable`, local method closures, caller generations and waiters; it retains a local
   store/version view for Base-to-Base callers. The host resolves an external JS/TS/native request
   for a Base-owned interface by querying the host registry first and then calling Base
   `mod-interfaces.get` through `base_bridge::resolve_luau_interface`/`call_luau_interface`; the
   fallback serves Base-local/legacy entries that are not mirrored. The host registry is the
   cross-VM metadata authority for mirrored exports; Base's broker is a compatibility/lifecycle
   layer, and full convergence to one store remains a follow-up decision. (Re-audit R-04 corrected
   here; the previous "does not mirror" wording was inaccurate.)
9. **BND-06 resolved: no speculative duplicate hook policy.** The unwired `CrossVmHookHub` and its
   tests were removed from `simoder-scripting`; only the generational `ProxyArena` and JSON-to-Luau
   conversion used by `ScriptScheduler` remain. Hook ordering, body selection and scheduling stay
   in the host hook registry (`hooks` / `SeamHooksHost`) and Simoder-Base; the host keeps only
   handle, permission, scheduling and retirement primitives.
10. **BND-10 resolved: versioned host↔Base service contract.** The private service table the host
    reads from `Simoder-Base` (`__simoder_base_exports.services`) is a versioned contract
    (`BASE_SERVICE_CONTRACT_VERSION = 1`, `base_bridge/contract.rs`), documented in
    [base-host.md](../base-host.md), and validated at Base host startup with a clear error naming
    the contract version and every missing service/method.
11. **BND-11 resolved: generic mod-requested UI action primitive.** Host runtime state is
    owner-bound generic boolean UI action requests (`set_mod_ui_action`/`ui_actions`), exposed to
    mods as frozen `api.uiActions.{set,get}` and to the Base applicator in the UI sync payload as
    `uiActions: { [actionId]: true }`. The host never interprets an action identifier. Standalone
    Luau/JS/TS VMs receive the same frozen `api.uiActions` table globally (and `simoder.uiActions`);
    native modules receive `SdUiActionsApiV1`. Standalone/native owners use a generation-scoped
    owner key so a staged, retired or replacing generation cannot clear a newer generation's
    actions; staged script requests are buffered until commit and generation revocation runs on
    discard/replacement/disable. The host
    also exposes one generic request route, `ui-action` (`{"op":"ui-action","action":<id>,
    "enabled":<bool>}`), which forwards the opaque identifier to the Base page hook
    (`window.__simoderBaseUiAction`) and reports only observed state; it performs no game
    mutation itself. The `intro.skip` identifier and its presentation (`cLauncher3D` / curtain
    handling) are Base-owned; the old `api.game.setSkipIntro` and `skipIntro` payload field were
    removed. The MCP QA tool `simcity_skip_intro` requests the generic `ui-action` route for the
    Base-owned `intro.skip` action; it is a DevTools QA trigger, not a host mod API and not
    host-owned intro-skip behavior. Action requests are replaced atomically on reload and revoked
    on disable.

## Consequences

- The host is the single owner of the generic mod-facing primitives; documentation and SDK
  declarations must describe `api.*` as host-built for Base-hosted Luau and standalone parity:
  standalone Luau/JS/TS VMs receive `api.renderer`/`api.uiActions` globally (and as
  `simoder.renderer`/`simoder.uiActions`), while native modules receive the equivalent
  `SdRendererApiV1`/`SdUiActionsApiV1` tables. Other `api.*` tables remain Base-hosted only.
- Simoder-Base remains the owner of UI presentation/composition, the Claim City row, mods UI and
  the intro-skip behavior, and consumes the host's generic primitives rather than re-implementing
  them.
- Interface resolution is two-tier: Base `mod-interfaces` owns Base-Luau exports; the host
  `InterfaceRegistry` owns standalone interfaces; the host bridge resolves Base exports for
  external callers. Single-authority convergence is a follow-up decision.
- The host↔Base service contract is versioned, documented and validated at startup; renaming a
  Base service or method without updating the contract fails with a precise startup error.
- The old `CrossVmHookHub` public surface is removed; external callers should use the host hook
  registry (`hooks` / `SeamHooksHost`) or Simoder-Base hook APIs.
- Product Owner decisions of 2026-12-24 (re-audit final): D-1 R-05 all-runtime parity implemented;
  D-2 R-17 Base region-map routing/input-guard exception approved; D-3 DT-04 MCP-local Win32
  QA/evidence inspection exception approved (recorded in MCP docs/DECISIONS); D-4 HYG-09
  large-file decomposition deferred exception approved with phased plan (recorded in the audit
  remediation register); D-5 R-18 public GitHub sync approved after release-hygiene sanitization
  (commit timestamps 17:00-22:00 on weekdays, no task/internal/local references, squashed public
  history) and focused re-audit; D-6 protected-config wording accepted. R-18 public sync and pin
  refresh remain pending execution after the focused re-audit.

## References

- [Renderer bridge architecture](../renderer-bridge.md)
- [Base runtime host](../base-host.md)
- [Base manager and mod API architecture](../base.md)
- [Beta script extensions: hooks, timers, utilities and localization](../beta-script-extensions.md)
- [ADR-0009: Release-enabled renderer bridge](0009-renderer-bridge-release-surface.md)
- [ADR-0011: MCP automation host as a production surface](0011-mcp-automation-production-surface.md)
- [ADR-0015: UI assets and Dev UI ownership](0015-ui-assets-and-dev-ui-ownership.md)
- Product Owner decision of 2026-12-24 on the mod-facing API surface (audit findings BND-01..11).
- Final re-audit of 2026-12-24 (`REAUDIT-FINAL.md`): corrections R-03/R-04/R-05/R-06/R-17/R-08.
- Product Owner decisions of 2026-12-24 (D-1..D-6): R-05 implemented, R-17/R-18/HYG-09/DT-04 exceptions and protected-config wording approved.
