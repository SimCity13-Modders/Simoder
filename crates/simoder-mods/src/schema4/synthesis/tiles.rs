#![forbid(unsafe_code)]

//! Schema 4 pinned region F0 tile family.
//!
//! The retail region height field is a fixed `4096 × 4096` u16 field (`8 m/px`, row-major) stored
//! as a 341-tile pyramid of `256 × 256` F0 tiles (`0x03E421F0`) in the region group. This module
//! encodes a field into exactly those tiles; it is the first native payload encoding pinned by
//! evidence rather than guessed.
//!
//! # Anchors
//!
//! - OpenSCP `crates/sc-properties/src/region_write.rs`: `REGION_FIELD_PX = 4096`, `TILE_PX = 256`,
//!   `PYRAMID_LEVELS = 5`, `TILES_PER_REGION = 341`, `TILE_BYTES = 20 + 256² × 2`; `downsample2`
//!   (2×2 box `sum / 4` truncation), `level_fields`, `tile_payload`, `encode_tile` (20-byte header
//!   `[0, 256, 256, 7, 131072]` BE + 256² u16 LE), and the coarse-instance formula
//!   `SHARED_TILE_GRID[y][x] ^ (4 - level)` with mip0 = `SHARED_TILE_GRID[y][x]` (`retail_ids`).
//! - OpenSCP `crates/sc-properties/src/region_map.rs`: `SHARED_TILE_GRID` (the game-wide mip0 tile
//!   layout, 16×16 instances).
//! - Shipped `superflat.package`: 341 `03E421F0:6BEC5DFF:*` entries, all with header
//!   `00000000 00000100 00000100 00000007 00020000`; all 341 tile bodies are the flat `5696`
//!   (`0x1640`) field (value 5696 = `-870 m` water/plain level, `(z + 1024) × 32`). Anchors below
//!   record the shipped sets/digests so the encoder is checked against the real package, not only
//!   against itself:
//!   - [`F0_INSTANCE_SET_DIGEST`] = SHA-256 over sorted `"{instance:08X}\n"` of the shipped 341 F0
//!     instances;
//!   - [`F0_FLAT_5696_TILE_DIGEST`] = SHA-256 of the shipped flat `5696` tile bytes;
//!   - [`ED_INSTANCE_SET_DIGEST`] = SHA-256 over the shipped 341 ED instances (open encoding, see
//!     below).
//!
//! # City F0 payload (`03E421F0 : city_env : 8238C400` for the shipped single city)
//!
//! [`city_f0_payload`] encodes a decoded `height.raster` field (8 km → `1024²`) as the
//! shipped city F0 entry: 20-byte header `[0, class, class, 7, class² × 2]` BE + `class²` u16 LE
//! words ([`city_f0_header`]). The flat `5696` 1024² field reproduces the shipped entry
//! byte-for-byte ([`CITY_F0_FLAT_5696_DIGEST`]).
//!
//! # Region `terrain.raster` (decision)
//!
//! The region-scale `terrain.raster` is the fixed `4096²` L16 field (the retail region F0 pyramid);
//! the class ladder applies to city rasters only. `plan_region` decodes the field and emits the
//! 341 F0 tiles (`EntryRole::RegionTerrain { instance, level, x, y }`) in the region group.
//!
//! # ED tiles (`0x03E421ED`)
//!
//! 341 separate instances: 20-byte header `[0, 128, 128, 2, 65536]` BE + 128² × **u32** LE
//! (65,556 bytes); OpenSCP `region_map.rs` describes the lanes as `b0 = groundwater`,
//! `b1 = forest`, `b2 = soil`. Authored `regions/<r>/eco.png` (fixed `2048²` RGB8 field) is encoded
//! by [`ed_tiles_from_field`]; absent eco keeps the shipped donor flat `0x00FF00FF` payload.

use std::fmt;

use thiserror::Error;

use crate::schema4::MAX_RASTER_WORD;
use crate::schema4::cache::sha256_hex;
use crate::schema4::raster::REGION_TERRAIN_FIELD_PX;

/// Region height-field side in pixels (`4096`; `8 m/px` over a `32 km` field).
pub const REGION_FIELD_PX: usize = REGION_TERRAIN_FIELD_PX as usize;

/// One F0 tile side in pixels (`256`).
pub const TILE_PX: usize = 256;

/// Number of pyramid levels: level 0 = root (1 tile, `256²` field) … level 4 = mip0 (16×16 tiles,
/// `4096²` field).
pub const PYRAMID_LEVELS: usize = 5;

/// Tiles per region: `1 + 4 + 16 + 64 + 256 = 341`.
pub const TILES_PER_REGION: usize = 341;

/// Encoded F0 tile size in bytes: 20-byte header + `256²` u16 LE words.
pub const F0_TILE_BYTES: usize = 20 + TILE_PX * TILE_PX * 2;

/// F0 tile header observed on all 341 shipped tiles: BE `[0, 256, 256, 7, 131072]`.
pub const F0_TILE_HEADER: [u8; 20] = [
    0, 0, 0, 0, // reserved / flags
    0, 0, 1, 0, // width 256
    0, 0, 1, 0, // height 256
    0, 0, 0, 7, // format 7 (L16)
    0, 2, 0, 0, // declared decompressed payload size 131072
];

/// Encoded ED tile size in bytes: 20-byte header + `128²` u32 LE words (`0x03E421ED`, open).
pub const ED_TILE_BYTES: usize = 20 + 128 * 128 * 4;

/// SHA-256 over sorted `"{instance:08X}\n"` of the shipped 341 F0 tile instances.
pub const F0_INSTANCE_SET_DIGEST: &str =
    "94168aff11f986cd9c51085afbb8dd3d126e9cc2ae14d4c8b05086408acb1ac5";

/// SHA-256 of the shipped flat `5696` F0 tile bytes (header + `256²` × `0x1640` LE).
pub const F0_FLAT_5696_TILE_DIGEST: &str =
    "2ccdf5516ba0a2016b8b8bb6493fb0a05e3dd4f45d60175e4f5b05c7e166d2a3";

/// SHA-256 over sorted `"{instance:08X}\n"` of the shipped 341 ED tile instances (open encoding).
pub const ED_INSTANCE_SET_DIGEST: &str =
    "c75abf227f643c34b3a7e5316f6a456c53c51b4778ed84397f99f53126599983";

/// SHA-256 of the shipped flat-`5696` city F0 entry (`03E421F0:E11F2425:8238C400`, 2,097,172 B).
pub const CITY_F0_FLAT_5696_DIGEST: &str =
    "a54ce76aeff96a6c007eaaab8067927ac99d6f23e0aef2d7bb53d92b6b5fd6f6";

/// Shipped city F0 class in pixels (`1024` for the 8 km city; the class ladder).
pub const CITY_F0_ANCHOR_CLASS_PX: u32 = 1024;

/// Game-wide mip0 F0 tile layout (`SHARED_TILE_GRID[y][x]`), from OpenSCP `region_map.rs`.
///
/// Coarse pyramid levels use `SHARED_TILE_GRID[y][x] ^ (4 - level)` for `(x, y)` in `0..2^level`;
/// the shipped 341 F0 instance set is reproduced exactly by this layout ([`f0_instances`]).
pub const SHARED_TILE_GRID: [[u32; 16]; 16] = [
    [
        0x7ADCBE8C, 0x5D292B9B, 0xA7C1AE16, 0x1E279CE5, 0xA12CF3A0, 0x6854893F, 0xF92D745A,
        0x5A72E609, 0xED4A03E4, 0x453A7813, 0x2103B675, 0x57D87926, 0x834E206B, 0x04BDD09C,
        0x82FD4959, 0x9BE696EA,
    ],
    [
        0x4766E36B, 0xF9197D3C, 0x25152B55, 0x7BB03F26, 0x1C7CC92F, 0xC605CDF0, 0x410980D9,
        0xABB3C34A, 0xE8112423, 0x4A192C94, 0xA3B03936, 0xFA4FD6E5, 0xB6C3FB8C, 0x52AF89FB,
        0x3B213CDA, 0x315904A9,
    ],
    [
        0xAD4DAB7A, 0x435C67E9, 0xAB991ED8, 0xD2EF6037, 0x38CB831E, 0x4C37186D, 0xDA61A76C,
        0x5E21B4BB, 0xADFF3472, 0x77AB6481, 0xA98C6847, 0xAF4678E8, 0x47307D79, 0xB98CBA8A,
        0xD53C07CB, 0x9F0FEAFC,
    ],
    [
        0x0B494079, 0xADE8672A, 0xC3BEF927, 0xD31E3EE8, 0x51C249DD, 0x1AEB98AE, 0x93483F4B,
        0xC82B5F5C, 0xE2133BD1, 0x466A5E62, 0x91668E78, 0xAF179A37, 0xE934E87A, 0x517B2449,
        0x1C556FEC, 0x1C6DE15B,
    ],
    [
        0x710404B8, 0xC4AF6B77, 0xEB0FF21A, 0x6D637AA9, 0x73BBA1B4, 0xB7E1AB83, 0x89A1B256,
        0x0B370845, 0x0C566190, 0x3AE0830F, 0x2BAD5D39, 0xB41946EA, 0xC78B8487, 0xB4BB7F88,
        0x48E8F815, 0x3FA5C926,
    ],
    [
        0x8BA44787, 0xA9159928, 0x45DE5A99, 0xD7F10CEA, 0x3F70AFB3, 0xA3CC4344, 0x06F52F95,
        0x551A8B06, 0xC4C4A55F, 0xBD164480, 0xE6FCEA3A, 0x498BB4A9, 0xACEB41B8, 0xE6734757,
        0xCB957AD6, 0xE21D26E5,
    ],
    [
        0x59890776, 0x3C252625, 0xCEBE8E2C, 0x5878575B, 0x59ED4A82, 0x8275F331, 0x8AFD2718,
        0xAC59AC17, 0x780E784E, 0x2A9A3E3D, 0x8117B52B, 0xB7429AFC, 0x1047C5B5, 0x8F342646,
        0x00DDE7E7, 0x9713C8E8,
    ],
    [
        0xD46088B5, 0x6D6EB766, 0x6BDC750B, 0xDB1A60FC, 0x5BC213A1, 0x67AEA052, 0xBEEA1F67,
        0xA6E0F548, 0x9287AC0D, 0x3E954BFE, 0xDE50A54C, 0x34A0915B, 0x95704476, 0x2E7CC485,
        0xCCF0EF98, 0x96E4EA37,
    ],
    [
        0xA6040CC4, 0xA1677C33, 0x6E8AC84E, 0x9834631D, 0x471ECCA8, 0x896C7E07, 0x9FA6AAB2,
        0xBEB168C1, 0xD8423E2C, 0xEADE327B, 0x9B107CAD, 0x58EB6D5E, 0xF600B203, 0xB1EA8414,
        0xF9E8EF91, 0x9093FEC2,
    ],
    [
        0xBA197503, 0xD5B26E34, 0x8903FC0D, 0x7CC3335E, 0x62B89EF7, 0x6ECC3B38, 0xB7F52711,
        0xB9AF73A2, 0x7560250B, 0x9CEC791C, 0x8098DBEE, 0x745C9D1D, 0xE1EB49C4, 0xAD0BCF93,
        0xE19A7332, 0xABB57CE1,
    ],
    [
        0x02C34549, 0xB0401F16, 0x54AABA9B, 0x96187398, 0xBAAD9CED, 0xDD7B162A, 0x9D5F5BEF,
        0xD28C5F4C, 0xBEBE1F21, 0x0409E9AE, 0x40CFF468, 0xEF8E39AB, 0xDB206CE6, 0x2521DD59,
        0x62993C9C, 0x0D7354FF,
    ],
    [
        0x6AD4DB8A, 0x2D939C55, 0xF09B0C3C, 0xCA056BE7, 0x89621D2E, 0x72EF16E9, 0x1F96B060,
        0x75536F2B, 0xBCE95602, 0x3555696D, 0x40A115B7, 0x4CC729CC, 0xA9D6DBA5, 0xDD45D0DA,
        0xB08AF5FB, 0x5830AAB0,
    ],
    [
        0x03F7AAFB, 0xB4178FD8, 0x3ADDF6E9, 0x94BCFED6, 0xD6CB0DBF, 0x28AC2C3C, 0x8D19169D,
        0xDB38A43A, 0xA26CBB33, 0xAF241EF0, 0xE961F4A6, 0x9A23E1B9, 0x16C74EA8, 0x77609BCB,
        0x1768268A, 0xF154512D,
    ],
    [
        0xB605F19C, 0xCC3D6A27, 0xA569F62A, 0x12107C15, 0x347C5270, 0x8CBBDA9B, 0x71A7E6DE,
        0x1FE91739, 0xD6B7AD34, 0x5172DA3F, 0x8BD95265, 0x55736EBA, 0x326120F7, 0xBE7A03EC,
        0xAF569049, 0xD6DCB06E,
    ],
    [
        0xDFC4E585, 0xF38E631A, 0xBC30FA77, 0xE57CF3EC, 0xF0EC77B1, 0x9D016666, 0xBDD8D973,
        0x85A24878, 0xB4BE555D, 0x50CCF152, 0x48CC167C, 0x1802ECC7, 0x1B9A1CAA, 0xEB0D8C15,
        0x1296EB88, 0x2E456A43,
    ],
    [
        0x407C4746, 0x4E5CCB99, 0xA0972828, 0x9E638BCB, 0xD62524D2, 0x6BB7D525, 0xAC980574,
        0x9DC82247, 0x9BC78E9E, 0x6B944431, 0xC62A0CDB, 0xFFDD12F8, 0xB10E1D69, 0x6DBA0ED6,
        0x444EB357, 0x35F8B304,
    ],
];

/// Game-wide mip0 ED tile layout (`SHARED_ED_GRID[y][x]`), from OpenSCP `region_map.rs`.
///
/// The ED (`0x03E421ED`) pyramid uses a slot set disjoint from [`SHARED_TILE_GRID`]: coarse level
/// `l` uses `SHARED_ED_GRID[y][x] ^ (4 - l)` for `(x, y)` in `0..2^l`; the shipped 341 ED instances
/// are reproduced exactly ([`ed_instances`], [`ED_INSTANCE_SET_DIGEST`]).
pub const SHARED_ED_GRID: [[u32; 16]; 16] = [
    [
        0x10E6E1C4, 0x2B24E7F3, 0x59C694CE, 0xE1565E3D, 0xBCEB01F8, 0xB4A77CB7, 0xC687B712,
        0x7EF138C1, 0x911DC76C, 0xC3323BFB, 0xFF77750D, 0x6AD8691E, 0xB6408203, 0x9D265094,
        0x8FC7C111, 0xB7769EA2,
    ],
    [
        0x24FC4A03, 0x19E413F4, 0x743FC88D, 0xF5516BFE, 0xD510DBC7, 0xB4D65B68, 0xDED633F1,
        0x79EF43A2, 0x4A045F4B, 0x7540829C, 0xE4FE414E, 0x83CF2FDD, 0xA22B19C4, 0x98479C13,
        0x777944B2, 0xBC7893C1,
    ],
    [
        0xD4C93ED2, 0x49F0B4E1, 0xEE0E7E10, 0xF19CA30F, 0xCF34ACB6, 0xFFDFB965, 0x02A6ED04,
        0x7644F453, 0xAFE9945A, 0xC1FDD649, 0x31B46E5F, 0xD339D9A0, 0x80D4C9B1, 0x99778262,
        0xC204BA63, 0xB8A970D4,
    ],
    [
        0xEF9091B1, 0x2ECF36C2, 0xA67CC1DF, 0x73D26480, 0x4C8829F5, 0x5D685BA6, 0xFAF3A443,
        0x7B2215D4, 0xF7C5A0D9, 0x2A0F6C8A, 0x79462A90, 0x4E89AF2F, 0x660D76D2, 0xCAB88881,
        0xC9B67024, 0xB3CC4F53,
    ],
    [
        0x33206C70, 0x0AAB6A6F, 0x8FB750F2, 0x2E678481, 0x09D518CC, 0x3A3073DB, 0xA38AEA6E,
        0x5BA3277D, 0x41B94718, 0x56F5F957, 0x4F0304D1, 0x8BFA3082, 0x66B35FBF, 0x10236880,
        0x6C79AF4D, 0x679B5D3E,
    ],
    [
        0xD56F27BF, 0x8CE2BEE0, 0xC3CB5851, 0xFD267E62, 0xAC9C28AB, 0xBCD27D7C, 0xBE028B2D,
        0x2A14023E, 0x75A63F67, 0x253E3188, 0x1AEEFD72, 0x8DCEF9A1, 0xC464A470, 0x8DEDA70F,
        0x547AE48E, 0x992A827D,
    ],
    [
        0x8806372E, 0xFA65251D, 0xCF022064, 0xFBF69813, 0x12815DBA, 0x4F1B9729, 0x24DEE4B0,
        0x265F394F, 0x405DD256, 0x9EFF7685, 0x5500ED23, 0xA5C887B4, 0x4A95EEED, 0x91A26FFE,
        0x8BC5DF9F, 0xE896BEC0,
    ],
    [
        0xB951B6ED, 0xDEF3F55E, 0xC9C940A3, 0x00D54C94, 0x5731D0B9, 0xB9A9296A, 0xDA218EFF,
        0xAB0F63C0, 0xBDB14F95, 0xFFB6D846, 0x5A39CCE4, 0x717D95B3, 0x194A6F2E, 0x7DA7623D,
        0xD5D071D0, 0x63E6944F,
    ],
    [
        0xE5BF938C, 0xBAA9195B, 0x92FD7A96, 0x7D678D05, 0x2D7149B0, 0x8A32C4EF, 0x09EEF8BA,
        0x1AB2B609, 0xA89FF624, 0x1D8E8193, 0x9B88A455, 0x3D84D0E6, 0x438DF06B, 0xEFF99D1C,
        0x18DC1AD9, 0xA97AEE4A,
    ],
    [
        0xB249B86B, 0x3D4B22FC, 0x1050F7D5, 0xDE1EEEC6, 0xE2B3F3FF, 0x0C6A1960, 0x4E9F6BB9,
        0x6BF3934A, 0xA0EE4063, 0x226D3614, 0x1E352716, 0x0C3B3FA5, 0x7703CB8C, 0x3DEB567B,
        0xD1000E5A, 0x583A1109,
    ],
    [
        0xFBA7B201, 0xE9F4590E, 0x8424D7B3, 0x65E03EF0, 0x427FC1C5, 0xF90B1DE2, 0x7F5114A7,
        0x94306884, 0x19044E29, 0x18C39876, 0x9252EA40, 0x58651603, 0xC8B3D51E, 0x87495011,
        0xA5A4C194, 0x46D3EC77,
    ],
    [
        0xCA66ABE2, 0x01F323CD, 0xB86FC9B4, 0x082EFA3F, 0x8C634486, 0x2A4C2401, 0x672B3A58,
        0x8C7D1FC3, 0x8391E06A, 0x939B19B5, 0x0DA2BFCF, 0x444FADC4, 0xE1AA9BDD, 0x6EFAD3B2,
        0xA0C60D13, 0x2B3A1A28,
    ],
    [
        0xC936C593, 0x6B49E650, 0xA0763BA1, 0xBAC609AE, 0xE3A26597, 0xFCB9EC14, 0xE0A746D5,
        0x58113292, 0x04192ADB, 0x303E95B8, 0x115788BE, 0x22F95DB1, 0x311545A0, 0xB9864963,
        0xA1F5F362, 0xBE49A725,
    ],
    [
        0xCE157A14, 0x213F541F, 0x9EA17282, 0xEC11896D, 0xDE29AEC8, 0xF7DB3793, 0x6353C996,
        0x705FAF71, 0x86BB347C, 0x4ADED887, 0x42E6ADFD, 0x08320AD2, 0xAC651B2F, 0xC137FF24,
        0xD336F981, 0xEF933866,
    ],
    [
        0xAE968BBD, 0x0CF2B932, 0x6130F12F, 0x43A6B444, 0x91BB9F89, 0xF1360B7E, 0x276E908B,
        0xB6686030, 0xC9C87065, 0x6C883C7A, 0x62659C54, 0x08D7F3BF, 0xE9D59C82, 0x63FB3E4D,
        0x18A1D980, 0xDF4DAC9B,
    ],
    [
        0xC291997E, 0x25413591, 0xE5E11BA0, 0x57BC1C83, 0xE2FC7CCA, 0xDD3AFDBD, 0x8A50A9AC,
        0x6BAB0A7F, 0x275112A6, 0xCA83D179, 0x5D887AD3, 0x66893870, 0xEBAA65A1, 0x4BFC738E,
        0x966C180F, 0x7B3DFE3C,
    ],
];

/// Shipped ED tile header (`0x03E421ED`): BE `[0, 128, 128, 2, 65536]` (128² × u32 LE body).
pub const ED_TILE_HEADER: [u8; 20] = [
    0, 0, 0, 0, // reserved / flags
    0, 0, 0, 128, // width 128
    0, 0, 0, 128, // height 128
    0, 0, 0, 2, // format 2 (A8R8G8B8 ground-field lanes: b0 groundwater, b1 forest, b2 soil)
    0, 1, 0, 0, // declared decompressed payload size 65536
];

/// The one u32 LE word every shipped ED tile body repeats (`0x00FF00FF` = A8R8G8B8: R=soil 255,
/// G=forest 0, B=groundwater 255; memory bytes b0=groundwater 255, b1=forest 0, b2=soil 255).
///
/// All 341 shipped ED tiles share this single donor payload (per-tile SHA-256
/// [`ED_TILE_DONOR_SHA256`]); it is the default when no `eco.png` is authored. Authored eco fields
/// use the same lane mapping: [`eco_word`] maps RGB8 (`r=soil`, `g=forest`, `b=groundwater`) to an
/// A8R8G8B8 word (`A=0`).
pub const ED_TILE_DONOR_WORD: u32 = 0x00FF_00FF;

/// Fixed side of the region EcoData (ED) field in words/pixels: `SHARED_ED_GRID` is 16×16 mip0
/// tiles × 128² words = `2048²` (4 m/px at the 8 km region; fixed for every region extent, like
/// the fixed 4096² F0 field — the ED tile instance grid is fixed at 341 tiles).
pub const ED_FIELD_SIDE: u32 = 2048;

/// Number of words in the fixed ED field (`2048²`).
pub const ED_FIELD_WORDS: usize = (ED_FIELD_SIDE as usize) * (ED_FIELD_SIDE as usize);

/// Side of one ED tile body in words/pixels (`128`).
pub const ED_TILE_PX: usize = 128;

/// Map authored `eco.png` RGB8 lanes to an A8R8G8B8 ED word: `R=soil`, `G=forest/tree density`,
/// `B=groundwater`, `A=0` (shipped donor `0x00FF00FF`: R=255, G=0, B=255; flat forest
/// `0x0000FF00`: R=0, G=255, B=0). The green lane is tree density, not a grass colour: the
/// engine's grass amount comes from the soil and groundwater lanes.
pub const fn eco_word(soil: u8, forest: u8, groundwater: u8) -> u32 {
    ((soil as u32) << 16) | ((forest as u32) << 8) | (groundwater as u32)
}

/// One encoded ED tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdTile {
    /// Pyramid level (`0` = root, `4` = mip0).
    pub level: u32,
    /// Tile column within the level.
    pub x: usize,
    /// Tile row within the level.
    pub y: usize,
    /// Retail ED tile instance (`SHARED_ED_GRID[y][x]` / XOR LOD bits).
    pub instance: u32,
    /// Encoded tile bytes: [`ED_TILE_HEADER`] + `128²` A8R8G8B8 words LE ([`ED_TILE_BYTES`]).
    pub bytes: Vec<u8>,
}

impl EdTile {
    /// Decoded payload words (the `128²` u32 LE values after the 20-byte header).
    pub fn payload_words(&self) -> Vec<u32> {
        self.bytes[20..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| u32::from_le_bytes(*chunk))
            .collect()
    }
}

/// Encode one ED tile body: [`ED_TILE_HEADER`] + `128²` A8R8G8B8 words LE.
///
/// # Errors
///
/// Returns [`TileError::InvalidFieldLength`] when `words` is not `128²`.
pub fn ed_tile_bytes_from_words(words: &[u32]) -> Result<Vec<u8>, TileError> {
    if words.len() != ED_TILE_PX * ED_TILE_PX {
        return Err(TileError::InvalidFieldLength(words.len()));
    }
    let mut bytes = Vec::with_capacity(ED_TILE_BYTES);
    bytes.extend_from_slice(&ED_TILE_HEADER);
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    Ok(bytes)
}

/// 2×2 box downsample of an ED field: per-channel integer average (R/G/B; A stays 0), matching
/// the F0 mip rule (`sum / 4`).
fn downsample_ed_field(words: &[u32], width: usize) -> Vec<u32> {
    let half = width / 2;
    let mut out = vec![0_u32; half * half];
    for y in 0..half {
        for x in 0..half {
            let index = (2 * y) * width + 2 * x;
            let samples = [
                words[index],
                words[index + 1],
                words[index + width],
                words[index + width + 1],
            ];
            let mut rgb = [0_u32; 3];
            for (channel, slot) in rgb.iter_mut().enumerate() {
                let shift = 16 - channel * 8;
                let sum: u32 = samples.iter().map(|word| (word >> shift) & 0xFF).sum();
                *slot = (sum / 4) & 0xFF;
            }
            out[y * half + x] = (rgb[0] << 16) | (rgb[1] << 8) | rgb[2];
        }
    }
    out
}

/// Build the 341 ED tiles (`ed_instances()` order, mip pyramid) from a `2048²` eco field.
///
/// `field` is row-major A8R8G8B8 words ([`eco_word`] / [`ED_TILE_DONOR_WORD`]); mip0 (level 4) is
/// cut directly from the 16×16 tile grid, coarse levels are 2×2 box averages per channel. A flat
/// [`ED_TILE_DONOR_WORD`] field reproduces the shipped donor ED bytes exactly (every tile equals
/// [`ed_tile_bytes`]); a flat forest [`eco_word(0, 255, 0)`] field yields `0x0000FF00` words.
///
/// # Errors
///
/// Returns [`TileError::InvalidFieldLength`] when `field` is not [`ED_FIELD_WORDS`].
pub fn ed_tiles_from_field(field: &[u32]) -> Result<Vec<EdTile>, TileError> {
    if field.len() != ED_FIELD_WORDS {
        return Err(TileError::InvalidFieldLength(field.len()));
    }
    // Finest-first level fields: [2048², 1024², 512², 256², 128²].
    let mut finest_first = Vec::with_capacity(PYRAMID_LEVELS);
    finest_first.push(field.to_vec());
    let mut width = ED_FIELD_SIDE as usize;
    for _ in 1..PYRAMID_LEVELS {
        let previous = finest_first.last().expect("finest field");
        width /= 2;
        finest_first.push(downsample_ed_field(previous, width * 2));
    }
    finest_first.reverse();
    let mut tiles = Vec::with_capacity(TILES_PER_REGION);
    for (level, x, y, instance) in ed_instances() {
        let level_index = level as usize;
        let field_dim = (ED_FIELD_SIDE as usize) >> (PYRAMID_LEVELS - 1 - level_index);
        let mut words = vec![0_u32; ED_TILE_PX * ED_TILE_PX];
        for row in 0..ED_TILE_PX {
            let src = (y * ED_TILE_PX + row) * field_dim + x * ED_TILE_PX;
            words[row * ED_TILE_PX..(row + 1) * ED_TILE_PX]
                .copy_from_slice(&finest_first[level_index][src..src + ED_TILE_PX]);
        }
        tiles.push(EdTile {
            level,
            x,
            y,
            instance,
            bytes: ed_tile_bytes_from_words(&words)?,
        });
    }
    Ok(tiles)
}

/// SHA-256 of the shipped ED tile bytes (header + `128²` × `0x00FF00FF` LE; all 341 identical).
pub const ED_TILE_DONOR_SHA256: &str =
    "70bdf0d87f0d172d2f360ce7a52b25c1e124979584f28d9f263300c99d6e613f";

/// Encode the donor-shape ED tile: [`ED_TILE_HEADER`] + `128²` × [`ED_TILE_DONOR_WORD`] LE.
///
/// Compact reconstruction of the pinned donor asset (the 65,556-byte shipped payload is the header
/// plus one repeated word; [`ED_TILE_DONOR_SHA256`] pins the exact bytes).
pub fn ed_tile_bytes() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(ED_TILE_BYTES);
    bytes.extend_from_slice(&ED_TILE_HEADER);
    let word = ED_TILE_DONOR_WORD.to_le_bytes();
    for _ in 0..(ED_TILE_BYTES - ED_TILE_HEADER.len()) / 4 {
        bytes.extend_from_slice(&word);
    }
    bytes
}

/// ED pyramid layout: `(level, x, y, instance)` for all 341 ED tiles in level order.
///
/// Mip0 (level 4) uses [`SHARED_ED_GRID`] directly; coarse level `l` uses
/// `SHARED_ED_GRID[y][x] ^ (4 - l)` for `(x, y)` in `0..2^l` (OpenSCP `region_map.rs`
/// `ed_grid_for_region`/`region_3d.rs`). The instance set is disjoint from the F0 set and
/// reproduces the shipped ED entries ([`ED_INSTANCE_SET_DIGEST`]).
pub fn ed_instances() -> Vec<(u32, usize, usize, u32)> {
    let mut tiles = Vec::with_capacity(TILES_PER_REGION);
    for level in 0..PYRAMID_LEVELS {
        let grid_dim = 1usize << level;
        for (y, row) in SHARED_ED_GRID.iter().enumerate().take(grid_dim) {
            for (x, &base) in row.iter().enumerate().take(grid_dim) {
                let instance = if level == PYRAMID_LEVELS - 1 {
                    base
                } else {
                    base ^ (PYRAMID_LEVELS - 1 - level) as u32
                };
                tiles.push((level as u32, x, y, instance));
            }
        }
    }
    tiles
}

/// Digest of the ED instance set in the [`ED_INSTANCE_SET_DIGEST`] format.
pub fn ed_instance_set_digest() -> String {
    let mut text = String::new();
    let mut instances: Vec<u32> = ed_instances()
        .into_iter()
        .map(|(_, _, _, instance)| instance)
        .collect();
    instances.sort_unstable();
    for instance in instances {
        text.push_str(&format!("{instance:08X}\n"));
    }
    sha256_hex(text.as_bytes())
}

/// Why a region height field could not be encoded into F0 tiles.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TileError {
    /// The field is not exactly `4096 × 4096` u16 words.
    #[error("region height field must be {REGION_FIELD_PX}×{REGION_FIELD_PX} u16 words, got {0}")]
    InvalidFieldLength(usize),
    /// A raw height word is outside the authored `0..=65534` range.
    #[error("region height word[{index}] = {value} is outside the authored 0..=65534 range")]
    WordOutOfRange {
        /// Row-major word index.
        index: usize,
        /// Offending value.
        value: u16,
    },
    /// The city F0 class is not one of the supported raster classes.
    #[error("city F0 class {0} px is not one of the supported raster classes")]
    UnsupportedCityClass(u32),
    /// The city F0 word count does not match the declared class.
    #[error("city F0 field for class {class_px} px requires {class_px}² words, got {words}")]
    InvalidCityField {
        /// Declared raster class in pixels.
        class_px: u32,
        /// Supplied word count.
        words: usize,
    },
}

/// One encoded F0 tile: its pyramid position, retail instance id and bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct F0Tile {
    /// Pyramid level (`0` = root, `4` = mip0).
    pub level: u32,
    /// Tile column within the level (`0..2^level`).
    pub x: usize,
    /// Tile row within the level (`0..2^level`).
    pub y: usize,
    /// Retail F0 tile instance (`SHARED_TILE_GRID[y][x] ^ (4 - level)`, mip0 unchanged).
    pub instance: u32,
    /// Encoded tile bytes: [`F0_TILE_HEADER`] + `256²` u16 LE words ([`F0_TILE_BYTES`]).
    pub bytes: Vec<u8>,
}

impl F0Tile {
    /// Decoded payload words (the `256²` u16 LE values after the 20-byte header).
    pub fn payload_words(&self) -> Vec<u16> {
        self.bytes[20..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect()
    }
}

/// Result of encoding a `4096²` field: the 341 F0 tiles in level order (`0..=4`, row-major).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct F0Pyramid {
    /// All 341 tiles, level 0 first (1 tile) through level 4 (256 mip0 tiles).
    pub tiles: Vec<F0Tile>,
}

impl F0Pyramid {
    /// Number of tiles ([`TILES_PER_REGION`]).
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Always `false`; present for the `len`/`is_empty` lint pair.
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Tile with the given retail instance id.
    pub fn tile(&self, instance: u32) -> Option<&F0Tile> {
        self.tiles.iter().find(|tile| tile.instance == instance)
    }

    /// Encoded bytes for the given retail instance id.
    pub fn bytes_for(&self, instance: u32) -> Option<&[u8]> {
        self.tile(instance).map(|tile| tile.bytes.as_slice())
    }
}

impl fmt::Display for F0Tile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "F0 tile 0x{:08X} (level {}, {}, {})",
            self.instance, self.level, self.x, self.y
        )
    }
}

/// Pyramid layout: `(level, x, y, instance)` for all 341 F0 tiles in level order.
///
/// Mip0 (level 4) uses [`SHARED_TILE_GRID`] directly; coarse level `l` uses
/// `SHARED_TILE_GRID[y][x] ^ (4 - l)` for `(x, y)` in `0..2^l` (OpenSCP `region_write.rs:213-236`).
/// The resulting instance set reproduces the shipped package exactly ([`F0_INSTANCE_SET_DIGEST`]).
pub fn f0_instances() -> Vec<(u32, usize, usize, u32)> {
    let mut tiles = Vec::with_capacity(TILES_PER_REGION);
    for level in 0..PYRAMID_LEVELS {
        let grid_dim = 1usize << level;
        for (y, row) in SHARED_TILE_GRID.iter().enumerate().take(grid_dim) {
            for (x, &base) in row.iter().enumerate().take(grid_dim) {
                let instance = if level == PYRAMID_LEVELS - 1 {
                    base
                } else {
                    base ^ (PYRAMID_LEVELS - 1 - level) as u32
                };
                tiles.push((level as u32, x, y, instance));
            }
        }
    }
    tiles
}

/// Digest of the F0 instance set in the [`F0_INSTANCE_SET_DIGEST`] format.
pub fn f0_instance_set_digest() -> String {
    let mut text = String::new();
    let mut instances: Vec<u32> = f0_instances()
        .into_iter()
        .map(|(_, _, _, instance)| instance)
        .collect();
    instances.sort_unstable();
    for instance in instances {
        text.push_str(&format!("{instance:08X}\n"));
    }
    sha256_hex(text.as_bytes())
}

/// Encode a `4096 × 4096` u16 region height field into the 341 F0 tiles.
///
/// The field is row-major, `8 m/px`, words in `0..=65534` (raw height `(z + 1024) × 32`; `5696` is
/// the shipped flat water/plain level). Level fields are produced by truncating 2×2 box
/// downsampling (`(a + b + c + d) / 4`), matching OpenSCP `region_write.rs::downsample2`.
///
///
/// # Errors
///
/// Returns [`TileError::InvalidFieldLength`] for a field that is not `4096²` words and
/// [`TileError::WordOutOfRange`] for a word above `65534`.
pub fn f0_pyramid(field: &[u16]) -> Result<F0Pyramid, TileError> {
    if field.len() != REGION_FIELD_PX * REGION_FIELD_PX {
        return Err(TileError::InvalidFieldLength(field.len()));
    }
    if let Some((index, value)) = field
        .iter()
        .enumerate()
        .find(|(_, word)| **word > MAX_RASTER_WORD)
    {
        return Err(TileError::WordOutOfRange {
            index,
            value: *value,
        });
    }
    let fields = level_fields(field);
    let mut tiles = Vec::with_capacity(TILES_PER_REGION);
    for (level, x, y, instance) in f0_instances() {
        let level_usize = level as usize;
        let field_dim = REGION_FIELD_PX >> (PYRAMID_LEVELS - 1 - level_usize);
        let payload = tile_payload(&fields[level_usize], field_dim, x, y);
        tiles.push(F0Tile {
            level,
            x,
            y,
            instance,
            bytes: encode_f0_tile(&payload),
        });
    }
    Ok(F0Pyramid { tiles })
}

/// 20-byte F0 header for a city height field of `class_px × class_px` L16 words.
///
/// Shipped 1024² city anchor: BE `[0, 1024, 1024, 7, 2097152]` (`03E421F0:E11F2425:8238C400`,
/// header `00000000 00000400 00000400 00000007 00200000`). The region tiles use the same layout
/// with `256`; the format word `7` is the retail L16 tile format observed on both.
pub fn city_f0_header(class_px: u32) -> [u8; 20] {
    let payload_bytes = class_px.saturating_mul(class_px).saturating_mul(2);
    let words = [0_u32, class_px, class_px, 7, payload_bytes];
    let mut header = [0_u8; 20];
    for (index, word) in words.iter().enumerate() {
        header[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    header
}

/// City F0 target sides: the policy `side / 8` ladder (`256/512/1024/2048/4096`).
///
/// Authored rasters are validated against the class ladder
/// ([`crate::schema4::SUPPORTED_RASTER_CLASSES_PX`], `1024²` for 2/4/8 km); the plan downsamples
/// the authored class to the policy F0 side before calling [`city_f0_payload`].
pub const SUPPORTED_CITY_F0_SIDES: [u32; 5] = [256, 512, 1024, 2048, 4096];

/// Encode a city height field into the shipped city F0 payload: 20-byte header + L16 LE body.
///
/// `words` is the row-major F0 height field at `class_px × class_px` (0..=65534), where
/// `class_px` is one of `SUPPORTED_CITY_F0_SIDES`. The flat `5696` field at `1024²` reproduces
/// the shipped `03E421F0:E11F2425:8238C400` entry byte-for-byte ([`CITY_F0_FLAT_5696_DIGEST`]);
/// a `2 km` city emits the `256²` F0 payload (`131,092 B`), matching the retail 2 km city F0
/// evidence; `4 km` emits `512²`. The plan assigns the per-city environment group and the
/// constant `8238C400` instance.
///
/// # Errors
///
/// Returns [`TileError::UnsupportedCityClass`] for a side outside `SUPPORTED_CITY_F0_SIDES`,
/// [`TileError::InvalidCityField`] when `words` does not fill the side, and
/// [`TileError::WordOutOfRange`] for a word above `65534`.
pub fn city_f0_payload(words: &[u16], class_px: u32) -> Result<Vec<u8>, TileError> {
    if !SUPPORTED_CITY_F0_SIDES.contains(&class_px) {
        return Err(TileError::UnsupportedCityClass(class_px));
    }
    let expected = (class_px as usize) * (class_px as usize);
    if words.len() != expected {
        return Err(TileError::InvalidCityField {
            class_px,
            words: words.len(),
        });
    }
    if let Some((index, value)) = words
        .iter()
        .enumerate()
        .find(|(_, word)| **word > MAX_RASTER_WORD)
    {
        return Err(TileError::WordOutOfRange {
            index,
            value: *value,
        });
    }
    let mut bytes = Vec::with_capacity(20 + expected * 2);
    bytes.extend_from_slice(&city_f0_header(class_px));
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    Ok(bytes)
}

/// 2×2 box downsample with `sum / 4` truncation (OpenSCP `region_write.rs::downsample2`).
pub(super) fn downsample2(src: &[u16], width: usize) -> Vec<u16> {
    let half = width / 2;
    let mut out = vec![0_u16; half * half];
    for y in 0..half {
        for x in 0..half {
            let index = (2 * y) * width + 2 * x;
            out[y * half + x] = ((u32::from(src[index])
                + u32::from(src[index + 1])
                + u32::from(src[index + width])
                + u32::from(src[index + width + 1]))
                / 4) as u16;
        }
    }
    out
}

/// Level fields, coarsest first: `fields[l]` has side `4096 >> (4 - l)`.
fn level_fields(heights: &[u16]) -> Vec<Vec<u16>> {
    let mut finest_first = Vec::with_capacity(PYRAMID_LEVELS);
    finest_first.push(heights.to_vec());
    for k in 1..PYRAMID_LEVELS {
        let width = REGION_FIELD_PX >> (k - 1);
        let previous = finest_first[k - 1].clone();
        finest_first.push(downsample2(&previous, width));
    }
    finest_first.reverse();
    finest_first
}

/// The `256²` payload of tile `(x, y)` cut directly out of a level field.
fn tile_payload(level_field: &[u16], field_dim: usize, x: usize, y: usize) -> Vec<u16> {
    let mut out = vec![0_u16; TILE_PX * TILE_PX];
    for row in 0..TILE_PX {
        let src = (y * TILE_PX + row) * field_dim + x * TILE_PX;
        out[row * TILE_PX..(row + 1) * TILE_PX].copy_from_slice(&level_field[src..src + TILE_PX]);
    }
    out
}

/// 20-byte F0 header + `256²` u16 LE words (OpenSCP `region_write.rs::encode_tile`).
fn encode_f0_tile(payload: &[u16]) -> Vec<u8> {
    let mut data = Vec::with_capacity(F0_TILE_BYTES);
    data.extend_from_slice(&F0_TILE_HEADER);
    for word in payload {
        data.extend_from_slice(&word.to_le_bytes());
    }
    data
}
