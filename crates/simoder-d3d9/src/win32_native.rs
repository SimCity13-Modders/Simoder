#![allow(unsafe_code)]

//! Generic `ABI v2` native `.dll` mod scanner, SHA-256-pinned deferred trust admission,
//! staging directory verifier, and `LOAD_LIBRARY_SEARCH_SYSTEM32` loader for `simoder-d3d9`.

use std::ffi::{CString, c_void};
use std::fs;
use std::mem::transmute;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use simoder_core::{Digest, LogLevel, LogSourceType, Sha256, hex};
use simoder_formats::LoaderConfig;
use simoder_mods::{
    NATIVE_TRUST_FILE_NAME, NativeModStatus, NativeModUiRecord, NativeModuleCallbacks,
    NativeModuleRegistration, NativeTrustDecision, NativeTrustStore, SD_ABI_MAJOR, SD_ABI_MINOR,
    SD_CONTRACT_SHA256_BYTES, SD_U2A_HOST_VERSION, SdHandle, SdHeader, SdModuleDescriptorV2,
    SdModuleDescriptorV2Ex, SdResult, reject_reparse_or_symlink,
};

use crate::bootstrap::InstallPaths;
use crate::native_candidate_scan::{
    DiscoveredNativeMod, NativeDirectoryInspection, NativeDllVerification, read_verified_pe32,
    scan_native_mod_directories, scan_refreshed_native_candidates, verify_native_dll,
};
use crate::native_host_ext::SdHostApiV2Raw;
use crate::proxy_ffi::global_simoder_runtime;
use crate::runtime::NativeModCandidateState;
use crate::win32_cstr::to_wide_null;
use crate::win32_hook_util::proc_address;
use crate::win32_loader::emit_log;
use crate::win32_semantic_abi::SEMANTIC_HOST_API_V2;
use crate::win32_window_dispatch::wake_ui_dispatch;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::LibraryLoader::LoadLibraryExW;
use windows_sys::Win32::UI::Shell::ShellExecuteW;

pub(crate) use crate::win32_semantic_abi::copy_text_to_clipboard;

type HModule = *mut c_void;
type FarProc = *const c_void;

const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

/// Open an external URL or file path using the default Windows shell handler.
pub fn open_url_in_browser(url: &str) {
    let Ok(op) = to_wide_null("open") else {
        return;
    };
    let Ok(file_wide) = to_wide_null(url) else {
        return;
    };
    // SAFETY: Invokes Windows ShellExecuteW with null parent HWND and SW_SHOWNORMAL (1).
    unsafe {
        let _ = ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            file_wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        );
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdHeaderRaw {
    size: u32,
    version: u32,
}

const _: () = assert!(std::mem::size_of::<SdHeaderRaw>() == 8);
const _: () = assert!(
    std::mem::size_of::<SdHeaderRaw>() == std::mem::size_of::<SdHeader>()
        && std::mem::align_of::<SdHeaderRaw>() == std::mem::align_of::<SdHeader>()
);

#[repr(C)]
#[derive(Clone, Copy)]
struct SdHandleRaw {
    slot: u32,
    generation: u32,
}

const _: () = assert!(std::mem::size_of::<SdHandleRaw>() == 8);
const _: () = assert!(
    std::mem::size_of::<SdHandleRaw>() == std::mem::size_of::<SdHandle>()
        && std::mem::align_of::<SdHandleRaw>() == std::mem::align_of::<SdHandle>()
);

#[repr(C)]
#[derive(Clone, Copy)]
struct SdModuleDescriptorV2Raw {
    header: SdHeaderRaw,
    host_version: u32,
    base_contract_version: u32,
    reserved0: u32,
    reserved1: u32,
    contract_sha256: [u8; 32],
}

const _: () = assert!(std::mem::size_of::<SdModuleDescriptorV2Raw>() == 56);
const _: () = assert!(
    std::mem::size_of::<SdModuleDescriptorV2Raw>() == std::mem::size_of::<SdModuleDescriptorV2>()
        && std::mem::align_of::<SdModuleDescriptorV2Raw>()
            == std::mem::align_of::<SdModuleDescriptorV2>()
);

#[repr(C)]
#[derive(Clone, Copy)]
struct SdModuleDescriptorV2ExRaw {
    header: SdHeaderRaw,
    abi_major: u32,
    abi_minor: u32,
    min_host_minor: u32,
    feature_bits: u32,
    contract_sha256: [u8; 32],
}

const _: () = assert!(std::mem::size_of::<SdModuleDescriptorV2ExRaw>() == 56);
const _: () = assert!(
    std::mem::size_of::<SdModuleDescriptorV2ExRaw>()
        == std::mem::size_of::<SdModuleDescriptorV2Ex>()
        && std::mem::align_of::<SdModuleDescriptorV2ExRaw>()
            == std::mem::align_of::<SdModuleDescriptorV2Ex>()
);

type FnQueryV2 = extern "C" fn(u32, *mut SdModuleDescriptorV2Raw) -> u32;
type FnQueryV2Ex = extern "C" fn(u32, *mut SdModuleDescriptorV2ExRaw) -> u32;
type FnSetHostExtV2 = extern "C" fn(*const crate::native_host_ext::SdHostExtV2Raw) -> u32;
type FnSetHostHooksV1 = extern "C" fn(*const crate::hooks_native::SdHostHooksV1Raw) -> u32;
type FnSetDiagnosticSeamsV1 =
    extern "C" fn(*const crate::diagnostic_seams::SdDiagnosticSeamsV1Raw) -> u32;
type FnSetObservationApiV2 =
    extern "C" fn(*const crate::native_observation::SdObservationApiV2Raw) -> u32;
type FnSetSettingsApiV2 = extern "C" fn(*const crate::native_settings::SdSettingsApiV2Raw) -> u32;
type FnSetToolApiV2 = extern "C" fn(*const crate::native_mod_tools::SdToolApiV2Raw) -> u32;
type FnSetRendererApiV1 = extern "C" fn(*const crate::native_renderer::SdRendererApiV1Raw) -> u32;
type FnSetUiActionsApiV1 =
    extern "C" fn(*const crate::native_ui_actions::SdUiActionsApiV1Raw) -> u32;
type FnPrepareV2 = extern "C" fn(*const SdHostApiV2Raw) -> u32;
type FnAdmitV2 = extern "C" fn(SdHandleRaw) -> u32;
type FnQuiesceV2 = extern "C" fn(SdHandleRaw) -> u32;
type FnDrainV2 = extern "C" fn(SdHandleRaw) -> u32;

struct Win32NativeCallbacks {
    module_id: String,
    mod_dir: PathBuf,
    data_root: PathBuf,
    game_root: PathBuf,
    query_fn: FnQueryV2,
    query_v2_ex_fn: Option<FnQueryV2Ex>,
    set_host_ext_fn: Option<FnSetHostExtV2>,
    set_host_hooks_fn: Option<FnSetHostHooksV1>,
    set_diagnostic_seams_fn: Option<FnSetDiagnosticSeamsV1>,
    set_observation_api_fn: Option<FnSetObservationApiV2>,
    set_settings_api_fn: Option<FnSetSettingsApiV2>,
    set_tool_api_fn: Option<FnSetToolApiV2>,
    set_renderer_api_fn: Option<FnSetRendererApiV1>,
    set_ui_actions_api_fn: Option<FnSetUiActionsApiV1>,
    prepare_fn: FnPrepareV2,
    admit_fn: FnAdmitV2,
    quiesce_fn: FnQuiesceV2,
    drain_fn: FnDrainV2,
    warned_contract: AtomicBool,
}

impl Win32NativeCallbacks {
    fn warn_if_unknown_contract(&self, digest: &[u8; 32]) {
        if digest != &SD_CONTRACT_SHA256_BYTES
            && !self.warned_contract.swap(true, Ordering::Relaxed)
        {
            emit_log(
                LogLevel::Warning,
                LogSourceType::Loader,
                &self.module_id,
                &format!(
                    "Native module advertises compatible contract digest {} (baseline {}); accepting by ABI major/minor",
                    hex::encode(digest),
                    hex::encode(SD_CONTRACT_SHA256_BYTES)
                ),
            );
        }
    }
}

impl NativeModuleCallbacks for Win32NativeCallbacks {
    fn query_v2(&self, host_version: u32, descriptor: &mut SdModuleDescriptorV2) -> SdResult {
        let mut raw = SdModuleDescriptorV2Raw {
            header: SdHeaderRaw {
                size: descriptor.header.size,
                version: descriptor.header.version,
            },
            host_version: descriptor.host_version,
            base_contract_version: descriptor.base_contract_version,
            reserved0: descriptor.reserved0,
            reserved1: descriptor.reserved1,
            contract_sha256: descriptor.contract_sha256,
        };
        let code = (self.query_fn)(host_version, &mut raw);
        descriptor.header.size = raw.header.size;
        descriptor.header.version = raw.header.version;
        descriptor.host_version = raw.host_version;
        descriptor.base_contract_version = raw.base_contract_version;
        descriptor.reserved0 = raw.reserved0;
        descriptor.reserved1 = raw.reserved1;
        descriptor.contract_sha256 = raw.contract_sha256;
        let result = SdResult::from_repr(code).unwrap_or(SdResult::Invalid);
        if result == SdResult::Ok {
            self.warn_if_unknown_contract(&raw.contract_sha256);
        }
        result
    }

    fn query_v2_ex(
        &self,
        host_version: u32,
        descriptor: &mut SdModuleDescriptorV2Ex,
    ) -> Option<SdResult> {
        let query = self.query_v2_ex_fn?;
        let mut raw = SdModuleDescriptorV2ExRaw {
            header: SdHeaderRaw {
                size: descriptor.header.size,
                version: descriptor.header.version,
            },
            abi_major: descriptor.abi_major,
            abi_minor: descriptor.abi_minor,
            min_host_minor: descriptor.min_host_minor,
            feature_bits: descriptor.feature_bits,
            contract_sha256: descriptor.contract_sha256,
        };
        let code = query(host_version, &mut raw);
        descriptor.header.size = raw.header.size;
        descriptor.header.version = raw.header.version;
        descriptor.abi_major = raw.abi_major;
        descriptor.abi_minor = raw.abi_minor;
        descriptor.min_host_minor = raw.min_host_minor;
        descriptor.feature_bits = raw.feature_bits;
        descriptor.contract_sha256 = raw.contract_sha256;
        let result = SdResult::from_repr(code).unwrap_or(SdResult::Invalid);
        if result == SdResult::Ok {
            self.warn_if_unknown_contract(&raw.contract_sha256);
        }
        Some(result)
    }

    fn prepare_v2(&self, owner: SdHandle) -> SdResult {
        crate::native_host_ext::register_native_owner(
            owner,
            &self.module_id,
            self.mod_dir.clone(),
            &self.data_root,
            self.game_root.clone(),
        );
        let Some(ext_ptr) = crate::native_host_ext::host_ext_v2_ptr(owner) else {
            crate::native_host_ext::deactivate_native_owner(owner);
            return SdResult::Invalid;
        };
        if let Some(set_ext) = self.set_host_ext_fn {
            // The module retains this pointer past `PrepareV2` and dereferences it
            // from `AdmitV2`/the vehicle-tick path, so it must be the stable
            // owner-scoped allocation rather than a stack temporary.
            let ext_code = set_ext(ext_ptr);
            let ext_res = SdResult::from_repr(ext_code).unwrap_or(SdResult::Invalid);
            if ext_res != SdResult::Ok {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return ext_res;
            }
        }
        if let Some(set_hooks) = self.set_host_hooks_fn {
            // Optional v2 seam-hook extension: the module may retain this stable owner-scoped
            // table and register hooks during \`PrepareV2\`/\`AdmitV2\`. Failure is fatal for the
            // admission so a module cannot proceed with a partially delivered hook surface.
            let Some(hooks_ptr) = crate::hooks_native::host_hooks_v1_ptr(owner) else {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return SdResult::Invalid;
            };
            let hooks_code = set_hooks(hooks_ptr);
            let hooks_res = SdResult::from_repr(hooks_code).unwrap_or(SdResult::Invalid);
            if hooks_res != SdResult::Ok {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return hooks_res;
            }
        }
        if let Some(set_seams) = self.set_diagnostic_seams_fn {
            // Optional diagnostic-seam extension: the module may retain this stable owner-scoped
            // table and arm inert hooks/capture at runtime. Failure is fatal for admission so a
            // module cannot proceed with a partially delivered diagnostic surface.
            let Some(seams_ptr) = crate::diagnostic_seams::table_ptr(owner) else {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return SdResult::Invalid;
            };
            let seams_code = set_seams(seams_ptr);
            let seams_res = SdResult::from_repr(seams_code).unwrap_or(SdResult::Invalid);
            if seams_res != SdResult::Ok {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return seams_res;
            }
        }
        if let Some(set_observation) = self.set_observation_api_fn {
            let Some(obs_ptr) = crate::native_host_ext::observation_api_v2_ptr(owner) else {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return SdResult::Invalid;
            };
            let code = set_observation(obs_ptr);
            let res = SdResult::from_repr(code).unwrap_or(SdResult::Invalid);
            if res != SdResult::Ok {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return res;
            }
        }
        if let Some(set_settings) = self.set_settings_api_fn {
            let Some(settings_ptr) = crate::native_host_ext::settings_api_v2_ptr(owner) else {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return SdResult::Invalid;
            };
            let code = set_settings(settings_ptr);
            let res = SdResult::from_repr(code).unwrap_or(SdResult::Invalid);
            if res != SdResult::Ok {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return res;
            }
        }
        if let Some(set_tool) = self.set_tool_api_fn {
            let Some(tool_ptr) = crate::native_host_ext::tool_api_v2_ptr(owner) else {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return SdResult::Invalid;
            };
            let code = set_tool(tool_ptr);
            let res = SdResult::from_repr(code).unwrap_or(SdResult::Invalid);
            if res != SdResult::Ok {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return res;
            }
        }
        if let Some(set_renderer) = self.set_renderer_api_fn {
            let Some(renderer_ptr) = crate::native_host_ext::renderer_api_v1_ptr(owner) else {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return SdResult::Invalid;
            };
            let code = set_renderer(renderer_ptr);
            let res = SdResult::from_repr(code).unwrap_or(SdResult::Invalid);
            if res != SdResult::Ok {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return res;
            }
        }
        if let Some(set_ui_actions) = self.set_ui_actions_api_fn {
            let Some(ui_actions_ptr) = crate::native_host_ext::ui_actions_api_v1_ptr(owner) else {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return SdResult::Invalid;
            };
            let code = set_ui_actions(ui_actions_ptr);
            let res = SdResult::from_repr(code).unwrap_or(SdResult::Invalid);
            if res != SdResult::Ok {
                crate::native_vehicle_hook::cleanup_owner(owner);
                crate::native_host_ext::deactivate_native_owner(owner);
                return res;
            }
        }
        let host = SdHostApiV2Raw {
            header: SdHeader {
                size: size_of::<SdHostApiV2Raw>() as u32,
                version: SD_U2A_HOST_VERSION,
            },
            owner,
            lifecycle_api_ptr: crate::native_host_ext::lifecycle_api_ptr(),
            dispatch_api_ptr: 0,
            credential_api_ptr: 0,
            semantic_api_ptr: &SEMANTIC_HOST_API_V2 as *const _ as usize,
        };
        let Some(host_ptr) = crate::native_host_ext::publish_host_api_table(owner, host) else {
            crate::native_vehicle_hook::cleanup_owner(owner);
            crate::native_host_ext::deactivate_native_owner(owner);
            return SdResult::Invalid;
        };
        let code = (self.prepare_fn)(host_ptr);
        let res = SdResult::from_repr(code).unwrap_or(SdResult::Invalid);
        if res != SdResult::Ok {
            crate::native_vehicle_hook::cleanup_owner(owner);
            crate::native_host_ext::deactivate_native_owner(owner);
        }
        res
    }

    fn admit_v2(&self, owner: SdHandle) -> SdResult {
        // Mark the owner admitted and tool-enabled immediately before the module's `AdmitV2`:
        // a module registers its MCP tools and may probe `observe("host-status")` from inside its
        // admission callback. Failed admission is cleaned up by `NativeModuleHost` through
        // `QuiesceV2`/`DrainV2`, which revoke the generation's tools.
        crate::native_host_ext::mark_native_owner_admitted(owner);
        let code = (self.admit_fn)(SdHandleRaw {
            slot: owner.slot,
            generation: owner.generation,
        });
        SdResult::from_repr(code).unwrap_or(SdResult::Invalid)
    }

    fn quiesce_v2(&self, owner: SdHandle) -> SdResult {
        // Disable and revoke tools before invoking module code; in-flight tool callbacks may finish.
        crate::native_mod_tools::quiesce_owner(owner);
        let code = (self.quiesce_fn)(SdHandleRaw {
            slot: owner.slot,
            generation: owner.generation,
        });
        crate::native_vehicle_hook::cleanup_owner(owner);
        SdResult::from_repr(code).unwrap_or(SdResult::Invalid)
    }

    fn drain_v2(&self, owner: SdHandle) -> SdResult {
        crate::native_mod_tools::quiesce_owner(owner);
        if let Err(code) = crate::native_mod_tools::drain_gate(owner) {
            // A callback is still executing; retain the module and let the caller retry drain.
            return code;
        }
        let code = (self.drain_fn)(SdHandleRaw {
            slot: owner.slot,
            generation: owner.generation,
        });
        let res = SdResult::from_repr(code).unwrap_or(SdResult::Invalid);
        if res == SdResult::Ok {
            crate::native_vehicle_hook::cleanup_owner(owner);
            crate::native_host_ext::deactivate_native_owner(owner);
            // The owner generation is gone: revoke any pending/allowed consent it still held.
            crate::win32_game_operations::stop_consent_sessions_for_owner(
                owner,
                crate::win32_console::unix_time_ms(),
            );
        }
        res
    }
}

static ADMITTED_NATIVE_OWNERS: OnceLock<Mutex<Vec<SdHandle>>> = OnceLock::new();

fn admitted_owners_list() -> &'static Mutex<Vec<SdHandle>> {
    ADMITTED_NATIVE_OWNERS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Startup-resolved paths and enablement used by Mods UI Refresh to rescan `[native]` candidates.
struct NativeScanContext {
    /// Startup installation layout supplying `data_root`/`game_root`/trust path.
    paths: InstallPaths,
    /// Exact mods root scanned at startup (`<game_root>/<config.mods_dir>`).
    mods_root: PathBuf,
    /// Whether mods were enabled in `config.toon` at startup.
    enabled: bool,
}

static NATIVE_SCAN_CONTEXT: OnceLock<NativeScanContext> = OnceLock::new();

/// Cooperatively quiesce and drain all active native mod generations.
pub(crate) fn shutdown_admitted_native_owners() {
    let runtime = global_simoder_runtime();
    runtime.retry_pending_native_drains();
    if let Some(mut owners) = admitted_owners_list().try_lock() {
        let mut busy = Vec::new();
        for owner in owners.drain(..) {
            if runtime.shutdown_native_module(owner, true) == SdResult::Busy {
                busy.push(owner);
            }
        }
        owners.extend(busy);
    }
}

/// Scan `mods_root`, validate manifests generically, prompt user trust approval per `(mod_id, sha256)`,
/// stage verified DLLs, and admit compliant `ABI v2` native modules via `LOAD_LIBRARY_SEARCH_SYSTEM32`.
pub(crate) fn scan_and_load_native_mods(
    paths: &InstallPaths,
    mods_root: &Path,
    config: &LoaderConfig,
) {
    let _ = NATIVE_SCAN_CONTEXT.set(NativeScanContext {
        paths: paths.clone(),
        mods_root: mods_root.to_path_buf(),
        enabled: config.enabled,
    });
    let trust_path = paths.data_root.join(NATIVE_TRUST_FILE_NAME);
    let mut trust_store = load_trust_store(&trust_path);

    let inspections = match scan_native_mod_directories(mods_root) {
        Ok(inspections) => inspections,
        Err(_) => {
            emit_log(
                LogLevel::Debug,
                LogSourceType::Loader,
                "simoder-d3d9",
                &format!(
                    "Mods directory not present yet at '{}'",
                    mods_root.display()
                ),
            );
            return;
        }
    };

    for inspection in inspections {
        match inspection {
            NativeDirectoryInspection::Schema4Region { dir_name, has_dll } => {
                emit_log(
                    LogLevel::Debug,
                    LogSourceType::Mod,
                    &dir_name,
                    &format!(
                        "Schema 4 region mod '{dir_name}': native-host scan skips it; the region loader mounts its declarations"
                    ),
                );
                if has_dll {
                    emit_log(
                        LogLevel::Warning,
                        LogSourceType::Loader,
                        "simoder.native-host",
                        &format!(
                            "Schema 4 region mod '{dir_name}' contains .dll file(s); Schema 4 has no [native] declaration, so no native module is loaded"
                        ),
                    );
                }
            }
            NativeDirectoryInspection::InvalidManifest {
                dir_name,
                error,
                has_dll,
            } => {
                emit_log(
                    LogLevel::Warning,
                    LogSourceType::Mod,
                    &dir_name,
                    &format!("Skipped mod directory '{dir_name}': {error}"),
                );
                if has_dll {
                    emit_log(
                        LogLevel::Warning,
                        LogSourceType::Loader,
                        "simoder.native-host",
                        &format!(
                            "Directory '{dir_name}' contains .dll files without a valid [native] manifest declaration; refusing automatic load"
                        ),
                    );
                }
            }
            NativeDirectoryInspection::NoNativeDeclaration {
                mod_id,
                version,
                has_scripts,
                has_dll,
            } => {
                emit_log(
                    LogLevel::Info,
                    LogSourceType::Mod,
                    &mod_id,
                    &format!(
                        "Discovered mod '{}' (version={}, scripts={}, native={})",
                        mod_id, version, has_scripts, false
                    ),
                );
                if has_dll {
                    emit_log(
                        LogLevel::Warning,
                        LogSourceType::Loader,
                        &mod_id,
                        &format!(
                            "Mod '{}' contains undeclared .dll file(s); declare [native] entry = \"<name>.dll\" in mod.toml to request native trust approval",
                            mod_id
                        ),
                    );
                }
            }
            NativeDirectoryInspection::Native(declaration) => {
                emit_log(
                    LogLevel::Info,
                    LogSourceType::Mod,
                    &declaration.mod_id,
                    &format!(
                        "Discovered mod '{}' (version={}, scripts={}, native={})",
                        declaration.mod_id, declaration.version, declaration.has_scripts, true
                    ),
                );
                if !config.enabled {
                    emit_log(
                        LogLevel::Info,
                        LogSourceType::Loader,
                        &declaration.mod_id,
                        "Simoder mods disabled in config.toon; skipping native module admission",
                    );
                    continue;
                }
                try_admit_native_mod(
                    paths,
                    &trust_path,
                    &mut trust_store,
                    &declaration,
                    config.auto_approve_native_updates,
                );
            }
        }
    }
}

/// Load `native_trust.toon`, logging the warning and defaulting to an empty store on failure.
fn load_trust_store(trust_path: &Path) -> NativeTrustStore {
    NativeTrustStore::load(trust_path).unwrap_or_else(|err| {
        emit_log(
            LogLevel::Warning,
            LogSourceType::Loader,
            "simoder.native-host",
            &format!(
                "Failed loading '{}'; defaulting to empty trust store: {err}",
                trust_path.display()
            ),
        );
        NativeTrustStore::new()
    })
}

/// Re-scan `mods/` for `[native]` DLL candidates without auto-loading or touching active modules.
///
/// Mirrors startup manifest, PE32, SHA-256, and `native_trust.toon` validation, reconciles the
/// non-active candidate list into the runtime (new/fixed candidates appear as `PendingApproval`,
/// explicit denials as `Denied`, PE/SHA failures as `Failed`), and wakes the UI dispatch loop.
/// Already-`Active` candidates are preserved untouched. The user's approval click in the Mods UI
/// remains the only path that stages and admits a DLL.
pub(crate) fn refresh_native_candidates() {
    let Some(context) = NATIVE_SCAN_CONTEXT.get() else {
        return;
    };
    if !context.enabled {
        return;
    }
    let trust_path = context.paths.data_root.join(NATIVE_TRUST_FILE_NAME);
    let trust_store = load_trust_store(&trust_path);
    let scanned =
        match scan_refreshed_native_candidates(&context.mods_root, &trust_store, &trust_path) {
            Ok(scanned) => scanned,
            Err(_) => {
                emit_log(
                    LogLevel::Debug,
                    LogSourceType::Loader,
                    "simoder-d3d9",
                    &format!(
                        "Mods directory not present yet at '{}'",
                        context.mods_root.display()
                    ),
                );
                Vec::new()
            }
        };
    let count = scanned.len();
    global_simoder_runtime().reconcile_refreshed_native_candidates(scanned);
    emit_log(
        LogLevel::Info,
        LogSourceType::Loader,
        "simoder.native-host",
        &format!(
            "Refreshed {count} native mod candidate(s) from '{}'",
            context.mods_root.display()
        ),
    );
    wake_ui_dispatch();
}

fn try_admit_native_mod(
    paths: &InstallPaths,
    trust_path: &Path,
    trust_store: &mut NativeTrustStore,
    declaration: &DiscoveredNativeMod,
    auto_approve_updates: bool,
) {
    let mod_id = &declaration.mod_id;
    let runtime = global_simoder_runtime();
    let (bytes, mapped_image_bytes, sha256) = match verify_native_dll(declaration) {
        NativeDllVerification::Failed {
            sha256,
            mapped_image_bytes,
            source_size_bytes,
            diagnostic,
        } => {
            emit_log(
                LogLevel::Error,
                LogSourceType::Loader,
                mod_id,
                &format!("Refused '{}': {diagnostic}", declaration.entry),
            );
            runtime.register_native_candidate(NativeModCandidateState {
                record: NativeModUiRecord {
                    mod_id: mod_id.clone(),
                    name: declaration.name.clone(),
                    version: declaration.version.clone(),
                    entry: declaration.entry.clone(),
                    sha256,
                    status: NativeModStatus::Failed,
                    diagnostic: Some(diagnostic),
                },
                dll_path: declaration.dll_path.clone(),
                mapped_image_bytes,
                source_size_bytes,
                owner: None,
                trust_path: trust_path.to_path_buf(),
            });
            return;
        }
        NativeDllVerification::Verified {
            bytes,
            mapped_image_bytes,
            sha256,
        } => (bytes, mapped_image_bytes, sha256),
    };

    let base_candidate = NativeModCandidateState {
        record: NativeModUiRecord {
            mod_id: mod_id.clone(),
            name: declaration.name.clone(),
            version: declaration.version.clone(),
            entry: declaration.entry.clone(),
            sha256: sha256.clone(),
            status: NativeModStatus::PendingApproval,
            diagnostic: None,
        },
        dll_path: declaration.dll_path.clone(),
        mapped_image_bytes: mapped_image_bytes as u32,
        source_size_bytes: bytes.len() as u64,
        owner: None,
        trust_path: trust_path.to_path_buf(),
    };
    runtime.register_native_candidate(base_candidate);

    let mut decision = trust_store.decision_for(mod_id, &sha256);
    if decision.is_none()
        && auto_approve_updates
        && trust_store.permits_update(mod_id, &declaration.entry)
    {
        let mut updated_store = trust_store.clone();
        let result = updated_store
            .set_decision(
                mod_id,
                &declaration.entry,
                &sha256,
                NativeTrustDecision::Approved,
            )
            .and_then(|()| updated_store.save(trust_path));
        match result {
            Ok(()) => {
                *trust_store = updated_store;
                decision = Some(NativeTrustDecision::Approved);
                emit_log(
                    LogLevel::Info,
                    LogSourceType::Loader,
                    mod_id,
                    &format!(
                        "Automatically approved native DLL update '{}' (sha256={sha256})",
                        declaration.entry
                    ),
                );
            }
            Err(err) => emit_log(
                LogLevel::Error,
                LogSourceType::Loader,
                mod_id,
                &format!("Could not save automatic native update approval: {err}"),
            ),
        }
    }
    match decision {
        Some(NativeTrustDecision::Approved) => {
            match stage_and_admit_native_dll(
                NativeHostPaths {
                    data_root: &paths.data_root,
                    mod_dir: declaration.dll_path.parent().unwrap_or(&paths.game_root),
                    game_root: &paths.game_root,
                },
                mod_id,
                &declaration.entry,
                &bytes,
                mapped_image_bytes,
                &sha256,
            ) {
                Ok(owner) => {
                    runtime.update_native_candidate_status(
                        mod_id,
                        NativeModStatus::Active,
                        None,
                        Some(owner),
                        None,
                    );
                }
                Err(reason) => {
                    emit_log(LogLevel::Error, LogSourceType::Loader, mod_id, &reason);
                    runtime.update_native_candidate_status(
                        mod_id,
                        NativeModStatus::Failed,
                        None,
                        None,
                        Some(reason),
                    );
                }
            }
        }
        Some(NativeTrustDecision::Denied) => {
            runtime.update_native_candidate_status(
                mod_id,
                NativeModStatus::Denied,
                None,
                None,
                None,
            );
            emit_log(
                LogLevel::Info,
                LogSourceType::Loader,
                mod_id,
                &format!(
                    "Native DLL '{}' (sha256={sha256}) denied by native_trust.toon",
                    declaration.entry
                ),
            );
        }
        None => {
            emit_log(
                LogLevel::Warning,
                LogSourceType::Loader,
                mod_id,
                &format!(
                    "Native DLL '{}' (sha256={sha256}) registered as PendingApproval for in-game Mods UI consent",
                    declaration.entry
                ),
            );
            wake_ui_dispatch();
        }
    }
}

/// Approve, persist trust in `native_trust.toon`, re-hash on disk, and admit `mod_id` from the in-game `Mods` UI.
pub(crate) fn approve_and_load_native_mod(
    mod_id: &str,
    expected_sha256: &str,
) -> Result<(), String> {
    let runtime = global_simoder_runtime();
    let candidate = runtime
        .get_native_candidate(mod_id)
        .ok_or_else(|| format!("Unknown native mod '{mod_id}'"))?;
    if candidate.record.status == NativeModStatus::Active {
        return Ok(());
    }
    let (bytes, mapped_image_bytes, actual_sha256) = read_verified_pe32(&candidate.dll_path)?;
    if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
        runtime.update_native_candidate_status(
            mod_id,
            NativeModStatus::PendingApproval,
            Some(actual_sha256.clone()),
            None,
            Some("DLL bytes changed on disk; re-verify SHA-256 before approving".into()),
        );
        return Err(format!(
            "DLL SHA-256 changed on disk (expected {expected_sha256}, observed {actual_sha256})"
        ));
    }

    let data_root = candidate
        .trust_path
        .parent()
        .ok_or_else(|| "Invalid native_trust.toon path".to_string())?;
    let mut store = NativeTrustStore::load(&candidate.trust_path).unwrap_or_default();
    store
        .set_decision(
            mod_id,
            &candidate.record.entry,
            &actual_sha256,
            NativeTrustDecision::Approved,
        )
        .map_err(|e| e.to_string())?;
    store
        .save(&candidate.trust_path)
        .map_err(|e| e.to_string())?;

    let mod_dir = candidate
        .dll_path
        .parent()
        .unwrap_or(data_root)
        .to_path_buf();
    let game_root = data_root.parent().unwrap_or(data_root).to_path_buf();
    match stage_and_admit_native_dll(
        NativeHostPaths {
            data_root,
            mod_dir: &mod_dir,
            game_root: &game_root,
        },
        mod_id,
        &candidate.record.entry,
        &bytes,
        mapped_image_bytes,
        &actual_sha256,
    ) {
        Ok(owner) => {
            runtime.update_native_candidate_status(
                mod_id,
                NativeModStatus::Active,
                Some(actual_sha256),
                Some(owner),
                None,
            );
            Ok(())
        }
        Err(reason) => {
            runtime.update_native_candidate_status(
                mod_id,
                NativeModStatus::Failed,
                Some(actual_sha256),
                None,
                Some(reason.clone()),
            );
            Err(reason)
        }
    }
}

/// Record user refusal for `(mod_id, expected_sha256)` in `native_trust.toon`.
pub(crate) fn deny_native_mod(mod_id: &str, expected_sha256: &str) -> Result<(), String> {
    let runtime = global_simoder_runtime();
    let candidate = runtime
        .get_native_candidate(mod_id)
        .ok_or_else(|| format!("Unknown native mod '{mod_id}'"))?;
    if !candidate
        .record
        .sha256
        .eq_ignore_ascii_case(expected_sha256)
    {
        return Err(format!(
            "SHA-256 mismatch denying '{mod_id}': expected {}, got {expected_sha256}",
            candidate.record.sha256
        ));
    }
    let mut store = NativeTrustStore::load(&candidate.trust_path).unwrap_or_default();
    store
        .set_decision(
            mod_id,
            &candidate.record.entry,
            &candidate.record.sha256,
            NativeTrustDecision::Denied,
        )
        .map_err(|e| e.to_string())?;
    store
        .save(&candidate.trust_path)
        .map_err(|e| e.to_string())?;
    runtime.update_native_candidate_status(mod_id, NativeModStatus::Denied, None, None, None);
    Ok(())
}

/// Cooperatively quiesce/drain `mod_id` and mark it denied in `native_trust.toon`.
pub(crate) fn revoke_native_mod(mod_id: &str) -> Result<(), String> {
    let runtime = global_simoder_runtime();
    let candidate = runtime
        .get_native_candidate(mod_id)
        .ok_or_else(|| format!("Unknown native mod '{mod_id}'"))?;
    if let Some(owner) = candidate.owner {
        match runtime.shutdown_native_module(owner, false) {
            SdResult::Ok | SdResult::Stale => {
                admitted_owners_list().lock().retain(|h| *h != owner);
            }
            SdResult::Busy => {
                return Err(
                    "Native mod has an in-flight tool callback; retry revocation after it finishes"
                        .into(),
                );
            }
            other => {
                return Err(format!(
                    "Native mod did not drain cleanly ({other:?}); retry revocation"
                ));
            }
        }
    }
    if !candidate.record.sha256.is_empty() {
        let mut store = NativeTrustStore::load(&candidate.trust_path).unwrap_or_default();
        store
            .set_decision(
                mod_id,
                &candidate.record.entry,
                &candidate.record.sha256,
                NativeTrustDecision::Denied,
            )
            .map_err(|e| e.to_string())?;
        store
            .save(&candidate.trust_path)
            .map_err(|e| e.to_string())?;
    }
    runtime.update_native_candidate_status(
        mod_id,
        NativeModStatus::Denied,
        None,
        None,
        Some("Revoked by user in Mods UI".into()),
    );
    Ok(())
}

struct NativeHostPaths<'a> {
    data_root: &'a Path,
    mod_dir: &'a Path,
    game_root: &'a Path,
}

fn stage_and_admit_native_dll(
    host_paths: NativeHostPaths<'_>,
    mod_id: &str,
    entry: &str,
    bytes: &[u8],
    mapped_image_bytes: usize,
    sha256: &str,
) -> Result<SdHandle, String> {
    let staged_path = stage_native_dll(host_paths.data_root, mod_id, entry, bytes, sha256)
        .ok_or_else(|| format!("Failed staging verified native DLL '{entry}'"))?;
    let wide = to_wide_null(staged_path.as_os_str()).map_err(|err| {
        format!(
            "invalid staged native DLL path '{}': {err}",
            staged_path.display()
        )
    })?;
    // SAFETY: Verified 32-bit PE32 copied to isolated staging dir and loaded with LOAD_LIBRARY_SEARCH_SYSTEM32 after explicit user trust approval.
    let h_mod = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if h_mod.is_null() {
        // SAFETY: Immediate Win32 `GetLastError` after failed `LoadLibraryExW`.
        let err_code = unsafe { GetLastError() };
        return Err(format!(
            "LoadLibraryExW failed for '{entry}' (win32={err_code})"
        ));
    }
    let callbacks = resolve_abi_v2_callbacks(
        h_mod,
        mod_id,
        host_paths.mod_dir,
        host_paths.data_root,
        host_paths.game_root,
    )
    .ok_or_else(|| format!("Refused '{entry}': missing required SimoderModule_*V2 exports"))?;
    let reg = NativeModuleRegistration {
        module_id: mod_id.to_string(),
        expected_sha256: sha256.to_string(),
        observed_sha256: sha256.to_string(),
        source_size_bytes: bytes.len(),
        mapped_image_bytes,
        native_trust_approved: true,
    };
    let owner = global_simoder_runtime()
        .load_and_admit_native_module(&reg, callbacks)
        .map_err(|res| match res {
            SdResult::Version => format!(
                "NativeModuleHost rejected admission for '{entry}': unsupported ABI/contract (SD_VERSION); supported ABI major {SD_ABI_MAJOR}, minor {SD_ABI_MINOR}; rebuild the module against a supported SDK contract"
            ),
            other => format!("NativeModuleHost rejected admission for '{entry}': {other:?}"),
        })?;
    admitted_owners_list().lock().push(owner);
    emit_log(
        LogLevel::Info,
        LogSourceType::Loader,
        mod_id,
        &format!(
            "Admitted native module '{mod_id}' (entry='{entry}', slot={}, gen={}, sha256={sha256})",
            owner.slot, owner.generation
        ),
    );
    Ok(owner)
}

fn stage_native_dll(
    data_root: &Path,
    mod_id: &str,
    entry: &str,
    bytes: &[u8],
    expected_sha256: &str,
) -> Option<PathBuf> {
    let dll_name = Path::new(entry)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("module.dll");
    let stage_dir = data_root
        .join("native-staging")
        .join(format!("{mod_id}-{}", &expected_sha256[..16]));
    fs::create_dir_all(&stage_dir).ok()?;
    let _ = reject_reparse_or_symlink(&stage_dir).ok()?;
    let staged_dll = stage_dir.join(dll_name);
    fs::write(&staged_dll, bytes).ok()?;
    let _ = reject_reparse_or_symlink(&staged_dll).ok()?;
    let reread = fs::read(&staged_dll).ok()?;
    let actual_sha = hex::encode(Sha256::digest(&reread));
    actual_sha
        .eq_ignore_ascii_case(expected_sha256)
        .then_some(staged_dll)
}

fn resolve_abi_v2_callbacks(
    h_mod: HModule,
    module_id: &str,
    mod_dir: &Path,
    data_root: &Path,
    game_root: &Path,
) -> Option<Arc<dyn NativeModuleCallbacks>> {
    // SAFETY: `h_mod` must be a live loaded module handle and `name` a symbol it exports; `CString` provides a NUL-terminated name on the stack for the call.
    unsafe fn load_sym(h_mod: HModule, name: &str) -> Option<FarProc> {
        let cstr = CString::new(name).ok()?;
        // SAFETY: Valid loaded `HMODULE` and NUL-terminated ASCII export symbol name.
        let p = proc_address(h_mod, cstr.as_ptr());
        (!p.is_null()).then_some(p)
    }

    // SAFETY: Each symbol signature matches `Simoder-SDK/Native/native.h` undecorated `__cdecl` V2 exports.
    unsafe {
        let q = load_sym(h_mod, "SimoderModule_QueryV2")?;
        let qx = load_sym(h_mod, "SimoderModule_QueryV2Ex")
            .map(|p| transmute::<FarProc, FnQueryV2Ex>(p));
        let ext = load_sym(h_mod, "SimoderModule_SetHostExtV2")
            .map(|p| transmute::<FarProc, FnSetHostExtV2>(p));
        let ext_hooks = load_sym(h_mod, "SimoderModule_SetHostHooksV1")
            .map(|p| transmute::<FarProc, FnSetHostHooksV1>(p));
        let diag_seams = load_sym(h_mod, "SimoderModule_SetDiagnosticSeamsV1")
            .map(|p| transmute::<FarProc, FnSetDiagnosticSeamsV1>(p));
        let obs = load_sym(h_mod, "SimoderModule_SetObservationApiV2")
            .map(|p| transmute::<FarProc, FnSetObservationApiV2>(p));
        let settings = load_sym(h_mod, "SimoderModule_SetSettingsApiV2")
            .map(|p| transmute::<FarProc, FnSetSettingsApiV2>(p));
        let tool = load_sym(h_mod, "SimoderModule_SetToolApiV2")
            .map(|p| transmute::<FarProc, FnSetToolApiV2>(p));
        let renderer = load_sym(h_mod, "SimoderModule_SetRendererApiV1")
            .map(|p| transmute::<FarProc, FnSetRendererApiV1>(p));
        let ui_actions = load_sym(h_mod, "SimoderModule_SetUiActionsApiV1")
            .map(|p| transmute::<FarProc, FnSetUiActionsApiV1>(p));
        let p = load_sym(h_mod, "SimoderModule_PrepareV2")?;
        let a = load_sym(h_mod, "SimoderModule_AdmitV2")?;
        let qu = load_sym(h_mod, "SimoderModule_QuiesceV2")?;
        let d = load_sym(h_mod, "SimoderModule_DrainV2")?;
        Some(Arc::new(Win32NativeCallbacks {
            module_id: module_id.to_string(),
            mod_dir: mod_dir.to_path_buf(),
            data_root: data_root.to_path_buf(),
            game_root: game_root.to_path_buf(),
            query_fn: transmute::<FarProc, FnQueryV2>(q),
            query_v2_ex_fn: qx,
            set_host_ext_fn: ext,
            set_host_hooks_fn: ext_hooks,
            set_diagnostic_seams_fn: diag_seams,
            set_observation_api_fn: obs,
            set_settings_api_fn: settings,
            set_tool_api_fn: tool,
            set_renderer_api_fn: renderer,
            set_ui_actions_api_fn: ui_actions,
            prepare_fn: transmute::<FarProc, FnPrepareV2>(p),
            admit_fn: transmute::<FarProc, FnAdmitV2>(a),
            quiesce_fn: transmute::<FarProc, FnQuiesceV2>(qu),
            drain_fn: transmute::<FarProc, FnDrainV2>(d),
            warned_contract: AtomicBool::new(false),
        }))
    }
}
