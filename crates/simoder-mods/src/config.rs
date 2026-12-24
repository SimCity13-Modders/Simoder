//! Shared filename constants, defensive parser limits, schema identifiers, DBPF metadata IDs,
//! menu-clone property hashes, and asset slot configuration for `simoder-mods`.

/// Canonical TOML manifest filename required inside every Simoder mod directory.
pub const MOD_MANIFEST_FILE_NAME: &str = "mod.toml";

/// Legacy manifest filenames that must not coexist with [`MOD_MANIFEST_FILE_NAME`].
pub const RETIRED_MANIFEST_FILES: [&str; 2] = ["mod.toon", "project.toml"];

/// Canonical TOON filename storing ordered active mod IDs across launches.
pub const STATE_FILE_NAME: &str = "state.toon";

/// Canonical TOON filename storing user-approved or denied native `.dll` mod SHA-256 trust decisions.
pub const NATIVE_TRUST_FILE_NAME: &str = "native_trust.toon";

/// Canonical TOON filename of a mod's region declaration document in the mod root directory.
///
/// A mod ships at most one declaration; the document is loaded through the same strict persisted
/// loader as [`STATE_FILE_NAME`] and [`NATIVE_TRUST_FILE_NAME`], never from the TOML manifest.
pub const REGION_DECLARATION_FILE_NAME: &str = "region.toon";

/// Schema version of the Schema 4 editable region mod format (ADR-0004).
pub const REGION_FORMAT_SCHEMA_VERSION: i64 = 4;

/// Canonical `contract` identifier for Schema 4 region mod manifests.
pub const REGION_FORMAT_CONTRACT: &str = "simoder.region";

/// Directory holding one subdirectory per declared Schema 4 region.
pub const REGION_FORMAT_REGIONS_DIR_NAME: &str = "regions";

/// Directory holding one subdirectory per city inside a Schema 4 region directory.
pub const REGION_FORMAT_CITIES_DIR_NAME: &str = "cities";

/// Schema 4 per-region manifest filename (`regions/<name>/region.toml`).
pub const REGION_FORMAT_REGION_FILE_NAME: &str = "region.toml";

/// Schema 4 per-city manifest filename (`regions/<name>/cities/<city>/city.toml`).
pub const REGION_FORMAT_CITY_FILE_NAME: &str = "city.toml";

/// Schema 4 optional per-region transport manifest (`regions/<name>/routes.toml`): road network,
/// portals, edge markers and the `08068AEE` trade routing table (ADR-0004 directory layout).
pub const REGION_FORMAT_ROUTES_FILE_NAME: &str = "routes.toml";
/// Schema 4 optional shared-plot region-unit declaration (`regions/<name>/shared-plot.toml`):
/// city anchors, road markers, Great Work, ordered pairs and road-aux tail
/// that synthesize the shared-plot region unit table without an authored `region.egb`.
pub const REGION_FORMAT_SHARED_PLOT_FILE_NAME: &str = "shared-plot.toml";

/// Reserved internal mod identifier blocked from third-party authoring and raw manifests.
pub const RESERVED_BASE_MOD_ID: &str = "simoder.base";
/// Host-owned renderer tool namespace; no third-party mod may claim this ID while it registers
/// host tools under the same owner string.
pub const RESERVED_RENDERER_TOOL_OWNER: &str = "simoder.renderer";

/// Reserved directory name under the mods folder skipped case-insensitively during discovery.
pub const SHARED_CACHE_DIR_NAME: &str = "cache";

/// Required relative subdirectory prefix for bundled mod asset payloads.
pub const ASSETS_ROOT_DIR_NAME: &str = "assets";

/// Maximum manifest size accepted for `mod.toml` (8 MiB).
///
/// Mirrors the defensive manifest allocation ceiling enforced prior to TOML deserialization.
pub const MAX_MANIFEST_BYTES: usize = 8 * 1024 * 1024;

/// Maximum length in bytes of a validated [`crate::types::ModManifest::id`].
pub const MAX_MOD_ID_LEN: usize = 128;

/// Maximum length in bytes of standard identifier and label strings (`name`, `version`, `author`, aliases).
pub const MAX_FIELD_LEN: usize = 128;

/// Maximum length in bytes of provenance `source` metadata strings.
pub const MAX_SOURCE_LEN: usize = 1024;

/// Maximum length in bytes of free-form description strings.
pub const MAX_DESCRIPTION_LEN: usize = 4096;

/// Maximum number of resource entries permitted in a single Schema 3 raw-resources manifest.
pub const MAX_RESOURCE_ENTRIES: usize = 65_536;

/// Maximum payload size in bytes (256 MiB) permitted for a single bundled mod asset.
pub const MAX_ASSET_BYTES: u64 = 256 * 1024 * 1024;

/// Upper bound on persisted enabled mod IDs accepted when serializing `state.toon`.
///
/// Matches the bounded serializer index guard (`524_288`) used when writing TOON state snapshots.
pub const MAX_ENABLED_STATE_IDS: usize = 524_288;

/// Number of manifest/payload consistency passes performed by [`crate::manifest::load_stable_candidate`].
pub const CANDIDATE_STABILITY_ATTEMPTS: usize = 2;

/// Schema version number for authoring `mod.toml` manifests (`simoder.authoring`).
pub const AUTHORING_SCHEMA_VERSION: i64 = 2;

/// Canonical `format` identifier for authoring `mod.toml` manifests.
pub const AUTHORING_FORMAT: &str = "simoder.authoring";

/// Canonical `format` identifier for packaged native DevTool `mod.toml` manifests.
pub const NATIVE_DEVTOOL_FORMAT: &str = "simoder.native-devtool";

/// Schema version number for raw DBPF resource manifests (`simoder.raw-resources`).
pub const RAW_RESOURCES_SCHEMA_VERSION: i64 = 3;

/// Canonical `contract` identifier for raw DBPF resource manifests.
pub const RAW_RESOURCES_CONTRACT: &str = "simoder.raw-resources";

/// SimCity DBPF resource type ID for binary `0x00B1B104` property files (`PROP`).
///
/// Re-exported from `sc_properties::PROPERTY_RESOURCE_TYPE` through `simoder-formats` so the workspace
/// keeps one definition; retail `SP::AddPackageIfValid` (VA `0x45EC40`) is the behavioural reference.
pub use simoder_formats::PROPERTY_RESOURCE_TYPE as PROP_TYPE_ID;

/// DBPF group ID reserved for package metadata headers inspected by retail `SP::AddPackageIfValid` (VA `0x45EC40`).
///
/// Packages containing zero `0x00B1B104` records in group `0x40404000` register without RSA signatures;
/// one entry triggers `allowNoSignature = false`; more than one entry causes package rejection.
pub const PACKAGE_INFO_GROUP_ID: u32 = 0x4040_4000;

/// SimCity DBPF resource type ID for RenderWare 4 meshes/textures (`type.rw4`).
pub const RW4_TYPE_ID: u32 = simoder_formats::symbol_dictionary::RW4_TYPE_ID;

/// SimCity DBPF resource type ID for PNG image resources (`type.png`).
pub const PNG_TYPE_ID: u32 = simoder_formats::symbol_dictionary::PNG_TYPE_ID;

/// Custom Simoder DBPF overlay resource type ID for validated glTF 2.0 `.glb` payloads (`"SMGB"`).
pub const GLB_TYPE_ID: u32 = 0x534D_4742;

/// Custom Simoder DBPF overlay resource type ID for validated material parameter JSON (`"SMMP"`).
pub const MATERIAL_PARAMS_TYPE_ID: u32 = 0x534D_4D50;

/// Custom Simoder DBPF overlay resource type ID for generic raw mod asset payloads (`"SMRW"`).
pub const RAW_ASSET_TYPE_ID: u32 = 0x534D_5257;

/// Default DBPF group ID assigned when allocating deterministic TGIs for mod-local new assets (`"SMOD"`).
pub const MOD_ASSET_GROUP_ID: u32 = 0x534D_4F44;

/// Property hash `0x0DB9FC63` identifying a menu item's parent-menu TGI [`simoder_formats::Key`] reference.
///
/// Documented in OpenSCP package integration evidence for menu clone creation without breaking parent trees.
pub const MENU_PARENT_PROP_HASH: u32 = 0x0DB9_FC63;

/// Property hash `0x0977AA8F` identifying `menuIcon` TGI [`simoder_formats::Key`] references.
pub const MENU_ICON_PROP_HASH: u32 = 0x0977_AA8F;

/// Property hash `0x0DDEEE56` identifying `menuMarqueeImage` TGI [`simoder_formats::Key`] references.
pub const MENU_MARQUEE_IMAGE_PROP_HASH: u32 = 0x0DDE_EE56;

/// Property hash `0x0975695F` identifying `menuUnit` TGI [`simoder_formats::Key`] references.
pub const MENU_UNIT_PROP_HASH: u32 = 0x0975_695F;

/// Fixed number of texture slots required for custom GlassBox building/unit material bundles.
///
/// Mirrors the 5-texture `Texture0`..`Texture4` GlassBox material binding layout (diffuse, normal/gloss,
/// specular/mask, night-illumination, and shared/tint detail).
pub const MATERIAL_TEXTURE_SLOT_COUNT: usize = 5;
