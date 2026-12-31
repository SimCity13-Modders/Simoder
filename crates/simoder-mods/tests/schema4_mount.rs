//! Mount-preparation pipeline tests: load + allocate +
//! synthesize in one call, deterministic plans, first-wins conflicts, machine-readable logs.

mod common;

use std::path::{Path, PathBuf};

use common::schema4::*;
use common::symbols::type_id;
use simoder_mods::schema4::{
    AllocationState, FIRST_CUSTOM_BOX_SLOT, FIRST_CUSTOM_REGION_SLOT, MAX_CUSTOM_REGION_SLOT,
    NAME_ENVIRONMENT_BASE, NAME_REGION_SLOT_BASE, REGION_VIEW_BOX_UID_BASE, RegionFailure,
    RetailTemplate, SIMODER_ENVIRONMENT_BASE, Schema4MountInput, Schema4MountPlan,
    SynthesisBinding, UnitTable, city_internal_unit_uid_base, decode_state_prefix, gunzip_state,
    load_region_mod, plan_region_with_binding, prepare_schema4_mod, prepare_schema4_mods,
    region_internal_unit_uid_base, sha256_hex, synthesize_generated_states,
};

/// Unit uids of one overlay-delivered EcoGame state of a mounted region (split).
fn state_unit_uids(states: &[simoder_mods::schema4::GeneratedState], instance: u32) -> Vec<u32> {
    let state = states
        .iter()
        .find(|state| state.tgi.instance == instance)
        .unwrap_or_else(|| panic!("state resource {instance:08X}"));
    let raw = gunzip_state(&state.packed).expect("state gzip");
    let (_, _, offset) = decode_state_prefix(&raw).expect("state prefix");
    let tail = &raw[offset..];
    // Unit table length at the start of the tail (`[count, max_slots, 13]` + records).
    let count = u32::from_be_bytes(tail[0..4].try_into().unwrap()) as usize;
    let mut position = 12;
    for _ in 0..count {
        position += 5 * 4 + 8;
        let flags = u16::from_be_bytes(tail[position..position + 2].try_into().unwrap());
        position += 2;
        if flags & 1 != 0 {
            position += 4;
        }
        if flags & 2 != 0 {
            position += 36;
        }
        if flags & 4 != 0 {
            position += 12;
        }
        position += 16;
        let bins = u32::from_be_bytes(tail[position..position + 4].try_into().unwrap()) as usize;
        position += 4 + bins * 8;
        let connections =
            u32::from_be_bytes(tail[position..position + 4].try_into().unwrap()) as usize;
        position += 4 + connections * 4;
    }
    UnitTable::parse(&tail[..position])
        .expect("unit table")
        .units
        .iter()
        .map(|unit| unit.uid)
        .collect()
}

/// State of a PC that numbered `regions` locally before: they keep counting up from the first slot.
fn numbered_locally(regions: &[&str]) -> AllocationState {
    let names = regions.iter().map(|region| region.to_string());
    AllocationState {
        region_slots: names.zip(FIRST_CUSTOM_REGION_SLOT..).collect(),
        ..AllocationState::default()
    }
}

/// Build one valid mod directory named `mod_dir_name` with one 8 km city per region.
fn mount_mod(root: &Path, mod_dir_name: &str, regions: &[&str]) -> PathBuf {
    let mod_root = root.join(mod_dir_name);
    write(&mod_root, "mod.toml", manifest(regions).as_bytes());
    let png_1 = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(&mod_root, image, &png_1);
    }
    for region in regions {
        let city = format!("{region}-city");
        write_region(
            &mod_root,
            region,
            &region_toml(region),
            &city,
            &city_toml(&city),
        );
        let city_dir = format!("regions/{region}/cities/{city}");
        let raster = grayscale16_png(1024, 1024);
        write(&mod_root, &format!("{city_dir}/masks/coal.png"), &raster);
        write(&mod_root, &format!("{city_dir}/masks/ore.png"), &raster);
    }
    mod_root
}

/// Build one valid routed mod: each single-city 8 km city sits at the centre of a 32 km region and
/// has an authored road through the city portal plus an edge marker at its own border, so the
/// mounted package carries synthesized region/city EGB unit tables (not the road-less donor tail).
fn routed_mod(root: &Path, mod_dir_name: &str, regions: &[&str]) -> PathBuf {
    let mod_root = root.join(mod_dir_name);
    write(&mod_root, "mod.toml", manifest(regions).as_bytes());
    let png_1 = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(&mod_root, image, &png_1);
    }
    for region in regions {
        let city = format!("{region}-city");
        let region_text = region_toml(region)
            .replace("widthMeters = 8192", "widthMeters = 32768")
            .replace("heightMeters = 8192", "heightMeters = 32768")
            + &format!(
                "\n[map]\n[[map.cities]]\ncity = \"{city}\"\nxMeters = 0.0\nyMeters = 0.0\n"
            );
        write_region(&mod_root, region, &region_text, &city, &city_toml(&city));
        write(
            &mod_root,
            &format!("regions/{region}/routes.toml"),
            format!(
                "[[roads]]\npoints = [[0.0, -4096.0], [0.0, 4096.0]]\n\n[[portals]]\ncity = \"{city}\"\nxMeters = 0.0\nyMeters = 0.0\n"
            )
            .as_bytes(),
        );
    }
    mod_root
}

#[test]
fn one_region_mounts_with_allocated_identities_and_synthesized_package() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = mount_mod(root.path(), "simoder.alpha", &["superflat"]);
    let state = AllocationState::default();
    let plan = prepare_schema4_mod(&mod_root, 0, &state).expect("mod prepares");
    assert_eq!(plan.mounted.len(), 1);
    assert!(plan.failed.is_empty());
    assert!(plan.failed_mods.is_empty());
    assert!(!plan.is_empty());
    assert_eq!(
        plan.log_line(),
        "schema4-mount mods=1 regions=1 mounted=1 failed=0 failed_mods=0 conflicts=0 slots=1"
    );
    assert_eq!(
        plan.allocation.log_line(),
        "region-framework regions=1 slots=1 conflicts=0"
    );

    let mounted = &plan.mounted[0];
    assert_eq!(mounted.mod_id, "simoder.alpha");
    assert_eq!(mounted.region_id, "superflat");
    assert_eq!(mounted.activation_order, 0);
    // Every number follows from the names `superflat` and `superflat-city`.
    assert_eq!(mounted.slot, 380_656);
    assert_eq!(mounted.cities.len(), 1);
    let city = &mounted.cities[0];
    assert_eq!(city.city, "superflat-city");
    assert_eq!(city.environment, NAME_ENVIRONMENT_BASE + 176_069);
    assert_eq!(city.city_uid, 176_069);
    assert_eq!(city.box_slot, 176_069);

    // Package bytes/digest/size + cache key + manifest are internally consistent.
    assert_eq!(mounted.package_size, mounted.package.len() as u64);
    assert_eq!(mounted.package_digest, sha256_hex(&mounted.package));
    assert_eq!(mounted.cache_key.digest_hex(), mounted.manifest.cache_key);
    assert_eq!(
        mounted.manifest.source_digest,
        mounted.cache_key.source_digest
    );
    assert_eq!(mounted.manifest.package_digest, mounted.package_digest);
    let parsed = simoder_formats::MemoryPackage::parse(&mounted.package).expect("package parses");
    assert_eq!(
        parsed.entries().len(),
        mounted
            .manifest
            .entries
            .iter()
            .filter(|entry| entry.delivery == "package")
            .count()
    );
    assert!(
        parsed
            .entries()
            .iter()
            .all(|entry| entry.id.type_id != type_id("type.egb_state")),
        "T2: mounted.package carries no EGB state entries"
    );
    assert_eq!(mounted.states.len(), 2, "region + city generated states");
    assert!(
        mounted.states.iter().any(|state| state.is_region()),
        "generated regional state"
    );
    assert!(
        mounted
            .states
            .iter()
            .any(|state| state.city.as_deref() == Some("superflat-city")),
        "generated city state"
    );

    // The derived-cache directory is planned only (not created) and equals the shared helper path,
    // keyed by the full cache-key digest so a synthesis change cannot reuse a stale directory.
    let expected_cache = simoder_mods::schema4::derived_cache_directory(
        root.path(),
        "simoder.alpha",
        &mounted.cache_key,
    )
    .expect("cache directory");
    assert_eq!(mounted.cache_directory, expected_cache);
    assert!(!mounted.cache_directory.exists(), "planning must not write");
    assert_eq!(
        mounted
            .cache_directory
            .file_name()
            .and_then(|name| name.to_str()),
        Some(mounted.cache_key.digest_hex().as_str()),
        "directory leaf is the cache key digest, not the bare source digest"
    );
    let mut bumped_key = mounted.cache_key.clone();
    bumped_key.synthesizer_revision = "schema4-synthesis-next";
    let bumped_cache =
        simoder_mods::schema4::derived_cache_directory(root.path(), "simoder.alpha", &bumped_key)
            .expect("bumped cache directory");
    assert_ne!(
        bumped_cache, mounted.cache_directory,
        "a synthesis-contract change yields a new cache directory for the same source"
    );

    // The next persisted state pins the accepted region/city identities.
    assert_eq!(
        plan.state.region_slots.get("superflat"),
        Some(&mounted.slot)
    );
    assert_eq!(
        plan.state.environments.get("superflat/superflat-city"),
        Some(&city.environment)
    );
    assert_eq!(
        plan.state.city_uids.get("superflat/superflat-city"),
        Some(&city.city_uid)
    );
    assert_eq!(
        plan.state.box_slots.get("superflat/superflat-city"),
        Some(&city.box_slot)
    );
    // Logs: summary then the mounted line.
    assert_eq!(plan.log_lines().len(), 2);
    let mounted_line = &plan.log_lines()[1];
    for needle in [
        "schema4-region-mounted",
        "region=simoder.alpha:superflat",
        "slot=380656",
        "cities=[superflat-city:5352AFC5:0002AFC5:176069]",
        "numbers=name",
        &format!("package={}", mounted.package_digest),
        &format!("cache={}", mounted.manifest.cache_key),
    ] {
        assert!(
            mounted_line.contains(needle),
            "missing {needle} in {mounted_line}"
        );
    }
}

#[test]
fn a_multi_region_mod_allocates_each_region_independently() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = mount_mod(root.path(), "simoder.multi", &["alpha", "beta"]);
    let plan =
        prepare_schema4_mod(&mod_root, 0, &numbered_locally(&["alpha", "beta"])).expect("prepares");
    assert_eq!(plan.mounted.len(), 2);
    let regions: Vec<&str> = plan.mounted.iter().map(|m| m.region_id.as_str()).collect();
    assert_eq!(regions, ["alpha", "beta"]);
    let alpha = &plan.mounted[0];
    let beta = &plan.mounted[1];
    assert_ne!(alpha.slot, beta.slot);
    assert_eq!(alpha.slot, FIRST_CUSTOM_REGION_SLOT);
    assert_eq!(beta.slot, FIRST_CUSTOM_REGION_SLOT + 1);
    let alpha_city = &alpha.cities[0];
    let beta_city = &beta.cities[0];
    assert_eq!(alpha_city.environment, SIMODER_ENVIRONMENT_BASE);
    assert_eq!(beta_city.environment, SIMODER_ENVIRONMENT_BASE + 1);
    assert_eq!(alpha_city.city_uid, REGION_VIEW_BOX_UID_BASE);
    assert_eq!(beta_city.city_uid, REGION_VIEW_BOX_UID_BASE + 1);
    // Box slots are per-region and both start at FIRST_CUSTOM_BOX_SLOT.
    assert_eq!(alpha_city.box_slot, FIRST_CUSTOM_BOX_SLOT);
    assert_eq!(beta_city.box_slot, FIRST_CUSTOM_BOX_SLOT);
    assert_ne!(alpha.package_digest, beta.package_digest);
    assert_eq!(
        plan.log_line(),
        "schema4-mount mods=1 regions=2 mounted=2 failed=0 failed_mods=0 conflicts=0 slots=2"
    );
    assert_eq!(plan.allocation.regions.len(), 2);
    assert_eq!(plan.state.region_slots.len(), 2);
    assert_eq!(plan.state.environments.len(), 2);
    assert_eq!(plan.state.city_uids.len(), 2);
    // Both cities are independently synthesized; mounted lines follow the summary.
    assert_eq!(plan.log_lines().len(), 3);
    assert!(plan.log_lines()[1].contains("region=simoder.multi:alpha"));
    assert!(plan.log_lines()[2].contains("region=simoder.multi:beta"));
}

#[test]
fn a_duplicate_region_name_is_first_wins_with_a_typed_conflict() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let first = mount_mod(root.path(), "simoder.first", &["shared"]);
    let second = mount_mod(root.path(), "simoder.second", &["shared"]);
    let inputs = [
        Schema4MountInput {
            mod_root: &first,
            activation_order: 0,
        },
        Schema4MountInput {
            mod_root: &second,
            activation_order: 1,
        },
    ];
    let plan = prepare_schema4_mods(&inputs, &AllocationState::default());
    assert_eq!(plan.mounted.len(), 1);
    assert_eq!(plan.mounted[0].mod_id, "simoder.first");
    assert_eq!(plan.mounted[0].region_id, "shared");
    assert_eq!(plan.failed.len(), 1);
    let failed = &plan.failed[0];
    assert_eq!(failed.mod_id, "simoder.second");
    assert_eq!(failed.region_id, "shared");
    assert_eq!(failed.activation_order, 1);
    assert_eq!(failed.failure.rule(), "region-name");
    match &failed.failure {
        RegionFailure::Allocation(conflict) => {
            assert_eq!(conflict.id(), "region-name");
            assert_eq!(
                conflict.winner.as_ref().map(|winner| winner.describe()),
                Some("simoder.first:shared".to_string())
            );
            assert_eq!(conflict.loser.describe(), "simoder.second:shared");
            assert!(conflict.resolution.contains("simoder.first:shared"));
            assert!(conflict.resolution.contains("simoder.second:shared"));
        }
        other => panic!("expected allocation conflict, got {other:?}"),
    }
    assert_eq!(plan.allocation.conflicts.len(), 1);
    assert_eq!(plan.allocation.regions.len(), 2);
    assert_eq!(plan.allocation.active_regions().count(), 1);
    // Only the winning region claims a slot; the loser never pins state.
    assert_eq!(plan.state.region_slots.len(), 1);
    assert_eq!(
        plan.state.region_slots.get("shared"),
        Some(&plan.mounted[0].slot)
    );
    assert_eq!(
        plan.log_line(),
        "schema4-mount mods=2 regions=2 mounted=1 failed=1 failed_mods=0 conflicts=1 slots=1"
    );
    // Logs: summary, conflict line, failed line, mounted line.
    assert_eq!(plan.log_lines().len(), 4);
    assert_eq!(
        plan.log_lines()[1],
        "schema4-conflict rule=region-name winner=simoder.first:shared loser=simoder.second:shared resolution=\"disable 'simoder.first:shared' or rename 'simoder.second:shared' (region name 'shared' is already claimed by 'simoder.first:shared')\""
    );
    assert!(plan.log_lines()[2].contains(
        "schema4-region-failed region=simoder.second:shared reason=allocation rule=region-name winner=simoder.first:shared"
    ));
    assert!(plan.log_lines()[3].contains("schema4-region-mounted region=simoder.first:shared"));
    // The same conflict is also visible in the allocation report log line.
    assert_eq!(
        plan.allocation.log_line(),
        "region-framework regions=2 slots=1 conflicts=1"
    );
}

#[test]
fn a_retail_name_region_is_rejected_while_a_valid_sibling_mounts() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = mount_mod(
        root.path(),
        "simoder.retail",
        &["superflat", "granite-lake"],
    );
    let plan = prepare_schema4_mod(&mod_root, 0, &AllocationState::default()).expect("mod loads");
    assert_eq!(plan.mounted.len(), 1);
    assert_eq!(plan.mounted[0].region_id, "superflat");
    assert_eq!(plan.failed.len(), 1);
    let failed = &plan.failed[0];
    assert_eq!(failed.region_id, "granite-lake");
    assert_eq!(failed.failure.rule(), "retail-name-collision");
    assert!(matches!(failed.failure, RegionFailure::Validation(_)));
    // No allocation for the rejected region: no conflict, no slot, no pin.
    assert!(plan.allocation.conflicts.is_empty());
    assert_eq!(plan.allocation.regions.len(), 1);
    assert_eq!(plan.state.region_slots.len(), 1);
    assert!(!plan.state.region_slots.contains_key("granite-lake"));
    assert!(plan.logs.iter().any(|line| {
        line.contains("reason=validation rule=retail-name-collision")
            && line.contains("region=simoder.retail:granite-lake")
    }));
}

#[test]
fn a_mod_with_zero_valid_regions_yields_a_clean_empty_plan() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = mount_mod(root.path(), "simoder.broken", &["granite-lake"]);
    let state = AllocationState::default();
    let plan = prepare_schema4_mod(&mod_root, 0, &state).expect("mod loads");
    assert!(plan.is_empty());
    assert!(plan.mounted.is_empty());
    assert_eq!(plan.failed.len(), 1);
    assert_eq!(plan.failed[0].failure.rule(), "retail-name-collision");
    assert!(plan.allocation.regions.is_empty());
    assert!(plan.allocation.conflicts.is_empty());
    assert_eq!(plan.state, state, "no allocation for a rejected region");
    assert_eq!(
        plan.log_line(),
        "schema4-mount mods=1 regions=0 mounted=0 failed=1 failed_mods=0 conflicts=0 slots=0"
    );
    assert_eq!(plan.log_lines().len(), 2);
    assert!(plan.log_lines()[1].contains("schema4-region-failed region=simoder.broken:granite-lake reason=validation rule=retail-name-collision"));
}

#[test]
fn cross_mod_environment_and_uid_pins_collide_first_wins() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let first = mount_mod(root.path(), "simoder.env-first", &["alpha"]);
    let second = mount_mod(root.path(), "simoder.env-second", &["beta"]);
    let inputs = [
        Schema4MountInput {
            mod_root: &first,
            activation_order: 0,
        },
        Schema4MountInput {
            mod_root: &second,
            activation_order: 1,
        },
    ];

    // Persisted state pins both cities to the same environment group.
    let mut state = AllocationState::default();
    state
        .environments
        .insert("alpha/alpha-city".into(), SIMODER_ENVIRONMENT_BASE);
    state
        .environments
        .insert("beta/beta-city".into(), SIMODER_ENVIRONMENT_BASE);
    let plan = prepare_schema4_mods(&inputs, &state);
    assert_eq!(plan.mounted.len(), 1);
    assert_eq!(plan.mounted[0].mod_id, "simoder.env-first");
    assert_eq!(plan.failed.len(), 1);
    let failed = &plan.failed[0];
    assert_eq!(failed.mod_id, "simoder.env-second");
    assert_eq!(failed.failure.rule(), "environment");
    match &failed.failure {
        RegionFailure::Allocation(conflict) => {
            assert_eq!(conflict.id(), "environment");
            assert_eq!(
                conflict.winner.as_ref().map(|winner| winner.describe()),
                Some("simoder.env-first:alpha/alpha-city".to_string())
            );
            assert_eq!(
                conflict.loser.describe(),
                "simoder.env-second:beta/beta-city"
            );
        }
        other => panic!("expected environment conflict, got {other:?}"),
    }
    assert!(plan.log_lines().iter().any(|line| line.contains(
        "schema4-conflict rule=environment winner=simoder.env-first:alpha/alpha-city loser=simoder.env-second:beta/beta-city"
    )));
    assert_eq!(plan.allocation.regions.len(), 2);
    assert_eq!(plan.allocation.active_regions().count(), 1);

    // Persisted state pins both cities to the same city uid.
    let mut state = AllocationState::default();
    state
        .city_uids
        .insert("alpha/alpha-city".into(), REGION_VIEW_BOX_UID_BASE);
    state
        .city_uids
        .insert("beta/beta-city".into(), REGION_VIEW_BOX_UID_BASE);
    let plan = prepare_schema4_mods(&inputs, &state);
    assert_eq!(plan.mounted.len(), 1);
    assert_eq!(plan.mounted[0].mod_id, "simoder.env-first");
    assert_eq!(plan.failed[0].failure.rule(), "city-uid");
    assert!(
        plan.logs
            .iter()
            .any(|line| line.contains("schema4-conflict rule=city-uid"))
    );
}

#[test]
fn re_running_with_persisted_state_is_deterministic() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = mount_mod(root.path(), "simoder.rerun", &["alpha", "beta"]);
    let state = AllocationState::default();
    let first = prepare_schema4_mod(&mod_root, 0, &state).expect("first run");
    let second = prepare_schema4_mod(&mod_root, 0, &first.state).expect("second run");
    assert_eq!(second.log_lines(), first.log_lines());
    assert_eq!(second.state, first.state);
    assert_eq!(second.allocation, first.allocation);
    assert_eq!(second.mounted.len(), first.mounted.len());
    for (left, right) in first.mounted.iter().zip(&second.mounted) {
        assert_eq!(left.mod_id, right.mod_id);
        assert_eq!(left.region_id, right.region_id);
        assert_eq!(left.slot, right.slot);
        assert_eq!(left.cities, right.cities);
        assert_eq!(left.package, right.package);
        assert_eq!(left.package_digest, right.package_digest);
        assert_eq!(left.cache_key.digest_hex(), right.cache_key.digest_hex());
        assert_eq!(left.cache_directory, right.cache_directory);
        assert_eq!(left.manifest.cache_key, right.manifest.cache_key);
    }
    // A fresh run from the default state produces the same identities.
    let fresh = prepare_schema4_mod(&mod_root, 0, &state).expect("fresh run");
    let fresh_slots: Vec<u32> = fresh.mounted.iter().map(|m| m.slot).collect();
    let first_slots: Vec<u32> = first.mounted.iter().map(|m| m.slot).collect();
    assert_eq!(fresh_slots, first_slots);
}

#[test]
fn a_mod_level_failure_does_not_abort_siblings() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let good = mount_mod(root.path(), "simoder.good", &["superflat"]);
    let bad = root.path().join("simoder.bad");
    write(
        &bad,
        "mod.toml",
        b"schemaVersion = 3\ncontract = \"simoder.region\"\n",
    );
    let inputs = [
        Schema4MountInput {
            mod_root: &bad,
            activation_order: 0,
        },
        Schema4MountInput {
            mod_root: &good,
            activation_order: 1,
        },
    ];
    let plan = prepare_schema4_mods(&inputs, &AllocationState::default());
    assert_eq!(plan.mounted.len(), 1);
    assert_eq!(plan.mounted[0].mod_id, "simoder.good");
    assert_eq!(plan.failed_mods.len(), 1);
    assert_eq!(plan.failed_mods[0].mod_id, "simoder.bad");
    assert_eq!(plan.failed_mods[0].rule.as_str(), "legacy-schema");
    assert!(
        plan.log_lines()
            .iter()
            .any(|line| line.contains("schema4-mod-failed mod=simoder.bad rule=legacy-schema"))
    );
    assert_eq!(
        plan.log_line(),
        "schema4-mount mods=2 regions=1 mounted=1 failed=0 failed_mods=1 conflicts=0 slots=1"
    );
    // The mod-level error is fatal for the single-mod entry point.
    assert!(prepare_schema4_mod(&bad, 0, &AllocationState::default()).is_err());
}

#[test]
fn synthesis_failure_after_allocation_never_pins_identities() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    // An unsafe mod directory name passes load but fails synthesis (`InvalidModId`).
    let bad_id = root.path().join("bad mod!");
    write(&bad_id, "mod.toml", manifest(&["superflat"]).as_bytes());
    write_region(
        &bad_id,
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city"),
    );
    let png_1 = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(&bad_id, image, &png_1);
    }
    let raster = grayscale16_png(1024, 1024);
    let city_dir = "regions/superflat/cities/superflat-city";
    write(&bad_id, &format!("{city_dir}/masks/coal.png"), &raster);
    write(&bad_id, &format!("{city_dir}/masks/ore.png"), &raster);
    let plan = prepare_schema4_mod(&bad_id, 0, &AllocationState::default()).expect("mod loads");
    assert!(plan.mounted.is_empty());
    assert_eq!(plan.failed.len(), 1);
    assert_eq!(plan.failed[0].failure.rule(), "synthesis");
    assert!(matches!(
        plan.failed[0].failure,
        RegionFailure::Synthesis(_)
    ));
    // The allocator assigned a slot, but the failed region is cleared from the effective report
    // and never reaches the persisted state.
    assert_eq!(plan.allocation.regions.len(), 1);
    assert!(!plan.allocation.regions[0].active);
    assert!(plan.allocation.regions[0].region_slot.is_none());
    assert!(plan.state.region_slots.is_empty());
    assert!(plan.state.environments.is_empty());
    assert_eq!(plan.state, AllocationState::default());
    // The empty allocation report still renders its own framework line; the mount summary counts 0.
    assert_eq!(
        plan.log_line(),
        "schema4-mount mods=1 regions=1 mounted=0 failed=1 failed_mods=0 conflicts=0 slots=0"
    );
    assert!(plan.log_lines().iter().any(|line| line.contains(
        "schema4-region-failed region=bad mod!:superflat reason=synthesis rule=synthesis"
    )));
}

#[test]
fn adjacent_mounted_regions_use_disjoint_internal_unit_uids() {
    let plan = assert_disjoint_internal_unit_uids(&numbered_locally(&["alpha", "beta"]));
    assert_eq!(plan.mounted[0].slot, FIRST_CUSTOM_REGION_SLOT);
    assert_eq!(plan.mounted[1].slot, FIRST_CUSTOM_REGION_SLOT + 1);
}

#[test]
fn regions_numbered_by_name_use_disjoint_internal_unit_uids() {
    let plan = assert_disjoint_internal_unit_uids(&AllocationState::default());
    assert!(
        plan.mounted
            .iter()
            .all(|region| region.slot >= NAME_REGION_SLOT_BASE)
    );
}

/// Mount two regions with `state` and check that their states share no unit uid.
fn assert_disjoint_internal_unit_uids(state: &AllocationState) -> Schema4MountPlan {
    // Two consecutive regions (single city each) reproduce the A1 -> A2 load sequence: before the
    // fix the first region's city internal uids started at the second region's allocated city uid,
    // and the second region's region-state unit reused that uid. The mount path must bind each
    // region slot so its internal uids live in the slot's reserved block. A single-city region
    // site-0 state carries its plot anchor (uid = city uid) plus two plot auxiliaries (internal
    // slot-block uids).
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = routed_mod(root.path(), "simoder.envfix", &["alpha", "beta"]);
    let plan = prepare_schema4_mod(&mod_root, 0, state).expect("prepares");
    assert_eq!(plan.mounted.len(), 2);
    let alpha = &plan.mounted[0];
    let beta = &plan.mounted[1];
    assert!(alpha.slot <= MAX_CUSTOM_REGION_SLOT);
    assert!(beta.slot <= MAX_CUSTOM_REGION_SLOT);

    let mut per_region: Vec<(u32, std::collections::BTreeSet<u32>)> = Vec::new();
    for mounted in [alpha, beta] {
        let city_uid = mounted.cities[0].city_uid;
        let region_uids = state_unit_uids(&mounted.states, 0x7439_CB9C);
        let city_uids = state_unit_uids(&mounted.states, 0x031B_DB87);
        let region_base = region_internal_unit_uid_base(mounted.slot).expect("region uid base");
        assert_eq!(
            region_uids,
            vec![city_uid, region_base, region_base + 1],
            "single-city region state: plot anchor + two plot auxiliaries"
        );
        let city_base = city_internal_unit_uid_base(mounted.slot).expect("city uid base");
        assert!(city_base > region_base);
        let internal: Vec<u32> = city_uids
            .iter()
            .copied()
            .filter(|uid| *uid != city_uid)
            .collect();
        assert!(!internal.is_empty(), "city state has internal units");
        assert!(
            internal
                .iter()
                .all(|uid| *uid >= city_base && *uid < city_base + 256),
            "city internal uids must lie in the city internal sub-block"
        );
        let all: std::collections::BTreeSet<u32> =
            region_uids.into_iter().chain(city_uids).collect();
        per_region.push((mounted.slot, all));
    }
    let overlap: Vec<u32> = per_region[0]
        .1
        .intersection(&per_region[1].1)
        .copied()
        .collect();
    assert!(
        overlap.is_empty(),
        "adjacent mounted regions share EGB unit uids: {overlap:08X?}"
    );
    plan
}

#[test]
fn synthesize_generated_states_matches_the_plan_overlay_entries() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = mount_mod(root.path(), "simoder.generated", &["superflat"]);
    let loaded = load_region_mod(&mod_root).expect("mod loads");
    let region = loaded.valid_regions().next().expect("valid region");
    let binding = SynthesisBinding::defaults_for(region);
    let plan = plan_region_with_binding(&mod_root, region, &binding).expect("plan builds");
    let states = synthesize_generated_states(&mod_root, region, &binding)
        .expect("generated states synthesize");
    let overlay_entries: Vec<&simoder_mods::schema4::PlannedEntry> = plan
        .entries
        .iter()
        .filter(|entry| entry.delivery == simoder_mods::schema4::Delivery::Overlay)
        .collect();
    assert_eq!(states.len(), overlay_entries.len());
    assert_eq!(states.len(), 2, "region state + one city state");
    assert!(states[0].is_region(), "region state is first");
    assert_eq!(states[0].tgi.instance, 0x7439_CB9C);
    assert_eq!(states[1].city.as_deref(), Some("superflat-city"));
    for state in &states {
        let role = if state.is_region() {
            "region.state"
        } else {
            "city.egb"
        };
        let entry = overlay_entries
            .iter()
            .find(|entry| entry.resource == state.tgi)
            .unwrap_or_else(|| panic!("{role} overlay entry"));
        assert_eq!(state.packed, entry.data, "{role} packed bytes");
        assert!(state.side.is_some(), "{role} is a readable state");
        assert!(state.maps > 0, "{role} carries maps");
    }
    assert_eq!(
        states[0].environment,
        RetailTemplate::for_region("superflat").region_group()
    );
    assert_eq!(states[1].environment, SIMODER_ENVIRONMENT_BASE);
}
