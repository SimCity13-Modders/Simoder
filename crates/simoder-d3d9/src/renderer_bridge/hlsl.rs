#![allow(unsafe_code)]
#![allow(clippy::missing_transmute_annotations)]

//! In-process HLSL compilation through the game's loaded `d3dx9_43!D3DXCompileShader`.
//!
//! Compilation is CPU-only and always runs off the D3D9 render thread (bootstrap, UI/tool thread).
//! The real compiler exists only on the 32-bit Windows target; on x64 host tests the default
//! [`UnavailableCompiler`] fails closed and tests inject a deterministic fake compiler.

use super::program::Stage;

/// Abstraction over the real D3DX9 compiler so host tests can exercise the full pack/cache flow
/// without loading the 32-bit `d3dx9_43.dll`.
pub(crate) trait HlslCompiler: Send + Sync {
    /// Stable compiler identity included in the cache fingerprint.
    fn identity(&self) -> &'static str;

    /// Compile `source` at `entry` for `stage` into a D3D9 SM3 token stream.
    fn compile(&self, source: &[u8], entry: &str, stage: Stage) -> Result<Vec<u8>, String>;
}

/// Fail-closed compiler used when D3DX9 is unavailable (x64 host builds and tests).
#[derive(Debug, Clone, Copy, Default)]
#[cfg_attr(all(windows, target_arch = "x86", not(test)), allow(dead_code))]
pub(crate) struct UnavailableCompiler;

impl HlslCompiler for UnavailableCompiler {
    fn identity(&self) -> &'static str {
        "d3dx9-unavailable"
    }

    fn compile(&self, _source: &[u8], _entry: &str, _stage: Stage) -> Result<Vec<u8>, String> {
        Err("d3dx9_43!D3DXCompileShader is unavailable on this host".into())
    }
}

/// Real `d3dx9_43!D3DXCompileShader` compiler (x86 Windows production build).
#[cfg(all(windows, target_arch = "x86", not(test)))]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct D3dx9Compiler;

#[cfg(all(windows, target_arch = "x86", not(test)))]
impl HlslCompiler for D3dx9Compiler {
    fn identity(&self) -> &'static str {
        "d3dx9_43!D3DXCompileShader"
    }

    fn compile(&self, source: &[u8], entry: &str, stage: Stage) -> Result<Vec<u8>, String> {
        compile_with_d3dx9(source, entry, stage)
    }
}

/// Return the compiler used by production builds.
pub(crate) fn default_compiler() -> &'static dyn HlslCompiler {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    {
        static COMPILER: D3dx9Compiler = D3dx9Compiler;
        &COMPILER
    }
    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    {
        static COMPILER: UnavailableCompiler = UnavailableCompiler;
        &COMPILER
    }
}

#[cfg(all(windows, target_arch = "x86", not(test)))]
mod d3dx {
    use std::ffi::CString;
    use std::ptr::copy_nonoverlapping;

    use crate::renderer_bridge::{MAX_PROGRAM_BYTES, program::Stage};

    /// `D3DXCompileShader` as exported by `d3dx9_43.dll` (ten `__stdcall` arguments, `ret 0x28`).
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
    type ReleaseFn = unsafe extern "stdcall" fn(usize) -> u32;
    type GetBufferPointerFn = unsafe extern "stdcall" fn(usize) -> *mut u8;
    type GetBufferSizeFn = unsafe extern "stdcall" fn(usize) -> u32;

    const MAX_ERROR_BYTES: usize = 64 * 1024;
    const MAX_ERROR_CHARS: usize = 1024;
    const D3DX_MODULE: &[u8] = b"d3dx9_43.dll\0";
    const D3DX_EXPORT: &[u8] = b"D3DXCompileShader\0";

    /// Resolve the genuine `d3dx9_43!D3DXCompileShader` export from the already-loaded module.
    fn resolve_compile_shader() -> Result<D3dxCompileShaderFn, String> {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

        // SAFETY: both literals are NUL-terminated and the call only inspects the name.
        let module = unsafe { GetModuleHandleA(D3DX_MODULE.as_ptr()) };
        if module.is_null() {
            return Err("d3dx9_43.dll is not loaded".into());
        }
        // SAFETY: `module` is a live module handle and the export name is NUL-terminated.
        let Some(export) = (unsafe { GetProcAddress(module, D3DX_EXPORT.as_ptr()) }) else {
            return Err("d3dx9_43.dll has no D3DXCompileShader export".into());
        };
        // SAFETY: `D3DXCompileShader` is the documented 10-argument __stdcall export.
        Ok(unsafe { std::mem::transmute::<_, D3dxCompileShaderFn>(export) })
    }

    /// Read one vtable function pointer from a COM object at byte `offset`.
    // SAFETY: `object` is a live COM object whose vtable is valid for the call, `object == 0` is rejected, and `offset` is a verified vtable slot offset.
    unsafe fn vtable_entry<T: Copy>(object: usize, offset: usize) -> Option<T> {
        if object == 0 {
            return None;
        }
        // SAFETY: caller passes a live COM interface pointer.
        let vtable = unsafe { std::ptr::read_unaligned(object as *const usize) };
        if vtable == 0 {
            return None;
        }
        // SAFETY: the vtable slot is readable for the interface's lifetime.
        let raw = unsafe { std::ptr::read_unaligned((vtable + offset) as *const usize) };
        if raw == 0 {
            return None;
        }
        // SAFETY: callers read only SDK-defined ID3DXBuffer slots (Release/GetBufferPointer/GetBufferSize).
        Some(unsafe { std::mem::transmute_copy(&raw) })
    }

    /// Read an `ID3DXBuffer` payload bounded by `max` bytes.
    // SAFETY: `object` is a live `ID3DXBuffer*`; the payload pointer and byte length are read through the verified COM vtable and bounded by `max` before copying.
    unsafe fn read_buffer(object: usize, max: usize) -> Result<Vec<u8>, String> {
        if object == 0 {
            return Err("null ID3DXBuffer".into());
        }
        // SAFETY: `object` is a live ID3DXBuffer from D3DXCompileShader/D3DXCreateBuffer.
        let get_size = unsafe { vtable_entry::<GetBufferSizeFn>(object, 0x10) }
            .ok_or_else(|| "unreadable ID3DXBuffer size slot".to_string())?;
        // SAFETY: same live object.
        let get_pointer = unsafe { vtable_entry::<GetBufferPointerFn>(object, 0x0C) }
            .ok_or_else(|| "unreadable ID3DXBuffer pointer slot".to_string())?;
        // SAFETY: both methods take only the interface pointer.
        let size = unsafe { get_size(object) } as usize;
        // SAFETY: same live object.
        let pointer = unsafe { get_pointer(object) };
        if pointer.is_null() {
            return Err("ID3DXBuffer returned a null payload".into());
        }
        if size > max {
            return Err(format!(
                "ID3DXBuffer payload {size} exceeds the {max} byte limit"
            ));
        }
        let mut bytes = vec![0u8; size];
        if size > 0 {
            // SAFETY: `pointer` addresses `size` readable payload bytes; destination is `size` bytes.
            unsafe { copy_nonoverlapping(pointer, bytes.as_mut_ptr(), size) };
        }
        Ok(bytes)
    }

    /// Release one `ID3DXBuffer` through its COM vtable (best effort).
    fn release_buffer(object: usize) {
        if object == 0 {
            return;
        }
        // SAFETY: `object` is a live ID3DXBuffer owned by this module.
        let release = unsafe { vtable_entry::<ReleaseFn>(object, 0x08) };
        if let Some(release) = release {
            // SAFETY: the Release method takes only the interface pointer.
            let _ = unsafe { release(object) };
        }
    }

    /// Sanitize D3DX compiler diagnostics into one bounded single-line string.
    pub(super) fn sanitize_error(raw: &[u8]) -> String {
        let text = String::from_utf8_lossy(raw);
        let mut out = String::new();
        let mut last_space = false;
        for ch in text.chars() {
            let ch = if ch.is_ascii_graphic() || ch == ' ' {
                ch
            } else {
                ' '
            };
            if ch == ' ' {
                if last_space || out.is_empty() {
                    continue;
                }
                last_space = true;
            } else {
                last_space = false;
            }
            out.push(ch);
            if out.chars().count() >= MAX_ERROR_CHARS {
                out.push('…');
                break;
            }
        }
        out.trim().to_string()
    }

    /// Compile `source` through the loaded `d3dx9_43!D3DXCompileShader`.
    pub(super) fn compile(source: &[u8], entry: &str, stage: Stage) -> Result<Vec<u8>, String> {
        let compile = resolve_compile_shader()?;
        let source_c =
            CString::new(source).map_err(|_| "HLSL source contains a NUL byte".to_string())?;
        let entry_c =
            CString::new(entry).map_err(|_| "HLSL entry contains a NUL byte".to_string())?;
        let profile_c = CString::new(stage.d3dx_profile())
            .map_err(|_| "profile contains a NUL byte".to_string())?;
        let mut shader: usize = 0;
        let mut errors: usize = 0;
        let mut constant_table: usize = 0;
        // SAFETY: all pointers are live NUL-terminated/readable; output slots are valid usizes;
        // the ten-argument __stdcall ABI matches d3dx9shader.h and the verified retail frame.
        let hr = unsafe {
            compile(
                source_c.as_ptr() as usize,
                source.len() as u32,
                0,
                0,
                entry_c.as_ptr() as usize,
                profile_c.as_ptr() as usize,
                0,
                &mut shader as *mut usize as usize,
                &mut errors as *mut usize as usize,
                &mut constant_table as *mut usize as usize,
            )
        };
        let error_text = if errors != 0 {
            // SAFETY: `errors` is the compiler's error ID3DXBuffer on a failed compile.
            let text = unsafe { read_buffer(errors, MAX_ERROR_BYTES) };
            // SAFETY: `errors` is owned by this call.
            release_buffer(errors);
            text.map(|bytes| sanitize_error(&bytes)).unwrap_or_default()
        } else {
            String::new()
        };
        if constant_table != 0 {
            release_buffer(constant_table);
        }
        if hr < 0 {
            release_buffer(shader);
            let detail = if error_text.is_empty() {
                String::new()
            } else {
                format!(": {error_text}")
            };
            return Err(format!(
                "D3DXCompileShader failed hr=0x{:08X}{detail}",
                hr as u32
            ));
        }
        if shader == 0 {
            let detail = if error_text.is_empty() {
                String::new()
            } else {
                format!(": {error_text}")
            };
            return Err(format!(
                "D3DXCompileShader succeeded but returned no shader buffer{detail}"
            ));
        }
        // SAFETY: `shader` is the compiler's output ID3DXBuffer owned by this call.
        let result = unsafe { read_buffer(shader, MAX_PROGRAM_BYTES) };
        release_buffer(shader);
        result
    }
}

#[cfg(all(windows, target_arch = "x86", not(test)))]
fn compile_with_d3dx9(source: &[u8], entry: &str, stage: Stage) -> Result<Vec<u8>, String> {
    d3dx::compile(source, entry, stage)
}

#[cfg(not(all(windows, target_arch = "x86", not(test))))]
#[allow(dead_code)]
fn compile_with_d3dx9(_source: &[u8], _entry: &str, _stage: Stage) -> Result<Vec<u8>, String> {
    Err("d3dx9_43!D3DXCompileShader is unavailable on this host".into())
}
