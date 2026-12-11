#![forbid(unsafe_code)]

//! Profile-aware assembly of the in-memory `DatabasePackedFile` overlay.
//!
//! [`build_in_memory_dbpf_bytes_for_profile`] is the deterministic byte builder behind both the
//! vanilla mount and the custom-dimension substitutes:
//!
//! - without a compiled-surface profile every declared payload is copied verbatim (the vanilla
//!   `2048 m` mount stays byte-identical to what the mod declared);
//! - with a profile, the UTF-8 `0x0469A3F7` RenderScript source keeps its text lane
//!   ([`crate::region_engine::patch_control_map_renderscript`]) and the compiled
//!   `0x40212004`/`0x40212005`/`0x40212015` resources go through the digest-pinned binary lane in
//!   [`super::surface_targets`];
//! - every compiled-surface decision (substituted / retail-copied / rejected) is recorded in the
//!   caller's [`SurfaceLaneReport`] so the mount can report the lane verdicts, not only a count.
//!
//! The builder is pure: the live caller resolves the profile once and passes it in, so tests can
//! exercise both branches without mutating the process-wide registry.

use std::collections::BTreeMap;

use simoder_core::Tgi;
use simoder_formats::build_resource_overlay;
use simoder_mods::{ActiveRawResource, PACKAGE_INFO_GROUP_ID, PROP_TYPE_ID};

use super::surface_targets::{
    SurfaceLaneOutcome, SurfaceLaneReport, substitute_surface_resource, surface_resource_entry,
};
use crate::region_engine::{CityDimensionProfile, TERRAIN_RENDERSCRIPT_INSTANCE_ID};

/// Assemble a deterministic DBPF v3 byte buffer in RAM from active raw resources.
///
/// Uses the process-wide active custom profile, so the call is a no-op substitution for vanilla
/// `2048 m` and applies the custom transforms otherwise.
///
/// # Errors
///
/// Propagates the same validation failures as [`build_in_memory_dbpf_bytes_for_profile`].
pub fn build_in_memory_dbpf_bytes(resources: &[ActiveRawResource]) -> Result<Vec<u8>, String> {
    let profile = crate::region_engine::global_region_registry().active_profile();
    build_in_memory_dbpf_bytes_for_profile(resources, profile.as_ref())
}

/// Assemble a deterministic DBPF v3 byte buffer in RAM for an explicit region profile.
///
/// This is [`build_in_memory_dbpf_bytes_for_profile_with_report`] without a decision sink.
///
/// # Errors
///
/// Propagates the same validation failures as
/// [`build_in_memory_dbpf_bytes_for_profile_with_report`].
pub fn build_in_memory_dbpf_bytes_for_profile(
    resources: &[ActiveRawResource],
    profile: Option<&CityDimensionProfile>,
) -> Result<Vec<u8>, String> {
    build_in_memory_dbpf_bytes_for_profile_with_report(
        resources,
        profile,
        &mut SurfaceLaneReport::default(),
    )
}

/// Assemble a deterministic DBPF v3 byte buffer in RAM and record the compiled-surface decisions.
///
/// Deduplicates by canonical uppercase `TYPE:GROUP:16-HEX-INSTANCE` ID in activation order
/// (last-enabled wins), rejects 64-bit instances exceeding `u32::MAX`, and rejects reserved
/// package-info metadata TGIs `(0x00B1B104, 0x40404000, *)`.
///
/// `profile` selects the transformed payloads:
/// - `None` (vanilla `2048 m`) copies every declared payload verbatim and records
///   [`SurfaceLaneOutcome::RetailCopied`] for each compiled surface identity;
/// - `Some(custom profile)` patches the UTF-8 RenderScript source and runs the digest-pinned
///   compiled lane, recording [`SurfaceLaneOutcome::Substituted`] for each transformed payload and
///   [`SurfaceLaneOutcome::Rejected`] (with the diagnostic) before returning the error that fails
///   the mount closed.
///
/// The report is the evidence `surface-lane-probe` builds render; it is filled even when the
/// builder returns an error, so the caller can log why a mount was refused.
///
/// # Errors
///
/// Returns a diagnostic when a declared resource ID is malformed, when a RenderScript payload is
/// not UTF-8 under a `2048+` control-map profile, when a compiled surface payload is unpinned or
/// not in its verified retail layout, or when DBPF v3 serialization fails.
pub fn build_in_memory_dbpf_bytes_for_profile_with_report(
    resources: &[ActiveRawResource],
    profile: Option<&CityDimensionProfile>,
    report: &mut SurfaceLaneReport,
) -> Result<Vec<u8>, String> {
    let mut deduped: BTreeMap<String, &ActiveRawResource> = BTreeMap::new();
    for res in resources {
        deduped.insert(res.id.to_ascii_uppercase(), res);
    }

    let mut entries = Vec::with_capacity(deduped.len());
    for (canonical_id, res) in deduped {
        if canonical_id.len() != 34
            || canonical_id.as_bytes()[8] != b':'
            || canonical_id.as_bytes()[17] != b':'
        {
            return Err(format!("invalid raw resource ID '{canonical_id}'"));
        }
        let type_id = u32::from_str_radix(&canonical_id[0..8], 16)
            .map_err(|_| format!("invalid type ID in '{canonical_id}'"))?;
        let group = u32::from_str_radix(&canonical_id[9..17], 16)
            .map_err(|_| format!("invalid group ID in '{canonical_id}'"))?;
        let instance64 = u64::from_str_radix(&canonical_id[18..34], 16)
            .map_err(|_| format!("invalid instance ID in '{canonical_id}'"))?;
        let instance = u32::try_from(instance64).map_err(|_| {
            format!("raw resource '{canonical_id}' 64-bit instance exceeds 32-bit DBPF v3 index")
        })?;
        if type_id == PROP_TYPE_ID && group == PACKAGE_INFO_GROUP_ID {
            return Err(format!(
                "refusing package-info metadata TGI '{canonical_id}' in in-memory DBPF"
            ));
        }
        let bytes = if instance == TERRAIN_RENDERSCRIPT_INSTANCE_ID
            && let Some(profile) = profile
            && profile.control_rt_side() != 1024
        {
            // A custom `controlMap*` profile changes the resource contract, so an unreadable or
            // unpatched RenderScript must surface as an error instead of silently shipping the
            // stock `1024²` variant (which is what produces terrain spikes under expansion).
            let text = std::str::from_utf8(&res.bytes).map_err(|error| {
                format!(
                    "RenderScript resource '{canonical_id}' is not UTF-8 under a {} px controlMap profile: {error}",
                    profile.control_rt_side()
                )
            })?;
            crate::region_engine::patch_control_map_renderscript(text, profile.control_rt_side())
                .map(|(patched, _)| patched.into_bytes())
                .map_err(|error| {
                    format!("RenderScript patch failed for '{canonical_id}': {error}")
                })?
        } else if let Some(entry) = surface_resource_entry(type_id, group, instance) {
            match profile {
                Some(profile) => match substitute_surface_resource(entry, &res.bytes, profile) {
                    Ok(patched) => {
                        report.record(
                            entry,
                            SurfaceLaneOutcome::Substituted {
                                mounted_len: patched.len(),
                            },
                        );
                        patched
                    }
                    Err(error) => {
                        report.record(
                            entry,
                            SurfaceLaneOutcome::Rejected {
                                reason: error.clone(),
                            },
                        );
                        return Err(format!(
                            "compiled surface resource '{canonical_id}' rejected: {error}"
                        ));
                    }
                },
                None => {
                    report.record(entry, SurfaceLaneOutcome::RetailCopied);
                    res.bytes.clone()
                }
            }
        } else {
            res.bytes.clone()
        };
        entries.push((
            Tgi {
                type_id,
                group,
                instance,
            },
            bytes,
        ));
    }

    build_resource_overlay(&entries).map_err(|e| format!("DBPF v3 overlay build failed: {e}"))
}

/// Fingerprint the mounted payload set plus the dimensions that select the substituted bytes.
///
/// The fingerprint is what makes a profile change remount the overlay: the compiled surface lane
/// depends on the city side, `eco_side`, and `control_rt_side`, so hashing only
/// `control_rt_side` would leave a stale `1/4096` pixel cache mounted after a `4096 m` → `8192 m`
/// switch that keeps the same control-map side.
#[cfg(any(test, all(windows, target_pointer_width = "32", not(test))))]
pub(crate) fn compute_resources_fingerprint(
    resources: &[ActiveRawResource],
    profile: Option<&CityDimensionProfile>,
) -> [u8; 32] {
    use simoder_core::{Digest, Sha256};

    let mut hasher = Sha256::new();
    let (side, eco_side, control_rt_side) = profile.map_or(
        (
            crate::region_engine::VANILLA_CITY_SIDE_METERS,
            128,
            1024,
        ),
        |profile| {
            (
                profile.side_meters(),
                profile.eco_side(),
                profile.control_rt_side(),
            )
        },
    );
    hasher.update(side.to_le_bytes());
    hasher.update(eco_side.to_le_bytes());
    hasher.update(control_rt_side.to_le_bytes());
    hasher.update((resources.len() as u64).to_le_bytes());
    for r in resources {
        hasher.update((r.id.len() as u64).to_le_bytes());
        hasher.update(r.id.as_bytes());
        hasher.update(r.sha256.as_bytes());
    }
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use simoder_core::Digest;
    use simoder_mods::{ActiveRawResource, RawResourceOperation};

    use crate::resource_bridge::surface_targets::{
        RUNTIME_RENDERSCRIPT_GROUP_ID, SurfaceLaneReport,
    };
    use super::{
        build_in_memory_dbpf_bytes_for_profile,
        build_in_memory_dbpf_bytes_for_profile_with_report, compute_resources_fingerprint,
    };
    use crate::region_engine::CityDimensionProfile;

    fn resource(id: &str, bytes: &[u8]) -> ActiveRawResource {
        ActiveRawResource {
            owner: "test.owner".into(),
            id: id.into(),
            operation: RawResourceOperation::Replace,
            sha256: simoder_core::hex::encode(simoder_core::Sha256::digest(bytes)),
            bytes: bytes.to_vec(),
        }
    }

    fn read_overlay_payloads(bytes: &[u8]) -> Vec<(u32, u32, u32, Vec<u8>)> {
        let package = dbpf::MemoryPackage::parse(bytes).unwrap();
        package
            .entries()
            .iter()
            .map(|entry| {
                let data = package.read_raw(entry).unwrap().to_vec();
                (
                    entry.id.type_id,
                    entry.id.group,
                    entry.id.instance,
                    data,
                )
            })
            .collect()
    }

    /// Without a profile the builder must reproduce every declared byte untouched, including a
    /// compiled-surface identity (the vanilla `2048 m` path never substitutes).
    #[test]
    fn vanilla_profile_keeps_declared_compiled_payloads_byte_identical() {
        let compiled = b"retail-compiled-renderscript-bytes".to_vec();
        let plain = b"ordinary-resource".to_vec();
        let resources = [
            resource("0469A3F7:40212005:0000000000000000", &compiled),
            resource("2F7D0004:00000000:00000000F1447002", &plain),
        ];
        let overlay = build_in_memory_dbpf_bytes_for_profile(&resources, None).unwrap();
        let payloads = read_overlay_payloads(&overlay);
        assert_eq!(payloads.len(), 2);
        let surface = payloads
            .iter()
            .find(|(type_id, group, _, _)| {
                *type_id == 0x0469_A3F7 && *group == RUNTIME_RENDERSCRIPT_GROUP_ID
            })
            .expect("compiled surface resource present");
        assert_eq!(surface.3, compiled);
        let ordinary = payloads
            .iter()
            .find(|(type_id, _, _, _)| *type_id == 0x2F7D_0004)
            .expect("ordinary resource present");
        assert_eq!(ordinary.3, plain);
    }

    /// A custom profile routes a compiled-surface identity through the digest pin: synthetic bytes
    /// are rejected instead of being mounted as an unverified substitute.
    #[test]
    fn custom_profile_rejects_an_unpinned_compiled_surface_payload() {
        let resources = [resource(
            "0469A3F7:40212005:0000000000000000",
            b"not-a-verified-retail-renderscript",
        )];
        let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
        let error = build_in_memory_dbpf_bytes_for_profile(&resources, Some(&profile)).unwrap_err();
        assert!(error.contains("compiled surface resource"), "{error}");
        assert!(error.contains("unsupported retail payload"), "{error}");
    }

    /// The mount fingerprint must change when any substituted dimension changes, even if the
    /// declared payload set is identical.
    #[test]
    fn fingerprint_tracks_every_substituted_dimension() {
        let resources = [resource("2F7D0004:00000000:00000000F1447002", b"png")];
        let p4k = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
        let vanilla = compute_resources_fingerprint(&resources, None);
        assert_eq!(
            vanilla,
            compute_resources_fingerprint(&resources, None),
            "vanilla fingerprint is stable"
        );
        assert_ne!(vanilla, compute_resources_fingerprint(&resources, Some(&p4k)));
        assert_ne!(
            compute_resources_fingerprint(&resources, Some(&p4k)),
            compute_resources_fingerprint(&resources, Some(&p8k))
        );
    }

    /// A vanilla mount records every declared compiled identity as copied, never substituted, and
    /// the rendered probe line says the digest-pinned lane is inert.
    #[test]
    fn vanilla_mount_report_counts_copied_payloads_and_inactive_lane() {
        let resources = [
            resource("0469A3F7:40212005:0000000000000000", b"retail-renderscript"),
            resource("2F7D0004:00000000:00000000F1447002", b"png"),
        ];
        let mut report = SurfaceLaneReport::default();
        build_in_memory_dbpf_bytes_for_profile_with_report(&resources, None, &mut report).unwrap();
        assert_eq!(report.compiled_declared(), 1);
        assert_eq!(report.retail_copied(), 1);
        assert_eq!(report.substituted(), 0);
        assert_eq!(report.rejected(), 0);
        let line = report.render(resources.len(), None);
        assert!(line.contains("profile=vanilla"), "{line}");
        assert!(line.contains("declared=2 compiled=1"), "{line}");
        assert!(line.contains("substituted=0 copied=1 rejected=0"), "{line}");
        assert!(line.contains("40212005:00000000=retail-copied"), "{line}");
    }

    /// A custom-profile rejection leaves the reason in the report even though the mount fails, which
    /// is what the probe build logs instead of the generic "sync deferred/failed" line.
    #[test]
    fn custom_profile_rejection_is_recorded_with_its_reason() {
        let resources = [resource(
            "0469A3F7:40212005:0000000000000000",
            b"not-a-verified-retail-renderscript",
        )];
        let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
        let mut report = SurfaceLaneReport::default();
        let error =
            build_in_memory_dbpf_bytes_for_profile_with_report(&resources, Some(&profile), &mut report)
                .unwrap_err();
        assert!(error.contains("unsupported retail payload"), "{error}");
        assert_eq!(report.rejected(), 1);
        assert_eq!(report.substituted(), 0);
        let line = report.render(resources.len(), Some(&profile));
        assert!(line.contains("profile=custom side=8192 m"), "{line}");
        assert!(line.contains("rejected=1"), "{line}");
        assert!(line.contains("rejected(unsupported retail payload"), "{line}");
    }
}
