#![forbid(unsafe_code)]

//! Bounded read-only `SimCityData/*.package` UI asset index and raw delivery primitive.
//!
//! The host owns only package indexing, path containment and raw reads (stylesheet text, font
//! bytes, image/asset bytes, `.layout` JSON, `window.scrui` runtime). CSS sanitization/URL
//! rewriting, `@font-face` generation and recursive `.layout` inlining are Simoder-Base UI
//! semantics (`Simoder-Base/ui/src/applicator/game-assets`).

pub mod layouts;

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use dbpf::{IndexEntry, Package, ResourceId};
use parking_lot::Mutex;
use serde_json::Value;
use walkdir::WalkDir;

pub use layouts::{
    GROUP_LAYOUT, GameLayoutSummary, TYPE_LAYOUT, extract_layout_comment, fnv1_lower,
    resolve_layout_instance,
};

const TYPE_CSS: u32 = 0x2C97_8DB6;
const TYPE_PNG: u32 = simoder_formats::symbol_dictionary::PNG_TYPE_ID;
const TYPE_JPG: u32 = 0x3F86_62EA;
const TYPE_GIF: u32 = 0x2F7D_0007;
const TYPE_FONT: u32 = 0x276C_A4B9;
const TYPE_JS: u32 = simoder_formats::symbol_dictionary::JAVASCRIPT_TYPE_ID;
const GROUP_JS: u32 = 0x4046_4200;
const INSTANCE_SCRUI_JS: u32 = 0x7D14_BE70;
const MAX_VIRTUAL_ASSET_PATH_BYTES: usize = 512;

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
/// WebView2's STA thread stalls on first asset load.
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

/// Read-only raw index over `<game_root>/SimCityData/*.package` for UI asset consumers.
#[derive(Default)]
pub struct GameUiAssetProvider {
    packages: Vec<PackageIndex>,
    by_type_instance: HashMap<(u32, u32), (usize, ResourceId)>,
    by_instance: HashMap<u32, (usize, ResourceId)>,
    font_entries: Vec<(u32, usize, ResourceId)>,
    scrui_js_entry: Option<(usize, ResourceId)>,
    layout_entries: Vec<(u32, usize, ResourceId, u32)>,
    cached_layout_summaries: OnceLock<Vec<GameLayoutSummary>>,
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
                // Only components below the scanned SimCityData root are ignored; a custom
                // install path whose ancestor is named e.g. `mods` or `cache` still scans.
                let in_ignored_dir = path.strip_prefix(simcity_data_dir).is_ok_and(|relative| {
                    relative.components().any(|component| {
                        let name = component.as_os_str().to_string_lossy().to_ascii_lowercase();
                        matches!(
                            name.as_str(),
                            "mods"
                                | "simoder"
                                | "simcityuserdata"
                                | "saves"
                                | "backup"
                                | "backups"
                                | "cache"
                        )
                    })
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
                    by_type_instance
                        .insert((entry.id.type_id, entry.id.instance), (pkg_idx, entry.id));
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

        Arc::new(Self {
            packages,
            by_type_instance,
            by_instance,
            font_entries: indexed_fonts,
            scrui_js_entry,
            layout_entries: indexed_layouts,
            cached_layout_summaries: OnceLock::new(),
        })
    }

    fn read_resource(&self, pkg_idx: usize, id: ResourceId) -> Option<Vec<u8>> {
        self.packages.get(pkg_idx)?.read(id)
    }

    /// Read the raw stylesheet text for one `0x2C978DB6` CSS instance identifier.
    pub fn read_stylesheet(&self, instance: u32) -> Option<String> {
        let &(pkg_idx, res_id) = self.by_type_instance.get(&(TYPE_CSS, instance))?;
        let bytes = self.read_resource(pkg_idx, res_id)?;
        String::from_utf8(bytes).ok()
    }

    /// Return all indexed `0x276CA4B9` OpenType/TrueType font instance identifiers.
    pub fn font_instances(&self) -> Vec<u32> {
        self.font_entries.iter().map(|&(inst, _, _)| inst).collect()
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

    /// Read an indexed OpenType/TrueType font resource (`0x276CA4B9`) as raw bytes.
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

    /// Read one raw declarative `.layout` JSON resource by DBPF instance identifier (no inlining).
    pub fn read_layout_value(&self, instance: u32) -> Option<Value> {
        let &(pkg_idx, res_id) = self.by_type_instance.get(&(TYPE_LAYOUT, instance))?;
        let bytes = self.read_resource(pkg_idx, res_id)?;
        let payload = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        let value: Value = serde_json::from_slice(payload).ok()?;
        value.is_object().then_some(value)
    }

    /// Resolve and return the raw declarative `.layout` root for `reference` without inlining.
    pub fn load_layout(&self, reference: &str) -> Result<Value, String> {
        let base = reference.split('#').next().unwrap_or(reference);
        let instance = resolve_layout_instance(base)?;
        self.read_layout_value(instance)
            .ok_or_else(|| format!("layout 0x{instance:08X} ('{reference}') not found"))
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

/// Allowlist a virtual game UI asset path, rejecting traversal, URL schemes and non-allowlisted characters.
pub fn sanitize_virtual_asset_path(reference: &str) -> Option<String> {
    let trimmed = reference.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_VIRTUAL_ASSET_PATH_BYTES || !trimmed.is_ascii() {
        return None;
    }
    let stripped = trimmed
        .strip_prefix("/game/asset/")
        .or_else(|| trimmed.strip_prefix("/game-ui/"))
        .unwrap_or_else(|| trimmed.trim_start_matches('/'));
    let mut parts = Vec::new();
    for seg in stripped.split('/') {
        if seg.is_empty() {
            continue;
        }
        let mut chars = seg.chars();
        let first = chars.next()?;
        if first == '.'
            || !(first.is_ascii_alphanumeric() || first == '_')
            || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            return None;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resources remain readable after the initial package mapping is dropped.
    #[test]
    fn reads_indexed_resources_without_retaining_package_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let id = ResourceId {
            type_id: TYPE_PNG,
            group: 1,
            instance: fnv1_lower("example"),
        };
        dbpf::write_uncompressed_overlay_to_path(
            dir.path().join("assets.package"),
            &[dbpf::OverlayEntry::new(id, b"asset bytes".to_vec())],
        )
        .unwrap();
        let provider = GameUiAssetProvider::open_data_dir(dir.path());
        assert_eq!(
            provider.read_asset("example.png").unwrap().1,
            b"asset bytes"
        );
        std::fs::remove_file(dir.path().join("assets.package")).unwrap();
        assert!(provider.read_asset("example.png").is_none());
    }

    /// Ignored directory names are relative to the scanned SimCityData root, not its ancestors.
    #[test]
    fn ignored_directory_names_apply_only_below_the_scanned_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("mods").join("cache").join("SimCityData");
        std::fs::create_dir_all(root.join("cache")).unwrap();
        let found = ResourceId {
            type_id: TYPE_PNG,
            group: 1,
            instance: fnv1_lower("found"),
        };
        let skipped = ResourceId {
            type_id: TYPE_PNG,
            group: 1,
            instance: fnv1_lower("skipped"),
        };
        dbpf::write_uncompressed_overlay_to_path(
            root.join("SimCityDataEP1.package"),
            &[dbpf::OverlayEntry::new(found, b"found".to_vec())],
        )
        .unwrap();
        dbpf::write_uncompressed_overlay_to_path(
            root.join("cache").join("skipped.package"),
            &[dbpf::OverlayEntry::new(skipped, b"skipped".to_vec())],
        )
        .unwrap();
        let provider = GameUiAssetProvider::open_data_dir(&root);
        assert_eq!(provider.read_asset("found.png").unwrap().1, b"found");
        assert!(provider.read_asset("skipped.png").is_none());
    }

    /// Compressed resource reads use the indexed file offset and RefPack decoder.
    #[test]
    fn reads_compressed_resource_from_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("compressed.package");
        let id = ResourceId {
            type_id: TYPE_PNG,
            group: 1,
            instance: 42,
        };
        let mut bytes = vec![0; 5];
        bytes.extend_from_slice(&[0x10, 0xfb, 0, 0, 8, 0xe1]);
        bytes.extend_from_slice(b"ABCDEFGH");
        bytes.push(0xfc);
        std::fs::write(&path, bytes).unwrap();
        let entry = IndexEntry {
            id,
            unknown: 0,
            offset: 5,
            compressed_size: 15,
            decompressed_size: 8,
            flags: 0,
            compressed: true,
        };
        let package = PackageIndex {
            path,
            entries: [(id, entry)].into_iter().collect(),
        };
        assert_eq!(package.read(id).unwrap(), b"ABCDEFGH");
    }

    #[test]
    fn fnv1_lower_matches_verified_openscp_hash() {
        assert_eq!(fnv1_lower("puck-base"), 0x7AF2_0E3C);
        assert_eq!(fnv1_lower("PUCK-BASE"), 0x7AF2_0E3C);
    }

    /// Asset type constants resolve through the canonical symbol dictionary rather than raw hex.
    #[test]
    fn asset_type_constants_project_the_symbol_dictionary() {
        let lookup = |symbol: &str| {
            simoder_formats::symbol_dictionary::lookup_type_symbol(symbol)
                .unwrap_or_else(|_| panic!("dictionary type '{symbol}' exists"))
                .type_id
        };
        assert_eq!(TYPE_PNG, lookup("type.png"));
        assert_eq!(TYPE_JS, lookup("type.javascript"));
        assert_eq!(TYPE_LAYOUT, TYPE_JS);
    }

    #[test]
    fn delivers_raw_stylesheet_and_layout_without_composition() {
        let dir = tempfile::tempdir().unwrap();
        let css_id = ResourceId {
            type_id: TYPE_CSS,
            group: 0,
            instance: 0x9231_9616,
        };
        let layout_id = ResourceId {
            type_id: TYPE_LAYOUT,
            group: GROUP_LAYOUT,
            instance: 1,
        };
        let raw_css = "/* x */ .a{background:url(../Graphics/Common/a.png);}";
        let raw_layout = serde_json::json!({
            "instanceID": 1,
            "children": [{ "instanceID": 2, "layoutPath": "Layouts/Child.js", "width": 10 }]
        });
        dbpf::write_uncompressed_overlay_to_path(
            dir.path().join("ui.package"),
            &[
                dbpf::OverlayEntry::new(css_id, raw_css.as_bytes().to_vec()),
                dbpf::OverlayEntry::new(layout_id, serde_json::to_vec(&raw_layout).unwrap()),
            ],
        )
        .unwrap();
        let provider = GameUiAssetProvider::open_data_dir(dir.path());
        assert_eq!(
            provider.read_stylesheet(0x9231_9616).as_deref(),
            Some(raw_css)
        );
        let layout = provider.load_layout("0x00000001#42").unwrap();
        assert_eq!(layout["instanceID"], 1);
        assert_eq!(layout["children"][0]["layoutPath"], "Layouts/Child.js");
        assert!(provider.load_layout("Layouts/Child.js").is_err());
    }

    #[test]
    fn rejects_traversal_and_external_asset_paths() {
        assert!(sanitize_virtual_asset_path("../../secret.png").is_none());
        assert!(sanitize_virtual_asset_path("https://evil.test/x.png").is_none());
        assert!(sanitize_virtual_asset_path("a\\b.png").is_none());
        assert!(sanitize_virtual_asset_path("a%2e%2e/b.png").is_none());
        assert!(sanitize_virtual_asset_path("a?x=1").is_none());
        assert_eq!(
            sanitize_virtual_asset_path("/game/asset/Graphics/Common/a.png").as_deref(),
            Some("Graphics/Common/a.png")
        );
        assert_eq!(
            sanitize_virtual_asset_path("/game-ui/Graphics/Common/a.png").as_deref(),
            Some("Graphics/Common/a.png")
        );
    }
}
