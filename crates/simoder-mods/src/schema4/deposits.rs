#![forbid(unsafe_code)]

//! Schema 4 deposit masks and per-city claim amounts (, ADR-0004
//! "Rasters" / ADR-0005 §4).
//!
//! A city's deposits are authored as optional `masks/<deposit>.png` files beside `city.toml`
//! (the legacy `.raster` extension is accepted as a deprecated alias for the same stems).
//! Each mask inherits the raster contract unchanged: a lossless 16-bit greyscale single-channel
//! PNG at exactly the city's declared raster class, with words in `0..=65534` (see [`super::raster`]).
//! The mask file stem names the deposit kind (`coal`, `ore`, `oil`, `water`) and resolves through
//! the resource dictionary to `city.deposits.<kind>`; there is no hex in the mod.
//!
//! # Validation rules
//!
//! - Unknown mask role (`masks/gold.png` → `city.deposits.gold`) is
//!   [`RuleId::UnknownRole`], naming the role and resource dictionary version.
//! - A mask whose role is not listed in `city.toml` `deposits` is
//!   [`RuleId::DepositMaskUndeclared`]; the mask would otherwise be invisible to the author.
//! - Wrong extents are [`RuleId::RasterExtentMismatch`] (naming file, declared class and observed
//!   extents), non-L16/non-PNG files are [`RuleId::RasterFormat`], and a word above `65534` is
//!   [`RuleId::RasterWordRange`] — all inherited from the raster contract, no rescaling.
//! - **Absent masks are allowed**: a city with no mask files has no authored deposits, and a
//!   declared `deposits` role without a mask contributes no layer. That keeps the declaration
//!   forward-compatible while the runtime loader is not yet wired.
//!
//! # Per-city amounts and the claim-city rating input contract
//!
//! For every present mask this module computes raw statistics ([`DepositAmounts`]): the word sum
//! `total`, count of non-zero words `nonzero`, `cells` (`width × height`), `min`, `max`, and derived
//! `mean()` / `coverage_percent()` (`nonzero / cells × 100`). [`CityDeposits`] aggregates the layers
//! of one city: per-kind lookup ([`CityDeposits::layer`]), summed `total()`/`nonzero()`/`cells()`,
//! aggregate `coverage_percent()`, and the rating inputs.
//!
//! The retail **Claim City** card shows derived `0..=5` rating scores per deposit kind beside the
//! raw amounts (ADR-0005 §4: the amounts go into the region catalog data the creation view reads,
//! and the retail rating semantics stay alongside). This module does **not** reverse-engineer the
//! retail score formula. The contract is the **input** side of that boundary:
//!
//! - [`RatingInput`] (from [`DepositAmounts::rating_input`] / [`CityDeposits::rating_inputs`]) is
//!   the raw tuple a rating mapping may consume: `total`, `nonzero`, `cells`, `max`, `mean`,
//!   `coverage_percent`. The rating itself is an integer `0..=5` at the catalog/UI boundary.
//! - A city with no mask layer, or a layer whose `total == 0`, has no claim amount to show:
//!   [`CityDeposits::claim_amounts`] returns only layers with [`DepositAmounts::has_amount`], and the
//!   corresponding rating is `0` (no deposit) — the UI shows no amounts for a maskless city.
//! - Runtime extraction and consumption stay vanilla: a city still extracts and consumes the whole
//!   deposit as today; this module only supplies the authored amounts and the raw rating input.
//!
//! # Claim-card `0..=3` projection (ratings overlay)
//!
//! The retail launcher/game display registry (`simcity.kRegionalDefaultCityInfo`) stores each
//! deposit resource as a string in `"0".."3"`, not as a raw total. While the retail formula is
//! unknown, this module exposes one documented, deterministic **Simoder projection** for the
//! overlay ([`DepositAmounts::claim_rating`] / [`CityDeposits::claim_ratings`]):
//!
//! - no layer, or a layer with `total == 0` → `0` (no deposit; the retail convention for an absent
//!   resource);
//! - otherwise `round(3 × mean / 65534)` clamped to `1..=3` — the mean mask word relative to the
//!   authored word ceiling [`MAX_RASTER_WORD`]. A flat full mask (`mean == 65534`) is the maximum
//!   rating `3`; a uniform 1/3 mask is `1`, 2/3 is `2`, and a sparse/varied mask lands between.
//!   [`claim_rating_from_mean`] / [`claim_rating_from_words`] are the single-source helpers also
//!   used by the synthesized city state's Global Resource Bin Table deposit tiers.
//!
//! This projection is not claimed to reproduce a retail region's authored rating, and it never
//! changes a retail registry row: it is only consumed by the custom-template overlay.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::schema4::dictionary::{ResourceRole, RoleKind, resolve_role, resolve_role_kind};
use crate::schema4::raster::{
    MAX_RASTER_DECODE_BYTES, MAX_RASTER_WORD, validate_raster_file, validate_raster_words,
};
use crate::schema4::support::role_error;
use crate::schema4::{RESOURCE_DICTIONARY_VERSION, RuleId, Schema4Error};

/// Historical alias of [`MAX_RASTER_DECODE_BYTES`] kept for the public surface.
pub const MAX_MASK_DECODE_BYTES: usize = MAX_RASTER_DECODE_BYTES;

/// One authored deposit kind, named by its mask stem and dictionary role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DepositKind {
    /// Coal deposit (`masks/coal.png`, `city.deposits.coal`).
    Coal,
    /// Ore deposit (`masks/ore.png`, `city.deposits.ore`).
    Ore,
    /// Oil deposit (`masks/oil.png`, `city.deposits.oil`).
    Oil,
    /// Water deposit (`masks/water.png`, `city.deposits.water`).
    Water,
}

impl DepositKind {
    /// Every supported deposit kind in canonical (dictionary) order.
    pub const ALL: [Self; 4] = [Self::Coal, Self::Ore, Self::Oil, Self::Water];

    /// Mask filename stem (`coal`, `ore`, `oil`, `water`).
    pub const fn stem(self) -> &'static str {
        match self {
            Self::Coal => "coal",
            Self::Ore => "ore",
            Self::Oil => "oil",
            Self::Water => "water",
        }
    }

    /// Resource dictionary role (`city.deposits.<kind>`).
    pub const fn role(self) -> &'static str {
        match self {
            Self::Coal => "city.deposits.coal",
            Self::Ore => "city.deposits.ore",
            Self::Oil => "city.deposits.oil",
            Self::Water => "city.deposits.water",
        }
    }

    /// Resolve a mask filename stem (`coal`, …) to its deposit kind.
    pub fn from_stem(stem: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.stem() == stem)
    }

    /// Resolve a dictionary role (`city.deposits.coal`, …) to its deposit kind.
    pub fn from_role(role: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.role() == role)
    }

    /// Native per-city deposit-map instance id from resource dictionary v1, when pinned.
    ///
    /// The dictionary is the single owner of the hex identities (`0xD779C976` coal, `0xD74AF22B`
    /// ore, `0x76D10FF2` oil, `0x0F92DC56` water); this module never repeats them.
    pub fn native_instance(self) -> Option<u32> {
        resolve_role(self.role())
            .ok()
            .and_then(ResourceRole::deposit_map_instance)
    }
}

/// Raw statistics of one deposit mask layer, in the authored `0..=65534` word encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepositAmounts {
    /// Deposit kind the layer represents.
    pub kind: DepositKind,
    /// Stable dictionary role (`city.deposits.<kind>`).
    pub role: &'static str,
    /// Native per-city deposit-map instance id (`0xD779C976` coal, …).
    pub native_instance: u32,
    /// Number of cells (`width × height`) in the mask.
    pub cells: u64,
    /// Sum of every word in the mask (the authored amount in word units).
    pub total: u64,
    /// Number of non-zero words (coverage numerator).
    pub nonzero: u64,
    /// Smallest word in the mask.
    pub min: u16,
    /// Largest word in the mask.
    pub max: u16,
}

impl DepositAmounts {
    /// Arithmetic mean word (`total / cells`), `0.0` for an empty block.
    pub fn mean(&self) -> f64 {
        if self.cells == 0 {
            0.0
        } else {
            self.total as f64 / self.cells as f64
        }
    }

    /// Covered fraction of the mask in percent (`nonzero / cells × 100`), `0.0` when empty.
    pub fn coverage_percent(&self) -> f64 {
        if self.cells == 0 {
            0.0
        } else {
            self.nonzero as f64 / self.cells as f64 * 100.0
        }
    }

    /// Whether the layer carries any authored amount (`total > 0`).
    pub fn has_amount(&self) -> bool {
        self.total > 0
    }

    /// Raw input tuple for the claim-city `0..=5` rating boundary.
    pub fn rating_input(&self) -> RatingInput {
        RatingInput {
            kind: self.kind,
            role: self.role,
            total: self.total,
            nonzero: self.nonzero,
            cells: self.cells,
            max: self.max,
            mean: self.mean(),
            coverage_percent: self.coverage_percent(),
        }
    }

    /// Retail claim-card rating (`0..=3`) projected from this layer's authored mask.
    ///
    /// `0` when the layer carries no amount; otherwise `round(3 × mean / 65534)` clamped to
    /// `1..=3` (see the module docs for why this is a Simoder projection, not the retail formula).
    pub fn claim_rating(&self) -> u8 {
        claim_rating_from_mean(self.total, self.cells)
    }
}

/// Single-source claim-card `0..=3` projection from a mask word sum and cell count.
///
/// `0` when `total == 0` or `cells == 0` (no deposit amount); otherwise
/// `round(3 × (total / cells) / 65534)` clamped to `1..=3`. This is the one formula behind
/// [`DepositAmounts::claim_rating`], the city state's Global Resource Bin Table tiers
/// (`synthesis::global_bins`) and the region cluster-marker bin ratings.
pub fn claim_rating_from_mean(total: u64, cells: u64) -> u8 {
    if total == 0 || cells == 0 {
        return 0;
    }
    let mean = total as f64 / cells as f64;
    let scaled = (f64::from(RETAIL_MAX_CLAIM_RATING) * mean / f64::from(MAX_RASTER_WORD)).round();
    scaled.clamp(1.0, f64::from(RETAIL_MAX_CLAIM_RATING)) as u8
}

/// Single-source claim-card `0..=3` projection from decoded mask words.
///
/// The mask words are expected in the authored `0..=65534` range; non-positive words contribute
/// zero to the mean. Delegates to [`claim_rating_from_mean`] with `cells = words.len()`.
pub fn claim_rating_from_words(words: &[i32]) -> u8 {
    let total: u64 = words
        .iter()
        .map(|&word| if word > 0 { word as u64 } else { 0 })
        .sum();
    claim_rating_from_mean(total, words.len() as u64)
}

/// Raw inputs for one claim-city `0..=5` rating; the retail formula itself is not derived here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RatingInput {
    /// Deposit kind the rating input belongs to.
    pub kind: DepositKind,
    /// Stable dictionary role (`city.deposits.<kind>`).
    pub role: &'static str,
    /// Sum of every mask word.
    pub total: u64,
    /// Number of non-zero words.
    pub nonzero: u64,
    /// Total cells (`width × height`).
    pub cells: u64,
    /// Largest word.
    pub max: u16,
    /// Mean word.
    pub mean: f64,
    /// Covered fraction in percent.
    pub coverage_percent: f64,
}

impl RatingInput {
    /// Whether any claim amount exists (`total > 0`); `false` means "no deposit" / rating `0`.
    pub fn has_amount(&self) -> bool {
        self.total > 0
    }
}

/// Per-city deposit summary: the present mask layers and their raw amounts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CityDeposits {
    /// City name the layers belong to.
    pub city: String,
    /// Present mask layers in canonical deposit-kind order (empty when the city has no masks).
    pub layers: Vec<DepositAmounts>,
}

impl CityDeposits {
    /// Empty summary for a city with no masks.
    pub fn empty(city: impl Into<String>) -> Self {
        Self {
            city: city.into(),
            layers: Vec::new(),
        }
    }

    /// Layer for one deposit kind, when the city ships that mask.
    pub fn layer(&self, kind: DepositKind) -> Option<&DepositAmounts> {
        self.layers.iter().find(|layer| layer.kind == kind)
    }

    /// Whether the city has no mask layers at all ("no deposit").
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// Sum of every layer's word sum (aggregate city amount in word units).
    pub fn total(&self) -> u64 {
        self.layers.iter().map(|layer| layer.total).sum()
    }

    /// Sum of every layer's non-zero word count.
    pub fn nonzero(&self) -> u64 {
        self.layers.iter().map(|layer| layer.nonzero).sum()
    }

    /// Sum of every layer's cell count (layers × `width × height`).
    pub fn cells(&self) -> u64 {
        self.layers.iter().map(|layer| layer.cells).sum()
    }

    /// Aggregate covered fraction across layers in percent (`nonzero / cells × 100`).
    pub fn coverage_percent(&self) -> f64 {
        let cells = self.cells();
        if cells == 0 {
            0.0
        } else {
            self.nonzero() as f64 / cells as f64 * 100.0
        }
    }

    /// Raw rating inputs for every present layer, in canonical kind order.
    pub fn rating_inputs(&self) -> Vec<RatingInput> {
        self.layers
            .iter()
            .map(DepositAmounts::rating_input)
            .collect()
    }

    /// Rating inputs for layers that actually carry an amount (`total > 0`).
    ///
    /// The Claim City panel shows no amounts for a maskless city and none for an all-zero layer;
    /// those layers keep rating `0`.
    pub fn claim_amounts(&self) -> Vec<RatingInput> {
        self.layers
            .iter()
            .filter(|layer| layer.has_amount())
            .map(DepositAmounts::rating_input)
            .collect()
    }

    /// Retail claim-card ratings (`0..=3`) for all four deposit resources.
    ///
    /// A kind with no layer, or a layer whose total is zero, keeps rating `0` (the retail
    /// convention for a resource without a deposit); every other layer uses
    /// [`DepositAmounts::claim_rating`]. This is the input to the custom-template UI-registry
    /// overlay.
    pub fn claim_ratings(&self) -> ClaimRatings {
        ClaimRatings::from_city(self)
    }
}

/// Retail claim-card rating ceiling (`"0".."3"` in the launcher/game display registry).
pub const RETAIL_MAX_CLAIM_RATING: u8 = 3;

/// Per-resource retail claim-card ratings (`0..=3`) projected from one city's deposit masks.
///
/// Field names follow the retail display registry: `coal`, `rawOre`, `crudeOil`, `water`. Each
/// value is a [`RETAIL_MAX_CLAIM_RATING`]-bounded projection, never a raw mask total.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClaimRatings {
    /// Coal rating (`0..=3`).
    pub coal: u8,
    /// Ore rating (`rawOre` in the display registry, `0..=3`).
    pub ore: u8,
    /// Oil rating (`crudeOil` in the display registry, `0..=3`).
    pub oil: u8,
    /// Water rating (`0..=3`).
    pub water: u8,
}

impl ClaimRatings {
    /// Ratings with every resource at `0` (no authored amount).
    pub const ZERO: Self = Self {
        coal: 0,
        ore: 0,
        oil: 0,
        water: 0,
    };

    /// Project the claim-card ratings from a city's deposit summary.
    pub fn from_city(deposits: &CityDeposits) -> Self {
        let mut ratings = Self::ZERO;
        for layer in &deposits.layers {
            let value = layer.claim_rating();
            match layer.kind {
                DepositKind::Coal => ratings.coal = value,
                DepositKind::Ore => ratings.ore = value,
                DepositKind::Oil => ratings.oil = value,
                DepositKind::Water => ratings.water = value,
            }
        }
        ratings
    }

    /// Rating for one deposit kind.
    pub const fn rating(self, kind: DepositKind) -> u8 {
        match kind {
            DepositKind::Coal => self.coal,
            DepositKind::Ore => self.ore,
            DepositKind::Oil => self.oil,
            DepositKind::Water => self.water,
        }
    }

    /// Whether every resource has rating `0` (a city with no deposits at all).
    pub const fn is_zero(self) -> bool {
        self.coal == 0 && self.ore == 0 && self.oil == 0 && self.water == 0
    }
}

/// Validate every present `masks/*.png` of one city and compute its raw deposit amounts
/// (legacy `masks/*.raster` alias accepted; both present → `ambiguous-raster`).
///
/// `declared_roles` is the city's `deposits` list from `city.toml`; a present mask must name a
/// declared role. Absent masks are allowed and produce no layer. Masks are decoded after the
/// header/extent checks so word-range validation and statistics see the real words.
///
/// # Errors
///
/// Returns a [`Schema4Error`] naming the rule id and location for an unknown deposit role
/// (`unknown-role`), a mask that is not declared in `deposits` (`deposit-mask-undeclared`), a
/// wrong extent (`raster-extent-mismatch`), a non-L16/non-PNG/oversized mask (`raster-format`), or
/// a word above `65534` (`raster-word-range`).
pub fn load_city_deposits(
    city_dir: &Path,
    city_label: &str,
    city: &str,
    class: u32,
    declared_roles: &[String],
) -> Result<CityDeposits, Schema4Error> {
    let masks_dir = city_dir.join("masks");
    let Ok(metadata) = fs::symlink_metadata(&masks_dir) else {
        return Ok(CityDeposits::empty(city));
    };
    crate::assets::reject_reparse_or_symlink(&masks_dir).map_err(|error| {
        Schema4Error::new(
            RuleId::UnsafePath,
            format!("{city_label}/masks"),
            error.to_string(),
        )
    })?;
    if !metadata.is_dir() {
        return Err(Schema4Error::new(
            RuleId::RasterFormat,
            format!("{city_label}/masks"),
            "`masks` must be a directory of deposit raster files",
        ));
    }
    // Canonical masks are `.png`; the legacy `.raster` extension is accepted as a deprecated
    // alias. Both present for one stem fails closed with `ambiguous-raster`.
    let mut names: Vec<String> = fs::read_dir(&masks_dir)
        .map_err(|error| {
            Schema4Error::new(RuleId::Io, format!("{city_label}/masks"), error.to_string())
        })?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".png") || lower.ends_with(".raster")
        })
        .collect();
    names.sort();
    let mut by_stem: BTreeMap<String, (Option<String>, Option<String>)> = BTreeMap::new();
    for name in names {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".png") {
            let stem = name[..name.len() - 4].to_string();
            by_stem.entry(stem).or_default().0 = Some(name);
        } else {
            let stem = name[..name.len() - 7].to_string();
            by_stem.entry(stem).or_default().1 = Some(name);
        }
    }

    let mut layers = Vec::new();
    for (stem, (canonical, legacy)) in by_stem {
        let name = match (canonical, legacy) {
            (Some(canonical), Some(legacy)) => {
                return Err(crate::schema4::raster::ambiguous_raster_error(
                    &format!("{city_label}/masks"),
                    &crate::schema4::raster::AmbiguousRasterFiles {
                        stem: stem.clone(),
                        canonical,
                        legacy,
                    },
                ));
            }
            (Some(canonical), None) => canonical,
            (None, Some(legacy)) => legacy,
            (None, None) => continue,
        };
        let location = format!("{city_label}/masks/{name}");
        let role_name = format!("city.deposits.{stem}");
        let entry = resolve_role_kind(&role_name, RoleKind::DepositMap)
            .map_err(|error| role_error(&location, error))?;
        let Some(kind) = DepositKind::from_role(entry.role()) else {
            return Err(Schema4Error::new(
                RuleId::UnknownRole,
                &location,
                format!(
                    "deposit role '{}' has no mask kind in resource dictionary \
                     v{RESOURCE_DICTIONARY_VERSION}",
                    entry.role()
                ),
            ));
        };
        if !declared_roles
            .iter()
            .any(|declared| declared == entry.role())
        {
            return Err(Schema4Error::new(
                RuleId::DepositMaskUndeclared,
                &location,
                format!(
                    "mask '{name}' provides deposit role '{}' which is not declared in \
                     city.toml `deposits`; add it to the city declaration or remove the mask",
                    entry.role()
                ),
            ));
        }
        validate_raster_file(&masks_dir.join(&name), class, class, &location)?;
        let words =
            crate::schema4::raster::decode_l16_png(&masks_dir.join(&name), class, &location)?;
        layers.push(summarize_deposit_words(
            kind, class, class, &words, &location,
        )?);
    }
    layers.sort_by_key(|layer| {
        DepositKind::ALL
            .iter()
            .position(|kind| *kind == layer.kind)
            .unwrap_or(usize::MAX)
    });
    Ok(CityDeposits {
        city: city.to_string(),
        layers,
    })
}

/// Validate a decoded `width × height` deposit block and compute its [`DepositAmounts`].
///
/// Pure word-level entry point: applies the word count and `0..=65534` range checks (via
/// [`validate_raster_words`]) and then computes `total`, `nonzero`, `min`, `max` and `cells`.
/// No I/O; the synthesizer/loader can call this directly after decoding a mask.
///
/// # Errors
///
/// - [`RuleId::RasterExtentMismatch`] when `words.len()` differs from `width × height`;
/// - [`RuleId::RasterWordRange`] when any word exceeds `65534`;
/// - [`RuleId::UnknownRole`] if the dictionary no longer pins the kind's native instance.
pub fn summarize_deposit_words(
    kind: DepositKind,
    width: u32,
    height: u32,
    words: &[u16],
    location: &str,
) -> Result<DepositAmounts, Schema4Error> {
    validate_raster_words(width, height, words, location)?;
    let entry = resolve_role(kind.role())
        .map_err(|error| Schema4Error::new(RuleId::UnknownRole, location, error.to_string()))?;
    let Some(native_instance) = entry.deposit_map_instance() else {
        return Err(Schema4Error::new(
            RuleId::UnknownRole,
            location,
            format!(
                "deposit role '{}' has no pinned native instance in resource dictionary \
                 v{RESOURCE_DICTIONARY_VERSION}",
                entry.role()
            ),
        ));
    };
    let cells = u64::from(width) * u64::from(height);
    let total: u64 = words.iter().map(|word| u64::from(*word)).sum();
    let nonzero = words.iter().filter(|word| **word != 0).count() as u64;
    let min = words.iter().copied().min().unwrap_or(0);
    let max = words.iter().copied().max().unwrap_or(0);
    Ok(DepositAmounts {
        kind,
        role: entry.role(),
        native_instance,
        cells,
        total,
        nonzero,
        min,
        max,
    })
}
