//! Per-instance building reference and read-only building snapshot shared across Simoder.
//!
//! A [`BuildingRef`] is the stable, pointer-free identifier of one placed simulation unit. Its
//! canonical text form is `"<city_gen>:<slot>:<stamp>:<uid>"`, matching the retail
//! `cEcoGame::mUnits`, `mUnitStamps`, `cEcoUnit::mUID` snapshot read on the game thread.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use simoder_core::Tgi;

/// Stable, pointer-free identity of one placed game building instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BuildingRef {
    /// Host monotonic active-city generation (never zero).
    pub city_gen: u64,
    /// Slot index in `cEcoGame::mUnits`.
    pub slot: u32,
    /// Public slot generation stamp from `cEcoGame::mUnitStamps[slot]`.
    pub stamp: u32,
    /// Placed unit UID from `cEcoUnit::mUID`.
    pub uid: u32,
}

impl BuildingRef {
    /// Construct a validated [`BuildingRef`], rejecting zero `city_gen`.
    pub const fn new(city_gen: u64, slot: u32, stamp: u32, uid: u32) -> Option<Self> {
        if city_gen == 0 {
            None
        } else {
            Some(Self {
                city_gen,
                slot,
                stamp,
                uid,
            })
        }
    }

    /// Parse and validate a canonical `"<city_gen>:<slot>:<stamp>:<uid>"` building reference.
    ///
    /// Returns a descriptive error for malformed shapes, non-decimal components, integer overflow,
    /// or a zero `city_gen`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        raw.parse()
    }

    /// Return the canonical `"<city_gen>:<slot>:<stamp>:<uid>"` string encoding.
    pub fn canonical(self) -> String {
        self.to_string()
    }

    /// Return `true` when this reference belongs to active city generation `city_gen`.
    pub const fn belongs_to_city(self, city_gen: u64) -> bool {
        city_gen != 0 && self.city_gen == city_gen
    }
}

impl fmt::Display for BuildingRef {
    /// Format the canonical `"<city_gen>:<slot>:<stamp>:<uid>"` text encoding.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}:{}",
            self.city_gen, self.slot, self.stamp, self.uid
        )
    }
}

impl FromStr for BuildingRef {
    type Err = String;

    /// Parse a canonical `"<city_gen>:<slot>:<stamp>:<uid>"` building reference.
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.len() > crate::prop_value::MAX_PROP_SCOPE_BUILDING_REF_BYTES {
            return Err(format!(
                "building reference exceeds {} bytes",
                crate::prop_value::MAX_PROP_SCOPE_BUILDING_REF_BYTES
            ));
        }
        let mut parts = raw.split(':');
        let (Some(city), Some(slot), Some(stamp), Some(uid), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return Err(format!(
                "building reference '{raw}' must be '<city_gen>:<slot>:<stamp>:<uid>'"
            ));
        };
        let city_gen = parse_decimal_u64(city)
            .ok_or_else(|| format!("building reference '{raw}' has invalid city_gen"))?;
        if city_gen == 0 {
            return Err("building reference city_gen must be non-zero".into());
        }
        let slot = parse_decimal_u32(slot)
            .ok_or_else(|| format!("building reference '{raw}' has invalid slot"))?;
        let stamp = parse_decimal_u32(stamp)
            .ok_or_else(|| format!("building reference '{raw}' has invalid stamp"))?;
        let uid = parse_decimal_u32(uid)
            .ok_or_else(|| format!("building reference '{raw}' has invalid uid"))?;
        Ok(Self {
            city_gen,
            slot,
            stamp,
            uid,
        })
    }
}

/// Parse one unsigned decimal component containing ASCII digits only.
fn parse_decimal_u64(raw: &str) -> Option<u64> {
    if raw.is_empty() || raw.len() > 20 || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u64>().ok()
}

/// Parse one 32-bit unsigned decimal component containing ASCII digits only.
fn parse_decimal_u32(raw: &str) -> Option<u32> {
    if raw.is_empty() || raw.len() > 10 || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u32>().ok()
}

/// Parse a canonical `"<city_gen>:<slot>:<stamp>:<uid>"` building reference string.
pub fn parse_building_ref(raw: &str) -> Result<BuildingRef, String> {
    BuildingRef::parse(raw)
}

/// Read-only scalar snapshot of one live placed building instance.
///
/// Contains zero raw game pointers; [`BuildingInstanceSnapshot::building_ref`] is the canonical
/// [`BuildingRef`] string used to address ephemeral per-instance PROP overrides.
#[derive(Debug, Clone, PartialEq)]
pub struct BuildingInstanceSnapshot {
    /// Canonical `"<city_gen>:<slot>:<stamp>:<uid>"` building reference.
    pub building_ref: String,
    /// Placed unit runtime ID (`cEcoUnit::mID`, non-zero while alive).
    pub unit_id: u32,
    /// Placed unit UID (`cEcoUnit::mUID`).
    pub uid: u32,
    /// `cEcoUnit::mEntryIndex` used to resolve the unit definition entry.
    pub entry_index: u32,
    /// Building definition `0x00B1B104` TGI from `cEcoUnitEntry.mProps.mKey`.
    pub target: Tgi,
    /// Canonical symbol for [`Self::target`] when the dictionary knows it.
    pub target_symbol: Option<String>,
    /// World transform translation `[x, y, z]` from `cEcoUnit::mWorldTransform`.
    pub position: [f32; 3],
    /// Normalized PlayArea map UV `[u, v]` from `cEcoUnit::mMapLocation`.
    pub map_uv: [f32; 2],
}
