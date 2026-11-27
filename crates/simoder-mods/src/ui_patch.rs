#![forbid(unsafe_code)]

//! Compositional declarative UI patch descriptors, deterministic multi-mod composition,
//! `replace_slot` conflict detection, and view/event envelopes for the EAWebKit DOM patch host.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_with::DeserializeFromStr;
use strum::{EnumString, IntoStaticStr, VariantArray};

use crate::types::{ModError, is_valid_mod_id};

const MAX_UI_NODE_DEPTH: usize = 16;
const MAX_UI_NODES_PER_PATCH: usize = 1024;
const MAX_UI_TEXT_LEN: usize = 4096;
const MAX_UI_SELECT_OPTIONS: usize = 128;
const MAX_UI_CLASS_NAME_LEN: usize = 256;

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
    /// Modify safe properties (`label`, `text`, `visible`, `disabled`, `badge`, `tooltip`, `className`) on an existing control/element.
    ModifyProps,
}

impl UiPatchOp {
    /// Return the canonical snake_case operation identifier.
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// Closed set of safe declarative UI element kinds rendered by the EAWebKit DOM patch applicator.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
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
pub enum UiNodeKind {
    /// Clickable GlassBox-styled menu or dialog button.
    Button,
    /// Grouped vertical or horizontal container card.
    #[default]
    Panel,
    /// Top-level modal overlay dialog (`modal.overlay` slot).
    Modal,
    /// Single horizontal layout row inside a panel or modal.
    Row,
    /// Plain-text paragraph or heading (`textContent` only; zero raw HTML).
    Text,
    /// Compact pill status or counter badge.
    Badge,
    /// Boolean switch control emitting click/toggle events.
    Toggle,
    /// Visual horizontal rule separating groups.
    Divider,
    /// Single-line text input field emitting commit/change events.
    Input,
    /// Dropdown option selector pairing values and localized labels.
    Select,
    /// Bounded numeric range slider emitting change events.
    Slider,
    /// Standard labelled checkbox control emitting boolean string state.
    Checkbox,
    /// Tabbed container selecting one active [`UiNodeKind::Tab`] child by ID.
    Tabs,
    /// Tab strip page belonging inside a [`UiNodeKind::Tabs`] container.
    Tab,
    /// Bounded horizontal progress bar rendered from `min..max` and `value`.
    Progress,
    /// Interactive key-chord capture button emitting canonical chord strings.
    Keybind,
    /// Non-blocking draggable/closable floating tool window in `ingame.hud`.
    Window,
    /// Collapsible HUD tool palette strip in `ingame.hud`.
    HudDock,
    /// Native-styled toolbar button inside a [`UiNodeKind::HudDock`].
    ToolbarButton,
    /// Safe validated icon rendered from game/mod resource URIs.
    Icon,
    /// Two-column navigation-drawer and content workspace layout.
    SplitView,
    /// Isolated component preview stage (`ShadowRoot` in AppWindow, direct container in EAWebKit).
    PreviewStage,
    /// Native SimCity declarative `.layout` subtree positioned via the two-pass `scrui` pin engine.
    GameLayout,
}

impl UiNodeKind {
    /// Return the canonical snake_case element kind.
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// Kind of stateful SimCity game drawable attached to a declarative [`UiNode`].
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
pub enum UiDrawableKind {
    /// CSS class-list drawable (`0..3` standard, `4..7` selected states).
    Css,
    /// Nine-slice drawable instantiating `pinTopLeft..pinCenter` subcomponents.
    NineSlice,
    /// Image URI drawable resolved from game `.package` assets.
    Image,
}

/// Stateful 4- or 8-state SimCity drawable specification (`0=normal, 1=hover, 2=down, 3=disabled, 4..7=selected-*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiDrawable {
    /// Drawable rendering strategy (`css`, `nine_slice`, `image`).
    pub kind: UiDrawableKind,
    /// Ordered state class names or image references (1..=8 entries).
    pub states: Vec<String>,
    /// Optional 9-slice border width in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_width: Option<u16>,
}

/// Option entry inside a [`UiNodeKind::Select`] dropdown node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSelectOption {
    /// Option identifier returned in [`UiPatchEvent::value`] when selected.
    pub value: String,
    /// Human-readable option label rendered via `textContent`.
    pub label: String,
}

/// @summary Position a control relative to a named native game control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiAnchor {
    /// Numeric native `scrui` control identifier.
    pub target: u32,
    /// Placement relative to the target.
    pub placement: String,
    /// Horizontal gap in logical pixels.
    pub gap: u16,
    /// Vertical alignment relative to the target.
    pub align: String,
}

/// Safe declarative UI node tree (zero raw HTML or inline JavaScript allowed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiNode {
    /// Element kind rendered via safe `document.createElement` + `textContent`.
    pub kind: UiNodeKind,
    /// Optional DOM sub-identifier used as `targetId` in click events and sibling anchors.
    #[serde(default)]
    pub id: Option<String>,
    /// Optional primary button/control label.
    #[serde(default)]
    pub label: Option<String>,
    /// Optional descriptive or body text content.
    #[serde(default)]
    pub text: Option<String>,
    /// Optional badge counter or status pill text (for example `"1"`).
    #[serde(default)]
    pub badge: Option<String>,
    /// Optional action identifier sent back in [`UiPatchEvent`] when clicked/changed.
    #[serde(default)]
    pub action: Option<String>,
    /// Optional visual tone hint (`"primary"`, `"danger"`, `"warning"`, `"muted"`, `"scroll"`, `"footer"`).
    #[serde(default)]
    pub tone: Option<String>,
    /// Optional toggle/checkbox checked state.
    #[serde(default)]
    pub checked: Option<bool>,
    /// Disables user interaction on clickable controls when `true`.
    #[serde(default)]
    pub disabled: bool,
    /// Optional current text/numeric/active-tab value for `input`, `select`, `slider`, `tabs`, or `progress`.
    #[serde(default)]
    pub value: Option<String>,
    /// @summary Original game control reference used to render a compatible widget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Optional placeholder hint for [`UiNodeKind::Input`].
    #[serde(default)]
    pub placeholder: Option<String>,
    /// Optional inclusive minimum integer bound for [`UiNodeKind::Slider`] or [`UiNodeKind::Progress`].
    #[serde(default)]
    pub min: Option<i64>,
    /// Optional inclusive maximum integer bound for [`UiNodeKind::Slider`] or [`UiNodeKind::Progress`].
    #[serde(default)]
    pub max: Option<i64>,
    /// Optional positive integer step increment for [`UiNodeKind::Slider`].
    #[serde(default)]
    pub step: Option<i64>,
    /// Optional space-separated native or utility CSS class names (`[A-Za-z0-9 _-]`, max 256 bytes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    /// Optional hover tooltip text rendered via native `Rollover_TextBackground`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    /// Optional validated icon URI for [`UiNodeKind::Icon`] or [`UiNodeKind::ToolbarButton`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Whether a [`UiNodeKind::Window`] displays a close button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closable: Option<bool>,
    /// Whether a [`UiNodeKind::Window`] can collapse to its title bar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimizable: Option<bool>,
    /// Initial X coordinate in pixels for [`UiNodeKind::Window`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_x: Option<i64>,
    /// Initial Y coordinate in pixels for [`UiNodeKind::Window`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_y: Option<i64>,
    /// Optional width in pixels for [`UiNodeKind::Window`] or [`UiNodeKind::Icon`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Optional height in pixels for [`UiNodeKind::Window`] or [`UiNodeKind::Icon`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// Optional native-control anchor for this instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<UiAnchor>,
    /// Optional visibility override used by [`UiPatchOp::ModifyProps`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    /// Optional 4- or 8-state native SimCity drawable (`css`, `nine_slice`, or `image`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawable: Option<UiDrawable>,
    /// Selectable entries for [`UiNodeKind::Select`].
    #[serde(default)]
    pub options: Vec<UiSelectOption>,
    /// Nested child declarative nodes.
    #[serde(default)]
    pub children: Vec<UiNode>,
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
    /// Namespaced patch identifier owning the interacted control.
    pub patch_id: String,
    /// Declared action string from the clicked control's [`UiNode::action`].
    pub action: String,
    /// Optional sub-control [`UiNode::id`] within the patch subtree.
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
        if let Some(existing) = self.patches.iter_mut().find(|p| p.patch_id == patch.patch_id) {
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
            return Err(ModError::Lifecycle(format!("unknown UI patch '{patch_id}'")));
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

/// @summary Validate UI node limits and native anchor parameters before dispatch.
fn validate_node_tree(root: &UiNode) -> Result<(), ModError> {
    fn walk(node: &UiNode, depth: usize, count: &mut usize) -> Result<(), ModError> {
        if depth > MAX_UI_NODE_DEPTH {
            return Err(ModError::ManifestValidation(format!(
                "UI node tree exceeds max depth {MAX_UI_NODE_DEPTH}"
            )));
        }
        *count += 1;
        if *count > MAX_UI_NODES_PER_PATCH {
            return Err(ModError::ManifestValidation(format!(
                "UI node tree exceeds max node count {MAX_UI_NODES_PER_PATCH}"
            )));
        }
        for opt in [
            &node.id,
            &node.label,
            &node.text,
            &node.badge,
            &node.action,
            &node.tone,
            &node.value,
            &node.source,
            &node.placeholder,
        ]
        .into_iter()
        .flatten()
        {
            if opt.len() > MAX_UI_TEXT_LEN {
                return Err(ModError::ManifestValidation(format!(
                    "UI node text field exceeds {MAX_UI_TEXT_LEN} bytes"
                )));
            }
        }
        if let Some(cls) = &node.class_name {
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
        }
        if let Some(anchor) = &node.anchor
            && (anchor.target == 0 || anchor.placement != "after" || anchor.align != "center" || anchor.gap > 256)
        {
            return Err(ModError::ManifestValidation("invalid native UI anchor".into()));
        }
        if node.kind == UiNodeKind::GameLayout && node.tone.as_deref() == Some("native")
            && node.height.is_some_and(|height| !(1..=128).contains(&height))
        {
            return Err(ModError::ManifestValidation("invalid native UI height".into()));
        }
        if node.options.len() > MAX_UI_SELECT_OPTIONS {
            return Err(ModError::ManifestValidation(format!(
                "UI select options exceed max count {MAX_UI_SELECT_OPTIONS}"
            )));
        }
        for sel in &node.options {
            if sel.value.len() > MAX_UI_TEXT_LEN || sel.label.len() > MAX_UI_TEXT_LEN {
                return Err(ModError::ManifestValidation(format!(
                    "UI select option text exceeds {MAX_UI_TEXT_LEN} bytes"
                )));
            }
        }
        if let (Some(lo), Some(hi)) = (node.min, node.max)
            && lo > hi
        {
            return Err(ModError::ManifestValidation(
                "UI range min cannot exceed max".into(),
            ));
        }
        if let Some(step) = node.step
            && step <= 0
        {
            return Err(ModError::ManifestValidation(
                "UI range step must be greater than zero".into(),
            ));
        }
        if let Some(dr) = &node.drawable {
            if dr.states.is_empty() || dr.states.len() > 8 {
                return Err(ModError::ManifestValidation(
                    "UI drawable states must contain 1..=8 entries".into(),
                ));
            }
            for st in &dr.states {
                if st.len() > 256 {
                    return Err(ModError::ManifestValidation(
                        "UI drawable state exceeds 256 bytes".into(),
                    ));
                }
                if st.is_empty() {
                    continue;
                }
                if st.contains("..") || st.contains("://") {
                    return Err(ModError::ManifestValidation(
                        "UI drawable state contains disallowed traversal or scheme".into(),
                    ));
                }
                let valid = match dr.kind {
                    UiDrawableKind::Css | UiDrawableKind::NineSlice => st
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-' | b'_')),
                    UiDrawableKind::Image => st
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'-')),
                };
                if !valid {
                    return Err(ModError::ManifestValidation(
                        "UI drawable state contains disallowed characters".into(),
                    ));
                }
            }
        }
        for child in &node.children {
            walk(child, depth + 1, count)?;
        }
        Ok(())
    }
    let mut count = 0;
    walk(root, 0, &mut count)
}

#[cfg(test)]
mod anchor_tests {
    use super::*;

    /// @summary Widget sources survive serialization and obey the normal UI text bound.
    #[test]
    fn native_widget_source_round_trip_and_validation() {
        let mut node = UiNode { kind: UiNodeKind::Input, source: Some("0x3C432A3C#226152775".into()), value: Some("search".into()), ..UiNode::default() };
        let decoded: UiNode = serde_json::from_str(&serde_json::to_string(&node).unwrap()).unwrap();
        assert_eq!(decoded.source, node.source);
        assert_eq!(decoded.value, node.value);
        assert!(validate_node_tree(&decoded).is_ok());
        node.source = Some("x".repeat(MAX_UI_TEXT_LEN + 1));
        assert!(validate_node_tree(&node).is_err());
    }

    /// @summary Native anchor and height survive the wire format and reject unsafe values.
    #[test]
    fn native_anchor_round_trip_and_validation() {
        let mut node = UiNode {
            kind: UiNodeKind::GameLayout,
            tone: Some("native".into()),
            height: Some(20),
            anchor: Some(UiAnchor { target: 242330041, placement: "after".into(), gap: 8, align: "center".into() }),
            ..UiNode::default()
        };
        let json = serde_json::to_string(&node).unwrap();
        let decoded: UiNode = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.anchor, node.anchor);
        assert!(validate_node_tree(&decoded).is_ok());
        node.anchor.as_mut().unwrap().gap = 257;
        assert!(validate_node_tree(&node).is_err());
        node.anchor.as_mut().unwrap().gap = 8;
        node.height = Some(0);
        assert!(validate_node_tree(&node).is_err());
    }
}
