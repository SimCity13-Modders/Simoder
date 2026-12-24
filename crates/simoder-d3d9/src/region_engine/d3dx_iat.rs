#![cfg_attr(test, allow(dead_code))] // host test builds do not run the x86 IAT seam.

//! Fail-closed `d3dx9_43!D3DXCompileShader` IAT-slot seam (seam 29), probe only.
//!
//! Both retail HLSL compile wrappers funnel through the **one** import-address-table slot at
//! `SimCity.exe` image RVA [`D3DX_IAT_SLOT_RVA`] (`0x008E_E88C`, VA `0x00CE_E88C`): the vertex
//! wrapper `0x0042_2D60` at call site `0x0042_2DD4` and the pixel wrapper `0x0042_2E20` at call site
//! `0x0042_2E94`. Seam 28 patches only the vertex call site, so the pixel path (the far-LOD
//! sun-shadow `parallelLight2ShadowInvApply` program) never reached it. Exchanging the slot's
//! pointer covers both wrappers without touching a single game code byte.
//!
//! # Resolution and fail-closed verification
//!
//! The module that owns the slot is resolved the same way the rest of the crate resolves a loaded
//! exporter ([`GetModuleHandleA`](windows_sys::Win32::System::LibraryLoader::GetModuleHandleA) by
//! name); the expected pointer is the module's `D3DXCompileShader` export
//! ([`GetProcAddress`](windows_sys::Win32::System::LibraryLoader::GetProcAddress), documented export
//! ordinal 14). The recorded unpacked image resolves that export as
//! `module_base + [`D3DX_EXPORT_RVA`]`, which is kept as a log-only identity cross-check.
//!
//! The live slot is read before any write and must equal the expected pointer exactly. On any
//! mismatch (or an unreadable slot / missing module or export) installation returns a typed
//! [`IatSlotError`] naming the observed and expected pointers and **leaves the slot untouched**.
//! The two verified wrapper call-site prefixes are re-checked as a compatibility pin and reported,
//! never patched.
//!
//! # The patch
//!
//! The swap uses the crate's single pointer-slot writer
//! ([`crate::win32_pointer_slot::patch_pointer_slot`]: transient `VirtualProtect` under the shared
//! slot-protection mutex, 4-byte write, restored page protection). The stub is an ordinary
//! `extern "stdcall"` function, so the compiler emits the retail `ret 0x28` (ten arguments) and the
//! original `HRESULT` comes back in `EAX`; it forwards the untouched argument frame to the saved
//! original pointer.
//!
//! # Shipped failure attribution and probe
//!
//! The stub changes no shader byte or argument. A failed forwarded compile (`hr < 0`) emits one
//! bounded `region-load stage=dx … stage=shader-compile` Warning with the original HRESULT
//! After a successful forwarded compile the stub reads the compiled
//! `ID3DXBuffer`/`ID3DBlob` through its COM vtable (`GetBufferPointer` `+0x0C`,
//! `GetBufferSize` `+0x10`) and emits one bounded line per distinct compiled program through
//! [`super::d3dx_compile_probe`]. Every read is defensive: an unreadable string, source or buffer
//! only degrades the line, it never affects the forwarded call.

use std::fmt;

/// Image-relative address of the `SimCity.exe` `d3dx9_43!D3DXCompileShader` IAT slot.
pub(crate) const D3DX_IAT_SLOT_RVA: u32 = 0x008E_E88C;

/// Recorded image-relative offset of the `D3DXCompileShader` export inside `d3dx9_43.dll`.
///
/// The recorded slot value `0x6D4C_5FDB` resolves as module base `0x6D3E_0000` plus this RVA
/// (`0xE5FDB`, export ordinal 14).
pub(crate) const D3DX_EXPORT_RVA: u32 = 0x000E_5FDB;

/// ANSI module name passed to `GetModuleHandleA` (NUL-terminated).
pub(crate) const D3DX_MODULE_NAME: &[u8] = b"d3dx9_43.dll\0";

/// ANSI export name passed to `GetProcAddress` (NUL-terminated).
pub(crate) const D3DX_EXPORT_NAME: &[u8] = b"D3DXCompileShader\0";

/// Declared argument count of `D3DXCompileShader` (ten).
pub(crate) const D3DX_COMPILE_ARGUMENTS: usize = 10;

/// Bytes the `__stdcall` callee cleans: ten arguments × 4 = `0x28`.
pub(crate) const D3DX_COMPILE_STACK_BYTES: u32 = (D3DX_COMPILE_ARGUMENTS as u32) * 4;

/// Image-relative address of the **pixel** wrapper compile call site (compatibility pin only).
pub(crate) const PS_COMPILE_SITE_RVA: u32 = 0x0002_2E94;

/// Verified retail prefix of the pixel wrapper compile call site.
pub(crate) const PS_COMPILE_SITE_PREFIX: &[u8] = &[0xE8, 0x47, 0x49, 0x67, 0x00];

/// `E_FAIL`, returned only while the saved original pointer is somehow absent.
const E_FAIL: i32 = 0x8000_4005u32 as i32;

/// The expected export pointer for a loaded exporter module base.
///
/// Returns `None` on address overflow, so a corrupted module base cannot wrap.
pub(crate) fn expected_export_va(module_base: usize, export_rva: u32) -> Option<usize> {
    module_base.checked_add(export_rva as usize)
}

/// Why the IAT-slot seam refused to install.
///
/// Every variant leaves the slot untouched; [`Self::Mismatch`] names both pointers so the loader
/// log answers "what was there and what should have been there" without a debugger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IatSlotError {
    /// `d3dx9_43.dll` is not loaded at hook-install time.
    ///
    /// The packing loader resolves the executable's imports at process start, so this is an
    /// install-order fact, not a reason to guess a module base.
    ModuleNotLoaded,
    /// The loaded `d3dx9_43.dll` does not export `D3DXCompileShader`.
    ExportMissing,
    /// The live slot could not be read (unmapped or unreadable).
    SlotUnreadable,
    /// The live slot value is not the expected export pointer.
    Mismatch {
        /// The export pointer computed from the loaded module.
        expected: usize,
        /// The value observed in the live IAT slot.
        observed: usize,
    },
}

impl fmt::Display for IatSlotError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ModuleNotLoaded => write!(
                formatter,
                "D3DXCompileShader IAT seam: d3dx9_43.dll is not loaded"
            ),
            Self::ExportMissing => write!(
                formatter,
                "D3DXCompileShader IAT seam: the loaded d3dx9_43.dll has no D3DXCompileShader export"
            ),
            Self::SlotUnreadable => write!(
                formatter,
                "D3DXCompileShader IAT seam: the import slot is unreadable"
            ),
            Self::Mismatch { expected, observed } => write!(
                formatter,
                "D3DXCompileShader IAT seam: slot observed 0x{observed:08X}, expected 0x{expected:08X}"
            ),
        }
    }
}

/// Fail-closed slot check: the observed pointer must equal the expected export pointer.
///
/// Pure so the synthetic-slot test can prove the comparison and the diagnostics without D3D.
pub(crate) fn verify_iat_slot(expected: usize, observed: usize) -> Result<(), IatSlotError> {
    if expected != 0 && observed == expected {
        Ok(())
    } else {
        Err(IatSlotError::Mismatch { expected, observed })
    }
}

/// Read a bounded, printable-only argument string (NUL-terminated or not) for the probe line.
///
/// Returns an empty string when the pointer is null/unreadable; callers bound the length.
#[cfg(all(windows, target_arch = "x86", not(test)))]
fn read_printable_argument(accumulator: usize, max_bytes: usize) -> String {
    if accumulator < crate::config::MIN_VALID_USER_ADDRESS as usize {
        return String::new();
    }
    let Some(raw) = crate::win32_hook_util::read_remote_cstr(accumulator, max_bytes) else {
        return String::new();
    };
    raw.chars()
        .take(max_bytes)
        .filter(|character| character.is_ascii_graphic() || *character == ' ')
        .collect()
}

/// Runtime install/stub for the x86 artifact.
#[cfg(all(windows, target_arch = "x86", not(test)))]
mod runtime {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    use parking_lot::Mutex;
    use simoder_core::{LogLevel, LogSourceType};

    use super::{
        D3DX_COMPILE_ARGUMENTS, D3DX_COMPILE_STACK_BYTES, D3DX_EXPORT_NAME, D3DX_EXPORT_RVA,
        D3DX_IAT_SLOT_RVA, D3DX_MODULE_NAME, E_FAIL, IatSlotError, PS_COMPILE_SITE_PREFIX,
        PS_COMPILE_SITE_RVA, expected_export_va, read_printable_argument, verify_iat_slot,
    };
    use crate::region_engine::d3dx_compile_probe::{
        IAT_PROBE_BLOB_HASH_BYTES, IAT_PROBE_ENTRY_MAX, IAT_PROBE_PROFILE_MAX, IAT_PROBE_SRC_MAX,
        ProbeAdmit, ProbeBudget, iat_attempt_line, iat_probe_key, summary_line,
    };
    use crate::region_engine::d3dx_compile_runtime::{
        GetBufferPointerFn, GetBufferSizeFn, vtable_entry,
    };
    use crate::region_engine::hooks::fnv1a64;
    use crate::win32_hook_util::{read_bytes_exact, read_struct};
    use crate::win32_pointer_slot::patch_pointer_slot;

    const LOG_TARGET: &str = "simoder.region";

    /// The retail `D3DXCompileShader` ABI: ten 4-byte words, `HRESULT` in `EAX`, callee cleans.
    type D3dxCompileShaderFn = unsafe extern "stdcall" fn(
        usize,
        u32,
        usize,
        usize,
        usize,
        usize,
        u32,
        usize,
        usize,
        usize,
    ) -> i32;

    /// The verified original compiler pointer, stored before the slot is exchanged.
    static ORIG_D3DX_COMPILE_SHADER: OnceLock<D3dxCompileShaderFn> = OnceLock::new();

    /// Process-lifetime probe budget shared by every intercepted compile.
    static D3DX_IAT_PROBE: OnceLock<Mutex<ProbeBudget>> = OnceLock::new();

    /// Verify the two wrapper call-site prefixes and report them; never patches them.
    fn pin_call_sites(image_base: u32) {
        use crate::hooks::RegionSeam;

        let (vs_rva, vs_prefix) = RegionSeam::D3dxCompileShader.retail_spec();
        let vs = prefix_matches(image_base, vs_rva, vs_prefix);
        let ps = prefix_matches(image_base, PS_COMPILE_SITE_RVA, PS_COMPILE_SITE_PREFIX);
        crate::win32_loader::emit_log(
            LogLevel::Info,
            LogSourceType::Loader,
            LOG_TARGET,
            &format!(
                "REGION_D3DXCOMPILE iat pin vs={} ps={} (log-only, call sites unpatched)",
                if vs { "ok" } else { "drift" },
                if ps { "ok" } else { "drift" },
            ),
        );
    }

    /// Whether the live image carries `prefix` at `image_base + rva`.
    fn prefix_matches(image_base: u32, rva: u32, prefix: &[u8]) -> bool {
        let mut observed = [0u8; 8];
        let len = prefix.len().min(observed.len());
        image_base
            .checked_add(rva)
            .and_then(|va| read_bytes_exact(va as usize, &mut observed[..len]).then_some(()))
            .is_some_and(|()| observed[..len] == *prefix)
    }

    /// Install the IAT-slot seam: resolve, verify, then exchange the slot through the shared writer.
    ///
    /// `slot_va` is the image-resolved slot address (`image_base + D3DX_IAT_SLOT_RVA`).
    ///
    /// # Errors
    ///
    /// Returns [`IatSlotError`]'s text and leaves the slot untouched when `d3dx9_43.dll` is not
    /// loaded, the export is absent, the slot is unreadable or its live value differs from the
    /// expected export pointer. Also fails when the shared writer refuses the exchange.
    pub(crate) fn install_iat_seam(slot_va: u32, image_base: u32) -> Result<(), String> {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

        // SAFETY: both literals are NUL-terminated; `GetModuleHandleA` only inspects the name.
        let module = unsafe { GetModuleHandleA(D3DX_MODULE_NAME.as_ptr()) };
        if module.is_null() {
            return Err(IatSlotError::ModuleNotLoaded.to_string());
        }
        let module_base = module as usize;
        // SAFETY: `GetModuleHandleA` returned a live module handle and the NUL-terminated export
        // name is the documented `D3DXCompileShader` export of `d3dx9_43.dll`.
        let Some(export) = (unsafe { GetProcAddress(module, D3DX_EXPORT_NAME.as_ptr()) }) else {
            return Err(IatSlotError::ExportMissing.to_string());
        };
        let expected = export as usize;

        // Log-only identity cross-check against the recorded unpacked image.
        if let Some(recorded) = expected_export_va(module_base, D3DX_EXPORT_RVA)
            && recorded != expected
        {
            crate::win32_loader::emit_log(
                LogLevel::Warning,
                LogSourceType::Loader,
                LOG_TARGET,
                &format!(
                    "REGION_D3DXCOMPILE iat export-pin drift base=0x{module_base:08X} \
                     recorded=0x{recorded:08X} export=0x{expected:08X}"
                ),
            );
        }

        let Some(observed) = read_struct::<usize>(slot_va as usize) else {
            return Err(IatSlotError::SlotUnreadable.to_string());
        };
        verify_iat_slot(expected, observed).map_err(|error| error.to_string())?;
        pin_call_sites(image_base);

        // SAFETY: `observed` was just verified to be the live `D3DXCompileShader` export of the
        // loaded `d3dx9_43.dll`, whose documented signature is the ten-word `__stdcall` ABI above.
        let original = unsafe { std::mem::transmute::<usize, D3dxCompileShaderFn>(observed) };
        let _ = ORIG_D3DX_COMPILE_SHADER.set(original);

        // The Rust stub address carries the retail `ret 0x28` (ten arguments) and the `i32`
        // (`HRESULT`) return the slot's callers expect.
        let stub = d3dx_compile_shader_iat as *const () as usize;
        if !patch_pointer_slot(slot_va as usize, stub) {
            return Err(
                "D3DXCompileShader IAT seam: the shared pointer-slot writer refused the slot"
                    .to_string(),
            );
        }
        crate::win32_loader::emit_log(
            LogLevel::Info,
            LogSourceType::Loader,
            LOG_TARGET,
            &format!(
                "REGION_D3DXCOMPILE iat installed slot=0x{slot_va:08X} \
                 (rva=0x{D3DX_IAT_SLOT_RVA:08X}) original=0x{observed:08X} stub=0x{stub:08X} \
                 args={D3DX_COMPILE_ARGUMENTS} stack=0x{D3DX_COMPILE_STACK_BYTES:02X}"
            ),
        );
        Ok(())
    }

    /// The IAT-slot stub: forward the untouched ten-word frame, then probe a successful compile.
    ///
    /// The function has the retail `D3DXCompileShader` signature, so the wrapper's `cdecl` caller
    /// observes the same `ret 0x28` cleanup and the same `HRESULT` in `EAX` as a direct call.
    // SAFETY: Emitted `stdcall` IAT detour matching the retail `D3DXCompileShader` signature; arguments are forwarded unchanged and the wrapper preserves `ret 0x28` and the `HRESULT` in `EAX`.
    unsafe extern "stdcall" fn d3dx_compile_shader_iat(
        p_src_data: usize,
        src_data_len: u32,
        p_defines: usize,
        p_include: usize,
        p_function_name: usize,
        p_profile: usize,
        flags: u32,
        pp_shader: usize,
        pp_error_msgs: usize,
        pp_constant_table: usize,
    ) -> i32 {
        let Some(original) = ORIG_D3DX_COMPILE_SHADER.get().copied() else {
            return E_FAIL;
        };
        // SAFETY: the slot exchange routes the retail call here with its own untouched argument
        // frame; `original` is the verified export pointer saved before the exchange.
        let hr = unsafe {
            original(
                p_src_data,
                src_data_len,
                p_defines,
                p_include,
                p_function_name,
                p_profile,
                flags,
                pp_shader,
                pp_error_msgs,
                pp_constant_table,
            )
        };
        if hr >= 0 {
            probe_compiled_compile(
                p_src_data,
                src_data_len,
                p_function_name,
                p_profile,
                hr,
                pp_shader,
            );
        } else {
            // Shipped failure attribution: the final D3DXCompileShader
            // HRESULT is the compile/assemble result the two wrappers see; `src_data_len` becomes
            // the bounded `resource=shader-compile:site=iat:src=<n>B` token.
            crate::region_engine::load_diagnostics::emit_dx_failure(
                hr,
                crate::region_engine::load_diagnostics::DxStage::ShaderCompile,
                src_data_len,
                0,
                0,
                0,
            );
        }
        hr
    }

    /// Emit one bounded probe line for a successful forwarded compile. Never changes the result.
    fn probe_compiled_compile(
        p_src_data: usize,
        src_data_len: u32,
        p_function_name: usize,
        p_profile: usize,
        hr: i32,
        pp_shader: usize,
    ) {
        let profile = read_printable_argument(p_profile, IAT_PROBE_PROFILE_MAX);
        let entry = read_printable_argument(p_function_name, IAT_PROBE_ENTRY_MAX);
        let src_len = src_data_len as usize;
        let hash_len = src_len.min(IAT_PROBE_SRC_MAX);
        let mut source = vec![0u8; hash_len];
        let source = read_bytes_exact(p_src_data, &mut source).then_some(source);
        let src_fnv = source.as_deref().map_or(0, fnv1a64);
        let (blob_size, blob_fnv) = probe_blob(pp_shader);

        let budget = D3DX_IAT_PROBE.get_or_init(|| Mutex::new(ProbeBudget::new()));
        let mut budget = budget.lock();
        let key = iat_probe_key(src_fnv, blob_fnv);
        if budget.admit(key) == ProbeAdmit::Suppressed {
            let summary = budget.take_summary();
            drop(budget);
            if let Some(summary) = summary {
                crate::win32_loader::emit_log(
                    LogLevel::Info,
                    LogSourceType::Loader,
                    LOG_TARGET,
                    &summary_line(summary),
                );
            }
            return;
        }
        drop(budget);
        crate::win32_loader::emit_log(
            LogLevel::Info,
            LogSourceType::Loader,
            LOG_TARGET,
            &iat_attempt_line(&profile, &entry, src_len, src_fnv, hr, blob_size, blob_fnv),
        );
    }

    /// Read `(size, FNV-1a 64)` of the compiled `ID3DXBuffer`/`ID3DBlob`, `(0, 0)` if unreadable.
    fn probe_blob(pp_shader: usize) -> (usize, u64) {
        let Some(slot) = read_struct::<usize>(pp_shader) else {
            return (0, 0);
        };
        if slot == 0 {
            return (0, 0);
        }
        let buffer = slot as *mut c_void;
        let Some(get_size) = vtable_entry::<GetBufferSizeFn>(buffer, 0x10) else {
            return (0, 0);
        };
        let Some(get_pointer) = vtable_entry::<GetBufferPointerFn>(buffer, 0x0C) else {
            return (0, 0);
        };
        // SAFETY: `slot` is the compiler's `ID3DXBuffer` output; the two vtable methods are the
        // documented SDK ones and only read the interface.
        let size = unsafe { get_size(buffer) } as usize;
        // SAFETY: same live object; the pointer method only reads the interface.
        let pointer = unsafe { get_pointer(buffer) };
        if pointer.is_null() || size == 0 {
            return (size, 0);
        }
        let len = size.min(IAT_PROBE_BLOB_HASH_BYTES);
        let mut program = vec![0u8; len];
        if !read_bytes_exact(pointer as usize, &mut program) {
            return (size, 0);
        }
        (size, fnv1a64(&program))
    }
}

#[cfg(all(windows, target_arch = "x86", not(test)))]
pub(crate) use runtime::install_iat_seam;

#[cfg(test)]
mod tests {
    use super::{
        D3DX_COMPILE_ARGUMENTS, D3DX_COMPILE_STACK_BYTES, D3DX_EXPORT_RVA, D3DX_IAT_SLOT_RVA,
        D3DX_MODULE_NAME, IatSlotError, PS_COMPILE_SITE_PREFIX, PS_COMPILE_SITE_RVA,
        expected_export_va, verify_iat_slot,
    };

    #[test]
    fn stub_abi_is_ten_arguments_and_the_stdcall_callee_cleanup() {
        assert_eq!(D3DX_COMPILE_ARGUMENTS, 10);
        assert_eq!(D3DX_COMPILE_STACK_BYTES, 0x28);
        assert_eq!(D3DX_COMPILE_STACK_BYTES, D3DX_COMPILE_ARGUMENTS as u32 * 4);
    }

    #[test]
    fn synthetic_slot_accepts_only_the_expected_pointer() {
        let expected = 0x6D4C_5FDBusize;
        assert_eq!(verify_iat_slot(expected, expected), Ok(()));
        assert_eq!(
            verify_iat_slot(expected, 0x1234_5678),
            Err(IatSlotError::Mismatch {
                expected,
                observed: 0x1234_5678,
            })
        );
        assert_eq!(
            verify_iat_slot(expected, 0),
            Err(IatSlotError::Mismatch {
                expected,
                observed: 0,
            })
        );
        assert_eq!(
            verify_iat_slot(0, 0),
            Err(IatSlotError::Mismatch {
                expected: 0,
                observed: 0,
            }),
            "an unresolved export is never accepted"
        );
    }

    #[test]
    fn mismatch_diagnostic_names_both_pointers() {
        let text = IatSlotError::Mismatch {
            expected: 0x6D4C_5FDB,
            observed: 0xDEAD_BEEF,
        }
        .to_string();
        assert!(text.contains("0xDEADBEEF"), "{text}");
        assert!(text.contains("0x6D4C5FDB"), "{text}");
        assert!(
            IatSlotError::ModuleNotLoaded
                .to_string()
                .contains("not loaded")
        );
        assert!(IatSlotError::ExportMissing.to_string().contains("export"));
        assert!(
            IatSlotError::SlotUnreadable
                .to_string()
                .contains("unreadable")
        );
    }

    #[test]
    fn export_identity_is_the_recorded_module_relative_offset() {
        assert_eq!(
            expected_export_va(0x6D3E_0000, D3DX_EXPORT_RVA),
            Some(0x6D4C_5FDB),
            "the recorded image resolves the slot as base + 0xE5FDB"
        );
        assert_eq!(expected_export_va(usize::MAX, 1), None);
        assert_eq!(D3DX_IAT_SLOT_RVA, 0x008E_E88C);
        assert_eq!(PS_COMPILE_SITE_RVA, 0x0002_2E94);
        assert_eq!(PS_COMPILE_SITE_PREFIX, &[0xE8, 0x47, 0x49, 0x67, 0x00]);
        assert!(D3DX_MODULE_NAME.ends_with(&[0]));
    }
}
