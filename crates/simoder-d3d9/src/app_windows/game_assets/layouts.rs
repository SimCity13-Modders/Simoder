#![forbid(unsafe_code)]

//! Declarative `.layout` (`0x67771F5C` / `0x0B074E5A`) resolution and bounded
//! recursive `layoutPath` inlining matching OpenSCP `installed_game_preview.rs`.

use serde::Serialize;
use serde_json::Value;

/// DBPF type identifier for declarative SimCity `.layout` JSON payloads.
pub const TYPE_LAYOUT: u32 = 0x6777_1F5C;
/// DBPF group identifier for UI `.layout` resources.
pub const GROUP_LAYOUT: u32 = 0x0B07_4E5A;

const MAX_INLINE_DEPTH: usize = 32;
const MAX_INLINE_NODES: usize = 4096;

/// Summary metadata for a discovered declarative `.layout` resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameLayoutSummary {
    /// Uppercase 8-digit hex instance identifier (e.g. `"154B8B98"`).
    pub instance: String,
    /// Root `comment` string from the layout JSON, if present.
    pub comment: String,
    /// Uncompressed payload size in bytes.
    pub size_bytes: u32,
}

/// Compute SimCity's lowercase FNV-1 filename-stem hash (`0x811c9dc5 * 0x01000193 ^ byte`).
pub fn fnv1_lower(stem: &str) -> u32 {
    stem.to_ascii_lowercase()
        .bytes()
        .fold(0x811c_9dc5u32, |h, b| h.wrapping_mul(0x0100_0193) ^ u32::from(b))
}

/// Resolve a `.layout` reference (`"0x154B8B98"`, `"154B8B98"`, or `"Layouts/Palette/SpeedPanel.js"`)
/// to its verified DBPF instance ID without executing any JavaScript.
pub fn resolve_layout_instance(reference: &str) -> Result<u32, String> {
    let trimmed = reference.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || !trimmed.is_ascii()
        || trimmed.contains("..")
        || trimmed.contains([':', '?', '#', '%', '\0'])
    {
        return Err(format!("invalid layout reference '{reference}'"));
    }
    let hex_part = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"));
    if let Some(hex) = hex_part {
        return u32::from_str_radix(hex, 16)
            .map_err(|_| format!("invalid hex layout id '{reference}'"));
    }
    if trimmed.len() == 8 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return u32::from_str_radix(trimmed, 16)
            .map_err(|_| format!("invalid hex layout id '{reference}'"));
    }

    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or_default();
    let stem = name
        .strip_suffix(".js")
        .or_else(|| name.strip_suffix(".json"))
        .ok_or_else(|| format!("unsupported declarative layout reference '{reference}'"))?;
    if stem.is_empty()
        || !stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b' '))
    {
        return Err(format!("invalid layout filename '{reference}'"));
    }
    Ok(match stem.to_ascii_lowercase().as_str() {
        "categorybuttonwithicon2" => 0x33B3_7BAE,
        "budgetbutton" => 0xDE28_6E0E,
        _ => fnv1_lower(stem),
    })
}

/// Extract the root `"comment"` field from a raw layout payload for index summaries.
pub fn extract_layout_comment(bytes: &[u8]) -> String {
    let payload = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let text = String::from_utf8_lossy(payload);
    text.split("\"comment\"")
        .nth(1)
        .and_then(|rest| rest.split('"').nth(1))
        .unwrap_or("")
        .to_string()
}

fn parse_layout_json(bytes: &[u8], instance: u32) -> Result<Value, String> {
    let payload = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let val: Value = serde_json::from_slice(payload)
        .map_err(|e| format!("invalid declarative layout JSON 0x{instance:08X}: {e}"))?;
    if !val.is_object() {
        return Err(format!("declarative layout 0x{instance:08X} is not an object"));
    }
    Ok(val)
}

fn merge_module(
    template: Value,
    wrapper: &serde_json::Map<String, Value>,
    path: &str,
) -> Result<Value, String> {
    let mut result = template
        .as_object()
        .ok_or_else(|| "module template is not an object".to_string())?
        .clone();
    let mut children = result
        .get("children")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Some(extra) = wrapper.get("children").and_then(Value::as_array) {
        children.extend(extra.iter().cloned());
    }
    for (key, value) in wrapper {
        if key != "children" && key != "exposedProperties" && key != "layoutPath" {
            result.insert(key.clone(), value.clone());
        }
    }
    result.insert("children".into(), Value::Array(children));
    result.insert("_module".into(), Value::String(path.to_string()));
    Ok(Value::Object(result))
}

fn namespace_child_ids(node: &mut Value, prefix: &str) {
    if let Some(id) = node.get("instanceID") {
        let id_str = id
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| id.to_string());
        node["instanceID"] = Value::Number(u64::from(fnv1_lower(&format!("{prefix}::{id_str}"))).into());
    }
    if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            namespace_child_ids(child, prefix);
        }
    }
}

/// Load a layout by reference and recursively inline child `layoutPath` modules
/// with bounded depth/node count and cycle detection.
pub fn load_and_inline_layout(
    reference: &str,
    read_raw: &dyn Fn(u32) -> Option<Vec<u8>>,
) -> Result<Value, String> {
    let root_id = resolve_layout_instance(reference)?;
    let bytes = read_raw(root_id)
        .ok_or_else(|| format!("layout 0x{root_id:08X} ('{reference}') not found"))?;
    let root_val = parse_layout_json(&bytes, root_id)?;
    let mut stack = vec![root_id];
    let mut count = 0usize;
    inline_node(root_val, read_raw, &mut stack, &mut count)
}

fn inline_node(
    mut node: Value,
    read_raw: &dyn Fn(u32) -> Option<Vec<u8>>,
    stack: &mut Vec<u32>,
    count: &mut usize,
) -> Result<Value, String> {
    *count += 1;
    if *count > MAX_INLINE_NODES || stack.len() > MAX_INLINE_DEPTH {
        return Err("declarative layout graph exceeds preview bounds".into());
    }

    if let Some(path) = node
        .get("layoutPath")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"))
        .filter(|_| node.get("_module").is_none())
        .map(str::to_owned)
    {
        let mod_id = resolve_layout_instance(&path)?;
        if stack.contains(&mod_id) {
            return Err(format!("layout module cycle detected at '{path}'"));
        }
        let Some(bytes) = read_raw(mod_id) else {
            node["_module"] = Value::String(path);
            node["_missing"] = Value::Bool(true);
            node["children"] = Value::Array(Vec::new());
            return Ok(node);
        };
        stack.push(mod_id);
        let template = parse_layout_json(&bytes, mod_id)?;
        let wrapper = node
            .as_object()
            .ok_or_else(|| "invalid layout node".to_string())?;
        let mut merged = merge_module(template, wrapper, &path)?;
        let wrapper_id = merged
            .get("instanceID")
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            })
            .unwrap_or_else(|| format!("{mod_id:08X}"));
        if let Some(children) = merged.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                namespace_child_ids(child, &wrapper_id);
            }
        }
        let inlined = inline_node(merged, read_raw, stack, count)?;
        stack.pop();
        return Ok(inlined);
    }

    if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            *child = inline_node(child.take(), read_raw, stack, count)?;
        }
    }
    Ok(node)
}

