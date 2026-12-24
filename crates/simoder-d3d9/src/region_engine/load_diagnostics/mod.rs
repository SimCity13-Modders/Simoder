#![forbid(unsafe_code)]

//! Release-path city-load diagnostics for `SC_CITY_LOAD_FAILED_ERROR 102`.
//!
//! A failed city load used to end on the generic retail message (telemetry code `102` / message
//! `10014`, "Unable to load the city at this time. Please try again.") with no Simoder line naming
//! the save's environment or the registered list. The probe build names the gate and the
//! `cEcoGame::Read` stages, but it is not shipped; `crate::region_engine::gate_log` already names the gate
//! branch, and this module adds the **save/state attribution** the gate line lacks:
//!
//! - [`LoadResultKind`] maps the retail `SendRegionLoadResult` result codes to the front-end
//!   message ids and to telemetry `102` ([`SC_CITY_LOAD_FAILED_TELEMETRY_CODE`]).
//! - [`LoadFailureReason`] maps the concrete conditions behind a `102` to a stable `reason=` token,
//!   the load stage and a human hint, so a log/MCP surface can print the specific cause.
//! - [`unknown_saved_environment_warning`] is the startup WARN for a save whose environment is not
//!   in the registered list (region/city ids, environment hex, registered list). The save scan
//!   emits it once per `(region, city, environment)` through `warn_unknown_saved_environment`,
//!   bounded by `UnknownEnvironmentLedger`. An empty registry is a pure-vanilla session where
//!   every save environment is unknown, so it only warns when a save reports the absent `0`
//!   environment; the unknown-versus-vanilla ambiguity is the documented limit.
//! - `rejected_state_environment_line` is the release-path `region-load` observer at the
//!   `cEcoGame::InitGame` state-header adopter: it knows the state's EGB environment and its
//!   adoption decision, and can therefore name the concrete refusal reason before the engine
//!   posts `102`.
//! - [`load_result_line`] is the `region-load stage=load-result` record for the retail load result
//!   itself. Both [`super::RegionSeam::SendRegionLoadResult`] and
//!   [`super::RegionSeam::EndRegionLoad`] are release-path detours in `region_engine/hooks.rs`. A
//!   bounded `(load epoch, region, result)` ledger keeps a load that trips both seams to one line.
//! - [`PendingLoadCause`], [`state_header_failure_cause`] and [`load_result_line_with_cause`] name
//!   the concrete state-header condition on a **failed** `load-result` record when the loader
//!   already knows it. The state-header adopter only stores the cause (never logs it); the
//!   load-result seam consumes it for a non-zero retail result, so a successful retail fallback
//!   stays quiet while a failing load names `reason=`, `env=` and the registered list
//!   its final line/ring entry instead of only `outcome=failed`. A custom-size refusal
//!   carries its `state_side`/`retail_side`; a failure with no observed cause stays
//!   `reason=unattributed`.
//! - [`environment_mismatch_line`] / `emit_environment_mismatch` are the
//!   `region-load stage=environment-decision outcome=warn code=102
//!   reason=saved-declared-environment-mismatch saved=… declared=…` record for a saved/declared
//!   environment disagreement, which otherwise only appeared on the `city-scope pending` /
//!   `region-profile:` decision lines without a code or a ring entry.
//!
//! Every line uses the `simoder.region` loader source and the same `region-load` prefix.

use parking_lot::Mutex;
use std::collections::{BTreeSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

use super::profile::RegionEnvironmentRegistry;
use super::save_environments::{
    RETAIL_CITY_STATE_MAP_SIDE, SaveEnvironmentOutcome, SaveScope,
    saved_city_states_for_environment,
};
mod capture;
mod model;
mod report;
#[cfg(test)]
mod tests;

pub(crate) use capture::*;
pub use capture::{latest_load_failure, load_diagnostics_snapshot};
pub use model::{
    ADD_FAILED_HINT, DxStage, LOAD_REFUSED_RESULT_CODE, LoadDiagnosticEntry, LoadDiagnosticRing,
    LoadFailureAlert, LoadFailureReason, LoadResultKind, MAX_LOAD_DIAGNOSTICS,
    MESSAGE_CITY_LOAD_ADD_FAILED, MESSAGE_CITY_LOAD_FAILED, MESSAGE_CITY_LOAD_OK, PendingLoadCause,
    REFUSED_CUSTOM_STATE_DETAIL, RefusedUnknownCustomState, SC_CITY_LOAD_FAILED_TELEMETRY_CODE,
    UNATTRIBUTED_FAILURE_HINT, UNATTRIBUTED_FAILURE_REASON,
};
pub(crate) use report::*;
pub use report::{
    diagnose_state_environment, dx_failure_line, dx_hresult_name, environment_mismatch_line,
    is_unknown_save_environment, load_failure_alert, load_result_line, load_result_line_with_cause,
    state_header_failure_cause, unknown_custom_state_side, unknown_saved_environment_warning,
};
