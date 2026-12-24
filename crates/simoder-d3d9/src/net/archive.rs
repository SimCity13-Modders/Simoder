//! Safe ZIP archive extraction for Simoder bootstrap and Base mod updates.
//!
//! ZIP parsing, decompression, CRC validation and central-directory handling are delegated to the
//! `zip` crate (Store and Deflate only). This module keeps only the validation policy specific to
//! Simoder: bounded entry count and uncompressed size, fail-closed Zip64 refusal, refusal of
//! encrypted/symlink/special/duplicate/overlapping entries, safe relative extraction paths through
//! [`simoder_core::RelativePosixPath`], GitHub single-root stripping, and reparse-point-safe
//! destination creation.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use simoder_core::RelativePosixPath;
use zip::CompressionMethod;
use zip::read::ZipArchive;

/// Maximum number of entries accepted in one archive.
const MAX_ZIP_ENTRIES: usize = 16_384;
/// Maximum uncompressed size of a single extracted entry (256 MiB).
const MAX_ENTRY_UNCOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum total uncompressed bytes extracted from one archive (512 MiB).
const MAX_TOTAL_UNCOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;

/// One validated archive entry ready for extraction.
struct PlannedEntry {
    /// Central-directory index passed to [`ZipArchive::by_index`].
    index: usize,
    /// Safe relative path inside `target_dir`.
    path: RelativePosixPath,
    /// Whether the entry creates a directory instead of a file.
    is_dir: bool,
    /// Declared uncompressed size (files only).
    size: u64,
}

/// Extract all entries from a ZIP archive at `zip_path` into `target_dir`.
///
/// Supports Store and Deflate entries. Refuses Zip64 archives, encrypted entries, symbolic links
/// and other special files, duplicate or overlapping entries, archives over the entry/size bounds,
/// and any entry whose path is not a safe relative POSIX path (Zip Slip). A single common root
/// folder (as produced by GitHub zipballs) is stripped. The returned count is the number of regular
/// files extracted.
///
/// # Errors
///
/// Returns a human-readable diagnostic when the archive is malformed, unsupported, unsafe, or the
/// destination cannot be created or written safely.
pub fn extract_zip_archive(zip_path: &Path, target_dir: &Path) -> Result<usize, String> {
    let mut file = File::open(zip_path)
        .map_err(|e| format!("Failed opening zip file '{}': {e}", zip_path.display()))?;
    refuse_zip64(&mut file, zip_path)?;

    let archive_label = zip_path.display();
    let mut archive =
        ZipArchive::new(file).map_err(|e| format!("Invalid ZIP archive '{archive_label}': {e}"))?;

    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(format!(
            "Unsupported ZIP archive: {} entries exceeds limit of {MAX_ZIP_ENTRIES}",
            archive.len()
        ));
    }
    if archive.has_duplicate_names() {
        return Err("Unsupported ZIP archive: duplicate entry names".into());
    }
    if archive
        .has_overlapping_entries()
        .map_err(|e| format!("Invalid ZIP archive '{archive_label}': {e}"))?
    {
        return Err("Unsupported ZIP archive: overlapping entry data".into());
    }

    // First pass: validate every entry's metadata and collect names for root detection.
    let mut raw_entries: Vec<(String, bool, u64)> = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|e| format!("Invalid ZIP entry #{index} in '{archive_label}': {e}"))?;
        let raw_name = entry
            .name()
            .map_err(|e| format!("Invalid ZIP entry #{index} name: {e}"))?
            .into_owned();
        if entry.encrypted() {
            return Err(format!(
                "Unsupported ZIP entry '{raw_name}': encrypted entries are not supported"
            ));
        }
        if raw_name.contains('\\') {
            return Err(format!(
                "Unsafe ZIP entry path '{raw_name}': backslashes are not allowed"
            ));
        }
        if entry.is_symlink() || is_special_file_mode(entry.unix_mode()) {
            return Err(format!(
                "Unsupported ZIP entry '{raw_name}': links and special files are not allowed"
            ));
        }
        let is_dir = entry.is_dir() || raw_name.ends_with('/');
        let size = entry.size();
        if !is_dir {
            if size > MAX_ENTRY_UNCOMPRESSED_BYTES {
                return Err(format!(
                    "Unsupported ZIP entry '{raw_name}': declared size {size} exceeds limit of {MAX_ENTRY_UNCOMPRESSED_BYTES} bytes"
                ));
            }
            match entry.compression() {
                CompressionMethod::Stored | CompressionMethod::Deflated => {}
                other => {
                    return Err(format!(
                        "Unsupported ZIP entry '{raw_name}': compression method {other:?} is not Store or Deflate"
                    ));
                }
            }
        }
        raw_entries.push((raw_name, is_dir, size));
    }

    let common_root = find_common_root(&raw_entries);

    // Second pass: map entry names to safe relative paths and enforce the total size bound.
    let mut plans = Vec::with_capacity(raw_entries.len());
    let mut total_size = 0u64;
    for (index, (raw_name, is_dir, size)) in raw_entries.iter().enumerate() {
        let relative = relative_entry_name(raw_name, common_root.as_deref());
        if relative.is_empty() {
            continue;
        }
        let path_text = if *is_dir {
            relative.strip_suffix('/').unwrap_or(relative)
        } else {
            relative
        };
        if path_text.is_empty() {
            return Err(format!(
                "Unsafe ZIP entry path '{raw_name}': path resolves to no component"
            ));
        }
        let path = RelativePosixPath::parse(path_text)
            .map_err(|err| format!("Unsafe ZIP entry path '{raw_name}': {err}"))?;
        if !is_dir {
            total_size = total_size
                .checked_add(*size)
                .ok_or_else(|| "Unsupported ZIP archive: uncompressed size overflow".to_string())?;
            if total_size > MAX_TOTAL_UNCOMPRESSED_BYTES {
                return Err(format!(
                    "Unsupported ZIP archive: total uncompressed size {total_size} exceeds limit of {MAX_TOTAL_UNCOMPRESSED_BYTES} bytes"
                ));
            }
        }
        plans.push(PlannedEntry {
            index,
            path,
            is_dir: *is_dir,
            size: *size,
        });
    }

    ensure_target_dir(target_dir)?;

    let mut extracted_count = 0usize;
    for plan in &plans {
        if plan.is_dir {
            ensure_directory_chain(target_dir, &plan.path)?;
            continue;
        }
        let dest = prepare_file_destination(target_dir, &plan.path)?;
        let mut entry = archive.by_index(plan.index).map_err(|e| {
            format!(
                "Failed reading ZIP entry '{}' from '{archive_label}': {e}",
                plan.path.as_str()
            )
        })?;
        let mut out = File::create(&dest)
            .map_err(|e| format!("Failed creating output file '{}': {e}", dest.display()))?;
        let written = io::copy(&mut entry, &mut out).map_err(|e| {
            let _ = fs::remove_file(&dest);
            format!("Failed extracting '{}': {e}", plan.path.as_str())
        })?;
        if written != plan.size {
            let _ = fs::remove_file(&dest);
            return Err(format!(
                "Integrity check failed for '{}': expected {} bytes, wrote {written}",
                plan.path.as_str(),
                plan.size
            ));
        }
        extracted_count += 1;
    }
    Ok(extracted_count)
}

/// Refuse Zip64 archives before the `zip` crate accepts them.
///
/// The previous hand parser only read 32-bit end-of-central-directory fields and refused Zip64
/// sentinel markers rather than silently truncating. This wrapper keeps that fail-closed policy:
/// only the EOCD record and the Zip64 locator immediately before it are inspected; full central
/// directory parsing remains owned by `zip`.
fn refuse_zip64(file: &mut File, zip_path: &Path) -> Result<(), String> {
    const EOCD_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    const ZIP64_LOCATOR_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
    const EOCD_LEN: usize = 22;
    const MAX_EOCD_SEARCH: usize = 65_535 + EOCD_LEN;

    let file_len = file
        .metadata()
        .map_err(|e| format!("Failed inspecting zip file '{}': {e}", zip_path.display()))?
        .len();
    if file_len < EOCD_LEN as u64 {
        // Let `zip` report the malformed archive.
        return Ok(());
    }
    let search_len =
        usize::try_from(file_len.min(MAX_EOCD_SEARCH as u64)).unwrap_or(MAX_EOCD_SEARCH);
    let search_start = file_len - search_len as u64;
    file.seek(SeekFrom::Start(search_start))
        .map_err(|e| format!("Failed seeking zip file '{}': {e}", zip_path.display()))?;
    let mut tail = vec![0u8; search_len];
    file.read_exact(&mut tail)
        .map_err(|e| format!("Failed reading zip file '{}': {e}", zip_path.display()))?;
    let Some(eocd_pos) = tail.windows(4).rposition(|window| window == EOCD_SIGNATURE) else {
        return Ok(());
    };
    if tail.len() - eocd_pos < EOCD_LEN {
        return Ok(());
    }
    let eocd = &tail[eocd_pos..eocd_pos + EOCD_LEN];
    let total_entries = u16::from_le_bytes([eocd[10], eocd[11]]);
    let cd_size = u32::from_le_bytes([eocd[12], eocd[13], eocd[14], eocd[15]]);
    let cd_offset = u32::from_le_bytes([eocd[16], eocd[17], eocd[18], eocd[19]]);
    if total_entries == u16::MAX || cd_size == u32::MAX || cd_offset == u32::MAX {
        return Err(
            "Unsupported ZIP archive: entry count, central directory size or offset requires the Zip64 record, which this extractor does not read"
                .into(),
        );
    }
    if eocd_pos >= 20 && tail[eocd_pos - 20..eocd_pos - 16] == ZIP64_LOCATOR_SIGNATURE {
        return Err(
            "Unsupported ZIP archive: Zip64 end-of-central-directory locator present, which this extractor does not read"
                .into(),
        );
    }
    Ok(())
}

/// Find a single common root folder shared by every entry, if one exists.
fn find_common_root(entries: &[(String, bool, u64)]) -> Option<String> {
    let first = entries.first()?.0.as_str();
    let (root, _) = first.split_once('/')?;
    if RelativePosixPath::parse(root).is_err() {
        return None;
    }
    let prefix = format!("{root}/");
    entries
        .iter()
        .all(|(name, _, _)| name.starts_with(&prefix) || name == root)
        .then(|| root.to_string())
}

/// Return the entry name relative to the detected common root.
fn relative_entry_name<'a>(name: &'a str, common_root: Option<&str>) -> &'a str {
    let Some(root) = common_root else {
        return name;
    };
    if name == root {
        return "";
    }
    match name
        .strip_prefix(root)
        .and_then(|rest| rest.strip_prefix('/'))
    {
        Some(stripped) => stripped,
        None => name,
    }
}

/// Return `true` for Unix file modes that are neither regular files nor directories.
fn is_special_file_mode(mode: Option<u32>) -> bool {
    const S_IFMT: u32 = 0o170000;
    const S_IFREG: u32 = 0o100000;
    const S_IFDIR: u32 = 0o040000;
    match mode {
        Some(mode) => {
            let kind = mode & S_IFMT;
            kind != 0 && kind != S_IFREG && kind != S_IFDIR
        }
        None => false,
    }
}

/// Create `target_dir` when missing and reject a symlink, reparse point or non-directory target.
fn ensure_target_dir(target_dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(target_dir) {
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(target_dir).map_err(|e| {
                format!(
                    "Failed creating target directory '{}': {e}",
                    target_dir.display()
                )
            })?;
        }
        Err(err) => {
            return Err(format!(
                "Failed inspecting target directory '{}': {err}",
                target_dir.display()
            ));
        }
    }
    let meta = simoder_formats::reject_reparse_or_symlink(target_dir)
        .map_err(|err| format!("Unsafe target directory '{}': {err}", target_dir.display()))?;
    if !meta.is_dir() {
        return Err(format!(
            "Target '{}' is not a directory",
            target_dir.display()
        ));
    }
    Ok(())
}

/// Create and validate every directory component of a validated relative path.
fn ensure_directory_chain(target_dir: &Path, relative: &RelativePosixPath) -> Result<(), String> {
    let mut current = target_dir.to_path_buf();
    for component in relative.as_str().split('/') {
        current.push(component);
        ensure_directory_component(&current)?;
    }
    Ok(())
}

/// Create one directory component if missing, rejecting symlinks, reparse points and non-directories.
fn ensure_directory_component(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            let meta = simoder_formats::reject_reparse_or_symlink(path).map_err(|err| {
                format!("Unsafe extraction directory '{}': {err}", path.display())
            })?;
            if !meta.is_dir() {
                return Err(format!(
                    "Extraction path '{}' exists and is not a directory",
                    path.display()
                ));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(path)
                .map_err(|e| format!("Failed creating directory '{}': {e}", path.display()))?;
            let meta = simoder_formats::reject_reparse_or_symlink(path).map_err(|err| {
                format!("Unsafe extraction directory '{}': {err}", path.display())
            })?;
            if !meta.is_dir() {
                return Err(format!(
                    "Extraction path '{}' is not a directory",
                    path.display()
                ));
            }
        }
        Err(err) => {
            return Err(format!(
                "Failed inspecting extraction directory '{}': {err}",
                path.display()
            ));
        }
    }
    Ok(())
}

/// Create and validate parent directories for a file entry, returning its destination path.
fn prepare_file_destination(
    target_dir: &Path,
    relative: &RelativePosixPath,
) -> Result<PathBuf, String> {
    let components: Vec<&str> = relative.as_str().split('/').collect();
    let Some((file_name, parents)) = components.split_last() else {
        return Err(format!(
            "Invalid extraction path '{}': no file component",
            relative.as_str()
        ));
    };
    let mut current = target_dir.to_path_buf();
    for component in parents {
        current.push(component);
        ensure_directory_component(&current)?;
    }
    let dest = current.join(file_name);
    match fs::symlink_metadata(&dest) {
        Ok(_) => {
            let meta = simoder_formats::reject_reparse_or_symlink(&dest).map_err(|err| {
                format!("Unsafe extraction destination '{}': {err}", dest.display())
            })?;
            if meta.is_dir() {
                return Err(format!(
                    "Failed extracting '{}': destination '{}' is a directory",
                    relative.as_str(),
                    dest.display()
                ));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(format!(
                "Failed inspecting extraction destination '{}': {err}",
                dest.display()
            ));
        }
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;

    fn stored_options() -> SimpleFileOptions {
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
    }

    fn deflated_options() -> SimpleFileOptions {
        SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)
    }

    fn zip_with(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
        for (name, data, deflate) in entries {
            let options = if *deflate {
                deflated_options()
            } else {
                stored_options()
            };
            writer.start_file(*name, options).expect("start entry");
            writer.write_all(data).expect("write entry");
        }
        writer.finish().expect("finish zip").into_inner()
    }

    fn write_zip(dir: &Path, bytes: &[u8]) -> PathBuf {
        let path = dir.join("archive.zip");
        fs::write(&path, bytes).expect("write zip");
        path
    }

    fn run_extract(zip_bytes: &[u8]) -> Result<(tempfile::TempDir, usize), String> {
        let dir = tempfile::tempdir().expect("temp dir");
        let zip_path = write_zip(dir.path(), zip_bytes);
        let target = dir.path().join("target");
        let count = extract_zip_archive(&zip_path, &target)?;
        Ok((dir, count))
    }

    /// Overwrite the declared uncompressed size of the first central-directory entry and return the
    /// rewritten archive. Used to exercise declared-size limits without allocating large payloads.
    fn patch_first_uncompressed_size(mut bytes: Vec<u8>, size: u32) -> Vec<u8> {
        let eocd = bytes
            .windows(4)
            .rposition(|window| window == [0x50, 0x4b, 0x05, 0x06])
            .expect("EOCD");
        let cd_offset = u32::from_le_bytes([
            bytes[eocd + 16],
            bytes[eocd + 17],
            bytes[eocd + 18],
            bytes[eocd + 19],
        ]) as usize;
        assert_eq!(&bytes[cd_offset..cd_offset + 4], &[0x50, 0x4b, 0x01, 0x02]);
        bytes[cd_offset + 24..cd_offset + 28].copy_from_slice(&size.to_le_bytes());
        bytes
    }

    #[test]
    fn extracts_rooted_archive_and_strips_the_common_root_folder() {
        let bytes = zip_with(&[
            ("Simoder-Base-main/", &[], false),
            ("Simoder-Base-main/scripts/init.luau", b"print('ok')", true),
            ("Simoder-Base-main/UI/icon.png", b"\x89PNG", false),
        ]);
        let (dir, count) = run_extract(&bytes).expect("rooted archive extracts");
        assert_eq!(count, 2);
        let target = dir.path().join("target");
        assert_eq!(
            fs::read(target.join("scripts/init.luau")).expect("init.luau"),
            b"print('ok')"
        );
        assert_eq!(
            fs::read(target.join("UI/icon.png")).expect("icon"),
            b"\x89PNG"
        );
        assert!(!target.join("Simoder-Base-main").exists());
    }

    #[test]
    fn extracts_flat_archive_without_a_common_root() {
        let bytes = zip_with(&[
            ("scripts/main.ts", b"export {}", true),
            ("ui/panel.txt", b"panel", false),
        ]);
        let (dir, count) = run_extract(&bytes).expect("flat archive extracts");
        assert_eq!(count, 2);
        let target = dir.path().join("target");
        assert!(target.join("scripts/main.ts").is_file());
        assert!(target.join("ui/panel.txt").is_file());
    }

    #[test]
    fn rejects_malicious_entry_names_without_writing_outside_the_target() {
        for name in [
            "../escape.txt",
            "root/../../escape.txt",
            "/abs.txt",
            "C:/drive.txt",
            "..\\escape.txt",
            "dir\\file.txt",
            "a//b.txt",
            "a/./b.txt",
            "trailing./file.txt",
            "wild*card.txt",
        ] {
            let bytes = zip_with(&[(name, b"payload", false)]);
            let dir = tempfile::tempdir().expect("temp dir");
            let zip_path = write_zip(dir.path(), &bytes);
            let target = dir.path().join("target");
            let err = extract_zip_archive(&zip_path, &target)
                .expect_err(&format!("entry {name:?} must be rejected"));
            assert!(
                err.contains("Unsafe ZIP entry path") || err.contains("Unsupported ZIP"),
                "unexpected error for {name:?}: {err}"
            );
            assert!(!dir.path().join("escape.txt").exists());
            assert!(
                !target.join("escape.txt").exists(),
                "entry {name:?} escaped into the target"
            );
        }
    }

    #[test]
    fn rejects_corrupt_truncated_and_crc_mismatched_archives() {
        let dir = tempfile::tempdir().expect("temp dir");
        let target = dir.path().join("target");

        let garbage = write_zip(dir.path(), b"this is not a zip archive at all");
        assert!(extract_zip_archive(&garbage, &target).is_err());

        let valid = zip_with(&[("scripts/main.ts", b"hello world", false)]);
        let truncated = write_zip(dir.path(), &valid[..valid.len() - 8]);
        assert!(extract_zip_archive(&truncated, &target).is_err());

        let payload = b"hello world";
        let mut corrupted = valid.clone();
        let payload_pos = corrupted
            .windows(payload.len())
            .position(|window| window == payload)
            .expect("payload present in stored archive");
        corrupted[payload_pos] = b'j';
        let corrupted = write_zip(dir.path(), &corrupted);
        let err = extract_zip_archive(&corrupted, &target).expect_err("CRC mismatch must fail");
        assert!(err.contains("Failed extracting"), "{err}");
        assert!(!target.join("scripts/main.ts").exists());
    }

    #[test]
    fn refuses_zip64_archives_instead_of_truncating_them() {
        let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
        writer
            .start_file("root/a.txt", stored_options())
            .expect("start");
        writer.write_all(b"data").expect("write");
        writer.set_raw_zip64_extensible_data_sector(Vec::new().into_boxed_slice());
        let bytes = writer.finish().expect("finish").into_inner();
        let err = run_extract(&bytes).expect_err("Zip64 must be refused");
        assert!(err.contains("Zip64"), "{err}");

        // A forged sentinel marker in the 32-bit EOCD must be refused the same way.
        let mut sentinel = zip_with(&[("a.txt", b"a", false)]);
        let eocd = sentinel
            .windows(4)
            .rposition(|window| window == [0x50, 0x4b, 0x05, 0x06])
            .expect("EOCD");
        sentinel[eocd + 10..eocd + 12].copy_from_slice(&u16::MAX.to_le_bytes());
        let err = run_extract(&sentinel).expect_err("Zip64 EOCD marker must be refused");
        assert!(err.contains("Zip64"), "{err}");
    }

    #[test]
    fn refuses_symlink_entries() {
        let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
        let link = stored_options()
            .system(zip::System::Unix)
            .external_attributes(0o120777 << 16);
        writer.start_file("link", link).expect("start link");
        writer.write_all(b"/etc/passwd").expect("write link");
        let bytes = writer.finish().expect("finish").into_inner();
        let err = run_extract(&bytes).expect_err("symlink entry must be refused");
        assert!(err.contains("links and special files"), "{err}");
    }

    #[test]
    fn refuses_overlapping_entries() {
        let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
        writer
            .start_file("a.txt", stored_options())
            .expect("start a");
        writer.write_all(b"shared payload").expect("write a");
        writer.shallow_copy_file("a.txt", "b.txt").expect("copy b");
        let bytes = writer.finish().expect("finish").into_inner();
        let err = run_extract(&bytes).expect_err("overlapping entries must be refused");
        assert!(err.contains("overlapping"), "{err}");
    }

    #[test]
    fn refuses_entries_declaring_more_than_the_size_limit() {
        let bytes = zip_with(&[("large.bin", b"tiny", false)]);
        let bytes = patch_first_uncompressed_size(bytes, 300 * 1024 * 1024);
        let err = run_extract(&bytes).expect_err("oversized declared entry must be refused");
        assert!(err.contains("exceeds limit"), "{err}");
    }

    #[test]
    fn refuses_a_target_directory_that_is_a_regular_file() {
        let bytes = zip_with(&[("a.txt", b"a", false)]);
        let dir = tempfile::tempdir().expect("temp dir");
        let zip_path = write_zip(dir.path(), &bytes);
        let target = dir.path().join("target");
        fs::write(&target, b"not a directory").expect("write target file");
        let err = extract_zip_archive(&zip_path, &target).expect_err("file target must fail");
        assert!(err.contains("not a directory"), "{err}");
    }
}
