//! Per-domain seam catalogues.
//!
//! Each domain module declares the native seams its feature owns as data (a seam enum plus
//! [`crate::hooks::spec::TargetSpec`] derivation), resolved through the shared build-policy layer
//! in `hooks::spec`. The region-expansion catalogue lives in [`region`], the traffic-engine
//! catalogue lives in [`traffic`], and the `EAWebKit` clock catalogue lives in [`clock`]; future
//! `ui` and `resources` catalogues land beside them, so a new domain is an additive module — never
//! a change to the resolution engine.

pub mod clock;
pub mod region;
pub mod traffic;
