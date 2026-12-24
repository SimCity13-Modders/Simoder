//! Fingerprint script packages away from the game UI thread.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};

use crate::base_hot_reload::{
    ScriptFingerprint, scan_script_mod_fingerprint, scan_typescript_runtime_inputs,
};

const MAX_ACTIVE_SCANS: usize = 4;
static ACTIVE_SCANS: AtomicUsize = AtomicUsize::new(0);

/// Start a bounded background scan of a script package.
/// root: The source mod directory.
/// typescript: Whether to restrict the scan to bounded TypeScript runtime inputs.
/// Returns a receiver for the fingerprint or a diagnostic.
pub(crate) fn start_script_scan(
    root: &Path,
    typescript: bool,
) -> Result<Receiver<Result<ScriptFingerprint, String>>, String> {
    ACTIVE_SCANS
        .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
            (count < MAX_ACTIVE_SCANS).then_some(count + 1)
        })
        .map_err(|_| "script scanner is busy".to_string())?;
    let root = root.to_path_buf();
    let (sender, receiver) = mpsc::channel();
    if let Err(error) = std::thread::Builder::new()
        .name("simoder-script-scan".into())
        .spawn(move || {
            struct ActiveScan;
            impl Drop for ActiveScan {
                fn drop(&mut self) {
                    ACTIVE_SCANS.fetch_sub(1, Ordering::AcqRel);
                }
            }
            let _guard = ActiveScan;
            let result = if typescript {
                scan_typescript_runtime_inputs(&root)
            } else {
                scan_script_mod_fingerprint(&root)
            };
            let _ = sender.send(result);
        })
    {
        ACTIVE_SCANS.fetch_sub(1, Ordering::AcqRel);
        return Err(format!("could not start script scanner: {error}"));
    }
    Ok(receiver)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Background scans return distinct fingerprints after a saved edit.
    #[test]
    fn scans_saved_edits() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.ts");
        std::fs::write(&file, "first").unwrap();
        let first = start_script_scan(dir.path(), false)
            .unwrap()
            .recv()
            .unwrap()
            .unwrap();
        std::fs::write(&file, "other").unwrap();
        let second = start_script_scan(dir.path(), false)
            .unwrap()
            .recv()
            .unwrap()
            .unwrap();
        assert_ne!(first, second);
    }
}
