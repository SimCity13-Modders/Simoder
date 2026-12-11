#![forbid(unsafe_code)]

//! Bounded pixel sampling and wire encoding for a renderer-owned frame.

use base64::Engine;
use serde_json::json;

/// Bound the three-channel PNG and its base64 wrapper to the host ABI response size.
const WIRE_EDGE_WIDTH: u32 = 1280;
const WIRE_EDGE_HEIGHT: u32 = 720;
const MAX_PNG_BYTES: usize = 3_000_000;

/// A sampled RGB image, with both its wire extent and corresponding back-buffer extent.
pub(crate) struct RendererFrame {
    native_width: u32,
    native_height: u32,
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

impl RendererFrame {
    /// Sample the full back buffer without upscaling or distorting its aspect ratio.
    ///
    /// Pixel lookups receive bounded source coordinates. Large buffers are reduced before
    /// allocating a wire-sized RGB image.
    pub(crate) fn sample(
        native_width: u32,
        native_height: u32,
        mut pixel: impl FnMut(u32, u32) -> [u8; 3],
    ) -> Option<Self> {
        if native_width == 0 || native_height == 0 {
            return None;
        }
        let reduction = (f64::from(native_width) / f64::from(WIRE_EDGE_WIDTH))
            .max(f64::from(native_height) / f64::from(WIRE_EDGE_HEIGHT))
            .max(1.0);
        let width = ((f64::from(native_width) / reduction) as u32).max(1);
        let height = ((f64::from(native_height) / reduction) as u32).max(1);
        let mut rgb = Vec::new();
        rgb.try_reserve_exact((width * height * 3) as usize).ok()?;
        for y in 0..height {
            let source_y = sample_coordinate(y, height, native_height);
            for x in 0..width {
                let source_x = sample_coordinate(x, width, native_width);
                rgb.extend(pixel(source_x, source_y));
            }
        }
        Some(Self {
            native_width,
            native_height,
            width,
            height,
            rgb,
        })
    }

    /// Encode the image on the requesting thread after releasing the native surface.
    pub(crate) fn reply(&self, id: u64, captured_at_unix_ms: u64) -> Option<String> {
        let mut png_bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut png_bytes, self.width, self.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fastest);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&self.rgb).ok()?;
        writer.finish().ok()?;
        if png_bytes.len() > MAX_PNG_BYTES {
            return None;
        }
        Some(
            json!({
                "ok": true,
                "result": {
                    "metadata": {
                        "captureId": format!("{id:016x}"),
                    "capturedAtUnixMs": captured_at_unix_ms,
                        "width": self.width,
                        "height": self.height,
                        "frameWidth": self.native_width,
                        "frameHeight": self.native_height,
                        "source": "d3d9_back_buffer"
                    },
                    "pngBase64": base64::engine::general_purpose::STANDARD.encode(png_bytes)
                }
            })
            .to_string(),
        )
    }
}

/// Use the center of each destination pixel in the unscaled buffer.
fn sample_coordinate(position: u32, output_extent: u32, source_extent: u32) -> u32 {
    (((2 * u64::from(position) + 1) * u64::from(source_extent)) / (2 * u64::from(output_extent)))
        as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_reply_keeps_identity_dimensions_and_pixel_channels() {
        let frame = RendererFrame::sample(
            2,
            1,
            |x, _| if x == 0 { [12, 34, 56] } else { [78, 90, 123] },
        )
        .unwrap();
        let body: serde_json::Value = serde_json::from_str(&frame.reply(41, 12).unwrap()).unwrap();
        let result = &body["result"];
        assert_eq!(result["metadata"]["captureId"], "0000000000000029");
        assert_eq!(result["metadata"]["width"], 2);
        let png = base64::engine::general_purpose::STANDARD
            .decode(result["pngBase64"].as_str().unwrap())
            .unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut decoded = [0; 6];
        reader.next_frame(&mut decoded).unwrap();
        assert_eq!(decoded, [12, 34, 56, 78, 90, 123]);
    }

    #[test]
    fn samples_inside_wide_and_tall_buffers() {
        let wide = RendererFrame::sample(7680, 1440, |x, y| {
            assert!(x < 7680 && y < 1440);
            [0; 3]
        })
        .unwrap();
        assert_eq!((wide.width, wide.height), (1280, 240));
        let tall = RendererFrame::sample(1080, 2160, |x, y| {
            assert!(x < 1080 && y < 2160);
            [0; 3]
        })
        .unwrap();
        assert_eq!((tall.width, tall.height), (360, 720));
        assert!(RendererFrame::sample(0, 1, |_, _| unreachable!()).is_none());
    }
}
