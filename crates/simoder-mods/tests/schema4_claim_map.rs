//! Claim-map geometry, claim-card Zoom and city-list group contracts.
//!
//! The retail launcher claim map (`696447EA.js` `IsometricMapController`) maps template
//! `map.cities`/`boxes`/`map.greatWorks` x/y linearly over a 2048-unit canvas and scales big maps
//! by `kScaleDown = 0.125` (`IsBigMap`: any `|x|` or `|y|` > 1024), i.e. the claim-map frame is a
//! fixed 16 km (`±8192` units) frame. Schema 4 `[map]` authors canonical region-centre metres;
//! regions within 16 km (including the 8 km Confluence class) keep those metres unchanged in the
//! retail declaration rows, while larger regions are scaled down by `16384 / region extent`;
//! `mapGeometry`, the city-list `F01DE4B1` and the region EGB keep canonical region-space metres.
//!
//! The selected city picture is the retail `{template}_{uid}_Zoom` PNG (350x245): an authored
//! `city.icon` wins; otherwise synthesis derives it from `ui.isometricMap` by cropping the city
//! footprint and resizing to 350x245; `ui.thumb`/`ui.browseSellSheet` are resized fallbacks.

mod common;

use std::fs;

use common::schema4::*;
use simoder_mods::schema4::{
    RetailTemplate, SynthesisPlan, city_list_payload_for_cities, fnv1_name_hash, fnv1a_32,
    plan_region,
};

const REGION: &str = "superflat";
const CITY: &str = "superflat-city";

/// Encode an RGBA PNG from a pixel function (tests need 8-bit artwork; the shared fixture PNGs are
/// 16-bit rasters which the claim-card decoder deliberately rejects).
fn rgba_png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            pixels.extend_from_slice(&pixel(x, y));
        }
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer.write_image_data(&pixels).expect("png data");
    }
    out
}

/// Decode a PNG and return its `(width, height, rgba)` pixels.
fn decode_png(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info().expect("png info");
    let info = reader.info().clone();
    let mut buffer = vec![0u8; reader.output_buffer_size().expect("png buffer")];
    let frame = reader.next_frame(&mut buffer).expect("png frame");
    assert_eq!(frame.color_type, png::ColorType::Rgba);
    assert_eq!(frame.bit_depth, png::BitDepth::Eight);
    (
        info.width,
        info.height,
        buffer[..frame.buffer_size()].to_vec(),
    )
}

/// Pixel at `(x, y)` of a decoded RGBA buffer.
fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * width + x) * 4) as usize;
    [
        pixels[offset],
        pixels[offset + 1],
        pixels[offset + 2],
        pixels[offset + 3],
    ]
}

struct ClaimFixture {
    extent: u32,
    city_side: u32,
    city_icon: bool,
    map_png: Option<Vec<u8>>,
    thumb_png: Option<Vec<u8>>,
    browse_png: Option<Vec<u8>>,
    map_entries: Option<String>,
}

impl ClaimFixture {
    fn new(extent: u32) -> Self {
        Self {
            extent,
            city_side: 8192,
            city_icon: false,
            map_png: None,
            thumb_png: None,
            browse_png: None,
            map_entries: None,
        }
    }

    fn build(&self, cities: &[(&str, f64, f64)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        write(root, "mod.toml", manifest(&[REGION]).as_bytes());
        let mut region_text = region_toml(REGION)
            .replace(
                "widthMeters = 8192",
                &format!("widthMeters = {}", self.extent),
            )
            .replace(
                "heightMeters = 8192",
                &format!("heightMeters = {}", self.extent),
            );
        if self.thumb_png.is_none() {
            region_text = region_text.replace("\"ui.thumb\" = \"images/thumb.png\"\n", "");
        }
        if self.map_png.is_none() {
            region_text = region_text.replace("\"ui.isometricMap\" = \"images/map.png\"\n", "");
        }
        if self.browse_png.is_some() {
            region_text.push_str("\"ui.browseSellSheet\" = \"images/browse-sell-sheet.png\"\n");
        }
        if let Some(entries) = &self.map_entries {
            region_text.push_str(&format!("\n[map]\n{entries}"));
        }
        write(
            root,
            &format!("regions/{REGION}/region.toml"),
            region_text.as_bytes(),
        );
        write(
            root,
            "images/icon.png",
            &rgba_png(2, 2, |_, _| [1, 2, 3, 255]),
        );
        if let Some(png) = &self.thumb_png {
            write(root, "images/thumb.png", png);
        }
        if let Some(png) = &self.map_png {
            write(root, "images/map.png", png);
        }
        if let Some(png) = &self.browse_png {
            write(root, "images/browse-sell-sheet.png", png);
        }
        if self.city_icon {
            write(
                root,
                "images/city.png",
                &rgba_png(4, 3, |_, _| [9, 8, 7, 255]),
            );
        }
        for (name, _, _) in cities {
            let mut city_text = city_toml(name)
                .replace(
                    "widthMeters = 8192",
                    &format!("widthMeters = {}", self.city_side),
                )
                .replace(
                    "heightMeters = 8192",
                    &format!("heightMeters = {}", self.city_side),
                );
            if !self.city_icon {
                city_text = city_text.replace("icon = \"images/city.png\"\n", "");
            }
            write(
                root,
                &format!("regions/{REGION}/cities/{name}/city.toml"),
                city_text.as_bytes(),
            );
        }
        dir
    }
}

fn entry<'a>(plan: &'a SynthesisPlan, role: &str, city: Option<&str>) -> &'a [u8] {
    let entry = plan
        .entries
        .iter()
        .find(|entry| entry.role() == role && entry.city() == city)
        .unwrap_or_else(|| panic!("missing role {role} city {city:?}"));
    entry.data.as_slice()
}

fn map_cities(entries: &[(&str, f64, f64)]) -> String {
    let mut text = String::new();
    for (city, x, y) in entries {
        text.push_str(&format!(
            "[[map.cities]]\ncity = \"{city}\"\nxMeters = {x}\nyMeters = {y}\n"
        ));
    }
    text
}

#[test]
fn retail_map_and_boxes_use_the_16km_claim_map_frame_while_geometry_stays_canonical() {
    let _ = common::game_data::ensure_game_data();
    // The retail launcher claim map shrinks big maps by kScaleDown=0.125 over a ±8192-unit
    // (16 km) frame. A 32 km region is larger than that frame, so its coordinates are scaled
    // down by 16384/extent = x0.5: canonical (-8192, 4096) -> (-4096, 2048). Regions within the
    // 16 km frame keep their canonical metres unchanged: retail Confluence is 8 km and stores
    // its city map rows at the same coordinates as its region anchors (e.g. Whitewater at
    // 1024, 760), not doubled; upscaling 8 km rows made every city miss its regional anchor and
    // load at the first city. A 4 km city at (2048, 0) in an 8 km region stays
    // (-2048, 0).
    let cases: [(u32, u32, f64, f64, i64, i64); 3] = [
        (32768, 8192, -8192.0, 4096.0, -4096, 2048),
        (32768, 8192, 12288.0, -12288.0, 6144, -6144),
        (8192, 4096, -2048.0, 0.0, -2048, 0),
    ];
    for (extent, city_side, x, y, retail_x, retail_y) in cases {
        let mut fixture = ClaimFixture::new(extent);
        fixture.city_side = city_side;
        fixture.map_entries = Some(map_cities(&[(CITY, x, y)]));
        let dir = fixture.build(&[(CITY, x, y)]);
        let region = only_region(dir.path());
        let plan = plan_region(dir.path(), &region).expect("plan builds");
        let declaration: serde_json::Value =
            serde_json::from_slice(entry(&plan, "region.declaration", None))
                .expect("declaration JSON");
        assert_eq!(
            declaration["boxes"][0]["x"], retail_x,
            "extent {extent} boxes x"
        );
        assert_eq!(
            declaration["boxes"][0]["y"], retail_y,
            "extent {extent} boxes y"
        );
        assert_eq!(
            declaration["map"]["cities"][0]["x"], retail_x,
            "extent {extent} map x"
        );
        assert_eq!(
            declaration["map"]["cities"][0]["y"], retail_y,
            "extent {extent} map y"
        );
        // Canonical geometry and the city-list Vector2 keep the authored region-space metres.
        assert_eq!(declaration["mapGeometry"]["cities"][0]["xMeters"], x);
        assert_eq!(declaration["mapGeometry"]["cities"][0]["yMeters"], y);
        let retail = RetailTemplate::for_region(REGION);
        let uid = simoder_mods::schema4::STRUCTURAL_CITY_UID;
        let env = simoder_mods::schema4::STRUCTURAL_CITY_ENVIRONMENT;
        assert_eq!(
            entry(&plan, "region.city-list", None),
            city_list_payload_for_cities(&retail, &[(uid, env, [x as f32, y as f32])]).as_slice(),
            "extent {extent} city-list keeps canonical metres"
        );
    }
}

#[test]
fn retail_map_normalizes_great_work_positions_too() {
    let _ = common::game_data::ensure_game_data();
    // Same 16 km frame as `map.cities` (`DrawCityPlates` uses `GetScreenCoord` for greatWorks):
    // a 32 km region Great Work at canonical (0, 8192) is emitted as y=4096; mapGeometry stays 8192.
    let mut fixture = ClaimFixture::new(32768);
    fixture.map_entries = Some(format!(
        "{}[[map.greatWorks]]\nid = \"gw1\"\nxMeters = 0.0\nyMeters = 8192.0\n",
        map_cities(&[(CITY, 0.0, 0.0)])
    ));
    let dir = fixture.build(&[(CITY, 0.0, 0.0)]);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan builds");
    let declaration: serde_json::Value =
        serde_json::from_slice(entry(&plan, "region.declaration", None)).expect("declaration JSON");
    assert_eq!(declaration["map"]["greatWorks"][0]["x"], 0);
    assert_eq!(declaration["map"]["greatWorks"][0]["y"], 4096);
    assert_eq!(
        declaration["mapGeometry"]["greatWorks"][0]["yMeters"],
        8192.0
    );
}

#[test]
fn claim_zoom_is_derived_from_the_region_isometric_map() {
    let _ = common::game_data::ensure_game_data();
    // 1280x720 transparent diorama with a centred 400x200 green slab; the 8 km city covers the
    // whole 8 km region, so the derived 350x245 Zoom is the slab crop and the corners stay clear.
    let map_png = rgba_png(1280, 720, |x, y| {
        if (440..840).contains(&x) && (260..460).contains(&y) {
            [70, 150, 80, 255]
        } else {
            [0, 0, 0, 0]
        }
    });
    let thumb_png = rgba_png(512, 512, |_, _| [10, 20, 240, 255]);
    let mut fixture = ClaimFixture::new(8192);
    fixture.map_entries = Some(map_cities(&[(CITY, 0.0, 0.0)]));
    fixture.map_png = Some(map_png);
    fixture.thumb_png = Some(thumb_png.clone());
    let dir = fixture.build(&[(CITY, 0.0, 0.0)]);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan builds");
    let retail = RetailTemplate::for_region(REGION);
    let zoom_entry = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.zoom")
        .expect("derived claim-card Zoom");
    assert_eq!(
        zoom_entry.resource,
        retail.city_zoom(simoder_mods::schema4::STRUCTURAL_CITY_UID)
    );
    assert!(
        !plan.entries.iter().any(|entry| entry.role() == "city.icon"),
        "no authored city.icon entry"
    );
    let (width, height, pixels) = decode_png(&zoom_entry.data);
    assert_eq!((width, height), (350, 245));
    assert_ne!(zoom_entry.data, thumb_png, "region map crop, not the thumb");
    assert_eq!(
        pixel(&pixels, width, 175, 122),
        [70, 150, 80, 255],
        "centre is the map slab"
    );
    assert_eq!(
        pixel(&pixels, width, 0, 0)[3],
        0,
        "transparent map margin stays clear"
    );
}

#[test]
fn claim_zoom_follows_each_city_position_on_a_multi_city_map() {
    let _ = common::game_data::ensure_game_data();
    // 8 km region, two 4 km cities at (-2048, 0) and (2048, 0); the full-bleed map is red on the
    // west half and green on the east half, so each city Zoom samples its own half.
    let map_png = rgba_png(1280, 720, |x, _| {
        if x < 640 {
            [220, 20, 20, 255]
        } else {
            [20, 200, 20, 255]
        }
    });
    let mut fixture = ClaimFixture::new(8192);
    fixture.city_side = 4096;
    fixture.map_entries = Some(map_cities(&[("west", -2048.0, 0.0), ("east", 2048.0, 0.0)]));
    fixture.map_png = Some(map_png);
    let dir = fixture.build(&[("west", -2048.0, 0.0), ("east", 2048.0, 0.0)]);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan builds");
    for (city, expected) in [("west", [220, 20, 20, 255]), ("east", [20, 200, 20, 255])] {
        let zoom = entry(&plan, "city.zoom", Some(city));
        let (width, height, pixels) = decode_png(zoom);
        assert_eq!((width, height), (350, 245));
        assert_eq!(
            pixel(&pixels, width, 175, 122),
            expected,
            "{city} Zoom colour"
        );
    }
}

#[test]
fn claim_zoom_prefers_an_authored_city_icon_and_resizes_the_artwork_fallback() {
    let _ = common::game_data::ensure_game_data();
    // Authored city.icon: passed through unchanged at the Zoom TGI.
    let mut with_icon = ClaimFixture::new(8192);
    with_icon.city_icon = true;
    with_icon.map_entries = Some(map_cities(&[(CITY, 0.0, 0.0)]));
    with_icon.map_png = Some(rgba_png(16, 16, |_, _| [1, 2, 3, 255]));
    let dir = with_icon.build(&[(CITY, 0.0, 0.0)]);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan builds");
    let icon_entry = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.icon")
        .expect("authored city.icon entry");
    assert_eq!(
        icon_entry.data,
        fs::read(dir.path().join("images/city.png")).expect("city icon bytes"),
        "authored city.icon is passed through"
    );
    assert!(!plan.entries.iter().any(|entry| entry.role() == "city.zoom"));

    // No map.png: the square 512x512 thumb is cropped to 350:245 and resized to 350x245.
    let thumb_png = rgba_png(512, 512, |_, _| [200, 30, 30, 255]);
    let mut thumb_only = ClaimFixture::new(8192);
    thumb_only.map_entries = Some(map_cities(&[(CITY, 0.0, 0.0)]));
    thumb_only.thumb_png = Some(thumb_png.clone());
    let dir = thumb_only.build(&[(CITY, 0.0, 0.0)]);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan builds");
    let zoom = entry(&plan, "city.zoom", Some(CITY));
    let (width, height, pixels) = decode_png(zoom);
    assert_eq!((width, height), (350, 245));
    assert_ne!(
        zoom,
        thumb_png.as_slice(),
        "thumb is resized, not passed through at 512x512"
    );
    assert_eq!(pixel(&pixels, width, 175, 122), [200, 30, 30, 255]);

    // No map, no thumb, no browse sheet: no Zoom entry (retail "?" baseline, no fake bytes).
    let mut bare = ClaimFixture::new(8192);
    bare.map_entries = Some(map_cities(&[(CITY, 0.0, 0.0)]));
    let dir = bare.build(&[(CITY, 0.0, 0.0)]);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan builds");
    assert!(!plan.entries.iter().any(|entry| entry.role() == "city.zoom"));
    assert!(!plan.entries.iter().any(|entry| entry.role() == "city.icon"));
}

#[test]
fn retail_city_list_group_derives_from_the_region_descriptor_numeric_id() {
    let _ = common::game_data::ensure_game_data();
    // Retail RT0 Sawyer: region group 0xBC357A2B = fnv1_lower("257367589") and its city list
    // `00B1B104:CB1D7B64:2B9C480C` = fnv1_lower("00000000_citylist_257367589") | 0x80000000.
    // The engine resolves the city list from the region descriptor numeric id
    // (`prop.region.numeric_id`); Schema 4 emits that descriptor with `region_numeric_id` and derives the
    // city-list group through the same formula, so descriptor and city-list stay paired.
    assert_eq!(fnv1_name_hash("257367589"), 0xBC35_7A2B);
    let sawyer = RetailTemplate::new("Sawyer", "sawyer", "257367589");
    assert_eq!(sawyer.city_list_group(), 0xCB1D_7B64);
    assert_eq!(sawyer.region_numeric_id(), "257367589");
    // Shipped SuperFlat anchor: numeric id 1840525230 -> city-list group A53A3CF6 (the same
    // numeric id derives the shipped region group 0x6BEC5DFF; the catalog key 2012907934 is a
    // different hash).
    let shipped = RetailTemplate::new("OpenSCPHalfCoast", "openscp_halfcoast", "1840525230");
    assert_eq!(fnv1_name_hash("1840525230"), 0x6BEC_5DFF);
    assert_eq!(shipped.city_list_group(), 0xA53A_3CF6);
    // Custom region: numeric id = FNV-1a-32(slug), and city-list/descriptor use that id.
    let custom = RetailTemplate::for_region(REGION);
    let numeric = fnv1a_32(b"superflat").to_string();
    assert_eq!(custom.region_numeric_id(), numeric);
    assert_eq!(
        custom.city_list_group(),
        fnv1_name_hash(&format!("00000000_citylist_{numeric}")) | 0x8000_0000
    );
    let mut fixture = ClaimFixture::new(8192);
    fixture.map_entries = Some(map_cities(&[(CITY, 0.0, 0.0)]));
    let dir = fixture.build(&[(CITY, 0.0, 0.0)]);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan builds");
    let city_list = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "region.city-list")
        .expect("city list entry");
    assert_eq!(city_list.resource, custom.city_list());
    assert_eq!(city_list.resource.group, custom.city_list_group());
}
