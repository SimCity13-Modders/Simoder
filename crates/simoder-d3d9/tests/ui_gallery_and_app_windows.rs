use std::path::{Path, PathBuf};
use std::sync::Arc;

use rquickjs::{Context, Runtime};
use simoder_d3d9::{
    AppWindowEvent, BaseRuntimeHost, IntegratedSimoderRuntime, ModsActionBackend,
    RuntimeOnlyModsBackend, build_sync_packet, build_sync_packet_ext,
    collect_referenced_game_layouts, parse_sync_reply,
};
use simoder_mods::{UiNode, UiPatchDescriptor, UiPatchEvent, UiPatchOp, UiViewObservation};

const BASE_APPLICATOR_ES5: &str = include_str!("fixtures/legacy_dom_applicator.js");

/// Replace desired windows without destroying the identity of windows reused by a mod.
#[test]
fn replaces_only_the_reloading_mods_windows() {
    let runtime = IntegratedSimoderRuntime::new();
    let spec = |owner: &str, name: &str, generation| {
        serde_json::from_value::<simoder_d3d9::app_windows::AppWindowSpec>(serde_json::json!({
            "windowId": format!("{owner}.{name}"),
            "ownerModId": owner,
            "ownerGeneration": generation,
            "title": name,
            "width": 640, "height": 480, "minWidth": 320, "minHeight": 240,
            "revision": 1, "node": { "kind": "text", "text": name }
        }))
        .unwrap()
    };
    for window in [
        spec("reloading", "main", 1),
        spec("reloading", "old", 1),
        spec("other", "main", 1),
    ] {
        runtime.upsert_app_window(window).unwrap();
    }
    runtime.push_app_window_events([AppWindowEvent {
        owner_generation: None,
        window_id: "reloading.main".into(),
        action: "old_event".into(),
        target_id: None,
        value: None,
    }]);
    assert!(
        runtime
            .replace_mod_app_windows("reloading", 2, vec![spec("other", "main", 2)])
            .is_err()
    );
    assert_eq!(runtime.app_windows_snapshot().len(), 3);
    runtime
        .replace_mod_app_windows("reloading", 2, vec![spec("reloading", "main", 2)])
        .unwrap();
    let windows = runtime.app_windows_snapshot();
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].window_id, "other.main");
    assert_eq!(windows[0].owner_generation, 1);
    assert_eq!(windows[1].window_id, "reloading.main");
    assert_eq!(windows[1].owner_generation, 2);
    assert!(runtime.drain_app_window_events().is_empty());
}

fn simoder_base_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SIMODER_BASE_DIR") {
        return PathBuf::from(dir);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    {
        let rel = "Simoder-Base";
        let candidate = root.join(rel);
        if candidate.join("mod.toml").is_file() {
            return candidate;
        }
    }
    root.join("Simoder-Base")
}

/// Exercise both rejection paths and a successful swap through the production Base services.
#[test]
fn luau_reload_preserves_live_callbacks_until_publication() {
    use simoder_d3d9::UiStateHost;
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    let backend = Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));
    let host = BaseRuntimeHost::start_from_base_dir(&simoder_base_dir(), runtime.clone(), backend)
        .unwrap();
    let package = tempfile::tempdir().unwrap();
    let root = package.path();
    let scripts = root.join("scripts");
    std::fs::create_dir(&scripts).unwrap();
    std::fs::create_dir(root.join("data")).unwrap();
    let document = root.join("data/title.toon");
    std::fs::write(&document, "title: Original\n").unwrap();
    let entry = scripts.join("init.luau");
    let source = |label: &str, fail: bool| {
        format!(
            r#"
return {{ onEnable = function(api)
    assert(__simoder_base == nil and _G.__simoder_base_exports == nil)
    local function open()
        local title = api.assets.toon("data/title.toon").title
        api.windows.open({{id="main", title="{label}" .. title, node={{kind="text", text=title}}}})
    end
    api.keybinds.register({{id="open",title="{label}"}}, open)
    open()
    if {fail} then error("failed after opening") end
end }}
"#
        )
    };
    std::fs::write(&entry, source("old", false)).unwrap();
    let id = "test.reload";
    host.run_sandboxed_mod_from_dir(id, id, 1, root, "init", "onEnable")
        .unwrap();
    let check = |label: &str, generation| {
        assert!(host.dispatch_keybind(id, "open"));
        let windows = runtime.app_windows_snapshot();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].title, label);
        assert_eq!(windows[0].owner_generation, generation);
    };
    std::fs::write(&entry, source("failed", true)).unwrap();
    let reload = |generation| {
        host.reload_luau_mod(id, generation, root, &entry, |draft| {
            runtime.publish_mod_reload(draft)
        })
    };
    assert!(reload(2).unwrap_err().contains("failed after opening"));
    check("oldOriginal", 1);
    std::fs::write(&entry, source("new", false)).unwrap();
    assert!(
        host.reload_luau_mod(id, 3, root, &entry, |_| Err("package changed".into()))
            .is_err()
    );
    check("oldOriginal", 1);
    reload(4).unwrap();
    check("newOriginal", 4);
    std::fs::write(&document, "title: Updated\n").unwrap();
    reload(5).unwrap();
    check("newUpdated", 5);
    std::fs::write(&document, [0xff]).unwrap();
    assert!(reload(6).is_err());
    check("newUpdated", 5);
}

fn simoder_gallery_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SIMODER_GALLERY_DIR") {
        let path = PathBuf::from(dir);
        return std::fs::canonicalize(&path).unwrap_or(path);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for rel in [
        "Simoder-UI-Gallery",
        "Simoder-DevTools/mods/simoder.ui_gallery",
        "simoder.ui_gallery",
    ] {
        let candidate = root.join(rel);
        if candidate.join("mod.toml").is_file() {
            // The checkout may expose the gallery through a junction; the
            // sandboxed loader rejects links, so resolve the real directory.
            return std::fs::canonicalize(&candidate).unwrap_or(candidate);
        }
    }
    root.join("Simoder-DevTools/mods/simoder.ui_gallery")
}

#[test]
fn dynamic_development_tab_cross_mod_interfaces_and_app_window_gallery() {
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    let backend: Arc<dyn ModsActionBackend> =
        Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));
    let host = BaseRuntimeHost::start_from_base_dir(&simoder_base_dir(), runtime.clone(), backend)
        .expect("Simoder-Base DAG should boot cleanly");

    runtime.set_ui_observation(UiViewObservation {
        phase: "launcher.menu".into(),
        active_views: vec!["launcher.menu".into()],
        locale: "en-us".into(),
    });
    host.tick_ui().expect("initial tick should pass");

    // 1) Before any dev mod is loaded, Mods modal must NOT contain Development tab or any Storybook text.
    runtime.push_ui_events([UiPatchEvent {
        owner_generation: None,
        patch_id: "simoder.base.mods-trigger-launcher".into(),
        action: "open_mods".into(),
        target_id: Some("mods_trigger_btn".into()),
        value: None,
    }]);
    host.tick_ui().expect("open_mods tick should succeed");
    let (_rev, patches_no_dev) = runtime.composed_ui_snapshot();
    let modal_no_dev = patches_no_dev
        .iter()
        .find(|p| p.patch_id == "simoder.base.mods-modal")
        .expect("mods modal must exist");
    let json_no_dev = serde_json::to_string(&modal_no_dev.node).unwrap();
    assert!(
        !json_no_dev.to_ascii_lowercase().contains("storybook"),
        "retired naming must not appear anywhere in Simoder-Base"
    );
    assert!(
        !json_no_dev.contains("\"id\":\"development\""),
        "Development tab must be hidden when no dev tool is registered"
    );

    // 2) Load an external mod BEFORE simoder.ui_gallery using api.interfaces.whenAvailable,
    //    and verify api.mods remains nil.
    host.run_sandboxed_mod_script(
        "alpha.water",
        1,
        r#"
            return {
                onEnable = function(api)
                    assert(api.mods == nil)
                    api.interfaces.whenAvailable("simoder.ui_gallery", function(gallery)
                        gallery.register({
                            id = "pressure_card",
                            category = "HUD",
                            title = "Water Pressure Card",
                            initialState = { pressure = 80 },
                            controls = {
                                { key = "pressure", kind = "slider", label = "Pressure", min = 0, max = 100, step = 5 },
                            },
                            render = function(state, kit)
                                return kit.Panel({ label = "Water: " .. tostring(state.pressure) .. "%" })
                            end,
                        })
                    end)
                end,
            }
        "#,
        "onEnable",
    )
    .expect("alpha.water must subscribe via api.interfaces.whenAvailable");

    // 3) Load simoder.ui_gallery from disk (multi-file Luau + locs/*.toon).
    host.run_sandboxed_mod_from_dir(
        "simoder.ui_gallery",
        "Simoder UI Gallery (DevTools)",
        1,
        &simoder_gallery_dir(),
        "init",
        "onEnable",
    )
    .expect("simoder.ui_gallery must boot cleanly");

    // 4) Load a second external mod AFTER simoder.ui_gallery using api.interfaces.get.
    host.run_sandboxed_mod_script(
        "zeta.roads",
        1,
        r#"
            return {
                onEnable = function(api)
                    local gallery = api.interfaces.get("simoder.ui_gallery")
                    assert(gallery ~= nil)
                    gallery.register({
                        id = "road_badge",
                        category = "Transport",
                        title = "Road Density Badge",
                        render = function(_state, kit)
                            return kit.Badge("HIGHWAY", kit.Tones.Info)
                        end,
                    })
                end,
            }
        "#,
        "onEnable",
    )
    .expect("zeta.roads must register via api.interfaces.get");

    host.tick_ui().expect("tick after gallery load must pass");
    let (_rev, patches_with_dev) = runtime.composed_ui_snapshot();
    let modal_with_dev = patches_with_dev
        .iter()
        .find(|p| p.patch_id == "simoder.base.mods-modal")
        .expect("mods modal must exist");
    let json_with_dev = serde_json::to_string(&modal_with_dev.node).unwrap();
    assert!(
        json_with_dev.contains("\"id\":\"development\""),
        "Development tab must appear dynamically when simoder.ui_gallery registers"
    );

    // 5) Switch to Development tab and click Open UI Gallery -> closes modal & opens AppWindow.
    runtime.push_ui_events([
        UiPatchEvent {
            owner_generation: None,
            patch_id: "simoder.base.mods-modal".into(),
            action: "switch_tab".into(),
            target_id: Some("development".into()),
            value: Some("development".into()),
        },
        UiPatchEvent {
            owner_generation: None,
            patch_id: "simoder.base.mods-modal".into(),
            action: "invoke_dev_tool".into(),
            target_id: Some("devtool_open_simoder.ui_gallery.ui_gallery".into()),
            value: None,
        },
    ]);
    host.tick_ui()
        .expect("invoking UI Gallery from Development tab must succeed");

    let windows = runtime.app_windows_snapshot();
    assert_eq!(windows.len(), 1);
    let gallery_win = &windows[0];
    assert_eq!(gallery_win.window_id, "simoder.ui_gallery.main");
    let frame = gallery_win
        .frame
        .as_ref()
        .expect("Gallery supplies a scrui frame");
    let win_json = serde_json::to_string(&gallery_win.node).unwrap();
    assert!(win_json.contains(frame.drag_target.as_deref().unwrap()));
    assert!(win_json.contains(frame.minimize_action.as_deref().unwrap()));
    assert!(win_json.contains(frame.maximize_action.as_deref().unwrap()));
    assert!(win_json.contains(&frame.close_action));
    // Ensure LauncherShell + pinned Custom.AppBar + Custom.WindowControls + Custom.TreeTable render, with Base 28 pages + external mods.
    assert!(win_json.contains("\"kind\":\"launcher_shell\""));
    assert!(win_json.contains("\"kind\":\"custom_app_bar\""));
    assert!(win_json.contains("\"kind\":\"custom_window_controls\""));
    assert!(win_json.contains("\"kind\":\"tree_table\""));
    assert!(win_json.contains("Custom.RoundButton"));
    assert!(win_json.contains("Custom.ComboBox"));
    assert!(win_json.contains("Water Pressure Card"));
    assert!(win_json.contains("Road Density Badge"));

    // 6) Exercise AppWindow event: select alpha.water.pressure_card, change slider control, and toggle native maximize -> live update!
    runtime.push_app_window_events([
        AppWindowEvent {
            owner_generation: None,
            window_id: "simoder.ui_gallery.main".into(),
            action: "gallery_select_entry".into(),
            target_id: Some("nav_alpha.water.pressure_card".into()),
            value: None,
        },
        AppWindowEvent {
            owner_generation: None,
            window_id: "simoder.ui_gallery.main".into(),
            action: "gallery_ctrl_change".into(),
            target_id: Some("ctrl_pressure".into()),
            value: Some("42".into()),
        },
        AppWindowEvent {
            owner_generation: None,
            window_id: "simoder.ui_gallery.main".into(),
            action: "window_maximized_changed".into(),
            target_id: None,
            value: Some("true".into()),
        },
    ]);
    host.tick_ui()
        .expect("AppWindow controls event must update preview");
    let windows_after = runtime.app_windows_snapshot();
    let updated_json = serde_json::to_string(&windows_after[0].node).unwrap();
    assert!(
        updated_json.contains("Water: 42%"),
        "expected live slider update in PreviewStage, got: {updated_json}"
    );
    assert!(
        updated_json.contains("\"maximized\":true"),
        "expected window_maximized_changed to switch WindowControls to maximized=true"
    );

    // 7) Verify ES5 applicator renders launcher pill (outline:none, single-container) + AppWindow SplitView/PreviewStage in QuickJS.
    let (rev, patches) = runtime.composed_ui_snapshot();
    let sync_pkt = build_sync_packet(rev, &patches).unwrap();
    let win_pkt = serde_json::to_string(&serde_json::json!({
        "op": "sync",
        "revision": windows_after[0].revision,
        "reloadGen": 0,
        "patches": [{
            "patchId": "appwin.simoder.ui_gallery.main",
            "ownerModId": "simoder.ui_gallery",
            "ownerGeneration": 1,
            "view": "app.window",
            "slot": "window.root",
            "op": "append",
            "priority": 0,
            "node": windows_after[0].node,
        }]
    }))
    .unwrap();

    let rt = Runtime::new().unwrap();
    let ctx = Context::full(&rt).unwrap();
    ctx.with(|ctx| {
        let dom_shim = r#"
            var __nodesById = {};
            function makeEl(tag) {
                var el = {
                    tagName: String(tag).toUpperCase(),
                    _id: '',
                    className: '',
                    textContent: '',
                    src: '',
                    type: '',
                    value: '',
                    disabled: false,
                    style: {},
                    attrs: {},
                    children: [],
                    childNodes: [],
                    parentNode: null,
                    firstChild: null,
                    setAttribute: function (k, v) { this.attrs[k] = String(v); },
                    getAttribute: function (k) { return this.attrs[k] !== undefined ? this.attrs[k] : null; },
                    addEventListener: function () {},
                    removeEventListener: function () {},
                    getBoundingClientRect: function () { return { left: 0, top: 0, width: 240, height: 26, right: 240, bottom: 26 }; },
                    appendChild: function (c) { c.parentNode = this; this.children.push(c); this.childNodes.push(c); this.firstChild = this.children[0] || null; return c; },
                    insertBefore: function (c, ref) {
                        c.parentNode = this;
                        var idx = ref ? this.children.indexOf(ref) : -1;
                        if (idx === -1) { this.children.push(c); this.childNodes.push(c); }
                        else { this.children.splice(idx, 0, c); this.childNodes.splice(idx, 0, c); }
                        this.firstChild = this.children[0] || null;
                        return c;
                    },
                    removeChild: function (c) {
                        var idx = this.children.indexOf(c);
                        if (idx !== -1) { this.children.splice(idx, 1); this.childNodes.splice(idx, 1); }
                        this.firstChild = this.children[0] || null;
                        c.parentNode = null;
                    },
                    querySelectorAll: function (sel) {
                        var res = [];
                        function walk(n) {
                            if (sel === '[data-simoder-slot]' && n.attrs && n.attrs['data-simoder-slot']) res.push(n);
                            for (var i = 0; i < n.children.length; i += 1) walk(n.children[i]);
                        }
                        walk(this);
                        return res;
                    },
                    querySelector: function () { return null; }
                };
                Object.defineProperty(el, 'id', {
                    get: function () { return this._id; },
                    set: function (v) { this._id = String(v); if (v) __nodesById[this._id] = this; }
                });
                return el;
            }
            var doc = {
                head: makeEl('head'),
                body: makeEl('body'),
                documentElement: { clientWidth: 1280, clientHeight: 720 },
                createElement: function (t) { return makeEl(t); },
                getElementById: function (id) { return __nodesById[id] || null; },
                querySelectorAll: function (sel) { return doc.body.querySelectorAll(sel); },
                addEventListener: function () {}
            };
            var window = {
                document: doc,
                innerWidth: 1280,
                innerHeight: 720,
                __simoderMockPhase: 'launcher.menu',
                addEventListener: function () {},
                scrui: { gUIManager: { mLocaleManager: { mLocaleCode: 'en-us' } } }
            };
            var document = doc;
        "#;
        ctx.eval::<(), _>(dom_shim).unwrap();
        let applicator_es5 = std::fs::read_to_string(simoder_base_dir().join("ui/applicator.js")).unwrap();
        let invoke_expr = format!("var __simoderApply = {applicator_es5};");
        ctx.eval::<(), _>(invoke_expr.as_str()).unwrap();
        let apply_fn: rquickjs::Function = ctx.globals().get("__simoderApply").unwrap();

        let raw: String = apply_fn.call((sync_pkt.as_str(),)).unwrap();
        assert!(parse_sync_reply(&raw).unwrap().ok);
        ctx.eval::<(), _>(
            r#"
            var launcherBtn = document.getElementById('simoder-patch-simoder.base.mods-trigger-launcher');
            if (!launcherBtn) throw new Error('launcher mods trigger patch missing');
            var styleTag = document.getElementById('simoder-ui-styles');
            if (!styleTag || styleTag.textContent.indexOf('outline:none !important') === -1) throw new Error('missing focus outline suppression');
            "#,
        )
        .unwrap();

        ctx.eval::<(), _>("window.__simoderMockPhase = 'app.window';").unwrap();
        let win_raw: String = apply_fn.call((win_pkt.as_str(),)).unwrap();
        assert!(parse_sync_reply(&win_raw).unwrap().ok);
        ctx.eval::<(), _>(
            r#"
            var shellPatch = document.getElementById('simoder-patch-appwin.simoder.ui_gallery.main');
            if (!shellPatch || shellPatch.className.indexOf('simoder-launcher-shell') === -1) {
                throw new Error('AppWindow root must render simoder-launcher-shell, got: ' + (shellPatch ? shellPatch.className : 'null'));
            }
            function hasClass(n, cls) {
                if (n.className && n.className.indexOf(cls) !== -1) return true;
                for (var i = 0; i < n.children.length; i += 1) {
                    if (hasClass(n.children[i], cls)) return true;
                }
                return false;
            }
            if (!hasClass(shellPatch, 'simoder-custom-appbar')) throw new Error('missing simoder-custom-appbar');
            if (!hasClass(shellPatch, 'simoder-window-controls-tray')) throw new Error('missing simoder-window-controls-tray');
            if (!hasClass(shellPatch, 'simoder-split-view')) throw new Error('missing simoder-split-view');
            if (!hasClass(shellPatch, 'simoder-treetable')) throw new Error('missing simoder-treetable');
            "#,
        )
        .unwrap();
    });

    // 8) Revoking alpha.water removes its entry from gallery; revoking simoder.ui_gallery closes AppWindow and hides Development tab!
    host.revoke_mod_in_base("alpha.water");
    let win_after_alpha_revoke =
        serde_json::to_string(&runtime.app_windows_snapshot()[0].node).unwrap();
    assert!(!win_after_alpha_revoke.contains("Water Pressure Card"));

    // Native close removes the desired window so the worker cannot reopen it.
    runtime.push_app_window_events([AppWindowEvent {
        owner_generation: None,
        window_id: gallery_win.window_id.clone(),
        action: "window_closed".into(),
        target_id: None,
        value: None,
    }]);
    host.tick_ui()
        .expect("native window close must reach the window manager");
    assert!(runtime.app_windows_snapshot().is_empty());

    host.revoke_mod_in_base("simoder.ui_gallery");
    assert!(runtime.app_windows_snapshot().is_empty());
    runtime.push_ui_events([UiPatchEvent {
        owner_generation: None,
        patch_id: "simoder.base.mods-trigger-launcher".into(),
        action: "open_mods".into(),
        target_id: Some("mods_trigger_btn".into()),
        value: None,
    }]);
    host.tick_ui().unwrap();
    let (_rev, final_patches) = runtime.composed_ui_snapshot();
    let final_modal = final_patches
        .iter()
        .find(|p| p.patch_id == "simoder.base.mods-modal")
        .unwrap();
    assert!(
        !serde_json::to_string(&final_modal.node)
            .unwrap()
            .contains("\"id\":\"development\"")
    );
}

#[test]
fn native_css_fallback_drawables_and_scrui_game_layout_pipeline() {
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    runtime.register_game_layout(
        "Layouts/Palette/SpeedPanel.js",
        serde_json::json!({
            "instanceID": 100,
            "left": 0,
            "top": 0,
            "width": 200,
            "height": 80,
            "children": [
                {
                    "instanceID": 101,
                    "left": 10,
                    "top": 10,
                    "width": 180,
                    "height": 60,
                    "horizontalPinType": 2,
                    "verticalPinType": 2,
                    "drawable": { "type": 1, "nineSliceStyles": ["popup_white_glass_style"] }
                },
                {
                    "instanceID": 102,
                    "controlID": 555,
                    "type": "cButton",
                    "comment": "speed_play",
                    "left": 20,
                    "top": 20,
                    "width": 80,
                    "height": 30,
                    "drawable": { "type": 5, "cssStyles": ["HUDMenuButton", "HUDMenuButtonHover", "HUDMenuButtonSelect", "Tab_Btm_Off_Rounded"] },
                    "text": "Play",
                    "textStyle": "textNavBarHeaderBold"
                }
            ]
        }),
    );

    let patch = UiPatchDescriptor {
        patch_id: "test.native.layout".into(),
        owner_mod_id: "test.native".into(),
        owner_generation: 1,
        view: "launcher.menu".into(),
        slot: "modal.overlay".into(),
        op: UiPatchOp::Append,
        target: None,
        priority: 0,
        node: serde_json::from_value::<UiNode>(serde_json::json!({
            "kind": "modal",
            "id": "native_modal",
            "label": "Native Modal",
            "action": "close_modal",
            "children": [{
                "kind": "panel",
                "id": "native_panel",
                "children": [
                    { "kind": "input", "id": "native_input" },
                    {
                        "kind": "button",
                        "id": "native_btn",
                        "label": "Action",
                        "action": "do_action",
                        "drawable": {
                            "kind": "nine_slice",
                            "states": [
                                "btn-genericNormal",
                                "btn-genericRollover",
                                "btn-genericDown",
                                "btn-genericDisabled"
                            ],
                            "borderWidth": 12
                        }
                    },
                    {
                        "kind": "game_layout",
                        "id": "speed_layout",
                        "value": "Layouts/Palette/SpeedPanel.js",
                        "width": 320,
                        "height": 120,
                        "action": "layout_btn_click"
                    }
                ]
            }]
        }))
        .unwrap(),
    };

    let patches = [patch];
    let layouts = collect_referenced_game_layouts(&patches, |r| runtime.resolve_game_layout(r));
    assert!(
        layouts
            .references
            .contains_key("Layouts/Palette/SpeedPanel.js")
    );
    assert!(
        layouts
            .resources
            .contains_key("Layouts/Palette/SpeedPanel.js")
    );

    let legacy_layouts = layouts.resources.clone();
    let pkt_no_css = build_sync_packet_ext(
        1,
        0,
        &patches,
        std::collections::BTreeMap::new(),
        None,
        legacy_layouts.clone(),
        None,
    )
    .unwrap();
    let pkt_with_css = build_sync_packet_ext(
        2,
        0,
        &patches,
        std::collections::BTreeMap::new(),
        Some(".windowStyles{}\n.Panel_Background_AllRounded{background:#eee;}"),
        legacy_layouts,
        None,
    )
    .unwrap();

    let rt = Runtime::new().unwrap();
    let ctx = Context::full(&rt).unwrap();
    ctx.with(|ctx| {
        let dom_shim = r#"
            var __nodesById = {};
            function makeEl(tag) {
                var el = {
                    tagName: String(tag).toUpperCase(),
                    _id: '',
                    className: '',
                    textContent: '',
                    src: '',
                    type: '',
                    value: '',
                    disabled: false,
                    style: {},
                    attrs: {},
                    children: [],
                    childNodes: [],
                    parentNode: null,
                    firstChild: null,
                    setAttribute: function (k, v) { this.attrs[k] = String(v); },
                    getAttribute: function (k) { return this.attrs[k] !== undefined ? this.attrs[k] : null; },
                    appendChild: function (c) {
                        c.parentNode = this;
                        this.children.push(c);
                        this.childNodes.push(c);
                        this.firstChild = this.children[0] || null;
                        return c;
                    },
                    insertBefore: function (c, ref) {
                        c.parentNode = this;
                        var idx = ref ? this.children.indexOf(ref) : -1;
                        if (idx === -1) { this.children.push(c); this.childNodes.push(c); }
                        else { this.children.splice(idx, 0, c); this.childNodes.splice(idx, 0, c); }
                        this.firstChild = this.children[0] || null;
                        return c;
                    },
                    removeChild: function (c) {
                        var idx = this.children.indexOf(c);
                        if (idx !== -1) { this.children.splice(idx, 1); this.childNodes.splice(idx, 1); }
                        this.firstChild = this.children[0] || null;
                        c.parentNode = null;
                    },
                    querySelectorAll: function (sel) {
                        var res = [];
                        function walk(n) {
                            if (sel === '[data-simoder-slot]' && n.attrs && n.attrs['data-simoder-slot']) res.push(n);
                            for (var i = 0; i < n.children.length; i += 1) walk(n.children[i]);
                        }
                        walk(this);
                        return res;
                    },
                    querySelector: function () { return null; }
                };
                Object.defineProperty(el, 'id', {
                    get: function () { return this._id; },
                    set: function (v) { this._id = String(v); if (v) __nodesById[this._id] = this; }
                });
                return el;
            }
            var doc = {
                head: makeEl('head'),
                body: makeEl('body'),
                documentElement: { clientWidth: 1280, clientHeight: 720 },
                createElement: function (t) { return makeEl(t); },
                getElementById: function (id) { return __nodesById[id] || null; },
                querySelectorAll: function (sel) { return doc.body.querySelectorAll(sel); }
            };
            var window = {
                document: doc,
                innerWidth: 1280,
                innerHeight: 720,
                __simoderMockPhase: 'launcher.menu',
                scrui: { gUIManager: { mLocaleManager: { mLocaleCode: 'en-us' } } }
            };
            var document = doc;
        "#;
        ctx.eval::<(), _>(dom_shim).unwrap();
        let invoke_expr = format!("var __simoderApply = {BASE_APPLICATOR_ES5};");
        ctx.eval::<(), _>(invoke_expr.as_str()).unwrap();
        let apply_fn: rquickjs::Function = ctx.globals().get("__simoderApply").unwrap();

        let raw1: String = apply_fn.call((pkt_no_css.as_str(),)).unwrap();
        let reply1 = parse_sync_reply(&raw1).unwrap();
        assert!(reply1.needs_game_css, "Launcher without game CSS must request fallback injection");

        let raw2: String = apply_fn.call((pkt_with_css.as_str(),)).unwrap();
        let reply2 = parse_sync_reply(&raw2).unwrap();
        assert!(!reply2.needs_game_css, "Fallback CSS injection must satisfy needsGameCss");

        ctx.eval::<(), _>(
            r#"
            var styleTag = document.getElementById('simoder-ui-styles');
            if (!styleTag || styleTag.textContent.indexOf('-webkit-gradient') !== -1) {
                throw new Error('styles.css must not contain copied -webkit-gradient rules');
            }
            var fallbackTag = document.getElementById('simoder-game-css-fallback');
            if (!fallbackTag || fallbackTag.textContent.indexOf('Panel_Background_AllRounded') === -1) {
                throw new Error('game-css-fallback style tag missing');
            }
            var modal = document.getElementById('simoder-patch-test.native.layout');
            if (!modal || modal.className.indexOf('Panel_Background_AllRounded') === -1) {
                throw new Error('modal missing native Panel_Background_AllRounded class');
            }
            function findAttr(n, attr, val) {
                if (n.attrs && n.attrs[attr] === val) return n;
                for (var i = 0; i < n.children.length; i += 1) {
                    var found = findAttr(n.children[i], attr, val);
                    if (found) return found;
                }
                return null;
            }
            var layoutEl = findAttr(modal, 'data-simoder-target', 'speed_layout');
            if (!layoutEl || layoutEl.className.indexOf('simoder-game-layout') === -1) {
                throw new Error('GameLayout wrapper missing');
            }
            var stretched = findAttr(layoutEl, 'data-scrui-iid', '101');
            if (!stretched || stretched.style.width !== '300.00px' || stretched.style.height !== '100.00px') {
                throw new Error('PIN_STRETCH failed: ' + (stretched ? stretched.style.width + 'x' + stretched.style.height : 'null'));
            }
            var nineSlices = 0;
            for (var i = 0; i < stretched.children.length; i += 1) {
                if (stretched.children[i].attrs['data-simoder-nineslice'] === '1') nineSlices += 1;
            }
            if (nineSlices !== 9) {
                throw new Error('Expected 9 nine-slice pin elements, got ' + nineSlices);
            }
            var innerBtn = findAttr(layoutEl, 'data-scrui-iid', '102');
            if (!innerBtn || innerBtn.className.indexOf('HUDMenuButton') === -1 || typeof innerBtn.onclick !== 'function') {
                throw new Error('Inner scrui cButton missing HUDMenuButton or onclick');
            }
            innerBtn.onclick();
            "#,
        )
        .unwrap();

        let raw3: String = apply_fn.call((pkt_with_css.as_str(),)).unwrap();
        let reply3 = parse_sync_reply(&raw3).unwrap();
        assert_eq!(reply3.events.len(), 1);
        assert_eq!(reply3.events[0].action, "layout_btn_click");
        assert_eq!(reply3.events[0].target_id.as_deref(), Some("555"));
        assert_eq!(reply3.events[0].value.as_deref(), Some("speed_play"));
    });
}

#[test]
fn app_window_shell_handles_text_node_drag_targets_in_capture_phase() {
    let shell_src = include_str!("../src/app_windows/shell.rs");
    assert!(
        shell_src.contains("node.nodeType === 3"),
        "__simoderFindDragTarget must unwrap Text nodes (nodeType === 3) so clicking title text drags the window"
    );
    assert!(
        shell_src.contains("simoder-window-controls-tray"),
        "__simoderFindDragTarget must ignore clicks inside the window controls tray"
    );
}
/// Base owns raw CSS/font/layout composition end-to-end: the host sends raw resources only.
#[test]
fn base_composes_raw_game_css_and_layouts_delivered_by_host() {
    let rt = Runtime::new().unwrap();
    let ctx = Context::full(&rt).unwrap();
    ctx.with(|ctx| {
        let dom_shim = r#"
            var __nodesById = {};
            function makeEl(tag) {
                var el = {
                    tagName: String(tag).toUpperCase(), _id: "", className: "", textContent: "",
                    style: {}, attributes: {}, children: [], childNodes: [], parentNode: null, firstChild: null,
                    setAttribute: function (k, v) { this.attributes[k] = String(v); },
                    getAttribute: function (k) { return this.attributes[k] !== undefined ? this.attributes[k] : null; },
                    removeAttribute: function (k) { delete this.attributes[k]; },
                    appendChild: function (c) { c.parentNode = this; this.children.push(c); this.childNodes.push(c); this.firstChild = this.children[0] || null; return c; },
                    removeChild: function (c) { var i = this.children.indexOf(c); if (i !== -1) { this.children.splice(i, 1); } this.firstChild = this.children[0] || null; return c; },
                    querySelector: function () { return null; }, querySelectorAll: function () { return []; },
                    getBoundingClientRect: function () { return { left: 0, top: 0, right: 100, bottom: 20, width: 100, height: 20 }; }
                };
                Object.defineProperty(el, "id", { get: function () { return this._id; }, set: function (v) { this._id = String(v); if (v) __nodesById[v] = this; } });
                return el;
            }
            var doc = {
                head: makeEl("head"), body: makeEl("body"),
                documentElement: { clientWidth: 1280, clientHeight: 720 },
                createElement: makeEl,
                getElementById: function (id) { return __nodesById[id] || null; },
                querySelectorAll: function () { return []; },
                addEventListener: function () {}
            };
            var window = {
                document: doc, innerWidth: 1280, innerHeight: 720,
                __simoderMockPhase: "launcher.menu",
                addEventListener: function () {},
                scrui: { gUIManager: { mLocaleManager: { mLocaleCode: "en-us" } } },
                simcity: {}
            };
            var document = doc;
        "#;
        ctx.eval::<(), _>(dom_shim).unwrap();
        let applicator_es5 = std::fs::read_to_string(simoder_base_dir().join("ui/applicator.js")).unwrap();
        let invoke_expr = format!("var __simoderApply = {applicator_es5};");
        ctx.eval::<(), _>(invoke_expr.as_str()).unwrap();
        let apply_fn: rquickjs::Function = ctx.globals().get("__simoderApply").unwrap();
        let packet = serde_json::json!({
            "op": "sync", "revision": 1, "reloadGen": 0, "patches": [],
            "gameCssRaw": {
                "mode": "rewrite",
                "stylesheets": [{ "instance": "92319616", "text": "/* c */ .windowStyles{}
.Panel_Background_AllRounded{background:url('../Graphics/Common/foo.png');}" }],
                "fonts": [], "assets": {}
            },
            "gameLayoutsRaw": {
                "references": {
                    "Layouts/Palette/SpeedPanel.js": "Layouts/Palette/SpeedPanel.js",
                    "Layouts/Palette/SpeedPanel.js#555": "Layouts/Palette/SpeedPanel.js#555"
                },
                "resources": {
                    "Layouts/Palette/SpeedPanel.js": {
                        "instanceID": 100, "width": 200, "height": 80,
                        "children": [{ "instanceID": 101, "controlID": 555, "type": "cButton", "text": "Play" }]
                    }
                }
            }
        });
        let raw: String = apply_fn.call((packet.to_string().as_str(),)).unwrap();
        let reply = parse_sync_reply(&raw).unwrap();
        assert!(!reply.needs_game_css, "raw CSS composition must satisfy needsGameCss");
        ctx.eval::<(), _>(
            r#"
            var host = window.__simoderUiHost;
            var layout = host.gameLayouts["Layouts/Palette/SpeedPanel.js"];
            if (!layout || layout.width !== 200) throw new Error("raw layout not composed");
            var button = host.gameLayouts["Layouts/Palette/SpeedPanel.js#555"];
            if (!button || button.controlID !== 555) throw new Error("control-ID selection missing");
            var css = document.getElementById("simoder-game-css-fallback").textContent;
            if (css.indexOf('url("/game/asset/Graphics/Common/foo.png")') === -1) throw new Error("CSS URL not rewritten: " + css);
            "#,
        )
        .unwrap();
    });
}
