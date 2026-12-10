#![cfg_attr(windows, allow(unsafe_code))]

//! Resolve the on-disk SimCity save root for a user account (`MiamiCenter/Simoder#52`).
//!
//! SimCity writes each region's cities below
//! `<Documents>\SimCity\Games\<accountHash>\<regionId>\<cityUid>\state_file_*.egb`. `<Documents>`
//! is a known folder: it can be redirected to OneDrive and it carries a localized name
//! (`Dokumenty` on a Polish installation), so it is read through `SHGetKnownFolderPath` /
//! `FOLDERID_Documents` instead of being guessed from the profile directory.
//! `%USERPROFILE%\Documents` is only the fallback for when that call fails.
//!
//! `<accountHash>` is 16 hex characters and is one directory per account, so it is discovered by
//! listing `<Documents>\SimCity\Games` rather than hardcoded. [`simcity_save_root`] returns that
//! per-account directory; a machine with several account directories cannot say which one the
//! running game uses, so it resolves to `None` and automatic adoption is skipped instead of
//! reading another account's saves. With no account directory yet it returns the `Games` directory
//! itself, which simply has no region saves.
//!
//! [`simcity_save_root`] resolves the root once per process and caches it: the UI sync loop asks
//! for it whenever the game reports a region change, and the answer cannot change while the game
//! runs.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use simoder_formats::reject_reparse_or_symlink;

/// Fixed folder segments appended to the user's Documents directory to reach `Games`.
const SIMCITY_SAVE_FOLDER: [&str; 2] = ["SimCity", "Games"];

/// Length of a SimCity account directory name (hex-encoded account hash).
const ACCOUNT_HASH_LEN: usize = 16;

/// Maximum number of entries inspected while looking for the account directory.
const MAX_ACCOUNT_ENTRIES: usize = 1024;

static SAVE_ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Return the `<Games>\<accountHash>` save root, resolving and caching both success and failure.
///
/// `None` means neither the known-folder lookup nor the profile fallback produced a usable
/// location, or several account directories exist and none can be attributed to the running game.
/// A caller must skip automatic adoption rather than guess.
pub fn simcity_save_root() -> Option<&'static Path> {
    SAVE_ROOT
        .get_or_init(|| {
            documents_directory().and_then(|documents| account_save_root(&save_folder(&documents)))
        })
        .as_deref()
}

/// Append the fixed `SimCity\Games` segments to a Documents directory.
fn save_folder(documents: &Path) -> PathBuf {
    let mut folder = documents.to_path_buf();
    for segment in SIMCITY_SAVE_FOLDER {
        folder.push(segment);
    }
    folder
}

/// Resolve the per-account save root below `games`.
///
/// Returns the sole account directory when there is exactly one, the `games` directory itself when
/// no account has saved yet, and `None` when several account directories make the choice
/// ambiguous. Symbolic links and Windows reparse points are never treated as account directories.
fn account_save_root(games: &Path) -> Option<PathBuf> {
    let entries = match fs::read_dir(games) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Some(games.to_path_buf()),
        Err(_) => return None,
    };
    let mut accounts = Vec::new();
    for entry in entries.take(MAX_ACCOUNT_ENTRIES).flatten() {
        if !is_account_hash(&entry.file_name()) {
            continue;
        }
        let Ok(metadata) = reject_reparse_or_symlink(&entry.path()) else {
            continue;
        };
        if metadata.is_dir() {
            accounts.push(entry.path());
        }
    }
    match accounts.len() {
        0 => Some(games.to_path_buf()),
        1 => accounts.pop(),
        _ => None,
    }
}

/// Whether `name` is a 16-character hexadecimal account directory name.
fn is_account_hash(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    name.len() == ACCOUNT_HASH_LEN && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Resolve the user's Documents directory.
fn documents_directory() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        known_folder_documents().or_else(user_profile_documents)
    }
    #[cfg(not(windows))]
    {
        user_profile_documents()
    }
}

/// Fallback used only when the known-folder lookup fails.
fn user_profile_documents() -> Option<PathBuf> {
    let profile = std::env::var_os("USERPROFILE")?;
    if profile.is_empty() {
        return None;
    }
    Some(Path::new(&profile).join("Documents"))
}

/// Resolve `FOLDERID_Documents` through the Win32 shell binding family.
///
/// The returned buffer is owned by COM, so it is copied into a [`PathBuf`] and released with
/// `CoTaskMemFree` on every path, including the failure path.
#[cfg(windows)]
fn known_folder_documents() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Documents, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    };

    let mut raw: *mut u16 = std::ptr::null_mut();
    // SAFETY: `SHGetKnownFolderPath` writes one NUL-terminated UTF-16 buffer allocated with
    // `CoTaskMemAlloc` to `raw`; `&FOLDERID_Documents` is a valid known-folder id and a null token
    // asks for the current user's profile.
    let hresult = unsafe {
        SHGetKnownFolderPath(
            &FOLDERID_Documents,
            KF_FLAG_DEFAULT as u32,
            std::ptr::null_mut(),
            &mut raw,
        )
    };
    if raw.is_null() {
        // The API leaves the output null on failure.
        return None;
    }
    if hresult < 0 {
        // SAFETY: the API documented a non-null allocation whenever `raw` is set; it is ours to
        // release even when the call failed.
        unsafe { CoTaskMemFree(raw.cast::<core::ffi::c_void>()) };
        return None;
    }
    // SAFETY: a successful call returns a NUL-terminated string; the scan stops at that terminator.
    let len = unsafe { (0..).take_while(|index| *raw.add(*index) != 0).count() };
    // SAFETY: `raw` is valid for `len` initialized UTF-16 code units, as established above.
    let wide = unsafe { std::slice::from_raw_parts(raw, len) };
    let documents = PathBuf::from(OsString::from_wide(wide));
    // SAFETY: the string was copied into `documents`; the COM allocation is released exactly once.
    unsafe { CoTaskMemFree(raw.cast::<core::ffi::c_void>()) };
    (!documents.as_os_str().is_empty()).then_some(documents)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    const ACCOUNT: &str = "0123456789abcdef";

    #[test]
    fn the_save_folder_appends_the_fixed_segments() {
        let documents = Path::new("documents");
        assert_eq!(
            save_folder(documents),
            documents.join("SimCity").join("Games")
        );
    }

    #[test]
    fn one_account_directory_is_the_save_root() {
        let root = TempDir::new().expect("temporary games directory");
        let games = root.path().join("Games");
        let account = games.join(ACCOUNT);
        fs::create_dir_all(&account).expect("create account directory");

        assert_eq!(account_save_root(&games), Some(account));
    }

    #[test]
    fn no_account_directory_leaves_the_games_directory() {
        let root = TempDir::new().expect("temporary games directory");
        let games = root.path().join("Games");
        fs::create_dir_all(&games).expect("create games directory");

        assert_eq!(account_save_root(&games), Some(games));
    }

    #[test]
    fn several_account_directories_are_unresolvable() {
        let root = TempDir::new().expect("temporary games directory");
        let games = root.path().join("Games");
        fs::create_dir_all(games.join(ACCOUNT)).expect("create first account");
        fs::create_dir_all(games.join("fedcba9876543210")).expect("create second account");

        assert_eq!(account_save_root(&games), None);
    }

    #[test]
    fn only_hex_names_are_accounts() {
        assert!(is_account_hash(std::ffi::OsStr::new(ACCOUNT)));
        assert!(!is_account_hash(std::ffi::OsStr::new("0123456789abcde")));
        assert!(!is_account_hash(std::ffi::OsStr::new("0123456789abcdeg")));
        assert!(!is_account_hash(std::ffi::OsStr::new("")));
    }

    #[test]
    fn the_profile_fallback_appends_documents() {
        let profile = std::env::var_os("USERPROFILE");
        let fallback = user_profile_documents();
        match profile {
            Some(profile) if !profile.is_empty() => {
                assert_eq!(fallback, Some(PathBuf::from(&profile).join("Documents")));
            }
            _ => assert_eq!(fallback, None),
        }
    }
}
