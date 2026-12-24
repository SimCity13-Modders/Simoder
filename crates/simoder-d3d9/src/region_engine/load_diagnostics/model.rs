#![forbid(unsafe_code)]

//! Diagnostic data model: telemetry constants, stage/result/reason enums and report DTOs.

use super::*;

/// Telemetry code observed with the generic "Unable to load the city" message (`SC_CITY_LOAD_FAILED_ERROR 102`).
pub const SC_CITY_LOAD_FAILED_TELEMETRY_CODE: u16 = 102;

/// Retail front-end message id posted by `SendRegionLoadResult` for result code `0` (success).
pub const MESSAGE_CITY_LOAD_OK: u32 = 10013;

/// Retail front-end message id for the generic "Unable to load the city at this time. Please try
/// again." message; posted for every `SendRegionLoadResult` result other than `0` and `3`.
pub const MESSAGE_CITY_LOAD_FAILED: u32 = 10014;

/// Retail front-end message id for the add-city failure (`SendRegionLoadResult` result `3`).
pub const MESSAGE_CITY_LOAD_ADD_FAILED: u32 = 100142;

/// `reason=` token of a failed `load-result` record whose concrete cause was not observed in state.
///
/// A failure without a [`PendingLoadCause`] is still reported with `result=`, `message_id=10014` and
/// `code=102`; the token says explicitly that the loader could not name the cause rather than
/// reusing the generic `outcome=failed` as if it were a reason.
pub const UNATTRIBUTED_FAILURE_REASON: &str = "unattributed";

/// Bounded hint shown in the load-failure alert when the loader observed no concrete cause.
///
/// The alert still names the observed condition (the engine refused the load and the ring/log has
/// the failed result and ids) instead of the retail generic "Unable to load the city" message.
pub const UNATTRIBUTED_FAILURE_HINT: &str = "the engine refused the city load and Simoder observed \
no concrete cause in state; check the region-load log or the MCP regionLoadDiagnostics ring for \
the failed result and its region/city ids";

/// Bounded hint shown in the load-failure alert for the add-city failure (`result=3`, `100142`).
///
/// The add-city path carries no environment cause of its own, so the alert names the concrete
/// result and message id rather than reusing a load-failure reason.
pub const ADD_FAILED_HINT: &str = "the add-city path failed (result=3, message_id=100142); the \
city could not be added to the region";

/// Bounded detail shared by the `state-header` refusal record and the `load-result` attribution it
/// forces for a custom-size state under an unregistered environment.
pub const REFUSED_CUSTOM_STATE_DETAIL: &str = "custom-size state under an unregistered \
environment; retail fallback refused because loading it under vanilla dimensions is unsafe";

/// Closed vocabulary of the D3D9 calls whose failure HRESULT the device lane reports.
///
/// Values `0..=4` are the `stage` argument of [`crate::device_proxy`]'s `on_dx_failure` callback
/// and the `DX_STAGE_*` constants in `d3d9_frame.c`; they must stay in sync. `5`/`6` are
/// Rust-only stages emitted directly by the uploader (`region_uv`) and the compile IAT stub
/// (`d3dx_iat`), so the C callback words are unchanged.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DxStage {
    /// `IDirect3DDevice9::Present` returned a failure HRESULT.
    Present = 0,
    /// `IDirect3DDevice9::Reset` returned a failure HRESULT.
    Reset = 1,
    /// `IDirect3DDevice9::CreateTexture` returned a failure HRESULT.
    CreateTexture = 2,
    /// `IDirect3DDevice9::CreateRenderTarget` returned a failure HRESULT.
    CreateRenderTarget = 3,
    /// `IDirect3DDevice9::CreateVertexShader` / `CreatePixelShader` returned a failure HRESULT.
    CreateShader = 4,
    /// `SetVertexShaderConstantF` failed while uploading the spare-uniform terrain values
    /// (`region_engine::region_uv`, Rust-only).
    Upload = 5,
    /// `D3DXCompileShader` returned a failure HRESULT at the compile IAT slot
    /// (`region_engine::d3dx_iat`, Rust-only).
    ShaderCompile = 6,
    /// A stage value the Rust side does not know (a newer C callback); still reported.
    Unknown = 255,
}

impl DxStage {
    /// Decode the C callback's stage word.
    pub const fn from_code(code: u32) -> Self {
        match code {
            0 => Self::Present,
            1 => Self::Reset,
            2 => Self::CreateTexture,
            3 => Self::CreateRenderTarget,
            4 => Self::CreateShader,
            5 => Self::Upload,
            6 => Self::ShaderCompile,
            _ => Self::Unknown,
        }
    }

    /// The C callback's stage word for this stage.
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// Stable `stage=` token of the `region-load stage=dx` line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Reset => "reset",
            Self::CreateTexture => "create-texture",
            Self::CreateRenderTarget => "create-render-target",
            Self::CreateShader => "create-shader",
            Self::Upload => "upload",
            Self::ShaderCompile => "shader-compile",
            Self::Unknown => "unknown",
        }
    }
}

/// The retail `SendRegionLoadResult` result code classified against the front-end message map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadResultKind {
    /// Result `0`: the city load completed (message `10013`).
    Success,
    /// Result `3`: the add-city path failed (message `100142`).
    AddFailed,
    /// Any other result: generic load failure (message `10014`, telemetry `102`).
    Failure(u32),
}

impl LoadResultKind {
    /// Classify the raw `SendRegionLoadResult` result code.
    pub const fn from_result(result: u32) -> Self {
        match result {
            0 => Self::Success,
            3 => Self::AddFailed,
            other => Self::Failure(other),
        }
    }

    /// Front-end message id retail posts for this result.
    pub const fn message_id(self) -> u32 {
        match self {
            Self::Success => MESSAGE_CITY_LOAD_OK,
            Self::AddFailed => MESSAGE_CITY_LOAD_ADD_FAILED,
            Self::Failure(_) => MESSAGE_CITY_LOAD_FAILED,
        }
    }

    /// Telemetry failure code when this result is the generic load failure.
    pub const fn telemetry_code(self) -> Option<u16> {
        match self {
            Self::Failure(_) => Some(SC_CITY_LOAD_FAILED_TELEMETRY_CODE),
            Self::Success | Self::AddFailed => None,
        }
    }

    /// Stable `outcome=` token for the `region-load` line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "ok",
            Self::AddFailed => "add-failed",
            Self::Failure(_) => "failed",
        }
    }
}

/// The concrete condition behind a generic `SC_CITY_LOAD_FAILED_ERROR 102`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadFailureReason {
    /// The EGB state header carries an environment no registered profile or region alias owns.
    UnknownStateEnvironment,
    /// A city save's environment is not in the registered environment list.
    UnknownSaveEnvironment,
    /// The state header carries no EGB environment (`0`), so no profile can be selected.
    NoEnvironmentSource,
    /// The saved city environment and the declared region-template environment disagree.
    SavedDeclaredMismatch,
    /// The engine's `cEcoGame::Read` refused the saved state (probe-only observation today).
    StateReadRejected,
    /// The D3D9 device returned a failure HRESULT while creating or presenting a load-time resource.
    DxResourceFailure,
}

impl LoadFailureReason {
    /// Stable `reason=` token for the `region-load` line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnknownStateEnvironment => "unknown-state-environment",
            Self::UnknownSaveEnvironment => "unknown-save-environment",
            Self::NoEnvironmentSource => "no-environment-source",
            Self::SavedDeclaredMismatch => "saved-declared-environment-mismatch",
            Self::StateReadRejected => "state-read-rejected",
            Self::DxResourceFailure => "dx-resource-failure",
        }
    }

    /// Load stage where this condition is observed.
    pub const fn stage(self) -> &'static str {
        match self {
            Self::UnknownStateEnvironment | Self::NoEnvironmentSource => "state-header",
            Self::UnknownSaveEnvironment => "save-scan",
            Self::SavedDeclaredMismatch => "environment-decision",
            Self::StateReadRejected => "eco-read",
            Self::DxResourceFailure => "dx",
        }
    }

    /// Telemetry code this condition maps to (`SC_CITY_LOAD_FAILED_ERROR 102`).
    pub const fn telemetry_code(self) -> u16 {
        SC_CITY_LOAD_FAILED_TELEMETRY_CODE
    }

    /// Front-end message id this condition maps to (generic `10014`).
    pub const fn message_id(self) -> u32 {
        MESSAGE_CITY_LOAD_FAILED
    }

    /// Human-readable, bounded hint naming the concrete fix instead of the generic message.
    pub const fn hint(self) -> &'static str {
        match self {
            Self::UnknownStateEnvironment => {
                "no registered profile or region alias owns this state environment; enable the \
                 region mod that declares it or recreate the city in a current region slot"
            }
            Self::UnknownSaveEnvironment => {
                "the save's environment is not registered; enable the region mod that declares it \
                 (a disabled or removed region mod is the usual cause)"
            }
            Self::NoEnvironmentSource => {
                "the state carries no EGB environment; a fresh city relies on its declared region \
                 template and an older save may predate the environment field"
            }
            Self::SavedDeclaredMismatch => {
                "the saved city environment and the declared region template disagree; load with \
                 the matching mod or recreate the city"
            }
            Self::StateReadRejected => {
                "retail cEcoGame::Read refused the saved state; the region-gate line names the \
                 closed gate"
            }
            Self::DxResourceFailure => {
                "the D3D9 device failed while creating or presenting a load-time resource; the \
                 hresult/stage tokens name the failing call"
            }
        }
    }
}

/// Concrete cause the loader already observed for the current load before the retail
/// `SendRegionLoadResult` result arrives.
///
/// The state-header adopter stores one cause per load epoch when the state environment was not
/// accepted (`owner=None`: the absent environment or an unregistered one), and a custom-size
/// refusal stores the refusal identity. The cause is **not** a log event by itself: a successful
/// retail fallback (a vanilla city in a modded session) never emits it, preserving the
/// no-false-WARN policy; only a failed `load-result` record consumes it and names the condition on
/// its final line and MCP ring entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingLoadCause {
    /// Named failure reason mapped to `code=102` / `message_id=10014`.
    pub reason: LoadFailureReason,
    /// State/save environment; `None` for the absent (`0`) environment.
    pub environment: Option<u32>,
    /// Registered environment ids at the decision (bounded in the line; empty renders `none`).
    pub registered: Vec<u64>,
    /// Serialized map side for a custom-size refusal; `None` when not applicable.
    pub state_side: Option<u32>,
    /// Retail map side for a custom-size refusal; `None` when not applicable.
    pub retail_side: Option<u32>,
    /// Bounded human detail (the reason hint or the refusal diagnosis).
    pub detail: &'static str,
}

/// Failure result code forwarded to the game's `SendRegionLoadResult`/`EndRegionLoad` seams when a
/// custom-size state with an unregistered environment is refused (`102`, message `10014`).
pub const LOAD_REFUSED_RESULT_CODE: u32 = 1;

/// One refused custom-size state: the state-header environment is unregistered, and the saved
/// city state is not retail-sized (`first_map_side != 128`), so loading it under retail dimensions
/// is unsafe (crash guard).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefusedUnknownCustomState {
    /// Unregistered state-header environment.
    pub environment: u32,
    /// First serialized EcoMap side observed in the saved state (`512` for an 8 km city).
    pub state_side: u32,
    /// Retail/vanilla city state side (`128`).
    pub retail_side: u32,
    /// Region directory id resolved from the save path.
    pub region_id: Option<u32>,
    /// City slot uid resolved from the save path.
    pub city_uid: Option<u32>,
}

impl RefusedUnknownCustomState {
    /// Dedicated `region-load` record naming the refusal and the dimensions that made the retail
    /// fallback unsafe. `outcome=refuse` is distinct from the retail-fallback `outcome=reject`.
    pub fn line(&self) -> String {
        let ids = match (self.region_id, self.city_uid) {
            (Some(region_id), Some(city_uid)) => {
                format!("ids=region={region_id} city={city_uid}")
            }
            (Some(region_id), None) => format!("ids=region={region_id}"),
            _ => "ids=region=unknown".to_string(),
        };
        let reason = LoadFailureReason::UnknownStateEnvironment;
        format!(
            "region-load stage=state-header outcome=refuse code={} reason={} env=0x{:08X} \
             state_side={} retail_side={} {ids} detail=\"{REFUSED_CUSTOM_STATE_DETAIL}\"",
            reason.telemetry_code(),
            reason.as_str(),
            self.environment,
            self.state_side,
            self.retail_side,
        )
    }
}

/// UI-facing alert for the latest failed `load-result`.
///
/// Built from the same attribution as the failed `region-load stage=load-result` line and ring
/// entry, so the Base UI can show the concrete `reason`, `code`, `hint` (and optional refusal
/// detail) instead of the retail generic load-failure message. A successful load never creates one
/// and clears any previous alert, keeping Vanilla/retail quiet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadFailureAlert {
    /// Monotonic alert id assigned when the failure is published (`1`, `2`, …); the Base modal
    /// dismisses one id at a time so a repeated failure with a new load re-opens it.
    pub sequence: u64,
    /// Stable reason token (`LoadFailureReason::as_str`, `unattributed` or `add-failed`).
    pub reason: String,
    /// Telemetry code (`102`) or raw retail result (`result=3`) — the same token the ring records.
    pub code: String,
    /// Retail front-end message id the failed result maps to (`10014` or `100142`).
    pub message_id: u32,
    /// Concrete, bounded hint naming the fix (or the observed condition for `unattributed`).
    pub hint: String,
    /// Refusal detail when it adds information beyond `hint` (e.g. the custom-size dimensions).
    pub detail: Option<String>,
    /// Region id resolved for the failed result, when known.
    pub region_id: Option<u32>,
    /// City uid resolved for the failed result, when known.
    pub city_uid: Option<u32>,
    /// State/save environment as `0x%08X`, or `None` when absent/unknown.
    pub environment: Option<String>,
}

/// Maximum number of recent region-load diagnostics retained for the read-only MCP snapshot.
///
/// The ring is bounded so a load loop or a broken device cannot grow the process memory; the MCP
/// reply serializes at most this many entries and stays far below the 64 MiB HTTP response bound.
pub const MAX_LOAD_DIAGNOSTICS: usize = 32;

/// One recent `region-load` diagnostic, carrying the same tokens as its emitted log line.
///
/// `line` is the exact `simoder.region` message line (last message line); the structured fields
/// (`kind`, `reason`, `stage`, `region_id`, `city_uid`, `environment`, `code`, `resource`,
/// `detail`) mirror the `key=value` tokens in that line and never invent a code the log did not
/// emit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadDiagnosticEntry {
    /// Record family: `load-result`, `save-scan`, `state-header` or `dx-failure`.
    pub kind: &'static str,
    /// Stable reason token (`LoadFailureReason::as_str` or `LoadResultKind::as_str`).
    pub reason: &'static str,
    /// Stage token from the log contract (`load-result`, `save-scan`, `state-header`, or the D3D
    /// call stage such as `create-texture`).
    pub stage: &'static str,
    /// Region id when the emitting record carries one.
    pub region_id: Option<u32>,
    /// City uid when the emitting record carries one.
    pub city_uid: Option<u32>,
    /// Save/state environment as `0x%08X`, or `None` when the record has no environment.
    pub environment: Option<String>,
    /// Telemetry code (`102`), retail result (`result=…`), or raw `0x%08X` HRESULT.
    pub code: String,
    /// D3D resource label (`CreateTexture:widthxheight:fmt…:pool…`) or `None`.
    pub resource: Option<String>,
    /// Human detail (failure hint or HRESULT name) or `None`.
    pub detail: Option<String>,
    /// Exact last message line in the same wording as the `simoder.region` log line.
    pub line: String,
    /// Monotonic sequence assigned by the ring when recorded.
    pub sequence: u64,
}

impl LoadDiagnosticEntry {
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "kind": self.kind,
            "reason": self.reason,
            "stage": self.stage,
            "regionId": self.region_id,
            "cityUid": self.city_uid,
            "environment": self.environment,
            "code": self.code,
            "resource": self.resource,
            "detail": self.detail,
            "line": self.line,
            "sequence": self.sequence,
        })
    }
}

/// Bounded in-memory ring of the most recent region-load diagnostics.
///
/// Owned by the shipped loader (never scraped from the log file). Capacity is fixed at
/// [`MAX_LOAD_DIAGNOSTICS`] in production; tests construct a smaller ring.
#[derive(Debug)]
pub struct LoadDiagnosticRing {
    capacity: usize,
    next_sequence: u64,
    entries: VecDeque<LoadDiagnosticEntry>,
}

impl LoadDiagnosticRing {
    /// Create an empty ring retaining at most `capacity` newest entries (`0` is treated as `1`).
    pub const fn new(capacity: usize) -> Self {
        Self {
            capacity: if capacity == 0 { 1 } else { capacity },
            next_sequence: 0,
            entries: VecDeque::new(),
        }
    }

    /// Record one entry, assigning its monotonic sequence and evicting the oldest above capacity.
    pub fn record(&mut self, mut entry: LoadDiagnosticEntry) {
        entry.sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
    }

    /// Serialize the current ring as the read-only MCP `result` object.
    ///
    /// Keys are camelCase; `entries` is oldest-to-newest, `count <= capacity`, and a bounded ring
    /// never emits more than `MAX_LOAD_DIAGNOSTICS` entries.
    pub fn snapshot_json(&self) -> serde_json::Value {
        serde_json::json!({
            "available": true,
            "capacity": self.capacity,
            "count": self.entries.len(),
            "entries": self.entries.iter().map(LoadDiagnosticEntry::to_json).collect::<Vec<_>>(),
        })
    }
}
