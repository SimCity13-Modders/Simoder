//! Deposit-mask resampling tests: class → eco-side state
//! map via repeated 2×2 box `sum / 4` truncation.

use simoder_mods::schema4::{ResampleError, masks_downsample};

/// Build a `class²` mask where every cell holds `value(index)`, with the last row/column used to
/// exercise edges.
fn patterned(class: u32, value: impl Fn(usize, usize) -> u16) -> Vec<u16> {
    let side = class as usize;
    let mut words = Vec::with_capacity(side * side);
    for y in 0..side {
        for x in 0..side {
            words.push(value(x, y));
        }
    }
    words
}

/// 2×2 box `sum / 4` truncation for one pass.
fn box_pass(src: &[u16], width: usize) -> Vec<u16> {
    let half = width / 2;
    let mut out = vec![0_u16; half * half];
    for y in 0..half {
        for x in 0..half {
            let i = (2 * y) * width + 2 * x;
            out[y * half + x] = ((u32::from(src[i])
                + u32::from(src[i + 1])
                + u32::from(src[i + width])
                + u32::from(src[i + width + 1]))
                / 4) as u16;
        }
    }
    out
}

#[test]
fn eight_km_class_1024_resamples_to_eco_512_with_truncated_sum_over_four() {
    let mut words = vec![0_u16; 1024 * 1024];
    // 2×2 block (0,0): (100 + 200 + 0 + 0) / 4 = 75.
    words[0] = 100;
    words[1] = 200;
    // 2×2 block (0,1) (rows 2-3, cols 0-1): (1 + 1 + 1 + 2) / 4 = 1 (truncated, not rounded).
    words[2048] = 1;
    words[2049] = 1;
    words[3072] = 1;
    words[3073] = 2;
    // Bottom-right 2×2 block (511,511) (rows 1022-1023, cols 1022-1023): 65534 stays 65534.
    for index in [
        1024 * 1022 + 1022,
        1024 * 1022 + 1023,
        1024 * 1023 + 1022,
        1024 * 1023 + 1023,
    ] {
        words[index] = 65534;
    }
    let resampled = masks_downsample(&words, 1024, 512).expect("1024 → 512");
    assert_eq!(resampled.len(), 512 * 512);
    assert_eq!(resampled[0], 75);
    assert_eq!(resampled[512], 1, "truncated sum/4");
    assert_eq!(resampled[512 * 511 + 511], 65534);
    // Compare one full pass against the reference box filter on a patterned mask.
    let patterned = patterned(1024, |x, y| ((x * 7 + y * 13) % 1000) as u16);
    assert_eq!(
        masks_downsample(&patterned, 1024, 512).expect("patterned"),
        box_pass(&patterned, 1024)
    );
}

#[test]
fn four_km_class_1024_resamples_to_eco_256_in_two_passes() {
    let class = 1024_u32;
    let words = patterned(class, |x, y| ((x + y) * 5) as u16);
    let first = box_pass(&words, class as usize);
    let expected = box_pass(&first, 512);
    let resampled = masks_downsample(&words, class, 256).expect("1024 → 256");
    assert_eq!(resampled.len(), 256 * 256);
    assert_eq!(resampled, expected, "two 2×2 passes");
    // Flat and edge values: 65534 flat stays 65534 at every pass; a single peak is averaged away.
    let flat = vec![65534_u16; class as usize * class as usize];
    assert!(
        masks_downsample(&flat, class, 256)
            .unwrap()
            .iter()
            .all(|word| *word == 65534)
    );
    let mut peak = vec![0_u16; class as usize * class as usize];
    peak[0] = 65534;
    // Pass 1: 65534/4 = 16383 at cell 0; pass 2: 16383/4 = 4095.
    let resampled = masks_downsample(&peak, class, 256).unwrap();
    assert_eq!(resampled[0], 4095);
    assert!(resampled[1..].iter().all(|word| *word == 0));
}

#[test]
fn thirty_two_km_class_4096_resamples_to_eco_2048() {
    let words = patterned(4096, |x, y| ((x ^ y) % 97) as u16);
    assert_eq!(
        masks_downsample(&words, 4096, 2048).expect("4096 → 2048"),
        box_pass(&words, 4096)
    );
}

#[test]
fn resample_errors_are_typed() {
    assert_eq!(
        masks_downsample(&[0_u16; 4], 1024, 512),
        Err(ResampleError::InvalidLength {
            class_px: 1024,
            expected: 1024 * 1024,
            actual: 4,
        })
    );
    // 1024/384 is not a power of two.
    let words = vec![0_u16; 1024 * 1024];
    assert_eq!(
        masks_downsample(&words, 1024, 384),
        Err(ResampleError::InvalidRatio {
            class_px: 1024,
            eco_side: 384,
        })
    );
    // Class smaller than the eco side / non-divisible.
    assert_eq!(
        masks_downsample(&vec![0_u16; 1024], 32, 64),
        Err(ResampleError::InvalidRatio {
            class_px: 32,
            eco_side: 64,
        })
    );
    assert_eq!(
        masks_downsample(&[], 0, 0),
        Err(ResampleError::InvalidRatio {
            class_px: 0,
            eco_side: 0,
        })
    );
}
