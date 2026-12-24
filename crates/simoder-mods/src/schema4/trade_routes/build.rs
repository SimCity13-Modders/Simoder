#![forbid(unsafe_code)]

//! `08068AEE` trade-table builder: site-uid resolution, row-uid allocation and deterministic row
//! emission (auto from connectivity or explicit authoring, normalized to the canonical order).

use std::collections::{BTreeMap, BTreeSet};

use super::super::*;
use super::rows::validate_trade_rows;
use super::*;

/// Resolved site tables for one synthesis binding: city name → allocated uid and Great Work
/// id → allocated slot uid.
struct SiteUids<'a> {
    city_uids: BTreeMap<&'a str, u32>,
    city_order: Vec<&'a str>,
    great_work_ids: Vec<&'a str>,
    great_work_uids: Vec<u32>,
}

impl<'a> SiteUids<'a> {
    /// Resolve symbolic sites to allocated uids and validate the site uid sets.
    ///
    /// `cities` is `(city name, allocated uid)` in region city order; `great_works` the validated
    /// slots in declaration order; `great_work_uids` the allocation-owned slot uids in the same
    /// order (one per slot). City uids must be unique; slot uids must be unique, representable in
    /// the EGB site bin (`1..=MAX_SITE_UID`) and distinct from every city uid of the region.
    fn resolve(
        cities: &'a [(String, u32)],
        great_works: &'a [RegionMapGreatWork],
        great_work_uids: &[u32],
    ) -> Result<Self, TradeRoutesError> {
        if great_work_uids.len() != great_works.len() {
            return Err(TradeRoutesError::Invalid(format!(
                "{} Great Work slot(s) but {} allocated site uid(s)",
                great_works.len(),
                great_work_uids.len()
            )));
        }
        let mut city_uids = BTreeMap::new();
        let mut city_order = Vec::with_capacity(cities.len());
        for (name, uid) in cities {
            if city_uids.insert(name.as_str(), *uid).is_some() {
                return Err(TradeRoutesError::Invalid(format!(
                    "city '{name}' is bound more than once"
                )));
            }
            city_order.push(name.as_str());
        }
        let city_uid_set: BTreeSet<u32> = city_uids.values().copied().collect();
        let mut seen_gw_uids = BTreeSet::new();
        for (index, &uid) in great_work_uids.iter().enumerate() {
            let work = &great_works[index];
            if !is_representable_site_uid(uid) {
                return Err(TradeRoutesError::Invalid(format!(
                    "Great Work '{}' site uid {uid} is outside the EGB site-uid range 1..={MAX_SITE_UID}",
                    work.id
                )));
            }
            if city_uid_set.contains(&uid) {
                return Err(TradeRoutesError::Invalid(format!(
                    "Great Work '{}' site uid {uid} collides with an allocated city uid; allocation must reserve slot uids after the region's city uids",
                    work.id
                )));
            }
            if !seen_gw_uids.insert(uid) {
                return Err(TradeRoutesError::Invalid(format!(
                    "Great Work '{}' site uid {uid} is not unique",
                    work.id
                )));
            }
        }
        Ok(Self {
            city_uids,
            city_order,
            great_work_ids: great_works.iter().map(|slot| slot.id.as_str()).collect(),
            great_work_uids: great_work_uids.to_vec(),
        })
    }

    fn city_uid(&self, city: &str) -> Result<u32, TradeRoutesError> {
        self.city_uids.get(city).copied().ok_or_else(|| {
            TradeRoutesError::Invalid(format!("unknown city site '{city}' in trade rows"))
        })
    }
}

/// Sequential allocator for trade row uids (first-row `lookupUID == outUID`), skipping site uids.
struct RowUidAllocator {
    next: Option<u32>,
    sites: BTreeSet<u32>,
}

impl RowUidAllocator {
    fn new(first_uid: u32, sites: BTreeSet<u32>) -> Self {
        Self {
            next: Some(first_uid),
            sites,
        }
    }

    fn allocate(&mut self) -> Result<u32, TradeRoutesError> {
        let mut candidate = self
            .next
            .ok_or_else(|| TradeRoutesError::Invalid("row uid space exhausted".to_string()))?;
        while self.sites.contains(&candidate) {
            candidate = candidate
                .checked_add(1)
                .ok_or_else(|| TradeRoutesError::Invalid("row uid space exhausted".to_string()))?;
        }
        self.next = candidate.checked_add(1);
        Ok(candidate)
    }
}

/// Build the final `08068AEE` rows for one region and binding.
///
/// `cities` is `(city name, allocated uid)` in region city order; `great_works` are the
/// validated slots in declaration order; `great_work_uids` are the allocation-owned slot uids in
/// the same order (`SynthesisBinding::great_work_uids`; default binding:
/// `great_work_site_uids(first_city_uid, city_count, slot_count)`); `connectivity` is the derived
/// road connectivity when a road network is authored. Row uids start at the first free uid after
/// the region's site uids (`max(site uids) + 1`, skipping every site uid).
///
/// Explicit authoring is normalized to the same canonical row order as auto derivation: self and
/// region-link sites in city order; `B` groups in ascending trade-id order with pairs normalized
/// to city order and sorted by city rank; `D` links in Great Work order with cities in city order
/// (multiple links for one slot merge); `E` groups with cities in city order, groups sorted
/// lexicographically by city-rank sequence.
///
/// # Errors
///
/// Returns [`TradeRoutesError::Invalid`] for an unknown site, a Great Works link without a road
/// network or to a city not road-connected to the slot, an unknown/duplicate/non-representable
/// site uid, a row uid space exhaustion, or a row that fails [`validate_trade_rows`].
pub fn build_trade_table(
    spec: &RegionTradeRoutes,
    cities: &[(String, u32)],
    great_works: &[RegionMapGreatWork],
    great_work_uids: &[u32],
    connectivity: Option<&RegionConnectivity>,
) -> Result<TradeTable, TradeRoutesError> {
    if spec.is_empty() {
        return Ok(TradeTable::default());
    }
    let sites = SiteUids::resolve(cities, great_works, great_work_uids)?;
    let mut site_set: BTreeSet<u32> = sites.city_uids.values().copied().collect();
    site_set.extend(sites.great_work_uids.iter().copied());
    let first_row_uid = match site_set.iter().next_back() {
        Some(max) => max
            .checked_add(1)
            .ok_or_else(|| TradeRoutesError::Invalid("row uid space exhausted".to_string()))?,
        None => REGION_VIEW_BOX_UID_BASE,
    };
    let mut allocator = RowUidAllocator::new(first_row_uid, site_set);

    // Resolve the spec into emission lists (auto derived from connectivity, explicit from spec).
    let self_sites: Vec<&str>;
    let region_sites: Vec<&str>;
    let mut pair_groups: Vec<(u32, Vec<(&str, &str)>)> = Vec::new();
    let mut great_work_links: Vec<(usize, Vec<&str>)> = Vec::new();
    let mut region_groups: Vec<Vec<&str>> = Vec::new();
    match spec.mode {
        TradeMode::None => return Ok(TradeTable::default()),
        TradeMode::Auto => {
            self_sites = sites.city_order.clone();
            region_sites = sites.city_order.clone();
            let mut rounds: BTreeMap<u32, Vec<(&str, &str)>> = BTreeMap::new();
            for (first_index, first) in sites.city_order.iter().enumerate() {
                for (second_offset, second) in
                    sites.city_order[first_index + 1..].iter().enumerate()
                {
                    let second_index = first_index + 1 + second_offset;
                    let connected = match spec.pair_scope {
                        PairScope::All => true,
                        PairScope::Connected => connectivity.is_some_and(|connectivity| {
                            connectivity.city_reaches_city(first, second)
                        }),
                    };
                    if !connected {
                        continue;
                    }
                    let round = trade_pair_round(first_index, second_index);
                    let trade_id = trade_pair_id(round)
                        .ok_or_else(|| TradeRoutesError::Invalid("bad pair round".to_string()))?;
                    rounds.entry(trade_id).or_default().push((*first, *second));
                }
            }
            pair_groups = rounds.into_iter().collect();
            if let Some(connectivity) = connectivity {
                for great_work_index in 0..great_works.len() {
                    let connected_names =
                        connectivity.connected_cities_of_great_work(great_work_index);
                    let connected: Vec<&str> = sites
                        .city_order
                        .iter()
                        .copied()
                        .filter(|city| connected_names.iter().any(|name| name == city))
                        .collect();
                    if !connected.is_empty() {
                        great_work_links.push((great_work_index, connected));
                    }
                }
            }
            match spec.region_group {
                RegionGroupScope::GreatWorkConnected => {
                    if let Some(connectivity) = connectivity {
                        let group: Vec<&str> = sites
                            .city_order
                            .iter()
                            .copied()
                            .filter(|city| {
                                !connectivity.great_works_reachable_from(city).is_empty()
                            })
                            .collect();
                        if !group.is_empty() {
                            region_groups.push(group);
                        }
                    }
                }
                RegionGroupScope::All => region_groups.push(sites.city_order.clone()),
                RegionGroupScope::None => {}
            }
        }
        TradeMode::Explicit => {
            // Normalize explicit authoring to the documented canonical order (independent of the
            // order the author lists sites/groups/links): ranks are positions in `city_order`.
            let city_rank: BTreeMap<&str, usize> = sites
                .city_order
                .iter()
                .enumerate()
                .map(|(index, city)| (*city, index))
                .collect();
            let resolve_city = |field: &str, city: &str| -> Result<&str, TradeRoutesError> {
                let Some(&rank) = city_rank.get(city) else {
                    return Err(TradeRoutesError::Invalid(format!(
                        "unknown city site '{city}' in {field}"
                    )));
                };
                Ok(sites.city_order[rank])
            };
            let mut self_flags = vec![false; sites.city_order.len()];
            for city in &spec.self_sites {
                let resolved = resolve_city("selfSites", city)?;
                self_flags[city_rank[resolved]] = true;
            }
            self_sites = sites
                .city_order
                .iter()
                .copied()
                .enumerate()
                .filter(|(index, _)| self_flags[*index])
                .map(|(_, city)| city)
                .collect();
            let mut region_flags = vec![false; sites.city_order.len()];
            for city in &spec.region_sites {
                let resolved = resolve_city("regionSites", city)?;
                region_flags[city_rank[resolved]] = true;
            }
            region_sites = sites
                .city_order
                .iter()
                .copied()
                .enumerate()
                .filter(|(index, _)| region_flags[*index])
                .map(|(_, city)| city)
                .collect();
            // Pair groups: canonical B order; each pair normalized to city order and pairs
            // sorted by city rank (duplicate pairs within one group merge).
            let mut normalized_pairs: BTreeMap<u32, Vec<(usize, usize)>> = BTreeMap::new();
            for group in &spec.pair_groups {
                let pairs = normalized_pairs.entry(group.trade_id).or_default();
                for (first, second) in &group.pairs {
                    let first = resolve_city("pairGroups", first)?;
                    let second = resolve_city("pairGroups", second)?;
                    let first_rank = city_rank[first];
                    let second_rank = city_rank[second];
                    if first_rank == second_rank {
                        return Err(TradeRoutesError::Invalid(format!(
                            "pair ({first}, {second}) connects a city to itself"
                        )));
                    }
                    pairs.push((first_rank.min(second_rank), first_rank.max(second_rank)));
                }
            }
            for (trade_id, mut pairs) in normalized_pairs {
                pairs.sort_unstable();
                pairs.dedup();
                let resolved: Vec<(&str, &str)> = pairs
                    .into_iter()
                    .map(|(first, second)| (sites.city_order[first], sites.city_order[second]))
                    .collect();
                pair_groups.push((trade_id, resolved));
            }
            // Great Works links: slot declaration order, cities in city order; multiple links
            // for one slot merge.
            let mut links_by_work: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
            for link in &spec.great_work_links {
                let work_index = sites
                    .great_work_ids
                    .iter()
                    .position(|id| *id == link.work.as_str())
                    .ok_or_else(|| {
                        TradeRoutesError::Invalid(format!(
                            "unknown Great Work '{}' in greatWorkLinks",
                            link.work
                        ))
                    })?;
                let link_ranks = links_by_work.entry(work_index).or_default();
                for city in &link.cities {
                    let resolved = resolve_city("greatWorkLinks", city)?;
                    let Some(connectivity) = connectivity else {
                        return Err(TradeRoutesError::Invalid(format!(
                            "Great Works link '{}' -> '{city}' needs an authored road network to prove connectivity",
                            link.work
                        )));
                    };
                    if !connectivity.city_reaches_great_work(resolved, work_index) {
                        return Err(TradeRoutesError::Invalid(format!(
                            "city '{resolved}' is not road-connected to Great Work '{}'; Great Works trade rows are only allowed for road-connected cities",
                            link.work
                        )));
                    }
                    link_ranks.insert(city_rank[resolved]);
                }
            }
            for (work_index, ranks) in links_by_work {
                let cities: Vec<&str> = ranks
                    .into_iter()
                    .map(|rank| sites.city_order[rank])
                    .collect();
                great_work_links.push((work_index, cities));
            }
            // Region groups: cities in city order; groups sorted lexicographically by rank list.
            let mut normalized_groups: Vec<Vec<usize>> =
                Vec::with_capacity(spec.region_groups.len());
            for group in &spec.region_groups {
                let mut ranks = Vec::with_capacity(group.len());
                for city in group {
                    let resolved = resolve_city("regionGroups", city)?;
                    ranks.push(city_rank[resolved]);
                }
                ranks.sort_unstable();
                ranks.dedup();
                normalized_groups.push(ranks);
            }
            normalized_groups.sort();
            for ranks in normalized_groups {
                region_groups.push(
                    ranks
                        .into_iter()
                        .map(|rank| sites.city_order[rank])
                        .collect(),
                );
            }
        }
    }

    let self_set: BTreeSet<&str> = self_sites.iter().copied().collect();
    let region_set: BTreeSet<&str> = region_sites.iter().copied().collect();
    let mut first: Vec<[u32; 4]> = Vec::new();
    let mut second: Vec<[u32; 5]> = Vec::new();

    // First rows: self (city order).
    for city in &sites.city_order {
        if self_set.contains(city) {
            let uid = sites.city_uid(city)?;
            first.push([uid, uid, TRADE_SELF_ID, uid]);
        }
    }
    // First rows: Great Works (slot order, cities in city order).
    for (great_work_index, cities) in &great_work_links {
        let great_work_uid = sites.great_work_uids[*great_work_index];
        for city in cities {
            let uid = sites.city_uid(city)?;
            first.push([great_work_uid, great_work_uid, TRADE_GREAT_WORK_ID, uid]);
        }
    }
    // First rows: region links (city order).
    let mut region_link_row: BTreeMap<&str, u32> = BTreeMap::new();
    for city in &sites.city_order {
        if region_set.contains(city) {
            let uid = sites.city_uid(city)?;
            let row = allocator.allocate()?;
            region_link_row.insert(city, row);
            first.push([row, row, TRADE_REGION_LINK_ID, uid]);
        }
    }
    // First rows: pairwise (group order, pair order, first city then second city).
    let mut pair_rows: BTreeMap<&str, Vec<(u32, u32)>> = BTreeMap::new();
    for (trade_id, pairs) in &pair_groups {
        for (first_city, second_city) in pairs {
            let first_uid = sites.city_uid(first_city)?;
            let second_uid = sites.city_uid(second_city)?;
            let first_row = allocator.allocate()?;
            let second_row = allocator.allocate()?;
            first.push([first_row, first_row, *trade_id, first_uid]);
            first.push([second_row, second_row, *trade_id, second_uid]);
            pair_rows
                .entry(first_city)
                .or_default()
                .push((*trade_id, second_row));
            pair_rows
                .entry(second_city)
                .or_default()
                .push((*trade_id, first_row));
        }
    }
    // First rows: region groups (group order, city order).
    let mut region_group_rows: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    for group in &region_groups {
        for city in group {
            let uid = sites.city_uid(city)?;
            let row = allocator.allocate()?;
            region_group_rows.entry(city).or_default().push(row);
            first.push([row, row, TRADE_REGION_GROUP_ID, uid]);
        }
    }

    // Second rows: city order; trade id ascending (2, AAAA, B1..B8, CCCC, DDDD, EEEE).
    for city in &sites.city_order {
        let uid = sites.city_uid(city)?;
        if self_set.contains(city) {
            second.push([uid, TRADE_SELF_IN_ID, uid, TRADE_SELF_ID, uid]);
        }
        if let Some(row) = region_link_row.get(city) {
            second.push([uid, TRADE_REGION_LINK_ID, *row, TRADE_REGION_LINK_ID, uid]);
        }
        if let Some(entries) = pair_rows.get(city) {
            for (trade_id, partner_row) in entries {
                second.push([uid, *trade_id, *partner_row, *trade_id, uid]);
            }
        }
        if self_set.contains(city) {
            second.push([uid, TRADE_SELF_ID, uid, TRADE_SELF_ID, uid]);
        }
        for (great_work_index, cities) in &great_work_links {
            if cities.contains(city) {
                let great_work_uid = sites.great_work_uids[*great_work_index];
                second.push([
                    uid,
                    TRADE_GREAT_WORK_ID,
                    great_work_uid,
                    TRADE_GREAT_WORK_ID,
                    uid,
                ]);
            }
        }
        if let Some(rows) = region_group_rows.get(city) {
            for row in rows {
                second.push([uid, TRADE_REGION_GROUP_ID, *row, TRADE_REGION_GROUP_ID, uid]);
            }
        }
    }

    let table = TradeTable { first, second };
    // Validate the built rows against the resolved sites and road connectivity.
    let city_uids: BTreeSet<u32> = sites.city_uids.values().copied().collect();
    let mut great_work_cities: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for (great_work_index, great_work_uid) in sites.great_work_uids.iter().enumerate() {
        let mut connected = BTreeSet::new();
        if let Some(connectivity) = connectivity {
            for city in connectivity.connected_cities_of_great_work(great_work_index) {
                connected.insert(sites.city_uid(&city)?);
            }
        }
        great_work_cities.insert(*great_work_uid, connected);
    }
    validate_trade_rows(&table, &city_uids, &great_work_cities)?;
    Ok(table)
}
