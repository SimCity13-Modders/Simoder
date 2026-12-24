//! Rust projection of the shared D3D9 C/Rust limits header.
//!
//! [`shared_limits.h`](shared_limits.h) is the single owner: `d3d9_frame.c` includes it directly,
//! while `build.rs` parses the same header and emits the constants and `SHADOW_BANK_SPECS` below
//! into `$OUT_DIR/shared_limits.rs`. Changing a limit means editing the header once; both
//! languages compile against the new value. Do not hand-edit generated values.

include!(concat!(env!("OUT_DIR"), "/shared_limits.rs"));
