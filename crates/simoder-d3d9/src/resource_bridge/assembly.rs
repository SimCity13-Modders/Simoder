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
    SurfaceLaneOutcome, SurfaceLaneReport, substitute_surface_resource_with_control_side,
    surface_resource_entry,
};
use crate::region_engine::{CityDimensionProfile, TERRAIN_RENDERSCRIPT_INSTANCE_ID};

/// Hard cap on the mounted in-memory DBPF overlay payload bytes.
///
/// The overlay is built and held in process RAM before the game's resource manager registers it;
/// declared payloads above this total are refused with a diagnostic instead of allocating an
/// unbounded buffer. This matches the `64 MiB` per-package state ceiling
/// ([`super::region_bootstrap::MAX_PACKED_STATE_BYTES`]).
pub const MAX_OVERLAY_BYTES: usize = 64 * 1024 * 1024;

/// Assemble a deterministic DBPF v3 byte buffer in RAM from active raw resources.
///
/// Uses the process-wide **city-scoped** custom profile, so the call is a no-op substitution for a
/// vanilla city (and for a profile that is merely armed before a city is known) and applies the
/// custom transforms only for the city the profile was authored for.
///
/// # Errors
///
/// Propagates the same validation failures as [`build_in_memory_dbpf_bytes_for_profile`].
pub fn build_in_memory_dbpf_bytes(resources: &[ActiveRawResource]) -> Result<Vec<u8>, String> {
    let registry = crate::region_engine::global_region_registry();
    let profile = registry.active_city_scope_profile();
    let published = registry.published_control_map_rt_side();
    build_in_memory_dbpf_bytes_for_profile_with_session_side(
        resources,
        profile.as_ref(),
        Some(published),
        &mut SurfaceLaneReport::default(),
    )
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
/// The report is the evidence rendered by the `surface-lane` observation (`SurfaceLaneReport::render`);
/// it is filled even when the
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
    build_in_memory_dbpf_bytes_for_profile_with_session_side(resources, profile, None, report)
}

/// Assemble the in-memory DBPF overlay using an explicit session-published control-map RT side.
///
/// `session_control_rt_side` is the registry's published `control_map_rt_side`: the live
/// mount resolves it once from [`crate::region_engine::global_region_registry`] and passes it with
/// the city-scoped profile, so the compiled pixel-cache body, the RenderScript text lane and the
/// converted-surface family all use the RT side the session actually samples (a `4 km` city in a
/// `4 km + 8 km` session gets `4096`, matching the runtime `copyControlMapToHeightMap` selector).
/// `None` keeps the legacy pure-builder behavior (the profile's own layer side). A published side
/// of `1024` or below keeps retail bytes: the profile is treated as `None`, so Vanilla and
/// dimensionally-vanilla `2 km` cities copy every declared payload verbatim.
///
/// # Errors
///
/// Propagates the same validation/substitution failures as
/// [`build_in_memory_dbpf_bytes_for_profile_with_report`].
pub fn build_in_memory_dbpf_bytes_for_profile_with_session_side(
    resources: &[ActiveRawResource],
    profile: Option<&CityDimensionProfile>,
    session_control_rt_side: Option<u32>,
    report: &mut SurfaceLaneReport,
) -> Result<Vec<u8>, String> {
    // A declared custom city whose dimensions equal retail (the `2 km` class) renders the retail
    // resource contract: the compiled surface lane's transforms require a side above retail
    // (`regionCityPaths` UV rewrite, control-map density) and reject a dimension-vanilla profile, so
    // the mount copies every declared payload verbatim just like the vanilla `2048 m` path.
    let profile = profile.filter(|profile| !profile.is_vanilla());
    // One session control side for every lane: the published RT side when the live caller
    // supplies it, otherwise the profile's own layer side for pure/offline builders. A published
    // vanilla side (`1024`, Vanilla or a dimensionally-vanilla `2 km` city) keeps retail bytes.
    let effective_control_rt_side = match (profile, session_control_rt_side) {
        (Some(_profile), Some(session_side)) => session_side,
        (Some(profile), None) => profile.layer_resolutions().control_rt_side,
        (None, _) => 1024,
    };
    let profile = profile.filter(|_| effective_control_rt_side > 1024);
    let mut deduped: BTreeMap<String, &ActiveRawResource> = BTreeMap::new();
    for res in resources {
        deduped.insert(res.id.to_ascii_uppercase(), res);
    }
    let declared_total: usize = deduped
        .values()
        .fold(0usize, |total, res| total.saturating_add(res.bytes.len()));
    if declared_total > MAX_OVERLAY_BYTES {
        return Err(format!(
            "in-memory overlay payloads declare {declared_total} bytes, exceeding the \
             {MAX_OVERLAY_BYTES}-byte cap"
        ));
    }

    let mut entries = Vec::with_capacity(deduped.len());
    let mut mounted_total = 0usize;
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
        let control_rt_side = profile.map(|_| effective_control_rt_side);
        let bytes = if instance == TERRAIN_RENDERSCRIPT_INSTANCE_ID
            && let Some(profile) = profile
            && control_rt_side.is_some_and(|side| side != 1024)
        {
            // A custom `controlMap*` profile changes the resource contract, so an unreadable or
            // unpatched RenderScript must surface as an error instead of silently shipping the
            // stock `1024²` variant (which is what produces terrain spikes under expansion).
            let text = std::str::from_utf8(&res.bytes).map_err(|error| {
                format!(
                    "RenderScript resource '{canonical_id}' is not UTF-8 under a {} px controlMap profile: {error}",
                    control_rt_side.unwrap_or(profile.control_rt_side())
                )
            })?;
            crate::region_engine::renderscript::patch_control_map_renderscript_with_control_side(
                text,
                profile,
                effective_control_rt_side,
            )
            .map(|(patched, patch)| {
                // The text lane's honest counters (control-map tokens plus the grass
                // billboard/blade world→UV rewrites) are part of the probe evidence.
                report.record_render_script(patch);
                patched.into_bytes()
            })
            .map_err(|error| format!("RenderScript patch failed for '{canonical_id}': {error}"))?
        } else if let Some(entry) = surface_resource_entry(type_id, group, instance) {
            match profile {
                Some(profile) => match substitute_surface_resource_with_control_side(
                    entry,
                    &res.bytes,
                    profile,
                    effective_control_rt_side,
                ) {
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
        mounted_total = mounted_total.saturating_add(bytes.len());
        if mounted_total > MAX_OVERLAY_BYTES {
            return Err(format!(
                "in-memory overlay payloads mount {mounted_total} bytes, exceeding the \
                 {MAX_OVERLAY_BYTES}-byte cap"
            ));
        }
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
/// depends on the city side, `eco_side`, `control_rt_side`, and the profile-derived grass/roadbed
/// sides, so hashing only `control_rt_side` would leave a stale `1/4096` pixel cache mounted after a
/// `4096 m` → `8192 m` switch that keeps the same control-map side.
///
/// The spare-uniform readiness is part of the key too (see
/// [`compute_resources_fingerprint_with_spare_uniform`]): the terrain and ground-decal vertex
/// programs are retargeted at `c254..=c255` only when the upload for this city side is recorded, so
/// a mount built while the upload is still pending carries the retail multipliers and must be
/// rebuilt once the upload lands instead of staying cached for the rest of the city scope.
#[cfg(any(test, all(windows, target_pointer_width = "32", not(test))))]
#[allow(dead_code)] // Test-only legacy wrapper; the shipped mount calls the session-side variant.
pub(crate) fn compute_resources_fingerprint(
    resources: &[ActiveRawResource],
    profile: Option<&CityDimensionProfile>,
) -> [u8; 32] {
    compute_resources_fingerprint_for_session_side(resources, profile, None)
}

/// [`compute_resources_fingerprint`] including the session-published control-map RT side.
///
/// The live mount passes the registry's published side so a mount built for one session side is
/// never reused for a different side; `None` keeps the legacy profile-only hash used
/// offline builders/tests.
#[cfg(any(test, all(windows, target_pointer_width = "32", not(test))))]
pub(crate) fn compute_resources_fingerprint_for_session_side(
    resources: &[ActiveRawResource],
    profile: Option<&CityDimensionProfile>,
    session_control_rt_side: Option<u32>,
) -> [u8; 32] {
    let spare_uniform_ready = profile.is_some_and(|profile| {
        crate::region_engine::region_uv::spare_uniform_ready(profile.side_meters())
    });
    compute_resources_fingerprint_with_spare_uniform_and_session_side(
        resources,
        profile,
        spare_uniform_ready,
        session_control_rt_side,
    )
}

/// [`compute_resources_fingerprint`] with the spare-uniform readiness passed in explicitly.
///
/// Split out so the host tests can prove that the same payload set and profile hash differently
/// while the terrain retarget is pending and once it is armed; the shipped build derives the flag
/// from [`crate::region_engine::region_uv::spare_uniform_ready`].
#[cfg(any(test, all(windows, target_pointer_width = "32", not(test))))]
#[allow(dead_code)] // Test-only wrapper; the shipped mount derives spare-uniform readiness itself.
pub(crate) fn compute_resources_fingerprint_with_spare_uniform(
    resources: &[ActiveRawResource],
    profile: Option<&CityDimensionProfile>,
    spare_uniform_ready: bool,
) -> [u8; 32] {
    compute_resources_fingerprint_with_spare_uniform_and_session_side(
        resources,
        profile,
        spare_uniform_ready,
        None,
    )
}

/// Shared fingerprint body: profile dimensions/layers, spare-uniform readiness, the optional
/// session-published control-map RT side, and the declared resource set.
#[cfg(any(test, all(windows, target_pointer_width = "32", not(test))))]
fn compute_resources_fingerprint_with_spare_uniform_and_session_side(
    resources: &[ActiveRawResource],
    profile: Option<&CityDimensionProfile>,
    spare_uniform_ready: bool,
    session_control_rt_side: Option<u32>,
) -> [u8; 32] {
    use simoder_core::{Digest, Sha256};

    let mut hasher = Sha256::new();
    let (side, layers) = profile.map_or(
        (
            crate::region_engine::VANILLA_CITY_SIDE_METERS,
            CityDimensionProfile::vanilla().layer_resolutions(),
        ),
        |profile| (profile.side_meters(), profile.layer_resolutions()),
    );
    hasher.update(side.to_le_bytes());
    hasher.update(layers.variant().as_str().as_bytes());
    for (_, layer_side) in layers.layers() {
        hasher.update(layer_side.to_le_bytes());
    }
    hasher.update([u8::from(spare_uniform_ready)]);
    hasher.update([u8::from(session_control_rt_side.is_some())]);
    hasher.update(session_control_rt_side.unwrap_or(0).to_le_bytes());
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

    use super::{
        MAX_OVERLAY_BYTES, build_in_memory_dbpf_bytes_for_profile,
        build_in_memory_dbpf_bytes_for_profile_with_report,
        build_in_memory_dbpf_bytes_for_profile_with_session_side, compute_resources_fingerprint,
        compute_resources_fingerprint_for_session_side,
        compute_resources_fingerprint_with_spare_uniform,
    };
    use crate::region_engine::CityDimensionProfile;
    use crate::resource_bridge::surface_targets::{
        RUNTIME_RENDERSCRIPT_GROUP_ID, SurfaceLaneReport,
    };

    /// Canonical dictionary type id for `symbol`.
    fn dictionary_type_id(symbol: &str) -> u32 {
        simoder_formats::symbol_dictionary::lookup_type_symbol(symbol)
            .unwrap_or_else(|_| panic!("dictionary type '{symbol}' exists"))
            .type_id
    }

    /// Build a resource id from a canonical dictionary type symbol, group and instance.
    fn typed_id(type_symbol: &str, group: u32, instance: u64) -> String {
        format!(
            "{:08X}:{group:08X}:{instance:016X}",
            dictionary_type_id(type_symbol)
        )
    }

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
                (entry.id.type_id, entry.id.group, entry.id.instance, data)
            })
            .collect()
    }

    /// A declared payload set above the 64 MiB in-memory overlay cap is refused before building;
    /// the same resource at the cap boundary is not rejected by the cap itself.
    #[test]
    fn overlay_over_64_mib_is_refused_before_build() {
        let oversized = vec![0u8; MAX_OVERLAY_BYTES + 1];
        let resources = [resource(&typed_id("type.png", 0, 1), &oversized)];
        let error = build_in_memory_dbpf_bytes_for_profile(&resources, None).unwrap_err();
        assert!(
            error.contains("in-memory overlay payloads declare"),
            "{error}"
        );
        assert!(error.contains(&MAX_OVERLAY_BYTES.to_string()), "{error}");

        // A small payload is well under the cap and builds normally.
        let under = vec![0u8; 1024];
        let resources = [resource(&typed_id("type.png", 0, 2), &under)];
        assert!(build_in_memory_dbpf_bytes_for_profile(&resources, None).is_ok());
    }

    /// Without a profile the builder must reproduce every declared byte untouched, including a
    /// compiled-surface identity (the vanilla `2048 m` path never substitutes).
    #[test]
    fn vanilla_profile_keeps_declared_compiled_payloads_byte_identical() {
        let compiled = b"retail-compiled-renderscript-bytes".to_vec();
        let plain = b"ordinary-resource".to_vec();
        let resources = [
            resource(&typed_id("type.cpp", 0x4021_2005, 0), &compiled),
            resource(&typed_id("type.png", 0, 0xF144_7002), &plain),
        ];
        let overlay = build_in_memory_dbpf_bytes_for_profile(&resources, None).unwrap();
        let payloads = read_overlay_payloads(&overlay);
        assert_eq!(payloads.len(), 2);
        let surface = payloads
            .iter()
            .find(|(type_id, group, _, _)| {
                *type_id == dictionary_type_id("type.cpp")
                    && *group == RUNTIME_RENDERSCRIPT_GROUP_ID
            })
            .expect("compiled surface resource present");
        assert_eq!(surface.3, compiled);
        let ordinary = payloads
            .iter()
            .find(|(type_id, _, _, _)| *type_id == dictionary_type_id("type.png"))
            .expect("ordinary resource present");
        assert_eq!(ordinary.3, plain);
    }

    /// A custom profile routes a compiled-surface identity through the digest pin: synthetic bytes
    /// are rejected instead of being mounted as an unverified substitute.
    #[test]
    fn custom_profile_rejects_an_unpinned_compiled_surface_payload() {
        let resources = [resource(
            &typed_id("type.cpp", 0x4021_2005, 0),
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
        let resources = [resource(&typed_id("type.png", 0, 0xF144_7002), b"png")];
        let p4k = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
        let vanilla = compute_resources_fingerprint(&resources, None);
        assert_eq!(
            vanilla,
            compute_resources_fingerprint(&resources, None),
            "vanilla fingerprint is stable"
        );
        assert_ne!(
            vanilla,
            compute_resources_fingerprint(&resources, Some(&p4k))
        );
        assert_ne!(
            compute_resources_fingerprint(&resources, Some(&p4k)),
            compute_resources_fingerprint(&resources, Some(&p8k))
        );
    }

    /// The spare-uniform readiness is part of the mount key: a mount built while the terrain
    /// retarget is pending (the deferred upload has not landed yet) must not stay cached once the
    /// upload is recorded, because only the ready mount carries the `c254..=c255` multipliers.
    #[test]
    fn fingerprint_tracks_the_spare_uniform_readiness() {
        let resources = [resource(&typed_id("type.png", 0, 0xF144_7002), b"png")];
        let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
        let pending =
            compute_resources_fingerprint_with_spare_uniform(&resources, Some(&profile), false);
        let ready =
            compute_resources_fingerprint_with_spare_uniform(&resources, Some(&profile), true);
        assert_ne!(pending, ready, "readiness must change the mount key");
        assert_eq!(
            pending,
            compute_resources_fingerprint_with_spare_uniform(&resources, Some(&profile), false),
            "fingerprint is stable for a fixed readiness"
        );
        // The host test build has no D3D9 uploader, so the shipped wrapper always observes the
        // pending state there; the pure helper above is what pins the readiness sensitivity.
        assert_eq!(
            compute_resources_fingerprint(&resources, Some(&profile)),
            pending
        );
    }

    /// A vanilla mount records every declared compiled identity as copied, never substituted, and
    /// the rendered probe line says the digest-pinned lane is inert.
    #[test]
    fn vanilla_mount_report_counts_copied_payloads_and_inactive_lane() {
        let resources = [
            resource(
                &typed_id("type.cpp", 0x4021_2005, 0),
                b"retail-renderscript",
            ),
            resource(&typed_id("type.png", 0, 0xF144_7002), b"png"),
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
            &typed_id("type.cpp", 0x4021_2005, 0),
            b"not-a-verified-retail-renderscript",
        )];
        let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
        let mut report = SurfaceLaneReport::default();
        let error = build_in_memory_dbpf_bytes_for_profile_with_report(
            &resources,
            Some(&profile),
            &mut report,
        )
        .unwrap_err();
        assert!(error.contains("unsupported retail payload"), "{error}");
        assert_eq!(report.rejected(), 1);
        assert_eq!(report.substituted(), 0);
        let line = report.render(resources.len(), Some(&profile));
        assert!(line.contains("profile=custom side=8192 m"), "{line}");
        assert!(line.contains("rejected=1"), "{line}");
        assert!(
            line.contains("rejected(unsupported retail payload"),
            "{line}"
        );
    }

    /// A UTF-8 RenderScript source payload under a custom profile is rescaled and its honest
    /// world→UV counters are recorded on the report the probe line renders.
    #[test]
    fn render_script_text_lane_counters_reach_the_probe_line() {
        let source = "\
renderTarget controlMap4 1024 1024 A8R8G8B8 10240
Current.texcoord2 = Current.position.xyxy / 1024.0 * 0.5 + 0.5;
float2 topDownUV = saturate(In.texcoord<t2>.xy + 1.0/2048.0);
float2 topDownUV = Current.position.xy * (1/1024.0 * 0.5) + 0.5;
";
        let resources = [resource(
            &typed_id("type.cpp", 0x4021_2002, 0x0469_A3F7),
            source.as_bytes(),
        )];
        let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
        let mut report = SurfaceLaneReport::default();
        let overlay = build_in_memory_dbpf_bytes_for_profile_with_report(
            &resources,
            Some(&profile),
            &mut report,
        )
        .unwrap();
        let payload = &read_overlay_payloads(&overlay)[0].3;
        let text = std::str::from_utf8(payload).unwrap();
        assert!(text.contains("controlMap4 4096 4096 R32F 10240"), "{text}");
        assert!(
            text.contains("Current.position.xyxy / 4096.0 * 0.5 + 0.5"),
            "{text}"
        );
        assert!(text.contains("+ 1.0/8192.0"), "{text}");
        assert!(text.contains("(1/4096.0 * 0.5)"), "{text}");
        let patch = report.render_script().expect("text lane recorded");
        assert_eq!(patch.billboard_rewrites, 1);
        assert_eq!(patch.blade_rewrites, 1);
        assert_eq!(patch.second_order_rewrites, 1);
        assert_eq!(patch.dimension_rewrites, 2);
        assert_eq!(patch.format_rewrites, 1);
        let line = report.render(resources.len(), Some(&profile));
        assert!(
            line.contains(
                "renderScript=side=8192 m variant=quality control=4096 px billboard=1 blade=1 secondOrder=1 \
                 flattening=0 dimension=2 format=1"
            ),
            "{line}"
        );
    }

    /// A 4 km profile mounted in a 4+8 km session uses the session-published `4096`
    /// control side on both the RenderScript text lane and the compiled surface lane, never its
    /// own `2048`; the legacy `None` path keeps the profile side, and a published `1024` keeps
    /// retail bytes.
    #[test]
    fn four_km_city_in_4_plus_8_session_uses_published_4096() {
        let source = "\
renderTarget controlMap4 1024 1024 A8R8G8B8 10240
Current.texcoord2 = Current.position.xyxy / 1024.0 * 0.5 + 0.5;
float2 topDownUV = saturate(In.texcoord<t2>.xy + 1.0/2048.0);
float2 topDownUV = Current.position.xy * (1/1024.0 * 0.5) + 0.5;
";
        let resources = [resource(
            &typed_id("type.cpp", 0x4021_2002, 0x0469_A3F7),
            source.as_bytes(),
        )];
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();

        let mut published = SurfaceLaneReport::default();
        let overlay = build_in_memory_dbpf_bytes_for_profile_with_session_side(
            &resources,
            Some(&profile),
            Some(4096),
            &mut published,
        )
        .unwrap();
        let payloads = read_overlay_payloads(&overlay);
        let text = std::str::from_utf8(&payloads[0].3).unwrap();
        assert!(text.contains("controlMap4 4096 4096 R32F 10240"), "{text}");
        assert!(
            text.contains("Current.position.xyxy / 2048.0 * 0.5 + 0.5"),
            "{text}"
        );
        assert!(text.contains("+ 1.0/4096.0"), "{text}");
        assert_eq!(published.render_script().unwrap().control_rt_side, 4096);

        let mut legacy = SurfaceLaneReport::default();
        let overlay = build_in_memory_dbpf_bytes_for_profile_with_session_side(
            &resources,
            Some(&profile),
            None,
            &mut legacy,
        )
        .unwrap();
        let payloads = read_overlay_payloads(&overlay);
        let text = std::str::from_utf8(&payloads[0].3).unwrap();
        assert!(text.contains("controlMap4 2048 2048 R32F 10240"), "{text}");
        assert_eq!(legacy.render_script().unwrap().control_rt_side, 2048);

        // Published side 1024 (Vanilla / 2 km) keeps retail bytes even with a custom profile.
        let compiled = [resource(
            &typed_id("type.cpp", 0x4021_2004, 0),
            b"declared-compiled-bytes",
        )];
        let mut retail = SurfaceLaneReport::default();
        let overlay = build_in_memory_dbpf_bytes_for_profile_with_session_side(
            &compiled,
            Some(&profile),
            Some(1024),
            &mut retail,
        )
        .unwrap();
        assert_eq!(
            read_overlay_payloads(&overlay)[0].3,
            b"declared-compiled-bytes"
        );
        assert_eq!(retail.retail_copied(), 1);
        assert_eq!(retail.substituted(), 0);
        assert!(retail.render_script().is_none());
    }

    /// The session-published control side is part of the mount fingerprint, so a 4+8 km mount is
    /// never reused for a 4 km-only session (or legacy side) that patches different bytes.
    #[test]
    fn session_control_side_is_part_of_the_mount_fingerprint() {
        let resources = [resource(&typed_id("type.png", 0, 0xF144_7002), b"png")];
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let at_4096 =
            compute_resources_fingerprint_for_session_side(&resources, Some(&profile), Some(4096));
        let at_2048 =
            compute_resources_fingerprint_for_session_side(&resources, Some(&profile), Some(2048));
        let legacy = compute_resources_fingerprint(&resources, Some(&profile));
        assert_ne!(at_4096, at_2048);
        assert_ne!(at_4096, legacy);
        assert_ne!(at_2048, legacy);
    }
}
