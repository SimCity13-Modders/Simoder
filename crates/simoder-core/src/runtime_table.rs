//! Verified 24-byte SimCity runtime PROP vector validation and safe Tier A scalar patching.
//!
//! One runtime record is `eastl::pair<u32 id, EA::Variant>` where the `EA::Variant` payload is
//! 20 bytes: a 16-byte inline payload union followed by the metadata word
//! `(mFlags as u32) | ((mTypeId as u32) << 16)`. Tier A values are inline scalar types whose
//! payload fits in those 16 bytes with `mFlags == 0`; heap-backed strings, text references,
//! transforms, bounding boxes, and every array are Tier B and must never be raw-overwritten here.

use std::fmt;

/// Metadata word encoding scalar PROP float type `0x000D` in SimCity's parsed runtime PROP vector.
///
/// Upper 16 bits hold `sc_properties::PropType::Float` file type ID `13` (`0x000D`), while lower
/// 16 bits hold scalar flags `0x0000`, forming the combined binary record tag `0x000D_0000`.
pub const SCALAR_FLOAT_METADATA: u32 = 0x000D_0000;

/// Fixed byte width of one entry in SimCity's parsed in-memory runtime PROP vector.
///
/// Verified against retail `SimCity.exe` 32-bit structs (`id` + 16-byte inline payload + metadata).
pub const RUNTIME_PROPERTY_RECORD_BYTES: usize = 24;

/// File type ID for a Tier A inline `Bool` payload (`1` byte).
pub const TIER_A_BOOL_TYPE_ID: u16 = 1;

/// File type ID for a Tier A inline `Int32` payload (`4` bytes).
pub const TIER_A_INT32_TYPE_ID: u16 = 9;

/// File type ID for a Tier A inline `UInt32` payload (`4` bytes).
pub const TIER_A_UINT32_TYPE_ID: u16 = 10;

/// File type ID for a Tier A inline `Float` payload (`4` bytes).
pub const TIER_A_FLOAT_TYPE_ID: u16 = 13;

/// File type ID for a Tier A inline `Key` payload (`12` bytes, three `u32` words).
pub const TIER_A_KEY_TYPE_ID: u16 = 32;

/// File type ID for a Tier A inline `Vector2` payload (`8` bytes, two `f32` words).
pub const TIER_A_VECTOR2_TYPE_ID: u16 = 48;

/// File type ID for a Tier A inline `Vector3` payload (`12` bytes, three `f32` words).
pub const TIER_A_VECTOR3_TYPE_ID: u16 = 49;

/// File type ID for a Tier A inline `ColorRgb` payload (`12` bytes, three `f32` words).
pub const TIER_A_COLOR_RGB_TYPE_ID: u16 = 50;

/// File type ID for a Tier A inline `Vector4` payload (`16` bytes, four `f32` words).
pub const TIER_A_VECTOR4_TYPE_ID: u16 = 51;

/// File type ID for a Tier A inline `ColorRgba` payload (`16` bytes, four `f32` words).
pub const TIER_A_COLOR_RGBA_TYPE_ID: u16 = 52;

/// One verified 24-byte entry in SimCity's parsed in-memory PROP vector.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RuntimePropertyRecord {
    /// Property FNV-1 identifier hash (entries must be strictly ascending by `id`).
    pub id: u32,
    /// First 32-bit payload word.
    ///
    /// Stores the low byte for `Bool`, the bit pattern for `Int32`/`UInt32`/`Float`, or the first
    /// payload word of the multi-word Tier A payloads.
    pub value_bits: u32,
    /// Remaining three 32-bit words of the 16-byte inline payload union.
    ///
    /// Multi-word Tier A payloads use the leading words they need; trailing words are preserved
    /// untouched so engine bookkeeping in unused payload bytes is never disturbed.
    pub auxiliary: [u32; 3],
    /// Encoded PROP type and flags word (see [`SCALAR_FLOAT_METADATA`] and
    /// [`runtime_metadata_for_scalar`]).
    pub metadata: u32,
}

const _: () =
    assert!(std::mem::size_of::<RuntimePropertyRecord>() == RUNTIME_PROPERTY_RECORD_BYTES);

/// Typed Tier A inline scalar value stored in a [`RuntimePropertyRecord`] payload union.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RuntimeTierAValue {
    /// Inline boolean (`PropType::Bool`, first payload byte).
    Bool(bool),
    /// Inline signed 32-bit integer (`PropType::Int32`).
    Int32(i32),
    /// Inline unsigned 32-bit integer (`PropType::UInt32`).
    UInt32(u32),
    /// Inline IEEE-754 binary32 float (`PropType::Float`).
    Float(f32),
    /// Inline `EA::ResourceMan::Key` three-word payload in canonical `sc_properties::Key` order:
    /// `instance`, `type_id`, `group`.
    Key {
        /// Key instance ID word.
        instance: u32,
        /// Key resource type ID word.
        type_id: u32,
        /// Key resource group ID word.
        group: u32,
    },
    /// Inline two-component float vector (`PropType::Vector2`).
    Vector2([f32; 2]),
    /// Inline three-component float vector (`PropType::Vector3`).
    Vector3([f32; 3]),
    /// Inline RGB colour (`PropType::ColorRgb`).
    ColorRgb {
        /// Red channel.
        r: f32,
        /// Green channel.
        g: f32,
        /// Blue channel.
        b: f32,
    },
    /// Inline four-component float vector (`PropType::Vector4`).
    Vector4([f32; 4]),
    /// Inline RGBA colour (`PropType::ColorRgba`).
    ColorRgba {
        /// Red channel.
        r: f32,
        /// Green channel.
        g: f32,
        /// Blue channel.
        b: f32,
        /// Alpha channel.
        a: f32,
    },
}

impl RuntimeTierAValue {
    /// Return the `sc_properties::PropType` file type ID encoded in the record metadata word.
    pub const fn type_id(&self) -> u16 {
        match self {
            Self::Bool(_) => TIER_A_BOOL_TYPE_ID,
            Self::Int32(_) => TIER_A_INT32_TYPE_ID,
            Self::UInt32(_) => TIER_A_UINT32_TYPE_ID,
            Self::Float(_) => TIER_A_FLOAT_TYPE_ID,
            Self::Key { .. } => TIER_A_KEY_TYPE_ID,
            Self::Vector2(_) => TIER_A_VECTOR2_TYPE_ID,
            Self::Vector3(_) => TIER_A_VECTOR3_TYPE_ID,
            Self::ColorRgb { .. } => TIER_A_COLOR_RGB_TYPE_ID,
            Self::Vector4(_) => TIER_A_VECTOR4_TYPE_ID,
            Self::ColorRgba { .. } => TIER_A_COLOR_RGBA_TYPE_ID,
        }
    }

    /// Return the scalar metadata word (`flags == 0`) for this value's type.
    pub const fn metadata(&self) -> u32 {
        runtime_metadata_for_scalar(self.type_id())
    }

    /// Return `true` when every contained `f32` component is finite.
    pub fn is_finite(&self) -> bool {
        match self {
            Self::Float(value) => value.is_finite(),
            Self::Vector2(values) => values.iter().all(|value| value.is_finite()),
            Self::Vector3(values) => values.iter().all(|value| value.is_finite()),
            Self::Vector4(values) => values.iter().all(|value| value.is_finite()),
            Self::ColorRgb { r, g, b } => r.is_finite() && g.is_finite() && b.is_finite(),
            Self::ColorRgba { r, g, b, a } => {
                r.is_finite() && g.is_finite() && b.is_finite() && a.is_finite()
            }
            Self::Bool(_) | Self::Int32(_) | Self::UInt32(_) | Self::Key { .. } => true,
        }
    }
}

/// Structural validation or Tier A read/patch failure status for a runtime PROP table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeTableStatus {
    /// Entry count matches and all property IDs are strictly sorted ascending.
    Valid,
    /// Slice length differs from the container header count.
    WrongCount,
    /// Adjacent entries are out of order or contain duplicate IDs.
    NotStrictlySorted,
    /// Requested `identifier` was not present in the runtime property vector.
    PropertyMissing,
    /// Entry metadata has non-zero scalar flags or a type ID outside the Tier A set.
    NotInlineTierA,
    /// Value variant type does not match the type ID encoded in the record metadata.
    TypeMismatch,
    /// A float-valued payload contained `NaN` or an infinity.
    NonFiniteValue,
}

impl fmt::Display for RuntimeTableStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Valid => "valid runtime property table",
            Self::WrongCount => "runtime property table count mismatch",
            Self::NotStrictlySorted => "runtime property table is not strictly sorted",
            Self::PropertyMissing => "runtime property is missing",
            Self::NotInlineTierA => "runtime property is not an inline Tier A scalar",
            Self::TypeMismatch => "runtime property value type does not match its metadata",
            Self::NonFiniteValue => "runtime property float payload must be finite",
        })
    }
}

/// Outcome of attempting a bounded scalar-float edit in a runtime PROP table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeFloatPatchStatus {
    /// Target value matched `expected_value` and was updated to `replacement_value`.
    Applied,
    /// Target value already held `replacement_value`.
    AlreadyApplied,
    /// Table failed count or strict-sorting validation (see [`validate_runtime_property_table`]).
    InvalidTable,
    /// Requested `identifier` was not present in the runtime property vector.
    PropertyMissing,
    /// Entry metadata did not match [`SCALAR_FLOAT_METADATA`].
    PropertyNotFloat,
    /// Existing float bit pattern matched neither `expected_value` nor `replacement_value`.
    UnexpectedValue,
    /// Replacement float was `NaN` or infinite.
    NonFiniteValue,
}

/// Return the metadata word for an inline Tier A scalar of `type_id` with scalar flags `0`.
///
/// `metadata = (flags << 0) | ((type_id as u32) << 16)`, matching the `EA::Variant` layout at
/// record offset `+0x14`.
pub const fn runtime_metadata_for_scalar(type_id: u16) -> u32 {
    (type_id as u32) << 16
}

/// Return `true` when `metadata` is a strictly inline Tier A scalar with no flags set.
///
/// Any non-zero flag bit in the low 16 bits (`kfTypeConstruct`, `kfInvariant`, `kfDestruct`,
/// `kfConstruct`, `kfCArray`, `kfRawPointer`, `kfPointerPtr`) and every Tier B type ID
/// (`String8=18`, `String16=19`, `Text=34`, `Transform=56`, `BoundingBox=57`) is rejected.
pub const fn is_inline_tier_a(metadata: u32) -> bool {
    if metadata & 0xFFFF != 0 {
        return false;
    }
    matches!(
        (metadata >> 16) as u16,
        TIER_A_BOOL_TYPE_ID
            | TIER_A_INT32_TYPE_ID
            | TIER_A_UINT32_TYPE_ID
            | TIER_A_FLOAT_TYPE_ID
            | TIER_A_KEY_TYPE_ID
            | TIER_A_VECTOR2_TYPE_ID
            | TIER_A_VECTOR3_TYPE_ID
            | TIER_A_COLOR_RGB_TYPE_ID
            | TIER_A_VECTOR4_TYPE_ID
            | TIER_A_COLOR_RGBA_TYPE_ID
    )
}

/// Validate that `properties` has length `expected_count` and strictly ascending property IDs.
pub fn validate_runtime_property_table(
    properties: &[RuntimePropertyRecord],
    expected_count: usize,
) -> RuntimeTableStatus {
    if properties.len() != expected_count {
        return RuntimeTableStatus::WrongCount;
    }
    if !properties.is_sorted_by(|a, b| a.id < b.id) {
        return RuntimeTableStatus::NotStrictlySorted;
    }
    RuntimeTableStatus::Valid
}

/// Locate a unique entry by `identifier` in a strictly sorted [`RuntimePropertyRecord`] slice via binary search.
pub fn find_runtime_property(
    properties: &[RuntimePropertyRecord],
    identifier: u32,
) -> Option<&RuntimePropertyRecord> {
    let idx = properties
        .binary_search_by_key(&identifier, |prop| prop.id)
        .ok()?;
    properties.get(idx)
}

/// Decode the inline Tier A scalar payload from a record whose metadata passed [`is_inline_tier_a`].
fn decode_tier_a_record(
    record: &RuntimePropertyRecord,
) -> Result<RuntimeTierAValue, RuntimeTableStatus> {
    if !is_inline_tier_a(record.metadata) {
        return Err(RuntimeTableStatus::NotInlineTierA);
    }
    let type_id = (record.metadata >> 16) as u16;
    let word = |index: usize| {
        if index == 0 {
            record.value_bits
        } else {
            record.auxiliary[index - 1]
        }
    };
    let value = match type_id {
        TIER_A_BOOL_TYPE_ID => RuntimeTierAValue::Bool((record.value_bits & 0xFF) != 0),
        TIER_A_INT32_TYPE_ID => RuntimeTierAValue::Int32(record.value_bits as i32),
        TIER_A_UINT32_TYPE_ID => RuntimeTierAValue::UInt32(record.value_bits),
        TIER_A_FLOAT_TYPE_ID => RuntimeTierAValue::Float(f32::from_bits(record.value_bits)),
        TIER_A_KEY_TYPE_ID => RuntimeTierAValue::Key {
            instance: word(0),
            type_id: word(1),
            group: word(2),
        },
        TIER_A_VECTOR2_TYPE_ID => {
            RuntimeTierAValue::Vector2([f32::from_bits(word(0)), f32::from_bits(word(1))])
        }
        TIER_A_VECTOR3_TYPE_ID => RuntimeTierAValue::Vector3([
            f32::from_bits(word(0)),
            f32::from_bits(word(1)),
            f32::from_bits(word(2)),
        ]),
        TIER_A_COLOR_RGB_TYPE_ID => RuntimeTierAValue::ColorRgb {
            r: f32::from_bits(word(0)),
            g: f32::from_bits(word(1)),
            b: f32::from_bits(word(2)),
        },
        TIER_A_VECTOR4_TYPE_ID => RuntimeTierAValue::Vector4([
            f32::from_bits(word(0)),
            f32::from_bits(word(1)),
            f32::from_bits(word(2)),
            f32::from_bits(word(3)),
        ]),
        TIER_A_COLOR_RGBA_TYPE_ID => RuntimeTierAValue::ColorRgba {
            r: f32::from_bits(word(0)),
            g: f32::from_bits(word(1)),
            b: f32::from_bits(word(2)),
            a: f32::from_bits(word(3)),
        },
        _ => return Err(RuntimeTableStatus::NotInlineTierA),
    };
    Ok(value)
}

/// Write a Tier A scalar payload into a record, preserving trailing payload words for smaller types.
fn encode_tier_a_record(record: &mut RuntimePropertyRecord, value: RuntimeTierAValue) {
    let set_word = |record: &mut RuntimePropertyRecord, index: usize, word: u32| {
        if index == 0 {
            record.value_bits = word;
        } else {
            record.auxiliary[index - 1] = word;
        }
    };
    match value {
        RuntimeTierAValue::Bool(value) => record.value_bits = u32::from(value),
        RuntimeTierAValue::Int32(value) => record.value_bits = value as u32,
        RuntimeTierAValue::UInt32(value) => record.value_bits = value,
        RuntimeTierAValue::Float(value) => record.value_bits = value.to_bits(),
        RuntimeTierAValue::Key {
            instance,
            type_id,
            group,
        } => {
            set_word(record, 0, instance);
            set_word(record, 1, type_id);
            set_word(record, 2, group);
        }
        RuntimeTierAValue::Vector2(values) => {
            set_word(record, 0, values[0].to_bits());
            set_word(record, 1, values[1].to_bits());
        }
        RuntimeTierAValue::Vector3(values) => {
            set_word(record, 0, values[0].to_bits());
            set_word(record, 1, values[1].to_bits());
            set_word(record, 2, values[2].to_bits());
        }
        RuntimeTierAValue::ColorRgb { r, g, b } => {
            set_word(record, 0, r.to_bits());
            set_word(record, 1, g.to_bits());
            set_word(record, 2, b.to_bits());
        }
        RuntimeTierAValue::Vector4(values) => {
            for (index, value) in values.iter().enumerate() {
                set_word(record, index, value.to_bits());
            }
        }
        RuntimeTierAValue::ColorRgba { r, g, b, a } => {
            set_word(record, 0, r.to_bits());
            set_word(record, 1, g.to_bits());
            set_word(record, 2, b.to_bits());
            set_word(record, 3, a.to_bits());
        }
    }
}

/// Read one inline Tier A scalar property by `identifier`.
///
/// Fails with [`RuntimeTableStatus::NotStrictlySorted`] if the table is not strictly sorted,
/// [`RuntimeTableStatus::PropertyMissing`] when absent, [`RuntimeTableStatus::NotInlineTierA`]
/// when metadata carries flags or a Tier B type ID, and [`RuntimeTableStatus::TypeMismatch`] when
/// the encoded type ID is outside the Tier A set (defensive duplicate of the metadata check).
pub fn read_runtime_tier_a(
    table: &[RuntimePropertyRecord],
    identifier: u32,
) -> Result<RuntimeTierAValue, RuntimeTableStatus> {
    match validate_runtime_property_table(table, table.len()) {
        RuntimeTableStatus::Valid => {}
        status => return Err(status),
    }
    let index = table
        .binary_search_by_key(&identifier, |prop| prop.id)
        .map_err(|_| RuntimeTableStatus::PropertyMissing)?;
    decode_tier_a_record(&table[index])
}

/// Write a finite inline Tier A scalar property by `identifier` while preserving strict key order.
///
/// The record type ID must match `value.type_id()` and metadata must satisfy [`is_inline_tier_a`].
/// Non-finite `f32` components are rejected with [`RuntimeTableStatus::NonFiniteValue`].
pub fn patch_runtime_tier_a(
    table: &mut [RuntimePropertyRecord],
    identifier: u32,
    value: RuntimeTierAValue,
) -> Result<(), RuntimeTableStatus> {
    if validate_runtime_property_table(table, table.len()) != RuntimeTableStatus::Valid {
        return Err(RuntimeTableStatus::NotStrictlySorted);
    }
    let index = table
        .binary_search_by_key(&identifier, |prop| prop.id)
        .map_err(|_| RuntimeTableStatus::PropertyMissing)?;
    if !is_inline_tier_a(table[index].metadata) {
        return Err(RuntimeTableStatus::NotInlineTierA);
    }
    if (table[index].metadata >> 16) as u16 != value.type_id() {
        return Err(RuntimeTableStatus::TypeMismatch);
    }
    if !value.is_finite() {
        return Err(RuntimeTableStatus::NonFiniteValue);
    }
    encode_tier_a_record(&mut table[index], value);
    Ok(())
}

/// Decode a scalar IEEE-754 `f32` value when `identifier` exists and has [`SCALAR_FLOAT_METADATA`].
pub fn read_runtime_float(properties: &[RuntimePropertyRecord], identifier: u32) -> Option<f32> {
    match read_runtime_tier_a(properties, identifier) {
        Ok(RuntimeTierAValue::Float(value)) => Some(value),
        _ => None,
    }
}

/// Atomically verify table validity, scalar float metadata, and `expected_value` bit pattern before
/// writing `replacement_value` into the matching [`RuntimePropertyRecord`].
pub fn patch_runtime_float(
    properties: &mut [RuntimePropertyRecord],
    expected_count: usize,
    identifier: u32,
    expected_value: f32,
    replacement_value: f32,
) -> RuntimeFloatPatchStatus {
    if validate_runtime_property_table(properties, expected_count) != RuntimeTableStatus::Valid {
        return RuntimeFloatPatchStatus::InvalidTable;
    }
    let Ok(index) = properties.binary_search_by_key(&identifier, |prop| prop.id) else {
        return RuntimeFloatPatchStatus::PropertyMissing;
    };
    if properties[index].metadata != SCALAR_FLOAT_METADATA {
        return RuntimeFloatPatchStatus::PropertyNotFloat;
    }
    if !replacement_value.is_finite() {
        return RuntimeFloatPatchStatus::NonFiniteValue;
    }
    let replacement_bits = replacement_value.to_bits();
    if properties[index].value_bits == replacement_bits {
        return RuntimeFloatPatchStatus::AlreadyApplied;
    }
    if properties[index].value_bits != expected_value.to_bits() {
        return RuntimeFloatPatchStatus::UnexpectedValue;
    }
    match patch_runtime_tier_a(
        properties,
        identifier,
        RuntimeTierAValue::Float(replacement_value),
    ) {
        Ok(()) => RuntimeFloatPatchStatus::Applied,
        Err(RuntimeTableStatus::NonFiniteValue) => RuntimeFloatPatchStatus::NonFiniteValue,
        Err(RuntimeTableStatus::PropertyMissing) => RuntimeFloatPatchStatus::PropertyMissing,
        Err(RuntimeTableStatus::NotInlineTierA | RuntimeTableStatus::TypeMismatch) => {
            RuntimeFloatPatchStatus::PropertyNotFloat
        }
        Err(
            RuntimeTableStatus::WrongCount
            | RuntimeTableStatus::NotStrictlySorted
            | RuntimeTableStatus::Valid,
        ) => RuntimeFloatPatchStatus::InvalidTable,
    }
}
