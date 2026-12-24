//! Integration tests for [`UiPatchRegistry`] multi-mod view composition, conflict detection,
//! generation revocation (HotReload UI cleanup), lossless custom node transport, and security bounds.

use serde_json::json;
use simoder_mods::{ModError, UiNode, UiPatchDescriptor, UiPatchOp, UiPatchRegistry};

fn node(val: serde_json::Value) -> UiNode {
    serde_json::from_value(val).expect("valid JSON object UiNode")
}

fn button_node(label: &str, action: &str) -> UiNode {
    node(json!({
        "kind": "button",
        "id": format!("btn_{action}"),
        "label": label,
        "action": action,
    }))
}

#[test]
fn ui_patch_registry_composes_multiple_mods_on_same_view_detects_conflicts_and_revokes_generations()
{
    let mut registry = UiPatchRegistry::new();

    // Two different mods append buttons into the exact same `(view, slot)`.
    let rev1 = registry
        .register_patch(UiPatchDescriptor {
            patch_id: "mods-btn".into(),
            owner_mod_id: "simoder.base".into(),
            owner_generation: 1,
            view: "main.menu".into(),
            slot: "menu.actions".into(),
            op: UiPatchOp::Append,
            target: None,
            priority: 100,
            node: button_node("Mods", "open_mods"),
        })
        .unwrap();
    assert_eq!(rev1, 1);

    let rev2 = registry
        .register_patch(UiPatchDescriptor {
            patch_id: "road-presets".into(),
            owner_mod_id: "example.road-builder".into(),
            owner_generation: 2,
            view: "main.menu".into(),
            slot: "menu.actions".into(),
            op: UiPatchOp::Append,
            target: None,
            priority: 50,
            node: button_node("Road Presets", "open_presets"),
        })
        .unwrap();
    assert_eq!(rev2, 2);

    let (_rev, patches, conflicts) = registry.composed_patches_for_view("main.menu");
    assert!(conflicts.is_empty());
    assert_eq!(patches.len(), 2);
    assert_eq!(patches[0].patch_id, "example.road-builder.road-presets");
    assert_eq!(patches[1].patch_id, "simoder.base.mods-btn");

    // Two mods issuing `replace_slot` on the same `(view, slot, target)` produce an explicit conflict.
    registry
        .register_patch(UiPatchDescriptor {
            patch_id: "banner-a".into(),
            owner_mod_id: "mod.alpha".into(),
            owner_generation: 1,
            view: "main.menu".into(),
            slot: "header.banner".into(),
            op: UiPatchOp::ReplaceSlot,
            target: Some("motd".into()),
            priority: 10,
            node: button_node("Alpha", "a"),
        })
        .unwrap();
    registry
        .register_patch(UiPatchDescriptor {
            patch_id: "banner-b".into(),
            owner_mod_id: "mod.beta".into(),
            owner_generation: 1,
            view: "main.menu".into(),
            slot: "header.banner".into(),
            op: UiPatchOp::ReplaceSlot,
            target: Some("motd".into()),
            priority: 20,
            node: button_node("Beta", "b"),
        })
        .unwrap();

    let (_rev, composed, conflicts) = registry.composed_patches_for_view("main.menu");
    assert_eq!(composed.len(), 3);
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].winner_patch_id, "mod.alpha.banner-a");
    assert_eq!(conflicts[0].loser_patch_id, "mod.beta.banner-b");

    // Cross-mod collision attempting to claim another mod's already-namespaced ID fails.
    assert!(matches!(
        registry.register_patch(UiPatchDescriptor {
            patch_id: "simoder.base.mods-btn".into(),
            owner_mod_id: "example.evil".into(),
            owner_generation: 1,
            view: "main.menu".into(),
            slot: "menu.actions".into(),
            op: UiPatchOp::Append,
            target: None,
            priority: 1,
            node: button_node("Spoof", "spoof"),
        }),
        Err(ModError::Lifecycle(_))
    ));

    // Unloading/reloading mod generation automatically removes only its patches and advances revision.
    assert_eq!(registry.revoke_generation("example.road-builder", 2), 1);
    let (rev_after, remaining, _) = registry.composed_patches_for_view("main.menu");
    assert!(rev_after > rev2);
    assert!(
        !remaining
            .iter()
            .any(|p| p.owner_mod_id == "example.road-builder")
    );
}

#[test]
fn ui_patch_registry_preserves_arbitrary_custom_components_and_enforces_low_level_bounds() {
    let mut registry = UiPatchRegistry::new();

    // Lossless custom widget properties (TreeTable, Accordion, ComboBox, variant/shape/size).
    let rev = registry
        .register_patch(UiPatchDescriptor {
            patch_id: "custom-gallery".into(),
            owner_mod_id: "example.tools".into(),
            owner_generation: 1,
            view: "app.window".into(),
            slot: "window.root".into(),
            op: UiPatchOp::ReplaceSlot,
            target: Some("root".into()),
            priority: 0,
            node: node(json!({
                "kind": "tree_table",
                "id": "nav_table",
                "columns": [
                    { "key": "name", "label": "Element", "width": 200 },
                    { "key": "origin", "label": "Origin", "width": 90 }
                ],
                "children": [
                    {
                        "kind": "accordion",
                        "multiple": true,
                        "children": [
                            {
                                "kind": "round_button",
                                "variant": "custom",
                                "shape": "round",
                                "size": "lg",
                                "icon": "maximize"
                            },
                            {
                                "kind": "combo_box",
                                "id": "bg_select",
                                "options": [{ "value": "light", "label": "Light" }]
                            }
                        ]
                    }
                ]
            })),
        })
        .unwrap();
    assert_eq!(rev, 1);

    let (_, composed, _) = registry.composed_patches_for_view("app.window");
    let stored = &composed[0].node;
    assert_eq!(stored.get_str("kind"), Some("tree_table"));
    assert_eq!(stored["columns"].as_array().unwrap().len(), 2);
    assert_eq!(
        stored["children"][0]["children"][0]["shape"].as_str(),
        Some("round")
    );

    // Reject oversized collection (> 4096 items).
    let too_many: Vec<_> = (0..4097)
        .map(|idx| json!({ "value": format!("v{idx}"), "label": format!("Label {idx}") }))
        .collect();
    assert!(matches!(
        registry.register_patch(UiPatchDescriptor {
            patch_id: "bad-array".into(),
            owner_mod_id: "example.tools".into(),
            owner_generation: 1,
            view: "main.menu".into(),
            slot: "menu.actions".into(),
            op: UiPatchOp::Append,
            target: None,
            priority: 1,
            node: node(json!({ "kind": "select", "options": too_many })),
        }),
        Err(ModError::ManifestValidation(_))
    ));

    // Reject unsafe className, raw execution keys, and excessive depth (> 32).
    for (id, bad_node) in [
        (
            "bad-class-chars",
            json!({ "kind": "panel", "className": "Panel_Background;color:red" }),
        ),
        (
            "bad-class-len",
            json!({ "kind": "panel", "className": "a".repeat(1025) }),
        ),
        (
            "bad-html",
            json!({ "kind": "panel", "html": "<script>alert(1)</script>" }),
        ),
        (
            "bad-onclick",
            json!({ "kind": "button", "onClick": "evil()" }),
        ),
        (
            "bad-style",
            json!({ "kind": "panel", "style": { "background": "url(javascript:alert(1))" } }),
        ),
    ] {
        assert!(
            matches!(
                registry.register_patch(UiPatchDescriptor {
                    patch_id: id.into(),
                    owner_mod_id: "example.tools".into(),
                    owner_generation: 1,
                    view: "main.menu".into(),
                    slot: "menu.actions".into(),
                    op: UiPatchOp::Append,
                    target: None,
                    priority: 1,
                    node: node(bad_node),
                }),
                Err(ModError::ManifestValidation(_))
            ),
            "expected ManifestValidation for {id}"
        );
    }

    let mut deep = json!({ "kind": "panel" });
    for _ in 0..34 {
        deep = json!({ "kind": "panel", "children": [deep] });
    }
    assert!(matches!(
        registry.register_patch(UiPatchDescriptor {
            patch_id: "too-deep".into(),
            owner_mod_id: "example.tools".into(),
            owner_generation: 1,
            view: "main.menu".into(),
            slot: "menu.actions".into(),
            op: UiPatchOp::Append,
            target: None,
            priority: 1,
            node: node(deep),
        }),
        Err(ModError::ManifestValidation(_))
    ));
}
