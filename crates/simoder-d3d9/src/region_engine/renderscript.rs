#![forbid(unsafe_code)]

//! Per-`environment` `0x0469A3F7` RenderScript patching.
//!
//! Vanilla SimCity cities render `controlMap*` targets at `1024×1024` and normalise world
//! coordinates with `world / 2048 + 0.5`. Expanded cities (`4096 m`..`32 768 m`) require larger
//! render-target dimensions (`2048`..`8192 px`, from the active [`CityDimensionProfile`]) and the
//! `R32F` format for the `controlMap*`/`combinedContourMap` records (the retail
//! `A8R8G8B8`/`G8R8` tokens are upgraded by this text lane) to prevent terrain height quantization
//! and wraparound artifacts. No lane requests `A32B32G32R32F`; the compiled lane rewrites
//! dimensions only and leaves the retail `A8R8G8B8`-class mask formats in place, so every current
//! target is `4 B/px`.
//!
//! Besides the `controlMap*` render-target table, the retail source contains two grass consumers
//! of the control map that bake the retail `2048 m` world→UV scale into their own literals: the
//! billboard vertex shader (`Current.texcoord2 = Current.position.xyxy / 1024.0 * 0.5 + 0.5`) and
//! the blade normal/AO pixel shaders (`topDownUV = saturate(In.texcoord<t2>.xy + 1.0/2048.0)`).
//! The `+ 1/2048` is a half-texel nudge in the retail `1024²` grass auxiliary buffers and is **not**
//! part of the consumer contract; the shader samples `controlMap`, whose UV must span the whole
//! city. Those lines are selected by their line shape and rescaled from the retail relation
//! documented on [`patch_control_map_renderscript`].
//!
//! The grass auxiliary buffer sides themselves are no longer fixed: the compiled lane takes them
//! from [`CityDimensionProfile::layer_resolutions`] (`side / 2`, clamped to `8192`). The world→UV
//! literals below stay a function of `side_meters` only, because they encode the city's *world* UV
//! normalisation rather than the auxiliary buffer resolution; re-deriving the nudge from
//! `grass_rt_side` would be a guess until the sampling contract is measured, so it is recorded as a
//! follow-up in `docs/architecture/region-engine.md` instead of changed here.

use serde::{Deserialize, Serialize};

use super::CityDimensionProfile;

/// Canonical TGI instance ID of the retail `TerrainRenderScript` (`0x0469A3F7`).
pub const TERRAIN_RENDERSCRIPT_INSTANCE_ID: u32 = 0x0469_A3F7;

/// Summary of RenderScript patches applied for a custom environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderScriptPatchResult {
    /// Per-city layer variant that produced the patched control-map side.
    ///
    /// Reported only: the variant changes the density/cap through
    /// [`CityDimensionProfile::layer_resolutions`], never the RenderScript format tokens.
    pub variant: crate::region_engine::LayerVariant,
    /// Target `controlMap*` edge resolution applied (`1024`, `2048`, or `4096`).
    pub control_rt_side: u32,
    /// Active city side in metres; the world→UV normaliser is `side_meters`.
    ///
    /// Retail pairs `side_meters = 2048` with `control_rt_side = 1024`, but
    /// [`CityDimensionProfile`] keeps the two independent (the live activation fixes
    /// `control_rt_side = 2048` while `side_meters` grows). The billboard/blade literals are
    /// therefore derived from `side_meters`, never from `control_rt_side * 2`.
    pub side_meters: u32,
    /// Number of dimension tokens (`1024`) rewritten to `control_rt_side`.
    pub dimension_rewrites: usize,
    /// Number of `G8R8` / `A8R8G8B8` format tokens upgraded to `float32` (`R32F`).
    pub format_rewrites: usize,
    /// Number of grass-billboard vertex lines whose world→UV divisor was rescaled.
    pub billboard_rewrites: usize,
    /// Number of grass-blade pixel-shader lines whose `1/2048` half-texel nudge was rescaled.
    pub blade_rewrites: usize,
    /// Number of second-order world→UV lines (lot/lawn batched-tangent vertex) rescaled.
    pub second_order_rewrites: usize,
    /// Number of `roadMaskPS` height-map UV lines whose runtime
    /// `flatteningExpansion.zz`/`.ww` pair was replaced with the active side's literals.
    pub flattening_rewrites: usize,
}

/// Which retail world→UV consumer a selected source line belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorldUvLine {
    /// Grass-billboard vertex shader: `Current.texcoord2 = Current.position.xyxy / 1024.0 * 0.5 + 0.5`.
    BillboardVertex,
    /// Grass blade normal/AO (and deferred) pixel shaders:
    /// `float2 topDownUV = saturate(In.texcoord<t2>.xy + 1.0/2048.0);`.
    BladePixel,
    /// Lot/lawn batched-tangent vertex shader feeding `texcoord7`:
    /// `float2 topDownUV = Current.position.xy * (1/1024.0 * 0.5) + 0.5;`.
    BatchedTangentVertex,
}

impl WorldUvLine {
    /// Stable label used by the fail-closed diagnostic.
    fn label(self) -> &'static str {
        match self {
            Self::BillboardVertex => "grass-billboard vertex",
            Self::BladePixel => "grass-blade pixel",
            Self::BatchedTangentVertex => "worldSpaceBatchedTangent1 vertex",
        }
    }
}

/// Select a retail world→UV line by its markers (case-insensitive source text).
///
/// The markers identify the line's *purpose* (billboard texcoord2 from a world position, a
/// `topDownUV` half-texel nudge over `texcoord2`, or the batched-tangent UV over a world
/// position) and deliberately do **not** contain the scale literal, so a revision whose literal
/// drifted is still selected and then fails closed in [`rewrite_world_uv_line`] instead of being
/// silently left unscaled.
fn world_uv_line(line_lower: &str) -> Option<WorldUvLine> {
    if line_lower.contains("texcoord2") && line_lower.contains("position.xyxy") {
        Some(WorldUvLine::BillboardVertex)
    } else if line_lower.contains("topdownuv")
        && line_lower.contains("in.texcoord<t2>")
        && line_lower.contains("saturate")
    {
        Some(WorldUvLine::BladePixel)
    } else if line_lower.contains("topdownuv") && line_lower.contains("current.position.xy * (1/") {
        Some(WorldUvLine::BatchedTangentVertex)
    } else {
        None
    }
}

/// Rewrite one `roadMaskPS` height-map UV line's `flatteningExpansion.zz` / `.ww` pair.
///
/// `roadMaskPS` samples the height map as `world.xy * flatteningExpansion.zz +
/// flatteningExpansion.ww` and sizes its fill (`distMeter = flatteningExpansion.x * 8`), cut
/// (`-B/4096`), and tolerances (`12 m`/`16 m`, `* 2048` vertical span) from the RenderScript
/// constants. The runtime `flatteningExpansion` global is supplied by the engine and can keep the
/// retail `2048 m` UV scale on a custom side, so the world→height-map sampling reads the wrong
/// footprint; the `zz`/`ww` terms are replaced here with the active side's literal
/// `1 / side_meters` and `0.5`. The `.x` hull expansion, `* 8` metre conversion (the height map
/// stays `8 m/px` at every side), vertical `* 2048`, and `12/16 m` tolerances are deliberately
/// left unchanged: they are already metres/vertical-span constants and must stay independent of
/// the horizontal side.
fn rewrite_flattening_uv_line(line: &str, side_meters: u32) -> Result<(String, bool), String> {
    let lower = line.to_ascii_lowercase();
    let has_zz = lower.contains("flatteningexpansion.zz");
    let has_ww = lower.contains("flatteningexpansion.ww");
    if !has_zz && !has_ww {
        return Ok((line.to_owned(), false));
    }
    let scale = format!("(1.0 / {side_meters}.0)");
    let mut patched = line.to_owned();
    for (token, replacement) in [
        ("flatteningExpansion.zz", scale.as_str()),
        ("flatteningExpansion.ww", "(0.5)"),
    ] {
        let token_lower = token.to_ascii_lowercase();
        if lower.contains(&token_lower) {
            if !patched.contains(token) {
                return Err(format!(
                    "roadMaskPS flatteningExpansion UV line uses an unexpected spelling for '{token}': {line:?}"
                ));
            }
            patched = patched.replace(token, replacement);
        }
    }
    // Both components are required together: a line carrying only one is a revision we do not
    // understand and must not half-retarget.
    if !(has_zz && has_ww) || patched == line {
        return Err(format!(
            "roadMaskPS flatteningExpansion UV line does not carry both zz and ww: {line:?}"
        ));
    }
    Ok((patched, true))
}

/// Count exact whitespace/delimiter-bounded `token` occurrences on a source line.
fn bounded_token_count(line: &str, token: &str) -> usize {
    let mut count = 0usize;
    let mut rest = line;
    while let Some(pos) = rest.find(token) {
        let before_ok = pos == 0
            || !rest[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let after_idx = pos + token.len();
        let after_ok = after_idx == rest.len()
            || !rest[after_idx..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if before_ok && after_ok {
            count += 1;
        }
        rest = &rest[after_idx..];
    }
    count
}

/// Fail-closed diagnostic naming the selected line kind and the observed text.
fn unexpected_world_uv_relation(kind: WorldUvLine, observed: &str) -> String {
    format!(
        "RenderScript {} line has an unexpected world→UV relation (expected the retail \
         /1024 * 0.5 or 1/2048 literal and no additional unscaled 2048 term): {observed}",
        kind.label()
    )
}

/// Rescale the world→UV literal of one selected line.
///
/// `divisor` is the `side_meters / 2` billboard/batched-tangent divisor and `side` is the
/// `side_meters` half-texel nudge denominator. Returns the rewritten line and whether it actually
/// changed (a profile whose city side is retail leaves the literals intact and is not counted).
///
/// # Errors
///
/// Returns a diagnostic when the selected line does not carry exactly the expected retail literal
/// relation, so an unknown revision fails the mount closed instead of being partially transformed.
fn rewrite_world_uv_line(
    line: &str,
    kind: WorldUvLine,
    divisor: u32,
    side: u32,
) -> Result<(String, bool), String> {
    let observed = line.trim();
    match kind {
        WorldUvLine::BillboardVertex | WorldUvLine::BatchedTangentVertex => {
            let billboard = kind == WorldUvLine::BillboardVertex;
            let literal = if billboard { "1024.0" } else { "1/1024.0" };
            if bounded_token_count(line, "1024") != 1
                || bounded_token_count(line, "2048") != 0
                || line.matches(literal).count() != 1
            {
                return Err(unexpected_world_uv_relation(kind, observed));
            }
            let replacement = if billboard {
                format!("{divisor}.0")
            } else {
                format!("1/{divisor}.0")
            };
            let patched = line.replacen(literal, &replacement, 1);
            Ok((patched.clone(), patched != line))
        }
        WorldUvLine::BladePixel => {
            if bounded_token_count(line, "2048") != 1
                || bounded_token_count(line, "1024") != 0
                || line.matches("1.0/2048.0").count() != 1
            {
                return Err(unexpected_world_uv_relation(kind, observed));
            }
            let patched = line.replacen("1.0/2048.0", &format!("1.0/{side}.0"), 1);
            Ok((patched.clone(), patched != line))
        }
    }
}

/// Replace exact whitespace/delimiter-bounded `"1024"` tokens on a RenderScript line.
fn replace_1024_tokens(line: &str, target_dim: &str) -> (String, usize) {
    let mut hits = 0usize;
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(pos) = rest.find("1024") {
        let before_ok = pos == 0
            || !rest[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let after_idx = pos + 4;
        let after_ok = after_idx == rest.len()
            || !rest[after_idx..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        out.push_str(&rest[..pos]);
        if before_ok && after_ok {
            out.push_str(target_dim);
            hits += 1;
        } else {
            out.push_str("1024");
        }
        rest = &rest[after_idx..];
    }
    out.push_str(rest);
    (out, hits)
}

/// Patch a text/UTF-8 `0x0469A3F7` RenderScript buffer for `profile`.
///
/// Two passes run over the source:
///
/// 1. **World→UV consumers.** Retail `2048 m` cities normalise world coordinates as
///    `world / 2048 + 0.5`. The billboard vertex shader writes that as
///    `world / 1024.0 * 0.5 + 0.5`, so the divisor literal is `side_meters / 2`; the blade pixel
///    shaders add a half-texel nudge `1.0 / 2048.0`, whose denominator is `side_meters`; the
///    batched-tangent vertex shader folds the same normaliser into `(1/1024.0 * 0.5)`. The
///    `control_rt_side ↔ side_meters` relation is `side / 2` on every custom profile before the
///    hardware clamp (retail pairs `1024 ↔ 2048`; a `8192 m` profile arms `4096`), and the
///    world→UV literals stay a function of `side_meters` — the same `1 / side_meters` normaliser
///    the flattening shader slot uses — so a clamped `32 km` profile keeps the correct world UV
///    even though its control side is capped. These lines are selected by `world_uv_line`; a
///    selected line whose literal relation is unexpected fails the whole patch closed.
/// 2. **Render-target table.** Every line naming `controlMap` rewrites bounded `1024` dimension
///    tokens to `control_rt_side`; a line naming `combinedContourMap` rewrites them to the declared
///    `ecoSide` (`contour_rt_side`, `16 m/cell`) so the data-view contour keeps Vanilla density; both
///    upgrade `A8R8G8B8`/`G8R8` formats to `R32F`.
///
/// A marker line that is absent from a source revision is allowed (a quality variant may not
/// carry that consumer) and is not an error. The function is **not idempotent**: re-patching an
/// already-patched source fails closed because the retail literals it validates are gone.
///
/// Vanilla `control_rt_side == 1024` requests return the input unchanged with zero rewrites; the
/// caller (`resource_bridge::assembly`, the in-memory DBPF builder) gates the lane on a non-vanilla
/// control side.
///
/// # Errors
///
/// Returns a diagnostic naming the selected line kind and the observed text when a recognized
/// world→UV line does not match the retail literal relation.
pub fn patch_control_map_renderscript(
    source: &str,
    profile: &CityDimensionProfile,
) -> Result<(String, RenderScriptPatchResult), String> {
    patch_control_map_renderscript_with_control_side(
        source,
        profile,
        profile.layer_resolutions().control_rt_side,
    )
}

/// [`patch_control_map_renderscript`] with an explicit session-published control-map RT side.
///
/// The compiled-surface mount lane passes the session's published side so a `4 km` city
/// in a `4 km + 8 km` session declares the `4096 px` control family it actually samples instead
/// of its own `2048 px` profile side; `control_rt_side == 1024` still returns the input unchanged.
pub fn patch_control_map_renderscript_with_control_side(
    source: &str,
    profile: &CityDimensionProfile,
    control_rt_side: u32,
) -> Result<(String, RenderScriptPatchResult), String> {
    patch_control_map_renderscript_with(
        source,
        profile,
        control_rt_side,
        super::layer_probe::disabled,
    )
}

/// Core RenderScript transform parameterized by the layer-scaling override predicate.
///
/// Production passes [`super::layer_probe::disabled`]; tests pass an explicit probe state.
fn patch_control_map_renderscript_with(
    source: &str,
    profile: &CityDimensionProfile,
    control_rt_side: u32,
    disabled: impl Fn(super::layer_probe::LayerFamily) -> bool,
) -> Result<(String, RenderScriptPatchResult), String> {
    // The **policy** side, not the declaration: a `region.toon` declaration is a minimum, so a
    // coarser declared `controlRtSide` must not leave the patched RT table at the retail density.
    let mut result = RenderScriptPatchResult {
        variant: profile.layer_variant(),
        control_rt_side,
        side_meters: profile.side_meters(),
        dimension_rewrites: 0,
        format_rewrites: 0,
        billboard_rewrites: 0,
        blade_rewrites: 0,
        second_order_rewrites: 0,
        flattening_rewrites: 0,
    };
    if control_rt_side == 1024 {
        return Ok((source.to_string(), result));
    }

    let side = profile.side_meters();
    let divisor = side / 2;
    let target_dim = control_rt_side.to_string();
    let contour_target_dim = profile.layer_resolutions().contour_rt_side.to_string();
    let mut out = String::with_capacity(source.len() + 64);

    for line in source.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        if lower.contains("flatteningexpansion.zz") || lower.contains("flatteningexpansion.ww") {
            if disabled(super::layer_probe::LayerFamily::RoadmaskUv) {
                out.push_str(line);
                continue;
            }
            let (patched, changed) = rewrite_flattening_uv_line(line, side)?;
            if changed {
                result.flattening_rewrites += 1;
            }
            out.push_str(&patched);
            continue;
        }
        if let Some(kind) = world_uv_line(&lower) {
            let family = match kind {
                WorldUvLine::BillboardVertex => super::layer_probe::LayerFamily::GrassBillboardUv,
                WorldUvLine::BladePixel => super::layer_probe::LayerFamily::GrassBladeUv,
                WorldUvLine::BatchedTangentVertex => {
                    super::layer_probe::LayerFamily::BatchedTangentUv
                }
            };
            if disabled(family) {
                out.push_str(line);
                continue;
            }
            let (patched, changed) = rewrite_world_uv_line(line, kind, divisor, side)?;
            if changed {
                match kind {
                    WorldUvLine::BillboardVertex => result.billboard_rewrites += 1,
                    WorldUvLine::BladePixel => result.blade_rewrites += 1,
                    WorldUvLine::BatchedTangentVertex => result.second_order_rewrites += 1,
                }
            }
            out.push_str(&patched);
            continue;
        }
        let is_contour_rt = lower.contains("combinedcontourmap");
        let is_control_rt = lower.contains("controlmap");
        if !is_control_rt && !is_contour_rt {
            out.push_str(line);
            continue;
        }

        let dimension = if is_contour_rt {
            &contour_target_dim
        } else {
            &target_dim
        };
        let (mut patched, dim_hits) = replace_1024_tokens(line, dimension);
        result.dimension_rewrites += dim_hits;
        for fmt in ["A8R8G8B8", "G8R8"] {
            let hits = patched.matches(fmt).count();
            if hits > 0 {
                patched = patched.replace(fmt, "R32F");
                result.format_rewrites += hits;
            }
        }
        out.push_str(&patched);
    }

    Ok((out, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Retail billboard vertex line (source group `0x40212002`, grass billboard VS).
    const BILLBOARD_RETAIL: &str =
        "Current.texcoord2 = Current.position.xyxy / 1024.0 * 0.5 + 0.5;\n";
    /// Retail blade normal/AO pixel line (`terrainMinSpecPS`/`grassDeferredPS2` family).
    const BLADE_RETAIL: &str = "float2 topDownUV = saturate(In.texcoord<t2>.xy + 1.0/2048.0);\n";
    /// Retail lot/lawn batched-tangent vertex line.
    const BATCHED_RETAIL: &str =
        "float2 topDownUV = Current.position.xy * (1/1024.0 * 0.5) + 0.5;\n";

    fn profile(side_meters: u32, control_rt_side: u32) -> CityDimensionProfile {
        let (eco, physics) = match side_meters {
            4096 => (256, 512),
            _ => (512, 512),
        };
        CityDimensionProfile::new(side_meters, eco, side_meters / 8, physics, control_rt_side)
            .expect("test profile is valid")
    }

    /// `8192 m` city with the shipped `2048`-px declaration, which the policy raises to `4096`.
    fn live_8km() -> CityDimensionProfile {
        profile(8192, 2048)
    }

    #[test]
    fn billboard_uv_divisor_is_the_city_half_side() {
        for (side, divisor, expected_control) in
            [(4096u32, "2048.0", 2048u32), (8192, "4096.0", 4096)]
        {
            let profile = profile(side, 2048);
            let (patched, result) =
                patch_control_map_renderscript(BILLBOARD_RETAIL, &profile).unwrap();
            assert!(
                patched.contains(&format!("position.xyxy / {divisor} * 0.5 + 0.5")),
                "side {side}: {patched}"
            );
            assert_eq!(result.billboard_rewrites, 1);
            assert_eq!(result.side_meters, side);
            assert_eq!(result.control_rt_side, expected_control);
            assert_eq!(result.blade_rewrites, 0);
            assert_eq!(result.second_order_rewrites, 0);
            assert_eq!(result.dimension_rewrites, 0);
            assert_eq!(result.format_rewrites, 0);
        }
    }

    #[test]
    fn blade_half_texel_nudge_denominator_is_the_city_side() {
        for (side, denominator) in [(4096u32, "4096.0"), (8192, "8192.0")] {
            let profile = profile(side, 2048);
            let (patched, result) = patch_control_map_renderscript(BLADE_RETAIL, &profile).unwrap();
            assert!(
                patched.contains(&format!("In.texcoord<t2>.xy + 1.0/{denominator}")),
                "side {side}: {patched}"
            );
            assert_eq!(result.blade_rewrites, 1);
            assert_eq!(result.billboard_rewrites, 0);
            assert_eq!(result.dimension_rewrites, 0);
        }
    }

    #[test]
    fn batched_tangent_uv_is_scaled_as_a_second_order_consumer() {
        let (patched, result) =
            patch_control_map_renderscript(BATCHED_RETAIL, &live_8km()).unwrap();
        assert!(
            patched.contains("Current.position.xy * (1/4096.0 * 0.5) + 0.5"),
            "{patched}"
        );
        assert_eq!(result.second_order_rewrites, 1);
        assert_eq!(result.billboard_rewrites, 0);
        assert_eq!(result.blade_rewrites, 0);
    }

    #[test]
    fn a_billboard_divisor_that_is_not_the_retail_literal_fails_closed() {
        let source = "Current.texcoord2 = Current.position.xyxy / 512.0 * 0.5 + 0.5;\n";
        let error = patch_control_map_renderscript(source, &live_8km()).unwrap_err();
        assert!(error.contains("grass-billboard vertex"), "{error}");
        assert!(
            error.contains("Current.texcoord2 = Current.position.xyxy / 512.0"),
            "the diagnostic names the observed text: {error}"
        );
    }

    #[test]
    fn an_additional_unscaled_world_2048_term_fails_closed() {
        let source = "Current.texcoord2 = Current.position.xyxy / 1024.0 * 0.5 + 0.5 + 2048.0;\n";
        let error = patch_control_map_renderscript(source, &live_8km()).unwrap_err();
        assert!(error.contains("grass-billboard vertex"), "{error}");
        assert!(error.contains("2048.0"), "{error}");
    }

    #[test]
    fn a_blade_offset_that_is_not_the_retail_literal_fails_closed() {
        let source = "float2 topDownUV = saturate(In.texcoord<t2>.xy + 1.0/1024.0);\n";
        let error = patch_control_map_renderscript(source, &live_8km()).unwrap_err();
        assert!(error.contains("grass-blade pixel"), "{error}");
        assert!(error.contains("1.0/1024.0"), "{error}");
    }

    #[test]
    fn a_vanilla_control_map_profile_returns_the_input_unchanged() {
        let source = format!(
            "renderTarget controlMap4 1024 1024 A8R8G8B8 10240\n{BILLBOARD_RETAIL}{BLADE_RETAIL}"
        );
        let (patched, result) =
            patch_control_map_renderscript(&source, &CityDimensionProfile::vanilla()).unwrap();
        assert_eq!(patched, source);
        assert_eq!(result.control_rt_side, 1024);
        assert_eq!(result.dimension_rewrites, 0);
        assert_eq!(result.format_rewrites, 0);
        assert_eq!(result.billboard_rewrites, 0);
        assert_eq!(result.blade_rewrites, 0);
        assert_eq!(result.second_order_rewrites, 0);
    }

    #[test]
    fn reapplying_a_patched_source_fails_closed_instead_of_double_scaling() {
        let (once, _) = patch_control_map_renderscript(BILLBOARD_RETAIL, &live_8km()).unwrap();
        let error = patch_control_map_renderscript(&once, &live_8km()).unwrap_err();
        assert!(error.contains("grass-billboard vertex"), "{error}");
    }

    #[test]
    fn a_source_without_a_world_uv_consumer_is_allowed() {
        let source = "renderTarget controlMap4 1024 1024 A8R8G8B8 10240\n";
        let (patched, result) = patch_control_map_renderscript(source, &live_8km()).unwrap();
        assert_eq!(
            patched, "renderTarget controlMap4 4096 4096 R32F 10240\n",
            "the 2048 declaration is raised to the policy side"
        );
        assert_eq!(result.dimension_rewrites, 2);
        assert_eq!(result.format_rewrites, 1);
        assert_eq!(result.billboard_rewrites, 0);
        assert_eq!(result.blade_rewrites, 0);
        assert_eq!(result.second_order_rewrites, 0);
    }

    #[test]
    fn control_map_token_rule_still_runs_on_a_non_selected_line() {
        let source = format!("renderTarget controlMap4 1024 1024 G8R8\n{BLADE_RETAIL}");
        let (patched, result) = patch_control_map_renderscript(&source, &live_8km()).unwrap();
        assert!(patched.contains("controlMap4 4096 4096 R32F"), "{patched}");
        assert!(patched.contains("1.0/8192.0"), "{patched}");
        assert_eq!(result.dimension_rewrites, 2);
        assert_eq!(result.format_rewrites, 1);
        assert_eq!(result.blade_rewrites, 1);
    }

    /// Retail `roadMaskPS` height-map sampling, hull expansion, `distMeter` and tolerance lines.
    const ROADMASK_RETAIL: &str = "\
float terrainHeight = tex2D(heightMapSampler, worldPosition.xy * flatteningExpansion.zz + flatteningExpansion.ww).x;  \n\
float centerTerrainHeight = tex2D(heightMapSampler, centerPos.xy * flatteningExpansion.zz + flatteningExpansion.ww).x;\n\
float distMeter = flatteningExpansion.x * 8; \n\
const float flattenTolerance = 12.0;  \n\
const float lerpTolerance    = 16.0;  \n\
float distToTerrain = (roadHeight - terrainHeight) * 2048;  \n\
Current.position.xyz += (rightExpansionTangent + forwardExpansionTangent) * flatteningExpansion.x;\n";

    /// The 8 km `roadMaskPS` must sample the height map with the 8192 m UV scale/offset
    /// instead of the engine's runtime `flatteningExpansion` global; the metre constants stay.
    #[test]
    fn roadmask_flattening_uv_is_retargeted_to_the_city_side() {
        let (vanilla, vanilla_result) =
            patch_control_map_renderscript(ROADMASK_RETAIL, &CityDimensionProfile::vanilla())
                .unwrap();
        assert_eq!(vanilla, ROADMASK_RETAIL);
        assert_eq!(vanilla_result.flattening_rewrites, 0);

        let (patched, result) =
            patch_control_map_renderscript(ROADMASK_RETAIL, &live_8km()).unwrap();
        assert_eq!(result.flattening_rewrites, 2);
        assert!(
            patched.contains("worldPosition.xy * (1.0 / 8192.0) + (0.5)"),
            "{patched}"
        );
        assert!(
            patched.contains("centerPos.xy * (1.0 / 8192.0) + (0.5)"),
            "{patched}"
        );
        for unchanged in [
            "float distMeter = flatteningExpansion.x * 8;",
            "const float flattenTolerance = 12.0;",
            "const float lerpTolerance    = 16.0;",
            "float distToTerrain = (roadHeight - terrainHeight) * 2048;",
            "rightExpansionTangent + forwardExpansionTangent) * flatteningExpansion.x;",
        ] {
            assert!(
                patched.contains(unchanged),
                "changed `{unchanged}`:\n{patched}"
            );
        }
        assert!(!patched.contains("flatteningExpansion.zz"));
        assert!(!patched.contains("flatteningExpansion.ww"));

        let (patched_4k, result_4k) =
            patch_control_map_renderscript(ROADMASK_RETAIL, &profile(4096, 2048)).unwrap();
        assert_eq!(result_4k.flattening_rewrites, 2);
        assert!(patched_4k.contains("worldPosition.xy * (1.0 / 4096.0) + (0.5)"));
    }

    /// A UV revision that carries only one of the pair must fail closed, not half-retarget.
    #[test]
    fn roadmask_flattening_partial_uv_line_fails_closed() {
        let source = "float terrainHeight = tex2D(heightMapSampler, worldPosition.xy * flatteningExpansion.zz).x;\n";
        let error = patch_control_map_renderscript(source, &live_8km()).unwrap_err();
        assert!(error.contains("flatteningExpansion UV"), "{error}");
    }

    /// Disabling the roadMask/grass families keeps each retail line byte-identical
    /// (zero rewrites) while the same source still retargets with every family enabled.
    #[test]
    fn layer_probe_disabled_families_leave_retail_renderscript_lines_unchanged() {
        let profile = live_8km();
        let control_rt_side = profile.layer_resolutions().control_rt_side;
        let source = format!("{ROADMASK_RETAIL}{BILLBOARD_RETAIL}{BLADE_RETAIL}{BATCHED_RETAIL}");

        let disabled = super::super::layer_probe::mask_of(&[
            super::super::layer_probe::LayerFamily::RoadmaskUv,
            super::super::layer_probe::LayerFamily::GrassBillboardUv,
            super::super::layer_probe::LayerFamily::GrassBladeUv,
            super::super::layer_probe::LayerFamily::BatchedTangentUv,
        ]);
        let (unchanged, result) =
            patch_control_map_renderscript_with(&source, &profile, control_rt_side, |family| {
                super::super::layer_probe::disabled_in(disabled, family)
            })
            .unwrap();
        assert_eq!(
            unchanged, source,
            "disabled families must keep every retail line"
        );
        assert_eq!(result.flattening_rewrites, 0);
        assert_eq!(result.billboard_rewrites, 0);
        assert_eq!(result.blade_rewrites, 0);
        assert_eq!(result.second_order_rewrites, 0);

        let (patched, enabled) =
            patch_control_map_renderscript_with(&source, &profile, control_rt_side, |_| false)
                .unwrap();
        assert_ne!(patched, source);
        assert_eq!(enabled.flattening_rewrites, 2);
        assert_eq!(enabled.billboard_rewrites, 1);
        assert_eq!(enabled.blade_rewrites, 1);
        assert_eq!(enabled.second_order_rewrites, 1);
    }
}
