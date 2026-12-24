# Logging

The external developer console opens only after the exact-build PROP checks and hook installation
succeed. On Windows 11 24H2 and later, Simoder dynamically uses `AllocConsoleWithOptions` with
`SW_SHOWNOACTIVATE`. If this API is unavailable, logging stays in the file and the in-game UI;
Simoder does not fall back to a console allocation that steals focus. Rejected
initialization never opens a console or starts mods. Bootstrap records its result
in the proxy log; there is no watcher, reinjection loop or pre-launch compatibility
dialog. Runtime fingerprint/signature checks remain authoritative.

The game loads the colocated d3d9.dll through its normal graphics startup.
Bootstrap diagnostics use simoder/logs/proxy-bootstrap.log, with a local
application-data fallback when the installation directory cannot be written.

## Pipeline

Every producer emits the same semantic fields:

```text
timestamp | source type | source name | level | thread | message
```

Source types are `GAME`, `LOADER`, and `MOD`. A MOD source name is its stable manifest ID. Producers
never own files, console handles, or Win32 output. The central bounded queue feeds:

- the always-on file sink at `simoder/logs/sc13modloader.log`;
- the optional external DeveloperConsole sink;
- future sinks without changing producers.

The queue holds 8192 events by default (`SIMODER_LOG_QUEUE_CAPACITY`, safety range
`64..=1_048_576`). A game/hook thread copies a bounded record (16 KiB default,
`SIMODER_LOG_MAX_CAPTURED_BYTES`, safety range `256..=1_048_576` bytes) and returns. The worker
drains up to 256 records per batch (`SIMODER_LOG_DRAIN_BATCH_SIZE`, safety range `1..=65_536`) and
flushes once per batch. Overflow drops new events and emits a dropped-count warning instead of
blocking or growing without bound. Out-of-range or unparsable overrides fall back to the default;
the effective values are the process-lifetime policy and can also be set explicitly through
`DiagnosticLogPipeline::with_policy`.

## DeveloperConsole

The console is disabled by default. `simoder/config.toon` is loaded once at process startup:

```text
developerConsole:
  enabled: false
  captureGameLogs: true
  captureLoaderLogs: true
  captureModLogs: true
  level: info

devMode: false
hotReload:
  enabled: false

automation:
  sandbox: false
```

Per-mod settings are **not** stored in `simoder/config.toon`: each mod owns
`simoder/mod-settings/<modId>/settings.toon` (see [mod-settings.md](mod-settings.md)).

`devMode` and `hotReload` are **root-level siblings** of `developerConsole`, never children of it.
`developerConsole` itself is mandatory — a `config.toon` without that table fails to parse. An absent
`hotReload.enabled` follows `devMode`, so turning `devMode` on enables script hot reload unless
`hotReload.enabled` says otherwise. Both keys accept snake_case spellings (`dev_mode`, `hot_reload`) as
aliases.

Unknown keys never fail the load: the loader records them and emits a `WARN` naming each dotted path once
the console exists, for example `Unknown 'config.toon' key 'developerConsole.devMode' ignored`. That covers
the common mistake of nesting `devMode` under `developerConsole`: the setting does nothing, and the log says
so instead of the loader refusing to start with no console to explain it. One table is the exception:

- `automation` authorizes in-process game mutations, so an unknown field inside it fails the load and an
  enabled scope must either name its exact city (`regionId`, `cityId` and `cityUid`) or set
  `sandboxClass: true` with no identifiers:

  ```text
  automation:
    sandbox: true
    sandboxClass: true
  ```

  `sandboxClass` admits any game-side Sandbox city that the router validates against native region
  data, without hard-coding its ids. Explicit identifiers still narrow the scope to that exact city,
  and `SIMODER_AUTOMATION_SANDBOX` stays exact-city. `sandboxClass` without `sandbox: true`, partial
  identifiers, and `sandbox: true` with neither identifiers nor the class allowance all fail the load;
  for QA that creates a region, claims a city, or moves the camera across Sandbox cities, use the
  `sandboxClass`-only form with `regionId`, `cityId` and `cityUid` removed. The exact-scope refusals
  name the active and configured identities or the `sandboxClass`-only recipe, so a table that sets
  both `sandboxClass: true` and identifiers is not mistaken for a class-wide scope;
  the seeded file omits the key while it is `false`. `allowPromptOutsideScope` (default `true` once
  the table is armed; aliases `promptOutsideScope`/`allow_prompt_outside_scope`) lets an
  out-of-scope `load-city` ask the user in-game instead of the immediate scope denial;
  `promptTimeoutSeconds` (`10..=600`, default `120`) is that prompt's deadline and a timeout is a
  denial; a consent decision logs
  `mcp-consent id=… action=load city=6/35/1027 decision=allow|deny reason=… scope=city|region-session|none`
  . A consent-loaded out-of-scope city's exit/save decision logs
  `mcp-consent id=<consentId> action=exit city=<region>/<city>/<uid> decision=allow
  reason=consented-active-city scope=<city|region-session>` when the active identity matches the
  admission (all three ids, or region+UID with the box/city id unread), or `decision=allow
  reason=consented-active-city-unobserved` when no component has been observed yet — the host then
  forwards the admitted `consentedTarget` and the router revalidates the live identity and rejects
  any mismatch. `decision=deny reason=no-consented-city|active-city-mismatch` when the
  active city is not admitted or a positively observed city differs. The active identity
  in that line comes from the native `city_readiness_v1` observation (`RegionID`, active
  box/city id, `ActiveCityUID`) first, falling back to the UI-reported active region/city strings
  (the Base UI reports no region/city inside a loaded city, so only the native observation
  supplies the box/city id). A return-to-menu clears the admission even when the menu is reached
  through a `loading` sample, and observing the admitted region itself is not a region change
  .
  See
  [MCP DevTool architecture](architecture/mcp-devtool.md) for the precedence, the router validation
  and the routes the scope arms. The same armed scope is the single source of the native MCP
  module's `session.mutate` grant: an armed `automation` scope arms
  both the city and the grant; `sandbox: false` or an absent table denies both.
- The retired `mcp` table is no longer a root key. `mcp.allowGameActions`
  and `SIMODER_MCP_ALLOW_GAME_ACTIONS` are retired and never grant; the optional `simoder_mcp.dll`
  module derives `session.mutate` from the same armed `automation` scope documented above. An old
  `config.toon` that still carries `mcp:` keeps loading, and the loader reports it once as an
  unknown root key (`Unknown 'config.toon' key 'mcp' ignored`); delete the `mcp:` table from
  existing installs and drop `SIMODER_MCP_ALLOW_GAME_ACTIONS` from launchers. There is no separate
  MCP grant to configure.

Supported levels are `trace`, `debug`, `info`, `warn`, and `error`. Source filters and the minimum
level affect the console sink; the diagnostic file remains complete. Console allocation or
`CONOUT$` failure is non-fatal and file logging continues.

## Muting noisy logs

Repetitive records can be suppressed from the console without hiding them from the diagnostic file.
Set a `developerConsole.mute` list in `simoder/config.toon`. The motivating example is the
`EAWebKit` per-tick game-event spam:

```text
[2026-12-12 21:01:50.230] [GAME] [EAWebKit::GameEvent] [DEBUG] [T31860] ReceiveGameEventFromClient(237557144 null)
```

```text
developerConsole:
  enabled: true
  mute[1]{source,module,textPrefix}:
    GAME,EAWebKit::GameEvent,ReceiveGameEventFromClient(
```

A rule matches when every field it sets matches the record: `source` is the exact source type
(`GAME`, `LOADER`, or `MOD`), `module` is the exact source name (`EAWebKit::GameEvent`), and
`textPrefix` is a literal prefix of the message (`ReceiveGameEventFromClient(`). At least one of the
three fields is required; `source` and `module` are case-sensitive exact comparisons and
`textPrefix` is a plain prefix test, so no regular expressions are involved. `levels` accepts
`debug`, `info`, or both and defaults to `debug` only; `WARN` and `ERROR` records are never muted.

The same rule can also be written as a list, which keeps `textPrefix` readable and allows
`levels`:

```text
developerConsole:
  enabled: true
  mute[1]:
    - source: GAME
      module: EAWebKit::GameEvent
      text_prefix: ReceiveGameEventFromClient(
      levels[2]: debug,info
```

Key spellings follow the rest of the file: `textPrefix`/`text_prefix` and
`muteInFile`/`mute_in_file` are both accepted. Muting applies to the console sink only; the
always-on `simoder/logs/sc13modloader.log` keeps the complete record set unless
`muteInFile: true`, which is opt-in so diagnostics stay complete by default. An unknown field
inside a rule fails the config parse and names that field, while an unknown key beside `mute`
still only produces the usual `Unknown 'config.toon' key` warning. The loader accepts at most 32
rules and bounds `module`/`textPrefix` to 64 bytes each; an empty rule, an empty field, an empty
`levels`, or a level outside `debug`/`info` is a parse error.

Suppressed records are counted per rule instead of being printed. The console receives one bounded
`console-mute rule=<index> matched=<count> source=… module=… textPrefix=…` line after each
1000 suppressed records and once at shutdown, never one line per event. The rule index is its
position in the configured `mute` list.

## Developer render diagnostics

Surface, texture and draw-call capture is no longer a Cargo feature of Simoder and no probe file or
`diagnostics` config table is read by the host. `d3d9_frame.c` keeps only the raw runtime-armed
capture shims (`simoder_capture_armed`, null callback pointers until armed); a separately installed
diagnostic mod (`Simoder-DevTools-Diagnostics`) installs a sink through the owner-scoped
`SdDiagnosticSeamsV1` table and owns the arm switches, target selection, budgets, PNG/DXT encoding,
file output and log sources (`simoder.rt-dump`, `simoder.draw-capture`). In a default session the
capture seam is disarmed and produces no files or probe log lines. See
[ADR-0014](architecture/decisions/0014-diagnostic-seams.md) and the runtime-armed section in
[region-engine.md](architecture/region-engine.md#runtime-armed-diagnostic-seams-flg-06).

## Renderer bridge (`simoder.renderer`)

The release-enabled renderer bridge (architecture in
[renderer-bridge.md](architecture/renderer-bridge.md)) adds one loader source name,
`simoder.renderer`, on the existing `LOADER` source type. It uses the same central bounded queue,
`simoder/logs/sc13modloader.log` file sink and optional console sink as every other loader line; it
adds no new file, console handle or sink. Per-shader lines are emitted from render-thread creation
callbacks, while pack and selection lines come from the bootstrap or host-tool thread; producers only
copy bounded records into the existing queue and never perform file I/O on the render thread.

Every message starts with `BRIDGE`; fields are space-separated `key=value` tokens with bracketed
lists for variable-length fields. The line families are:

- **Lifecycle / discovery:** `BRIDGE init packs=<n> rejected=<n> active=none standalone=<path>`,
  `BRIDGE disabled reason=unverified-build-or-runtime-disabled`,
  `BRIDGE warning <text>`, `BRIDGE pack-rejected pack=<id> owner=<mod-id|standalone> reason=<text>`
  (reasons are sanitized to relative/`<path>` forms), and
  `BRIDGE authorization packs <before>-><after> active=<id|none> previous=<id|none>` /
  `BRIDGE authorization-changed refresh=begin|applied|deferred|deferred-manual-or-changed|refresh-failed reason=<text>`.
- **Programs / overrides:** `BRIDGE program id=<ps3|vs3:fnv:bytes> stage=<ps|vs> bytes=<n>
  sha256=<hex> input_id=<id> markers=[…] roles=[…]` for the first new programs (at most
  `MAX_PROGRAM_LOG_LINES = 64`), then one `BRIDGE program-log-capped limit=64`;
  `BRIDGE override program=<id> pack=<id> match=<baseline|input> bytes=<n> generation=<n>`;
  `BRIDGE override-skipped program=<id> pack=<id> reason=<ledger-full|ledger-clear-headroom|baseline-retention-exhausted>`
  (Warning, first `MAX_TARGET_MISS_LOG_LINES = 16` creations whose matching override cannot be
  tracked/cleared; the creation stays retail);
  `BRIDGE target-miss pack=<id> observed=<id> input=<id> stage=<ps|vs> bytes=<n>` for the first
  `MAX_TARGET_MISS_LOG_LINES = 16` creations that miss an active target;
  `BRIDGE create-fallback program=<id> stage=<ps|vs> origin=<function|baseline|override>
  hr=0x<8 hex>` (Warning) when D3D9 rejected a bridge override and `on_shader_created` reported a
  negative override HRESULT.
- **Selection / cache / errors:** `BRIDGE pending action=<select|reload|refresh|hot-reload|authorization|clear-retry> pack=<id|none>
  owner=<mod-id|standalone> generation=<n> overrides=<n> active=<id|none>` (or `reason=clear` /
  `reason=active-pack-missing` / `reason=mod-authorization-revoked`);
  `BRIDGE swap action=<action> active=<id|none> generation=<n> handles=<n> aliases=<n>` (Info);
  `BRIDGE swap-rejected action=<action> reason=<text>` (Warning, fail-closed rollback or Clear
  retry); `BRIDGE swap-skip program=<id> reason=baseline-retention-exhausted` (Warning; the swap
  continues without that program); `BRIDGE clear-retry action=<action> reason=swap-failed|activation-failed
  active=none` (Warning; Clear stays pending);
  `BRIDGE reset retained handles=<n>` and `BRIDGE device-created handles-cleared=<n>` (D3D9
  `Reset` keeps shaders; a new device clears the ledger); `BRIDGE warning
  rollback-release-failed stage=<vs|ps> handle=0x<hex>` /
  `BRIDGE warning swap-ledger-record-failed key=<key>`;
  `BRIDGE hot-reload-scan-failed pack=<id> reason=<text>` (Warning),
  `BRIDGE hot-reload-rejected reason=<text>` / `BRIDGE hot-reload-rejected pack=<id> reason=<text>`
  (Warning, previous generation stays; the watcher advances past the rejected edit),
  `BRIDGE hot-reload-deferred reason=pending-or-active-changed` (Info; watcher retries later),
  `BRIDGE hot-reload staged pack=<id>` / `BRIDGE hot-reload-clear staged pack=<id>` (Info/Warning),
  `BRIDGE hot-reload-watcher-spawn-failed reason=<text>`;
  `BRIDGE compile pack=<id> override=<index> stage=<ps|vs> match=<baseline|input>
  cached=<true|false> bytes=<n>` (Debug); `BRIDGE cache-read-failed pack=<id> override=<index>`,
  `BRIDGE cache-write-failed pack=<id> override=<index>`,
  `BRIDGE cache-invalidate-failed pack=<id> reason=<text>` (Warning; compilation continues from
  source);
  `BRIDGE tool-registration-failed error=<text>`; `BRIDGE warning handle-ledger-full`;
  `BRIDGE error <text>` for bounded bootstrap warnings and failed `select`/`reload`/`refresh`/
  `validate` operations.

The diagnostic volume is bounded in-process. `BRIDGE program` is capped at 64 lines, `BRIDGE
target-miss`/`BRIDGE override-skipped` at 16 lines each, discovery warnings at 32, and the separate recent-error ring (exposed by the `simoder.renderer.errors`
host tool, not a log sink) keeps at most `MAX_ERRORS = 32` entries, each truncated to
`MAX_ERROR_CHARS = 512` characters. D3DX compiler error text is sanitized to one line of at most 1024
characters plus a trailing ellipsis before it is embedded in a `BRIDGE error`/compile failure. The shader-handle ledger keeps
at most `MAX_HANDLES = 1024` records (including reserved Clear headroom); it is not logged
line-per-handle, and the `status` projection exposes only counts and up to 64 metadata records
without raw COM pointer values. Per-program and
per-target caps reset only on process restart. The hot-reload/authorization poller runs every 750 ms
and logs only on change/error, not per poll.

## Game channels

Read-only import inventory of the validated SimCity `10.3.6.0` executable confirms
`OutputDebugStringA`. Simoder hooks `OutputDebugStringA` and `OutputDebugStringW`, calls the original
function first, preserves `LastError`, copies at most the configured captured-message bound (16 KiB
default; see above) through checked current-process reads, and uses a thread-local recursion guard.
Captured events are tagged `GAME` and name the API.

The `EAWebKitClient::DebugLog` vtable hook publishes its log pipeline lock-free and checks an
atomic capture gate before reading remote text: when the hook is disarmed or the bounded queue is
full, the line is skipped without a remote read or message format. Accepted lines are read into a
bounded stack buffer and then handed to the central pipeline, so truncation, redaction and queue
semantics are unchanged. Online counters (`messages`, `queued`, `disabled`, `queue_full`,
`reentrant`, `unreadable`, `empty`) summarize gate decisions.

The executable also imports generic `WriteFile` and C-runtime formatting functions, but that does
not establish that stdout/stderr is an active logging channel. M3 therefore does not redirect
standard streams or hook `printf`, `fprintf`, or `vsnprintf`. No safe higher-level internal game
logger has yet been verified. Those channels remain explicitly uncaptured rather than guessed.
# Region-engine hardening lines

The shader-injection and VRAM hardening add two bounded WARN lines on source `simoder.region`:

- `REGION_SHADER reject reason=<reason> fallback=vanilla` — once per process when the injected
  `ps_3_0` blob fails structural/shader-blob validation; the detour returns the original bytecode.
- `city-scope vram-budget fallback=vanilla side=<m> controlRt=<px> layerAllocatedBytes=<bytes>
  controlMapBytes=<bytes> limitBytes=<bytes>` — once per adoption when a custom profile exceeds the
  layered render-target budget (default 1024 MiB; `SIMODER_RT_VRAM_BUDGET_MIB` 32..=4096). The city
  runs on the vanilla path.

Operator switches (not log fields): `SIMODER_DISABLE_SHADER_PATCH` disables only the
`CreatePixelShaderCache` substitution; `SIMODER_RT_VRAM_BUDGET_MIB` raises/lowers the VRAM limit;
`SIMODER_MAX_DECAL_RT_SIDE` sets the decal/ground-detail render-target cap in pixels (default
`4096`, clamped to `512..=8192` — the D3D9 texture ceiling; non-power-of-two values round down).
The effective cap is reported as `decalCap=` in the `layer-resolutions` line.

Timing and queue bounds are likewise operator-overridable (invalid values keep the default;
accepted values clamp to the documented safety range): `SIMODER_UI_SYNC_INTERVAL_MS` sets the
window-dispatch UI sync timer (default 250, `16..=10000`; the health check re-arms a stalled
timer after four periods, at least 3 s); `SIMODER_BRIDGE_CLOCK_MAX_AGE_MS` (default 5000,
`100..=120000`) and `SIMODER_BRIDGE_CLOCK_STALL_MS` (default 3000, `50..=120000`) set the bridge
clock freshness/stall windows; `SIMODER_BRIDGE_CHANNEL_QUEUE` (default 1024, `16..=65536`) bounds
retained bridge correlation records per channel; `SIMODER_MAX_PENDING_ENGINE_EVENTS` (default 64,
`1..=65536`) bounds the deferred engine-event queue (overflow backpressures: `enqueue` returns
`false`); `SIMODER_MAX_PENDING_UI_EVENTS` (default 256, `1..=65536`) bounds each pending
UI/app-window queue (oldest evicted and counted by
`IntegratedSimoderRuntime::dropped_pending_event_count`). `SIMODER_MAP_ICON_RETRY_MS`
(`10..=5000`), `SIMODER_MAP_ICON_REAPPLY_MS` (`50..=60000`) and `SIMODER_MAP_ICON_MAX_ATTEMPTS`
(`1..=255`) set the map-icon overlay retry policy (`MapIconTiming`, defaults 250 ms / 2000 ms /
40 attempts), read on each UI sync tick.
`simoder/region` mount refusals for an overlay above 64 MiB report the oversized declared/mounted
byte total and do not register the package.

## Region-load diagnostics ring

The `region-load` lines (`stage=load-result|save-scan|state-header|environment-decision|dx`, with
ring `kind` `load-result|save-scan|state-header|environment-decision|dx-failure`) are also kept in
a bounded process-local ring (`load_diagnostics::LoadDiagnosticRing`, `MAX_LOAD_DIAGNOSTICS = 32`,
oldest evicted, monotonic `sequence`). The ring is not a new log channel: it preserves the exact
emitted message `line` and structured tokens (`kind`, `reason`, `stage`, `regionId`, `cityUid`,
`environment`, `code`, `resource`, `detail`) so the read-only MCP `simcity_get_diagnostics` result
can expose `regionLoadDiagnostics` without scraping the log file. The route is
`{"op":"region-diagnostics"}` (read-only, no sandbox/permit/`session.mutate`); the reply is bounded
to 32 entries and stays far below the 64 MiB MCP response cap.

## Native diagnostics observations (slice 1)

The additive native host table `SdObservationApiV2` exposes five read-only, bounded observations:
`host-status`, `region-load`, `surface-lane`, `runtime` and `logs`. They are not new log channels;
`region-load` returns the same ring snapshot above, `surface-lane` returns the always-on ring from
`resource_bridge::surface_observation`, and `host-status`/`runtime` return bounded projections of
the build assessment and `ModsUiSnapshot` (never raw `config.toon`, `native_trust.toon`, state
files, tokens or arbitrary paths).

The `logs` observation is a host-owned bounded reader for the existing
`<owner logs dir>/sc13modloader.log` file sink. It scans only the last `1048576` bytes (dropping a
partial first line), accepts optional `contains` (1..=256 bytes), `source` / `modId` tokens
(1..=64 characters, matched as `[token]`), `level` (`trace|debug|info|warn|warning|error|patch`)
and `limit` (`1..=200`, default `100`), combines filters with AND, and returns the newest matches
oldest-to-newest. Each returned line is clipped to `1024` Unicode scalar values (ending with `…`).
Selected lines are first pre-budgeted at `96 KiB` of raw UTF-8; the authoritative bound is then
applied to the **escaped/serialized JSON response**, which is capped at `240 KiB` by dropping the
oldest selected lines until the complete `serde_json` encoding fits, leaving headroom below the
`256 KiB` observation envelope even for control characters, quotes, backslashes and emoji.
`matched`, `returned`, `scannedBytes` and `truncated` make the scan/limit/budget clipping explicit.
A
missing file returns `available:false, reason:"log-missing"`; the caller cannot select a path.
Requests are bounded to `8 KiB` and responses to `256 KiB`; see
[native-module-boundary.md](architecture/native-module-boundary.md#native-diagnostics-observations-and-tool-registration).

## Layer variant resolution

On a final custom city adoption the loader logs one `Info` line on `simoder.region`, after
`city-scope`:

```text
layer-variant side=<m> variant=<quality|balanced|minimal> source=<default|config>
```

`source=default` is the maintainer-approved side resolver (`2048 m`/`4096 m` → `quality`,
`8192 m`/`16384 m` → `balanced`, `32768 m` → `minimal`); `source=config` is an explicit per-city
`layerVariant` declaration. A `vram-budget` fallback to vanilla logs `city-scope … reason=vram-budget`
and no final `layer-variant` line. The line is informational only; it does not change the budget
(`SIMODER_RT_VRAM_BUDGET_MIB`, default 1024 MiB) or `payload_too_large` contracts.

## Unknown-environment custom-size refusal (crash guard)

When the state-header environment is unregistered **and** the matching saved city state is not
retail-sized (`first_map_side != 128`; the state header itself carries no map side), the loader
refuses the load instead of falling back to retail and emitting the generic `102`:

```text
region-load stage=state-header outcome=refuse code=102 reason=unknown-state-environment env=0xE11F2425 state_side=512 retail_side=128 ids=region=42 city=1030 detail="custom-size state under an unregistered environment; retail fallback refused because loading it under vanilla dimensions is unsafe"
```

The same refusal is kept in the bounded diagnostics ring (`kind=state-header`, `reason`,
`environment`, `regionId`, `cityUid`, `code=102`, `detail` with `state_side`/`retail_side`, and the
exact `line`). For that load epoch the two shipped load-result seams (`SendRegionLoadResult`,
`EndRegionLoad`) forward failure `result=1` and the forced record names the refusal cause:

```text
region-load stage=load-result outcome=failed result=1 message_id=10014 code=102 reason=unknown-state-environment env=0xE11F2425 state_side=512 retail_side=128 registered=0x534D0000 ids=region=42 city=1030 detail="custom-size state under an unregistered environment; retail fallback refused because loading it under vanilla dimensions is unsafe"
```

instead of `0`, driving the game's load-failed dialog (`10014` / telemetry `102`) rather than
entering the city. A retail-size
(`128 x 128`) or map-less state with an unknown environment keeps the existing `outcome=reject`
retail fallback; a registered environment is unchanged. No log file scraping or new log source is
involved.

### WARN scope

- The save-scan WARN (`region-load stage=save-scan outcome=warn code=102 reason=unknown-save-environment …`)
  is emitted only when the scanned city state is **non-retail** (`first_map_side != 128`). A normal
  retail-size (`128 x 128`) or map-less save with an environment outside the mod registry is a quiet
  retail fallback: no WARN and no ring entry; the `city-scope custom=false … reason=environment-unregistered`
  INFO explains the fallback.
- On the state-header path, only a custom-size stale save is reported (the dedicated
  `outcome=refuse` WARN + ring entry above, plus the forced `load-result … result=1`). Retail-size
  or map-less unknown environments are quiet and keep the existing retail fallback; a registered
  environment is never warned about. The old `outcome=reject` state-header WARN is no longer emitted
  for the quiet retail fallback (the pure `rejected_state_environment_line` builder stays for the
  diagnostics contract/tests).
- The saved/declared mismatch record (`stage=environment-decision`, below) is a WARN because it
  requires a declared mod region-template environment that disagrees with the save; a vanilla or
  retail save has no declared template environment (`declared=none`), so the quiet retail fallback
  never emits it.

### Concrete failure reason on a failed `load-result`

Every failed `load-result` record now carries a `reason=` token, so the last line a load emits
before the engine's `SC_CITY_LOAD_FAILED_ERROR 102` names the condition instead of only
`outcome=failed`:

```text
region-load stage=load-result outcome=failed result=1 message_id=10014 code=102 reason=<token> [env=<0x…|none>] [state_side=<n> retail_side=<n>] [registered=<…|none>] ids=region=<id> [city=<uid>] detail="<hint>"
```

- `reason=` is one of `unknown-state-environment`, `no-environment-source`,
  `saved-declared-environment-mismatch`, `dx-resource-failure`, or `unattributed` when the loader
  observed no cause in state (it never reuses `outcome=failed` as a reason). `ok` and `add-failed`
  keep their result/message mapping and never carry a failure `reason=`.
- The `cEcoGame::InitGame` state-header adopter stores the cause for the load epoch **without
  logging it**: the absent environment (`env=0`) becomes `no-environment-source`; an unregistered
  state-header environment becomes `unknown-state-environment` with the bounded `registered=` list;
  an accepted or deliberately-retail registered environment stores nothing. Only a failed load
  consumes the cause, so a successful retail fallback (a vanilla city in a modded session) stays
  quiet — the no-false-WARN policy is unchanged. A custom-size refusal adds `state_side=` and
  `retail_side=`.
- The same named tokens are in the ring entry (`kind=load-result`, `reason`, `environment`, `code`,
  `detail`) and the emitted `line` is the exact record above. The pending cause is cleared when the
  result is recorded, so the next load starts clean.
- **Player-facing alert (requirement 4):** the same failed result also publishes a bounded
  `LoadFailureAlert` (`load_diagnostics::load_failure_alert` / `latest_load_failure`) as
  `ModsUiSnapshot.loadFailure`: `reason`, `code`, `messageId`, `hint`, optional refusal `detail`,
  `regionId`, `cityUid`, `environment` and a monotonic `sequence`. `Simoder-Base`'s `mods-ui`
  renders it as the dismissible `load_failure_modal` (`modal.overlay`), so the player sees the
  concrete reason, code, message id and hint instead of relying only on the retail generic `10014`
  dialog. `add-failed` names `result=3` / `100142`; an `unattributed` failure names that no cause
  was observed in state. A successful `load-result` clears the alert, so a normal Vanilla/retail
  load (or a successful retail fallback) shows no modal. The alert is a read-only projection of the
  same attribution as the `load-result` line and ring entry — it adds no log line and no WARN.

### Saved/declared environment mismatch record

When the city's saved environment and its declared region-template environment disagree,
`decide_city_environment` refuses both and the load stays on the retail path. Next to the existing
`city-scope pending reason=saved-declared-environment-mismatch …` (Info) and `region-profile:
source=vanilla reason=saved-declared-environment-mismatch …` (WARN) decision lines, the loader
emits one `region-load` record that carries the `102` mapping, the ids and the concrete fix hint:

```text
region-load stage=environment-decision outcome=warn code=102 reason=saved-declared-environment-mismatch saved=0x11112222 declared=0xE11F2425 ids=region=22 city=1030 detail="the saved city environment and the declared region template disagree; load with the matching mod or recreate the city"
```

It is emitted at most once per `(saved, declared, region, city)` process lifetime (bounded
`EnvironmentMismatchLedger`), recorded in the diagnostics ring as `kind=environment-decision` with
`reason`, `stage=environment-decision`, `code=102`, ids and `detail`, and it is the only new WARN
 adds (`declared` exists only for a declared mod region template).

### Copy-control shader path

When the runtime-compiled `copyControlMapToHeightMap` substitution fires, the loader logs one Info
line per control side on `simoder.region`:

```text
REGION_SHADER copyControlMap path=runtime body=neutral-4tap control_rt_side=<4096|8192>
```

The mounted pixel-cache lane already reports `REGION_UV mounted side=<m> families=…`; both lanes
now ship the same neutral 4-tap RG-decode body (`def c2.z = 0`, control-side constants) from one
owner, resolving the same session-published control side (: a `4 km` city in a `4 km + 8 km`
session gets `4096` on both lanes; a published `1024` keeps retail bytes), so the line identifies
which copy-control path executed without changing load behaviour.
When the selector keeps the game's original bytecode it emits one bounded Info line per reason
(`no-profile` | `name` | `vanilla` | `ambiguous`):

```text
REGION_SHADER copyControlMap skip reason=<no-profile|name|vanilla|ambiguous>
```

`no-profile` = no published custom control side (an unresolved declaration pre-scan on a cold
compile, or a Vanilla-only session with no custom profile published); `ambiguous` = defensive
fail-closed only for several declared non-vanilla profiles with a published side below the custom
range (the normal multi-profile case publishes the largest custom side and substitutes); `vanilla`
= published non-custom city scope, an armed `2 km` custom profile (published side `1024`), or
`control_rt_side == 1024`; `name` = unreadable/non-matching shader name. The selector also logs
bounded observations of
the native shader-cache record (`EBX` is a 0x150-byte record with a 20-byte header and the ASCII
name at `+0x14`): the first 64 cache entries and any record with a `copy`/`Copy` hint, name
match or bytecode-body match, at most 96 lines per process:

```text
REGION_SHADER copyControlMap record idx=<n> ptr=0x<VA> read=<ok|failed> match=<none|0x14> bytecode=<none|stock|patched|unread> name="<record name>" bytes=[<first 32 bytes hex>]
```

`idx` is the pixel-shader cache record call index; `match` is the located name offset (`none` on a
non-copy record); `bytecode` is the compiled-body identification (`stock` = retail 120-byte copy
body; `patched` = canonical 4-tap body already in the pixel cache; `none` = unrelated program;
`unread` = program pointer unreadable); `name` is the printable record name at `+0x14` (e.g.
`SP_Graphics/...`); `bytes` shows the record prefix. The copy record also logs
`REGION_SHADER copyControlMap path=runtime body=neutral-4tap control_rt_side=<4096|8192>`. The cold compile
resolves the session-published control side from the resolved declaration pre-scan before
`activateRegionEnvironment` and the city scope exist, so a declared custom city cold
load logs the `path=runtime` line above; several declared profiles no longer skip as `ambiguous`.
