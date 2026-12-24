#![allow(unsafe_code)]

//! Verified class field metadata and bounded named-field access for self handles.
//!
//! Layouts are authored only from recovered, build-pinned offsets. Raw offset access is not
//! exposed through the hook API; only fields listed in a descriptor can be read or written. Instance
//! size is recorded when known, but partial layouts remain usable for the verified fields they
//! declare. Pointer arguments or self objects outside a declared layout fail closed.

use crate::hooks::value::{HookFault, NativeValue, ValueType};

/// Access level of one declared class field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldAccess {
    /// Read-only metadata; writes are refused.
    ReadOnly,
    /// Readable and writable through the self handle.
    ReadWrite,
}

/// One verified class field at a fixed offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldSpec {
    /// Stable field name exposed to callbacks.
    pub name: &'static str,
    /// Byte offset from the object pointer.
    pub offset: u32,
    /// Value shape stored at the offset.
    pub ty: ValueType,
    /// Whether callbacks may write the field.
    pub access: FieldAccess,
}

/// Verified class field table for one native object type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClassLayout {
    /// Native class name used in diagnostics and target metadata.
    pub class_name: &'static str,
    /// Pinned module build hashes whose offsets this layout was verified against.
    pub builds: &'static [&'static str],
    /// Known instance extent; None disables any whole-object bounds claim.
    pub size: Option<u32>,
    /// Verified fields exposed by name.
    pub fields: &'static [FieldSpec],
}

impl ClassLayout {
    /// Look up one declared field by its exact name.
    pub fn field(&self, name: &str) -> Option<&'static FieldSpec> {
        self.fields.iter().find(|field| field.name == name)
    }

    /// Read a declared field from a live object pointer.
    pub fn read_field(&self, object: usize, name: &str) -> Result<NativeValue, HookFault> {
        if object == 0 {
            return Err(HookFault::NoSelf);
        }
        let field = self
            .field(name)
            .ok_or_else(|| HookFault::UnknownField(name.to_owned()))?;
        self.validate_bounds(field)?;
        // SAFETY: object is the invocation's live receiver; the field offset is a verified
        // build-pinned constant and the read uses unaligned access for the field width.
        unsafe { read_typed(object, field.offset, field.ty) }
    }

    /// Write a declared field on a live object pointer after access and type validation.
    pub fn write_field(
        &self,
        object: usize,
        name: &str,
        value: NativeValue,
    ) -> Result<(), HookFault> {
        if object == 0 {
            return Err(HookFault::NoSelf);
        }
        let field = self
            .field(name)
            .ok_or_else(|| HookFault::UnknownField(name.to_owned()))?;
        if field.access != FieldAccess::ReadWrite {
            return Err(HookFault::ReadOnlyField(name.to_owned()));
        }
        let value = value.coerce_for(field.ty)?;
        self.validate_bounds(field)?;
        // SAFETY: object is the invocation's live receiver; the field offset is a verified
        // build-pinned constant and the write uses unaligned access for the field width.
        unsafe { write_typed(object, field.offset, value) }
    }

    /// Snapshot every writable declared field on a live receiver for pre-callback rollback.
    ///
    /// Only fixed-width non-pointer fields are writable through the self handle; the returned
    /// values are restored by [`Self::restore_fields`] if the pre callback faults or is refused.
    /// An unreadable receiver or writable pointer field fails closed instead of allowing a
    /// mutation that cannot be rolled back.
    pub fn snapshot_writable_fields(
        &self,
        object: usize,
    ) -> Result<Vec<(u32, ValueType, NativeValue)>, HookFault> {
        if object == 0 {
            return Err(HookFault::NoSelf);
        }
        let mut snapshot = Vec::new();
        for field in self.fields {
            if field.access != FieldAccess::ReadWrite {
                continue;
            }
            self.validate_bounds(field)?;
            // SAFETY: object is the invocation's live receiver; the field offset is a verified
            // build-pinned constant and the read uses unaligned access for the field width.
            let value = unsafe { read_typed(object, field.offset, field.ty)? };
            snapshot.push((field.offset, field.ty, value));
        }
        Ok(snapshot)
    }

    /// Restore writable fields captured by [`Self::snapshot_writable_fields`].
    ///
    /// The receiver and offsets come from the same frame snapshot, so restoring is best-effort
    /// only for the raw write itself; callers keep the original fault as the outcome.
    pub fn restore_fields(
        &self,
        object: usize,
        snapshot: &[(u32, ValueType, NativeValue)],
    ) -> Result<(), HookFault> {
        if object == 0 {
            return Err(HookFault::NoSelf);
        }
        for (offset, ty, value) in snapshot {
            let value = value.coerce_for(*ty)?;
            // SAFETY: the snapshot was read from the same live receiver and verified offsets for
            // this layout; the write uses unaligned access for the field width.
            unsafe { write_typed(object, *offset, value)? };
        }
        Ok(())
    }

    /// Ensure the field lies inside the verified instance extent when one is declared.
    fn validate_bounds(&self, field: &FieldSpec) -> Result<(), HookFault> {
        let end = u64::from(field.offset) + u64::from(field.ty.stack_bytes());
        if let Some(size) = self.size
            && end > u64::from(size)
        {
            return Err(HookFault::Unrepresentable(format!(
                "field '{}' at +0x{:X} lies past the verified instance size 0x{size:X}",
                field.name, field.offset
            )));
        }
        Ok(())
    }
}

/// Read one typed value at base + offset with unaligned access.
///
/// # Safety
///
/// The base pointer must point to a readable live object and the offset must be a verified field
/// offset for its class. Callers inside this module validate the receiver and field metadata.
// SAFETY: Caller guarantees `base` is a readable live object and `offset` is a verified field offset for its class; reads use the matching `ValueType` layout.
unsafe fn read_typed(base: usize, offset: u32, ty: ValueType) -> Result<NativeValue, HookFault> {
    let addr = base.wrapping_add(offset as usize);
    match ty {
        ValueType::I32 => {
            // SAFETY: Caller guarantees a readable 4-byte field at addr.
            Ok(NativeValue::I32(unsafe {
                (addr as *const i32).read_unaligned()
            }))
        }
        ValueType::U32 => {
            // SAFETY: Caller guarantees a readable 4-byte field at addr.
            Ok(NativeValue::U32(unsafe {
                (addr as *const u32).read_unaligned()
            }))
        }
        ValueType::F32 => {
            // SAFETY: Caller guarantees a readable 4-byte field at addr.
            Ok(NativeValue::F32(unsafe {
                (addr as *const f32).read_unaligned()
            }))
        }
        ValueType::F64 => {
            // SAFETY: Caller guarantees a readable 8-byte field at addr.
            Ok(NativeValue::F64(unsafe {
                (addr as *const f64).read_unaligned()
            }))
        }
        ValueType::U64 => {
            // SAFETY: Caller guarantees a readable 8-byte field at addr.
            Ok(NativeValue::U64(unsafe {
                (addr as *const u64).read_unaligned()
            }))
        }
        ValueType::Ptr => Err(HookFault::Unrepresentable(
            "pointer fields are not exposed as numeric values".into(),
        )),
    }
}

/// Write one typed value at base + offset with unaligned access.
///
/// # Safety
///
/// The base pointer must point to a writable live object and the offset must be a verified field
/// offset for its class. Callers validate access, bounds and coercion before writing.
// SAFETY: Caller guarantees `base` is a writable live object and `offset` is a verified field offset for its class; writes use the matching `ValueType` layout.
unsafe fn write_typed(base: usize, offset: u32, value: NativeValue) -> Result<(), HookFault> {
    let addr = base.wrapping_add(offset as usize);
    match value {
        NativeValue::I32(v) => {
            // SAFETY: Caller guarantees a writable 4-byte field at addr.
            unsafe { (addr as *mut i32).write_unaligned(v) };
        }
        NativeValue::U32(v) => {
            // SAFETY: Caller guarantees a writable 4-byte field at addr.
            unsafe { (addr as *mut u32).write_unaligned(v) };
        }
        NativeValue::F32(v) => {
            // SAFETY: Caller guarantees a writable 4-byte field at addr.
            unsafe { (addr as *mut f32).write_unaligned(v) };
        }
        NativeValue::F64(v) => {
            // SAFETY: Caller guarantees a writable 8-byte field at addr.
            unsafe { (addr as *mut f64).write_unaligned(v) };
        }
        NativeValue::U64(v) => {
            // SAFETY: Caller guarantees a writable 8-byte field at addr.
            unsafe { (addr as *mut u64).write_unaligned(v) };
        }
        NativeValue::Ptr(_) => {
            return Err(HookFault::Unrepresentable(
                "pointer fields cannot be written from script values".into(),
            ));
        }
    }
    Ok(())
}

/// Verified cZoningGrid fields recovered for the retail 10.3.6.0 build.
///
/// Only the fields with direct evidence from RemoveParcel/PointQuery/Shutdown are listed; the
/// inline chunk array and unplaced-parcel structure are not exposed as flat fields.
pub static ZONING_GRID_LAYOUT: ClassLayout = ClassLayout {
    class_name: "cZoningGrid",
    builds: &[simoder_scripting::RETAIL_SIMCITY_EXE_SHA256],
    size: None,
    fields: &[
        FieldSpec {
            name: "originX",
            offset: 0x708,
            ty: ValueType::F32,
            access: FieldAccess::ReadWrite,
        },
        FieldSpec {
            name: "originZ",
            offset: 0x70C,
            ty: ValueType::F32,
            access: FieldAccess::ReadWrite,
        },
        FieldSpec {
            name: "cellSize",
            offset: 0x718,
            ty: ValueType::F32,
            access: FieldAccess::ReadWrite,
        },
    ],
};

/// Verified partial cLotParcel fields recovered for the retail 10.3.6.0 build.
///
/// The parcel's four corner words are corner indices (not world positions); chunkId and slot are
/// maintained by the loader's cZoningGrid dispatch and should be treated as loader-owned when an
/// external grid owns the instance.
pub static LOT_PARCEL_LAYOUT: ClassLayout = ClassLayout {
    class_name: "cLotParcel",
    builds: &[simoder_scripting::RETAIL_SIMCITY_EXE_SHA256],
    size: None,
    fields: &[
        FieldSpec {
            name: "corner0",
            offset: 0x00,
            ty: ValueType::I32,
            access: FieldAccess::ReadWrite,
        },
        FieldSpec {
            name: "corner1",
            offset: 0x04,
            ty: ValueType::I32,
            access: FieldAccess::ReadWrite,
        },
        FieldSpec {
            name: "corner2",
            offset: 0x08,
            ty: ValueType::I32,
            access: FieldAccess::ReadWrite,
        },
        FieldSpec {
            name: "corner3",
            offset: 0x0C,
            ty: ValueType::I32,
            access: FieldAccess::ReadWrite,
        },
        FieldSpec {
            name: "elementId",
            offset: 0x10,
            ty: ValueType::U32,
            access: FieldAccess::ReadWrite,
        },
        FieldSpec {
            name: "chunkId",
            offset: 0x44,
            ty: ValueType::I32,
            access: FieldAccess::ReadWrite,
        },
        FieldSpec {
            name: "slot",
            offset: 0x48,
            ty: ValueType::I32,
            access: FieldAccess::ReadWrite,
        },
    ],
};
