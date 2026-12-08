# Dev UI overlay and AppWindow game bridge

Status: implemented for the Simoder UI Inspector release (`MiamiCenter/Simoder-UI-Inspector#1`).
These are generic, low-level primitives: no inspector-specific branch exists in Simoder or Simoder-Base.

## Multi-language mod manifests

A Schema 2 `simoder.authoring` mod may declare both runtime entries:

```toml
[scripts]
language = "luau"
entry = "scripts/init.luau"

[dev_ui]
entry = "dev_ui/inspector.js"
```

- `[scripts]` keeps its existing single-entry contract and runs through the sandboxed VM.
- `[dev_ui]` declares the optional direct `EAWebKit` overlay. The entry must be a `.js`
  file under `dev_ui/`, is discovered by the existing Dev UI trust pipeline, and requires
  the same explicit SHA-256 approval in **Mods → Native DLLs**.
- Legacy mods that declared their only JS `[scripts]` entry under `dev_ui/` keep working;
  discovery prefers `[dev_ui]` when present.
- Both entries participate in the manifest fingerprint and staged-file stability checks,
  so editing either invalidates pending reloads.

A `[dev_ui]`-only mod remains a valid authoring payload; it simply has no Luau runtime.

## Window-to-game RPC

Every standalone `AppWindow` page gets a bounded bridge to the owning mod's approved
overlay:

```js
window.__simoderGameRpc(op, args) // Promise<{ ok: true, result } | { ok: false, error }>
```

The page posts `{ windowId, gameRpc: { requestId, op, args } }` over the WebView2 IPC
channel. The host:

1. verifies the envelope's window id belongs to a live AppWindow,
2. resolves the window's owning mod id from the window spec,
3. looks up that mod's **approved and enabled** `dev_ui` script,
4. evaluates `{"op": op, "args": args}` on the active `EAWebKit` view on the game thread,
5. returns the script's JSON reply to the requesting page.

Limits and security properties:

| Property | Value |
| --- | --- |
| Allowed script | only the window owner's approved `dev_ui` entry |
| Request id | `[a-z0-9._-]`, 1–64 bytes |
| Operation | `[a-z0-9._-]`, 1–128 bytes |
| Arguments | at most 256 KiB serialized JSON |
| Concurrency | at most 8 in-flight evaluations |
| Timeout | 8 s per evaluation |

A page cannot invoke another mod's overlay, an unapproved overlay, or an arbitrary
script. The bridge carries data only; all DOM authority stays in the approved overlay.

## Per-page evaluation cache

`eval_active_view_script_cached` installs the overlay function once per page and script
digest, then invokes it through a small dispatcher:

```js
window.__simoderDevUiCache["<digest>"] = function (packet) { ... }
```

This path is used only by the AppWindow bridge. Other evaluation paths keep the
historical semantics of re-evaluating the overlay source per packet, so existing
overlays that rely on that behaviour are unaffected. A game view reload drops the cache
and the next request reinstalls the function.

## Compatibility notes

- Existing `dev_ui` tool and keybind dispatch is unchanged; the five inspector MCP tools
  continue to work without the window.
- The bridge is inert when the game window dispatch is not ready; callers receive a typed
  error and can retry.
- Cached evaluation removes only parse cost: the overlay function body still executes for
  every packet, so state must live on `window` (the inspector keeps its node registry in
  `window.__simoderDevtoolsAgentState`).
