#![forbid(unsafe_code)]

//! Deterministic allocation pass and first-wins conflict checks.

use std::collections::BTreeMap;

use super::name_numbers::NameNumbers;
use super::*;
/// Allocate region-list slots, per-city environments, city uids and box slots deterministically.
///
/// The request slice is in activation order; regions are processed in that order with manifest id
/// and region name as tiebreakers, and cities sorted by name. [`AllocationState`] pins persisted
/// slots and previously allocated city ids; unpinned city uids and Great Work slot uids come from
/// the free low region-view box range ([`REGION_VIEW_BOX_UID_BASE`], or
/// [`SHARED_PLOT_LOW_UID_BLOCK_END`] when the batch contains a shared-plot table), so every
/// city/GW `0x29BFE583` bin stays below the native region-view clamp. A region with an existing
/// high (`0x534D_0000+`) city pin keeps its pins and allocates its remaining uids in the high
/// Simoder namespace.
/// Great Work slot uids are reserved after each region's city uids in the same pass and pinned like
/// them, except the one of a shared plot, which follows from the city count.
///
/// First-wins: the earlier claimant keeps the allocation; the losing region is returned with
/// `active = false`, no slot and no cities, plus a typed [`AllocationConflict`] naming the winner,
/// the loser, the contested id and both resolutions. A retail-name or retail-slot collision has no
/// winner and refuses the region; retail positions are never allocated. The numbers of a new map
/// follow from its names (`name_numbers.rs`), or are local when one of them is in use. Pure: no I/O,
/// clock or randomness.
pub fn allocate_regions(
    requests: &[RegionAllocationRequest],
    state: &AllocationState,
) -> RegionFrameworkReport {
    // Activation order is the caller's slice order; manifest id / region name make ties stable.
    let mut indexed: Vec<(usize, &RegionAllocationRequest)> = requests.iter().enumerate().collect();
    indexed.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.mod_id.cmp(&right.1.mod_id))
            .then_with(|| left.1.region.cmp(&right.1.region))
    });
    let ordered: Vec<&RegionAllocationRequest> =
        indexed.into_iter().map(|(_, request)| request).collect();

    // Every value present in state is occupied, including stale entries.
    let mut used_region_slots: Vec<u32> = state.region_slots.values().copied().collect();
    let mut used_environments: Vec<u32> = state.environments.values().copied().collect();
    let mut used_uids: Vec<u32> = state.city_uids.values().copied().collect();

    // Pass 1: validate claims and persisted conflicts in deterministic order (first-wins).
    let mut failures: Vec<Option<usize>> = vec![None; ordered.len()];
    let mut conflicts: Vec<AllocationConflict> = Vec::new();
    let mut seen_region_names: BTreeMap<String, Claimant> = BTreeMap::new();
    let mut seen_state_region_slots: BTreeMap<u32, Claimant> = BTreeMap::new();
    let mut seen_state_environments: BTreeMap<u32, Claimant> = BTreeMap::new();
    let mut seen_state_uids: BTreeMap<u32, Claimant> = BTreeMap::new();
    let mut seen_state_box_slots: BTreeMap<(String, u32), Claimant> = BTreeMap::new();

    for (index, request) in ordered.iter().enumerate() {
        let claimant = Claimant {
            mod_id: request.mod_id.clone(),
            region: request.region.clone(),
            city: None,
        };
        let mut cities: Vec<&CityAllocationRequest> = request.cities.iter().collect();
        cities.sort_by(|left, right| left.city.cmp(&right.city));

        // Region-name uniqueness, retail name, persisted region slot.
        let region_conflict = region_claim_conflict(
            request,
            &claimant,
            state,
            &seen_region_names,
            &seen_state_region_slots,
        );
        if let Some(conflict) = region_conflict {
            failures[index] = Some(conflicts.len());
            conflicts.push(conflict);
            continue;
        }

        // City names and persisted environment / uid / box slot claims.
        let city_conflict = city_claims_conflict(
            request,
            &cities,
            &state.environments,
            &state.city_uids,
            &state.box_slots,
            &seen_state_environments,
            &seen_state_uids,
            &seen_state_box_slots,
        );
        if let Some(conflict) = city_conflict {
            failures[index] = Some(conflicts.len());
            conflicts.push(conflict);
            continue;
        }

        // Claim the persisted ids and name so later claims detect duplicates (first-wins).
        seen_region_names.insert(request.region.clone(), claimant.clone());
        if let Some(&slot) = state.region_slots.get(&request.region) {
            seen_state_region_slots.insert(slot, claimant.clone());
        }
        for city in &cities {
            let city_claimant = Claimant {
                mod_id: request.mod_id.clone(),
                region: request.region.clone(),
                city: Some(city.city.clone()),
            };
            let key = format!("{}/{}", request.region, city.city);
            if let Some(&value) = state.environments.get(&key) {
                seen_state_environments.insert(value, city_claimant.clone());
            }
            if let Some(&value) = state.city_uids.get(&key) {
                seen_state_uids.insert(value, city_claimant.clone());
            }
            if let Some(&slot) = state.box_slots.get(&key) {
                seen_state_box_slots.insert((request.region.clone(), slot), city_claimant);
            }
        }
    }

    // A shared-plot table places its anchors, Great Work and every generated regular/tail unit in
    // the bottom of the region-view box range (`1024 + slot`). When the batch contains a
    // shared-plot region with its single Great Work, reserve that low block so a non-shared
    // low-uid region cannot take a uid equal to a generated shared-plot uid (Confluence slot 13
    // uid 1037, etc.; F-11). The reservation applies whether the shared-plot region is low- or
    // high-pinned because its generated regular uids are always `1024 + slot`.
    let shared_plot_present = ordered.iter().enumerate().any(|(index, request)| {
        failures[index].is_none()
            && request.shared_plot
            && request.great_work_count == 1
            && !request.cities.is_empty()
    });
    let non_shared_low_base = if shared_plot_present {
        SHARED_PLOT_LOW_UID_BLOCK_END
    } else {
        REGION_VIEW_BOX_UID_BASE
    };

    // Pass 2: allocate values for active regions in deterministic order.
    let mut regions: Vec<AllocatedRegion> = Vec::with_capacity(ordered.len());
    for (index, request) in ordered.iter().enumerate() {
        if let Some(conflict_index) = failures[index] {
            regions.push(AllocatedRegion {
                mod_id: request.mod_id.clone(),
                region: request.region.clone(),
                active: false,
                region_slot: None,
                cities: Vec::new(),
                great_work_uids: Vec::new(),
                numbered_by_name: false,
                shared_plot: request.shared_plot,
                conflict: Some(conflict_index),
            });
            continue;
        }
        let region_claimant = Claimant {
            mod_id: request.mod_id.clone(),
            region: request.region.clone(),
            city: None,
        };
        // A region with a persisted high city pin is a legacy (pre-region-view-box-uid) region:
        // keep its pins and allocate any new sibling city/Great Work uid in the high Simoder
        // namespace instead of producing a mixed low/high region.
        let legacy_high_pins = request.cities.iter().any(|city| {
            state
                .city_uids
                .get(&format!("{}/{}", request.region, city.city))
                .is_some_and(|&uid| !is_region_view_box_uid(uid))
        });
        let by_name = NameNumbers::of(
            request,
            state,
            &used_region_slots,
            &used_environments,
            &used_uids,
        );
        let shared_plot_low = request.shared_plot && !legacy_high_pins;
        let shared_plot_anchor_high = u32::try_from(request.cities.len())
            .ok()
            .and_then(|count| REGION_UNIT_SLOT_UID_BASE.checked_add(2)?.checked_add(count))
            .unwrap_or(REGION_VIEW_BOX_UID_LIMIT - 1);
        let mut region_box_slots: Vec<u32> = state
            .box_slots
            .iter()
            .filter(|(key, _)| key.starts_with(&format!("{}/", request.region)))
            .map(|(_, &slot)| slot)
            .collect();
        let mut cities: Vec<&CityAllocationRequest> = request.cities.iter().collect();
        cities.sort_by(|left, right| left.city.cmp(&right.city));
        // Roll back identifiers consumed by a failed region so it claims nothing.
        let region_slots_len = used_region_slots.len();
        let environments_len = used_environments.len();
        let uids_len = used_uids.len();
        let outcome =
            (|| -> Result<(u32, Vec<AllocatedCity>, Vec<u32>), Box<AllocationConflict>> {
                let region_slot = match state.region_slots.get(&request.region) {
                    Some(&slot) => slot,
                    None => {
                        let slot = match &by_name {
                            Some(numbers) => numbers.region_slot,
                            None => next_free(
                                AllocationSpace::RegionSlot,
                                FIRST_CUSTOM_REGION_SLOT,
                                &used_region_slots,
                            ),
                        };
                        if slot > MAX_CUSTOM_REGION_SLOT {
                            return Err(Box::new(region_slot_range_conflict(
                                &region_claimant,
                                slot,
                            )));
                        }
                        used_region_slots.push(slot);
                        slot
                    }
                };
                let mut allocated_cities = Vec::with_capacity(cities.len());
                for city in &cities {
                    let key = format!("{}/{}", request.region, city.city);
                    let name_uid = by_name.as_ref().map(|numbers| numbers.city_uids[&key]);
                    let environment = match state.environments.get(&key) {
                        Some(&value) => value,
                        None => {
                            let value = match name_uid {
                                Some(uid) => NAME_ENVIRONMENT_BASE + uid,
                                None => next_free(
                                    AllocationSpace::Environment,
                                    SIMODER_ENVIRONMENT_BASE,
                                    &used_environments,
                                ),
                            };
                            used_environments.push(value);
                            value
                        }
                    };
                    let city_uid = match state.city_uids.get(&key) {
                        Some(&value) => value,
                        None => {
                            let value = if let Some(uid) = name_uid {
                                uid
                            } else if shared_plot_low {
                                next_low_site_uid_in_range(
                                    &used_uids,
                                    REGION_VIEW_BOX_UID_BASE,
                                    shared_plot_anchor_high.saturating_add(1),
                                )
                                .ok_or_else(|| {
                                    Box::new(shared_plot_uid_conflict(
                                        &region_claimant,
                                        shared_plot_anchor_high,
                                        &format!(
                                            "shared-plot anchors need {} free region-view box uids in the retail anchor range 1026..={shared_plot_anchor_high}; free an anchor uid or disable the conflicting region",
                                            request.cities.len()
                                        ),
                                    ))
                                })?
                            } else if legacy_high_pins {
                                next_site_uid(&used_uids).ok_or_else(|| {
                                    Box::new(uid_range_conflict(
                                        &region_claimant,
                                        MAX_ALLOCATABLE_SITE_UID,
                                        true,
                                    ))
                                })?
                            } else {
                                next_low_site_uid(&used_uids, non_shared_low_base).ok_or_else(
                                    || Box::new(low_uid_exhausted_conflict(&region_claimant)),
                                )?
                            };
                            used_uids.push(value);
                            value
                        }
                    };
                    let box_slot = match state.box_slots.get(&key) {
                        Some(&slot) => slot,
                        None => {
                            let slot = name_uid.unwrap_or_else(|| {
                                next_free(
                                    AllocationSpace::BoxSlot,
                                    FIRST_CUSTOM_BOX_SLOT,
                                    &region_box_slots,
                                )
                            });
                            region_box_slots.push(slot);
                            slot
                        }
                    };
                    allocated_cities.push(AllocatedCity {
                        city: city.city.clone(),
                        width_meters: city.width_meters,
                        height_meters: city.height_meters,
                        environment,
                        city_uid,
                        box_slot,
                    });
                }
                // Reserve the region's Great Work site uids after its cities, in declaration order.
                //
                // A region whose city uids are region-view box uids (below
                // `REGION_VIEW_BOX_UID_LIMIT`) must keep its Great Work slot uids in the same low
                // range: the native region view resolves the city-state unit's `0x29BFE583` site
                // bin through `kResourceRegionalBoxUniqueID` and clamps larger values to the
                // `1000000` placeholder. Default allocation therefore starts in the low box range
                // (`REGION_VIEW_BOX_UID_BASE`), keeping every city/GW bin and box uid below the
                // clamp (live Poznań region 89 with high uids showed no city/GW region-view
                // markers). Shared-plot tables hard-wire the Great Work slot to the retail
                // region-unit slot uid (`1024 + N + 3`, Confluence `1032`) and generate
                // regular/tail slot uids from `1024 + N + 4` upward, so a shared-plot region
                // requires exactly that slot uid and refuses any anchor or slot uid that would
                // duplicate a table uid; it never substitutes the next low uid. Other low-uid
                // regions take the next free box uids after their city uids, starting at
                // `SHARED_PLOT_LOW_UID_BLOCK_END` when the batch contains a shared-plot table so
                // generated shared-plot uids stay disjoint. Legacy regions with high pins keep
                // their pins and allocate remaining uids in the high Simoder namespace.
                let low_box_uids = !allocated_cities.is_empty()
                    && allocated_cities
                        .iter()
                        .all(|city| is_region_view_box_uid(city.city_uid));
                if request.shared_plot {
                    let city_count = allocated_cities.len();
                    if request.great_work_count != 1 || city_count == 0 {
                        let uid = shared_plot_great_work_slot_uid(city_count, 0)
                            .unwrap_or(REGION_VIEW_BOX_UID_LIMIT);
                        return Err(Box::new(shared_plot_uid_conflict(
                            &region_claimant,
                            uid,
                            &format!(
                                "shared-plot synthesis requires at least one city and exactly one Great Work (got {city_count} city/cities and {} Great Work(s)); declare at least one city and exactly one [[map.greatWorks]]",
                                request.great_work_count
                            ),
                        )));
                    }
                    if let Some(uid) =
                        allocated_cities
                            .iter()
                            .map(|city| city.city_uid)
                            .find(|&uid| {
                                is_region_view_box_uid(uid)
                                    && !is_shared_plot_anchor_low_uid(city_count, uid)
                            })
                    {
                        let anchor_high = REGION_UNIT_SLOT_UID_BASE + 2 + city_count as u32;
                        let great_work_uid = REGION_UNIT_SLOT_UID_BASE + 3 + city_count as u32;
                        let regular_first = REGION_UNIT_SLOT_UID_BASE + 4 + city_count as u32;
                        return Err(Box::new(shared_plot_uid_conflict(
                            &region_claimant,
                            uid,
                            &format!(
                                "shared-plot anchor city uids must stay in the retail anchor range 1026..={anchor_high} (below the Great Work slot uid {great_work_uid}) when they are region-view box uids; uids 1024/1025 (controller/telemetry) and every generated regular/tail slot uid from {regular_first} upward are reserved by the region-unit table"
                            ),
                        )));
                    }
                }
                let low_start = allocated_cities
                    .iter()
                    .map(|city| city.city_uid)
                    .max()
                    .and_then(|uid| uid.checked_add(1));
                let mut great_work_uids = Vec::with_capacity(request.great_work_count);
                for index in 0..request.great_work_count {
                    let key = name_numbers::great_work_key(&request.region, index);
                    let pinned = state.city_uids.get(&key).copied();
                    if let Some(uid) = pinned.filter(|_| !request.shared_plot) {
                        great_work_uids.push(uid);
                        continue;
                    }
                    if let Some(numbers) = &by_name {
                        let uid = numbers.great_work_uids[index];
                        used_uids.push(uid);
                        great_work_uids.push(uid);
                        continue;
                    }
                    let uid = if low_box_uids {
                        if request.shared_plot {
                            let city_count = allocated_cities.len();
                            let uid = shared_plot_great_work_slot_uid(city_count, index).ok_or_else(
                                || {
                                    Box::new(shared_plot_uid_conflict(
                                        &region_claimant,
                                        shared_plot_great_work_slot_uid(city_count, 0)
                                            .unwrap_or(REGION_VIEW_BOX_UID_LIMIT),
                                        "the shared-plot Great Work must use the retail region-unit slot uid 1024+N+3 inside the region-view box range",
                                    ))
                                },
                            )?;
                            if used_uids.contains(&uid) {
                                return Err(Box::new(shared_plot_uid_conflict(
                                    &region_claimant,
                                    uid,
                                    &format!(
                                        "shared-plot Great Work must use the retail region-unit slot uid 1024+N+3 ({uid}); free that uid (remove the stale or conflicting city/Great Work allocation) or disable the conflicting region"
                                    ),
                                )));
                            }
                            uid
                        } else {
                            let mut start = low_start
                                .and_then(|start| start.checked_add(u32::try_from(index).ok()?));
                            if shared_plot_present {
                                start = start.map(|start| start.max(SHARED_PLOT_LOW_UID_BLOCK_END));
                            }
                            start
                                .and_then(|start| next_low_site_uid(&used_uids, start))
                                .ok_or_else(|| {
                                    Box::new(low_uid_exhausted_conflict(&region_claimant))
                                })?
                        }
                    } else {
                        next_site_uid(&used_uids).ok_or_else(|| {
                            Box::new(uid_range_conflict(
                                &region_claimant,
                                MAX_ALLOCATABLE_SITE_UID,
                                true,
                            ))
                        })?
                    };
                    used_uids.push(uid);
                    great_work_uids.push(uid);
                }
                Ok((region_slot, allocated_cities, great_work_uids))
            })();
        match outcome {
            Ok((region_slot, allocated_cities, great_work_uids)) => {
                regions.push(AllocatedRegion {
                    mod_id: request.mod_id.clone(),
                    region: request.region.clone(),
                    active: true,
                    region_slot: Some(region_slot),
                    cities: allocated_cities,
                    great_work_uids,
                    numbered_by_name: by_name.is_some(),
                    shared_plot: request.shared_plot,
                    conflict: None,
                });
            }
            Err(conflict) => {
                used_region_slots.truncate(region_slots_len);
                used_environments.truncate(environments_len);
                used_uids.truncate(uids_len);
                let conflict_index = conflicts.len();
                conflicts.push(*conflict);
                regions.push(AllocatedRegion {
                    mod_id: request.mod_id.clone(),
                    region: request.region.clone(),
                    active: false,
                    region_slot: None,
                    cities: Vec::new(),
                    great_work_uids: Vec::new(),
                    numbered_by_name: false,
                    shared_plot: request.shared_plot,
                    conflict: Some(conflict_index),
                });
            }
        }
    }

    RegionFrameworkReport { regions, conflicts }
}

/// Region-level conflict checks: name, retail name, persisted slot reserved/duplicate.
fn region_claim_conflict(
    request: &RegionAllocationRequest,
    claimant: &Claimant,
    state: &AllocationState,
    seen_region_names: &BTreeMap<String, Claimant>,
    seen_state_region_slots: &BTreeMap<u32, Claimant>,
) -> Option<AllocationConflict> {
    if let Some(winner) = seen_region_names.get(&request.region) {
        return Some(AllocationConflict {
            kind: ConflictKind::RegionName {
                region: request.region.clone(),
                winner_mod: winner.mod_id.clone(),
                loser_mod: request.mod_id.clone(),
            },
            winner: Some(winner.clone()),
            loser: claimant.clone(),
            resolution: format!(
                "disable '{}' or rename '{}' (region name '{}' is already claimed by '{}')",
                winner.describe(),
                claimant.describe(),
                request.region,
                winner.describe()
            ),
        });
    }
    if let Some(retail) = retail_name_collision(&request.region) {
        return Some(AllocationConflict {
            kind: ConflictKind::RetailName {
                name: request.region.clone(),
                retail,
                city: None,
            },
            winner: None,
            loser: claimant.clone(),
            resolution: format!(
                "rename region '{}' to a non-retail name; retail region names are never shadowed",
                request.region
            ),
        });
    }
    let slot = state.region_slots.get(&request.region).copied()?;
    if is_reserved_id(AllocationSpace::RegionSlot, slot) {
        return Some(AllocationConflict {
            kind: ConflictKind::RetailSlot {
                space: AllocationSpace::RegionSlot,
                value: slot,
                holder: claimant.describe(),
            },
            winner: None,
            loser: claimant.clone(),
            resolution: format!(
                "remove the reserved region slot {slot} for '{}' from region_slots.toon; retail \
                 positions 0..={} are never allocated",
                request.region,
                RETAIL_REGION_SLOT_COUNT - 1
            ),
        });
    }
    if let Some(winner) = seen_state_region_slots.get(&slot) {
        return Some(AllocationConflict {
            kind: ConflictKind::RegionSlot {
                slot,
                first: winner.describe(),
                second: claimant.describe(),
            },
            winner: Some(winner.clone()),
            loser: claimant.clone(),
            resolution: format!(
                "disable '{}' or rename '{}' (region slot {slot} is already held by '{}')",
                winner.describe(),
                claimant.describe(),
                winner.describe()
            ),
        });
    }
    if slot > MAX_CUSTOM_REGION_SLOT {
        return Some(region_slot_range_conflict(claimant, slot));
    }
    None
}

/// City-level conflict checks: retail city name, persisted reserved/duplicate env/uid/box ids.
#[allow(clippy::too_many_arguments)]
fn city_claims_conflict(
    request: &RegionAllocationRequest,
    cities: &[&CityAllocationRequest],
    environments: &BTreeMap<String, u32>,
    city_uids: &BTreeMap<String, u32>,
    box_slots: &BTreeMap<String, u32>,
    seen_environments: &BTreeMap<u32, Claimant>,
    seen_uids: &BTreeMap<u32, Claimant>,
    seen_box_slots: &BTreeMap<(String, u32), Claimant>,
) -> Option<AllocationConflict> {
    // Claims inside this region are tracked locally too, so two cities of the same region cannot
    // share a persisted environment, uid or box slot.
    let mut local_environments: BTreeMap<u32, Claimant> = BTreeMap::new();
    let mut local_uids: BTreeMap<u32, Claimant> = BTreeMap::new();
    let mut local_box_slots: BTreeMap<u32, Claimant> = BTreeMap::new();
    for city in cities {
        let claimant = Claimant {
            mod_id: request.mod_id.clone(),
            region: request.region.clone(),
            city: Some(city.city.clone()),
        };
        let key = format!("{}/{}", request.region, city.city);
        if let Some(retail) = retail_name_collision(&city.city) {
            return Some(AllocationConflict {
                kind: ConflictKind::RetailName {
                    name: city.city.clone(),
                    retail,
                    city: Some(city.city.clone()),
                },
                winner: None,
                loser: claimant.clone(),
                resolution: format!(
                    "rename city '{}' to a non-retail name; retail region names are never shadowed",
                    city.city
                ),
            });
        }
        if let Some(value) = environments.get(&key).copied() {
            if let Some(conflict) =
                reserved_conflict(AllocationSpace::Environment, value, &key, &claimant)
            {
                return Some(conflict);
            }
            if let Some(winner) = seen_environments
                .get(&value)
                .or_else(|| local_environments.get(&value))
            {
                return Some(AllocationConflict {
                    kind: ConflictKind::Environment {
                        environment: value,
                        first: winner.describe(),
                        second: claimant.describe(),
                    },
                    winner: Some(winner.clone()),
                    loser: claimant.clone(),
                    resolution: format!(
                        "disable '{}' or rename '{}' (environment {value} is already held by '{}')",
                        winner.describe(),
                        claimant.describe(),
                        winner.describe()
                    ),
                });
            }
            local_environments.insert(value, claimant.clone());
        }
        if let Some(value) = city_uids.get(&key).copied() {
            if let Some(conflict) =
                reserved_conflict(AllocationSpace::CityUid, value, &key, &claimant)
            {
                return Some(conflict);
            }
            if value > MAX_SITE_UID || is_internal_unit_uid(value) {
                return Some(uid_range_conflict(&claimant, value, false));
            }
            if let Some(winner) = seen_uids.get(&value).or_else(|| local_uids.get(&value)) {
                return Some(AllocationConflict {
                    kind: ConflictKind::CityUid {
                        uid: value,
                        first: winner.describe(),
                        second: claimant.describe(),
                    },
                    winner: Some(winner.clone()),
                    loser: claimant.clone(),
                    resolution: format!(
                        "disable '{}' or rename '{}' (city uid {value} is already held by '{}')",
                        winner.describe(),
                        claimant.describe(),
                        winner.describe()
                    ),
                });
            }
            local_uids.insert(value, claimant.clone());
        }
        if let Some(&slot) = box_slots.get(&key) {
            if is_reserved_id(AllocationSpace::BoxSlot, slot) {
                return Some(AllocationConflict {
                    kind: ConflictKind::RetailSlot {
                        space: AllocationSpace::BoxSlot,
                        value: slot,
                        holder: claimant.describe(),
                    },
                    winner: None,
                    loser: claimant.clone(),
                    resolution: format!(
                        "remove the reserved box slot {slot} for '{key}' from persisted \
                         allocations; retail box slots {}..={} are never allocated",
                        RETAIL_BOX_SLOT_FIRST, RETAIL_BOX_SLOT_LAST
                    ),
                });
            }
            if let Some(winner) = seen_box_slots
                .get(&(request.region.clone(), slot))
                .or_else(|| local_box_slots.get(&slot))
            {
                return Some(AllocationConflict {
                    kind: ConflictKind::BoxSlot {
                        slot,
                        first: winner.describe(),
                        second: claimant.describe(),
                    },
                    winner: Some(winner.clone()),
                    loser: claimant.clone(),
                    resolution: format!(
                        "disable '{}' or rename '{}' (box slot {slot} is already held by '{}')",
                        winner.describe(),
                        claimant.describe(),
                        winner.describe()
                    ),
                });
            }
            local_box_slots.insert(slot, claimant.clone());
        }
    }
    None
}

/// Build the retail-slot conflict for a persisted city id that lies in a retail range.
fn reserved_conflict(
    space: AllocationSpace,
    value: u32,
    key: &str,
    claimant: &Claimant,
) -> Option<AllocationConflict> {
    if !is_reserved_id(space, value) {
        return None;
    }
    Some(AllocationConflict {
        kind: ConflictKind::RetailSlot {
            space,
            value,
            holder: claimant.describe(),
        },
        winner: None,
        loser: claimant.clone(),
        resolution: format!(
            "remove the reserved {space} {value} for '{key}' from persisted allocations; retail \
             positions are never allocated"
        ),
    })
}

/// Lowest value from `base` upward that is not reserved in `space` and not in `used`.
fn next_free(space: AllocationSpace, base: u32, used: &[u32]) -> u32 {
    let mut candidate = base;
    loop {
        if !is_reserved_id(space, candidate) && !used.contains(&candidate) {
            return candidate;
        }
        candidate = candidate.wrapping_add(1);
    }
}

/// Lowest free city/Great Work site uid in the `CityUid` space from [`SIMODER_CITY_UID_BASE`]
/// upward within `1..=MAX_ALLOCATABLE_SITE_UID`, skipping every value in `used` (a non-reserved id;
/// base is non-zero). Returns `None` when no allocatable uid remains; the reserved internal-unit
/// namespace above [`MAX_ALLOCATABLE_SITE_UID`] is never allocated as a site uid.
fn next_site_uid(used: &[u32]) -> Option<u32> {
    let mut candidate = SIMODER_CITY_UID_BASE;
    loop {
        if candidate != 0 && !used.contains(&candidate) {
            return Some(candidate);
        }
        candidate = candidate.checked_add(1)?;
        if candidate > MAX_ALLOCATABLE_SITE_UID {
            return None;
        }
    }
}

/// Lowest free native region-view box uid at or above `start` (`1..REGION_VIEW_BOX_UID_LIMIT`),
/// skipping every value in `used`. Returns `None` when no box uid remains.
fn next_low_site_uid(used: &[u32], start: u32) -> Option<u32> {
    next_low_site_uid_in_range(used, start, REGION_VIEW_BOX_UID_LIMIT)
}

/// Lowest free native region-view box uid in `start..end_exclusive`, skipping every value in
/// `used` and clamping the exclusive end to [`REGION_VIEW_BOX_UID_LIMIT`]. Returns `None` when
/// no uid remains in the range.
fn next_low_site_uid_in_range(used: &[u32], start: u32, end_exclusive: u32) -> Option<u32> {
    let upper = end_exclusive.min(REGION_VIEW_BOX_UID_LIMIT);
    let mut candidate = start.max(1);
    while candidate < upper {
        if !used.contains(&candidate) {
            return Some(candidate);
        }
        candidate = candidate.checked_add(1)?;
    }
    None
}

/// Build the refusal conflict for a site uid outside the representable EGB site range
/// (`1..=MAX_SITE_UID`). `exhausted` reports that no free representable uid remains; otherwise
/// `value` is the pinned city uid outside the range.
fn uid_range_conflict(claimant: &Claimant, value: u32, exhausted: bool) -> AllocationConflict {
    let holder = claimant.describe();
    let resolution = if exhausted {
        format!(
            "free an allocatable site uid for '{holder}': city and Great Work site uids must stay within 1..={MAX_ALLOCATABLE_SITE_UID}; 0x{INTERNAL_UNIT_UID_BASE:08X}..={MAX_SITE_UID:08X} is reserved for internal EGB unit uids; remove or lower pinned city uids above the range"
        )
    } else {
        format!(
            "remove or lower the pinned city uid {value} for '{holder}'; city and Great Work site uids must stay within 1..={MAX_ALLOCATABLE_SITE_UID} (0x{INTERNAL_UNIT_UID_BASE:08X}..={MAX_SITE_UID:08X} is reserved for internal EGB unit uids)"
        )
    };
    AllocationConflict {
        kind: ConflictKind::UidRange {
            space: AllocationSpace::CityUid,
            value,
            holder,
        },
        winner: None,
        loser: claimant.clone(),
        resolution,
    }
}

/// Refusal for a shared-plot site-uid set that cannot be allocated: the Great Work must use the
/// retail region-unit slot uid `1024 + N + 3`, low anchor uids must stay in
/// `1026..=1024 + N + 2`, and the region declares exactly one Great Work.
fn shared_plot_uid_conflict(claimant: &Claimant, uid: u32, resolution: &str) -> AllocationConflict {
    AllocationConflict {
        kind: ConflictKind::SharedPlotUid {
            uid,
            holder: claimant.describe(),
        },
        winner: None,
        loser: claimant.clone(),
        resolution: resolution.to_owned(),
    }
}

/// Refusal for a low-uid region when no free native region-view box uid remains at or above its
/// required Great Work start. Keeps [`ConflictKind::UidRange`] but reports the low box-uid limit
/// instead of the high site-uid limit.
fn low_uid_exhausted_conflict(claimant: &Claimant) -> AllocationConflict {
    let holder = claimant.describe();
    AllocationConflict {
        kind: ConflictKind::UidRange {
            space: AllocationSpace::CityUid,
            value: REGION_VIEW_BOX_UID_LIMIT,
            holder: holder.clone(),
        },
        winner: None,
        loser: claimant.clone(),
        resolution: format!(
            "free a native region-view box uid below {REGION_VIEW_BOX_UID_LIMIT} for '{holder}': a low-uid region keeps its Great Work site uid in the region-view box range; unpin or disable a conflicting low-uid region"
        ),
    }
}

/// Build the refusal conflict for a region-list slot above [`MAX_CUSTOM_REGION_SLOT`].
fn region_slot_range_conflict(claimant: &Claimant, slot: u32) -> AllocationConflict {
    let holder = claimant.describe();
    AllocationConflict {
        kind: ConflictKind::RegionSlotRange { slot },
        winner: None,
        loser: claimant.clone(),
        resolution: format!(
            "move region '{holder}' to a region slot within {FIRST_CUSTOM_REGION_SLOT}..={MAX_CUSTOM_REGION_SLOT}; region slots above {MAX_CUSTOM_REGION_SLOT} do not have a reserved internal EGB unit-uid block"
        ),
    }
}
