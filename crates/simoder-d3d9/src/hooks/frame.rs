#![forbid(unsafe_code)]

//! Invocation frame that binds target arguments, receiver and return value to a callback chain.
//! The frame is owned synchronously by the dispatcher for one call; argument storage is inline for
//! every catalogued target (`<= 8` declared arguments), so building or cloning a frame on the hot
//! path does not allocate.

use smallvec::SmallVec;

use crate::hooks::layout::ClassLayout;
use crate::hooks::targets::TargetDescriptor;
use crate::hooks::value::{HookFault, NativeValue, ValueType};

/// Inline argument capacity covering every catalogued hook target (the widest has six arguments).
pub const HOOK_ARG_INLINE_CAPACITY: usize = 8;

/// Positional argument list carried by a [`HookFrame`]; inline for all catalogued targets and
/// heap-backed only for a synthetic target wider than [`HOOK_ARG_INLINE_CAPACITY`].
pub type HookArgs = SmallVec<[NativeValue; HOOK_ARG_INLINE_CAPACITY]>;

/// One in-flight native invocation, mutable by callback nodes through the runtime.
#[derive(Debug, Clone)]
pub struct HookFrame {
    /// Descriptor of the target being invoked.
    pub target: &'static TargetDescriptor,
    /// Native receiver/this pointer (0 for free functions and pointer slots).
    pub this: usize,
    /// Declared argument values in stack order.
    pub args: HookArgs,
    /// Current return value seen by GetReturn and replaced by Post/Override.
    pub current_return: Option<NativeValue>,
    /// True when the current callback or body supplied the current return value.
    pub return_replaced: bool,
    /// Set by a pre hook through the context before the runtime checks block policy.
    pub block_requested: bool,
    /// Set by the runtime when a valid pre hook blocked the body.
    pub blocked: bool,
    /// True when an override callback invoked next() during its invocation.
    pub override_called_next: bool,
}

impl HookFrame {
    /// Build a frame for the target with the given receiver and positional arguments.
    ///
    /// Kept for callers that already build a `Vec`; the arguments are copied into the inline
    /// [`HookArgs`] buffer when they fit. Hot-path adapters use [`Self::from_slice`].
    pub fn new(
        target: &'static TargetDescriptor,
        this: usize,
        args: Vec<NativeValue>,
    ) -> Result<Self, HookFault> {
        Self::from_args(target, this, HookArgs::from_vec(args))
    }

    /// Build a frame from a borrowed argument slice without allocating when the arguments fit
    /// inline ([`HOOK_ARG_INLINE_CAPACITY`]), which covers every catalogued target.
    pub fn from_slice(
        target: &'static TargetDescriptor,
        this: usize,
        args: &[NativeValue],
    ) -> Result<Self, HookFault> {
        Self::from_args(target, this, HookArgs::from_slice(args))
    }

    /// Validate declared argument count/types and wrap pre-built argument storage in a frame.
    fn from_args(
        target: &'static TargetDescriptor,
        this: usize,
        args: HookArgs,
    ) -> Result<Self, HookFault> {
        if args.len() != target.signature.args.len() {
            return Err(HookFault::InvalidArgument(format!(
                "target '{}' expects {} argument(s), got {}",
                target.id,
                target.signature.args.len(),
                args.len()
            )));
        }
        for (index, (spec, value)) in target.signature.args.iter().zip(&args).enumerate() {
            value.coerce_for(spec.ty).map_err(|_| {
                HookFault::InvalidArgument(format!(
                    "argument {index} ('{}') of '{}' expects {}, got {}",
                    spec.name,
                    target.id,
                    spec.ty,
                    value.value_type()
                ))
            })?;
        }
        Ok(Self {
            target,
            this,
            args,
            current_return: None,
            return_replaced: false,
            block_requested: false,
            blocked: false,
            override_called_next: false,
        })
    }

    /// Build a frame for a receiver-less target such as the clock pointer slot.
    pub fn no_args(target: &'static TargetDescriptor, this: usize) -> Result<Self, HookFault> {
        Self::from_args(target, this, HookArgs::new())
    }

    /// Return the declared argument count.
    pub fn arg_count(&self) -> usize {
        self.target.signature.args.len()
    }

    /// Look up an argument index by its declared name.
    pub fn arg_index(&self, name: &str) -> Option<usize> {
        self.target
            .signature
            .args
            .iter()
            .position(|spec| spec.name == name)
    }

    /// Read one positional argument value.
    pub fn arg(&self, index: usize) -> Result<NativeValue, HookFault> {
        self.args.get(index).copied().ok_or_else(|| {
            HookFault::InvalidArgument(format!(
                "argument index {index} is out of range for '{}'",
                self.target.id
            ))
        })
    }

    /// Replace one argument value after checking index, access and declared type.
    pub fn set_arg(&mut self, index: usize, value: NativeValue) -> Result<(), HookFault> {
        let spec = self.target.signature.args.get(index).ok_or_else(|| {
            HookFault::InvalidArgument(format!(
                "argument index {index} is out of range for '{}'",
                self.target.id
            ))
        })?;
        if spec.access != crate::hooks::targets::ArgAccess::ReadWrite {
            return Err(HookFault::InvalidArgument(format!(
                "argument {index} ('{}') of '{}' is read-only",
                spec.name, self.target.id
            )));
        }
        let coerced = value.coerce_for(spec.ty)?;
        self.args[index] = coerced;
        Ok(())
    }

    /// Read the current return value, or None when no value has been produced.
    pub fn get_return(&self) -> Option<NativeValue> {
        self.current_return
    }

    /// Validate and set the current return value.
    pub fn set_return(&mut self, value: NativeValue) -> Result<(), HookFault> {
        let Some(expected) = self.target.return_type() else {
            return Err(HookFault::InvalidReturn(format!(
                "target '{}' has no return value",
                self.target.id
            )));
        };
        let coerced = value.coerce_for(expected).map_err(|_| {
            HookFault::InvalidReturn(format!(
                "target '{}' expects {}, got {}",
                self.target.id,
                expected,
                value.value_type()
            ))
        })?;
        self.current_return = Some(coerced);
        self.return_replaced = true;
        Ok(())
    }

    /// Set the body's return value; identical contract to [`Self::set_return`].
    pub fn set_body_return(&mut self, value: NativeValue) -> Result<(), HookFault> {
        self.set_return(value)
    }

    /// Validate and set the target's fail-closed neutral return value.
    pub fn apply_neutral_return(&mut self) {
        if let Some(value) = self.target.neutral_value() {
            self.current_return = Some(value);
            self.return_replaced = true;
        }
    }

    /// Request body blocking, refused on fixed loader base seams.
    pub fn request_block(&mut self) -> Result<(), HookFault> {
        if !self.target.allow_block {
            return Err(HookFault::BlockNotAllowed);
        }
        self.block_requested = true;
        Ok(())
    }

    /// Return the declared class layout for this target receiver, if one is available.
    pub fn self_layout(&self) -> Option<&'static ClassLayout> {
        self.target.layout
    }

    /// Read a named field from the live receiver through its declared class layout.
    pub fn get_field(&self, name: &str) -> Result<NativeValue, HookFault> {
        let layout = self.self_layout().ok_or(HookFault::NoSelf)?;
        layout.read_field(self.this, name)
    }

    /// Write a named field on the live receiver through its declared class layout.
    pub fn set_field(&mut self, name: &str, value: NativeValue) -> Result<(), HookFault> {
        let layout = self.self_layout().ok_or(HookFault::NoSelf)?;
        let value = match value {
            NativeValue::I32(_)
            | NativeValue::U32(_)
            | NativeValue::F32(_)
            | NativeValue::F64(_)
            | NativeValue::U64(_) => value,
            NativeValue::Ptr(_) => {
                return Err(HookFault::Unrepresentable(
                    "pointer self fields cannot be written from script values".into(),
                ));
            }
        };
        layout.write_field(self.this, name, value)
    }

    /// Snapshot the receiver's writable declared fields before a pre callback runs.
    ///
    /// Targets without a layout or receiver return an empty snapshot; a layout whose writable
    /// fields cannot be read fails closed so the pre callback never runs without rollback data.
    pub fn snapshot_self_fields(&self) -> Result<Vec<(u32, ValueType, NativeValue)>, HookFault> {
        let Some(layout) = self.self_layout() else {
            return Ok(Vec::new());
        };
        if self.this == 0 {
            return Ok(Vec::new());
        }
        layout.snapshot_writable_fields(self.this)
    }

    /// Restore receiver fields captured by [`Self::snapshot_self_fields`].
    pub fn restore_self_fields(
        &mut self,
        snapshot: &[(u32, ValueType, NativeValue)],
    ) -> Result<(), HookFault> {
        if snapshot.is_empty() {
            return Ok(());
        }
        let Some(layout) = self.self_layout() else {
            return Ok(());
        };
        layout.restore_fields(self.this, snapshot)
    }

    /// Return whether the target has a value-returning signature.
    pub fn returns_value(&self) -> bool {
        self.target.return_type().is_some()
    }

    /// Return the expected type of one argument.
    pub fn arg_type(&self, index: usize) -> Option<ValueType> {
        self.target.signature.args.get(index).map(|spec| spec.ty)
    }
}
