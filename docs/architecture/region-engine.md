# Region Engine (`simoder-d3d9::region_engine`)

Runtime mechanism for non-standard city dimensions (`4096 m` … `65 536 m`) isolated per active
city `environment`, while ordinary `2048 m` cities keep the unmodified retail fast path in the
same game session.

`Simoder` owns only the execution mechanism and the ownership/capacity isolation of the native
state it patches. No map layout, height pyramid, or terrain generator is defined here; those are
mod concerns (`Simoder-OpenSCP`, `Simoder-Mod-Examples`).

## Environment profiles

`RegionEnvironmentRegistry` maps `environment_id -> CityDimensionProfile`
(`side_meters`, `eco_side`, `f0_side`, `physics_face`, `control_rt_side`).

- `CityDimensionProfile::new` and `Deserialize` share one validator, so power-of-two bounds and
  the `UpdatePhysicsMap` divisibility rules (`physics_face % eco_side == 0`,
  `control_rt_side % physics_face == 0`) cannot be bypassed.
- Registration is owner-scoped: an `environment_id` belongs to exactly one owner. The registry is
  a dynamic map with no fixed per-owner or global profile count cap; memory is bounded by the
  declarations the loader admits, not by an arbitrary count.
- Every mutation re-derives the lock-free `ActiveRegionScalars` and `custom_active` flag from the
  stored state (`refresh_active`), so the x86 fast-path flag can never disagree with the active
  profile after a replace, prune, or unregister.
- Every custom-dimension decision goes through one predicate,
  `RegionEnvironmentRegistry::is_city_custom_active`: a custom profile is active **and** its
  `environment_id` equals the EGB environment of the most recently initialized `cEcoGame`
  instance (`ActiveRegionScalars::city_environment`, published through the
  `cEcoGame::InitGame` instance gate). The region map view therefore keeps the retail terrain
  constants; see [Two-level custom-dimension gate](#two-level-custom-dimension-gate). Four seams
  are documented profile-level exceptions: the paired near height/normal RTT pushes
  (`TerrainHeightRtSide`, `TerrainNormalRtSide`; see [The physics/blocking map](#the-physicsblocking-map)
  and the height/normal RTT paragraph below), the Bullet collision extents (`CollisionAddTerrain`),
  and the region-grid cell-scale clamp (`TerrainRegionGridScale`). All four read only the
  profile-level `custom_active` flag; with a custom profile selected while the region map view or a
  Vanilla `2048 m` city runs, they keep the profile values (the documented profile-only exposure of
  those sites). With no custom profile selected (Vanilla-only session, menu) they replay retail.
- A **declared region city** is custom even when its derived dimensions equal the retail `2048 m`
  profile (the Schema 4 `2 km` city class: `eco 128`, `f0 256`, `physics 256`, `control 1024`).
  `region_apply::apply_region` registers every declared city through
  `RegionEnvironmentRegistry::register_declared_city_profile`, which stores a `declared_custom`
  mark beside the profile; `RegisteredProfile::is_custom` is `declared_custom || !is_vanilla()`,
  and `refresh_active`, the state-header adopter, the region-bootstrap overlay and the bootstrap
  city scope all use it (`state_environment_is_custom`). The instance gate therefore accepts the
  `2 km` city's env and applies the profile-derived bounds/grid over the authored state metadata;
  the custom rendering/resource lanes keep the retail contract for that class (retail layer table,
  verbatim resource mount, no shadow override, no `pathsTopDown` veto). A plain registered
  `CityDimensionProfile::vanilla()` selection (`register_profile`) is **not** declared custom and
  keeps the retail path.
- `replace_owner_profiles(owner, entries)` validates the whole post-replacement set under one
  lock before mutating, prunes the profiles a new generation no longer registers, collapses
  duplicate `environment_id` entries to the last value, and restores vanilla scalars when the
  active profile is pruned.

### Where `environment_id` comes from

`environment_id` is a city's `environment` group — a **32-bit value that already exists in install data**,
not an argument the engine hands to a constructor. Verified sources:

| Source | Evidence |
| --- | --- |
| city save header | `Simoder-OpenSCP/sc-save/src/lib.rs:129-140` (`Header::environment`, `u32`) |
| region state resource | `sc-properties/src/region_state.rs:184-192` (`RegionState::environment`, keyed by its TGI group) |
| editor region catalog | `sc-properties/src/region_bootstrap.rs:102` (`catalog(ep1)`) |

`region_bootstrap::catalog` against a retail `SimCityDataEP1.package` enumerates **15 regions**, each with
its group and site list; `0xB12DE348` matches the value asserted by `region_bootstrap.rs:300`, so the
catalog reads the same identity the rest of the ecosystem uses. A region's site `0` satisfies
`state.environment == group`, while the other sites carry their own city groups — so a declaration's
per-city `environment` compares against the **city** group, never the region group.

Registry keys stay `u64` so the scripted ABI does not change, but the domain is 32-bit: a declaration
cannot legally name an environment outside the game's group space.

`Simoder` learns the active region as the game's `RegionID` **string** (`win32_ui_sync.rs`, fed by
`Simoder-Base/ui/src/applicator/anchors/region-view.ts:87` for the per-region mod context), while
every installed-data source above is keyed by environment group. `RegionState` carries no id or name
of its own, so that mapping is not derived from the resource. The on-disk city saves close the join
for installations that have them: the runtime's native observation of the entered city picks the
city's saves, falling back to the region's, and decides its environment from the readable saves (see
[City saves](#city-saves)) or, when the city has none yet, from the mod's declared region template
(see [Fresh city: declared-template fallback](#fresh-city-declared-template-fallback)). A mod can
still drive `activateRegionEnvironment` directly.

### Resolving a city's environment

The loader does not receive the environment group as an argument; it resolves it from installed data in
`simoder-formats`:

1. `region_environment::resolve_city_environment(package, template, site)` looks the template up by the
   display name its metadata declares, selects the site row, and reads that site's state resource.
   `region_environment::template_environments(package)` is the enumerating form the startup pass uses:
   every template of the package with each city site's environment.
2. `region_state::environment_from_state_bytes` reads a single state blob through the shared framing and
   returns its big-endian `environment` word.
3. `region_engine::activation::decide_city_environment(saved, declared)` combines the environment the
   city's own saved state reports with the environment its declared region template bakes, and
   `adopt_decided_environment` activates the registered profile.

The adoption is fail-closed: `activate_environment` alone leaves the previous city's dimensions in
place when the requested environment has no profile, which would silently apply another city's
configuration. Adopting an undeclared environment therefore clears, and reports
`EnvironmentAdoption::VanillaUnregistered` so the caller can log it. Two sources that disagree adopt
neither (see [Fresh city: declared-template fallback](#fresh-city-declared-template-fallback)).

A site id is **not** a city identity — `1026` exists in every template as a slot index — so the pair
(template name, site id) is the key. The template name reaches the loader through
`UiSyncReply::active_region_template`, filled by `Simoder-Base` from `GetRegionDetails`
(`template.name`). The city slot comes from the runtime's native observation (see
[City saves](#city-saves)); the UI-side `UiSyncReply::active_city_uid` is only its fallback, because
the region panel that maps a box to its `uid` is gone once a city is loading.

#### State framing (verified against 24 retail saves)

Both the region package's site state and a city save share one framing, big-endian throughout:

| Offset | Field |
| --- | --- |
| `0` | state version: `17`, `18` or `20` |
| `4` | game id (`0x622B9CD7` in every observed save) |
| `8` | scripts version: `0x1123389E` on version 20, `0x0F5716BC` on version 17 |
| `12` | addon count `N` (`0`, `17`, `18` observed) |
| `16` | `N` addon records, 8 bytes each |
| `16 + 8·N` | **environment group** |
| `environment + 4` | skill count (`1` in every observed save) |
| `environment + 8`, `+ 12` | the single skill record `0xFD8D1022`, `0x0F5716BC` |
| `environment + 16` | saved tick counter |

The addon count, not the version, decides where the environment sits; treating offset 12 as the version
is what makes version-17 saves look like they use a different layout. The skill record is the frame's
anchor: a blob whose skills do not decode as `0xFD8D1022` / `0x0F5716BC` is not a state blob and is
rejected rather than read at a guessed offset. `region_state` owns this framing once; `region_city_state`
reuses it for saves and adds no second copy.

#### City saves

A city's environment is also readable offline from its saved state, which is what makes automatic
adoption possible without asking the UI for it:

```
<Documents>\SimCity\Games\<accountHash>\<regionId>\<cityUid>\state_file_<ticks>_<epochMs>.egb
```

`region_engine::save_root::simcity_save_root` resolves `<Documents>` through `FOLDERID_Documents`
(OneDrive redirection and localized folder names included) and discovers the 16-hex
`<accountHash>` directory instead of hardcoding it; several account directories make the choice
ambiguous, so adoption is skipped rather than reading another account's saves.

`region_city_state::environment_from_city_state` parses the decompressed bytes of that file.
`<regionId>` is the game region id and `<cityUid>` is the slot index described above; the number in the
file name is a tick counter, not an environment.

The loader learns the identity of the city being entered from the runtime's own observation, not from
the UI report. While a city is finalized, `Simoder-Base` probes the game's `ActiveCityUID` and
`RegionID` through `RequestGameData` (`Simoder-Base/ui/src/applicator/phase-observer.ts`) and sends
the pair as `UiSyncReply::city_readiness_v1`; `win32_ui_sync` already receives that packet for the
`engine.city.ready` event. The same packet also chooses the save scope, so a real UI flow that
loses the region panel still adopts the entered city's environment (verified
2026-12-10 on retail `10.3.6.0`: the observation named region `8` / city `1027` while the UI-side
region context was `null`).

`save_environments::adoption_scope` applies one fixed order:

1. the observed city — `city_readiness_v1` gives both ids, and a zero id cannot name a save
   directory, so the pair is used only when it is complete;
2. the UI-reported city slot (`UiSyncReply::active_city_uid`), `Simoder-Base`'s
   `gSessionManager.mRegionTarget` / `.mBoxTarget` resolved against `GetRegionDetails`;
3. the region-wide scan when only a region is known;
4. nothing, which adopts nothing and leaves the active environment untouched.

`win32_ui_sync` runs the scan only when that scope changes, never per UI tick. The scope selects one of
the two scans:

- `save_environments::scan_city_environments(save_root, region_id, city_uid)` reads only that city's
  saves. One city may have several saves; they must agree, and disagreement is `Ambiguous`.
- `save_environments::scan_region_environments(save_root, region_id)` is the last resort when no city
  is known. It reads every city directory of the region, so a multi-city region whose saved
  environments differ is `Ambiguous` — precisely the case the city scope resolves.

Both scans report `None` when nothing is readable, `Single(environment)` when the readable saves agree,
and `Ambiguous` when they disagree. The scans read at most 64 saves, at most 8 KiB decompressed per
save, reject compressed saves above 64 MiB, and never follow a symbolic link or reparse point out of
the save root. The decision that consumes `Single`/`None` is described below.

#### Fresh city: declared-template fallback

A brand-new city has no readable save yet: the create/claim flow writes its first
`state_file_<ticks>_<epochMs>.egb` at claim time, and a city load that starts before the save exists
(or before the UI reports the city readiness) would otherwise reach `cEcoGame::Read` with **no profile
selected**, so the engine runs vanilla `2048 m` dimensions against `8192 m` city data and the load
fails with `SC_CITY_LOAD_FAILED_ERROR 102`. The declaring mod's region package already bakes the same
environment, so the loader resolves it from installed data instead of waiting for a save
.

The region-declaration pass (`region_engine::region_declaration_loader`; startup and live re-apply) resolves one
`DeclaredRegionTemplates` table: every declared `region.toon` resource package is opened (links and
reparse points refused, `MAX_DECLARED_PACKAGE_BYTES` bound), `template_environments` enumerates its
editor templates, and each template's display name is stored with its `(city site, environment)` rows.
A row is retained only when the registry already has a profile for that environment, so the table can
never select a profile no mod registered. The first mod that declares a template name keeps it. Templates and city sites are dynamic
maps with no fixed count cap; a declared `region.toon` is bounded by the strict TOON document
byte ceiling (`TOON_MAX_FILE_BYTES`) and the package by `MAX_DECLARED_PACKAGE_BYTES`. The table
lives in `IntegratedSimoderRuntime::declared_region_templates`.
An unreadable package, a package without a region catalog, and a template whose environment nobody
registered are attributed `Debug`/`Warning` lines and only disable the fallback; they never reject the
declaration itself.

Two activation points use the table:

1. **Region view, before the city is picked.** When the UI reports a new
   `UiSyncReply::active_region_template`, `win32_ui_sync` resolves the template **without a site**. A
   template that declares exactly one city environment (the installed SuperFlat templates do) selects
   its registered profile immediately, seconds before `loadGame`, which is what removes the
   fresh-city load race.
2. **City entry.** The city-entry decision adds the table's site-specific answer as the `declared`
   input and runs `decide_city_environment(saved, declared)`:

| `saved` | `declared` | Decision | Registry effect |
| --- | --- | --- | --- |
| `Some` | `None` or equal | `Adopt { source: SavedCityState }` | activate the saved environment |
| `None` | `Some` | `Adopt { source: TemplateDeclaration }` | activate the declared environment |
| both, disagreeing | — | `Mismatch` | **nothing** (fail closed; previous selection kept) |
| `None` | `None` | `Unknown` | **nothing** (absence is not evidence of vanilla) |

Resolution never guesses: an unknown template name (every retail region), a template whose city sites
disagree and no site was supplied, and a site the template does not declare all resolve to no value, so
retail regions keep the untouched vanilla fast path and a multi-city custom template only resolves from
a known city slot. A mismatch between the saved and declared environment keeps the previous selection:
the [`two-level custom-dimension gate`](#two-level-custom-dimension-gate) then keeps the custom path
closed for that city's `cEcoGame` instance because the instance publishes a different environment.

Every decision emits exactly one `region-profile:` line (source name `simoder.region`) so the
fresh-city path is observable in a release-ish build, exactly once per scope/template change:

```text
region-profile: source=city-state reason=saved-city-state env=0xE11F2425 side=8192 ids=region=23 city=1026 template=OpenSCPHalfCoast saved=0xE11F2425 declared=0xE11F2425
region-profile: source=template-declaration reason=fresh-city-template-declaration env=0xE11F2425 side=8192 ids=region=23 city=1026 template=OpenSCPHalfCoast saved=none declared=0xE11F2425
region-profile: source=vanilla reason=no-city-environment env=none side=vanilla ids=region=8 city=1027 template=RetailCapeTrinity saved=none declared=none
region-profile: source=vanilla reason=saved-declared-environment-mismatch env=none side=vanilla ids=region=23 city=1026 template=OpenSCPHalfCoast saved=0x11112222 declared=0xE11F2425
```

`source` is `city-state`, `template-declaration` or `vanilla`; a decision that adopts an environment
nobody registered reports `source=vanilla reason=environment-unregistered`. The region-view activation
reports `reason=region-template` and `ids=template=<name>`, and a declared template that cannot resolve
without a site reports one `Debug` line with `reason=template-ambiguous`/`template-site-unknown`.
Per-save scan failures stay on their own `Debug` lines as before.

When the adopted profile is custom, the same decision emits one additional bounded line carrying the
[`layer-resolution policy`](#layer-resolution-policy) table and memory estimate (the Lua
`activateRegionEnvironment` selection logs it too), so a probe run shows exactly which render-target
sides the mount armed:

```text
layer-resolutions variant=quality side=8192 control=4096 decal=4096 contour=512 lot-uv=4096 grass=4096 road=8192 memory=619.3MiB-layer/448.0MiB-rgba8/1792.0MiB-rgba32f allocated=747.3MiB-layer clamp=none raised=control,decal
```


### Selection contract

`activateRegionEnvironment` and `clearRegionEnvironment` are owner-scoped: live `Simoder-Base` may
select or clear any registered environment, while a mod may only select an environment it
registered itself and may only clear a selection it owns. Both calls are refused inside a reload
draft (publication is a transaction) and in a staging host.

This keeps per-environment isolation meaningful — no mod can switch another mod's dimensions — and
it supplies the actuator the runtime path needs: before this rule, selection was reachable only
from `Simoder-Base`, and nothing selected an environment at all.

### Hot-reload publication

`UiStateHost::publish_mod_reload` commits one Luau generation as a single transaction:

1. `RegionEnvironmentRegistry::replace_owner_profiles` validates and commits the staged region
   profiles (the only effect that can reject a draft on its own).
2. `IntegratedSimoderRuntime::replace_mod_authoring_effects` commits windows, keybinds, skip-intro
   and composed UI patches.
3. If step 2 fails, the previous owner profile snapshot is restored, so a rejected reload never
   leaves region profiles, windows, keybinds, or game flags half-applied.

Staging hosts (`allow_external_effects == false`) validate a `registerRegionEnvironment` profile
and return success without touching the process-wide registry, and `getRegionEnvironment` returns
`nil`. A reload draft accepts registrations only from `EngineOwner::Mod(id, generation)` that
matches the draft owner and generation; any other caller is rejected instead of being attributed
to the reloading mod.

Measured reload limits (retail `10.3.6.0`, `8 192 m` city loaded):

- Reloading a mod that has no region declaration is safe: the city keeps running, the `8 192 m`
  selection survives untouched, and the next city reload re-initialises the external grid.
- Reloading the region mod that supplied the startup `region.toon` declaration is **not**
  selection-safe. Step 1 is an exact replacement and the draft holds no profiles of its own —
  region declarations are applied at startup and on a live enable/disable but are never re-staged
  into a reload publication —
  so `replace_owner_profiles(owner, [])` prunes the environment and `refresh_active` falls back to
  the vanilla `2 048 m` scalars silently, with no loader line. The in-draft refusal of
  `activateRegionEnvironment` is correct but does not preserve a profile the declaration created:
  the already-loaded city object keeps running, yet the next city load is refused by the game
  (`Unable to load the city at this time`), and no `region-profile:` adoption line or grid `init` line
  appears for it. A restart re-registers the declaration and re-selects the environment. A runtime
  disable/enable now re-applies the declaration: disabling unregisters the owner's profiles
  and retires the package, and re-enabling re-registers the same environment/slot, so a later city
  load works again after the re-enable (or a restart). The script-edit hot reload remains refused;
  disable→enable is the supported in-session edit path.

## Mod region declarations (`region.toon`)

A mod ships its declaration as `region.toon` in its root directory, beside `mod.toml`. The name and
extension follow the workspace rule for documents that authorize loader behavior: the strict `.toon`
family (`state.toon`, `native_trust.toon`, `keybinds.toon`) loaded through
`simoder_formats::load_strict_toon`, which owns the 1 MiB bound, the UTF-8 check, and the
symlink/reparse-point rejection. The manifest's TOML is not used for declarations.

```text
region:
  id: superflat
  resources[1]: assets/terrain.package
  city[2]{box,environment,sideMeters}:
    box-a,4096,4096
    box-b,8192,8192
preferredSlot: 15
```

The document is a `deny_unknown_fields` schema (`simoder-mods::region_document`) whose `region` key is
the `RegionDeclaration` parser, so every rule listed for a declaration applies here before the
loader sees anything: non-empty id, non-empty `box`, environment `0` reserved, no duplicate
environment, buildable `CityDimensionProfile`, relative-only resources, and no retail package name.
`preferredSlot` is optional and is a suggestion only: it is honoured only when the position is free
and outside the two retail ranges (see [Region slot assignment](#region-slot-assignment)). The value
is a **region-list position**, not a city environment, a template key, or a dimension.

Each city may also declare an optional `rasters` map from data-raster role to side in pixels
(`{"terrain.height": 1024}`); every entry is validated against the
[data-raster resolution policy](#data-raster-resolution-policy-authored-package) and a size the
policy does not derive fails the declaration instead of being accepted or resized.

#### `environment` is a selector, not a package property

A declaration's `city.environment` is the environment group the engine keys the dimension profile by;
it must equal the environment the city's save state reports, which is the environment baked into the
mod's region package (the EcoGame state resource group). The engine cannot change what a package
reports, so two region packages that bake the same city environment cannot both be active: the
registry owns one profile per environment. The installed SuperFlat `4 km`/`8 km`/`32 km` packages are
three builds of the same `OpenSCPHalfCoast` template and all bake `E11F2425` (`3776914469`), so only
one of them can drive a city at a time — see
[One city environment per active mod](#one-city-environment-per-active-mod).

#### Secondary rasters at 32 km are derived, not declared

`sideMeters` alone is enough for every supported size.
`simoder-mods::region_manifest::derive_secondary_sides` scales the vanilla profile by
`side_meters / 2048`:

| Field | Derivation | Ceiling |
| --- | --- | --- |
| `ecoSide` | `128 × k` | `2 048` |
| `f0Side` | `256 × k` | `4 096` |
| `physicsFace` | `256 × k` | `MAX_DERIVED_PHYSICS_FACE = 2 048` |
| `controlRtSide` | `1 024 × k` | `4 096` |

The `physicsFace` ceiling is Simoder policy taken from live measurement, not a retail rule. Before
it existed, the linear value at `32 768 m` was `4 096`, and a city declared that way crashed
deterministically while reading its EcoGame state — access violation at
`SimCity.exe+0x6129E3` (`mov ecx,[edx+8]` with `edx = 0xF4F4F4C0`, so the read targets
`0xF4F4F4C8`), reproduced twice with identical `EIP`/`ESP`/`EBP`. No `region-profile:` adoption line and
no external zoning-grid `init` appear for that load, so the failure is in retail
`cEcoGame::Read`/`InitGame` before the custom path is reached. The same city with
`physicsFace = 2 048` loads; it provisions the `127 × 127` grid, 16 129 chunks, and restores 248
parcels on save + reload.

At `32 768 m` the derived profile is therefore `ecoSide = 2 048`, `f0Side = 4 096`,
`physicsFace = 2 048`, `controlRtSide = 4 096` — the measured-working combination. The derived
values for `4 096` and `8 192 m` are unchanged (`physicsFace` stays `512` / `1 024`), as is the
vanilla `2 048 m` profile.

The four fields remain optional overrides, so a mod may still declare an explicit profile instead
of the derived one:

```text
city[1]{box,environment,sideMeters,physicsFace,controlRtSide}:
  superflat-city,3776914469,32768,2048,4096
```

That is an explicit override only; no supported side needs it to load.

A mod without a `region.toon` is normal and logs `Debug`; a malformed or invalid document logs one
`Warning` attributed to the mod (source type `MOD`, source name = mod id) with the concrete parser or
file error, and the other mods still load.

### Startup sequence

`region_engine::region_declaration_loader::load_and_apply_region_declarations` owns the pass:

1. read every enabled mod directory (`ModManager::enabled_mod_directories`, activation order) and
   parse the documents that exist;
2. skip a later declaration of an already-declared region id with a `Warning`, and skip a region id
   the `region,slot` grammar cannot represent the same way, so one mod cannot fail another;
3. reject a declaration whose city `environment` an earlier enabled mod already declares, with one
   actionable `Warning` naming the owning mod and region, the environment (decimal and hex) and the
   two resolutions — see [One city environment per active mod](#one-city-environment-per-active-mod);
4. load `simoder/region_slots.toon`; if it exists but cannot be read or parsed, log one `Error` and
   apply nothing (the file is never overwritten from a partial state);
5. assign slots for the whole run with `assign_region_slots` and write the map back through
   `write_atomic` only when it changed; a declared region whose stored slot is a retail region-list
   position is migrated to a free slot in this step and the migrated map is persisted;
6. apply each declaration with `apply_region` and `owner = mod id`, logging `Info` with the mod,
   region id, slot, and city count;
7. resolve each applied declaration's `region.toon` resource packages into the declared-template
   table (`DeclaredRegionTemplates`, see
   [Fresh city: declared-template fallback](#fresh-city-declared-template-fallback)) and hand it to
   the runtime, so a city load that happens before its own saved state exists can still select the
   registered profile.

The call chain is `win32_loader.rs` (loader startup) →
`runtime::IntegratedSimoderRuntime::initialize_mods_and_base` (before the mandatory base check, so a
declaration never depends on a packaged script) → `IntegratedSimoderRuntime::apply_region_declarations`
→ `load_and_apply_region_declarations`. Because the decision logic sits in the region engine and the
runtime method, it is exercised off-Windows by `crates/simoder-d3d9/tests/region_declarations.rs`; the
Windows loader call stays a single line. A game with no declarations and no sidecar performs no write
and behaves exactly as before.

At runtime the same pass runs from
`IntegratedSimoderRuntime::refresh_region_declarations_after_mod_change`, called by the Mods
backend after `set_enabled` / `refresh_mods` (in-game Mods menu and MCP `simoder_set_mod_enabled`).
It is a no-op unless the enabled region-declaring mod set changed: toggling an ordinary mod never
re-synthesizes a region. When a region-declaring mod is disabled, its declaration-owned profiles are
unregistered before the pass (so a newly enabled mod may claim the same environment) and its
package is retired by the next resource sync. Slot and allocation pins stay persisted, so
re-enabling restores the same identity. A still-enabled mod whose declaration fails the pass keeps
its previous profiles (fail-closed) while the failure is published to the Mods list. A Luau reload
publication never re-stages a declaration (see
[Hot-reload publication](#hot-reload-publication)), so the script-edit reload refusal stays
fail-closed; disable→enable or restart applies an edited region mod. Removing a declaration does not
release its stored slot, so a region keeps its identity across runs.

### Launcher cache refresh after a live re-apply

The retail launcher fills `cLauncher3D.mDataCache.mRegionTemplateMap` (from `RegionTemplates`) and
`mUserRegions` (from `PlayingRegions`) once at preload, and the Create Game carousel reads only
`mRegionTemplateMap`. Mounting a declared package in-session updates the native query but not that
page cache. After a live re-apply the UI tick runs
`region_engine::region_template_refresh`: a strict-ES5 script in the active EAWebKit view re-queries
both datasets through the game's own `Client.RequestGameData` binding, hands them to the game's own
`SetRegionTemplates` / `SetUserRegions`, and re-renders the Create Game carousel when its controls
are mounted. The refresh is bounded, throttled, retried for a non-launcher view and re-armed on a
view change; it never throws into the page and never deletes region saves. The Play/Resume grid's
data cache is updated but it is not force-re-rendered over another open panel.

### One city environment per active mod

`RegionEnvironmentRegistry` keys exactly one `CityDimensionProfile` per city `environment` and
rejects a second owner. Because the environment is baked into the region package (the EcoGame state
resource group), **two active mods whose packages report the same city environment cannot both
dimension a city**, even if their declarations name different sizes.

The loader therefore rejects the colliding declaration before any slot is assigned or profile is
registered, and logs one `Warning` attributed to the mod. The message names the environment as a
decimal value and as `0x…`, the region and mod that already own it, and both resolutions:

```text
Mod 'simoder.superflat-region-4km': region 'superflat-4km' is rejected: city environment
3776914469 (0xE11F2425) is already driven by region 'superflat' of mod
'simoder.superflat-region'. One city environment can only have one dimension profile, so both
size mods cannot be active at once. Disable all but one of them, or rebuild this mod's package
so it bakes a distinct city environment id, then restart.
```

The first enabled mod wins, deterministically; the rejected declaration is counted by
`RegionDeclarationReport::skipped_colliding_environments`, takes no slot, and registers no profile.
This is a fail-closed diagnostic, not a partial load. The scripted
`registerRegionEnvironment`/`replace_owner_profiles` paths reject the same collision with the same
actionable text.

**Authoring fix:** a mod author who wants two size mods active at once must rebuild each package with
a distinct city environment id. The environment is baked by the region authoring builder
(`sc-properties/src/region_authoring/retail.rs::city_group` = `fnv1_lower("openscp_halfcoast_city_environment")`
for the OpenSCP HalfCoast builder); a distinct value also requires a distinct region-template identity
for the package (template key/name and region group), so the game treats it as a new region instead
of the packaged one. Only then can a size mod declare its own `environment`.

## Region slot assignment

The document never carries a decided slot (item 3,
). The loader allocates **one persistent slot per declared region**;
`preferredSlot` only suggests one, and the suggestion cannot force the decision or displace a region
that already occupies the position.

Two retail ranges are held out of reach and owned by `region_engine::region_slots`:

- **region-list positions**: `region_bootstrap::catalog` enumerates 15 installed retail region
  templates in `10.3.6.0`, and the recorded live catalogue lists 14 ACTIVE templates with
  `priorityOrder` `1..=14` plus the tutorial entry. The retail catalogue therefore owns positions
  `0..=14` (`VANILLA_REGION_SLOT_COUNT = 15`, `is_vanilla_region_slot`), and a custom region is only
  allocated from `15` upward;
- **retail city box slots**: retail templates number their boxes `1026..=1041` (Gallia has the
  widest observed template, 16 boxes), so `VANILLA_SLOT_FIRST = 1026`,
  `VANILLA_SLOT_LAST = 1041`, `VANILLA_SLOT_COUNT = 16` (`is_vanilla_slot`).

`is_reserved_slot(slot)` is the single predicate over both ranges — allocation skips it, a
preference is never honoured through it, and stored-slot migration checks it. The sidecar parser
still refuses a line that claims a retail **city box** slot, but accepts a legacy retail
**region-list** position so the next run can migrate it.

`RegionSlotMap::assign` makes the single-region decision and reports `SlotOutcome`:

| Situation | Slot | Outcome |
| --- | --- | --- |
| Free, non-retail preference (e.g. `15`) | the preference | `Preferred` |
| Retail region-list preference (e.g. `9`) | lowest free slot | `Reassigned(ReservedVanillaRegionSlot)` |
| Retail city-box preference (e.g. `1030`) | lowest free slot | `Reassigned(ReservedVanillaSlot)` |
| Preference held by another region | lowest free slot | `Reassigned(SlotTaken)` |
| No preference | lowest free slot | `Reassigned(NoPreference)` |
| Region already stored on a free slot | its stored slot | `Existing` |
| Region stored on a retail position (e.g. `superflat,9`) | lowest free slot, persisted | `Reassigned(VanillaStoredSlot)` |

A reserved, taken, or legacy stored preference is **remapped, not rejected**, and the reason is
reported, so a typo cannot make a region unusable and a stored slot can never keep a mod's region in
a retail position. is the stored-slot case: the sidecar held
`superflat,9`, and slot `9` is a retail region-list position, so the loader migrates it to `15`, logs
one `Warning` naming the mod, the stored slot and the assigned slot, and persists the migrated map.
A stored slot that is already free and non-retail is never rewritten: re-declaring a region returns
`Existing` and keeps its slot whatever the declaration now suggests.

The loader logs one line for every remap, attributed to the mod:

- `Warning` for a legacy stored retail position (`stored on slot 9 … re-assigned to slot 15`);
- `Info` for a preference the loader did not grant (`assigned slot 15 instead of the suggested one
  (slot 9 is a region-list position owned by a retail region)`).

`region_slot_assignment::assign_region_slots` owns the batch the loader holds. It sorts requests by
region id before allocating, so two regions suggesting the same slot diverge deterministically
(region-id order, never declaration order), and it returns the outcomes in request order. The batch
is all-or-nothing: it validates and assigns on a copy and commits only when every request succeeded,
so an invalid region id, a duplicate region, or an exhausted map leaves the caller's map untouched.

### Persistence

`RegionSlotMap::to_text` writes one `region,slot` line per assignment, ordered by region id, and
`parse_text` restores it. A map therefore always renders the same bytes, and the sidecar is
diff-friendly. `parse_text` rejects the whole file on a malformed line, an id the grammar cannot
represent, a repeated region, a repeated slot, or a retail city box slot; a partially trusted map
would let two regions share a slot on the next run. Storing the sidecar is a document write, not a
new store: the loader uses the shared `simoder-formats::persist::write_atomic`, and reads it through
the shared `simoder_formats::load_strict_text` (same link rejection and size bound, because the body
is the `region,slot` grammar rather than TOON).

The sidecar lives at `simoder/region_slots.toon`, beside `state.toon`, `native_trust.toon`, and
`keybinds.toon`.

`apply_region` reserves the declaration's slot before registering any profile and releases a newly
reserved slot when registration fails, so a rejected declaration leaves neither a slot nor a profile
behind. The startup pass assigns the slot for the whole run first, so a slot already stored for the
region makes `apply_region` report `Existing` and the stored slot is kept.

#### The slot sidecar is not the game's region list

`simoder/region_slots.toon` orders only Simoder's declared regions; it never edits game data, and
`applied region '…' on slot 15` is a loader-side allocation, not a write to the game's Regions
screen. The game builds that list at startup from the region-template packages in `SimCityData\`
(`SimCityDataEP1.package` is the retail catalogue: 15 templates, and the source of
`region_bootstrap::catalog`) and from user region saves; `SimCityData` is game-owned. A declared
region is streamed from its mod package instead, and the live re-apply refreshes the running
launcher's cached template list ([Launcher cache refresh after a live re-apply](#launcher-cache-refresh-after-a-live-re-apply))
so it is listed without a restart.

Older builds copied the mod's region package into `SimCityData\` as a static `000_*.package` (for
example `000_superflat_region.package`) so the game would load it. Such a leftover adds the OpenSCP
package's template (`OpenSCPHalfCoast`, key `2012907934`, `priority_order 1` — cloned from the
retail `CapeTrinity` donor, which also has priority 1) beside the retail catalogue, so the mod
region appears in a retail position. The streaming mount
(`region.toon -> resources[]`, `REGION_PACKAGE_PRIORITY = 900`, no static `000_*.package`) is the
supported route, and the sidecar migration (`superflat,9` → `15`) cannot undo a static deploy
because it never wrote the game list.

The loader performs a **read-only diagnostic** on this at startup: every non-stock
`000_*.package` found in `SimCityData\` is logged as a `Warning` that names the file and states
that it is *not the game's region list* (a stale pre-streaming deploy loaded as a region template
beside the retail catalogue can shadow a vanilla region; log context
`simoder.region`, e.g. `non-stock static region package '000_superflat_region.package' detected in
SimCityData: it is not the game's region list ...`). The check is bounded (≤4096 directory entries,
regular files only, no symlink following) and **never deletes, moves, renames or migrates game
files**; the repair stays manual:

Repair for an existing install (the loader does **not** auto-delete or rename game files; it fails
closed to this manual procedure):

1. Close the game.
2. Inspect `C:\Games\SimCity\SimCityData\` and back up — move outside `SimCityData`, for example to
   `C:\Games\SimCity\SuperFlat-stale-backup\` — every non-stock `000_*.package`. The stock set is
   `SimCity_App`, `SimCity_Audio_*`, `SimCity_DLC0`, `SimCity_Game`, `SimCity_Graphics`,
   `SimCity_RegionTerrain0`, `SimCity_RegionTerrain1` and `SimCityDataEP1`; never edit or delete
   those.
3. Keep the mod package in `C:\Games\SimCity\mods\<mod>\assets\` (for example
   `simoder.superflat-region\assets\superflat.package`); it is mounted from `region.toon ->
   resources[]` at load.
4. Optionally check `C:\Games\SimCity\simoder\region_slots.toon`: the current build writes
   `superflat,15`; a legacy `superflat,9` migrates automatically with one `Warning` on the next
   start, and deleting the sidecar resets only Simoder's slots (not game data).
5. Restart the game: the region list is rebuilt from installed packages, so the 14 retail ACTIVE
   templates plus the Tutorial entry return and SuperFlat appears as an additional mod region.
6. If a retail entry is still missing after the restart and no `000_*` remains, capture
   `simcity_get_region_templates` and compare the stock `SimCityData` package sizes/timestamps
   against a clean install (repair or reinstall the stock data); do not edit stock packages.

### Failure surfacing (T7)

Region declarations fail closed per mod and per region without aborting startup or other mods.
What is surfaced where (offline part of T7; the live in-game row and engine dialogs stay as noted):

- **Loader log** (existing lines, no new message ids): per-mod warnings for a rejected legacy
  `region.toon`, duplicate region id, colliding city environment, unreadable sidecar/allocation
  state, and schema-4 `schema4-mod-failed` / `schema4-region-failed` / `region-framework` lines
  (attributed to the mod; the named rule id and location are in the line, context `simoder.region`).
- **Loader report**: `RegionDeclarationReport::failures()` returns attributed
  `RegionDeclarationFailure { mod_id, region?, rule, message }` records in refusal order. Schema-4
  failures carry the validator's stable `RuleId` (or `region-failure` for allocation/synthesis) and
  the region name; legacy failures carry a compact reason id (`region-declaration`, `region-id`,
  `region-name`, `environment`, `region-slots`, `allocation-state`). Any region-declaring mod that
  was not applied and has no specific record gets one generic `region-declaration` entry ("see the
  mod log for the named reason"). Messages are bounded to 480 characters (`MAX_FAILURE_MESSAGE_CHARS`).
- **Mods list** (`Simoder-Base` `mods-ui`): `ModsUiSnapshot.regionFailures`
  (`{ modId, region?, rule, reason }`; reason bounded to 512 chars) carries every failure; for a mod
  that is also a `ModManager` entry the same bounded reason is attached as
  `authoringMods[].regionFailure`. The Mods list renders a danger **`Failed`** badge plus the reason
  on that mod's card (authoring and per-region views); schema-4-only region mods without a
  `ModManager` record render their own failure card from `regionFailures`. The mod's script state
  and other mods are unchanged — the `Failed` badge reports the region declaration, not script
  execution, and a later clean pass clears the failures.
- **Attempting to load a refused region / save-version mismatch**: the game's generic *Unable to
  load the city* dialog is engine/native and is **not** replaced or faked by Simoder; the named
  reason is available in the region-load diagnostics ring/log lines and the Mods-list reason above
  (owns the engine load-code mapping; no custom dialog, no automatic save migration or
  backup in this slice — the save-compat decision flow of ADR-0005 §6 remains open).
- Live verification of the in-game Mods row and the save-mismatch UI (DoD) stays with the
  live-validation pass; references: [region authoring guide](../guides/region-authoring.md#limits-to-know-before-authoring),
  [ADR-0005](../architecture/decisions/0005-regional-mods-framework.md#implementation-status-2026-12-15).

### Coexistence rules for a region mod

A mod author who installs a region alongside other region mods must satisfy:

1. **Unique region id** — `region.id` keys the `region,slot` sidecar. Two enabled mods declaring the
   same id cannot both apply; the later enabled declaration is skipped with a `Warning`.
2. **Unique city environment** — `city.environment` must match what the mod's region package bakes
   (the EcoGame state resource group) and must not be shared with another enabled mod. Two mods that
   bake the same environment cannot both be active; the later declaration is rejected with the
   actionable diagnostic described in
   [One city environment per active mod](#one-city-environment-per-active-mod). The installed
   SuperFlat packages all bake `3776914469` (`0xE11F2425`), so they are mutually exclusive until they
   are rebuilt with distinct city environments and region-template identities.
3. **`preferredSlot` is a suggestion** — it names a region-list position, not a dimension, template
   key, or environment. Positions `0..=14` belong to the retail catalogue and `1026..=1041` to retail
   city boxes; a value inside either range is remapped to the lowest free position with a logged
   reason, and a legacy stored retail position is migrated on the next startup.
4. **One slot per region, persisted** — the loader owns the decided slot in
   `simoder/region_slots.toon`; a mod cannot pin a slot by declaration, and removing the mod does not
   release the slot.

## OpenSCP native-8K runtime vs generic Simoder scaling

**Status: Accepted — ADR-0008 (accepted by the PO 2026-12-18; [link](decisions/0008-native-8k-vs-generic-scaling.md)).**
The OpenSCP native-8K path is a generated 8192 m map plus its own D3D9 proxy: SCMOD binds
`payload/runtime/d3d9.dll` and `OpenSCP-map-runtime.ini` to `SimCity/d3d9.dll` and
`SimCity/OpenSCP-map-runtime.ini`, and that runtime rewrites contour/stamp pixel shaders through a
device-level twin cache (reserving `r31`/`c223`). It cannot coexist with Simoder: both are the one
`d3d9.dll` proxy ([release hygiene](release-hygiene.md)) and both would own the same contour/stamp
programs, while this module's r7 lane requires the retail payloads and rejects pre-patched ones.
Simoder's accepted direction (ADR-0008, Accepted) is therefore the generic scaling strategy —
profile-derived data/UV/density/RT sides
([layer-resolution policy](#layer-resolution-policy)), mount and creation-time shader retargeting
([spare-uniform lane](#worlduv-spare-uniform-lane), universal `vs_3_0`/
`ps_3_0` transform), r7 far-LOD ([r7 programs](#r7-far-lod-terrain-programs-0x40212004)) and
chunk-ready page contracts (256 m chunks / 2048 m pages, page tables and reserved constants); the VS retargeting that the OpenSCP
runtime does not implement is covered here generically. Overlay/data-view coverage is own
contract, and native-8K data import remains a separate, optional data/schema question (deferred as
recommended). The accepted decision, proven/open status and remaining open decisions are recorded in
[ADR-0008](decisions/0008-native-8k-vs-generic-scaling.md); evidence is
ignored investigation evidence (2026-12-12) §2.3–2.4,
ignored investigation evidence (2026-12-13),
ignored investigation evidence (Rev 2, 2026-12-18),
ignored investigation evidence (Revision 3/v2, 2026-12-18),
ignored investigation evidence (2026-12-18), and
////////.

## Installed native surface (`SimCity.exe 10.3.6.0`)

All seams are resolved fail-closed by `ResolvedRegionSeams::resolve_retail` (`VerifiedHint`
RVA + instruction prefix, retail `.text` SHA-256 check) before the first byte is patched.
Trampolines are emitted `PAGE_READWRITE`, sealed `PAGE_EXECUTE_READ`, and only then are `.text`
jumps written (`with_slot_protection` + `PageProtectGuard`).

| Kind | Seam | Purpose |
| --- | --- | --- |
| entry detour | `cZoningGrid::Init` / `Shutdown` | bind / release the RAII external chunk buffer (see below) |
| entry detour | `TerrainScaleSetter` | `flatScale` from the active profile (horizontal UV half extent) |
| entry detour | `ZoningGridRemoveParcel`, `ZoningGridPointQuery`, `ZoningGridPolyQuery`, `ZoningGridAddOrUpdateParcel`, `ZoningGridParcelQuery` | external `cZoningGrid` chunk dispatch |
| loader-owned entry detour | `TerrainForestTopDownTextures` (`0x007F_FEF0`) | marks active pages dirty once after a city ↔ region context change so the forest top-down target is re-baked with a clearing `EcoMapUpdate`; no per-frame reads when no generation is pending |
| loader-owned entry detour | `TerrainPageUpdate` (`0x0080_C0C0`) | sets the `page+0x54` dirty byte when a page leaves load stage `7`, forcing one clearing `EcoMapUpdate` after every `Create` |
| mid-function stub | `EcoGameGrid` | `[esi+44Ch]` `eco_size_x/y` pair |
| mid-function stub | `EcoGameBounds` | `cEcoGame` `PlayArea` mirror feeding the derived `PlayCell` fields |
| mid-function stub | `TerrainPhysicsFace` | Bullet `physicsFace` push — sizes the `u16` raster `UpdatePhysicsMap` samples |
| mid-function stub | `CollisionAddTerrain` | Bullet `AddTerrain` horizontal extents → profile `side_meters / 2` (profile-level gate, see below) |
| mid-function stub | `TerrainRegionGridScale` | `cTerrainRegion` LOD grid clamp (`0x007F_BB66`, `cmp [esi+0x25110], 6`): scales the retail `60`/`40` X/Z cell counts by the renderer preset's terrain-mesh factor (profile-level gate; see below) |
| mid-function stub | `BuildMapBlockingF0Reader` | `PointSampleOriginalHeight` F0 row stride `shl ecx, 8..12` (gated; the variant name records the earlier `BuildMapBlockingGeometry` attribution) |
| mid-function stub | `OriginalHeightSamplerCall` | `PointSampleOriginalHeight` coordinate converter → profile `f0_side` mapping |
| mid-function stub | `MapBoundsTerrainBoundsStage` | terrain bounds-stage `mMapBounds` `[128,128]` pair → profile `(eco_side, eco_side)` |
| mid-function stub | `MapBoundsTerrainMipStage` | terrain mip-size `mMapBounds` pair → profile `(eco_side, eco_side)` terrain map dimensions |
| mid-function stub | `StampHalf` | `StampTheMaps` source lower-left `mPosInRegion - side_meters / 2` (render gate, see below) |
| mid-function stub | `StampWidth` | `StampTheMaps` source-width bound `side_meters / (2048 << mip)` (render gate) |
| mid-function stub | `StampAlignX` / `StampAlignY` | `StampTheMaps` `GetOrthoOffset` source widths → profile `side_meters` (render gate) |
| mid-function stub | `CreatePixelShaderCache` | `copyControlMapToHeightMap` `ps_3_0` substitution |
| mid-function stub | `CreateVertexShaderCache` | terrain `vs_3_0` control-map UV retarget (`1 / side_meters`) for runtime cases; the compiled terrain family is retargeted at mount time to the reserved spare uniform (`c255`, see below) and this seam forwards those programs unchanged |
| mid-function stub | `D3DXCompileShader` | runtime HLSL-compiled grass billboard `vs_3_0` UV retarget (`1 / side_meters`), seen between `D3DXCompileShader` and the wrapper's inline `CreateVertexShader` (see the paragraph below the shader-cache selectors) |
| loader-owned entry detour | `TerrainRenderScriptInit` | terrain RenderScript graph initializer (`0x0080_27C0`); after the retail body disables the `pathsTopDown` program node through retail's own per-node switch, custom city scope only (seam 30, see below) |
| IAT pointer slot | `D3dxCompileShaderIat` | the single `d3dx9_43!D3DXCompileShader` import slot both compile wrappers call, covering the pixel wrapper the vertex call site does not; log-only in the shipped build (fail-closed slot verification, untouched forward, bounded `REGION_D3DXCOMPILE iat seen` lines) |
| `imm32` | `ControlExtentX` / `ControlExtentY` | `SetupOrthoViewForControlMap` extent readers → process-owned `side_meters` |
| `imm32` | `RegionDecalBoxDepth` | `cRegionDecals::BuildVertexBuffer` box z extent (`0x00D2B5BC`, separate `.rdata` `2048.0f`, not `0x00D23738`) → process-owned `side_meters` |
| `imm32` | `RegionDecalBoxMin` / `RegionDecalBoxMax` | `cRegionDecals::BuildVertexBuffer` box x/y extents (`-1024` at `0x00D229EC` / `+1024` at `0x00D037FC`) → `-side_meters/2` / `+side_meters/2` |
| `imm32` | `RegionDecalTransformOffset` / `RegionDecalTransformMatrixOffset` | `cRegionDecals::SetTransform` z offsets (`subss [0x00D037FC]` at `0x0044_379A` / `0x0044_38FB`) → `−side_meters/2` |
| `imm32` | `RegionDecalTransformScale` | `cRegionDecals::SetTransform` `1/1024` normaliser (`0x00D2A4B0`, shared with another `1/1024` reader at `0x003E_EDF3`) → `1/half` (`2/side_meters`), matching PS `c218.x` |
| `imm32` | `FlatteningSlot730` | `[1.0, 0.0, 1/side, 0.5]` shader constant |
| `imm32` | `CameraConstrainTarget` | `cCameraControllerGlide` constraint (`CAMERA_CONSTRAIN_SCALE`) |
| `imm32` | `TerrainHeightCellUnit` | `cTerrainGfx` height-cell sampler cell read → fixed retail F0 tile extent `2048.0f` |

When the hooks-v2 dispatcher is compiled (the shipped x86 build), the ten mod-facing entry
detours above point their loader-owned `E9` at a typed x86 dispatcher adapter instead of the
loader Rust hook directly: the region engine remains the sole owner of the retail `E9` and its
trampoline, the adapter fast-paths the loader hook while its target has no mod nodes and composes
mod pre/post around the loader hook when nodes exist (override/block remain refused). Mod
fixed-base registration and base invokers require the verified loader bootstrap batch; removing
the last mod leaves the adapter fast-pathing the loader base. The other
`PATCHED_SEAMS` non-entry patches are not mod-hookable and are unchanged.

`StampPageUnit` (`0x0080_A64E`, `mulss xmm2, ds:[00D23738h]`) has **no patch**: it builds the
destination SVT page rect from the mip/tile indices and the page-frame half `[esi+0x252E8]`, which
is fixed `2048 m` page-lattice layout. It stays a verified-but-unpatched anchor and must always
execute the retail multiply; the city dimension reaches only the source-side extents
(`StampHalf`, `StampWidth`, `StampAlignX`/`StampAlignY`) below.

`TerrainMaxScaleSetter` (`0x00BF2C00`) has **no patch** either. The retail setter stores its `f32`
argument into the vertical height-span cell `[0x0103E884]` (`2048.0f`). That cell is the span of the
authored height contract `z = word / 65535 * 2048 - 1024` — the same span the
`cPhysicsWorld::AddTerrain` z extent and every F0/raster height decoder use — so it is the
**vertical** map range, not a city width. A profile widens only the horizontal plane; substituting
`side_meters` there made the F0 placement decoder, the `UpdatePhysicsMap` raster and the authored
surface disagree by `side_meters / 2048`, which is the invisible hill/ramp/tunnel and the
boundary-dependent gizmo offset diagnosed in ignored investigation evidence. The site stays a
resolved, prefix-checked retail anchor; the authored constant is
[`HEIGHT_SPAN_METERS`](../../crates/simoder-d3d9/src/region_engine/profile.rs) (`2048.0f`,
`0x45000000`) and no accessor substitutes a profile value for it.

No retail data cell is patched. The three environment cells `[0x00D23738] = 2048.0f`,
`[0x00D037FC] = 1024.0f` and `[0x00D229EC] = -1024.0f` stay at their retail values: they are the
page unit, half extent and page-frame minimum of the fixed `2048 m` terrain-page lattice (see
[The page lattice is not a city dimension](#the-page-lattice-is-not-a-city-dimension)). The two
`.rdata` constants the `cRegionDecals` readers use (`[0x00D2B5BC] = 2048.0f`, a separate copy of
the decal box depth, and `[0x00D2A4B0] = 1/1024`, shared with an unrelated reader at RVA
`0x003E_EDF3`) are likewise never written; the six redirects point their `disp32`s at the
profile-published `ActiveRegionScalars` words instead.

### Terrain-mesh density preset (Phase B)

The visible city terrain is the `SC::cTerrainRegion` LOD grid, built by `cTerrainGrid::Init` from
the region's X/Z cell counts (`[esi+0x25110]` retail `60`, props key `0x6BA258BE`; `[esi+0x25114]`
retail `40`, props key `0x4FF14B81`). `cTerrainRegionGfx::Init` derives six shared template grids:
LOD0 `((cells & ~3) | 2) - 1` = `61 × 61` (X) / `41 × 41` (Z), LOD1 `31 × 31` / `21 × 21`, and the
`61 × 2` / `31 × 2` horizon strips; chunk nodes instance those templates with per-node transform and
per-tile SVT samplers, so the 15 per-pass draws at 8 km are 15 nodes, not 15 meshes.

`TerrainRegionGridScale` turns `renderer.preset` into a grid-density quality lever, published at
loader bootstrap in `ActiveRegionScalars::terrain_mesh_scale` before any city/region grid init:

| renderer preset | factor | X/Z cells | LOD0 / LOD2 | cells on a 2048 m chunk | LOD0 prims / verts per tile |
|---|---|---|---|---|---|
| `low` | 1 | 60/40 | 61×61 / 41×41 | 34.1 m / 51.2 m (retail) | 7,378 / 3,721 |
| `balanced`, `custom` | 2 | 120/80 | 121×121 / 81×81 | 17.1 m / 25.6 m | 29,158 / 14,641 |
| `high`, `ultra` | 4 | 240/160 | 241×241 / 161×161 | 8.53 m / 12.8 m | 115,918 / 58,081 |

The stub scales a field only when it equals its retail base (`60`/`40`), so repeated clamp calls are
idempotent; the factor is capped at `4` because `241 × 241 = 58,081` vertices stays inside the
retail 16-bit index ceiling (`65,536`; the `cTerrainIB` fill remains 16-bit). The gate is the
profile-level `custom_active` flag, matching the live-proven b79c4af clamp; with no custom profile
active (Vanilla `2048 m`, menu, region view) the retail `cmp` runs and the grid stays `61 × 61`. A
custom profile still selected while a Vanilla `2048 m` city starts is the documented profile-only
exposure of the shared gate. The loader logs one
`REGION_TERRAIN_MESH region-grid path=scaled|base scale=<n> base_cells=60x40 cells=<x>x<z> grid_x=<gx> grid_z=<gz> index16=true`
line, and `Chunk renderer armed:` includes `terrainMesh=<n>x`. Live draw-capture expectations at
8 km: `balanced` = 121×121 rows (29,158 prims / 14,641 verts per tile), `high`/`ultra` = 241×241
rows (115,918 / 58,081); Vanilla 2 km remains 61×61. The road-height stamp itself comes from the
control-map mip chain below; mesh density only refines the visible LOD grid.

`hooks::install_region_engine_hooks` counts the patches it actually writes, so the loader report
in `win32_loader` cannot drift from the installed set. The batch is **44** patches: ten mod-facing
entry detours, twenty-two mid-function/entry stubs (`EcoGameGrid`, `EcoGameBounds`, `TerrainPhysicsFace`,
`CollisionAddTerrain`, `OriginalHeightSamplerCall`, `BuildMapBlockingF0Reader`, the two terrain
`MapBounds` pair readers, `StampHalf`, `StampWidth`, `StampAlignX`/`StampAlignY`,
`CreatePixelShaderCache`, `CreateVertexShaderCache`, `D3DXCompileShader`,
`TerrainRenderScriptInit`, `TerrainHeightRtSide`, `TerrainNormalRtSide`, `ControlMapRtSide`,
`TerrainRegionGridScale`, `TerrainForestTopDownTextures`, `TerrainPageUpdate`) and
eleven `imm32` operand redirects — the two control-map ortho readers, the six `cRegionDecals`
extent/transform readers, `FlatteningSlot730`, `CameraConstrainTarget` and
`TerrainHeightCellUnit` — plus one IAT pointer slot (`D3dxCompileShaderIat`), with zero data cells.
The loader log line is `Installed 44 region-engine hooks (51 seams verified on 10.3.6.0, cZoningGrid inner dispatch …)`. In the same bootstrap worker, after these 44 patches are counted and before readiness is published, the hooks layer installs up to three dormant free-entry adapters (`region.UpdatePhysicsMap`, `cTransportVehicle.EntryLaneChoice`, `clock.SimCity.appTimeCallback`) through `win32_detour_install`: one `E9` and one process-lifetime 4 KiB trampoline page per verified target (bounded at 12 KiB total). They are additional to the 44-patch batch and the `simoder.hooks` log source reports them separately (`Installed N dormant free-entry adapter(s) at loader bootstrap …`, plus a warning per failed target); runtime mod install/remove never writes or restores those bytes, and a failed free-entry target is left unavailable (fail-closed).
The `StampTheMaps` page-unit site and the vertical height-span setter are verified retail anchors,
not part of the batch. Installation
is not transactional: a mid-sequence failure keeps the already-written patches and a later attempt
in the same process fails closed with the partial count instead of rebuilding trampolines from
redirected `.text`.

The `.text` writes are not atomic. The installer runs lazily from `Direct3DCreate9` /
`Direct3DCreate9Ex` on a live game thread, so the effective precondition is that the game has not
yet reached the patched terrain/zoning code paths (no city loaded), not that no game thread
exists. That assumption is recorded in the `write_detour_jump` `# Safety` section and belongs to
the runtime-validation stage. The free-entry adapter `E9`s are written by the same bootstrap
worker after the fixed-base batch (the standard five-byte entry jump is a single write per verified
site, not an atomic instruction patch); the bootstrap does not run before every game thread exists,
so live validation of torn-prolog safety, boot timing and the dormant fast path is still required.

### Region RenderScript `pathsTopDown` veto

The custom-city distance view still drew the region road network because the region RenderScript
graph evaluates its `pathsTopDown` program node, which fills the `regionCityRoads` mask from the
retail city footprint. The graph is **data-driven** (program ids never occur as code immediates), and
the earlier attempt to blank the paths in the compiled `0x0469A3F7` payloads and the packed carrier
is unsupported: the compiled payload is content-addressed retail data that the loader must leave
byte-identical. The supported fix is the runtime path below; no compiled graph, carrier or package
byte is modified.

Retail itself exposes the primitive: the terrain RenderScript initializer (`RVA 0x0080_27C0`,
`__thiscall`, one `u32` stack argument, `ret 4`, render thread) resolves the `scmain` graph and
disables/enables a node through `graph->[vtbl+0x3C](nodeId, enable)`; its own call site
`0x0080_29C4`..`0x0080_29EA` toggles `terrainAvailable` (`0x897C_9ED1`), and the teardown twin at
`0x0080_29F0` passes `false`. The loader's counted mid-function stub
(`RegionSeam::TerrainRenderScriptInit`, seam 30) relocates the reviewed ten-byte prologue
(`8B 44 24 04 56 8B F1 89 46 0C`; `mov eax,[esp+4]; push esi; mov esi,ecx; mov [esi+0Ch],eax`)
through its own trampoline, replays the caller's exact `[return][argument]` frame, runs the retail
body, and only then calls the veto gate. The prologue is whole instructions and the following
instruction is the `call 0x5CD0` registration-singleton getter, so the trampoline re-enters at that
call and the relocated window never splits an instruction.

The gate reproduces the proven retail access pattern exactly:

```text
g = [0x00E4_FF68];                       ; RVA 0x00A4_FF68, the getter at RVA 0x0000_5D00
graph = g->[vtbl+0x68](0xD722_55F8);     ; fnv1("scmain"), __thiscall(ecx=g, key)
if (!graph) skip;
graph->[vtbl+0x3C](0x0686_B304, false);  ; pathsTopDown program node, __thiscall(ecx=graph, id, 0)
```

`0x0686_B304` is the default (program-node) target. Because retail's only verified use of the
switch is on a *pass*, acceptance of a program id is proven by the live capture; if that capture
invalidates it, `region_engine::region_paths::USE_PATHS_PASS_FALLBACK` switches the target to the
containing `paths` pass `0xAD52_D3EB` (`fnv1("paths")`, Option A). That is containment, not the
default: it removes the whole pass and therefore also removes the top-down path mask from the
custom city's region view and decal composition (`regionCityRoads` feeds `RenderGlobalShadows`,
`regionCityTopDownTexture` and `regionDecals`). The program-node veto only removes that one program,
so the kill risk is a custom-city region view that no longer shows the top-down road mask; save/load
and simulation are unaffected because the graph is draw-only.

The gate is **city-scoped and fail-closed**. It returns without reading or writing the graph unless
`RegionEnvironmentRegistry::active_city_scope_profile` names a custom city, so a vanilla city, the
menu and the region map view behave exactly as retail. Every link is checked before use: the
graph-runtime singleton (non-null, 4-byte aligned, readable), its vtable read, the graph handle
(retail itself null-tests it), the graph vtable read, and the two function pointers, which must both
lie inside the live digest-pinned retail `.text` snapshot. A failed check skips the veto and logs
`REGION_PATHS veto=false reason=…`; it never calls through an unvalidated pointer. The veto is
idempotent (a repeated initializer run disables an already-disabled node and logs nothing new). Each
success logs one bounded line per `(node, city side)`:
`REGION_PATHS skipped program=pathsTopDown node=0x0686B304 source=graph-veto side=8192` (the pass
fallback logs `program=paths node=0xAD52D3EB`).

The initializer prefix, the following `call 0x5CD0` window, and the `pathsTopDown`/`paths` ids are
pinned in [`tests/fixtures/simcity-10.3.6.0-probe-slices.txt`](../../crates/simoder-d3d9/tests/fixtures/simcity-10.3.6.0-probe-slices.txt);
`crates/simoder-d3d9/tests/region_paths_veto.rs` covers the prefix pin and its fail-closed refusal,
the emitted stub's `__thiscall` argument contract, the custom-vs-vanilla and program-vs-pass
selection, and the counted-batch guards.

### World→UV spare-uniform lane

The compiled terrain `vs_3_0` family folds the retail `1 / 2048` control-map scale into a
program-local `DEF` (`def c1 = 0, 1/2048, 0.5, 1`), which D3D9 `def` semantics make read-only and
therefore unreachable from an upload-time constant override. Since the compiled cache is created
once per process/quality before any city exists, the creation-time seam cannot apply a per-city
value either. The mount lane closes that gap:

- **Reserved registers and components.** Two adjacent `vs_3_0` constant registers, `c254`
  (`SPARE_GROUND_UNIFORM_REGISTER`) and `c255` (`SPARE_UNIFORM_REGISTER`), are reserved for the whole
  world→UV family and are read or written by no program of the four retail `0x40212004` instances
  (1,838/1,822/1,814/1,813 programs each, 21 `heightMapUV` revisions each; the issue's `c223`
  candidate is rejected because six programs per instance read it). Their components are split by
  family:

  | component | consumer |
  | --- | --- |
  | `c255.x` | terrain control-map scale (`1 / side_meters`), 18 anchored `mad`s; compiled height-map lookup scale (lot/bridge height matching, grass slices, grass-mask blur) |
  | `c255.y` | terrain control-map and height-map `0.5` offset |
  | `c255.z` | compiled (`terrainRegionDefaultOutputVS`, 6 per quality instance) and runtime-authored grass-billboard scale (`1 / side_meters`) |
  | `c255.w` | grass-billboard `0.5` offset |
  | `c254.x` | compiled ground-decal scale (`1 / side_meters`), 9 anchored `mad`s |
  | `c254.y` | compiled ground-decal `0.5` offset |

  The mount pass retargets every anchored terrain multiplier to
  `mad oT#.zw, r#.xyxy, c255.x, c255.y` — one constant register per instruction, length-preserving,
  no inserted `def`. It applies only when all four instances are digest-pinned (the existing
  surface-lane gate) and carries exactly 21 marked revisions / 18 anchors.
- **Compiled ground-decal family.** The compiled `0x40212004` payloads also carry the lot/bridge
  ground vertex revisions — nine cached programs per quality instance (`copyZoneUVsNormals` /
  `lotTopDownUV` / `matchTerrainHeight` / flattening-hull variants, `lotInstanceInfo`,
  `flatteningExpansion` and `HeightMapVS` markers) whose single anchored instruction writes
  `topDownUV = worldPosition.xy * (1 / 2048) + 0.5` for the ground decal and lot/overlay pixel family
  that samples `combinedEcoMapRT` (the ground-decal target; `combinedContourMapRT` is the data-view
  target sampled by the `terrainDataView*` programs) and the lot overlay/detail maps. At a
  `side_meters` city the retail scale magnifies that content `side / 2048` times; the mount pass
  retargets the anchor to `mad oT#.xy, <world>, c254.x, c254.y` (length-preserving, one constant
  register per instruction, the retail `1 / 2048` `DEF` untouched) and requires exactly 9 programs /
  9 retail anchors. The three underlying program revisions are cached three times each for the pass
  variants, which is why the count is 9 and not 3. The same runtime-authored batched-tangent HLSL line
  (`topDownUV = position.xy * (1 / 1024.0 * 0.5) + 0.5`) is also rewritten by the RenderScript
  **source** lane for the runtime-compiled variant; the compiled payload copy is covered here.
- **Runtime-authored grass billboard.** The `D3DXCompileShader` seam retargets the billboard anchor
  to `mad oT#.xy, <world pair>, c255.z, c255.w` instead of inserting a `def` or parking the value in
  the program's own register. The rewrite is length-preserving, leaves the retail `1 / 2048` `DEF`
  untouched for every other reader, and makes the one program follow the per-city upload at draw
  time even though it was compiled once. A program that already reads or defines `c255` outside the
  anchor, a second anchor, a malformed stream and any illegal rewrite all forward the retail buffer
  (`REGION_VS30 billboard forwarded-retail reason=…` / `REGION_D3DXCOMPILE … decision=forwarded`).
- **Compiled height-map lookup family (lot/bridge height matching, grass slices, grass-mask blur).**
  The compiled `0x40212004` payloads carry ten `vs_3_0` programs per quality instance whose
  `HeightMapVS` lookup builds `world.xy / 2048 + 0.5` in a temporary register:
  `mad r#.xyzw, <world>, cInv.xxyy, cHalf.zzyy` consumed by the immediately following
  `texldl r#, r#, s0`. Six are the raw-world-texture-coordinate `copyLotUVsColors` /
  `copyLotUVsColorsNonInstanced` lot/bridge revisions, three are `copyZoneUVsNormals` with the
  `matchTerrainHeight` height-match fragment (also counted among the nine ground-decal programs
  above), and one is `grassSliceVS`. Four further `GrassMaskBlur9x9_Y_VS` programs build the grass
  mask with `mad r#.xyzw, <world>.xyxy, cInv.yyxx, cHalf.wwzz` followed by
  `mul oT#.xyzw, r#.zwzw, cHalf.wwww`, so both their height sample and their output UV depend on the
  retail `1 / 2048`. On a custom city the retail lookup reads the central `2 km` of the world-mapped
  `currentHeightMap` with 4× magnification (wrong lot/bridge ground heights and a 4×-stretched grass
  mask). The creation-time transform retargets the temporary `mad`'s multiplier and offset to
  `c255.x`/`c255.y` (one constant register, length-preserving, shared `1 / 2048` `DEF` untouched) and
  retargets the grass-mask `mul`'s `0.5` operand to the `1.0` component of the same program-local
  `DEF`, keeping `oT = world / side + 0.5`. A program already reading `c255.x/.y` is idempotent; a
  program that uses `c255` elsewhere, has two anchors or a malformed stream is refused. The vertical
  height decode (`* 2048 - 1024`) and the page-local `terrainHeightMapUV` shapes stay retail.
- **Compiled grass-billboard `texcoord2.xyzw`.** The compiled `terrainRegionDefaultOutputVS` family
  (six programs per quality instance) writes the grass `topDownUV` as
  `mad oT#.xyzw, r#.xyxy, c#.zzzz, c#.wwww` (`TEXCOORD2`), consumed by the grass blade/imposter
  `ps_3_0` (`0x58AF78` family) for its `controlMap` / `combinedEcoMaps` / `topDownTerrainNormals`
  samples. Because the earlier billboard matcher required the `.xy` write mask, this `.xyzw` write
  was missed and the compiled billboard stayed retail `/ 2048`. The billboard matcher now accepts
  `.xy` and `.xyzw`; these programs go through the same `rewrite_grass_billboard_uv` to
  `c255.z/.w` at vertex-shader creation. The compiled ground-decal matcher still requires `.xy`, so
  the mount-time 9-anchor count and payload patch are unchanged.
- **Upload lifecycle.** The host reads the game's own `IDirect3DDevice9*` global
  (`[0x00E738A8]`, RVA `0x00A738A8`) only after the verified-retail build check and only from the
  city-scope publication (`adopt_city_environment_at` / `clear_city_scope`), then calls
  `SetVertexShaderConstantF(c254, [1 / side_meters, 0.5, 0, 0, 1 / side_meters, 0.5,
  1 / side_meters, 0.5], 2)` once, filling the ground-decal, terrain and billboard families from the
  one contiguous block. Vanilla, the menu and the
  region view upload the retail `1 / 2048`, so a pixel cache that stays patched in memory after a
  city switch renders exactly like retail. `IDirect3DDevice9::Reset` resets the constant table, so
  the existing device is observed once through the shared pointer-slot writer and the last scope
  value is re-uploaded after a successful `Reset`.
- **Why not per frame.** One float4 upload per city load is deterministic, avoids a frame-path call
  on the game thread, and cannot race the game's own per-draw constant blocks. The upload ledger
  keys on `(device, scale)`, so the UI observation re-adopting the same city and any repeated
  publication are no-ops.
- **Fail closed.** If the build is unverified, the device global is missing/misaligned/unreadable,
  the constant slot cannot be read, or the upload call fails, the ledger stays empty: the mount
  pass leaves the terrain **and** ground-decal multipliers retail and logs `REGION_UV skipped`,
  never a program that reads an uninitialised reserved register. A program that already reads
  `c254`/`c255`, defines it, or has more than one anchor is rejected before any byte is written, and
  an already-spare-uniform payload is detected instead of being transformed twice. The
  `CreateVertexShaderCache` seam sees no retail anchor in a patched program and forwards it
  unchanged.
- **Fallback remount.** A city load driven by the game's own UI (the `cEcoGame::InitGame`
  state-header adoption) publishes its scope from that function, so the upload is deferred to the
  render thread instead of running synchronously; the in-memory raw-resource mount of the same
  load can run a tick before the flush. `UploadSchedule` records that deferred scale as **pending**
  and treats a matching pending scale as ready while the device is resolvable, so the first mount
  already builds the reserved-uniform programs (`terrain:18,ground-decal:9`) instead of mounting
  retail shaders and rebuilding a tick later; the render thread still performs the actual upload
  before the next draw, and a failed upload clears the pending readiness so the fingerprint falls
  back to retail. The `adopt_load_dispatch_decision` path publishes and uploads before the mount
  and is unaffected.
- **Single world-space owner.** `ChunkRendererRuntime` uploads the active VS (`c250..=c255`) and PS
  (`c218..=c222`) banks for `Menu`, `RegionView` (retail `1/2048`, half `1024`) or any `City` side
  (city scale, half `side/2`). `region_uv` uploads only while the chunk renderer is in `City`
  space and drops its pending scale when switching to `RegionView`/`Menu`, so a deferred City scope
  can never overwrite the RegionView bank. The EAWebKit phase classifier
  (`region`/`region.view` → `RegionView`, `ingame.hud`/`ingame.options`/`city` → `CityView`)
  restores `ChunkWorldSpace::City` and re-defers the matching spare-uniform scope for the UI phases
  it can see. After
  `IDirect3DStateBlock9::Apply` replays recorded constants, the `on_state_block_applied` callback
  re-arms `constants_dirty`, so the next draw/present re-uploads the active banks before a
  retargeted terrain shader reads them.
- **Log.** `REGION_UV side=<m> scale=<f> device=0x<ptr> source=city-scope|device-reset
  registers=c254.x/y,c255.x/y/z/w
  families=terrain:18,ground-decal:9,billboard:runtime,decal:1,lot-uv:12` once per
  successful change, `REGION_UV skipped side=<m> reason=…` for a closed device, and the mount pass
  emits one bounded `REGION_UV mounted side=<m>
  families=terrain:<n>,ground-decal:<n>,billboard:runtime,decal:<n>,lot-uv:<n>
  registers=c254.x/y,c255.x/y/z/w` line so the lane can be confirmed as mounted. A family the
  payload cannot supply is named `terrain:0/<n>-retail` / `ground-decal:0/<n>-retail` instead of a
  guessed count.

**Region road-mask consumer (`region-paths`) is fail-closed/unavailable.** The residual
`regionCityRoads` layer cannot be retargeted by this lane yet: the name occurs only inside the
runtime RenderScript graphs (`0x40212005`, `0x40212015`), which bind the 1024² mask by resource id
`0x9AB28805` to whole passes (`RenderGlobalShadows`, `regionCityTopDownTexture`, `regionDecals`).
No `vs_3_0` or `ps_3_0` program of the digest-pinned `0x40212004` library names the layer, and the
framed `1 / 2048` `DEF`/literal inventory is explained by the terrain, decal and lot/overlay
families above, so there is no verified instruction to retarget without guessing. The mount pass
therefore leaves every program retail for this family, appends `region-paths:unavailable` to the
mount families line, and emits one targeted
`REGION_UV region-paths=unavailable side=<m> reason=no-shader-def-anchor` line. Opening the family
requires an approved inventory of the consumer program and its UV instruction; the reserved `c255`
components are already assigned, so a future consumer also needs its own verified spare component
or register.

**Region-paths producer constant retarget.** The `regionCityPaths` node (`0x5825_640C`) command
stream maps world metres into the `regionCityRoads` mask with `world * (1 / 2048) + 0.5`.
`patch_surface_renderscript` rewrites that big-endian f32 pair to `1 / profile.side_meters()`
(4 km → `1/4096` `0x39800000`; 8 km → `1/8192` `0x39000000`; 16 km → `1/16384` `0x38800000`; 32 km →
`1/32768` `0x38000000`) and leaves the `0.5` offset intact. The block is derived from the payload:
the unique `[BE len]"regionCityPaths"[BE id]` record bounded by the next
`[BE len]"RenderGlobalShadows"` record; exactly one retail pair must fall inside the block, and a
missing node or terminator, a missing or duplicated pair, or a pair outside the block refuses the
whole substitution. The edit is four bytes and preserves the payload length and the graph's
count-framed command stream; the vanilla `2048 m` mount never reaches it. The rewrite applies to
the eight compiled graphs (`0x40212005`/`0x40212015`, q0–q3). The consumer family label stays
`region-paths:unavailable side=<m> reason=no-shader-def-anchor`: the only pinned road-mask consumer
(`regionDecalSetupSHParams`, sampling `s0 = regionCityRoads`) is runtime-authored and already on
`1 / side` through `c218.x` and `RegionDecalTransformScale`, so no compiled shader instruction is
retargeted for it. The `pathsTopDown` program node is vetoed for custom cities
(`REGION_PATHS skipped program=pathsTopDown … source=graph-veto`), so the producer rewrite is
dormant until that node runs on a custom city.

**Region road/height mask (sampled 2048² at 8 km).** The retired rt-dump sampling phase captured the region
road/height mask at `2048²` (copies ignored investigation evidence): `RG` = world
height (`(22,40)` flat → `h = −846`; the roads carry their heights), `B` = road mask, `A` = dirt
mask. The sampled texture is the region-city top-down composition (`regionCityTopDownTexture`, node
`0x9E63584A`, binding `regionCityRoads` @`0x6D0A` together with `controlMapRT`/`controlMapRT2`), not
`regionCityRoads` itself; the `regionCityRoads` record in the 17-target rewrite is `8192²` at
`8 km`, but no `8192²` target was observed at runtime and the `pathsTopDown` producer is vetoed. The
mask covers the full `8 km` layout (the highway at ≈ +2200 m and the ramp loop at ≈ +3000…+3600 m),
consistent with `world / side + 0.5` — the rewrite took effect — while the mask's `4 m/px` size
remains a -relevant VRAM item (an `8192²` RGBA8 target is 256 MiB).

**Region-decal (`cRegionDecals`) world→UV and extent coverage.** The region-decal pass
(`SC::cRegionDecals::Render`, `0x0044_35D0`) draws the boxes through material hash `0xF73B8180`
(shader slot `0x2D5`) from the CPU-built `regionDecalInfo[16]` array
(`{ float4x3 transform; float4 projMat[3]; float4 texTransform; }`) that `SetTransform` fills. The
runtime-authored vertex program has **no** `1/2048`/`1/1024` literal: it maps the box vertex through
`regionDecalInfo.transform`, builds `cameraToTexture = modelToTexture(projMat) × cameraToWorld` and
forwards those rows plus `texTransform` as `TEXCOORD1`–`TEXCOORD3`/`TEXCOORD0`. The world→texture
projection is the runtime pixel program `regionDecalSetupSHParams`:
`texturePosition = mul(camToTexture, camXYZ) * (1/1024)`,
`texCoord = texturePosition.xy * -0.5 + 0.5`, `uv = texCoord * texXform.xy + texXform.zw`;
`regionDecalProject` clips `1 - abs(texturePosition)`. That PS `1/1024` is **already** retargeted by
the universal PS transform (`ps30.rs` Pattern C, requiring the `regionDecal`/`camToTexture` marker)
to `c218.x = 2/side_meters`, and the chunk renderer uploads `c218 = [2/side, 0.5, side/2, 1.0]`, so
the projection/clip volume and the CPU `SetTransform` normaliser agree on `1/half`. The
`ground-decal:9` / `c254` lane covers only the nine compiled lot/bridge ground `vs_3_0` revisions
(`mad oT#.xy, <world>, 1/2048, 0.5`); it does not cover the region-decal VS or PS. What was
missing at 8 km was therefore CPU-side only: the box extents and the `regionDecalInfo`
offsets/normaliser, fixed by the six `RegionDecal*` `imm32` seams above. This layer needs **no**
texture side/format change for the extent fix; the texture it samples is bound by the graph
(`regionCityRoads`, `0x9AB28805`) and its consumer lane remains the fail-closed
`region-paths:unavailable` family.

The decal/lot literal families are rewritten at mount time (their `1 / 2048` `DEF`s and the
`controlDecalPS` clip are literals, not spare-uniform reads). The compiled payload's
`worldSpaceBatchedTangent1`/`texcoord7` family is covered by the ground-decal pass above (nine
cached `vs_3_0` programs, `1 / 2048` + `0.5` anchor); its vertical height packing (`(z + 1024) /
2048`) and the terrain page-local `gridUV`/`heightMapUV` muls stay retail by design. The
RenderScript **source** lane independently rescales the batched-tangent HLSL line before it is
compiled, so the runtime-compiled variant follows the per-city value too.

The terrain-occlusion ("shadow"/AO) consumer is the compiled `writeDebugVolI` /
`applyTerrainAOToWorld` pixel program (`terrainOcclusion`: `worldPos.xy / 2048 + 0.5`,
`clip(±1024)`, `controlMapTex` and `currentHeightMap`). It is in the compiled pixel cache and is
covered by the universal PS transform (`Pattern A`/`Pattern B` → `c222`), so no separate shadow
lane is needed. The compiled cache contains no `parallelLight2ShadowInvApply` program: that name is
the deferred light-apply fragment (`Current.color += color2`), and the world-clip body belongs to the
terrain-occlusion program. The remaining 4×-magnified layers over grass are the compiled
grass-billboard `texcoord2` cull/ground UV and the grass-mask blur, retargeted at creation as
described above. The sun-shadow map and the terrain-normal/AO producer carry no city-world `1/2048`
literal in a transformable compiled instruction (the normal/AO pass receives its UV from a
full-target quad), so there is no retail constant to retarget for them.

**Cold compile and geometry .** The runtime-compiled `copyControlMapToHeightMap`
program is created even earlier than `activateRegionEnvironment` (region-bootstrap) and
`cEcoGame::InitGame`: at `20:11:27-28` the cold shader compile runs while the mod's declaration
registered its custom profile at `20:11:26`, and the game arms the active environment only at
`20:11:33`. The pixel-cache stub therefore calls `select_pixel_shader_bytecode` **unconditionally**
(no active/city gate at the cold seam), saves `EFLAGS`/`EAX`/`ECX`/`EDX` across the selector, and
uses the four-saved-word argument offsets (`[esp+0x10]` for `orig_bytecode`, not `[esp+0x0C]`) so
the tail pops exactly those four words (`pop edx; pop ecx; pop eax; popfd`) and the entry flags are
restored before the original call (the old gated stub's custom path was stack-unbalanced but
never ran because the closed gate always took the balanced retail branch). The selector resolves its
control side through
`RegionEnvironmentRegistry::copy_control_runtime_control_side`: a published city scope
always decides (custom → the session's published control-map side; published non-custom → original
`vanilla`); otherwise the armed active profile → the published side; otherwise any
declared/registered non-vanilla profile → the published side when it is a custom side (`> 1024`), so
several declared profiles (`4 km + 8 km`, `8 km + 8 km`) no longer fail closed as `ambiguous`;
otherwise the cold-compile declaration pre-scan resolves the side before profiles/mount when
`declared_control_map_rt_side_resolved()` is set and the published side is `> 1024` (an unresolved
pre-scan or a vanilla-only session keeps `no-profile`). The published side is the **largest declared
custom city side** (`publish_control_map_rt_side`), matching the RT family the city actually
samples; a dimensionally-vanilla `2 km` custom profile publishes `1024` and maps to the existing
`vanilla` skip. `copy_control_runtime_profile` was removed. The live `EBX` is the **0x150-byte shader-cache record base**, not a string pointer: a 20-byte
header (`01 00 00 00`, uninitialised `CD`s, a pointer-ish word, `E7 00 00 00`, `06 00 08 00`)
followed by the **ASCII NUL-terminated name at record+0x14** (the first record in the cold
cache is `SP_Graph…`; the ASCII `copyControlMapToHeightMap` in the payload is the same logical
name). The loader's `0x008F1420` read is a different record field, not the name (wrongly
inferred a UTF-16 name from its word swap). `copy_control_map_name_offset` scans the first
`COPY_CONTROL_MAP_RECORD_SAMPLE_LEN` (160) bytes of the record for the exact ASCII name+NUL at any
offset (and also the 26-UTF-16-code-unit form, LE or BE, for other record shapes); prefix, suffix
or case variants of the name never match. The cold cache record list is `SP_Graphics/...`-named
and the copy record is not among the first entries, so the **primary** identification is the
compiled bytecode body the selector already receives (`orig_bytecode`): `copy_control_map_program_kind`
matches the retail 120-byte body (`RETAIL_COPY_CONTROL_INSTRUCTIONS`, at `+620..+740` of the
740-byte slot) or the first 120 bytes of the canonical neutral 4-tap body (pixel-cache lane already
substituted; side-specific), independent of the record name; the name fallback above still applies
when the program is unreadable. The selector logs one bounded
`REGION_SHADER copyControlMap record idx=<n> ptr=0x… read=<ok|failed> match=<none|0x14> bytecode=<none|stock|patched|unread> name="…" bytes=[…]`
line for the first 64 cache records and for any record with a `copy`/`Copy` hint, name match or
bytecode match (max 96 lines per process), so the copy record's real name and body match are
visible even while earlier records skip with `reason=name`. The control side (`> 1024`; `vanilla` otherwise) is still
checked.
Each outcome is diagnosable: substitution logs `REGION_SHADER copyControlMap path=runtime
body=neutral-4tap control_rt_side=<4096|8192>`; a kept-original decision logs one bounded
`REGION_SHADER copyControlMap skip reason=<no-profile|name|vanilla|ambiguous>` per reason
(`ambiguous` is defensive only: several non-vanilla profiles with a published side below the custom
range; `no-profile` is an unresolved pre-scan or a session with no published custom side).
Previously the city/profile gates rejected the cold compile (or the armed-profile fallback was
`None` before the arm), so the runtime copy kept the **retail stock body** while the RenderScript
patch had already switched `s14` to `D3DTEXF_POINT`: the stock body then sampled the control map
nearest-neighbour instead of bilinear. Stock `copyControlMapToHeightMap` decodes
`h = R + G/255 - B/4096` (`def c0 = (1/255, 1/4096, 0, 0)`) from the `A8R8G8B8` RG-split control
texel (`copyHeightMapToRG` / `roadMaskPS`: `R = floor(h*255)/255` coarse 8.031 m, `G` fine,
`B` road weight) and writes normalized `h` to the `R32F` height map; the canonical 4-tap body
decodes the identical `h_i` per texel (`def c1 = (1.0, 1/255, -1/4096, 0)`) and bilinearly blends
them with neutral weight (`c2.z = 0`, `den = 1`), so in exact arithmetic it reproduces the stock
height profile (pinned by `canonical_body_matches_stock_height_geometry_and_retired_4sample_does_not`)
while avoiding the 8-bit channel-interpolation RG wrap. The retired runtime 4-sample body averaged
only `R` (no `G/255` fine byte, no `B/4096` cut: flat `h=0.5 → 127/255 → -4.02 m`, fill `+4.5 m →
128/255 → +4.02 m`, doubling the mound), which is why the pre-`5ab3bb1` build's report looked
bigger; with the profile gate both paths now run the canonical neutral 4-tap RG-decode body and the
runtime substitution logs `REGION_SHADER copyControlMap path=runtime body=neutral-4tap
control_rt_side=<4096|8192>` (cold compile included; the skip line names every original-bytecode
decision).

`select_pixel_shader_bytecode` never dereferences the game-owned shader name: it reads exactly
`COPY_CONTROL_MAP_SHADER_NAME.len()` bytes through `win32_hook_util::read_bytes_exact` (address
floor plus `ReadProcessMemory`), and keeps the original bytecode for any unreadable or
non-matching name or a vanilla (`control_rt_side == 1024`) profile. For a custom profile it selects
the neutral 4-tap RG-decode body parameterised for the **session-published** control side
(`copy_control_map_control_side_for_runtime` → `validated_copy_control_map_ptr(side)`: `4096` at
8 km, `8192` at 16 km, and the largest declared side when a smaller city loads in a multi-profile
session; the old hardcoded-4096 4-sample body is retired). On substitution it emits
one bounded `REGION_SHADER copyControlMap path=runtime body=neutral-4tap control_rt_side=<n>` line
on `simoder.region`; the surface lane's `REGION_UV mounted side=… control=…` line names the other
path. The compiled-surface mount lane (`resource_bridge/mod.rs::sync_in_memory_raw_resources`) reads
the same `published_control_map_rt_side` and threads it through
`build_in_memory_dbpf_bytes_for_profile_with_session_side`,
`substitute_surface_resource_with_control_side` and
`patch_control_map_renderscript_with_control_side`, and includes it in the mount fingerprint: a
`4 km` city in a `4 km + 8 km` session gets the published `4096` body and RenderScript control family
on both lanes, while a published `1024` keeps retail bytes. Both paths therefore execute
the same body bytes, so the live copy-control path is directly readable from the log. The
`CreatePixelShaderCache` stub preserves `EFLAGS`, `EAX`, `ECX` and `EDX`
across the gate and the selector call, and restores `ESP` on both branches.

`D3DXCompileShader` is the seam for programs that are **not** in any compiled-shader cache. The
runtime compiler wrapper `0x0042_2D60` (sole caller `0x0054_ADC0`, the source builder that stages
HLSL in `0x00EB_B880`) calls `d3dx9_43!D3DXCompileShader` at RVA `0x0002_2DD4` (VA `0x0042_2DD4`,
bytes `E8 07 4A 67 00`) and then performs the device `CreateVertexShader` inline
(`[device_vtable+0x16C]` at `0x0042_2E04`), so the runtime-authored grass billboard bypasses both
`CreateVertexShaderCache` and the shared `0x0042_24B0` helper. The installer re-reads the 38-byte
window at `site - 0x21` — the **ten** argument pushes (`6A 00 6A 00 8D 4C 24 14 51 8B 4C 24 10 50
8B 44 24 18 68 C4 F2 DD 00 68 78 A2 CF 00 6A 00 52 50 51`) and the displaced call — and fails the
batch closed if any byte moves. That window is the ABI proof the stub depends on: the callee cleans
`0x28` (ten `__stdcall` arguments, not nine / `0x24`) and `ppShader` is argument index 7, so the
stub addresses it at `[ebp+24h]`. The emitted stub replaces the callee: it re-pushes the ten entry
arguments, calls the original thunk at `0x00A9_77E0`, and then hands the `ppShader` slot address and
that call's `HRESULT` to the Rust selector **for every attempt**, so a failed compile is reported as
`reason=compile-failed` instead of being skipped silently; it returns the true `HRESULT` and cleans
the frame with `ret 28h`. The selector reads the `ID3DXBuffer` through `GetBufferPointer` (`+0x0C`) /
`GetBufferSize` (`+0x10`), retargets the compiler-folded `1 / 2048` multiplier with the shared
[`rewrite_grass_billboard_uv`](../../crates/simoder-d3d9/src/shader_bytecode/vs30.rs) engine, and
publishes it in place (length-preserving spare-uniform retarget at `c255.z`/`c255.w`); every other outcome
forwards the retail buffer. A stream whose multiplier is a **uniform** the CPU uploads later has no
`DEF` to retarget, so it is forwarded with `reason=uniform-1/2048-multiplier` instead of a guess.
The billboard matcher accepts any `oT#` TEXCOORD index (`.xy` write mask), `r0..r11`/`v0..v15`
multiplicands, and any same-register constant component pair (`cN.x`/`cN.y`, `cN.a`/`cN.b`,
`cN.z`/`cN.w`). Every intercepted compile attempt produces at most one
`REGION_D3DXCOMPILE seen kind=vs|ps|unknown size=… fnv=… major=… minor=… [head=…] decision=retargeted|forwarded|no-profile reason=…`
line — including a not-yet-armed profile (`decision=no-profile`), a non-`vs_3_0` or unrecognised
stream, and a failed compile; the first 16 distinct programs also echo their first eight buffer
bytes. The probe budget reports at most 128 distinct programs / 256 lines per process and then emits
one `REGION_D3DXCOMPILE probe-summary reason=cache-full|line-cap lines=… programs=…` line. The PS
twin at RVA `0x0002_E94` is the same ten-argument call but no `.text` seam covers it, so the batch
also carries seam 29 (`D3dxCompileShaderIat`): a 4-byte exchange of the single
`d3dx9_43!D3DXCompileShader` import-address-table slot at image RVA `0x008E_E88C` (`0x00CE_E88C`)
that both wrappers call. It touches no game code byte: the installer resolves the loaded
`d3dx9_43.dll`, requires the live slot to equal that module's `GetProcAddress("D3DXCompileShader")`
result (recorded identity: module base + export RVA `0xE5FDB`, ordinal 14), pins the two wrapper
call-site prefixes `0x0042_2DD4` / `0x0042_2E94` as log-only compatibility anchors, and only then
swaps the pointer through the shared pointer-slot writer. A missing module, absent export, unreadable
slot or different pointer fails the batch closed with both pointers named and the slot untouched.
The `__stdcall` stub forwards the untouched ten-argument frame (`ret 0x28`, `HRESULT` in `EAX`). In
the shipped build the seam is log-only: after a successful forward it reads the compiled
`ID3DXBuffer`/`ID3DBlob` through `GetBufferPointer` (`+0x0C`) / `GetBufferSize` (`+0x10`) and logs one
bounded line per distinct program,
`REGION_D3DXCOMPILE iat seen profile=vs_3_0|ps_3_0|? entry=… src_len=… src_fnv=… hr=… blob_size=… blob_fnv=… decision=observed`,
within the same 128 programs / 256 lines budget plus one `probe-summary`; it rewrites no shader byte.

`select_vertex_shader_bytecode` is the bytecode-identified twin of that selector. The vertex
loader's declared program length is pinned at stub-entry `[esp+0x30]` (the `mov ecx,[esp+1Ch]` read
plus the five stream-read/device argument pushes); the emitted `CreateVertexShaderCache` stub
forwards `(bytecode, declared_length)` and publishes the selected pointer back into the entry
bytecode slot. The installer re-reads a 22-byte window at `site - 0x11` — the read prefix, the
stream-reader call to `0x004F_13D0`, the `lea eax,[ebx+40h] ; push eax ; push esi` loader tail and
the displaced `0x0042_24B0` wrapper — and fails the whole batch closed if any of it moves, so the
selector can never be handed a wrong stack word. The stub preserves `EFLAGS`, `ECX` and `EDX` and
restores `ESP` on both branches; a vanilla/inactive profile, an already-retargeted program and any
unmatched or unreadable program forward the retail pointer.

### `PlayArea` and the derived play cell

`cEcoGame::InitGame` copies the global `PlayArea` property (`0x07E0AC05`, the stock
`[-1024,-1024,-1024]..[1024,1024,1024]` box) into the six-float mirror at `cEcoGame+0x41C`, then
derives the play-cell fields at `+0x434`..`+0x448` from that mirror: the origin corner
(`+0x434`..`+0x43C`), the origin plus one cell in X/Y (`+0x440`/`+0x444`) and the retail Z maximum
(`+0x448`). The cell size is therefore `(mirror.max - mirror.min) / [cEcoGame+0x44C]`, i.e.
`PlayArea side / eco_size`. With the eco grid widened for a custom profile but the mirror left at
`±1024 m`, that derivation yields a `4 m` play cell instead of `16 m`, inconsistent with the
authored `16 m` EcoMap/terrain contract; in that state the `8 km` SuperFlat city fails to load
(`SC_CITY_LOAD_FAILED_ERROR 102`, a generic constant).

The `EcoGameBounds` stub replaces the 11-byte store block at `0x001E_90C4`
(`fld [edi]; fstp [esi+434h]; add esp,0Ch`; verified byte-for-byte as
`D9 07 / D9 9E 34 04 00 00 / 83 C4 0C`, with `fld [edi+4]` as the next instruction). The site is
reached only by falling through the property getter call at `0x5E90BF` inside `cEcoGame::InitGame`,
where `esi` is the `this` pointer from the prologue. With a custom profile active the stub writes
the profile-derived `PlayArea` box (`play_area_bounds`, X/Y `±side_meters / 2`, Z `±1024`) into the
`+0x41C` mirror and executes the stolen `[esi+434h]` store plus stack cleanup itself; the retail
derivation that follows then computes the play-cell fields from the widened box, so the cell size
stays `side_meters / eco_side` (`16 m` for the `4 km` and `8 km` profiles). The stub preserves
`EFLAGS`, `EAX` and `ECX`, is stack-neutral on both branches (one `pushfd`, popped once before each
branch's work), and its vanilla branch replays the original 11 retail bytes exactly and never reads
the scalar payload: an unselected profile writes nothing and detours identically to retail.

#### Instance gate: provisioned city and region environments

Both `EcoGameGrid` and `EcoGameBounds` take the custom branch only when the `cEcoGame` instance
being initialized belongs to the profile. `cEcoGame::Read` stores the EGB environment in
`cEcoGame+0x3D4` (`0x005EDA99`..`0x005EDAA8`) before it calls `InitGame` (`0x005EDB32`), so each
stub compares that field with the active profile's environment ids in addition to the
custom-active flag. Two ids are accepted: the profile's own `environment_id` (published in
`ActiveRegionScalars::environment_id`, the city environment a declaration registers) and the
profile's **alternate environment** (`ActiveRegionScalars::alternate_environment_id`, `0` when
none). Both must fit the `u32` EGB field (high 32 bits zero), and an instance whose state
environment matches neither keeps the vanilla `128×128`/`±1024` replay.

Before the profile comparison the gate calls the **state-header adopter**
(`RegionEnvironmentRegistry::adopt_state_environment`) through a function-pointer slot the
installer publishes, passing no arguments: the gate has already stored `[esi+0x3D4]` in
`city_environment`, and the adopter reads it back. The adopter activates the profile a declared
custom region provisioned for that environment — its own city environment or its provisioned
region alias — so a **UI-click** load that never ran the native `loadGame` dispatch (and therefore
never published a city scope before the state read) still takes its own city's dimensions instead
of replaying retail and failing with `SC_CITY_LOAD_FAILED_ERROR 102`
. An unprovisioned (vanilla or foreign) id never opens the gate and
clears the load-time scope, as does a declared-vanilla profile, so a vanilla city cannot inherit
the previous city's dimensions.

The adopter also republishes the **load-time city scope** for this load, because a UI-click load has
no earlier dispatch publication and the state read that follows `InitGame` would otherwise see the
previous city's scope while the instance gate already applies the new city's dimensions. The scope
is always the **owning profile's city environment** (profile `environment_id`, side and layer
variant) — never the accepted id itself. Publishing a provisioned region alias as the scope was the
second-region UI-load defect: the alias owns no profile, so scope-gated sites resolved vanilla
dimensions while the instance gate applied the custom profile, and the load ended in
`SC_CITY_LOAD_FAILED_ERROR 102`. The adopter resolves an accepted
alias to its owning profile, replaces a different scope instead of merging it, and treats a repeat
`InitGame` of the same load as an idempotent confirmation. The later observation still re-adopts the
same environment as a confirmation and re-mounts the overlay/shader lanes as the documented
`late-fallback`.

Diagnostics: the `city-scope … source=state-header reason=instance-gate-adoption|confirmed` line
names the mapping (`alias=0x… profile_env=0x… side=… variant=…`, `alias=none` when the state
environment is the profile's own), the `REGION_ECO_READ` probe prints `scope_profile_env=0x…` beside
`scope=0x…` so a scope published as a profile-less id is visible as a mismatch, and its
`gate_reason=` field names the instance-gate branch that actually decided
(`none` when the gate opened, `env-mismatch`/`non-u32-env`/`profile-inactive`/
`city-context-unknown` when it replayed retail). The retired `engine-hook-probe` build emitted
one aggregated `REGION_GATE` line per `cEcoGame::Read`, so a refused read that already passed the
gate showed the per-map count evidence beside the gate decision; that instrumentation is now
replaced by the production gate diagnostic below and by runtime-armed native hooks.

The production gate diagnostic is independent of any probe: every
production instance-gate and city-gate stub carries a ten-byte logger call
(`pushad ; pushfd ; call dword ptr [slot] ; popfd ; popad`) on its **retail-replay branch only**,
after the branch restored the entry `EAX`/`EFLAGS`, and the `InitGame` state-header adopter logs one
acceptance line per load. Both go through `simoder.region` at `Info`:

```text
region-gate kind=instance|city decision=retail reason=<branch> env=0x… env_hi=0x… profile=0x… alias=0x… expected_dim=WxH observed_count=unobserved
region-gate kind=instance decision=open match=profile|alias env=0x… env_hi=0x… profile=0x… alias=0x… expected_dim=WxH observed_count=unobserved
```

`region_engine/gate_log.rs` derives the reason in Rust from the same gate words the emitted stub
compares (`profile-inactive`, `city-context-unknown` for the city gate, `non-u32-env`,
`env-mismatch`), so the stub carries no reason operand and the open path pays nothing beyond the
single adopter call. The adopter bumps a monotonic load epoch and a bounded ledger admits at most one
line per gate kind and reason per load (and one acceptance line per load), so the dozens of
city-gated sites a load runs cannot flood the console. `observed_count=unobserved` is explicit: the
production build has no per-map serialized-count observer, and the count/dimension reasons that the
former probe-only `REGION_ECO_MAPCHECK`/`REGION_GATE` instrumentation reported are not emitted. The
new bytes are the production replay branch's
logger call; the emitters and the byte-image tests pin it.

The alternate id is the declared region package's own **region** environment group: a cold
`loadGame` dispatched from the main menu reads the region state first, and that state is stamped
with the template's region group (measured `0x6BEC5DFF` for the OpenSCP HalfCoast package).
`region_declaration_loader` reads the region group from the declared package's regional site `0`
(`TemplateEnvironments::region`) and calls
`RegionEnvironmentRegistry::provision_environment_alias` for the template's city profiles, so the
declared region group is accepted for exactly those profiles and a genuinely foreign environment
still replays retail. The alias is validated fail-closed: it must be non-zero, have no profile of
its own, and belong to the same owner as the city environment.

**Shared region alias .** Schema 4 keys each region's site-0 group, region F0/ED tiles,
region props, descriptor and alias by its derived region group (`fnv1_lower(region_numeric_id)`;
the shipped OpenSCP HalfCoast identity hashes to `0x6BEC5DFF`). An alias is shared/ambiguous when
more than one profile provisions the same region group: a multi-city region provisions its one
group on each of its city profiles, and packages that happen to use the same group (for example
the shipped donor group `0x6BEC5DFF`) collide the same way. Such an alias is **shared/ambiguous**:
`state_environment_owner` and `state_environment_is_custom` return `None`/`false`, the active
profile publishes no `alternate_environment_id` for it, and `region_bootstrap` prepares no upscale
overlay for it (the authored retail `128×128` site-0 state is mounted unchanged). When the
`cEcoGame::InitGame` adopter sees the shared alias, it resolves the site-0 layout from disk
(`alias_state_layout_for_alias_sharing`) and logs `region-alias layout=shared-retail … profile=shared`.
The region declaration pass registers **every** legacy and Schema-4 profile and provisions every
alias before preparing **any** bootstrap overlay (two-pass mounting), so the shared-alias state is
already known when the first region in the batch asks for its overlay.

For a shared alias the adopter arms a read **only** for an existing profile-side site-0 state
selected by the authoritative `active-region-state` source with a saved side above retail (`> 128`):

- when a city profile is already active and its `eco_side` equals the saved side (`East Shore`
  region 67: 8 km active, saved site-0 side `512`), `prepare_shared_alias_site_state` arms only the
  active profile's `alternate_environment_id` and logs `site0=profile-active`; the active profile,
  city scope, dimension scalars, `CHUNK_SPACE` and `REGION_UV` are untouched, and the city's own
  next `InitGame` re-derives the profile and clears the temporary alternate;
- when no profile is active yet (Resume UI before any city selected), a registered profile sharing
  the alias with the saved `eco_side` is previewed through the scalars and alternate environment
  only (`site0=profile-provisioned`), never publishing a city scope; a published scope naming a
  different side is never clobbered;
- a fresh `128×128` state, an unknown side, a side mismatch, or a non-authoritative source such as
  `newest-region-state` (Create Game UI flow with no active region identity) logs
  `region-alias layout=shared-retail … expected_side=retail profile=shared` and changes nothing;
  the instance gate replays retail for that state while the active city keeps its own profile. A
  genuine single-region legacy alias (exactly one profile provisions the group) keeps the original
  overlay/adoption behavior, and re-initializing the already-active city re-arms
  `ChunkWorldSpace::City` and its spare-uniform scope.

##### Render/stamp gate for the `StampTheMaps` write-back

The four `cTerrainPage::StampTheMaps` write-back stubs (`StampHalf`, `StampWidth`,
`StampAlignX`/`StampAlignY`) no longer share the state/tile-read gate. They consult a dedicated
emitted render gate (`stubs::emit_render_city_gate`) whose decision is pinned by the shipped
stub-byte decoder tests while every
state/tile-read site (`EcoGameGrid`, `EcoGameBounds`, the two `MapBounds` pair readers,
`BuildMapBlockingF0Reader`, `OriginalHeightSamplerCall`, and the rest) keeps the existing
`emit_city_gate` bytes and semantics unchanged. `CreatePixelShaderCache` remains the
profile-armed cold selector (its `_gate` argument is not read), and
`OriginalHeightSamplerCall` remains on the state gate because it is the placement/RCI coordinate
converter, not a render-only site.

The gate adds one comparison to the active profile's own environment and unique
`alternate_environment_id`: it also accepts the active custom profile's declared-region alias
published in the new `ActiveRegionScalars::render_alias_environment` word (`u32`, `0` when none or
when the 64-bit alias cannot fit the EGB field). `refresh_active` owns that scalar and re-derives
it on every active-profile change or clear; it never re-publishes the shared alias through
`alternate_environment_id`, never touches `active_env`, `city_scope`, `CHUNK_SPACE` or `REGION_UV`,
and `prepare_shared_alias_site_state` keeps its `saved_side > 128` contract (a fresh `128`-side
shared-alias state still returns `SharedAliasSiteLayout::Retail` for the state-read gate). The
render gate therefore opens during Region View for `(active custom profile, shared region alias
provisioned on that profile — e.g. the shipped donor group `0x6BEC5DFF` or a multi-city region's
derived group — saved_side 128)` and keeps `StampTheMaps` at
`side_meters/2`, `side_meters/(2048<<mip)` and `side_meters` instead of replaying the retail
`1024/2048/1/(1<<mip)` bounds. With no custom profile active or with an environment that is not
provisioned on the active profile, the render gate still replays retail. The shipped rejection
logger is unchanged: the render gate's accepted set is a superset of the city gate's, so any
render-gate rejection has the same `region-gate kind=city … reason=…` classification.

`ActiveRegionScalars` carries compile-time `size_of`/offset assertions for its stub-read words
(128 bytes; `environment_id` at `96`, `alternate_environment_id` at `104`, `city_environment` at
`112`, `city_environment_known` at `116`, `render_alias_environment` at `120`).

##### Forest top-down render-target invalidation

`cTerrainForest2::RenderTopDownTreeTextures` (`RVA 0x007F_FEF0`, live VA `0x00BF_FEF0`) bakes each
active page's 512² `s0 forestColorMap` from the page EcoMap (`G` = tree density). It routes a page
by its live load stage `[page+0x44]`: stage `7` calls `RenderTopDownTextureForCreate` (`0x007F_E8A0`),
stage `8` calls `RenderTopDownTextureForEcoMapUpdate` (`0x007F_F680`), every other stage calls
`RenderTopDownTextureForSeasonUpdate` (`0x007F_EC80`). The `Create` path does not clear the slot;
the `EcoMapUpdate` path calls `cTerrainForest2::Clear` (`0x007F_E440`) before redrawing. The engine
already owns the invalidation primitive in `cTerrainPage::Update` (`RVA 0x0080_C0C0`): case `9` tests
the dirty byte `[this+0x54]`, clears it and sets load stage `5`, whose
`cTerrainPage::DrawLayer` (`0x0080_ABF0`) branch runs `StampTheMaps` and on success reaches stage
`8` (`EcoMapUpdate`). The Windows offsets are `page+0x44` (load stage) and `page+0x54` (dirty); the
macOS recompilation's `+0x58`/`+0x6c` are not used.

Two loader-owned entry detours close the invalidation gaps:

- `TerrainForestTopDownTextures` (`RVA 0x007F_FEF0`, prefix `55 8B EC 83 E4 F0`: `push ebp; mov
  ebp,esp; and esp,-16`; `__thiscall`, `ret 8`) consumes a terrain-context generation requested by
  `adopt_state_environment_from_state_header` on every `cEcoGame::InitGame`. On the first forest
  pass after a request it walks the active page list (`[*(this+0xF4)+0x23440]`, node next `+0x0`,
  page `+0x8`, bounded to 64 nodes and every read through `ReadProcessMemory`) and marks every
  active page's dirty byte. The generation is consumed only while the registry's `custom_active`
  flag is set; with no pending generation the per-frame pass performs no memory reads and only
  forwards the retail trampoline. A Vanilla session never writes. The pass logs one bounded
  `REGION_FOREST rebake generation=<n> pages_marked=<m>` line on an applied context generation.
- `TerrainPageUpdate` (`RVA 0x0080_C0C0`, prefix `56 8B F1 8B 46 44`: `push esi; mov esi,ecx; mov
  eax,[esi+0x44]`; `__thiscall`, `ret 8`) sets the same dirty byte when a page is about to leave
  stage `7`. Its hot path uses one direct in-process read of the validated receiver's
  `[this+0x44]` stage (no `ReadProcessMemory` syscall and no page-list walk), and writes
  `[this+0x54]` only on the one-frame stage-7 transition. This catches a stage-7 frame whose
  forest pass already ran or was not scheduled, and guarantees that every `Create` (including a
  recycled 24-slot forest target) is followed by one clearing `EcoMapUpdate` from the current
  EcoMap: a page recycled from density `1` to `0` cannot keep the previous occupant's canopy.

Both seams are resolved and prefix-checked fail-closed like the other catalogue entries; both are
recorded in `PATCHED_SEAMS` and are not mod-hookable (`is_procedure_entry` stays false). The pure
dirty-marking decision lives in `region_engine::forest_rt` and is unit-tested for the context-switch
mark-all rule, the density-1 → density-0 slot-recycle model, generation coalescing and a 10,000-
frame × 24-page hot-path decision budget.

##### Fresh region state: package upscale to the profile side

A custom region package authors two EcoGame states: the **city** state at the active profile's
`eco_side` maps and the **regional site-0** state at the retail `128×128` region layout. The engine
reads the region state with the profile's dimensions once its environment is accepted as the
profile's provisioned region alias, and `cEcoMap::Read` (`0x0061805C`) refuses a map whose
serialized cell count is not `eco_side²`. The create-region flow copies the mounted package state
into the new region's save directory, so the first read of a fresh custom region used to fail with
`SC_CITY_LOAD_FAILED_ERROR 102` before the city instance existed.

The fix is at the resource lane, before that copy. After the declaration pass's first pass has
registered every declaration's profile and provisioned every region alias, pass 2 walks the
packages it kept open and
`resource_bridge::region_bootstrap::prepare_region_bootstrap_overlay` rewrites the regional site-0
state's EcoMap records to the owning profile's `eco_side`
(`simoder_formats::region_city_state::resize_state_maps`):

- **only the map records change** — the header (version, game id, scripts version, addons,
  environment, skills, ticks), every unit and the whole path-set tail are copied verbatim, so the
  state's identity and regional content are unchanged;
- each map is nearest-neighbour resampled by the power-of-two ratio the two sides imply, its
  serialized cell count becomes `eco_side²`, and its checksum word is recomputed (64-bit on
  map-table version `4`, `i32` on version `3`);
- the result is re-walked before it is accepted: every map side and checksum is re-checked and the
  preserved tail is compared byte-for-byte, so a state that cannot be proven structurally valid is
  never served;
- the transform is idempotent — a state already at the profile side (or with no maps) is returned
  byte-identical and produces no overlay.

The overlay is a small in-memory DBPF carrying only the rewritten state resources under their
authored resource identities, mounted above the declared package
(`REGION_BOOTSTRAP_PRIORITY = 950`, between the package's `900` and the in-memory raw-resource
overlay's `1000`). The declaration pass prepares it in its second pass, after every profile and
alias in the batch is registered (so a shared donor alias produces no overlay even for the first
region), and stores it on `DeclaredRegionPackage::bootstrap_overlay`; the resource bridge mounts it
on the game thread together with the package, and logs one `region-bootstrap` line per replaced
resource with the
environment, the side transition, the map count and the authored/resized packed-byte digests:

```text
region-bootstrap: mounted profile-side regional state env=0x6BEC5DFF side=128->512 maps=33 sha=4681b39f2c4d6e08->83c9e95bacad943d
```

A state resource without a supported EcoGame frame, a checksum that disagrees with its values, a
truncated tail, an unsupported target side or an over-budget resize is logged as a `Warning`, and
the package is mounted unchanged — fail closed to the authored bytes, never guessed ones. The
resized state is bounded by `MAX_RESIZED_STATE_BYTES` (`128 MiB`), which covers the `4 km` and
`8 km` profiles; a profile whose `eco_side` would need a larger decompressed region state (the
`32 km` profile's `2048`-side maps) keeps the authored layout and the instance gate's retail
fallback. The overlay is built only for state resources whose environment is a **non-vanilla
profile's provisioned region alias**: a vanilla registry, a city state (the profile's own
environment) and an environment without a profile produce no overlay, so vanilla and RegionView
byte streams are unchanged.

**Mixed-size regions.** A region whose extent matches no city and whose cities declare different
sizes (for example the 32 km Poznan region with 2/4/8 km cities) has no single city profile that
equals the region extent. `region_site0_side` binds the synthesized site-0 state to the **largest**
city profile (512 for an 8 km largest city; a uniform-profile region keeps its one profile), and
`declare_schema4_template` provisions the region environment alias only on that profile's city
environments, so the alias resolves uniquely (`state_environment_owner`) and the instance gate
opens on it with the site-0 dimensions instead of falling back to the active city's profile. A
mixed-size region whose largest profile cannot be resized (16/32 km cities) still keeps the
authored layout and the instance gate's retail fallback. Activating a smaller-size city in a mixed
region opens on the region alias at the region's site-0 side: the region gate matches the alias
(512×512 in fresh region 91) while the active city's own profile gate reports its expected
128×128, and the 512-side site-0 state is read as-is and not rewritten. In fresh region 91 the
8 km -> 2 km -> 8 km sequence kept the 512-side site-0 state intact (14 units, 64 paths), and the
3D region view still showed all 5 city boxes and 3 Great Work icons for the 2 km city. No per-load
site-0 resize is performed for the smaller city; the saved region state is preserved.

The instance-gate adopter (`adopt_state_environment_from_state_header`) still resolves the layout
of the site-0 state the game is about to read, because a region created by an **earlier build**
already has the authored `128×128` state on disk
(`save_environments::alias_state_layout` over `<save_root>/<region>/0/state_file_*.egb`):

1. a `128×128` alias region state modified within `FRESH_REGION_STATE_WINDOW` (15 s) is a region
   being created or entered for the first time —
   it wins even when the UI's cached active region id still names an older saved region;
2. otherwise the UI/load-dispatch active region id selects that region's site-0 state; a region
   with no readable site-0 file falls back to the template's `128×128` bootstrap;
3. with no active region id, the newest alias region state decides; no alias state at all is the
   template bootstrap.

`StateEnvironmentLayout::AliasBootstrap` keeps only the alias read retail: it clears the active
profile scalars and any stale custom scope, while the registered profile and alias stay available
for the following city instance (`0xE11F2425`, `eco_side` maps), which opens the profile and
publishes the owning profile's scope. A profile-side alias state — created by this build's mount
overlay or written by the engine's save — opens the custom gate. If the save root cannot be
resolved or listed, the adopter keeps the current alias behavior rather than guessing.

Compatibility matrix:

| Region / city save | site-0 state | Region instance | City instance |
| --- | --- | --- | --- |
| custom region created by this build, unique alias, not yet saved | mount overlay: authored `v17` frame, profile `eco_side` maps | alias gate opens the profile (`512×512` at `8 km`, `256×256` at `4 km`) | city state `0xE11F2425` at `eco_side` opens the profile |
| multi-region/Schema-4 shared alias, fresh | authored `v17`, `128×128` (no overlay) | retail `128×128`; active city scope/profile unchanged | city state opens the profile |
| multi-region/Schema-4 shared alias, existing profile-side site-0 (`active-region-state`, side > 128) | saved/engine state at its serialized side (no overlay) | gate opens with the matching active or preview profile's side; active city scope/CHUNK_SPACE/REGION_UV untouched | city state re-derives and clears the temporary alternate |
| custom region created by an earlier build, not yet saved | authored `v17`, 33 maps, `128×128` | `AliasBootstrap`: retail `128×128` / `±1024` | city state opens the profile |
| custom region saved by the engine | engine rewrite: `v20`, 36 maps, profile `eco_side` | alias gate opens the profile | city state opens the profile |
| retail region | vanilla state | retail | retail, untouched fast path |
| vanilla registry (custom region mod disabled) | package never mounted | retail | retail |

The production log names the evidence and the decision:

```text
region-alias layout=bootstrap|profile state_side=128|512|unknown expected_side=512 source=fresh-region-state|active-region-state|active-region-no-state|newest-region-state|no-region-state|unresolved env=0x6BEC5DFF profile=0xE11F2425 alias=0x6BEC5DFF active_region=<id|none>
region-alias layout=shared-retail state_side=128|512|unknown expected_side=retail|512 source=<alias-source> env=0x6BEC5DFF profile=shared alias=0x6BEC5DFF active_region=<id|none> [site0=profile-active|profile-provisioned]
```

An earlier-build fresh region logs `region-gate kind=instance decision=retail
reason=profile-inactive` and the city instance logs `decision=open match=profile`; a region-state
read that opens the profile logs `decision=open match=alias`, and the companion
`region-bootstrap: mounted …` line proves the mount served a profile-side state. Together they
distinguish a create→load bootstrap from a saved-region load in a user build without any probe
build.

Verified: with the gate in place, `4 km`, `8 km` and `32 km` cities load and finalize and run with
the external zoning grid dispatched (see
[Runtime validation](#runtime-validation-4-km-8-km-32-km)). A load cannot complete unless the
region instance's own `cEcoGame::Read` accepted its state with the matching dimensions: the
`128×128` bootstrap of an earlier-build region on the retail path and the profile-sized state
(mount overlay or engine save) on the alias path. The mount overlay's own contract is verified
off-game by `crates/simoder-d3d9/tests/region_bootstrap.rs` against a synthetic package and by the
ignored `SIMODER_REGION_PACKAGE` check against the installed package; the live create → load recipe
is: create a new SuperFlat region, enter its city, then reload the region — the fresh site-0 state
carries the profile side from creation and no re-save is needed.
Not yet measured after the gate landed: the derived `PlayCell` and model-world readouts themselves
— the `16 m` `mPlayCell` and `320 m` model-world bound the `8 km` city should show instead of
`4 m`/`80 m`. Loadability is what the runtime pass proves; those two numbers still need a live
read.

**City-load diagnostics.** `region_engine::load_diagnostics` carries the city-load attribution:
`LoadResultKind` maps the retail
`SendRegionLoadResult` result codes (`0/3/other` → message `10013/100142/10014`, telemetry `102`),
`LoadFailureReason` maps the concrete `102` causes to stable `reason=` tokens
(`unknown-state-environment`, `unknown-save-environment`, `no-environment-source`,
`saved-declared-environment-mismatch`, `state-read-rejected`) with a stage and a hint, the save
scans emit the startup `region-load stage=save-scan outcome=warn code=102
reason=unknown-save-environment env=0x… registered=… ids=region=… city=…` WARN (one per
`(region, city, environment)`, bounded ledger), and the shipped `cEcoGame::InitGame` state-header
adopter records the state-header failure cause for the load epoch **without logging it** (`env=0`
→ `no-environment-source`; unregistered env → `unknown-state-environment` with the registered
list; accepted/deliberately-retail registered envs store nothing), so a successful retail fallback
stays quiet while a custom-size state gets the dedicated `outcome=refuse` record (below).
`stage=state-read-rejected` has no shipped observation yet (probe-only). The
`SendRegionLoadResult` (RVA `0x00231F80`) and `EndRegionLoad` (RVA `0x00232C90`) procedure-entry
seams are release-installed (`PATCHED_SEAMS` 44, catalogue 51) and emit one
`region-load stage=load-result outcome=ok|add-failed|failed result=… message_id=10013|100142|10014
code=none|102 [reason=<token> env=<0x…|none> [state_side=<n> retail_side=<n>] [registered=<…|none>]
detail="…"] ids=region=…` line per load/result (bounded ledger; the former probe build's
caller-capture observers at the same sites were removed with the probe features). A **failed** load
names the pending cause consumed
from the state-header adopter or the custom-size refusal, or `reason=unattributed` when the loader
observed no cause in state; `ok`/`add-failed` never carry a failure reason, and the pending cause
is cleared when the result is recorded. A saved/declared environment disagreement (the
`CityEnvironmentDecision::Mismatch` fail-closed case) emits `region-load
stage=environment-decision outcome=warn code=102 reason=saved-declared-environment-mismatch
saved=0x… declared=0x… ids=region=… [city=…] detail="…"` once per `(saved, declared, region,
city)` (bounded `EnvironmentMismatchLedger`) next to the existing `city-scope pending` /
`region-profile:` decision lines. The load-result callers carry no HRESULT (they pass
game-state results 1/3/0), so D3D attribution comes from the loader-owned device lane: a failed
`Present`, `Reset`, `CreateTexture`, `CreateRenderTarget` (vtable slot 28) or shader create emits
`region-load stage=dx outcome=fail hresult=0x… reason=dx-resource-failure stage=… resource=… code=102
detail="…"` (bounded `(load epoch, stage, hresult, resource)` ledger; `DxStage` + `dx_hresult_name`
in `load_diagnostics`; the stage vocabulary is `present|reset|create-texture|create-render-target|
create-shader|upload|shader-compile` — `stage=upload` is the spare-uniform
`SetVertexShaderConstantF` upload (`resource=upload:side=<n>m`) and `stage=shader-compile` the final
`D3DXCompileShader` HRESULT in the compile IAT stub (`resource=shader-compile:site=iat:src=<n>B`),
both emitted from Rust with the same ledger/FAILED-only/`102` mapping while the C `DX_STAGE_*` stay
0..4; COM create calls name dims/format/pool, not a TGI; accepted loads stay silent; no
`RegionSeam`/`SimCity.exe` patch — the device lane stays the single D3D9 COM owner). The MCP surface
can quote the same code map from the public module.

The same records are retained in a bounded in-memory ring (`LoadDiagnosticRing`, capacity
`MAX_LOAD_DIAGNOSTICS = 32`, oldest evicted, monotonic `sequence`); the loader never scrapes the log
file. Each entry carries the structured `kind`
(`load-result|save-scan|state-header|environment-decision|dx-failure`), `reason`, `stage`,
`regionId`, `cityUid`, `environment`, `code`, `resource`, `detail` and the exact last message `line`
from the log contract above. The read-only automation route
`{"op":"region-diagnostics"}` (advertised in `capabilities`, handled by `game_operations::dispatch`
before the game evaluator, no sandbox scope / permit / `session.mutate`) returns
`{"ok":true,"result":{"available":true,"capacity":32,"count":≤32,"entries":[…]}}`; the MCP
`simcity_get_diagnostics` result exposes that object as `regionLoadDiagnostics`. The reply is bounded
far below the 64 MiB HTTP response cap and an older host without the route yields
`{"available":false,"reason":"host-route-unavailable"}` instead of failing the whole diagnostics call.

`load_diagnostics` also publishes each failed `load-result` as `ModsUiSnapshot.loadFailure`
(`LoadFailureAlert`: concrete `reason`, `code`, `messageId`, `hint`, optional refusal `detail`,
`regionId`, `cityUid`, `environment`, monotonic `sequence`; `None` once the latest result is a
success). `Simoder-Base`'s `mods-ui` renders it as a dismissible `load_failure_modal` on
`modal.overlay` naming the concrete reason/code/hint, so the player is not left only with the
retail generic message; `add-failed` names `result=3`/`100142` and `unattributed` names that no
cause was observed. A successful load or retail fallback clears the alert and adds no modal, WARN
or ring entry.

**Unknown-environment custom-size state guard (follow-up, crash fix).** An unregistered
state-header environment is only safe to fall back to retail when the saved state is retail-sized.
At `cEcoGame::InitGame` the state header carries only version/addons/environment (the map side is
read later), so the adopter resolves the matching saved city states from disk with the same bounded
walk as `alias_state_layout` (`saved_city_states_for_environment`, `128 x 128` = retail
`RETAIL_CITY_STATE_MAP_SIDE`). When the environment is unregistered (`owner=None`, non-zero) and a
matching state has a custom first-map side (`512` for an 8 km city, `1024` for 16 km...), the
loader does **not** treat the retail fallback as safe: it refuses the load, keeps no stale custom
scope, and logs the dedicated WARN record
`region-load stage=state-header outcome=refuse code=102 reason=unknown-state-environment env=0x…
state_side=<n> retail_side=128 ids=region=… city=… detail="custom-size state under an unregistered
environment; retail fallback refused because loading it under vanilla dimensions is unsafe"`
(also recorded in the diagnostics ring). The game's load-result seams are overridden for that load
epoch: `SendRegionLoadResult`/`EndRegionLoad` forward failure `result=1` (`outcome=failed`,
`message_id=10014`, telemetry `102`, and the forced record names
`reason=unknown-state-environment env=0x… state_side=<n> retail_side=128 registered=…`) instead of
the engine's `0`, so the game takes its load-failed
path (dialog + stop city entry) rather than loading the 8 km state under 2 km dimensions and
crashing (`0xC0000005` native). A retail-sized (`128 x 128`) or map-less state with an unknown
environment keeps the existing retail fallback and reject diagnostics unchanged; a registered
environment is unaffected. The refusal/invalid path never publishes the unknown environment as a
custom scope (`city-scope custom=false env=0x… side=2048 source=… reason=instance-gate-cleared`).

**WARN scope (false-positive fix).** The save-scan `unknown-save-environment` WARN and the
state-header reject/refuse WARN are emitted only when the matching saved city state is
**non-retail** (`first_map_side != 128`, or for the state-header path the dedicated `outcome=refuse`
above). A normal retail-size (`128 x 128`) or map-less save whose environment is not in the mod
registry is an expected retail fallback: it emits **no** WARN and no ring error; the
`city-scope custom=false env=0x… side=2048 source=… reason=environment-unregistered` INFO already
explains it. A custom-size stale save with an unregistered environment still WARNs/refuses exactly
as above (`outcome=refuse`, ring entry, `load-result failed result=1`); a registered environment is
never warned about. The gate reuses `saved_city_states_for_environment` +
`unknown_custom_state_side` (one bounded reader, no second scan). The legacy `outcome=reject`
vocabulary/helper remains in `load_diagnostics` for the diagnostics contract but is no longer
emitted for retail/map-less fallbacks. The failure attribution adds no WARN: the state-header
cause is only stored and surfaces on a **failed** `load-result`; the one added WARN is the bounded
`stage=environment-decision` mismatch record, which requires a declared mod-template environment
(`declared` exists only then, so a vanilla/retail save never reaches it).

#### Two-level custom-dimension gate

The process-wide terrain sites have no `cEcoGame` instance, so they cannot repeat the instance
comparison above. They consult the **same decision** instead: one predicate,
`RegionEnvironmentRegistry::is_city_custom_active`, implemented once in
`region_engine/profile.rs`. It is true only when both levels hold:

1. a non-vanilla `CityDimensionProfile` is selected (`is_custom_active`), and
2. the profile's `environment_id` equals `ActiveRegionScalars::city_environment` — the EGB
   environment of the most recently initialized `cEcoGame` instance — with the profile id's high
   half zero (`u32` EGB field) and `city_environment_known` set (no `InitGame` yet fails closed).

The shared `cEcoGame::InitGame` instance gate is the single writer of that context: on **every**
`InitGame` it stores `[esi+0x3D4]` into `city_environment`, sets `city_environment_known` and calls
the state-header adopter described above (which adopts a provisioned profile and publishes the
owning profile's city scope, or keeps a fresh region alias bootstrap retail until the city state
opens the profile). `cEcoGame::Read` stores the loaded state's EGB environment in that field
(`0x005EDA99`..`0x005EDAA8`) and then calls `InitGame` (`0x005EDB32`), so the city instance publishes
the city environment (`0xE11F2425`, measured) and the region game publishes its own authored
environment (`0x6BEC5DFF`, measured). The emitted stub gate compares exactly these four words, which
makes it the machine-code copy of the same predicate; the two setter detours call the Rust predicate
directly. The region map view, which runs the same terrain stages, therefore reads the retail
`1024.0` flat/max scale, the retail `[128,128]` terrain `MapBounds` pairs, the retail
`copyControlMapToHeightMap` bytecode and the untouched retail environment cells for the
state/tile-read sites. The `StampTheMaps` write-back sites use the wider render gate above: when
the active custom profile is provisioned for the region's declared-region alias (including the
shared donor alias and a fresh `128`-side region state) they keep the custom source extents, so
pages baked in Region View are stamped from the current `combinedEcoMapRT` instead of retaining
raw authored ED forest density.

| Gate shape | Sites | Region map view |
| --- | --- | --- |
| per-instance (`cEcoGame` environment, city or provisioned region group) | `EcoGameGrid`, `EcoGameBounds` | retail region: keeps retail `128×128` / `±1024`; a custom region state created by this build (mount overlay) or saved by the engine takes the profile dimensions, while an earlier-build fresh region's `128×128` bootstrap stays retail until the city state opens the profile |
| process-wide, city-guarded | `TerrainScaleSetter`, `CreatePixelShaderCache`, `MapBoundsTerrainBoundsStage`, `MapBoundsTerrainMipStage`, `OriginalHeightSamplerCall`, `BuildMapBlockingF0Reader` | reads retail values (retail converter, retail `shl ecx, 8`, retail `[128,128]` terrain `MapBounds` pairs) |
| process-wide, render-guarded (`StampTheMaps` write-back) | `StampHalf`, `StampWidth`, `StampAlignX`, `StampAlignY` | custom source extents when the active custom profile owns the city environment or its declared-region alias (including a shared donor alias and fresh `128`-side state); otherwise the retail `1024/2048/1/(1<<mip)` replay |
| process-wide, profile-armed + published-city guarded | `CreateVertexShaderCache` | applies while the profile is armed and either no city environment is published yet (the cold shader-item load) or the published environment is the profile's; a mismatched published city reads the retail `vs_3_0` bytecode |
| process-wide, unpatched retail anchor | `TerrainMaxScaleSetter` | retail vertical height span `2048.0f` in every context; the authored F0/physics/Bullet contract must not be substituted |
| process-wide, profile-gated (four seams) | `TerrainHeightRtSide`, `TerrainNormalRtSide`, `CollisionAddTerrain`, `TerrainRegionGridScale` | open: a selected custom profile also sizes the near height/normal RTTs, widens the region view's Bullet extents and scales any region-grid clamp that runs (see below) |
| process-wide scalar value (no city guard) | `TerrainPhysicsFace`, `ControlExtentX`, `ControlExtentY`, `FlatteningSlot730`, `CameraConstrainTarget`, `TerrainHeightCellUnit` | still reads the city-scaled (or fixed retail) scalar word |

Four sites use the profile-level `custom_active` byte (`RegionEnvironmentRegistry::is_custom_active`)
instead of the two-level predicate, and all four share the same exposure: a custom profile still
selected while the region map view or a Vanilla `2048 m` city runs keeps the profile values.

- `CollisionAddTerrain` runs in `cGraphicsGame::StartGame`, one of the earliest terrain stages of a
  city start and therefore **before** `cEcoGame::InitGame` publishes `city_environment`; a
  two-level gate is closed there even for the city the profile was authored for, which is why the
  earlier city-guarded stub never widened the Bullet extents in the live `8 km` run. The stub
  reads only `custom_active`, so a selected non-vanilla profile writes `side_meters / 2` there.
  No earlier city-context scalar exists to discriminate on — `ActiveRegionScalars::city_environment`
  is written only by that same `InitGame`.
- `TerrainHeightRtSide` / `TerrainNormalRtSide` are the paired `cTerrainHeightMap::Init` RTT side
  pushes; their profile-gated stub (`emit_profile_gate`) is described in the height/normal RTT
  paragraph above. The two-level gate was not proven open at those allocations.
- `TerrainRegionGridScale` uses the same profile-level gate because the region object's cell-count
  clamp runs during multiple region-grid initializations per load (including stages before the city
  scope is published), and the two-level gate was not proven open at that clamp site. Vanilla-only
  and menu sessions replay the stolen `cmp`.

Trade-off, stated explicitly: with a custom profile still selected while a **vanilla `2048 m`**
city starts, that city's Bullet extents also widen to the profile half extent. That is acceptable
because the profile is process-wide configuration the user enabled (the same exposure the ungated
scalar sites above already carry: the control-map ortho extents and the flattening slot read the
process-wide `side_meters` whatever city is loaded), and the only effect is that the Bullet
sampling box is larger than the retail city's rendered terrain, moving the raycast-fallback
boundary outward. It cannot introduce an invisible wall inside the retail city, because the box only
grows away from the retail centre the vanilla city already occupies.

The six remaining ungated sites are deliberately process-wide: the physics face (`side / 4`), the
two control-map ortho extents, the flattening/camera shader slots and the fixed F0 height-cell unit
are scalar values the loaded city's control map, GPU and physics pipeline consume, and the region
map view was measured to keep working with them (see
[Runtime validation](#runtime-validation-4-km-8-km-32-km)); the control-map ortho and height-cell
unit are the only two whose scalar changed shape. They are the last process-wide residuals;
a runtime region-view pass still has to prove no visible regression. The F0 stride seam was
re-gated with the sampler increment: it used to select the process-wide shift unconditionally, which
was harmless while the converter still produced retail `0..255` coordinates but would have read a
`f0_side`-stride row of a retail `256 × 256` field in a region view, so it now replays
`shl ecx, 8` whenever the city gate is closed.

The added compare instructions grew the reviewed stub byte images; the current sizes are pinned by
the byte-image tests in `tests/region_engine.rs` and the emitter tests in `region_engine::stubs`
(for example `EcoGameGrid` 130 bytes, `EcoGameBounds` 189, `MapBoundsTerrainBoundsStage` 100,
`MapBoundsTerrainMipStage` 102, the profile-gated `TerrainRegionGridScale` 120, and
`ControlMapRtSide` 475 including its 388-byte road-stamp mip block). Both branches of every stub pop
the gate's `EAX`/`EFLAGS` and replay the stolen retail bytes exactly when the gate is closed. What
stays unverifiable offline is ordering for the remaining city-guarded sites: their gate assumes the
city's `cEcoGame::Read`/`InitGame` runs before the terrain stages that consume it, which the runtime
cold start in the frame-contract plan has to measure. The collision seam no longer makes that
assumption; what remains unmeasured there is the runtime extents value itself, recorded by the
`REGION_COLLISION_TERRAIN` probe line below.

#### The page lattice is not a city dimension

The terrain is a `cTerrainSVT` sparse virtual texture with a **fixed `2048 m` page lattice**:

- the page-cache lookup (`0x007F_2220`) normalises a world position with the hard-coded `1 / 2048`
  float at RVA `0x00DA495C`, so a page is `2048 m` wide regardless of the city side;
- every **retail** `0x03E421F0` F0 tile is `256 × 256` L16 words at `8 m` (`131,092` bytes, row
  stride 256); a custom city authors `f0_side × f0_side` samples (512², 1024² or 4096²) across
  `±side_meters / 2`, and the `PointSampleOriginalHeight` sampler seam maps the world point to that
  field (see [the original-height sampler](#the-original-height-sampler));
- the profile-scaled SVT frame already lives on the SVT object (`+0x252E4` / `+0x252E8`,
  `T = 2H`; measured `16 384 / 8 192` for the `8 km` city), separately from the shared cells;
- the three environment cells `[0x00D23738] = 2048.0f`, `[0x00D037FC] = 1024.0f` and
  `[0x00D229EC] = -1024.0f` are the page unit, the half extent and the page-frame minimum of that
  lattice. The page frame builder (`0x00803070`) stores `min.z = [0x00D229EC]` and
  `max.z = [0x00D037FC]`, the page AABB height decodes as `norm * [0x00D23738] - [0x00D037FC]`
  (`0x00803110` / `0x0080313B`), the node bounds use the same pair and the page vertex builder
  (`0x0080BCC0`) maps page-local coordinates with `coord * [0x00D23738]` into a `2048 m` quad.

Retail only coincides (`side 2048 = page 2048 = T 2048`). An earlier build wrote the city side into
all three cells (`8192.0f` / `4096.0f` / `-4096.0f` for an `8 km` city), which made every page AABB
and quad `4 ×` too large and `-2048 m` off-centre against the fixed page system. Far views still
looked right because the oversized frame enclosed the terrain, but the close-zoom per-page path
(builder mode `2`, page descriptors indexed against the `2048`-based visible-page list) rejected the
pages the frustum selected — `0x00803106` ("index >= visible count") and the four corner-sample
rejections `0x008031A7/31C4/3202/3240 -> 0x008030D3` ("return false") — so chunks disappeared with
zoom and view angle. The cells are therefore **left at retail**; the fix is documented in
ignored investigation evidence and the loader never writes a data cell.

The "double road"/ghost roadbed is a separate, **live** symptom of the same lattice rule on the
write-back side (ignored investigation evidence): an earlier build also substituted `side_meters` for
the page unit at `0x0080_A64E`, so `cTerrainPage::StampTheMaps` built a `side_meters`-wide
destination quad against a `2048 m` page and squeezed the city surface — including the roadbed
layer the terrain shader paints from the control map — `4:1` into the page texture. The save and
map package contain no such geometry, so it was regenerated on every page update. The page-unit
site is now a verified-but-unpatched retail anchor and only the source-side extents scale. Residual
ghost reports are discriminated with GPU evidence by the
retired rt-dump diagnostic (its policy/encoding now live in the separate diagnostic mod over the
runtime-armed capture seam; see [Runtime-armed diagnostic seams](#runtime-armed-diagnostic-seams-flg-06)),
which copied the targets bound at `Present`, the offscreen targets the game binds through
`SetRenderTarget`, and the textures created through `CreateTexture` (including the terrain control
map), so a baked stamp write and a separate retail-scale overlay could not be confused with each
other.

The city width reaches only the two `SetupOrthoViewForControlMap` extent readers, the
`cTerrainPage::StampTheMaps` write-back **source** sites and the six `cRegionDecals`
extent/transform readers:

| Site | Retail | Custom city |
| --- | --- | --- |
| `ControlExtentX` (`0x0028_24E3`, `d9 05 38 37 d2 00`) | `fld [0x00D23738]` | `disp32` redirected to `ActiveRegionScalars::side_meters_f32_bits` |
| `ControlExtentY` (`0x0028_2501`, `d9 05 38 37 d2 00`) | `fld [0x00D23738]` | same process-owned word |
| `StampHalf` (`0x0080_A68A`) | `mPosInRegion - 1024.0f` | gated stub `mPosInRegion - side_meters / 2` |
| `StampWidth` (`0x0080_A6D9`) | source width `1 / (1 << mip)` from the `1.0f` at `0x0080_A6C3` | gated stub loads `side_meters / 2048` then executes the retail divide → `side_meters / (2048 << mip)` |
| `StampAlignX` / `StampAlignY` (`0x0080_A7DF` / `0x0080_A814`) | `GetOrthoOffset` width `2048.0f` | gated stub `side_meters` |
| `StampPageUnit` (`0x0080_A64E`) | destination page rect `× 2048.0f` | **retail, never patched** |
| `RegionDecalBoxDepth` (`0x0044_3401`) | decal box z `2048.0f` (`[0x00D2B5BC]`, a separate `.rdata` constant, not `[0x00D23738]`) | `disp32` (offset 4) → `side_meters` |
| `RegionDecalBoxMin` / `RegionDecalBoxMax` (`0x0044_340C` / `0x0044_3414`) | decal box x/y `-1024.0f` / `+1024.0f` (`[0x00D229EC]` / `[0x00D037FC]`) | `disp32` (offset 4) → `-side_meters/2` / `+side_meters/2` |
| `RegionDecalTransformOffset` / `RegionDecalTransformMatrixOffset` (`0x0044_379A` / `0x0044_38FB`) | `SetTransform` translation z / matrix column 2 `− 1024.0f` (`subss [0x00D037FC]`) | `disp32` (offset 4) → `side_meters/2` (still subtracted) |
| `RegionDecalTransformScale` (`0x0044_38DB`) | `SetTransform` `1/1024` normaliser (`[0x00D2A4B0]`) | `disp32` (offset 4) → `1/half` = `2/side_meters` |

The two control-map readers are the only confirmed city-width readers of `[0x00D23738]` outside the
stamp stubs. Each is a six-byte `fld dword ptr [disp32]`; the loader overwrites only the `disp32`
(instruction offset 2) with the address of the process-owned `side_meters` word, which the active
profile publishes (`2048.0f` for vanilla, `8192.0f` for the `8 km` profile) — the exact redirect
shape the previous live build already carried at both sites (`d9 05 3c 54 11 6e`,
`fld [0x6E11543C]`). The shared cell keeps its retail value, so the page AABB/quad path is untouched
and no reader has to be enumerated.

**Region-decal / understructure layer (`cRegionDecals`).** `SC::cRegionDecals::BuildVertexBuffer`
(`0x0044_3330`) builds each decal box from `-1024.0f` / `+1024.0f` in x/y and a separate `.rdata`
`2048.0f` (`0x00D2B5BC`) for z, then `cRegionDecals::SetTransform` (`0x0044_3750`) shifts the
translation z and matrix column 2 by `-1024.0f` and normalises the `regionDecalInfo` matrix by
`1/1024` (`0x00D2A4B0`). None of these six reads touches the shared `[0x00D23738]` control-extent
cell; the `.rdata` cells themselves are never written (the `1/1024` cell is shared with a reader at
RVA `0x003E_EDF3`). All six sites are eight-byte absolute-operand instructions whose `disp32` at
instruction offset 4 is redirected to the profile-published `ActiveRegionScalars` words
(`side_meters_f32_bits`, `half_extent_bits`, `negative_half_extent_bits`, `inv_half_extent_bits`),
so a custom city's box spans `±side_meters/2` in x/y and `0..side_meters` in z, with the transform
normalised by `1/half = 2/side_meters`. Vanilla, the menu and the region view read `-1024`, `+1024`,
`2048` and `1/1024` — the retail constants — so their rendering is bit-identical. The UV path and
the PS coverage are described under
[the region-decal world→UV paragraph](#worlduv-spare-uniform-lane).

The `cTerrainGfx` terrain height-cell sampler (`0x007E_F410`) is a separate fixed-extent case: it
turns a world position into a word index of a `256 × 256` L16 F0 tile, normalising by the hard-coded
`1 / 2048` lattice and then multiplying the cached tile coordinate by the cell extent read from
`[0x00D23738]`. The cell is always `2048 m` wide; `TerrainHeightCellUnit` redirects the absolute
operand of `movss xmm3, ds:[00D23738h]` at `0x007E_F41C` to
[`TERRAIN_HEIGHT_CELL_EXTENT`](../../crates/simoder-d3d9/src/region_engine/terrain_page.rs)
(`2048.0f`), a process-owned word, so the sampler is pinned to the retail layout even though the
cell itself is retail too (pinning it made the earlier `side_meters` write harmless and stays as a
fail-closed guarantee). The sampler's own map-relative lattice (`+0x252E4` / `+0x252E8`) stays
profile-derived.

#### The original-height sampler

The second F0 reader is the `PointSampleOriginalHeight` sampler
(`0x007E_FDD0`..`0x007E_FF53`), the ground-height service the RCI/zone placement validation
consumes. It looks up its `0x03E421F0` map in the receiver's map table, converts the world point
with the retail coordinate converter `0x00BF2D60`, indexes the word field with
`row << 8 | column`, and decodes the returned L16 word. Its six direct callers are the five in-loop
ground samples of the placement validator at `0x006F1710` (`0x006F1A21`..`0x006F1E1D`, which
interpolates the zoned rectangle and rejects cells whose sampled height differs from the tool's
reference by more than the configured threshold) and the `0x00BF0490` thunk that samples the tool's
current point (`0x0103E5D8`). The validator's callers are `0x006F29EC` and `0x006F576A`; the latter
gates the run on the thunk result, which is why an invalid ground height suppresses the whole
placement/zone write instead of emitting `cZoningGrid::AddOrUpdateParcel`.

The retail converter has the retail `256 × 256` contract: it divides by the active map half extent
(`divss xmm0, ds:[0103E87Ch]`), applies `* 0.5 + 0.5`, and scales by the shared `255.0f` maximum
(`movss xmm3, ds:[00D02BA4h]`). On an `8 km` city the authored field is `1024 × 1024` samples
across `±4 096 m`, so the retail mapping samples only `0..255` of it — the mismatch upstream traced
to the rejected RCI placement, which matches the hover-works/click-does-not-write symptom recorded
in ignored investigation evidence. Two gated mid-function stubs now carry the profile
mapping, and both read only process-owned scalars the active `CityDimensionProfile` publishes:

| Seam | Retail window | Custom city | Vanilla / region view |
| --- | --- | --- | --- |
| `OriginalHeightSamplerCall` (`0x007E_FEB9`) | `call 0x00BF2D60` | Rust helper maps the point with `original_height_sample_index` over `f0_side` samples across `±side_meters / 2`, saturating out-of-range/NaN coordinates to the field edge | calls the retail converter |
| `BuildMapBlockingF0Reader` (`0x007E_FECA`) | `shl ecx, 8` | shifts by `f0_shift` (`log2(f0_side)`, `8..12`) | replays the retail `shl ecx, 8` |

The helper reads `half_extent_bits` (the profile's `side_meters / 2`, `1024.0f` vanilla) and
`f0_shift` (published from `f0_side`), so a profile change re-targets the same patch bytes and
clearing the profile restores the retail words. The mapping mirrors the retail arithmetic
(`trunc(((world * (1 / half)) * 0.5 + 0.5) * (f0_side - 1) + 0.5)`), so a `2048 m` profile
reproduces the retail sample exactly. The paired `cTerrainHeightMap::Init` height and normal
render-target allocations (`TerrainHeightRtSide` at RVA `0x0080_8946` and `TerrainNormalRtSide` at
RVA `0x0080_899E`, `+0x58` delta) are resized by profile-gated mid-function stubs to
`profile.height_rt_side()` — the **Vanilla `8 m/px`** density measured from the retail runtime (a
Vanilla `2048 m` city binds its height/normal targets at `256²`: ignored investigation evidence),
`side_meters / 8` (`4 km → 512`, `8 km → 1024`, `16 km → 2048`, `32 km → 4096`), replaying retail
`push 0x100` (`256²`, `8 m/px`) when no custom profile is selected (Vanilla-only session, menu).
Because the stub uses the profile-level `custom_active` gate, a selected custom profile also sizes
these RTTs in the region map view and for a Vanilla city (the documented four-seam profile-only
exposure). The near height and normal maps
therefore have the same texel density as `f0_side` (the F0 original-height raster, derived from
the region `terrain.png` since R6c,
`side_meters / 8`, `8 m/px`) and as Vanilla; the `f0_side` consumers
(`original_height_sample_index`, `BuildMapBlockingF0Reader`, the `f0_side`-sized r7
`regionStampHeightFromControlPS` target) keep that density. One
`REGION_HEIGHT_RT height_normal_side=… side=… meters_per_px=… f0_side=…` line is emitted once per
side change. The other terrain coordinate converters (`0x00BF2DD0`, `0x00BF2E90`, …) keep the
retail maximum because only the sampler's converter call is replaced.

The engine's shared terrain **control-map** render target (`controlMapRT`, a render-graph RT
record) is sized separately by the tag-matched `ControlMapRtSide` seam (`0x0008_B8CC`, the
`0x1e`-byte `w`/`h` resolution block of the render-target-manager loop `0x0048_B7D0`). The record's
retail `1024 px` side is `8 m/px` on an `8 km` city, four times coarser than the retail-density
`2 m/px` control map (`1024 px` over `2048 m`); the stub substitutes the configured side for the
four control-family tags — `controlMapRT` (`0x092C_FE28`), `controlMapRT2` (`0x99D4_18CA`),
`controlMap4Cpu` (`0x1E53_E618`) and `controlMapDepth` (`0x7EED_4E85`) —
(`max(2048 m, largest declared custom side) / controlMapMetersPerPixel`: `1024` on a Vanilla-only
session at the default `2 m/px`, `4096` for an `8 km` city) and replays the retail bytes for every
other RT record. The two sibling records are not decoration: the control-map generation script
round-trips the live map through them (`region↔control`: store the control map into the `1024`
record, then load it back into `controlMapRT`), so a sibling left at the retail side resolves the
whole control content to `8 m/px` on an `8 km` city — the road cut/fill and the lot-base/control
corridor stay at the retail width while only the sampled texture gets finer. The depth record is
the depth/stencil target of the control-map layer render (the road and lot-base draws against the
control-map orthographic view): left at the retail `1024 px` it is smaller than the `4096 px`
control-map viewport, so those draws cannot depth-test correctly and the fresh road cut/fill and
lot-base content do not reach the control map. All four resolve to the same side, so the round-trip
stays one-to-one and the layer render has a matching depth surface. The manager's descriptor reuse check re-creates each RT when the
side changed, so a main-menu re-registration picks up the override.

The stock road-stamp mip chain is separate from the four base targets: the render script creates
`controlMapRT_Mip1..5` and `controlMapDepth_Mip1..3` with fixed retail sides `256/128/64/32/16`
(`512 >> level`). `cTerrainPage::StampTheMaps` samples `controlMapRT_Mip1` for the road cut/fill
height, so on a city wider than `2048 m` those sides cover the whole city and the stamp cell grows
to `8 m × (side / 2048)` (`32 m` at `8 km`, the geometric stepping and blocky fill measured in
 R26). The `ControlMapRtSide` stub appends a tag- and extent-guarded block that shifts the
eight stock mip records left by `log2(factor)` when
`ActiveRegionScalars::control_mip_scale` (`control_mip_scale_for_side(side_meters)`) is `2`, `4`,
`8` or `16`: `1024/512/256/128/64` mips at `8 km`, keeping Vanilla's `8 m/px` world density **for
that declared reference**. The factor follows the same declared reference as the base family and
is published at boot, so the first render-target-manager loop resolves the wider mips together
with `controlMapRT`; the retail `2048 m` factor is `1` and every non-stock or already-expanded
descriptor falls through untouched.

The factor is a **session reference** (the largest declared custom city side), not the loaded
city. Two documented consequences:
- A Vanilla `2048 m` city loaded in a session that declared an `8 km` city keeps the factor-4
  chain and the `4096 px` base control map: over that city the base map is `0.5 m/px` and the
  scaled `Mip1` is `1024 px` = `2 m/px` (4× retail's `8 m/px`), not `2 m/px` base. A Vanilla-only
  session keeps factor `1` (`256 px` Mip1, `8 m/px`).
- The compiled `surface_targets` RenderScript lane pre-expands `controlMapRT_Mip1..5` and
  `controlMapDepth_Mip1..3` to `control/2..32` (`2048/1024/512/256/128` at `8 km`). The extent
  guard leaves those pre-expanded descriptors untouched, so that lane keeps `4 m/px` at `Mip1`
  (finer than the stock-chain `8 m/px`); it is not normalized by this block and is tracked as a
  deferred follow-up (owner: renderer bridge; re-evaluate on the first probe-confirmed compiled-lane run
  or the first road-stamp artifact report with the compiled lane active). A pre-expanded or
  already-scaled record is never multiplied again.

Live verification on the final build covered both lanes: with the `simoder.retail-surface` carrier
enabled the compiled lane was active (`Synchronized 13` raw resources; the probe-enabled 16:50 run
logged `declared=13 compiled=12 substituted=12`) and left the pre-expanded mips untouched; with the
carrier disabled the stock chain was active (`Synchronized 1`) and scaled `Mip1` to `1024 px`
(`8 m/px` at `8 km`). Vanilla 53/98 was exercised on the final build in both lane states
(`custom=false`, active side `2048`).

One bounded `CONTROL_MIP_CHAIN scope=declared-reference path=scaled|retail factor=<n>
reference_m=<m> stock_mip1=<px> stamp_cell_m=<m>` line is emitted per declared-reference factor
change, and `control-map-rt:` includes `mip_scale=<n>`. The `retail` log path is not emitted on a
default Vanilla-only boot because the initial factor is already `1`; it is reachable only when a
larger reference is withdrawn. The line reports the declared-reference expectation, not the loaded
city's actual density.

The family is registered by the first render-target-manager loop the engine runs, which happens as
soon as the D3D9 device exists, on the game thread, concurrently with the loader worker that mounts
the mods' region declarations. The side therefore has to be published **before** that loop can run;
a publish that lands after the device attach leaves the family at the Vanilla default side
(`1024 px`, `8 m/px` on an `8 km` city) because the city load re-creates the RTs from the registered
descriptors without running the manager loop again. Two boot mechanisms own the ordering
(`region_engine::control_map_boot`): the declaration pass pre-publishes the declared side from the
cheap Schema 4 `city.toml` extent pre-scan at its very start (before the validation/package
synthesis that makes the pass slow; `RegionEnvironmentRegistry::pre_publish_declared_control_map_rt_side`),
and the first `CreateDevice` completion holds the device's return to the game until that pre-scan
resolves, bounded by `DECLARED_CONTROL_MAP_SIDE_WAIT` (`1500 ms`); on timeout it fails closed with
one `control-map-rt: expected side not published before D3D device creation; keeping side=…px (fail
closed)` warning and keeps the current side. The `ControlMapRtSide` stub records the side it
resolved for each control-family record; the present path emits one bounded
`control-map-rt-created side=<created> expected=<expected>` line per distinct pair, so a live log
shows the side the family was actually created at (`side=4096 expected=4096` on an `8 km` city at
`2 m/px`; `side=1024 expected=4096` is the late-publish boot race).


The write-back **destination** is the fixed page lattice and stays retail; the **source** geometry is
gated at four verified byte-for-byte sites by the render/stamp gate (including the active custom
profile's shared declared-region alias and a fresh `128`-side region state, without opening the
state/tile-read gate). The page-unit multiply `StampPageUnit` (`0x00C0A64E`,
`f3 0f 59 15 38 37 d2 00`) is deliberately not installed: it computes the destination SVT page rect
`idx * (2048 << mip) - H` from the mip/tile indices and `H = [esi+0x252E8]`, so substituting
`side_meters` drew a `side_meters`-wide quad onto a `2048 m` page and squeezed the whole city surface
(including the roadbed overlay) `4:1` into the page texture — the "double road" ghost. `StampHalf`
(`0x00C0A68A`, `f3 0f 10 3d fc 37 d0 00`) moves the source lower-left to
`mPosInRegion - side / 2`, `StampAlignX`/`StampAlignY` (`0x00C0A7DF` / `0x00C0A814`) pass
`side_meters` to the two `GetOrthoOffset` calls, and `StampWidth` (`0x00C0A6D9`,
`f3 0f 5e 44 24 50`) supplies the source-overlap width: the stub loads `side_meters / 2048` from
`ActiveRegionScalars::stamp_cull_width_bits` and then executes the untouched retail
`divss xmm0, [esp+50h]`, so the bound becomes `side_meters / (2048 << mip)` (the city width divided
by the actual page size) and every page overlapping the city is accepted. The retail `1.0f` load at
`0x0080_A6C3` stays untouched because it is dual-use: it is also the width-independent
`U < 1.0` right-edge rejection, so widening it would over-stamp pages on the wrong side. Without the
`StampWidth` stub the retail bound accepts only the central `2048 m` page of an `8 km` city; the
offline page-geometry model in `tests/region_engine.rs` pins both the retail `1`-page and the fixed
`4 × 4 = 16`-page mip-0 set.

The page-lattice contract and the redirects are checked by `tests/region_engine.rs`:
`the_process_owned_side_meters_follow_the_active_profile` covers the vanilla `2048.0f`/`1.0f`/
`1024.0f`/`-1024.0f`/`1/1024`/shift-`8` payload, the custom payloads, the profile change
re-publication and the retail restore; `the_installed_batch_is_44_text_patches_and_no_retail_data_cell`
pins the `10 + 22 + 11 + 1` mechanism split, asserts no installed seam targets a retail data cell,
and asserts no patch
targets the page-unit site or the vertical height-span setter; `control_extent_ortho_readers_redirect_only_the_operand` proves the
byte-exact redirect image at both sites; `stamp_write_back_seams_match_the_checked_in_live_image_slice`
pins every authored RVA, prefix and emitted vanilla replay; and
`the_widened_stamp_bound_accepts_the_full_8km_page_set` models the write-back geometry and asserts
the accepted page set. `region_decal_extent_seams_redirect_only_their_operands` pins the six
`cRegionDecals` windows, their operand offsets, the process-owned scalar-word mapping and the
length-preserving redirect image. The loader-patched fail-closed test covers a drifted prefix. The
original-height sampler pair is pinned by
`original_height_sampler_seam_matches_the_checked_in_live_image_slice` (RVA, prefix, converter
target and the retail `255.0f` / half-extent operand cells),
`original_height_sampler_mapping_is_byte_exact_for_4096_8192_and_32768_m` (published bits and
exact sample indices, plus vanilla retail parity) and
`original_height_sampler_is_invisible_for_vanilla_and_the_region_view` (the gate table, the retail
replay and the profile-clear restore).

What still remains after this increment:

- **The page frame/vertex builders themselves** are not re-measured live: the restored retail cells
  are derived from the verified geometry and the diagnosis, not observed in a rendered close-zoom
  frame. The same applies to the new `StampWidth` bound: its byte image and page-set arithmetic are
  verified offline, but a live `8 km` frame has to confirm the full city is stamped and the ghost is
  gone.
- **Compiled RenderScript resources** (`0x0469A3F7` groups) still carry retail `controlMap*`
  dimensions; the runtime `copyControlMapToHeightMap` substitution is the only resource-side fix.
- **The region map view while a custom city is active** must be exercised live, in particular the
  six ungated scalar sites.
- **Physics/collision read-back** (`UpdatePhysicsMap`) has not been re-measured against the widened
  play area. Its cell count and both divisors are already profile-driven (see
  [the physics/blocking map](#the-physicsblocking-map)); the live readback and the Bullet BVH
  dimensions (`0x0077_E940`) still have to be measured.
- **The original-height sampler acceptance** is offline-only: the seam's byte images, gate table and
  mapping are pinned, but whether the `8 km` city's placement/zone validation now accepts a write
  (`AddOrUpdateParcel` / `ParcelQuery` counters moving on click) can only be proven by a live
  launch.
- **D3D9 fallback lane** for the stock/older compiled shader packages (`contour_device.h`:
  device-vtable `CreatePixelShader`/`SetPixelShader` twin cache): not ported, so a package that
  carries the retail `0x0469A3F7` payloads without the r7 rewrites silently keeps the retail
  contour/control-map UVs.
- **Compiled control-map resource lane** for the ghost/UV class: Simoder's existing
  `resource_bridge` surface lane activates when a Schema 3 `simoder.raw-resources` mod declares
  the 12 decompressed retail `0x0469A3F7` payloads; the digest-pinned substitution and the
  always-on `surface-lane` observation exists (see
  [the activation contract](#activation-contract-what-a-schema-3-mod-must-declare)). Authoring
  tooling that prepares those payloads lives outside the Simoder release. R27 live runs
  confirm the carrier mounts and the compiled lane substitutes the 12 payloads (`Synchronized 13`;
  the probe-enabled 16:50 run logged `declared=13 compiled=12 substituted=12`); whether the
  ghost-scale read side disappears remains unverified. Generating the transform straight from the
  loader's in-memory DBPF build (no mod payload required) would remain a convenience, not an
  activation prerequisite.
- **`cZoningGame` destructor path**: only `cZoningGrid::Shutdown` is detoured; the owner destructor
  that destroys the retail grid object is still retail and must be audited before the ecosystem
  trusts a reload/disable cycle with the external chunk buffer.

#### The physics/blocking map

The physics chain has exactly two city-dependent inputs, and both are profile-driven; the
`UpdatePhysicsMap` procedure itself (`0x00BE_C1B0`) contains no dimension constant.

`UpdatePhysicsMap` samples the CPU control map into a `u16` height raster and is followed by
`SCBvhHeightField::Update` (`0x0077_E940`), which rebuilds the Bullet height field. At entry it
derives two integer strides from runtime fields:

- `0x00BE_C1D5`: `physicsFace / ecoSide` (`edi`), the physics cells per Eco cell;
- `0x00BE_C1F2`: `controlMap4Cpu.width / physicsFace` (`ebp`), the control-map samples per physics
  cell.

The raster side is `physicsFace`, read from the physics height-map object (`[[arg0+0x14]+0xC]`).
That object is sized by the `TerrainPhysicsFace` seam (`0x007F_7BC9`: retail
`push 0; push 100h; call 0x00BE_C970`); the call stores the side at `[raster+0xC]` and
allocates `side² × 2` bytes for the `u16` words at `[raster+0x14]`. The stub pushes the
process-wide `ActiveRegionScalars::physics_face`, so the map's cell count and both strides follow
the profile without a second site. The source raster is the `controlMap4Cpu` texture the compiled
surface lane mounts at `profile.control_rt_side()`; `validate_render_target_strides` already
refuses a lane payload whose plain `controlMap*` records are smaller than, non-square, or not
divisible by `physics_face`, so both `idiv` operands are positive integers by construction. For the
measured `8 192 m` city the derived profile is `physicsFace 1 024` (`8 m` cells) and the deployed
`controlRtSide 2 048`, so `ebp = 2`, the retail control-sample stride.
`MAX_DERIVED_PHYSICS_FACE = 2 048` stays the derivation clamp, so the `32 768 m` city keeps a
`2 048²` physics map (a `16 m` cell) instead of the linearly derived `4 096`.

The retail decode constants (`[0x00DA46D8] = 2048/255`, `[0x00DA46D4] = 2048/255²`,
`[0x00CFA0E8] = 65535.0f`) are height encoding, not city dimensions, and they stay retail. So does
the runtime height pair: the vertical span `[0x0103E884]` is the authored `2048.0f` contract (see
[above](#installed-native-surface-simcityexe-10360)) and the bias `[0x0103E888]` is the retail
`-1024.0f`; the `maxScale` setter that writes the span is a verified-but-unpatched anchor, so the
`8 km` profile leaves both at their retail values. The residual dependency is explicit: the raster
fill divides the decoded control-map channels by the *retail* `[0x0103E884]`, and
`SCBvhHeightField::Update` multiplies the raster word by the *retail* `extents.z`; those two only
cancel because both are `2048`. If a future build ever moved the vertical span, the
`UpdatePhysicsMap` decode would have to move with it, and the current seam surface intentionally
does not do that — the vertical play area is the fixed `±1024 m` box for every profile.

The **blocking** half is the `cPhysicsWorld::AddTerrain` call at `0x0068_AC0A` (inside the
`cGraphicsGame` start path `0x0068_A3A0`; the catalogue seam is its
`add esp,18h; lea eax,[esp+28h]` window at `0x0028_ABF1`). It reads two terrain-config `vec3`
properties (`0x094C1884` / `0x094C1885`; retail `(1024, 1024, 2048)` extents and
`(0, 0, -1024)` centre) and hands them to `cPhysicsWorld::AddTerrain`, whose field samples the
extents box at `2 × half_extent / faceSize` (retail `2 × 1024 / 256 = 8 m`). That box is what the
cursor, road and RCI placement raycasts hit, so the retail `±1024 m` extents leave a widened city
with no collision ground outside the centre square — the "cannot build here" / invisible blocking
boundary. The `CollisionAddTerrain` stub writes `side_meters / 2` into the extents vector's
`x`/`y` (`[esp+58h]`/`[esp+5Ch]` before the stolen stack cleanup) and replays the retail window
otherwise; the `z` extent and the centre vector stay retail because the vertical play area is the
fixed `±1024 m` box, and for the same reason the `maxScale` setter that writes the vertical span
`[0x0103E884]` is a verified-but-unpatched anchor rather than a profile substitution. A profile
change re-publishes `half_extent_bits` and clearing restores `1024.0f`, exactly like the other
scalar sites.

This seam is **profile-gated**, not city-guarded: it runs in `cGraphicsGame::StartGame`, before
`cEcoGame::InitGame` publishes `city_environment`, so the two-level gate was closed at every live
city start even for the authored `8 km` city — the installed stub was byte-correct but its custom
branch never ran, which is why the `±1024 m` collision boundary (and the gizmo/highlight offset on
exactly that line) persisted. The gate table in
[Two-level custom-dimension gate](#two-level-custom-dimension-gate) records the trade-off and why no
earlier city-context discriminator exists.

What the physics seam does **not** prove statically, with the exact sites:

- The **`AddTerrain` callee** is reached through a runtime vtable (`[cPhysicsWorld vtable+0x70]`), so
  the extents/centre interpretation rests on the retail property values, the measured
  `2 × half_extent / face_size` spacing, and the review of the call site; the callee body itself was
  not decompiled in this pass.
- The **Bullet height-field dimensions** are read by `SCBvhHeightField::Update` from the BVH object
  (`[this+0x18]`/`[+0x19]`/`[+0x1C]`/`[+0x1D]`, `0x0077_E940`), not from the raster; the writer of
  those fields was not located statically. That is the remaining "blocking grid cell count" unknown.
- The vertical extent (`A.z = 2048`) and the centre `(0, 0, -1024)` stay retail by design; a
  custom height range is not derived from the profile anywhere in this seam, and neither is the
  matching `maxScale` cell `[0x0103E884]` (its setter executes retail bytes).
- The other blocking/placement ground source, the `cTerrainGfx` F0 tile cache
  (`0x00BE_F410`, four `256 × 256` L16 caches allocated at `0x00BF_0559` and recreated at
  `0x00BF_7BC9`), is the retail `256`-column `0x03E421F0` tile layout; the authored `f0_side` field
  is read through the separate original-height sampler seams above, not through this cache. Its
  `0x0103E87C` half-extent and `0x00D23738` page unit stay retail.
- Live acceptance is unmeasured: the retired probe build's `REGION_COLLISION_TERRAIN` line had to
  print `extents_bits=(0x45800000,0x45800000,0x45000000)` (`4096,4096,2048`) with `branch=custom` for
  the `8 km` city; with `engine-hook-probe` removed the measurement must come from a diagnostic mod
  hook on the catalogued seam. Only then can the runtime pass check the expected consequences: the raycast hits on
  both sides of the old `±1024` line, no sea-level fallback, and the gizmo/highlight staying under
  the cursor to the city edge. If the extents are measured `4096` and the wall persists, the next
  candidate is the blocking BVH (`SCBvhHeightField::Update` above), and the measurement above is the
  discriminator; whether the Bullet field's voxel count matches also needs that runtime launch.

### `PlayCell`, `mMapBounds`, and the EcoMap expected size

The play-cell derivation inside `cEcoGame::InitGame` consumes the **stored pair** at
`cEcoGame+0x44C` (`cvtsi2ss xmm3,[esi+44Ch]` / `cvtsi2ss xmm4,[esi+450h]`, then
`divss xmm0,xmm3` / `divss xmm1,xmm4` at `0x005E90E1`..`0x005E911B`), not the script `MapBounds`
property and not `flatScale`. The same pair is written earlier in the function at `0x005E8F57`
by `RegionSeam::EcoGameGrid`, whose stub replaces it with `CityDimensionProfile::eco_side` for
a custom profile, so `PlayCell = PlayArea side / eco_side` (`16 m` for the `4 km` and `8 km`
profiles). `flatScale` stays terrain-only and is settled through the `TerrainScaleSetter` detour;
the `maxScale` setter is deliberately unpatched, so the vertical bound is the unchanged `PlayArea`
Z maximum and the authored `2048.0f` height span.

The same `+0x44C` pair is also the **EcoMap expected size**: `cEcoGame`'s vtable slot `+0xB4` is
`0x005E43B0` (`lea eax,[ecx+44Ch]; ret`), and `cEcoMap::Init` (`0x00617740`) copies that pair into
the map object's `[+0x08]`/`[+0x0C]`. The per-EcoMap serialized-cell-count check at `0x0061805C`
compares the stream count against `[map+8] * [map+0Ch]` on the primary `cEcoGame::Read` path
(flag 0; the retry path at `0x005EDD18` passes flag 1 and skips it), so for a custom profile the
expected size is the patched `eco_side²` and the check agrees with the authored `512²` maps rather
than being a second 2048-derived input. The `MapBounds` property (`0x0D4AE7FE = [128,128]`) is
still read directly by two terrain-side readers, `0x005FAFC7` (inside the terrain bounds stage at
`0x005FAD20`) and `0x006F179D` (the mip-size stage that derives the terrain map dimensions). Both
seams resolve the property-id read and patch the following pair copy with a mid-function stub
gated by the two-level [custom-dimension gate](#two-level-custom-dimension-gate), so a custom
**city** builds its terrain bounds and terrain map dimensions from
`CityDimensionProfile::eco_side` instead of the shared script property; the vanilla `2048 m`
fast-path and the region map view both replay the retail `[128,128]` copy byte-for-byte. Whether
those stages run before the city load publishes its context remains the runtime question described
above.

The frame-contract analysis also listed `BuildMapBlockingGeometry` as a `MapBounds` reader. That
candidate is **not** a script-property reader in this build: the `0x0D4AE7FE` dword occurs exactly
twice in the live `10.3.6.0` image, at the two readers above, and the function containing the
`f0` stride seam (`0x007E_FDD0`..`0x007E_FF53`) is the `PointSampleOriginalHeight` F0 sampler,
which obtains its map from its receiver's map table instead of the property. No third `MapBounds`
seam is installed for it; the sampler's own two seams are `OriginalHeightSamplerCall` and
`BuildMapBlockingF0Reader` (see [the original-height sampler](#the-original-height-sampler)).

## Runtime-armed diagnostic seams (FLG-06)

Diagnostic probes are no longer Cargo features of Simoder. The default release build has no probe
feature and no probe behavior; the production artifact is built only with
`cargo build --release --target i686-pc-windows-msvc -p simoder-d3d9 --offline`.

The host exposes inert generic hooks and seams and stays inert until an admitted diagnostic mod arms
them at runtime:

- **Generic seam table.** An admitted native mod receives `SdDiagnosticSeamsV1` through the optional
  `SimoderModule_SetDiagnosticSeamsV1` export (`crates/simoder-d3d9/src/diagnostic_seams.rs`). The
  table is owner-scoped; `deactivate_native_owner` disarms every seam the owner armed. The table is a
  `#[repr(C, packed(4))]` ABI with compile-time size/offset assertions for x86 and the x64 host-test
  build.
- **Renderer layer-scaling override.** `region_engine::layer_probe` keeps only the generic
  `LayerFamily` set (ten stable mask bits), the process-wide override mask and the `disabled`
  predicate the shader/RenderScript transforms read. `set_layer_overrides(mask)`,
  `clear_layer_overrides()` and `layer_overrides()` are owner-gated; every family is enabled by
  default and no probe file or environment variable is read in the host. A diagnostic mod owns the
  token vocabulary, parsing, policy and reporting and calls the seam with the desired mask.
- **Render-target/texture/draw capture seam.** `d3d9_frame.c` compiles the raw D3D9 readback and
  event shims in every build (`simoder_capture_armed` is 0 and every callback pointer is null until
  armed). `install_render_capture(sink)` accepts one owner-scoped `SdRenderCaptureSinkV1` table
  (`want_present`, `accept_target`, `pixels`, `failed`, `bind`, `texture`, `set_texture`, optional
  `draw_frame`/`draw_sink` plus the draw-record layout), validates the header/owner/callbacks and
  installs them; `uninstall_render_capture` and owner teardown call `simoder_d3d9_capture_disable`.
  The installed sink's callbacks call the owner-gated control primitives (`read_surface`,
  `read_texture`, `release_surface`, `release_texture`) synchronously on the render thread. The host
  owns no dump scheduling, capture-target selection, DXT decoding or capture-file writing: that
  policy and encoding live in the diagnostic mod (`Simoder-DevTools-Diagnostics`), and Simoder no
  longer links the `texpresso` decoder. The host's `png` dependency remains for MCP game-frame
  capture (`renderer_frame.rs`) and mod-raster handling; it is not part of the diagnostic sink.
- **Native hook profiling.** The existing `SdHostHooksV1` table (`hooks_native.rs`) already exposes
  inert `pre`/`post`/`override` hooks on the catalogued seam targets (`cZoningGrid` consumers,
  load-result seams, `UpdatePhysicsMap`, traffic/clock seams). A diagnostic mod registers hooks on
  those targets to profile calls and outcomes; the host adds no second hook mechanism.
- **Read-only observations.** Always-on bounded observations (`host-status`, `region-load`,
  `surface-lane`, `runtime`, `logs`) remain the read-only surface the diagnostic mod's MCP tools
  project. `host-status.features.diagnosticSeams` reports whether layer scaling or render capture is
  currently armed (`layerScalingArmed`, `layerScalingMask`, `renderCaptureArmed`); no probe feature
  flags are published.

The retired developer-only probes are recorded in [ADR-0014](decisions/0014-diagnostic-seams.md):
`engine-hook-probe` (gate-decision slots, caller-capture markers, `cEcoGame::Read` and load-stage
observers), `zoning-grid-probe` (temporary `cZoningGrid` call counters and unplaced anchors),
`layer-probe` (file-driven per-layer UV switches), `surface-lane-probe` (duplicate mount log line),
`rt-dump` (surface/texture/draw dump policy and encoders) and `layer-streaming` (speculative CS-1
skeleton). Their production replacements are the runtime-armed seams above plus the always-on
diagnostics that remain in the release build (`region-load`, `region-gate`, `surface-lane`,
`host-status`). The `rt-dump` policy and encoding were migrated into the separate diagnostic mod
(`Simoder-DevTools-Diagnostics` slice 2, committed; pinned mod DLL `bc82db21…`, 983,552 B); the
host capture seam and readback shims are in place and the mod's `render_capture` tool arms them.
Live in-game capture validation remains NOT_RUN.

### Shader substitution ABI — verified

`0x004224E0` was disassembled from the exported live `.text` (see the provenance note below). It
is a thin forwarding wrapper and **not** a container parser:

```text
004224E0  mov  edx,[esp+8]        ; arg2  = out/ppShader
004224E4  mov  eax,ds:[00E738A8h] ; device global
004224E9  mov  ecx,[eax]          ; device vtable
004224EB  push edx                ; arg2
004224EC  mov  edx,[esp+8]        ; re-read -> arg1 = bytecode pointer
004224F0  push edx                ; arg1
004224F1  push eax                ; this
004224F2  mov  eax,[ecx+1A8h]     ; device method
004224F8  call eax
004224FA  xor  ecx,ecx
004224FC  test eax,eax
004224FE  setge cl                ; HRESULT >= 0
00422501  mov  al,cl
00422503  ret
```

Consequences, all now evidenced rather than assumed:

1. **Raw `ps_3_0` token stream, no length prefix.** The bytecode pointer is forwarded verbatim to
   the device method, which is the `CreatePixelShader(pFunction, ppShader)` shape where
   `pFunction` is `const DWORD*` starting at the version token. The `[total_len][token]` container
   modelled by `vftable::inspect_shader_blob` is a resource/capture format only, so returning
   the per-side validated body pointer from
   `region_engine::shader_ps30::validated_copy_control_map_ptr(control_rt_side)` is the correct
   shape (a `'static` leaked DWORD stream starting at the version token).
2. **No ownership transfer.** The wrapper neither frees nor reallocates the pointer, and D3D9
   copies the program into its own object, so a `'static` `.rdata` static is safe.
3. **No register input contract.** The callee reads only its two stack arguments (`arg1` at
   `[esp+4]`, `arg2` at `[esp+8]`) and immediately overwrites `EDX`; it never reads `ECX` and
   inspects `EFLAGS` only after its own call. Preserving `EFLAGS`/`ECX`/`EDX` in the stub is
   therefore defensive rather than load-bearing — it keeps the detour transparent for callers that
   *do* rely on a `call` not disturbing flags.
4. `add esp,14h` after the call is the caller's own stack cleanup for its pending pushes; the
   wrapper itself ends with a plain `ret`, so the stub's stack shape is unchanged.

### Compiled surface resources (`0x0469A3F7` binary lane)

The `CreatePixelShaderCache` substitution above only covers the one `ps_3_0` program the region
engine intercepts. The **compiled** `0x0469A3F7` resources stay retail-sized in stock SimCity:
the compiled runtime RenderScript `0x40212005`, compiled authored RenderScript `0x40212015`, and
the compiled D3D9 pixel cache `0x40212004` (each in four quality instances `0..=3`). With those
payloads unpatched, `controlMap*` keeps its retail side, so `UpdatePhysicsMap` divides
`controlMap / physicsFace` to a stride of `1` instead of `2` and road footprints stair-step every
`16 m`. This is a resource-space gap, not a `.text` seam, so it is implemented in
`crates/simoder-d3d9/src/resource_bridge/surface_targets.rs` rather than as a new seam.

A Schema 3 `simoder.raw-resources` mod may deliver the **retail** compiled payload for one of the
twelve accepted identities (`TYPE 0x0469A3F7`; groups `0x40212004`, `0x40212005`, `0x40212015`;
instances `0..=3`). `build_in_memory_dbpf_bytes_for_profile` copies every payload verbatim without
an active custom profile and, with one, routes those identities through the digest-pinned lane:

- Each identity pins the retail SHA-256 revisions upstream verified
  (`Simoder-OpenSCP/crates/sc-map/src/runtime_targets.rs`, local commit `ee140d46`); an unlisted
  digest is rejected, so an unknown game build fails closed before a byte is transformed.
- The RenderScript transform rewrites the seventeen named render targets to the
  [`CityDimensionProfile::layer_resolutions`](../../crates/simoder-formats/src/region_profile/mod.rs)
  sides (the single layer-resolution policy below), sets control-map mips to `control / 2..32`,
  switches sampler `s14` in `bindCurrentHeightMapAsTarget` from `D3DTEXF_LINEAR` to
  `D3DTEXF_POINT`, and validates the `UpdatePhysicsMap` stride against `profile.physics_face()`.
- The pixel-cache transform runs two passes for a custom profile. The first replaces the 740-byte
  `copyControlMapToHeightMap` slot with the single **neutral 4-tap `float32` RG-decode** body owned
  by `region_engine::shader_ps30` (`copy_control_map_instruction_bytes`; the same owner serves the
  runtime-compiled `CreatePixelShaderCache`/`d3dxCompileShader` detour via
  `copy_control_map_ps30_words`, so both paths ship byte-identical instructions for a side). The
  body is parameterised for the active control side (`4096` at 8 km, `8192` at 16 km):
  `def c0 = control_rt_side, -0.5, 0.5, 1/control_rt_side`, `def c1 = 1.0, 1/255, -1/4096, 0`
  (RG decode), `def c2 = 1/control_rt_side, 0.0, 0.0, 1.0` — `def c2.z = 0.0` is the neutral
  road-corridor weight (`1 + 0 * B`; the retired OpenSCP `1 + 7 * B`/`7.0` weight pulled fill height
  onto the road edge at bridge↔ramp junctions and the retired 4-sample `±1/4096` body both blurred
  the fill and hardcoded a `4096` control side). The neutral bilinear matches Vanilla (the retail
  copy has no road weight). It preserves the retail `CTAB`, rewrites `controlDecalPS` to
  `1 / side_meters` and `side_meters / 2`, rewrites the twelve lot/overlay UV constants, and
  retargets the terrain **and** ground-decal vertex-shader consumers.
  These vertex passes are not `DEF` rewrites: the compiled revisions fold `1 / 2048` into
  program-local constants that page-local and vertical readers also read, so each pass points only
  the single anchored world→UV `mad` at the reserved upload register (`c255.x`/`c255.y` for the
  terrain `TEXCOORD.zw` consumer, `c254.x`/`c254.y` for the ground-decal `TEXCOORD.xy` consumer) and
  leaves the shared `DEF` retail. A `vs_3_0` instruction may read at most one constant register
  (D3D9 rejects a two-register instruction with `D3DERR_INVALIDCALL`; D3DX reports `X5752`), and a
  patched anchor keeps both of its constant operands on the same reserved register. The verified
  counts are exactly one decal, twelve UV sites, 21 `heightMapUV` vertex revisions with 18
  world-position multipliers, and 9 compiled ground-decal vertex programs with 9 anchors. The
  terrain revisions without an anchor (page-local only) and every vertical/page-local reader stay
  retail. The second pass is the r7 far-LOD terrain-program pass described below; the r7 stamp and
  contour programs are outside both spare-uniform families.
- The creation-time universal transform (in the `chunk_renderer` lane below) additionally covers
  the compiled programs the mount pass leaves retail because they carry no mount-time anchor: the
  six compiled grass-billboard `texcoord2.xyzw` programs (`c255.z/.w`), the four
  `GrassMaskBlur9x9_Y_VS` programs, and the ten height-map lookup `mad`s (`c255.x/.y`: nine
  lot/bridge revisions plus `grassSliceVS`). It is idempotent with mounted bytes: an anchor already
  reading `c254`/`c255` is forwarded unchanged.
- The twelve revisions without a legal in-register spare are completed at vertex-shader creation by
  the `CreateVertexShaderCache` seam above: it owns a fresh bytecode buffer, so it can insert a
  `def c<register>` immediately after the version token and comment chain carrying both
  `1 / side_meters` and the `0.5` offset, then point both constant operands of that revision's
  control-map `mad` at the one register. The seam identifies programs by their `vs_3_0` instruction
  stream and is idempotent for the six programs the in-memory lane already retargeted (their
  multiplier reads `1 / side_meters`, so the seam forwards the mounted bytes unchanged). The two
  lanes therefore compose: the resource lane covers the length-preserving six, the seam covers all
  eighteen at creation, and a runtime that loads the retail cache instead of the mounted resource
  still gets the complete retarget. The seam's rewritten buffer is a raw D3D9 token stream (version
  token first, `END` last), so the inserted `def` grows the program without any container length to
  update; the selector re-parses the grown stream, re-checks D3D9 legality (framing, declaration
  ordering and the one-constant-register rule) and publishes it only after that check, forwarding
  the retail pointer with a `REGION_VS30 forwarded-retail reason=…` line otherwise. Neither lane
  rewrites the shared `1 / 2048` `DEF` that the page-local
  `gridUV`/`heightMapUV`/`heightMapUVPS` muls read.

#### Layer-resolution policy

Every render-target side the custom-city path writes is derived by one function,
`CityDimensionProfile::layer_resolutions`, so the compiled lane, the tests and the probe log cannot
drift apart. The profile's private fields stay the declared inputs (`controlRtSide`, `ecoSide`); the
layers that used to keep a fixed retail side are derived from `side_meters`.

**Quality anchor (vanilla).** The maintainer requirement (13.12.2026) is
that the terrain mask around roads and embankments looks as smooth as vanilla in `8 km+` cities.
Vanilla renders a `2048 m` city with `1024 px` control/grass rasters — **`2.0 m/px`** — and a
`2048 px` roadbed (`1.0 m/px`). Every custom family targets that density; the earlier policy
(`control`/`grass` at `4.0 m/px`, `2×` coarser) is what produced the visible upscale in live
`8 km` tests.

| family | rule | retail `2048 m` | `4 km` | `8 km` | `16 km` | `32 km` |
| --- | --- | --- | --- | --- | --- | --- |
| control (`controlMap*` + mips) | `max(declared controlRtSide, side / 2)`, clamp `8192` | `1024` | `2048` | `4096` | `8192` | `8192` (clamped) |
| decal/surface (`combinedEcoMapRT`) | `max(declared ecoSide, side / decal divisor, 512)`, cap `4096` default (`SIMODER_MAX_DECAL_RT_SIDE`, D3D9 clamp `8192`) | `128` (retail) | `2048` | `4096` | `4096` (clamped) | `4096` (clamped) |
| data-view contour (`combinedContourMapRT`) | declared `ecoSide` (`16 m/cell`) | `128` (retail) | `256` | `512` | `1024` | `2048` |
| grass (`grassXYNormalRT`, `grassXYColorRT`) | `side / 2`, clamp `8192` | `1024` (retail) | `2048` | `4096` | `8192` | `8192` (clamped) |
| roadbed (`regionCityRoads`) | `side`, clamp `8192` | `2048` (retail) | `4096` | `8192` | `8192` (clamped) | `8192` (clamped) |

**Decal / ground-detail family .** `combinedEcoMapRT` is the
combined surface family — the ground material map the decal programs (`controlDecalPS`) and the
lot/overlay UV programs sample. It used to keep the declared `ecoSide` (`512 px` at `8 km`,
`16.0 m/px`), four times coarser than the terrain control family (`2.0 m/px`). That is the
maintainer-reported blocky "ground under bridge supports" on the custom `8 km` city: a decal the
width of a bridge support covered only a few texels. The family is now sized by its own rule:
`max(declared ecoSide, side / variant decal divisor, 512)`, clamped to the effective cap and to
the variant cap, so `quality` gives it the **terrain control density** through `8 km` (`4096 px`,
`2.0 m/px`) and the declared `ecoSide` is only a minimum. The cap default is `4096 px`
(`MAX_DECAL_RT_SIDE`); an operator can raise or lower it with `SIMODER_MAX_DECAL_RT_SIDE`
(`decal_rt_cap_from` clamps to `512..=8192`, the D3D9 ceiling), and the effective value is logged
as `decalCap=` in `layer-resolutions`. True per-chunk decal pages are
the CS-3 follow-up. The lot/overlay UV family has no target of its own:
the pixel-cache pass rewrites its world→UV constants to `1 / side_meters`, so its effective
sampling density follows the decal side (`lot-uv=`) and adds no VRAM.

Density after the clamp: control/grass keep `2.0 m/px` through `16 km`; at `32 km` all three
families sit at `4.0 m/px` and the log line names the clamp. The decal family matches control
through `8 km` (`2.0 m/px`), is capped at `4096 px` by default (`4.0 m/px` at `16 km`, `8.0 m/px`
at `32 km`) and names `decal` in the clamp label; raising `SIMODER_MAX_DECAL_RT_SIDE` to `8192`
keeps `2.0 m/px` at `16 km` and `4.0 m/px` at `32 km` within the D3D9 ceiling. The roadbed is `1.0 m/px` through `8 km`, `2.0 m/px` at
`16 km` and `4.0 m/px` at `32 km`. This is a deliberate quality-over-memory change: the maintainer
accepted the VRAM cost and deferred optimization; there is no adaptive downscaling or LOD trick in
this policy.

**Data-view contour split .** `combinedContourMapRT` is not the
decal/ground-detail target. It is the contour map sampled by the four `terrainDataView*` programs;
the r7 rewrite maps `texel = world/16 + mTextureSize/2 - 0.5` and clips at `±mTextureSize*8` using
the runtime `mTextureSize`, which follows this RT's side. Sizing it by the decal policy made the
side (and the runtime `mTextureSize`) four times too large at `8 km` (`4096` instead of `512`), so
the contour content mapped into the wrong texel range and the visible overlay stayed in the
central `2 km`. `LayerResolutions::contour_rt_side` now follows the declared `ecoSide`
(`16 m/cell`) under every variant; the compiled RenderScript table, the UTF-8 `combinedContourMap`
dimension token and `layer-resolutions contour=` use it, while `combinedEcoMapRT` keeps
`eco_rt_side`. The producer graph (`combineEcoMapsForLayers`) and the sticky `0x830800` half-span
cache remain live-probe targets; the offline split and `r7` contract are verified by unit tests,
while full-city visual acceptance needs the live pass after the PO game closes.

**Per-city layer variants (`layerVariant`).** The table above is the
`quality` variant; the **default variant is resolved by city side** (maintainer decision
2026-12-15): `2048 m`/`4096 m` → `quality`, `8192 m`/`16384 m` → `balanced`, `32768 m`/`65536 m`
→ `minimal`. The maximum city side is `65 536 m` (`MAX_CUSTOM_CITY_SIDE_METERS`, aligned with the
chunk renderer's `MAX_WORLD_SIDE_METERS`); the layer-target ceiling stays the D3D9 `8192 px` clamp
and actual feasibility is enforced by the configurable layered-render-target VRAM budget
(`SIMODER_RT_VRAM_BUDGET_MIB`, default `1024 MiB`), which refuses an over-budget profile.
A `region.toon` city may explicitly declare `layerVariant: "quality"`, `"balanced"` or `"minimal"`;
the declaration always wins over the side default (`source=config`). The variant replaces only the
density divisors and the per-dimension cap. Render-target *formats* are unchanged under every
variant: the UTF-8 lane rewrites the `controlMap*`/`combinedContourMap` tokens to `R32F`, while the
mask/decal/grass/road records keep their retail `A8R8G8B8`-class formats, so every current target is
`4 B/px` (see [Formats, packing and mips](#formats-packing-and-mips)). The
declared `controlRtSide`/`ecoSide` stay a minimum under every variant, so a dense declaration is
honoured and a variant can never lower the control family below it.

| variant | control | decal | grass | road | cap |
| --- | --- | --- | --- | --- | --- |
| `quality` (default 2/4 km) | `side / 2` | `side / 2` | `side / 2` | `side` | `8192` |
| `balanced` (default 8/16 km) | `side / 2` | `side / 4` | `side / 2` | `side / 2` | `4096` |
| `minimal` (default 32 km) | `side / 4` | `side / 8` | `side / 4` | `side / 4` | `2048` |

(`control/decal/grass/road` pixels per edge.) Per side:
`4 km` — quality `2048/2048/2048/4096`, balanced `2048/1024/2048/2048`, minimal `1024/512/1024/1024`;
`8 km` — quality `4096/4096/4096/8192`, balanced `4096/2048/4096/4096`, minimal `2048/1024/2048/2048`;
`16 km`/`32 km` — quality `8192/4096/8192/8192`, balanced `4096/4096/4096/4096`, minimal
`2048/2048/2048/2048`. `balanced` halves the roadbed to `2.0 m/px` while keeping the vanilla
`2.0 m/px` control and grass density at `8 km`; that road-density reduction is an accepted
trade-off — road and embankment edges are the one place a visual regression would show. `minimal`
is the weak-GPU fallback (`2048 px` is the D3D9 guaranteed texture floor), so it also omits the
control-depth target and its mip chain and quarters the decal family (`1024 px`, `8.0 m/px` at
`8 km` — still twice the density the fixed `512 px` side had). `combinedContourMapRT` (`contour=`) is
outside the variant density divisors: it stays at the declared `ecoSide` under every variant so the
data-view keeps Vanilla `16 m/cell`.

**Default resolver and override (maintainer decision 2026-12-15).** With
no explicit variant, `default_layer_variant_for_side` (`crates/simoder-formats/src/region_profile/mod.rs`)
maps the city side: `2048 m`/`4096 m` → `quality`, `8192 m`/`16384 m` → `balanced`, `32768 m`/`65536 m` →
`minimal`; any unsupported side fails closed with `InvalidSideMeters`. An omitted declaration keeps
`LayerVariantSource::Default`; the registry materializes the resolved variant on registration
(`resolve_layer_variant`) while preserving `source=default`, so the published profile,
`layer_resolutions()`, the VRAM budget and the RenderScript all see the effective variant. An
explicit `layerVariant` sets `source=config` and is never overridden. Activation logs on
`simoder.region` (`Info`): `layer-variant side=<m> variant=<quality|balanced|minimal>
source=default|config` (after `city-scope`, for a final custom adoption). Under the default
`1024 MiB` budget the defaults are all custom: 4 km quality `186.8`, 8 km balanced `507.3`, 16 km
balanced `558.3`, 32 km minimal `133.3` MiB; an explicit `quality` at 32 km (`2041.2 MiB`) still
exceeds the budget and falls back with `city-scope vram-budget … reason=vram-budget`.

Projected layer memory at `4 B/px` (re-anchored in
ignored investigation evidence §1-§3) has two figures from one record list:
the **model floor** `memory=` (`LayerResolutions::layer_memory_bytes`: control-family targets +
one grass + roadbed + `combinedEcoMapRT` (decal side) + `combinedContourMapRT` (`ecoSide`) +
control mips + depth mips for
`quality`/`balanced`) and the **full 17-record set** `allocated=`
(`LayerResolutions::layer_allocated_bytes`, which adds `controlMapRT2` and the second grass target
`grassXYColorRT` — `+ (control² + grass²) × 4 B`):

| variant | `4 km` model | `8 km` model | `16 km` model | `32 km` model | `4 km` full | `8 km` full | `16 km` full | `32 km` full |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `quality` | `154.8` | `619.3` | `1514.2` | `1514.2` | `186.8` | `747.3` | `2026.2` | `2026.2` |
| `balanced` | `94.8` | `379.3` | `427.3` | `427.3` | `126.8` | `507.3` | `555.3` | `555.3` |
| `minimal` | `18.6` | `74.3` | `86.3` | `86.3` | `26.6` | `106.3` | `118.3` | `118.3` |

(MiB; `quality` 8 km is `619.3` model vs `747.3` full, `+128.0 MiB`; the table uses the
documented helper profiles' `ecoSide` of `256` at `4 km` and `512` at `8/16/32 km`, so
`combinedContourMapRT` contributes `1 MiB` beyond `4 km`. Real profiles derive a larger
`ecoSide` at `16/32 km`; `LayerResolutions` uses the declared `ecoSide`, and the default-variant
`16 km`/`32 km` full budgets are `558.3`/`133.3 MiB`.)

The decal rule raises `combinedEcoMapRT` only; `combinedContourMapRT` stays at `ecoSide`. The `8 km`
deltas against the design budgets are `+63.0 MiB` for `quality` (`556.3`→`619.3`),
`+15.0` for `balanced` (`364.3`→`379.3`) and `+3.0` for `minimal` (`71.3`→`74.3`), i.e.
`(decal² - 512² + ecoSide² - 512²) × 4 B` per variant. `balanced` and `minimal` stay cheaper than
`quality` at every side, and the default `4096 px` decal cap bounds the `16 km`/`32 km` increase
to the same `63.0 MiB` instead of `511.5 MiB` an `8192 px` cap would cost (the operator override is
opt-in). The values are the exact recomputation (`LayerResolutions::layer_memory_bytes` and
`LayerResolutions::layer_allocated_bytes`) and are asserted in `region_profile.rs`; the log line
carries both (`memory=… allocated=…`). The model floor already assumes the design's
`controlMapRT2` shrink and a single grass target; the full set does not. That shrink is blocked on
live binding evidence (allocation measurement / follow-up below), so `allocated=` is the truthful
budget to quote until the proof exists; the two figures differ only by `control² + grass²`.

**Declarations are a minimum, never a downgrade.** A `region.toon` `controlRtSide` may declare a
side *denser* than the policy (honoured), but a coarser declaration is raised to the policy side and
reported as `raised=control` in the single log line. Rejecting a coarser declaration was rejected
because it would break the shipped `4 km`/`8 km` declarations, which derive `controlRtSide = 2048`
from the retail table; raising preserves the quality floor and is explicit. Grass and roadbed never
come from a declaration; `ecoSide` is a **minimum** for the decal family, so a denser declaration is
honoured and is reported as `raised=decal` when the policy side wins.

**Hardware clamp.** `MAX_LAYER_RT_SIDE = 8192` encodes the D3D9 assumption: hardware that runs
SimCity reports at least `8192 px` per texture dimension (`D3DCAPS9::MaxTextureWidth`), while
`16384` is not guaranteed. A derived family above the ceiling is clamped to `8192` and named in
`clamp` (`road` at `16 km`; `control,grass,road` at `32 km`) instead of failing the load. The
resulting `m/px` and the quality loss are in the table above.

**Memory budget.** A target costs `side² × bytes_per_pixel`; the table sums the four base families
at the shipped declaration examples (`ecoSide` `256` at `4 km`, `512` from `8 km`), without the mip
chains (`RT_Mip1..5` + `Depth_Mip1..3`, about a third of the control base; the `memory=`/`allocated=`
figures above include both chains). Today every target either lane arms is `4 B/px`: the UTF-8 lane
rewrites the `controlMap*`/`combinedContourMap` tokens `A8R8G8B8`/`G8R8` to `R32F`, the compiled lane
rewrites dimensions only and leaves the retail `A8R8G8B8`-class mask formats untouched, and no lane
requests `A32B32G32R32F`. The `RGBA8` column is therefore the current-order budget; `RGBA32F`
(`16 B/px`) is a theoretical upper bound only:

| city side | control | eco | grass | roadbed | RGBA8 | RGBA32F |
| --- | --- | --- | --- | --- | --- | --- |
| `4 km` | `2048²` | `2048²` | `2048²` | `4096²` | `112.0 MiB` | `448.0 MiB` |
| `8 km` | `4096²` | `4096²` | `4096²` | `8192²` | `448.0 MiB` | `1792.0 MiB` |
| `16 km` | `8192²` | `4096²` (clamped) | `8192²` | `8192²` (clamped) | `832.0 MiB` | `3328.0 MiB` |
| `32 km` | `8192²` (clamped) | `4096²` (clamped) | `8192²` (clamped) | `8192²` (clamped) | `832.0 MiB` | `3328.0 MiB` |

The `16 km`/`32 km` rows are the same budget because every family is at the `8192` ceiling; the
clamp is what keeps a `32 km` city from asking the 32-bit process for `16384²`/`32768²` targets.
The per-city [`layerVariant`](#layer-resolution-policy) (`quality`/`balanced`/`minimal`, resolved by
city side when undeclared) is the density lever that moves these numbers down; the maintainer
decision is that resolution is increased first, so `quality` keeps the full table.

#### Formats, packing and mips

Formats stay fixed at `4 B/px` under every variant: `R32F`
control/contour targets and `A8R8G8B8`-class masks, and the variant never rewrites a format token.
The alternatives were evaluated and are not taken without new evidence: `R16F`
control was rejected because its 10-bit mantissa gives roughly `1 m` ULP at `1024 m` elevation
(`2 m` at `2048 m`) against the `0.6 m` embankment clearance; every mask is already `4 B/px`, so
moving masks "to RGBA8" saves nothing. Packing the masks into one RGBA8 target (grass/road/AO/
contour channels) and cutting mip levels require shader-logic/CTAB changes and are not a data-lane
change; shrinking or deleting `controlMapRT2`, the control-depth target, the second grass target or
the `Mip1..5`/`Depth_Mip1..3` chains needs the live `SetRenderTarget`/`SetTexture` allocation
measurement (`rt-dump`) before a record can be dropped. `minimal` is the only variant that drops
records: the control-depth target and its three depth mips (`17` → `13` records); the control colour
mip chain is kept for every variant because the retail region stamp still samples control mips (the
r7 far-LOD family reads its own `1024²` L16 strata, so the 5-level chain is mostly legacy — a
candidate, not yet proven). The remaining step is that live allocation/RT-dump measurement;
the budgets above are policy arithmetic at `4 B/px`, not a captured allocation.

**Observability.** When a custom profile arms, the loader logs one bounded line next to the
`region-profile:` decision (and the Lua `activateRegionEnvironment` selection logs the same line),
carrying the full table, both memory estimates and the clamp/raise labels, for example:

```text
layer-resolutions variant=quality side=8192 control=4096 decal=4096 contour=512 lot-uv=4096 grass=4096 road=8192 memory=619.3MiB-layer/448.0MiB-rgba8/1792.0MiB-rgba32f allocated=747.3MiB-layer clamp=none raised=control,decal
```

The leading `variant=` is the per-city declaration (`quality`/`balanced`/`minimal`) in force for the
city-scope adoption, so a remount after a variant change is auditable from `simoder/logs` alone. The
table is recomputed from `(side_meters, variant)` on every adoption; no consumer caches it by city
side alone, and the pixel-cache fingerprint mixes the variant name with the layer sides so a
variant-only change re-mounts the overlay.

`decal=` is `combinedEcoMapRT`'s derived decal / ground-detail side, `contour=` is the data-view
`combinedContourMapRT` side (`ecoSide`, `16 m/cell`) and `lot-uv=` is the
lot/overlay-UV sampling side that follows the decal side (no target, no VRAM). `clamp` names the families a
ceiling reduced (`none`, `control`, `grass`, `road`, `decal`, and combinations in
`control,grass,road,decal` order, e.g. `road,decal` at `16 km`); `raised` names a declaration the
policy raised (`none`, `control`, `decal`, `control,decal`). Consumers read the same
`LayerResolutions` table: the
compiled RenderScript lane (`resource_bridge::surface_targets`), the control-map token/format
rewrite (`region_engine::renderscript`), the physics-map gate, the pixel-cache fingerprint and the
`layer-resolutions` log line. A unit test asserts that changing the policy/declaration changes every
one of those consumers.

**Follow-ups recorded by this decision (not changed in this slice, because the consumer contract
or record is not measured yet):**

- The **combined surface family** (`combinedEcoMapRT`) now carries the decal / ground-detail side (S4b above), while `combinedContourMapRT` is the `ecoSide` data-view contour target; a distinct
  engine-created shadow/decal target with its own RenderScript record is still not represented, so
  it is outside the budget table until that record is identified.
  **True per-chunk decal/lot pages are CS-3**; this change fixes the
  global decal side those pages will later tile.
- The grass-blade half-texel nudge (`1.0 / side_meters`, `renderscript.rs`) was authored when the
  grass auxiliary targets were a fixed `1024²`. It is a world-space UV offset and is left a function
  of `side_meters`; re-deriving it from `grass_rt_side` needs the measured sampling contract.
- Shader programs that bake `textureSize`-dependent constants: the r7 contour programs read the
  runtime `mTextureSize` (`±textureSize * 8` clip) and are already profile-independent, but any
  further compiled program that folds a render-target side into its own `DEF` would need its own
  rewrite — none is parameterized by the policy in this slice.
- Mod-carried raster sizes (a mod that ships its own `grassXY*RT`-sized raster or decal/shadow
  content) still declare their retail dimensions; the lane only rewrites the retail RenderScript
  record and the pixel cache, never a mod-authored raster.
- `controlMapRT2` is still sized by the policy: shrinking/deleting it is blocked on the live
  `SetRenderTarget`/`SetTexture` binding evidence (design S5), as is moving the control family to
  packed masks. The variant tables above therefore omit that saving rather than deleting a record
  without proof.

#### Data-raster resolution policy (authored package)

The authored **data** rasters of a custom region are not render targets and had no size owner: the
height field was `f0Side` and the water/pollution/deposit rasters were whatever the package
happened to carry. `CityDimensionProfile::raster_resolutions` is now the single owner of that
contract, next to `layer_resolutions`:

| family | role | pixel | bytes/px | rule |
| --- | --- | --- | --- | --- |
| terrain height | `terrain.height` | `u16` | `2` | `side / 8`, clamped `8192` |
| terrain water | `terrain.water` | `u16` | `2` | `side / 8`, clamped `8192` |
| terrain pollution | `terrain.pollution` | `u16` | `2` | `side / 8`, clamped `8192` |
| ore deposit | `deposits.ore` | `u8` | `1` | `side / 8`, clamped `8192` |
| oil deposit | `deposits.oil` | `u8` | `1` | `side / 8`, clamped `8192` |

The density is `8 m/px` (`AUTHORED_RASTER_METERS_PER_PIXEL`), anchored on the retail F0
original-height tile: `256 × 256` `L16` samples over a `2048 m` city. At retail `2048 m` the policy
therefore reproduces the retail `256²` height raster exactly, so the vanilla mount is byte-identical
and needs no special case; only an authored region package is validated against it. The derived
side is a power of two by construction and clamped to `MAX_LAYER_RT_SIDE`; the clamp reports itself
instead of resizing authored data.

| city side | side px | per `u16` family | per `u8` family | five-family total |
| --- | --- | --- | --- | --- |
| `4096 m` | `512` | `0.5 MiB` | `0.25 MiB` | `2.0 MiB` |
| `8192 m` | `1024` | `2.0 MiB` | `1.0 MiB` | `8.0 MiB` |
| `16384 m` | `2048` | `8.0 MiB` | `4.0 MiB` | `32.0 MiB` |
| `32768 m` | `4096` | `32.0 MiB` | `16.0 MiB` | `128.0 MiB` |

That budget is well below the render-target set ([layer-resolution policy](#layer-resolution-policy)),
so the data rasters are not the memory constraint; the table exists so a declaration can be refused
instead of trusting a package's self-declared size.

**Where it is enforced.** A `region.toon` city may declare an optional `rasters` map from role to
side in pixels (`{"terrain.height": 1024, "deposits.oil": 1024}`). `simoder-mods` validates every
entry against `DeclaredCity::raster_resolutions`; a mismatch, or a role the policy does not define,
fails the declaration with a typed error naming the role, the declared size, the expected size, the
city side, the density and `RASTER_POLICY_VERSION` — the loader never resizes authored data. The
loader logs the expected table once per applied city (`raster-resolutions side=… policy=1 height=…
water=… pollution=… ore=… oil=… memory=…MiB clamp=…`), and the registry publishes the same table for
an active custom profile through `active_raster_resolutions`.

**Schema 4 .** Schema 4 owns the declaration shape; the value it must
carry is exactly this table. It can call `CityDimensionProfile::raster_resolutions` and
`RasterResolutions::validate_role` unchanged, so the schema migration adds keys and does not fork
the policy. Since R6c, a Schema 4 city `[rasters]` no longer accepts `terrain.height` (rejected with
`retired-city-height`): city F0 is derived from the region `terrain.png` at the policy `side / 8`
side, and the policy entry keeps owning that derived side and the remaining role sizes. The normative format reference is [region mods format](../formats/region-mods.md)
(layout, rule ids, role dictionary, raster ladder, allocation, synthesis and derived cache); the
authoring workflow is the [region authoring guide](../guides/region-authoring.md); the schema-4
mount path is described under [Loader behaviour and mount preparation](../formats/region-mods.md#loader-behaviour-and-mount-preparation).

**Follow-up.** The authoring side is external: water/pollution/deposits
are written by `Simoder-OpenSCP` `sc-properties::region_authoring`
(`Simoder-OpenSCP/crates/sc-properties/src/region_authoring/retail.rs`: `water_bounds` at the water-depth TGI,
`generated.water_depth`, and the deposit peaks). That repository must be changed to emit these
rasters at the policy sizes and to declare them here; this slice deliberately does not change it.
`terrain.pollution` ownership is still unproven (no authored pollution raster exists in
`Simoder-OpenSCP` today), so its policy entry is the contract the OpenSCP change has to satisfy.

#### Activation contract (what a Schema 3 mod must declare)

No retail resource is read from the installation and no compiled resource is synthesized, so the
lane is inert until a Schema 3 `simoder.raw-resources` mod mounts the twelve compiled payloads. The
exact declaration is:

- A mod directory under `<game_root>/mods/<mod-id>/` discovered by `simoder-mods`
  (`ModManager::new` receives `<game_root>/mods`; `config::DEFAULT_MODS_DIR`). `mod.toml` declares
  `schemaVersion = 3`, `contract = "simoder.raw-resources"`, a non-empty
  `requiredCapabilities = ["resource.replace"]` (the `replace` operation requires
  `resource.replace`), the `[metadata]` block (`id`, `name`, `version`; optional `author`,
  `description`), and one `[[resources]]` entry per compiled identity with
  `id = "0469A3F7:<group>:<16-hex instance>"`, `operation = "replace"`, lowercase `sha256`, `size`,
  and a `payload` path under `assets/` (`manifest::raw::parse`, whose path rules are enforced by
  `assets::resolve_safe_relative_path`).
- The payload file is the **RefPack-decompressed retail payload** — exactly what
  `dbpf::Package::read` returns for the retail record, which is what the in-memory mount declares
  and what `verify_surface_source_digest` hashes. `size` is the decompressed byte length and
  `sha256` the digest of those decompressed bytes, not of the on-disk compressed record.
- The twelve accepted identities are `SURFACE_RESOURCE_ENTRIES`: group `0x40212005` (compiled
  runtime RenderScript), `0x40212015` (compiled authored RenderScript), and `0x40212004` (compiled
  D3D9 pixel cache), each with quality instances `0..=3`.
- The mod must not ship transformed bytes. The substitution is profile-dependent
  (`1 / side_meters`, `side_meters / 2`, the render-target sides) and is produced at mount by
  `build_in_memory_dbpf_bytes_for_profile_with_report`; a pre-patched payload fails the digest pin,
  and an already-r7 pixel cache is rejected by `terrain_lod_program_revision` before the pin, so an
  OpenSCP-built package must declare the retail payload and let this lane own the transform.
- Substitution only happens while a non-vanilla `CityDimensionProfile` is active
  (`global_region_registry().active_profile()`, i.e. a custom-dimension region/city). A vanilla
  `2048 m` mount copies every declared payload verbatim and the lane reports itself inert.

Every failure is fail-closed: an unpinned digest, a payload whose retail layout does not match the
verified anchors, or an already-r7 pixel cache makes the builder return an error and
`sync_in_memory_raw_resources` refuses the mount (`In-memory raw-resources sync deferred/failed:
...`) without disturbing the previously mounted overlay.

The carrier depends on one loader behaviour staying as it is: `ModManager` rejects a raw payload
whose digest is in its `known_vanilla_digests` set, but no production caller configures that set
(`with_known_vanilla_digests` has no runtime caller; `ModManager::new` starts empty), so the
digest-pinned retail payloads are accepted. Wiring a vanilla digest set into the runtime would
reject every retail carrier and has to be reconciled with this contract before it ships.

The duplicate `simoder.surfaces` mount log line (formerly the `surface-lane-probe` build) was
removed with the probe features. The always-on bounded ring below, rendered by
`SurfaceLaneReport::render` and exposed through the read-only `surface-lane` observation (the
diagnostic mod's `get_surface_lane` tool), carries the same verdicts.

#### Always-on bounded observation ring (slice 1)

`sync_in_memory_raw_resources` records every mount attempt that reaches the in-memory builder in a
process-lifetime ring (`resource_bridge::surface_observation`, capacity `8`, oldest evicted,
monotonic sequence), including attempts whose builder rejected a payload and failed closed; an
unchanged fingerprint that skips mounting records no new event. The ring is always compiled in the
default/release feature set and is the only surface-lane record. It stores structured,
pointer-free facts: active profile (`sideMeters`, `layerVariant`, `controlRtSide`, `ecoSide`),
declared resource count, compiled/substituted/copied/rejected counts, per-resource
`group`/`instance`/`kind`/`outcome` with `mountedLen` for substitutions and the 160-character
bounded rejection reason (including the ellipsis), and the RenderScript rewrite counters. In a
mixed-size session, `profile.controlRtSide` is the active city profile's declared/derived side,
while the builder substitutes using the session-published side (largest declared custom city side);
`renderScript.controlRtSide` records the effective side when the text lane ran, and
shader-library-only mounts (`renderScript:null`) expose only the declared profile side. The read-only native
`surface-lane` observation returns `available`, `schemaVersion`, `capacity`, `count`,
`nextSequence`, `latest` and `events` (oldest to newest); diagnostics tools filter by sequence and
present it; live devices/tools read the ring without scraping logs.

#### Surface payload authoring

The twelve retail `0x0469A3F7` payloads are retail content: no payload is checked in and no
generator is part of the Simoder release. Authoring tooling outside the runtime prepares a
Schema 3 `simoder.raw-resources` mod whose `assets/surface/*.bin` files carry the declared
payloads and pinned digests; the runtime's digest-pinned substitution and validation are the
only path that consumes them. Enable the mod when the game is closed and observe the
`surface-lane: ... substituted=12 ...` line from the always-compiled observation ring or the
diagnostic mod's `get_surface_lane` observation tool.

The lane keeps `resource_bridge` as the single owner of resource substitution: it produces bytes
for the existing in-memory DBPF mount and adds no second registry or bridge. Retail `2048 m` mounts
remain byte-identical to the declared payloads. Offline proof lives in
`crates/simoder-d3d9/tests/surface_targets.rs`; a live launch with a substituted compiled family in
a custom city has not been performed yet (no game launch in this lane's evidence).

#### r7 far-LOD terrain programs (`0x40212004`)

Retail far-LOD terrain comes from the `controlMapRT_Mip1..5` `A8R8G8B8` mip chain. A coarse mip
texel's `RG` height is forced to the minimum of its four children as soon as any child carries a
building/road flattening mask, so half-slopes and terrace edges collapse `20–50 m` into craters
once the terrain SVT switches to a coarse tile; narrow ridges erode the same way at distance. The
merged OpenSCP commit `63c4f989` (upstream pull request 27, merge `844461a6`, native-8k contract
`2026-12-11-r7`) fixes the program half of this in the compiled pixel cache
(`Simoder-OpenSCP/crates/sc-map/src/native_8k/dataview.rs`, mirrored by
`probes/runtime/native_map_runtime/contour_shader.h`). Simoder's lane is the single owner of that
transformation: `resource_bridge::surface_terrain_lod` rewrites, for each of the four quality
instances, the single `regionStampHeightFromControlPS` program to a 17-tap, 4-axis ridge-preserving
footprint filter over the exact `1024² L16` strata height target (keeping the retail 1-pixel `min`
skirt that matches neighbouring `TileCache` edges), and the four contour data-view programs to
`texel = world / 16 + textureSize / 2 − 0.5` with a `±c222.z` active-city clip (`±side / 2`). Each
rewritten program keeps its slot length and its retail `CTAB` bindings; only
the five programs' debugging comments and bodies change. The emitted bodies are pinned by FNV-1a64
fingerprints: the retail stamp stream is `0xCD70_9736_38F5_F396`, the emitted r7 stamp body is
`0x482F_72EC_163B_F2D6`.

The contour UV projection follows `ContourUvMode`:

- `ContourUvMode::RegionUvScaled` — used when the mount pass retargeted the terrain `REGION_UV`
  `vs_3_0` family (`SpareUniformOutcome::Patched`, the normal custom-city mount). The vertex shader
  already emits `v0.zw = world / side + 0.5` over `[-side/2, +side/2]`. The retail UV instruction
  `mad r0.xy, v0.zw, c10.xy, c0.yy` (`c0.yy = -0.5`) on that UV evaluates to
  `(world / side + 0.5) * (side / 16) - 0.5 = world / 16 + mTextureSize / 2 - 0.5`, exact 1:1
  `16 m/cell` Vanilla density across the full city, so it is preserved verbatim and only
  `R7_CONTOUR_CLIP` (`add r0.xy, -c222.zzzz, v1`, i.e. `±side / 2` from the active-city PS bank)
  lifts the retail `±1024` clip. Deriving the clip from `c222.z` instead of `c10.xy * 8` keeps it
  strictly at the active city half-extent even when the mounted contour target was sized by another
  profile.
- `ContourUvMode::RetailVertexUv` — fallback when `REGION_UV` was skipped
  (`SpareUniformOutcome::Skipped`, the deferred-upload mount race). The vertex stage still emits
  retail `world / 2048 + 0.5`, so `R7_CONTOUR_UV` re-projects it from the runtime `c10.xy` size and
  `R7_CONTOUR_CLIP` reads the same active-city `±c222.z` clip.

Applying `R7_CONTOUR_UV` while `REGION_UV` is mounted double-scales to `world / 64 + 255.5` and
samples only the central 128 × 128 texels stretched 4× across the 8 km city (invisible on a flat
SuperFlat map, broken for every non-uniform overlay: pollution, land value, water, shaped deposits).
The gateway (`surface_targets::substitute_surface_resource_with_control_side`) derives the mode from
the mount pass outcome, and `terrain_lod_program_revision` recognizes **both** rewritten contour
modes as `TerrainLodProgramRevision::R7` (including the r7 stamp fingerprint and all four contour
programs), so either already-patched payload is rejected before a second transform.

The transform is profile-independent (the contour mapping reads the runtime `mTextureSize`
constant), so the lane emits the same r7 programs for every custom city side; only the decision to
substitute is gated on a custom profile. A resource that already carries the r7 programs is
detected by its emitted stamp and contour programs and rejected with a distinct diagnostic before
the digest gate, so an OpenSCP r7 package must declare the retail payloads and the two owners never
transform the same payload. The transform is verified on all four retail quality instances of the
local install: it rewrites only the five programs (`17 601` changed bytes for quality 0, `18 265`
for qualities 1–3) and every emitted contour body matches a pinned fingerprint. Offline tests cover
both `ContourUvMode::RegionUvScaled` (retail UV instruction preserved, clip at `-c222.z`)
and `ContourUvMode::RetailVertexUv` (fallback re-projection), plus cross-mode idempotency and
fail-closed malformed streams in `crates/simoder-d3d9/tests/surface_terrain_lod.rs`.

What remains for this class of fix:

- **`F0` pyramid (region `0x03E421F0`)**: the second half of the r7 fix is authored map data, not
  a compiled retail resource or an EXE patch, so no runtime seam is required. The map-build owner
  (`Simoder-OpenSCP` `sc-properties/src/region_write.rs`: `downsample2_ridge_preserving`,
  `authored_heightmap_entries`, plus the retail-style 1-pixel `min` skirt on levels L0–L3) must
  emit it; Simoder must not re-implement it as a second owner. The data path is already in place:
  a Schema 3 mod declares the authored `0x03E421F0` tiles as raw resources and the in-memory mount
  passes them through byte-identically (this lane does not transform that type), so an `8 km`
  package only has to carry the ridge-preserving pyramid.
- **`heightMapMinMax` water LUT (`00B1B104:6BEC5DFF:6E741C4C` property `0xC7394CF1`)**: the sibling
  rebuild (`a58938d0`) is likewise map-build data; the 341 min/max pairs must be recomputed from
  the authored F0 and Simoder has no validator for it yet.
- **`.text` anchors `0x7F441B` / `0x7F728A`** stay verified-but-unpatched on purpose. They are
  `push` sites of constant-buffer slot ids (slot `663` for `CombineEcomapsForActiveLayer`, slot
  `658` for `TerrainSlot658`), not city-size constants, and the r7 contour programs fix the
  data-view mapping from the program side. The r7 commit changes no `.text`, so these anchors need
  no seam while the slot payload keeps being produced by the patched scalars above; a future
  profile that changes the slot payload must revisit them.
- **Paired height/normal RTT seams (`H6`/`H7`) and live verification**: the F0
  `PointSampleOriginalHeight` call-site redirect (`OriginalHeightSamplerCall` +
  `BuildMapBlockingF0Reader`) and the paired `cTerrainHeightMap::Init` height/normal RTT seams
  (`TerrainHeightRtSide` at RVA `0x0080_8946` / `TerrainNormalRtSide` at RVA `0x0080_899E`) are
  implemented and live-verified on `8 km` *East Shore*. The height/normal RTT side follows
  `profile.height_rt_side()` — the Vanilla `8 m/px` density (`1024²` at `8 km`), the same density as
  the `f0_side` F0 raster and the measured Vanilla `256²` over `2048 m` — while the r7
  `regionStampHeightFromControlPS` stays `f0_side`-sized (`1024²` at `8 km`). An earlier experiment
  at `4 m/px` (`2048²` at `8 km`) was reverted: its `8 km` live A/B for the bridge→ramp fill mound
  (ignored investigation evidence) left the mound unchanged — the fill
  (`roadMaskBridgeSetup`, `RG = deck − 0.1`, `B = 1`, copy `deck − 0.6`) is the cause, not the
  height-mesh sampling — and the project target is the Vanilla resolution, not a denser one. The
  near terrain detail, normals and the steep fill-slope material were sharper at `4 m/px` and no
  far-LOD seams appeared; a denser height map remains a quality option, not the default.
  The retail `2 km` replay stays `256²`.
- **Control-map RT density seam (`ControlMapRtSide`) and live verification**: the retail Vanilla
  control map is `1024 px` across `2048 m` = **2 m/px** (the OpenSCP retail `WIDTHS` table —
  `controlMapRT = 1024` — and the anchor; the earlier round-7 "256 px"
  reading came from the mod's own Vanilla-only seam, not the retail), so the default
  `renderer.controlMapMetersPerPixel` is `2`. The `ControlMapRtSide` seam sizes the engine
  control-family targets (terrain AO `applyTerrainAOToWorld` s0 and the terrain shaders sample
  `controlMapRT`) to `max(2048 m, largest declared custom side) / controlMapMetersPerPixel` —
  `1024 px` on a Vanilla-only session and `4096 px` at `8 km` — overriding the
  render-target-manager `w`/`h` for `controlMapRT`, `controlMapRT2`, `controlMap4Cpu` and
  `controlMapDepth` before the reuse check. The RenderScript graph records are written by
  `patch_surface_renderscript` from `layer_resolutions().control_rt_side`
  (`max(declared controlRtSide, side / CONTROL_LAYER_DENSITY_DIVISOR)` = `side / 2` = `4096` at
  `8 km`), so seam, policy and graph records agree on the retail `2 m/px` density (the installed
  `controlRtSide 2048` is a floor below the derived side); `4`/`8 m/px` are the coarsening
  overrides (`2048`/`1024 px` at `8 km`). The `8 km` control family is `4096²` (RGBA8 64 MiB per
  target; the layer model is `619.3 MiB` and the full 17-record allocation `747.3 MiB` for
  quality). A Vanilla-only session keeps the
  retail `1024²`; the Vanilla test city (region 30, *Riverbend*) loads with `city-scope
  custom=false` and renders without a crash.
  **Boot ordering:** the declared side is pre-published from the Schema 4
  `city.toml` extents at the start of the declaration pass, and the first `CreateDevice` completion
  waits (bounded, fail-closed) for that resolution before the first render-target-manager loop can
  create the family. An `8 km` city at `2 m/px` therefore registers `controlMapRT`/`controlMapRT2`/
  `controlMap4Cpu`/`controlMapDepth` at `4096²` instead of the Vanilla `1024²` default; `2 km` stays
  `1024²` and `4 km` is `2048²`. The present path logs the bounded
  `control-map-rt-created side=<created> expected=<expected>` line once per distinct pair; a
  timeout logs `control-map-rt: expected side not published before D3D device creation; keeping
  side=…px (fail closed)`. Tests: `pre_published_expected_side_matches_the_2_4_8_km_table`,
  `pre_publish_precedes_profile_registration_and_keeps_the_declared_side`,
  `device_gate_waits_for_the_pre_publish_and_times_out_fail_closed`,
  `created_vs_expected_diagnostic_is_bounded_once_per_pair`,
  `declared_city_side_table_covers_2_4_8_km_and_rejects_unsafe_values`,
  `pre_scan_reads_only_schema4_city_manifests`, and
  `control_map_rt_side_stub_overrides_only_the_tagged_records`.

#### R6 Swarm wind bounds expansion (`EA5118B0:40804300..40804302:622B9CD7`)

The retail Swarm wind-arrow collections carry fixed `±1024 m` bounds for the retail `2048 m` city.
`resource_bridge::swarm_wind` expands the three stock TGIs
(`EA5118B0:40804300:00000000622B9CD7`, `40804301`, `40804302`) at runtime for a custom city wider
than `2048 m`:

- `expand_swarm_wind_bounds(raw, half_extent)` reuses `sc_properties::swarm::SwarmCollection::parse`
  and rewrites, length-preservingly, the three `DistributeComponent` records (`type_code = 13`,
  `version = 5`) `source_size = 1024.0f` big-endian at `+18` bytes into each record, and the six
  `Swarm::cMapResource` records (`type_code = 0`, `version = 0`, `payload_size = count × 135`)
  bounds `[-1024, -1024, +1024, +1024]` big-endian at `+21` bytes into each `135`-byte record. It
  fails closed on non-finite/`<= 1024.0` half extents, unsupported versions, mismatched
  distribute/map counts, and any record whose retail values drifted, then re-validates the output
  with `SwarmCollection::parse`.
- `build_swarm_wind_raw_resources(game_root, side_meters)` returns empty for `side_meters <= 2048`
  (Vanilla/2 km/menu/region view stay untouched), caches the three stock collections read-only from
  `SimCityData/SimCity_App.package` once per process in a `OnceLock` (decompressing with
  `dbpf::refpack_decompress` when the entry is compressed), expands them to
  `half = side_meters / 2`, and returns canonical `ActiveRawResource` entries (`Replace`, SHA-256 of
  the expanded bytes).
- `win32_ui_sync::sync_raw_resources_on_game_thread` injects the three expanded resources when the
  city-scoped profile has `side_meters > 2048` and the game root is known, skipping any canonical
  TGI an active mod already overrides and logging one `SWARM_WIND` info/warn line only when the side
  changes or expansion fails. Retail/vanilla mounts receive none of them.

**REA-verified R6 disproofs (must NOT be patched).** The residual `±1024` sites that temptation
would target are not horizontal city-extent constants:

- `0x008173F2` / `0x00817525` — `cGraphicsCityBoxBoundary` vertical Z-min `-1024` (height axis).
- `0x00833D89` / `0x00833D9E` — `cRadialVisualization` vertical Z-bounds `±1024` (height axis).
- `0x0081A11A` — `cSimpleAnims` `s4.11` fixed-point vertex packing `2048.0f` (packing scale).

None of these three sites is patched by the region engine; the wind-arrow bounds fix is the
data-only Swarm resource expansion above. Offline proof lives in
`crates/simoder-d3d9/tests/swarm_wind.rs`.

### GPU/shader hardening (BSOD-audit follow-up)

- **Injected `ps_3_0` validation.** Before `CreatePixelShaderCache` can substitute the neutral
  4-tap RG-decode `copyControlMapToHeightMap` body (single owner
  `region_engine::shader_ps30`; parameterised for the active control side `4096`/`8192` and shared
  with the pixel-cache lane), `validate_ps30_program` checks full token framing, the `ps_3_0`
  version token, the SM3 opcode allowlist (`dcl`/`def`/`mov`/`add`/`mad`/`mul`/`rcp`/`dp3`/`lrp`/
  `frc`/`texld`/`end`), exact operand counts, two `dcl`s first, `def`-before-executable ordering,
  required `def`/`texld`, and a 128-instruction bound; the container then passes
  `vftable::inspect_shader_blob` (`validated_ps30_bytes`). The validated per-side pointer is cached
  only after both checks pass. Any failure logs `REGION_SHADER reject reason=… fallback=vanilla`
  (WARN, source `simoder.region`) and the detour returns the game's original bytecode. Corrupted
  blobs are rejected in unit tests (`corrupted_blobs_are_rejected`). The system `Direct3DShaderValidatorCreate9` (ordinal 24,
  forwarded by the proxy) returns an `IDirect3DShaderValidator9` whose `Begin`/`Validate`/`End`
  need the game's `IDirect3DDevice9` and compiler context; the CPU-side cache detour has no device
  pointer, so the device wrapper (`IDirect3DDevice9::CreatePixelShader`, slot 106) is the anchor for
  a future live-device validation pass.
- **Per-patch kill-switch.** `SIMODER_DISABLE_SHADER_PATCH=1|true|yes|on` (case-insensitive, read
  once) makes only the `CreatePixelShaderCache` substitution return the original bytecode; the rest
  of the region engine stays enabled. See `shader_patch_enabled_from`/`shader_patch_enabled` and
  `shader_patch_kill_switch_semantics`.
- **Layered render-target VRAM budget.** `region_engine::vram_budget` uses
  `LayerResolutions::layer_allocated_bytes()` (full 17-record RGBA8 set) and a default
  explicit limit of **1024 MiB**, overridable with `SIMODER_RT_VRAM_BUDGET_MIB` (`32..=4096`):

  | city side | derived `controlRt` | control-map family | full layered allocation | decision |
  | --- | --- | --- | --- | --- |
| `4 km` | `2048 px` | `64 MiB` | `186.8 MiB` | custom |
| `8 km` | `4096 px` | `256 MiB` | `747.3 MiB` | custom |
| `32 km` | `8192 px` (cap 8192) | `1024 MiB` | `2041.2 MiB` | **vanilla fallback + WARN** |

  A profile over budget is not activated: `adopt_city_environment_at` clears the active
  environment, logs WARN `city-scope vram-budget fallback=vanilla side=… controlRt=…
  layerAllocatedBytes=… controlMapBytes=… limitBytes=…` (source `simoder.region`) and proceeds on the
  vanilla path (the declaration stays registered for a later city or a raised budget). Tests cover
  the 4/8/32 km table, the default over/under decision, inclusive boundary, operator parse, and the
  32 km fallback (`a_32_km_profile_falls_back_to_vanilla_over_budget`).
- **Overlay in-memory cap.** `resource_bridge::assembly::MAX_OVERLAY_BYTES` is **64 MiB**: the
  deduplicated declared payload total and the mounted payload total are both checked before the
  DBPF overlay is built/registered; an oversized set is refused with an
  `in-memory overlay payloads … exceeding the … byte cap` diagnostic instead of allocating an
  unbounded buffer (`overlay_over_64_mib_is_refused_before_build`). The 64 MiB per-package state
  ceiling (`MAX_PACKED_STATE_BYTES`) is unchanged.

### Verification provenance

The retail executable is **packed on disk**: its `.text` has an entropy of `8.0` and none of the
declared instruction prefixes appear in the file bytes, which is why `config.rs` pins a separate
raw on-disk `.text` digest `SUPPORTED_GAME_DISK_TEXT_SHA256` (used by `pe.rs::assess()` for
`BuildAssessment::text_sha256`/`verified_retail_text` and reported by `host-status`; not a hook
gate) and the distinct loaded/relocated `SUPPORTED_GAME_TEXT_SHA256` compatibility pin (kept equal
to `simoder_scripting::RETAIL_SIMCITY_TEXT_SHA256` by a test; runtime snapshots use the scripting
constant), while `snapshot_loaded_module` reads live memory. Only
`BuildAssessment::verified_retail_file` gates hook installation in `win32_loader.rs`. Instruction-level
verification therefore uses the exported live code image produced in the qualification
(`simoder_export_game_code` artifact
`dc6b7f2ff7325ad131f8206cc235024ad88351a899c0913cc2fe16654c6493a1`, live `.text` at RVA
`0x1000`, size `0x8EC200`) disassembled with MSVC `dumpbin /disasm`.

That pass confirmed 24 of the then-26 declared prefixes byte-for-byte and corrected two that were wrong:
`ZoningGridPolyQuery` (`0x0046_0C10`) and `ZoningGridAddOrUpdateParcel` (`0x0046_1650`) open with
`push ebp; mov ebp, esp; and esp, -16`, not `sub esp, imm8`. Because `resolve_retail` fails closed
on any mismatch, the previous prefixes made the whole bootstrap installation abort.

Seam 30 (`TerrainRenderScriptInit`, RVA `0x0080_27C0`) was verified from the same live image: the
initializer prologue `8B 44 24 04 56 8B F1 89 46 0C`, the following `call 0x5CD0`
registration-singleton getter, the single `ret 4` epilogue at `0x0080_29EC`, and the retail
per-node switch window at `0x0080_29C4`..`0x0080_29EA` that resolves `scmain` (`0xD722_55F8`) and
toggles `terrainAvailable` (`0x897C_9ED1`). Its fixture record is `regionrenderscriptinit`.

The write-back seams added later were verified against the decrypted live image
ignored investigation evidence (SHA-256
`f48672523a467f63eb0057163a6baced00a03347cda544ff010fe5cd1923c365`, file offset = `va - 0x400000`,
image base `0x400000`): `StampPageUnit` `0x00C0A64E` (the unpatched retail page-unit multiply),
`StampAlignX` `0x00C0A7DF` and `StampAlignY` `0x00C0A814` are unpatched retail instructions in that
image; `StampHalf` `0x00C0A68A` is the stock window recorded against the live unpatched process in
ignored investigation evidence (the checked-in image carries the previous engine's `imm32` redirect);
`StampWidth` `0x00C0A6D9` is the reconstructed retail `divss xmm0, [esp+50h]` because the checked-in
image carries the previous engine's `E9` detour at that site. The two control-map ortho readers
`ControlExtentX` `0x0028_24E3` and `ControlExtentY` `0x0028_2501` are likewise reconstructed from the
retail `fld [0x00D23738]` encoding: the checked-in image carries the previous engine's identical
operand redirect at both sites (`d9 05 3c 54 11 6e`), which is the evidence that this redirect shape
is the established mechanism. The three environment cells `0x00D23738` = `00 00 00 45` (`2048.0f`),
`0x00D037FC` = `00 00 80 44` (`1024.0f`) and `0x00D229EC` = `00 00 80 c4` (`-1024.0f`) are the
unpatched live data words, recorded as untouched. All are pinned in
[`tests/fixtures/simcity-10.3.6.0-probe-slices.txt`](../../crates/simoder-d3d9/tests/fixtures/simcity-10.3.6.0-probe-slices.txt).

### Verified but not patched (7 of 51 seams)

These seams are resolved and prefix-checked only. They leave the corresponding retail behaviour
untouched and must not be reported as installed.

| Seam | Why no patch is written |
| --- | --- |
| `TerrainSlot658` | the verified prefix is `push 292h` — a shader constant-buffer **slot id**, not a dimension, so it is city-size independent; the payload written into that slot is not traced here |
| `UpdatePhysicsMap` | both `idiv` operands (`physicsFace / ecoSide` at `0x00BE_C1D5` and `controlMap4Cpu.width / physicsFace` at `0x00BE_C1F2`) are derived from runtime fields the other seams already feed (see [the physics/blocking map](#the-physicsblocking-map)); there is no city constant at the site to substitute |
| `TerrainGfxFillFromProps` | `terrainScale` / `flatScale` property `0xB8F6B4CF` (settled through the scale-setter detours) |
| `ZoningGameInitCall` | `cZoningGame::Init` → `cZoningGrid::Init` call site (verification anchor) |
| `CombineEcomapsForActiveLayer` | slot `663` / textures `0..4` combination |
| `TerrainMaxScaleSetter` | the vertical height-span cell `[0x0103E884]` is the authored `2048.0f` contract shared by the F0 sampler, the physics raster and the Bullet `AddTerrain` z extent, not a city width; see the `TerrainMaxScaleSetter` paragraph under [Installed native surface](#installed-native-surface-simcityexe-10360) |
| `StampPageUnit` | the `mulss xmm2, ds:[00D23738h]` builds the destination SVT page rect from the mip/tile indices and the fixed `2048 m` page lattice (`idx * pageSize - [esi+0x252E8]`); it is layout arithmetic, not a city dimension, and substituting `side_meters` squeezed the city surface 4:1 into the page (the "double road" ghost, ignored investigation evidence). The source-side extents are patched instead (`StampHalf`, `StampWidth`, `StampAlignX`/`StampAlignY`) |

Slot `658` was previously listed as a candidate site to "swap". It is a **verification anchor rather
than a missing patch**: its retail operand is not a dimension constant, and the payload it receives
is produced by the scalar sites this stage already patches. This is a statement about the
*operand*; the constant-buffer payload written into slot `658` is not traced by this crate, so a
future profile that changes it must revisit the seam. The `EcoGameBounds` store, previously the
other "computed store with no immediate operand" anchor, is now patched (see
[`PlayArea` and the derived play cell](#playarea-and-the-derived-play-cell)).

## `cZoningGrid` external chunk storage and consumer dispatch

Tracked as stage 2 of the collision-interaction work; the dispatch is **active**.

`ZONING_GRID_INNER_DISPATCH` is `true`: every consumer detour consults
`global_zoning_grid_manager()` and runs the Rust body when an external buffer exists for the
instance, forwarding to the verified trampoline otherwise.

Provisioned: `cZoningGrid::Init` / `Shutdown` are detoured, so `ZoningGridManager` allocates an
external `(side_meters / 256 - 1)²` chunk buffer (`15×15` … `127×127 = 16 129` slots of 36 bytes)
for a custom profile and deterministically releases it, with world-space coordinates saturated into
the grid bounds (write cells `0..=grid_side - 1`, query cells `0..=grid_side`) by the same mapping
the retail bodies use, and AABB query rectangles computed by `ExternalZoningGrid::query_rect_indices`
instead of indexing outside the grid.

Dispatched: the five inner consumers are detours in the bootstrap batch (`PATCHED_SEAMS`, 44
patches). With no external buffer — every vanilla `2048 m` city — they forward the exact `thiscall`
to the retail trampolines, so the stock inline `7 × 7` chunk array at `[cZoningGrid + 0x00]` keeps
its fast path. The array base is `0x00`, not `0x14`: `49 × 36 = 1764 = 0x6E4` and the constructor
stores the walk terminator at `[esi + 0x6E4]` (`0x0086_0911`), while `+0x14` is the `begin` field
*inside* each 36-byte slot. The data model lives in `region_engine::zoning_grid`
(`ZoningChunkSlot`, `ZoningSlotRecord`, `ChunkSlotStore`, `RasterMasks`).

Recovered for `10.3.6.0` after this section was written:

- Out-of-range coordinates are folded by a **saturating clamp**, not by masking, modulo or
  rejection: `cell = clamp(trunc((c - origin) / step), 0, 6)` for writes (`0x0086_1794`,
  `cmp eax, 6`) and `0..7` for queries (`0x0086_05EF`, `cmp eax, 7`). Negative coordinates land in
  cell `0`; the external grid generalises the high bound to the profile's chunk count
  (`0..=grid_side - 1` for writes, `0..=grid_side` for queries).
- The point-query mask is built from the **sub-cell** offset inside the point's chunk, not from the
  chunk column: `sub = clamp(trunc((c - cell * step) * 1/32), 0, 8)` (`0x0086_067F`,
  `cmp eax, 8`) and `mask = 1 << (8 * sub_x + sub_y)` (`0x0086_06DE`..`0x0086_06F5`, the
  `lea ecx,[esi*8]` at `0x0086_06EA`). The sub-cell X is the high shift dimension, so a chunk
  column `>= 8` cannot zero the mask; only the clamped `sub_x = 8` beyond the last sub-cell shifts
  past bit 63 and makes `__allshl` return zero.
- The point walk is the clipped `2 × 2` `cell - 1 ..= cell` neighbourhood on both axes
  (`0x0086_070B`..`0x0086_07F5`), never `cell + 1`; cells `>= 7` (generalised: `>= grid_side`) are
  skipped because the inline array has seven buckets per axis, so the last spatial unit is covered
  only by the odd quadrant of the last chunk. `PolyQuery` / `ParcelQuery` rasterise the polygon into
  the same spatial cells and walk the same `cell - 1 ..= cell` window per covered cell
  (`0x0086_14A0`..`0x0086_159B`).
- Chunk index is `idx = 7 * cellZ + cellX` (`0x0086_17D9`), one bucket per cell of a `7 × 7` grid.
- Slot layout: `+0x10` element count, `+0x14`/`+0x18`/`+0x1C` begin/end/capacity of an element
  vector; `+0x00`..`+0x0F` hold other head words.
- Element is `0x28` bytes: `+0x00` object id (`-1` = free, `0x0086_0551`), `+0x04` flag, and
  `+0x08 + 8*q` four 64-bit quadrant masks. Occupancy is `1 = taken` (inferred from the query test).
- Insertion (`0x0086_1650`) never ORs bits: it fills all 32 mask bytes with `0xFF` through a
  `memset32` (`0x008F_1C70`, `push 8` dwords, `edi = -1`) and then clips them with `and`, so a
  parcel's shape is produced by subtraction from "fully occupied".

Still not recovered: which retail table name belongs to which of the two insert/query pairs (see the
recovered tables below), and which quadrant slot a given `(cellX & 1, cellZ & 1)` pair maps to.

Consumers that dispatch to the external buffer:

- `ZoningGridRemoveParcel` (`0x0086_0530`)
- `ZoningGridPointQuery` (`0x0086_05A0`)
- `ZoningGridPolyQuery` (`0x0086_0C10`)
- `ZoningGridAddOrUpdateParcel` (`0x0086_1650`)
- `ZoningGridParcelQuery` (`0x0086_20F0`)

### Runtime validation (4 km, 8 km, 32 km)

Measured live on retail `10.3.6.0` with the then-current 22-patch build (the release path now installs 44) (`ZONING_GRID_INNER_DISPATCH = true`,
per-instance environment gate active) and temporary `cZoningGrid` call counters (removed with the
probe features; a diagnostic mod can profile the same catalogued hooks through `SdHostHooksV1`):

| City side | `gridSide` | chunks | external bytes | consumers observed | save + reload |
| --- | --- | --- | --- | --- | --- |
| `4 096 m` | `15` | `225` | `8 100` | `RemoveParcel`, `AddOrUpdateParcel`, `ParcelQuery`, `PointQuery` (100 % dispatched) | grid re-initialised, `64` parcels restored |
| `8 192 m` | `31` | `961` | `34 596` | same four (100 % dispatched) | grid re-initialised, `63` parcels restored |
| `32 768 m` | `127` | `16 129` | `580 644` | same four (100 % dispatched) | grid re-initialised, `248` parcels restored |

- Every observed consumer call on all three sizes dispatched into the Rust `ExternalZoningGrid`
  (`calls/dispatched` identical), and the touched chunk indices stayed inside the external index
  space (`11..221`, `23..953`, `95..16097`), so the vanilla `7 × 7` array was not the target.
- Insertion and removal were proved through the city-reload parcel restore, not through a zoning
  tool: `AddOrUpdateParcel` and `ParcelQuery` restored the saved parcels and `RemoveParcel` freed
  their previous copies, all 100 % dispatched, after `cZoningGrid::Init` had provisioned the grid
  again.
- The vanilla `2 048 m` path stays untouched: a retail city loads with no external grid
  initialisation and its single `AddOrUpdateParcel` call forwards to the retail body
  (`update=1/0`).
- `PolyQuery` is validated live through its own detour entry on the then-`26`-patch build: a
  mouse-driven multi-cell selection produced `poly=1895/1895` (all calls dispatched) while the
  counter previously stayed `0`.
- RCI zoning, bulldoze and multi-chunk parcel placement are validated live on the `8 192 m` city:
  real mouse input produced `inserts=557` (`update=557/557`), `removals=356` (`remove=356/356`) and
  a touched-chunk span of `23..953` across the `961`-chunk grid, all `100 %` dispatched.
- The oversized/unplaced parcel path is instrumented (`unplaced_calls`, `unplaced_now`,
  `unplaced_max_span`); the exercised cities never created such a parcel, so the counters report
  `unplaced_calls=0 unplaced_now=0 unplaced_max_span=none` rather than a reproduced case.
- Remaining user-visible defects of the custom city are tracked outside this dispatch:
  the zone-overlay highlight offset and the control-map ghost /
  invisible blocking geometry.

Recovery notes behind the implementation (kept for the next revision of the raster refinement):

1. Slot free-list ABI: each 36-byte slot holds **two** guest vectors plus a shared count —
   `begin`/`end`/`capacity` at `+0x00`/`+0x04`/`+0x08`, the count at `+0x10`, and the element
   vector at `+0x14`/`+0x18`/`+0x1C` — not the intrusive `mSlots`/`mFreeSlots` lists this document
   previously assumed. `0x0086_0840` initialises every slot through `clear` (`0x0062_3440`:
   `end = begin`, `count = 0`) and then empties the element vector, and `+0x0C`/`+0x20` are never
   written by either path. `ZoningChunkSlot` mirrors those offsets field by field; the Rust store
   does not interpret the first vector or the two unwritten words.
2. The six insert/query raster tables (`insertUp0/Up1/Down0/Down1`, `queryUp/Down`) are **recovered**
   for retail `10.3.6.0`: they are four distinct 9-entry tables of 8-byte entries in `.rdata`,
   referenced from six sites in the two insert/query bodies.

   | VA | Entries | Referenced at |
   | --- | --- | --- |
   | `0x00D2BBC0` | `i = 0..8`: `(1 << i) - 1` | `0x0086_1242` (query) |
   | `0x00D2BB70` | `i = 0..8`: `0xFF << i`, the complement of the row above | `0x0086_1341` (query) |
   | `0x00D2BDA0` | `i = 0..16`: `min((1 << i) - 1, 0xFF)` | `0x0086_1A50`, `0x0086_1B46` (insert) |
   | `0x00D2BD18` | `i = 0..8`: `0`; `i = 9..16`: `(1 << (i - 8)) - 1` | `0x0086_1A73`, `0x0086_1B69` (insert) |

   The two paths run at **different resolutions**, which is why the tables are not the same size: the
   query clamps its sub-cell coordinate to `0..8` (`cmp eax, 8`) and indexes nine entries, while
   insertion clamps to `0..16` (`cmp eax, 0x10`) and indexes seventeen — half-sub-cell steps.

   Each entry is read as two dword halves (`[ecx*8 + VA]` and `[ecx*8 + VA + 4]`) and the loop ORs the
   shifted halves into two 64-bit accumulators (`0x0086_11F2`…`0x0086_1267` on the query side,
   `0x0086_19F0`…`0x0086_1AA4` on the insert side) before AND-ing them into a record mask
   (`0x0086_1AAE`…`0x0086_1AC6`). A pair is therefore a span: one table supplies the lower bound, its
   companion the upper one, and their intersection is the rasterised footprint.

   The insert pair is not a "clear mask": `0xD2BD18` is zero only for `i = 0..8` and grows afterwards. Its
   role is the second half of the half-sub-cell resolution, not an outright quadrant clear.

   All table content is now read, not inferred. Which retail name (`insertUp0/Up1/Down0/Down1`,
   `queryUp/Down`) belongs to which of the two pairs is still unconfirmed.
3. The quadrant/mask routing identity (`quadrant = (cellX % 2) | 2 * (cellY % 2)`,
   `bit = 1 << subY << (8 * subX)`) and its `mMaxParcelSize * 0.125` stride, which breaks if the
   chunk span changes while the query constants stay fixed.
4. The `mUnplacedParcels` oversized-parcel branch and its owner-destructor lifetime
   (`cZoningGame` dtor releases `mUnplacedParcels` slots outside `cZoningGrid`).
5. `ParcelQuery`'s hit-limit branch, which also touches `mChunks`/`mUnplacedParcels` directly.

### Parcel element ids and the query output

`PointQuery`, `PolyQuery` and `ParcelQuery` emit **retail lot-parcel element ids**, never chunk or cell
indices. Retail `AddOrUpdateParcel` copies `[cLotParcel + 0x10]` into the chunk element's id word
(`0x0086_1843`..`0x0086_1854`), `PointQuery` copies that word into the caller's buffer
(`0x0086_07AF`..`0x0086_07B5`), and the hover resolver (`0x006E_3AA0`) indexes
`[cZoningGame + 0x54]` by `id * 0x4C`. The create path (`0x006F_0920`) assigns the id as the
parcel-table element index (`[table + slot * 0x4C + 0x10] = slot`), validated against the parallel id
vector at `[cZoningGame + 0x44]`; a save reload re-creates the table and re-registers every parcel
through `AddOrUpdateParcel`, so each restore captures the new live id.

The external store captures the id at insert (`StoredParcel::element_id`) for every dispatched path
that receives the `cLotParcel*`: `AddOrUpdateParcel` (`0x0086_1650`), the `ParcelQuery` restore branch
(`call 0x461650` at `0x0046_211C`) and `RemoveParcel` (which clears it). `PointQuery`/`PolyQuery` have
no parcel pointer — they only receive the grid and query geometry — so they can only emit the value
captured earlier; that is why the capture must happen at insert.

### Raster semantics

A retail insert fills the eight link words with `-1` (`memset32` at `0x008F_1C70`) and clips them by
subtraction from "fully occupied". The raster is a **conservative pre-filter** — it cannot select the
parcel under the cursor by itself — and the retail callers apply a precise geometry test. The Rust
store keeps the `-1` initialization (the insert-table span arithmetic is still unrecovered), but it
also captures each parcel's world-space AABB at insert and uses it as an exact point pre-filter in
`ExternalZoningGrid::point_query`. Without that filter the point query is a pure chunk superset, and
the hover resolver's nearest-visible choice (`0x007E_2C90` over `0x006E_3AA0`) could highlight a
different parcel of the same `2 × 2` window instead of the parcel under the cursor.

The query walk visits chunks **X outer, Z inner** (`0x0086_0720`..`0x0086_07F5`), matching the retail
order exactly; the emitted id order therefore follows the retail walk and its slot order.

### Still open

- Per-record raster mask refinement (the insert-table span arithmetic).
- The meaning of the first guest vector and of the two unused chunk words.
- Runtime validation of the mouse-driven scenarios remains open because the host desktop was
  locked: RCI zoning and bulldoze through the normal tools (only the insert/remove paths behind
  them were proved, through the city-reload parcel restore), a parcel crossing a chunk boundary,
  and an oversized/unplaced parcel. The temporary oversized/unplaced counters and their ten verified retail anchors were removed with
  the probe features; a diagnostic mod can add equivalent profiling through the catalogued
  `cZoningGrid` hooks (or request a generic observation). The remaining gap is creating a live
  oversized parcel (a zoning-tool commit).
- `PolyQuery` at its own detour entry: the counter stayed `0` on all three sizes while the internal
  poly query ran as the nested step of each dispatched `ParcelQuery`. The detour installation is
  covered by the byte-level tests, but a live multi-cell selection has not been exercised.

## Verification

`crates/simoder-d3d9/tests/region_engine.rs` covers profile validation, registry ownership and
capacity, `replace_owner_profiles` pruning/atomicity, RAII chunk allocation, seam fail-closed
resolution, RenderScript/`ps_3_0` validation, and byte-exact stub emission (including the
`CreatePixelShaderCache` register preservation, the `CreateVertexShaderCache` gate and
`(bytecode, declared_length)` forwarding with its 22-byte loader-ABI window, and the
`EcoGameBounds` profile-derived
`PlayArea` box, its exact reviewed stub byte image with per-branch stack balance, its
custom-active guard, its scalar recomputation on activation/clearing, and its byte-identical
retail vanilla replay). The release batch stays 44 patches and no retired probe anchor is a seam.
The same file covers the render/stamp gate (open for an active
custom profile's shared declared-region alias with a fresh `128`-side state, retail fallback with
no active custom profile or an unprovisioned environment, unchanged state-read rejection of the
shared alias, and decoded `StampHalf`/`StampWidth`/`StampAlign` scalar geometry), the two forest
invalidation seam prefixes against the live-image fixture, and the `/lib` `forest_rt` unit tests
pin the context-switch and density-1 → density-0 slot-recycle dirty-marking model.
`crates/simoder-d3d9/tests/region_paths_veto.rs` covers seam 30: the
`pathsTopDown` initializer prefix against the live-image fixture, the fail-closed refusal on a
one-byte prologue drift, the emitted stub's `__thiscall`/`ret 4` argument replay, the
custom-vs-vanilla and program-vs-pass veto selection, and the counted-batch guards.
`crates/simoder-d3d9/tests/surface_targets.rs` covers the compiled
`0x0469A3F7` surface lane: the twelve-identity table and its pinned retail digests, rejection of an
unpinned payload, byte-exact RenderScript dimension/sampler rewriting for `4 km`, `8 km`, and
`32 km`, `UpdatePhysicsMap` stride divisibility, and the byte-exact pixel-cache slot, decal, twelve
UV substitutions and 15 of the 18 terrain vertex-shader control-map multipliers, together with
their fail-closed count checks. The
`crates/simoder-d3d9/src/resource_bridge/surface_shader_cache/tests.rs` unit tests additionally pin
the shared page-local `DEF` staying retail, the no-spare/no-control revisions staying untouched, and
the malformed/reapplied-payload failures.
`crates/simoder-d3d9/tests/surface_terrain_lod.rs` covers the r7 far-LOD program pass: the pinned
retail/r7 fingerprints, byte-exact emitted stamp and contour bodies for all four quality-instance
framings under both `ContourUvMode::RegionUvScaled` (retail UV instruction preserved, clip `±c222.z`)
and `ContourUvMode::RetailVertexUv` (`R7_CONTOUR_UV` fallback), the explicit "nothing outside the
five rewritten programs changes" byte diff, the distinct already-r7 rejection in both modes
(direct and through the gateway, with no double transform), and the fail-closed paths for a
missing/unknown stamp, wrong contour count, reserved contour registers, and malformed UV streams.
`crates/simoder-d3d9/tests/swarm_wind.rs` covers the R6 Swarm wind-arrow bounds expansion:
synthetic `1024 → 4096` distribute/map bounds, `SwarmCollection` round-trip, canonical stock
package builder output, and the fail-closed half-extent/version/count/value cases.
The env-gated
`crates/simoder-d3d9/tests/surface_terrain_lod_retail.rs` proves the same on the four real retail
pixel caches (one stamp plus four contour programs per instance, pinned emitted-body fingerprints,
empty byte diff outside the five programs). Its `resource_bridge`
unit tests keep the vanilla mount byte-identical and the mount fingerprint sensitive to every
substituted dimension. `crates/simoder-d3d9/src/region_engine/save_environments`
unit tests cover the observation-first scope order, the city-scoped and region-wide scans, and the
rule that only one unanimous environment is adopted. The `region_slots` and
`region_slot_assignment` unit tests cover both reserved ranges (`0..=14` and `1026..=1041`), a free
preference being honoured, a retail region-list and a retail city-box preference being remapped with
their reasons, two identical preferences diverging, a legacy stored retail slot being migrated once
(and then reported `Existing`), allocation starting at `15`, the `to_text`/`parse_text` round trip,
and the same request set in two orders producing the same map; `region_apply` tests cover applying a
declaration twice and releasing only a newly reserved slot on failure. `crates/simoder-mods/src/region_document.rs`
unit tests cover the `region.toon` schema, an absent document, an optional `preferredSlot`, an unknown
field, and a declaration rejected by validation (reserved environment, retail package).
`crates/simoder-d3d9/tests/region_declarations.rs` covers the startup pass with real mod directories:
a declaration applied and the sidecar written, a second startup reusing the slot without rewriting the
map, two mods with the same preference diverging and both applying, a retail region-list preference
remapped and persisted with its log line, a legacy `superflat,9` sidecar migrated and persisted with
its `Warning`, two size mods sharing a city environment rejected with the actionable diagnostic
(owning mod and region, decimal and hex environment, both resolutions), a malformed document reported
without blocking another mod, a corrupt sidecar applying nothing and being left intact, an
unrepresentable region id skipped, and a mod without a document logging `Debug` and writing nothing.
`crates/simoder-d3d9/src/base_bridge/bindings.rs` unit tests cover
the reload-draft owner/generation rejection, staging isolation, and per-owner cap;
`tests/ui_bridge_and_base_mods.rs` covers the publish/rollback transaction.

## City-scoped custom transforms

Custom transforms are **city-scoped; vanilla cities always take the retail path**. A region profile
can be armed before the loader knows which city it is entering
(`activateRegionEnvironment` at mod startup, or the declared template while the player is still in
the region view). That armed state is **not** evidence that the next city belongs to the profile:
`RegionEnvironmentRegistry::active_profile` is the profile level only.

The city scope is published **before the engine creates any city-specific shader, render target or
mounted resource**, so the city's first frame already sees the right profile. The earliest
reliable point is the native game-operation dispatch that resolves the configured target city:
`publish_load_dispatch_city_scope` in `crates/simoder-d3d9/src/win32_ui_sync.rs` runs on the owning
game thread inside the `load-city` job, immediately before `loadGame` is evaluated. It
resolves the environment from the same two sources as the observation decision — the target city's
saved state (`save_environments` scan) first, the declared region template second — and publishes
it through `RegionEnvironmentRegistry::set_city_scope` via
`region_engine::adopt_load_dispatch_decision`. The periodic UI observation
(`adopt_observed_city_environment`) remains the fallback and the confirmation: it re-adopts
idempotently when the same city is confirmed, suppresses its retail clear when the dispatch already
published that target, and re-mounts (logging `city-scope remount … reason=late-fallback`) only
when the identity arrives after creation. A decision that cannot be made clears the scope and logs
`city-scope pending reason=…`, so the load stays retail and never leaks custom constants. The
third publisher is the `cEcoGame::InitGame` instance gate's state-header adopter, the only
publication a **UI-click** load gets before the state read: it accepts a provisioned state
environment (the profile's city environment or its declared region alias) and publishes the
**owning profile's** city environment as the scope, never the accepted alias, so the scope and the
instance gate name the same profile. The
process-wide custom
transformations consult `active_city_scope_profile` (and `is_city_scope_custom`), which opens only
when the active profile's environment (or its provisioned region alias) equals that city scope:

- the `CreateVertexShaderCache`, `CreatePixelShaderCache` and `D3dxCompileShader*` seams
  (`region_engine/hooks.rs`, `region_engine/d3dx_compile_runtime.rs`): retail bytecode is forwarded
  unless the city in scope is the profile's city;
- the in-memory data lane (`resource_bridge::sync_in_memory_raw_resources`,
  `assembly.rs` / `surface_targets.rs` / `surface_shader_cache.rs` / `surface_terrain_lod.rs`): the
  overlay is built with the city-scoped profile and re-mounted whenever the city-scope profile
  changes, so a vanilla city reads the retail RenderScript/RenderTarget bytes and a city switch
  re-applies the new city's dimensions;
- the zoning-grid provisioning and the other `cEcoGame`/terrain site detours.

The published `cEcoGame::InitGame` environment (`is_city_custom_active`) remains the second level
for every per-draw/per-frame site: it fails closed until the instance publishes, and it distinguishes
the region map view from the loaded city. The load-time scope is the earlier signal the
resource/shader seams need; it is cleared to `None` when the city identity disappears, so the
previous city's dimensions can never carry into a menu or a different city. Each change logs one
`city-scope custom=<bool> env=0x<environment> side=<meters|vanilla> source=<load-dispatch|city-observation|template-declaration|instance-gate> reason=<...>`
line, and a post-creation fallback re-mount logs
`city-scope remount custom=<bool> source=… reason=<…>`.

### Declared `2 km` custom city (`T8`)

The Schema 4 `2 km` city class derives the same dimensions as the retail `2048 m` profile
(`eco 128`, `f0 256`, `physics 256`, `control 1024`, `heightRT 256`), so a dimension-only custom
test treated its environment as vanilla: the load-dispatch scope logged
`custom=false … reason=environment-adopted`, the instance-gate adopter cleared the selection
(`reason=instance-gate-cleared`), the target instance rejected with
`region-gate kind=instance decision=retail reason=profile-inactive env=0x… profile=0x00000000`,
and the load ended in `SC_CITY_LOAD_FAILED_ERROR 102` (the authored 2 km state needs the
profile-derived bounds/grid over its state metadata, which only the open gate writes).

The fix marks declared region cities as custom independently of their dimensions:

- `apply_region` registers each declared city with `register_declared_city_profile`
  (`RegisteredProfile::declared_custom`); `RegisteredProfile::is_custom` is
  `declared_custom || !is_vanilla()` and drives `refresh_active` (`custom_active`),
  `adopt_state_environment_with_layout`, `state_environment_is_custom`, the instance-gate adopter
  (`accepted`/alias layout) and `region_bootstrap`'s alias overlay.
- A declared `2 km` city therefore adopts its profile and publishes its own scope with the gate
  open: `city-scope custom=true env=0x<env> side=2048` (`reason=environment-adopted` at
  load-dispatch, `reason=instance-gate-adoption` at the target's `InitGame`), while the
  profile-equal scalars (`play_area ±1024`, `eco_pair 128×128`, `f0_shift 8`, `heightRT 256`)
  reproduce retail values over the authored state.
- The multi-city region's cross-city env sequence is the engine's own region loop: the region
  state instance is initialized first, then every *other* city instance, then the target city
  last. Each `InitGame` publishes its own state-header env and the adopter follows it; that churn
  is benign and the final adoption is the target city's own profile. No per-city ordering change
  was needed.
- Dimension-dependent rendering/resource lanes stay on the retail contract for the `2 km` class:
  `layer_resolutions()` returns the retail table (its `is_vanilla()` rule), the in-memory resource
  mount copies declared payloads verbatim (`build_in_memory_dbpf_bytes_for_profile_with_report`
  drops a dimension-vanilla profile), the shadow-frustum override and the `pathsTopDown` veto are
  skipped at `side <= 2048`.

Tests: `declared_2km_custom_city_in_a_multi_city_region_adopts_its_profile`
(`crates/simoder-d3d9/tests/region_engine.rs`) covers the declared `8/4/2 km` region loop, the
target `2 km` profile/scope/scalars and the retail-vanilla fast path;
`declaration_adapter_translates_authored_raster_class_to_policy_sides_for_4km_and_2km_cities`
(`crates/simoder-mods/tests/schema4_loader_bridge.rs`) pins the authored `[rasters]` class → policy
side translation (`1024 → 512` at 4 km, `1024 → 256` at 2 km).

## Unified 100% Chunk-Based D3D9 Renderer (`chunk_renderer` + `device_proxy`)

To eliminate 4× ground/bridge decal magnification on custom cities, remove central `2 km × 2 km`
world-clip traps, and allow deterministic zero-restart switching across any city size
(`2 km` Vanilla through `32 km` custom) and `RegionView`, `simoder-d3d9` now ships a production
D3D9 COM device-hook proxy (`crates/simoder-d3d9/src/device_proxy/`) driving a unified
`256 m × 256 m` chunk renderer (`crates/simoder-d3d9/src/chunk_renderer/`).

### Production D3D9 Device Proxy (`device_proxy`)

- **Single COM vtable owner (`src/d3d9_frame.c` + `src/device_proxy/`):** compiles on every Windows
  build. The automation-host callbacks (frame capture) are always present; the raw
  render-target/texture/draw capture shims also compile in every build and stay runtime-armed
  through `SdDiagnosticSeamsV1` (there is no probe Cargo feature). All 21 referenced
  `IDirect3DDevice9Vtbl` offsets (plus the single
  `IDirect3DStateBlock9Vtbl::Apply` offset) are compile-time `offsetof`-pinned.
- **Lock-free hot path:** 18 managed slots (`CreateDevice`, `Reset`, `Present`, `CreateTexture`,
  `SetRenderTarget`, `Clear`, `SetViewport`, `SetTexture`, `DrawPrimitive`,
  `DrawIndexedPrimitive`, `CreateVertexShader`, `SetVertexShader`,
  `SetVertexShaderConstantF`, `SetPixelShaderConstantF`, `CreatePixelShader`,
  `CreateStateBlock`, `EndStateBlock`, `ApplyStateBlock`) publish verified system-`d3d9.dll`
  originals into an `[AtomicUsize; 18]` table; forwarding never acquires a mutex and internal proxy
  calls are guarded by a thread-local re-entrancy depth counter (`simoder_in_proxy_call`).
- **Capture prefix-copy BEX fix:** `copy_vertex_shader_prefix`/`copy_pixel_shader_prefix` (generic
  runtime-armed capture shim) allocate
  a bounded temporary buffer (capped at 64 KiB) whenever `GetFunction` reports a shader larger than
  the 256-byte prefix buffer, eliminating the stack buffer overrun (`BEX`). `SLOT_SET_TEXTURE` is
  also registered in the shared dispatch table.
- **`region_uv` migration:** `region_uv::native` prefers `device_proxy::native::active_device()`,
  uploads via `upload_vs_constants`, and defers `Reset` re-upload to `ChunkRendererRuntime` when
  the proxy owns slot 16 (no duplicate `Reset` slot patching).

### Shadow-matrix value capture and VS `shadowFrustumInfo` identity override (`device_proxy` + `region_engine`)

The active 8 km sun-shadow path is the global shadow apply, whose only city-scale input is the
CPU-uploaded `worldToLight` 4×4 and the `shadowFrustumInfo` banks — no program carries a city-scale
literal (ignored investigation evidence §2). The live capture pinned the owner: the VS
`shadowFrustumInfo` bank is retail `(1,1,1,1)` and 8 km `(-0.7154, -0.2837, -0.6379, 0.0)`, while the
PS `worldToLight` 3×3 and the PS `shadowFrustumInfo` bank are identical between the two. The capture
is value-only (changes no uploaded value, resizes no shadow target), and the follow-up is a **VS
value override** that restores the retail identity for a custom city so the shadow frustum stays
camera-bound and the shadow renders full-scale exactly like Vanilla
(ignored investigation evidence §H sanctions the `worldToLight`/frustum rebuild, not a
re-sized shadow RT).

- **Gate.** `region_engine::activation` arms the capture and override only while a custom city scope
  is active (`shadow_capture::set_active` publishes one `int32_t` flag to `d3d9_frame.c`); the vanilla
  / menu / region-view `Set*ShaderConstantF` path stays zero-allocation (one extra integer check, no
  copy, no log).
- **Banks (CTAB-derived predicate).** `shadow_capture::shadow_bank` captures PS `start=3 count=4`
  (`worldToLight` c3..c6, pinned by `SHADOW-AO-VOLUME.md` §2/§6), PS `start=3 count=1`
  (`shadowFrustumInfo`, CTAB of PS `0x51AA2C`) and VS `start=0 count=1` (`shadowFrustumInfo`, CTAB of
  VS `0x4805DA`). The copy is bounded to 16 floats (64 bytes); a larger bank is refused with one
  `shadow-matrix refused` line.
- **Override (bound-VS gate).** A custom city whose **bound** vertex shader is the `shadowFrustumInfo`
  VS forwards the retail `(1,1,1,1)` identity instead of the engine's city-scaled frustum value. The
  bound VS is matched at `CreateVertexShader` by an FNV-1a64 **set**
  (`shadow_capture::SHADOW_FRUSTUM_VS_FNV1A64_SET`; the four compiled quality instances
  `0x004805DA`/`0x0047D8E6`/`0x0047F54A`/`0x0047F5CC` are byte-identical, 760 bytes, one set member)
  **OR** a structural `contains_comment("shadowFrustumInfo")` fallback that walks the SM 3.0 token
  stream's comment tokens, admitting a runtime-recompiled shadow VS whose full-token hash drifted
  (different DBUG/CTAB comment bytes) but which still embeds the name, and tracked through the new
  `SetVertexShader` slot. The match is the single Rust site
  (`shadow_capture::is_shadow_frustum_vs`, self-verified by an embedded-retail-bytes unit test plus a
  synthetic comment-token fallback test); `d3d9_frame.c` receives the boolean through the
  vertex-shader-create callback and only records the handle. The raw `(start=0, count=1)` upload
  alone is not a safe gate because 1086 non-shadow
  `vs_3_0` programs also bind `c0` with `count==1`. An already-identity upload is never rewritten.
  One process-lifetime `shadow-vs record=matched|missed count=N` line proves whether the shadow
  handle was recorded at runtime.
- **Override (state-block `Apply` re-assert).** The engine restores the bound shader by replaying a
  recorded D3D9 state block, which drives `SetVertexShader`/`SetVertexShaderConstantF` state directly
  in the driver and never calls the device vtable slot, so the upload-time override above can never
  observe the shadow VS as bound. `proxy_create_state_block`/`proxy_end_state_block` hook the two
  state-block factories and `proxy_apply_state_block` hooks `IDirect3DStateBlock9::Apply`
  (state-block vtable slot 5); after forwarding the replay byte-for-byte, it re-queries
  `GetVertexShader` and, when the bound shader is a recorded shadow VS handle, uploads `(1,1,1,1)` to
  `c0` through the saved original `SetVertexShaderConstantF` and reports one `shadow-override` line.
  This is the reliable path; the upload-time override stays as a secondary. Vanilla / menu /
  region-view never reach it because the gate flag is `custom`-only. Every successful replay also
  invokes the Rust `on_state_block_applied` observer callback (callback table now 20 pointers,
  pinned on both sides), which re-arms `ChunkRendererRuntime`'s `constants_dirty` flag so the next
  draw/present re-uploads `c250..=c255` and `c218..=c222` after the state block restored stale
  recorded constants.
- **Log.** `d3d9_frame.c` copies a matched bank into a bounded stack buffer and forwards it through a
  new C→Rust callback (`on_shadow_const`); `shadow_capture` logs the first value per city-load epoch
  and folds later repeats into one summary:
  `shadow-matrix kind=ps start=3 count=4 data=0x…,…,0x…` and
  `shadow-matrix summary worldToLight=N shadowFrustumInfo-ps=N shadowFrustumInfo-vs=N`. When the
  override fires it emits one `shadow-override kind=vs start=0 count=1 data=0x3F800000,…,0x3F800000
  reason=retail-identity` line, folded into the summary as `shadowOverride=N`. The live grep after
  loading 8 km and Vanilla is `shadow-matrix`.

### Unified `256 m` Chunk Model & Zero-Restart Switching (`chunk_renderer`)

- **Lattice & LOD model (`chunk_renderer/{grid,atlas,session}.rs`):** `256 m × 256 m` chunks (1:1
  with `cZoningGrid`, exact `1/8` subdivision of a `2048 m` `cTerrainSVT` page, `32 × 32` F0 height
  samples). Every city (`2048 m` Vanilla = `8×8` chunks, `8192 m` = `32×32`, `32 768 m` =
  `128×128`) and `RegionView` (`8192 m` = `32×32`) shares one `ChunkRendererSession` with
  per-layer `PageTableImage` buffers (`Control`, `DecalGround`, `Grass`, `Road`), dual-ring
  Near (`1.0 m/px`) / Mid (`2.0 m/px`) $O(1)$ VRAM accounting, Render-Distance Fog curves, and
  `PhysicsSurfaceContract` keeping `controlMap4Cpu` decoupled for `UpdatePhysicsMap` (`0x00BEC1B0`).
- **Live today on the D3D9 render thread (`chunk_renderer/runtime.rs`):**
  - Atomic space switching: `activation.rs` drives `ChunkRendererRuntime::switch_world_space` on
    every city adoption (Vanilla and custom alike) and on `clear_city_scope` (`RegionView`),
    marking `constants_dirty` so the D3D9 render thread uploads VS (`c250..=c255`) and PS
    (`c218..=c222`) constant banks atomically before the next draw (zero off-thread COM calls,
    zero mutexes on steady-state draws, zero shader recompilation or restart).
  - City-view restoration and state-block re-assert: the EAWebKit phase classifier
    (`region`/`region.view` → `RegionView`, `ingame.hud`/`ingame.options`/`city` → `CityView`)
    restores `ChunkWorldSpace::City` and re-defers the matching spare-uniform scope on the
    game-thread UI sync tick; `IDirect3DStateBlock9::Apply` re-arms the bank flush through
    `on_state_block_applied`.
  - Creation-time universal `vs_3_0` / `ps_3_0` retargeting (`CreateVertexShader` /
    `CreatePixelShader`) and reserved constant-bank protection (`Set*ShaderConstantF` clamping).
  - Render-thread GPU `PageTable` texture allocation/upload with clean `SetTexture(NULL)` +
    `Release` teardown before `IDirect3DDevice9::Reset`. `Present` work is gated by atomics
    (`chunk_renderer/present_gate.rs`): a steady-state `Present` with a clean page table and
    current GPU resources skips the runtime state mutex entirely, which is taken only for dirty
    page-table upload, GPU reallocation, device creation/reset or a failed upload retry.
- **Staged next (requires pinned producer draw identities captured through the diagnostic mod's
`render_capture` tool over the runtime-armed capture seam; live capture validation is pending):**
  - Live camera coordinate feed into `ChunkRendererSession::update_camera`, per-chunk producer pass
    redirection (using `DirtyChunkJob::ortho_remap()`) into Near/Mid GPU atlases, `s7`/`s8`/`s9`
    consumer sampler emission in `ps_3_0`, and `512×512` coarse fallback population.

### Universal `vs_3_0` / `ps_3_0` Creation-Time Transform (`shader_bytecode/ps30.rs`)

- Verified offline across all 4 retail `0x40212004` quality instances (`q0..q3`):
  - **2 376 `ps_3_0` programs:** `s7` (`NearRingAtlas`), `s8` (`CoarseFallback`), `s9` (`PageTable`)
    have `0` retail uses (`s15` is used 64–72 times and is not touched); highest used PS constant is
    `c35`, leaving `c218..=c222` 100% free (`c223` stays untouched for r7 contour).
  - **68 retail PS retargeted** (`52` world-UV `1/2048` + `0.5` `mad` sites = `13 × 4`, plus `20`
    horizontal `±1024` world-clip sites = `4` `controlDecalPS` + `16` boot-time `CreatePixelShader`
    `terrainDataView*` contour programs retargeted to `-c222.z` → `c222.x/.y/.z`, intentionally
    skipping the 8 vertical-Z `roadMaskBridge`/`Tunnel` shaders), plus runtime `regionDecal*` `1/1024`
    projection multiplies → `c218.x`; vertical height decode (`* 2048 - 1024`) is explicitly guarded.
  - **6 781 `vs_3_0` programs:** **176 retargeted** (`72` terrain control-map → `c255.x/.y`, `36`
    ground-decal → `c254.x/.y`, `24` compiled `.xyzw` grass-billboard → `c255.z/.w`, `16`
    grass-mask-blur `mad`+`mul` pairs → `c255.x/.y`, `28` height-map lookup `mad`s → `c255.x/.y`;
    deliberately leaving page-local `terrainHeightMapUV` shaders untouched) plus runtime grass
    billboards → `c255.z/.w`, with `0` SM 3.0 legality errors.
  - Any runtime pixel shader occupying all 16 samplers (`s0..s15`) automatically falls back to
    `ShaderAddressingMode::ToroidalWindow` (`c220`).

### Player Configuration (`renderer:` in `config.toon`)

- `simoder-formats::renderer_config` adds `RendererConfig` with presets
  `low | balanced | high | ultra` and `custom` (unlocking `renderDistanceChunks` `4..=128`,
  `nearRingChunks` `1..=32`, `fogMode` `auto | vanilla | custom`, `fogStartPercent` `30..=95`,
  `fogEndPercent` `50..=100`, `vramBudgetMiB` `32..=512`, `chunksPerFrameBudget` `1..=256`, and
  `nearDecalHighRes`). Mods (`region.toon`) continue declaring only world facts.
- `controlMapMetersPerPixel` (`1 | 2 | 4 | 8`, default `2`) is the terrain control-map density.
  `2` is the retail Vanilla anchor (`1024 px` per `2048 m`); unlike the `custom`-preset overrides
  it applies with every preset and to **every** city, Vanilla and custom, so `1` doubles (and `4`/
  `8` halve/quarter) the control-map resolution over the whole map (`2048 m` → `1024` at default,
  `2048` at `1`; `8 km` → `4096` at default, `8192` at `1`). The engine's shared `controlMapRT`
  render target is sized to `max(2048 m, largest custom city side declared in the session) /
  controlMapMetersPerPixel` (clamped to the D3D9 `8192 px` limit) by the tag-matched
  `ControlMapRtSide` seam, because the RT is created by the launcher/region-view graph run before a
  city is selected. A Vanilla-only session at the default therefore keeps the retail `1024²` map
  and an `8 km` custom session uses `4096²` (the same `2 m/px` as Vanilla); a Vanilla city loaded in
  a session that also declares a custom mod shares the pre-sized map (`4096²` at the default —
  content still maps over its `2048 m` extent, so it is correct and sharper than retail).
