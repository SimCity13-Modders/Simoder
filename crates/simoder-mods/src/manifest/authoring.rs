//! Schema 2 (`simoder.authoring`) typed TOML manifest parsing and cross-field validation.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::str::FromStr;

use serde::Deserialize;
use simoder_core::{Tgi, hex, parse_tgi, tgi_key};

use crate::{assets, config, types::*};

use super::{HexOrU32, MetadataDto, TgiSpec, check_bounded, check_bounded_non_empty};

/// Root `mod.toml` document for Schema 2 (`simoder.authoring`) and the native DevTool format.
///
/// `deny_unknown_fields` is deliberate: this document authorizes native DLL execution and PROP
/// mutation, so a typo such as `sha_256` must fail loudly instead of loading a mod without its
/// integrity pin. The DevTools-owned keys are declared only so the guard can stay enabled; the
/// runtime does not act on them, but their shape is validated in
/// [`AuthoringManifestDto::validate_tooling_metadata`] so a malformed block still fails at load.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AuthoringManifestDto {
    schema_version: i64,
    format: String,
    /// Manifest classification owned by `Simoder-DevTools` (`gameplay`, `developer-mod`,
    /// `developer-services`); see `docs/developer-service-mods.md`.
    #[serde(default)]
    kind: Option<String>,
    /// Host ABI requested by a `simoder.native-devtool` manifest.
    #[serde(default)]
    host_abi_version: Option<u32>,
    /// Service API version declared by a `developer-services` manifest.
    #[serde(default)]
    service_api_version: Option<u32>,
    /// `[tools]` table owned by the DevTools packager; opaque to the runtime.
    #[serde(default)]
    tools: Option<toml::Value>,
    /// `[[services]]` process table owned by the DevTools packager; opaque to the runtime.
    #[serde(default)]
    services: Option<toml::Value>,
    metadata: MetadataDto,
    #[serde(default)]
    symbols: SymbolsDto,
    #[serde(default)]
    patches: Vec<PatchBlockDto>,
    #[serde(default)]
    assets: AssetsDto,
    #[serde(default)]
    scripts: Option<ScriptsDto>,
    #[serde(default, rename = "dev_ui", alias = "devUi")]
    dev_ui: Option<DevUiDto>,
    #[serde(default)]
    native: Option<NativeDto>,
    #[serde(default)]
    localization: Option<LocalizationDto>,
}

impl AuthoringManifestDto {
    /// Validate the DevTools-owned top-level metadata the runtime accepts but does not consume.
    ///
    /// Checking the shapes here means a malformed tooling block fails while the error still names the
    /// manifest, instead of surfacing later in the tool that owns the block.
    fn validate_tooling_metadata(&self) -> Result<(), ModError> {
        if let Some(kind) = &self.kind {
            check_bounded_non_empty(kind, "kind", config::MAX_FIELD_LEN)?;
            if !kind
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return Err(ModError::ManifestValidation(
                    "manifest 'kind' must be an ASCII token (letters, digits, '-', '_')".into(),
                ));
            }
        }
        if let Some(abi) = self.host_abi_version {
            if self.format != config::NATIVE_DEVTOOL_FORMAT {
                return Err(ModError::ManifestValidation(format!(
                    "'hostAbiVersion' is only valid for '{}' manifests",
                    config::NATIVE_DEVTOOL_FORMAT
                )));
            }
            if abi == 0 {
                return Err(ModError::ManifestValidation(
                    "'hostAbiVersion' must be non-zero".into(),
                ));
            }
        }
        if self.service_api_version.is_some() && self.kind.as_deref() != Some("developer-services") {
            return Err(ModError::ManifestValidation(
                "'serviceApiVersion' requires kind = \"developer-services\"".into(),
            ));
        }
        if let Some(tools) = &self.tools
            && !tools.is_table()
        {
            return Err(ModError::ManifestValidation(
                "'tools' must be a table".into(),
            ));
        }
        if let Some(services) = &self.services
            && !services.is_array()
        {
            return Err(ModError::ManifestValidation(
                "'services' must be an array of tables ([[services]])".into(),
            ));
        }
        Ok(())
    }
}

/// `[localization]` block: the locale whose dictionary serves keys the player's language lacks.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LocalizationDto {
    #[serde(default)]
    default_fallback: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScriptsDto {
    language: String,
    entry: String,
    #[serde(alias = "memoryMiB", alias = "memory_mib")]
    memory_mib: Option<u32>,
    #[serde(alias = "budgetMs", alias = "budget_ms")]
    budget_ms: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DevUiDto {
    entry: String,
}

const fn default_native_abi() -> u32 {
    crate::native_host::SD_U2A_HOST_VERSION
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NativeDto {
    #[serde(alias = "module")]
    entry: String,
    #[serde(alias = "contractVersion", default = "default_native_abi")]
    abi: u32,
    #[serde(alias = "abiMinor", alias = "contractMinor", default)]
    abi_minor: Option<u32>,
    sha256: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SymbolsDto {
    #[serde(default)]
    properties: Vec<PropertySymbolDto>,
    #[serde(default)]
    resources: Vec<ResourceSymbolDto>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PropertySymbolDto {
    name: String,
    source: String,
    id: HexOrU32,
    #[serde(rename = "type", default)]
    declared_type: String,
    description: Option<String>,
    unit: Option<String>,
    origin: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResourceSymbolDto {
    name: String,
    source: String,
    #[serde(rename = "type")]
    type_id: HexOrU32,
    group: HexOrU32,
    instance: HexOrU32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchBlockDto {
    target: PatchTargetDto,
    properties: Vec<PropertyPatchDto>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PatchTargetDto {
    Text(String),
    Table {
        name: Option<String>,
        #[serde(rename = "type")]
        type_id: Option<HexOrU32>,
        group: Option<HexOrU32>,
        instance: Option<HexOrU32>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PropertyPatchDto {
    name: Option<String>,
    id: Option<HexOrU32>,
    #[serde(rename = "type")]
    value_type: String,
    operation: String,
    value: NumberDto,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NumberDto {
    Float(f64),
    Int(i64),
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct AssetsDto {
    #[serde(default)]
    references: Vec<VanillaRefDto>,
    #[serde(default)]
    new: Vec<NewAssetDto>,
    #[serde(default)]
    materials: Vec<MaterialBundleDto>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VanillaRefDto {
    alias: String,
    target: TgiSpec,
    source: String,
    expected_sha256: Option<String>,
    path: Option<toml::Value>,
    payload: Option<toml::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewAssetDto {
    id: String,
    kind: String,
    path: String,
    sha256: String,
    size: i64,
    target: Option<TgiSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialBundleDto {
    id: String,
    params: String,
    slots: Vec<String>,
    #[serde(default)]
    uses_tint_texcoord_1: bool,
}

#[derive(Default)]
struct SymbolCatalog {
    properties: HashMap<String, PropertySymbolDto>,
    resources: HashMap<String, (Tgi, String)>,
}

pub(super) fn parse(
    directory: &Path,
    raw_toml: &str,
    allow_reserved_base: bool,
) -> Result<ModDefinition, ModError> {
    let dto: AuthoringManifestDto = toml::from_str(raw_toml)?;
    if dto.schema_version != config::AUTHORING_SCHEMA_VERSION {
        return Err(ModError::ManifestValidation(format!(
            "unsupported authoring schemaVersion {}; expected {}",
            dto.schema_version,
            config::AUTHORING_SCHEMA_VERSION
        )));
    }
    if dto.format != config::AUTHORING_FORMAT && dto.format != config::NATIVE_DEVTOOL_FORMAT {
        return Err(ModError::ManifestValidation(format!(
            "unsupported manifest format '{}'; expected '{}' or '{}'",
            dto.format,
            config::AUTHORING_FORMAT,
            config::NATIVE_DEVTOOL_FORMAT
        )));
    }
    dto.validate_tooling_metadata()?;
    let localization = resolve_localization(directory, dto.localization)?;

    let manifest = dto.metadata.into_manifest(allow_reserved_base)?;
    let catalog = build_symbol_catalog(dto.symbols)?;
    let patches = resolve_patches(dto.patches, &catalog)?;
    let (new_assets, vanilla_references, materials) = resolve_assets(directory, dto.assets)?;
    let scripts = dto
        .scripts
        .map(|s| resolve_scripts(directory, s))
        .transpose()?;
    let dev_ui = dto
        .dev_ui
        .map(|d| resolve_dev_ui(directory, d))
        .transpose()?;
    let native = dto
        .native
        .map(|n| resolve_native(directory, n))
        .transpose()?;

    if patches.is_empty()
        && new_assets.is_empty()
        && vanilla_references.is_empty()
        && scripts.is_none()
        && dev_ui.is_none()
        && native.is_none()
    {
        return Err(ModError::ManifestValidation(
            "authoring mod must declare at least one [[patches]], [[assets.new]], [[assets.references]], [scripts], [dev_ui], or [native] entry".into(),
        ));
    }

    Ok(ModDefinition {
        directory: directory.to_path_buf(),
        manifest,
        localization,
        payload: ModPayload::Authoring(Box::new(AuthoringModData {
            patches,
            new_assets,
            vanilla_references,
            materials,
            scripts,
            dev_ui,
            native,
        })),
    })
}

/// Resolve and validate the optional `[localization]` block against the mod's `locs/` directory.
///
/// A declared fallback must be servable by a dictionary file (exact tag or its primary language).
/// A fallback with no file is a broken manifest rather than a preference: every key of that mod would
/// render the `MISSING_TRANSLATION` marker, and the author would only find out in game.
fn resolve_localization(
    directory: &Path,
    dto: Option<LocalizationDto>,
) -> Result<Option<ModLocalization>, ModError> {
    let Some(dto) = dto else {
        return Ok(None);
    };
    let Some(default_fallback) = dto.default_fallback else {
        return Err(ModError::ManifestValidation(
            "'[localization]' must declare 'defaultFallback'".into(),
        ));
    };
    if !simoder_core::is_valid_locale_tag(&default_fallback) {
        return Err(ModError::ManifestValidation(format!(
            "'[localization]' defaultFallback '{default_fallback}' is not a BCP-47 locale tag"
        )));
    }
    if !localization_file_exists(directory, &default_fallback)? {
        return Err(ModError::ManifestValidation(format!(
            "'[localization]' defaultFallback '{default_fallback}' has no dictionary in 'locs/' \
             (expected locs/{default_fallback}.toon, or a file named for its primary language)"
        )));
    }
    Ok(Some(ModLocalization { default_fallback }))
}

/// Report whether `locs/` holds a dictionary for `locale`, either by exact tag or primary language.
fn localization_file_exists(directory: &Path, locale: &str) -> Result<bool, ModError> {
    let locs_dir = directory.join("locs");
    if !locs_dir.is_dir() {
        return Ok(false);
    }
    let primary = simoder_core::primary_language(locale);
    for entry in std::fs::read_dir(&locs_dir)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("toon") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem.eq_ignore_ascii_case(locale)
            || primary
                .as_deref()
                .is_some_and(|tag| stem.eq_ignore_ascii_case(tag))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn resolve_scripts(directory: &Path, dto: ScriptsDto) -> Result<ScriptModConfig, ModError> {    check_bounded_non_empty(&dto.language, "scripts.language", config::MAX_FIELD_LEN)?;
    let language = dto.language.trim().to_ascii_lowercase();
    if !matches!(language.as_str(), "luau" | "js" | "typescript") {
        return Err(ModError::ManifestValidation(format!(
            "unsupported script language '{}'; expected 'luau', 'js' or 'typescript'",
            dto.language
        )));
    }
    check_bounded_non_empty(&dto.entry, "scripts.entry", config::MAX_SOURCE_LEN)?;
    let resolved_path = assets::resolve_safe_relative_path(directory, &dto.entry, None)?;
    if language == "typescript"
        && (!dto.entry.starts_with("scripts/")
            || !matches!(resolved_path.extension().and_then(|ext| ext.to_str()), Some("ts" | "tsx"))
            || dto.entry.ends_with(".d.ts"))
    {
        return Err(ModError::ManifestValidation(
            "TypeScript entry must be a .ts or .tsx source inside scripts/".into(),
        ));
    }
    Ok(ScriptModConfig {
        language,
        entry: dto.entry,
        memory_mib: dto.memory_mib,
        budget_ms: dto.budget_ms,
        resolved_path,
    })
}

fn resolve_dev_ui(directory: &Path, dto: DevUiDto) -> Result<DevUiModConfig, ModError> {
    check_bounded_non_empty(&dto.entry, "dev_ui.entry", config::MAX_SOURCE_LEN)?;
    if !dto.entry.starts_with("dev_ui/") || !dto.entry.ends_with(".js") {
        return Err(ModError::ManifestValidation(
            "dev_ui entry must be an ES5 .js file inside dev_ui/".into(),
        ));
    }
    let resolved_path = assets::resolve_safe_relative_path(directory, &dto.entry, Some("dev_ui/"))?;
    Ok(DevUiModConfig {
        entry: dto.entry,
        resolved_path,
    })
}

fn resolve_native(directory: &Path, dto: NativeDto) -> Result<NativeModConfig, ModError> {
    check_bounded_non_empty(&dto.entry, "native.entry", config::MAX_SOURCE_LEN)?;
    if !dto.entry.to_ascii_lowercase().ends_with(".dll") {
        return Err(ModError::ManifestValidation(format!(
            "native entry '{}' must have a .dll extension",
            dto.entry
        )));
    }
    if dto.abi != crate::native_host::SD_ABI_MAJOR {
        return Err(ModError::ManifestValidation(format!(
            "unsupported native host ABI major {}; expected {}",
            dto.abi,
            crate::native_host::SD_ABI_MAJOR
        )));
    }
    let abi_minor = dto.abi_minor.unwrap_or(0);
    if abi_minor > crate::native_host::SD_ABI_MINOR {
        return Err(ModError::ManifestValidation(format!(
            "unsupported native host ABI minor {}; host supports up to {}",
            abi_minor,
            crate::native_host::SD_ABI_MINOR
        )));
    }
    let resolved_path = assets::resolve_safe_relative_path(directory, &dto.entry, None)?;
    let expected_sha256 = if let Some(sha) = dto.sha256 {
        if !assets::is_lowercase_sha256_hex(&sha) {
            return Err(ModError::ManifestValidation(
                "native 'sha256' must be a 64-character lowercase hex digest".into(),
            ));
        }
        let actual = hex::encode(assets::sha256_file(&resolved_path)?);
        if actual != sha {
            return Err(ModError::AssetValidation(format!(
                "native DLL '{}' SHA-256 mismatch: expected {sha}, got {actual}",
                dto.entry
            )));
        }
        Some(sha)
    } else {
        None
    };
    Ok(NativeModConfig {
        entry: dto.entry,
        abi: dto.abi,
        abi_minor,
        expected_sha256,
        resolved_path,
    })
}

fn build_symbol_catalog(dto: SymbolsDto) -> Result<SymbolCatalog, ModError> {
    let mut catalog = SymbolCatalog::default();
    for sym in dto.properties {
        check_bounded_non_empty(&sym.name, "symbols.properties.name", config::MAX_FIELD_LEN)?;
        check_bounded_non_empty(&sym.source, "symbols.properties.source", config::MAX_SOURCE_LEN)?;
        check_bounded(&sym.declared_type, "symbols.properties.type", 64)?;
        if let Some(desc) = &sym.description {
            check_bounded(desc, "symbols.properties.description", config::MAX_DESCRIPTION_LEN)?;
        }
        if let Some(unit) = &sym.unit {
            check_bounded(unit, "symbols.properties.unit", 64)?;
        }
        if let Some(origin) = &sym.origin {
            check_bounded(origin, "symbols.properties.origin", 64)?;
        }
        let name = sym.name.clone();
        if catalog.properties.insert(name.clone(), sym).is_some() {
            return Err(ModError::ManifestValidation(format!(
                "duplicate property symbol name '{name}'"
            )));
        }
    }
    for sym in dto.resources {
        check_bounded_non_empty(&sym.name, "symbols.resources.name", config::MAX_FIELD_LEN)?;
        check_bounded_non_empty(&sym.source, "symbols.resources.source", config::MAX_SOURCE_LEN)?;
        let target = Tgi {
            type_id: sym.type_id.0,
            group: sym.group.0,
            instance: sym.instance.0,
        };
        if catalog
            .resources
            .insert(sym.name.clone(), (target, sym.source))
            .is_some()
        {
            return Err(ModError::ManifestValidation(format!(
                "duplicate resource symbol name '{}'",
                sym.name
            )));
        }
    }
    Ok(catalog)
}

fn resolve_patches(
    blocks: Vec<PatchBlockDto>,
    catalog: &SymbolCatalog,
) -> Result<Vec<ResourcePatchDefinition>, ModError> {
    let mut seen_tgi_prop = HashSet::new();
    let mut out = Vec::with_capacity(blocks.len());
    for block in blocks {
        let (target, symbol) = resolve_patch_target(block.target, catalog)?;
        if block.properties.is_empty() {
            return Err(ModError::PatchValidation(
                "patch 'properties' array must not be empty".into(),
            ));
        }
        let mut properties = Vec::with_capacity(block.properties.len());
        for prop_dto in block.properties {
            let patch = resolve_property_patch(prop_dto, catalog)?;
            if !seen_tgi_prop.insert((tgi_key(target), patch.property_id)) {
                return Err(ModError::PatchValidation(format!(
                    "one mod cannot patch property 0x{:08X} on target {target} twice",
                    patch.property_id
                )));
            }
            properties.push(patch);
        }
        out.push(ResourcePatchDefinition {
            target,
            symbol,
            properties,
        });
    }
    Ok(out)
}

fn resolve_patch_target(
    dto: PatchTargetDto,
    catalog: &SymbolCatalog,
) -> Result<(Tgi, Option<ResourceSymbolOrigin>), ModError> {
    match dto {
        PatchTargetDto::Text(raw) => Ok((parse_tgi(&raw)?, None)),
        PatchTargetDto::Table {
            name: Some(alias),
            type_id,
            group,
            instance,
        } => {
            check_bounded_non_empty(&alias, "patches.target.name", config::MAX_FIELD_LEN)?;
            let (sym_target, sym_source) = catalog.resources.get(&alias).ok_or_else(|| {
                ModError::PatchValidation(format!("unknown resource symbol name '{alias}'"))
            })?;
            match (type_id, group, instance) {
                (None, None, None) => {}
                (Some(t), Some(g), Some(i)) => {
                    let explicit = Tgi {
                        type_id: t.0,
                        group: g.0,
                        instance: i.0,
                    };
                    if explicit != *sym_target {
                        return Err(ModError::PatchValidation(format!(
                            "resource name/TGI mismatch for '{alias}'"
                        )));
                    }
                }
                _ => {
                    return Err(ModError::PatchValidation(format!(
                        "partial TGI fields on aliased target '{alias}'"
                    )));
                }
            }
            Ok((
                *sym_target,
                Some(ResourceSymbolOrigin {
                    name: alias,
                    source: sym_source.clone(),
                }),
            ))
        }
        PatchTargetDto::Table {
            name: None,
            type_id: Some(t),
            group: Some(g),
            instance: Some(i),
        } => Ok((
            Tgi {
                type_id: t.0,
                group: g.0,
                instance: i.0,
            },
            None,
        )),
        PatchTargetDto::Table { name: None, .. } => Err(ModError::PatchValidation(
            "patch target requires 'name' or explicit 'type'/'group'/'instance'".into(),
        )),
    }
}

fn resolve_property_patch(
    dto: PropertyPatchDto,
    catalog: &SymbolCatalog,
) -> Result<PropertyPatch, ModError> {
    let (property_id, symbol_origin) = match (dto.name, dto.id) {
        (Some(alias), explicit_id) => {
            check_bounded_non_empty(&alias, "patches.properties.name", config::MAX_FIELD_LEN)?;
            let sym = catalog.properties.get(&alias).ok_or_else(|| {
                ModError::PatchValidation(format!("unknown property symbol name '{alias}'"))
            })?;
            if let Some(id) = explicit_id
                && id.0 != sym.id.0
            {
                return Err(ModError::PatchValidation(format!(
                    "property name/id mismatch for '{alias}'"
                )));
            }
            if !sym.declared_type.is_empty()
                && !sym.declared_type.eq_ignore_ascii_case("float")
                && !sym.declared_type.eq_ignore_ascii_case("float32")
            {
                return Err(ModError::PatchValidation(format!(
                    "symbol '{alias}' declares type '{}', incompatible with float patch",
                    sym.declared_type
                )));
            }
            (
                sym.id.0,
                Some(PropertySymbolOrigin {
                    name: alias,
                    source: sym.source.clone(),
                    description: sym.description.clone(),
                    unit: sym.unit.clone(),
                    origin: sym.origin.clone(),
                }),
            )
        }
        (None, Some(id)) => (id.0, None),
        (None, None) => {
            return Err(ModError::PatchValidation(
                "property patch requires 'name' or 'id'".into(),
            ));
        }
    };

    let value_type = PropertyValueType::from_str(&dto.value_type).map_err(|_| {
        ModError::PatchValidation(format!(
            "unsupported property type '{}'; only 'float' is supported",
            dto.value_type
        ))
    })?;
    let operation = PatchOperation::from_str(&dto.operation).map_err(|_| {
        ModError::PatchValidation(format!("unsupported patch operation '{}'", dto.operation))
    })?;

    let raw_f64 = match dto.value {
        NumberDto::Float(f) => f,
        NumberDto::Int(i) => i as f64,
    };
    if !raw_f64.is_finite() || raw_f64.abs() > f32::MAX as f64 {
        return Err(ModError::PatchValidation(
            "patch field 'value' must fit within finite IEEE-754 f32 range".into(),
        ));
    }
    let value = raw_f64 as f32;
    if operation == PatchOperation::Divide && value == 0.0 {
        return Err(ModError::PatchValidation(
            "divide patch cannot use zero".into(),
        ));
    }

    Ok(PropertyPatch {
        property_id,
        value_type,
        operation,
        value,
        symbol: symbol_origin,
    })
}

type ResolvedAuthoringAssets = (
    Vec<NewAssetDefinition>,
    Vec<VanillaReferenceDefinition>,
    Vec<MaterialBundleDefinition>,
);

fn resolve_assets(
    directory: &Path,
    dto: AssetsDto,
) -> Result<ResolvedAuthoringAssets, ModError> {
    let mut references = Vec::with_capacity(dto.references.len());
    let mut ref_aliases = HashSet::new();
    let mut ref_targets = HashSet::new();
    let mut ref_digests = HashSet::new();
    for r in dto.references {
        if r.path.is_some() || r.payload.is_some() {
            return Err(ModError::VanillaCopyViolation(
                "vanilla reference under [[assets.references]] must not bundle 'path' or 'payload' files".into(),
            ));
        }
        check_bounded_non_empty(&r.alias, "assets.references.alias", config::MAX_FIELD_LEN)?;
        check_bounded_non_empty(&r.source, "assets.references.source", config::MAX_SOURCE_LEN)?;
        if !ref_aliases.insert(r.alias.clone()) {
            return Err(ModError::ManifestValidation(format!(
                "duplicate vanilla reference alias '{}'",
                r.alias
            )));
        }
        let target = r.target.resolve()?;
        if let Some(digest) = &r.expected_sha256 {
            if !assets::is_lowercase_sha256_hex(digest) {
                return Err(ModError::ManifestValidation(format!(
                    "vanilla reference '{}' 'expected_sha256' must be 64 lowercase hex characters",
                    r.alias
                )));
            }
            ref_digests.insert(digest.clone());
        }
        ref_targets.insert(target);
        references.push(VanillaReferenceDefinition {
            alias: r.alias,
            target,
            source: r.source,
            expected_sha256: r.expected_sha256,
        });
    }

    let mut new_assets = Vec::with_capacity(dto.new.len());
    let mut new_ids = HashMap::new();
    let mut new_targets = HashSet::new();
    for a in dto.new {
        check_bounded_non_empty(&a.id, "assets.new.id", config::MAX_FIELD_LEN)?;
        if new_ids.contains_key(&a.id) {
            return Err(ModError::ManifestValidation(format!(
                "duplicate new asset id '{}'",
                a.id
            )));
        }
        let kind = AssetKind::from_str(&a.kind).map_err(|_| {
            ModError::AssetValidation(format!("unsupported asset kind '{}' for '{}'", a.kind, a.id))
        })?;
        check_bounded_non_empty(&a.path, "assets.new.path", config::MAX_SOURCE_LEN)?;
        let assets_prefix = format!("{}/", config::ASSETS_ROOT_DIR_NAME);
        let resolved_path =
            assets::resolve_safe_relative_path(directory, &a.path, Some(&assets_prefix))?;
        if !assets::is_lowercase_sha256_hex(&a.sha256) {
            return Err(ModError::AssetValidation(format!(
                "new asset '{}' requires a 64-character lowercase SHA-256 digest",
                a.id
            )));
        }
        if a.size < 0 || a.size as u64 > config::MAX_ASSET_BYTES {
            return Err(ModError::AssetValidation(format!(
                "new asset '{}' size {} exceeds 0..={}",
                a.id,
                a.size,
                config::MAX_ASSET_BYTES
            )));
        }
        let size = a.size as u64;
        let target = a
            .target
            .map(TgiSpec::resolve)
            .transpose()?
            .map(|tgi| {
                if ref_targets.contains(&tgi) {
                    return Err(ModError::VanillaCopyViolation(format!(
                        "new asset '{}' targets vanilla reference TGI {tgi}",
                        a.id
                    )));
                }
                if !new_targets.insert(tgi) {
                    return Err(ModError::ManifestValidation(format!(
                        "duplicate explicit target TGI {tgi} among [[assets.new]]"
                    )));
                }
                Ok(tgi)
            })
            .transpose()?;

        let file = File::open(&resolved_path)?;
        let disk_len = file.metadata()?.len();
        if disk_len != size {
            return Err(ModError::AssetValidation(format!(
                "new asset '{}' size mismatch: manifest={size}, disk={disk_len}",
                a.id
            )));
        }
        let mut bytes = Vec::with_capacity(size as usize);
        file.take(size + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size {
            return Err(ModError::AssetValidation(format!(
                "new asset '{}' size changed during read: expected {size}, got {}",
                a.id,
                bytes.len()
            )));
        }
        let actual_sha = hex::encode(assets::sha256_bytes(&bytes));
        if actual_sha != a.sha256 {
            return Err(ModError::AssetValidation(format!(
                "new asset '{}' SHA-256 mismatch: expected {}, got {actual_sha}",
                a.id, a.sha256
            )));
        }
        if ref_digests.contains(&actual_sha) {
            return Err(ModError::VanillaCopyViolation(format!(
                "new asset '{}' duplicates SHA-256 {actual_sha} of a declared vanilla reference",
                a.id
            )));
        }
        assets::validate_asset_format(kind, &bytes, &a.path)?;

        new_ids.insert(a.id.clone(), kind);
        new_assets.push(NewAssetDefinition {
            id: a.id,
            kind,
            relative_path: a.path,
            resolved_path,
            sha256: a.sha256,
            size,
            target,
        });
    }

    let mut materials = Vec::with_capacity(dto.materials.len());
    let mut mat_ids = HashSet::new();
    for m in dto.materials {
        check_bounded_non_empty(&m.id, "assets.materials.id", config::MAX_FIELD_LEN)?;
        if !mat_ids.insert(m.id.clone()) {
            return Err(ModError::ManifestValidation(format!(
                "duplicate material bundle id '{}'",
                m.id
            )));
        }
        if new_ids.get(&m.params).copied() != Some(AssetKind::MaterialParams) {
            return Err(ModError::AssetValidation(format!(
                "material '{}' params '{}' must reference a declared material-params asset in [[assets.new]]",
                m.id, m.params
            )));
        }
        if m.slots.len() != config::MATERIAL_TEXTURE_SLOT_COUNT {
            return Err(ModError::AssetValidation(format!(
                "material '{}' must specify exactly {} texture slots, got {}",
                m.id,
                config::MATERIAL_TEXTURE_SLOT_COUNT,
                m.slots.len()
            )));
        }
        for (idx, slot_ref) in m.slots.iter().enumerate() {
            if !new_ids.contains_key(slot_ref) && !ref_aliases.contains(slot_ref) {
                return Err(ModError::AssetValidation(format!(
                    "material '{}' slot {idx} references unknown asset/alias '{slot_ref}'",
                    m.id
                )));
            }
        }
        let texture_slot_asset_ids: [String; config::MATERIAL_TEXTURE_SLOT_COUNT] =
            m.slots.try_into().expect("slot count verified");
        materials.push(MaterialBundleDefinition {
            id: m.id,
            params_asset_id: m.params,
            texture_slot_asset_ids,
            uses_tint_texcoord_1: m.uses_tint_texcoord_1,
        });
    }

    Ok((new_assets, references, materials))
}
