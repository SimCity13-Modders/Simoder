//! Collect bounded mod-owned display images and TOON data before initializing a generation.

use base64::{Engine, engine::general_purpose::STANDARD};
use simoder_scripting::ScriptAssets;
use std::{fs, io::Read, path::Path, sync::Arc};
use walkdir::WalkDir;

/// Read resources without following links and share the snapshot across the mod's callbacks.
pub(crate) fn load(root: &Path) -> Result<Arc<ScriptAssets>, String> {
    let mut assets = ScriptAssets::default();
    let mut remaining = 4 * 1024 * 1024usize;
    for (folder, extension) in [("ui/images", "png"), ("data", "toon"), ("locs", "toon")] {
        let directory = root.join(folder);
        if !directory.try_exists().map_err(|e| e.to_string())? {
            continue;
        }
        let entries = WalkDir::new(directory)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| {
                entry.depth() == 0
                    || !crate::base_hot_reload::is_ignored_script_directory(entry.file_name())
            });
        for item in entries {
            let item = item.map_err(|e| e.to_string())?;
            let metadata = simoder_mods::reject_reparse_or_symlink(item.path())
                .map_err(|error| error.to_string())?;
            if !metadata.is_file()
                || !item
                    .path()
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|value| {
                        if cfg!(windows) {
                            value.eq_ignore_ascii_case(extension)
                        } else {
                            value == extension
                        }
                    })
            {
                continue;
            }
            let name = item
                .path()
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_str()
                .ok_or("non-UTF-8 asset path")?
                .replace('\\', "/");
            let path = simoder_mods::assets::resolve_safe_relative_path(root, &name, None)
                .map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            fs::File::open(path)
                .and_then(|file| {
                    file.take(remaining.min(1024 * 1024) as u64 + 1)
                        .read_to_end(&mut bytes)
                })
                .map_err(|e| e.to_string())?;
            if bytes.len() > 1024 * 1024
                || bytes.len() > remaining
                || assets.images.len() + assets.documents.len() >= 256
            {
                return Err(format!("package resource limit exceeded at {name}"));
            }
            remaining -= bytes.len();
            if extension == "png" {
                simoder_mods::assets::validate_display_png(&bytes, &name)
                    .map_err(|e| e.to_string())?;
                assets.images.insert(
                    name,
                    format!("data:image/png;base64,{}", STANDARD.encode(bytes)),
                );
            } else {
                let source = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
                let value: serde_json::Value = simoder_formats::parse_toon_typed(source)
                    .map_err(|e| format!("{name}: {e}"))?;
                assets.documents.insert(name, value.to_string());
            }
        }
    }
    Ok(Arc::new(assets))
}
