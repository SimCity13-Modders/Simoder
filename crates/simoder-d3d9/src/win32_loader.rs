#![allow(unsafe_code)]

//! Win32 system `d3d9.dll` resolver, background bootstrap launcher, and clean runtime teardown
//! for production `i686-pc-windows-msvc` deployment beside `SimCity.exe`.

use std::ffi::{CString, c_void};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::mem::transmute;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use simoder_core::{ConsoleMuteSink, LogConsoleFilter, LogLevel, LogSourceType};
use simoder_crash::BOOTSTRAP_LOG_RELATIVE_PATH;
use simoder_mods::RESERVED_BASE_MOD_ID;

use crate::bootstrap::BootstrapOutcome;
use crate::eawebkit_bridge::initialize_eawebkit_bridge;
use crate::exports::D3d9Export;
use crate::proxy_ffi::{
    FnDirect3DCreate9, FnDirect3DCreate9Ex, global_d3d9_forwarder, global_simoder_runtime,
};
use crate::resource_bridge::{initialize_resource_bridge, shutdown_in_memory_raw_resources};
use crate::win32_console::{
    current_thread_id, start_global_logger, stop_global_logger, unix_time_ms,
};
use crate::win32_cstr::to_wide_null;
use crate::win32_hook_util::proc_address;
use crate::win32_native::{scan_and_load_native_mods, shutdown_admitted_native_owners};
use crate::win32_ui_sync::{on_ui_sync_tick, shutdown_base_ui_host, start_base_ui_host};
use crate::win32_window_dispatch::{
    bind_game_window, configure_ui_tick, current_bound_window, ensure_window_dispatch_healthy,
    find_primary_game_window, is_window_dispatch_drained, shutdown_window_dispatch,
};

type HModule = *mut c_void;

const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
const GET_MODULE_HANDLE_EX_FLAG_PIN: u32 = 0x0000_0001;
const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x0000_0004;

use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, GetModuleFileNameW, GetModuleHandleExW, LoadLibraryExW,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

static PROXY_HMODULE: AtomicUsize = AtomicUsize::new(0);
static SYSTEM_D3D9_INIT: OnceLock<()> = OnceLock::new();
static SYSTEM_D3D9_MODULE: AtomicUsize = AtomicUsize::new(0);
static BOOTSTRAP_STARTED: AtomicBool = AtomicBool::new(false);

/// Return whether the game runtime bootstrap was started in this process.
pub(crate) fn bootstrap_started() -> bool {
    BOOTSTRAP_STARTED.load(Ordering::Acquire)
}

/// Return the system D3D9 image retained by the proxy's process-lifetime load reference.
pub(crate) fn system_d3d9_module() -> usize {
    SYSTEM_D3D9_MODULE.load(Ordering::Acquire)
}

/// Record the installed game-data directory for the shared `GameDataProvider`.
///
/// Region declarations are synthesized synchronously inside `initialize_mods_and_base`, and a
/// region with authored roads or Great Works requests runtime unit templates during that call; the
/// directory must therefore be configured **before** `initialize_mods_and_base` and must not wait
/// for `is_base_ready()`. This only records a path (no I/O): a missing `SimCityData` stays a
/// fail-closed `GameDataUnavailable` at template request time, never a startup panic.
fn configure_game_data_before_region_declarations(game_root: &Path, enabled: bool) {
    if enabled {
        simoder_mods::schema4::configure_game_data_dir(&game_root.join("SimCityData"));
    }
}

/// Resolve the exact loaded proxy DLL for its isolated compiler worker.
pub(crate) fn proxy_module_path() -> Option<PathBuf> {
    let handle = PROXY_HMODULE.load(Ordering::Acquire) as HModule;
    if handle.is_null() {
        None
    } else {
        query_module_filename(handle)
    }
}
pub(crate) static LOADER_STOPPING: AtomicBool = AtomicBool::new(false);

/// Record our own proxy `HMODULE` and disable per-thread `DLL_THREAD_ATTACH` notifications.
pub fn on_process_attach(instance: HModule) {
    PROXY_HMODULE.store(instance as usize, Ordering::Release);
    // SAFETY: Valid `HINSTANCE` supplied by Windows loader in `DllMain(DLL_PROCESS_ATTACH)`.
    unsafe {
        let _ = DisableThreadLibraryCalls(instance);
    }
}

/// Load genuine `<System32>\d3d9.dll` once and populate [`global_d3d9_forwarder`].
pub fn ensure_system_d3d9_loaded() {
    SYSTEM_D3D9_INIT.get_or_init(|| {
        // SAFETY: Preserves caller `GetLastError()`, resolves `<System32>\d3d9.dll` via `LOAD_LIBRARY_SEARCH_SYSTEM32`,
        // and binds real Direct3D9 entrypoints into `global_d3d9_forwarder()`.
        unsafe {
            let prev_err = GetLastError();
            let Some(sys_dir) = query_system_directory() else {
                SetLastError(prev_err);
                return;
            };
            let sys_d3d9 = sys_dir.join("d3d9.dll");
            let Ok(wide) = to_wide_null(sys_d3d9.as_os_str()) else {
                SetLastError(prev_err);
                return;
            };
            let h_orig = LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if h_orig.is_null() {
                SetLastError(prev_err);
                return;
            }
            let own = PROXY_HMODULE.load(Ordering::Acquire) as HModule;
            if !own.is_null() && h_orig == own {
                SetLastError(prev_err);
                return;
            }

            SYSTEM_D3D9_MODULE.store(h_orig as usize, Ordering::Release);

            let forwarder = global_d3d9_forwarder();
            for &export in crate::exports::all_d3d9_exports() {
                let proc_ptr = if let Some(sym) = export.symbol_name() {
                    CString::new(sym)
                        .ok()
                        .map_or(null(), |cstr| proc_address(h_orig, cstr.as_ptr()))
                } else {
                    proc_address(h_orig, export.ordinal() as usize as *const i8)
                };
                if !proc_ptr.is_null() {
                    forwarder.set_ordinal_target(export, proc_ptr as usize);
                }
            }

            let c9 = forwarder.ordinal_target(D3d9Export::Direct3DCreate9);
            if c9 != 0 {
                forwarder.set_create9_target(Some(transmute::<usize, FnDirect3DCreate9>(c9)));
            }
            let c9ex = forwarder.ordinal_target(D3d9Export::Direct3DCreate9Ex);
            if c9ex != 0 {
                forwarder.set_create9ex_target(Some(transmute::<usize, FnDirect3DCreate9Ex>(c9ex)));
            }

            SetLastError(prev_err);
        }
    });
}

/// Pin `d3d9.dll` in process memory and spawn the one-shot Simoder runtime bootstrap worker.
pub fn spawn_bootstrap_once() {
    if BOOTSTRAP_STARTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    // SAFETY: Preserves caller `GetLastError()` and pins this DLL (`GET_MODULE_HANDLE_EX_FLAG_PIN`)
    // before starting a background initialization thread off the graphics call stack.
    unsafe {
        let prev_err = GetLastError();
        let mut pinned: HModule = null_mut();
        let _ = GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            spawn_bootstrap_once as *const () as *const u16,
            &mut pinned,
        );
        SetLastError(prev_err);
    }

    let _ = std::thread::Builder::new()
        .name("simoder-bootstrap".to_string())
        .spawn(run_bootstrap_worker);
}

/// Cooperatively quiesce and drain loaded native mod generations on safe DLL detach.
pub fn shutdown_loaded_native_modules() {
    LOADER_STOPPING.store(true, Ordering::Release);
    shutdown_window_dispatch();
    for _ in 0..40 {
        if is_window_dispatch_drained() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    shutdown_base_ui_host();
    crate::app_windows::shutdown_app_windows();
    shutdown_in_memory_raw_resources();
    crate::win32_dev_ui::shutdown_dev_ui_mods();
    shutdown_admitted_native_owners();
    crate::hooks::slot_hooks::shutdown();
    crate::win32_eawebkit_debuglog_hook::uninstall_eawebkit_debuglog_hook();
    crate::win32_ods_hook::uninstall_output_debug_string_hooks();
    stop_global_logger();
}

/// Confirm that the DLL containing a tested native callback stays mapped until process exit.
pub(crate) fn pin_proxy_code(address: *const ()) -> bool {
    // SAFETY: The address is a callback compiled into this proxy. In FROM_ADDRESS mode
    // Windows uses the address to locate the owning module without reading a string.
    unsafe {
        let before = GetLastError();
        let mut module = null_mut();
        let result = GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            address.cast::<u16>(),
            &mut module,
        ) != 0
            && !module.is_null();
        SetLastError(before);
        result
    }
}

fn run_bootstrap_worker() {
    let own = PROXY_HMODULE.load(Ordering::Acquire) as HModule;
    let proxy_path = if !own.is_null() {
        query_module_filename(own)
    } else {
        // SAFETY: Queries module handle owning `spawn_bootstrap_once`.
        unsafe {
            let mut h: HModule = null_mut();
            let _ = GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                spawn_bootstrap_once as *const () as *const u16,
                &mut h,
            );
            query_module_filename(h)
        }
    };
    let executable_path = query_module_filename(null_mut());
    let system_dir = query_system_directory();

    let (Some(proxy_dll_path), Some(executable_path), Some(system_dir)) =
        (proxy_path, executable_path, system_dir)
    else {
        return;
    };

    let unix_ms = unix_time_ms();

    match global_simoder_runtime().boot(&proxy_dll_path, &executable_path, &system_dir, unix_ms) {
        Ok(BootstrapOutcome::Initialized {
            paths,
            config,
            build,
        }) => {
            // Publish the verified build assessment for the read-only `host-status` observation.
            crate::diagnostics_observation::publish_build_assessment(build.as_ref());
            let build_verified = build.as_ref().is_some_and(|b| b.verified_retail_file);
            let console_config = &config.developer_console;
            let _ = start_global_logger(
                &paths.data_root,
                Arc::clone(global_simoder_runtime().logs()),
                LogConsoleFilter::from(console_config),
                ConsoleMuteSink::new(console_config.mute.clone(), console_config.mute_in_file),
                build_verified,
            );
            crate::win32_crash::install_crash_handler(&paths.data_root);
            emit_log(
                LogLevel::Info,
                LogSourceType::Loader,
                "simoder.crash",
                "Installed Win32 unhandled exception crash handler (crashes/ + report UI)",
            );
            let console_active = crate::win32_console::is_developer_console_active();
            let ods_hooks = crate::win32_ods_hook::install_output_debug_string_hooks(Arc::clone(
                global_simoder_runtime().logs(),
            ));
            emit_log(
                LogLevel::Info,
                LogSourceType::Loader,
                "simoder.console",
                &format!(
                    "Installed {ods_hooks} OutputDebugStringA/W IAT hook(s) for [GAME] log capture"
                ),
            );

            let summary = format!(
                "Simoder runtime initialized: pid={} exe='{}' mods_dir='{}' enabled={} dev_mode={} build_verified={} console_enabled={} console_active={} level={}",
                std::process::id(),
                executable_path.display(),
                config.mods_dir,
                config.enabled,
                config.dev_mode,
                build_verified,
                config.developer_console.enabled,
                console_active,
                config.developer_console.level.as_str(),
            );
            emit_log(
                LogLevel::Info,
                LogSourceType::Loader,
                "simoder-d3d9",
                &summary,
            );
            append_bootstrap_log(&paths.data_root, &summary);

            // Read-only diagnostic: name every stale static `000_*.package` in `SimCityData`
            // so a leftover pre-streaming deploy is visible in the log. No file is deleted, moved,
            // renamed or migrated; the repair stays manual (region-engine repair procedure).
            crate::region_engine::warn_stale_static_packages(&paths.game_root.join("SimCityData"));

            if !build_verified {
                emit_log(
                    LogLevel::Warning,
                    LogSourceType::Loader,
                    "simoder-d3d9",
                    "Game build fingerprint does not match verified 10.3.6.0 profile; Developer Console suppressed",
                );
            }

            {
                crate::automation_scope::publish_config_scope(&config.automation);
                let version = crate::win32_semantic_abi::SEMANTIC_HOST_API_V2.version;
                emit_log(
                    LogLevel::Info,
                    LogSourceType::Loader,
                    "simoder.mcp.probe",
                    &format!(
                        "Semantic ABI v{version} game-operation routes: {}",
                        crate::game_operations::startup_route_catalogue()
                    ),
                );
            }

            match config.renderer.resolve() {
                Ok(resolved) => crate::chunk_renderer::runtime::initialize_chunk_renderer(resolved),
                Err(error) => {
                    // The log below promises Balanced defaults; publish the matching terrain-mesh
                    // factor so a custom city on this error path does not stay at the Low (1x)
                    // scalar initial value.
                    crate::region_engine::profile::set_terrain_mesh_scale(
                        simoder_formats::RendererPreset::Balanced.terrain_mesh_scale(),
                    );
                    emit_log(
                        LogLevel::Warning,
                        LogSourceType::Loader,
                        "simoder.chunk-renderer",
                        &format!("Invalid renderer config; keeping Balanced defaults: {error}"),
                    )
                }
            }

            let mods_root = paths.game_root.join(&config.mods_dir);
            #[cfg(target_arch = "x86")]
            if config.enabled
                && build_verified
                && let Some(build) = &build
            {
                // The terrain spare-uniform uploader is armed only behind the same verified-retail
                // gate as the seams: an unverified build never reads the game's device global.
                crate::region_engine::region_uv::install(true);
                match crate::region_engine::hooks::install_region_engine_hooks(&build.file_sha256) {
                    Ok(hooks) => emit_log(
                        LogLevel::Info,
                        LogSourceType::Loader,
                        "simoder.region_engine",
                        &format!(
                            "Installed {} region-engine hooks ({} seams verified on 10.3.6.0, cZoningGrid inner dispatch {})",
                            hooks.installed,
                            hooks.verified_seams,
                            if hooks.inner_zoning_grid_dispatch {
                                "enabled"
                            } else {
                                "deferred"
                            },
                        ),
                    ),
                    Err(error) => emit_log(
                        LogLevel::Warning,
                        LogSourceType::Loader,
                        "simoder.region_engine",
                        &error,
                    ),
                }
            }
            // Configure game data before the declaration pass synthesizes region templates; see
            // `configure_game_data_before_region_declarations` (not gated on base readiness).
            configure_game_data_before_region_declarations(&paths.game_root, config.enabled);

            if config.enabled && !mods_root.join(RESERVED_BASE_MOD_ID).exists() {
                let _ = crate::win32_console::prompt_and_bootstrap_base(&mods_root);
            }

            if let Err(err) = global_simoder_runtime().initialize_mods_and_base(
                &mods_root,
                &paths.data_root,
                config.enabled,
            ) {
                emit_log(
                    LogLevel::Error,
                    LogSourceType::Loader,
                    "simoder-d3d9",
                    &format!(
                        "Mandatory '{RESERVED_BASE_MOD_ID}' check failed ({err}); native module admission blocked (SdResult::NotReady)"
                    ),
                );
            }

            // Renderer bridge discovery/validation and host-tool registration run off the render
            // thread after the ModManager restored enabled mods, so mod-owned shader packs are only
            // considered for live-effective mods whose current manifest declares the
            // `renderer.shader` capability. The bridge is admitted only when the runtime is enabled
            // and the on-disk executable is the verified retail file (`verified_retail_file`); its
            // pack pin is the canonical verified retail identity (file plus loaded `.text` digest).
            // `build.text_sha256` is the packed on-disk raw `.text` digest retained for diagnostics
            // (not logged/serialized and never a pin), not the loaded digest the pack contract pins. No
            // enabled/capability-approved roots or a disabled/unverified runtime leaves the bridge
            // in retail state; authorization is re-evaluated on tool calls and the watcher tick.
            crate::renderer_bridge::runtime::bootstrap(
                &paths.data_root,
                &mods_root,
                build.as_ref(),
                config.enabled,
            );
            crate::renderer_bridge::tools::register_host_tools();

            scan_and_load_native_mods(&paths, &mods_root, &config);

            if config.enabled {
                crate::win32_dev_ui::init_dev_ui_mods(
                    &paths.data_root,
                    &mods_root,
                    config.hot_reload_enabled()
                        && (config.dev_mode || config.developer_console.enabled),
                );
            }

            if config.enabled && global_simoder_runtime().is_base_ready() {
                crate::app_windows::configure_app_window_paths(
                    &paths.game_root.join("SimCityData"),
                    &paths.data_root,
                );
                if let Err(err) = initialize_resource_bridge(build_verified) {
                    emit_log(
                        LogLevel::Warning,
                        LogSourceType::Loader,
                        "simoder.resources",
                        &format!("In-memory resource bridge unavailable: {err}"),
                    );
                } else {
                    emit_log(
                        LogLevel::Info,
                        LogSourceType::Loader,
                        "simoder.resources",
                        "Initialized verified in-memory IResourceManager / DatabasePackedFile bridge",
                    );
                }
                if let Err(err) = crate::prop_host::initialize_prop_live_refresh(build_verified) {
                    emit_log(
                        LogLevel::Warning,
                        LogSourceType::Loader,
                        "simoder.props",
                        &format!("PROP live refresh unavailable: {err}"),
                    );
                }
                if let Err(err) = crate::prop_host::initialize_instance_hook(build_verified) {
                    emit_log(
                        LogLevel::Warning,
                        LogSourceType::Loader,
                        "simoder.props",
                        &format!("PROP per-instance hook unavailable: {err}"),
                    );
                }
                if let Err(err) = crate::prop_host::initialize_building_feed(build_verified) {
                    emit_log(
                        LogLevel::Warning,
                        LogSourceType::Loader,
                        "simoder.props",
                        &format!("PROP building feed unavailable: {err}"),
                    );
                }

                let eawebkit = initialize_eawebkit_bridge(build_verified);
                start_base_ui_host(&mods_root, &config);
                if let Err(err) = eawebkit {
                    emit_log(
                        LogLevel::Warning,
                        LogSourceType::Loader,
                        "simoder.ui",
                        &format!("EAWebKit UI bridge unavailable: {err}"),
                    );
                } else {
                    try_attach_eawebkit_debuglog_hook(false);
                    configure_ui_tick(on_ui_sync_tick);
                    let mut last_watch: Option<(Option<usize>, usize)> = None;
                    let mut last_failed_bind: Option<usize> = None;
                    while !LOADER_STOPPING.load(Ordering::Acquire) {
                        let found = find_primary_game_window();
                        let bound = current_bound_window();
                        if last_watch != Some((found, bound)) {
                            last_watch = Some((found, bound));
                            let found_str = match found {
                                Some(h) => format!("0x{h:X}"),
                                None => "none".to_string(),
                            };
                            emit_log(
                                LogLevel::Debug,
                                LogSourceType::Loader,
                                "simoder.ui",
                                &format!("Window watcher: found={found_str}, bound=0x{bound:X}"),
                            );
                        }
                        if let Some(hwnd) = found {
                            if hwnd != bound {
                                if bind_game_window(hwnd) {
                                    crate::win32_window_dispatch::wake_ui_dispatch();
                                    last_failed_bind = None;
                                    emit_log(
                                        LogLevel::Info,
                                        LogSourceType::Loader,
                                        "simoder.ui",
                                        &format!(
                                            "Attached UI sync dispatcher to game HWND 0x{hwnd:X}"
                                        ),
                                    );
                                } else if last_failed_bind != Some(hwnd) {
                                    last_failed_bind = Some(hwnd);
                                    emit_log(
                                        LogLevel::Warning,
                                        LogSourceType::Loader,
                                        "simoder.ui",
                                        &format!("bind_game_window(0x{hwnd:X}) returned false"),
                                    );
                                }
                            } else if let Some(reason) = ensure_window_dispatch_healthy(hwnd) {
                                emit_log(
                                    LogLevel::Info,
                                    LogSourceType::Loader,
                                    "simoder.ui",
                                    &format!(
                                        "Re-attached UI sync dispatcher to game HWND 0x{hwnd:X} ({reason})"
                                    ),
                                );
                            }
                        } else if bound != 0
                            && let Some(reason) = ensure_window_dispatch_healthy(bound)
                        {
                            emit_log(
                                LogLevel::Debug,
                                LogSourceType::Loader,
                                "simoder.ui",
                                &format!(
                                    "Detached UI sync dispatcher from game HWND 0x{bound:X} ({reason})"
                                ),
                            );
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
            }
        }
        Ok(BootstrapOutcome::DisabledByMarkerFile { marker_path }) => {
            if let Some(data_root) = marker_path.parent() {
                append_bootstrap_log(
                    data_root,
                    "Simoder runtime disabled by proxy.disabled marker; graphics forwarding active",
                );
            }
        }
        Ok(BootstrapOutcome::DisabledNonSimCityProcess { .. })
        | Ok(BootstrapOutcome::SkippedAlreadyRequested) => {}
        Err(err) => {
            if let Some(parent) = proxy_dll_path.parent().and_then(Path::parent) {
                append_bootstrap_log(&parent.join("simoder"), &format!("Bootstrap error: {err}"));
            }
        }
    }
    // A worker that never reached the declaration pass (disabled proxy, non-SimCity process, boot
    // error, or shutdown) must not leave the device-creation gate waiting out its timeout; settle
    // it on the current side (fail closed). The initialized path already resolved during the
    // declaration pre-scan.
    crate::region_engine::global_region_registry().mark_control_map_rt_side_resolved();
}

fn query_system_directory() -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    // SAFETY: Valid mutable UTF-16 output buffer of length `32768`.
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

pub(crate) fn query_module_filename(h_mod: HModule) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    // SAFETY: Valid mutable UTF-16 output buffer and `HMODULE` (or `null` for executable).
    let len = unsafe { GetModuleFileNameW(h_mod, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

pub(crate) fn try_attach_eawebkit_debuglog_hook(warn_on_err: bool) {
    match crate::win32_eawebkit_debuglog_hook::install_eawebkit_debuglog_hook(Arc::clone(
        global_simoder_runtime().logs(),
    )) {
        Ok(true) => emit_log(
            LogLevel::Info,
            LogSourceType::Loader,
            "simoder.ui",
            "Installed EAWebKitClient::DebugLog vtable hook via String-XREF anchor",
        ),
        Ok(false) => {}
        Err(err) if warn_on_err => emit_log(
            LogLevel::Warning,
            LogSourceType::Loader,
            "simoder.ui",
            &format!("EAWebKitClient::DebugLog vtable hook skipped: {err}"),
        ),
        Err(_) => {}
    }
}

pub(crate) fn emit_log(
    level: LogLevel,
    source_type: LogSourceType,
    source_name: &str,
    message: &str,
) {
    let _ = global_simoder_runtime().logs().push(
        unix_time_ms(),
        source_type,
        source_name,
        level,
        current_thread_id(),
        message,
    );
}

fn append_bootstrap_log(data_root: &Path, message: &str) {
    let log_path = data_root.join(BOOTSTRAP_LOG_RELATIVE_PATH);
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(file, "[simoder] {message}");
    }
}
