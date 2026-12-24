# Mod lifecycle

## Discovery

`Refresh` scans only immediate real directories under the game-root `mods/` for authoring/script
mods managed by `ModManager`. Symlinks/reparse targets are rejected. Current `mod.toml` manifests
are parsed into typed models. Native DLL discovery/admission remains boot-time (Refresh does not
rescan or admit DLLs); region declarations are applied at startup and re-applied in-session when
the enabled region-declaring mod set changes.
In the Mods UI, the **Refresh** button calls `host.mods.refresh`
(`ModsActionBackend::refresh_mods` → `ModManager::refresh`) before fetching the snapshot, so the
rescan result renders immediately; a refresh error is shown in the modal feedback notice. The
Win32 backend also marks sandboxed Luau mods dirty and resynchronizes in-memory raw resources on
the game thread (the same reconciliation as a mod toggle) even when the refresh call returns an
error, because a rescan can retire an active authoring mod whose directory disappeared before
state persistence fails. If that missing active mod also declared a region, the manager record and
UI become `Missing`, and the same refresh re-applies region declarations: the missing mod's
declaration-owned profiles are unregistered, its declared templates/packages are removed (slot and
allocation pins are kept so a later re-enable restores the same identity), and the launcher's
template cache is refreshed. A still-enabled region mod whose declaration fails the pass keeps its
previous profiles (fail-closed) and reports its failure in the Mods list.
`manifest::load_stable_candidate` verifies input fingerprints before and after preparation with
bounded retries. Persistently changing inputs are rejected without publishing a partial candidate.

Directory names are display locations, not identity. The manifest `id` is the stable key. Duplicate
IDs fail with all conflicting paths. A malformed entry does not stop valid mods.
Catalogs declared in `mod.toml` participate in the same input fingerprint. A runtime worker
polls approximately once a second; it detects changes without silently applying pending versions.

Newly discovered valid mods always enter `Inactive`; Refresh never enables them.

## States and transitions

```text
discovery -> Inactive -> Loading -> Active -> Unloading -> Inactive
                         |                      |
                         `-> Failed             `-> Failed

Active + changed files -> Changed --OFF--> Inactive --ON--> Active
Active + removed folder -> Missing + registry removal
```

ON validates the complete typed definition, atomically registers all owned patches and persists
activation order. Immediately
before ON, discovery rereads the source files so an edit performed while OFF does not require a
separate Refresh. A registry or persistence failure leaves no partial patch set. OFF removes
ownership and publishes a registry generation that no longer contains the mod's patches.

The user activation order in `simoder/state.toon` is the deterministic patch order. Persistence
uses `simoder_formats::write_atomic`: a sibling temporary file, a flush, then an atomic rename
over the previous document. A new installation starts with an empty enabled list.
Every write merges the on-disk enabled list with the in-memory activation order and removes only
the IDs named by the operation (OFF or a confirmed removed folder), so a toggle never drops other
enabled mods or hand-added entries. At startup, persisted IDs whose mod directory is unavailable
or whose activation fails stay in `state.toon` and are reported once as a `WARN` naming the entries
not restored; an unreadable `state.toon` is left untouched. Each write emits
`state.toon saved by <component> (<N> entries)`.

## Refresh policy

- inactive added mod: appears OFF;
- inactive removed mod: disappears;
- active valid files changed: `Changed`, old committed definition retained;
- active files become malformed: `Changed` with diagnostic, old definition retained;
- active directory removed: patches removed, cache invalidated, persisted ID removed, UI `Missing`;
  a region-declaring active mod's declaration is unloaded by the same Refresh (profiles
  unregistered, templates/packages removed, slot/allocation pins kept, launcher caches refreshed;
  ), and native DLLs are not rescanned or unloaded by Refresh;
- duplicate active ID introduced: old definition remains until the user switches it OFF.

Refresh does not silently reload active mods. The overlay can preview complete current/pending
operations and explicitly Reload. Reload checks the displayed source fingerprint, preflights
retained vanilla tables, and replaces one registry generation while preserving activation order.
Invalid or stale previews retain the old active definition; live transactions remain per resource.
OFF applies a valid pending changed definition to the
inactive record; the following ON registers it. If changed files are invalid, OFF safely removes
the old patch but leaves the entry `Failed` until a later Refresh validates corrected files.

## Runtime refresh boundary

Registry publication is the boundary: each transition publishes a new immutable
`PatchRegistrySnapshot`, and a consumer that starts after the transition sees it.
The runtime does not install a PROP deserializer hook in this line, so it neither
rebuilds nor detaches a live game-owned resource; a future hook must consume the
published snapshot. A subsystem that copied a PROP value into another game-owned
object may still require its panel or object to be recreated; Simoder does not
guess unverified consumer layouts.

## Sandboxed Luau lifecycle

A `[scripts] language = "luau"` mod runs on `Simoder-Base`'s sandboxed `mlua` host, not in
the script scheduler. Enablement is the persisted activation order alone: a mod is loaded
because it is effectively enabled for the active region, never because it declares UI
patches, keybinds or windows. A script-only mod therefore takes exactly the same enable
path as a mod with declarative patches, and its `onEnable` runs once per enable.

The host drives the hooks of the mod's entry table:

| Hook | When | Isolation |
| --- | --- | --- |
| `onEnable(api)` | once per enable, and once per new `Simoder-Base` Lua generation | a throwing mod is logged as `WARN`; only that mod fails to load |
| `onTick(deltaSeconds)` | once per `Simoder-Base` UI sync tick, with wall-clock seconds since the previous mod tick | a throwing callback is logged, its generation stays loaded, other mods still tick |
| `onDisable()` | on disable and on clean shutdown, before the mod's capabilities are revoked | a throwing callback is logged; teardown still completes |

`onTick` and `onDisable` are captured from the same entry table as `onEnable` when the
generation is admitted, so a mod that reports through a callback needs no second script
load. A hot-reload publishes a replacement generation and discards the previous hooks
without calling the previous `onDisable`. A sandboxed Luau mod has no console: `print` is
forwarded to the attributed mod log, and a hook that raises is the only other channel it
has for reporting a failure.

## UI HotReload boundary

The optional startup setting `hotReload.enabled` in `config.toon`
(`hot_reload.enabled` in TOML) overrides the developer-mode default for
script package change detection and Luau, JavaScript and TypeScript reload. Restart SimCity after changing this setting.
The detector reports stable edits and validates manifest, script compilation and
initialization. Luau stages replacement registrations inside a transaction in Base and
JavaScript initializes in a detached QuickJS sandbox. An enabled JavaScript
package runs in the script scheduler. Stable edits to emitted JavaScript can
replace its VM when the active manifest and declared assets still match.
The JavaScript host currently runs lifecycle callbacks and routes logs. PROP
effects and delayed game actions are unavailable in this path.
TypeScript packages declare `language = "typescript"` and a `.ts` or `.tsx`
entry under `scripts/`. Simoder compiles local TypeScript modules without Node.js
and stores generated JavaScript and source maps under `mods/cache/typescript`.
TSX uses the installed Simoder-Base JSX runtime. Compilation checks syntax and
module resolution; it does not check TypeScript types. Compilation errors and
stale results leave the current QuickJS generation running. The obsolete
`hotReload.typescriptToolchain` setting is accepted and ignored.
Cache entries are authenticated with a key in the loader-owned `simoder/`
directory. This protects against cache files supplied through a mod package;
code that can modify the loader's data directory has the same user's access to
the key. The compiler runs in a limited worker process and needs no Node.js.
Luau stages the localization catalog, patches, window handlers, keybinds, interface
exports and game flags together. Initializers can call
`api.windows.wasOpenBeforeReload(id)` to republish an open window under the same ID.
Syntax, initialization and publication errors retain the previous generation.

**Region-declaring mods are not hot-reloaded.** A mod whose root declares a region (legacy
`region.toon` or Schema 4 `mod.toml`) is refused at the Luau reload entry before any staging,
script execution or profile replacement, with the named reason `REGION_HOT_RELOAD_REFUSED`; the
live generation and the active/declared region profile stay in place and no dimensions fall back
to vanilla. A script/text edit is still refused because a reload publication cannot re-stage
declarations. Enabling or disabling a region-declaring mod in the Mods menu (or via MCP
`simoder_set_mod_enabled`) re-applies or unloads its declaration immediately without a restart —
profiles, declared templates/packages and the launcher's template cache — and disable→enable is the
supported in-session way to apply an edited region tree. Non-region script/UI/prop mods keep the
hot classes above. The full matrix (hot / region / enable-disable / restart) is in the
[region authoring guide](guides/region-authoring.md#hot-reload-matrix-t9).

Place display PNGs under `ui/images/` and TOON documents under `data/` or
`locs/`. Access the immutable generation snapshot with `api.assets.image(path)`
or `api.assets.toon(path)` in Luau, and `simoder.assets` in JavaScript and
TypeScript. Paths are relative to the mod root. Image lookups return PNG data
URLs, and document lookups return a fresh parsed value. A package can include
up to 256 such files of up to 1 MiB each, totaling up to 4 MiB.

HotReload is complete only when a committed source change can update the affected
game UI, not merely the loader registry. The UI refresh transaction must refetch
the data consumed by the affected view and invalidate or reconstruct the view when
its copied state is no longer authoritative. A file save is the trigger expected
by the FileWatcher path; the resulting UI change must be observable in the running
game without restarting it, and without a region reload when the verified engine
contract permits that boundary.

The same contract covers visual inputs. Changed styles, layouts, materials and
other visual resources must be invalidated and reloaded, and a newly added image
or texture must be loadable and usable through its declared reference. A resource
or view that cannot be refreshed safely is rejected or reconstructed transactionally;
it must not leave a stale snapshot presented as current, a half-applied view, or
the active mod generation damaged. This boundary is analogous to save-triggered
Vite/React refresh behavior, but it does not assume that arbitrary game-owned
objects expose a safe in-place update operation.

## Override scope

The runtime supports finite scalar `float` operations `set`, `add`, `subtract`, `multiply`, and `divide`.
Division by zero, duplicate properties inside one mod, invalid uint32 identifiers, unsupported
types, and non-finite results fail safely. Property existence and the verified runtime metadata
type are checked when the exact vanilla resource becomes available.
