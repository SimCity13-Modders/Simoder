//! Claim-card city Zoom slice synthesis.
//!
//! The launcher draws `<template>_<uid>_Zoom` (retail 350x245 PNG) as the selected city's
//! isometric block over the region map (`696447EA.js` `IsometricMapController.DrawZoomSlice`;
//! `kZoomSlice = {width:250, height:175}`; `CreateCenteredSVGImage` draws the preloaded image at
//! its natural 350x245 size). Retail ships one rendered city picture per city
//! (`CapeTrinity_1026_Zoom.png`); Schema 4 derives a deterministic, artwork-coherent slice for
//! custom templates from the authored region isometric map:
//!
//! * authored `city.toml icon` is passed through unchanged (author-provided 350x245 picture);
//! * otherwise the slice is cropped from `ui.isometricMap`: the map's non-transparent content box
//!   is treated as the region extent, the city centre (from `[map]`, or `(0, 0)` when absent) is
//!   mapped to `(0.5 + x/region_width, 0.5 - y/region_height)` of that box, and the crop is the
//!   city's fractional footprint (`city.widthMeters/region.widthMeters` by
//!   `city.heightMeters/region.heightMeters`) adjusted to the 350:245 aspect and bilinearly
//!   resampled;
//! * `ui.thumb`, then `ui.browseSellSheet`, fall back to a centred 350:245 crop resized to
//!   350x245 (the launcher draws the Zoom element at 250x175, so a square 512x512 thumb would
//!   otherwise be squashed).
//!
//! The crop geometry only needs the region map and the authored layout; it never executes or
//! validates gameplay data and does not change the region DB. Where the region map is absent or
//! undecodable, synthesis falls back to the resized region artwork so a custom template still
//! gets a real picture instead of the launcher's blue "?" placeholder.

use std::io::Cursor;

use thiserror::Error;

/// Retail claim-card Zoom slice width in pixels (`CapeTrinity_1026_Zoom.png` is 350x245).
pub const CITY_ZOOM_WIDTH: u32 = 350;
/// Retail claim-card Zoom slice height in pixels.
pub const CITY_ZOOM_HEIGHT: u32 = 245;
/// Zoom slice aspect ratio (350:245, matching the retail city renders).
const CITY_ZOOM_ASPECT: f64 = CITY_ZOOM_WIDTH as f64 / CITY_ZOOM_HEIGHT as f64;
/// Upper bound on a decoded Zoom source image (4096 x 4096 RGBA = 64 MiB) to keep a malformed
/// artwork PNG from allocating unbounded memory during synthesis.
const MAX_ZOOM_SOURCE_PIXELS: u64 = 4096 * 4096;

/// Error decoding, cropping or encoding a claim-card city image.
#[derive(Debug, Error)]
pub enum CityImageError {
    /// The source image is not a supported PNG (valid 8-bit RGB/RGBA/gray/gray+alpha).
    #[error("claim-card image cannot be decoded: {0}")]
    Decode(String),
    /// The source image has no opaque or partly transparent pixels to crop.
    #[error("claim-card image has no visible content")]
    EmptyArtwork,
    /// The region or city extents cannot define a footprint crop.
    #[error("claim-card image footprint is invalid: {0}")]
    InvalidFootprint(String),
    /// The resampled PNG cannot be encoded.
    #[error("claim-card image cannot be encoded: {0}")]
    Encode(String),
}

/// One decoded 8-bit RGBA image (straight alpha) used for claim-card crops.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RgbaImage {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl RgbaImage {
    /// Pixel at `(x, y)` as `[r, g, b, a]`; callers keep coordinates in bounds.
    fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        let offset = (y * self.width + x) * 4;
        [
            self.pixels[offset],
            self.pixels[offset + 1],
            self.pixels[offset + 2],
            self.pixels[offset + 3],
        ]
    }
}

/// Derive a city Zoom slice from the authored region isometric map.
///
/// `center_meters` is the city box centre in canonical region-space metres (origin at the region
/// centre); `city_extent_meters` and `region_extent_meters` are `(width, height)` in metres. The
/// region map's non-transparent content box is treated as the region extent; the city centre is
/// placed at `(0.5 + x / region_width, 0.5 - y / region_height)` inside it, and the crop covers
/// the city's fractional footprint (`city / region` per axis), expanded to the 350:245 aspect and
/// bilinearly resampled. Callers that have an authored `city.icon` must use it instead.
///
/// # Errors
///
/// Returns [`CityImageError`] when the map is not a supported PNG, has no visible content, or the
/// extents cannot define a positive footprint; callers then fall back to the region artwork.
pub fn derive_city_zoom(
    map_png: &[u8],
    center_meters: (f64, f64),
    city_extent_meters: (f64, f64),
    region_extent_meters: (f64, f64),
) -> Result<Vec<u8>, CityImageError> {
    let source = decode_rgba(map_png)?;
    let (bx0, by0, bx1, by1) = content_bounds(&source).ok_or(CityImageError::EmptyArtwork)?;
    let (region_w, region_h) = region_extent_meters;
    if !region_w.is_finite() || !region_h.is_finite() || region_w <= 0.0 || region_h <= 0.0 {
        return Err(CityImageError::InvalidFootprint(format!(
            "region extents must be positive, got {region_w}x{region_h}"
        )));
    }
    let (city_w, city_h) = city_extent_meters;
    if !city_w.is_finite() || !city_h.is_finite() || city_w <= 0.0 || city_h <= 0.0 {
        return Err(CityImageError::InvalidFootprint(format!(
            "city extents must be positive, got {city_w}x{city_h}"
        )));
    }
    let (bw, bh) = (bx1 - bx0, by1 - by0);
    // The launcher maps template map coordinates linearly over a 2048-unit canvas and applies
    // `kScaleDown = 0.125` for big maps (`IsBigMap`), so the region extent is the full canvas:
    // centre fraction `0.5 + x/region_w`, `0.5 - y/region_h`. `ui.isometricMap` content is the
    // drawn region, so its content box is the region extent in art pixels.
    let fx = 0.5 + center_meters.0 / region_w;
    let fy = 0.5 - center_meters.1 / region_h;
    let cx = bx0 + fx * bw;
    let cy = by0 + fy * bh;
    let frac_w = (city_w / region_w).clamp(0.0, 1.0);
    let frac_h = (city_h / region_h).clamp(0.0, 1.0);
    let (mut crop_w, mut crop_h) = ((frac_w * bw).max(1.0), (frac_h * bh).max(1.0));
    // Expand the shorter side to the retail 350:245 aspect so the footprint is never cropped and
    // the resample is uniform; then clamp to the source canvas keeping the aspect.
    if crop_w / crop_h < CITY_ZOOM_ASPECT {
        crop_w = crop_h * CITY_ZOOM_ASPECT;
    } else {
        crop_h = crop_w / CITY_ZOOM_ASPECT;
    }
    let (src_w, src_h) = (source.width as f64, source.height as f64);
    if crop_w > src_w {
        crop_w = src_w;
        crop_h = crop_w / CITY_ZOOM_ASPECT;
    }
    if crop_h > src_h {
        crop_h = src_h;
        crop_w = crop_h * CITY_ZOOM_ASPECT;
    }
    if crop_w > src_w || crop_h > src_h {
        return Err(CityImageError::InvalidFootprint(format!(
            "zoom crop {crop_w:.1}x{crop_h:.1} exceeds the {src_w:.0}x{src_h:.0} map"
        )));
    }
    let x0 = (cx - crop_w / 2.0).clamp(0.0, src_w - crop_w);
    let y0 = (cy - crop_h / 2.0).clamp(0.0, src_h - crop_h);
    let out = resample_rect(
        &source,
        x0,
        y0,
        crop_w,
        crop_h,
        CITY_ZOOM_WIDTH,
        CITY_ZOOM_HEIGHT,
    );
    encode_rgba(&out)
}

/// Crop a region artwork image (e.g. `ui.thumb`, `ui.browseSellSheet`) to the 350:245 Zoom
/// aspect and resize it to 350x245.
///
/// The largest 350:245 window that fits the visible content is centred in the content box, so a
/// square 512x512 thumbnail is cropped to 512x358 (no squashing) and downscaled; full-bleed art is
/// centre-cropped to the same aspect.
///
/// # Errors
///
/// Returns [`CityImageError`] when the image is not a supported PNG, has no visible content, or
/// cannot be resampled/encoded.
pub fn cover_city_zoom(image_png: &[u8]) -> Result<Vec<u8>, CityImageError> {
    let source = decode_rgba(image_png)?;
    let (bx0, by0, bx1, by1) = content_bounds(&source).ok_or(CityImageError::EmptyArtwork)?;
    let (bw, bh) = (bx1 - bx0, by1 - by0);
    let (crop_w, crop_h) = if bw / bh > CITY_ZOOM_ASPECT {
        (bh * CITY_ZOOM_ASPECT, bh)
    } else {
        (bw, bw / CITY_ZOOM_ASPECT)
    };
    let x0 = bx0 + (bw - crop_w) / 2.0;
    let y0 = by0 + (bh - crop_h) / 2.0;
    let out = resample_rect(
        &source,
        x0,
        y0,
        crop_w,
        crop_h,
        CITY_ZOOM_WIDTH,
        CITY_ZOOM_HEIGHT,
    );
    encode_rgba(&out)
}

/// Bounding box `(x0, y0, x1, y1)` of pixels whose alpha is non-zero; `None` for a fully
/// transparent image. Pixel coordinates span `[0, width] x [0, height]`.
fn content_bounds(image: &RgbaImage) -> Option<(f64, f64, f64, f64)> {
    let mut min_x = usize::MAX;
    let mut min_y = usize::MAX;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut found = false;
    for y in 0..image.height {
        for x in 0..image.width {
            if image.pixels[(y * image.width + x) * 4 + 3] != 0 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    found.then(|| {
        (
            min_x as f64,
            min_y as f64,
            (max_x + 1) as f64,
            (max_y + 1) as f64,
        )
    })
}

/// Bilinearly resample the source rectangle `(x0, y0, crop_w, crop_h)` to `dst_w x dst_h`.
///
/// Sampling is alpha-weighted (premultiplied in the accumulator, unpremultiplied on output) so
/// transparent margins of a diorama map do not bleed dark colour into the slab edge. Coordinates
/// outside the source clamp to the nearest edge pixel.
fn resample_rect(
    source: &RgbaImage,
    x0: f64,
    y0: f64,
    crop_w: f64,
    crop_h: f64,
    dst_w: u32,
    dst_h: u32,
) -> RgbaImage {
    let mut pixels = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let (dw, dh) = (dst_w as usize, dst_h as usize);
    for dy in 0..dh {
        let sy = y0 + (dy as f64 + 0.5) * crop_h / dh as f64 - 0.5;
        for dx in 0..dw {
            let sx = x0 + (dx as f64 + 0.5) * crop_w / dw as f64 - 0.5;
            let rgba = sample_bilinear(source, sx, sy);
            let offset = (dy * dw + dx) * 4;
            pixels[offset..offset + 4].copy_from_slice(&rgba);
        }
    }
    RgbaImage {
        width: dw,
        height: dh,
        pixels,
    }
}

/// Alpha-weighted bilinear sample at source pixel coordinates `(x, y)` (pixel centres at integer
/// coordinates); clamps to the image edge.
fn sample_bilinear(image: &RgbaImage, x: f64, y: f64) -> [u8; 4] {
    let max_x = image.width.saturating_sub(1) as f64;
    let max_y = image.height.saturating_sub(1) as f64;
    let x = x.clamp(0.0, max_x);
    let y = y.clamp(0.0, max_y);
    let x_floor = x.floor();
    let y_floor = y.floor();
    let x0 = x_floor as usize;
    let y0 = y_floor as usize;
    let x1 = (x0 + 1).min(image.width - 1);
    let y1 = (y0 + 1).min(image.height - 1);
    let tx = x - x_floor;
    let ty = y - y_floor;
    let weights = [
        ((1.0 - tx) * (1.0 - ty), x0, y0),
        (tx * (1.0 - ty), x1, y0),
        ((1.0 - tx) * ty, x0, y1),
        (tx * ty, x1, y1),
    ];
    let mut premultiplied = [0.0f64; 3];
    let mut alpha = 0.0f64;
    for (weight, px, py) in weights {
        let sample = image.pixel(px, py);
        let sample_alpha = f64::from(sample[3]) / 255.0;
        let contribution = weight * sample_alpha;
        premultiplied[0] += f64::from(sample[0]) * contribution;
        premultiplied[1] += f64::from(sample[1]) * contribution;
        premultiplied[2] += f64::from(sample[2]) * contribution;
        alpha += contribution;
    }
    if alpha <= 1e-9 {
        return [0, 0, 0, 0];
    }
    let channel = |value: f64| -> u8 { (value / alpha).round().clamp(0.0, 255.0) as u8 };
    [
        channel(premultiplied[0]),
        channel(premultiplied[1]),
        channel(premultiplied[2]),
        (alpha * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Decode a PNG into 8-bit straight-alpha RGBA. Accepts RGB, RGBA, grayscale and grayscale+alpha
/// at 8 bits per channel; palette/16-bit/indexed artwork is rejected so synthesis falls back to
/// the supplied bytes instead of guessing a palette.
fn decode_rgba(png_bytes: &[u8]) -> Result<RgbaImage, CityImageError> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder
        .read_info()
        .map_err(|error| CityImageError::Decode(error.to_string()))?;
    let info = reader.info().clone();
    if info.bit_depth != png::BitDepth::Eight {
        return Err(CityImageError::Decode(format!(
            "expected an 8-bit PNG, got {:?}/{:?}",
            info.color_type, info.bit_depth
        )));
    }
    let width = info.width as usize;
    let height = info.height as usize;
    let pixels = u64::from(info.width) * u64::from(info.height);
    if width == 0 || height == 0 || pixels > MAX_ZOOM_SOURCE_PIXELS {
        return Err(CityImageError::Decode(format!(
            "image extents {}x{} are outside the supported Zoom source bound",
            info.width, info.height
        )));
    }
    let needed = reader
        .output_buffer_size()
        .ok_or_else(|| CityImageError::Decode("decoder buffer size overflow".to_string()))?;
    let mut buffer = vec![0u8; needed];
    let frame = reader
        .next_frame(&mut buffer)
        .map_err(|error| CityImageError::Decode(error.to_string()))?;
    let data = &buffer[..frame.buffer_size()];
    let mut rgba = Vec::with_capacity(width * height * 4);
    match frame.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(data),
        png::ColorType::Rgb => {
            for rgb in data.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        png::ColorType::Grayscale => {
            for &gray in data {
                rgba.extend_from_slice(&[gray, gray, gray, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for ga in data.as_chunks::<2>().0 {
                rgba.extend_from_slice(&[ga[0], ga[0], ga[0], ga[1]]);
            }
        }
        other => {
            return Err(CityImageError::Decode(format!(
                "unsupported PNG colour type {other:?}"
            )));
        }
    }
    if rgba.len() != width * height * 4 {
        return Err(CityImageError::Decode(
            "decoded pixel buffer does not match the image extents".to_string(),
        ));
    }
    Ok(RgbaImage {
        width,
        height,
        pixels: rgba,
    })
}

/// Encode an RGBA image as a standard 8-bit RGBA PNG.
fn encode_rgba(image: &RgbaImage) -> Result<Vec<u8>, CityImageError> {
    let mut buffer = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buffer, image.width as u32, image.height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| CityImageError::Encode(error.to_string()))?;
        writer
            .write_image_data(&image.pixels)
            .map_err(|error| CityImageError::Encode(error.to_string()))?;
    }
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build an RGBA PNG from an explicit pixel function.
    fn png_with(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&pixel(x, y));
            }
        }
        encode_rgba(&RgbaImage {
            width: width as usize,
            height: height as usize,
            pixels,
        })
        .expect("encode test png")
    }

    /// Decode a PNG and sample one pixel (asserting the 350x245 Zoom dimensions).
    fn decode_zoom(bytes: &[u8]) -> RgbaImage {
        let image = decode_rgba(bytes).expect("decode zoom png");
        assert_eq!((image.width, image.height), (350, 245));
        image
    }

    #[test]
    fn derived_zoom_frames_the_city_footprint_of_a_multi_city_map() {
        // 1280x720 full-bleed map with a red west half and a green east half; two 4 km cities in
        // an 8 km region at x = -2048 and x = +2048 map to the two halves.
        let map = png_with(1280, 720, |x, _| {
            if x < 640 {
                [220, 20, 20, 255]
            } else {
                [20, 200, 20, 255]
            }
        });
        let west = decode_zoom(
            &derive_city_zoom(&map, (-2048.0, 0.0), (4096.0, 4096.0), (8192.0, 8192.0)).unwrap(),
        );
        let east = decode_zoom(
            &derive_city_zoom(&map, (2048.0, 0.0), (4096.0, 4096.0), (8192.0, 8192.0)).unwrap(),
        );
        assert_eq!(west.pixel(175, 122), [220, 20, 20, 255]);
        assert_eq!(east.pixel(175, 122), [20, 200, 20, 255]);
    }

    #[test]
    fn derived_zoom_treats_the_content_box_as_the_region_and_keeps_transparency() {
        // Transparent 1280x720 canvas with a 200x100 opaque slab centred at (640, 360), as the
        // current SuperFlat isometric art draws its diorama; an 8 km city covers the whole 8 km
        // region, so the crop is the slab (fitted to 350:245) and the corners stay transparent.
        let map = png_with(1280, 720, |x, y| {
            if (540..740).contains(&x) && (310..410).contains(&y) {
                [80, 160, 80, 255]
            } else {
                [0, 0, 0, 0]
            }
        });
        let zoom = decode_zoom(
            &derive_city_zoom(&map, (0.0, 0.0), (8192.0, 8192.0), (8192.0, 8192.0)).unwrap(),
        );
        assert_eq!(zoom.pixel(175, 122), [80, 160, 80, 255]);
        assert_eq!(
            zoom.pixel(0, 0)[3],
            0,
            "transparent margin stays transparent"
        );
    }

    #[test]
    fn cover_zoom_crops_a_square_thumbnail_without_squashing() {
        // 512x512 thumbnail: top and bottom eighths blue, the middle three quarters red; the
        // 350:245 crop is 512x358 and stays inside the red band (no blue edge, no squashing).
        let thumb = png_with(512, 512, |_, y| {
            if (64..448).contains(&y) {
                [200, 30, 30, 255]
            } else {
                [20, 20, 220, 255]
            }
        });
        let zoom = decode_zoom(&cover_city_zoom(&thumb).unwrap());
        for (x, y) in [(0, 0), (175, 122), (349, 244)] {
            assert_eq!(zoom.pixel(x, y), [200, 30, 30, 255], "pixel ({x},{y})");
        }
    }

    #[test]
    fn invalid_inputs_fail_closed_for_fallback() {
        assert!(matches!(
            derive_city_zoom(b"not a png", (0.0, 0.0), (8192.0, 8192.0), (8192.0, 8192.0)),
            Err(CityImageError::Decode(_))
        ));
        let empty = png_with(16, 16, |_, _| [0, 0, 0, 0]);
        assert!(matches!(
            derive_city_zoom(&empty, (0.0, 0.0), (8192.0, 8192.0), (8192.0, 8192.0)),
            Err(CityImageError::EmptyArtwork)
        ));
        let solid = png_with(16, 16, |_, _| [10, 20, 30, 255]);
        assert!(matches!(
            derive_city_zoom(&solid, (0.0, 0.0), (0.0, 8192.0), (8192.0, 8192.0)),
            Err(CityImageError::InvalidFootprint(_))
        ));
    }
}
