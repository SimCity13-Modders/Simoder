//! Regression tests for Mods UI refresh orchestration and error-path live reconciliation.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

use simoder_core::{Digest, Sha256, hex};
use simoder_mods::{
    ModState, NativeModStatus, NativeModUiRecord, NativeTrustDecision, NativeTrustStore, SdHandle,
};

use super::*;
use crate::native_candidate_scan::scan_refreshed_native_candidates;
use crate::pe::{COFF_MACHINE_X86, IMAGE_SCN_MEM_EXECUTE};
use crate::runtime::NativeModCandidateState;

/// Write a valid authoring patch mod under `dir`.
fn write_authoring_patch_mod(dir: &Path, id: &str, name: &str) {
    fs::create_dir_all(dir).expect("create mod directory");
    let manifest = r#"schemaVersion = 2
format = "simoder.authoring"

[metadata]
id = "__ID__"
name = "__NAME__"
version = "1.0.0"
author = "tester"

[[patches]]
target = { type = "0x00B1B104", group = "0x61EFC000", instance = "0x719436BD" }
[[patches.properties]]
id = "0x09AE19D7"
type = "float"
operation = "set"
value = 345.0
"#
    .replace("__ID__", id)
    .replace("__NAME__", name);
    fs::write(dir.join("mod.toml"), manifest).expect("write mod.toml");
}

/// Build a minimal valid x86 PE32 image accepted by [`crate::pe::Pe32Image::parse`].
fn synthetic_pe32() -> Vec<u8> {
    let mut image = vec![0_u8; 0x220];
    image[0] = b'M';
    image[1] = b'Z';
    let nt: usize = 0x80;
    image[0x3C..0x40].copy_from_slice(&(nt as u32).to_le_bytes());
    image[nt..nt + 4].copy_from_slice(b"PE\0\0");
    image[nt + 4..nt + 6].copy_from_slice(&COFF_MACHINE_X86.to_le_bytes());
    image[nt + 6..nt + 8].copy_from_slice(&1_u16.to_le_bytes());
    image[nt + 20..nt + 22].copy_from_slice(&96_u16.to_le_bytes());
    image[nt + 24..nt + 26].copy_from_slice(&0x010B_u16.to_le_bytes());
    image[nt + 24 + 16..nt + 24 + 20].copy_from_slice(&0x1000_u32.to_le_bytes());
    image[nt + 24 + 28..nt + 24 + 32].copy_from_slice(&0x0040_0000_u32.to_le_bytes());
    image[nt + 24 + 56..nt + 24 + 60].copy_from_slice(&0x2000_u32.to_le_bytes());
    let section = nt + 24 + 96;
    image[section..section + 8].copy_from_slice(b".text\0\0\0");
    image[section + 8..section + 12].copy_from_slice(&32_u32.to_le_bytes());
    image[section + 12..section + 16].copy_from_slice(&0x1000_u32.to_le_bytes());
    image[section + 16..section + 20].copy_from_slice(&32_u32.to_le_bytes());
    image[section + 20..section + 24].copy_from_slice(&0x200_u32.to_le_bytes());
    image[section + 36..section + 40]
        .copy_from_slice(&(IMAGE_SCN_MEM_EXECUTE | 0x20).to_le_bytes());
    image[0x200] = 0xC3;
    image
}

/// Write one `[native]` mod directory with an optional manifest SHA-256 pin.
fn write_native_mod(
    dir: &Path,
    id: &str,
    name: &str,
    dll_name: &str,
    dll_bytes: &[u8],
    sha256_pin: Option<&str>,
) {
    fs::create_dir_all(dir).expect("create native mod directory");
    fs::write(dir.join(dll_name), dll_bytes).expect("write native dll");
    let sha_line = sha256_pin
        .map(|sha| format!("sha256 = \"{sha}\"\n"))
        .unwrap_or_default();
    let manifest = format!(
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"{id}\"\nname = \"{name}\"\nversion = \"1.0.0\"\nauthor = \"tester\"\n\n\
         [native]\nentry = \"{dll_name}\"\nabi = 2\n{sha_line}"
    );
    fs::write(dir.join("mod.toml"), manifest).expect("write native mod.toml");
}

/// Build one native candidate state for reconciliation tests.
fn native_candidate(
    mod_id: &str,
    name: &str,
    sha256: &str,
    status: NativeModStatus,
    owner: Option<SdHandle>,
) -> NativeModCandidateState {
    NativeModCandidateState {
        record: NativeModUiRecord {
            mod_id: mod_id.to_string(),
            name: name.to_string(),
            version: "1.0.0".to_string(),
            entry: "probe.dll".to_string(),
            sha256: sha256.to_string(),
            status,
            diagnostic: None,
        },
        dll_path: PathBuf::from(format!("mods/{mod_id}/probe.dll")),
        mapped_image_bytes: 0x2000,
        source_size_bytes: 512,
        owner,
        trust_path: PathBuf::from("simoder/native_trust.toon"),
    }
}

#[test]
fn refresh_mods_reconciles_after_manager_error_retires_missing_active_mod() {
    // Even without a booted manager the reconciliation hook still runs after the error.
    let unbooted = IntegratedSimoderRuntime::new();
    let reconciled = Cell::new(false);
    let error = refresh_mods_and_reconcile(&unbooted, || reconciled.set(true))
        .expect_err("unmanaged runtime must fail refresh");
    assert!(error.contains("ModManager unavailable"), "{error}");
    assert!(
        reconciled.get(),
        "reconciliation must run after an error result"
    );

    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    fs::create_dir_all(root.join("SimCity")).unwrap();
    fs::create_dir_all(root.join("System32")).unwrap();
    let runtime = IntegratedSimoderRuntime::new();
    runtime
        .boot(
            &root.join("SimCity").join("d3d9.dll"),
            &root.join("SimCity").join("SimCity.exe"),
            &root.join("System32"),
            1000,
        )
        .expect("boot temporary runtime");
    runtime
        .with_mod_manager_mut(|maybe| maybe.expect("ModManager").initialize())
        .expect("initialize ModManager");

    let mod_dir = root.join("mods").join("ActiveMod");
    write_authoring_patch_mod(&mod_dir, "refresh.active", "Active Mod");
    runtime.with_mod_manager_mut(|maybe| {
        let mgr = maybe.expect("ModManager");
        mgr.refresh().expect("discover active mod");
        mgr.set_enabled("refresh.active", true)
            .expect("enable active mod");
    });
    let state_path = root.join("simoder").join("state.toon");
    assert!(
        state_path.is_file(),
        "enable must persist state.toon at {}",
        state_path.display()
    );

    // Success path: the reconciliation hook runs and the active mod stays enabled.
    let reconciled = Cell::new(false);
    refresh_mods_and_reconcile(&runtime, || reconciled.set(true)).expect("refresh succeeds");
    assert!(
        reconciled.get(),
        "reconciliation must run after a successful refresh"
    );
    let enabled = runtime.with_mod_manager_mut(|maybe| maybe.expect("ModManager").enabled_order());
    assert_eq!(enabled, vec!["refresh.active".to_string()]);

    // Error path: refresh retires the missing active mod before state persistence fails
    // (state.toon replaced by a directory). The reconciliation hook must still run so the Win32
    // backend can reconcile sandboxed Luau mods and raw resources with the retired manager state.
    fs::remove_dir_all(&mod_dir).unwrap();
    fs::remove_file(&state_path).unwrap();
    fs::create_dir_all(&state_path).unwrap();
    let reconciled = Cell::new(false);
    let error = refresh_mods_and_reconcile(&runtime, || reconciled.set(true))
        .expect_err("unwritable state.toon must fail refresh");
    assert!(!error.is_empty());
    assert!(
        reconciled.get(),
        "reconciliation must run even when refresh returns Err"
    );
    let (missing, enabled) = runtime.with_mod_manager_mut(|maybe| {
        let mgr = maybe.expect("ModManager");
        (
            mgr.snapshot()
                .into_iter()
                .any(|entry| entry.id == "refresh.active" && entry.state == ModState::Missing),
            mgr.enabled_order(),
        )
    });
    assert!(
        missing,
        "missing active mod must be marked Missing before persistence fails"
    );
    assert!(
        enabled.is_empty(),
        "missing active mod must be retired from enabled_order: {enabled:?}"
    );
}

#[test]
fn refresh_discovers_new_native_candidate_as_pending_approval() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mods_root = temp.path().join("mods");
    let trust_path = temp.path().join("native_trust.toon");
    let dll = synthetic_pe32();
    let sha = hex::encode(Sha256::digest(&dll));
    write_native_mod(
        &mods_root.join("NativeProbe"),
        "refresh.native",
        "Native Probe",
        "probe.dll",
        &dll,
        Some(&sha),
    );

    let runtime = IntegratedSimoderRuntime::new();
    let scanned =
        scan_refreshed_native_candidates(&mods_root, &NativeTrustStore::new(), &trust_path)
            .expect("scan native mods");
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].record.mod_id, "refresh.native");
    assert_eq!(scanned[0].record.status, NativeModStatus::PendingApproval);
    assert_eq!(scanned[0].record.sha256, sha);
    assert!(scanned[0].owner.is_none());
    runtime.reconcile_refreshed_native_candidates(scanned);

    let discovered = runtime
        .get_native_candidate("refresh.native")
        .expect("new native candidate must appear after refresh");
    assert_eq!(discovered.record.status, NativeModStatus::PendingApproval);
    assert!(discovered.owner.is_none());

    // An explicitly denied trust entry is reflected as Denied, never Active.
    let mut denied_store = NativeTrustStore::new();
    denied_store
        .set_decision(
            "refresh.native",
            "probe.dll",
            &sha,
            NativeTrustDecision::Denied,
        )
        .expect("record denial");
    let scanned = scan_refreshed_native_candidates(&mods_root, &denied_store, &trust_path)
        .expect("rescan denied native mod");
    assert_eq!(scanned[0].record.status, NativeModStatus::Denied);
    runtime.reconcile_refreshed_native_candidates(scanned);
    assert_eq!(
        runtime
            .get_native_candidate("refresh.native")
            .expect("denied candidate stays listed")
            .record
            .status,
        NativeModStatus::Denied
    );

    // Even a previously approved hash is not auto-loaded by Refresh: it stays PendingApproval
    // until the user approves it through the Mods UI admission path.
    let mut approved_store = NativeTrustStore::new();
    approved_store
        .set_decision(
            "refresh.native",
            "probe.dll",
            &sha,
            NativeTrustDecision::Approved,
        )
        .expect("record approval");
    let scanned = scan_refreshed_native_candidates(&mods_root, &approved_store, &trust_path)
        .expect("rescan previously approved native mod");
    assert_eq!(scanned[0].record.status, NativeModStatus::PendingApproval);
    assert!(scanned[0].owner.is_none());
}

#[test]
fn refresh_recovers_failed_and_missing_native_candidate_to_pending_approval() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mods_root = temp.path().join("mods");
    let trust_path = temp.path().join("native_trust.toon");
    let mod_dir = mods_root.join("RecoverMod");
    let trust_store = NativeTrustStore::new();
    let runtime = IntegratedSimoderRuntime::new();

    // Invalid PE32 bytes produce a Failed candidate with a diagnostic.
    write_native_mod(
        &mod_dir,
        "refresh.recover",
        "Recover Native",
        "recover.dll",
        b"not-a-pe32-image",
        None,
    );
    let scanned = scan_refreshed_native_candidates(&mods_root, &trust_store, &trust_path)
        .expect("scan broken native mod");
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].record.status, NativeModStatus::Failed);
    assert!(
        scanned[0]
            .record
            .diagnostic
            .as_deref()
            .is_some_and(|diagnostic| diagnostic.contains("PE32")),
        "PE32 failure diagnostic expected: {:?}",
        scanned[0].record.diagnostic
    );
    runtime.reconcile_refreshed_native_candidates(scanned);
    assert_eq!(
        runtime
            .get_native_candidate("refresh.recover")
            .expect("failed candidate is listed")
            .record
            .status,
        NativeModStatus::Failed
    );

    // Fixing the DLL and manifest SHA-256 pin recovers it to PendingApproval (never auto-Active).
    let dll = synthetic_pe32();
    let sha = hex::encode(Sha256::digest(&dll));
    write_native_mod(
        &mod_dir,
        "refresh.recover",
        "Recover Native",
        "recover.dll",
        &dll,
        Some(&sha),
    );
    let scanned = scan_refreshed_native_candidates(&mods_root, &trust_store, &trust_path)
        .expect("scan fixed native mod");
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].record.status, NativeModStatus::PendingApproval);
    assert_eq!(scanned[0].record.sha256, sha);
    runtime.reconcile_refreshed_native_candidates(scanned);
    let recovered = runtime
        .get_native_candidate("refresh.recover")
        .expect("recovered candidate is listed");
    assert_eq!(recovered.record.status, NativeModStatus::PendingApproval);
    assert_eq!(recovered.record.sha256, sha);
    assert!(recovered.record.diagnostic.is_none());
    assert!(recovered.owner.is_none());

    // A mismatched manifest SHA-256 pin fails strict manifest validation, so Refresh omits the
    // candidate and removes the stale non-active entry.
    write_native_mod(
        &mod_dir,
        "refresh.recover",
        "Recover Native",
        "recover.dll",
        &dll,
        Some(&"0".repeat(64)),
    );
    let scanned = scan_refreshed_native_candidates(&mods_root, &trust_store, &trust_path)
        .expect("scan mismatched manifest pin");
    assert!(scanned.is_empty());
    runtime.reconcile_refreshed_native_candidates(scanned);
    assert!(runtime.get_native_candidate("refresh.recover").is_none());

    // Fixing the pin makes the missing candidate reappear as PendingApproval.
    write_native_mod(
        &mod_dir,
        "refresh.recover",
        "Recover Native",
        "recover.dll",
        &dll,
        Some(&sha),
    );
    let scanned = scan_refreshed_native_candidates(&mods_root, &trust_store, &trust_path)
        .expect("scan restored manifest pin");
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].record.status, NativeModStatus::PendingApproval);
    runtime.reconcile_refreshed_native_candidates(scanned);
    assert_eq!(
        runtime
            .get_native_candidate("refresh.recover")
            .expect("restored candidate is listed")
            .record
            .status,
        NativeModStatus::PendingApproval
    );
}

#[test]
fn refresh_leaves_active_native_candidate_and_handle_untouched() {
    let runtime = IntegratedSimoderRuntime::new();
    let handle = SdHandle {
        slot: 4,
        generation: 9,
    };
    let original = native_candidate(
        "refresh.active",
        "Active Original",
        &"a".repeat(64),
        NativeModStatus::Active,
        Some(handle),
    );
    runtime.register_native_candidate(original.clone());

    let mut replacement = native_candidate(
        "refresh.active",
        "Changed On Disk",
        &"b".repeat(64),
        NativeModStatus::PendingApproval,
        None,
    );
    replacement.record.version = "2.0.0".to_string();
    replacement.record.entry = "changed.dll".to_string();
    replacement.record.diagnostic = Some("ignored refresh record".to_string());
    replacement.dll_path = PathBuf::from("mods/refresh.active/changed.dll");
    replacement.mapped_image_bytes = 0x3000;
    replacement.source_size_bytes = 4_321;

    runtime.reconcile_refreshed_native_candidates(vec![replacement]);
    let after = runtime
        .get_native_candidate("refresh.active")
        .expect("active candidate must stay listed");
    assert_eq!(after.record, original.record);
    assert_eq!(after.owner, Some(handle));
    assert_eq!(after.record.status, NativeModStatus::Active);
    assert_eq!(after.record.sha256, "a".repeat(64));
    assert_eq!(after.dll_path, original.dll_path);
    assert_eq!(after.mapped_image_bytes, original.mapped_image_bytes);
    assert_eq!(after.source_size_bytes, original.source_size_bytes);
    assert_eq!(after.trust_path, original.trust_path);

    // Even when the scan omits the active mod, Refresh preserves it completely intact.
    runtime.reconcile_refreshed_native_candidates(Vec::new());
    let still_active = runtime
        .get_native_candidate("refresh.active")
        .expect("active candidate survives an empty refresh");
    assert_eq!(still_active.record, original.record);
    assert_eq!(still_active.owner, Some(handle));
}

#[test]
fn refresh_removes_deleted_non_active_native_candidate() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mods_root = temp.path().join("mods");
    let trust_path = temp.path().join("native_trust.toon");
    let mod_dir = mods_root.join("DeletedMod");
    let dll = synthetic_pe32();
    let sha = hex::encode(Sha256::digest(&dll));
    write_native_mod(
        &mod_dir,
        "refresh.deleted",
        "Deleted Native",
        "deleted.dll",
        &dll,
        Some(&sha),
    );

    let runtime = IntegratedSimoderRuntime::new();
    let trust_store = NativeTrustStore::new();
    let scanned = scan_refreshed_native_candidates(&mods_root, &trust_store, &trust_path)
        .expect("initial scan");
    runtime.reconcile_refreshed_native_candidates(scanned);
    assert!(runtime.get_native_candidate("refresh.deleted").is_some());

    fs::remove_dir_all(&mod_dir).expect("delete native mod directory");
    let scanned = scan_refreshed_native_candidates(&mods_root, &trust_store, &trust_path)
        .expect("rescan after deletion");
    assert!(scanned.is_empty());
    runtime.reconcile_refreshed_native_candidates(scanned);
    assert!(
        runtime.get_native_candidate("refresh.deleted").is_none(),
        "deleted non-active native candidate must be removed by refresh"
    );
}
