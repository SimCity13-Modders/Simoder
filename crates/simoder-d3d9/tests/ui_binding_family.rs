//! Binding-family assertions for the Windows UI exception recorded in ADR-0013.
//!
//! First-party Win32/COM calls use the single `windows-sys 0.61` binding family. `tao`/`wry`
//! remain release-enabled product dependencies and may pull `windows`/`webview2-com` as their
//! own transitive implementation details, but the host crate must never declare them directly.

use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/simoder-d3d9 sits two levels below the workspace root")
        .to_path_buf()
}

/// Return dependency declaration lines (trimmed, comments stripped) for a manifest.
fn dependency_lines(manifest: &str) -> Vec<String> {
    manifest
        .lines()
        .map(|line| line.split('#').next().unwrap_or("").trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

/// Whether a normalized manifest line declares dependency key `key`.
fn is_dep(line: &str, key: &str) -> bool {
    line.split(|ch: char| ch == '=' || ch == '.' || ch.is_whitespace())
        .next()
        .is_some_and(|candidate| candidate == key)
}

#[test]
fn first_party_win32_uses_one_windows_sys_family() {
    let root = workspace_root();
    let manifest = std::fs::read_to_string(root.join("crates/simoder-d3d9/Cargo.toml"))
        .expect("read simoder-d3d9 manifest");
    let lines = dependency_lines(&manifest);

    let windows_sys: Vec<&String> = lines
        .iter()
        .filter(|line| is_dep(line, "windows-sys"))
        .collect();
    assert_eq!(
        windows_sys.len(),
        1,
        "simoder-d3d9 declares windows-sys exactly once: {windows_sys:?}"
    );
    assert!(
        windows_sys[0].contains("\"0.61\""),
        "the host binding family is windows-sys 0.61: {}",
        windows_sys[0]
    );

    // ADR-0013: AppWindows are user-facing product capability and stay in release.
    assert!(
        lines.iter().any(|line| is_dep(line, "tao")),
        "tao remains a release dependency"
    );
    assert!(
        lines.iter().any(|line| is_dep(line, "wry")),
        "wry remains a release dependency"
    );
    assert!(
        !lines
            .iter()
            .any(|line| is_dep(line, "tao") && line.contains("optional")),
        "tao is not behind a release-off feature (ADR-0013)"
    );
    assert!(
        !lines
            .iter()
            .any(|line| is_dep(line, "wry") && line.contains("optional")),
        "wry is not behind a release-off feature (ADR-0013)"
    );

    // First-party code must not declare a second Windows binding family directly.
    for forbidden in ["windows", "windows-core", "webview2-com"] {
        assert!(
            !lines.iter().any(|line| is_dep(line, forbidden)),
            "first-party dependency '{forbidden}' is forbidden by ADR-0013; use windows-sys"
        );
    }
}

#[test]
fn no_workspace_crate_declares_a_second_windows_sys_family() {
    let root = workspace_root();
    let mut versions = Vec::new();
    for entry in std::fs::read_dir(root.join("crates")).expect("read crates directory") {
        let path = entry
            .expect("crate directory entry")
            .path()
            .join("Cargo.toml");
        let Ok(manifest) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in dependency_lines(&manifest) {
            if is_dep(&line, "windows-sys") {
                versions.push((path.clone(), line));
            }
        }
    }
    assert!(!versions.is_empty(), "simoder-d3d9 declares windows-sys");
    for (path, line) in &versions {
        assert!(
            line.contains("\"0.61\""),
            "{} declares a non-0.61 windows-sys family: {line}",
            path.display()
        );
    }
}
