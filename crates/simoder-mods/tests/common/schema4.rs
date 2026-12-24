//! Schema 4 region-mod fixture helpers shared by the `schema4_*` integration suites.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::game_data::SYNTHETIC_CONFLUENCE_CITY_CENTERS;
pub use simoder_mods::schema4::REGION_TERRAIN_FIELD_PX;
use simoder_mods::schema4::{
    RegionOutcome, RegionRejection, RegionSource, load_region_mod, parse_shared_plot_document,
};

/// Write one mod-relative fixture file, creating parent directories.
pub fn write(root: &Path, relative: &str, content: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("fixture directory");
    }
    fs::write(path, content).expect("fixture file");
}

/// Schema 4 `mod.toml` declaring `regions` in order.
pub fn manifest(regions: &[&str]) -> String {
    let mut text = String::from("schemaVersion = 4\ncontract = \"simoder.region\"\n");
    for region in regions {
        text.push_str(&format!("\n[[regions]]\nname = \"{region}\"\n"));
    }
    text
}

/// Valid `region.toml` for a region whose identity equals its folder name.
pub fn region_toml(name: &str) -> String {
    format!(
        "name = \"{name}\"\n\
         levelNameKey = \"region.{name}.name\"\n\
         levelDescriptionKey = \"region.{name}.description\"\n\
         icon = \"images/icon.png\"\n\
         widthMeters = 8192\n\
         heightMeters = 8192\n\
         \n\
         [imageSlots]\n\
         \"ui.thumb\" = \"images/thumb.png\"\n\
         \"ui.isometricMap\" = \"images/map.png\"\n"
    )
}

/// Valid `city.toml` for an 8 km square city with the 1024 px raster class.
pub fn city_toml(name: &str) -> String {
    format!(
        "name = \"{name}\"\n\
         nameKey = \"city.{name}.name\"\n\
         descriptionKey = \"city.{name}.description\"\n\
         icon = \"images/city.png\"\n\
         widthMeters = 8192\n\
         heightMeters = 8192\n\
         rasterWidth = 1024\n\
         rasterHeight = 1024\n\
         deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]\n\
         \n\
         [rasters]\n\
         \"deposits.ore\" = 1024\n"
    )
}

/// Encoded uniform region `terrain.png` (`4096²` L16, south-first) of one word value, cached
/// once per value and test binary.
///
/// A zero region field yields city F0 = 0, EcoMap terrain = 0 and plot anchor `-1024` — the same
/// values the retired per-city zero `height.png` used to produce — without re-encoding 32 MiB of
/// samples in every test.
pub fn solid_region_terrain_png(value: u16) -> &'static [u8] {
    static CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<u16, &'static [u8]>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = cache.lock().expect("region terrain cache lock");
    if let Some(bytes) = guard.get(&value) {
        return bytes;
    }
    let side = REGION_TERRAIN_FIELD_PX as usize;
    let words = vec![value; side * side];
    let bytes: &'static [u8] = Box::leak(
        grayscale16_png_words(REGION_TERRAIN_FIELD_PX, REGION_TERRAIN_FIELD_PX, &words)
            .into_boxed_slice(),
    );
    guard.insert(value, bytes);
    bytes
}

/// Encoded all-zero region `terrain.png`, cached once per test binary.
pub fn zero_region_terrain_png() -> &'static [u8] {
    solid_region_terrain_png(0)
}

/// Write an all-zero region-scale `terrain.png` under `root/regions/<region>/`.
pub fn write_region_terrain(root: &Path, region: &str) {
    write(
        root,
        &format!("regions/{region}/terrain.png"),
        zero_region_terrain_png(),
    );
}

/// Write a uniform-value region-scale `terrain.png` under `root/regions/<region>/`.
pub fn write_region_terrain_solid(root: &Path, region: &str, value: u16) {
    write(
        root,
        &format!("regions/{region}/terrain.png"),
        solid_region_terrain_png(value),
    );
}

/// Region-space F0 crop origin `(row0, col0)` (south-first `4096²`, 8 m/px) for an aligned city box.
///
/// F0 cell 0's centre is `4 m` inside the city's south-west corner, so the region pixel index is
/// `2048 + centre / 8 - side / 16` on each axis. Returns `None` when the box is off-grid or does
/// not fit the fixed region field; such cities sample the region field bilinearly instead.
pub fn region_f0_origin(center_x: f64, center_y: f64, side_meters: u32) -> Option<(usize, usize)> {
    let side = REGION_TERRAIN_FIELD_PX as f64;
    let f0 = (side_meters / 8) as usize;
    let half = f64::from(side_meters) / 16.0;
    let col = side / 2.0 + center_x / 8.0 - half;
    let row = side / 2.0 + center_y / 8.0 - half;
    let fits = |origin: f64| {
        origin.is_finite() && origin.fract() == 0.0 && origin >= 0.0 && origin + f0 as f64 <= side
    };
    (fits(col) && fits(row)).then_some((row as usize, col as usize))
}

/// Stamp an aligned city box's F0 field into a south-first `4096²` region field.
///
/// `value(row, col)` receives the city's F0 cell coordinates (`row 0` = south edge).
///
/// # Panics
///
/// Panics when the city box is not aligned to the 8 m/px region grid or overflows the field.
pub fn stamp_region_city_f0(
    region: &mut [u16],
    center_x: f64,
    center_y: f64,
    side_meters: u32,
    value: impl Fn(usize, usize) -> u16,
) {
    let region_side = REGION_TERRAIN_FIELD_PX as usize;
    assert_eq!(
        region.len(),
        region_side * region_side,
        "region terrain word count"
    );
    let (row0, col0) = region_f0_origin(center_x, center_y, side_meters).unwrap_or_else(|| {
        panic!("city box ({center_x}, {center_y}) side {side_meters} is off-grid")
    });
    let f0 = (side_meters / 8) as usize;
    for row in 0..f0 {
        for col in 0..f0 {
            region[(row0 + row) * region_side + col0 + col] = value(row, col);
        }
    }
}

/// Write a region-scale `terrain.png` from row-major south-first `4096²` words.
///
/// # Panics
///
/// Panics when `words.len() != 4096 × 4096`.
pub fn write_region_terrain_words(root: &Path, region: &str, words: &[u16]) {
    let side = REGION_TERRAIN_FIELD_PX;
    assert_eq!(
        words.len(),
        (side as usize) * (side as usize),
        "region terrain word count"
    );
    write(
        root,
        &format!("regions/{region}/terrain.png"),
        &grayscale16_png_words(side, side, words),
    );
}

/// Write `regions/<region>/region.toml` and `regions/<region>/cities/<city>/city.toml`.
pub fn write_region(root: &Path, region: &str, region_text: &str, city: &str, city_text: &str) {
    write(
        root,
        &format!("regions/{region}/region.toml"),
        region_text.as_bytes(),
    );
    write(
        root,
        &format!("regions/{region}/cities/{city}/city.toml"),
        city_text.as_bytes(),
    );
}

/// One valid mod with a single `superflat` region and city.
pub fn valid_mod() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    write(dir.path(), "mod.toml", manifest(&["superflat"]).as_bytes());
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city"),
    );
    dir
}

/// Write one complete Schema 4 mod directory under `root/<mod_dir_name>` with one 8 km city per
/// region: manifest, region/city TOML, shared images and coal/ore masks.
///
/// `city.egb`, `terrain.png` and `control.png` are omitted so synthesis covers the derived
/// artifacts and the synthesized city/region states; callers that pin a region-derived F0 anchor
/// write `terrain.png` explicitly (e.g. `write_region_terrain`).
pub fn write_complete_mod(root: &Path, mod_dir_name: &str, regions: &[&str]) -> std::path::PathBuf {
    let mod_root = root.join(mod_dir_name);
    write(&mod_root, "mod.toml", manifest(regions).as_bytes());
    let png_1 = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(&mod_root, image, &png_1);
    }
    for region in regions {
        let city = format!("{region}-city");
        write_region(
            &mod_root,
            region,
            &region_toml(region),
            &city,
            &city_toml(&city),
        );
        let city_dir = format!("regions/{region}/cities/{city}");
        let raster = grayscale16_png(1024, 1024);
        write(&mod_root, &format!("{city_dir}/masks/coal.png"), &raster);
        write(&mod_root, &format!("{city_dir}/masks/ore.png"), &raster);
    }
    mod_root
}

/// Load `dir` and return its single valid region.
pub fn only_region(dir: &Path) -> RegionSource {
    let loaded = load_region_mod(dir).expect("mod loads");
    let mut valid: Vec<RegionSource> = loaded
        .outcomes()
        .iter()
        .filter_map(|outcome| match outcome {
            RegionOutcome::Valid(region) => Some(region.clone()),
            RegionOutcome::Rejected(_) => None,
        })
        .collect();
    assert_eq!(valid.len(), 1, "expected exactly one valid region");
    valid.remove(0)
}

/// Load `dir` (mod level must succeed) and return its single region rejection.
pub fn rejection(dir: &Path) -> RegionRejection {
    let loaded = load_region_mod(dir).expect("mod-level load succeeds");
    let rejected: Vec<_> = loaded.rejections().cloned().collect();
    assert_eq!(
        rejected.len(),
        1,
        "expected exactly one rejected region: {rejected:?}"
    );
    rejected.into_iter().next().expect("one rejection")
}

/// Encode a lossless 16-bit greyscale PNG block of `width × height` zeros (the raster format).
pub fn grayscale16_png(width: u32, height: u32) -> Vec<u8> {
    encode_png(
        width,
        height,
        png::ColorType::Grayscale,
        png::BitDepth::Sixteen,
    )
}

/// Encode a solid 8-bit RGB PNG (eco fixture: R=soil, G=forest/tree density, B=groundwater).
pub fn rgb8_solid_png(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut buffer = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buffer, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("synthetic RGB8 PNG header");
        let mut data = Vec::with_capacity((width as usize) * (height as usize) * 3);
        for _ in 0..(width as usize) * (height as usize) {
            data.extend_from_slice(&rgb);
        }
        writer
            .write_image_data(&data)
            .expect("synthetic RGB8 PNG data");
    }
    buffer
}

/// Encode an 8-bit greyscale PNG, which the contract must refuse.
pub fn grayscale8_png(width: u32, height: u32) -> Vec<u8> {
    encode_png(
        width,
        height,
        png::ColorType::Grayscale,
        png::BitDepth::Eight,
    )
}

/// Encode a 16-bit RGB PNG, which the contract must refuse as non-single-channel.
pub fn rgb16_png(width: u32, height: u32) -> Vec<u8> {
    encode_png(width, height, png::ColorType::Rgb, png::BitDepth::Sixteen)
}

fn encode_png(width: u32, height: u32, color: png::ColorType, depth: png::BitDepth) -> Vec<u8> {
    let mut buffer = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buffer, width, height);
        encoder.set_color(color);
        encoder.set_depth(depth);
        let mut writer = encoder.write_header().expect("synthetic PNG header");
        let channels = match color {
            png::ColorType::Grayscale => 1,
            png::ColorType::Rgb => 3,
            other => panic!("unsupported synthetic colour type {other:?}"),
        };
        let bytes_per_sample = match depth {
            png::BitDepth::Eight => 1,
            png::BitDepth::Sixteen => 2,
            other => panic!("unsupported synthetic bit depth {other:?}"),
        };
        let length = width as usize * height as usize * channels * bytes_per_sample;
        writer
            .write_image_data(&vec![0_u8; length])
            .expect("synthetic PNG data");
    }
    buffer
}

/// Encode a lossless 16-bit greyscale PNG from row-major `words` (big-endian samples on the wire).
pub fn grayscale16_png_words(width: u32, height: u32, words: &[u16]) -> Vec<u8> {
    assert_eq!(
        words.len(),
        width as usize * height as usize,
        "synthetic mask word count"
    );
    let mut buffer = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buffer, width, height);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Sixteen);
        let mut writer = encoder.write_header().expect("synthetic PNG header");
        let mut data = Vec::with_capacity(words.len() * 2);
        for word in words {
            data.extend_from_slice(&word.to_be_bytes());
        }
        writer.write_image_data(&data).expect("synthetic PNG data");
    }
    buffer
}

/// Build a self-contained 5-city Confluence-shape mod (canonical centres, 2 km cities, uniform
/// 3000 region terrain, coal mask per city, one city road each, tracked shared-plot declaration)
/// for plan tests.
///
/// The region is named `confluence-s4`; callers pin its city uids through an [`AllocationState`]
/// keyed `confluence-s4/city-1026..=city-1030` when exercising the retail low-uid shared-plot
/// path.
pub fn write_confluence_test_mod(root: &Path) -> PathBuf {
    let mod_root = root.join("confluence-test");
    write(
        &mod_root,
        "mod.toml",
        manifest(&["confluence-s4"]).as_bytes(),
    );
    let png = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(&mod_root, image, &png);
    }
    let mut region = String::from(
        "name = \"confluence-s4\"\n\
         levelNameKey = \"region.confluence-s4.name\"\n\
         levelDescriptionKey = \"region.confluence-s4.description\"\n\
         icon = \"images/icon.png\"\n\
         widthMeters = 8192\n\
         heightMeters = 8192\n\n\
         [imageSlots]\n\
         \"ui.thumb\" = \"images/thumb.png\"\n\
         \"ui.isometricMap\" = \"images/map.png\"\n\n\
         [map]\n",
    );
    for (index, (x, y)) in SYNTHETIC_CONFLUENCE_CITY_CENTERS.iter().enumerate() {
        region.push_str(&format!(
            "[[map.cities]]\ncity = \"city-{}\"\nxMeters = {x}\nyMeters = {y}\n",
            1026 + index
        ));
    }
    region.push_str(
        "[[map.greatWorks]]\nid = \"gw1\"\nname = \"Region_GreatWorks_Empty\"\n\
         widthMeters = 1024\nheightMeters = 1024\nxMeters = 2684\nyMeters = 2773\n",
    );
    write(
        &mod_root,
        "regions/confluence-s4/region.toml",
        region.as_bytes(),
    );
    let coal = vec![20_000_u16; 1024 * 1024];
    let coal_png = grayscale16_png_words(1024, 1024, &coal);
    // Uniform 3000 region terrain matches the old per-city height fixture: every city crop is
    // 3000, the state terrain is 3000 and the plot anchor stays `-930.25`.
    write_region_terrain_words(
        &mod_root,
        "confluence-s4",
        &vec![3000_u16; (REGION_TERRAIN_FIELD_PX as usize) * (REGION_TERRAIN_FIELD_PX as usize)],
    );
    // Portals must sit on the declared Confluence destination hubs (pair marker1 of every pair
    // targeting the city); the EP1 geometry contract rejects portals anywhere else. The shared-plot
    // declaration is read first so the road/portal fixture follows the tracked hubs.
    let tracked = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/shared_plot/confluence-shared-plot.toml");
    let shared_plot = fs::read(&tracked).expect("tracked Confluence shared-plot declaration");
    let declaration = parse_shared_plot_document(
        std::str::from_utf8(&shared_plot).expect("shared-plot declaration is UTF-8"),
        "tests/fixtures/shared_plot/confluence-shared-plot.toml",
    )
    .expect("tracked Confluence shared-plot declaration parses");
    let mut routes = String::new();
    for (index, (x, y)) in SYNTHETIC_CONFLUENCE_CITY_CENTERS.iter().enumerate() {
        let city = format!("city-{}", 1026 + index);
        let dir = format!("regions/confluence-s4/cities/{city}");
        let city_toml = format!(
            "name = \"{city}\"\nnameKey = \"city.confluence-s4-{city}.name\"\n\
             descriptionKey = \"city.confluence-s4-{city}.description\"\n\
             widthMeters = 2048\nheightMeters = 2048\nrasterWidth = 1024\nrasterHeight = 1024\n\
             deposits = [\"city.deposits.coal\"]\n"
        );
        write(&mod_root, &format!("{dir}/city.toml"), city_toml.as_bytes());
        write(&mod_root, &format!("{dir}/masks/coal.png"), &coal_png);
        let pair = declaration
            .pairs
            .iter()
            .find(|pair| pair.to == city)
            .unwrap_or_else(|| panic!("tracked shared-plot declaration has no pair to {city}"));
        let (portal_x, portal_y) = (pair.marker_1.position[0], pair.marker_1.position[1]);
        let left = (portal_x - 2500.0).max(-4000.0);
        let right = (portal_x + 2500.0).min(4000.0);
        routes.push_str(&format!(
            "[[roads]]\nid = \"r{index}\"\nclass = \"highway\"\npoints = [[{left}, {portal_y}], [{portal_x}, {portal_y}], [{right}, {portal_y}]]\n\n\
             [[portals]]\ncity = \"{city}\"\nxMeters = {portal_x}\nyMeters = {portal_y}\n\n",
            left = left,
            right = right,
        ));
        let _ = (x, y);
    }
    write(
        &mod_root,
        "regions/confluence-s4/routes.toml",
        routes.as_bytes(),
    );
    write(
        &mod_root,
        "regions/confluence-s4/shared-plot.toml",
        &shared_plot,
    );
    mod_root
}
