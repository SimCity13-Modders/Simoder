#![forbid(unsafe_code)]

//! Schema 4 raster contract: authored raster class ladder, exact-extent PNG 16-bit greyscale
//! validation, and the `0..=65534` word-range check (ADR-0004).
//!
//! # Authored class vs policy-derived side
//!
//! Two sizes meet in Schema 4 and must not be confused:
//!
//! - the **authored raster class** is the exact file side of a city's supplied rasters
//!   (`control.png`, `masks/*.png`, and the region-scale `terrain.png`; the legacy
//!   `.raster` extension is accepted as a deprecated alias — see [`resolve_authored_raster`]).
//!   It is one of [`SUPPORTED_RASTER_CLASSES_PX`] (`1024`, `2048`, `4096`, `8192` px), kept per
//!   axis and equal on both axes in v1;
//! - the **policy-derived side** is the runtime data-raster size owned by
//!   [`CityDimensionProfile::raster_resolutions`] (`side / 8`, clamped to `8192`): `2 km → 256`,
//!   `4 km → 512`, `8 km → 1024`, `16 km → 2048`, `32 km → 4096`.
//!
//! Because the ADR class domain starts at `1024 px`, the two agree for `8/16/32 km` and diverge
//! below `8 km`. The v1 contract resolves this with one ladder, implemented by
//! [`authored_raster_class_for_profile`]: the declared class must be the **smallest ADR class at or
//! above the policy-derived terrain-height side**. The resulting per-extent class table is:
//!
//! | extent | policy-derived side (`side / 8`) | required authored class |
//! | --- | --- | --- |
//! | `2 048 m` (vanilla) | `256 px` | `1024 px` |
//! | `4 096 m` | `512 px` | `1024 px` |
//! | `8 192 m` | `1024 px` | `1024 px` |
//! | `16 384 m` (not a v1 extent class) | `2048 px` | `2048 px` |
//! | `32 768 m` | `4096 px` | `4096 px` |
//! | `65 536 m` (future) | `8192 px` | `8192 px` |
//!
//! The v1 extent class set is `{2 048, 4 096, 8 192, 32 768}` m, so `1024 px` serves `2/4/8 km`
//! and `4096 px` serves `32 km`; `2048 px` is the rung for a `16 km` extent if it is admitted, and
//! `8192 px` is reserved for a future `64 km` extent. No currently supported extent requires
//! `8192 px`. The policy stays the single owner of the derived side: this module
//! never derives a size of its own, it only maps the derived side onto the ADR class domain. A city
//! that declares another class fails with [`RuleId::RasterClassMismatch`] naming the declared
//! class, the required class, the derived side and the policy version.
//!
//! # Supplied raster files
//!
//! A supplied raster is a lossless PNG 16-bit greyscale, single channel. Validation is a bounded
//! header/size read through the audited `png` crate: the file must be at most
//! [`MAX_RASTER_FILE_BYTES`], its PNG header must declare `Grayscale`/`Sixteen`, and its extents
//! must equal the declared class exactly. A mismatch is refused with
//! [`RuleId::RasterExtentMismatch`] naming the file, the declared class and the observed extents;
//! there is no rescaling path. The 8192² class is `128 MiB` raw (`8192 × 8192 × 2 B`); full decode
//! and word-range validation of a decoded block is [`validate_raster_words`] (the synthesizer decodes
//! at mount; the mount stage owns that).
//!
//! Missing supplied rasters are not an error here: `control.png` and the normal map are
//! **derived** deterministically when absent (see the derived-map contract in [`super`]), and
//! deposit masks are optional.

use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use simoder_formats::region_profile::{CityDimensionProfile, RasterFamily};

use crate::assets;
use crate::region_manifest::derive_secondary_sides;

use super::{ED_FIELD_SIDE, ED_FIELD_WORDS, RuleId, SUPPORTED_RASTER_CLASSES_PX, Schema4Error};

/// Largest valid authored raster word (`0..=65534`); `65535` is not an authored value.
pub const MAX_RASTER_WORD: u16 = 65_534;

/// Upper bound on a supplied raster PNG file (canonical `.png` or legacy `.raster` alias), in bytes
/// (`136 MiB`).
///
/// The worst supported class is `8192 × 8192` 16-bit greyscale = `128 MiB` raw; the extra `8 MiB`
/// covers PNG chunk/compression overhead for incompressible blocks while keeping the bounded read
/// well below the `256 MiB` asset ceiling.
pub const MAX_RASTER_FILE_BYTES: u64 = 136 * 1024 * 1024;

/// Largest decoded raster block accepted for mask/height/terrain processing (`64 MiB`).
pub const MAX_RASTER_DECODE_BYTES: usize = 64 * 1024 * 1024;

/// Fixed side of the region-scale `terrain.png` field (`4096` px, the retail region F0 field).
///
/// The class ladder applies to **city** rasters only; the region terrain field is always this
/// fixed `4096²` L16 field (ADR-0004 region SVT, retail region F0 pyramid).
pub const REGION_TERRAIN_FIELD_PX: u32 = 4096;

/// Validated metadata of one supplied raster file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RasterFileInfo {
    /// Observed PNG width in pixels (equals the declared class width).
    pub width: u32,
    /// Observed PNG height in pixels (equals the declared class height).
    pub height: u32,
}

/// Authored raster class required for a city/region profile under the v1 ladder.
///
/// Returns the smallest [`SUPPORTED_RASTER_CLASSES_PX`] entry at or above the policy-derived
/// terrain-height side, or `8192` when the derived side exceeds the ladder (`64 km` and above).
/// The declared class is then the exact file side for every supplied raster of that city.
pub fn authored_raster_class_for_profile(profile: &CityDimensionProfile) -> u32 {
    let derived = profile
        .raster_resolutions()
        .side_px(RasterFamily::TerrainHeight);
    SUPPORTED_RASTER_CLASSES_PX
        .iter()
        .copied()
        .find(|class| *class >= derived)
        .unwrap_or(*SUPPORTED_RASTER_CLASSES_PX.last().unwrap_or(&8192))
}

/// Authored raster class required for one supported extent in meters, or `None` for an extent the
/// dimension profile rejects.
pub fn authored_raster_class_for_extent(side_meters: u32) -> Option<u32> {
    let (eco, f0, physics, control) = derive_secondary_sides(side_meters);
    let profile = CityDimensionProfile::new(side_meters, eco, f0, physics, control).ok()?;
    Some(authored_raster_class_for_profile(&profile))
}

/// Validate one supplied lossless raster file against its exact declared class.
///
/// Accepts only a static PNG with `Grayscale` colour type and `Sixteen` bit depth (16-bit
/// single-channel, lossless). The file is read with a bounded size guard and header-only decode;
/// no scaling or re-encoding is performed.
///
/// # Errors
///
/// - [`RuleId::Io`] when the file cannot be read as a regular file;
/// - [`RuleId::UnsafePath`] for a symlink/reparse point;
/// - [`RuleId::RasterFormat`] when the file is not a PNG, exceeds [`MAX_RASTER_FILE_BYTES`], or is
///   not 16-bit greyscale;
/// - [`RuleId::RasterExtentMismatch`] when the PNG extents differ from the declared class,
///   naming the file, declared class and observed extents.
pub fn validate_raster_file(
    path: &Path,
    declared_width: u32,
    declared_height: u32,
    location: &str,
) -> Result<RasterFileInfo, Schema4Error> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        Schema4Error::new(RuleId::Io, location, format!("{}: {error}", path.display()))
    })?;
    if !metadata.is_file() {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            location,
            "supplied raster is not a regular file",
        ));
    }
    assets::reject_reparse_or_symlink(path)
        .map_err(|error| Schema4Error::new(RuleId::UnsafePath, location, error.to_string()))?;
    if metadata.len() > MAX_RASTER_FILE_BYTES {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!(
                "supplied raster is {} bytes, above the {} byte bounded-read limit",
                metadata.len(),
                MAX_RASTER_FILE_BYTES
            ),
        ));
    }
    let file = fs::File::open(path).map_err(|error| {
        Schema4Error::new(RuleId::Io, location, format!("{}: {error}", path.display()))
    })?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let reader = decoder.read_info().map_err(|error| {
        Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!(
                "supplied raster is not a valid PNG: {error}; expected a lossless 16-bit greyscale \
                 single-channel PNG"
            ),
        )
    })?;
    let info = reader.info();
    if info.color_type != png::ColorType::Grayscale || info.bit_depth != png::BitDepth::Sixteen {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!(
                "supplied raster is {:?}/{:?}; expected a 16-bit greyscale single-channel PNG \
                 (Grayscale/Sixteen)",
                info.color_type, info.bit_depth
            ),
        ));
    }
    if info.width != declared_width || info.height != declared_height {
        return Err(Schema4Error::new(
            RuleId::RasterExtentMismatch,
            location,
            format!(
                "supplied raster '{location}' is {}×{} px but the declared raster class is \
                 {declared_width}×{declared_height} px; rasters are never rescaled",
                info.width, info.height
            ),
        ));
    }
    Ok(RasterFileInfo {
        width: info.width,
        height: info.height,
    })
}

/// Validate a decoded raster block: exact `width × height` word count and the `0..=65534` range.
///
/// This is the word-level half of the raster contract; it owns no I/O so the synthesizer can call
/// it right after PNG decode. `65535` is not an authored value.
///
/// # Errors
///
/// - [`RuleId::RasterExtentMismatch`] when `words.len()` differs from `width × height`;
/// - [`RuleId::RasterWordRange`] when any word exceeds [`MAX_RASTER_WORD`].
pub fn validate_raster_words(
    width: u32,
    height: u32,
    words: &[u16],
    location: &str,
) -> Result<(), Schema4Error> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| {
            Schema4Error::new(
                RuleId::RasterExtentMismatch,
                location,
                format!("raster extents {width}×{height} px overflow the word count"),
            )
        })?;
    if words.len() != expected {
        return Err(Schema4Error::new(
            RuleId::RasterExtentMismatch,
            location,
            format!(
                "decoded raster block has {} words but the declared class {width}×{height} px \
                 requires {expected} words; rasters are never rescaled",
                words.len()
            ),
        ));
    }
    if let Some((index, value)) = words
        .iter()
        .enumerate()
        .find(|(_, word)| **word > MAX_RASTER_WORD)
    {
        return Err(Schema4Error::new(
            RuleId::RasterWordRange,
            location,
            format!(
                "raster word[{index}] = {value} is outside the authored 0..={MAX_RASTER_WORD} \
                 range (65535 is not an authored value)"
            ),
        ));
    }
    Ok(())
}

/// One resolved authored raster source file for a raster stem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuthoredRasterFile {
    /// Full path to the file.
    pub path: PathBuf,
    /// File name as authored (`<stem>.png` or the deprecated `<stem>.raster` alias).
    pub file_name: String,
    /// `true` when the legacy `.raster` alias was used (deprecated; removed in 0.5).
    pub legacy_alias: bool,
}

/// Both the canonical `<stem>.png` and the deprecated legacy `<stem>.raster` exist for one role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AmbiguousRasterFiles {
    /// Stem without extension (`terrain`, `height`, `control`, `masks/coal`, …).
    pub stem: String,
    /// Canonical file name (`<stem>.png`).
    pub canonical: String,
    /// Deprecated alias file name (`<stem>.raster`).
    pub legacy: String,
}

/// Resolve the authored raster file for `stem` in `directory`: canonical `<stem>.png`, else the
/// deprecated `<stem>.raster` alias (accepted through Alpha 0.4, removed in 0.5).
///
/// Returns `Ok(None)` when neither exists, `Err` when **both** exist (fail closed with
/// `ambiguous-raster`), and the canonical/alias file otherwise. Read-only; symlinks/reparse points
/// are rejected later by [`validate_raster_file`] / the caller's safe-read path.
pub(crate) fn resolve_authored_raster(
    directory: &Path,
    stem: &str,
) -> Result<Option<AuthoredRasterFile>, AmbiguousRasterFiles> {
    let canonical = format!("{stem}.png");
    let legacy = format!("{stem}.raster");
    let canonical_path = directory.join(&canonical);
    let legacy_path = directory.join(&legacy);
    let has_canonical = fs::symlink_metadata(&canonical_path).is_ok();
    let has_legacy = fs::symlink_metadata(&legacy_path).is_ok();
    match (has_canonical, has_legacy) {
        (true, true) => Err(AmbiguousRasterFiles {
            stem: stem.to_string(),
            canonical,
            legacy,
        }),
        (true, false) => Ok(Some(AuthoredRasterFile {
            path: canonical_path,
            file_name: canonical,
            legacy_alias: false,
        })),
        (false, true) => Ok(Some(AuthoredRasterFile {
            path: legacy_path,
            file_name: legacy,
            legacy_alias: true,
        })),
        (false, false) => Ok(None),
    }
}

/// Build the fail-closed `ambiguous-raster` error for `prefix` (`regions/<r>`, `.../cities/<c>`,
/// `.../masks`).
pub(super) fn ambiguous_raster_error(
    prefix: &str,
    ambiguous: &AmbiguousRasterFiles,
) -> Schema4Error {
    Schema4Error::new(
        RuleId::AmbiguousRaster,
        format!("{prefix}/{}", ambiguous.canonical),
        format!(
            "both '{}' (canonical) and '{}' (deprecated legacy alias) exist for the same raster \
             role; keep only '{}' — the `.raster` alias is removed in 0.5",
            ambiguous.canonical, ambiguous.legacy, ambiguous.canonical
        ),
    )
}

/// Decode the authored region EcoData (`eco.png`) into `2048²` A8R8G8B8 ED words.
///
/// Format contract: static RGB8 PNG (`R=soil`, `G=forest/tree density`, `B=groundwater`; the shipped word is
/// `0x00RRGGBB` with `A=0`), exact fixed ED field extents [`ED_FIELD_SIDE`] = `2048²`
/// (`SHARED_ED_GRID` 16×16 tiles × 128² words; fixed for every region extent). A non-RGB8 / wrong
/// depth / oversize PNG is `raster-format`; wrong extents are `raster-extent-mismatch`. Rasters
/// are never rescaled. `eco.png` is the canonical name; the legacy `.raster` alias is accepted
/// through the same resolver (`ambiguous-raster` when both exist).
pub(crate) fn decode_eco_png(path: &Path, location: &str) -> Result<Vec<u32>, Schema4Error> {
    let file = fs::File::open(path).map_err(|error| {
        Schema4Error::new(RuleId::Io, location, format!("{}: {error}", path.display()))
    })?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info().map_err(|error| {
        Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!("supplied eco raster is not a valid PNG: {error}"),
        )
    })?;
    let info = reader.info();
    if info.color_type != png::ColorType::Rgb || info.bit_depth != png::BitDepth::Eight {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!(
                "supplied eco raster is {:?}/{:?}; expected an 8-bit RGB PNG \
                 (R=soil, G=forest/tree density, B=groundwater)",
                info.color_type, info.bit_depth
            ),
        ));
    }
    if info.width != ED_FIELD_SIDE || info.height != ED_FIELD_SIDE {
        return Err(Schema4Error::new(
            RuleId::RasterExtentMismatch,
            location,
            format!(
                "supplied eco raster '{location}' is {}×{} px but the fixed ED field is \
                 {ED_FIELD_SIDE}×{ED_FIELD_SIDE} px; rasters are never rescaled",
                info.width, info.height
            ),
        ));
    }
    let needed = reader.output_buffer_size().ok_or_else(|| {
        Schema4Error::new(
            RuleId::RasterFormat,
            location,
            "supplied eco raster dimensions overflow the decoder buffer",
        )
    })?;
    if needed > MAX_RASTER_DECODE_BYTES {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!(
                "supplied eco raster decodes to {needed} bytes, above the {MAX_RASTER_DECODE_BYTES} \
                 byte raster decode bound"
            ),
        ));
    }
    let mut buffer = vec![0_u8; needed];
    let frame = reader.next_frame(&mut buffer).map_err(|error| {
        Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!("supplied eco raster cannot be decoded: {error}"),
        )
    })?;
    if frame.width != ED_FIELD_SIDE
        || frame.height != ED_FIELD_SIDE
        || frame.color_type != png::ColorType::Rgb
        || frame.bit_depth != png::BitDepth::Eight
    {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            location,
            "supplied eco raster decoded to unexpected format/extents",
        ));
    }
    let pixels = &buffer[..frame.buffer_size()];
    let mut words = Vec::with_capacity(ED_FIELD_WORDS);
    for rgb in pixels.as_chunks::<3>().0 {
        words.push(crate::schema4::eco_word(rgb[0], rgb[1], rgb[2]));
    }
    if words.len() != ED_FIELD_WORDS {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!(
                "supplied eco raster decoded to {} pixels; expected the {ED_FIELD_SIDE}² ED field",
                words.len()
            ),
        ));
    }
    Ok(words)
}

/// Validate the region-scale `terrain.png` (`4096²` L16) and optional `eco.png` (`2048²` RGB8)
/// when supplied. The deprecated `.raster` alias is accepted for both; both present for one stem
/// is `ambiguous-raster`.
pub(super) fn validate_supplied_region_rasters(
    region_dir: &Path,
    region_label: &str,
) -> Result<(), Schema4Error> {
    match resolve_authored_raster(region_dir, "terrain") {
        Err(ambiguous) => return Err(ambiguous_raster_error(region_label, &ambiguous)),
        Ok(Some(file)) => {
            let location = format!("{region_label}/{}", file.file_name);
            validate_raster_file(
                &file.path,
                REGION_TERRAIN_FIELD_PX,
                REGION_TERRAIN_FIELD_PX,
                &location,
            )?;
        }
        Ok(None) => {}
    }
    match resolve_authored_raster(region_dir, "eco") {
        Err(ambiguous) => Err(ambiguous_raster_error(region_label, &ambiguous)),
        Ok(Some(file)) => {
            let location = format!("{region_label}/{}", file.file_name);
            decode_eco_png(&file.path, &location)?;
            Ok(())
        }
        Ok(None) => Ok(()),
    }
}

/// Validate supplied city rasters: reject the retired per-city `height.png`/`height.raster`, then
/// validate optional `control.png` when present (exact class, 16-bit greyscale PNG, no rescaling).
///
/// City F0 is derived from the region `terrain.png` at the city's `[map.cities]` position, so a
/// per-city height file is a hard error ([`RuleId::RetiredCityHeight`]) rather than a fallback;
/// the author removes the file and adjusts the region terrain instead. The deprecated `.raster`
/// alias is accepted for `control.png`; both present for the stem is `ambiguous-raster`.
///
/// Deposit masks under `masks/*.png` are validated by [`super::deposits`], which applies the same
/// Raster checks plus the dictionary role and word-range rules and accepts the `.raster` alias too.
pub(super) fn validate_supplied_city_rasters(
    city_dir: &Path,
    city_label: &str,
    class: u32,
) -> Result<(), Schema4Error> {
    match resolve_authored_raster(city_dir, "height") {
        Err(ambiguous) => {
            return Err(Schema4Error::new(
                RuleId::RetiredCityHeight,
                format!("{city_label}/height.png"),
                format!(
                    "both '{}' and '{}' exist; per-city height rasters are retired: remove them and \
                     author the city's relief in the region terrain.png at its [map.cities] position",
                    ambiguous.canonical, ambiguous.legacy
                ),
            ));
        }
        Ok(Some(file)) => {
            return Err(Schema4Error::new(
                RuleId::RetiredCityHeight,
                format!("{city_label}/{}", file.file_name),
                format!(
                    "per-city height raster '{}' is retired: city F0 is derived from the region \
                     terrain.png at this city's [map.cities] position; delete the file",
                    file.file_name
                ),
            ));
        }
        Ok(None) => {}
    }
    match resolve_authored_raster(city_dir, "control") {
        Err(ambiguous) => return Err(ambiguous_raster_error(city_label, &ambiguous)),
        Ok(Some(file)) => {
            let location = format!("{city_label}/{}", file.file_name);
            validate_raster_file(&file.path, class, class, &location)?;
        }
        Ok(None) => {}
    }
    Ok(())
}

/// Decode one validated 16-bit greyscale PNG into big-endian-derived `u16` words.
///
/// Shared decoder for deposit masks, `control.png` and the fixed `4096²` region
/// `terrain.png` field; enforces [`MAX_RASTER_DECODE_BYTES`] before allocating.
///
/// The caller has already run [`validate_raster_file`] for format, size and extents; this function
/// re-checks the header and enforces [`MAX_RASTER_DECODE_BYTES`] before allocating the decoded block.
pub(super) fn decode_l16_png(
    path: &Path,
    class: u32,
    location: &str,
) -> Result<Vec<u16>, Schema4Error> {
    let file = fs::File::open(path).map_err(|error| {
        Schema4Error::new(RuleId::Io, location, format!("{}: {error}", path.display()))
    })?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info().map_err(|error| {
        Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!("supplied raster is not a valid PNG: {error}"),
        )
    })?;
    let info = reader.info();
    if info.color_type != png::ColorType::Grayscale || info.bit_depth != png::BitDepth::Sixteen {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!(
                "supplied raster is {:?}/{:?}; expected a 16-bit greyscale single-channel PNG",
                info.color_type, info.bit_depth
            ),
        ));
    }
    if info.width != class || info.height != class {
        return Err(Schema4Error::new(
            RuleId::RasterExtentMismatch,
            location,
            format!(
                "supplied raster '{location}' is {}×{} px but the declared raster class is \
                 {class}×{class} px; rasters are never rescaled",
                info.width, info.height
            ),
        ));
    }
    let needed = reader.output_buffer_size().ok_or_else(|| {
        Schema4Error::new(
            RuleId::RasterFormat,
            location,
            "supplied raster dimensions overflow the decoder buffer",
        )
    })?;
    if needed > MAX_RASTER_DECODE_BYTES {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!(
                "supplied raster decodes to {needed} bytes, above the {MAX_RASTER_DECODE_BYTES} byte \
                 mask decode bound"
            ),
        ));
    }
    let mut buffer = vec![0_u8; needed];
    let frame = reader.next_frame(&mut buffer).map_err(|error| {
        Schema4Error::new(
            RuleId::RasterFormat,
            location,
            format!("supplied raster cannot be decoded: {error}"),
        )
    })?;
    if frame.width != class
        || frame.height != class
        || frame.color_type != png::ColorType::Grayscale
        || frame.bit_depth != png::BitDepth::Sixteen
    {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            location,
            "decoded mask header disagrees with the PNG header",
        ));
    }
    let row_bytes = (class as usize) * 2;
    if frame.line_size < row_bytes {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            location,
            "decoded mask row stride is smaller than the declared 16-bit row",
        ));
    }
    let data_len = frame.line_size.checked_mul(class as usize).ok_or_else(|| {
        Schema4Error::new(
            RuleId::RasterFormat,
            location,
            "decoded mask buffer size overflows",
        )
    })?;
    let data = buffer.get(..data_len).ok_or_else(|| {
        Schema4Error::new(
            RuleId::RasterFormat,
            location,
            "decoded mask buffer is shorter than the frame stride requires",
        )
    })?;
    let mut words = Vec::with_capacity((class as usize) * (class as usize));
    for row in data.chunks_exact(frame.line_size) {
        for pair in row[..row_bytes].as_chunks::<2>().0 {
            // PNG 16-bit samples are big-endian; the `png` crate emits them in that order.
            words.push(u16::from_be_bytes(*pair));
        }
    }
    Ok(words)
}
