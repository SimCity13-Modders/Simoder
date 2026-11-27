#![forbid(unsafe_code)]

//! OpenSCP-aligned stylesheet sanitization, `-moz-linear-gradient` conversion,
//! `autogen*` class filtering, and asset URL rewriting/inlining for `SimCityData/*.package`.

use std::collections::HashSet;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// Verified original authoring stylesheet instance IDs in `SimCityData` load order.
pub const COMPATIBILITY_BASE_STYLE_IDS: [u32; 8] = [
    0x9231_9616,
    0x4096_9046,
    0x8145_AF53,
    0xD743_498E,
    0x0292_AFE2,
    0x14D9_7BD3,
    0x06DE_C864,
    0xCD6D_D755,
];

/// Full 10-stylesheet HUD cascade order verified by OpenSCP (`styles.ts` / `styles.test.ts`).
pub const COMPATIBILITY_HUD_STYLE_IDS: [u32; 10] = [
    0x9231_9616,
    0x4096_9046,
    0x24E5_82BA,
    0x7F44_F9EE,
    0x8145_AF53,
    0x06DE_C864,
    0xCD6D_D755,
    0x0292_AFE2,
    0xD743_498E,
    0x14D9_7BD3,
];

/// Curated autogen 9-slice families retained in the compact Launcher fallback bundle.
pub const LAUNCHER_ACTIVE_AUTOGEN_CLASSES: &[&str] = &[
    "btn-genericNormal",
    "btn-genericRollover",
    "btn-genericDown",
    "btn-genericDisabled",
    "btn-generic-toggleNormal",
    "btn-generic-toggleRollover",
    "btn-generic-toggleDown",
    "btn-generic-toggleDisabled",
    "btn-generic-toggleSelectedNormal",
    "btn-generic-toggleSelectedRollover",
    "btn-generic-toggleSelectedDown",
    "btn-generic-toggleSelectedDisabled",
    "window",
    "rlvr-window",
    "popup_white_glass_style",
];

/// Minimal clean-room fallback rules ONLY for the 3 HUD button/capsule families absent
/// from exported `.package` stylesheets (matching OpenSCP `compatibility.css`).
pub const COMPATIBILITY_FALLBACK_CSS: &str = r#"
.HUDMenuButton{border-radius:100px;background:-webkit-gradient(linear,left top,left bottom,from(rgba(255,255,255,1)),to(rgba(228,228,228,1)));background:linear-gradient(180deg,rgba(255,255,255,1) 0%,rgba(228,228,228,1) 100%);-webkit-box-shadow:0 1px 2px rgba(0,0,0,0.35);box-shadow:0 1px 2px rgba(0,0,0,0.35);color:#354e64;}
.HUDMenuButtonHover{border-radius:100px;background:-webkit-gradient(linear,left top,left bottom,from(rgba(255,255,255,1)),to(rgba(214,235,250,1)));background:linear-gradient(180deg,rgba(255,255,255,1) 0%,rgba(214,235,250,1) 100%);-webkit-box-shadow:0 1px 3px rgba(0,0,0,0.45);box-shadow:0 1px 3px rgba(0,0,0,0.45);color:#174a7a;}
.HUDMenuButtonSelect{border-radius:100px;background:-webkit-gradient(linear,left top,left bottom,from(rgba(92,180,240,1)),to(rgba(17,161,224,1)));background:linear-gradient(180deg,rgba(92,180,240,1) 0%,rgba(17,161,224,1) 100%);-webkit-box-shadow:0 1px 2px rgba(0,0,0,0.35);box-shadow:0 1px 2px rgba(0,0,0,0.35);color:#ffffff;}
.HUDMenuButtonSelectHover,.HUDMenuButtonSelectSelected{border-radius:100px;background:-webkit-gradient(linear,left top,left bottom,from(rgba(120,200,250,1)),to(rgba(30,175,238,1)));background:linear-gradient(180deg,rgba(120,200,250,1) 0%,rgba(30,175,238,1) 100%);color:#ffffff;}
.HUDMenuButtonRtSquareRed{border-radius:50%;background:-webkit-gradient(linear,left top,left bottom,from(rgba(214,34,34,1)),color-stop(0.48,rgba(186,20,20,1)),to(rgba(146,8,8,1)));background:linear-gradient(180deg,rgba(214,34,34,1) 0%,rgba(186,20,20,1) 48%,rgba(146,8,8,1) 100%);-webkit-box-shadow:0 1px 2px rgba(0,0,0,0.35);box-shadow:0 1px 2px rgba(0,0,0,0.35);color:#ffffff;}
.Tab_Btm_Normal_Rounded{border-radius:16px;background:-webkit-gradient(linear,left top,left bottom,from(rgba(250,250,250,1)),to(rgba(226,226,226,1)));background:linear-gradient(180deg,rgba(250,250,250,1) 0%,rgba(226,226,226,1) 100%);-webkit-box-shadow:0 1px 2px rgba(0,0,0,0.12);box-shadow:0 1px 2px rgba(0,0,0,0.12);color:#354e64;}
.Tab_Btm_Over_Rounded{border-radius:16px;background:-webkit-gradient(linear,left top,left bottom,from(rgba(255,255,255,1)),to(rgba(232,244,252,1)));background:linear-gradient(180deg,rgba(255,255,255,1) 0%,rgba(232,244,252,1) 100%);color:#174a7a;}
.Tab_Btm_On_Rounded{border-radius:16px;background:-webkit-gradient(linear,left top,left bottom,from(rgba(92,180,240,1)),to(rgba(17,161,224,1)));background:linear-gradient(180deg,rgba(92,180,240,1) 0%,rgba(17,161,224,1) 100%);color:#ffffff;}
.Tab_Btm_On_Over_Rounded{border-radius:16px;background:-webkit-gradient(linear,left top,left bottom,from(rgba(120,200,250,1)),to(rgba(30,175,238,1)));background:linear-gradient(180deg,rgba(120,200,250,1) 0%,rgba(30,175,238,1) 100%);color:#ffffff;}
.Tab_Btm_Off_Rounded{border-radius:16px;background:-webkit-gradient(linear,left top,left bottom,from(rgba(190,190,190,1)),to(rgba(160,160,160,1)));background:linear-gradient(180deg,rgba(190,190,190,1) 0%,rgba(160,160,160,1) 100%);color:#5a6774;}
"#;

/// Detect a display filename for an installed CSS resource from its header comment or `.autogen*` class.
pub fn detect_stylesheet_name(instance: u32, raw_css: &str) -> String {
    let mut end = raw_css.len().min(512);
    while end > 0 && !raw_css.is_char_boundary(end) {
        end -= 1;
    }
    let header = &raw_css[..end];
    for tok in header.split(|c: char| {
        c.is_whitespace() || matches!(c, '*' | '/' | '\r' | '\n' | '{' | '}')
    }) {
        if tok.to_ascii_lowercase().ends_with(".css") && tok.len() > 4 {
            return tok.trim_end_matches(',').to_string();
        }
        if tok.starts_with(".autogen")
            && tok
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
        {
            return format!("{}.css", tok.trim_start_matches('.'));
        }
    }
    format!("{instance:08X}.css")
}

/// Strip CSS comments and remove malformed `\border:...;` authoring lines.
pub fn sanitize_stylesheet_text(raw_css: &str) -> String {
    let mut no_comments = String::with_capacity(raw_css.len());
    let mut cursor = 0usize;
    while let Some(rel_start) = raw_css[cursor..].find("/*") {
        let start = cursor + rel_start;
        no_comments.push_str(&raw_css[cursor..start]);
        if let Some(rel_end) = raw_css[start + 2..].find("*/") {
            cursor = start + 2 + rel_end + 2;
        } else {
            cursor = raw_css.len();
            break;
        }
    }
    no_comments.push_str(&raw_css[cursor..]);

    let mut out = String::with_capacity(no_comments.len());
    for line in no_comments.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("\\border") || trimmed.starts_with("\\\\border") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn extract_trailing_deg(dir_raw: &str) -> Option<&str> {
    let last = dir_raw.split_whitespace().last()?;
    let num = last
        .strip_suffix("deg")
        .or_else(|| last.strip_suffix("DEG"))?;
    let num_unsigned = num.strip_prefix('-').unwrap_or(num);
    if !num_unsigned.is_empty()
        && num_unsigned
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.')
    {
        Some(last)
    } else {
        None
    }
}

/// Convert legacy `-moz-linear-gradient(...)` rules to standard `linear-gradient(...)`
/// for modern WebView2 rendering while preserving `-webkit-gradient(...)`.
pub fn compatibility_hud_gradients(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let lower = css.to_ascii_lowercase();
    let needle = "-moz-linear-gradient(";
    let mut cursor = 0usize;

    while let Some(rel_idx) = lower[cursor..].find(needle) {
        let start = cursor + rel_idx;
        out.push_str(&css[cursor..start]);
        let args_start = start + needle.len();
        let bytes = css.as_bytes();
        let mut depth = 1usize;
        let mut end = args_start;
        let mut first_comma: Option<usize> = None;

        while end < bytes.len() && depth > 0 {
            match bytes[end] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                b',' if depth == 1 && first_comma.is_none() => first_comma = Some(end),
                _ => {}
            }
            if depth > 0 {
                end += 1;
            }
        }

        if depth == 0
            && let Some(comma) = first_comma
        {
            let dir_raw = css[args_start..comma].trim();
            let dir = extract_trailing_deg(dir_raw).unwrap_or("180deg");
            let stops: String = css[comma + 1..end]
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            out.push_str("linear-gradient(");
            out.push_str(dir);
            out.push_str(", ");
            out.push_str(&stops);
            out.push(')');
            cursor = end + 1;
        } else {
            out.push_str(&css[start..args_start]);
            cursor = args_start;
        }
    }
    out.push_str(&css[cursor..]);
    out
}

/// Retain flat `autogen*` CSS rules whose selector references any active class name.
pub fn active_autogen_styles(css: &str, active_classes: &HashSet<&str>) -> String {
    let cleaned = sanitize_stylesheet_text(css);
    let mut out = String::new();
    let mut cursor = 0usize;
    while let Some(rel_open) = cleaned[cursor..].find('{') {
        let open = cursor + rel_open;
        let Some(rel_close) = cleaned[open + 1..].find('}') else {
            break;
        };
        let close = open + 1 + rel_close;
        let selector = cleaned[cursor..open].trim();
        let body = cleaned[open + 1..close].trim();
        cursor = close + 1;
        if selector.is_empty() || selector.starts_with('@') || body.contains('{') {
            continue;
        }
        let matches = selector.split('.').skip(1).any(|seg| {
            let cls_end = seg
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .unwrap_or(seg.len());
            cls_end > 0 && active_classes.contains(&seg[..cls_end])
        });
        if matches {
            out.push_str(selector);
            out.push('{');
            out.push_str(body);
            out.push_str("}\n");
        }
    }
    out
}

/// Sanitize a virtual game UI path, rejecting traversal, backslashes, and URL schemes.
pub fn sanitize_virtual_asset_path(reference: &str) -> Option<String> {
    let trimmed = reference.trim();
    if trimmed.is_empty()
        || trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('\0')
        || trimmed.contains('%')
        || trimmed.contains("://")
    {
        return None;
    }
    let stripped = trimmed
        .strip_prefix("/game/asset/")
        .or_else(|| trimmed.strip_prefix("/game-ui/"))
        .unwrap_or(trimmed.trim_start_matches('/'));
    let mut parts = Vec::new();
    for seg in stripped.split('/') {
        if seg == ".." || seg == "." || seg.is_empty() {
            if seg == ".." {
                return None;
            }
            continue;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn transform_css_urls(css: &str, mut rewrite: impl FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(css.len());
    let lower = css.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find("url(") {
        let start = cursor + rel;
        out.push_str(&css[cursor..start]);
        let inner_start = start + 4;
        let Some(close_rel) = css[inner_start..].find(')') else {
            out.push_str(&css[start..]);
            return out;
        };
        let raw_arg = css[inner_start..inner_start + close_rel]
            .trim()
            .trim_matches(|c| c == '"' || c == '\'');
        if raw_arg.starts_with("data:") || raw_arg.starts_with("/game/asset/") {
            out.push_str(&css[start..inner_start + close_rel + 1]);
        } else {
            let candidate = raw_arg.strip_prefix("../").unwrap_or(raw_arg);
            if let Some(clean) = sanitize_virtual_asset_path(candidate)
                && let Some(replacement) = rewrite(&clean)
            {
                out.push_str("url(\"");
                out.push_str(&replacement);
                out.push_str("\")");
            } else {
                out.push_str("url(\"about:blank\")");
            }
        }
        cursor = inner_start + close_rel + 1;
    }
    out.push_str(&css[cursor..]);
    out
}

/// Rewrite relative `url(...)` references inside game CSS to `/game/asset/<path>`.
pub fn rewrite_css_asset_urls(css: &str) -> String {
    transform_css_urls(css, |clean| Some(format!("/game/asset/{clean}")))
}

/// Inline relative `url(...)` references as `data:<mime>;base64,...` URIs for Launcher `EAWebKit`.
pub fn inline_css_asset_data_urls(
    css: &str,
    resolve_fn: impl Fn(&str) -> Option<(&'static str, Vec<u8>)>,
) -> String {
    transform_css_urls(css, |clean| {
        let (mime, bytes) = resolve_fn(clean)?;
        let encoded = STANDARD.encode(bytes);
        Some(format!("data:{mime};base64,{encoded}"))
    })
}

