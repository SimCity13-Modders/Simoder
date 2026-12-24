#![forbid(unsafe_code)]

//! Regional transport symbolic-to-native entry table and authoring class enums.
//!
//! See [`super`] for the retail Confluence 69 provenance and authoring contract. This module is
//! also the single owner of the portal-attachable predicate ([`PORTAL_ATTACHABLE_ENTRIES`] /
//! [`is_portal_attachable_entry`]) used by both format validation and synthesis.

use std::str::FromStr;

use strum::EnumString;

use super::TransportMode;

/// One symbolic-to-native transport entry row with retail provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransportEntry {
    /// Transport mode that owns the entry.
    pub mode: TransportMode,
    /// Symbolic authoring class name accepted in `routes.toml` (`highway`, `rail-a`, …).
    pub symbol: &'static str,
    /// Native EcoPathSet path entry id written as path-record word 0.
    pub entry_id: u32,
    /// Retail-extract class label from the Confluence 69 region EcoPathSet (provenance metadata,
    /// pinned by unit test; synthesis reads [`Self::entry_id`] instead).
    pub retail_role: &'static str,
    /// Number of paths this entry has in the retail Confluence 69 region EcoPathSet.
    pub confluence69_paths: u32,
    /// Upstream `sc-map` constant name where one exists (community label, not EA-official;
    /// provenance metadata pinned by unit test; `None` where upstream has no constant).
    pub open_scp_name: Option<&'static str>,
}

/// The single symbolic-to-native transport entry table (retail Confluence 69 provenance).
///
/// `connector` is a legacy authoring alias of `highway` (`017A430A`); every other row is a
/// distinct native EcoPathSet entry. The table order is the authoring documentation order and
/// [`transport_entry_by_id`] resolves duplicate ids to the first row (`highway`).
pub const TRANSPORT_ENTRIES: &[TransportEntry] = &[
    TransportEntry {
        mode: TransportMode::Road,
        symbol: "highway",
        entry_id: 0x017A_430A,
        retail_role: "highway_ground",
        confluence69_paths: 9,
        open_scp_name: Some("HIGHWAY_GROUND"),
    },
    TransportEntry {
        mode: TransportMode::Road,
        symbol: "connector",
        entry_id: 0x017A_430A,
        retail_role: "legacy alias of highway_ground",
        confluence69_paths: 0,
        open_scp_name: None,
    },
    TransportEntry {
        mode: TransportMode::Road,
        symbol: "bridge",
        entry_id: 0x4CB8_F48E,
        retail_role: "highway_bridge",
        confluence69_paths: 2,
        open_scp_name: Some("HIGHWAY_BRIDGE"),
    },
    TransportEntry {
        mode: TransportMode::Road,
        symbol: "ramp",
        entry_id: 0x5203_387D,
        retail_role: "connector_ramp",
        confluence69_paths: 4,
        open_scp_name: None,
    },
    TransportEntry {
        mode: TransportMode::Road,
        symbol: "access",
        entry_id: 0x173E_62C1,
        retail_role: "access_piece",
        confluence69_paths: 8,
        open_scp_name: None,
    },
    TransportEntry {
        mode: TransportMode::Road,
        symbol: "stub",
        entry_id: 0x7BCA_0112,
        retail_role: "connection_stub_128m",
        confluence69_paths: 3,
        open_scp_name: Some("INTERNAL"),
    },
    TransportEntry {
        mode: TransportMode::Road,
        symbol: "city-spur",
        entry_id: 0x6F3F_4505,
        retail_role: "city_entry_spur_region",
        confluence69_paths: 1,
        open_scp_name: Some("CITY_ROAD"),
    },
    TransportEntry {
        mode: TransportMode::Road,
        symbol: "great-works-access",
        entry_id: 0xBFE0_1791,
        retail_role: "greatworks_access_spur",
        confluence69_paths: 1,
        open_scp_name: None,
    },
    TransportEntry {
        mode: TransportMode::Rail,
        symbol: "rail-a",
        entry_id: 0x7B7A_0394,
        retail_role: "rail_a",
        confluence69_paths: 11,
        open_scp_name: Some("RAIL_GROUND"),
    },
    TransportEntry {
        mode: TransportMode::Rail,
        symbol: "rail-b",
        entry_id: 0x6F14_0E38,
        retail_role: "rail_b",
        confluence69_paths: 12,
        open_scp_name: Some("RAIL_BRIDGE"),
    },
    TransportEntry {
        mode: TransportMode::Rail,
        symbol: "rail-c",
        entry_id: 0xC24E_2FF4,
        retail_role: "rail_c",
        confluence69_paths: 6,
        open_scp_name: Some("RAIL_TUNNEL"),
    },
    TransportEntry {
        mode: TransportMode::Rail,
        symbol: "rail-d",
        entry_id: 0x5509_DDA9,
        retail_role: "rail_extra_5509",
        confluence69_paths: 7,
        open_scp_name: Some("RAIL_TRESTLE"),
    },
    TransportEntry {
        mode: TransportMode::Water,
        symbol: "water-a",
        entry_id: 0x04F9_0CCD,
        retail_role: "water_a",
        confluence69_paths: 10,
        open_scp_name: Some("SHIPPING_SHORE"),
    },
    TransportEntry {
        mode: TransportMode::Water,
        symbol: "water-b",
        entry_id: 0xF2C4_6AA3,
        retail_role: "water_b",
        confluence69_paths: 4,
        open_scp_name: Some("SHIPPING_MAIN"),
    },
    TransportEntry {
        mode: TransportMode::Water,
        symbol: "water-c",
        entry_id: 0xB6D3_0176,
        retail_role: "water_extra_B6D3",
        confluence69_paths: 3,
        open_scp_name: None,
    },
];

/// Native EcoPathSet entry ids that accept a RoadPortal or edge-marker rotation.
///
/// Single owner of portal attachability: pinned from OpenSCP
/// `sc-properties/src/region_state/authoring.rs:125-128` — highway ground, highway bridge,
/// highway tunnel (`F77CACD0`, an unlisted native entry without an authoring class), connection
/// stub and connector ramp. `access`, `city-spur` and `great-works-access` participate in the
/// road graph and edge-marker trail but cannot host a portal. Format validation and synthesis
/// both call [`is_portal_attachable_entry`], so an authored or derived portal is always on a
/// segment synthesis can attach to.
pub const PORTAL_ATTACHABLE_ENTRIES: [u32; 5] = [
    0x017A_430A,
    0x4CB8_F48E,
    0xF77C_ACD0,
    0x7BCA_0112,
    0x5203_387D,
];

/// Whether native transport entry `entry_id` accepts a RoadPortal / edge-marker rotation.
///
/// This is the single-owner predicate for portal attachability; see
/// [`PORTAL_ATTACHABLE_ENTRIES`].
pub const fn is_portal_attachable_entry(entry_id: u32) -> bool {
    let mut index = 0;
    while index < PORTAL_ATTACHABLE_ENTRIES.len() {
        if PORTAL_ATTACHABLE_ENTRIES[index] == entry_id {
            return true;
        }
        index += 1;
    }
    false
}

/// Find the entry row for a `(mode, symbol)` pair, failing closed (`None`) on an unknown class.
pub fn transport_entry(mode: TransportMode, symbol: &str) -> Option<&'static TransportEntry> {
    TRANSPORT_ENTRIES
        .iter()
        .find(|entry| entry.mode == mode && entry.symbol == symbol)
}

/// Find the entry row for a native entry id (first match; `017A430A` resolves to `highway`).
pub fn transport_entry_by_id(entry_id: u32) -> Option<&'static TransportEntry> {
    TRANSPORT_ENTRIES
        .iter()
        .find(|entry| entry.entry_id == entry_id)
}

/// Transport mode of an EcoPathSet entry id; unknown ids fall back to [`TransportMode::Road`]
/// (a custom/legacy road entry such as the unlisted tunnel `F77CACD0`).
pub fn transport_mode_for_entry_id(entry_id: u32) -> TransportMode {
    transport_entry_by_id(entry_id).map_or(TransportMode::Road, |entry| entry.mode)
}

/// Symbolic class of one authored `[[roads]]` entry.
///
/// `highway`/`bridge`/`ramp`/`access`/`stub`/`city-spur`/`great-works-access` map to the pinned
/// Confluence 69 road entries; `connector` is a legacy authoring alias that still encodes as
/// `highway` (`017A430A`). All classes participate equally in road-graph connectivity and the
/// edge-marker trail, but only [`RoadClass::is_portal_attachable`] classes (`highway`/
/// `connector`, `bridge`, `ramp`, `stub`) may host a `[[portals]]` entry or a derived portal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, EnumString)]
pub enum RoadClass {
    /// Main regional road (`highway`, `017A430A`, default).
    #[strum(serialize = "highway")]
    Highway,
    /// Legacy portal/entry connector alias; encodes as `highway` (`017A430A`).
    #[strum(serialize = "connector")]
    Connector,
    /// Bridge road (`bridge`, `4CB8F48E`).
    #[strum(serialize = "bridge")]
    Bridge,
    /// Connector ramp (`ramp`, `5203387D`).
    #[strum(serialize = "ramp")]
    Ramp,
    /// Access piece (`access`, `173E62C1`).
    #[strum(serialize = "access")]
    Access,
    /// Connection stub (`stub`, `7BCA0112`).
    #[strum(serialize = "stub")]
    Stub,
    /// City entry spur (`city-spur`, `6F3F4505`).
    #[strum(serialize = "city-spur")]
    CitySpur,
    /// Great Works access spur (`great-works-access`, `BFE01791`).
    #[strum(serialize = "great-works-access")]
    GreatWorksAccess,
}

impl RoadClass {
    /// Stable kebab-case authoring name (`highway`, `city-spur`, …).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Highway => "highway",
            Self::Connector => "connector",
            Self::Bridge => "bridge",
            Self::Ramp => "ramp",
            Self::Access => "access",
            Self::Stub => "stub",
            Self::CitySpur => "city-spur",
            Self::GreatWorksAccess => "great-works-access",
        }
    }

    /// Parse a symbolic road class; unknown names fail closed (`None`).
    pub fn from_symbol(symbol: &str) -> Option<Self> {
        Self::from_str(symbol).ok()
    }

    /// Entry-table row for this class.
    pub fn entry(self) -> &'static TransportEntry {
        transport_entry(TransportMode::Road, self.as_str())
            .expect("every road class has a transport entry row")
    }

    /// Native EcoPathSet path entry id for this class.
    pub fn entry_id(self) -> u32 {
        self.entry().entry_id
    }

    /// Whether this class may host a `[[portals]]` entry or a derived portal.
    ///
    /// `highway`/`connector`, `bridge`, `ramp` and `stub` are portal-attachable;
    /// `access`, `city-spur` and `great-works-access` are not.
    pub fn is_portal_attachable(self) -> bool {
        is_portal_attachable_entry(self.entry_id())
    }
}

/// Symbolic class of one authored `[[rail]]` entry (Simoder authoring role names mapped from
/// the Confluence 69 rail entries; not EA-official semantics).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, EnumString)]
pub enum RailClass {
    /// Confluence 69 rail entry `7B7A0394` (`rail_a`).
    #[strum(serialize = "rail-a")]
    RailA,
    /// Confluence 69 rail entry `6F140E38` (`rail_b`).
    #[strum(serialize = "rail-b")]
    RailB,
    /// Confluence 69 rail entry `C24E2FF4` (`rail_c`).
    #[strum(serialize = "rail-c")]
    RailC,
    /// Confluence 69 rail entry `5509DDA9` (`rail_extra_5509`).
    #[strum(serialize = "rail-d")]
    RailD,
}

impl RailClass {
    /// Stable kebab-case authoring name (`rail-a` … `rail-d`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RailA => "rail-a",
            Self::RailB => "rail-b",
            Self::RailC => "rail-c",
            Self::RailD => "rail-d",
        }
    }

    /// Parse a symbolic rail class; unknown names fail closed (`None`).
    pub fn from_symbol(symbol: &str) -> Option<Self> {
        Self::from_str(symbol).ok()
    }

    /// Entry-table row for this class.
    pub fn entry(self) -> &'static TransportEntry {
        transport_entry(TransportMode::Rail, self.as_str())
            .expect("every rail class has a transport entry row")
    }

    /// Native EcoPathSet path entry id for this class.
    pub fn entry_id(self) -> u32 {
        self.entry().entry_id
    }
}

/// Symbolic class of one authored `[[waterways]]` entry (Simoder authoring role names mapped
/// from the Confluence 69 water entries; not EA-official semantics).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, EnumString)]
pub enum WaterClass {
    /// Confluence 69 water entry `04F90CCD` (`water_a`).
    #[strum(serialize = "water-a")]
    WaterA,
    /// Confluence 69 water entry `F2C46AA3` (`water_b`).
    #[strum(serialize = "water-b")]
    WaterB,
    /// Confluence 69 water entry `B6D30176` (`water_extra_B6D3`).
    #[strum(serialize = "water-c")]
    WaterC,
}

impl WaterClass {
    /// Stable kebab-case authoring name (`water-a` … `water-c`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WaterA => "water-a",
            Self::WaterB => "water-b",
            Self::WaterC => "water-c",
        }
    }

    /// Parse a symbolic waterway class; unknown names fail closed (`None`).
    pub fn from_symbol(symbol: &str) -> Option<Self> {
        Self::from_str(symbol).ok()
    }

    /// Entry-table row for this class.
    pub fn entry(self) -> &'static TransportEntry {
        transport_entry(TransportMode::Water, self.as_str())
            .expect("every waterway class has a transport entry row")
    }

    /// Native EcoPathSet path entry id for this class.
    pub fn entry_id(self) -> u32 {
        self.entry().entry_id
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn entry_table_pins_confluence69_counts_and_unique_ids() {
        let mut seen = BTreeSet::new();
        let mut road = 0;
        let mut rail = 0;
        let mut water = 0;
        for entry in TRANSPORT_ENTRIES {
            if entry.symbol != "connector" {
                assert!(
                    seen.insert(entry.entry_id),
                    "duplicate entry id 0x{:08X}",
                    entry.entry_id
                );
            }
            match entry.mode {
                TransportMode::Road => road += entry.confluence69_paths,
                TransportMode::Rail => rail += entry.confluence69_paths,
                TransportMode::Water => water += entry.confluence69_paths,
            }
        }
        assert_eq!((road, rail, water), (28, 36, 17));
        assert_eq!(road + rail + water, 81);
        assert_eq!(
            transport_entry(TransportMode::Road, "connector")
                .unwrap()
                .entry_id,
            0x017A_430A
        );
        assert_eq!(
            transport_mode_for_entry_id(0x04F9_0CCD),
            TransportMode::Water
        );
        assert_eq!(
            transport_mode_for_entry_id(0x1234_5678),
            TransportMode::Road
        );
    }

    #[test]
    fn every_authoring_class_resolves_through_the_entry_table() {
        for class in [
            RoadClass::Highway,
            RoadClass::Connector,
            RoadClass::Bridge,
            RoadClass::Ramp,
            RoadClass::Access,
            RoadClass::Stub,
            RoadClass::CitySpur,
            RoadClass::GreatWorksAccess,
        ] {
            assert_eq!(RoadClass::from_symbol(class.as_str()), Some(class));
            assert_eq!(class.entry().symbol, class.as_str());
            assert_eq!(class.entry_id(), class.entry().entry_id);
        }
        for class in [
            RailClass::RailA,
            RailClass::RailB,
            RailClass::RailC,
            RailClass::RailD,
        ] {
            assert_eq!(RailClass::from_symbol(class.as_str()), Some(class));
            assert_eq!(class.entry().mode, TransportMode::Rail);
            assert_eq!(class.entry().symbol, class.as_str());
        }
        for class in [WaterClass::WaterA, WaterClass::WaterB, WaterClass::WaterC] {
            assert_eq!(WaterClass::from_symbol(class.as_str()), Some(class));
            assert_eq!(class.entry().mode, TransportMode::Water);
            assert_eq!(class.entry().symbol, class.as_str());
        }
    }

    #[test]
    fn entry_table_pins_retail_roles_open_scp_names_and_counts() {
        let expected: [(&str, &str, u32, Option<&str>); 15] = [
            ("highway", "highway_ground", 9, Some("HIGHWAY_GROUND")),
            ("connector", "legacy alias of highway_ground", 0, None),
            ("bridge", "highway_bridge", 2, Some("HIGHWAY_BRIDGE")),
            ("ramp", "connector_ramp", 4, None),
            ("access", "access_piece", 8, None),
            ("stub", "connection_stub_128m", 3, Some("INTERNAL")),
            ("city-spur", "city_entry_spur_region", 1, Some("CITY_ROAD")),
            ("great-works-access", "greatworks_access_spur", 1, None),
            ("rail-a", "rail_a", 11, Some("RAIL_GROUND")),
            ("rail-b", "rail_b", 12, Some("RAIL_BRIDGE")),
            ("rail-c", "rail_c", 6, Some("RAIL_TUNNEL")),
            ("rail-d", "rail_extra_5509", 7, Some("RAIL_TRESTLE")),
            ("water-a", "water_a", 10, Some("SHIPPING_SHORE")),
            ("water-b", "water_b", 4, Some("SHIPPING_MAIN")),
            ("water-c", "water_extra_B6D3", 3, None),
        ];
        assert_eq!(TRANSPORT_ENTRIES.len(), expected.len());
        for (entry, (symbol, retail_role, count, open_scp_name)) in
            TRANSPORT_ENTRIES.iter().zip(expected)
        {
            assert_eq!(entry.symbol, symbol);
            assert_eq!(entry.retail_role, retail_role, "{symbol} retail role");
            assert_eq!(entry.confluence69_paths, count, "{symbol} count");
            assert_eq!(entry.open_scp_name, open_scp_name, "{symbol} OpenSCP name");
        }
    }

    #[test]
    fn portal_attachable_predicate_is_single_owner_and_class_consistent() {
        assert_eq!(
            PORTAL_ATTACHABLE_ENTRIES,
            [
                0x017A_430A,
                0x4CB8_F48E,
                0xF77C_ACD0,
                0x7BCA_0112,
                0x5203_387D,
            ]
        );
        for class in [
            RoadClass::Highway,
            RoadClass::Connector,
            RoadClass::Bridge,
            RoadClass::Ramp,
            RoadClass::Stub,
        ] {
            assert!(class.is_portal_attachable(), "{class:?}");
            assert!(is_portal_attachable_entry(class.entry_id()), "{class:?}");
        }
        for class in [
            RoadClass::Access,
            RoadClass::CitySpur,
            RoadClass::GreatWorksAccess,
        ] {
            assert!(!class.is_portal_attachable(), "{class:?}");
            assert!(!is_portal_attachable_entry(class.entry_id()), "{class:?}");
        }
        for entry in TRANSPORT_ENTRIES {
            if entry.mode != TransportMode::Road {
                assert!(!is_portal_attachable_entry(entry.entry_id));
            }
        }
        // The unlisted highway tunnel is attachable upstream even though it has no authoring class.
        assert!(is_portal_attachable_entry(0xF77C_ACD0));
        assert!(!is_portal_attachable_entry(0xDEAD_BEEF));
    }
}
