#![forbid(unsafe_code)]

//! Lua value conversion, self-field handles, callback adapter and argument-spec parsing for the
//! api.hooks v2 capability.

use std::sync::{Arc, Weak};

use mlua::{Function, Lua, MultiValue, RegistryKey, Table, Value};
use parking_lot::Mutex;

use crate::hooks::chain::{FrameHandle, HookCallback};
use crate::hooks::targets::TargetDescriptor;
use crate::hooks::types::{HookKind, HookRecord};
use crate::hooks::value::{CallbackOutcome, HookFault, NativeValue, ValueType};

/// Build a Lua runtime error from any displayable message.
pub(super) fn runtime_error(message: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(message.to_string())
}

/// Project one immutable hook record into a frozen Lua table.
pub(super) fn hook_record_table(lua: &Lua, record: &HookRecord) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("id", record.id.as_u64())?;
    table.set("seam", record.seam.to_string())?;
    table.set(
        "target",
        record.target.map(|target| target.as_str().to_owned()),
    )?;
    table.set("kind", record.kind.to_string())?;
    table.set("key", record.key.as_str())?;
    table.set("priority", record.priority)?;
    table.set("order", record.order)?;
    table.set("owner", record.owner.mod_id.as_str())?;
    table.set("generation", record.owner.generation)?;
    table.set("origin", record.owner.origin.to_string())?;
    table.set("state", record.state.to_string())?;
    table.set("active", record.active)?;
    table.set_readonly(true);
    Ok(table)
}

/// Project one target descriptor and its ABI/layout metadata into a frozen Lua table.
pub(super) fn target_table(lua: &Lua, target: &'static TargetDescriptor) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("id", target.id.as_str())?;
    let aliases = lua.create_table()?;
    for (index, alias) in target.aliases.iter().enumerate() {
        aliases.set(index + 1, *alias)?;
    }
    aliases.set_readonly(true);
    table.set("aliases", aliases)?;
    table.set("domain", target.domain)?;
    table.set("class", target.class_name.map(|name| name.to_owned()))?;
    table.set("method", target.method_name)?;
    table.set("seam", target.seam.to_string())?;
    table.set("installKind", target.install_kind.to_string())?;
    table.set(
        "availability",
        format!("{:?}", target.availability).to_lowercase(),
    )?;
    table.set(
        "basePolicy",
        format!("{:?}", target.base_policy).to_lowercase(),
    )?;
    table.set("convention", target.signature.convention.name())?;
    table.set("allowBlock", target.allow_block)?;
    table.set("return", target.signature.ret.name())?;
    table.set("stackPop", target.signature.stack_pop)?;
    table.set("note", target.note)?;
    let args = lua.create_table()?;
    for (index, arg) in target.signature.args.iter().enumerate() {
        let entry = lua.create_table()?;
        entry.set("name", arg.name)?;
        entry.set("type", arg.ty.name())?;
        entry.set("access", arg.access.name())?;
        entry.set("rePending", arg.re_pending)?;
        entry.set_readonly(true);
        args.set(index + 1, entry)?;
    }
    args.set_readonly(true);
    table.set("args", args)?;
    if let Some(layout) = target.layout {
        let fields = lua.create_table()?;
        for (index, field) in layout.fields.iter().enumerate() {
            let entry = lua.create_table()?;
            entry.set("name", field.name)?;
            entry.set("offset", field.offset)?;
            entry.set("type", field.ty.name())?;
            entry.set(
                "access",
                match field.access {
                    crate::hooks::layout::FieldAccess::ReadOnly => "ro",
                    crate::hooks::layout::FieldAccess::ReadWrite => "rw",
                },
            )?;
            entry.set_readonly(true);
            fields.set(index + 1, entry)?;
        }
        fields.set_readonly(true);
        table.set("fields", fields)?;
        table.set("layoutClass", layout.class_name)?;
    }
    table.set_readonly(true);
    Ok(table)
}

/// Lua callback bound to a live hook node.
struct LuauHookCallback {
    lua: Weak<Mutex<Lua>>,
    key: RegistryKey,
}

impl HookCallback for LuauHookCallback {
    /// Invoke the stored Lua function with per-thread hook helpers available.
    fn invoke(
        &self,
        kind: HookKind,
        ctx: &mut crate::hooks::HookContext,
    ) -> Result<CallbackOutcome, HookFault> {
        let _ = kind;
        let lua_arc = self
            .lua
            .upgrade()
            .ok_or_else(|| HookFault::Callback("owning Luau VM retired".into()))?;
        let lua = lua_arc.try_lock().ok_or_else(|| {
            HookFault::Callback(
                "Luau VM is busy; script hook callback skipped (fail-closed)".into(),
            )
        })?;
        let func: Function = lua
            .registry_value(&self.key)
            .map_err(|error| HookFault::Callback(error.to_string()))?;
        let handle = ctx.handle();
        let self_value = if ctx.target().layout.is_some()
            || ctx.this() != 0
            || ctx.target().signature.has_implicit_this
        {
            make_self_value(&lua, &handle)
                .map_err(|error| HookFault::Callback(error.to_string()))?
        } else {
            Value::Nil
        };
        let mut call_args = MultiValue::new();
        call_args.push_back(self_value);
        for index in 0..ctx.arg_count() {
            let value = ctx
                .get_arg(index)
                .map_err(|error| HookFault::Callback(error.to_string()))?;
            call_args.push_back(
                native_to_lua(&lua, value)
                    .map_err(|error| HookFault::Callback(error.to_string()))?,
            );
        }
        let returned: MultiValue = func
            .call(call_args)
            .map_err(|error| HookFault::Callback(error.to_string()))?;
        let first = returned
            .into_iter()
            .find(|value| !matches!(value, Value::Nil));
        let Some(value) = first else {
            return Ok(CallbackOutcome::Continue);
        };
        let Some(expected) = ctx.target().return_type() else {
            return Ok(CallbackOutcome::Continue);
        };
        let native = lua_to_native(&value, expected).map_err(HookFault::InvalidReturn)?;
        ctx.set_return(native)
            .map_err(|error| HookFault::InvalidReturn(error.to_string()))?;
        Ok(CallbackOutcome::Continue)
    }
}

/// Convert one typed native value to its script representation.
pub(super) fn native_to_lua(lua: &Lua, value: NativeValue) -> mlua::Result<Value> {
    Ok(match value {
        NativeValue::I32(v) => Value::Integer(v as mlua::Integer),
        NativeValue::U32(v) => {
            if v <= i32::MAX as u32 {
                Value::Integer(v as mlua::Integer)
            } else {
                Value::Number(f64::from(v))
            }
        }
        NativeValue::F32(v) => Value::Number(f64::from(v)),
        NativeValue::F64(v) => Value::Number(v),
        NativeValue::U64(v) => {
            if v <= 9_007_199_254_740_991 {
                Value::Number(v as f64)
            } else {
                let table = lua.create_table()?;
                table.set("low", (v & 0xFFFF_FFFF) as u32)?;
                table.set("high", (v >> 32) as u32)?;
                table.set_readonly(true);
                Value::Table(table)
            }
        }
        // Pointers are opaque: expose a read-only marker table, never a numeric address that a
        // script could pass into another native call or use as a `this` value.
        NativeValue::Ptr(_) => {
            let table = lua.create_table()?;
            table.set("type", "ptr")?;
            table.set_readonly(true);
            Value::Table(table)
        }
    })
}

/// Convert one script value to the declared native type with fail-closed range checks.
pub(super) fn lua_to_native(value: &Value, ty: ValueType) -> Result<NativeValue, String> {
    match value {
        Value::Integer(number) => {
            NativeValue::from_script_f64(ty, *number as f64).map_err(|error| error.to_string())
        }
        Value::Number(number) => {
            NativeValue::from_script_f64(ty, *number).map_err(|error| error.to_string())
        }
        Value::Table(table) if ty == ValueType::U64 => {
            let low: u32 = table
                .get("low")
                .map_err(|error| format!("invalid u64 low field: {error}"))?;
            let high: u32 = table
                .get("high")
                .map_err(|error| format!("invalid u64 high field: {error}"))?;
            Ok(NativeValue::U64((u64::from(high) << 32) | u64::from(low)))
        }
        Value::Table(_) if ty == ValueType::Ptr => {
            Err("pointer values are opaque and cannot be passed from scripts".into())
        }
        other => Err(format!(
            "expected a numeric value for {ty}, got {}",
            other.type_name()
        )),
    }
}

/// Raw table key carrying the invocation-scoped self token used by `GetFunction`.
pub(super) const LIVE_SELF_TOKEN_KEY: &str = "__simoder_live_self";

/// Build the Lua self handle exposing verified named fields and field methods.
fn make_self_value(lua: &Lua, handle: &FrameHandle) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    let token = handle.live_self_token().map_err(runtime_error)?;
    table.set(LIVE_SELF_TOKEN_KEY, token.to_string())?;
    let get_handle = handle.clone();
    table.set(
        "getField",
        lua.create_function(move |lua, name: String| {
            let value = get_handle.get_field(&name).map_err(runtime_error)?;
            native_to_lua(lua, value)
        })?,
    )?;
    let set_handle = handle.clone();
    table.set(
        "setField",
        lua.create_function(move |_, (name, value): (String, Value)| {
            let target = set_handle.target();
            let Some(layout) = target.layout else {
                return Err(runtime_error("self handle has no declared field layout"));
            };
            let Some(field) = layout.field(&name) else {
                return Err(runtime_error(format!("unknown self field '{name}'")));
            };
            let native = lua_to_native(&value, field.ty).map_err(runtime_error)?;
            set_handle.set_field(&name, native).map_err(runtime_error)
        })?,
    )?;
    let meta = lua.create_table()?;
    let index_handle = handle.clone();
    meta.set(
        "__index",
        lua.create_function(move |lua, (_self_table, key): (Table, Value)| {
            let Value::String(name) = key else {
                return Ok(Value::Nil);
            };
            let name = name.to_str()?.to_string();
            let target = index_handle.target();
            let Some(layout) = target.layout else {
                return Ok(Value::Nil);
            };
            if layout.field(&name).is_none() {
                return Ok(Value::Nil);
            }
            let value = index_handle.get_field(&name).map_err(runtime_error)?;
            native_to_lua(lua, value)
        })?,
    )?;
    let newindex_handle = handle.clone();
    meta.set(
        "__newindex",
        lua.create_function(move |_, (_self_table, key, value): (Table, Value, Value)| {
            let Value::String(name) = key else {
                return Err(runtime_error("self field name must be a string"));
            };
            let name = name.to_str()?.to_string();
            let target = newindex_handle.target();
            let Some(layout) = target.layout else {
                return Err(runtime_error("self handle has no declared field layout"));
            };
            let Some(field) = layout.field(&name) else {
                return Err(runtime_error(format!("unknown self field '{name}'")));
            };
            let native = lua_to_native(&value, field.ty).map_err(runtime_error)?;
            newindex_handle
                .set_field(&name, native)
                .map_err(runtime_error)
        })?,
    )?;
    table.set_metatable(Some(meta))?;
    Ok(Value::Table(table))
}

/// Return the innermost active callback frame or a Lua error outside a callback.
pub(super) fn active_frame() -> mlua::Result<FrameHandle> {
    crate::hooks::current_frame()
        .ok_or_else(|| runtime_error("hook helper called outside an active hook callback"))
}

/// Resolve a 1-based index or declared argument name to a zero-based argument index.
pub(super) fn resolve_arg_index(handle: &FrameHandle, key: Value) -> mlua::Result<usize> {
    match key {
        Value::String(name) => {
            let name = name.to_str()?.to_string();
            handle
                .arg_index(&name)
                .ok_or_else(|| runtime_error(format!("unknown hook argument '{name}'")))
        }
        Value::Integer(index) => {
            if index < 1 || (index as usize) > handle.arg_count() {
                return Err(runtime_error(format!(
                    "hook argument index {index} is out of range (1..={})",
                    handle.arg_count()
                )));
            }
            Ok(index as usize - 1)
        }
        Value::Number(number) => {
            let index = number as i64;
            if number.fract() != 0.0 || index < 1 || (index as usize) > handle.arg_count() {
                return Err(runtime_error(format!(
                    "hook argument index {number} is out of range (1..={})",
                    handle.arg_count()
                )));
            }
            Ok(index as usize - 1)
        }
        other => Err(runtime_error(format!(
            "hook argument selector must be a name or 1-based index, got {}",
            other.type_name()
        ))),
    }
}

/// Parse one script-supplied priority number with strict integer and range checks.
#[allow(clippy::useless_conversion)]
fn parse_priority_number(value: &Value) -> mlua::Result<i32> {
    match value {
        Value::Integer(number) => i32::try_from(*number)
            .map_err(|_| runtime_error(format!("hook priority {number} is outside the i32 range"))),
        Value::Number(number) => {
            if number.fract() != 0.0
                || *number < f64::from(i32::MIN)
                || *number > f64::from(i32::MAX)
            {
                return Err(runtime_error(format!(
                    "hook priority {number} must be an integer inside the i32 range"
                )));
            }
            Ok(*number as i32)
        }
        other => Err(runtime_error(format!(
            "hook priority must be an integer, got {}",
            other.type_name()
        ))),
    }
}

/// Parse target, optional key, callback, optional priority and optional option table arguments.
///
/// Positional arguments are `(target, key?, fn?, priority?, opts?)` in any order, with one
/// optional `opts` table carrying only `key` and `priority`. Malformed values, unknown option
/// keys and duplicate key/priority specifications are rejected instead of silently defaulting, so
/// a typo cannot overwrite another registration under the default key.
pub(super) fn parse_registration(
    args: MultiValue,
    default_key: &'static str,
) -> mlua::Result<(String, String, Option<Function>, i32)> {
    let values: Vec<Value> = args.into_iter().collect();
    let Some(Value::String(target)) = values.first() else {
        return Err(runtime_error(
            "first argument must be the target or legacy seam name",
        ));
    };
    let target = target.to_str()?.to_string();
    let mut key: Option<String> = None;
    let mut func: Option<Function> = None;
    let mut opts: Option<Table> = None;
    let mut priority: Option<i32> = None;
    for value in values.into_iter().skip(1) {
        match value {
            Value::String(text) if key.is_none() => {
                key = Some(text.to_str()?.to_string());
            }
            Value::Function(callback) if func.is_none() => func = Some(callback),
            Value::Table(table) if opts.is_none() => opts = Some(table),
            value @ (Value::Integer(_) | Value::Number(_)) if priority.is_none() => {
                priority = Some(parse_priority_number(&value)?);
            }
            other => {
                return Err(runtime_error(format!(
                    "unexpected or duplicate hook registration argument of type {}",
                    other.type_name()
                )));
            }
        }
    }
    if let Some(table) = &opts {
        for pair in table.pairs::<Value, Value>() {
            let (raw_key, raw_value) = pair?;
            let option = match raw_key {
                Value::String(name) => name.to_str()?.to_string(),
                other => {
                    return Err(runtime_error(format!(
                        "hook option names must be strings, got {}",
                        other.type_name()
                    )));
                }
            };
            match option.as_str() {
                "priority" => {
                    if priority.is_some() {
                        return Err(runtime_error("hook priority was supplied more than once"));
                    }
                    priority = Some(parse_priority_number(&raw_value)?);
                }
                "key" => {
                    if key.is_some() {
                        return Err(runtime_error("hook key was supplied more than once"));
                    }
                    let Value::String(text) = raw_value else {
                        return Err(runtime_error("hook option 'key' must be a string"));
                    };
                    key = Some(text.to_str()?.to_string());
                }
                unknown => {
                    return Err(runtime_error(format!(
                        "unknown hook registration option '{unknown}' (expected 'key' or 'priority')"
                    )));
                }
            }
        }
    }
    Ok((
        target,
        key.unwrap_or_else(|| default_key.to_owned()),
        func,
        priority.unwrap_or(0),
    ))
}

/// Wrap a Lua callback in the host callback adapter for a live VM, or None for staging.
pub(super) fn make_live_callback(
    lua: &Lua,
    live_lua: &Option<Weak<Mutex<Lua>>>,
    handler: Option<Function>,
) -> mlua::Result<Option<Arc<dyn HookCallback>>> {
    match (live_lua, handler) {
        (Some(lua_weak), Some(function)) => {
            let key = lua.create_registry_value(function)?;
            Ok(Some(Arc::new(LuauHookCallback {
                lua: lua_weak.clone(),
                key,
            })))
        }
        _ => Ok(None),
    }
}
