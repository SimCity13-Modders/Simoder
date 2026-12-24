# TOML raw-resource projects

Editable sources in the OpenSCP workspace use `mod.toml` (schema 2,
`simoder.authoring`), named PROP files under `objects/`, localization TOML and
symbolic asset references. Their binary metadata is kept in the authoring
workspace's resource lock; Mod Studio compiles these sources to the separate
runtime contract below. The authoring build is documented by the
`Simoder-OpenSCP` repository, which owns it. The loader consumes compiled
native payloads; readable authoring TOML does not imply additional runtime support.

Installed schema 3 packages use `mod.toml`, `contract = "simoder.raw-resources"`, metadata,
declared capabilities and a `[[resources]]` array. Each resource stores its full
`TYPE:GROUP:64-bit-INSTANCE`, `operation` (`add` or `replace`), byte size,
lowercase SHA-256 and a relative payload path under `assets/`. Typed subdirectories
and extensions are supported; legacy `assets/<sha256>.bin` paths remain valid.
Traversal, alternate data streams, links and junctions are rejected. Named files
still require matching manifest sizes and hashes; this does not enable runtime
registration or import of FBX/GLB into the game's proprietary formats.
`changes.toml` and JSON reports explain provenance and differences; the original
binary resource remains authoritative for this contract.

The current OpenSCP raw export and Mod Studio build write `mod.toml`. Older
exporter output using `project.toml` must be migrated offline with the
DevTools resource migration command before installation. Runtime discovery does
not load that retired entry point or TOON property manifests. A current manifest
cannot coexist with retired manifests in the same mod directory. The compiler's
private immutable generation descriptor remains separate from installed discovery;
compiled resource payloads inside that generation also use `mod.toml`.

The loader validates schema, identities, capabilities, paths, sizes and payload
hashes, rejects junctions and links, and displays imported metadata. Each entry's
operation must be covered by a declared capability (`add` requires
`resource.register`, `replace` requires `resource.replace`); the declared set is
validated audit metadata, not an operating-system privilege gate, with one
runtime-consent capability: `renderer.shader` (accepted in Schema 2 and Schema 3)
authorizes mod-owned shader-pack discovery and override; see the
[renderer bridge](architecture/renderer-bridge.md). Active Schema 3
payloads are loaded into memory and registered through the in-memory
`IResourceManager` database (`resource_bridge`); no `.package` file is written or
modified. The runtime installs no PROP deserializer hook, so a raw resource
replaces the binary payload the game loads; it does not edit a live game-owned
property table.

The compiled `0x0469A3F7` surface family is the only family the runtime
additionally transforms at mount (digest-pinned substitution for the active custom
city profile). The activation contract, failure modes and probe log line are documented in
[the region-engine compiled-surface lane](architecture/region-engine.md#activation-contract-what-a-schema-3-mod-must-declare).
Authoring tooling that prepares the retail payload directory lives outside the Simoder release.

Extracted assets and private local acceptance fixtures remain ignored by Git and
excluded from public CI. Public tests use synthetic redistributable resources.
