#![forbid(unsafe_code)]

//! `08068AEE` row consistency validation (`validate_trade_rows`): first/second-segment row
//! shape, trade-id closure, site resolution and reference completeness.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

/// Validate one `08068AEE` table (decoded or built) for site and row consistency.
///
/// `cities` is the set of valid city site uids; `great_work_cities` maps each valid Great Work
/// slot uid to the set of city uids road-connected to it. Checks:
///
/// * first rows: `lookupUID == outUID`, unique row uid, known trade id, `targetSite` is a city
///   (and for `DDDDDDD2` the row uid is a Great Work slot and the target city is road-connected to
///   it);
/// * second rows: `sourceSite` is a city and equals the last field, both trade ids are known,
///   `(outUID, outTradeID)` resolves to a first row, `(sourceSite, inTradeID)` resolves to a
///   first-row target (the special `inTradeID = 2` self row resolves through its outUID row with
///   target `sourceSite`), and for non-self rows `outTradeID == inTradeID`;
/// * every first row is referenced by at least one second row.
///
/// # Errors
///
/// Returns [`TradeRoutesError::Invalid`] naming the first violated row/field.
pub fn validate_trade_rows(
    table: &TradeTable,
    cities: &BTreeSet<u32>,
    great_work_cities: &BTreeMap<u32, BTreeSet<u32>>,
) -> Result<(), TradeRoutesError> {
    // First-row index: `(outUID, tradeID) -> target sites`. Self/region/pair/region-group rows
    // have a unique row uid (single target); Great Works rows share the slot uid as `outUID`
    // across their connected cities (one `DDDDDDD2` first row per city in Vanilla).
    let mut first_targets: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
    let mut non_great_work_uids: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    let mut target_trades: BTreeSet<(u32, u32)> = BTreeSet::new();
    for (index, row) in table.first.iter().enumerate() {
        let [lookup, out_uid, trade_id, target_site] = *row;
        if lookup != out_uid {
            return Err(TradeRoutesError::Invalid(format!(
                "first row {index}: lookupUID {lookup} != outUID {out_uid} (the row uid is the outUID)"
            )));
        }
        if !is_known_trade_id(trade_id) {
            return Err(TradeRoutesError::Invalid(format!(
                "first row {index}: tradeID 0x{trade_id:08X} is not a known route trade id"
            )));
        }
        if !cities.contains(&target_site) {
            return Err(TradeRoutesError::Invalid(format!(
                "first row {index}: targetSite {target_site} is not a valid city site"
            )));
        }
        if trade_id == TRADE_GREAT_WORK_ID {
            let Some(connected) = great_work_cities.get(&out_uid) else {
                return Err(TradeRoutesError::Invalid(format!(
                    "first row {index}: Great Works row outUID {out_uid} is not a Great Work slot"
                )));
            };
            if !connected.contains(&target_site) {
                return Err(TradeRoutesError::Invalid(format!(
                    "first row {index}: Great Works slot {out_uid} is not road-connected to city site {target_site}"
                )));
            }
            let targets = first_targets.entry((out_uid, trade_id)).or_default();
            if targets.contains(&target_site) {
                return Err(TradeRoutesError::Invalid(format!(
                    "first row {index}: duplicate Great Works row for slot {out_uid} and targetSite {target_site}"
                )));
            }
            targets.push(target_site);
        } else {
            if non_great_work_uids
                .insert(out_uid, (trade_id, target_site))
                .is_some()
            {
                return Err(TradeRoutesError::Invalid(format!(
                    "first row {index}: outUID {out_uid} is used by more than one first row"
                )));
            }
            first_targets
                .entry((out_uid, trade_id))
                .or_default()
                .push(target_site);
        }
        target_trades.insert((target_site, trade_id));
    }

    let mut referenced: BTreeSet<(u32, u32, u32)> = BTreeSet::new();
    for (index, row) in table.second.iter().enumerate() {
        let [source, in_trade, out_uid, out_trade, source_again] = *row;
        if source != source_again {
            return Err(TradeRoutesError::Invalid(format!(
                "second row {index}: sourceSite {source} != last field {source_again}"
            )));
        }
        if !cities.contains(&source) {
            return Err(TradeRoutesError::Invalid(format!(
                "second row {index}: sourceSite {source} is not a valid city site"
            )));
        }
        let in_trade_known = in_trade == TRADE_SELF_IN_ID || is_known_trade_id(in_trade);
        if !in_trade_known {
            return Err(TradeRoutesError::Invalid(format!(
                "second row {index}: inTradeID 0x{in_trade:08X} is not a known route trade id"
            )));
        }
        if !is_known_trade_id(out_trade) {
            return Err(TradeRoutesError::Invalid(format!(
                "second row {index}: outTradeID 0x{out_trade:08X} is not a known route trade id"
            )));
        }
        // Resolve the destination row: `(outUID, outTradeID)` must match first row(s).
        let dest_site = if out_trade == TRADE_GREAT_WORK_ID {
            let Some(targets) = first_targets.get(&(out_uid, out_trade)) else {
                return Err(TradeRoutesError::Invalid(format!(
                    "second row {index}: outUID {out_uid} does not resolve to a first-segment row"
                )));
            };
            let Some(connected) = great_work_cities.get(&out_uid) else {
                return Err(TradeRoutesError::Invalid(format!(
                    "second row {index}: Great Works outUID {out_uid} is not a Great Work slot"
                )));
            };
            if !connected.contains(&source) || !targets.contains(&source) {
                return Err(TradeRoutesError::Invalid(format!(
                    "second row {index}: Great Works slot {out_uid} is not road-connected to city site {source}"
                )));
            }
            source
        } else {
            let Some(targets) = first_targets.get(&(out_uid, out_trade)) else {
                if let Some(((_, other_trade), _)) =
                    first_targets.iter().find(|((uid, _), _)| *uid == out_uid)
                {
                    return Err(TradeRoutesError::Invalid(format!(
                        "second row {index}: outUID {out_uid} is a first-segment row for trade 0x{other_trade:08X}, not 0x{out_trade:08X}"
                    )));
                }
                return Err(TradeRoutesError::Invalid(format!(
                    "second row {index}: outUID {out_uid} does not resolve to a first-segment row"
                )));
            };
            if targets.len() != 1 {
                return Err(TradeRoutesError::Invalid(format!(
                    "second row {index}: outUID {out_uid} (trade 0x{out_trade:08X}) is ambiguous"
                )));
            }
            targets[0]
        };
        if in_trade == TRADE_SELF_IN_ID {
            if out_trade != TRADE_SELF_ID || dest_site != source {
                return Err(TradeRoutesError::Invalid(format!(
                    "second row {index}: self row (inTradeID 2) must resolve to the self connection row for sourceSite {source}"
                )));
            }
        } else {
            if out_trade != in_trade {
                return Err(TradeRoutesError::Invalid(format!(
                    "second row {index}: outTradeID 0x{out_trade:08X} does not match inTradeID 0x{in_trade:08X}"
                )));
            }
            if !target_trades.contains(&(source, in_trade)) {
                return Err(TradeRoutesError::Invalid(format!(
                    "second row {index}: (sourceSite {source}, inTradeID 0x{in_trade:08X}) does not resolve to a first-segment target"
                )));
            }
        }
        referenced.insert((out_uid, out_trade, dest_site));
    }
    for (index, row) in table.first.iter().enumerate() {
        let [_, out_uid, trade_id, target_site] = *row;
        if !referenced.contains(&(out_uid, trade_id, target_site)) {
            return Err(TradeRoutesError::Invalid(format!(
                "first row {index}: outUID {out_uid} (trade 0x{trade_id:08X}) is not referenced by any second-segment row"
            )));
        }
    }
    Ok(())
}
