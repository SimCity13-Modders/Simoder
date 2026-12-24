#![forbid(unsafe_code)]

//! Region-map city icon scaling for custom Schema 4 templates.
//!
//! The launcher region map (`IsometricMapController`, `67771F5C:40464200:696447EA`) paints the
//! region artwork and then draws every city marker with the retail `map-icon-city-*` artwork
//! (100x64 displayed) and every Great Works marker with `map-icon-greatworks` (50x50). That retail
//! size is the vanilla 2048 m city in a 16384 m region (ADR-0004:
//! `city.widthMeters / region.widthMeters` = 0.125); a custom region's markers must instead follow
//! the city's real footprint fraction of the region.
//!
//! This module owns the sizing rule and the ES5 fragment installed by the claim overlay. The
//! controller class is closure-local in the launcher script, so the fragment wraps the accessible
//! static factory `simcity.cMyGamesUIHandler.DrawRegionMap` and patches only map instances whose
//! template name has a footprint row (`CreateCityIcon`):
//!
//! - a marker whose width and height footprints are both at or below the vanilla
//!   `0.125` fraction (2 km in a 16 km region) keeps the retail `100x64` marker untouched
//!   (retail art, full opacity, no hover or selection behaviour), as decided by the Product Owner;
//! - otherwise (either axis above `0.125`) every footprint row gives the city's real width and
//!   height fractions of the region (`city.widthMeters / region.widthMeters`,
//!   `city.heightMeters / region.heightMeters`); the marker target is
//!   `round(mTargetWidth * widthFraction)` by `round(mTargetHeight * heightFraction)`, per axis,
//!   with no retail anchor or floor on those axes: an 8 km city in an 8 km region covers 100% of
//!   the `1000x562` map target (`1000x562`), in a 16 km region 50% (`500x281`), in a 32 km
//!   region 25% (`250x141`); a 2 km city in an 8 km region (25%) is `250x141`; a mixed
//!   `0.125 x 0.5` footprint is `125x281`. The effective target is `mTargetWidth`/`mTargetHeight`,
//!   falling back to `mIsoTemplateWidth`/`mIsoTemplateHeight` (1280x720) when the map target is
//!   missing;
//! - a zero footprint on either axis (or no positive effective target) also keeps the retail
//!   `100x64` marker and does not apply custom art, opacity or selection behaviour;
//! - retail templates (no footprint row) are never patched.
//!
//! For a region-filling icon (`fraction >= 1.0` on both axes) the image is shifted down by the
//! launcher plate transform offset (`-Math.floor(-25 * mTargetHeight / 720)`), so the filled map
//! target aligns with the `IsometricMap` image rather than sitting 20 px above it at the usual
//! 562 px map height. Partial-footprint markers stay on the retail plate anchor (the transformer
//! `T0,-25*(H/720)` position shared by the plate, avatar, name and zoom slice).
//!
//! Retail templates are never patched or redrawn: without a footprint row the adapter returns
//! before touching the map. Custom-template maps redraw city markers only: the redraw temporarily
//! disables `CreateGreatworkIcon` around `DrawCityIcons`, so existing Great Works cylinder images
//! and names stay in place and are not duplicated. Footprints are stored on
//! `simcity.__simoderMapIconFootprints`; a later overlay evaluation with changed extents updates
//! that object and redraws already-patched custom maps, so the first evaluation's closures do not
//! pin stale sizes. An unchanged template/footprint/art signature on a later evaluation keeps the
//! existing marker set (no remove/redraw), so the overlay's periodic re-evaluation cannot blink the
//! icons or re-run the draw.
//!
//! Great Works cylinder icons (`map-icon-greatworks`) remain at their retail size.
//!
//! For scaled custom markers (either axis above the vanilla 0.125 threshold) the adapter does not
//! stretch the 140x90 retail rasters: it points the hidden marker image at host-owned
//! high-resolution PNG resources mounted with the custom region packages ([`super::map_icon_art`]):
//!
//! - claimed marker, city extent above 4096 m (`8k`/large) -> `simoder-map-icon-city-claimed-8k`
//!   (dense 45-block artwork);
//! - claimed marker, city extent up to 4096 m (`4x4`) -> `simoder-map-icon-city-claimed-4x4`
//!   (compact 21-block artwork);
//! - unclaimed marker (`map-icon-city-new`) -> `simoder-map-icon-city-new-upscaled`
//!   (high-resolution vanilla-style empty plate).
//!
//! The stock source is recognised only on `Graphics/RegionMaps/map-icon-city-claimed.png` or
//! `.../map-icon-city-new.png` (relative, `file:` or `http:` prefix allowed). A mod that points
//! those ids at another image source, including another directory with the same basename, keeps
//! its own image scaled by the same rule. To keep a same-path replacement of the retail artwork,
//! set `simcity.__simoderMapIconArt = false` before the map is drawn. `map-icon-city-abandoned` (the
//! other state `DrawCityIcons` selects) keeps retail artwork; `map-icon-city-broken` is listed in
//! `kMapIcons` but never selected by `DrawCityIcons`. The `src`, width and height of the hidden `<img>` are restored after
//! each marker draw.
//!
//! Custom artwork is translucent at rest so the city terrain stays visible underneath: the image
//! starts at [`CUSTOM_ICON_IDLE_OPACITY`] and, while the city marker set is hovered, its opacity
//! lerps linearly to [`CUSTOM_ICON_HOVER_OPACITY`] over [`CUSTOM_ICON_OPACITY_LERP_MS`]; leaving
//! the marker lerps back to idle. Only markers that actually receive the host-owned
//! `simoder-map-icon-*` artwork are affected; retail, abandoned, Great Works, mod-supplied and
//! fallback markers keep their original opacity and hover behaviour.
//!
//! Selecting a city (the launcher draws its `<template>_<uid>_Zoom` city picture) hides the
//! selected city's custom-art marker icon completely (opacity [`CUSTOM_ICON_SELECTED_OPACITY`])
//! and enlarges that zoom slice to the marker's footprint target, centred on the selected city
//! (including the full-region alignment offset), so only the city isometric projection remains
//! visible. The zoom geometry is computed from the image's captured original rect (never from the
//! previously styled rect), so repeated overlay re-evaluations keep a stable position instead of
//! accumulating the alignment offset each cycle. Leaving the selection (`HideZoomSlice`, e.g. clicking the terrain/zoom) restores the
//! marker to [`CUSTOM_ICON_IDLE_OPACITY`]; selecting another city restores the previous marker and
//! hides the new one. Retail/fallback/mod/opt-out markers keep the retail zoom slice size and
//! never hide.

use serde_json::{Map, Value, json};

use super::claim_ratings::ClaimTemplateRecord;
use super::map_icon_art::{CLAIMED_4X4_RESOURCE, CLAIMED_8K_RESOURCE, NEW_UPSCALED_RESOURCE};

/// Vanilla footprint threshold (retail 2048 m city in a 16384 m region): a marker whose width
/// and height footprints are both at or below this value keeps the retail `100x64` marker
/// as decided by the Product Owner; above it the marker is scaled proportionally to the real footprint.
pub const VANILLA_CITY_FOOTPRINT_FRACTION: f64 = 0.125;

/// Largest city extent (metres) that uses the compact `4x4` claimed icon; larger cities use the
/// dense `8k` artwork. 4096 m covers the 4 km and 2 km city classes; 8192 m and above are dense.
pub const COMPACT_CITY_ICON_MAX_EXTENT_METERS: u32 = 4096;

/// Idle opacity of a custom map-icon image (0.45 = 45% visible, 55% transparent) so the city
/// terrain remains visible beneath the marker.
pub const CUSTOM_ICON_IDLE_OPACITY: f64 = 0.45;

/// Hover opacity of a custom map-icon image (88% visible, inside the requested 85-90% range).
pub const CUSTOM_ICON_HOVER_OPACITY: f64 = 0.88;

/// Linear duration (milliseconds) of the idle <-> hover opacity lerp on a custom map icon.
pub const CUSTOM_ICON_OPACITY_LERP_MS: u32 = 180;

/// Opacity of a selected custom map-icon image (hidden; the selected city's isometric zoom slice
/// replaces the marker).
pub const CUSTOM_ICON_SELECTED_OPACITY: f64 = 0.0;

/// Footprint fractions (`city extent / region extent`) for one city, clamped to `0..=1`.
///
/// `width_meters`/`height_meters` are the city extents and `region_width_meters`/
/// `region_height_meters` the region extents from the validated Schema 4 source. A zero region
/// extent cannot occur after validation and yields `0.0` (the launcher then keeps the retail
/// marker size rather than dividing by zero).
pub fn city_footprint(
    width_meters: u32,
    height_meters: u32,
    region_width_meters: u32,
    region_height_meters: u32,
) -> (f64, f64) {
    fn fraction(extent: u32, region: u32) -> f64 {
        if region == 0 {
            0.0
        } else {
            (f64::from(extent) / f64::from(region)).clamp(0.0, 1.0)
        }
    }
    (
        fraction(width_meters, region_width_meters),
        fraction(height_meters, region_height_meters),
    )
}

/// Select the claimed-marker artwork variant from the city's larger extent: `1` for the compact
/// 4x4 artwork up to [`COMPACT_CITY_ICON_MAX_EXTENT_METERS`], `0` for the dense 8 km artwork.
pub fn city_icon_variant(extent_meters: u32) -> u8 {
    if extent_meters > 0 && extent_meters <= COMPACT_CITY_ICON_MAX_EXTENT_METERS {
        1
    } else {
        0
    }
}

/// Build the `{template: {uid: [widthFraction, heightFraction, variant]}}` JSON payload.
///
/// Non-finite or out-of-range fractions are sanitized to `0.0`/`0..=1` so a malformed source row
/// can only fall back to the retail size, never to an unbounded icon. `variant` is `1` for the
/// compact 4x4 claimed artwork and `0` for the dense 8 km artwork.
pub fn footprints_json(templates: &[ClaimTemplateRecord]) -> Value {
    let mut out = Map::new();
    for template in templates {
        let mut cities = Map::new();
        for city in &template.cities {
            cities.insert(
                city.city_uid.to_string(),
                json!([
                    sanitize_fraction(city.icon_width_fraction),
                    sanitize_fraction(city.icon_height_fraction),
                    city_icon_variant(city.city_extent_meters),
                ]),
            );
        }
        if !cities.is_empty() {
            out.insert(template.template.clone(), Value::Object(cities));
        }
    }
    Value::Object(out)
}

/// ES5 statements defining `simoderIconFootprints`, `simoderIconArt`, `simoderIconArtAvailable`,
/// `simoderIconIdleOpacity`, `simoderIconHoverOpacity`, `simoderIconSelectedOpacity`,
/// `simoderIconOpacityLerpMs`, `simoderIconTarget`, `simoderIconScaleNeeded`, `simoderIconArtPath`, `simoderIconImage`,
/// `simoderIconFade`, `simoderBindIconHover`, `simoderIconFind`, `simoderIconRestore`,
/// `simoderIconSelect`, `simoderStyleZoom`, `simoderMapIconScale` and
/// `simoderInstallMapIconScale(g)`.
///
/// The claim overlay embeds this fragment inside its ES5 function and calls
/// `simoderInstallMapIconScale(simcity)` after merging the registry rows. The fragment is
/// idempotent (`DrawRegionMap.__simoderMapIconScale` and `map.__simoderMapIconScale`), updates
/// `simcity.__simoderMapIconFootprints` on re-evaluation and redraws already-patched custom maps,
/// and does not throw when the factory, a template row, a city uid, the hidden image element or
/// the effective map target is missing/non-positive; those cases, a zero footprint on either
/// axis and a footprint at or below [`VANILLA_CITY_FOOTPRINT_FRACTION`] on both axes keep the
/// retail 100x64 marker.
///
/// [`install_script`] advertises the mounted host icon overlay; [`install_script_with_art`] takes
/// the bridge's availability flag so a failed host-overlay mount falls back to retail art instead
/// of pointing markers at missing resources.
pub fn install_script(templates: &[ClaimTemplateRecord]) -> String {
    install_script_with_art(templates, true)
}

/// Same fragment with the host icon overlay availability supplied explicitly (`false` keeps the
/// retail artwork scaled by the footprint rule).
pub fn install_script_with_art(templates: &[ClaimTemplateRecord], art_available: bool) -> String {
    let footprints = script_json(&footprints_json(templates));
    let art_available = if art_available { "true" } else { "false" };
    let vanilla = VANILLA_CITY_FOOTPRINT_FRACTION.to_string();
    let template = concat!(
        r#"var simoderIconFootprints=__FOOTPRINTS__;"#,
        r#"var simoderIconArt={claimed8k:"__ART_8K__",claimed4x4:"__ART_4X4__",newUpscaled:"__ART_NEW__"};var simoderIconArtAvailable=__ART_AVAILABLE__;"#,
        r#"var simoderIconIdleOpacity=__IDLE_OPACITY__,simoderIconHoverOpacity=__HOVER_OPACITY__,simoderIconSelectedOpacity=__SELECTED_OPACITY__,simoderIconOpacityLerpMs=__OPACITY_LERP_MS__;"#,
        r#"var simoderIconTarget=function(frac,target){"#,
        r#"if(typeof frac!=="number"||!isFinite(frac)||frac<=0||!(target>0))return 0;"#,
        r#"if(frac>1)frac=1;var v=Math.round(target*frac);return v>0?v:1;};"#,
        r#"var simoderIconScaleNeeded=function(fp){"#,
        r#"return !!(fp&&((fp[0]>__VANILLA__)||(fp[1]>__VANILLA__)));};"#,
        r#"var simoderIconArtPath=function(name,fp,os){try{"#,
        r#"var base="",art="";"#,
        r#"if(name==="map-icon-city-claimed"){base="map-icon-city-claimed";art=(fp&&fp[2]===1)?simoderIconArt.claimed4x4:simoderIconArt.claimed8k;}"#,
        r#"else if(name==="map-icon-city-new"){base="map-icon-city-new";art=simoderIconArt.newUpscaled;}"#,
        r#"else return "";"#,
        r#"if(!art)return "";"#,
        r#"if(os){var s=String(os).replace(/\\/g,"/"),low=s.toLowerCase(),rel="graphics/regionmaps/"+base+".png";var p=low.indexOf(rel);if(p<0||(p>0&&low.charAt(p-1)!=="/"))return "";var e=p+rel.length;if(e<low.length&&low.charAt(e)!=="?"&&low.charAt(e)!==String.fromCharCode(35))return "";var n=(base+".png").length;return String(os).slice(0,p+rel.length-n)+art+".png"+String(os).slice(e);}"#,
        r#"return "Graphics/RegionMaps/"+art+".png";"#,
        r#"}catch(ignore){return "";}};"#,
        r#"var simoderIconImage=function(out){try{if(!out)return null;if(out[0]&&out[0].type==="image")return out[0];for(var i=0;i<out.length;i++){if(out[i]&&out[i].type==="image")return out[i];}}catch(ignore){}return null;};"#,
        r#"var simoderIconFade=function(img,to,dur){try{if(!img)return;if(typeof img.stop==="function")img.stop();if(dur>0&&typeof img.animate==="function"){try{img.animate({opacity:to},dur,"linear");return;}catch(ignore){}}if(typeof img.attr==="function")img.attr("opacity",to);}catch(ignore){}};"#,
        r#"var simoderBindIconHover=function(out,img){try{if(!out||!img)return;var over=function(){simoderIconFade(img,out.__simoderSelected?simoderIconSelectedOpacity:simoderIconHoverOpacity,simoderIconOpacityLerpMs);};var away=function(){simoderIconFade(img,out.__simoderSelected?simoderIconSelectedOpacity:simoderIconIdleOpacity,simoderIconOpacityLerpMs);};if(typeof out.mouseover==="function")out.mouseover(over);else if(typeof img.mouseover==="function")img.mouseover(over);if(typeof out.mouseout==="function")out.mouseout(away);else if(typeof img.mouseout==="function")img.mouseout(away);}catch(ignore){}};"#,
        r#"var simoderIconFind=function(map,uid){try{var all=map&&map.__simoderCityIcons;if(!all||uid===undefined||uid===null)return null;return all[String(uid)]||null;}catch(ignore){return null;}};"#,
        r#"var simoderIconRestore=function(map){try{var e=map&&map.__simoderSelectedIcon;if(!e)return;map.__simoderSelectedIcon=null;if(e.set)e.set.__simoderSelected=false;if(e.img)simoderIconFade(e.img,simoderIconIdleOpacity,simoderIconOpacityLerpMs);}catch(ignore){}};"#,
        r#"var simoderIconSelect=function(map,uid){try{var cur=map&&map.__simoderSelectedIcon;if(cur&&String(cur.uid)!==String(uid))simoderIconRestore(map);var e=simoderIconFind(map,uid);if(!e||!e.art||!e.img||!e.set)return;if(cur===e)return;e.set.__simoderSelected=true;map.__simoderSelectedIcon=e;simoderIconFade(e.img,simoderIconSelectedOpacity,simoderIconOpacityLerpMs);}catch(ignore){}};"#,
        r#"var simoderStyleZoom=function(map,img){try{if(!map||!img)return;var sc=map.mSelectedCity;if(!sc||sc.uid===undefined||sc.uid===null)return;var e=simoderIconFind(map,sc.uid);if(!e||!e.art)return;simoderIconSelect(map,sc.uid);var ow=Number(img.attr("width")),oh=Number(img.attr("height")),ox=Number(img.attr("x")),oy0=Number(img.attr("y"));if(!(ow>0&&oh>0&&e.w>0&&e.h>0))return;var base=img.__simoderZoomBase;if(!base||!isFinite(base.x)||!isFinite(base.y)||!(base.w>0)||!(base.h>0)){base={x:ox,y:oy0,w:ow,h:oh};img.__simoderZoomBase=base;}var nx=base.x+(base.w-e.w)/2,ny=base.y+(base.h-e.h)/2+(e.oy||0);if(!isFinite(nx)||!isFinite(ny))return;img.attr({x:nx,y:ny,width:e.w,height:e.h});}catch(ignore){}};"#,
        r#"var simoderMapIconScale=function(g,map){try{"#,
        r#"if(!map||typeof map.CreateCityIcon!=="function")return;"#,
        r#"var all=g&&g.__simoderMapIconFootprints;if(!all)return;"#,
        r#"var tf=null;try{tf=map.mRegionData&&map.mRegionData.template&&map.mRegionData.template.name;}catch(ignore){}"#,
        r#"if(!tf||!all[tf])return;"#,
        r#"map.__simoderIconFootprints=all;"#,
        r#"if(!map.__simoderMapIconScale){"#,
        r#"var orig=map.CreateCityIcon;"#,
        r#"map.CreateCityIcon=function(name,box,index){"#,
        r#"var fp=null;try{var maps=this.__simoderIconFootprints;var t=this.mRegionData&&this.mRegionData.template&&this.mRegionData.template.name;fp=(t&&maps&&maps[t]&&box)?maps[t][String(box.uid)]:null;}catch(ignore){}"#,
        r#"if(fp){"#,
        r#"var img=document.getElementById(name);"#,
        r#"if(img){"#,
        r#"var tw=this.mTargetWidth||this.mIsoTemplateWidth,th=this.mTargetHeight||this.mIsoTemplateHeight;"#,
        r#"var nw=simoderIconTarget(fp[0],tw),nh=simoderIconTarget(fp[1],th);"#,
        r#"if(nw>0&&nh>0&&simoderIconScaleNeeded(fp)){"#,
        r#"var ow=img.width,oh=img.height,os=img.src,ua="";"#,
        r#"if(simoderIconArtAvailable&&(!g||g.__simoderMapIconArt!==false))ua=simoderIconArtPath(name,fp,os);"#,
        r#"if(ua){try{img.src=ua;}catch(ignore){ua="";}}"#,
        r#"img.width=nw;img.height=nh;"#,
        r#"try{var out=orig.call(this,name,box,index),ic=simoderIconImage(out),oy=0;if(ua&&out&&ic){try{ic.attr("opacity",simoderIconIdleOpacity);}catch(ignore){}simoderBindIconHover(out,ic);}if(fp[0]>=1&&fp[1]>=1){oy=-Math.floor(-25*th/720);if(oy>0&&ic&&typeof ic.attr==="function"){var iy=ic.attr("y");ic.attr("y",(typeof iy==="number"?iy:0)+oy);}}if(out&&box&&box.uid!==undefined&&box.uid!==null&&ic){try{var reg=this.__simoderCityIcons||(this.__simoderCityIcons={});reg[String(box.uid)]={set:out,img:ic,uid:box.uid,w:nw,h:nh,oy:oy,art:!!ua};}catch(ignore){}}return out;}finally{img.width=ow;img.height=oh;if(ua&&os!==undefined){try{img.src=os;}catch(ignore){}}}}"#,
        r#"}}"#,
        r#"return orig.call(this,name,box,index);};"#,
        r#"map.__simoderCityIcons={};map.__simoderSelectedIcon=null;map.__simoderIconSignature=null;var oc=map.CreateCenteredSVGImage;if(typeof oc==="function"){map.CreateCenteredSVGImage=function(name){var im=oc.apply(this,arguments);try{if(typeof name==="string"&&/_Zoom$/.test(name)){if(im&&typeof im.attr==="function"){im.__simoderZoomBase={x:Number(im.attr("x")),y:Number(im.attr("y")),w:Number(im.attr("width")),h:Number(im.attr("height"))};}simoderStyleZoom(this,im);}}catch(ignore){}return im;};}var ohz=map.HideZoomSlice;if(typeof ohz==="function"){map.HideZoomSlice=function(){try{simoderIconRestore(this);}catch(ignore){}return ohz.apply(this,arguments);};}map.__simoderMapIconScale=1;}"#,
        r#"var sig=tf+"|"+JSON.stringify(all[tf])+"|"+(simoderIconArtAvailable?1:0)+"|"+((g&&g.__simoderMapIconArt===false)?0:1);var need=map.__simoderIconSignature!==sig||!map.mCityIcons||!map.mCityIcons.length;if(need&&map.mCityIcons&&map.mCityIcons.length&&typeof map.DrawCityIcons==="function"){map.__simoderCityIcons={};map.__simoderSelectedIcon=null;var i;for(i=0;i<map.mCityIcons.length;i++){try{map.mCityIcons[i].remove();}catch(ignore){}}for(i=0;i<(map.mCityAvatars||[]).length;i++){try{map.mCityAvatars[i].remove();}catch(ignore){}}var gw=map.CreateGreatworkIcon;if(typeof gw==="function")map.CreateGreatworkIcon=function(){};try{map.DrawCityIcons();}finally{if(typeof gw==="function")map.CreateGreatworkIcon=gw;}map.__simoderIconSignature=sig;}try{if(map.mZoomSlice)simoderStyleZoom(map,map.mZoomSlice);}catch(ignore){}"#,
        r#"}catch(ignore){}};"#,
        r#"var simoderInstallMapIconScale=function(g){try{"#,
        r#"if(!g)return;g.__simoderMapIconFootprints=simoderIconFootprints;"#,
        r#"var h=g.cMyGamesUIHandler;"#,
        r#"if(h&&typeof h.DrawRegionMap==="function"&&!h.DrawRegionMap.__simoderMapIconScale){"#,
        r#"var origDraw=h.DrawRegionMap;"#,
        r#"var wrapped=function(){var map=origDraw.apply(this,arguments);simoderMapIconScale(g,map);return map;};"#,
        r#"wrapped.__simoderMapIconScale=1;h.DrawRegionMap=wrapped;}"#,
        r#"var mg=g.gMyGamesUIHandler;"#,
        r#"if(mg){var scan=function(owner){if(!owner)return;try{if(owner.mOverviewMap)simoderMapIconScale(g,owner.mOverviewMap);}catch(ignore){}};scan(mg);try{for(var k in mg){if(mg.hasOwnProperty(k)){var v=mg[k];if(v&&typeof v==="object")scan(v);}}}catch(ignore){}}"#,
        r#"}catch(ignore){}};"#,
    );
    template
        .replace("__VANILLA__", &vanilla)
        .replace("__ART_8K__", CLAIMED_8K_RESOURCE)
        .replace("__ART_4X4__", CLAIMED_4X4_RESOURCE)
        .replace("__ART_NEW__", NEW_UPSCALED_RESOURCE)
        .replace("__ART_AVAILABLE__", art_available)
        .replace("__IDLE_OPACITY__", &CUSTOM_ICON_IDLE_OPACITY.to_string())
        .replace(
            "__SELECTED_OPACITY__",
            &CUSTOM_ICON_SELECTED_OPACITY.to_string(),
        )
        .replace("__HOVER_OPACITY__", &CUSTOM_ICON_HOVER_OPACITY.to_string())
        .replace(
            "__OPACITY_LERP_MS__",
            &CUSTOM_ICON_OPACITY_LERP_MS.to_string(),
        )
        .replace("__FOOTPRINTS__", &footprints)
}

/// JSON serialization safe to embed in an ES5 source string.
fn script_json(value: &Value) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "{}".to_string())
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Clamp a footprint fraction to a finite `0..=1` value; `0.0` means no footprint (retail fallback).
fn sanitize_fraction(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Retry/reapply timing for the residual host map-icon scaling adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapIconTiming {
    /// Delay before retrying a failed attempt (clamped to 10..=5000 ms).
    pub retry_ms: u64,
    /// Delay before re-applying after success (clamped to 50..=60000 ms).
    pub reapply_ms: u64,
    /// Maximum attempts per view and signature (clamped to 1..=255).
    pub max_attempts: u8,
}

impl Default for MapIconTiming {
    fn default() -> Self {
        Self {
            retry_ms: 250,
            reapply_ms: 2_000,
            max_attempts: 40,
        }
    }
}

impl MapIconTiming {
    /// Parse optional override strings with safety clamps; absent/invalid values keep the default.
    pub fn from_values(retry: Option<&str>, reapply: Option<&str>, attempts: Option<&str>) -> Self {
        let defaults = Self::default();
        let parse = |raw: Option<&str>| raw.and_then(|s| s.trim().parse::<u64>().ok());
        let retry_ms = parse(retry)
            .map(|v| v.clamp(10, 5_000))
            .unwrap_or(defaults.retry_ms);
        let reapply_ms = parse(reapply)
            .map(|v| v.clamp(50, 60_000))
            .unwrap_or(defaults.reapply_ms);
        let max_attempts = parse(attempts)
            .map(|v| v.clamp(1, 255) as u8)
            .unwrap_or(defaults.max_attempts);
        Self {
            retry_ms,
            reapply_ms,
            max_attempts,
        }
    }

    /// Read timing from `SIMODER_MAP_ICON_RETRY_MS`, `SIMODER_MAP_ICON_REAPPLY_MS` and
    /// `SIMODER_MAP_ICON_MAX_ATTEMPTS` with safety clamps.
    pub fn from_env() -> Self {
        let retry = std::env::var("SIMODER_MAP_ICON_RETRY_MS").ok();
        let reapply = std::env::var("SIMODER_MAP_ICON_REAPPLY_MS").ok();
        let attempts = std::env::var("SIMODER_MAP_ICON_MAX_ATTEMPTS").ok();
        Self::from_values(retry.as_deref(), reapply.as_deref(), attempts.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simoder_mods::schema4::ClaimRatings;

    fn ratings() -> ClaimRatings {
        ClaimRatings {
            coal: 0,
            ore: 0,
            oil: 0,
            water: 0,
        }
    }

    fn template_with_extent(name: &str, cities: &[(u32, f64, f64, u32)]) -> ClaimTemplateRecord {
        ClaimTemplateRecord {
            template: name.to_string(),
            region_name_key: "r".to_string(),
            region_description_key: "d".to_string(),
            cities: cities
                .iter()
                .map(
                    |(uid, width, height, extent)| super::super::claim_ratings::ClaimCityRecord {
                        city_uid: *uid,
                        name_key: "c".to_string(),
                        description_key: "d".to_string(),
                        ratings: ratings(),
                        access: Default::default(),
                        icon_width_fraction: *width,
                        icon_height_fraction: *height,
                        city_extent_meters: *extent,
                    },
                )
                .collect(),
        }
    }

    /// Test helper: 1.0 footprint cities are 8 km (dense) and smaller footprints are 4 km-class
    /// (compact), unless a test needs an explicit extent.
    fn template(name: &str, cities: &[(u32, f64, f64)]) -> ClaimTemplateRecord {
        let rows: Vec<(u32, f64, f64, u32)> = cities
            .iter()
            .map(|(uid, width, height)| {
                let extent = if *width >= 1.0 || *height >= 1.0 {
                    8192
                } else {
                    4096
                };
                (*uid, *width, *height, extent)
            })
            .collect();
        template_with_extent(name, &rows)
    }

    fn wrapped(script: &str) -> String {
        format!(
            "(function(p){{try{{{script}simoderInstallMapIconScale(simcity);return \"ok\";}}catch(e){{return \"err:\"+e;}}}})(\"{{}}\")"
        )
    }

    fn run_install(script: &str, setup: &str, call: &str) -> String {
        let runtime = rquickjs::Runtime::new().expect("quickjs runtime");
        let context = rquickjs::Context::full(&runtime).expect("quickjs context");
        context.with(|ctx| {
            ctx.eval::<(), _>(setup).expect("setup script");
            let reply = ctx
                .eval::<String, _>(wrapped(script))
                .expect("install script");
            assert_eq!(reply, "ok", "install script failed: {reply}");
            ctx.eval::<String, _>(call).expect("probe call")
        })
    }

    const HARNESS: &str = r#"
        var hidden = {
            "map-icon-city-claimed": { width: 100, height: 64, src: "Graphics/RegionMaps/map-icon-city-claimed.png" },
            "map-icon-city-new": { width: 100, height: 64, src: "Graphics/RegionMaps/map-icon-city-new.png" },
            "map-icon-city-abandoned": { width: 100, height: 64, src: "Graphics/RegionMaps/map-icon-city-abandoned.png" }
        };
        var document = { getElementById: function (name) { return hidden[name] || null; } };
        var seen = [];
        var seenSrc = [];
        var greatWorks = { images: 0, names: 0 };
        function C() {
            this.mRegionData = { template: { name: "superflat" }, map: { greatWorks: [{ id: "gw1" }] } };
            this.mTargetWidth = 1000;
            this.mTargetHeight = 562;
            this.mGreatworkPlates = [{}];
            this.mCityIcons = [];
            this.mCityAvatars = [];
        }
        C.prototype.CreateCityIcon = function (name, box, index) {
            var img = document.getElementById(name);
            seen.push([img.width, img.height]);
            seenSrc.push(img.src || "");
            return seen[seen.length - 1];
        };
        C.prototype.CreateGreatworkIcon = function (plate) {
            greatWorks.images += 1;
            greatWorks.names += 1;
        };
        C.prototype.DrawCityIcons = function () {
            var works = this.mRegionData.map && this.mRegionData.map.greatWorks;
            if (works) {
                for (var g = 0; g < this.mGreatworkPlates.length; g++) this.CreateGreatworkIcon(this.mGreatworkPlates[g]);
            }
            this.mCityIcons = [];
            this.mCityAvatars = [];
            var set = { remove: function () {} };
            this.mCityIcons.push(set);
            this.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
        };
        C.prototype.ShowMap = function () { this.DrawCityIcons(); };
        var simcity = {
            cMyGamesUIHandler: {
                DrawRegionMap: function (name) {
                    var m = new C();
                    if (name) m.mRegionData.template.name = name;
                    m.ShowMap();
                    return m;
                }
            },
            gMyGamesUIHandler: {}
        };
    "#;

    #[test]
    fn footprint_fractions_follow_city_over_region_extents() {
        assert_eq!(city_footprint(2048, 2048, 16384, 16384), (0.125, 0.125));
        assert_eq!(city_footprint(8192, 8192, 8192, 8192), (1.0, 1.0));
        assert_eq!(city_footprint(8192, 8192, 16384, 16384), (0.5, 0.5));
        assert_eq!(city_footprint(8192, 8192, 32768, 32768), (0.25, 0.25));
        assert_eq!(city_footprint(4096, 4096, 8192, 8192), (0.5, 0.5));
        assert_eq!(city_footprint(8192, 8192, 16384, 8192), (0.5, 1.0));
        assert_eq!(city_footprint(8192, 8192, 0, 0), (0.0, 0.0));
        assert_eq!(city_footprint(32768, 32768, 8192, 8192), (1.0, 1.0));
    }

    #[test]
    fn city_icon_variant_separates_4x4_from_8k_extents() {
        assert_eq!(city_icon_variant(2048), 1);
        assert_eq!(city_icon_variant(4096), 1);
        assert_eq!(city_icon_variant(8192), 0);
        assert_eq!(city_icon_variant(32768), 0);
        assert_eq!(city_icon_variant(0), 0);
    }

    #[test]
    fn eight_km_city_in_its_region_covers_the_map_target_with_dense_art() {
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 1.0, 1.0)])]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var r = m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                return JSON.stringify([r, seen, seenSrc[seenSrc.length - 1], hidden["map-icon-city-claimed"].src, hidden["map-icon-city-claimed"].width, hidden["map-icon-city-claimed"].height, m.__simoderMapIconScale, m.mCityIcons.length, !!simcity.cMyGamesUIHandler.DrawRegionMap.__simoderMapIconScale]);
            })()
        "#;
        let result = run_install(&snippet, HARNESS, call);
        assert_eq!(
            result,
            "[[1000,562],[[100,64],[1000,562],[1000,562]],\"Graphics/RegionMaps/simoder-map-icon-city-claimed-8k.png\",\"Graphics/RegionMaps/map-icon-city-claimed.png\",100,64,1,1,true]"
        );
    }

    #[test]
    fn footprint_fractions_size_icons_proportionally_to_the_real_city_region_ratio() {
        let snippet = install_script(&[template(
            "superflat",
            &[
                (1, 0.125, 0.125),
                (2, 0.5, 0.5),
                (3, 0.25, 0.25),
                (4, 0.0625, 0.0625),
                (5, 0.5, 0.25),
                (6, 0.0, 0.0),
                (7, 0.5, 0.0),
                (8, 0.0, 0.5),
                (9, 0.125, 0.5),
            ],
        )]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var sizes = [], srcs = [];
                for (var i = 1; i <= 9; i++) {
                    sizes.push(m.CreateCityIcon("map-icon-city-claimed", { uid: i }, i - 1));
                    srcs.push(seenSrc[seenSrc.length - 1]);
                }
                return JSON.stringify([sizes, srcs, hidden["map-icon-city-claimed"].width, hidden["map-icon-city-claimed"].height, hidden["map-icon-city-claimed"].src]);
            })()
        "#;
        let result = run_install(&snippet, HARNESS, call);
        assert_eq!(
            result,
            concat!(
                "[[[100,64],[500,281],[250,141],[100,64],[500,141],[100,64],[100,64],[100,64],[125,281]],",
                "[\"Graphics/RegionMaps/map-icon-city-claimed.png\",",
                "\"Graphics/RegionMaps/simoder-map-icon-city-claimed-4x4.png\",",
                "\"Graphics/RegionMaps/simoder-map-icon-city-claimed-4x4.png\",",
                "\"Graphics/RegionMaps/map-icon-city-claimed.png\",",
                "\"Graphics/RegionMaps/simoder-map-icon-city-claimed-4x4.png\",",
                "\"Graphics/RegionMaps/map-icon-city-claimed.png\",",
                "\"Graphics/RegionMaps/map-icon-city-claimed.png\",",
                "\"Graphics/RegionMaps/map-icon-city-claimed.png\",",
                "\"Graphics/RegionMaps/simoder-map-icon-city-claimed-4x4.png\"],",
                "100,64,\"Graphics/RegionMaps/map-icon-city-claimed.png\"]"
            )
        );
    }

    #[test]
    fn four_km_city_in_its_region_uses_compact_art_at_the_map_target() {
        let snippet = install_script(&[template_with_extent(
            "compact",
            &[(1_397_555_200, 1.0, 1.0, 4096)],
        )]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap("compact");
                return JSON.stringify([seen, seenSrc[seenSrc.length - 1], hidden["map-icon-city-claimed"].src]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HARNESS, call),
            "[[[100,64],[1000,562]],\"Graphics/RegionMaps/simoder-map-icon-city-claimed-4x4.png\",\"Graphics/RegionMaps/map-icon-city-claimed.png\"]"
        );
    }

    #[test]
    fn unclaimed_marker_uses_vanilla_based_art_and_abandoned_stays_retail() {
        // `DrawCityIcons` selects claimed, abandoned (IsAbandonedCity) or new; `broken` is
        // listed in `kMapIcons` but never selected by that function, so only the reachable
        // states are exercised here.
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 1.0, 1.0)])]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                m.CreateCityIcon("map-icon-city-new", { uid: 1397555200 }, 0);
                var newArgs = [seenSrc[seenSrc.length - 1], seen[seen.length - 1], hidden["map-icon-city-new"].src];
                m.CreateCityIcon("map-icon-city-abandoned", { uid: 1397555200 }, 0);
                var abandoned = [seenSrc[seenSrc.length - 1], seen[seen.length - 1], hidden["map-icon-city-abandoned"].src];
                return JSON.stringify([newArgs, abandoned]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HARNESS, call),
            "[[\"Graphics/RegionMaps/simoder-map-icon-city-new-upscaled.png\",[1000,562],\"Graphics/RegionMaps/map-icon-city-new.png\"],[\"Graphics/RegionMaps/map-icon-city-abandoned.png\",[1000,562],\"Graphics/RegionMaps/map-icon-city-abandoned.png\"]]"
        );
    }

    #[test]
    fn without_host_overlay_falls_back_to_retail_art_scaled() {
        let snippet = install_script_with_art(
            &[template("superflat", &[(1_397_555_200, 1.0, 1.0)])],
            false,
        );
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var r = m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                return JSON.stringify([r, seenSrc[seenSrc.length - 1], hidden["map-icon-city-claimed"].src, hidden["map-icon-city-claimed"].width, hidden["map-icon-city-claimed"].height]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HARNESS, call),
            "[[1000,562],\"Graphics/RegionMaps/map-icon-city-claimed.png\",\"Graphics/RegionMaps/map-icon-city-claimed.png\",100,64]"
        );
    }

    #[test]
    fn non_overlay_template_falls_back_without_throwing_or_patching() {
        let snippet = install_script(&[template("superflat", &[(1, 1.0, 1.0)])]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap("CapeTrinity");
                return JSON.stringify([m.CreateCityIcon("map-icon-city-claimed", { uid: 1 }, 0), !!m.__simoderMapIconScale, seen, seenSrc[seenSrc.length - 1], greatWorks.images, greatWorks.names]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HARNESS, call),
            "[[100,64],false,[[100,64],[100,64]],\"Graphics/RegionMaps/map-icon-city-claimed.png\",1,1]"
        );

        let runtime = rquickjs::Runtime::new().expect("quickjs runtime");
        let context = rquickjs::Context::full(&runtime).expect("quickjs context");
        context.with(|ctx| {
            ctx.eval::<(), _>("var simcity = {};").expect("setup");
            assert_eq!(
                ctx.eval::<String, _>(wrapped(&snippet)).expect("install"),
                "ok"
            );
        });
    }

    #[test]
    fn great_works_are_preserved_and_retail_maps_are_not_patched() {
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 1.0, 1.0)])]);
        let call = r#"
            (function () {
                var custom = simcity.cMyGamesUIHandler.DrawRegionMap();
                var customInfo = [!!custom.__simoderMapIconScale, greatWorks.images, greatWorks.names];
                greatWorks.images = 0; greatWorks.names = 0; seen.length = 0;
                var retail = simcity.cMyGamesUIHandler.DrawRegionMap("CapeTrinity");
                var retailInfo = [!!retail.__simoderMapIconScale, retail.hasOwnProperty("CreateCityIcon"), seen.slice(), greatWorks.images, greatWorks.names];
                return JSON.stringify([customInfo, retailInfo]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HARNESS, call),
            "[[true,1,1],[false,false,[[100,64]],1,1]]"
        );
    }

    #[test]
    fn existing_overview_map_is_patched_and_redrawn_without_duplicating_great_works() {
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 1.0, 1.0)])]);
        let setup = format!(
            "{HARNESS} var cur = new C(); cur.ShowMap(); simcity.gMyGamesUIHandler.mContinueTab = {{ mOverviewMap: cur }}; simcity.cMyGamesUIHandler = {{}};"
        );
        let call = r#"
            (function () {
                var r = cur.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                return JSON.stringify([r, cur.__simoderMapIconScale, seen.length, hidden["map-icon-city-claimed"].width, hidden["map-icon-city-claimed"].height, greatWorks.images, greatWorks.names]);
            })()
        "#;
        let result = run_install(&snippet, &setup, call);
        assert_eq!(result, "[[1000,562],1,3,100,64,1,1]");
    }

    #[test]
    fn existing_retail_map_is_not_patched_or_redrawn() {
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 1.0, 1.0)])]);
        let setup = format!(
            "{HARNESS} var cur = new C(); cur.mRegionData.template.name = \"CapeTrinity\"; cur.ShowMap(); simcity.gMyGamesUIHandler.mContinueTab = {{ mOverviewMap: cur }}; simcity.cMyGamesUIHandler = {{}};"
        );
        let call = r#"
            (function () {
                return JSON.stringify([!!cur.__simoderMapIconScale, cur.hasOwnProperty("CreateCityIcon"), seen, greatWorks.images, greatWorks.names]);
            })()
        "#;
        let result = run_install(&snippet, &setup, call);
        assert_eq!(result, "[false,false,[[100,64]],1,1]");
    }

    #[test]
    fn install_is_idempotent_and_never_scales_twice() {
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 1.0, 1.0)])]);
        let runtime = rquickjs::Runtime::new().expect("quickjs runtime");
        let context = rquickjs::Context::full(&runtime).expect("quickjs context");
        context.with(|ctx| {
            ctx.eval::<(), _>(HARNESS).expect("harness");
            let script = wrapped(&snippet);
            assert_eq!(ctx.eval::<String, _>(script.clone()).expect("install"), "ok");
            assert_eq!(ctx.eval::<String, _>(script).expect("install again"), "ok");
            let result: String = ctx
                .eval(
                    "(function(){var m=simcity.cMyGamesUIHandler.DrawRegionMap();var r=m.CreateCityIcon(\"map-icon-city-claimed\",{uid:1397555200},0);return JSON.stringify([r,seen,greatWorks.images,greatWorks.names]);})()",
                )
                .expect("probe");
            assert_eq!(result, "[[1000,562],[[100,64],[1000,562],[1000,562]],1,1]");
        });
    }

    #[test]
    fn changed_footprints_refresh_existing_and_fresh_maps() {
        let one = install_script(&[template("superflat", &[(1_397_555_200, 1.0, 1.0)])]);
        let half = install_script(&[template_with_extent(
            "superflat",
            &[(1_397_555_200, 0.5, 0.5, 4096)],
        )]);
        let runtime = rquickjs::Runtime::new().expect("quickjs runtime");
        let context = rquickjs::Context::full(&runtime).expect("quickjs context");
        context.with(|ctx| {
            ctx.eval::<(), _>(HARNESS).expect("harness");
            assert_eq!(ctx.eval::<String, _>(wrapped(&one)).expect("first"), "ok");
            let first: String = ctx
                .eval(
                    "(function(){var m=simcity.cMyGamesUIHandler.DrawRegionMap();simcity.gMyGamesUIHandler.mContinueTab={mOverviewMap:m};return JSON.stringify([seen[seen.length-1],seenSrc[seenSrc.length-1],!!m.__simoderMapIconScale,greatWorks.images,greatWorks.names]);})()",
                )
                .expect("first map");
            assert_eq!(first, "[[1000,562],\"Graphics/RegionMaps/simoder-map-icon-city-claimed-8k.png\",true,1,1]");
            assert_eq!(ctx.eval::<String, _>(wrapped(&half)).expect("second"), "ok");
            let existing: String = ctx
                .eval(
                    "JSON.stringify([seen[seen.length-1],seenSrc[seenSrc.length-1],greatWorks.images,greatWorks.names])",
                )
                .expect("existing redraw");
            assert_eq!(existing, "[[500,281],\"Graphics/RegionMaps/simoder-map-icon-city-claimed-4x4.png\",1,1]");
            let fresh: String = ctx
                .eval(
                    "(function(){seen.length=0;greatWorks.images=0;greatWorks.names=0;var m=simcity.cMyGamesUIHandler.DrawRegionMap();return JSON.stringify([seen[seen.length-1],seenSrc[seenSrc.length-1],greatWorks.images,greatWorks.names,!!m.__simoderMapIconScale]);})()",
                )
                .expect("fresh map");
            assert_eq!(fresh, "[[500,281],\"Graphics/RegionMaps/simoder-map-icon-city-claimed-4x4.png\",1,1,true]");
        });
    }

    #[test]
    fn placeholder_tokens_in_template_names_are_preserved() {
        let snippet = install_script(&[
            template("__VANILLA__", &[(1_397_555_200, 1.0, 1.0)]),
            template("__FOOTPRINTS__", &[(1_397_555_200, 1.0, 1.0)]),
        ]);
        assert!(snippet.contains("\"__VANILLA__\":{\"1397555200\":[1.0,1.0,0]}"));
        assert!(snippet.contains("\"__FOOTPRINTS__\":{\"1397555200\":[1.0,1.0,0]}"));
        let call = r#"
            (function () {
                var a = simcity.cMyGamesUIHandler.DrawRegionMap("__VANILLA__");
                var aLast = seen[seen.length - 1];
                var b = simcity.cMyGamesUIHandler.DrawRegionMap("__FOOTPRINTS__");
                var bLast = seen[seen.length - 1];
                return JSON.stringify([aLast, bLast, !!a.__simoderMapIconScale, !!b.__simoderMapIconScale]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HARNESS, call),
            "[[1000,562],[1000,562],true,true]"
        );
    }

    #[test]
    fn scaled_icon_is_centred_on_the_map_frame_only_when_it_fills_the_region() {
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 1.0, 1.0)])]);
        let setup = r#"
            var hidden = { "map-icon-city-claimed": { width: 100, height: 64, src: "Graphics/RegionMaps/map-icon-city-claimed.png" } };
            var document = { getElementById: function (name) { return hidden[name] || null; } };
            function C() {
                this.mRegionData = { template: { name: "superflat" } };
                this.mTargetWidth = 1000;
                this.mTargetHeight = 562;
                this.mCityIcons = [];
                this.mCityAvatars = [];
            }
            C.prototype.CreateCityIcon = function (name, box, index) {
                var node = { type: "image", _y: -20, attr: function (key, value) { if (value === undefined) return key === "y" ? this._y : undefined; if (key === "y") this._y = value; } };
                var set = [node];
                set.remove = function () {};
                return set;
            };
            C.prototype.DrawCityIcons = function () {
                this.mCityIcons = [];
                this.mCityAvatars = [];
                this.mCityIcons.push(this.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0));
            };
            C.prototype.ShowMap = function () { this.DrawCityIcons(); };
            var simcity = { cMyGamesUIHandler: { DrawRegionMap: function () { var m = new C(); m.ShowMap(); return m; } }, gMyGamesUIHandler: {} };
        "#;
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var eight = m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                var eightY = eight[0]._y;
                m.mRegionData.template.name = "CapeTrinity";
                var retail = m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                return JSON.stringify([eightY, retail[0]._y]);
            })()
        "#;
        assert_eq!(run_install(&snippet, setup, call), "[0,-20]");
    }

    #[test]
    fn intermediate_footprint_stays_on_plate_anchor_with_real_raphael_shape() {
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 0.5, 0.5)])]);
        let setup = r#"
            var hidden = { "map-icon-city-claimed": { width: 100, height: 64, src: "Graphics/RegionMaps/map-icon-city-claimed.png" } };
            var document = { getElementById: function (name) { return hidden[name] || null; } };
            var seen = [];
            function C() {
                this.mRegionData = { template: { name: "superflat" } };
                this.mTargetWidth = 1000;
                this.mTargetHeight = 562;
                this.mCityIcons = [];
                this.mCityAvatars = [];
            }
            C.prototype.CreateCityIcon = function (name, box, index) {
                var img = document.getElementById(name);
                seen.push([img.width, img.height]);
                var node = { type: "image", _y: -20, attr: function (key, value) { if (value === undefined) return key === "y" ? this._y : undefined; if (key === "y") this._y = value; } };
                var set = [node];
                set.remove = function () {};
                return set;
            };
            C.prototype.DrawCityIcons = function () {
                this.mCityIcons = [];
                this.mCityAvatars = [];
                this.mCityIcons.push(this.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0));
            };
            C.prototype.ShowMap = function () { this.DrawCityIcons(); };
            var simcity = { cMyGamesUIHandler: { DrawRegionMap: function () { var m = new C(); m.ShowMap(); return m; } }, gMyGamesUIHandler: {} };
        "#;
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                return JSON.stringify([seen[seen.length - 1], m.mCityIcons[0][0]._y]);
            })()
        "#;
        assert_eq!(run_install(&snippet, setup, call), "[[500,281],-20]");
    }

    #[test]
    fn stock_path_detection_requires_the_region_maps_icon_path() {
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 1.0, 1.0)])]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var img = hidden["map-icon-city-claimed"];
                img.src = "Graphics/RegionMaps/custom/map-icon-city-claimed.png";
                m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                var sameBasename = [seenSrc[seenSrc.length - 1], img.src];
                img.src = "http://127.0.0.1:3000/Graphics/RegionMaps/map-icon-city-claimed.png";
                m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                var absoluteStock = [seenSrc[seenSrc.length - 1], img.src];
                img.src = "file:///C:/Games/SimCity/Graphics/RegionMaps/map-icon-city-claimed.png";
                m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                var fileStock = [seenSrc[seenSrc.length - 1], img.src];
                return JSON.stringify([sameBasename, absoluteStock, fileStock]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HARNESS, call),
            "[[\"Graphics/RegionMaps/custom/map-icon-city-claimed.png\",\"Graphics/RegionMaps/custom/map-icon-city-claimed.png\"],[\"http://127.0.0.1:3000/Graphics/RegionMaps/simoder-map-icon-city-claimed-8k.png\",\"http://127.0.0.1:3000/Graphics/RegionMaps/map-icon-city-claimed.png\"],[\"file:///C:/Games/SimCity/Graphics/RegionMaps/simoder-map-icon-city-claimed-8k.png\",\"file:///C:/Games/SimCity/Graphics/RegionMaps/map-icon-city-claimed.png\"]]"
        );
    }

    #[test]
    fn stock_path_matcher_requires_a_boundary_and_matches_case_insensitively() {
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 1.0, 1.0)])]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var img = hidden["map-icon-city-claimed"];
                img.src = "Graphics/RegionMaps/map-icon-city-claimed.png.bak";
                m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                var backup = [seenSrc[seenSrc.length - 1], img.src];
                img.src = "Graphics/RegionMaps/MAP-ICON-CITY-CLAIMED.PNG";
                m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                var upper = [seenSrc[seenSrc.length - 1], img.src];
                img.src = "Graphics/RegionMaps/map-icon-city-claimed.png?v=2#x";
                m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                var query = [seenSrc[seenSrc.length - 1], img.src];
                var newImg = hidden["map-icon-city-new"];
                newImg.src = "http://host/Graphics/RegionMaps/map-icon-city-new.png";
                m.CreateCityIcon("map-icon-city-new", { uid: 1397555200 }, 0);
                var newPrefix = [seenSrc[seenSrc.length - 1], newImg.src];
                return JSON.stringify([backup, upper, query, newPrefix]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HARNESS, call),
            "[[\"Graphics/RegionMaps/map-icon-city-claimed.png.bak\",\"Graphics/RegionMaps/map-icon-city-claimed.png.bak\"],[\"Graphics/RegionMaps/simoder-map-icon-city-claimed-8k.png\",\"Graphics/RegionMaps/MAP-ICON-CITY-CLAIMED.PNG\"],[\"Graphics/RegionMaps/simoder-map-icon-city-claimed-8k.png?v=2#x\",\"Graphics/RegionMaps/map-icon-city-claimed.png?v=2#x\"],[\"http://host/Graphics/RegionMaps/simoder-map-icon-city-new-upscaled.png\",\"http://host/Graphics/RegionMaps/map-icon-city-new.png\"]]"
        );
    }

    #[test]
    fn mod_source_and_opt_out_keep_the_mod_art() {
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 1.0, 1.0)])]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var img = hidden["map-icon-city-claimed"];
                img.src = "Graphics/RegionMaps/custom-icon.png";
                m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                var mod = [seenSrc[seenSrc.length - 1], img.src, seen[seen.length - 1]];
                img.src = "Graphics/RegionMaps/map-icon-city-claimed.png";
                simcity.__simoderMapIconArt = false;
                m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                var off = [seenSrc[seenSrc.length - 1], img.src, seen[seen.length - 1]];
                simcity.__simoderMapIconArt = true;
                return JSON.stringify([mod, off]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HARNESS, call),
            "[[\"Graphics/RegionMaps/custom-icon.png\",\"Graphics/RegionMaps/custom-icon.png\",[1000,562]],[\"Graphics/RegionMaps/map-icon-city-claimed.png\",\"Graphics/RegionMaps/map-icon-city-claimed.png\",[1000,562]]]"
        );
    }

    /// Harness with real-ish Raphael sets: `CreateCityIcon` returns an array-like set holding an
    /// image node with `type`, `attr`, `animate` and `stop`, plus `mouseover`/`mouseout` handlers.
    const HOVER_HARNESS: &str = r#"
        var hidden = {
            "map-icon-city-claimed": { width: 100, height: 64, src: "Graphics/RegionMaps/map-icon-city-claimed.png" },
            "map-icon-city-new": { width: 100, height: 64, src: "Graphics/RegionMaps/map-icon-city-new.png" },
            "map-icon-city-abandoned": { width: 100, height: 64, src: "Graphics/RegionMaps/map-icon-city-abandoned.png" }
        };
        var document = { getElementById: function (name) { return hidden[name] || null; } };
        var seenSrc = [];
        var made = [];
        function imageNode(withAnimate) {
            var node = {
                type: "image",
                opacity: 1,
                y: 0,
                animations: [],
                stops: 0,
                attr: function (key, value) {
                    if (value === undefined) return key === "opacity" ? this.opacity : key === "y" ? this.y : undefined;
                    if (key === "opacity") this.opacity = value;
                    if (key === "y") this.y = value;
                    return this;
                }
            };
            if (withAnimate) {
                node.animate = function (attrs, duration, easing) {
                    if (attrs && attrs.opacity !== undefined) {
                        this.animations.push([attrs.opacity, duration, easing]);
                        this.opacity = attrs.opacity;
                    }
                    return this;
                };
                node.stop = function () { this.stops += 1; return this; };
            }
            return node;
        }
        function C() {
            this.mRegionData = { template: { name: "superflat" }, map: { greatWorks: [] } };
            this.mTargetWidth = 1000;
            this.mTargetHeight = 562;
            this.mCityIcons = [];
            this.mCityAvatars = [];
            this.mSelectedCity = null;
            this.mSelectedX = 500;
            this.mSelectedY = 261;
            this.mZoomSlice = null;
            this.zooms = [];
        }
        C.prototype.CreateCityIcon = function (name, box, index) {
            var img = document.getElementById(name);
            seenSrc.push(img.src || "");
            var icon = imageNode(true);
            var set = [icon];
            set.overs = [];
            set.outs = [];
            set.mouseover = function (fn) { set.overs.push(fn); };
            set.mouseout = function (fn) { set.outs.push(fn); };
            set.remove = function () {};
            made.push({ name: name, set: set, icon: icon });
            return set;
        };
        C.prototype.DrawCityIcons = function () {
            this.mCityIcons = [];
            this.mCityAvatars = [];
            var boxes = this.mRegionData.boxes || [];
            for (var i = 0; i < boxes.length; i++) {
                var b = boxes[i];
                var name = b.isClaimed ? "map-icon-city-claimed" : "map-icon-city-new";
                this.mCityIcons.push(this.CreateCityIcon(name, b, i));
            }
        };
        C.prototype.ShowMap = function () { this.DrawCityIcons(); };
        C.prototype.CreateCenteredSVGImage = function (name, x, y) {
            var z = {
                type: "image",
                attrs: { x: x - 125, y: y - 87, width: 250, height: 175 },
                attr: function (key, value) {
                    if (typeof key === "object") { for (var k in key) this.attrs[k] = key[k]; return this; }
                    if (value === undefined) return this.attrs[key];
                    this.attrs[key] = value;
                    return this;
                }
            };
            this.zooms.push({ name: name, node: z });
            return z;
        };
        C.prototype.DrawZoomSlice = function (name) {
            this.mZoomSlice = this.CreateCenteredSVGImage(name, this.mSelectedX, this.mSelectedY);
        };
        C.prototype.HideZoomSlice = function () { this.mZoomSlice = null; };
        var simcity = {
            cMyGamesUIHandler: {
                DrawRegionMap: function (name) {
                    var m = new C();
                    if (name) m.mRegionData.template.name = name;
                    m.mRegionData.boxes = [
                        { uid: 1, isClaimed: true },
                        { uid: 2, isClaimed: false },
                        { uid: 3, isClaimed: true }
                    ];
                    m.ShowMap();
                    return m;
                }
            },
            gMyGamesUIHandler: {}
        };
    "#;

    #[test]
    fn custom_icons_start_translucent_and_lerp_to_hover_opacity() {
        let snippet = install_script(&[template(
            "superflat",
            &[(1, 1.0, 1.0), (2, 1.0, 1.0), (3, 0.5, 0.5)],
        )]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var last = made.slice(made.length - 3);
                var res = { idle: [], srcs: seenSrc.slice(seenSrc.length - 3), over: 0, out: 0, hover: [], away: [], anims: [], y: [], stops: [] };
                for (var i = 0; i < last.length; i++) {
                    res.idle.push(last[i].icon.opacity);
                    res.over += last[i].set.overs.length;
                    res.out += last[i].set.outs.length;
                    res.y.push(last[i].icon.y);
                }
                for (var j = 0; j < last.length; j++) last[j].set.overs[0]();
                for (var k = 0; k < last.length; k++) res.hover.push(last[k].icon.opacity);
                for (var q = 0; q < last.length; q++) last[q].set.outs[0]();
                for (var w = 0; w < last.length; w++) res.away.push(last[w].icon.opacity);
                for (var a = 0; a < last.length; a++) { res.anims.push(last[a].icon.animations); res.stops.push(last[a].icon.stops); }
                return JSON.stringify(res);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HOVER_HARNESS, call),
            concat!(
                "{\"idle\":[0.45,0.45,0.45],",
                "\"srcs\":[\"Graphics/RegionMaps/simoder-map-icon-city-claimed-8k.png\",\"Graphics/RegionMaps/simoder-map-icon-city-new-upscaled.png\",\"Graphics/RegionMaps/simoder-map-icon-city-claimed-4x4.png\"],",
                "\"over\":3,\"out\":3,",
                "\"hover\":[0.88,0.88,0.88],\"away\":[0.45,0.45,0.45],",
                "\"anims\":[[[0.88,180,\"linear\"],[0.45,180,\"linear\"]],[[0.88,180,\"linear\"],[0.45,180,\"linear\"]],[[0.88,180,\"linear\"],[0.45,180,\"linear\"]]],",
                "\"y\":[20,20,0],\"stops\":[2,2,2]}"
            )
        );
    }

    #[test]
    fn retail_fallback_opt_out_mod_and_abandoned_icons_keep_full_opacity() {
        // Host overlay unavailable: scaled retail artwork stays opaque and gets no hover handlers.
        let fallback = install_script_with_art(
            &[template(
                "superflat",
                &[(1, 1.0, 1.0), (2, 1.0, 1.0), (3, 0.5, 0.5)],
            )],
            false,
        );
        let fallback_call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var last = made.slice(made.length - 3);
                var idle = [], handlers = 0;
                for (var i = 0; i < last.length; i++) { idle.push(last[i].icon.opacity); handlers += last[i].set.overs.length + last[i].set.outs.length; }
                var firstSrcs = seenSrc.slice(seenSrc.length - 3);
                m.CreateCityIcon("map-icon-city-abandoned", { uid: 99 }, 0);
                var abandoned = made[made.length - 1];
                return JSON.stringify([idle, handlers, abandoned.icon.opacity, abandoned.set.overs.length + abandoned.set.outs.length, firstSrcs]);
            })()
        "#;
        assert_eq!(
            run_install(&fallback, HOVER_HARNESS, fallback_call),
            "[[1,1,1],0,1,0,[\"Graphics/RegionMaps/map-icon-city-claimed.png\",\"Graphics/RegionMaps/map-icon-city-new.png\",\"Graphics/RegionMaps/map-icon-city-claimed.png\"]]"
        );

        // Explicit opt-out from custom art: retail artwork stays opaque.
        let art = install_script(&[template(
            "superflat",
            &[(1, 1.0, 1.0), (2, 1.0, 1.0), (3, 0.5, 0.5)],
        )]);
        let opt_out_call = r#"
            (function () {
                simcity.__simoderMapIconArt = false;
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var last = made.slice(made.length - 3);
                var idle = [], handlers = 0;
                for (var i = 0; i < last.length; i++) { idle.push(last[i].icon.opacity); handlers += last[i].set.overs.length + last[i].set.outs.length; }
                return JSON.stringify([idle, handlers, seenSrc.slice(seenSrc.length - 3)]);
            })()
        "#;
        assert_eq!(
            run_install(&art, HOVER_HARNESS, opt_out_call),
            "[[1,1,1],0,[\"Graphics/RegionMaps/map-icon-city-claimed.png\",\"Graphics/RegionMaps/map-icon-city-new.png\",\"Graphics/RegionMaps/map-icon-city-claimed.png\"]]"
        );

        // Mod-supplied image source: no custom art, so no dimming or hover handlers.
        let mod_call = r#"
            (function () {
                hidden["map-icon-city-claimed"].src = "Graphics/RegionMaps/custom-icon.png";
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var first = made[made.length - 3];
                return JSON.stringify([first.icon.opacity, first.set.overs.length + first.set.outs.length, seenSrc[seenSrc.length - 3]]);
            })()
        "#;
        assert_eq!(
            run_install(&art, HOVER_HARNESS, mod_call),
            "[1,0,\"Graphics/RegionMaps/custom-icon.png\"]"
        );
    }

    #[test]
    fn non_overlay_markers_are_not_dimmed() {
        let snippet = install_script(&[template("superflat", &[(1, 1.0, 1.0)])]);
        let call = r#"
            (function () {
                var retail = simcity.cMyGamesUIHandler.DrawRegionMap("CapeTrinity");
                var idle = [], handlers = 0;
                for (var i = 0; i < made.length; i++) { idle.push(made[i].icon.opacity); handlers += made[i].set.overs.length + made[i].set.outs.length; }
                return JSON.stringify([idle, handlers]);
            })()
        "#;
        assert_eq!(run_install(&snippet, HOVER_HARNESS, call), "[[1,1,1],0]");
    }

    #[test]
    fn hover_opacity_falls_back_to_a_direct_attr_without_animate() {
        let snippet = install_script(&[template("superflat", &[(1, 1.0, 1.0)])]);
        let setup = r#"
            var hidden = { "map-icon-city-claimed": { width: 100, height: 64, src: "Graphics/RegionMaps/map-icon-city-claimed.png" } };
            var document = { getElementById: function (name) { return hidden[name] || null; } };
            var lastSet = null;
            function C() {
                this.mRegionData = { template: { name: "superflat" } };
                this.mTargetWidth = 1000;
                this.mTargetHeight = 562;
                this.mCityIcons = [];
                this.mCityAvatars = [];
            }
            C.prototype.CreateCityIcon = function (name, box, index) {
                var icon = { type: "image", opacity: 1, attr: function (key, value) { if (value === undefined) return this[key]; this[key] = value; return this; } };
                var set = [icon];
                set.overs = [];
                set.outs = [];
                set.mouseover = function (fn) { set.overs.push(fn); };
                set.mouseout = function (fn) { set.outs.push(fn); };
                set.remove = function () {};
                lastSet = set;
                return set;
            };
            C.prototype.DrawCityIcons = function () { this.mCityIcons = []; this.mCityAvatars = []; this.mCityIcons.push(this.CreateCityIcon("map-icon-city-claimed", { uid: 1 }, 0)); };
            C.prototype.ShowMap = function () { this.DrawCityIcons(); };
            var simcity = { cMyGamesUIHandler: { DrawRegionMap: function () { var m = new C(); m.ShowMap(); return m; } }, gMyGamesUIHandler: {} };
        "#;
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var set = lastSet, icon = set[0];
                var idle = icon.opacity;
                set.overs[0]();
                var hover = icon.opacity;
                set.outs[0]();
                var away = icon.opacity;
                return JSON.stringify([idle, hover, away, set.overs.length, set.outs.length]);
            })()
        "#;
        assert_eq!(run_install(&snippet, setup, call), "[0.45,0.88,0.45,1,1]");
    }

    #[test]
    fn hover_opacity_falls_back_to_attr_when_animate_throws() {
        let snippet = install_script(&[template("superflat", &[(1, 1.0, 1.0)])]);
        let setup = r#"
            var hidden = { "map-icon-city-claimed": { width: 100, height: 64, src: "Graphics/RegionMaps/map-icon-city-claimed.png" } };
            var document = { getElementById: function (name) { return hidden[name] || null; } };
            var lastSet = null;
            function C() {
                this.mRegionData = { template: { name: "superflat" } };
                this.mTargetWidth = 1000;
                this.mTargetHeight = 562;
                this.mCityIcons = [];
                this.mCityAvatars = [];
            }
            C.prototype.CreateCityIcon = function (name, box, index) {
                var icon = {
                    type: "image",
                    opacity: 1,
                    stops: 0,
                    attr: function (key, value) { if (value === undefined) return this[key]; this[key] = value; return this; },
                    animate: function () { throw new Error("animate failed"); },
                    stop: function () { this.stops += 1; return this; }
                };
                var set = [icon];
                set.overs = [];
                set.outs = [];
                set.mouseover = function (fn) { set.overs.push(fn); };
                set.mouseout = function (fn) { set.outs.push(fn); };
                set.remove = function () {};
                lastSet = set;
                return set;
            };
            C.prototype.DrawCityIcons = function () { this.mCityIcons = []; this.mCityAvatars = []; this.mCityIcons.push(this.CreateCityIcon("map-icon-city-claimed", { uid: 1 }, 0)); };
            C.prototype.ShowMap = function () { this.DrawCityIcons(); };
            var simcity = { cMyGamesUIHandler: { DrawRegionMap: function () { var m = new C(); m.ShowMap(); return m; } }, gMyGamesUIHandler: {} };
        "#;
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var set = lastSet, icon = set[0];
                var idle = icon.opacity;
                set.overs[0]();
                var hover = icon.opacity;
                set.outs[0]();
                var away = icon.opacity;
                return JSON.stringify([idle, hover, away, icon.stops]);
            })()
        "#;
        assert_eq!(run_install(&snippet, setup, call), "[0.45,0.88,0.45,2]");
    }

    #[test]
    fn selected_custom_icon_hides_and_its_zoom_slice_is_enlarged_to_the_footprint() {
        let snippet = install_script(&[template(
            "superflat",
            &[(1, 1.0, 1.0), (2, 1.0, 1.0), (3, 0.5, 0.5)],
        )]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var last = made.slice(made.length - 3);
                var res = {};
                last[0].set.overs[0]();
                m.mSelectedCity = { uid: 1, id: 150 };
                m.mSelectedX = 500; m.mSelectedY = 261;
                m.DrawZoomSlice("superflat_1_Zoom");
                res.sel = [last[0].icon.opacity, !!last[0].set.__simoderSelected];
                var z1 = m.mZoomSlice;
                res.z1 = [z1.attr("x"), z1.attr("y"), z1.attr("width"), z1.attr("height")];
                last[0].set.overs[0]();
                res.hoverSel = last[0].icon.opacity;
                m.HideZoomSlice();
                res.afterHide = [last[0].icon.opacity, !!last[0].set.__simoderSelected];
                m.mSelectedCity = { uid: 3, id: 152 };
                m.DrawZoomSlice("superflat_3_Zoom");
                var z3 = m.mZoomSlice;
                res.z3 = [z3.attr("x"), z3.attr("y"), z3.attr("width"), z3.attr("height")];
                res.icons3 = [last[0].icon.opacity, last[1].icon.opacity, last[2].icon.opacity];
                m.mSelectedCity = { uid: 2, id: 151 };
                m.DrawZoomSlice("superflat_2_Zoom");
                var z2 = m.mZoomSlice;
                res.z2 = [z2.attr("x"), z2.attr("y"), z2.attr("width"), z2.attr("height")];
                res.icons2 = [last[0].icon.opacity, last[1].icon.opacity, last[2].icon.opacity];
                return JSON.stringify(res);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HOVER_HARNESS, call),
            concat!(
                r#"{"sel":[0,true],"z1":[0,0.5,1000,562],"hoverSel":0,"#,
                r#""afterHide":[0.45,false],"z3":[250,121,500,281],"#,
                r#""icons3":[0.45,0.45,0],"z2":[0,0.5,1000,562],"#,
                r#""icons2":[0.45,0,0.45]}"#
            )
        );
    }

    #[test]
    fn retail_fallback_opt_out_mod_and_non_overlay_markers_keep_the_retail_zoom_slice_and_never_hide()
     {
        let template = template("superflat", &[(1, 1.0, 1.0), (2, 1.0, 1.0), (3, 0.5, 0.5)]);
        let fallback_call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var last = made.slice(made.length - 3);
                m.mSelectedCity = { uid: 1, id: 150 };
                m.DrawZoomSlice("superflat_1_Zoom");
                var z = m.mZoomSlice;
                return JSON.stringify([[z.attr("x"), z.attr("y"), z.attr("width"), z.attr("height")], last[0].icon.opacity, !!last[0].set.__simoderSelected]);
            })()
        "#;
        let expected = "[[375,174,250,175],1,false]";
        assert_eq!(
            run_install(
                &install_script_with_art(std::slice::from_ref(&template), false),
                HOVER_HARNESS,
                fallback_call
            ),
            expected
        );
        let opt_out_call = r#"
            (function () {
                simcity.__simoderMapIconArt = false;
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var last = made.slice(made.length - 3);
                m.mSelectedCity = { uid: 1, id: 150 };
                m.DrawZoomSlice("superflat_1_Zoom");
                var z = m.mZoomSlice;
                return JSON.stringify([[z.attr("x"), z.attr("y"), z.attr("width"), z.attr("height")], last[0].icon.opacity, !!last[0].set.__simoderSelected]);
            })()
        "#;
        assert_eq!(
            run_install(
                &install_script(std::slice::from_ref(&template)),
                HOVER_HARNESS,
                opt_out_call
            ),
            expected
        );
        let mod_call = r#"
            (function () {
                hidden["map-icon-city-claimed"].src = "Graphics/RegionMaps/custom-icon.png";
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var last = made.slice(made.length - 3);
                m.mSelectedCity = { uid: 1, id: 150 };
                m.DrawZoomSlice("superflat_1_Zoom");
                var z = m.mZoomSlice;
                return JSON.stringify([[z.attr("x"), z.attr("y"), z.attr("width"), z.attr("height")], last[0].icon.opacity, !!last[0].set.__simoderSelected]);
            })()
        "#;
        assert_eq!(
            run_install(
                &install_script(std::slice::from_ref(&template)),
                HOVER_HARNESS,
                mod_call
            ),
            expected
        );
        let retail_call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap("CapeTrinity");
                var last = made.slice(made.length - 3);
                m.mSelectedCity = { uid: 1, id: 150 };
                m.DrawZoomSlice("CapeTrinity_1026_Zoom");
                var z = m.mZoomSlice;
                return JSON.stringify([[z.attr("x"), z.attr("y"), z.attr("width"), z.attr("height")], last[0].icon.opacity, !!last[0].set.__simoderSelected]);
            })()
        "#;
        assert_eq!(
            run_install(&install_script(&[template]), HOVER_HARNESS, retail_call),
            expected
        );
    }

    #[test]
    fn missing_target_falls_back_to_iso_template_dimensions_then_retail() {
        let snippet = install_script(&[template("superflat", &[(1_397_555_200, 0.5, 0.5)])]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                m.mTargetWidth = 0; m.mTargetHeight = 0;
                m.mIsoTemplateWidth = 1280; m.mIsoTemplateHeight = 720;
                var iso = m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                var isoSrc = seenSrc[seenSrc.length - 1];
                m.mIsoTemplateWidth = 0; m.mIsoTemplateHeight = 0;
                var none = m.CreateCityIcon("map-icon-city-claimed", { uid: 1397555200 }, 0);
                var noneSrc = seenSrc[seenSrc.length - 1];
                return JSON.stringify([iso, isoSrc, none, noneSrc, hidden["map-icon-city-claimed"].width, hidden["map-icon-city-claimed"].height, hidden["map-icon-city-claimed"].src]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HARNESS, call),
            concat!(
                "[[640,360],\"Graphics/RegionMaps/simoder-map-icon-city-claimed-4x4.png\",",
                "[100,64],\"Graphics/RegionMaps/map-icon-city-claimed.png\",",
                "100,64,\"Graphics/RegionMaps/map-icon-city-claimed.png\"]"
            )
        );
    }

    #[test]
    fn vanilla_or_smaller_footprints_stay_retail_and_do_not_hide_on_selection() {
        let snippet = install_script(&[template(
            "superflat",
            &[(1, 0.125, 0.125), (2, 0.0625, 0.0625), (3, 0.25, 0.25)],
        )]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var last = made.slice(made.length - 3);
                var base = [last[0].icon.opacity, last[1].icon.opacity, last[2].icon.opacity, last[0].set.overs.length + last[1].set.overs.length + last[2].set.overs.length];
                m.mSelectedCity = { uid: 1, id: 150 };
                m.mSelectedX = 500; m.mSelectedY = 261;
                m.DrawZoomSlice("superflat_1_Zoom");
                var z1 = m.mZoomSlice;
                var r1 = [last[0].icon.opacity, !!last[0].set.__simoderSelected, !!m.__simoderCityIcons["1"], !!m.__simoderCityIcons["3"]];
                m.mSelectedCity = { uid: 2, id: 151 };
                m.DrawZoomSlice("superflat_2_Zoom");
                var z2 = m.mZoomSlice;
                var r2 = [last[1].icon.opacity, !!last[1].set.__simoderSelected];
                m.mSelectedCity = { uid: 3, id: 152 };
                m.DrawZoomSlice("superflat_3_Zoom");
                var z3 = m.mZoomSlice;
                var r3 = [last[2].icon.opacity, !!last[2].set.__simoderSelected];
                return JSON.stringify([
                    base,
                    [z1.attr("x"), z1.attr("y"), z1.attr("width"), z1.attr("height")], r1,
                    [z2.attr("x"), z2.attr("y"), z2.attr("width"), z2.attr("height")], r2,
                    [z3.attr("x"), z3.attr("y"), z3.attr("width"), z3.attr("height")], r3,
                    last[2].set.overs.length, last[2].set.outs.length
                ]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HOVER_HARNESS, call),
            concat!(
                "[[1,1,0.45,1],",
                "[375,174,250,175],[1,false,false,true],",
                "[375,174,250,175],[1,false],",
                "[375,191,250,141],[0,true],1,1]"
            )
        );
    }

    #[test]
    fn dense_claimed_art_at_a_quarter_footprint_is_sized_250x141() {
        let snippet = install_script(&[template_with_extent(
            "threecities",
            &[(1_397_555_200, 0.25, 0.25, 8192)],
        )]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap("threecities");
                return JSON.stringify([seen, seenSrc[seenSrc.length - 1], hidden["map-icon-city-claimed"].src]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HARNESS, call),
            "[[[100,64],[250,141]],\"Graphics/RegionMaps/simoder-map-icon-city-claimed-8k.png\",\"Graphics/RegionMaps/map-icon-city-claimed.png\"]"
        );
    }

    #[test]
    fn small_footprint_selection_zoom_matches_the_250x141_marker_target() {
        let snippet = install_script(&[template("superflat", &[(3, 0.25, 0.25)])]);
        let call = r#"
            (function () {
                var m = simcity.cMyGamesUIHandler.DrawRegionMap();
                var last = made.slice(made.length - 3);
                m.mSelectedCity = { uid: 3, id: 152 };
                m.mSelectedX = 500; m.mSelectedY = 261;
                m.DrawZoomSlice("superflat_3_Zoom");
                var z = m.mZoomSlice;
                return JSON.stringify([[z.attr("width"), z.attr("height")], [z.attr("x"), z.attr("y")], last[2].icon.opacity, !!last[2].set.__simoderSelected]);
            })()
        "#;
        assert_eq!(
            run_install(&snippet, HOVER_HARNESS, call),
            "[[250,141],[375,191],0,true]"
        );
    }

    #[test]
    fn repeated_overlay_reapply_keeps_zoom_slice_and_avoids_redrawing_icons() {
        let snippet = install_script(&[template(
            "superflat",
            &[(1, 1.0, 1.0), (2, 1.0, 1.0), (3, 0.5, 0.5)],
        )]);
        let runtime = rquickjs::Runtime::new().expect("quickjs runtime");
        let context = rquickjs::Context::full(&runtime).expect("quickjs context");
        context.with(|ctx| {
            ctx.eval::<(), _>(HOVER_HARNESS).expect("harness");
            let script = wrapped(&snippet);
            assert_eq!(ctx.eval::<String, _>(script.clone()).expect("install"), "ok");
            let first: String = ctx
                .eval(
                    r#"(function(){var m=simcity.cMyGamesUIHandler.DrawRegionMap();simcity.gMyGamesUIHandler.mContinueTab={mOverviewMap:m};m.mSelectedCity={uid:1,id:150};m.mSelectedX=500;m.mSelectedY=261;m.DrawZoomSlice("superflat_1_Zoom");var z=m.mZoomSlice;globalThis.T={m:m,z:z,before:made.length};return JSON.stringify([z.attr("x"),z.attr("y"),z.attr("width"),z.attr("height"),made.length]);})()"#,
                )
                .expect("first draw");
            assert_eq!(first, "[0,0.5,1000,562,6]");
            // The region overlay re-evaluates every 2 s; repeated installation must not rebuild the
            // marker set or add the zoom alignment offset again.
            assert_eq!(ctx.eval::<String, _>(script.clone()).expect("reapply 1"), "ok");
            assert_eq!(ctx.eval::<String, _>(script.clone()).expect("reapply 2"), "ok");
            let after: String = ctx
                .eval(
                    r#"(function(){var m=globalThis.T.m,z=globalThis.T.z;return JSON.stringify([z.attr("x"),z.attr("y"),z.attr("width"),z.attr("height"),made.length,m.__simoderCityIcons["1"].img.opacity,!!m.__simoderCityIcons["1"].set.__simoderSelected]);})()"#,
                )
                .expect("after reapplies");
            assert_eq!(after, "[0,0.5,1000,562,6,0,true]");
            // A real footprint change still redraws and resizes the existing zoom slice from its
            // original centered geometry (not from the previously styled rect).
            let half = wrapped(&install_script(&[template_with_extent(
                "superflat",
                &[
                    (1, 0.5, 0.5, 4096),
                    (2, 0.5, 0.5, 4096),
                    (3, 0.5, 0.5, 4096),
                ],
            )]));
            assert_eq!(ctx.eval::<String, _>(half).expect("half install"), "ok");
            let changed: String = ctx
                .eval(
                    r#"(function(){var z=globalThis.T.z;return JSON.stringify([z.attr("x"),z.attr("y"),z.attr("width"),z.attr("height"),made.length]);})()"#,
                )
                .expect("after footprint change");
            assert_eq!(changed, "[250,121,500,281,9]");
        });
    }
}

#[cfg(test)]
mod map_icon_timing_tests {
    use super::MapIconTiming;

    #[test]
    fn default_timing_matches_the_documented_bounds() {
        let timing = MapIconTiming::default();
        assert_eq!(timing.retry_ms, 250);
        assert_eq!(timing.reapply_ms, 2_000);
        assert_eq!(timing.max_attempts, 40);
        assert_eq!(MapIconTiming::from_values(None, None, None), timing);
        assert_eq!(
            MapIconTiming::from_values(Some("bad"), Some(""), Some("nan")),
            timing
        );
    }

    #[test]
    fn overrides_are_parsed_and_clamped_into_safe_ranges() {
        let custom = MapIconTiming::from_values(Some("500"), Some("5000"), Some("7"));
        assert_eq!(custom.retry_ms, 500);
        assert_eq!(custom.reapply_ms, 5_000);
        assert_eq!(custom.max_attempts, 7);
        let low = MapIconTiming::from_values(Some("0"), Some("1"), Some("0"));
        assert_eq!(low.retry_ms, 10);
        assert_eq!(low.reapply_ms, 50);
        assert_eq!(low.max_attempts, 1);
        let high = MapIconTiming::from_values(Some("999999"), Some("999999"), Some("999999"));
        assert_eq!(high.retry_ms, 5_000);
        assert_eq!(high.reapply_ms, 60_000);
        assert_eq!(high.max_attempts, 255);
    }
}
