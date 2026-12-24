#![forbid(unsafe_code)]

//! Static configuration, retail build fingerprint, and D3D9 shader constants for `simoder-d3d9`.

/// Current Rust runtime ABI surface version exposed by `simoder-d3d9`.
pub const SIMODER_RUST_ABI_VERSION: u32 = 1;

/// Expected host executable file name allowed to initialize the Simoder runtime.
pub const TARGET_EXECUTABLE_NAME: &str = "SimCity.exe";

/// Genuine Windows Direct3D 9 system DLL filename resolved inside `System32` / `SysWOW64`.
pub const SYSTEM_D3D9_DLL_NAME: &str = "d3d9.dll";

/// Sibling data directory created next to the `SimCity/` folder for logs, config, and mods.
pub const SIMODER_DATA_DIR_NAME: &str = "simoder";

/// Optional sentinel filename inside [`SIMODER_DATA_DIR_NAME`] that disables runtime initialization
/// while keeping transparent D3D9 graphics forwarding active.
pub const PROXY_DISABLED_MARKER_FILE: &str = "proxy.disabled";

/// Expected retail `SimCity.exe` PE file version matching verified hook addresses and schemas.
pub const SUPPORTED_GAME_VERSION: &str = "10.3.6.0";

/// Verified lowercase SHA-256 digest of the retail `SimCity.exe` (`10.3.6.0`) PE32 file on disk.
pub const SUPPORTED_GAME_FILE_SHA256: &str =
    "4e5f136a7bf58a52c4b97ed9c9a615a118d4a696e13aa8caa6a0a51fd4516d35";

/// Verified lowercase SHA-256 digest of the retail `SimCity.exe` (`10.3.6.0`) raw on-disk `.text`
/// section bytes (as stored in the PE file, `0x8EC200` bytes at file offset `0x400`).
///
/// [`crate::pe::BuildAssessment::text_sha256`] and `verified_retail_text` compare raw section bytes
/// against this digest. It is deliberately distinct from [`SUPPORTED_GAME_TEXT_SHA256`], which is
/// the loaded/relocated in-memory `.text` digest; comparing the raw disk hash to the loaded digest
/// reports a false mismatch on the genuine retail executable.
pub const SUPPORTED_GAME_DISK_TEXT_SHA256: &str =
    "21f990de5c24ccaa6fc0ce14dc8a68f9bc2ddd232b5afcd573bc709b13b62654";

/// Verified lowercase SHA-256 digest of the retail `SimCity.exe` (`10.3.6.0`) loaded `.text` section.
///
/// Host-side compatibility pin for the loaded/relocated in-memory `.text` identity, kept equal to
/// `simoder_scripting::RETAIL_SIMCITY_TEXT_SHA256` by a test. Production host code does not read it:
/// the build gate uses [`SUPPORTED_GAME_FILE_SHA256`] only, `pe.rs` reports raw on-disk `.text`
/// against [`SUPPORTED_GAME_DISK_TEXT_SHA256`], and runtime snapshots in `simoder-scripting` use
/// `RETAIL_SIMCITY_TEXT_SHA256`. It is not comparable to the raw on-disk `.text` digest.
pub const SUPPORTED_GAME_TEXT_SHA256: &str =
    "d187c19201972abebcaa2fa5d8e38263d7a0b0fc3b6803d646636afb14c49d39";

/// Lower user-mode pointer threshold (`SMALL_MAX = 0x10000` from OpenSCP `hook_d3d9.js`)
/// used to reject small scalar integers before dereferencing candidate COM vftables.
pub const MIN_VALID_USER_ADDRESS: u32 = 0x0001_0000;

/// High 16-bit D3D9 Pixel Shader bytecode version token prefix (`0xFFFF_xxxx`), per Microsoft D3D9 shader spec
/// and verified in OpenSCP `hook_d3d9.js`.
pub const PIXEL_SHADER_VERSION_PREFIX: u16 = 0xFFFF;

/// High 16-bit D3D9 Vertex Shader bytecode version token prefix (`0xFFFE_xxxx`), per Microsoft D3D9 shader spec
/// and verified in OpenSCP `hook_d3d9.js`.
pub const VERTEX_SHADER_VERSION_PREFIX: u16 = 0xFFFE;

/// Minimum byte length of a valid DWORD-aligned D3D9 shader bytecode blob (`len + version + end token`).
pub const SHADER_BLOB_MIN_BYTES: usize = 16;

/// Defensive maximum byte length (4 MiB) for a captured D3D9 shader bytecode blob.
pub const SHADER_BLOB_MAX_BYTES: usize = 4 * 1024 * 1024;
