//! Durable persisted-document helper tests: atomic replacement and create-if-absent publication.

use std::fs;
use std::sync::{Arc, Barrier};
use std::thread;

use simoder_formats::{reject_reparse_or_symlink, write_atomic, write_atomic_noclobber};

#[test]
fn write_atomic_creates_parents_and_replaces_previous_contents() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("state.toon");
    write_atomic(&path, b"first").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"first");
    write_atomic(&path, b"second").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"second");
    assert!(reject_reparse_or_symlink(&path).unwrap().is_file());
}

#[test]
fn write_atomic_noclobber_publishes_one_winner_and_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("typescript-cache.key");
    let barrier = Arc::new(Barrier::new(4));
    let handles: Vec<_> = (0..4u8)
        .map(|index| {
            let path = path.clone();
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                let payload = [index.wrapping_add(1); 32];
                let created = write_atomic_noclobber(&path, &payload).unwrap();
                (created, payload)
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let winners: Vec<_> = results.iter().filter(|(created, _)| *created).collect();
    assert_eq!(winners.len(), 1, "exactly one first writer publishes");
    let published = fs::read(&path).unwrap();
    assert_eq!(published.as_slice(), winners[0].1.as_slice());
    assert_eq!(published.len(), 32);
    // A later writer observes the existing document and leaves it untouched.
    assert!(!write_atomic_noclobber(&path, b"replacement").unwrap());
    assert_eq!(fs::read(&path).unwrap(), published);
}
