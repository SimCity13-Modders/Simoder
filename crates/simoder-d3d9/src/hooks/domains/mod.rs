//! Per-domain seam catalogues.
//!
//! Each domain module declares the native seams its feature owns as data (a seam enum plus
//! [`crate::hooks::spec::TargetSpec`] derivation), resolved through the shared build-policy layer
//! in `hooks::spec`. The region-expansion catalogue lives in [`region`]; future `clock` (EAWebKit
//! time), `ui` and `resources` catalogues land beside it, so a new domain is an additive module —
//! never a change to the resolution engine.

pub mod region;
