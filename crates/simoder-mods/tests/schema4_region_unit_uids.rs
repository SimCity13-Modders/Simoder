#![forbid(unsafe_code)]

//! Regression for the adjacent-region internal-unit uid collision: two regions loaded
//! one after another must not share any region/city EGB unit uid. Site uids stay as allocated;
//! internal uids (region plot auxiliaries, pair markers, city telemetry/links) come from each
//! region slot's reserved block (`0x6000_0000 + slot * 512`).

mod common;

use std::collections::BTreeSet;

use common::egb_fixtures::fixture_a;
use simoder_mods::schema4::{
    EgbError, INTERNAL_UNIT_UID_BASE, RegionalEgbInput, RegionalEgbOutput, StateEgbTail,
    UnitOptions, UnitTable, build_regional_egb, city_internal_unit_uid_base,
    region_internal_unit_uid_base,
};

/// Unit uids of one state tail, in slot order (parsed from the encoded table).
fn tail_uids(tail: &StateEgbTail) -> Vec<u32> {
    UnitTable::parse(&tail.unit_table)
        .expect("unit table parses")
        .units
        .iter()
        .map(|unit| unit.uid)
        .collect()
}

/// Every region-state and city-state unit uid of one synthesized region.
fn all_uids(output: &RegionalEgbOutput) -> BTreeSet<u32> {
    let mut uids: BTreeSet<u32> = tail_uids(&output.region).into_iter().collect();
    for city in output.cities.iter().flatten() {
        uids.extend(tail_uids(city));
    }
    uids
}

/// Fixture A with the allocated identities of one live fixture region.
fn region_input(slot: u32, cities: &[u32], great_works: &[u32]) -> RegionalEgbInput {
    let mut input = fixture_a(UnitOptions::minimal());
    for (city, &uid) in input.cities.iter_mut().zip(cities) {
        city.uid = uid;
    }
    for (work, &uid) in input.great_works.iter_mut().zip(great_works) {
        work.site_uid = uid;
    }
    input.internal_unit_uid_base = region_internal_unit_uid_base(slot);
    input
}

#[test]
fn adjacent_regions_have_disjoint_region_and_city_internal_unit_uids() {
    // Live fixture identities around the failure: branch A1 (slot 20, cities 0x534D000D..12,
    // Great Works 0x534D0013/14) then branch A2 (slot 21, cities 0x534D0015..1A, Great Works
    // 0x534D001B/1C). Before this fix A1's internal uids 0x534D0015..20 collided with A2's
    // allocated city/Great-Work uids and A2 failed at load with SC_CITY_LOAD_FAILED_ERROR 102.
    let slot_a = 20;
    let slot_b = 21;
    let cities_a = [
        0x534D_000D,
        0x534D_000E,
        0x534D_000F,
        0x534D_0010,
        0x534D_0011,
        0x534D_0012,
    ];
    let works_a = [0x534D_0013, 0x534D_0014];
    let cities_b = [
        0x534D_0015,
        0x534D_0016,
        0x534D_0017,
        0x534D_0018,
        0x534D_0019,
        0x534D_001A,
    ];
    let works_b = [0x534D_001B, 0x534D_001C];

    let a = build_regional_egb(&region_input(slot_a, &cities_a, &works_a)).expect("region A");
    let b = build_regional_egb(&region_input(slot_b, &cities_b, &works_b)).expect("region B");

    let base_a = region_internal_unit_uid_base(slot_a).expect("slot A base");
    let base_b = region_internal_unit_uid_base(slot_b).expect("slot B base");
    assert_eq!(base_b, base_a + 512);
    let city_base_a = city_internal_unit_uid_base(slot_a).expect("slot A city base");
    let city_base_b = city_internal_unit_uid_base(slot_b).expect("slot B city base");
    assert!(base_a >= INTERNAL_UNIT_UID_BASE);

    for (label, output, cities, works, base, city_base) in [
        ("A", &a, &cities_a[..], &works_a[..], base_a, city_base_a),
        ("B", &b, &cities_b[..], &works_b[..], base_b, city_base_b),
    ] {
        let site_uids: BTreeSet<u32> = cities.iter().chain(works.iter()).copied().collect();
        let region_uids = tail_uids(&output.region);
        // Site-bound region units keep their allocated uids; every auxiliary unit uid is inside
        // this slot's region sub-block.
        for uid in &site_uids {
            assert!(
                region_uids.contains(uid),
                "region {label}: site uid 0x{uid:08X} is a region plot-anchor/Great-Work unit"
            );
        }
        let internal_region: Vec<u32> = region_uids
            .iter()
            .copied()
            .filter(|uid| !site_uids.contains(uid))
            .collect();
        assert!(
            internal_region
                .iter()
                .all(|uid| *uid >= base && *uid < base + 256),
            "region {label}: region internal uids {internal_region:08X?} must lie in [{base:08X}, {:08X})",
            base + 256
        );
        for city in output.cities.iter().flatten() {
            let city_uids = tail_uids(city);
            for uid in &site_uids {
                assert!(
                    city_uids.contains(uid),
                    "region {label}: city state references site uid 0x{uid:08X}"
                );
            }
            let internal_city: Vec<u32> = city_uids
                .iter()
                .copied()
                .filter(|uid| !site_uids.contains(uid))
                .collect();
            assert!(
                internal_city
                    .iter()
                    .all(|uid| *uid >= city_base && *uid < city_base + 256),
                "region {label}: city internal uids {internal_city:08X?} must lie in [{city_base:08X}, {:08X})",
                city_base + 256
            );
        }
    }

    // The whole unit-uid surface of the two consecutive regions is disjoint: the game keeps
    // region-state unit uids across region switches, so any shared uid fails the second load.
    let uids_a = all_uids(&a);
    let uids_b = all_uids(&b);
    let overlap: Vec<u32> = uids_a.intersection(&uids_b).copied().collect();
    assert!(
        overlap.is_empty(),
        "consecutive regions share unit uids: {overlap:08X?}"
    );
    // Every uid stays representable, and next_uid tracks the high internal block.
    for uids in [&uids_a, &uids_b] {
        assert!(uids.iter().all(|uid| *uid != 0 && *uid <= i32::MAX as u32));
    }
    let region_table = UnitTable::parse(&a.region.unit_table).expect("region table");
    assert!(region_table.next_uid() >= base_a);
    assert_eq!(a.region.next_uid, region_table.next_uid());
}

#[test]
fn reserved_internal_uid_base_is_validated_and_rejects_reserved_site_uids() {
    let slot = 15;
    let base = region_internal_unit_uid_base(slot).unwrap();
    let mut bad_base = region_input(slot, &[0x534D_0000], &[]);
    bad_base.internal_unit_uid_base = Some(base + 1);
    assert!(matches!(
        build_regional_egb(&bad_base),
        Err(EgbError::BadInternalUnitUidBase { base: observed }) if observed == base + 1
    ));

    let mut reserved_city = region_input(slot, &[INTERNAL_UNIT_UID_BASE], &[]);
    reserved_city.cities[0].uid = INTERNAL_UNIT_UID_BASE;
    assert!(matches!(
        build_regional_egb(&reserved_city),
        Err(EgbError::ReservedSiteUid { kind: "city", index: 0, uid }) if uid == INTERNAL_UNIT_UID_BASE
    ));
}
