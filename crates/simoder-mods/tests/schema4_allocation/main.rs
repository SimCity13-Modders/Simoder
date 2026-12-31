//! Integration tests for Simoder-owned Schema 4 allocation and conflict reporting
//! (framework slice).

use std::collections::BTreeMap;

use simoder_mods::schema4::{
    AllocatedRegion, AllocationConflict, AllocationSpace, AllocationState, CityAllocationRequest,
    ConflictKind, FIRST_CUSTOM_BOX_SLOT, FIRST_CUSTOM_REGION_SLOT, INTERNAL_UNIT_UID_BASE,
    INTERNAL_UNIT_UID_STRIDE, MAX_ALLOCATABLE_SITE_UID, MAX_CUSTOM_REGION_SLOT, MAX_SITE_UID,
    NAME_ENVIRONMENT_BASE, REGION_VIEW_BOX_UID_BASE, REGION_VIEW_BOX_UID_LIMIT,
    RETAIL_BOX_SLOT_FIRST, RETAIL_BOX_SLOT_LAST, RETAIL_REGION_NAMES, RETAIL_REGION_SLOT_COUNT,
    RegionAllocationRequest, RegionFrameworkReport, SHARED_PLOT_LOW_UID_BLOCK_END,
    SIMODER_CITY_UID_BASE, SIMODER_ENVIRONMENT_BASE, city_internal_unit_uid_base,
    is_allocatable_site_uid, is_region_view_box_uid, is_shared_plot_anchor_low_uid,
    region_internal_unit_uid_base, shared_plot_great_work_slot_uid,
};

use simoder_mods::schema4::{
    allocate_regions, is_reserved_id, is_retail_box_slot, is_retail_region_slot,
    retail_name_collision,
};

fn city(name: &str, side: u32) -> CityAllocationRequest {
    CityAllocationRequest {
        city: name.to_string(),
        width_meters: side,
        height_meters: side,
    }
}

fn request(mod_id: &str, region: &str, cities: &[(&str, u32)]) -> RegionAllocationRequest {
    request_with_works(mod_id, region, cities, 0)
}

/// Allocate on a PC where the region slot that each map's name gives is in use, so that all maps get
/// local numbers.
fn allocate_locally(
    requests: &[RegionAllocationRequest],
    state: &AllocationState,
) -> RegionFrameworkReport {
    let mut state = state.clone();
    for request in requests {
        let alone = allocate_regions(std::slice::from_ref(request), &AllocationState::default());
        if let Some(slot) = alone.regions[0].region_slot {
            let holder = format!("in-use.{}", request.region);
            state.region_slots.insert(holder, slot);
        }
    }
    allocate_regions(requests, &state)
}

fn request_with_works(
    mod_id: &str,
    region: &str,
    cities: &[(&str, u32)],
    great_work_count: usize,
) -> RegionAllocationRequest {
    RegionAllocationRequest {
        mod_id: mod_id.to_string(),
        region: region.to_string(),
        cities: cities
            .iter()
            .map(|(name, side)| city(name, *side))
            .collect(),
        great_work_count,
        shared_plot: false,
    }
}

fn by_claim<'a>(
    report: &'a RegionFrameworkReport,
    mod_id: &str,
    region: &str,
) -> &'a AllocatedRegion {
    report
        .regions
        .iter()
        .find(|entry| entry.mod_id == mod_id && entry.region == region)
        .expect("requested region is in the report")
}

fn failure<'a>(
    report: &'a RegionFrameworkReport,
    region: &AllocatedRegion,
) -> &'a AllocationConflict {
    report
        .conflict_for(region)
        .expect("failed region has a conflict")
}

/// A retail-pinned region (Confluence) declares five cities with retail city uids 1026..=1030.
fn pinned_confluence_state() -> AllocationState {
    AllocationState {
        city_uids: BTreeMap::from([
            ("confluence/c1".to_string(), 1026),
            ("confluence/c2".to_string(), 1027),
            ("confluence/c3".to_string(), 1028),
            ("confluence/c4".to_string(), 1029),
            ("confluence/c5".to_string(), 1030),
        ]),
        ..AllocationState::default()
    }
}

mod allocation_great_works;
mod allocation_low_uid;
mod allocation_name_numbers;
mod allocation_regions;
mod allocation_shared_plot;
