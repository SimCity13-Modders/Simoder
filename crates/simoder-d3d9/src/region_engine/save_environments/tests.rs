//! Tests for the save-environment scans, split by the scope each scan reports on.
//!
//! [`scope`] covers [`super::adoption_scope`], the observation-first choice between the scans;
//! [`region_wide`] covers [`super::scan_region_environments`], the fallback used when no city
//! identity is available; [`city_scoped`] covers [`super::scan_city_environments`], the join the
//! loader normally uses.

mod alias_layout;
mod city_scoped;
mod region_wide;
mod scope;
mod support;
