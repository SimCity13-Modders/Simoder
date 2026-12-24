#![forbid(unsafe_code)]

//! `[trade]` authoring DTOs and fail-closed validation into an allocation-independent
//! [`RegionTradeRoutes`] spec (`routes.toml`).

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::super::*;
use super::*;

/// Strict `[trade]` authoring table (`routes.toml`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in crate::schema4) struct RawTrade {
    #[serde(default)]
    pub(super) mode: Option<String>,
    #[serde(default)]
    pub(super) pair_scope: Option<String>,
    #[serde(default)]
    pub(super) region_group: Option<String>,
    #[serde(default)]
    pub(super) self_sites: Option<Vec<String>>,
    #[serde(default)]
    pub(super) region_sites: Option<Vec<String>>,
    #[serde(default)]
    pub(super) pair_groups: Vec<RawPairGroup>,
    #[serde(default)]
    pub(super) great_work_links: Vec<RawGreatWorkLink>,
    #[serde(default)]
    pub(super) region_groups: Vec<RawRegionGroup>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in crate::schema4) struct RawPairGroup {
    pub(super) trade_id: u32,
    pub(super) pairs: Vec<[String; 2]>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in crate::schema4) struct RawGreatWorkLink {
    pub(super) work: String,
    pub(super) cities: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in crate::schema4) struct RawRegionGroup {
    pub(super) cities: Vec<String>,
}

/// Validate `[trade]` authoring into an allocation-independent [`RegionTradeRoutes`] spec.
///
/// `location` is the `routes.toml` label; `raw` is `None` when no `[trade]` table is present;
/// `roads` is the validated road network (when authored); `cities` are region city names in
/// `[[map.cities]]` order; `great_works` are validated slots. When no `[trade]` table is present
/// and a road network is authored, the default auto derivation is returned; when neither is
/// present, `None` keeps the empty 12-byte payload.
///
/// # Errors
///
/// Returns [`Schema4Error`] with [`RuleId::InvalidTradeRoutes`] for an unknown mode/scope, a
/// field used outside its mode, an unknown or duplicate site, an invalid/duplicate pair or pair
/// group trade id, a Great Works link without a road network or to a city not road-connected to
/// that slot, duplicate Great Works links, or `mode = "auto"` with `pairScope = "connected"`
/// when no road network is authored (there is no connectivity to derive road-reachable pairs
/// from; use `pairScope = "all"` or author `[[roads]]`).
pub(in crate::schema4) fn validate_trade_spec(
    location: &str,
    raw: Option<&RawTrade>,
    roads: Option<&RegionRoads>,
    cities: &[String],
    great_works: &[RegionMapGreatWork],
) -> Result<Option<RegionTradeRoutes>, Schema4Error> {
    let city_set: BTreeSet<&str> = cities.iter().map(String::as_str).collect();
    let Some(raw) = raw else {
        return Ok(roads.map(|_| RegionTradeRoutes {
            mode: TradeMode::Auto,
            pair_scope: PairScope::Connected,
            region_group: RegionGroupScope::GreatWorkConnected,
            self_sites: Vec::new(),
            region_sites: Vec::new(),
            pair_groups: Vec::new(),
            great_work_links: Vec::new(),
            region_groups: Vec::new(),
        }));
    };
    let trade_location = format!("{location}:trade");
    let invalid = |field: &str, message: String| {
        Schema4Error::new(
            RuleId::InvalidTradeRoutes,
            format!("{trade_location}.{field}"),
            message,
        )
    };
    let mode = match raw.mode.as_deref().map(str::trim) {
        None | Some("auto") => TradeMode::Auto,
        Some("explicit") => TradeMode::Explicit,
        Some("none") => TradeMode::None,
        Some(other) => {
            return Err(invalid(
                "mode",
                format!("unknown trade mode '{other}'; expected 'auto', 'explicit' or 'none'"),
            ));
        }
    };
    let explicit_fields_present = raw.self_sites.is_some()
        || raw.region_sites.is_some()
        || !raw.pair_groups.is_empty()
        || !raw.great_work_links.is_empty()
        || !raw.region_groups.is_empty();
    let auto_fields_present = raw.pair_scope.is_some() || raw.region_group.is_some();

    if mode != TradeMode::Auto && auto_fields_present {
        let field = if raw.pair_scope.is_some() {
            "pairScope"
        } else {
            "regionGroup"
        };
        return Err(invalid(
            field,
            format!(
                "'{field}' is only valid with mode = \"auto\" (current mode: {})",
                mode_name(mode)
            ),
        ));
    }
    if mode != TradeMode::Explicit && explicit_fields_present {
        let field = if raw.self_sites.is_some() {
            "selfSites"
        } else if raw.region_sites.is_some() {
            "regionSites"
        } else if !raw.pair_groups.is_empty() {
            "pairGroups"
        } else if !raw.great_work_links.is_empty() {
            "greatWorkLinks"
        } else {
            "regionGroups"
        };
        return Err(invalid(
            field,
            format!(
                "'{field}' is only valid with mode = \"explicit\" (current mode: {})",
                mode_name(mode)
            ),
        ));
    }

    match mode {
        TradeMode::None => Ok(Some(RegionTradeRoutes {
            mode,
            pair_scope: PairScope::Connected,
            region_group: RegionGroupScope::GreatWorkConnected,
            self_sites: Vec::new(),
            region_sites: Vec::new(),
            pair_groups: Vec::new(),
            great_work_links: Vec::new(),
            region_groups: Vec::new(),
        })),
        TradeMode::Auto => {
            let pair_scope = match raw.pair_scope.as_deref().map(str::trim) {
                None | Some("connected") => PairScope::Connected,
                Some("all") => PairScope::All,
                Some(other) => {
                    return Err(invalid(
                        "pairScope",
                        format!("unknown pair scope '{other}'; expected 'connected' or 'all'"),
                    ));
                }
            };
            let region_group = match raw.region_group.as_deref().map(str::trim) {
                None | Some("greatWorkConnected") => RegionGroupScope::GreatWorkConnected,
                Some("all") => RegionGroupScope::All,
                Some("none") => RegionGroupScope::None,
                Some(other) => {
                    return Err(invalid(
                        "regionGroup",
                        format!(
                            "unknown region group scope '{other}'; expected 'greatWorkConnected', 'all' or 'none'"
                        ),
                    ));
                }
            };
            // `pairScope = "connected"` derives `B` rows from road connectivity; with no roads it
            // would silently emit only self/region-link rows. Require roads or an explicit
            // `pairScope = "all"` (all unordered city pairs, no connectivity needed).
            if pair_scope == PairScope::Connected && roads.is_none() {
                return Err(invalid(
                    "pairScope",
                    "pairScope = \"connected\" requires an authored road network ([[roads]]) so road-reachable city pairs can be derived; with no roads only self/region-link rows would be emitted — set pairScope = \"all\" for all city pairs or author [[roads]]".to_string(),
                ));
            }
            Ok(Some(RegionTradeRoutes {
                mode,
                pair_scope,
                region_group,
                self_sites: Vec::new(),
                region_sites: Vec::new(),
                pair_groups: Vec::new(),
                great_work_links: Vec::new(),
                region_groups: Vec::new(),
            }))
        }
        TradeMode::Explicit => {
            let resolve_sites = |field: &str,
                                 values: &[String]|
             -> Result<Vec<String>, Schema4Error> {
                let mut seen = BTreeSet::new();
                let mut resolved = Vec::with_capacity(values.len());
                for (index, value) in values.iter().enumerate() {
                    let name = value.trim();
                    if !city_set.contains(name) {
                        return Err(Schema4Error::new(
                            RuleId::InvalidTradeRoutes,
                            format!("{trade_location}.{field}[{index}]"),
                            format!(
                                "trade site '{value}' is not a city of this region (cities: {}); only city names are valid here — Great Work slots are referenced through greatWorkLinks",
                                cities.join(", ")
                            ),
                        ));
                    }
                    if !seen.insert(name.to_string()) {
                        return Err(Schema4Error::new(
                            RuleId::InvalidTradeRoutes,
                            format!("{trade_location}.{field}[{index}]"),
                            format!("site '{name}' is listed more than once in {field}"),
                        ));
                    }
                    resolved.push(name.to_string());
                }
                Ok(resolved)
            };
            let self_sites = match &raw.self_sites {
                Some(values) => resolve_sites("selfSites", values)?,
                None => cities.to_vec(),
            };
            let region_sites = match &raw.region_sites {
                Some(values) => resolve_sites("regionSites", values)?,
                None => cities.to_vec(),
            };
            // Pair groups: known city pairs, no self pairs, no duplicate unordered pair.
            let mut seen_pairs: BTreeSet<(usize, usize)> = BTreeSet::new();
            let city_rank: BTreeMap<&str, usize> = cities
                .iter()
                .enumerate()
                .map(|(index, city)| (city.as_str(), index))
                .collect();
            let mut pair_groups = Vec::with_capacity(raw.pair_groups.len());
            for (group_index, group) in raw.pair_groups.iter().enumerate() {
                let group_location = format!("{trade_location}.pairGroups[{group_index}]");
                if !TRADE_PAIR_IDS.contains(&group.trade_id) {
                    return Err(Schema4Error::new(
                        RuleId::InvalidTradeRoutes,
                        format!("{group_location}.tradeId"),
                        format!(
                            "tradeId 0x{:08X} is not a pairwise B1..B8 trade id (allowed: {})",
                            group.trade_id,
                            TRADE_PAIR_IDS
                                .iter()
                                .map(|id| format!("0x{id:08X}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    ));
                }
                if group.pairs.is_empty() {
                    return Err(Schema4Error::new(
                        RuleId::InvalidTradeRoutes,
                        format!("{group_location}.pairs"),
                        "a pair group must list at least one city pair",
                    ));
                }
                let mut pairs = Vec::with_capacity(group.pairs.len());
                for (pair_index, pair) in group.pairs.iter().enumerate() {
                    let pair_location = format!("{group_location}.pairs[{pair_index}]");
                    let first = pair[0].trim();
                    let second = pair[1].trim();
                    for (slot, name) in [("first", first), ("second", second)] {
                        if !city_set.contains(name) {
                            return Err(Schema4Error::new(
                                RuleId::InvalidTradeRoutes,
                                format!("{pair_location}.{slot}"),
                                format!(
                                    "pair site '{name}' is not a city of this region (cities: {})",
                                    cities.join(", ")
                                ),
                            ));
                        }
                    }
                    if first == second {
                        return Err(Schema4Error::new(
                            RuleId::InvalidTradeRoutes,
                            pair_location.clone(),
                            format!("pair ({first}, {second}) connects a city to itself"),
                        ));
                    }
                    let left = city_rank[first];
                    let right = city_rank[second];
                    let key = (left.min(right), left.max(right));
                    if !seen_pairs.insert(key) {
                        return Err(Schema4Error::new(
                            RuleId::InvalidTradeRoutes,
                            pair_location,
                            format!(
                                "city pair ({first}, {second}) appears more than once across pairGroups"
                            ),
                        ));
                    }
                    pairs.push((first.to_string(), second.to_string()));
                }
                pair_groups.push(TradePairGroup {
                    trade_id: group.trade_id,
                    pairs,
                });
            }
            // Great Works links: known slot, known cities, road-connected, no duplicates.
            let great_work_rank: BTreeMap<&str, usize> = great_works
                .iter()
                .enumerate()
                .map(|(index, slot)| (slot.id.as_str(), index))
                .collect();
            let mut seen_links: BTreeSet<(usize, String)> = BTreeSet::new();
            let mut great_work_links = Vec::with_capacity(raw.great_work_links.len());
            for (link_index, link) in raw.great_work_links.iter().enumerate() {
                let link_location = format!("{trade_location}.greatWorkLinks[{link_index}]");
                let work = link.work.trim();
                let Some(&work_index) = great_work_rank.get(work) else {
                    return Err(Schema4Error::new(
                        RuleId::InvalidTradeRoutes,
                        format!("{link_location}.work"),
                        format!(
                            "Great Work '{work}' is not declared by [[map.greatWorks]] (slots: {})",
                            great_works
                                .iter()
                                .map(|slot| slot.id.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    ));
                };
                if link.cities.is_empty() {
                    return Err(Schema4Error::new(
                        RuleId::InvalidTradeRoutes,
                        format!("{link_location}.cities"),
                        format!("Great Works link for '{work}' must list at least one city"),
                    ));
                }
                let Some(roads) = roads else {
                    return Err(Schema4Error::new(
                        RuleId::InvalidTradeRoutes,
                        format!("{link_location}.work"),
                        format!(
                            "Great Works trade rows for '{work}' require an authored road network so connectivity to the city can be validated (add [[roads]] to routes.toml)"
                        ),
                    ));
                };
                let mut linked = BTreeSet::new();
                let mut link_cities = Vec::with_capacity(link.cities.len());
                for (city_index, value) in link.cities.iter().enumerate() {
                    let city = value.trim();
                    if !city_set.contains(city) {
                        return Err(Schema4Error::new(
                            RuleId::InvalidTradeRoutes,
                            format!("{link_location}.cities[{city_index}]"),
                            format!(
                                "city '{city}' is not a city of this region (cities: {})",
                                cities.join(", ")
                            ),
                        ));
                    }
                    if !linked.insert(city.to_string()) {
                        return Err(Schema4Error::new(
                            RuleId::InvalidTradeRoutes,
                            format!("{link_location}.cities[{city_index}]"),
                            format!("city '{city}' is listed more than once in the '{work}' link"),
                        ));
                    }
                    if !roads.connectivity.city_reaches_great_work(city, work_index) {
                        return Err(Schema4Error::new(
                            RuleId::InvalidTradeRoutes,
                            format!("{link_location}.cities[{city_index}]"),
                            format!(
                                "city '{city}' is not road-connected to Great Work '{work}'; Great Works trade rows are only allowed for road-connected cities (the road graph must attach both the city portal and the slot)"
                            ),
                        ));
                    }
                    if !seen_links.insert((work_index, city.to_string())) {
                        return Err(Schema4Error::new(
                            RuleId::InvalidTradeRoutes,
                            format!("{link_location}.cities[{city_index}]"),
                            format!(
                                "Great Works link '{work}' -> '{city}' is declared more than once"
                            ),
                        ));
                    }
                    link_cities.push(city.to_string());
                }
                great_work_links.push(TradeGreatWorkLink {
                    work: work.to_string(),
                    cities: link_cities,
                });
            }
            // Region groups: known cities, non-empty, no duplicates within one group.
            let mut region_groups = Vec::with_capacity(raw.region_groups.len());
            for (group_index, group) in raw.region_groups.iter().enumerate() {
                let group_location = format!("{trade_location}.regionGroups[{group_index}]");
                if group.cities.is_empty() {
                    return Err(Schema4Error::new(
                        RuleId::InvalidTradeRoutes,
                        format!("{group_location}.cities"),
                        "a region group must list at least one city",
                    ));
                }
                let mut seen = BTreeSet::new();
                let mut group_cities = Vec::with_capacity(group.cities.len());
                for (city_index, value) in group.cities.iter().enumerate() {
                    let city = value.trim();
                    if !city_set.contains(city) {
                        return Err(Schema4Error::new(
                            RuleId::InvalidTradeRoutes,
                            format!("{group_location}.cities[{city_index}]"),
                            format!(
                                "city '{city}' is not a city of this region (cities: {})",
                                cities.join(", ")
                            ),
                        ));
                    }
                    if !seen.insert(city.to_string()) {
                        return Err(Schema4Error::new(
                            RuleId::InvalidTradeRoutes,
                            format!("{group_location}.cities[{city_index}]"),
                            format!("city '{city}' is listed more than once in the region group"),
                        ));
                    }
                    group_cities.push(city.to_string());
                }
                region_groups.push(group_cities);
            }
            Ok(Some(RegionTradeRoutes {
                mode,
                pair_scope: PairScope::Connected,
                region_group: RegionGroupScope::GreatWorkConnected,
                self_sites,
                region_sites,
                pair_groups,
                great_work_links,
                region_groups,
            }))
        }
    }
}

fn mode_name(mode: TradeMode) -> &'static str {
    match mode {
        TradeMode::Auto => "auto",
        TradeMode::Explicit => "explicit",
        TradeMode::None => "none",
    }
}
