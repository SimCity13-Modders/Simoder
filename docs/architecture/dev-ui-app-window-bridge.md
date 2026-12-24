# Dev UI overlay and AppWindow game bridge

> **Build gate (ADR-0015):** The `[dev_ui]` direct-DOM developer overlay pipeline — discovery,
> SHA-256 trust, keybinds, MCP tool manifests/dispatch, overlay rects, clipboard polling and
> AppWindow overlay bootstrap — is compiled only with the off-by-default Cargo feature
> `dev-ui-overlays`. Default/release builds ship a stub: no `dev_ui` mods are discovered or
> approved and no overlay bootstrap is emitted. Development builds that need overlays (for example
> UI Inspector) must enable `--features dev-ui-overlays`. Generic host primitives remain in the
> production host: `SdSemanticHostApiV2::eval_ui_js`, `SdToolApiV2::register_tool` /
> `HostToolRegistry`, and `NativeTrustStore`/`NativeModUiRecord` admission. Full ownership of
> the overlay policy by a DevTools/diagnostic mod is tracked as the BND-09 residual in ADR-0015.
>
> **Asset ownership (ADR-0015 / BND-08):** Game UI CSS/font/`.layout` composition is owned by
> Simoder-Base UI (`ui/src/applicator/game-assets/`). AppWindow sync packets carry
> `gameLayoutsRaw` and Base fetches raw rewrite-mode CSS/fonts from the host
> `/game/raw/assets.json` endpoint; the EAWebKit launcher receives raw `gameCssRaw` payloads
> through a bounded asset-request handshake. The host serves only raw DBPF resources.

AppWindows share a GameRpc bridge for approved Dev UI mods. The native EAWebKit Inspector extends that bridge through the developer feature described below.

AppWindows share a GameRpc bridge for approved Dev UI mods. The native EAWebKit Inspector extends that bridge through the developer feature described below.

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

A mod can register script keybinds and declare Dev UI keybinds in the same package.
Give each action a distinct ID. The registry preserves bindings from the other
source when either source reloads, and user overrides keep using the existing
mod and action IDs.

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

## Opt-in EAWebKit inspection sessions

The standard x86 DLL includes the transport for the qualified SimCity and EAWebKit
builds because the UI Inspector is a user-facing product path and AppWindows remain in the
release artifact; this is the Product Owner exception recorded in
[ADR-0013](decisions/0013-windows-ui-binding-family-and-appwindows.md). `tao`/`wry` (and their
transitive `windows`/`webview2-com` internals) stay in release, while all first-party Win32/COM
calls use the single `windows-sys 0.61` binding family. The host exposes
the isolated origin only to an AppWindow explicitly opened with `inspection = true`
through Base. The flag defaults to false and grants no trust by itself.
The approved Dev UI source pins a generated `web-inspector.json`
bundle. AppWindow serves the bundle on an isolated local WebView2 origin with a
content security policy. The frontend and transport operate without a network
listener. The mod supplies all panels and commands. The host checks approval and
the script digest before serving the verified bundle and admitting requests.
No native session is attached until the approved window requests one.

The approved AppWindow parent can call `inspector_open`, `inspector_send`,
`inspector_poll` and `inspector_close` on its existing GameRpc bridge. One live
session binds a window, mod and owner generation to the selected game View.
Requests use the original EAWebKit Inspector message shape. Poll replies carry
bounded asynchronous message batches and refresh the window's lease. The
`commandCapacity` field reports the available slots in the native command
queue. The AppWindow sends commands in order up to the capacity of its last
poll, then checks again before forwarding the next group.

EAWebKit owns the Inspector frontend and backend lifetimes. Simoder supplies the
auxiliary SDK View, routes only that View's callbacks, denies its original file
navigation and initializes an in-memory protocol shim. The ordinary UI tick and
the debugger's nested event callback drain the same command queue. A lost
window, an expired lease or a document transition closes the native controller.
Closing its debugger listener exits a pause. The UI tick then disconnects and
destroys the auxiliary SDK View after the nested debugger loop returns.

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