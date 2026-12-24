//! Schema 2 `renderer.shader` capability declaration for shader-pack mods.

use std::sync::Arc;

use simoder_mods::{ModManager, PatchRegistry, RuntimeCapability, load_mod_definition};

fn write_manifest(dir: &std::path::Path, body: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("mod.toml"), body).unwrap();
}

#[test]
fn pack_only_mod_declares_renderer_shader_capability() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("author.poc");
    write_manifest(
        &dir,
        r#"schemaVersion = 2
format = "simoder.authoring"
requiredCapabilities = ["renderer.shader"]

[metadata]
id = "author.poc"
name = "Shader PoC"
version = "0.1.0"
"#,
    );
    let definition =
        load_mod_definition(&dir).expect("pack-only mod with renderer.shader capability");
    assert!(definition.has_capability(RuntimeCapability::RendererShader));
    assert!(!definition.has_capability(RuntimeCapability::ResourceRegister));
}

#[test]
fn unknown_or_undeclared_capabilities_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("bad");
    write_manifest(
        &dir,
        r#"schemaVersion = 2
format = "simoder.authoring"
requiredCapabilities = ["renderer.magic"]

[metadata]
id = "bad"
name = "Bad"
version = "0.1.0"
"#,
    );
    let error = load_mod_definition(&dir).unwrap_err().to_string();
    assert!(
        error.contains("unknown required runtime capability"),
        "{error}"
    );

    let empty = temp.path().join("empty");
    write_manifest(
        &empty,
        r#"schemaVersion = 2
format = "simoder.authoring"

[metadata]
id = "empty"
name = "Empty"
version = "0.1.0"
"#,
    );
    let error = load_mod_definition(&empty).unwrap_err().to_string();
    assert!(error.contains("must declare at least one"), "{error}");
}

#[test]
fn host_tool_owner_namespace_cannot_be_claimed_by_a_mod() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("simoder.renderer");
    write_manifest(
        &dir,
        r#"schemaVersion = 2
format = "simoder.authoring"
requiredCapabilities = ["renderer.shader"]

[metadata]
id = "simoder.renderer"
name = "Collision"
version = "0.1.0"
"#,
    );
    let error = load_mod_definition(&dir).unwrap_err().to_string();
    assert!(
        error.contains("reserved mod ID 'simoder.renderer'"),
        "{error}"
    );
}

#[test]
fn manager_reports_live_manifest_capability_for_discovered_mod() {
    let temp = tempfile::tempdir().unwrap();
    let mods_dir = temp.path().join("mods");
    // The directory name is intentionally different from metadata.id, matching the example mod
    // layout (`examples/FilmicGradeShader` with id `simoder.filmic-grade`).
    let dir = mods_dir.join("FilmicGradeShader");
    write_manifest(
        &dir,
        r#"schemaVersion = 2
format = "simoder.authoring"
requiredCapabilities = ["renderer.shader"]

[metadata]
id = "simoder.filmic-grade"
name = "Filmic Grade"
version = "0.1.0"
"#,
    );
    let manager = ModManager::new(
        &mods_dir,
        temp.path().join("state.toon"),
        Arc::new(PatchRegistry::new()),
    );
    manager.initialize().unwrap();
    assert!(manager.mod_has_capability("simoder.filmic-grade", RuntimeCapability::RendererShader));
    assert!(!manager.mod_has_capability("simoder.other", RuntimeCapability::RendererShader));
    // The mod is disabled after discovery, so refresh can update its record definition and
    // revoke the cached capability without an active reload requiring the mod to stay valid.
    manager.set_enabled("simoder.filmic-grade", true).unwrap();
    manager.set_enabled("simoder.filmic-grade", false).unwrap();
    // Removing the capability from the manifest and refreshing must revoke the live answer.
    write_manifest(
        &dir,
        r#"schemaVersion = 2
format = "simoder.authoring"

[metadata]
id = "simoder.filmic-grade"
name = "Filmic Grade"
version = "0.1.0"
"#,
    );
    manager.refresh().unwrap();
    assert!(!manager.mod_has_capability("simoder.filmic-grade", RuntimeCapability::RendererShader));
}
