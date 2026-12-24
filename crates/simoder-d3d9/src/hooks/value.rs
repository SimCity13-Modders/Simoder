#![forbid(unsafe_code)]

//! Hook value model, type coercion rules and the closed invocation fault set.
//!
//! Native seams exchange 32-bit x86 ABI values; scripts see a restricted, type-checked view of
//! the same values so that invalid mutations fail closed instead of corrupting a game call.
//! Pointer values are accepted from native code and are never constructed from script numbers:
//! raw memory access is outside the hook API contract.

use std::fmt;

use crate::hooks::targets::ReturnSpec;

/// Closed set of value shapes a qualified target argument or return may carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValueType {
    /// Signed 32-bit integer.
    I32,
    /// Unsigned 32-bit integer (also used for RE-pending opaque stack words).
    U32,
    /// IEEE-754 single precision float, passed or returned in x86 float registers/stack slots.
    F32,
    /// IEEE-754 double precision float, passed on the stack or returned in ST0.
    F64,
    /// Opaque native pointer or object handle.
    Ptr,
    /// Unsigned 64-bit integer, passed on the stack or returned in EDX:EAX.
    U64,
}

impl ValueType {
    /// Return the stable lower-case name used in diagnostics and SDK metadata.
    pub const fn name(self) -> &'static str {
        match self {
            Self::I32 => "i32",
            Self::U32 => "u32",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Ptr => "ptr",
            Self::U64 => "u64",
        }
    }

    /// Return the byte width of this value on the x86 stack.
    pub const fn stack_bytes(self) -> u16 {
        match self {
            Self::I32 | Self::U32 | Self::F32 | Self::Ptr => 4,
            Self::F64 | Self::U64 => 8,
        }
    }
}

impl fmt::Display for ValueType {
    /// Show the lower-case type name.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One typed 32-bit x86 invocation value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NativeValue {
    /// Signed 32-bit integer.
    I32(i32),
    /// Unsigned 32-bit integer.
    U32(u32),
    /// IEEE-754 single precision value.
    F32(f32),
    /// IEEE-754 double precision value.
    F64(f64),
    /// Opaque pointer value.
    Ptr(usize),
    /// Unsigned 64-bit integer.
    U64(u64),
}

impl NativeValue {
    /// Return the value's closed type tag.
    pub const fn value_type(self) -> ValueType {
        match self {
            Self::I32(_) => ValueType::I32,
            Self::U32(_) => ValueType::U32,
            Self::F32(_) => ValueType::F32,
            Self::F64(_) => ValueType::F64,
            Self::Ptr(_) => ValueType::Ptr,
            Self::U64(_) => ValueType::U64,
        }
    }

    /// Return the zero value for a type, used for fail-closed neutral returns.
    pub const fn zero(ty: ValueType) -> Self {
        match ty {
            ValueType::I32 => Self::I32(0),
            ValueType::U32 => Self::U32(0),
            ValueType::F32 => Self::F32(0.0),
            ValueType::F64 => Self::F64(0.0),
            ValueType::Ptr => Self::Ptr(0),
            ValueType::U64 => Self::U64(0),
        }
    }

    /// Validate that this value is representable as the requested type without lossy coercion.
    pub fn coerce_for(self, ty: ValueType) -> Result<Self, HookFault> {
        if self.value_type() == ty {
            Ok(self)
        } else {
            Err(HookFault::Unrepresentable(format!(
                "value of type {} cannot be used where {ty} is required",
                self.value_type()
            )))
        }
    }

    /// Convert a script number into the declared target type with fail-closed range checks.
    ///
    /// Pointer values are never constructed from script numbers; script bindings must pass back
    /// an opaque pointer value they received. Non-finite floats are rejected because game state
    /// corruption from NaN/Inf is not recoverable at this boundary.
    pub fn from_script_f64(ty: ValueType, value: f64) -> Result<Self, HookFault> {
        if !value.is_finite() {
            return Err(HookFault::Unrepresentable(
                "non-finite floating-point value is not allowed".into(),
            ));
        }
        match ty {
            ValueType::I32 => {
                if value.fract() != 0.0
                    || value < f64::from(i32::MIN)
                    || value > f64::from(i32::MAX)
                {
                    return Err(HookFault::Unrepresentable(format!(
                        "number {value} is outside the i32 range"
                    )));
                }
                Ok(Self::I32(value as i32))
            }
            ValueType::U32 => {
                if value.fract() != 0.0 || value < 0.0 || value > f64::from(u32::MAX) {
                    return Err(HookFault::Unrepresentable(format!(
                        "number {value} is outside the u32 range"
                    )));
                }
                Ok(Self::U32(value as u32))
            }
            ValueType::F32 => {
                let narrowed = value as f32;
                if !narrowed.is_finite() {
                    return Err(HookFault::Unrepresentable(format!(
                        "number {value} is outside the f32 range"
                    )));
                }
                Ok(Self::F32(narrowed))
            }
            ValueType::F64 => Ok(Self::F64(value)),
            ValueType::Ptr => Err(HookFault::Unrepresentable(
                "pointer values are opaque and cannot be constructed from script numbers".into(),
            )),
            ValueType::U64 => {
                const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
                if value.fract() != 0.0 || value < 0.0 || value > MAX_SAFE_INTEGER {
                    return Err(HookFault::Unrepresentable(format!(
                        "number {value} is outside the exact u64 script range"
                    )));
                }
                Ok(Self::U64(value as u64))
            }
        }
    }

    /// Convert the value to a script float when the representation is numeric.
    pub fn as_f64(self) -> Option<f64> {
        match self {
            Self::I32(v) => Some(f64::from(v)),
            Self::U32(v) => Some(f64::from(v)),
            Self::F32(v) => Some(f64::from(v)),
            Self::F64(v) => Some(v),
            Self::U64(v) => Some(v as f64),
            Self::Ptr(_) => None,
        }
    }
}

/// Closed set of hook callback faults.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HookFault {
    /// A callback raised an error or could not enter its language runtime.
    #[error("hook callback failed: {0}")]
    Callback(String),
    /// A callback supplied an invalid argument value or index.
    #[error("invalid hook argument: {0}")]
    InvalidArgument(String),
    /// A callback supplied an invalid replacement or missing return value.
    #[error("invalid hook return: {0}")]
    InvalidReturn(String),
    /// An override callback completed without calling next or producing a value.
    #[error("override callback produced no return value for a non-void target")]
    MissingReturn,
    /// A pre hook attempted to block a fixed loader base seam.
    #[error("block is not allowed on a fixed loader base seam")]
    BlockNotAllowed,
    /// next() was called from a pre/post callback or a base body.
    #[error("next() is only available from an override callback")]
    NextNotAllowed,
    /// Nested hook invocation depth exceeded the guarded limit.
    #[error("hook nesting depth limit exceeded")]
    DepthExceeded,
    /// The target is not present in the compiled catalogue.
    #[error("hook target is unavailable: {0}")]
    TargetUnavailable(String),
    /// A function handle no longer matches the live target revision.
    #[error("hook function handle is stale or detached")]
    StaleHandle,
    /// No original-body invoker is registered for this target.
    #[error("no original-body invoker is registered for target '{0}'")]
    NoBaseInvoker(String),
    /// A hook mutation or blocking call was invalid in the current context.
    #[error("hook operation is not allowed here: {0}")]
    NotAllowed(String),
    /// A value could not be represented without loss or violation of policy.
    #[error("hook value is not representable: {0}")]
    Unrepresentable(String),
    /// The self handle is unavailable for the target invocation.
    #[error("self handle is unavailable for this target")]
    NoSelf,
    /// A named field does not exist in the declared class layout.
    #[error("unknown self field '{0}'")]
    UnknownField(String),
    /// A field is declared read-only.
    #[error("self field '{0}' is read-only")]
    ReadOnlyField(String),
    /// The invocation chain exceeded its bounded time budget.
    #[error("hook invocation budget exceeded")]
    BudgetExceeded,
}

/// Verdict returned by one callback node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CallbackOutcome {
    /// Continue the chain; mutations and any setReturn already made are kept.
    Continue,
    /// Ask the runtime to skip the body (pre hooks only; fixed base seams refuse this).
    Block,
    /// Convenience replacement value equivalent to calling setReturn.
    Replace(NativeValue),
}

/// Return the declared value type of a return specification, or None for void.
pub const fn return_value_type(ret: ReturnSpec) -> Option<ValueType> {
    match ret {
        ReturnSpec::Void => None,
        ReturnSpec::Eax(ty) => Some(ty),
        ReturnSpec::EdxEax => Some(ValueType::U64),
        ReturnSpec::St0F32 => Some(ValueType::F32),
        ReturnSpec::St0F64 => Some(ValueType::F64),
    }
}

/// Return the fail-closed neutral replacement value for a target return specification.
pub const fn neutral_value(ret: ReturnSpec) -> Option<NativeValue> {
    match ret {
        ReturnSpec::Void => None,
        ReturnSpec::Eax(ty) => Some(NativeValue::zero(ty)),
        ReturnSpec::EdxEax => Some(NativeValue::U64(0)),
        ReturnSpec::St0F32 => Some(NativeValue::F32(0.0)),
        ReturnSpec::St0F64 => Some(NativeValue::F64(0.0)),
    }
}
