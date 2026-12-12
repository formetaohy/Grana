use std::path::PathBuf;
use std::time::{Duration, SystemTime};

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
fn open_sweeps_stale_staging_files_and_keeps_fresh_ones() {
    let root = directory("sweep");
    let staging = root.join("staging");
    std::fs::create_dir_all(&staging).expect("the staging directory is created");
    let stale = staging.join("00000001-0000000000000001.part");
    let fresh = staging.join("00000001-0000000000000002.part");
    let other = staging.join("notes.txt");
    std::fs::write(&stale, b"half-written").expect("the stale part is written");
    std::fs::write(&fresh, b"in-progress").expect("the fresh part is written");
    std::fs::write(&other, b"not a part file").expect("the other file is written");
    let backdated = SystemTime::now() - Duration::from_secs(2 * 60 * 60);
    std::fs::File::options()
        .write(true)
        .open(&stale)
        .expect("the stale part opens")
        .set_modified(backdated)
        .expect("the stale part is backdated");
    let cache = DiskCache::open(&root, 1 << 20, 1 << 19).expect("the cache opens");
    drop(cache);
    assert!(!stale.exists(), "a stale part file is swept");
    assert!(fresh.exists(), "a fresh part file survives the sweep");
    assert!(other.exists(), "an unrelated file survives the sweep");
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
