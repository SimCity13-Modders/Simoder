//! Durable persisted-document helpers shared by every crate that writes `config.toon`/`state.toon`
//! style state: the atomic replacement sequences (replace, and create-if-absent) and one strict
//! loader that refuses symbolic links and Windows reparse points, instead of a copy per store.
//!
//! The helpers return [`std::io::Error`] or [`FormatError`] so each crate keeps its own error type;
//! only the sequence and the safety checks live here.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use tempfile::NamedTempFile;

use crate::FormatError;
use crate::toon::{parse_toon_typed, read_bounded_toon_text};

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

/// Write `bytes` to `path` atomically: temp file in the same directory, `fsync`, then persist.
///
/// Creates missing parent directories. A failure leaves the previous document untouched, so a crashed
/// write can never produce a half-written `state.toon`/`native_trust.toon`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let Some(file_name) = path.file_name() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "atomic write target has no file name",
        ));
    };
    let parent = writable_parent(path)?;
    write_atomic_in_dir(&parent, file_name, bytes).map(|_| ())
}

/// Write `bytes` to `dir/file_name` atomically and return the published path.
///
/// This is the form a caller needs when the destination directory is chosen at runtime, such as the
/// crash reporter's primary/fallback directory chain.
pub fn write_atomic_in_dir(dir: &Path, file_name: &OsStr, bytes: &[u8]) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    let target = dir.join(file_name);
    temp.persist(&target).map_err(|err| err.error)?;
    Ok(target)
}

/// Write `bytes` to `path` atomically only when no file exists, returning `true` when this call
/// created it.
///
/// Uses the same temp-file-in-parent, `fsync`, then publish sequence as [`write_atomic`], but with
/// a no-clobber publish so concurrent first-run writers converge on one durable document: the
/// loser observes `Ok(false)` and re-reads the winner's bytes. A failure leaves any existing file
/// untouched and no partial document published.
///
/// Creates missing parent directories.
pub fn write_atomic_noclobber(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let Some(file_name) = path.file_name() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "atomic write target has no file name",
        ));
    };
    let parent = writable_parent(path)?;
    let target = parent.join(file_name);
    let mut temp = NamedTempFile::new_in(&parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(&target) {
        Ok(_) => Ok(true),
        Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(err.error),
    }
}

/// Load a persisted `.toon` document strictly, returning `None` when the file does not exist.
///
/// Rejects symbolic links and Windows reparse points so a store cannot be redirected, then delegates
/// to the bounded, BOM-aware, strict TOON codec (unknown fields rejected by the caller's DTO).
pub fn load_strict_toon<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, FormatError> {
    match load_strict_text(path)? {
        Some(text) => Ok(Some(parse_toon_typed(&text)?)),
        None => Ok(None),
    }
}

/// Load a persisted text document strictly, returning `None` when the file does not exist.
///
/// This is [`load_strict_toon`] without a TOON parse: it owns the same symlink/reparse rejection and
/// the same bounded read, so a caller that stores its own body format inside a `.toon` document does
/// not need a second load path.
///
/// # Errors
///
/// Returns [`FormatError`] when the file cannot be inspected or read, is a symbolic link or reparse
/// point, exceeds the shared TOON byte bound, or is not valid UTF-8.
pub fn load_strict_text(path: &Path) -> Result<Option<String>, FormatError> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
        Ok(_) => {
            reject_reparse_or_symlink(path)?;
        }
    }
    Ok(Some(read_bounded_toon_text(path)?))
}

/// Reject symbolic links and Windows reparse points for `path`, returning its metadata.
///
/// A store reached through a link is an attack surface, not a convenience: the loader would then read
/// and overwrite a file the user did not choose.
pub fn reject_reparse_or_symlink(path: &Path) -> io::Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("'{}' must not be a symbolic link", path.display()),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("'{}' must not be a reparse point", path.display()),
            ));
        }
    }
    Ok(meta)
}

/// Directory that receives the temp file: the document's parent, or `.` for a bare file name.
fn writable_parent(path: &Path) -> io::Result<PathBuf> {
    let parent = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)?;
    Ok(parent.to_path_buf())
}
