//! Offline proof of the mount-level compiled-surface lane report rendered into the always-on
//! `surface-lane` observation (consumed by the diagnostic mod's `get_surface_lane` tool).
//!
//! The report is produced by `build_in_memory_dbpf_bytes_for_profile_with_report` for a declared
//! payload set and a region profile: a vanilla mount records `retail-copied`, a custom profile
//! records `substituted`, and a rejected payload keeps its diagnostic so the observation explains
//! why a mount failed closed. This file exercises the synthetic payloads only; the real-retail
//! counts are asserted in `surface_mount_retail.rs`.

use simoder_core::{Digest, Sha256};
use simoder_d3d9::{
    CityDimensionProfile, SurfaceLaneOutcome, SurfaceLaneReport,
    build_in_memory_dbpf_bytes_for_profile_with_report,
};
use simoder_mods::{ActiveRawResource, RawResourceOperation};

fn sha256_hex(bytes: &[u8]) -> String {
    simoder_core::hex::encode(Sha256::digest(bytes))
}

fn active_resource(id: &str, bytes: &[u8]) -> ActiveRawResource {
    ActiveRawResource {
        owner: "surface.report.test".into(),
        id: id.into(),
        operation: RawResourceOperation::Replace,
        sha256: sha256_hex(bytes),
        bytes: bytes.to_vec(),
    }
}

#[test]
fn lane_report_counts_vanilla_copies_and_rejections_in_the_probe_line() {
    let declared = [
        active_resource("0469A3F7:40212005:0000000000000000", b"retail-renderscript"),
        active_resource("0469A3F7:40212004:0000000000000000", b"retail-pixel-cache"),
        active_resource("2F7D0004:00000000:00000000F1447002", b"png"),
    ];

    // Vanilla mount: both compiled payloads are copied verbatim and the lane reports itself inert.
    let mut vanilla = SurfaceLaneReport::default();
    build_in_memory_dbpf_bytes_for_profile_with_report(&declared, None, &mut vanilla).unwrap();
    assert_eq!(vanilla.compiled_declared(), 2);
    assert_eq!(vanilla.retail_copied(), 2);
    assert_eq!(vanilla.substituted(), 0);
    assert_eq!(vanilla.rejected(), 0);
    let line = vanilla.render(declared.len(), None);
    assert!(line.starts_with("surface-lane: profile=vanilla;"), "{line}");
    assert!(line.contains("declared=3 compiled=2"), "{line}");
    assert!(line.contains("substituted=0 copied=2 rejected=0"), "{line}");
    assert!(line.contains("40212005:00000000=retail-copied"), "{line}");
    assert!(line.contains("40212004:00000000=retail-copied"), "{line}");

    // Custom profile with a synthetic payload: the mount fails closed and the reason is recorded.
    let custom = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    let mut rejected = SurfaceLaneReport::default();
    let error =
        build_in_memory_dbpf_bytes_for_profile_with_report(&declared, Some(&custom), &mut rejected)
            .unwrap_err();
    assert!(error.contains("unsupported retail payload"), "{error}");
    assert_eq!(rejected.compiled_declared(), 1);
    assert_eq!(rejected.substituted(), 0);
    assert_eq!(rejected.rejected(), 1);
    assert!(matches!(
        rejected.decisions()[0].outcome,
        SurfaceLaneOutcome::Rejected { .. }
    ));
    let line = rejected.render(declared.len(), Some(&custom));
    assert!(
        line.contains("profile=custom side=8192 m variant=quality control=4096 px eco=512 px"),
        "{line}"
    );
    assert!(line.contains("rejected=1"), "{line}");
    assert!(
        line.contains("rejected(unsupported retail payload"),
        "{line}"
    );
}

#[test]
fn lane_report_states_that_an_inert_lane_declared_no_compiled_payload() {
    let report = SurfaceLaneReport::default();
    let line = report.render(4, None);
    assert_eq!(report.compiled_declared(), 0);
    assert!(line.contains("declared=4 compiled=0"), "{line}");
    assert!(
        line.contains("no 0x0469A3F7 compiled payload declared"),
        "{line}"
    );
    assert!(line.ends_with("lane inactive]"), "{line}");
}

/// A custom-profile mount that declares only compiled payloads (no UTF-8 `0x0469A3F7` RenderScript
/// source) runs no text lane: the probe line says so explicitly instead of silently omitting the
/// `renderScript=` segment, so the live 8 km `substituted=12` line cannot be mistaken for missing
/// counter wiring.
#[test]
fn custom_mount_without_declared_utf8_renderscript_reports_text_lane_absent() {
    let declared = [active_resource(
        "0469A3F7:40212005:0000000000000000",
        b"retail-renderscript",
    )];
    let custom = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    let mut report = SurfaceLaneReport::default();
    let _ =
        build_in_memory_dbpf_bytes_for_profile_with_report(&declared, Some(&custom), &mut report);
    assert_eq!(report.render_script(), None);
    let line = report.render(declared.len(), Some(&custom));
    assert!(line.contains("renderScript=none"), "{line}");
    assert!(!line.contains("renderScript=side="), "{line}");
    assert!(!line.contains("flattening="), "{line}");
}
