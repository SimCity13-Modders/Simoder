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
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Display,
    EnumString,
    IntoStaticStr,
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
    /// `cTerrainGfx` `maxScale` setter (`0x00BF2C00`), verified but deliberately **not patched**.
    ///
    /// The retail setter stores its `f32` argument into the vertical height-span cell
    /// `[0x0103E884]` (`2048.0f` retail). That cell is the span of the authored height contract
    /// (`z = word / 65535 * 2048 - 1024`, the same `2048` the `cPhysicsWorld::AddTerrain` z extent
    /// and the `SCBvhHeightField` vertex decode use), so it is the **vertical** map range, not the
    /// city side. A custom city widens only the horizontal plane, and substituting `side_meters`
    /// here made the F0/placement decoder (`0x00BEFDD0`), the physics raster (`UpdatePhysicsMap`
    /// divides by the same cell) and the authored surface disagree by `side_meters / 2048` — the
    /// invisible hill, road tunnel and gizmo discontinuity described in the height-source audit.
    /// The site therefore executes its retail bytes unchanged: [`PATCHED_SEAMS`] does not list it
    /// and no profile-derived vertical span exists anywhere in the process. It stays a resolved,
    /// prefix-checked catalogue anchor so the byte-exact retail replay is covered by the seam
    /// resolver tests.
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
    /// `cRegionDecals::BuildVertexBuffer` box **depth** (`movss xmm5, ds:[00D2B5BCh]` at
    /// `0x0044_3401`).
    ///
    /// The retail instruction loads the decal box z-max from a **separate** `.rdata` `2048.0f`
    /// constant (`0x00D2B5BC`, RVA `0x0092_B5BC`; only reference in the image), not the shared
    /// control-extent cell `[0x00D23738]`. The loader redirects its `disp32` (instruction offset 4)
    /// to the process-owned `side_meters` word, so a custom city's box spans `0 .. side_meters`;
    /// Vanilla/menu/region view read the retail `2048.0f` (`2 * 1024`).
    RegionDecalBoxDepth,
    /// `cRegionDecals::BuildVertexBuffer` box **x/y minimum** (`movss xmm4, ds:[00D229ECh]` at
    /// `0x0044_340C`).
    ///
    /// Retail `-1024.0f` (the shared near-clip/negative-half cell, 26 references image-wide); the
    /// loader redirects its `disp32` (instruction offset 4) to the process-owned
    /// `negative_half_extent_bits` word (`-side_meters / 2`).
    RegionDecalBoxMin,
    /// `cRegionDecals::BuildVertexBuffer` box **x/y maximum** (`movss xmm3, ds:[00D037FCh]` at
    /// `0x0044_3414`).
    ///
    /// Retail `+1024.0f` (the shared far-clip/positive-half cell, 42 references image-wide); the
    /// loader redirects its `disp32` (instruction offset 4) to the process-owned
    /// `half_extent_bits` word (`+side_meters / 2`).
    RegionDecalBoxMax,
    /// `cRegionDecals::SetTransform` **translation z offset** (`subss xmm0, ds:[00D037FCh]` at
    /// `0x0044_379A`).
    ///
    /// The retail transform adds `c0 = -1024.0f` to the translation z (compiled as `z - 1024`),
    /// centring the `0..2048` decal box; the loader redirects its `disp32` (instruction offset 4)
    /// to the process-owned `half_extent_bits` word, so the subtraction becomes `z - side_meters/2`.
    RegionDecalTransformOffset,
    /// `cRegionDecals::SetTransform` **matrix column-2 offset** (`subss xmm0, ds:[00D037FCh]` at
    /// `0x0044_38FB`).
    ///
    /// The retail `matrix(3,2) += c0` counterpart of [`Self::RegionDecalTransformOffset`], applied
    /// to the third matrix column before the `1/half` normalisation (see
    /// [`Self::RegionDecalTransformScale`]); redirected to the same process-owned
    /// `half_extent_bits` word.
    RegionDecalTransformMatrixOffset,
    /// `cRegionDecals::SetTransform` **`1/half` normaliser** (`movss xmm1, ds:[00D2A4B0h]` at
    /// `0x0044_38DB`).
    ///
    /// Retail `1/1024` (`0x3A800000`), the `1/half` projection normaliser of the per-decal
    /// `regionDecalInfo` matrices. The `.rdata` cell `0x00D2A4B0` is **shared** with another
    /// `1/1024` reader at RVA `0x003E_EDF3`, so the cell is never written; only this `disp32`
    /// (instruction offset 4) is redirected to the process-owned `inv_half_extent_bits` word
    /// (`2 / side_meters`), matching the PS `c218.x = 2/side` projection retarget.
    RegionDecalTransformScale,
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
    /// `CreateVertexShader` cache call (`0x004224B0`) at `0x0014_B8FB`.
    ///
    /// The vertex twin of [`Self::CreatePixelShaderCache`]: the same compiled-shader-cache loader
    /// tail (`lea eax,[ebx+40h] ; push eax ; push esi`) calls the vertex device wrapper, and the
    /// loader's declared program length is at `[esp+0x30]` from the seam entry (the `mov
    /// ecx,[esp+1Ch]` read plus the five read/device argument pushes). The emitted stub forwards
    /// `(bytecode, declared_length)` to the bytecode-identified selector, which retargets the
    /// terrain `vs_3_0` world-position control-map multiplier to `1 / city_meters` and leaves every
    /// page-local UV and every other vertex program byte-identical.
    ///
    /// The program is identified from its instruction stream (not the loader's name record, whose
    /// contents are allocator residue at this seam): only a `vs_3_0` program carrying the terrain
    /// `heightMapUV` marker and exactly one anchored control-map `mad` is rewritten. Programs the
    /// in-memory surface lane already retargeted are detected by their `1 / city_meters` multiplier
    /// and forwarded unchanged, so the two lanes compose; the three revisions that read every
    /// program-local `DEF` component are completed here with an inserted `def`, which is the one
    /// transform the length-preserving in-memory lane cannot express.
    CreateVertexShaderCache,
    /// `SC::cGraphicsDataView::CombineEcomapsForActiveLayer` (`slot 663` / textures `0..4`).
    CombineEcomapsForActiveLayer,
    /// `SC::cCameraControllerGlide` target constraint (`0.996f` scale at `+0x89`).
    CameraConstrainTarget,
    /// `d3dx9_43!D3DXCompileShader` call inside the runtime vertex-compiler wrapper
    /// (RVA `0x0002_2DD4`, VA `0x0042_2DD4`; retail bytes `E8 07 4A 67 00` -> thunk `0x00A9_77E0`).
    ///
    /// This is the path the runtime-authored grass billboard takes: `0x0054_ADC0` builds its HLSL
    /// in `0x00EB_B880` and calls the compile wrapper `0x0042_2D60`, which compiles the source here
    /// and then performs the device `CreateVertexShader` inline (`[device_vtable+0x16C]` at
    /// `0x0042_2E04`). Neither [`Self::CreateVertexShaderCache`] nor the shared `0x0042_24B0`
    /// helper is on that path, so the compiled program is unreachable from any cache seam. A
    /// mid-function stub replaces the compiler callee, replays the verified **ten**-argument
    /// `__stdcall` frame (`ret 0x28`, not nine arguments / `0x24`: the wrapper pushes
    /// `ppConstantTable`, `ppErrorMsgs`, `ppShader`, `Flags`, `"vs_3_0"`, the entry name,
    /// `pInclude`, the macro table, the length and the source pointer), and retargets the freshly
    /// compiled `vs_3_0` grass-billboard UV scale from `1 / 2048` to `1 / city_meters` through the
    /// compiler's `ppShader` slot (argument index 7) before the wrapper creates the shader.
    D3dxCompileShader,
    /// Terrain RenderScript graph initializer (RVA `0x0080_27C0`), the seam that installs the
    /// `pathsTopDown` node veto.
    ///
    /// The function is the `__thiscall` initializer of the terrain RenderScript instance
    /// (`ecx` = instance, one `u32` stack argument, `ret 4` at `0x0080_29EC`). Its verified
    /// prologue `8B 44 24 04 56 8B F1 89 46 0C` is four whole instructions (ten bytes), which the
    /// counted mid-function stub relocates through its own trampoline. After the retail body runs,
    /// the loader's gate re-creates retail's own per-node switch
    /// (`g=[00E4FF68]; graph=g->[vtbl+68h](fnv1("scmain")); graph->[vtbl+3Ch](node, false)`) to
    /// disable the `pathsTopDown` program node (`0x0686_B304`) — and only while a custom city is
    /// in scope. Retail's own twin call disables `terrainAvailable` with the same primitive, so
    /// the pattern is verified, not inferred. See
    /// [`crate::region_engine::region_paths`] for the veto, its pointer validation and its
    /// failure/omission log lines.
    TerrainRenderScriptInit,
    /// `d3dx9_43!D3DXCompileShader` **import-address-table slot** in `SimCity.exe` (image RVA
    /// `0x008E_E88C`, VA `0x00CE_E88C`).
    ///
    /// Both HLSL compile wrappers funnel through this one 4-byte pointer slot: the vertex wrapper
    /// `0x0042_2D60` at call site `0x0042_2DD4` (already covered by
    /// [`Self::D3dxCompileShader`]) and the pixel wrapper `0x0042_2E20` at `0x0042_2E94`, which no
    /// call-site seam covers. The recorded unpacked image resolves the slot value as the loaded
    /// `d3dx9_43.dll` base plus export RVA `0xE5FDB` (`D3DXCompileShader`, export ordinal 14), so
    /// the installer reads the live slot, requires it to equal that module's `GetProcAddress`
    /// result, and only then exchanges the pointer through the shared pointer-slot writer. A
    /// mismatch, an absent module or a missing export fails the batch closed and leaves the slot
    /// untouched. The slot is a dispatch pointer, not a `.text` site: [`Self::retail_spec`] carries
    /// an empty prefix because the pointer's value is another module's ASLR-dependent address and
    /// cannot be prefix-verified against this executable's own image.
    D3dxCompileShaderIat,
    /// `cTerrainHeightMap::Init` height render-target side (`push 0x100`, RVA `0x0080_8946`, live
    /// VA `0x00C0_8946`).
    ///
    /// Retail allocates `currentHeightMap` at `256 × 256` (`8 m/px` on a `2048 m` city). On a
    /// custom city without this paired stub, `currentHeightMap` stays `256 × 256` (`32 m/px` on an
    /// `8 km` city — `4×` coarser than vanilla), blurring bridge embankments and feeding `256²`
    /// data to the `f0_side²` r7 region stamp filter. Paired with [`Self::TerrainNormalRtSide`]
    /// (`+0x58` delta); a profile-gated stub pushes `profile.f0_side()` (`side_meters / 8`) for
    /// custom cities and replays `push 0x100` for vanilla/menu/region contexts.
    TerrainHeightRtSide,
    /// `cTerrainHeightMap::Init` normal render-target side (`push 0x100`, RVA `0x0080_899E`, live
    /// VA `0x00C0_899E`), paired with [`Self::TerrainHeightRtSide`] (`+0x58` delta).
    TerrainNormalRtSide,
    /// Render-target-manager w/h resolution for the engine's shared control map and its
    /// control-family siblings (`controlMapRT` tag `0x092C_FE28`, `controlMapRT2` tag `0x99D4_18CA`,
    /// `controlMap4Cpu` tag `0x1E53_E618`, `controlMapDepth` tag `0x7EED_4E85`; RVA `0x0008_B8CC`,
    /// `0x1e` stolen bytes).
    ///
    /// The engine registers its shared terrain control-map render target in the render-target-manager
    /// loop (`0x0048_B7D0`) during the launcher/main-menu graph runs, before a city is selected,
    /// from the record's retail `512 × 512` size. A `512 px` map over an `8 km` city is `16 m/px`,
    /// four times coarser than Vanilla's `4 m/px`, and that is the AO / ground-layer 4×
    /// magnification. The control-map generation script also round-trips the live control map
    /// through two retail `512 px` sibling records — the second control map (`controlMapRT2`) and
    /// the CPU-readable control copy (`controlMap4Cpu`): the `region↔control` pair stores the map
    /// into the 512 record and loads it back, so a sibling left at the retail side resolves the
    /// whole control content to `16 m/px` (the road cut/fill and the lot-base/control corridor stay
    /// retail-wide while only the sampled texture gets finer). The control-map layer render also
    /// depth-tests the road/lot-base draws against `controlMapDepth` (retail `512 px`), so that
    /// record has to follow the same side or the depth surface is smaller than the control-map
    /// viewport. The stub compares the record tag `[esi+0x10]` with the four control-family tags
    /// and, when any matches, replaces the record's w/h with the process-wide
    /// [`crate::region_engine::ActiveRegionScalars::control_map_rt_side`] word
    /// (`max(2048 m, largest declared custom side) / controlMapMetersPerPixel`: `512` on a
    /// Vanilla-only session at the default `4 m/px`, `2048` for an `8 km` city, `4096` at
    /// `2 m/px`). The reuse check right after (`[rec+0x44]` descriptor w/h vs `ebx`/`ebp`) then
    /// swaps in a new RT when the side changed, so a main-menu re-registration picks up the
    /// overridden side. Every other RT record executes the retail `0x1e` bytes unchanged; the eight
    /// stock road-stamp mip records (`controlMapRT_Mip1..5`, `controlMapDepth_Mip1..3`) then pass
    /// the appended mip-scaling block and follow the declared-reference factor.
    ControlMapRtSide,
    /// `cTerrainRegion` LOD region-grid cell-scale clamp (`cmp dword ptr [esi+0x25110], 6`, RVA
    /// `0x007F_BB66`, seven bytes; continuation `0x007F_BB6D`).
    ///
    /// The visible city terrain is the `SC::cTerrainRegion` LOD grid, not the stratum mesh. The
    /// region object's X cell count `[esi+0x25110]` (retail `60`) and Z cell count `[esi+0x25114]`
    /// (retail `40`) reach the six `cTerrainGrid::Init` calls inside the initializer at RVA
    /// `0x007F_B4F0`: the X count produces `61 × 61`/`31 × 31` LOD0/LOD1 grids plus the `61 × 2`/
    /// `31 × 2` strips, the Z count `41 × 41`/`21 × 21`. A custom city takes the renderer preset's
    /// terrain-mesh factor published in
    /// [`crate::region_engine::ActiveRegionScalars::terrain_mesh_scale`] (`1` Low, `2` Balanced /
    /// Custom, `4` High / Ultra): `balanced` becomes `121 × 121`/`81 × 81` (~17 m cells on a
    /// 2048 m chunk) and `high`/`ultra` `241 × 241`/`161 × 161` (~8.5 m), while `low` keeps the
    /// retail `61 × 61`/`41 × 41`.
    ///
    /// A field is scaled only when it equals its retail base count (`60` X / `40` Z, see
    /// [`crate::region_engine::terrain_mesh::region_cells_scalable`]); an already-scaled `120` or
    /// `240`, an unexpected larger count and a smaller non-base count stay untouched, so the
    /// multiple clamp calls per load are idempotent and no count leaves the valid grid range. The
    /// stub uses the shared profile-level `custom_active` gate (`emit_profile_gate`), the gate the
    /// live probe proved open at this load stage; Vanilla/menu replays the stolen `cmp` with no
    /// writes. Every derived edge stays at or below `241` vertices (the largest `241 × 241` grid is
    /// `58 081` vertices, inside the `65 536`-vertex 16-bit ceiling), so the retail 16-bit terrain
    /// index path stays valid and no 32-bit descriptor or fill is needed.
    TerrainRegionGridScale,
    /// `cTerrainForest2::RenderTopDownTreeTextures` (RVA `0x007F_FEF0`, live VA `0x00BF_FEF0`).
    ///
    /// The per-frame forest top-down pass iterates the active `cTerrainPage` list and routes each
    /// page to `RenderTopDownTextureForCreate` (load stage `7`), `RenderTopDownTextureForEcoMapUpdate`
    /// (stage `8`) or `RenderTopDownTextureForSeasonUpdate` (every other stage) from
    /// `region_engine::forest_rt`. A terrain-context change (`cEcoGame::InitGame` city ↔
    /// region state) has no engine invalidation of the 24 `mForestRenderTargets` slots, so the
    /// loader-owned entry detour marks every active page's dirty byte (`page+0x54`) on the first
    /// pass after a requested generation and marks stage-7 pages as they enter `Create`; the
    /// existing `cTerrainPage::Update` → stage `5` → `StampTheMaps` → stage `8` → clearing
    /// `EcoMapUpdate` path then re-bakes the slot from the current EcoMap.
    ///
    /// The verified six-byte prologue is `push ebp ; mov ebp,esp ; and esp,-16` (`55 8B EC 83 E4
    /// F0`) of the `__thiscall` entry (`ret 8`). The loader relocates it through its trampoline and
    /// patches the entry with the shared `E9` writer. It is not a mod-hookable seam
    /// ([`Self::is_procedure_entry`] stays false), matching the loader-owned entry-stub shape of
    /// [`Self::TerrainRenderScriptInit`].
    TerrainForestTopDownTextures,
    /// `cTerrainPage::Update` (RVA `0x0080_C0C0`, live VA `0x00C0_C0C0`).
    ///
    /// The live decompilation shows the `__thiscall` stage machine (`ret 8`) switching on
    /// `[this+0x44]`: case `7`/`8` advances to stage `9`, and case `9` consumes the dirty byte
    /// `[this+0x54]` by clearing it and setting stage `5`. The loader-owned entry detour marks a
    /// page dirty when it enters stage `7` (`RenderTopDownTextureForCreate`), so every `Create`
    /// (which does not clear a recycled forest render-target slot) is followed by one clearing
    /// `EcoMapUpdate` from the current EcoMap.
    ///
    /// The verified six-byte prologue is `push esi ; mov esi,ecx ; mov eax,[esi+0x44]` (`56 8B F1
    /// 8B 46 44`). The loader relocates it through its trampoline and patches the entry through
    /// the shared `E9` writer; like [`Self::TerrainForestTopDownTextures`] it is not mod-hookable.
    TerrainPageUpdate,
    /// `SC::cGameAppMode::SendRegionLoadResult` (RVA `0x0023_1F80`, `stdcall`, one stack argument),
    /// the retail city-load result entry.
    ///
    /// The shipped build installs a passive entry detour that forwards the result code to the
    /// verified trampoline and maps it through
    /// [`crate::region_engine::load_diagnostics::LoadResultKind`]: `0` -> message `10013`, `3` ->
    /// `100142`, every other code -> the generic `10014` message plus
    /// `SC_CITY_LOAD_FAILED_ERROR 102`. No probe build replaces this observer; runtime-armed
    /// diagnostic hooks compose through the hooks-v2 adapter on the same verified site.
    SendRegionLoadResult,
    /// `SC::cGameAppMode::EndRegionLoad` (RVA `0x0023_2C90`, `thiscall`, two stack arguments,
    /// `ret 8`), the outer boundary that forwards its first argument to
    /// [`Self::SendRegionLoadResult`].
    ///
    /// Observed on the shipped path as the second release load-result observer so a load that
    /// reaches the boundary without the `SendRegionLoadResult` detour still emits the mapped
    /// `region-load stage=load-result` record once per load. The probe build keeps its
    /// `REGION_END_LOAD` caller-capture record (`flag` and post-return state) on this site.
    EndRegionLoad,
}

/// Process-owned scalar word a `cRegionDecals` extent redirect reads instead of a retail cell.
///
/// The six [`RegionSeam::RegionDecalBoxDepth`] … [`RegionSeam::RegionDecalTransformScale`]
/// `imm32` redirects replace their `disp32` with the address of one of the lock-free
/// [`crate::region_engine::ActiveRegionScalars`] words. The installer derives that address from
/// this mapping, and the active profile publishes the value (`-side_meters / 2`,
/// `+side_meters / 2`, `side_meters`, `2 / side_meters`; the retail `-1024`, `+1024`, `2048`,
/// `1/1024` for Vanilla, the menu and RegionView). No retail data cell is written.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Display, EnumString, IntoStaticStr, VariantArray,
)]
#[strum(serialize_all = "camelCase")]
pub enum RegionDecalExtentWord {
    /// `ActiveRegionScalars::side_meters_f32_bits` — box depth `0 .. side_meters`.
    SideMeters,
    /// `ActiveRegionScalars::half_extent_bits` — `+side_meters / 2` box max and transform offsets.
    HalfExtent,
    /// `ActiveRegionScalars::negative_half_extent_bits` — `-side_meters / 2` box min.
    NegativeHalfExtent,
    /// `ActiveRegionScalars::inv_half_extent_bits` — `1 / half` (`2 / side_meters`) normaliser.
    InvHalfExtent,
}

impl RegionSeam {
    /// Whether this seam is a procedure entry, the only shape a `Pre`/`Post` hook can wrap.
    ///
    /// A detour needs a call boundary to return to. Call-site and immediate-operand seams
    /// (`CreatePixelShaderCache`, `ZoningGameInitCall`, the operand redirects) are patched
    /// internally because they carry dimension scalars; a mod changes those through a region
    /// profile instead of a hook, so they are deliberately not hookable. Loader-owned entry
    /// detours ([`Self::TerrainRenderScriptInit`], [`Self::TerrainForestTopDownTextures`],
    /// [`Self::TerrainPageUpdate`]) are also entry points but keep the private loader
    /// trampoline/`E9` path and are deliberately not exposed to mod `Pre`/`Post` hooks, so they
    /// report `false` here and are recorded as loader-only `patch` records.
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
                | Self::SendRegionLoadResult
                | Self::EndRegionLoad
        )
    }

    /// Byte offset of the redirectable `imm32` operand inside this seam's retail window.
    ///
    /// The operand redirects are length-preserving 4-byte rewrites: [`Self::FlatteningSlot730`]
    /// carries a `mov eax, imm32` immediate at offset 1; the two `fld dword ptr [disp32]` control
    /// extents carry it at offset 2; every `movss`/`subss` `cRegionDecals` site, the height-cell
    /// unit and the camera-constrain target carry it at offset 4. Every other seam returns `None`.
    /// The installer writes the destination address at `RVA + offset`; no retail data cell is
    /// ever patched.
    pub const fn imm32_offset(self) -> Option<u32> {
        match self {
            Self::FlatteningSlot730 => Some(1),
            Self::ControlExtentX | Self::ControlExtentY => Some(2),
            Self::CameraConstrainTarget
            | Self::TerrainHeightCellUnit
            | Self::RegionDecalBoxDepth
            | Self::RegionDecalBoxMin
            | Self::RegionDecalBoxMax
            | Self::RegionDecalTransformOffset
            | Self::RegionDecalTransformMatrixOffset
            | Self::RegionDecalTransformScale => Some(4),
            _ => None,
        }
    }

    /// Process-owned scalar word a `cRegionDecals` extent redirect reads, or `None` for every
    /// other seam.
    pub const fn region_decal_extent_word(self) -> Option<RegionDecalExtentWord> {
        match self {
            Self::RegionDecalBoxDepth => Some(RegionDecalExtentWord::SideMeters),
            Self::RegionDecalBoxMin => Some(RegionDecalExtentWord::NegativeHalfExtent),
            Self::RegionDecalBoxMax
            | Self::RegionDecalTransformOffset
            | Self::RegionDecalTransformMatrixOffset => Some(RegionDecalExtentWord::HalfExtent),
            Self::RegionDecalTransformScale => Some(RegionDecalExtentWord::InvHalfExtent),
            _ => None,
        }
    }

    /// Expected `SimCity.exe 10.3.6.0` `(rva, expected_bytes)` pair.
    ///
    /// `expected_bytes` is the verified instruction prefix at `image_base + rva`. Every seam is a
    /// `.text` window now: the engine no longer owns or writes any retail data cell.
    pub const fn retail_spec(self) -> (u32, &'static [u8]) {
        match self {
            Self::EcoGameGrid => (
                0x001E_8F57,
                &[
                    0xF3, 0x0F, 0x7E, 0x00, 0x66, 0x0F, 0xD6, 0x86, 0x4C, 0x04, 0x00, 0x00,
                ],
            ),
            Self::EcoGameBounds => (
                0x001E_90C4,
                &[
                    0xD9, 0x07, 0xD9, 0x9E, 0x34, 0x04, 0x00, 0x00, 0x83, 0xC4, 0x0C,
                ],
            ),
            Self::TerrainPhysicsFace => (
                0x007F_7BC9,
                &[
                    0x6A, 0x00, 0x68, 0x00, 0x01, 0x00, 0x00, 0xE8, 0x9B, 0x4D, 0xFF, 0xFF,
                ],
            ),
            Self::UpdatePhysicsMap => (
                0x007E_C1B0,
                &[
                    0x83, 0xEC, 0x30, 0x53, 0x55, 0x56, 0x57, 0xE8, 0xF4, 0xC0, 0xA4, 0xFF,
                ],
            ),
            Self::TerrainGfxFillFromProps => (0x007E_EFD1, &[0x68, 0xCF, 0xB4, 0xF6, 0xB8]),
            Self::TerrainScaleSetter => (0x007F_2BE0, &[0xF3, 0x0F, 0x10, 0x44, 0x24, 0x04]),
            Self::TerrainMaxScaleSetter => (0x007F_2C00, &[0xF3, 0x0F, 0x10, 0x44, 0x24, 0x04]),
            Self::TerrainSlot658 => (0x007F_728A, &[0x68, 0x92, 0x02, 0x00, 0x00]),
            Self::CollisionAddTerrain => (0x0028_ABF1, &[0x83, 0xC4, 0x18, 0x8D, 0x44, 0x24, 0x28]),
            Self::StampHalf => (
                0x0080_A68A,
                &[0xF3, 0x0F, 0x10, 0x3D, 0xFC, 0x37, 0xD0, 0x00],
            ),
            Self::StampWidth => (0x0080_A6D9, &[0xF3, 0x0F, 0x5E, 0x44, 0x24, 0x50]),
            Self::ZoningGameInitCall => (0x002F_2B4D, &[0xE8, 0xEE, 0xDC, 0x16, 0x00]),
            Self::ZoningGridRemoveParcel => (
                0x0046_0530,
                &[
                    0x56, 0x8B, 0x74, 0x24, 0x08, 0x8B, 0x46, 0x44, 0x57, 0x85, 0xC0, 0x7C,
                ],
            ),
            Self::ZoningGridPointQuery => (
                0x0046_05A0,
                &[0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x83, 0xEC, 0x34],
            ),
            Self::ZoningGridInit => (
                0x0046_0840,
                &[
                    0xF3, 0x0F, 0x10, 0x44, 0x24, 0x04, 0x53, 0x56, 0x57, 0x8B, 0xF9,
                ],
            ),
            Self::ZoningGridShutdown => (
                0x0046_08C0,
                &[
                    0x53, 0x56, 0x8B, 0xD9, 0x57, 0x8D, 0x73, 0x14, 0xBF, 0x31, 0x00, 0x00, 0x00,
                ],
            ),
            Self::ZoningGridPolyQuery => (
                0x0046_0C10,
                &[
                    0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x6A, 0xFF, 0x68, 0x38, 0x09, 0xC5,
                ],
            ),
            Self::ZoningGridAddOrUpdateParcel => (
                0x0046_1650,
                &[
                    0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x81, 0xEC, 0xB4, 0x00, 0x00, 0x00,
                ],
            ),
            Self::ZoningGridParcelQuery => (
                0x0046_20F0,
                &[
                    0x83, 0xEC, 0x70, 0x53, 0x55, 0x8B, 0x6C, 0x24, 0x7C, 0x56, 0x83, 0xCE,
                ],
            ),
            Self::BuildMapBlockingF0Reader => {
                (0x007E_FECA, &[0xC1, 0xE1, 0x08, 0x03, 0x4C, 0x24, 0x18])
            }
            Self::OriginalHeightSamplerCall => (
                0x007E_FEB9,
                &[
                    0xE8, 0xA2, 0x2E, 0x00, 0x00, 0x8B, 0x4C, 0x24, 0x48, 0xF3, 0x0F, 0x10, 0x0D,
                ],
            ),
            Self::MapBoundsTerrainBoundsStage => {
                (0x001F_AFC7, &[0xFE, 0xE7, 0x4A, 0x0D, 0x50, 0xE8])
            }
            Self::MapBoundsTerrainMipStage => (0x002F_179D, &[0xFE, 0xE7, 0x4A, 0x0D, 0xFF, 0xD0]),
            Self::ControlExtentX => (0x0028_24E3, &[0xD9, 0x05, 0x38, 0x37, 0xD2, 0x00]),
            Self::ControlExtentY => (0x0028_2501, &[0xD9, 0x05, 0x38, 0x37, 0xD2, 0x00]),
            Self::RegionDecalBoxDepth => (
                0x0044_3401,
                &[0xF3, 0x0F, 0x10, 0x2D, 0xBC, 0xB5, 0xD2, 0x00],
            ),
            Self::RegionDecalBoxMin => (
                0x0044_340C,
                &[0xF3, 0x0F, 0x10, 0x25, 0xEC, 0x29, 0xD2, 0x00],
            ),
            Self::RegionDecalBoxMax => (
                0x0044_3414,
                &[0xF3, 0x0F, 0x10, 0x1D, 0xFC, 0x37, 0xD0, 0x00],
            ),
            Self::RegionDecalTransformOffset => (
                0x0044_379A,
                &[0xF3, 0x0F, 0x5C, 0x05, 0xFC, 0x37, 0xD0, 0x00],
            ),
            Self::RegionDecalTransformMatrixOffset => (
                0x0044_38FB,
                &[0xF3, 0x0F, 0x5C, 0x05, 0xFC, 0x37, 0xD0, 0x00],
            ),
            Self::RegionDecalTransformScale => (
                0x0044_38DB,
                &[0xF3, 0x0F, 0x10, 0x0D, 0xB0, 0xA4, 0xD2, 0x00],
            ),
            Self::StampPageUnit => (
                0x0080_A64E,
                &[0xF3, 0x0F, 0x59, 0x15, 0x38, 0x37, 0xD2, 0x00],
            ),
            Self::StampAlignX => (0x0080_A7DF, &[0xD9, 0x05, 0x38, 0x37, 0xD2, 0x00]),
            Self::StampAlignY => (0x0080_A814, &[0xD9, 0x05, 0x38, 0x37, 0xD2, 0x00]),
            Self::TerrainHeightCellUnit => (
                0x007E_F41C,
                &[0xF3, 0x0F, 0x10, 0x1D, 0x38, 0x37, 0xD2, 0x00],
            ),
            Self::FlatteningSlot730 => (0x0026_2A01, &[0xB8, 0x4C, 0xCB, 0xDF, 0x00]),
            Self::CreatePixelShaderCache => (0x0014_8EBB, &[0xE8, 0x20, 0x96, 0xED, 0xFF]),
            Self::CreateVertexShaderCache => (0x0014_B8FB, &[0xE8, 0xB0, 0x6B, 0xED, 0xFF]),
            Self::CombineEcomapsForActiveLayer => (0x007F_441B, &[0x68, 0x97, 0x02, 0x00, 0x00]),
            Self::CameraConstrainTarget => (
                0x0025_B019,
                &[0xF3, 0x0F, 0x10, 0x1D, 0x28, 0x33, 0xD2, 0x00],
            ),
            Self::D3dxCompileShader => (0x0002_2DD4, &[0xE8, 0x07, 0x4A, 0x67, 0x00]),
            // Terrain RenderScript graph initializer prologue: `mov eax,[esp+4]; push esi;
            // mov esi,ecx; mov [esi+0Ch],eax` (RVA 0x0080_27C0, live VA 0x00C0_27C0).
            Self::TerrainRenderScriptInit => (
                0x0080_27C0,
                &[0x8B, 0x44, 0x24, 0x04, 0x56, 0x8B, 0xF1, 0x89, 0x46, 0x0C],
            ),
            // The IAT slot's four bytes hold another module's ASLR-dependent pointer, so there is
            // no static prefix to verify; the installer verifies the live value instead.
            Self::D3dxCompileShaderIat => (0x008E_E88C, &[]),
            // `cTerrainHeightMap::Init` height & normal RTT side pushes (`push 0x100` followed by
            // `push edi/ebp; call CreateTerrainRT`), verified against live `SimCity.exe 10.3.6.0`.
            Self::TerrainHeightRtSide => (
                0x0080_8946,
                &[
                    0x68, 0x00, 0x01, 0x00, 0x00, 0x57, 0xE8, 0x7F, 0x61, 0xFE, 0xFF,
                ],
            ),
            Self::TerrainNormalRtSide => (
                0x0080_899E,
                &[
                    0x68, 0x00, 0x01, 0x00, 0x00, 0x55, 0xE8, 0x27, 0x61, 0xFE, 0xFF,
                ],
            ),
            // Render-target-manager loop `0x0048_B8CC`: the `w`/`h` resolution arithmetic over the
            // record's `[rec+0x20]`/`[rec+0x24]` sides (`mov ecx,[esi+20h]; test ecx,ecx; jg +6;
            // neg ecx; sar ebx,cl; jmp +2; mov ebx,ecx; ...`), `0x1e` bytes.
            Self::ControlMapRtSide => (
                0x0008_B8CC,
                &[
                    0x8B, 0x4E, 0x20, 0x85, 0xC9, 0x7F, 0x06, 0xF7, 0xD9, 0xD3, 0xFB, 0xEB, 0x02,
                    0x8B, 0xD9, 0x8B, 0x4E, 0x24, 0x85, 0xC9, 0x7F, 0x06, 0xF7, 0xD9, 0xD3, 0xFD,
                    0xEB, 0x02, 0x8B, 0xE9,
                ],
            ),
            // `cTerrainRegion` LOD grid clamp: `cmp dword ptr [esi+0x25110], 6` at RVA 0x007F_BB66
            // (seven bytes); the stub replays it before returning to 0x007F_BB6D.
            Self::TerrainRegionGridScale => {
                (0x007F_BB66, &[0x83, 0xBE, 0x10, 0x51, 0x02, 0x00, 0x06])
            }
            // `cTerrainForest2::RenderTopDownTreeTextures`: `push ebp ; mov ebp,esp ; and esp,-16`
            // (six-byte prologue, `__thiscall`, two stack arguments, `ret 8`).
            Self::TerrainForestTopDownTextures => {
                (0x007F_FEF0, &[0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0])
            }
            // `cTerrainPage::Update`: `push esi ; mov esi,ecx ; mov eax,[esi+0x44]`
            // (six-byte prologue, `__thiscall`, two stack arguments, `ret 8`).
            Self::TerrainPageUpdate => (0x0080_C0C0, &[0x56, 0x8B, 0xF1, 0x8B, 0x46, 0x44]),
            // `SC::cGameAppMode::SendRegionLoadResult`: `mov eax,[esp+4]; test eax,eax`
            // (6-byte window; `stdcall`, one stack argument). Probe-only `bounds_probe.rs`
            // constants are derived from this catalogue entry, so the RVA/prefix have one owner.
            Self::SendRegionLoadResult => (0x0023_1F80, &[0x8B, 0x44, 0x24, 0x04, 0x85, 0xC0]),
            // `SC::cGameAppMode::EndRegionLoad`: `push ebx; push esi; push edi; mov edi,[esp+10h]`
            // (7-byte window; `thiscall`, two stack arguments, `ret 8`).
            Self::EndRegionLoad => (0x0023_2C90, &[0x53, 0x56, 0x57, 0x8B, 0x7C, 0x24, 0x10]),
        }
    }

    /// Installation shape of this seam: procedure entries can be detoured, pointer slots are
    /// exchanged through the shared slot writer, every other seam is a loader `.text` patch.
    pub const fn install_kind(self) -> InstallKind {
        if self.is_procedure_entry() {
            InstallKind::EntryDetour
        } else if matches!(self, Self::D3dxCompileShaderIat) {
            InstallKind::IatSlot
        } else {
            InstallKind::OperandPatch
        }
    }

    /// This seam as a [`TargetSpec`]: a single `pinned` profile resolving by verified RVA hint.
    ///
    /// The IAT slot resolves to [`InstallKind::IatSlot`] with its slot RVA; its expected original
    /// pointer lives in another module, so [`ResolvedRegionSeams::resolve_retail`] resolves only the
    /// image-relative slot address and the installer verifies the live value against that module.
    pub fn target_spec(self) -> TargetSpec {
        let (rva, prefix) = self.retail_spec();
        let profile = TargetProfile::pinned_hint(rva, prefix);
        if self.install_kind().is_slot() {
            TargetSpec::slot(self.install_kind(), rva, vec![profile])
        } else {
            TargetSpec::new(self.install_kind(), vec![profile])
        }
    }

    /// The verified entry calling convention, or [`SeamAbi::Unknown`] when it is not yet verified.
    ///
    /// The four `region_engine` conventions come from its `thiscall` hook signatures
    /// (`ZoningGridInitFn`, `ZoningGridShutdownFn`, `TerrainScaleSetterFn`), which already detour
    /// the retail build. The other six were verified from the live `SimCity.exe 10.3.6.0` image:
    /// the `ret imm16` fixes the stack arguments, and each epilogue either sets `EAX` with a value
    /// (`ZoningGridPointQuery`, `ZoningGridPolyQuery`, `ZoningGridParcelQuery`) or is pure stack
    /// teardown with no value materialised (`ZoningGridRemoveParcel`, `ZoningGridAddOrUpdateParcel`),
    /// so those return void. `UpdatePhysicsMap` is a caller-cleaned `cdecl` void function with six
    /// stack arguments (`arg0..arg5`, 24 bytes); its body reads `[esp+0x44]`..`[esp+0x58]` rather
    /// than a receiver in `ECX`. Every non-entry seam and every loader-owned entry detour
    /// ([`Self::TerrainRenderScriptInit`], [`Self::TerrainForestTopDownTextures`],
    /// [`Self::TerrainPageUpdate`]) stays [`SeamAbi::Unknown`], and a `Pre`/`Post` hook fails
    /// closed on it.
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
            // `UpdatePhysicsMap` is a caller-cleaned `cdecl` void function with six stack
            // pointer/word arguments (`arg0..arg5`); the caller pushes 24 bytes. The adapter's
            // `ECX` is not a receiver, and the body reads its first argument at `[esp+0x44]`.
            Self::UpdatePhysicsMap => SeamAbi::CdeclVoid { stack_args: 24 },
            // `SC::cGameAppMode::SendRegionLoadResult` is `stdcall` with one `u32` argument and a
            // 32-bit result; the stdcall callee pops the four argument bytes.
            Self::SendRegionLoadResult => SeamAbi::StdcallEax { stack_args: 4 },
            // `SC::cGameAppMode::EndRegionLoad` is `thiscall` with two `u32` arguments
            // (`ret 8`) and a 32-bit result, verified by the shipped observer detour.
            Self::EndRegionLoad => SeamAbi::ThiscallEax { stack_args: 8 },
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
///
/// The batch is 44 patches: ten detours, twenty-two mid-function/entry stubs, eleven `imm32`
/// operand redirects and one IAT pointer slot, with no retail data cell. The two forest top-down
/// invalidation entry detours (`TerrainForestTopDownTextures`, `TerrainPageUpdate`) are
/// loader-owned entry stubs that keep the per-page forest render
/// target in sync with the current EcoMap. The two load-result detours
/// (`SendRegionLoadResult` / `EndRegionLoad`) are passive observers that emit the shipped
/// `region-load stage=load-result` diagnostics. The two verified-but-unpatched anchors are
/// [`RegionSeam::TerrainMaxScaleSetter`] (the vertical height span must stay the retail
/// `2048.0f`) and [`RegionSeam::StampPageUnit`] (the destination page rect must stay on the fixed
/// `2048 m` page lattice); both are still resolved and prefix-checked by
/// [`ResolvedRegionSeams::resolve_retail`].
pub const PATCHED_SEAMS: &[RegionSeam] = &[
    RegionSeam::ZoningGridInit,
    RegionSeam::ZoningGridShutdown,
    RegionSeam::ZoningGridRemoveParcel,
    RegionSeam::ZoningGridPointQuery,
    RegionSeam::ZoningGridAddOrUpdateParcel,
    RegionSeam::ZoningGridPolyQuery,
    RegionSeam::ZoningGridParcelQuery,
    RegionSeam::TerrainScaleSetter,
    RegionSeam::StampHalf,
    RegionSeam::StampWidth,
    RegionSeam::StampAlignX,
    RegionSeam::StampAlignY,
    RegionSeam::TerrainHeightCellUnit,
    RegionSeam::ControlExtentX,
    RegionSeam::ControlExtentY,
    RegionSeam::RegionDecalBoxDepth,
    RegionSeam::RegionDecalBoxMin,
    RegionSeam::RegionDecalBoxMax,
    RegionSeam::RegionDecalTransformOffset,
    RegionSeam::RegionDecalTransformMatrixOffset,
    RegionSeam::RegionDecalTransformScale,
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
    RegionSeam::CreateVertexShaderCache,
    RegionSeam::D3dxCompileShader,
    RegionSeam::D3dxCompileShaderIat,
    RegionSeam::TerrainRenderScriptInit,
    RegionSeam::TerrainHeightRtSide,
    RegionSeam::TerrainNormalRtSide,
    RegionSeam::ControlMapRtSide,
    RegionSeam::TerrainRegionGridScale,
    RegionSeam::TerrainForestTopDownTextures,
    RegionSeam::TerrainPageUpdate,
    RegionSeam::SendRegionLoadResult,
    RegionSeam::EndRegionLoad,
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
            if seam.install_kind().is_slot() {
                // A dispatch slot's live pointer belongs to another module (ASLR), so this
                // executable's image cannot prefix-verify it. Only the image-relative slot address
                // resolves here; the installer verifies the live value against the owner module
                // before the shared writer exchanges it.
                let slot_va = module.image_base.checked_add(rva).ok_or_else(|| {
                    format!("region seam '{seam}' slot RVA 0x{rva:08X} overflows")
                })?;
                addresses.insert(seam, slot_va);
                continue;
            }
            let resolved =
                resolve_target(module, build_sha256, &seam.target_spec()).map_err(|_| {
                    format!("region seam '{seam}' failed prefix verification at RVA 0x{rva:08X}")
                })?;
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
