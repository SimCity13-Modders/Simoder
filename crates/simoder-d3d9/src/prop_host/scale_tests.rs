//! Data-driven per-instance bin-scale rule and delta math tests.

use super::*;

#[test]
fn bin_scale_rules_and_delta_math_are_exact() {
    assert_eq!(bin_scale_rule(0x09AE_19D7).unwrap().bin_id, 0xFBF3_E9D3);
    assert_eq!(bin_scale_rule(0x0CD9_C693).unwrap().bin_id, 0x2B6A_5AFE);
    assert_eq!(bin_scale_rule(0x0CD9_C695).unwrap().bin_id, 0xAB0F_C75F);
    assert!(bin_scale_rule(0xDEAD_BEEF).is_none());
    assert_eq!(BIN_SCALE_RULES.len(), 3);

    // +15% maintenance delta: 100 -> 115.
    assert_eq!(compute_bin_scale_delta(0, 100, 1_000, 1.15), Some(15));
    assert_eq!(100 + 15, 115);
    // +10% water minimum delta: 80 -> 88.
    assert_eq!(compute_bin_scale_delta(0, 80, 1_000, 1.10), Some(8));
    assert_eq!(80 + 8, 88);
    // +10% water production delta: 20 -> 22.
    assert_eq!(compute_bin_scale_delta(0, 20, 1_000, 1.10), Some(2));
    assert_eq!(20 + 2, 22);
    // Scaling the rule-produced delta preserves the pre-call baseline.
    assert_eq!(compute_bin_scale_delta(100, 200, 1_000, 1.15), Some(15));
    assert_eq!(200 + 15, 215);
    // Capacity clamps the final amount; only positive rule deltas scale.
    assert_eq!(compute_bin_scale_delta(0, 100, 105, 1.15), Some(5));
    assert_eq!(compute_bin_scale_delta(100, 100, 1_000, 1.15), None);
    assert_eq!(compute_bin_scale_delta(200, 150, 1_000, 1.15), None);
    assert_eq!(compute_bin_scale_delta(0, 100, 1_000, f64::NAN), None);
    assert_eq!(compute_bin_scale_delta(0, 100, -1, 1.15), None);
    // Ratio math rejects zero/non-finite denominators and clamps to 0..=100.
    let ratio = compute_scale_ratio(2.2, 2.0).unwrap();
    assert!((ratio - 1.1).abs() < 1e-6, "{ratio}");
    let ratio = compute_scale_ratio(115.0, 100.0).unwrap();
    assert!((ratio - 1.15).abs() < 1e-6, "{ratio}");
    assert_eq!(compute_scale_ratio(2.0, 0.0), None);
    assert_eq!(compute_scale_ratio(f32::NAN, 2.0), None);
    assert_eq!(compute_scale_ratio(1_000.0, 1.0), Some(100.0));
    assert_eq!(compute_scale_ratio(-5.0, 2.0), Some(0.0));
}
