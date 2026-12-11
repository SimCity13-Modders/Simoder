#![forbid(unsafe_code)]

//! Region-domain seam catalogue: fail-closed `SimCity.exe 10.3.6.0` native seams.
//!
//! Every seam listed here is verified against the retail `10.3.6.0` build. Unknown builds or
//! mismatched instruction prefixes fail closed without guessing addresses. Resolution is delegated
//! to the shared build-policy layer in [`crate::hooks::spec`] (via [`RegionSeam::target_spec`]).
//!
//! # Verification provenance
//!
//! The on-disk retail executable is packed (its `.text` has an entropy of `8.0`), so the code
//! bytes only exist in a loaded process image. The prefixes below were verified against the
//! exported live `.text` of `SimCity.exe` 10.3.6.0 (`simoder_export_game_code` artifact
//! `dc6b7f2ff7325ad131f8206cc235024ad88351a899c0913cc2fe16654c6493a1`, `.text` at RVA `0x1000`,
//! size `0x8EC200`). `ZoningGridPolyQuery` and `ZoningGridAddOrUpdateParcel` were corrected in
//! that pass: both open with the `push ebp; mov ebp, esp; and esp, -16` frame the retail build
//! uses for SEH/`alloca`-shaped bodies, not with `sub esp, imm8`.

use std::collections::BTreeMap;

use simoder_core::LoadedModuleView;
use simoder_scripting::RETAIL_SIMCITY_EXE_SHA256;
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::hooks::handlers::SeamAbi;
use crate::hooks::spec::{InstallKind, TargetProfile, TargetSpec, resolve_target};

/// Qualified native seams in `SimCity.exe 10.3.6.0` for region expansion.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Display, EnumString, IntoStaticStr,
    VariantArray,
)]
#[strum(serialize_all = "camelCase")]
pub enum RegionSeam {
    /// `cEcoGame` grid dimension write (`eco_size_x/y`).
    EcoGameGrid,
    /// `cEcoGame` `PlayArea` mirror write feeding the derived play-cell fields (`PlayCell`).
    EcoGameBounds,
    /// `cTerrainGfx` `physicsFace` push (`[edi+0x44]` in `10.3.6.0`).
    TerrainPhysicsFace,
    /// `UpdatePhysicsMap` (`idiv` on `physicsFace / ecoSide` and `controlMap / physicsFace`).
    UpdatePhysicsMap,
    /// `SC::cTerrainGfx::FillFromProps` (`terrainScale` / `flatScale` PROP `0xB8F6B4CF` at `+0x61`).
    TerrainGfxFillFromProps,
    /// `cTerrainGfx` `flatScale` / `1/flatScale` setter (`0x00BF2BE0`).
    TerrainScaleSetter,
    /// `cTerrainGfx` `maxScale` setter (`0x00BF2C00`).
    TerrainMaxScaleSetter,
    /// `cTerrainGfx` shader slot `658` (`0x292`) push.
    TerrainSlot658,
    /// `SC::cGraphicsGame` Bullet `AddTerrain` collision-bounds call site (`0x0028_ABF1`,
    /// `add esp, 18h; lea eax, [esp+28h]`).
    ///
    /// The containing start path reads the terrain-config extents/centre `vec3` properties
    /// (`0x094C1884` / `0x094C1885`; retail `(1024, 1024, 2048)` and `(0, 0, -1024)`) and passes
    /// them to `cPhysicsWorld::AddTerrain`, which builds the Bullet height field the cursor, road
    /// and RCI placement raycasts hit. The field samples the extents box at
    /// `2 * half_extent / face_size` (retail `8 m`), so the retail `±1024 m` extents limit the
    /// blocking/physics map to the centre of a widened city. Gated mid-function stub: while the
    /// two-level city gate holds it stores `side_meters / 2`
    /// ([`crate::region_engine::ActiveRegionScalars::half_extent_bits`]) into the horizontal
    /// extents and executes the stolen stack cleanup plus `lea`; every other context replays the
    /// retail window byte-for-byte. The `z` extent and the centre stay retail because the vertical
    /// play area is the fixed `±1024 m` box.
    CollisionAddTerrain,
    /// `cTerrainPage::StampTheMaps` `stampHalf` (`1024.0f` load).
    ///
    /// Reworked into a city-gated mid-function stub: a custom city loads the profile's
    /// `side_meters / 2` from the active scalars, every other context replays the retail
    /// `movss xmm7, ds:[00D037FCh]` byte-for-byte. This is the `mPosInRegion - half` lower-left
    /// corner of the terrain/control-map write-back.
    StampHalf,
    /// `cTerrainPage::StampTheMaps` `stampWidth` (`divss xmm0, [esp+50h]` at `0x0080_A6D9`).
    ///
    /// The retail instruction normalises the `1.0f` loaded at `0x0080_A6C3` by the page scale
    /// (`1 << mip`) to form the source-map width bound of the write-back. Gated mid-function stub:
    /// a custom city loads the profile's `side_meters / 2048`
    /// ([`crate::region_engine::ActiveRegionScalars::stamp_cull_width_bits`]) and then executes the
    /// retail divide, so the bound becomes `side_meters / (2048 << mip)` — the city width divided by
    /// the actual page size — and every page overlapping the city is stamped. Every other context
    /// replays the retail divide on the entry `1.0f` byte-for-byte. The `1.0f` load at
    /// `0x0080_A6C3` is deliberately left retail: its other use is the width-independent
    /// `U < 1.0` right-edge rejection, so it is not a substitutable width constant.
    StampWidth,
    /// `cZoningGame::Init` call to `cZoningGrid::Init`.
    ZoningGameInitCall,
    /// `cZoningGrid::RemoveParcel` (`mChunkId`/`mSlot` 32-bit `int32_t`).
    ZoningGridRemoveParcel,
    /// `cZoningGrid::PointQuery`.
    ZoningGridPointQuery,
    /// `cZoningGrid::Init`.
    ZoningGridInit,
    /// `cZoningGrid::Shutdown`.
    ZoningGridShutdown,
    /// `cZoningGrid::PolyQuery`.
    ZoningGridPolyQuery,
    /// `cZoningGrid::AddOrUpdateParcel`.
    ZoningGridAddOrUpdateParcel,
    /// `cZoningGrid::ParcelQuery`.
    ZoningGridParcelQuery,
    /// Original-height (`0x03E421F0`) F0 row stride of the `PointSampleOriginalHeight` sampler
    /// (seam RVA `0x007E_FECA`: `shl ecx, 8`).
    ///
    /// The containing function is the F0 original-height sampler
    /// (`0x007E_FDD0`..`0x007E_FF53`), which obtains its map from the receiver's map table. It
    /// flattens the coordinate converter's `(row, column)` pair to `row << 8 | column`, the
    /// `256`-column row stride of the retail `0x03E421F0` field. Gated mid-function stub: a
    /// custom city shifts by [`crate::region_engine::ActiveRegionScalars::f0_shift`]
    /// (`log2(f0_side)`, `8..12`) so the authored `f0_side`-column field is addressed correctly;
    /// every other context replays the retail `shl ecx, 8; add ecx, [esp+18h]` byte-for-byte, so
    /// the vanilla and region-map sampler stays on the retail `256 × 256` field. The variant name
    /// records the earlier `BuildMapBlockingGeometry` attribution; the disassembly above is the
    /// verified identity.
    BuildMapBlockingF0Reader,
    /// `PointSampleOriginalHeight` call to the retail coordinate converter (seam RVA `0x007E_FEB9`,
    /// a `call` to VA `0x00BF2D60`).
    ///
    /// The retail converter normalises the world point by the active map half extent
    /// (`[0x0103E87C]`) and scales it by the shared `255.0f` maximum (`[0x00D02BA4]`); combined
    /// with the [`Self::BuildMapBlockingF0Reader`] stride that is the retail `256 × 256`
    /// `0x03E421F0` contract. A custom city authors
    /// [`crate::region_engine::CityDimensionProfile::f0_side`]² samples across
    /// `±side_meters / 2`, so a gated mid-function stub calls
    /// [`crate::region_engine::original_height_sample_index`] while every other context calls the
    /// retail converter (`0x00BF2D60` has exactly one direct caller, this site, so every other
    /// terrain coordinate converter keeps the retail maximum). The F0 original-height sampler is
    /// the ground-height service the RCI/zone placement validation consumes: its direct callers
    /// are the five in-loop samples of the validator at `0x006F1710` and the `0x00BF0490` thunk
    /// that samples the tool's current point.
    OriginalHeightSamplerCall,
    /// Terrain bounds-stage `MapBounds` reader (`0x001F_AFC7`, inside `0x001F_AD20`).
    ///
    /// The seam RVA is the `push 0D4AE7FEh` property id; the mid-function stub replaces the
    /// `[128,128]` property pair copy 28 bytes further on with the profile's
    /// `(eco_side, eco_side)`.
    MapBoundsTerrainBoundsStage,
    /// Terrain mip-size stage `MapBounds` reader (`0x002F_179D`).
    ///
    /// The seam RVA is the `push 0D4AE7FEh` property id; the mid-function stub replaces the
    /// `[128,128]` property pair copy 30 bytes further on with the profile's
    /// `(eco_side, eco_side)`, which the stage passes to the terrain map builder as `width` /
    /// `height`.
    MapBoundsTerrainMipStage,
    /// `controlExtentX` (`fld dword ptr [0x00D23738]` at `0x0028_24E3`).
    ///
    /// The X orthographic extent argument of `SetupOrthoViewForControlMap`. The retail
    /// instruction loads the shared `2048.0f` control extent; the loader redirects its `disp32`
    /// (at `0x0028_24E5`) to the process-owned `side_meters` word
    /// ([`crate::region_engine::ActiveRegionScalars::side_meters_f32_bits`]), which the active
    /// profile publishes (`2048.0f` for vanilla). This is the only confirmed city-width reader of
    /// the cell outside the `StampTheMaps` stubs; the shared cell itself stays retail so the
    /// `2048 m` page lattice keeps its retail page AABBs.
    ControlExtentX,
    /// `controlExtentY` (`fld dword ptr [0x00D23738]` at `0x0028_2501`).
    ///
    /// The Y-axis twin of [`Self::ControlExtentX`]: same retail instruction, `disp32` at
    /// `0x0028_2503`, redirected to the same process-owned `side_meters` word.
    ControlExtentY,
    /// `cTerrainPage::StampTheMaps` page unit (`mulss xmm2, ds:[00D23738h]` at `0x0080_A64E`).
    ///
    /// Verified but deliberately **not patched**: the instruction multiplies the `1 << mip` page
    /// scale by the retail `2048.0f` page unit to form the destination SVT page rect
    /// (`idx * pageSize - H`, with `H = [esi+0x252E8]`). The page lattice is the fixed `2048 m`
    /// layout, so this is layout arithmetic, not a city dimension: substituting `side_meters` here
    /// drew a `side_meters`-wide quad onto a `2048` page and squeezed the city surface (including
    /// the control-map roadbed) into the page texture — the "double road" ghost. The source-side
    /// extents are the sites that scale ([`Self::StampHalf`], [`Self::StampAlignX`],
    /// [`Self::StampAlignY`], [`Self::StampWidth`]); this site must always execute the retail
    /// multiply.
    StampPageUnit,
    /// `cTerrainPage::StampTheMaps` ortho-align X (`fld ds:[00D23738h]` at `0x0080_A7DF`).
    ///
    /// One of the two `GetOrthoOffset` width arguments of the write-back. Gated stub: a custom city
    /// pushes the profile's `side_meters`, every other context replays the retail cell read.
    StampAlignX,
    /// `cTerrainPage::StampTheMaps` ortho-align Y (`fld ds:[00D23738h]` at `0x0080_A814`).
    ///
    /// The Y-axis twin of [`Self::StampAlignX`].
    StampAlignY,
    /// `cTerrainGfx` terrain height-cell unit (`mulss xmm3, ds:[00D23738h]` at `0x007E_F41C`).
    ///
    /// The height-cell sampler (`0x007E_F410`) computes a word index into a `256 × 256` L16 F0
    /// tile with a hard-coded `8 m` sample spacing and the hard-coded `1 / 2048` cell lattice of its
    /// lookup at `0x007F_2220`; every authored `0x03E421F0` tile is `131,092` bytes in both the
    /// retail region packages and the authored custom-city packages. The cell extent is therefore
    /// the fixed retail `2048.0f`, never the city's `side_meters`:
    /// letting `side_meters` reach this multiply makes the cell origin `side_meters` wide against a
    /// `2048`-unit lattice, and the sampled word index leaves the tile (the `0x00BE_F48C` city-open
    /// access violation). The loader redirects the absolute operand to
    /// [`crate::region_engine::TERRAIN_HEIGHT_CELL_EXTENT`], which is exactly the retail cell value
    /// in every vanilla and region-map context.
    TerrainHeightCellUnit,
    /// Shader slot `730` (`flatteningExpansion`).
    FlatteningSlot730,
    /// `CreatePixelShader` cache call (`0x004224E0`).
    CreatePixelShaderCache,
    /// `SC::cGraphicsDataView::CombineEcomapsForActiveLayer` (`slot 663` / textures `0..4`).
    CombineEcomapsForActiveLayer,
    /// `SC::cCameraControllerGlide` target constraint (`0.996f` scale at `+0x89`).
    CameraConstrainTarget,
}

impl RegionSeam {
    /// Whether this seam is a procedure entry, the only shape a `Pre`/`Post` hook can wrap.
    ///
    /// A detour needs a call boundary to return to. Call-site and immediate-operand seams
    /// (`CreatePixelShaderCache`, `ZoningGameInitCall`, the operand redirects) are patched
    /// internally because they carry dimension scalars; a mod changes those through a region
    /// profile instead of a hook, so they are deliberately not hookable.
    pub const fn is_procedure_entry(self) -> bool {
        matches!(
            self,
            Self::UpdatePhysicsMap
                | Self::TerrainScaleSetter
                | Self::TerrainMaxScaleSetter
                | Self::ZoningGridRemoveParcel
                | Self::ZoningGridPointQuery
                | Self::ZoningGridInit
                | Self::ZoningGridShutdown
                | Self::ZoningGridPolyQuery
                | Self::ZoningGridAddOrUpdateParcel
                | Self::ZoningGridParcelQuery
        )
    }

    /// Expected `SimCity.exe 10.3.6.0` `(rva, expected_bytes)` pair.
    ///
    /// `expected_bytes` is the verified instruction prefix at `image_base + rva`. Every seam is a
    /// `.text` window now: the engine no longer owns or writes any retail data cell.
    pub const fn retail_spec(self) -> (u32, &'static [u8]) {
        match self {
            Self::EcoGameGrid => (0x001E_8F57, &[0xF3, 0x0F, 0x7E, 0x00, 0x66, 0x0F, 0xD6, 0x86, 0x4C, 0x04, 0x00, 0x00]),
            Self::EcoGameBounds => (0x001E_90C4, &[0xD9, 0x07, 0xD9, 0x9E, 0x34, 0x04, 0x00, 0x00, 0x83, 0xC4, 0x0C]),
            Self::TerrainPhysicsFace => (0x007F_7BC9, &[0x6A, 0x00, 0x68, 0x00, 0x01, 0x00, 0x00, 0xE8, 0x9B, 0x4D, 0xFF, 0xFF]),
            Self::UpdatePhysicsMap => (0x007E_C1B0, &[0x83, 0xEC, 0x30, 0x53, 0x55, 0x56, 0x57, 0xE8, 0xF4, 0xC0, 0xA4, 0xFF]),
            Self::TerrainGfxFillFromProps => (0x007E_EFD1, &[0x68, 0xCF, 0xB4, 0xF6, 0xB8]),
            Self::TerrainScaleSetter => (0x007F_2BE0, &[0xF3, 0x0F, 0x10, 0x44, 0x24, 0x04]),
            Self::TerrainMaxScaleSetter => (0x007F_2C00, &[0xF3, 0x0F, 0x10, 0x44, 0x24, 0x04]),
            Self::TerrainSlot658 => (0x007F_728A, &[0x68, 0x92, 0x02, 0x00, 0x00]),
            Self::CollisionAddTerrain => (0x0028_ABF1, &[0x83, 0xC4, 0x18, 0x8D, 0x44, 0x24, 0x28]),
            Self::StampHalf => (0x0080_A68A, &[0xF3, 0x0F, 0x10, 0x3D, 0xFC, 0x37, 0xD0, 0x00]),
            Self::StampWidth => (0x0080_A6D9, &[0xF3, 0x0F, 0x5E, 0x44, 0x24, 0x50]),
            Self::ZoningGameInitCall => (0x002F_2B4D, &[0xE8, 0xEE, 0xDC, 0x16, 0x00]),
            Self::ZoningGridRemoveParcel => (0x0046_0530, &[0x56, 0x8B, 0x74, 0x24, 0x08, 0x8B, 0x46, 0x44, 0x57, 0x85, 0xC0, 0x7C]),
            Self::ZoningGridPointQuery => (0x0046_05A0, &[0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x83, 0xEC, 0x34]),
            Self::ZoningGridInit => (0x0046_0840, &[0xF3, 0x0F, 0x10, 0x44, 0x24, 0x04, 0x53, 0x56, 0x57, 0x8B, 0xF9]),
            Self::ZoningGridShutdown => (0x0046_08C0, &[0x53, 0x56, 0x8B, 0xD9, 0x57, 0x8D, 0x73, 0x14, 0xBF, 0x31, 0x00, 0x00, 0x00]),
            Self::ZoningGridPolyQuery => (
                0x0046_0C10,
                &[0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x6A, 0xFF, 0x68, 0x38, 0x09, 0xC5],
            ),
            Self::ZoningGridAddOrUpdateParcel => (
                0x0046_1650,
                &[0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x81, 0xEC, 0xB4, 0x00, 0x00, 0x00],
            ),
            Self::ZoningGridParcelQuery => (0x0046_20F0, &[0x83, 0xEC, 0x70, 0x53, 0x55, 0x8B, 0x6C, 0x24, 0x7C, 0x56, 0x83, 0xCE]),
            Self::BuildMapBlockingF0Reader => (0x007E_FECA, &[0xC1, 0xE1, 0x08, 0x03, 0x4C, 0x24, 0x18]),
            Self::OriginalHeightSamplerCall => (
                0x007E_FEB9,
                &[0xE8, 0xA2, 0x2E, 0x00, 0x00, 0x8B, 0x4C, 0x24, 0x48, 0xF3, 0x0F, 0x10, 0x0D],
            ),
            Self::MapBoundsTerrainBoundsStage => (0x001F_AFC7, &[0xFE, 0xE7, 0x4A, 0x0D, 0x50, 0xE8]),
            Self::MapBoundsTerrainMipStage => (0x002F_179D, &[0xFE, 0xE7, 0x4A, 0x0D, 0xFF, 0xD0]),
            Self::ControlExtentX => (0x0028_24E3, &[0xD9, 0x05, 0x38, 0x37, 0xD2, 0x00]),
            Self::ControlExtentY => (0x0028_2501, &[0xD9, 0x05, 0x38, 0x37, 0xD2, 0x00]),
            Self::StampPageUnit => (0x0080_A64E, &[0xF3, 0x0F, 0x59, 0x15, 0x38, 0x37, 0xD2, 0x00]),
            Self::StampAlignX => (0x0080_A7DF, &[0xD9, 0x05, 0x38, 0x37, 0xD2, 0x00]),
            Self::StampAlignY => (0x0080_A814, &[0xD9, 0x05, 0x38, 0x37, 0xD2, 0x00]),
            Self::TerrainHeightCellUnit => (
                0x007E_F41C,
                &[0xF3, 0x0F, 0x10, 0x1D, 0x38, 0x37, 0xD2, 0x00],
            ),
            Self::FlatteningSlot730 => (0x0026_2A01, &[0xB8, 0x4C, 0xCB, 0xDF, 0x00]),
            Self::CreatePixelShaderCache => (0x0014_8EBB, &[0xE8, 0x20, 0x96, 0xED, 0xFF]),
            Self::CombineEcomapsForActiveLayer => (0x007F_441B, &[0x68, 0x97, 0x02, 0x00, 0x00]),
            Self::CameraConstrainTarget => (0x0025_B019, &[0xF3, 0x0F, 0x10, 0x1D, 0x28, 0x33, 0xD2, 0x00]),
        }
    }

    /// Installation shape of this seam: procedure entries can be detoured, every other seam is a
    /// loader `.text` patch (mid-function stub or operand redirect).
    pub const fn install_kind(self) -> InstallKind {
        if self.is_procedure_entry() {
            InstallKind::EntryDetour
        } else {
            InstallKind::OperandPatch
        }
    }

    /// This seam as a [`TargetSpec`]: a single `pinned` profile resolving by verified RVA hint.
    pub fn target_spec(self) -> TargetSpec {
        let (rva, prefix) = self.retail_spec();
        TargetSpec::new(
            self.install_kind(),
            vec![TargetProfile::pinned_hint(rva, prefix)],
        )
    }

    /// The verified entry calling convention, or [`SeamAbi::Unknown`] when it is not yet verified.
    ///
    /// The four `region_engine` conventions come from its `thiscall` hook signatures
    /// (`ZoningGridInitFn`, `ZoningGridShutdownFn`, `TerrainScaleSetterFn`), which already detour
    /// the retail build. The other six were verified from the live `SimCity.exe 10.3.6.0` image:
    /// the `ret imm16` fixes the stack arguments, and each epilogue either sets `EAX` with a value
    /// (`ZoningGridPointQuery`, `ZoningGridPolyQuery`, `ZoningGridParcelQuery`) or is pure stack
    /// teardown with no value materialised (`UpdatePhysicsMap`, `ZoningGridRemoveParcel`,
    /// `ZoningGridAddOrUpdateParcel`), so those return void. Every non-entry seam stays
    /// [`SeamAbi::Unknown`] and a `Pre`/`Post` hook fails closed on it (`MiamiCenter/Simoder#48`).
    pub const fn abi(self) -> SeamAbi {
        match self {
            Self::ZoningGridInit => SeamAbi::ThiscallEax { stack_args: 20 },
            Self::ZoningGridShutdown => SeamAbi::ThiscallVoid { stack_args: 0 },
            Self::TerrainScaleSetter => SeamAbi::ThiscallVoid { stack_args: 4 },
            Self::TerrainMaxScaleSetter => SeamAbi::ThiscallVoid { stack_args: 4 },
            Self::ZoningGridPointQuery => SeamAbi::ThiscallEax { stack_args: 12 },
            Self::ZoningGridPolyQuery => SeamAbi::ThiscallEax { stack_args: 16 },
            Self::ZoningGridParcelQuery => SeamAbi::ThiscallEax { stack_args: 12 },
            Self::ZoningGridRemoveParcel => SeamAbi::ThiscallVoid { stack_args: 4 },
            Self::ZoningGridAddOrUpdateParcel => SeamAbi::ThiscallVoid { stack_args: 4 },
            Self::UpdatePhysicsMap => SeamAbi::ThiscallVoid { stack_args: 0 },
            _ => SeamAbi::Unknown,
        }
    }
}

/// Seams the loader installs as one build-qualified bootstrap batch.
///
/// This is the single list both sides read: `region_engine::hooks` asserts that the number of
/// patches it installed matches this length (fail-closed on drift) and records the batch in the
/// hook registry, so `api.hooks.list()` reports the loader's own patches instead of hiding them.
/// A listed seam may be an operand or call-site patch, which is why it is not necessarily
/// [`RegionSeam::is_procedure_entry`] and why a mod cannot request it.
pub const PATCHED_SEAMS: &[RegionSeam] = &[
    RegionSeam::ZoningGridInit,
    RegionSeam::ZoningGridShutdown,
    RegionSeam::ZoningGridRemoveParcel,
    RegionSeam::ZoningGridPointQuery,
    RegionSeam::ZoningGridAddOrUpdateParcel,
    RegionSeam::ZoningGridPolyQuery,
    RegionSeam::ZoningGridParcelQuery,
    RegionSeam::TerrainScaleSetter,
    RegionSeam::TerrainMaxScaleSetter,
    RegionSeam::StampHalf,
    RegionSeam::StampWidth,
    RegionSeam::StampAlignX,
    RegionSeam::StampAlignY,
    RegionSeam::TerrainHeightCellUnit,
    RegionSeam::ControlExtentX,
    RegionSeam::ControlExtentY,
    RegionSeam::FlatteningSlot730,
    RegionSeam::CameraConstrainTarget,
    RegionSeam::EcoGameGrid,
    RegionSeam::EcoGameBounds,
    RegionSeam::TerrainPhysicsFace,
    RegionSeam::CollisionAddTerrain,
    RegionSeam::BuildMapBlockingF0Reader,
    RegionSeam::OriginalHeightSamplerCall,
    RegionSeam::MapBoundsTerrainBoundsStage,
    RegionSeam::MapBoundsTerrainMipStage,
    RegionSeam::CreatePixelShaderCache,
];

/// Fail-closed resolved virtual addresses for all [`RegionSeam`] entries on `10.3.6.0`.
#[derive(Debug, Clone)]
pub struct ResolvedRegionSeams {
    addresses: BTreeMap<RegionSeam, u32>,
}

impl ResolvedRegionSeams {
    /// Resolve all [`RegionSeam`] entries against `module`, failing closed on unknown builds or
    /// mismatched byte prefixes.
    pub fn resolve_retail(
        build_sha256: &str,
        module: &LoadedModuleView<'_>,
    ) -> Result<Self, String> {
        if !RETAIL_SIMCITY_EXE_SHA256.eq_ignore_ascii_case(build_sha256) {
            return Err(format!(
                "unsupported SimCity.exe build '{build_sha256}' for region engine (expected {RETAIL_SIMCITY_EXE_SHA256})"
            ));
        }

        let mut addresses = BTreeMap::new();
        for &seam in RegionSeam::VARIANTS {
            let (rva, _prefix) = seam.retail_spec();
            let resolved = resolve_target(module, build_sha256, &seam.target_spec())
                .map_err(|_| format!("region seam '{seam}' failed prefix verification at RVA 0x{rva:08X}"))?;
            let va = resolved
                .location
                .as_address()
                .ok_or_else(|| format!("region seam '{seam}' resolved to a slot"))?;
            addresses.insert(seam, va);
        }
        Ok(Self { addresses })
    }

    /// Return the resolved runtime virtual address for `seam`.
    pub fn va(&self, seam: RegionSeam) -> Option<u32> {
        self.addresses.get(&seam).copied()
    }

    /// Total number of verified seams held by this snapshot.
    pub fn len(&self) -> usize {
        self.addresses.len()
    }

    /// Whether no seams are resolved.
    pub fn is_empty(&self) -> bool {
        self.addresses.is_empty()
    }
}
