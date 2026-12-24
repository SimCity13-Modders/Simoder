#![forbid(unsafe_code)]

//! Retail catalogue, reserved positions and identity spaces for the Schema 4 allocation contract.
//!
//! Canonical owner of [`RETAIL_REGION_NAMES`], the retail region-list/box-slot reservations and the
//! reserved-id predicate shared by the schema-4 parser, validator and framework allocator.

/// Installed retail region display names.
///
/// A Schema 4 region or city name matching one of these (case-insensitively, with `-`/`_` treated
/// as spaces) is refused so a custom region cannot shadow a retail template by name. This is the
/// seed catalogue; the validator and allocator share it through [`retail_name_collision`].
pub const RETAIL_REGION_NAMES: [&str; 21] = [
    "Discovery Delta",
    "Granite Lake",
    "Titan Gorge",
    "Viridian Woods",
    "Rambling Badlands",
    "Horizon Archipelago",
    "Sunrunner Bay",
    "Cape Trinity",
    "Edgewater Bay",
    "Oolong Peak",
    "Souchong Summit",
    "Yoshitoshi Strand",
    "Hokusai Cliffs",
    "Nautilus Plateau",
    "Plunder Point",
    "Pinewood Hills",
    "Nugget Plateau",
    "Tudor Isle",
    "Yorkshire Cliffs",
    "Figaro Forest",
    "Tosca Cliffs",
];

/// Number of region-list positions the retail `10.3.6.0` catalogue owns (`0..=14`).
///
/// Mirrors the legacy loader reservation (`region_slots::VANILLA_REGION_SLOT_COUNT`): 15 installed
/// retail region templates occupy these positions, so a custom region starts at slot `15`.
pub const RETAIL_REGION_SLOT_COUNT: u32 = 15;

/// First retail city box slot observed in `10.3.6.0` (`1026`).
pub const RETAIL_BOX_SLOT_FIRST: u32 = 1026;

/// Last retail city box slot observed in `10.3.6.0` (`1041`, Gallia's 16 boxes).
pub const RETAIL_BOX_SLOT_LAST: u32 = 1041;

/// First region-list position a custom region may take (`15`).
pub const FIRST_CUSTOM_REGION_SLOT: u32 = RETAIL_REGION_SLOT_COUNT;

/// First city box slot a custom region may take (`1042`), after the retail box range.
pub const FIRST_CUSTOM_BOX_SLOT: u32 = RETAIL_BOX_SLOT_LAST + 1;

/// Simoder-owned environment-group namespace base (`"SM"` high word, `0x534D_0000`).
///
/// Environment groups do not overlap retail ids by construction; `0` stays reserved for vanilla
/// cities.
pub const SIMODER_ENVIRONMENT_BASE: u32 = 0x534D_0000;

/// Legacy high city-uid namespace base (`0x534D_0000`; a separate namespace from environments).
///
/// Regions created before the region-view box-uid rule keep their persisted pins in this range
/// and stay behaviour-compatible (their region view remains clamped by the native
/// `kResourceRegionalBoxUniqueID` limit); new unpinned allocations start at
/// [`super::REGION_VIEW_BOX_UID_BASE`] (`1026`) instead. This constant remains the high
/// fallback for a region that already has a high pin.
pub const SIMODER_CITY_UID_BASE: u32 = 0x534D_0000;

/// Identity space an allocated value belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AllocationSpace {
    /// Region-list position (`region_slots.toon` value).
    RegionSlot,
    /// City box slot inside one region.
    BoxSlot,
    /// Per-city environment group.
    Environment,
    /// Per-city uid.
    CityUid,
}

impl AllocationSpace {
    /// Stable lowercase space name used in diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RegionSlot => "region-slot",
            Self::BoxSlot => "box-slot",
            Self::Environment => "environment",
            Self::CityUid => "city-uid",
        }
    }
}

impl std::fmt::Display for AllocationSpace {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Whether `value` in `space` is a retail-owned position a custom region may never receive.
///
/// The single reserved predicate for all four spaces: region-list `0..=14`, city box slots
/// `1026..=1041`, environment `0` (vanilla cities), and city uid `0` (reserved).
pub const fn is_reserved_id(space: AllocationSpace, value: u32) -> bool {
    match space {
        AllocationSpace::RegionSlot => is_retail_region_slot(value),
        AllocationSpace::BoxSlot => is_retail_box_slot(value),
        AllocationSpace::Environment | AllocationSpace::CityUid => value == 0,
    }
}

/// Whether `slot` is a region-list position owned by the retail region catalogue (`0..=14`).
pub const fn is_retail_region_slot(slot: u32) -> bool {
    slot < RETAIL_REGION_SLOT_COUNT
}

/// Whether `slot` is a retail city box slot (`1026..=1041`).
pub const fn is_retail_box_slot(slot: u32) -> bool {
    slot >= RETAIL_BOX_SLOT_FIRST && slot <= RETAIL_BOX_SLOT_LAST
}

/// Whether `name` collides with a retail region display name; returns the canonical retail name.
///
/// Matching is case-insensitive and treats `-`/`_` as spaces, so the folder identity `granite-lake`
/// collides with the retail region `Granite Lake`.
pub fn retail_name_collision(name: &str) -> Option<&'static str> {
    let candidate = retail_name_key(name);
    if candidate.is_empty() {
        return None;
    }
    RETAIL_REGION_NAMES
        .iter()
        .copied()
        .find(|retail| retail_name_key(retail) == candidate)
}

fn retail_name_key(value: &str) -> String {
    value
        .chars()
        .map(|character| match character {
            '-' | '_' => ' ',
            other => other.to_ascii_lowercase(),
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
