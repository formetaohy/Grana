use std::path::PathBuf;

use grana_store::{DiskCache, DiskEntry};

fn directory(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("grana-disk-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path
}

fn entry(directory: &str, file: &str) -> DiskEntry {
    DiskEntry::new(directory, file)
}

#[test]
fn discard_removes_the_cached_file() {
    let root = directory("discard");
    let cache = DiskCache::open(&root, 1 << 20, 1 << 19).expect("the cache opens");
    let key = entry("channel-a", "slice-0.slice");
    cache.save(&key, b"payload").expect("the payload saves");
    let path = root.join("channel-a").join("slice-0.slice");
    assert!(path.is_file(), "the payload file exists");
    assert_eq!(cache.load(&key), Some(b"payload".to_vec()));
    cache.discard(&key);
    assert!(!path.exists(), "discard removes the payload file");
    assert_eq!(cache.load(&key), None);
    cache.discard(&key);
    assert!(!path.exists(), "discarding an absent entry is harmless");
}

#[test]
fn saving_replaces_an_existing_payload_and_recovers_staging() {
    let root = directory("replace");
    let key = entry("channel-a", "slice-0.slice");
    let folder = root.join("channel-a");
    std::fs::create_dir_all(&folder).expect("the entry folder is created");
    let backup = folder.join(".slice-0.slice.old");
    let stale = folder.join(".slice-0.slice.123-1.part");
    std::fs::write(&backup, b"old backup").expect("the backup is written");
    std::fs::write(&stale, b"half-written").expect("the stale part is written");
    let cache = DiskCache::open(&root, 1 << 20, 1 << 19).expect("the cache opens");
    assert!(!stale.exists(), "an interrupted staging file is removed");
    assert!(!backup.exists(), "a superseded backup is removed");
    cache.save(&key, b"first").expect("the first payload saves");
    cache
        .save(&key, b"second")
        .expect("an existing payload is replaced");
    assert_eq!(
        cache.load(&key),
        Some(b"second".to_vec()),
        "the replacement payload is visible"
    );
    let leftovers = std::fs::read_dir(&folder)
        .expect("the entry folder lists")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(leftovers, vec!["slice-0.slice".to_string()]);
}

#[test]
fn saved_payloads_round_trip_through_a_reopened_cache() {
    let root = directory("reopen");
    let key = entry("channel-b", "slice-1.slice");
    {
        let cache = DiskCache::open(&root, 1 << 20, 1 << 19).expect("the cache opens");
        cache
            .save(&key, b"across instances")
            .expect("the payload saves");
    }
    let cache = DiskCache::open(&root, 1 << 20, 1 << 19).expect("the cache reopens");
    assert_eq!(cache.load(&key), Some(b"across instances".to_vec()));
}
