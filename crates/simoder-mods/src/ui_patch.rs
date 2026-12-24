#![forbid(unsafe_code)]

//! Compositional declarative UI patch descriptors, deterministic multi-mod composition,
//! `replace_slot` conflict detection, and low-level security/resource-bound validation.
//!
//! All component schemas, widget kinds, and native `.layout` semantics belong to `Simoder-Base`;
//! this crate enforces only ownership boundaries, structural bounds, and XSS/CSS sanitization.

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use serde_with::DeserializeFromStr;
use strum::{EnumString, IntoStaticStr, VariantArray};

use crate::types::{ModError, is_valid_mod_id};

// Anti-DoS structural bounds for one untrusted UI patch descriptor. These are deliberately
// generous for legitimate rich components (256 style properties, 64 KiB text, 8k nodes) while
// still bounding recursion, element counts and bytes so a malicious manifest cannot exhaust
// memory or stack during validation.
const MAX_UI_NODE_DEPTH: usize = 64;
const MAX_UI_NODES_PER_PATCH: usize = 8192;
const MAX_UI_COLLECTION_LEN: usize = 4096;
const MAX_UI_OBJECT_KEYS: usize = 256;
const MAX_UI_KEY_LEN: usize = 128;
const MAX_UI_TEXT_LEN: usize = 65_536;
const MAX_UI_CLASS_NAME_LEN: usize = 1024;
const MAX_UI_STYLE_ENTRIES: usize = 256;
const MAX_UI_STYLE_KEY_LEN: usize = 128;
const MAX_UI_STYLE_VALUE_LEN: usize = 1024;

/// Placement operation specifying how a [`UiPatchDescriptor`] composes into a `(view, slot)` container.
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
#[strum(serialize_all = "snake_case", ascii_case_insensitive)]
#[serde(rename_all = "snake_case")]
pub enum UiPatchOp {
    /// Append the node to the end of the named slot.
    Append,
    /// Prepend the node to the beginning of the named slot.
    Prepend,
    /// Insert the node immediately before the sibling matching [`UiPatchDescriptor::target`].
    InsertBefore,
    /// Insert the node immediately after the sibling matching [`UiPatchDescriptor::target`].
    InsertAfter,
    /// Replace the target element/slot named by [`UiPatchDescriptor::target`]; concurrent writers record a conflict.
    ReplaceSlot,
    /// Modify safe properties on an existing control/element.
    ModifyProps,
}

impl UiPatchOp {
    /// Return the canonical snake_case operation identifier.
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// Widget-agnostic declarative UI node map owned semantically by `Simoder-Base`.
///
/// The Rust transport layer enforces only low-level structural bounds (tree depth,
/// object/collection counts, string byte lengths) and XSS/CSS injection sanitization,
/// preserving arbitrary component kinds and properties losslessly across Luau, JS, and IPC.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UiNode(pub Map<String, Value>);

impl UiNode {
    /// Create an empty [`UiNode`] map.
    pub fn new() -> Self {
        Self(Map::new())
    }

    /// Construct and validate a [`UiNode`] from a JSON [`Value::Object`].
    pub fn from_value(value: Value) -> Result<Self, ModError> {
        let Value::Object(map) = value else {
            return Err(ModError::ManifestValidation(
                "UI node root must be a JSON object".into(),
            ));
        };
        let node = Self(map);
        validate_node_tree(&node)?;
        Ok(node)
    }

    /// Borrow the underlying JSON property map.
    pub fn as_map(&self) -> &Map<String, Value> {
        &self.0
    }

    /// Mutably borrow the underlying JSON property map.
    pub fn as_map_mut(&mut self) -> &mut Map<String, Value> {
        &mut self.0
    }

    /// Return a string property by key when present and typed as JSON string.
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(Value::as_str)
    }

    /// Return child node values when `"children"` is present as a JSON array.
    pub fn children(&self) -> Option<&[Value]> {
        self.0
            .get("children")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
    }
}

impl Deref for UiNode {
    type Target = Map<String, Value>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for UiNode {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl From<Map<String, Value>> for UiNode {
    fn from(map: Map<String, Value>) -> Self {
        Self(map)
    }
}

/// Owner-scoped declarative UI patch targeting a game view and slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiPatchDescriptor {
    /// Globally namespaced patch identifier (`"<owner_mod_id>.<local_id>"`).
    pub patch_id: String,
    /// Host-verified owning mod ID.
    pub owner_mod_id: String,
    /// Host-verified owning mod generation (`>= 1`).
    pub owner_generation: u64,
    /// Logical game UI view identifier (for example `"launcher.menu"`, `"main.menu"`, `"ingame.options"`).
    pub view: String,
    /// Logical container slot inside [`Self::view`] (for example `"menu.actions"`, `"modal.overlay"`).
    pub slot: String,
    /// Insertion or slot-replacement operation.
    pub op: UiPatchOp,
    /// Optional sibling/slot anchor identifier used by `insert_before`, `insert_after`, or `replace_slot`.
    #[serde(default)]
    pub target: Option<String>,
    /// Deterministic ordering weight (ascending order; ties break by `owner_mod_id` then `patch_id`).
    #[serde(default)]
    pub priority: i32,
    /// Root declarative [`UiNode`] rendered when this patch is active.
    pub node: UiNode,
}

/// Recorded conflict when multiple active patches issue [`UiPatchOp::ReplaceSlot`] on the same target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiPatchConflict {
    /// Target UI view identifier.
    pub view: String,
    /// Target slot identifier.
    pub slot: String,
    /// Contested replacement target key.
    pub target: String,
    /// Patch that won deterministic ordering (`winner_patch_id`).
    pub winner_patch_id: String,
    /// Overridden competing patch (`loser_patch_id`).
    pub loser_patch_id: String,
}

/// Interaction event raised by the ES5 DOM applicator back to `Simoder-Base` / owning mods.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiPatchEvent {
    /// Generation captured when the emitting control was mounted.
    #[serde(default)]
    pub owner_generation: Option<u64>,
    /// Namespaced patch identifier owning the interacted control.
    pub patch_id: String,
    /// Declared action string from the clicked control.
    pub action: String,
    /// Optional sub-control `id` within the patch subtree.
    #[serde(default)]
    pub target_id: Option<String>,
    /// Optional string payload (for example toggle state `"true"` / `"false"`).
    #[serde(default)]
    pub value: Option<String>,
}

/// Current EAWebKit UI view observation reported back from the game's UI thread.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiViewObservation {
    /// High-level phase (`"cold"`, `"launcher.menu"`, `"main.menu"`, `"ingame.options"`).
    pub phase: String,
    /// Currently visible logical view identifiers.
    #[serde(default)]
    pub active_views: Vec<String>,
    /// Active UI locale tag reported by `scrui.gUIManager.mLocaleManager` (for example `"en-us"`, `"pl-pl"`).
    #[serde(default)]
    pub locale: String,
}

/// Deterministic multi-mod UI patch composer tracking generations, revisions, and slot conflicts.
#[derive(Debug, Default)]
pub struct UiPatchRegistry {
    revision: u64,
    patches: Vec<UiPatchDescriptor>,
}

impl UiPatchRegistry {
    /// Create an empty [`UiPatchRegistry`].
    pub const fn new() -> Self {
        Self {
            revision: 0,
            patches: Vec::new(),
        }
    }

    /// Return the current monotonic UI patch revision (`0` when unchanged).
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Look up the owning mod and generation rendered for a fully qualified patch ID.
    pub fn owner_for_patch(&self, patch_id: &str) -> Option<(&str, u64)> {
        self.patches
            .iter()
            .find(|patch| patch.patch_id == patch_id)
            .map(|patch| (patch.owner_mod_id.as_str(), patch.owner_generation))
    }

    /// Validate and register (or replace same-ID owned) declarative [`UiPatchDescriptor`].
    pub fn register_patch(&mut self, mut patch: UiPatchDescriptor) -> Result<u64, ModError> {
        let raw_id = patch.patch_id.trim().to_string();
        if let Some(other) = self
            .patches
            .iter()
            .find(|p| p.patch_id == raw_id && p.owner_mod_id != patch.owner_mod_id)
        {
            return Err(ModError::Lifecycle(format!(
                "UI patch ID collision '{}': owned by '{}', rejected for '{}'",
                raw_id, other.owner_mod_id, patch.owner_mod_id
            )));
        }
        validate_patch_descriptor(&mut patch)?;
        if let Some(existing) = self
            .patches
            .iter_mut()
            .find(|p| p.patch_id == patch.patch_id)
        {
            if existing.owner_mod_id != patch.owner_mod_id {
                return Err(ModError::Lifecycle(format!(
                    "UI patch ID collision '{}': owned by '{}', rejected for '{}'",
                    patch.patch_id, existing.owner_mod_id, patch.owner_mod_id
                )));
            }
            *existing = patch;
        } else {
            self.patches.push(patch);
        }
        self.revision = self.revision.saturating_add(1).max(1);
        Ok(self.revision)
    }

    /// Update an existing patch's [`UiNode`] tree, enforcing matching owner mod ID and generation.
    pub fn update_patch(
        &mut self,
        owner_mod_id: &str,
        owner_generation: u64,
        patch_id: &str,
        node: UiNode,
    ) -> Result<u64, ModError> {
        validate_node_tree(&node)?;
        let Some(existing) = self.patches.iter_mut().find(|p| p.patch_id == patch_id) else {
            return Err(ModError::Lifecycle(format!(
                "unknown UI patch '{patch_id}'"
            )));
        };
        if existing.owner_mod_id != owner_mod_id || existing.owner_generation != owner_generation {
            return Err(ModError::Lifecycle(format!(
                "stale or unauthorized owner for UI patch '{patch_id}'"
            )));
        }
        existing.node = node;
        self.revision = self.revision.saturating_add(1).max(1);
        Ok(self.revision)
    }

    /// Remove a single patch owned by `owner_mod_id`.
    pub fn remove_patch(&mut self, owner_mod_id: &str, patch_id: &str) -> bool {
        let before = self.patches.len();
        self.patches
            .retain(|p| !(p.patch_id == patch_id && p.owner_mod_id == owner_mod_id));
        if self.patches.len() != before {
            self.revision = self.revision.saturating_add(1).max(1);
            true
        } else {
            false
        }
    }

    /// Remove every UI patch belonging to `(owner_mod_id, owner_generation)` on mod disable or reload.
    pub fn revoke_generation(&mut self, owner_mod_id: &str, owner_generation: u64) -> usize {
        let before = self.patches.len();
        self.patches.retain(|p| {
            !(p.owner_mod_id == owner_mod_id && p.owner_generation == owner_generation)
        });
        let removed = before - self.patches.len();
        if removed > 0 {
            self.revision = self.revision.saturating_add(1).max(1);
        }
        removed
    }

    /// Replace the registry contents with a pre-composed batch committed by `Simoder-Base`'s `ui-manager`.
    pub fn replace_composed_snapshot(
        &mut self,
        revision_hint: u64,
        mut patches: Vec<UiPatchDescriptor>,
    ) -> Result<u64, ModError> {
        for patch in &mut patches {
            validate_patch_descriptor(patch)?;
        }
        self.patches = patches;
        self.revision = self.revision.saturating_add(1).max(revision_hint.max(1));
        Ok(self.revision)
    }

    /// Compose deterministically ordered patches and explicit `replace_slot` conflicts for `view`.
    pub fn composed_patches_for_view(
        &self,
        view: &str,
    ) -> (u64, Vec<UiPatchDescriptor>, Vec<UiPatchConflict>) {
        let filtered: Vec<UiPatchDescriptor> = self
            .patches
            .iter()
            .filter(|p| p.view == view)
            .cloned()
            .collect();
        let (composed, conflicts) = compose_sorted(filtered);
        (self.revision, composed, conflicts)
    }

    /// Compose all registered patches across every view and record any `replace_slot` conflicts.
    pub fn all_composed(&self) -> (u64, Vec<UiPatchDescriptor>, Vec<UiPatchConflict>) {
        let (composed, conflicts) = compose_sorted(self.patches.clone());
        (self.revision, composed, conflicts)
    }
}

fn compose_sorted(
    mut list: Vec<UiPatchDescriptor>,
) -> (Vec<UiPatchDescriptor>, Vec<UiPatchConflict>) {
    list.sort_by(|a, b| {
        a.view
            .cmp(&b.view)
            .then_with(|| a.slot.cmp(&b.slot))
            .then_with(|| a.priority.cmp(&b.priority))
            .then_with(|| a.owner_mod_id.cmp(&b.owner_mod_id))
            .then_with(|| a.patch_id.cmp(&b.patch_id))
    });

    let mut winners: BTreeMap<(String, String, String), String> = BTreeMap::new();
    let mut composed = Vec::with_capacity(list.len());
    let mut conflicts = Vec::new();

    for patch in list {
        if patch.op == UiPatchOp::ReplaceSlot {
            let target_key = patch
                .target
                .clone()
                .unwrap_or_else(|| "__default__".to_string());
            let key = (patch.view.clone(), patch.slot.clone(), target_key.clone());
            if let Some(winner_id) = winners.get(&key) {
                conflicts.push(UiPatchConflict {
                    view: patch.view,
                    slot: patch.slot,
                    target: target_key,
                    winner_patch_id: winner_id.clone(),
                    loser_patch_id: patch.patch_id,
                });
                continue;
            }
            winners.insert(key, patch.patch_id.clone());
        }
        composed.push(patch);
    }

    (composed, conflicts)
}

fn validate_patch_descriptor(patch: &mut UiPatchDescriptor) -> Result<(), ModError> {
    if !is_valid_mod_id(&patch.owner_mod_id) {
        return Err(ModError::InvalidModId(patch.owner_mod_id.clone()));
    }
    if patch.owner_generation == 0 {
        return Err(ModError::Lifecycle(
            "UI patch requires owner_generation >= 1".into(),
        ));
    }
    let local = patch.patch_id.trim();
    if local.is_empty() || local.len() > 128 {
        return Err(ModError::ManifestValidation(
            "UI patch_id must be 1..=128 bytes".into(),
        ));
    }
    let prefix = format!("{}.", patch.owner_mod_id);
    patch.patch_id = if local.starts_with(&prefix) {
        local.to_string()
    } else {
        format!("{prefix}{local}")
    };
    if patch.view.trim().is_empty()
        || patch.view.len() > 128
        || patch.slot.trim().is_empty()
        || patch.slot.len() > 128
    {
        return Err(ModError::ManifestValidation(
            "UI patch view and slot must be 1..=128 bytes".into(),
        ));
    }
    validate_node_tree(&patch.node)?;
    Ok(())
}

fn is_forbidden_dom_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "html" | "innerhtml" | "outerhtml" | "srcdoc" | "script" | "js"
    ) {
        return true;
    }
    // Block camelCase event handlers (`onClick`, `onChange`, ...) and lowercase DOM event attrs.
    if key.len() >= 3 && key.starts_with("on") && key.as_bytes()[2].is_ascii_uppercase() {
        return true;
    }
    matches!(
        lower.as_str(),
        "onclick"
            | "ondblclick"
            | "onmousedown"
            | "onmouseup"
            | "onmouseover"
            | "onmouseout"
            | "onmousemove"
            | "onkeydown"
            | "onkeyup"
            | "onkeypress"
            | "oninput"
            | "onchange"
            | "onfocus"
            | "onblur"
            | "onload"
            | "onerror"
            | "onsubmit"
            | "onscroll"
            | "onwheel"
            | "oncontextmenu"
    )
}

/// Enforce low-level structural bounds and XSS/CSS injection safety on a [`UiNode`] tree.
pub fn validate_node_tree(root: &UiNode) -> Result<(), ModError> {
    fn walk_object(
        map: &Map<String, Value>,
        depth: usize,
        objects: &mut usize,
        image_bytes: &mut usize,
    ) -> Result<(), ModError> {
        if depth > MAX_UI_NODE_DEPTH {
            return Err(ModError::ManifestValidation(format!(
                "UI node tree exceeds max depth {MAX_UI_NODE_DEPTH}"
            )));
        }
        *objects += 1;
        if *objects > MAX_UI_NODES_PER_PATCH {
            return Err(ModError::ManifestValidation(format!(
                "UI node tree exceeds max node count {MAX_UI_NODES_PER_PATCH}"
            )));
        }
        if map.len() > MAX_UI_OBJECT_KEYS {
            return Err(ModError::ManifestValidation(format!(
                "UI node object exceeds max key count {MAX_UI_OBJECT_KEYS}"
            )));
        }
        for (key, value) in map {
            if key.is_empty() || key.len() > MAX_UI_KEY_LEN {
                return Err(ModError::ManifestValidation(format!(
                    "UI node key must be 1..={MAX_UI_KEY_LEN} bytes"
                )));
            }
            if is_forbidden_dom_key(key) {
                return Err(ModError::ManifestValidation(format!(
                    "UI node contains forbidden raw execution key '{key}'"
                )));
            }
            if key == "style" {
                match value {
                    Value::Null => {}
                    Value::Object(style_map) => validate_style_overrides(style_map)?,
                    _ => {
                        return Err(ModError::ManifestValidation(
                            "UI node style must be a property map".into(),
                        ));
                    }
                }
                continue;
            }
            if key == "className"
                && let Value::String(cls) = value
            {
                validate_class_name(cls)?;
                continue;
            }
            if matches!(key.as_str(), "icon" | "image")
                && let Some(data) = value
                    .as_str()
                    .and_then(|v| v.strip_prefix("data:image/png;base64,"))
            {
                if data.len() > (1024 * 1024usize).div_ceil(3) * 4
                    || !data.starts_with("iVBORw0KGgo")
                    || !data.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')
                    })
                {
                    return Err(ModError::ManifestValidation(
                        "invalid inline PNG image".into(),
                    ));
                }
                *image_bytes += data.len();
                if *image_bytes > 6 * 1024 * 1024 {
                    return Err(ModError::ManifestValidation(
                        "inline images exceed the UI patch budget".into(),
                    ));
                }
                continue;
            }
            walk_value(value, depth + 1, objects, image_bytes)?;
        }
        Ok(())
    }

    fn walk_value(
        value: &Value,
        depth: usize,
        objects: &mut usize,
        image_bytes: &mut usize,
    ) -> Result<(), ModError> {
        if depth > MAX_UI_NODE_DEPTH {
            return Err(ModError::ManifestValidation(format!(
                "UI node tree exceeds max depth {MAX_UI_NODE_DEPTH}"
            )));
        }
        match value {
            Value::Null | Value::Bool(_) | Value::Number(_) => Ok(()),
            Value::String(s) => {
                if s.len() > MAX_UI_TEXT_LEN {
                    return Err(ModError::ManifestValidation(format!(
                        "UI node text field exceeds {MAX_UI_TEXT_LEN} bytes"
                    )));
                }
                Ok(())
            }
            Value::Array(arr) => {
                if arr.len() > MAX_UI_COLLECTION_LEN {
                    return Err(ModError::ManifestValidation(format!(
                        "UI node array exceeds max length {MAX_UI_COLLECTION_LEN}"
                    )));
                }
                for item in arr {
                    walk_value(item, depth + 1, objects, image_bytes)?;
                }
                Ok(())
            }
            Value::Object(map) => walk_object(map, depth, objects, image_bytes),
        }
    }

    let mut objects = 0usize;
    walk_object(&root.0, 0, &mut objects, &mut 0)
}

fn validate_class_name(cls: &str) -> Result<(), ModError> {
    if cls.len() > MAX_UI_CLASS_NAME_LEN {
        return Err(ModError::ManifestValidation(format!(
            "UI node className exceeds {MAX_UI_CLASS_NAME_LEN} bytes"
        )));
    }
    if !cls
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-' | b'_'))
    {
        return Err(ModError::ManifestValidation(
            "UI node className contains disallowed characters".into(),
        ));
    }
    Ok(())
}

/// Accept only the value shapes the UI needs: literals, lengths, percentages, colours, and
/// comma-separated font stacks.
///
/// This is the security boundary, and it is an allowlist of characters rather than a denylist of tokens:
/// CSS escapes make token blacklists bypassable (`u\72l(` is `url(`), so `\` itself is rejected, together
/// with `(`, `)`, `@`, `:`, `/`, `;`, `{`, `}`, `!` and control bytes. No functional notation or at-rule
/// can reach the game UI regardless of how it is spelled.
///
/// Property *names* stay constrained by shape (ASCII token starting with a letter) rather than by an
/// allowlist: `Simoder-Base` and the UI Gallery author styles in camelCase (`marginLeft`, `maxHeight`), so
/// a kebab-case allowlist silently dropped legitimate nodes. A name cannot load a resource on its own.
fn is_allowed_style_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_UI_STYLE_VALUE_LEN
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b' ' | b'#' | b'%' | b'.' | b',' | b'-' | b'+' | b'\'' | b'"' | b'_'
                )
        })
}

fn validate_style_overrides(style: &Map<String, Value>) -> Result<(), ModError> {
    if style.len() > MAX_UI_STYLE_ENTRIES {
        return Err(ModError::ManifestValidation(format!(
            "UI style overrides exceed max entries {MAX_UI_STYLE_ENTRIES}"
        )));
    }
    for (key, raw_val) in style {
        if key.is_empty()
            || key.len() > MAX_UI_STYLE_KEY_LEN
            || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || !key.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        {
            return Err(ModError::ManifestValidation(
                "UI style property name contains disallowed characters".into(),
            ));
        }
        let value_str = match raw_val {
            Value::String(s) => s.as_str().to_owned(),
            Value::Number(n) => n.to_string(),
            Value::Null => continue,
            _ => {
                return Err(ModError::ManifestValidation(
                    "UI style value must be a string or number".into(),
                ));
            }
        };
        if value_str.is_empty() || value_str.len() > MAX_UI_STYLE_VALUE_LEN {
            return Err(ModError::ManifestValidation(format!(
                "UI style value must be 1..={MAX_UI_STYLE_VALUE_LEN} bytes"
            )));
        }
        if !is_allowed_style_value(&value_str) {
            return Err(ModError::ManifestValidation(
                "UI style value contains a disallowed character".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod transport_tests {
    use super::*;

    #[test]
    fn lossless_custom_node_round_trip_and_bounds() {
        let raw = serde_json::json!({
            "kind": "tree_table",
            "id": "nav_table",
            "columns": [
                { "key": "name", "label": "Component", "width": 200 },
                { "key": "origin", "label": "Type", "width": 80 }
            ],
            "style": { "color": "#ffffff", "height": 28 },
            "children": [
                { "kind": "notification_indicator", "visible": true, "count": 4 }
            ]
        });
        let node = UiNode::from_value(raw.clone()).unwrap();
        let decoded: UiNode = serde_json::from_str(&serde_json::to_string(&node).unwrap()).unwrap();
        assert_eq!(decoded.0, node.0);
        assert_eq!(decoded.get_str("kind"), Some("tree_table"));
        assert_eq!(decoded.children().unwrap().len(), 1);
    }

    #[test]
    fn rejects_raw_html_event_handlers_and_unsafe_styles() {
        for bad in [
            serde_json::json!({ "kind": "panel", "html": "<script>alert(1)</script>" }),
            serde_json::json!({ "kind": "panel", "innerHTML": "<b>x</b>" }),
            serde_json::json!({ "kind": "button", "onClick": "alert(1)" }),
            serde_json::json!({ "kind": "button", "onclick": "alert(1)" }),
            serde_json::json!({ "kind": "panel", "style": "color:red" }),
            serde_json::json!({ "kind": "panel", "style": { "background": "url(javascript:alert(1))" } }),
            serde_json::json!({ "kind": "panel", "className": "bad;class" }),
        ] {
            assert!(UiNode::from_value(bad).is_err());
        }
    }

    /// A CSS escape spells `url(` as `u\72l(`, so the escape itself has to be rejected rather than the
    /// token it produces.
    #[test]
    fn style_values_reject_escapes_functions_and_at_rules() {
        for bad in [
            serde_json::json!({ "kind": "panel", "style": { "color": "u\\72l(javascript:alert(1))" } }),
            serde_json::json!({ "kind": "panel", "style": { "background-color": "url(x)" } }),
            serde_json::json!({ "kind": "panel", "style": { "font-family": "@import 'x'" } }),
            serde_json::json!({ "kind": "panel", "style": { "width": "expression(1)" } }),
            serde_json::json!({ "kind": "panel", "style": { "color": "red !important" } }),
            serde_json::json!({ "kind": "panel", "style": { "background-color": "javascript:alert(1)" } }),
            serde_json::json!({ "kind": "panel", "style": { "color": "red;display:none" } }),
        ] {
            assert!(UiNode::from_value(bad).is_err());
        }

        // Legitimate overrides keep working, including Base's camelCase property names and a quoted
        // font stack with a comma.
        let good = serde_json::json!({
            "kind": "panel",
            "style": {
                "color": "#ffffff",
                "height": 28,
                "marginLeft": 8,
                "position": "absolute",
                "font-family": "\"Segoe UI\", sans-serif",
            }
        });
        assert!(UiNode::from_value(good).is_ok());
    }
}
