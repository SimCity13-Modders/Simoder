/*
 * @summary Shared D3D9 C/Rust limits and shadow-bank register table.
 * @details Single owner for values that both the C device proxy (`src/d3d9_frame.c`) and the Rust
 *   crate consume. `d3d9_frame.c` includes this header directly; `build.rs` parses it into
 *   `$OUT_DIR/shared_limits.rs`, which `src/shared_limits.rs` includes as the Rust projection.
 *   Do not duplicate these values in Rust or C: change them here and both languages follow.
 *   `src/renderer_bridge/tests/limits_parity.rs` pins the structural contract (C includes this
 *   header, no local redefinition, generated Rust matches the header).
 */
#ifndef SIMODER_SHARED_LIMITS_H
#define SIMODER_SHARED_LIMITS_H

/** @summary Maximum live shader alias entries (Rust `MAX_SHADER_ALIASES` and `MAX_HANDLES`). */
#define SIMODER_SHADER_ALIAS_MAX 1024u

/** @summary Shadow constant-bank value capture: C->Rust kind discriminator (Rust `ShadowConstKind`). */
#define SHADOW_KIND_VS 0u
#define SHADOW_KIND_PS 1u

/** @summary Bounded shadow copy cap: no matched bank exceeds 4 float4 (16 floats, 64 bytes). */
#define SHADOW_CAPTURE_MAX_VECTOR4F 4u
#define SHADOW_CAPTURE_MAX_FLOATS (SHADOW_CAPTURE_MAX_VECTOR4F * 4u)

/** @summary Bound on tracked `shadowFrustumInfo` vertex-shader handles. */
#define SHADOW_FRUSTUM_VS_MAX_HANDLES 8u

/** @summary RT draw capture prefix bytes and the largest shader copy negotiated with Rust. */
#define RT_DRAW_PREFIX_BYTES 256
#define RT_DRAW_MAX_SHADER_COPY_BYTES 65536u

/*
 * @summary Shadow constant-bank register table in Rust `SHADOW_BANKS` ledger order.
 * @details X-macro: `SHADOW_BANK_LIST(kind, start_register, vector4f_count)`. C expands it in
 *   `shadow_bank_matches`; `build.rs` emits the same rows as Rust `SHADOW_BANK_SPECS`, so the C
 *   predicate and the Rust matcher cannot drift apart. The rows are the CTAB register sets of the
 *   shadow apply programs: PS `c3..c6` (`worldToLight`), PS `c3` (`shadowFrustumInfo`), VS `c0`
 *   (`shadowFrustumInfo`).
 */
#define SHADOW_BANK_LIST(X) \
    X(SHADOW_KIND_PS, 3u, 4u) \
    X(SHADOW_KIND_PS, 3u, 1u) \
    X(SHADOW_KIND_VS, 0u, 1u)

#endif
