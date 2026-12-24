#![forbid(unsafe_code)]

//! Gateway slot statics, address bundle and rejection vocabulary shared by every stub emitter.

use super::*;

/// Absolute-VA slot holding the instance gate's state-header adopter entry point.
///
/// The native installer writes the address of the `extern "cdecl" fn()` that adopts a provisioned
/// state environment here once, before the gate stubs are installed. The emitted gate calls it
/// through `call dword ptr [slot]`, which keeps the stub independent of `rel32` reach to the Rust
/// image and leaves the function address out of the executable code page.
///
/// `0` means no adopter was published. The native lane always stores the slot before emitting the
/// stubs, so the gate never calls a null target; the host tests only inspect the emitted bytes.
pub static STATE_ENVIRONMENT_ADOPTER_SLOT: AtomicU32 = AtomicU32::new(0);

/// Address of [`STATE_ENVIRONMENT_ADOPTER_SLOT`] as the `u32` the emitted gate embeds.
pub fn state_environment_adopter_slot() -> u32 {
    (&raw const STATE_ENVIRONMENT_ADOPTER_SLOT) as usize as u32
}

/// Absolute-VA slot holding the production instance-gate rejection logger.
///
/// The native installer writes the address of
/// `super::gate_log::log_instance_gate_reject` here once, before the gate stubs are installed. The
/// emitted `cEcoGame::InitGame` gate calls it through `call dword ptr [slot]` on its retail-replay
/// branch only, which keeps the shipped stub independent of `rel32` reach to the Rust image and
/// leaves the function address out of the executable code page.
///
/// `0` means no logger was published. As with [`STATE_ENVIRONMENT_ADOPTER_SLOT`] the native lane
/// always stores the slot before emitting the stubs, and the host tests only inspect the bytes.
pub static INSTANCE_GATE_REJECT_LOG_SLOT: AtomicU32 = AtomicU32::new(0);

/// Address of [`INSTANCE_GATE_REJECT_LOG_SLOT`] as the `u32` the emitted gate embeds.
pub fn instance_gate_reject_log_slot() -> u32 {
    (&raw const INSTANCE_GATE_REJECT_LOG_SLOT) as usize as u32
}

/// Last control-map render-target side the render-target-manager loop resolved.
///
/// The `ControlMapRtSide` stub stores the `ebx`/`ebp` side it selected for every matching
/// control-family record (`controlMapRT`, `controlMapRT2`, `controlMap4Cpu`, `controlMapDepth`)
/// immediately before the manager's reuse check. [`crate::region_engine::control_map_boot::report_control_map_rt_created`]
/// reads it once per side change to emit the bounded
/// `control-map-rt-created side=<side> expected=<expected>` diagnostic, so a live run proves which
/// side the family was actually registered at (instead of only which side was requested).
///
/// `0` means the manager has not resolved a control-family record yet.
pub static CONTROL_MAP_RT_CREATED_SIDE: AtomicU32 = AtomicU32::new(0);

/// Address of [`CONTROL_MAP_RT_CREATED_SIDE`] as the `u32` the emitted stub embeds.
pub fn control_map_rt_created_side_slot() -> u32 {
    (&raw const CONTROL_MAP_RT_CREATED_SIDE) as usize as u32
}

/// Absolute-VA slot holding the production process-wide city-gate rejection logger.
///
/// The native installer writes the address of `super::gate_log::log_city_gate_reject` here once,
/// before the gate stubs are installed; every city-gated stub calls it through
/// `call dword ptr [slot]` on its retail-replay branch only.
pub static CITY_GATE_REJECT_LOG_SLOT: AtomicU32 = AtomicU32::new(0);

/// Address of [`CITY_GATE_REJECT_LOG_SLOT`] as the `u32` the emitted gate embeds.
pub fn city_gate_reject_log_slot() -> u32 {
    (&raw const CITY_GATE_REJECT_LOG_SLOT) as usize as u32
}

/// `cEcoGame` environment field used by the instance gate (`[this+0x3D4]`).
///
/// `cEcoGame::Read` stores the EGB environment there (`0x005EDA99`..`0x005EDAA8`) before it calls
/// `cEcoGame::InitGame` (`0x005EDB32`), so every `InitGame` stub sees the environment of the state
/// it is initializing. The custom `CityDimensionProfile` applies only when the active profile's
/// 32-bit environment id matches it; the region game's 128-cell state keeps the retail bytes.
pub const ECO_GAME_ENVIRONMENT_OFFSET: u32 = 0x3D4;

/// Addresses of the shared two-level custom-dimension gate read by the emitted x86 stubs.
///
/// The logical decision has exactly one implementation,
/// [`crate::region_engine::RegionEnvironmentRegistry::is_city_custom_active`]; these four words are the same state
/// it reads, so every gated site consults one predicate instead of a per-site flag:
///
/// - `custom_active`: the profile-level flag byte ([`crate::region_engine::RegionEnvironmentRegistry::is_custom_active`]);
/// - `environment`: the active profile's `environment_id` (`u64`; the high half must be zero
///   because the EGB environment field is a `u32`);
/// - `city_environment`: the EGB environment of the most recently initialized `cEcoGame`
///   (`[cEcoGame+0x3D4]`), published by the shared instance gate on every `cEcoGame::InitGame`;
/// - `city_environment_known`: a one-byte flag that is set once the instance gate has published a
///   real city environment, so a profile id of `0` cannot match the pre-init `0` default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateAddresses {
    /// Absolute VA of the slot holding the instance-gate state-header adopter entry point.
    ///
    /// `cEcoGame::InitGame` publishes the state's EGB environment and then calls this slot
    /// **before** the profile check, so the adopter can activate the profile provisioned for a
    /// declared custom region's state even when no city scope was published before the load
    /// See [`STATE_ENVIRONMENT_ADOPTER_SLOT`].
    pub state_environment_adopter: u32,
    /// `custom_active` flag byte.
    pub custom_active: u32,
    /// Active profile `environment_id` (`u64`).
    pub environment: u32,
    /// Second provisioned environment id of the active profile (`u64`, `0` when none).
    ///
    /// A declared region's state carries the template's **region** environment group, which is
    /// not the city environment the profile was registered for, yet the state's eco maps have the
    /// same custom dimensions. [`crate::region_engine::RegionEnvironmentRegistry::provision_environment_alias`]
    /// records that region group for the profile, and the instance gate accepts either id.
    pub alternate_environment: u32,
    /// Most recently initialized `cEcoGame` EGB environment (`u32`).
    pub city_environment: u32,
    /// One-byte "a `cEcoGame::InitGame` published a city environment" flag.
    pub city_environment_known: u32,
    /// Active custom profile's declared-region alias (`u32`, `0` when none or non-`u32`).
    ///
    /// Read only by `emit_render_city_gate` for the `cTerrainPage::StampTheMaps` write-back
    /// stubs. The state/tile-read gate (`emit_city_gate`) deliberately never reads this word so
    /// the shared donor alias keeps its fail-closed state layout.
    pub render_alias_environment: u32,
    /// Absolute VA of the slot holding the production instance-gate rejection logger.
    ///
    /// The instance-gated stubs call it on their retail-replay branch only; see
    /// [`INSTANCE_GATE_REJECT_LOG_SLOT`] and `region_engine::gate_log`.
    pub instance_reject_log: u32,
    /// Absolute VA of the slot holding the production city-gate rejection logger.
    ///
    /// Every process-wide gated stub calls it on its retail-replay branch only; see
    /// [`CITY_GATE_REJECT_LOG_SLOT`] and `region_engine::gate_log`.
    pub city_reject_log: u32,
}

/// Why an emitted custom-dimension gate replayed retail instead of taking the custom path.
///
/// The production gate stubs embed no reason store; `crate::region_engine::gate_log` derives the reason from
/// the live gate words at the retail-replay branch and prints this vocabulary as the `reason=`
/// token. [`Self::as_str`] is the bounded vocabulary; [`Self::code`] is the stable dedup key
/// (`gate_log` keys one line per load, gate kind and reason).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum GateRejectReason {
    /// The gate opened; the caller executes its custom branch.
    Open = 0,
    /// No non-vanilla `CityDimensionProfile` is selected.
    ProfileInactive = 1,
    /// No `cEcoGame::InitGame` has published a city environment yet.
    CityContextUnknown = 2,
    /// The active profile's 64-bit environment id has a non-zero high half, so it cannot match the
    /// 32-bit EGB environment field.
    NonU32ProfileEnvironment = 3,
    /// The provisioned alias' 64-bit id has a non-zero high half.
    NonU32AlternateEnvironment = 4,
    /// Neither the profile id nor its provisioned alias equals the compared environment.
    EnvironmentMismatch = 5,
    /// A per-map serialized-cell count did not equal the map object's `width * height`.
    CountMismatch = 6,
    /// A per-map expected dimension is not the active profile's `eco_side`.
    DimensionsUnsupported = 7,
    /// The per-map check refused the map but the serialized count was not observed.
    ObservedCountUnknown = 8,
    /// The per-map expected `width`/`height` could not be read from the map object.
    DimensionsUnreadable = 9,
    /// The per-map check refused the map although the dimensions and count matched.
    CheckRefused = 10,
}

impl GateRejectReason {
    /// Every reason, in stored-code order.
    pub const ALL: [Self; 11] = [
        Self::Open,
        Self::ProfileInactive,
        Self::CityContextUnknown,
        Self::NonU32ProfileEnvironment,
        Self::NonU32AlternateEnvironment,
        Self::EnvironmentMismatch,
        Self::CountMismatch,
        Self::DimensionsUnsupported,
        Self::ObservedCountUnknown,
        Self::DimensionsUnreadable,
        Self::CheckRefused,
    ];

    /// The stable `u32` code used as the gate-log dedup key.
    pub const fn code(self) -> u32 {
        self as u32
    }

    /// Decode a stored code; unknown values are `None` (never guessed).
    pub const fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Open),
            1 => Some(Self::ProfileInactive),
            2 => Some(Self::CityContextUnknown),
            3 => Some(Self::NonU32ProfileEnvironment),
            4 => Some(Self::NonU32AlternateEnvironment),
            5 => Some(Self::EnvironmentMismatch),
            6 => Some(Self::CountMismatch),
            7 => Some(Self::DimensionsUnsupported),
            8 => Some(Self::ObservedCountUnknown),
            9 => Some(Self::DimensionsUnreadable),
            10 => Some(Self::CheckRefused),
            _ => None,
        }
    }

    /// The bounded gate-log vocabulary for this reason.
    ///
    /// Both non-`u32` rejects name the same failing condition (`non-u32-env`), because the log line
    /// is a decision diagnostic, not a per-word dump.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "none",
            Self::ProfileInactive => "profile-inactive",
            Self::CityContextUnknown => "city-context-unknown",
            Self::NonU32ProfileEnvironment | Self::NonU32AlternateEnvironment => "non-u32-env",
            Self::EnvironmentMismatch => "env-mismatch",
            Self::CountMismatch => "count-mismatch",
            Self::DimensionsUnsupported => "dims-unsupported",
            Self::ObservedCountUnknown => "count-unobserved",
            Self::DimensionsUnreadable => "dims-unreadable",
            Self::CheckRefused => "check-refused",
        }
    }

    /// Whether the gate/check accepted.
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}
