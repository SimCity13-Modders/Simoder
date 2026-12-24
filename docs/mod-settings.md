# Per-Mod Settings (`ModSettings`)

Per-mod settings are the single-owner persistence and API layer for mod-owned configuration.
Each mod owns exactly one settings document; there is no cross-mod
settings API and no `modId` parameter on any runtime surface.

## Storage

Settings live at `<installation>/simoder/mod-settings/<modId>/settings.toon`.

- **Owner:** `simoder-formats::mod_settings` is the single owner of the path, schema and
  serialization. No other component writes this file.
- **Format:** strict TOON with an object root. A non-object root, duplicate keys or malformed TOON
  is rejected rather than repaired.
- **Bounds:** `MOD_SETTINGS_MAX_BYTES = 64 KiB`, `MOD_SETTINGS_MAX_DEPTH = 16`,
  `MOD_SETTINGS_MAX_KEYS = 256`. Documents exceeding any bound are refused.
- **Identity:** `modId` is validated against a strict allowlist before it is used as a path
  component; traversal, separators and non-allowlisted characters are rejected.
- **Atomicity:** writes go through `simoder_formats::persist::write_atomic` (temp file + `fsync` +
  atomic replace), so a crash never leaves a half-written `settings.toon`.
- **Symlinks/reparse points:** the settings directory and file are rejected if they resolve through
  a symlink or Windows reparse point.
- **Schema:** a mod may supply an optional `ModSettingsSchema`; when present it is applied with
  `#[serde(deny_unknown_fields)]`, so unknown keys fail the load instead of being silently dropped.

## Runtime APIs

All three runtime surfaces expose the same own-mod-only contract: the host binds the caller's verified
`ModIdentity`, there is **zero cross-mod API**, and no method accepts a `modId`.

### Native DLL ABI v2

The additive `SdSettingsApiV2` table is delivered through the optional
`SimoderModule_SetSettingsApiV2` export. A module that does not export it keeps working without
settings. The table provides `get_settings`, `set_settings`, `patch_settings` and `reset_settings`.
After the owning mod is deactivated or drained, calls return `SdResult::Stale` instead of touching
persisted state.

### Luau mod API (`api.settings`, host-built)

The Simoder host builds a frozen `api.settings` table (`version = 1`) with `get()`, `set(tbl)`,
`patch(tbl)` and `reset()`, and passes it in the per-mod `api` table to Base-hosted Luau mods; the
same host contract backs `simoder.settings` in standalone Luau/JS/TS VMs. Per
[ADR-0012](architecture/decisions/0012-host-built-mod-api-surface.md), host-built interface-only
tables are product surface for Base-hosted Luau with host equivalents for standalone VMs, and Base
does not re-implement them. The table is
invalidated on mod reload or disable through generation admission: a retained reference cannot
write after its generation closes.

### Script VMs (Luau and JS/TS)

Script VMs expose a frozen `simoder.settings` object (`version = 1`) with `get()`, `set(obj)`,
`patch(obj)` and `reset()`. It is bound to the mod's `ModIdentity` and is refused during `onDisable`
or after the mod has been retired.

## MCP host routes

The MCP host exposes three developer-tool routes over the same store. Unlike the runtime surfaces
above, these routes accept an explicit `modId`; it is validated against the same strict allowlist
before use, and 100% of path and schema safety is delegated to `simoder-formats::mod_settings`.

- `mod-settings-get` — read-only (`ROUTED`); accepts a validated allowlisted `modId` and returns
  that mod's persisted TOON settings (`exists`, `format`, `values`).
- `mod-settings-set` — owner-bound mutating route (`AUTHORIZED_ROUTES`); requires a semantic v7
  `session.mutate` permit; accepts a validated allowlisted `modId`, a `values` object, and an
  optional `merge` flag (replace vs merge/patch).
- `mod-settings-reset` — owner-bound mutating route (`AUTHORIZED_ROUTES`); requires a semantic v7
  `session.mutate` permit; accepts a validated allowlisted `modId` and removes `settings.toon`.

Owner binding is enforced by the host: a session cannot read or write another mod's settings, and
the mutating routes are denied when `session.mutate` is not granted (see
[logging.md](logging.md) for how that grant derives from the armed `automation` scope).

Mod runtimes (Native DLL, host-built Luau mod API, Luau/JS VMs) never accept a `modId`: they are strictly
own-mod identity with zero cross-mod API. Only these MCP developer-tool routes take an explicit
allowlisted `modId`.
