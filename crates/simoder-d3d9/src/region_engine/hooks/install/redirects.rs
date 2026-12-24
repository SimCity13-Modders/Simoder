//! `imm32` operand redirects and the `D3DXCompileShader` IAT pointer slot.
//!
//! Both kinds redirect a verified 4-byte operand to a process-owned scalar so the retail data
//! cells stay untouched. The IAT slot is exchanged through the shared pointer-slot writer after
//! the trampoline page is sealed, like every other fixed-base patch.

use crate::hooks::seams::{RegionSeam, ResolvedRegionSeams};
use crate::region_engine::profile::{ActiveRegionScalars, region_decal_redirect_targets};
use crate::region_engine::terrain_page::terrain_height_cell_extent_va;
use crate::win32_hook_util::OwnedModuleSnapshot;

use super::{PreparedBootstrap, PreparedIatSeam, PreparedImm32};

/// Record one verified `imm32` redirect at `seam + offset`.
fn push_imm32(
    prepared: &mut PreparedBootstrap,
    seams: &ResolvedRegionSeams,
    seam: RegionSeam,
    offset: u32,
    value: u32,
) -> Result<(), String> {
    let site_va = seams
        .va(seam)
        .ok_or_else(|| format!("missing {seam} seam"))?;
    prepared.imm32.push(PreparedImm32 {
        site_va: site_va.wrapping_add(offset),
        value,
    });
    Ok(())
}

/// Prepare the eleven `imm32` redirects and the one IAT pointer-slot exchange.
pub(super) fn prepare_redirects(
    snapshot: &OwnedModuleSnapshot,
    seams: &ResolvedRegionSeams,
    scalars: &ActiveRegionScalars,
    prepared: &mut PreparedBootstrap,
) -> Result<(), String> {
    push_imm32(
        prepared,
        seams,
        RegionSeam::FlatteningSlot730,
        1,
        scalars.flattening_slot_730_bits.as_ptr() as u32,
    )?;
    push_imm32(
        prepared,
        seams,
        RegionSeam::CameraConstrainTarget,
        4,
        (&raw const scalars.camera_constrain_scale_bits) as u32,
    )?;
    // `cTerrainGfx` height-cell unit. The sampler (`0x007E_F410`) indexes a fixed `256 × 256`
    // L16 F0 tile with the hard-coded `1 / 2048` lattice of its lookup (`0x007F_2220`), so the
    // cell extent it multiplies by is the retail `2048.0f`, never the city's `side_meters`,
    // which would push the word index out of the tile (the `0x00BE_F48C` city-open access
    // violation). The operand is redirected to the process-owned retail word.
    push_imm32(
        prepared,
        seams,
        RegionSeam::TerrainHeightCellUnit,
        4,
        terrain_height_cell_extent_va(),
    )?;
    // The only city-width readers of the retail `[0x00D23738]` cell outside the stamp stubs:
    // the two `SetupOrthoViewForControlMap` extent arguments. Each is a six-byte
    // `fld dword ptr [disp32]`; redirect the `disp32` (instruction offset 2) to the
    // process-owned `side_meters` word the active profile publishes. The retail cell keeps its
    // `2048.0f` page-lattice value, so the terrain-page AABB/quad path is untouched.
    let side_meters_ptr = (&raw const scalars.side_meters_f32_bits) as u32;
    push_imm32(
        prepared,
        seams,
        RegionSeam::ControlExtentX,
        2,
        side_meters_ptr,
    )?;
    push_imm32(
        prepared,
        seams,
        RegionSeam::ControlExtentY,
        2,
        side_meters_ptr,
    )?;
    // `cRegionDecals` region-decal extent/transform family: `BuildVertexBuffer` builds each decal
    // box from `-half` / `+half` / `z = 0..2*half`; `SetTransform` shifts the translation z and
    // matrix column 2 by `-half` and normalises the projection by `1/half`. The retail `disp32`s
    // read the shared `-1024` (`0x00D229EC`) and `+1024` (`0x00D037FC`) half cells, a separate
    // `.rdata` `2048.0f` (`0x00D2B5BC`, not the `0x00D23738` control extent) and the shared
    // `1/1024` (`0x00D2A4B0`, also read at `0x003E_EDF3`). Redirecting the six operands to the
    // profile-published words keeps every retail data cell untouched; Vanilla, the menu and the
    // region view read the retail values (`-1024`, `+1024`, `2048`, `1/1024`).
    for (seam, target) in region_decal_redirect_targets(scalars) {
        let offset = seam
            .imm32_offset()
            .ok_or_else(|| format!("{seam} has no redirectable imm32 operand"))?;
        push_imm32(prepared, seams, seam, offset, target)?;
    }
    // IAT-slot compile seam (seam 29). Both compile wrappers call the single
    // `d3dx9_43!D3DXCompileShader` import slot; the vertex call site is redirected by the
    // `D3dxCompileShader` stub, so this exchange covers the pixel wrapper (the far-LOD sun-shadow
    // program). It resolves the loaded exporter, verifies the live slot equals its
    // `GetProcAddress` result, and only then exchanges the pointer through the shared pointer-slot
    // writer; any mismatch fails the batch closed with the slot untouched.
    let slot_va = seams
        .va(RegionSeam::D3dxCompileShaderIat)
        .ok_or_else(|| format!("missing {} seam", RegionSeam::D3dxCompileShaderIat))?;
    prepared.iat = Some(PreparedIatSeam {
        slot_va,
        image_base: snapshot.image_base,
    });
    Ok(())
}
