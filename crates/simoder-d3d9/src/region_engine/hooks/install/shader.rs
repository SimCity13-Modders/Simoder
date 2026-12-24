//! Shader-cache, runtime-compile and terrain-RenderScript hook preparation.
//!
//! Four seams own the shader/render-script graph: the pixel and vertex shader-cache wrappers, the
//! runtime `D3DXCompileShader` call site and the `pathsTopDown` veto. Each prepares its
//! mid-function stub on the shared trampoline page before the W^X seal; the matching `E9` detours
//! are written after the seal.

use std::ptr::copy_nonoverlapping;

use crate::hooks::seams::{RegionSeam, ResolvedRegionSeams};
use crate::region_engine::d3dx_compile_runtime::select_compiled_shader;
use crate::region_engine::region_paths::{
    PATH_NODE_VETO_STOLEN_LEN, PATH_NODE_VETO_STUB_LEN, emit_paths_node_veto_stub, paths_node_veto,
    set_retail_text_layout,
};
use crate::region_engine::stubs::{
    D3DX_COMPILE_WINDOW_LEAD, D3DX_COMPILE_WINDOW_LEN, GateAddresses,
    SHADER_CACHE_LENGTH_WINDOW_LEN, SHADER_CACHE_WINDOW_LEAD, VERTEX_CREATE_WRAPPER_RVA,
    d3dx_compile_window, emit_create_pixel_shader_stub, emit_create_vertex_shader_stub,
    emit_d3dx_compile_stub, shader_cache_length_window,
};
use crate::win32_hook_util::{OwnedModuleSnapshot, read_bytes_exact};
use crate::win32_trampoline::TrampolinePage;

use super::super::{
    prepare_mid_stub, prepare_trampoline, select_pixel_shader_bytecode,
    select_vertex_shader_bytecode,
};
use super::{PreparedBootstrap, call_rel32_target};

/// Prepare the four shader/RenderScript mid-function stubs and their targets.
pub(super) fn prepare_shader_stubs(
    page: &mut TrampolinePage,
    snapshot: &OwnedModuleSnapshot,
    seams: &ResolvedRegionSeams,
    gate: GateAddresses,
    prepared: &mut PreparedBootstrap,
) -> Result<(), String> {
    let va = |s: RegionSeam| seams.va(s).ok_or_else(|| format!("missing {s} seam"));

    // Pixel-shader cache: `E8 rel32` call to `CreatePixelShader` at the verified entry site.
    let ps_cache_va = va(RegionSeam::CreatePixelShaderCache)?;
    // SAFETY: The seam catalogue verified `0x00548EBB` is a 5-byte `E8 rel32` call instruction.
    let orig_create_ps_va = unsafe { call_rel32_target(ps_cache_va) };
    let ps_stub_va = page.cursor_va();
    let ps_stub = prepare_mid_stub(page, ps_cache_va, 5, |code| {
        emit_create_pixel_shader_stub(
            code,
            ps_stub_va as u32,
            orig_create_ps_va,
            select_pixel_shader_bytecode as *const () as usize as u32,
            gate,
        );
    })?;
    prepared.push_stub(ps_cache_va, 5, ps_stub);

    // Vertex twin of the pixel-cache seam (`CreateVertexShaderCache` → `CreateVertexShader`). The
    // parsed loader window is the ABI proof: the declared program length is at `[esp+0x30]` from
    // the seam entry (`mov ecx,[esp+1Ch]` plus the five read/device argument pushes) and the two
    // stack arguments are `(bytecode, out_shader)`. The emitted stub forwards
    // `(bytecode, declared_len)` to the bytecode-identified selector, whose anchored retarget
    // completes the world-position control-map UV scale for every terrain revision without a legal
    // in-register spare. This is the only seam that can give those revisions the extra constant (and
    // the `0.5` partner in the same register) that the length-preserving in-memory surface lane
    // cannot add.
    let vs_cache_va = va(RegionSeam::CreateVertexShaderCache)?;
    // SAFETY: The seam catalogue verified the wrapper site is a 5-byte `E8 rel32` call.
    let orig_create_vs_va = unsafe { call_rel32_target(vs_cache_va) };
    let mut cache_window = [0u8; SHADER_CACHE_LENGTH_WINDOW_LEN];
    if !read_bytes_exact(
        (vs_cache_va as usize).wrapping_sub(SHADER_CACHE_WINDOW_LEAD as usize),
        &mut cache_window,
    ) {
        return Err(format!(
            "CreateVertexShaderCache read window at RVA 0x{vs_cache_va:08X} is unreadable"
        ));
    }
    let verified_create_vs_va = shader_cache_length_window(
        vs_cache_va,
        snapshot.image_base,
        &cache_window,
        VERTEX_CREATE_WRAPPER_RVA,
    )?;
    if verified_create_vs_va != orig_create_vs_va {
        return Err(format!(
            "CreateVertexShaderCache read window resolves 0x{verified_create_vs_va:08X}, the \
             seam calls 0x{orig_create_vs_va:08X}"
        ));
    }
    let vs_stub_va = page.cursor_va();
    let vs_stub = prepare_mid_stub(page, vs_cache_va, 5, |code| {
        emit_create_vertex_shader_stub(
            code,
            vs_stub_va as u32,
            orig_create_vs_va,
            select_vertex_shader_bytecode as *const () as usize as u32,
            gate,
        );
    })?;
    prepared.push_stub(vs_cache_va, 5, vs_stub);

    // Runtime HLSL compile seam (`D3DXCompileShader`, RVA `0x0002_2DD4`). The grass billboard is
    // authored and compiled at runtime from source group `0x40212002` by the wrapper
    // `0x0042_2D60`, which calls `d3dx9_43!D3DXCompileShader` and then performs the device
    // `CreateVertexShader` inline, so no compiled-shader-cache seam ever sees its buffer. The
    // verified read window proves the ten-argument `__stdcall` frame (and therefore the compiler's
    // `ppShader` slot at argument index 7) before the stub replaces the callee; the stub replays the
    // frame, then publishes the retargeted buffer into the slot the wrapper reads next. This is
    // release-safe: it needs no automation capture adapter, and a program the rewrite cannot express
    // is forwarded byte-identically.
    let d3dx_site_va = va(RegionSeam::D3dxCompileShader)?;
    let mut compile_window = [0u8; D3DX_COMPILE_WINDOW_LEN];
    if !read_bytes_exact(
        (d3dx_site_va as usize).wrapping_sub(D3DX_COMPILE_WINDOW_LEAD as usize),
        &mut compile_window,
    ) {
        return Err(format!(
            "D3DXCompileShader read window at RVA 0x{d3dx_site_va:08X} is unreadable"
        ));
    }
    let orig_compile_va = d3dx_compile_window(d3dx_site_va, snapshot.image_base, &compile_window)?;
    let d3dx_stub_va = page.cursor_va();
    let d3dx_stub = prepare_mid_stub(page, d3dx_site_va, 5, |code| {
        emit_d3dx_compile_stub(
            code,
            d3dx_stub_va as u32,
            orig_compile_va,
            select_compiled_shader as *const () as usize as u32,
        );
    })?;
    prepared.push_stub(d3dx_site_va, 5, d3dx_stub);

    // Terrain RenderScript graph `pathsTopDown` veto (seam 30).
    //
    // The initializer `0x0080_27C0` is `__thiscall` with one stack argument and `ret 4`, so its
    // post-original action cannot be a stub that calls the original (the extra return address
    // would break the retail epilogue's stack cleanup). The reviewed ten-byte prologue is
    // therefore relocated through a trampoline, and the entry stub replays the exact
    // `[return][argument]` frame for it, calls the retail body, then calls the Rust gate. The
    // gate disables only the `pathsTopDown` program node, only while a custom city scope is
    // active, and validates every pointer of the retail graph-runtime pattern before use
    // (`region_paths::paths_node_veto`).
    let paths_init_va = va(RegionSeam::TerrainRenderScriptInit)?;
    set_retail_text_layout(
        snapshot.image_base,
        snapshot.text_rva,
        u32::try_from(snapshot.text.len())
            .map_err(|_| "retail .text snapshot exceeds u32".to_string())?,
    );
    // SAFETY: `paths_init_va` is the verified `TerrainRenderScriptInit` entry and its reviewed
    // stolen prologue is `PATH_NODE_VETO_STOLEN_LEN` position-independent bytes in `.text`.
    let paths_init_tramp =
        unsafe { prepare_trampoline(page, paths_init_va, PATH_NODE_VETO_STOLEN_LEN)? };
    let paths_stub_slice = page.alloc_slice(PATH_NODE_VETO_STUB_LEN)?;
    let paths_stub_va = paths_stub_slice as usize as u32;
    let mut paths_stub_code = Vec::with_capacity(PATH_NODE_VETO_STUB_LEN);
    emit_paths_node_veto_stub(
        &mut paths_stub_code,
        paths_stub_va,
        paths_init_tramp as u32,
        paths_node_veto as *const () as usize as u32,
    )
    .map_err(|error| format!("pathsTopDown veto stub: {error}"))?;
    if paths_stub_code.len() != PATH_NODE_VETO_STUB_LEN {
        return Err(format!(
            "pathsTopDown veto stub is {} bytes, expected {PATH_NODE_VETO_STUB_LEN}",
            paths_stub_code.len()
        ));
    }
    // SAFETY: `paths_stub_slice` has PATH_NODE_VETO_STUB_LEN committed RW bytes in
    // TrampolinePage and `paths_stub_code` has exactly that length.
    unsafe {
        copy_nonoverlapping(
            paths_stub_code.as_ptr(),
            paths_stub_slice,
            paths_stub_code.len(),
        );
    }
    prepared.push_stub(
        paths_init_va,
        PATH_NODE_VETO_STOLEN_LEN,
        paths_stub_va as usize,
    );
    Ok(())
}
