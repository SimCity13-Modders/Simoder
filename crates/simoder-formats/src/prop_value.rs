//! Single-owner typed `0x00B1B104` PROP value, scope, observation, and error contract.
//!
//! `simoder-mods`, `simoder-scripting`, and `simoder-d3d9` share this module so declarative patches,
//! Luau/QuickJS bindings, and host observations all validate and serialize PROP values identically.

use std::fmt;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize, de};
use serde_with::DeserializeFromStr;
use simoder_core::Tgi;
use strum::{EnumString, IntoStaticStr, VariantArray};

mod codec;
mod instance;
mod validate;

pub use instance::{BuildingInstanceSnapshot, BuildingRef, parse_building_ref};

/// Default maximum UTF-8/UTF-16 payload bytes accepted for one `String8` or `String16` PROP value.
/// Overridable with [`PROP_STRING_BYTES_ENV`] (safety ceiling [`MAX_PROP_STRING_BYTES_CEILING`]).
pub const MAX_PROP_STRING_BYTES: usize = 65_536;

/// Default maximum element count accepted for one PROP array value. Overridable with
/// [`PROP_ARRAY_ITEMS_ENV`] (safety ceiling [`MAX_PROP_ARRAY_ITEMS_CEILING`]).
pub const MAX_PROP_ARRAY_ITEMS: usize = 4_096;

/// Environment override for [`PropValueLimits::max_string_bytes`].
pub const PROP_STRING_BYTES_ENV: &str = "SIMODER_PROP_MAX_STRING_BYTES";
/// Environment override for [`PropValueLimits::max_array_items`].
pub const PROP_ARRAY_ITEMS_ENV: &str = "SIMODER_PROP_MAX_ARRAY_ITEMS";
/// Safety ceiling for a configured PROP string payload (`16 MiB`).
pub const MAX_PROP_STRING_BYTES_CEILING: usize = 16 * 1024 * 1024;
/// Safety ceiling for a configured PROP array element count (`1 048 576`).
pub const MAX_PROP_ARRAY_ITEMS_CEILING: usize = 1_048_576;

/// Effective count limits for PROP value validation in this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropValueLimits {
    /// Maximum UTF-8/UTF-16 payload bytes accepted for one string value.
    pub max_string_bytes: usize,
    /// Maximum element count accepted for one array value.
    pub max_array_items: usize,
}

impl Default for PropValueLimits {
    fn default() -> Self {
        Self {
            max_string_bytes: MAX_PROP_STRING_BYTES,
            max_array_items: MAX_PROP_ARRAY_ITEMS,
        }
    }
}

impl PropValueLimits {
    /// Resolve limits from explicit override strings; absent or invalid values use the defaults
    /// and accepted values clamp to `1..=ceiling`.
    pub fn from_values(string_bytes: Option<&str>, array_items: Option<&str>) -> Self {
        let defaults = Self::default();
        Self {
            max_string_bytes: string_bytes
                .and_then(|raw| raw.trim().parse::<usize>().ok())
                .map_or(defaults.max_string_bytes, |value| {
                    value.clamp(1, MAX_PROP_STRING_BYTES_CEILING)
                }),
            max_array_items: array_items
                .and_then(|raw| raw.trim().parse::<usize>().ok())
                .map_or(defaults.max_array_items, |value| {
                    value.clamp(1, MAX_PROP_ARRAY_ITEMS_CEILING)
                }),
        }
    }

    /// Resolve limits from the process environment.
    pub fn from_env() -> Self {
        let string_bytes = std::env::var(PROP_STRING_BYTES_ENV).ok();
        let array_items = std::env::var(PROP_ARRAY_ITEMS_ENV).ok();
        Self::from_values(string_bytes.as_deref(), array_items.as_deref())
    }
}

/// Effective process-lifetime PROP value limits (environment read once).
pub fn prop_value_limits() -> PropValueLimits {
    static LIMITS: OnceLock<PropValueLimits> = OnceLock::new();
    *LIMITS.get_or_init(PropValueLimits::from_env)
}

/// Maximum byte length accepted for a validated [`PropScope::Instance`] building reference.
pub const MAX_PROP_SCOPE_BUILDING_REF_BYTES: usize = 256;

/// Return the canonical scripting/JSON kind name for one `sc_properties::PropType`.
pub const fn prop_type_kind_name(prop_type: sc_properties::PropType) -> &'static str {
    use sc_properties::PropType;
    match prop_type {
        PropType::Bool => "bool",
        PropType::Int32 => "int32",
        PropType::UInt32 => "uint32",
        PropType::Float => "float",
        PropType::String8 => "string8",
        PropType::String16 => "string16",
        PropType::Key => "key",
        PropType::Text => "text",
        PropType::Vector2 => "vector2",
        PropType::Vector3 => "vector3",
        PropType::ColorRgb => "colorRgb",
        PropType::Vector4 => "vector4",
        PropType::ColorRgba => "colorRgba",
        PropType::Transform => "transform",
        PropType::BoundingBox => "bbox",
    }
}

/// Parse a case-insensitive PROP type kind string into its [`sc_properties::PropType`].
///
/// Accepts canonical kind names (`"colorRgb"`, `"colorRgba"`, `"bbox"`), lowercase spellings
/// (`"colorrgb"`, `"colorrgba"`), and common aliases (`"float32"`, `"boundingBox"`, and snake
/// separators such as `"color_rgb"`).
pub fn parse_prop_kind(kind: &str) -> Result<sc_properties::PropType, String> {
    use sc_properties::PropType;
    let normalized: String = kind
        .trim()
        .chars()
        .filter(|ch| *ch != '_' && *ch != '-' && *ch != ' ')
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    match normalized.as_str() {
        "bool" => Ok(PropType::Bool),
        "int32" => Ok(PropType::Int32),
        "uint32" => Ok(PropType::UInt32),
        "float" | "float32" => Ok(PropType::Float),
        "string8" => Ok(PropType::String8),
        "string16" => Ok(PropType::String16),
        "key" => Ok(PropType::Key),
        "text" => Ok(PropType::Text),
        "vector2" => Ok(PropType::Vector2),
        "vector3" => Ok(PropType::Vector3),
        "vector4" => Ok(PropType::Vector4),
        "colorrgb" => Ok(PropType::ColorRgb),
        "colorrgba" => Ok(PropType::ColorRgba),
        "transform" => Ok(PropType::Transform),
        "bbox" | "boundingbox" => Ok(PropType::BoundingBox),
        _ => Err(format!("unknown PROP value kind '{kind}'")),
    }
}

/// Validated typed PROP value: either one scalar `sc_properties::Value` or a typed non-empty array.
#[derive(Debug, Clone, PartialEq)]
pub enum PropValue {
    /// Single scalar value.
    Scalar(sc_properties::Value),
    /// Homogeneous array payload whose elements all match `prop_type`.
    Array {
        /// Element PROP type for every item in `items`.
        prop_type: sc_properties::PropType,
        /// Non-empty, bounded array elements matching `prop_type`.
        items: Vec<sc_properties::Value>,
    },
}

impl PropValue {
    /// Validate finiteness, string/array bounds, scalar/array type compatibility, and transform shape.
    ///
    /// Empty arrays are rejected because `PropertyFile::validate_declared_strides` rejects every
    /// empty array property.
    pub fn validate(&self) -> Result<(), String> {
        self.validate_with_limits(prop_value_limits())
    }

    /// Validate against explicit count limits instead of the process environment policy.
    ///
    /// # Errors
    ///
    /// Returns a bounded diagnostic when a string exceeds `limits.max_string_bytes`, an array
    /// exceeds `limits.max_array_items`, or a scalar/array invariant is violated.
    pub fn validate_with_limits(&self, limits: PropValueLimits) -> Result<(), String> {
        match self {
            Self::Scalar(value) => validate::validate_value(value, limits),
            Self::Array { prop_type, items } => {
                if items.is_empty() {
                    return Err("PROP array value must contain at least one item".into());
                }
                if items.len() > limits.max_array_items {
                    return Err(format!(
                        "PROP array item count {} exceeds {} (set {PROP_ARRAY_ITEMS_ENV} to raise)",
                        items.len(),
                        limits.max_array_items
                    ));
                }
                for (index, item) in items.iter().enumerate() {
                    if !validate::value_matches_prop_type(*prop_type, item) {
                        return Err(format!(
                            "PROP array item {index} does not match declared type '{}'",
                            prop_type_kind_name(*prop_type)
                        ));
                    }
                    validate::validate_value(item, limits)
                        .map_err(|err| format!("PROP array item {index}: {err}"))?;
                }
                Ok(())
            }
        }
    }

    /// Return the canonical `PropType` for this value or array element type.
    pub fn prop_type(&self) -> sc_properties::PropType {
        match self {
            Self::Scalar(value) => validate::value_prop_type(value),
            Self::Array { prop_type, .. } => *prop_type,
        }
    }

    /// Return `true` when this value is an array payload.
    pub const fn is_array(&self) -> bool {
        matches!(self, Self::Array { .. })
    }

    /// Return the canonical kind string (`"bool"`, `"colorRgb"`, `"bbox"`, etc.).
    pub fn kind_name(&self) -> &'static str {
        prop_type_kind_name(self.prop_type())
    }

    /// Compare two values by exact bit pattern for every `f32` component.
    ///
    /// Preserves signed zero (`-0.0` and `0.0` differ) and `NaN` payload bits, matching `PROP-B04`.
    pub fn same_bits(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Scalar(left), Self::Scalar(right)) => validate::same_bits_value(left, right),
            (
                Self::Array {
                    prop_type: left_type,
                    items: left_items,
                },
                Self::Array {
                    prop_type: right_type,
                    items: right_items,
                },
            ) => {
                left_type == right_type
                    && left_items.len() == right_items.len()
                    && left_items
                        .iter()
                        .zip(right_items)
                        .all(|(left, right)| validate::same_bits_value(left, right))
            }
            _ => false,
        }
    }

    /// Convert a parsed [`sc_properties::Property`] scalar or array into a [`PropValue`].
    ///
    /// Returns `None` for `Kind::Empty` variant markers, which carry no payload.
    pub fn from_sc_property(prop: &sc_properties::Property) -> Option<Self> {
        match &prop.kind {
            sc_properties::Kind::Scalar(value) => Some(Self::Scalar(value.clone())),
            sc_properties::Kind::Array(items) => Some(Self::Array {
                prop_type: prop.prop_type,
                items: items.clone(),
            }),
            sc_properties::Kind::Empty => None,
        }
    }

    /// Convert this value into a validated [`sc_properties::Property`] with canonical array encoding.
    ///
    /// Existing encoding flags are preserved only when they remain compatible with the value shape
    /// and canonical stride from [`sc_properties::legal_declared_stride`]; otherwise `flags` is set
    /// to `0` so [`sc_properties::PropertyFile::encode_canonical`] synthesizes valid `0x8000`,
    /// `0x809c`, or `0x801c` flags.
    pub fn to_sc_property(
        &self,
        hash: u32,
        existing_encoding: Option<sc_properties::PropertyEncoding>,
    ) -> Result<sc_properties::Property, String> {
        self.validate()?;
        let prop_type = self.prop_type();
        let kind = match self {
            Self::Scalar(value) => sc_properties::Kind::Scalar(value.clone()),
            Self::Array { items, .. } => sc_properties::Kind::Array(items.clone()),
        };
        let encoding = validate::select_encoding(self, existing_encoding);
        Ok(sc_properties::Property {
            hash,
            prop_type,
            kind,
            encoding,
        })
    }

    /// Build the canonical tagged DTO `{ kind, value, array? }` used by JSON/TOML/script bindings.
    pub fn to_dto(&self) -> Result<PropValueDto, String> {
        self.validate()?;
        let kind = self.kind_name().to_string();
        match self {
            Self::Scalar(value) => Ok(PropValueDto {
                kind,
                value: codec::value_to_json(value)?,
                array: false,
            }),
            Self::Array { items, .. } => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(codec::value_to_json(item)?);
                }
                Ok(PropValueDto {
                    kind,
                    value: serde_json::Value::Array(values),
                    array: true,
                })
            }
        }
    }

    /// Parse and validate a tagged [`PropValueDto`] into a [`PropValue`].
    pub fn from_dto(dto: &PropValueDto) -> Result<Self, String> {
        let prop_type = parse_prop_kind(&dto.kind)?;
        let value = if dto.array {
            let Some(items) = dto.value.as_array() else {
                return Err("tagged PROP array value must be a JSON array".into());
            };
            let mut parsed = Vec::with_capacity(items.len());
            for item in items {
                parsed.push(codec::value_from_json(prop_type, item)?);
            }
            Self::Array {
                prop_type,
                items: parsed,
            }
        } else {
            Self::Scalar(codec::value_from_json(prop_type, &dto.value)?)
        };
        value.validate()?;
        Ok(value)
    }
}

impl Serialize for PropValue {
    /// Serialize using the canonical tagged `{ kind, value, array? }` DTO shape.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_dto()
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PropValue {
    /// Deserialize and validate the canonical tagged `{ kind, value, array? }` DTO shape.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let dto = PropValueDto::deserialize(deserializer)?;
        Self::from_dto(&dto).map_err(de::Error::custom)
    }
}

/// Canonical tagged JSON/Serde representation of one [`PropValue`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PropValueDto {
    /// Canonical kind string (`"float"`, `"colorRgb"`, `"bbox"`, etc.).
    pub kind: String,
    /// Scalar payload, or element payload array when [`PropValueDto::array`] is `true`.
    pub value: serde_json::Value,
    /// `true` when [`PropValueDto::value`] holds array elements; omitted when scalar.
    #[serde(default, skip_serializing_if = "is_false")]
    pub array: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Target scope addressed by a PROP read or write.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "lowercase")]
pub enum PropScope {
    /// Shared PROP definition (`0x00B1B104`) addressed by TGI.
    Definition,
    /// Per-instance building override scope addressed by canonical [`BuildingRef`] text.
    Instance {
        /// Validated non-empty bounded building reference.
        #[serde(rename = "instance", alias = "buildingRef", alias = "building_ref")]
        building_ref: String,
    },
}

impl PropScope {
    /// Return the default definition scope.
    pub const fn definition() -> Self {
        Self::Definition
    }

    /// Construct and validate an instance scope for `building_ref`.
    pub fn instance(building_ref: impl Into<String>) -> Result<Self, String> {
        let scope = Self::Instance {
            building_ref: building_ref.into(),
        };
        scope.validate()?;
        Ok(scope)
    }

    /// Validate scope invariants (`Instance` requires a non-empty, bounded, NUL-free reference).
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Definition => Ok(()),
            Self::Instance { building_ref } => {
                if building_ref.trim().is_empty() {
                    return Err("PROP instance scope building_ref must not be empty".into());
                }
                if building_ref.len() > MAX_PROP_SCOPE_BUILDING_REF_BYTES {
                    return Err(format!(
                        "PROP instance scope building_ref length {} exceeds {MAX_PROP_SCOPE_BUILDING_REF_BYTES}",
                        building_ref.len()
                    ));
                }
                if building_ref.as_bytes().contains(&0) {
                    return Err("PROP instance scope building_ref must not contain NUL".into());
                }
                Ok(())
            }
        }
    }

    /// Return `true` for [`PropScope::Definition`].
    pub const fn is_definition(&self) -> bool {
        matches!(self, Self::Definition)
    }
}

/// Live application status reported alongside one PROP observation or override.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    DeserializeFromStr,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[strum(serialize_all = "camelCase", ascii_case_insensitive)]
#[serde(rename_all = "camelCase")]
pub enum PropApplyStatus {
    /// Patch registry owns the value; no live-game application status is reported.
    Active,
    /// Effective value is live-verified in the game target.
    LiveApplied,
    /// Registry committed but live game refresh has not yet completed.
    LivePending,
    /// Registry committed but live game application failed.
    LiveFailed,
}

impl PropApplyStatus {
    /// Return the canonical camelCase status string (`"active"`, `"liveApplied"`, ...).
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

impl fmt::Display for PropApplyStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Closed PROP error-code set shared by script bindings, host observations, and diagnostics.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    DeserializeFromStr,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[strum(serialize_all = "camelCase", ascii_case_insensitive)]
#[serde(rename_all = "camelCase")]
pub enum PropErrorCode {
    /// No live PROP host bridge is attached.
    PropUnavailable,
    /// Target property hash is absent from the property resource.
    PropNotFound,
    /// Supplied value kind differs from the declared property/symbol type.
    PropTypeMismatch,
    /// Property type is not supported by the requested operation or path.
    PropUnsupportedType,
    /// Target property or scope is read-only.
    PropReadOnly,
    /// Numeric value lies outside the accepted finite/range bounds.
    PropRange,
    /// Requested building instance reference was not found.
    InstanceNotFound,
    /// Context/generation is stale relative to the current city or registry.
    StaleContext,
    /// Caller lacks the required read/write policy or manifest capability.
    PermissionDenied,
    /// Host or callback is not ready for the operation (preparation/disable).
    NotReady,
    /// Atomic batch or callback command quota was exceeded.
    BatchLimitExceeded,
    /// Live application is still pending and cannot be reported as applied.
    LiveApplyPending,
    /// Live application failed while the registry publication remains committed.
    LiveApplyFailed,
    /// Requested scope syntax or scope kind is not supported.
    UnsupportedScope,
}

impl PropErrorCode {
    /// Return the canonical camelCase error-code string (`"permissionDenied"`, ...).
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

impl fmt::Display for PropErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Copied PROP observation returned by `get` / `getFloat` and host read bridges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PropObservation {
    /// Effective value after active owner patches.
    pub value: PropValue,
    /// Base-game value before active mod patches, when known.
    pub vanilla: Option<PropValue>,
    /// Whether the observation came from a live game read rather than a retained snapshot.
    pub live: bool,
    /// Observation timestamp in milliseconds since the Unix epoch.
    pub observed_at_unix_ms: u64,
    /// Host registry generation when the observation was captured.
    pub generation: u64,
    /// Count of consistent game instances sharing this observed value.
    pub instances: u32,
    /// Current live application status.
    pub status: PropApplyStatus,
    /// Scope addressed by this observation.
    pub scope: PropScope,
}

/// One inspected property entry within a `0x00B1B104` PROP resource.
#[derive(Debug, Clone, PartialEq)]
pub struct PropEntryInspection {
    /// 32-bit FNV-1 property identifier hash.
    pub hash: u32,
    /// Canonical property symbol when the symbol dictionary knows [`Self::hash`].
    pub symbol: Option<String>,
    /// Canonical kind string of the property type.
    pub prop_type: String,
    /// `true` when the entry is an array payload.
    pub is_array: bool,
    /// Current typed value parsed from the property entry.
    pub value: PropValue,
}

/// Inspected property catalog for one `0x00B1B104` PROP resource [`Tgi`].
#[derive(Debug, Clone, PartialEq)]
pub struct PropResourceInspection {
    /// Inspected PROP resource TGI.
    pub target: Tgi,
    /// Property entries in file order.
    pub entries: Vec<PropEntryInspection>,
}
