#![forbid(unsafe_code)]

//! Per-`environment` `0x0469A3F7` RenderScript patching for `controlMap*` render targets.
//!
//! Vanilla SimCity cities render `controlMap*` targets at `1024×1024`. Expanded cities
//! (`4096 m`..`32 768 m`) require `2048×2048` or `4096×4096` render-target dimensions and
//! `float32` (`R32F` / `A32B32G32R32F`) precision to prevent terrain height quantization and
//! wraparound artifacts.

use serde::{Deserialize, Serialize};

/// Canonical TGI instance ID of the retail `TerrainRenderScript` (`0x0469A3F7`).
pub const TERRAIN_RENDERSCRIPT_INSTANCE_ID: u32 = 0x0469_A3F7;

/// Summary of RenderScript `controlMap*` patches applied for a custom environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderScriptPatchResult {
    /// Target `controlMap*` edge resolution applied (`1024`, `2048`, or `4096`).
    pub control_rt_side: u32,
    /// Number of dimension tokens (`1024`) rewritten to `control_rt_side`.
    pub dimension_rewrites: usize,
    /// Number of `RG8` / `A8R8G8B8` format tokens upgraded to `float32` (`R32F`).
    pub format_rewrites: usize,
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

/// Patch a text/UTF-8 `0x0469A3F7` RenderScript buffer for `control_rt_side` (`2048` or `4096`).
///
/// Vanilla `1024` requests return the input unchanged with zero rewrites.
pub fn patch_control_map_renderscript(
    source: &str,
    control_rt_side: u32,
) -> Result<(String, RenderScriptPatchResult), String> {
    if !(1024..=4096).contains(&control_rt_side) || !control_rt_side.is_power_of_two() {
        return Err(format!(
            "invalid control_rt_side {control_rt_side}; expected 1024, 2048, or 4096"
        ));
    }
    if control_rt_side == 1024 {
        return Ok((
            source.to_string(),
            RenderScriptPatchResult {
                control_rt_side,
                dimension_rewrites: 0,
                format_rewrites: 0,
            },
        ));
    }

    let target_dim = control_rt_side.to_string();
    let mut dimension_rewrites = 0usize;
    let mut format_rewrites = 0usize;
    let mut out = String::with_capacity(source.len() + 64);

    for line in source.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        let is_control_rt = lower.contains("controlmap") || lower.contains("combinedcontourmap");
        if !is_control_rt {
            out.push_str(line);
            continue;
        }

        let (mut patched, dim_hits) = replace_1024_tokens(line, &target_dim);
        dimension_rewrites += dim_hits;
        for fmt in ["A8R8G8B8", "G8R8"] {
            let hits = patched.matches(fmt).count();
            if hits > 0 {
                patched = patched.replace(fmt, "R32F");
                format_rewrites += hits;
            }
        }
        out.push_str(&patched);
    }

    Ok((
        out,
        RenderScriptPatchResult {
            control_rt_side,
            dimension_rewrites,
            format_rewrites,
        },
    ))
}
