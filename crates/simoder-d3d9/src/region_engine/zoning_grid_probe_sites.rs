#![forbid(unsafe_code)]

//! Verified `SimCity.exe 10.3.6.0` retail anchors for the temporary `zoning-grid-probe` counters.
//!
//! Compiled only with the `zoning-grid-probe` feature, which is off in every release profile. The
//! anchors below pin the retail semantics the probe reports to one build: an oversized parcel is
//! the `cZoningGrid::AddOrUpdateParcel` branch taken when either AABB span exceeds the grid cell
//! size `[cZoningGrid + 0x718]`, and the unplaced parcel goes into `mUnplacedParcels` at
//! `[cZoningGrid + 0x6E4]`.
//!
//! Every anchor is a **verified-only** retail window: the region-engine hook installer
//! (`region_engine::hooks`, x86 host builds) resolves it through the same build-pinned
//! [`TargetProfile::pinned_hint`](crate::hooks::TargetProfile::pinned_hint) resolver the bootstrap
//! patches use and refuses to install the probe on any mismatch, but it never writes these bytes.
//! The release bootstrap batch therefore stays exactly the 27 `.text` patches of the seam catalogue;
//! the probe build installs those same 27 and only verifies these sites.
//!
//! # `mUnplacedParcels` layout at `[cZoningGrid + 0x6E4]`
//!
//! The retail list is the same 36-byte chunk-slot header as a grid chunk
//! ([`super::ZoningChunkSlot`]): the first vector at `+0x00`/`+0x04`/`+0x08`, the element count at
//! `+0x10`, and the second vector at `+0x14`/`+0x18`/`+0x1C`. Recovered for this build:
//!
//! | Field | `cZoningGrid` offset | Verified at |
//! | --- | --- | --- |
//! | slot header (`mUnplacedParcels`) | `+0x6E4` | `0x0046_0911` (`Init` zeroes `+0x6E4`/`+0x6E8`/`+0x6EC`) |
//! | element count | `+0x6F4` | `0x0046_0923` (`Init` zeroes it) |
//! | element vector `begin` | `+0x6F8` | `0x0046_057B` (free path reads it) |
//!
//! Unlike a grid chunk, whose element vector holds `0x28`-byte [`super::zoning_grid::ZoningSlotRecord`]
//! raster records, the unplaced element vector stores the `u32` retail parcel element id (the same
//! `cLotParcel + 0x10` value a chunk record carries at `+0x00`) at a 4-byte stride
//! (`0x0086_20E0` stores the id through `[edx + slot*4]`). The external
//! [`super::ExternalZoningGrid`] mirrors the list as a Rust-owned record store, so the probe's
//! `unplaced_now` counts records: the same element count retail keeps at `+0x6F4`.
//!
//! # Anchored sites
//!
//! | Anchor | RVA | Retail meaning |
//! | --- | --- | --- |
//! | `oversized-threshold` | `0x0046_1751` | `movss xmm1, [edx+718h]` — the cell-size threshold |
//! | `oversized-branch-x` | `0x0046_1760` | `ja 0x0086_2098` when `maxX - minX > cell` |
//! | `oversized-branch-z` | `0x0046_176D` | `ja 0x0086_2098` when `maxZ - minZ > cell` |
//! | `oversized-target` | `0x0046_2098` | the oversized branch: `cmp [parcel+44h], 0` before re-inserting |
//! | `unplaced-list-insert` | `0x0046_20B1` | `add esi, 6E4h` — the unplaced list an oversized parcel is inserted into |
//! | `unplaced-insert-alloc` | `0x0046_20BD` | `call 0x0062_3280` — the insert slot allocation |
//! | `unplaced-list-init` | `0x0046_0911` | `Init` zeroes the `mUnplacedParcels` header |
//! | `unplaced-count-init` | `0x0046_0923` | `Init` zeroes the element count at `+0x6F4` |
//! | `unplaced-remove-free` | `0x0046_0588` | `RemoveParcel` frees the unplaced slot (`add ecx, 6E4h`) |
//! | `unplaced-parcel-query-free` | `0x0046_2520` | `ParcelQuery` frees the unplaced slot the same way |
//!
//! The checked-in fixture `tests/fixtures/simcity-10.3.6.0-probe-slices.txt` carries the exact
//! live-image window of every anchor and is asserted byte-for-byte by `tests/region_engine.rs`, so a
//! drifted RVA or prefix fails offline instead of only at deploy time.

/// One verified retail site the `zoning-grid-probe` counters are anchored to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoningProbeAnchor {
    /// Stable lowercase label used in the loader log and as the fixture record name.
    pub name: &'static str,
    /// Module-relative RVA (`absolute VA - 0x00400000`), the coordinate the hook resolver checks.
    pub rva: u32,
    /// Verified `10.3.6.0` instruction prefix at `image_base + rva`.
    pub prefix: &'static [u8],
    /// Module-relative target RVA when `prefix` starts with a direct `0F 8x rel32` or `E8 rel32`.
    pub target_rva: Option<u32>,
}

impl ZoningProbeAnchor {
    /// Derive the direct-branch target RVA encoded in [`Self::prefix`], if it starts with one.
    ///
    /// Handles the only two shapes the catalogue uses: a near conditional branch
    /// (`0F 8x rel32`, six bytes) and a near call (`E8 rel32`, five bytes). Any other prefix yields
    /// `None`; a truncated prefix also yields `None` instead of a guessed target.
    pub fn encoded_target_rva(self) -> Option<u32> {
        let (displacement, next_instruction) = if self.prefix.len() >= 2
            && self.prefix[0] == 0x0F
            && self.prefix[1] & 0xF0 == 0x80
        {
            (2usize, 6u32)
        } else if self.prefix.first() == Some(&0xE8) {
            (1usize, 5u32)
        } else {
            return None;
        };
        let bytes = self.prefix.get(displacement..displacement + 4)?;
        let displacement = i32::from_le_bytes(bytes.try_into().ok()?);
        Some(
            self.rva
                .wrapping_add(next_instruction)
                .wrapping_add(displacement as u32),
        )
    }
}

/// `cZoningGrid` offset of the `mUnplacedParcels` chunk-slot header (`add esi, 6E4h`).
pub const UNPLACED_LIST_OFFSET: usize = 0x6E4;

/// `cZoningGrid` offset of the `mUnplacedParcels` element count (`Init` zeroes it).
pub const UNPLACED_LIST_COUNT_OFFSET: usize = 0x6F4;

/// `cZoningGrid` offset of the `mUnplacedParcels` element-vector `begin` (4-byte retail element ids).
pub const UNPLACED_LIST_ELEMENTS_OFFSET: usize = 0x6F8;

/// Module-relative RVA of the unplaced slot allocator the oversized insert calls
/// (`0x0062_3280` live VA = RVA `0x0022_3280`, the shared chunk-slot allocator).
pub const UNPLACED_SLOT_ALLOC_RVA: u32 = 0x0022_3280;

/// Every verified retail anchor of the temporary unplaced-parcel counters.
pub const ZONING_GRID_PROBE_ANCHORS: &[ZoningProbeAnchor] = &[
    ZoningProbeAnchor {
        name: "unplaced-threshold",
        rva: 0x0046_1751,
        prefix: &[0xF3, 0x0F, 0x10, 0x8A, 0x18, 0x07, 0x00, 0x00],
        target_rva: None,
    },
    ZoningProbeAnchor {
        name: "unplaced-oversized-x",
        rva: 0x0046_1760,
        prefix: &[0x0F, 0x87, 0x32, 0x09, 0x00, 0x00],
        target_rva: Some(0x0046_2098),
    },
    ZoningProbeAnchor {
        name: "unplaced-oversized-z",
        rva: 0x0046_176D,
        prefix: &[0x0F, 0x87, 0x25, 0x09, 0x00, 0x00],
        target_rva: Some(0x0046_2098),
    },
    ZoningProbeAnchor {
        name: "unplaced-target",
        rva: 0x0046_2098,
        prefix: &[0x83, 0x7B, 0x44, 0x00, 0x7C, 0x08],
        target_rva: None,
    },
    ZoningProbeAnchor {
        name: "unplaced-list-insert",
        rva: 0x0046_20B1,
        prefix: &[0x8B, 0x74, 0x24, 0x1C, 0x81, 0xC6, 0xE4, 0x06, 0x00, 0x00],
        target_rva: None,
    },
    ZoningProbeAnchor {
        name: "unplaced-insert-alloc",
        rva: 0x0046_20BD,
        prefix: &[0xE8, 0xBE, 0x11, 0xDC, 0xFF],
        target_rva: Some(UNPLACED_SLOT_ALLOC_RVA),
    },
    ZoningProbeAnchor {
        name: "unplaced-list-init",
        rva: 0x0046_0911,
        prefix: &[0x89, 0x86, 0xE4, 0x06, 0x00, 0x00],
        target_rva: None,
    },
    ZoningProbeAnchor {
        name: "unplaced-count-init",
        rva: 0x0046_0923,
        prefix: &[0x89, 0x86, 0xF4, 0x06, 0x00, 0x00],
        target_rva: None,
    },
    ZoningProbeAnchor {
        name: "unplaced-remove-free",
        rva: 0x0046_0588,
        prefix: &[0x81, 0xC1, 0xE4, 0x06, 0x00, 0x00],
        target_rva: None,
    },
    ZoningProbeAnchor {
        name: "unplaced-parcel-query-free",
        rva: 0x0046_2520,
        prefix: &[0x81, 0xC1, 0xE4, 0x06, 0x00, 0x00],
        target_rva: None,
    },
];

#[cfg(test)]
mod tests {
    use super::{
        UNPLACED_LIST_COUNT_OFFSET, UNPLACED_LIST_ELEMENTS_OFFSET, UNPLACED_LIST_OFFSET,
        UNPLACED_SLOT_ALLOC_RVA, ZONING_GRID_PROBE_ANCHORS,
    };

    /// The recovered `mUnplacedParcels` field offsets are the layout the retail anchors encode:
    /// the slot header starts at the end of the inline `49 × 36 = 0x6E4`-byte chunk array, the
    /// element count is `+0x10`, and the element vector `begin` is `+0x14`.
    #[test]
    fn unplaced_offsets_match_the_retail_chunk_slot_layout() {
        const CHUNK_SLOT_BYTES: usize = 36;
        const INLINE_CHUNK_COUNT: usize = 49;
        assert_eq!(UNPLACED_LIST_OFFSET, CHUNK_SLOT_BYTES * INLINE_CHUNK_COUNT);
        assert_eq!(UNPLACED_LIST_COUNT_OFFSET, UNPLACED_LIST_OFFSET + 0x10);
        assert_eq!(UNPLACED_LIST_ELEMENTS_OFFSET, UNPLACED_LIST_OFFSET + 0x14);
    }

    /// Every anchor has a unique label, a non-empty prefix inside the retail image window, and a
    /// branch/call target that decodes from its own prefix.
    #[test]
    fn every_anchor_is_unique_and_self_consistent() {
        let mut seen = std::collections::BTreeSet::new();
        for anchor in ZONING_GRID_PROBE_ANCHORS {
            assert!(seen.insert(anchor.name), "duplicate anchor {}", anchor.name);
            assert!(!anchor.prefix.is_empty(), "{}: empty prefix", anchor.name);
            const IMAGE_LEN: u32 = 0x00C6_E000;
            assert!(
                anchor.rva + anchor.prefix.len() as u32 <= IMAGE_LEN,
                "{}: prefix outside the verified image",
                anchor.name
            );
            if let Some(target_rva) = anchor.target_rva {
                assert_eq!(
                    anchor.encoded_target_rva(),
                    Some(target_rva),
                    "{}: encoded target disagrees with the authored target",
                    anchor.name
                );
            }
        }
        assert_eq!(ZONING_GRID_PROBE_ANCHORS.len(), 10);
    }

    /// The two oversized comparisons jump to the anchored oversized branch, and the insert
    /// allocator is the shared chunk-slot allocator `0x0022_3280`.
    #[test]
    fn oversized_branches_and_allocation_target_the_recovered_sites() {
        let branch = ZONING_GRID_PROBE_ANCHORS
            .iter()
            .find(|anchor| anchor.name == "unplaced-target")
            .expect("oversized branch anchor")
            .rva;
        for name in ["unplaced-oversized-x", "unplaced-oversized-z"] {
            let anchor = ZONING_GRID_PROBE_ANCHORS
                .iter()
                .find(|anchor| anchor.name == name)
                .expect("oversized comparison anchor");
            assert_eq!(anchor.target_rva, Some(branch), "{name}: branch target");
            assert_eq!(anchor.encoded_target_rva(), Some(branch), "{name}: rel32");
        }
        let alloc = ZONING_GRID_PROBE_ANCHORS
            .iter()
            .find(|anchor| anchor.name == "unplaced-insert-alloc")
            .expect("insert allocation anchor");
        assert_eq!(alloc.target_rva, Some(UNPLACED_SLOT_ALLOC_RVA));
    }

    /// Only a direct `0F 8x rel32` or `E8 rel32` prefix has an encoded target; a data read or a
    /// truncated branch yields `None` rather than a guessed address.
    #[test]
    fn encoded_target_is_only_derived_for_direct_control_flow() {
        let mut anchor = ZONING_GRID_PROBE_ANCHORS[0];
        assert_eq!(anchor.rva, 0x0046_1751);
        assert_eq!(anchor.encoded_target_rva(), None);
        anchor.prefix = &[0x0F, 0x87];
        assert_eq!(anchor.encoded_target_rva(), None);
        anchor.prefix = &[0xE8];
        assert_eq!(anchor.encoded_target_rva(), None);
    }
}
