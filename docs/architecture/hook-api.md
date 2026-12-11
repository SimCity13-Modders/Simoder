# Engine hook API

The engine hook API lets a mod participate in qualified `SimCity.exe 10.3.6.0` native seams
without shipping its own `d3d9.dll`. It replaces per-mod proxies: the loader owns patching, the mod
owns only a descriptor and, later, a callback.

One module owns the whole lifecycle — `crates/simoder-d3d9/src/hooks/` with `seams` (the qualified
catalogue), `registry` (ownership and lifecycle), `global` (the process-wide instance and its log),
and `types`. The mechanism stays in the existing primitives (`win32_pointer_slot`,
`win32_hook_util`, `region_engine::hooks`); a mod reaches only the registry.

## Capabilities

`api.hooks` is built per capability owner, like `api.engine`:

| Call | Meaning |
| --- | --- |
| `api.hooks.install({ seam, kind })` | Declare and install one seam hook; returns the record. |
| `api.hooks.remove(id)` | Remove a hook this capability owns. |
| `api.hooks.list()` | Every registered hook, ordered by seam. |
| `api.hooks.version` | Contract version (`1`). |

Records are frozen tables: `{ id, seam, kind, owner, generation, state }`.

## Kinds

- **`pre`** — observe the call before the stock body; may deny it.
- **`post`** — observe after the stock body and replace its result.
- **`override`** — replace the body, including running the original body on a substituted `this`.
- **`patch`** — loader-only; the loader's own operand/detour set is recorded with this kind and is
  never installable by a mod.

`override` is refused today (`HookError::UnsupportedKind`) until the method-body relocation
primitive lands; refusing is preferable to reporting a replacement that never happened.

## What may be hooked

A **mod** may only hook seams that are **procedure entries**. Call-site, immediate-operand, and data
seams (`stampHalf`, `ecoGameBounds`, `flatteningSlot730`, …) carry dimension scalars; a mod changes
them through a region profile, not a hook. The loader applies a profile's dimension seams to the
city `cEcoGame` instance only; the same `InitGame` run for the region-level instance keeps its
authored vanilla dimensions (see
[region-engine.md](region-engine.md#instance-gate-city-cecogame-only)). The loader itself patches a
wider batch (26 patches: nine detours, twelve mid-function stubs and five `imm32` operand redirects,
no retail data cell), which is recorded as `bootstrap`; nine of those are
entry seams, so a mod colliding with them sees a plain conflict, while the seventeen non-entry seams are
refused on shape first. The `StampTheMaps` write-back is the current example of the split: the four
source-side extents are gated stubs, while the destination page rect (`StampPageUnit`) is a
verified-but-unpatched retail anchor and is neither installed nor hookable.
The `CreatePixelShaderCache` and `CreateVertexShaderCache` mid-function stubs are likewise unchanged
as patches: their selectors now also rewrite the compiled pixel control-decal, data-view overlay and
terrain control-map `def` constants, and the compiled terrain-control-map vertex-shader constants,
from the active profile scalars. That is consumer behaviour inside existing bootstrap patches, not a
new mod-hookable seam (see
[region-engine.md](region-engine.md#what-remains-for-the-compiled-constant-rewrite) for the
remaining `controlMap*` render-target, `UpdatePhysicsMap`, `s14` and unmatched-vertex-name items).
Both checks are fail-closed: an unqualified name, a non-entry seam, or an unsupported kind is
rejected before any code is touched.

## Ownership and limits

- One hook per seam. A second owner is a conflict carrying the current owner, so behaviour never
  depends on installation order.
- Re-declaring a seam the same mod already owns is a **generation takeover**: the record keeps its
  id and live detour, and only the generation and kind are updated. A reloaded generation therefore
  never fails on its own previous registration.
- A capability installs and removes only its own hooks; foreign removal is refused.
- A mod may hold at most `MAX_HOOKS_PER_OWNER` (`8`) hooks across every live generation of that mod.
- A request for a generation older than the registered one is refused. Disabling or unloading a mod
  removes every generation it registered (`uninstall_owner`), so no trampoline survives a disable.

## Lifecycle states

| State | Meaning |
| --- | --- |
| `declared` | Validated and recorded; no native installer is attached to this registry. |
| `installed` | The attached installer accepted the seam, so the detour is live. |
| `bootstrap` | Installed by the loader before any mod capability existed; listed, but not detachable. |

The loader's own batch is recorded in the same registry: `hooks::PATCHED_SEAMS` is the single
catalogue, `region_engine::hooks` fails closed if the number of patches it installed does not match
that list, and every entry becomes a `bootstrap` record owned by `__base` with kind `patch`. That is
why `api.hooks.list()` reports the real installation state instead of hiding the loader's patches,
why a mod collision on a bootstrap seam is a plain conflict, and why a mod's budget is unaffected by
them (`MAX_HOOKS_PER_OWNER` applies to mods, not to the loader set).

A failed native install rolls the registration back — including the generation reservation — and a
failed native uninstall keeps the registration, so the registry never disagrees with the process.
Both outcomes reach the diagnostic observer: installs at `INFO`, refusals at `WARNING`,
`uninstall_owner` reports each removed hook, and a failed initializer's hand-back is reported as a
restore at `INFO` — all on the `simoder.hooks` source.

## Reload and staging

A live capability consults the reload-draft slot **on every call**, so a generation built while a
draft was open is not frozen forever. While the draft *is* open, `install` and `remove` are
refused: a candidate that is later rejected must not leave a hook, or a removed one, behind.

Consequence, stated plainly: **a mod that declares hooks during `onEnable` cannot be hot-reloaded**
in this stage. The candidate's declaration is refused, the reload is rejected, and the previous
generation's hooks stay live. Staging hook declarations inside `ModReloadDraft` (like keybinds and
region environments) is the follow-up that removes this limitation.

Re-declaring a seam the mod already owns — the same generation, or a newer generation loaded
without an open draft — is a **generation takeover**: the record keeps its id, live detour and
state, and only the generation and kind are updated. A failed initializer resolves exactly its own
generation (`uninstall_generation`): its own records are detached, while a record it adopted from an
older generation is **handed back unchanged** (same id, kind, state and detour), so a failed reload
never takes a hook away from the still-running generation and never leaves a detour behind.

A staging candidate (`stage_mod_for_reload`, script validation) gets a **private registry**: its
declarations validate seam, kind, limits and ownership without touching the process registry, so
validating a script never installs or removes a live hook.

## Current boundary

This stage delivers the policy layer — validation, ownership, limits, rollback, and diagnostics —
plus the script capability. Native installation is wired by the detour/relocation work, and
callback dispatch follows it; until then a registration stays `declared` and the API never claims
otherwise.
