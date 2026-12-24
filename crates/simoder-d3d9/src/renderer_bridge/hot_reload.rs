#![forbid(unsafe_code)]

//! Automatic hot-reload poller for the active shader pack (Phase C).
//!
//! The poller runs on its own non-render thread, independent of `dev_mode`/`hot_reload_enabled`
//! and of the EAWebKit UI tick. It fingerprints the active pack source tree (`pack.toml` +
//! `shaders/**` + any unexpected regular file) by content, requires two consecutive matching scans
//! (`HOT_RELOAD_SETTLE_SCANS`), then re-reads/compiles the pack off the render thread and stages a
//! hot pending generation. `on_present_before` applies that pending generation on the render thread.
//! Invalid edits or compile failures are logged and leave the previous generation active; a
//! disappeared active pack stages a Clear (retail) after the same two-scan settle.

use std::path::{Path, PathBuf};

use simoder_core::{Digest, Sha256, hex};
use walkdir::WalkDir;

use super::limits::limits;
use super::pack::read_bounded_bytes;
use super::{HOT_RELOAD_SETTLE_SCANS, MAX_PACK_TOTAL_BYTES};

/// Action requested by one poller observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HotReloadAction {
    /// No settled change yet.
    None,
    /// Source content settled on a changed fingerprint: reload the active pack.
    Reload,
    /// Active pack directory stayed missing for the settle window: clear to retail.
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Candidate {
    Fingerprint(String),
    Missing,
}

/// Pure two-scan settle state machine for one active pack root.
#[derive(Debug, Default)]
pub(crate) struct HotReloadTracker {
    active: Option<(String, PathBuf)>,
    baseline: Option<String>,
    candidate: Option<Candidate>,
    hits: u32,
}

impl HotReloadTracker {
    /// Create an empty tracker (the next active-pack observation becomes the baseline).
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Observe one poll. `fingerprint = None` means the active root is missing; the first
    /// observation of a new active pack (or a missing root at first observation) establishes the
    /// baseline. A changed value must be observed for [`HOT_RELOAD_SETTLE_SCANS`] consecutive polls
    /// before the action is returned. The baseline advances only when the caller calls
    /// [`Self::acknowledge`], so a settled edit skipped because a pending swap exists is retried on
    /// the next poll instead of being forgotten.
    pub(crate) fn observe(
        &mut self,
        active: Option<(&str, &Path)>,
        fingerprint: Option<&str>,
    ) -> HotReloadAction {
        let Some((id, root)) = active else {
            self.active = None;
            self.baseline = None;
            self.candidate = None;
            self.hits = 0;
            return HotReloadAction::None;
        };
        let same = self
            .active
            .as_ref()
            .is_some_and(|(active_id, active_root)| active_id == id && active_root == root);
        if !same {
            self.active = Some((id.to_string(), root.to_path_buf()));
            self.baseline = fingerprint.map(str::to_string);
            self.candidate = None;
            self.hits = 0;
            return HotReloadAction::None;
        }
        if let (Some(current), Some(baseline)) = (fingerprint, self.baseline.as_deref())
            && current == baseline
        {
            self.candidate = None;
            self.hits = 0;
            return HotReloadAction::None;
        }
        let candidate = match fingerprint {
            Some(value) => Candidate::Fingerprint(value.to_string()),
            None => Candidate::Missing,
        };
        if self.candidate.as_ref() == Some(&candidate) {
            self.hits = self.hits.saturating_add(1).min(HOT_RELOAD_SETTLE_SCANS);
            if self.hits >= HOT_RELOAD_SETTLE_SCANS {
                return match &candidate {
                    Candidate::Fingerprint(_) => HotReloadAction::Reload,
                    Candidate::Missing => HotReloadAction::Clear,
                };
            }
        } else {
            self.candidate = Some(candidate);
            self.hits = 1;
        }
        HotReloadAction::None
    }

    /// Advance the baseline after `action` was accepted (staged, or attempted and rejected as
    /// invalid). A skipped action is not acknowledged and therefore retried on the next poll.
    pub(crate) fn acknowledge(&mut self, action: HotReloadAction) {
        match action {
            HotReloadAction::None => {}
            HotReloadAction::Reload => {
                self.baseline = match self.candidate.take() {
                    Some(Candidate::Fingerprint(value)) => Some(value),
                    Some(Candidate::Missing) | None => None,
                };
                self.hits = 0;
            }
            HotReloadAction::Clear => {
                // Re-arm baseline detection if the pack remains visible while Clear is pending.
                self.active = None;
                self.baseline = None;
                self.candidate = None;
                self.hits = 0;
            }
        }
    }

    /// A source scan failed (unreadable/symlink/oversized); restart the settle window without
    /// changing the baseline and without staging Clear.
    pub(crate) fn invalidate_candidate(&mut self) {
        self.candidate = None;
        self.hits = 0;
    }
}

/// Content fingerprint of one pack source tree, bounded by the pack file/byte limits.
///
/// `Ok(None)` means the root directory is absent (candidate for Clear); `Err` means the tree is
/// unreadable, contains a non-regular entry, or exceeds the scan bounds. Unexpected regular files
/// are included in the fingerprint so adding one triggers a reload attempt that fails closed.
pub(crate) fn fingerprint_pack_root(root: &Path) -> Result<Option<String>, String> {
    let limits = limits();
    // Root and every entry go through the shared reparse/symlink owner; a missing root is the
    // Clear candidate, while a junction/symlink root is rejected before walking through it.
    let root_metadata = match simoder_formats::reject_reparse_or_symlink(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("pack root is unusable: {error}")),
    };
    if !root_metadata.is_dir() {
        return Err("pack root is not a directory".into());
    }
    let mut files: Vec<(String, PathBuf, u64)> = Vec::new();
    let mut total: u64 = 0;
    let mut entries_seen = 0usize;
    for entry in WalkDir::new(root).follow_links(false) {
        let entry = entry.map_err(|error| format!("scan failed: {error}"))?;
        let path = entry.path();
        if path == root {
            continue;
        }
        entries_seen += 1;
        if entries_seen > limits.max_pack_entries {
            return Err(format!(
                "pack tree exceeds {} entries (set {})",
                limits.max_pack_entries,
                super::limits::MAX_PACK_ENTRIES_ENV
            ));
        }
        let metadata = simoder_formats::reject_reparse_or_symlink(path)
            .map_err(|error| format!("unsafe pack entry '{}': {error}", path.display()))?;
        if metadata.is_dir() {
            continue;
        }
        if !metadata.is_file() {
            return Err(format!("non-regular entry at {}", path.display()));
        }
        let relative = path
            .strip_prefix(root)
            .map_err(|_| "path escaped pack root".to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        files.push((relative, path.to_path_buf(), metadata.len()));
        total = total.saturating_add(metadata.len());
        if files.len() > limits.max_pack_files {
            return Err(format!(
                "pack tree exceeds {} files (set {})",
                limits.max_pack_files,
                super::limits::MAX_PACK_FILES_ENV
            ));
        }
        if total > MAX_PACK_TOTAL_BYTES {
            return Err(format!("pack tree exceeds {MAX_PACK_TOTAL_BYTES} bytes"));
        }
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hasher = Sha256::new();
    hasher.update(b"simoder.shader-pack.hot.v1\0");
    let mut total_read: u64 = 0;
    for (relative, path, length) in files {
        let remaining = MAX_PACK_TOTAL_BYTES.saturating_sub(total_read) as usize;
        let bytes = read_bounded_bytes(&path, remaining, "pack file")?;
        if bytes.len() as u64 != length {
            return Err(format!("file changed during scan: {relative}"));
        }
        total_read = total_read.saturating_add(bytes.len() as u64);
        hasher.update((relative.len() as u32).to_le_bytes());
        hasher.update(relative.as_bytes());
        hasher.update((bytes.len() as u32).to_le_bytes());
        hasher.update(&bytes);
    }
    Ok(Some(hex::encode(hasher.finalize())))
}

/// Spawn the automatic hot-reload poller once (called from `runtime::bootstrap`).
#[cfg(all(windows, not(test)))]
pub(crate) fn spawn_watcher() {
    let spawned = std::thread::Builder::new()
        .name("simoder-shader-hot-reload".into())
        .spawn(watcher_loop);
    if let Err(error) = spawned {
        super::emit_bridge_log(
            simoder_core::LogLevel::Warning,
            &format!("BRIDGE warning hot-reload-watcher-spawn-failed: {error}"),
        );
    }
}

/// Non-native/test builds have no loader thread to watch.
#[cfg(not(all(windows, not(test))))]
pub(crate) fn spawn_watcher() {}

#[cfg(all(windows, not(test)))]
fn watcher_loop() {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let mut tracker = HotReloadTracker::new();
    let interval = Duration::from_millis(super::HOT_RELOAD_POLL_MS);
    let mut last_scan_error: Option<String> = None;
    while !crate::win32_loader::LOADER_STOPPING.load(Ordering::Acquire) {
        std::thread::sleep(interval);
        if crate::win32_loader::LOADER_STOPPING.load(Ordering::Acquire) {
            break;
        }
        // Live mod enable/disable and capability changes are evaluated every poll, even when no
        // pack is currently active, so newly enabled packs are discovered and revoked packs clear.
        super::runtime::authorization_tick();
        let active = super::runtime::active_pack_identity();
        let Some((pack_id, root)) = active else {
            let _ = tracker.observe(None, None);
            last_scan_error = None;
            continue;
        };
        let fingerprint = match fingerprint_pack_root(&root) {
            Ok(fingerprint) => {
                last_scan_error = None;
                fingerprint
            }
            Err(error) => {
                if last_scan_error.as_deref() != Some(error.as_str()) {
                    super::emit_bridge_log(
                        simoder_core::LogLevel::Warning,
                        &format!("BRIDGE hot-reload-scan-failed pack={pack_id} reason={error}"),
                    );
                    last_scan_error = Some(error);
                }
                tracker.invalidate_candidate();
                continue;
            }
        };
        match tracker.observe(
            Some((pack_id.as_str(), root.as_path())),
            fingerprint.as_deref(),
        ) {
            HotReloadAction::None => {}
            HotReloadAction::Reload => match super::runtime::hot_reload_active(&pack_id) {
                Ok(result) if result.staged => {
                    tracker.acknowledge(HotReloadAction::Reload);
                    super::emit_bridge_log(
                        simoder_core::LogLevel::Info,
                        &format!("BRIDGE hot-reload staged pack={pack_id}"),
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    // Invalid content must not retry every poll; advance past the rejected edit.
                    tracker.acknowledge(HotReloadAction::Reload);
                    super::emit_bridge_log(
                        simoder_core::LogLevel::Warning,
                        &format!("BRIDGE hot-reload-rejected pack={pack_id} reason={error}"),
                    );
                }
            },
            HotReloadAction::Clear => {
                if super::runtime::stage_hot_reload_clear(&pack_id) {
                    tracker.acknowledge(HotReloadAction::Clear);
                    super::emit_bridge_log(
                        simoder_core::LogLevel::Warning,
                        &format!("BRIDGE hot-reload-clear staged pack={pack_id}"),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_matching_scans_are_required_before_reload_or_clear() {
        let root = Path::new("C:/packs/tint");
        let mut tracker = HotReloadTracker::new();
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v1")),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v1")),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v2")),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v2")),
            HotReloadAction::Reload
        );
        tracker.acknowledge(HotReloadAction::Reload);
        // Baseline advanced: v2 is stable and does not reload again.
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v2")),
            HotReloadAction::None
        );
        // An intermediate value resets the settle window; two matching v1 scans then reload.
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v3")),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v1")),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v1")),
            HotReloadAction::Reload
        );
        tracker.acknowledge(HotReloadAction::Reload);
        // Two consecutive missing scans after a known baseline clear to retail.
        assert_eq!(
            tracker.observe(Some(("tint", root)), None),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), None),
            HotReloadAction::Clear
        );
        tracker.acknowledge(HotReloadAction::Clear);
    }

    #[test]
    fn missing_at_first_observation_settles_to_clear_and_active_change_rebaselines() {
        let root = Path::new("C:/packs/tint");
        let mut tracker = HotReloadTracker::new();
        assert_eq!(
            tracker.observe(Some(("tint", root)), None),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), None),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), None),
            HotReloadAction::Clear
        );
        tracker.acknowledge(HotReloadAction::Clear);
        // A different active pack becomes the new baseline.
        assert_eq!(
            tracker.observe(Some(("other", root)), Some("v5")),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("other", root)), Some("v5")),
            HotReloadAction::None
        );
    }

    #[test]
    fn settled_edit_is_retried_until_acknowledged() {
        let root = Path::new("C:/packs/tint");
        let mut tracker = HotReloadTracker::new();
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v1")),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v2")),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v2")),
            HotReloadAction::Reload
        );
        // A pending swap defers the hot reload; the settled edit must be returned again rather than
        // silently advancing the baseline.
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v2")),
            HotReloadAction::Reload
        );
        tracker.acknowledge(HotReloadAction::Reload);
        assert_eq!(
            tracker.observe(Some(("tint", root)), Some("v2")),
            HotReloadAction::None
        );

        // Same for a settled Clear while a pending swap exists.
        assert_eq!(
            tracker.observe(Some(("tint", root)), None),
            HotReloadAction::None
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), None),
            HotReloadAction::Clear
        );
        assert_eq!(
            tracker.observe(Some(("tint", root)), None),
            HotReloadAction::Clear
        );
        tracker.acknowledge(HotReloadAction::Clear);
    }

    #[test]
    fn fingerprint_is_deterministic_changes_with_content_and_reports_missing() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("shader-packs/tint");
        assert_eq!(fingerprint_pack_root(&root).unwrap(), None);
        std::fs::create_dir_all(root.join("shaders")).unwrap();
        std::fs::write(root.join("pack.toml"), "schema = 1\n").unwrap();
        std::fs::write(
            root.join("shaders/main.hlsl"),
            "float4 main() : COLOR { return 0; }\n",
        )
        .unwrap();
        let first = fingerprint_pack_root(&root).unwrap().unwrap();
        let second = fingerprint_pack_root(&root).unwrap().unwrap();
        assert_eq!(first, second);
        std::fs::write(root.join("shaders/extra.hlsl"), "// extra\n").unwrap();
        let third = fingerprint_pack_root(&root).unwrap().unwrap();
        assert_ne!(first, third);
        let file = temp.path().join("not-a-pack");
        std::fs::write(&file, "x").unwrap();
        assert!(fingerprint_pack_root(&file).is_err());
    }

    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .is_ok_and(|status| status.success())
    }

    #[cfg(windows)]
    #[test]
    fn fingerprint_rejects_junction_root_and_entry() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("real");
        std::fs::create_dir_all(real.join("shaders")).unwrap();
        std::fs::write(real.join("pack.toml"), "schema = 1\n").unwrap();
        std::fs::write(real.join("shaders/main.hlsl"), "// main\n").unwrap();

        let root_link = temp.path().join("root-link");
        assert!(junction(&root_link, &real), "mklink /J root junction");
        let error = fingerprint_pack_root(&root_link).expect_err("junction root must be rejected");
        assert!(
            error.contains("reparse") || error.contains("symbolic"),
            "{error}"
        );

        let outside = temp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("escape.hlsl"), "// escape\n").unwrap();
        let entry_link = real.join("shaders").join("escape");
        assert!(junction(&entry_link, &outside), "mklink /J entry junction");
        let error = fingerprint_pack_root(&real).expect_err("junction entry must be rejected");
        assert!(
            error.contains("reparse") || error.contains("symbolic"),
            "{error}"
        );
    }
}
