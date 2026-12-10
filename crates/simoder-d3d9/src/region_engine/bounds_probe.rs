//! Dev-only observation of the `cEcoGame` `PlayArea`/`PlayCell` fields and the
//! `cEcoGame::Read` failure branches (`engine-hook-probe` only).
//!
//! Stage 2 of `MiamiCenter/Simoder#41` needs three facts the offline image cannot settle:
//! whether `EcoGameBounds` actually writes the `PlayArea` mirror on a city load, which
//! serialized-cell-count check the retail `cEcoGame::Read` runs per EcoMap, and which of its
//! branches rejects a custom-dimension city. The probe build therefore installs, behind the
//! existing `engine-hook-probe` feature (off in every release profile):
//!
//! - an entry/exit observer on `cEcoGame::Read` (`0x005ED820`) that logs one `REGION_ECO_READ`
//!   line with the loader result, the six-float `PlayArea` mirror at `+0x41C`, the six derived
//!   play-cell fields at `+0x434` and the patched `mMapBounds` pair at `+0x44C`;
//! - an observer on the per-map serialized-cell-count check (`0x00618030`) that logs one
//!   `REGION_ECO_MAPCHECK` line with the map object's expected `width x height` and the result;
//! - one marker stub per conditional failure branch in `cEcoGame::Read` that stores the taken
//!   branch id in [`FAILURE_SITE`], so the `Read` observer can name the exact check.
//!
//! Nothing here mutates game state and no memory is read by this module: it only holds the
//! verified `10.3.6.0` addresses/prefixes, the failure-branch table, the lock-free record
//! consumed by the probe stubs, and the stable one-line log formats.
//!
//! # Verified branch table
//!
//! All 16 entries were read from the decrypted live `10.3.6.0` image
//! (`.analysis/city-load-102/live-image2.bin`, sha256
//! `f48672523a467f63eb0057163a6baced00a03347cda544ff010fe5cd1923c365`, `.text` at RVA `0x1000`).
//! Each is a complete 6-byte `0F 8x rel32` conditional jump in `cEcoGame::Read`
//! (absolute VAs `0x005ED820`..`0x005EE4A8`) whose target is one of the three shared failure
//! epilogues. The condition byte is preserved so the marker stub re-executes the original branch
//! and only records the id when the retail condition is actually taken.
//!
//! # Address convention
//!
//! [`resolve_target`](crate::hooks::spec::resolve_target) verifies a pinned prefix at
//! `image_base + rva` inside `.text`, so every authored address in this module is a
//! **module-relative RVA** (`absolute VA - 0x00400000`). The checked-in fixture
//! `tests/fixtures/simcity-10.3.6.0-probe-slices.txt` carries the absolute live-image VAs and the
//! exact bytes; the tests below assert the RVA conversion, the byte prefix, the branch target
//! displacement, and a real `VerifiedHint` resolution through the same resolver the installer
//! uses, so an absolute-VA-as-RVA mistake fails offline instead of only at deploy time.

use std::sync::atomic::AtomicU32;

/// `cEcoGame::Read` entry in the verified `SimCity.exe 10.3.6.0`, as a **module-relative RVA**
/// (`VA 0x005ED820 - image_base 0x00400000`).
///
/// The hook resolver checks a pinned prefix at `image_base + rva` inside `.text`, so authored
/// addresses here must be RVAs, not the absolute live-image VAs used in the analysis notes.
pub(crate) const ECO_GAME_READ_RVA: u32 = 0x001E_D820;

/// Verified `cEcoGame::Read` prologue: `sub esp,38Ch` (`81 EC 8C 03 00 00`).
///
/// The six stolen bytes are one complete instruction, so the detour window is instruction-aligned.
pub(crate) const ECO_GAME_READ_PREFIX: &[u8] = &[0x81, 0xEC, 0x8C, 0x03, 0x00, 0x00];

/// Per-EcoMap serialized-cell-count check, module-relative RVA (`VA 0x00618030`).
pub(crate) const ECO_MAP_COUNT_CHECK_RVA: u32 = 0x0021_8030;

/// Verified check prologue: `push ebx; push ebp; push edi; mov edi,[esp+10h]`
/// (`53 55 57 8B 7C 24 10`), a complete 7-byte instruction sequence.
pub(crate) const ECO_MAP_COUNT_CHECK_PREFIX: &[u8] =
    &[0x53, 0x55, 0x57, 0x8B, 0x7C, 0x24, 0x10];

/// `cEcoGame` offset of the six-float `PlayArea` mirror the `EcoGameBounds` stub rewrites.
pub(crate) const PLAY_AREA_MIRROR_OFFSET: usize = 0x41C;

/// `cEcoGame` offset of the six derived play-cell floats (`min.xyz`, `min.xy + one cell`, `max.z`).
pub(crate) const PLAY_CELL_FIELDS_OFFSET: usize = 0x434;

/// `cEcoGame` offset of the `mMapBounds` `int32` pair (`[128,128]` retail, patched to the profile).
pub(crate) const MAP_BOUNDS_OFFSET: usize = 0x44C;

/// Total number of marked conditional failure branches in `cEcoGame::Read`.
pub(crate) const READ_FAILURE_BRANCH_COUNT: usize = READ_FAILURE_BRANCHES.len();

/// One conditional failure branch inside `cEcoGame::Read`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReadFailureBranch {
    /// Stable id written to [`FAILURE_SITE`] when this branch is taken.
    pub id: u32,
    /// Entry module-relative RVA (`absolute VA - 0x00400000`) of the 6-byte `0F 8x rel32` branch.
    pub rva: u32,
    /// The complete 6 source bytes of the branch (verified against the live image).
    pub prefix: &'static [u8],
    /// Second opcode byte (`0x84` `je`, `0x87` `ja`, `0x8C` `jl`, `0x8D` `jge`).
    pub condition: u8,
    /// Module-relative RVA of the shared failure epilogue the branch targets.
    pub target_rva: u32,
    /// Human-readable name of the rejected condition, logged by the `Read` observer.
    pub label: &'static str,
}

/// Shared failure epilogue for the main `cEcoGame::Read` checks.
const READ_FAILURE_EPILOGUE: u32 = 0x001E_E456;
/// Failure epilogue of the unit-table index checks.
const UNIT_INDEX_FAILURE_EPILOGUE: u32 = 0x001E_E404;
/// Failure epilogue of the per-unit record reader.
const UNIT_RECORD_FAILURE_EPILOGUE: u32 = 0x001E_E3AE;

/// Every conditional branch in `cEcoGame::Read` that reaches a failure epilogue.
///
/// Ordered by code address; the labels state the retail condition that rejects the city.
pub(crate) const READ_FAILURE_BRANCHES: &[ReadFailureBranch] = &[
    ReadFailureBranch {
        id: 1,
        rva: 0x001E_DB39,
        prefix: &[0x0F, 0x84, 0x17, 0x09, 0x00, 0x00],
        condition: 0x84,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "InitGame returned false",
    },
    ReadFailureBranch {
        id: 2,
        rva: 0x001E_DBDB,
        prefix: &[0x0F, 0x87, 0x75, 0x08, 0x00, 0x00],
        condition: 0x87,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "EcoMap version not in 3..=4",
    },
    ReadFailureBranch {
        id: 3,
        rva: 0x001E_DD68,
        prefix: &[0x0F, 0x87, 0xE8, 0x06, 0x00, 0x00],
        condition: 0x87,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "EcoMap storage version not in 10..=13",
    },
    ReadFailureBranch {
        id: 4,
        rva: 0x001E_DE28,
        prefix: &[0x0F, 0x8C, 0x28, 0x06, 0x00, 0x00],
        condition: 0x8C,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "unit index < 0",
    },
    ReadFailureBranch {
        id: 5,
        rva: 0x001E_DE32,
        prefix: &[0x0F, 0x8D, 0x1E, 0x06, 0x00, 0x00],
        condition: 0x8D,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "unit index >= count",
    },
    ReadFailureBranch {
        id: 6,
        rva: 0x001E_DE57,
        prefix: &[0x0F, 0x84, 0xF9, 0x05, 0x00, 0x00],
        condition: 0x84,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "unit EcoMap read failed (0x622960)",
    },
    ReadFailureBranch {
        id: 7,
        rva: 0x001E_DF82,
        prefix: &[0x0F, 0x84, 0xCE, 0x04, 0x00, 0x00],
        condition: 0x84,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "path set read failed (0x612430)",
    },
    ReadFailureBranch {
        id: 8,
        rva: 0x001E_DFFF,
        prefix: &[0x0F, 0x87, 0x51, 0x04, 0x00, 0x00],
        condition: 0x87,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "map flags version > 3",
    },
    ReadFailureBranch {
        id: 9,
        rva: 0x001E_E0B0,
        prefix: &[0x0F, 0x8C, 0x4E, 0x03, 0x00, 0x00],
        condition: 0x8C,
        target_rva: UNIT_INDEX_FAILURE_EPILOGUE,
        label: "unit-table index < 0",
    },
    ReadFailureBranch {
        id: 10,
        rva: 0x001E_E0BA,
        prefix: &[0x0F, 0x8D, 0x44, 0x03, 0x00, 0x00],
        condition: 0x8D,
        target_rva: UNIT_INDEX_FAILURE_EPILOGUE,
        label: "unit-table index >= count",
    },
    ReadFailureBranch {
        id: 11,
        rva: 0x001E_E0E4,
        prefix: &[0x0F, 0x84, 0xC4, 0x02, 0x00, 0x00],
        condition: 0x84,
        target_rva: UNIT_RECORD_FAILURE_EPILOGUE,
        label: "unit record read failed (0x61BBA0)",
    },
    ReadFailureBranch {
        id: 12,
        rva: 0x001E_E127,
        prefix: &[0x0F, 0x84, 0x29, 0x03, 0x00, 0x00],
        condition: 0x84,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "zone map read failed (0x6184D0)",
    },
    ReadFailureBranch {
        id: 13,
        rva: 0x001E_E144,
        prefix: &[0x0F, 0x84, 0x0C, 0x03, 0x00, 0x00],
        condition: 0x84,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "zone table read failed (0x623780)",
    },
    ReadFailureBranch {
        id: 14,
        rva: 0x001E_E174,
        prefix: &[0x0F, 0x87, 0xDC, 0x02, 0x00, 0x00],
        condition: 0x87,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "record version not in 8..=9",
    },
    ReadFailureBranch {
        id: 15,
        rva: 0x001E_E1BD,
        prefix: &[0x0F, 0x84, 0x93, 0x02, 0x00, 0x00],
        condition: 0x84,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "zone record read failed (0x6240A0)",
    },
    ReadFailureBranch {
        id: 16,
        rva: 0x001E_E34F,
        prefix: &[0x0F, 0x84, 0x01, 0x01, 0x00, 0x00],
        condition: 0x84,
        target_rva: READ_FAILURE_EPILOGUE,
        label: "path-set read failed (0x609880)",
    },
];

/// Last failure-branch id taken inside `cEcoGame::Read` (`0` = no failure branch taken).
///
/// Written by the probe marker stubs and reset by the `Read` observer at entry.
pub(crate) static FAILURE_SITE: AtomicU32 = AtomicU32::new(0);

/// Number of `cEcoGame::Read` calls observed by the probe build.
pub(crate) static READ_CALLS: AtomicU32 = AtomicU32::new(0);

/// Resolve the human-readable name of a failure-branch id.
pub(crate) fn failure_label(id: u32) -> &'static str {
    READ_FAILURE_BRANCHES
        .iter()
        .find(|branch| branch.id == id)
        .map_or("none", |branch| branch.label)
}

// ---------------------------------------------------------------------------------------------
// Load-result and terrain-stage observers
//
// `cEcoGame::Read` succeeding only moves the refusal downstream: `cGameAppMode` posts the load
// result through `SendRegionLoadResult`/`EndRegionLoad`, and the terrain stage still reads the
// script `MapBounds` property and builds terrain maps from it. These observers are passive entry
// detours; each caller-capture stub stores `[esp]` (the retail return address) immediately before
// the Rust observer runs, so the log names the call site as `caller_rva = caller_va - image_base`.
// ---------------------------------------------------------------------------------------------

/// `SC::cGameAppMode::SendRegionLoadResult` (absolute VA `0x00631F80`), `stdcall`, 1 argument:
/// the load result code (`0` -> message `10013`, `3` -> `100142`, anything else -> `10014`).
pub(crate) const SEND_REGION_LOAD_RESULT_RVA: u32 = 0x0023_1F80;

/// Verified entry bytes: `mov eax,[esp+4]; test eax,eax` (6-byte window, next `jne`).
pub(crate) const SEND_REGION_LOAD_RESULT_PREFIX: &[u8] = &[0x8B, 0x44, 0x24, 0x04, 0x85, 0xC0];

/// `SC::cGameAppMode::EndRegionLoad` (absolute VA `0x00632C90`), `thiscall`, 2 arguments,
/// `ret 8`; it forwards its first argument to `SendRegionLoadResult`.
pub(crate) const END_REGION_LOAD_RVA: u32 = 0x0023_2C90;

/// Verified entry bytes: `push ebx; push esi; push edi; mov edi,[esp+10h]` (7-byte window).
pub(crate) const END_REGION_LOAD_PREFIX: &[u8] = &[0x53, 0x56, 0x57, 0x8B, 0x7C, 0x24, 0x10];

/// Generic property-array helper (absolute VA `0x00431870`), `cdecl`, 4 arguments returning `AL`;
/// `arg1` = property manager wrapper, `arg2` = property id, `arg3` = `out count*`,
/// `arg4` = `out data*`.
pub(crate) const MAP_BOUNDS_PROPERTY_RVA: u32 = 0x0003_1870;

/// Verified entry bytes: `mov ecx,[esp+4]; test ecx,ecx` (6-byte window).
pub(crate) const MAP_BOUNDS_PROPERTY_PREFIX: &[u8] = &[0x8B, 0x4C, 0x24, 0x04, 0x85, 0xC9];

/// `MapBounds` property id observed by [`MAP_BOUNDS_PROPERTY_RVA`].
pub(crate) const MAP_BOUNDS_PROPERTY_ID: u32 = 0x0D4A_E7FE;

/// Terrain bounds stage containing the `MapBounds` reader at absolute VA `0x005FAFC7`
/// (function entry absolute VA `0x005FAD20`), `thiscall`, 3 arguments, `ret 12`.
pub(crate) const TERRAIN_BOUNDS_STAGE_RVA: u32 = 0x001F_AD20;

/// Verified entry bytes: `sub esp,68h; push ebx; push ebp; push esi; mov ebp,ecx` (8-byte window).
pub(crate) const TERRAIN_BOUNDS_STAGE_PREFIX: &[u8] =
    &[0x83, 0xEC, 0x68, 0x53, 0x55, 0x56, 0x8B, 0xE9];

/// Terrain map builder `0x006EF430` (`thiscall`, 4 arguments, `ret 10h`) called by the mip-size
/// stage at absolute VA `0x006F18B9`/`0x006F18D6` with `(width, height, count, mip count)`.
pub(crate) const TERRAIN_MAP_BUILD_RVA: u32 = 0x002E_F430;

/// Verified entry bytes: `push -1; push 0C4CFF8h` (SEH prologue, 7-byte window).
pub(crate) const TERRAIN_MAP_BUILD_PREFIX: &[u8] =
    &[0x6A, 0xFF, 0x68, 0xF8, 0xCF, 0xC4, 0x00];

/// Big-endian `u32` stream reader (`cdecl`, 3 arguments, `AL` result, absolute VA `0x008F15A0`).
///
/// `arg1` = stream object, `arg2` = out `u32*`, `arg3` = 1 to skip the byte swap. The per-EcoMap
/// serialized-count check calls it at `0x00618041` to read the map's cell count; observing the
/// value distinguishes a dimension mismatch from a serialization/count mismatch.
pub(crate) const READ_BE32_RVA: u32 = 0x004F_15A0;

/// Verified entry bytes: `mov ecx,[esp+4]; mov eax,[ecx]` (6-byte window).
pub(crate) const READ_BE32_PREFIX: &[u8] = &[0x8B, 0x4C, 0x24, 0x04, 0x8B, 0x01];

/// `cEcoGame::InitGame` (absolute VA `0x005E8EF0`, `thiscall`, 3 stack args, `ret 0Ch`).
///
/// Runs after the EGB header has been parsed and before the per-map reads; its three arguments
/// are passed straight into the scripts-object factory (`0x005C9530`), so one of them identifies
/// the state being loaded (game/scripts identity or environment). Logging them names the state
/// family without guessing from the map data.
pub(crate) const ECO_GAME_INIT_RVA: u32 = 0x001E_8EF0;

/// Verified entry bytes: `mov eax,[esp+0Ch]; mov edx,[esp+4]` (8-byte window).
pub(crate) const ECO_GAME_INIT_PREFIX: &[u8] = &[0x8B, 0x44, 0x24, 0x0C, 0x8B, 0x54, 0x24, 0x04];

/// Caller-return-address range of the EGB header reads inside `cEcoGame::Read`
/// (`0x005ED820`..`0x005EDB32`); used to log the raw header fields, including the environment.
pub(crate) const ECO_GAME_HEADER_READ_RANGE: (u32, u32) = (0x001E_D820, 0x001E_DB32);

/// Return address (module-relative) of the serialized-count read inside the count check
/// (`0x00618046`), used to filter the generic stream reader to that one call.
pub(crate) const MAP_COUNT_READ_CALLER_RVA: u32 = 0x0021_8046;

/// Runtime image base of the verified `SimCity.exe 10.3.6.0`, set by the probe installer.
///
/// Observers convert captured absolute addresses to module-relative RVAs with this value.
pub(crate) static IMAGE_BASE: AtomicU32 = AtomicU32::new(0);

/// Store the runtime image base used by every probe address conversion.
pub(crate) fn set_image_base(image_base: u32) {
    IMAGE_BASE.store(image_base, std::sync::atomic::Ordering::Release);
}

/// Runtime image base captured by [`set_image_base`].
pub(crate) fn image_base() -> u32 {
    IMAGE_BASE.load(std::sync::atomic::Ordering::Acquire)
}

/// Retail return address captured on entry to `SendRegionLoadResult`.
pub(crate) static SEND_RESULT_CALLER: AtomicU32 = AtomicU32::new(0);
/// Retail return address captured on entry to `EndRegionLoad`.
pub(crate) static END_LOAD_CALLER: AtomicU32 = AtomicU32::new(0);
/// Retail return address captured on entry to the `MapBounds` property helper.
pub(crate) static MAP_BOUNDS_CALLER: AtomicU32 = AtomicU32::new(0);
/// Retail return address captured on entry to the terrain bounds stage.
pub(crate) static TERRAIN_STAGE_CALLER: AtomicU32 = AtomicU32::new(0);
/// Retail return address captured on entry to the terrain map builder.
pub(crate) static TERRAIN_MAP_CALLER: AtomicU32 = AtomicU32::new(0);
/// Retail return address captured on entry to the big-endian stream reader.
pub(crate) static READ_BE32_CALLER: AtomicU32 = AtomicU32::new(0);
/// Retail return address captured on entry to `cEcoGame::InitGame`.
pub(crate) static INIT_CALLER: AtomicU32 = AtomicU32::new(0);

/// Render a captured caller return address as `caller_va=0x… caller_rva=0x…`.
pub(crate) fn caller_pair(caller_va: u32) -> String {
    let rva = caller_va.wrapping_sub(image_base());
    format!("caller_va=0x{caller_va:08X} caller_rva=0x{rva:08X}")
}

/// One `SC::cGameAppMode::SendRegionLoadResult` observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LoadResultSample {
    /// Captured absolute return address of the caller.
    pub caller_va: u32,
    /// The load result code the caller posted.
    pub result: u32,
}

/// Stable prefix of a load-result observation record.
pub(crate) const LOAD_RESULT_RECORD_PREFIX: &str = "REGION_LOAD_RESULT";

impl LoadResultSample {
    /// Retail message id posted for this result code (`0` success, `3` fail-add, else fail).
    pub(crate) fn message_id(&self) -> u32 {
        match self.result {
            0 => 10013,
            3 => 100142,
            _ => 10014,
        }
    }

    /// Render the one-line record.
    pub(crate) fn record(&self) -> String {
        format!(
            "{LOAD_RESULT_RECORD_PREFIX} {} result={} message_id={}",
            caller_pair(self.caller_va),
            self.result,
            self.message_id()
        )
    }
}

/// One `SC::cGameAppMode::EndRegionLoad` observation (entry arguments and post-return state).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EndRegionLoadSample {
    /// Captured absolute return address of the caller.
    pub caller_va: u32,
    /// `this` pointer of `cGameAppMode`.
    pub this_ptr: usize,
    /// First stack argument (the result code forwarded to `SendRegionLoadResult`).
    pub result: u32,
    /// Second stack argument (retail flag at `[this+1ECh]` path).
    pub flag: u32,
    /// Post-return `[this+17Ch]`, `[this+180h]`, `[this+1ECh]` when readable.
    pub state: Option<[u32; 3]>,
}

/// Stable prefix of an `EndRegionLoad` observation record.
pub(crate) const END_LOAD_RECORD_PREFIX: &str = "REGION_END_LOAD";

impl EndRegionLoadSample {
    /// Render the one-line record.
    pub(crate) fn record(&self) -> String {
        let state = self.state.map_or_else(
            || "unreadable".to_string(),
            |[pending, code, loading]| format!("({pending},{code},{loading})"),
        );
        format!(
            "{END_LOAD_RECORD_PREFIX} {} this=0x{:08X} result={} flag={} state={state}",
            caller_pair(self.caller_va),
            self.this_ptr,
            self.result,
            self.flag
        )
    }
}

/// One `MapBounds` property read (the 2048-derived script value still consumed by terrain code).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MapBoundsReadSample {
    /// Captured absolute return address of the caller.
    pub caller_va: u32,
    /// `out count` the helper wrote (`None` when unreadable).
    pub count: Option<i32>,
    /// First two `int32` values of the returned property array (`None` when unreadable).
    pub values: Option<[i32; 2]>,
    /// Helper result (`true` = property array read succeeded).
    pub ok: bool,
}

/// Stable prefix of a `MapBounds` read record.
pub(crate) const MAP_BOUNDS_RECORD_PREFIX: &str = "REGION_MAPBOUNDS_READ";

impl MapBoundsReadSample {
    /// Render the one-line record.
    pub(crate) fn record(&self) -> String {
        let count = self
            .count
            .map_or_else(|| "unreadable".to_string(), |count| count.to_string());
        let values = self.values.map_or_else(
            || "unreadable".to_string(),
            |[x, y]| format!("({x},{y})"),
        );
        format!(
            "{MAP_BOUNDS_RECORD_PREFIX} {} count={count} values={values} ok={}",
            caller_pair(self.caller_va),
            self.ok
        )
    }
}

/// One terrain bounds stage observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TerrainStageSample {
    /// Captured absolute return address of the caller.
    pub caller_va: u32,
    /// `this` pointer of the stage object.
    pub this_ptr: usize,
    /// The three forwarded stack arguments.
    pub args: [usize; 3],
}

/// Stable prefix of a terrain bounds stage record.
pub(crate) const TERRAIN_STAGE_RECORD_PREFIX: &str = "REGION_TERRAIN_STAGE";

impl TerrainStageSample {
    /// Render the one-line record.
    pub(crate) fn record(&self) -> String {
        format!(
            "{TERRAIN_STAGE_RECORD_PREFIX} {} this=0x{:08X} args=(0x{:08X},0x{:08X},0x{:08X})",
            caller_pair(self.caller_va),
            self.this_ptr,
            self.args[0],
            self.args[1],
            self.args[2]
        )
    }
}

/// One terrain map builder observation (the mip-size stage's computed map dimensions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TerrainMapSample {
    /// Captured absolute return address of the caller.
    pub caller_va: u32,
    /// `this` = the terrain map object.
    pub this_ptr: usize,
    /// Forwarded stack arguments `(width, height, count, mip count)`.
    pub args: [u32; 4],
    /// Post-return `[this+10h]`, `[this+14h]`, `[this+18h]`, `[this+1Ch]`.
    pub dims: Option<[i32; 4]>,
}

/// One terrain map builder record prefix.
pub(crate) const TERRAIN_MAP_RECORD_PREFIX: &str = "REGION_TERRAIN_MAP";

impl TerrainMapSample {
    /// Render the one-line record.
    pub(crate) fn record(&self) -> String {
        let dims = self.dims.map_or_else(
            || "unreadable".to_string(),
            |[a, b, c, d]| format!("({a},{b},{c},{d})"),
        );
        format!(
            "{TERRAIN_MAP_RECORD_PREFIX} {} this=0x{:08X} args=({},{},{},{}) dims={dims}",
            caller_pair(self.caller_va),
            self.this_ptr,
            self.args[0],
            self.args[1],
            self.args[2],
            self.args[3]
        )
    }
}

/// One `cEcoGame::Read` observation rendered as a single `REGION_ECO_READ` log line.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EcoGameReadSample {
    /// Address of the `cEcoGame` instance.
    pub this_ptr: usize,
    /// Loader result (`1` = read succeeded, `0` = the city load is refused).
    pub result: u8,
    /// Taken failure-branch id (`0` when none was recorded).
    pub failure_site: u32,
    /// `mMapBounds` pair at `+0x44C` (`None` when unreadable).
    pub grid: Option<[i32; 2]>,
    /// Six-float `PlayArea` mirror at `+0x41C` (`None` when unreadable).
    pub play_area: Option<[f32; 6]>,
    /// Six derived play-cell floats at `+0x434` (`None` when unreadable).
    pub play_cell: Option<[f32; 6]>,
}

/// Stable prefix of a `cEcoGame::Read` observation record.
pub(crate) const READ_RECORD_PREFIX: &str = "REGION_ECO_READ";

impl EcoGameReadSample {
    /// Render the one-line record; `None` values render as `unreadable`.
    pub(crate) fn record(&self) -> String {
        format!(
            "{READ_RECORD_PREFIX} this=0x{:08X} result={} failure_site={} failure={} grid={} mirror={} derived={}",
            self.this_ptr,
            self.result,
            self.failure_site,
            failure_label(self.failure_site),
            pair(self.grid),
            six(self.play_area),
            six(self.play_cell),
        )
    }
}

/// One per-EcoMap serialized-cell-count check observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EcoMapCheckSample {
    /// Address of the `cEcoMap` instance.
    pub this_ptr: usize,
    /// Expected width from `[this+8]` (`None` when unreadable).
    pub width: Option<i32>,
    /// Expected height from `[this+0Ch]` (`None` when unreadable).
    pub height: Option<i32>,
    /// Check result (`1` = the serialized cell count matches `width * height`).
    pub result: u8,
}

/// Stable prefix of a per-map count-check record.
pub(crate) const MAP_CHECK_RECORD_PREFIX: &str = "REGION_ECO_MAPCHECK";

impl EcoMapCheckSample {
    /// Render the one-line record.
    pub(crate) fn record(&self) -> String {
        let expected = match (self.width, self.height) {
            (Some(width), Some(height)) => format!("{width}x{height} count={}", width.saturating_mul(height)),
            _ => "unreadable".to_string(),
        };
        format!(
            "{MAP_CHECK_RECORD_PREFIX} this=0x{:08X} expected={expected} result={}",
            self.this_ptr, self.result
        )
    }
}

/// One raw serialized-cell-count read (the value the per-map check compares to `width*height`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MapCountReadSample {
    /// Captured absolute return address of the caller.
    pub caller_va: u32,
    /// The big-endian `u32` the stream reader decoded (`None` when unreadable).
    pub count: Option<u32>,
    /// Stream-reader result (`true` = the four bytes were read).
    pub ok: bool,
}

/// Stable prefix of a raw serialized-count record.
pub(crate) const MAP_COUNT_READ_RECORD_PREFIX: &str = "REGION_ECO_MAPCOUNT_RAW";

impl MapCountReadSample {
    /// Render the one-line record.
    pub(crate) fn record(&self) -> String {
        let count = self
            .count
            .map_or_else(|| "unreadable".to_string(), |count| count.to_string());
        format!(
            "{MAP_COUNT_READ_RECORD_PREFIX} {} count={count} ok={}",
            caller_pair(self.caller_va),
            self.ok
        )
    }
}

/// One EGB header-field read observed inside `cEcoGame::Read` (values decode the state identity).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EcoStreamHeaderSample {
    /// Captured absolute return address of the read inside `Read`.
    pub caller_va: u32,
    /// The big-endian `u32` the stream reader decoded (`None` when unreadable).
    pub value: Option<u32>,
    /// Stream-reader result (`true` = the four bytes were read).
    pub ok: bool,
}

/// Stable prefix of an EGB header-field record.
pub(crate) const ECO_STREAM_HEADER_RECORD_PREFIX: &str = "REGION_ECO_STREAM_HEADER";

impl EcoStreamHeaderSample {
    /// Render the one-line record.
    pub(crate) fn record(&self) -> String {
        let value = self
            .value
            .map_or_else(|| "unreadable".to_string(), |value| format!("0x{value:08X}"));
        format!(
            "{ECO_STREAM_HEADER_RECORD_PREFIX} {} value={value} ok={}",
            caller_pair(self.caller_va),
            self.ok
        )
    }
}

/// One `cEcoGame::InitGame` observation; its arguments identify the state being initialized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EcoGameInitSample {
    /// Captured absolute return address of the caller.
    pub caller_va: u32,
    /// Address of the `cEcoGame` instance.
    pub this_ptr: usize,
    /// The three forwarded stack arguments.
    pub args: [usize; 3],
    /// `[this+0x10]` (scripts object), `[this+0x14]`, `[this+0x404]`, `[this+0x3D4]`,
    /// `[this+0x544]` when readable.
    pub fields: Option<[u32; 5]>,
}

/// Stable prefix of a `cEcoGame::InitGame` record.
pub(crate) const ECO_GAME_INIT_RECORD_PREFIX: &str = "REGION_ECO_INIT";

impl EcoGameInitSample {
    /// Render the one-line record.
    pub(crate) fn record(&self) -> String {
        let fields = self.fields.map_or_else(
            || "unreadable".to_string(),
            |[scripts, at14, at404, at3d4, at544]| {
                format!("(0x{scripts:08X},0x{at14:08X},0x{at404:08X},0x{at3d4:08X},0x{at544:08X})")
            },
        );
        format!(
            "{ECO_GAME_INIT_RECORD_PREFIX} {} this=0x{:08X} args=(0x{:08X},0x{:08X},0x{:08X}) fields={fields}",
            caller_pair(self.caller_va),
            self.this_ptr,
            self.args[0],
            self.args[1],
            self.args[2]
        )
    }
}

fn pair(values: Option<[i32; 2]>) -> String {
    values.map_or_else(
        || "unreadable".to_string(),
        |[x, y]| format!("({x},{y})"),
    )
}

fn six(values: Option<[f32; 6]>) -> String {
    values.map_or_else(
        || "unreadable".to_string(),
        |[a, b, c, d, e, f]| format!("({a:.3},{b:.3},{c:.3},{d:.3},{e:.3},{f:.3})"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_branch_table_is_complete_and_consistent() {
        assert_eq!(READ_FAILURE_BRANCH_COUNT, 16);
        let mut ids = Vec::new();
        let mut rvas = Vec::new();
        for branch in READ_FAILURE_BRANCHES {
            assert_eq!(branch.prefix.len(), 6, "branch {} prefix", branch.id);
            assert_eq!(branch.prefix[0], 0x0F, "branch {} opcode", branch.id);
            assert_eq!(branch.prefix[1], branch.condition, "branch {} condition", branch.id);
            assert!(
                matches!(branch.condition, 0x84 | 0x87 | 0x8C | 0x8D),
                "branch {} has a non-mapped condition",
                branch.id
            );
            assert!(
                branch.target_rva == READ_FAILURE_EPILOGUE
                    || branch.target_rva == UNIT_INDEX_FAILURE_EPILOGUE
                    || branch.target_rva == UNIT_RECORD_FAILURE_EPILOGUE,
                "branch {} targets an unknown epilogue",
                branch.id
            );
            assert!(branch.rva >= ECO_GAME_READ_RVA, "branch {} outside Read", branch.id);
            ids.push(branch.id);
            rvas.push(branch.rva);
        }
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), READ_FAILURE_BRANCH_COUNT, "duplicate failure-branch id");
        rvas.sort_unstable();
        rvas.dedup();
        assert_eq!(rvas.len(), READ_FAILURE_BRANCH_COUNT, "duplicate failure-branch RVA");
    }

    #[test]
    fn read_record_formats_every_observed_field() {
        let sample = EcoGameReadSample {
            this_ptr: 0x1234_5678,
            result: 0,
            failure_site: 2,
            grid: Some([512, 512]),
            play_area: Some([-4096.0, -4096.0, -1024.0, 4096.0, 4096.0, 1024.0]),
            play_cell: Some([-4096.0, -4096.0, -1024.0, -4080.0, -4080.0, 1024.0]),
        };
        let record = sample.record();
        assert!(record.starts_with("REGION_ECO_READ this=0x12345678 result=0"));
        assert!(record.contains("failure_site=2 failure=EcoMap version not in 3..=4"));
        assert!(record.contains("grid=(512,512)"));
        assert!(record.contains("mirror=(-4096.000,-4096.000,-1024.000,4096.000,4096.000,1024.000)"));
        assert!(record.contains("derived=(-4096.000,-4096.000,-1024.000,-4080.000,-4080.000,1024.000)"));
    }

    #[test]
    fn unreadable_fields_and_unknown_sites_stay_explicit() {
        let sample = EcoGameReadSample {
            this_ptr: 0,
            result: 1,
            failure_site: 0,
            grid: None,
            play_area: None,
            play_cell: None,
        };
        assert_eq!(
            sample.record(),
            "REGION_ECO_READ this=0x00000000 result=1 failure_site=0 failure=none \
             grid=unreadable mirror=unreadable derived=unreadable"
        );
        assert_eq!(failure_label(99), "none");
    }

    #[test]
    fn map_check_record_includes_expected_count_or_unreadable() {
        let readable = EcoMapCheckSample {
            this_ptr: 0x00AB_CDEF,
            width: Some(512),
            height: Some(512),
            result: 1,
        };
        assert_eq!(
            readable.record(),
            "REGION_ECO_MAPCHECK this=0x00ABCDEF expected=512x512 count=262144 result=1"
        );
        let unreadable = EcoMapCheckSample {
            this_ptr: 1,
            width: None,
            height: Some(256),
            result: 0,
        };
        assert_eq!(
            unreadable.record(),
            "REGION_ECO_MAPCHECK this=0x00000001 expected=unreadable result=0"
        );
    }

    #[test]
    fn load_result_record_names_the_message_id_and_caller_rva() {
        // No installer ran in tests, so `image_base()` is 0 and caller_rva equals caller_va.
        for (result, message_id) in [(0, 10013), (3, 100142), (2, 10014), (7, 10014)] {
            let sample = LoadResultSample {
                caller_va: 0x0023_2CD2,
                result,
            };
            assert_eq!(sample.message_id(), message_id);
            assert_eq!(
                sample.record(),
                format!(
                    "REGION_LOAD_RESULT caller_va=0x00232CD2 caller_rva=0x00232CD2 result={result} message_id={message_id}"
                )
            );
        }
    }

    #[test]
    fn end_load_and_terrain_records_are_greppable() {
        let end_load = EndRegionLoadSample {
            caller_va: 0x0023_2E9C,
            this_ptr: 0x00AB_CDEF,
            result: 2,
            flag: 0,
            state: Some([1, 0xFFFF_FFFF, 0]),
        };
        assert_eq!(
            end_load.record(),
            "REGION_END_LOAD caller_va=0x00232E9C caller_rva=0x00232E9C this=0x00ABCDEF \
             result=2 flag=0 state=(1,4294967295,0)"
        );
        let stage = TerrainStageSample {
            caller_va: 0x0063_0001,
            this_ptr: 0x1234,
            args: [1, 2, 3],
        };
        assert_eq!(
            stage.record(),
            "REGION_TERRAIN_STAGE caller_va=0x00630001 caller_rva=0x00630001 this=0x00001234 \
             args=(0x00000001,0x00000002,0x00000003)"
        );
        let map = TerrainMapSample {
            caller_va: 0x006F_18BE,
            this_ptr: 0x2000,
            args: [128, 128, 16, 8],
            dims: Some([128, 128, 16, 4]),
        };
        assert_eq!(
            map.record(),
            "REGION_TERRAIN_MAP caller_va=0x006F18BE caller_rva=0x006F18BE this=0x00002000 \
             args=(128,128,16,8) dims=(128,128,16,4)"
        );
        let init_sample = EcoGameInitSample {
            caller_va: 0x0023_2EEE,
            this_ptr: 0x00AB_CDEF,
            args: [0xE11F2425, 33, 0x0000_0010],
            fields: Some([0x1111_2222, 0, 0, 0x3333, 0x4444]),
        };
        assert_eq!(
            init_sample.record(),
            "REGION_ECO_INIT caller_va=0x00232EEE caller_rva=0x00232EEE this=0x00ABCDEF \
             args=(0xE11F2425,0x00000021,0x00000010) \
             fields=(0x11112222,0x00000000,0x00000000,0x00003333,0x00004444)"
        );
        let header = EcoStreamHeaderSample {
            caller_va: 0x001E_D8E3,
            value: Some(0xE11F_2425),
            ok: true,
        };
        assert_eq!(
            header.record(),
            "REGION_ECO_STREAM_HEADER caller_va=0x001ED8E3 caller_rva=0x001ED8E3 value=0xE11F2425 ok=true"
        );
        let raw_count = MapCountReadSample {
            caller_va: 0x0021_8046,
            count: Some(262_144),
            ok: true,
        };
        assert_eq!(
            raw_count.record(),
            "REGION_ECO_MAPCOUNT_RAW caller_va=0x00218046 caller_rva=0x00218046 count=262144 ok=true"
        );
        let bounds = MapBoundsReadSample {
            caller_va: 0x005F_AFCB,
            count: Some(2),
            values: Some([128, 128]),
            ok: true,
        };
        assert_eq!(
            bounds.record(),
            "REGION_MAPBOUNDS_READ caller_va=0x005FAFCB caller_rva=0x005FAFCB count=2 \
             values=(128,128) ok=true"
        );
    }

    /// Checked-in slice of the verified retail image, generated from
    /// `.analysis/city-load-102/live-image2.bin`
    /// (sha256 `f48672523a467f63eb0057163a6baced00a03347cda544ff010fe5cd1923c365`).
    const IMAGE_SLICE: &str = include_str!("../../tests/fixtures/simcity-10.3.6.0-probe-slices.txt");

    /// Every authored entry-detour site with its fixture entry name.
    const ENTRY_SITES: &[(&str, u32, &[u8])] = &[
        ("read", ECO_GAME_READ_RVA, ECO_GAME_READ_PREFIX),
        (
            "mapcheck",
            ECO_MAP_COUNT_CHECK_RVA,
            ECO_MAP_COUNT_CHECK_PREFIX,
        ),
        (
            "sendresult",
            SEND_REGION_LOAD_RESULT_RVA,
            SEND_REGION_LOAD_RESULT_PREFIX,
        ),
        ("endload", END_REGION_LOAD_RVA, END_REGION_LOAD_PREFIX),
        (
            "mapbounds",
            MAP_BOUNDS_PROPERTY_RVA,
            MAP_BOUNDS_PROPERTY_PREFIX,
        ),
        (
            "terrainstage",
            TERRAIN_BOUNDS_STAGE_RVA,
            TERRAIN_BOUNDS_STAGE_PREFIX,
        ),
        (
            "terrainmap",
            TERRAIN_MAP_BUILD_RVA,
            TERRAIN_MAP_BUILD_PREFIX,
        ),
        ("readbe32", READ_BE32_RVA, READ_BE32_PREFIX),
        ("initgame", ECO_GAME_INIT_RVA, ECO_GAME_INIT_PREFIX),
    ];

    /// Verified live-image SHA-256 recorded in the fixture header.
    const SOURCE_IMAGE_SHA256: &str =
        "f48672523a467f63eb0057163a6baced00a03347cda544ff010fe5cd1923c365";

    /// PE image base of the verified `SimCity.exe 10.3.6.0` (`0x00400000`).
    const IMAGE_BASE: u32 = 0x0040_0000;

    /// One parsed fixture record: absolute live-image address and exact bytes.
    #[derive(Debug, Clone)]
    struct SliceRecord {
        va: u32,
        target_va: Option<u32>,
        bytes: Vec<u8>,
    }

    fn parse_hex(value: &str) -> u32 {
        u32::from_str_radix(value.trim_start_matches("0x"), 16).expect("fixture hex address")
    }

    fn parse_hex_bytes(value: &str) -> Vec<u8> {
        assert_eq!(value.len() % 2, 0, "fixture byte string {value}");
        (0..value.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&value[index..index + 2], 16).expect("fixture hex byte"))
            .collect()
    }

    /// Parse the fixture into `entry:<name>` and `branch:<id>` records.
    fn image_slices() -> std::collections::BTreeMap<String, SliceRecord> {
        let mut header_sha = None;
        let mut records = std::collections::BTreeMap::new();
        for line in IMAGE_SLICE.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("# source image sha256:") {
                header_sha = Some(rest.trim().to_string());
                continue;
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split_whitespace();
            let kind = fields.next().expect("fixture kind");
            let key = match kind {
                "entry" => format!("entry:{}", fields.next().expect("entry name")),
                "branch" => {
                    let id = fields
                        .next()
                        .expect("branch id field")
                        .strip_prefix("id=")
                        .expect("branch id= prefix");
                    format!("branch:{id}")
                }
                other => panic!("unknown fixture record kind '{other}'"),
            };
            let mut va = None;
            let mut target_va = None;
            let mut bytes = None;
            for field in fields {
                let (name, value) = field.split_once('=').expect("fixture field");
                match name {
                    "va" => va = Some(parse_hex(value)),
                    "target" => target_va = Some(parse_hex(value)),
                    "bytes" => bytes = Some(parse_hex_bytes(value)),
                    other => panic!("unknown fixture field '{other}'"),
                }
            }
            records.insert(
                key,
                SliceRecord {
                    va: va.expect("fixture va"),
                    target_va,
                    bytes: bytes.expect("fixture bytes"),
                },
            );
        }
        assert_eq!(
            header_sha.as_deref(),
            Some(SOURCE_IMAGE_SHA256),
            "fixture header must name the verified live image"
        );
        records
    }

    #[test]
    fn authored_prefixes_match_the_checked_in_image_slice() {
        let slices = image_slices();
        for &(name, rva, prefix) in ENTRY_SITES {
            let record = slices
                .get(&format!("entry:{name}"))
                .unwrap_or_else(|| panic!("missing fixture entry '{name}'"));
            assert!(
                record.bytes.len() >= prefix.len(),
                "{name}: fixture slice is shorter than the authored prefix"
            );
            assert_eq!(
                &record.bytes[..prefix.len()],
                prefix,
                "{name}: authored prefix no longer matches the image slice"
            );
            assert_eq!(
                rva,
                record.va - IMAGE_BASE,
                "{name}: authored value must be a module-relative RVA (VA - 0x400000), not the live VA"
            );
        }
        for branch in READ_FAILURE_BRANCHES {
            let record = slices
                .get(&format!("branch:{}", branch.id))
                .unwrap_or_else(|| panic!("missing fixture branch {}", branch.id));
            assert_eq!(
                record.bytes, branch.prefix,
                "branch {}: authored prefix no longer matches the image slice",
                branch.id
            );
            assert_eq!(
                branch.rva,
                record.va - IMAGE_BASE,
                "branch {}: authored value must be a module-relative RVA",
                branch.id
            );
            // The 6-byte branch must still jump to the recorded failure epilogue.
            let displacement =
                i32::from_le_bytes([record.bytes[2], record.bytes[3], record.bytes[4], record.bytes[5]]);
            let derived_target = record
                .va
                .wrapping_add(6)
                .wrapping_add(displacement as u32);
            assert_eq!(
                Some(derived_target),
                record.target_va,
                "branch {}: rel32 no longer reaches the fixture target",
                branch.id
            );
            assert_eq!(
                branch.target_rva,
                derived_target - IMAGE_BASE,
                "branch {}: authored target must be a module-relative RVA",
                branch.id
            );
        }
    }

    /// Exercise the exact resolver path the installer uses: a pinned prefix is verified at
    /// `image_base + rva` inside `.text` and the resolved address must be the live VA. This is the
    /// regression that let the probe deploy with a wrong address: the bytes matched the image but
    /// were authored as absolute VAs, so the resolver looked at `image_base + VA`.
    #[test]
    fn authored_addresses_resolve_through_the_verified_hint_path() {
        use crate::hooks::spec::{InstallKind, TargetProfile, TargetSpec, resolve_target};
        use simoder_core::LoadedModuleView;

        const TEXT_RVA: u32 = 0x1000;
        let slices = image_slices();
        let mut text = vec![0xCCu8; 0x0060_0000];

        for &(_, rva, prefix) in ENTRY_SITES {
            let offset = (rva - TEXT_RVA) as usize;
            text[offset..offset + prefix.len()].copy_from_slice(prefix);
        }
        for branch in READ_FAILURE_BRANCHES {
            let offset = (branch.rva - TEXT_RVA) as usize;
            text[offset..offset + branch.prefix.len()].copy_from_slice(branch.prefix);
        }
        let view = LoadedModuleView {
            image_base: IMAGE_BASE,
            text_rva: TEXT_RVA,
            text: &text,
            rdata_rva: 0x90_0000,
            rdata: &[],
        };
        for &(name, rva, prefix) in ENTRY_SITES {
            let expected_va = slices
                .get(&format!("entry:{name}"))
                .map(|record| record.va)
                .expect("fixture entry");
            let spec = TargetSpec::new(
                InstallKind::EntryDetour,
                vec![TargetProfile::pinned_hint(rva, prefix)],
            );
            let resolved = resolve_target(
                &view,
                simoder_scripting::RETAIL_SIMCITY_EXE_SHA256,
                &spec,
            )
            .unwrap_or_else(|error| {
                panic!("{name}: resolver rejected the authored RVA 0x{rva:08X}: {error:?}")
            });
            assert_eq!(resolved.location.as_address(), Some(expected_va));

            // Re-authoring the same entry with the absolute live VA instead of the RVA must fail
            // closed. This is exactly the regression that installed no probe in the first probe
            // build: the bytes matched, but the resolver looked at `image_base + VA`.
            let misauthored = TargetSpec::new(
                InstallKind::EntryDetour,
                vec![TargetProfile::pinned_hint(expected_va, prefix)],
            );
            assert!(
                resolve_target(
                    &view,
                    simoder_scripting::RETAIL_SIMCITY_EXE_SHA256,
                    &misauthored,
                )
                .is_err(),
                "{name}: an absolute VA must not resolve as if it were a module-relative RVA"
            );
        }
        for branch in READ_FAILURE_BRANCHES {
            let expected_va = slices
                .get(&format!("branch:{}", branch.id))
                .map(|record| record.va)
                .expect("fixture branch");
            let spec = TargetSpec::new(
                InstallKind::EntryDetour,
                vec![TargetProfile::pinned_hint(branch.rva, branch.prefix)],
            );
            let resolved = resolve_target(
                &view,
                simoder_scripting::RETAIL_SIMCITY_EXE_SHA256,
                &spec,
            )
            .unwrap_or_else(|error| {
                panic!(
                    "branch {}: resolver rejected the authored RVA 0x{:08X}: {error:?}",
                    branch.id, branch.rva
                )
            });
            assert_eq!(resolved.location.as_address(), Some(expected_va));
        }
    }
}