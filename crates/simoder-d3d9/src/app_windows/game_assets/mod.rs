#![forbid(unsafe_code)]

//! Read-only in-memory `SimCityData/*.package` UI asset, stylesheet, and `.layout` provider
//! shared across external `AppWindow`s, Launcher `EAWebKit` fallback injection, and `UiKit.GameLayout`.

pub mod css;
pub mod fonts;
pub mod layouts;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use dbpf::{IndexEntry, Package, ResourceId};
use parking_lot::Mutex;
use serde_json::Value;
use walkdir::WalkDir;

pub use css::{
    COMPATIBILITY_BASE_STYLE_IDS, COMPATIBILITY_HUD_STYLE_IDS,
    LAUNCHER_ACTIVE_AUTOGEN_CLASSES, active_autogen_styles, compatibility_hud_gradients,
    detect_stylesheet_name, inline_css_asset_data_urls, rewrite_css_asset_urls,
    sanitize_stylesheet_text, sanitize_virtual_asset_path,
};
pub use fonts::{GameFontDescriptor, format_font_face_css, parse_opentype_descriptor};
pub use layouts::{
    GROUP_LAYOUT, GameLayoutSummary, TYPE_LAYOUT, extract_layout_comment, fnv1_lower,
    load_and_inline_layout, resolve_layout_instance,
};

const TYPE_CSS: u32 = 0x2C97_8DB6;
const TYPE_PNG: u32 = 0x2F7D_0004;
const TYPE_JPG: u32 = 0x3F86_62EA;
const TYPE_GIF: u32 = 0x2F7D_0007;
const TYPE_FONT: u32 = 0x276C_A4B9;
const TYPE_JS: u32 = 0x6777_1F5C;
const GROUP_JS: u32 = 0x4046_4200;
const INSTANCE_SCRUI_JS: u32 = 0x7D14_BE70;

static SHARED_GAME_ASSETS: OnceLock<Mutex<Option<Arc<GameUiAssetProvider>>>> = OnceLock::new();
static SHARED_GAME_DATA_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn shared_assets_slot() -> &'static Mutex<Option<Arc<GameUiAssetProvider>>> {
    SHARED_GAME_ASSETS.get_or_init(|| Mutex::new(None))
}

fn shared_data_dir_slot() -> &'static Mutex<Option<PathBuf>> {
    SHARED_GAME_DATA_DIR.get_or_init(|| Mutex::new(None))
}

/// Record the `SimCityData` directory for lazy initialization of [`shared_game_assets`]
/// and pre-warm the index on a background thread so neither `simoder-bootstrap` nor
/// WebView2's STA thread stalls on first CSS load.
pub fn configure_shared_game_data_dir(simcity_data_dir: &Path) {
    *shared_data_dir_slot().lock() = Some(simcity_data_dir.to_path_buf());
    #[cfg(not(test))]
    {
        static WARMUP_STARTED: AtomicBool = AtomicBool::new(false);
        if simcity_data_dir.is_dir()
            && shared_assets_slot().lock().is_none()
            && WARMUP_STARTED
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            let _ = std::thread::Builder::new()
                .name("simoder-assets-warmup".to_string())
                .spawn(|| {
                    let _ = shared_game_assets();
                });
        }
    }
}

/// Index `simcity_data_dir` once and store it as the process-wide shared [`GameUiAssetProvider`].
pub fn set_shared_game_assets(simcity_data_dir: &Path) -> Arc<GameUiAssetProvider> {
    configure_shared_game_data_dir(simcity_data_dir);
    let provider = GameUiAssetProvider::open_data_dir(simcity_data_dir);
    *shared_assets_slot().lock() = Some(Arc::clone(&provider));
    provider
}

/// Return the currently configured process-wide [`GameUiAssetProvider`], initializing lazily
/// from [`configure_shared_game_data_dir`] when needed.
pub fn shared_game_assets() -> Option<Arc<GameUiAssetProvider>> {
    if let Some(existing) = shared_assets_slot().lock().clone() {
        return Some(existing);
    }
    let dir = shared_data_dir_slot().lock().clone()?;
    let provider = GameUiAssetProvider::open_data_dir(&dir);
    let mut slot = shared_assets_slot().lock();
    if let Some(existing) = slot.as_ref() {
        return Some(Arc::clone(existing));
    }
    *slot = Some(Arc::clone(&provider));
    Some(provider)
}

fn package_sort_rank(path: &Path) -> (u8, String) {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let rank = if name.contains("ep1") {
        4
    } else if name.contains("dlc") {
        3
    } else if name.contains("graphics") {
        2
    } else if name.contains("game") {
        1
    } else {
        0
    };
    (rank, path.to_string_lossy().to_ascii_lowercase())
}

/// File-backed package index that does not retain a full-file memory mapping.
struct PackageIndex {
    path: PathBuf,
    entries: HashMap<ResourceId, IndexEntry>,
}

impl PackageIndex {
    /// Read and decode one indexed resource using bounded file I/O.
    fn read(&self, id: ResourceId) -> Option<Vec<u8>> {
        let entry = self.entries.get(&id)?;
        let len = usize::try_from(entry.stored_len()).ok()?;
        let mut file = std::fs::File::open(&self.path).ok()?;
        file.seek(SeekFrom::Start(entry.offset)).ok()?;
        let mut bytes = vec![0; len];
        file.read_exact(&mut bytes).ok()?;
        if entry.compressed {
            dbpf::refpack_decompress(&bytes, entry.decompressed_size as usize).ok()
        } else {
            Some(bytes)
        }
    }
}

/// Read-only index over `<game_root>/SimCityData/*.package` for `AppWindow` & Launcher UI.
#[derive(Default)]
pub struct GameUiAssetProvider {
    packages: Vec<PackageIndex>,
    by_type_instance: HashMap<(u32, u32), (usize, ResourceId)>,
    by_instance: HashMap<u32, (usize, ResourceId)>,
    font_entries: Vec<(u32, usize, ResourceId)>,
    scrui_js_entry: Option<(usize, ResourceId)>,
    layout_entries: Vec<(u32, usize, ResourceId, u32)>,
    cached_layout_summaries: OnceLock<Vec<GameLayoutSummary>>,
    cached_layouts: Mutex<HashMap<u32, Arc<Value>>>,
    cached_bundle_css: Option<String>,
    cached_launcher_css: OnceLock<String>,
}

impl GameUiAssetProvider {
    /// Index `.package` files under `simcity_data_dir` without extracting files to disk.
    pub fn open_data_dir(simcity_data_dir: &Path) -> Arc<Self> {
        let mut packages = Vec::new();
        let mut by_type_instance = HashMap::new();
        let mut by_instance = HashMap::new();
        let mut font_entries: BTreeMap<u32, (usize, ResourceId)> = BTreeMap::new();
        let mut scrui_js_entry: Option<(usize, ResourceId)> = None;
        let mut layout_entries: BTreeMap<u32, (usize, ResourceId, u32)> = BTreeMap::new();

        if simcity_data_dir.is_dir() {
            let mut pkg_paths = Vec::new();
            for entry in WalkDir::new(simcity_data_dir)
                .follow_links(false)
                .max_depth(4)
                .into_iter()
                .filter_map(Result::ok)
            {
                if entry.file_type().is_symlink() {
                    continue;
                }
                let path = entry.path();
                if path.is_dir() {
                    continue;
                }
                let in_ignored_dir = path.components().any(|c| {
                    let s = c.as_os_str().to_string_lossy().to_ascii_lowercase();
                    matches!(
                        s.as_str(),
                        "mods" | "simoder" | "simcityuserdata" | "saves" | "backup" | "backups" | "cache"
                    )
                });
                if in_ignored_dir {
                    continue;
                }
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("package"))
                {
                    pkg_paths.push(path.to_path_buf());
                }
            }
            pkg_paths.sort_by_key(|p| package_sort_rank(p));

            for path in pkg_paths {
                let Ok(pkg) = Package::open(&path) else {
                    continue;
                };
                let pkg_idx = packages.len();
                let mut entries = HashMap::new();
                for entry in pkg.entries() {
                    by_type_instance.insert((entry.id.type_id, entry.id.instance), (pkg_idx, entry.id));
                    by_instance.insert(entry.id.instance, (pkg_idx, entry.id));
                    entries.entry(entry.id).or_insert_with(|| entry.clone());
                    if entry.id.type_id == TYPE_FONT {
                        font_entries.insert(entry.id.instance, (pkg_idx, entry.id));
                    } else if entry.id.type_id == TYPE_JS
                        && entry.id.group == GROUP_JS
                        && entry.id.instance == INSTANCE_SCRUI_JS
                    {
                        scrui_js_entry = Some((pkg_idx, entry.id));
                    } else if entry.id.type_id == TYPE_LAYOUT && entry.id.group == GROUP_LAYOUT {
                        layout_entries.insert(
                            entry.id.instance,
                            (pkg_idx, entry.id, entry.decompressed_size),
                        );
                    }
                }
                packages.push(PackageIndex { path, entries });
            }
        }

        let indexed_fonts: Vec<(u32, usize, ResourceId)> = font_entries
            .into_iter()
            .map(|(inst, (pkg_idx, res_id))| (inst, pkg_idx, res_id))
            .collect();

        let indexed_layouts: Vec<(u32, usize, ResourceId, u32)> = layout_entries
            .into_iter()
            .map(|(inst, (pkg_idx, res_id, size_bytes))| (inst, pkg_idx, res_id, size_bytes))
            .collect();

        let mut provider = Self {
            packages,
            by_type_instance,
            by_instance,
            font_entries: indexed_fonts,
            scrui_js_entry,
            layout_entries: indexed_layouts,
            cached_layout_summaries: OnceLock::new(),
            cached_layouts: Mutex::default(),
            cached_bundle_css: None,
            cached_launcher_css: OnceLock::new(),
        };
        provider.cached_bundle_css = Some(provider.build_stylesheet_bundle());
        Arc::new(provider)
    }

    fn read_resource(&self, pkg_idx: usize, id: ResourceId) -> Option<Vec<u8>> {
        self.packages.get(pkg_idx)?.read(id)
    }

    fn build_stylesheet_bundle(&self) -> String {
        let mut parts = Vec::new();
        for &(inst, pkg_idx, res_id) in &self.font_entries {
            let Some(bytes) = self.read_resource(pkg_idx, res_id) else {
                continue;
            };
            if let Some(desc) = parse_opentype_descriptor(inst, &bytes) {
                parts.push(format_font_face_css(&desc));
            }
        }
        for inst in COMPATIBILITY_HUD_STYLE_IDS {
            let Some(&(pkg_idx, res_id)) = self.by_type_instance.get(&(TYPE_CSS, inst)) else {
                continue;
            };
            let Some(bytes) = self.read_resource(pkg_idx, res_id) else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let cleaned = sanitize_stylesheet_text(text);
            let grads = compatibility_hud_gradients(&cleaned);
            parts.push(rewrite_css_asset_urls(&grads));
        }
        parts.join("\n")
    }

    fn build_launcher_stylesheet_bundle(&self) -> String {
        let active_autogen: HashSet<&str> =
            LAUNCHER_ACTIVE_AUTOGEN_CLASSES.iter().copied().collect();
        let mut parts = Vec::new();
        for inst in COMPATIBILITY_HUD_STYLE_IDS {
            let Some(&(pkg_idx, res_id)) = self.by_type_instance.get(&(TYPE_CSS, inst)) else {
                continue;
            };
            let Some(bytes) = self.read_resource(pkg_idx, res_id) else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let display = detect_stylesheet_name(inst, text);
            let filtered = if display.to_ascii_lowercase().starts_with("autogen") {
                active_autogen_styles(text, &active_autogen)
            } else {
                sanitize_stylesheet_text(text)
            };
            if filtered.trim().is_empty() {
                continue;
            }
            let grads = compatibility_hud_gradients(&filtered);
            parts.push(inline_css_asset_data_urls(&grads, |p| self.read_asset(p)));
        }
        parts.join("\n")
    }

    /// Return the combined sanitized 10-sheet game CSS bundle for `AppWindow` `ShadowRoot` stages.
    pub fn stylesheet_bundle(&self) -> &str {
        self.cached_bundle_css.as_deref().unwrap_or("")
    }

    /// Return the compact Launcher fallback CSS bundle (base sheets + active autogen rules + `data:` URIs).
    pub fn launcher_stylesheet_bundle(&self) -> &str {
        self.cached_launcher_css
            .get_or_init(|| self.build_launcher_stylesheet_bundle())
            .as_str()
    }

    /// Resolve an asset by virtual path (e.g. `Graphics/Common/Buttons/Button_Standard_Medium_Normal.png`).
    pub fn read_asset(&self, virtual_path: &str) -> Option<(&'static str, Vec<u8>)> {
        let clean = sanitize_virtual_asset_path(virtual_path)?;
        let file_name = clean.rsplit('/').next()?;
        let (stem, ext) = file_name.rsplit_once('.')?;
        let ext_lower = ext.to_ascii_lowercase();
        let hash = fnv1_lower(stem);

        let (type_hint, mime): (Option<u32>, &'static str) = match ext_lower.as_str() {
            "png" => (Some(TYPE_PNG), "image/png"),
            "jpg" | "jpeg" => (Some(TYPE_JPG), "image/jpeg"),
            "gif" => (Some(TYPE_GIF), "image/gif"),
            "css" => (Some(TYPE_CSS), "text/css"),
            "ttf" => (None, "font/ttf"),
            "otf" => (None, "font/otf"),
            _ => return None,
        };

        let (pkg_idx, res_id) = match type_hint {
            Some(tid) => *self.by_type_instance.get(&(tid, hash))?,
            None => *self.by_instance.get(&hash)?,
        };
        let bytes = self.read_resource(pkg_idx, res_id)?;
        Some((mime, bytes))
    }

    /// Read an indexed OpenType/TrueType font resource (`0x276CA4B9`) by its hex instance ID.
    pub fn read_font(&self, instance: u32) -> Option<(&'static str, Vec<u8>)> {
        let &(pkg_idx, res_id) = self.by_type_instance.get(&(TYPE_FONT, instance))?;
        let bytes = self.read_resource(pkg_idx, res_id)?;
        let mime = if bytes.starts_with(b"OTTO") {
            "font/otf"
        } else {
            "font/ttf"
        };
        Some((mime, bytes))
    }

    /// Read SimCity's compiled `window.scrui` runtime (`7D14BE70.js`) directly from `SimCityData`.
    pub fn read_scrui_runtime_js(&self) -> Option<Vec<u8>> {
        let (pkg_idx, res_id) = self.scrui_js_entry?;
        self.read_resource(pkg_idx, res_id)
    }

    /// Load and recursively inline a declarative `.layout` JSON resource from `SimCityData`.
    pub fn load_layout(&self, reference: &str) -> Result<Value, String> {
        let instance = resolve_layout_instance(reference)?;
        if let Some(layout) = self.cached_layouts.lock().get(&instance).cloned() {
            return Ok((*layout).clone());
        }
        let layout = load_and_inline_layout(reference, &|inst| {
            let &(pkg_idx, res_id) = self.by_type_instance.get(&(TYPE_LAYOUT, inst))?;
            self.read_resource(pkg_idx, res_id)
        })?;
        let mut cached = self.cached_layouts.lock();
        // Keep the cache bounded when tools enumerate every layout in the installation.
        if cached.len() < 128 {
            cached.insert(instance, Arc::new(layout.clone()));
        }
        Ok(layout)
    }

    /// Return summaries of all indexed declarative `.layout` resources, extracting comments lazily.
    pub fn list_layouts(&self) -> &[GameLayoutSummary] {
        self.cached_layout_summaries
            .get_or_init(|| {
                self.layout_entries
                    .iter()
                    .map(|&(inst, pkg_idx, res_id, size_bytes)| {
                        let comment = self
                            .read_resource(pkg_idx, res_id)
                            .map(|bytes| extract_layout_comment(&bytes))
                            .unwrap_or_default();
                        GameLayoutSummary {
                            instance: format!("{inst:08X}"),
                            comment,
                            size_bytes,
                        }
                    })
                    .collect()
            })
            .as_slice()
    }
}

#[cfg(test)]
mod tests {
    use super::*;






    /// Resources remain readable after the initial package mapping is dropped.
    #[test]
    fn reads_indexed_resources_without_retaining_package_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let id = ResourceId { type_id: TYPE_PNG, group: 1, instance: fnv1_lower("example") };
        dbpf::write_uncompressed_overlay_to_path(
            dir.path().join("assets.package"),
            &[dbpf::OverlayEntry::new(id, b"asset bytes".to_vec())],
        ).unwrap();
        let provider = GameUiAssetProvider::open_data_dir(dir.path());
        assert_eq!(provider.read_asset("example.png").unwrap().1, b"asset bytes");
        std::fs::remove_file(dir.path().join("assets.package")).unwrap();
        assert!(provider.read_asset("example.png").is_none());
    }

    /// Compressed resource reads use the indexed file offset and RefPack decoder.
    #[test]
    fn reads_compressed_resource_from_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("compressed.package");
        let id = ResourceId { type_id: TYPE_PNG, group: 1, instance: 42 };
        let mut bytes = vec![0; 5];
        bytes.extend_from_slice(&[0x10, 0xfb, 0, 0, 8, 0xe1]);
        bytes.extend_from_slice(b"ABCDEFGH");
        bytes.push(0xfc);
        std::fs::write(&path, bytes).unwrap();
        let entry = IndexEntry { id, unknown: 0, offset: 5, compressed_size: 15, decompressed_size: 8, flags: 0, compressed: true };
        let package = PackageIndex { path, entries: [(id, entry)].into_iter().collect() };
        assert_eq!(package.read(id).unwrap(), b"ABCDEFGH");
    }

    #[test]
    fn fnv1_lower_matches_verified_openscp_hash() {
        assert_eq!(fnv1_lower("puck-base"), 0x7AF2_0E3C);
        assert_eq!(fnv1_lower("PUCK-BASE"), 0x7AF2_0E3C);
    }

    #[test]
    fn converts_moz_linear_gradient_and_rewrites_urls() {
        let src = ".x{background-image:-moz-linear-gradient(50% -0% -90deg,\n rgba(1, 2, 3, 1) 0%,\n rgba(4, 5, 6, 1) 100%);background:url('../Graphics/Common/foo.png');}";
        let conv = rewrite_css_asset_urls(&compatibility_hud_gradients(src));
        assert!(conv.contains("linear-gradient(-90deg, rgba(1, 2, 3, 1) 0%, rgba(4, 5, 6, 1) 100%)"));
        assert!(conv.contains("url(\"/game/asset/Graphics/Common/foo.png\")"));

        let kw = compatibility_hud_gradients("a{-moz-linear-gradient(right, red, blue);}");
        assert_eq!(kw, "a{linear-gradient(180deg, red, blue);}");
    }

    #[test]
    fn filters_autogen_styles_to_active_classes() {
        let css = "/* header */\n.btn-genericNormal.pinCenter{color:red;}\n.unusedClass.pinTop{color:blue;}";
        let active: HashSet<&str> = ["btn-genericNormal"].into_iter().collect();
        let filtered = active_autogen_styles(css, &active);
        assert!(filtered.contains("btn-genericNormal"));
        assert!(!filtered.contains("unusedClass"));
    }

    #[test]
    fn resolves_layout_ids_and_inlines_modules_with_cycle_guard() {
        assert_eq!(
            resolve_layout_instance("Layouts/Palette/CategoryButtonWithIcon2.js").unwrap(),
            0x33B3_7BAE
        );
        assert_eq!(
            resolve_layout_instance("Layouts/Palette/BudgetButton.js").unwrap(),
            0xDE28_6E0E
        );
        assert_eq!(resolve_layout_instance("0x154B8B98").unwrap(), 0x154B_8B98);
        assert!(resolve_layout_instance("../secret.js").is_err());

        let child_id = resolve_layout_instance("Layouts/Child.js").unwrap();
        let root_json = serde_json::json!({
            "instanceID": 1,
            "children": [{
                "instanceID": 10,
                "layoutPath": "Layouts/Child.js",
                "width": 120
            }]
        });
        let child_json = serde_json::json!({
            "instanceID": 99,
            "width": 50,
            "children": [{ "instanceID": 2, "text": "Hi" }]
        });
        let inlined = load_and_inline_layout("0x00000001", &|id| {
            if id == 1 {
                Some(serde_json::to_vec(&root_json).unwrap())
            } else if id == child_id {
                Some(serde_json::to_vec(&child_json).unwrap())
            } else {
                None
            }
        })
        .expect("module inline should succeed");
        assert_eq!(inlined["children"][0]["width"], 120);
        assert!(inlined["children"][0].get("layoutPath").is_none());
        assert_eq!(inlined["children"][0]["children"][0]["instanceID"], fnv1_lower("10::2"));

        // Cycle must fail cleanly rather than recursing infinitely.
        let cyclic = serde_json::json!({
            "instanceID": 1,
            "children": [{ "instanceID": 2, "layoutPath": "0x00000001" }]
        });
        assert!(
            load_and_inline_layout("0x00000001", &|_| Some(serde_json::to_vec(&cyclic).unwrap()))
                .is_err()
        );
    }

    #[test]
    fn rejects_traversal_and_external_asset_paths() {
        assert!(sanitize_virtual_asset_path("../../secret.png").is_none());
        assert!(sanitize_virtual_asset_path("https://evil.test/x.png").is_none());
        assert!(sanitize_virtual_asset_path("a\\b.png").is_none());
        assert_eq!(
            sanitize_virtual_asset_path("/game/asset/Graphics/Common/a.png").as_deref(),
            Some("Graphics/Common/a.png")
        );
    }
}

