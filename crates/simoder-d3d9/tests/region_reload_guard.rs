use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use simoder_d3d9::region_engine::{CityDimensionProfile, global_region_registry};
use simoder_d3d9::{
    BaseRuntimeHost, IntegratedSimoderRuntime, ModReloadDraft, REGION_HOT_RELOAD_REFUSED,
    RuntimeOnlyModsBackend, UiStateHost,
};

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

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

const SCHEMA2_MANIFEST: &str = "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n[metadata]\nid = \"test.regionmod\"\nname = \"Region Mod\"\nauthor = \"Test\"\nversion = \"0.1.0\"\ndescription = \"declares a region via region.toon\"\n\n[scripts]\nlanguage = \"luau\"\nentry = \"scripts/init.luau\"\nmemoryMiB = 8\nbudgetMs = 2\n";
const SCRIPT: &str = "return { onEnable = function() end }\n";

#[test]
fn reloading_a_region_declaring_mod_is_refused_and_keeps_the_live_profile() {
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    let backend = Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));
    let host = BaseRuntimeHost::start_from_base_dir(&simoder_base_dir(), runtime.clone(), backend)
        .unwrap();
    let package = tempfile::tempdir().unwrap();
    let root = package.path();
    let entry = root.join("scripts/init.luau");
    write(root, "mod.toml", SCHEMA2_MANIFEST);
    write(root, "scripts/init.luau", SCRIPT);
    std::fs::create_dir(root.join("assets")).unwrap();
    std::fs::write(root.join("assets/superflat.package"), b"placeholder").unwrap();
    std::fs::write(root.join("region.toon"), "name = \"superflat\"\n").unwrap();

    let id = "test.regionmod";
    let environment = 0xE11F_2425_u64;
    // Built through the production default resolver: 8 km → Balanced.
    let declared = CityDimensionProfile::new(8192, 512, 1024, 512, 2048)
        .unwrap()
        .resolve_layer_variant()
        .expect("test profile resolves");
    // The startup legacy declaration applies the region profile under the mod id (apply_region);
    // simulate that declared registration in the registry.
    let startup = ModReloadDraft {
        owner: id.to_owned(),
        generation: 1,
        windows: Default::default(),
        keybinds: Vec::new(),
        ui_actions: Default::default(),
        ui_patches: None,
        region_environments: vec![(environment, declared)],
        prop_commands: Vec::new(),
    };
    runtime.publish_mod_reload(startup).unwrap();
    assert_eq!(global_region_registry().owner_profiles(id).len(), 1);

    // A script edit that would normally reload the generation (win32_ui_sync path).
    write(
        root,
        "scripts/init.luau",
        "return { onEnable = function() print('edited') end }\n",
    );
    let published = AtomicUsize::new(0);
    let error = host
        .reload_luau_mod(id, 2, root, &entry, |draft| {
            published.fetch_add(1, Ordering::SeqCst);
            runtime.publish_mod_reload(draft)
        })
        .expect_err("a region-declaring mod reload must be refused");
    assert!(
        error.contains(REGION_HOT_RELOAD_REFUSED),
        "named reason missing: {error}"
    );
    assert!(error.contains(id), "mod id missing: {error}");
    assert!(
        error.contains("legacy region.toon"),
        "declaration missing: {error}"
    );
    assert_eq!(
        published.load(Ordering::SeqCst),
        0,
        "refused reload must not publish a generation"
    );
    assert_eq!(
        global_region_registry().owner_profiles(id),
        vec![(environment, declared)],
        "the declared region profile must stay registered (no silent prune / vanilla fallback)"
    );
}

#[test]
fn schema4_region_mods_are_refused_and_non_region_mods_still_hot_reload() {
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    let backend = Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));
    let host = BaseRuntimeHost::start_from_base_dir(&simoder_base_dir(), runtime.clone(), backend)
        .unwrap();

    // Schema 4 region mod root: reload refused before any staging, named reason carries the kind.
    let region_package = tempfile::tempdir().unwrap();
    let region_root = region_package.path();
    write(
        region_root,
        "mod.toml",
        "schemaVersion = 4\ncontract = \"simoder.region\"\n\n[[regions]]\nname = \"test\"\n",
    );
    write(region_root, "scripts/init.luau", SCRIPT);
    let entry = region_root.join("scripts/init.luau");
    let published = AtomicUsize::new(0);
    let error = host
        .reload_luau_mod("test.schema4", 2, region_root, &entry, |_draft| {
            published.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .expect_err("schema-4 region mod reload must be refused");
    assert!(error.contains(REGION_HOT_RELOAD_REFUSED), "{error}");
    assert!(error.contains("schema-4 mod.toml"), "{error}");
    assert_eq!(published.load(Ordering::SeqCst), 0);

    // An ordinary schema-2 script mod (no region declaration) keeps hot reloading.
    let script_package = tempfile::tempdir().unwrap();
    let script_root = script_package.path();
    write(
        script_root,
        "mod.toml",
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n[metadata]\nid = \"test.scriptmod\"\nname = \"Script Mod\"\nauthor = \"Test\"\nversion = \"0.1.0\"\ndescription = \"hot-reloadable\"\n\n[scripts]\nlanguage = \"luau\"\nentry = \"scripts/init.luau\"\nmemoryMiB = 8\nbudgetMs = 2\n",
    );
    write(script_root, "scripts/init.luau", SCRIPT);
    let script_entry = script_root.join("scripts/init.luau");
    let published = AtomicUsize::new(0);
    host.reload_luau_mod("test.scriptmod", 2, script_root, &script_entry, |draft| {
        published.fetch_add(1, Ordering::SeqCst);
        runtime.publish_mod_reload(draft)
    })
    .expect("a non-region script mod must still hot reload");
    assert_eq!(published.load(Ordering::SeqCst), 1);
}
#[test]
#[cfg_attr(
    target_arch = "x86",
    ignore = "x86 native installer requires the verified retail loader bootstrap batch; hook reload is covered on x64"
)]
fn successful_reload_retires_old_generation_hooks_and_failed_reload_keeps_them() {
    use simoder_d3d9::hooks::{
        HookFrame, NativeValue, global_hook_registry, target_descriptor, targets,
    };
    use targets::ids;

    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    let backend = Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));
    let host = BaseRuntimeHost::start_from_base_dir(&simoder_base_dir(), runtime.clone(), backend)
        .unwrap();
    let package = tempfile::tempdir().unwrap();
    let root = package.path();
    let id = "test.hookreload";
    write(
        root,
        "mod.toml",
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n[metadata]\nid = \"test.hookreload\"\nname = \"Hook Reload\"\nauthor = \"Test\"\nversion = \"0.1.0\"\ndescription = \"installs a runtime hook\"\n\n[scripts]\nlanguage = \"luau\"\nentry = \"scripts/init.luau\"\nmemoryMiB = 8\nbudgetMs = 2\n",
    );
    write(
        root,
        "scripts/init.luau",
        "return { onEnable = function(api)\n    api.hooks.PostHook('trafficEntryLaneChoice', 'reload-marker', function(self, a, b, c)\n        return 99\n    end)\nend }\n",
    );
    let entry = root.join("scripts/init.luau");
    host.run_sandboxed_mod_from_dir(id, id, 1, root, "init", "onEnable")
        .expect("initial mod enable installs a runtime hook");

    let target = target_descriptor(ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target");
    let dispatch = || {
        global_hook_registry().dispatch_with(
            ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookFrame::new(
                target,
                0,
                vec![
                    NativeValue::U32(1),
                    NativeValue::U32(2),
                    NativeValue::U32(3),
                ],
            )
            .expect("frame"),
            |frame: &mut HookFrame| {
                let NativeValue::U32(a) = frame.arg(0)? else {
                    unreachable!()
                };
                let NativeValue::U32(b) = frame.arg(1)? else {
                    unreachable!()
                };
                let NativeValue::U32(c) = frame.arg(2)? else {
                    unreachable!()
                };
                frame.set_body_return(NativeValue::U32(a + b + c))
            },
        )
    };
    assert_eq!(
        dispatch().frame.get_return(),
        Some(NativeValue::U32(99)),
        "generation 1 runtime hook runs after load"
    );
    let records = global_hook_registry().hooks_for_target(ids::TRAFFIC_ENTRY_LANE_CHOICE);
    assert_eq!(
        records.len(),
        1,
        "one generation-1 hook record: {records:?}"
    );
    assert_eq!(records[0].owner.generation, 1);

    // A rejected reload keeps the previous generation and its runtime hook intact.
    write(
        root,
        "scripts/init.luau",
        "return { onEnable = function(api) end }\n",
    );
    let error = host
        .reload_luau_mod(id, 2, root, &entry, |_draft| Err("package changed".into()))
        .expect_err("failed publish rejects the reload");
    assert!(error.contains("package changed"), "{error}");
    assert_eq!(
        dispatch().frame.get_return(),
        Some(NativeValue::U32(99)),
        "failed reload keeps the old generation's hook"
    );
    let records = global_hook_registry().hooks_for_target(ids::TRAFFIC_ENTRY_LANE_CHOICE);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].owner.generation, 1);

    // A successful reload publishes generation 3 and retires generation 1's non-adopted hooks;
    // the new generation declares no hook, so dispatch reaches the base body.
    host.reload_luau_mod(id, 3, root, &entry, |draft| {
        runtime.publish_mod_reload(draft)
    })
    .expect("generation 3 reload publishes");
    assert_eq!(
        dispatch().frame.get_return(),
        Some(NativeValue::U32(6)),
        "stale generation-1 hook no longer runs after a successful reload"
    );
    let records = global_hook_registry().hooks_for_target(ids::TRAFFIC_ENTRY_LANE_CHOICE);
    assert!(
        records.iter().all(|record| record.owner.mod_id != id),
        "old generation records were removed: {records:?}"
    );
    assert_eq!(global_hook_registry().uninstall_owner(id), 0);
}
