//! Pinned F0/ED region tile-family tests. Anchors are
//! the shipped `superflat.package` 341 F0 + 341 ED tile instances/bytes and the OpenSCP layout.

use simoder_mods::schema4::{
    CITY_F0_ANCHOR_CLASS_PX, CITY_F0_FLAT_5696_DIGEST, ED_INSTANCE_SET_DIGEST, ED_TILE_BYTES,
    ED_TILE_DONOR_SHA256, ED_TILE_DONOR_WORD, ED_TILE_HEADER, F0_FLAT_5696_TILE_DIGEST,
    F0_INSTANCE_SET_DIGEST, F0_TILE_BYTES, F0_TILE_HEADER, PYRAMID_LEVELS, REGION_FIELD_PX,
    SHARED_ED_GRID, SHARED_TILE_GRID, TILE_PX, TILES_PER_REGION, TileError, city_f0_header,
    city_f0_payload, ed_instance_set_digest, ed_instances, ed_tile_bytes, f0_instance_set_digest,
    f0_instances, f0_pyramid, sha256_hex,
};

const FIELD_WORDS: usize = REGION_FIELD_PX * REGION_FIELD_PX;

#[test]
fn the_f0_layout_reproduces_the_shipped_instance_set() {
    assert_eq!(TILES_PER_REGION, 341);
    assert_eq!(F0_TILE_BYTES, 131_092);
    assert_eq!(ED_TILE_BYTES, 65_556);
    assert_eq!(PYRAMID_LEVELS, 5);
    assert_eq!(TILE_PX, 256);

    // Shipped-package anchors (641 F0/ED instances parsed from `superflat.package`).
    assert_eq!(
        F0_INSTANCE_SET_DIGEST,
        "94168aff11f986cd9c51085afbb8dd3d126e9cc2ae14d4c8b05086408acb1ac5"
    );
    assert_eq!(
        F0_FLAT_5696_TILE_DIGEST,
        "2ccdf5516ba0a2016b8b8bb6493fb0a05e3dd4f45d60175e4f5b05c7e166d2a3"
    );
    assert_eq!(
        ED_INSTANCE_SET_DIGEST,
        "c75abf227f643c34b3a7e5316f6a456c53c51b4778ed84397f99f53126599983"
    );
    assert_eq!(f0_instance_set_digest(), F0_INSTANCE_SET_DIGEST);

    let instances = f0_instances();
    assert_eq!(instances.len(), TILES_PER_REGION);
    let set: std::collections::BTreeSet<u32> = instances
        .iter()
        .map(|(_, _, _, instance)| *instance)
        .collect();
    assert_eq!(set.len(), TILES_PER_REGION, "instances are unique");

    // mip0 (level 4, 16×16) uses SHARED_TILE_GRID directly; coarse levels XOR the LOD low bits.
    for (level, x, y, instance) in &instances {
        let base = SHARED_TILE_GRID[*y][*x];
        let expected = if *level == 4 {
            base
        } else {
            base ^ (4 - *level)
        };
        assert_eq!(*instance, expected, "level {level} ({x},{y})");
        assert!(*level < 5 && *x < (1usize << level) && *y < (1usize << level));
    }
    assert!(set.contains(&SHARED_TILE_GRID[0][0]));
    assert_eq!(
        instances
            .iter()
            .filter(|(level, _, _, _)| *level == 4)
            .count(),
        256
    );
    assert_eq!(
        instances
            .iter()
            .filter(|(level, _, _, _)| *level < 4)
            .count(),
        85
    );
}

#[test]
fn a_flat_5696_field_reproduces_every_shipped_f0_tile_byte_for_byte() {
    // The shipped SuperFlat region field is the flat water/plain level 5696 (`0x1640`); all 341
    // shipped F0 tiles carry that value and the same 20-byte header.
    let field = vec![5696_u16; FIELD_WORDS];
    let pyramid = f0_pyramid(&field).expect("flat 4096² field encodes");
    assert_eq!(pyramid.len(), TILES_PER_REGION);
    assert!(!pyramid.is_empty());
    let mut seen = std::collections::BTreeSet::new();
    for tile in &pyramid.tiles {
        assert!(seen.insert(tile.instance), "duplicate tile {}", tile);
        assert_eq!(tile.bytes.len(), F0_TILE_BYTES, "{tile}");
        assert_eq!(&tile.bytes[..20], &F0_TILE_HEADER, "{tile}");
        let words = tile.payload_words();
        assert_eq!(words.len(), TILE_PX * TILE_PX);
        assert!(words.iter().all(|word| *word == 5696), "{tile}");
        // Every shipped F0 tile is this exact tile (header + 5696 LE body).
        assert_eq!(sha256_hex(&tile.bytes), F0_FLAT_5696_TILE_DIGEST, "{tile}");
    }
    assert_eq!(seen.len(), TILES_PER_REGION);
    let mip0 = pyramid
        .tile(SHARED_TILE_GRID[0][0])
        .expect("mip0 tile (0,0)");
    assert_eq!(mip0.level, 4);
    assert_eq!(
        pyramid.bytes_for(mip0.instance),
        Some(mip0.bytes.as_slice())
    );
    assert!(pyramid.tile(0xDEAD_BEEF).is_none());
}

#[test]
fn downsampling_is_sum_over_four_truncation_with_coarse_lod_instances() {
    let mut field = vec![100_u16; FIELD_WORDS];
    field[0] = 203;
    let pyramid = f0_pyramid(&field).expect("field with one peak encodes");
    // 2×2 box sum/4 truncation: 203 → 125 → 106 → 101 → 100 across the four coarse levels.
    for (level, expected) in [(3u32, 125u16), (2, 106), (1, 101), (0, 100)] {
        let instance = SHARED_TILE_GRID[0][0] ^ (4 - level);
        let tile = pyramid.tile(instance).expect("coarse tile");
        assert_eq!(tile.level, level);
        let words = tile.payload_words();
        assert_eq!(words[0], expected, "level {level} first word");
        assert_eq!(words[1], 100, "level {level} neighbour is untouched");
        assert_eq!(words[TILE_PX], 100, "level {level} second row is untouched");
    }
    // mip0 keeps the exact 203 value; the rest of its tile stays 100.
    let mip0 = pyramid.tile(SHARED_TILE_GRID[0][0]).expect("mip0 tile");
    assert_eq!(mip0.level, 4);
    let words = mip0.payload_words();
    assert_eq!(words[0], 203);
    assert_eq!(words[1], 100);
}

#[test]
fn invalid_fields_and_word_ranges_are_typed_errors() {
    let small = [0_u16; 100];
    assert_eq!(f0_pyramid(&small), Err(TileError::InvalidFieldLength(100)));
    let oversized = vec![0_u16; FIELD_WORDS + 1];
    assert_eq!(
        f0_pyramid(&oversized),
        Err(TileError::InvalidFieldLength(FIELD_WORDS + 1))
    );
    let mut field = vec![0_u16; FIELD_WORDS];
    let index = REGION_FIELD_PX * 2048 + 7;
    field[index] = 65_535;
    assert_eq!(
        f0_pyramid(&field),
        Err(TileError::WordOutOfRange {
            index,
            value: 65_535,
        })
    );
}

#[test]
fn the_shipped_city_f0_payload_is_reproduced_byte_for_byte() {
    // Shipped `03E421F0:E11F2425:8238C400`: 20-byte header + 1024² L16 LE, all 5696.
    assert_eq!(CITY_F0_ANCHOR_CLASS_PX, 1024);
    assert_eq!(
        city_f0_header(1024),
        [0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0, 0, 7, 0, 32, 0, 0]
    );
    let words = vec![5696_u16; 1024 * 1024];
    let payload = city_f0_payload(&words, 1024).expect("city F0 payload");
    assert_eq!(payload.len(), 2_097_172);
    assert_eq!(&payload[..20], &city_f0_header(1024));
    assert_eq!(sha256_hex(&payload), CITY_F0_FLAT_5696_DIGEST);
    assert_eq!(
        CITY_F0_FLAT_5696_DIGEST,
        "a54ce76aeff96a6c007eaaab8067927ac99d6f23e0aef2d7bb53d92b6b5fd6f6"
    );
    // Another supported class keeps the same header layout (width, height, 7, 2×N²).
    assert_eq!(&city_f0_header(2048)[4..8], &2048_u32.to_be_bytes());
    assert_eq!(
        &city_f0_header(2048)[16..20],
        &(2048_u32 * 2048 * 2).to_be_bytes()
    );
}

#[test]
fn city_f0_rejects_bad_class_length_and_word_range() {
    assert_eq!(
        city_f0_payload(&[0_u16; 4], 3000),
        Err(TileError::UnsupportedCityClass(3000))
    );
    assert_eq!(
        city_f0_payload(&[0_u16; 4], 1024),
        Err(TileError::InvalidCityField {
            class_px: 1024,
            words: 4,
        })
    );
    let mut words = vec![0_u16; 1024 * 1024];
    words[1024 * 500 + 3] = 65_535;
    assert_eq!(
        city_f0_payload(&words, 1024),
        Err(TileError::WordOutOfRange {
            index: 1024 * 500 + 3,
            value: 65_535,
        })
    );
}

#[test]
fn the_ed_layout_and_donor_payload_reproduce_the_shipped_anchors() {
    // Shipped ED family: 341 instances (`type.raster32`, region group 6BEC5DFF), disjoint from F0.
    let instances = ed_instances();
    assert_eq!(instances.len(), 341);
    assert_eq!(
        instances
            .iter()
            .filter(|(level, _, _, _)| *level == 4)
            .count(),
        256
    );
    assert_eq!(
        ED_INSTANCE_SET_DIGEST,
        "c75abf227f643c34b3a7e5316f6a456c53c51b4778ed84397f99f53126599983"
    );
    assert_eq!(ed_instance_set_digest(), ED_INSTANCE_SET_DIGEST);
    let ed_set: std::collections::BTreeSet<u32> = instances
        .iter()
        .map(|(_, _, _, instance)| *instance)
        .collect();
    assert_eq!(ed_set.len(), 341, "ED instances are unique");
    let f0_set: std::collections::BTreeSet<u32> = f0_instances()
        .into_iter()
        .map(|(_, _, _, instance)| instance)
        .collect();
    assert!(
        ed_set.is_disjoint(&f0_set),
        "ED slot set is disjoint from F0"
    );
    // mip0 (level 4) uses SHARED_ED_GRID directly; coarse levels XOR the LOD low bits.
    for (level, x, y, instance) in &instances {
        let base = SHARED_ED_GRID[*y][*x];
        let expected = if *level == 4 {
            base
        } else {
            base ^ (4 - *level)
        };
        assert_eq!(*instance, expected, "ED instance at L{level} ({x},{y})");
    }

    // All 341 shipped tiles share one payload: 20-byte header + 128² × 0x00FF00FF LE.
    let payload = ed_tile_bytes();
    assert_eq!(payload.len(), ED_TILE_BYTES);
    assert_eq!(ED_TILE_BYTES, 65_556);
    assert_eq!(&payload[..20], &ED_TILE_HEADER);
    assert_eq!(
        ED_TILE_HEADER,
        [
            0, 0, 0, 0, 0, 0, 0, 128, 0, 0, 0, 128, 0, 0, 0, 2, 0, 1, 0, 0
        ]
    );
    assert_eq!(ED_TILE_DONOR_WORD, 0x00FF_00FF);
    let body = &payload[20..];
    assert_eq!(body.len(), 128 * 128 * 4);
    let words: Vec<u32> = body
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| u32::from_le_bytes(*chunk))
        .collect();
    assert_eq!(words.len(), 128 * 128);
    assert!(words.iter().all(|word| *word == ED_TILE_DONOR_WORD));
    // Per-tile SHA-256 anchor from the shipped package (all 341 identical).
    assert_eq!(
        ED_TILE_DONOR_SHA256,
        "70bdf0d87f0d172d2f360ce7a52b25c1e124979584f28d9f263300c99d6e613f"
    );
    assert_eq!(sha256_hex(&payload), ED_TILE_DONOR_SHA256);
    assert_eq!(
        ed_tile_bytes(),
        payload,
        "donor tile bytes are deterministic"
    );
}
