#![forbid(unsafe_code)]

//! Shared conversions between the loader hook registry and the language/native seam-hook
//! contracts: target descriptors, frozen hook records, ordered inspections and typed values.

use simoder_scripting::native_hooks::{
    SeamArgInfo, SeamFieldInfo, SeamHookRecord, SeamHookValue, SeamTargetInfo, SeamTargetInspection,
};

use crate::hooks::{
    FieldAccess, HookRecord, NativeValue, TargetDescriptor, TargetInspection, ValueType,
};

/// Project one compiled target descriptor into the language-neutral metadata DTO.
pub(crate) fn target_info(target: &'static TargetDescriptor) -> SeamTargetInfo {
    let args = target
        .signature
        .args
        .iter()
        .map(|arg| SeamArgInfo {
            name: arg.name.to_owned(),
            ty: arg.ty.name().to_owned(),
            access: arg.access.name().to_owned(),
            re_pending: arg.re_pending,
        })
        .collect();
    let (layout_class, fields) = match target.layout {
        Some(layout) => (
            Some(layout.class_name.to_owned()),
            Some(
                layout
                    .fields
                    .iter()
                    .map(|field| SeamFieldInfo {
                        name: field.name.to_owned(),
                        offset: field.offset,
                        ty: field.ty.name().to_owned(),
                        access: match field.access {
                            FieldAccess::ReadOnly => "ro",
                            FieldAccess::ReadWrite => "rw",
                        }
                        .to_owned(),
                    })
                    .collect(),
            ),
        ),
        None => (None, None),
    };
    SeamTargetInfo {
        id: target.id.as_str().to_owned(),
        aliases: target
            .aliases
            .iter()
            .map(|alias| (*alias).to_owned())
            .collect(),
        domain: target.domain.to_owned(),
        class: target.class_name.map(str::to_owned),
        method: target.method_name.to_owned(),
        seam: target.seam.to_string(),
        install_kind: target.install_kind.to_string(),
        availability: format!("{:?}", target.availability).to_lowercase(),
        base_policy: format!("{:?}", target.base_policy).to_lowercase(),
        convention: target.signature.convention.name().to_owned(),
        allow_block: target.allow_block,
        has_implicit_this: target.signature.has_implicit_this,
        return_type: target.signature.ret.name().to_owned(),
        stack_pop: target.signature.stack_pop,
        note: target.note.to_owned(),
        args,
        layout_class,
        fields,
    }
}

/// Project one frozen registry record into the language-neutral DTO.
pub(crate) fn hook_record(record: &HookRecord) -> SeamHookRecord {
    SeamHookRecord {
        id: record.id.as_u64(),
        target: record.target.map(|target| target.as_str().to_owned()),
        seam: record.seam.to_string(),
        kind: record.kind.to_string(),
        key: record.key.clone(),
        priority: record.priority,
        order: record.order,
        owner: record.owner.mod_id.clone(),
        generation: record.owner.generation,
        origin: record.owner.origin.to_string(),
        state: record.state.to_string(),
        active: record.active,
    }
}

/// Project one ordered target inspection into the language-neutral DTO.
pub(crate) fn target_inspection(
    target: &'static TargetDescriptor,
    inspection: &TargetInspection,
) -> SeamTargetInspection {
    SeamTargetInspection {
        target: target.id.as_str().to_owned(),
        winner: inspection.winner.map(|id| id.as_u64()),
        pre: inspection.pre.iter().map(hook_record).collect(),
        post: inspection.post.iter().map(hook_record).collect(),
        overrides: inspection.overrides.iter().map(hook_record).collect(),
        data: inspection.data.iter().map(hook_record).collect(),
        base: inspection.base.as_ref().map(hook_record),
    }
}

/// Convert a typed native value into the neutral seam value.
pub(crate) fn native_to_seam(value: NativeValue) -> SeamHookValue {
    match value {
        NativeValue::I32(v) => SeamHookValue::I32(v),
        NativeValue::U32(v) => SeamHookValue::U32(v),
        NativeValue::F32(v) => SeamHookValue::F32(v),
        NativeValue::F64(v) => SeamHookValue::F64(v),
        NativeValue::U64(v) => SeamHookValue::U64(v),
        NativeValue::Ptr(v) => SeamHookValue::Ptr(v as u64),
    }
}

/// Coerce a script-supplied seam value into `expected` using the same fail-closed rules as Luau.
///
/// Pointer values are never constructed from script numbers; only an opaque pointer value
/// observed through this API can be passed back for a pointer-typed slot. Non-finite numbers
/// are rejected.
pub(crate) fn seam_to_native(
    value: SeamHookValue,
    expected: ValueType,
) -> Result<NativeValue, String> {
    match value {
        SeamHookValue::Ptr(bits) => {
            if expected == ValueType::Ptr {
                Ok(NativeValue::Ptr(bits as usize))
            } else {
                Err(format!(
                    "pointer value cannot be used where {expected} is required"
                ))
            }
        }
        SeamHookValue::U64(bits) if expected == ValueType::U64 => Ok(NativeValue::U64(bits)),
        SeamHookValue::U64(bits) => {
            NativeValue::from_script_f64(expected, bits as f64).map_err(|error| error.to_string())
        }
        other => {
            let number = other
                .as_f64()
                .ok_or_else(|| format!("value cannot be represented as {expected}"))?;
            NativeValue::from_script_f64(expected, number).map_err(|error| error.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seam_conversion_rejects_pointer_numbers_and_non_finite_values() {
        assert_eq!(
            seam_to_native(SeamHookValue::Ptr(0x2000), ValueType::Ptr),
            Ok(NativeValue::Ptr(0x2000))
        );
        assert!(seam_to_native(SeamHookValue::F64(0x2000 as f64), ValueType::Ptr).is_err());
        assert!(seam_to_native(SeamHookValue::F64(f64::NAN), ValueType::F64).is_err());
        assert_eq!(
            seam_to_native(SeamHookValue::F64(7.0), ValueType::I32),
            Ok(NativeValue::I32(7))
        );
        assert_eq!(
            seam_to_native(SeamHookValue::U64(u64::MAX), ValueType::U64),
            Ok(NativeValue::U64(u64::MAX))
        );
        assert!(seam_to_native(SeamHookValue::U64(1 << 40), ValueType::I32).is_err());
    }

    #[test]
    fn target_descriptor_projection_matches_catalogue_metadata() {
        let target = crate::hooks::target_descriptor(crate::hooks::targets::ids::ZONING_GRID_INIT)
            .expect("catalogue target");
        let info = target_info(target);
        assert_eq!(info.id, "cZoningGrid.Init");
        assert_eq!(info.base_policy, "fixedbase");
        assert_eq!(info.convention, "thiscall");
        assert!(info.has_implicit_this);
        assert_eq!(info.args.len(), 5);
        assert_eq!(info.layout_class.as_deref(), Some("cZoningGrid"));
        assert!(
            info.fields
                .as_ref()
                .is_some_and(|fields| fields.iter().any(|field| field.name == "originX"))
        );
    }
}
