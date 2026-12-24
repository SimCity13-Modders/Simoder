#![forbid(unsafe_code)]

//! Frozen, read-only `api.symbols` table exposed to every sandboxed `Simoder-Base` Luau mod.
//!
//! Canonical symbol metadata is public, non-sensitive dictionary information, so this table is
//! always present and requires no mod capability. The implementation delegates completely to
//! `simoder_scripting::vm::symbols` so `api.symbols` and `simoder.symbols` stay identical.

use mlua::{Lua, Table};

/// Build the frozen read-only `api.symbols` table for one mod generation.
pub(super) fn build_symbols_api(lua: &Lua) -> mlua::Result<Table> {
    simoder_scripting::vm::symbols::build_luau_symbols_table(lua)
}
