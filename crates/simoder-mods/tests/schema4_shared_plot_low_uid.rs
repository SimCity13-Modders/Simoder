#![forbid(unsafe_code)]

//! Shared-plot low-uid allocation, synthesis and mount wiring tests: a retail-pinned Confluence
//! region (cities `1026..=1030`, Great Work `1032`) plans 157 units at slot 8 uid 1032, mount
//! threads `RegionAllocationRequest::shared_plot`, and colliding site uids fail closed.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use common::game_data::ensure_game_data;
use common::schema4::write_confluence_test_mod;
use common::shared_plot_extract::{canonical_city_contexts, canonical_great_work};
use simoder_mods::schema4::{
    AllocationState, CityAllocationRequest, CityBinding, ConflictKind, EntryRole,
    FIRST_CUSTOM_REGION_SLOT, GREAT_WORK_SITE_ID, ROUTE_CONTROLLER_ID, RegionAllocationRequest,
    RegionFailure, SHARED_PLOT_ANCHOR_ID, SharedPlotError, SparseUnitTable, SynthesisBinding,
    UnitError, allocate_regions, decode_state_prefix, gunzip_state, load_region_mod,
    parse_shared_plot_document, plan_region_with_binding, prepare_schema4_mod,
    shared_plot_descriptor, shared_plot_region_unit_table,
};

/// Retail-pinned Confluence allocation state (`confluence-s4/city-1026..=city-1030`).
fn pinned_confluence_state() -> AllocationState {
    AllocationState {
        city_uids: (0..5)
            .map(|index| (format!("confluence-s4/city-{}", 1026 + index), 1026 + index))
            .collect(),
        ..AllocationState::default()
    }
}

/// Assert the retail low-uid shared-plot region-unit table: 157 records in 158 slots, anchors
/// 1026..=1030, Great Work uid 1032 at slot 8, slot 9 still the route controller uid 1033.
fn assert_retail_low_uid_region_table(table: &SparseUnitTable) {
    assert_eq!(table.table.units.len(), 157, "record count");
    assert_eq!(table.max_slots, 158, "max_slots");
    assert_eq!(table.table.next_uid(), 1183, "next_uid");
    let uids: BTreeSet<u32> = table.table.units.iter().map(|unit| unit.uid).collect();
    assert_eq!(uids.len(), 157, "region unit uids are unique");
    let anchors: BTreeSet<u32> = table
        .table
        .units
        .iter()
        .filter(|unit| unit.id == SHARED_PLOT_ANCHOR_ID)
        .map(|unit| unit.uid)
        .collect();
    assert_eq!(
        anchors,
        BTreeSet::from([1026, 1027, 1028, 1029, 1030]),
        "shared-plot anchors keep the allocated retail city uids"
    );
    let gw_index = table
        .table
        .units
        .iter()
        .position(|unit| unit.id == GREAT_WORK_SITE_ID)
        .expect("Great Work site unit");
    let great_work = &table.table.units[gw_index];
    assert_eq!(great_work.uid, 1032, "Great Work site uid");
    assert_eq!(table.slots[gw_index], 8, "Great Work region-unit slot N+3");
    assert_eq!(
        table
            .table
            .units
            .iter()
            .filter(|unit| unit.uid == 1032)
            .count(),
        1,
        "uid 1032 is unique (no slot 9 duplicate)"
    );
    let uid_1033: Vec<_> = table
        .table
        .units
        .iter()
        .filter(|unit| unit.uid == 1033)
        .collect();
    assert_eq!(uid_1033.len(), 1, "slot 9 owns uid 1033");
    assert_eq!(
        uid_1033[0].id, ROUTE_CONTROLLER_ID,
        "uid 1033 belongs to the slot 9 route controller, not a substituted Great Work"
    );
}

/// Decode the regional site-0 unit table from synthesized overlay states.
fn region_unit_table(states: &[simoder_mods::schema4::GeneratedState]) -> SparseUnitTable {
    let state = states
        .iter()
        .find(|state| state.is_region())
        .expect("regional site-0 state");
    let raw = gunzip_state(&state.packed).expect("region state gzip");
    let (_, _, tail) = decode_state_prefix(&raw).expect("region state prefix");
    let (table, _) = SparseUnitTable::parse_prefix(&raw[tail..]).expect("region unit table");
    table
}

#[test]
fn allocated_low_uid_shared_plot_plans_retail_region_unit_table() {
    ensure_game_data();
    let temp = tempfile::Builder::new()
        .prefix("confluence-low-uid-plan-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("temp dir");
    let mod_root = write_confluence_test_mod(temp.path());
    let loaded = load_region_mod(&mod_root).expect("synthetic Confluence mod loads");
    let rejections: Vec<String> = loaded
        .rejections()
        .map(|rejection| format!("{} at {}", rejection.rule(), rejection.location()))
        .collect();
    assert!(rejections.is_empty(), "rejections: {rejections:?}");
    let region = loaded
        .valid_regions()
        .next()
        .expect("valid Confluence region")
        .clone();
    assert!(
        region.shared_plot.is_some(),
        "shared-plot declaration binds"
    );
    assert_eq!(
        region.map.as_ref().expect("map").great_works[0].site_uid,
        1032,
        "validated shared-plot placeholder uses the retail Great Work slot uid"
    );
    let request = RegionAllocationRequest {
        mod_id: "mod.confluence".to_string(),
        region: region.name.clone(),
        cities: region
            .cities
            .iter()
            .map(|city| CityAllocationRequest {
                city: city.name.clone(),
                width_meters: city.width_meters,
                height_meters: city.height_meters,
            })
            .collect(),
        great_work_count: region.map.as_ref().map_or(0, |map| map.great_works.len()),
        shared_plot: region.shared_plot.is_some(),
    };
    let report = allocate_regions(&[request], &pinned_confluence_state());
    assert!(
        report.conflicts.is_empty(),
        "allocation conflicts: {:?}",
        report.conflicts
    );
    let allocated = report
        .regions
        .iter()
        .find(|region| region.region == "confluence-s4")
        .expect("allocated region");
    assert!(allocated.active);
    assert_eq!(allocated.region_slot, Some(FIRST_CUSTOM_REGION_SLOT));
    let mut city_uids: Vec<u32> = allocated.cities.iter().map(|city| city.city_uid).collect();
    city_uids.sort_unstable();
    assert_eq!(city_uids, vec![1026, 1027, 1028, 1029, 1030]);
    assert_eq!(allocated.great_work_uids, vec![1032]);
    let binding = SynthesisBinding {
        cities: region
            .cities
            .iter()
            .map(|city| {
                let allocated_city = allocated
                    .cities
                    .iter()
                    .find(|candidate| candidate.city == city.name)
                    .unwrap_or_else(|| panic!("city {} not allocated", city.name));
                CityBinding {
                    city: city.name.clone(),
                    environment: allocated_city.environment,
                    city_uid: allocated_city.city_uid,
                }
            })
            .collect(),
        great_work_uids: allocated.great_work_uids.clone(),
        region_slot: allocated.region_slot,
    };
    let plan = plan_region_with_binding(&mod_root, &region, &binding).expect("plan builds");
    let entry = plan
        .entries
        .iter()
        .find(|entry| matches!(entry.role, EntryRole::RegionState))
        .expect("region state entry");
    let raw = gunzip_state(&entry.data).expect("region state gzip");
    let (_, _, tail) = decode_state_prefix(&raw).expect("region state prefix");
    let (table, _) = SparseUnitTable::parse_prefix(&raw[tail..]).expect("region unit table");
    assert_retail_low_uid_region_table(&table);
}

#[test]
fn mount_prepare_threads_shared_plot_and_refuses_an_occupied_slot_uid() {
    ensure_game_data();
    let temp = tempfile::Builder::new()
        .prefix("confluence-low-uid-mount-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("temp dir");
    let mod_root = write_confluence_test_mod(temp.path());
    let state = pinned_confluence_state();
    let mount = prepare_schema4_mod(&mod_root, 0, &state).expect("mount prepares");
    assert!(
        mount.failed.is_empty(),
        "mount failures: {:?}",
        mount
            .failed
            .iter()
            .map(|failure| failure.log_line.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(mount.mounted.len(), 1);
    let mounted = &mount.mounted[0];
    assert_eq!(mounted.region_id, "confluence-s4");
    assert_eq!(mounted.great_work_uids, vec![1032]);
    let mut city_uids: Vec<u32> = mounted.cities.iter().map(|city| city.city_uid).collect();
    city_uids.sort_unstable();
    assert_eq!(city_uids, vec![1026, 1027, 1028, 1029, 1030]);
    assert_eq!(mounted.slot, FIRST_CUSTOM_REGION_SLOT);
    assert_retail_low_uid_region_table(&region_unit_table(&mounted.states));
    // The persisted next state keeps the allocated low uids, so a second pass stays low.
    for uid in 1026..=1030 {
        assert_eq!(
            mount
                .state
                .city_uids
                .get(&format!("confluence-s4/city-{uid}")),
            Some(&uid)
        );
    }

    // With the retail Great Work slot uid already occupied, mount refuses the region with a
    // typed shared-plot conflict instead of allocating the colliding 1033 and failing synthesis.
    let mut occupied = state.clone();
    occupied.city_uids.insert("other/city".to_string(), 1032);
    let mount = prepare_schema4_mod(&mod_root, 0, &occupied).expect("mount prepares");
    assert!(mount.mounted.is_empty());
    assert_eq!(mount.failed.len(), 1);
    let conflict = match &mount.failed[0].failure {
        RegionFailure::Allocation(conflict) => conflict,
        other => panic!("unexpected mount failure: {other:?}"),
    };
    assert_eq!(conflict.id(), "shared-plot-uid");
    assert!(matches!(
        conflict.kind,
        ConflictKind::SharedPlotUid { uid: 1032, .. }
    ));

    // Fresh allocation state: default low allocation now gives the shared-plot region its retail
    // low uids directly (1026..=1030 cities, Great Work 1032) without pre-seeded city pins; the
    // earlier fresh-allocation gap is closed.
    let fresh =
        prepare_schema4_mod(&mod_root, 0, &AllocationState::default()).expect("mount prepares");
    assert!(
        fresh.failed.is_empty(),
        "fresh mount failures: {:?}",
        fresh
            .failed
            .iter()
            .map(|failure| failure.log_line.clone())
            .collect::<Vec<_>>()
    );
    let fresh = &fresh.mounted[0];
    assert_eq!(fresh.great_work_uids, vec![1032]);
    assert_eq!(
        fresh
            .cities
            .iter()
            .map(|city| city.city_uid)
            .collect::<Vec<_>>(),
        [1026, 1027, 1028, 1029, 1030],
        "fresh allocation state gets the retail low city uids without pre-seeded pins"
    );
}

#[test]
fn shared_plot_table_rejects_site_uids_that_collide_with_generated_slot_uids() {
    ensure_game_data();
    let tracked = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/shared_plot/confluence-shared-plot.toml");
    let text = fs::read_to_string(&tracked).expect("tracked declaration");
    let declaration = parse_shared_plot_document(
        &text,
        "tests/fixtures/shared_plot/confluence-shared-plot.toml",
    )
    .expect("declaration parses");
    // Great Work site uid 1033 duplicates the slot 9 route-controller uid 1024 + 9.
    let mut work = canonical_great_work();
    work.site_uid = 1033;
    let descriptor = shared_plot_descriptor(&declaration, &canonical_city_contexts(), &work)
        .expect("descriptor");
    let error = shared_plot_region_unit_table(&descriptor)
        .expect_err("a Great Work uid colliding with slot 9 must fail closed");
    assert!(
        matches!(
            error,
            SharedPlotError::Unit(UnitError::DuplicateUid { uid: 1033 })
        ),
        "unexpected error: {error:?}"
    );
    // An anchor uid at 1033 collides with the same generated slot 9 uid.
    let mut cities = canonical_city_contexts();
    cities[4].uid = 1033;
    let descriptor =
        shared_plot_descriptor(&declaration, &cities, &canonical_great_work()).expect("descriptor");
    let error = shared_plot_region_unit_table(&descriptor)
        .expect_err("an anchor uid colliding with slot 9 must fail closed");
    assert!(
        matches!(
            error,
            SharedPlotError::Unit(UnitError::DuplicateUid { uid: 1033 })
        ),
        "unexpected error: {error:?}"
    );
}
