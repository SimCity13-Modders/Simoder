//! Host-owned generational proxy arena shared by the scheduler's cross-mod host.

use std::collections::BTreeMap;

use serde_json::Value as JsonValue;
use slotmap::SlotMap;

use crate::config::MAX_PROXY_GRAPH_NODES;
use crate::hooks::{HookValue, ProxyObjectKey};
use crate::types::{ModIdentity, ScriptError};

/// Live host-owned object node backing a cross-mod proxy reference.
#[derive(Debug, Clone)]
pub(crate) struct ProxyObjectNode {
    pub(crate) owner: ModIdentity,
    pub(crate) dispatch_frame_id: u64,
    pub(crate) fields: BTreeMap<String, HookValue>,
    pub(crate) frozen: bool,
}

/// Generational host proxy arena preserving identity, aliases, and cycles within a call frame.
///
/// The arena is the single owner of live cross-mod proxy nodes; the scheduler retires nodes by
/// owner generation and by dispatch frame. It is not a hook coordinator and holds no hook policy.
#[derive(Debug, Default)]
pub struct ProxyArena {
    nodes: SlotMap<ProxyObjectKey, ProxyObjectNode>,
}

impl ProxyArena {
    /// Allocate a node owned by `owner` for `dispatch_frame_id`, refusing graphs above
    /// [`MAX_PROXY_GRAPH_NODES`].
    pub(crate) fn alloc_node(
        &mut self,
        owner: ModIdentity,
        dispatch_frame_id: u64,
        frozen: bool,
    ) -> Result<ProxyObjectKey, ScriptError> {
        if self.nodes.len() >= MAX_PROXY_GRAPH_NODES {
            return Err(ScriptError::UnsupportedValue(format!(
                "cross-VM proxy graph exceeds max {MAX_PROXY_GRAPH_NODES} live nodes"
            )));
        }
        Ok(self.nodes.insert(ProxyObjectNode {
            owner,
            dispatch_frame_id,
            fields: BTreeMap::new(),
            frozen,
        }))
    }

    /// Borrow the live node addressed by `key`, if it has not retired.
    pub(crate) fn get(&self, key: ProxyObjectKey) -> Option<&ProxyObjectNode> {
        self.nodes.get(key)
    }

    /// Borrow the live node addressed by `key` mutably, if it has not retired.
    pub(crate) fn get_mut(&mut self, key: ProxyObjectKey) -> Option<&mut ProxyObjectNode> {
        self.nodes.get_mut(key)
    }

    /// Retire every node owned by the exact `identity` (mod ID and generation).
    pub(crate) fn retire_generation(&mut self, identity: &ModIdentity) {
        self.nodes.retain(|_, node| &node.owner != identity);
    }

    /// Retire every node allocated in `frame_id`.
    pub(crate) fn retire_frame(&mut self, frame_id: u64) {
        self.nodes
            .retain(|_, node| node.dispatch_frame_id != frame_id);
    }
}

/// Convert a [`JsonValue`] directly to a Luau [`mlua::Value`] without `serde_json/arbitrary_precision`
/// wrapping numbers in `$serde_json::private::Number` tables.
pub fn json_to_lua_value(lua: &mlua::Lua, json: &JsonValue) -> mlua::Result<mlua::Value> {
    use mlua::Value;
    match json {
        JsonValue::Null => Ok(Value::Nil),
        JsonValue::Bool(b) => Ok(Value::Boolean(*b)),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64().and_then(|v| mlua::Integer::try_from(v).ok()) {
                Ok(Value::Integer(i))
            } else if let Some(f) = n.as_f64() {
                Ok(Value::Number(f))
            } else {
                Err(mlua::Error::external(
                    "JSON number out of Luau numeric range",
                ))
            }
        }
        JsonValue::String(s) => lua.create_string(s).map(Value::String),
        JsonValue::Array(arr) => {
            let tbl = lua.create_table_with_capacity(arr.len(), 0)?;
            for (idx, item) in arr.iter().enumerate() {
                tbl.raw_set(idx + 1, json_to_lua_value(lua, item)?)?;
            }
            Ok(Value::Table(tbl))
        }
        JsonValue::Object(obj) => {
            let tbl = lua.create_table_with_capacity(0, obj.len())?;
            for (k, v) in obj {
                tbl.raw_set(k.as_str(), json_to_lua_value(lua, v)?)?;
            }
            Ok(Value::Table(tbl))
        }
    }
}
