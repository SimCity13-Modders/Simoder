# PROP scripting API

The [proposed production adapter contract](architecture/prop-adapter-contract.md)
describes the U3f migration gates. It does not change these current bindings or
enable a new permission provider or SDK facet.

`simoder.props` (JavaScript, TypeScript, TSX, JSX) and the host-built `api.props` table passed to
Base-hosted Luau mods expose the verified typed `0x00B1B104` PROP contract across
all fifteen property types plus homogeneous arrays; per
[ADR-0012](architecture/decisions/0012-host-built-mod-api-surface.md) the host-built `api.*`
tables serve Base-hosted Luau while standalone VMs use the equivalent `simoder.*` tables from
the same contracts. Both bindings validate and
serialize through the shared scripting PROP codec and mutate one authoritative
`GlobalPropHost`; neither registers new resources nor replaces resource streams.
Scripts can add typed definition overrides, clear their own overrides, submit
atomic `apply` batches, inspect resources, read typed observations, list live
placed building instances and apply ephemeral per-instance overrides.

The Simoder host builds both `api.props` and `api.symbols` in `base_bridge/prop_bindings.rs` and
`base_bridge/symbol_bindings.rs` and passes them in the per-mod `api` table to Base-hosted Luau
mods; standalone VMs receive the equivalent `simoder.props`/`simoder.symbols` tables from the same
host contracts. Per [ADR-0012](architecture/decisions/0012-host-built-mod-api-surface.md) these
host-built, interface-only tables are product surface for Base-hosted Luau with host equivalents
for standalone VMs; Simoder-Base owns only UI/presentation and Base-only policy over them, not a
second implementation.

## Capability gating

PROP access is gated by the mod manifest's `requiredCapabilities` (`Q2 Option A`):

```toml
requiredCapabilities = ["props.read", "props.write"]
```

- Reads, `inspect` and `instances` require `props.read`.
- Writes, `clear` and `apply` require `props.write`.
- Enabling the mod and declaring the capability is the player's consent decision.
- QuickJS scripts query `simoder.hasCapability("game.props.read")` and
  `simoder.hasCapability("game.props.write")`; the legacy
  `"game.props.float"` capability remains as a bound-host alias, and
  `"game.props.instance"` reports `true` only when a live host is attached.
  Standalone `simoder-build --check` has no game host and reports these
  capabilities as false.
- Base-hosted Luau mods query the frozen `api.props.capabilities()` table supplied by the host:
  `{ read = bool, write = bool, scope = { definition = true, instance = true } }`.

Calls are also bound to the mod's admitted generation. A replaced or disabled
generation receives `StaleContext: ...`; missing capabilities return
`PermissionDenied: ...`; PROP writes during `onDisable()` return `NotReady: ...`.
Without `props.read`, `instances()` returns `PermissionDenied: ...`; a detached or
preparation host returns `PropUnavailable: ...`.

```luau
-- @summary Apply one mod-owned override after successful initialization.
return {
    onEnable = function(api)
        if not api.props.capabilities().write then
            return
        end
        local ok, err = api.props.setFloat("sanitizer", "operatingCost", 345)
        assert(ok, err)
        local applied, applyErr = api.props.set("sanitizer", "0x09AE19D7", {
            kind = "float",
            value = 345,
        })
        assert(applied, applyErr)
    end,
}
```

In JavaScript/TypeScript/TSX/JSX the corresponding surface is `simoder.props`:

```typescript
/** @summary Stage a verified named override using the same host contract as Luau. */
export function onEnable(): void {
    if (simoder.hasCapability("game.props.read") && simoder.hasCapability("game.props.write")) {
        simoder.props.setFloat("sanitizer", "operatingCost", 345);
    }
}
```

Names resolve in a fixed order (see
[ADR-0010](architecture/decisions/0010-canonical-symbol-dictionary.md)):
first from the project's `mod.toml` symbol catalog (`[symbols.resources]` and
`[symbols.properties]`, including optional `type` declarations), then from the
built-in canonical symbol dictionary (`simoder_formats::symbol_dictionary`).
Canonical names need no `[symbols.*]` declaration, for example
`api.props.getFloat("building.water_tower", "prop.upkeep_cost")`,
`api.props.setFloat("building.sanitizer", "prop.upkeep_cost", 345)`,
`simoder.props.inspect("building.water_tower")` or
`simoder.props.getFloat("building.water_tower", "prop.water.production")`.
Canonical property symbols carry their verified PROP type, so read and written
values are validated automatically. Manifest aliases cannot shadow a canonical
symbol or use a reserved canonical prefix (`building.`, `prop.`, `deposit.`,
`terrain.`, `city.`, `ui.`, `type.`); such a manifest fails closed with a typed
manifest error naming the dictionary version. Mod-local aliases without those
prefixes remain allowed. Catalog changes participate in source fingerprints and
reload validation. Duplicate or missing-source catalog entries fail; declared
symbol types accept any valid PROP type and are checked against read and written
values. No name is guessed or hashed. See `examples/PropApiExample` in
Simoder-DevTools for a complete project. `operatingCost` is a Simoder alias
backed by the verified cost effect, not a claim about EA's original field name;
the canonical dictionary name for that verified hash is `prop.upkeep_cost`.

Canonical raw identifiers remain the escape hatch: `"00B1B104:61EFC000:719436BD"`
and `"0x09AE19D7"` or numeric `0x09AE19D7`. The 16-digit instance spelling used
by authoring projects is accepted when its high 32 bits are zero. Nonzero high
bits fail without truncation; the verified game PROP prefix currently supports
32-bit instances. An unknown symbolic name fails with an error naming
`SYMBOL_DICTIONARY_VERSION`.

## Symbol dictionary API

`api.symbols` (host-built, passed to Base-hosted Luau mods) and `simoder.symbols` (Luau and
JavaScript/TypeScript standalone VMs) expose the same frozen, read-only canonical
symbol dictionary surface. They require no manifest capability because canonical
symbol metadata is public, non-sensitive dictionary information:

- `version` is `SYMBOL_DICTIONARY_VERSION` (`2`).
- `resolve(name)` returns a frozen descriptor
  `{ symbol, category, tgi?, propertyId?, typeId?, instance?, propType?, provenance, description }`
  or `nil`/`null` when the name is unknown.
- `describeTgi(tgi)` returns the frozen resource descriptor for a known TGI,
  `nil`/`null` for a valid but unmapped TGI, and raises an error for a malformed
  TGI string.
- `describeProperty(id)` accepts a hexadecimal string or an exact unsigned 32-bit
  integer, returning the frozen property descriptor, `nil`/`null` when valid but
  unmapped, and raising an error for malformed hex or out-of-range integers.
- `list(category?)` returns a frozen array of canonical names in table order; the
  optional category must be `"resource"`, `"property"`, `"file_type"`, `"deposit"`
  or `"schema4_role"`, and any other category fails closed.

Frozen nested constant namespaces are generated automatically from the canonical
tables, so scripts can use names without raw hex or `[symbols.*]` declarations:

```luau
local target = api.symbols.buildings.water_tower -- "building.water_tower"
local upkeep = api.symbols.props.upkeep_cost      -- "prop.upkeep_cost"
assert(api.symbols.buildings.sanitizer == "building.sanitizer")
assert(api.symbols.resources.region_descriptor == "prop.resource.region_descriptor")
assert(api.symbols.resources.cape_trinity.region_descriptor == "prop.resource.cape_trinity.region_descriptor")
assert(api.symbols.props.water.production == "prop.water.production")
assert(api.symbols.props.water.min_output == "prop.water.min_output")
assert(api.symbols.props.region_brush.effect_keys == "prop.region_brush.effect_keys")
assert(api.symbols.deposits.coal == "deposit.coal")
assert(api.symbols.types.prop == "type.prop")
assert(api.symbols.schema4.terrain.height == "terrain.height")
assert(api.symbols.schema4.city.deposits.coal == "city.deposits.coal")
assert(api.symbols.schema4.ui.thumb == "ui.thumb")
local obs = api.props.getFloat(target, upkeep)
```

`simoder_formats::symbol_dictionary` also owns the local game catalog and
declaration generators. `LocalGameCatalog::scan_game_root(game_root)` selects the
highest-version EcoGame package per prefix (DLC/EP1/Sandbox ahead of base
`SimCity-Scripts`) plus `SimCityData/`, indexes bounded parsed `0x00B1B104` PROP
definitions with their parent TGI and known canonical property symbols, and counts
unreadable/corrupt candidate entries in `skipped_entries` instead of failing.
`LocalGameCatalog::scan_packages(paths)` scans an explicit ordered package list.
`render_luau_declarations` and `render_typescript_declarations` emit deterministic
`CanonicalResourceSymbol`, `CanonicalPropertySymbol`, `CanonicalDepositSymbol`,
`CanonicalFileTypeSymbol`, `Schema4RoleSymbol`, and `SimoderSymbolsApi` declarations
directly from the static tables; an optional local catalog contributes only a
bounded header summary of scanned package and indexed PROP counts, never local
resource strings.

## Values and helpers

Typed values use the explicit tagged shape `{ kind, value, array? }` where `kind`
is one of `bool`, `int32`, `uint32`, `float`, `string8`, `string16`, `key`, `text`,
`vector2`, `vector3`, `colorRgb`, `vector4`, `colorRgba`, `transform` or `bbox`.
Arrays set `array = true` and carry a non-empty bounded `value` array. Numeric
components must be finite; string/array sizes and type bounds are enforced.

Both `simoder.props` and `api.props` expose matching typed convenience helpers:

- reads: `getFloat`, `getInt32`, `getUInt32`, `getBool`, `getString`, `getKey`,
  `getVector2`, `getVector3`, `getVector4`, `getColorRgb`, `getColorRgba`;
- writes: `setFloat`, `setInt32`, `setUInt32`, `setBool`, `setString`, `setKey`,
  `setVector2`, `setVector3`, `setVector4`, `setColorRgb`, `setColorRgba`;
- clear: `clearFloat`.

`api.props` methods return `value, nil` on success and `nil, reason` on failure
(`true, nil` for successful writes). `simoder.props` returns the value directly
(`true` for writes) and throws the corresponding error string on failure; `get` /
`inspect` return nil/null instead of throwing when no observation/resource
exists.

`instances()` (both `simoder.props.instances()` and `api.props.instances()`)
returns a frozen, copied array of live placed-building snapshots:

```json
{
  "buildingRef": "<city_gen>:<slot>:<stamp>:<uid>",
  "unitId": 500,
  "uid": 100,
  "entryIndex": 7,
  "target": "00B1B104:40E0C000:BBF240B9",
  "targetSymbol": "building.water_tower",
  "position": { "x": 10.0, "y": 20.0, "z": 30.0 },
  "mapUv": { "x": 0.25, "y": 0.5 }
}
```

The array contains only copied scalars and canonical strings (zero raw game
pointers). `buildingRef` is a canonical [`BuildingRef`](../crates/simoder-formats/src/prop_value/instance.rs)
encoding of `city_gen:slot:stamp:uid`; a zero `city_gen` or malformed component
is rejected. `targetSymbol` is present when the target TGI has a canonical
dictionary symbol and omitted when unknown.

## Observations

`get(resource, property, opts?)` returns nil/null before the host has an
observation for that target. Otherwise it returns a read-only observation with
tagged `value` and `vanilla` (`{ kind, value, array? }`), `live`, `historical`,
`generation`, `observedAtUnixMs`, `instances`, `status` and `scope`. Typed helpers
such as `getFloat` expose scalar `value`/`vanilla` directly. `inspect(resource)`
lists the resource's typed entries sorted by property hash; each entry includes
`symbol` when the property hash has a canonical dictionary symbol (omitted when
unknown). `opts.scope` defaults
to `"definition"`; `"instance"` (or `opts.instance` / `opts.buildingRef`) requires
a canonical `"<city_gen>:<slot>:<stamp>:<uid>"` building reference. Malformed
references and live instances whose definition TGI differs from the requested
resource target return `InstanceNotFound: ...`; a city-generation mismatch, no
active city, or a building whose slot/stamp/uid is no longer live (demolished,
retired or slot reused) returns `StaleContext: ...`.

`status` is one of:

- `"active"` — no live-game application status is reported (e.g. unpatched
  vanilla read);
- `"livePending"` — the registry owns the effective value but live game refresh
  has not yet been confirmed;
- `"liveApplied"` — the verified game-thread refresh confirmed the target reload
  (`live` is `true` only for this status);
- `"liveFailed"` — overlay synthesis for this target failed while the registry
  publication remains committed.

## Definition-level application and live status

The shared `GlobalPropHost` reads vanilla `0x00B1B104` definitions from the game
installation's packages (or an in-memory cache/test synthetic base), layers active
declarative and scripted patches, and synthesizes an in-memory DBPF overlay for
every active target. The overlay is mounted by `resource_bridge` at priority
1000, so new resource opens see the patched definitions. Overlay bytes are
validated with declared-stride checks before canonical encoding; a failure in one
target records `liveFailed` for that target without affecting other targets.

On verified x86 `SimCity.exe 10.3.6.0`, the host resolves the verified
`GetResourceManager` getter (`0x0005_BF0`), a non-null `IResourceManager`, its
live vtable slot `+0x18` equal to `image_base + 0x0051_79E0`
(`Manager::ReloadResource`), the verified `ReloadResource` prologue, the verified
`OnDatabaseRecordChanged` prologue (`RVA 0x0005_E240`, `cdecl`,
`57 E8 .. 8B F8 85 FF 0F 84`) and a non-null live mounted database pointer from
`resource_bridge`. When every check passes it calls
`OnDatabaseRecordChanged(db_ptr, &key, null)` on the game thread, which builds
and enqueues the `0x40`-byte `0xF62ADF` message so retail's
`cAppSystem::HandleMessage` → `Manager::ReloadResource` pipeline runs. That
dispatch is queued asynchronously, so the host never claims synchronous
`liveApplied`: targets remain honest `livePending`, every accepted dispatch
increments the `reloadDispatched` counter/log, and any readiness failure fails
closed without calling. The priority-1000 DBPF overlay mounted by `resource_bridge`
continues serving every subsequent `0x00B1B104` open cleanly.

Consumers that copied property values earlier (already placed simulation units,
menu entries, UI widgets) can remain stale until the game reloads the resource or
re-enters the city/session; definition-level overlay emission does not rewrite
already-baked simulation state.

## Per-instance overrides

`scope = "instance"` overrides are ephemeral, pointer-free per-building values
owned by the calling mod and keyed by `(BuildingRef, target TGI, property_id)`.
They are never written into `PatchRegistry` or the DBPF overlay, so other
instances of the same definition and the shared definition keep their own values.
When several mods override the same instance property, the later-enabled owner
(matching `PatchRegistry` activation sequence, then owner name) wins.

Instance state is purged automatically whenever the active city generation
changes, the city exits, a building is demolished/retired, or a slot is reused
with a new stamp. HotReload replacement, failure rollback, enable and disable are
atomic for definition and instance overrides together: a failed reload preserves
the previous owner's instance overrides, and disabling a mod clears only that
owner's overrides.

On verified x86 `SimCity.exe 10.3.6.0`, the game thread polls the read-only
building feed (`SC::RegionGame` `RVA 0x0023_82A0` → `sRegionGame` global
`0x00FE13F0` → `cEcoGame` `mUnits` at `+0x554/+0x558` stride `0x380`, public
`mUnitStamps` at `+0x584/+0x588`, and `mScripts->vtable[+0x74](mEntryIndex)` →
`cEcoUnitEntry::mProps` key at `+0x08`). The verified retail
`cEcoUnit::ApplyRule` entry (`RVA 0x0022_0950`, `ret 0xC`) is wrapped with a
`thiscall` detour that reads the target unit's `mUID` (`+0x10`) and `mID`
(`+0x0C`), matches the fixed preallocated active scale table without heap
allocation, captures pre/post bin amounts through `cEcoResourceBins::FindBin`
(`RVA 0x0018_EC70`), and scales the rule-produced positive delta in place for:

| Property ID | Local `unit+0x210` resource bin |
| --- | --- |
| `0x09AE19D7` (`kPropSCUnitMaintenanceCost`) | `0xFBF3E9D3` (`kResourceIDExpensesFromMaintenance`) |
| `0x0CD9C693` (`kPropWaterProducer_Amount_Minimum`) | `0x2B6A5AFE` (`kResourceIDWaterMin`) |
| `0x0CD9C695` (`kPropWaterProducer_Amount_PerStep`) | `0xAB0FC75F` (`kResourceIDWaterProduction`) |

The scale ratio is `override_f32 / definition_f32` clamped to `0..=100` with
zero/non-finite denominators skipped. Observation reads report an instance
override as `livePending` until the detour actually applies a positive delta for
that `(BuildingRef, property_id)`, at which point the host promotes it to honest
`liveApplied`. Other property IDs remain readable as ephemeral overrides but have
no verified runtime bin seam and therefore stay `livePending`.

## Transactions, ownership and timing

Every mutating API (`set`, `clear`, `apply` and typed `set*`/`clearFloat` helpers)
is validated before it changes state. `apply(batch)` is atomic all-or-nothing with
at most 256 commands per call; an invalid entry discards the whole batch.

- **JavaScript / TypeScript / TSX / JSX:** commands queue inside the callback and
  publish after a successful callback; a callback error or quota violation
  discards the whole batch. Startup commands are committed atomically when the
  staged generation is published. A failed reload leaves the previous generation
  and its overrides intact; a successful reload replaces this owner's overrides
  (an empty reload clears previous script overrides).
- **`Simoder-Base` Luau:** outside a reload draft, successful calls commit
  immediately to the shared host. During a HotReload candidate, writes stage in
  the generation's reload draft with zero live side effects; publication replaces
  the owner's overrides atomically and rolls back on a later publication failure.
- Disabling/removing a mod in either runtime clears all of that owner's scripted
  overrides while preserving other owners' overrides and declarative patches.

Each script owns at most 256 overridden fields and can queue at most 256 commands
per callback. Numeric values must be finite and within type bounds; arrays are
bounded and non-empty. Repeated writes with the same exact bits (preserving signed
zero) do not bump the registry generation. Commands preserve activation order and
participate in the existing conflict report; later owners take precedence.
Clearing removes only that mod's scripted field override, retaining its
declarative operations and other mods' contributions. Changes are ephemeral and
are not written into source files or persistent state; initialization recreates
them after restart.

## TypeScript, TSX and JSX

The shipped declarations expose `SimoderProps` and typed observations, and the
QuickJS runtime executes JavaScript, compiled TypeScript, TSX and JSX through the
same frozen `simoder.props` table and manifest symbol aliases:

```tsx
/** @summary Stage a verified named override using the same host contract as Luau. */
export function onEnable(): void {
    if (simoder.hasCapability("game.props.write")) {
        simoder.props.setFloat("sanitizer", "operatingCost", 345);
    }
}
```

Automated tests cover the shared host, all fifteen types and arrays, synthetic
overlay DBPF generation, host-built `api.props` drafts/rollback, QuickJS TypeScript/TSX
execution, multi-language parity against one `GlobalPropHost`, hot-reload
rollback/commit, `props.read`/`props.write` gating, canonical `BuildingRef`
validation, two-instance WaterTower isolation with the per-instance scale math,
and stale-context/auto-purge behavior. Live in-game qualification on the retail
executable remains a separate manual/MCP check.
