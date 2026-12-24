//! Structural contract for the shared C/Rust limits header (`src/shared_limits.h`).
//!
//! `d3d9_frame.c` includes `shared_limits.h` directly and `build.rs` parses the same header into
//! the Rust constants consumed by `renderer_bridge` and `region_engine::shadow_capture`, so both
//! languages read one owner instead of duplicating values. These tests pin that structure: the C
//! adapter must include the header and must not redefine shared limits locally, the shadow-bank
//! matcher must expand the shared list, and the Rust aliases must agree with the generated
//! projection.

use crate::region_engine::shadow_capture::{
    MAX_CAPTURE_FLOATS, MAX_CAPTURE_VECTOR4F, SHADOW_BANKS, ShadowConstKind,
};
use crate::renderer_bridge::{MAX_HANDLES, MAX_SHADER_ALIASES};
use crate::shared_limits;

const C_SOURCE: &str = include_str!("../../d3d9_frame.c");

/// Shared macros that must live only in `src/shared_limits.h`.
const SHARED_HEADER_MACROS: [&str; 9] = [
    "SIMODER_SHADER_ALIAS_MAX",
    "SHADOW_KIND_VS",
    "SHADOW_KIND_PS",
    "SHADOW_CAPTURE_MAX_VECTOR4F",
    "SHADOW_CAPTURE_MAX_FLOATS",
    "SHADOW_FRUSTUM_VS_MAX_HANDLES",
    "RT_DRAW_PREFIX_BYTES",
    "RT_DRAW_MAX_SHADER_COPY_BYTES",
    "SHADOW_BANK_LIST",
];

#[test]
fn c_adapter_reads_shared_header_instead_of_redefining_limits() {
    assert!(
        C_SOURCE.contains("#include \"shared_limits.h\""),
        "d3d9_frame.c must include the shared limits header"
    );
    for macro_name in SHARED_HEADER_MACROS {
        let local_definition = format!("#define {macro_name}");
        assert!(
            !C_SOURCE.contains(&local_definition),
            "d3d9_frame.c must not redefine shared macro '{macro_name}'; edit src/shared_limits.h"
        );
    }
    assert!(
        C_SOURCE.contains("SHADOW_BANK_LIST(SIMODER_SHADOW_BANK_MATCH)"),
        "C shadow_bank_matches must expand the shared SHADOW_BANK_LIST rows"
    );
}

#[test]
fn rust_aliases_and_shadow_banks_match_generated_projection() {
    assert_eq!(MAX_HANDLES, shared_limits::SIMODER_SHADER_ALIAS_MAX);
    assert_eq!(MAX_SHADER_ALIASES, shared_limits::SIMODER_SHADER_ALIAS_MAX);
    assert_eq!(MAX_HANDLES, MAX_SHADER_ALIASES);
    assert_eq!(
        MAX_CAPTURE_VECTOR4F as usize,
        shared_limits::SHADOW_CAPTURE_MAX_VECTOR4F
    );
    assert_eq!(
        MAX_CAPTURE_FLOATS,
        shared_limits::SHADOW_CAPTURE_MAX_VECTOR4F * 4
    );
    assert_eq!(
        SHADOW_BANKS.len(),
        shared_limits::SHADOW_BANK_SPECS.len(),
        "Rust SHADOW_BANKS and shared SHADOW_BANK_LIST must have the same row count"
    );
    for (bank, (kind_code, start, count)) in
        SHADOW_BANKS.iter().zip(shared_limits::SHADOW_BANK_SPECS)
    {
        let expected_kind = match bank.kind {
            ShadowConstKind::Pixel => shared_limits::SHADOW_KIND_PS,
            ShadowConstKind::Vertex => shared_limits::SHADOW_KIND_VS,
        };
        assert_eq!(kind_code, expected_kind, "bank {:?} kind", bank.summary);
        assert_eq!(
            (start, count),
            (bank.start, bank.count),
            "bank {:?}",
            bank.summary
        );
    }
    assert_eq!(SHADOW_BANKS[0].summary, "worldToLight");
    assert_eq!(SHADOW_BANKS[1].summary, "shadowFrustumInfo-ps");
    assert_eq!(SHADOW_BANKS[2].summary, "shadowFrustumInfo-vs");
}

#[test]
#[allow(clippy::assertions_on_constants)]
fn shared_rt_draw_and_shadow_bounds_stay_pinned() {
    assert_eq!(shared_limits::RT_DRAW_PREFIX_BYTES, 256);
    assert_eq!(shared_limits::RT_DRAW_MAX_SHADER_COPY_BYTES, 65_536);
    assert!(shared_limits::RT_DRAW_PREFIX_BYTES <= shared_limits::RT_DRAW_MAX_SHADER_COPY_BYTES);
    assert_eq!(shared_limits::SHADOW_FRUSTUM_VS_MAX_HANDLES, 8);
    assert_eq!(shared_limits::SHADOW_KIND_VS, 0);
    assert_eq!(shared_limits::SHADOW_KIND_PS, 1);
}
