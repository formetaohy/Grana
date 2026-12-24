use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use grana_base::sync::{Mutex, RwLock};
use grana_file::modified;

use crate::Error;

const LOCK_FILE: &str = ".grana-cache.lock";
const TOTAL_FILE: &str = ".grana-cache.bytes";

static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<RwLock<()>>>>> = OnceLock::new();

fn process_lock(root: &Path) -> Result<Arc<RwLock<()>>, Error> {
    let mut locks = LOCKS.get_or_init(|| Mutex::new(HashMap::new())).lock()?;
    if let Some(lock) = locks.get(root) {
        return Ok(Arc::clone(lock));
    }
    let lock = Arc::new(RwLock::new(()));
    locks.insert(root.to_path_buf(), Arc::clone(&lock));
    Ok(lock)
}

fn with_process<T>(
    root: &Path,
    exclusive: bool,
    operation: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let lock = process_lock(root)?;
    if exclusive {
        let _guard = lock.write()?;
        operation()
    } else {
        let _guard = lock.read()?;
        operation()
    }
}

fn open_lock(root: &Path) -> Result<File, Error> {
    let path = root.join(LOCK_FILE);
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| cache_error(&path, error))
}

fn with_file<T>(
    root: &Path,
    exclusive: bool,
    operation: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    with_process(root, exclusive, || {
        let path = root.join(LOCK_FILE);
        let file = open_lock(root)?;
        if exclusive {
            file.lock().map_err(|error| cache_error(&path, error))?;
        } else {
            file.lock_shared()
                .map_err(|error| cache_error(&path, error))?;
        }
        let outcome = operation();
        let _ = file.unlock();
        outcome
    })
}

pub struct DiskEntry {
    directory: String,
    file: String,
}

impl DiskEntry {
    pub fn new(directory: impl Into<String>, file: impl Into<String>) -> Self {
        let directory = directory.into();
        let file = file.into();
        assert!(
            segment(&directory),
            "a disk cache directory is one path segment"
        );
        assert!(segment(&file), "a disk cache file is one path segment");
        Self { directory, file }
    }
}

fn cache_error(path: &Path, error: std::io::Error) -> Error {
    Error::Cache {
        path: path.to_path_buf(),
        detail: error.to_string(),
    }
}

fn segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value
            .chars()
            .any(|character| character == '/' || character == '\\' || character.is_control())
}

pub struct DiskCache {
    root: PathBuf,
    recent: Mutex<HashMap<PathBuf, u64>>,
    tick: AtomicU64,
    budget: u64,
    retain: u64,
}

impl DiskCache {
    pub fn open(root: &Path, budget: u64, retain: u64) -> Result<Self, Error> {
        assert!(budget >= retain, "a disk cache retains within its budget");
        std::fs::create_dir_all(root).map_err(|error| Error::Create {
            path: root.to_path_buf(),
            detail: error.to_string(),
        })?;
        let root = grana_file::canonical(root).map_err(|error| Error::Create {
            path: root.to_path_buf(),
            detail: error.to_string(),
        })?;
        if stored_total(&root).is_none() {
            with_file(&root, true, || {
                if stored_total(&root).is_none() {
                    recover(&root)?;
                    let total = scan(&root);
                    write_total(&root, total)?;
                }
                Ok(())
            })?;
        }
        Ok(Self {
            root,
            recent: Mutex::new(HashMap::new()),
            tick: AtomicU64::new(0),
            budget,
            retain,
        })
    }

    pub fn load(&self, entry: &DiskEntry) -> Option<Vec<u8>> {
        let path = self.path(entry);
        let bytes = with_file(&self.root, false, || Ok(std::fs::read(&path).ok()))
            .ok()
            .flatten()?;
        self.touch(&path);
        Some(bytes)
    }

    pub fn save(&self, entry: &DiskEntry, payload: &[u8]) -> Result<(), Error> {
        let path = self.path(entry);
        with_file(&self.root, true, || {
            let Some(parent) = path.parent() else {
                return Err(Error::Cache {
                    path: path.clone(),
                    detail: "the cache entry has no parent directory".to_string(),
                });
            };
            std::fs::create_dir_all(parent).map_err(|error| cache_error(&path, error))?;
            let replaced = match std::fs::metadata(&path) {
                Ok(metadata) if metadata.is_file() => metadata.len(),
                _ => 0,
            };
            grana_file::replace(&path, payload).map_err(|error| cache_error(&path, error))?;
            self.touch(&path);
            let total = read_total(&self.root)
                .saturating_sub(replaced)
                .saturating_add(payload.len() as u64);
            let total = if total > self.budget {
                self.evict(total)
            } else {
                total
            };
            write_total(&self.root, total)
        })
    }

    pub fn clear(root: &Path) -> std::io::Result<u64> {
        let root = match grana_file::canonical(root) {
            Ok(root) => root,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        if !root.is_dir() {
            return Ok(0);
        }
        with_file(&root, true, || {
            let mut freed = 0;
            let entries = std::fs::read_dir(&root).map_err(|error| cache_error(&root, error))?;
            for entry in entries {
                let entry = entry.map_err(|error| cache_error(&root, error))?;
                let name = entry.file_name();
                if name == LOCK_FILE || name == TOTAL_FILE {
                    continue;
                }
                let path = entry.path();
                let metadata = entry
                    .metadata()
                    .map_err(|error| cache_error(&path, error))?;
                if metadata.is_dir() {
                    freed += directory_bytes(&path);
                    remove(&path, true).map_err(|error| cache_error(&path, error))?;
                } else {
                    freed += metadata.len();
                    remove(&path, false).map_err(|error| cache_error(&path, error))?;
                }
            }
            write_total(&root, 0)?;
            Ok(freed)
        })
        .map_err(|error| std::io::Error::other(error.to_string()))
    }

    pub fn discard(&self, entry: &DiskEntry) {
        let path = self.path(entry);
        self.forget(&path);
        let _ = with_file(&self.root, true, || {
            let length = std::fs::metadata(&path)
                .ok()
                .filter(|metadata| metadata.is_file())
                .map_or(0, |metadata| metadata.len());
            if length > 0 && remove(&path, false).is_ok() {
                let total = read_total(&self.root).saturating_sub(length);
                write_total(&self.root, total)?;
            }
            Ok(())
        });
    }

    fn path(&self, entry: &DiskEntry) -> PathBuf {
        self.root.join(&entry.directory).join(&entry.file)
    }

    fn touch(&self, path: &Path) {
        let tick = self.tick.fetch_add(1, Ordering::Relaxed) + 1;
        let mut recent = self.recent.lock_or_reset(|recent| recent.clear());
        recent.insert(path.to_path_buf(), tick);
    }

    fn forget(&self, path: &Path) {
        self.recent
            .lock_or_reset(|recent| recent.clear())
            .remove(path);
    }

    fn evict(&self, mut total: u64) -> u64 {
        let mut entries = self.entries();
        entries.sort_by_key(|entry| entry.0);
        for (_, length, path) in entries {
            if total <= self.retain {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                self.forget(&path);
                total = total.saturating_sub(length);
            }
        }
        total
    }

    fn entries(&self) -> Vec<(Recency, u64, PathBuf)> {
        let recent = self.recent.lock_or_reset(|recent| recent.clear()).clone();
        collect_files(&self.root)
            .into_iter()
            .map(|(length, path, stamp)| {
                let recency = match recent.get(&path) {
                    Some(tick) => Recency {
                        touched: 1,
                        stamp: u128::from(*tick),
                    },
                    None => Recency { touched: 0, stamp },
                };
                (recency, length, path)
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Recency {
    touched: u8,
    stamp: u128,
}

fn stored_total(root: &Path) -> Option<u64> {
    std::fs::read_to_string(root.join(TOTAL_FILE))
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
}

fn read_total(root: &Path) -> u64 {
    stored_total(root).unwrap_or_else(|| scan(root))
}

fn write_total(root: &Path, total: u64) -> Result<(), Error> {
    let path = root.join(TOTAL_FILE);
    std::fs::write(&path, total.to_string()).map_err(|error| cache_error(&path, error))
}

fn scan(root: &Path) -> u64 {
    collect_files(root)
        .into_iter()
        .map(|(length, _, _)| length)
        .sum()
}

fn collect_files(root: &Path) -> Vec<(u64, PathBuf, u128)> {
    let mut entries = Vec::new();
    let Ok(directories) = std::fs::read_dir(root) else {
        return entries;
    };
    for directory in directories.flatten() {
        let Ok(files) = std::fs::read_dir(directory.path()) else {
            continue;
        };
        for file in files.flatten() {
            if grana_file::artifact(&file.file_name()) {
                continue;
            }
            let Ok(metadata) = file.metadata() else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            entries.push((metadata.len(), file.path(), modified(&metadata)));
        }
    }
    entries
}

fn directory_bytes(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            std::fs::symlink_metadata(&path).map_or(0, |metadata| {
                if metadata.file_type().is_symlink() {
                    0
                } else if metadata.is_dir() {
                    directory_bytes(&path)
                } else {
                    metadata.len()
                }
            })
        })
        .sum()
}

fn recover(root: &Path) -> Result<(), Error> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(Error::Create {
                path: root.to_path_buf(),
                detail: error.to_string(),
            });
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| Error::Create {
            path: root.to_path_buf(),
            detail: error.to_string(),
        })?;
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            grana_file::recover_inside(&entry.path()).map_err(|error| Error::Cache {
                path: entry.path(),
                detail: error.to_string(),
            })?;
        }
    }
    Ok(())
}

fn remove(path: &Path, directory: bool) -> std::io::Result<()> {
    let outcome = if directory {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match outcome {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "grana-disk-cache-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    fn payload(index: usize) -> Vec<u8> {
        vec![(index % 251) as u8; 64]
    }

    #[test]
    fn disk_cache_evicts_and_reports_consistent_bytes() {
        let root = test_root("evict");
        let cache = DiskCache::open(&root, 200, 100).unwrap();
        for index in 0..8 {
            let entry = DiskEntry::new("group", format!("entry-{index}"));
            cache.save(&entry, &payload(index)).unwrap();
        }
        let used = scan(&root);
        assert!(
            used <= 200,
            "cache kept {used} bytes over its 200 byte budget"
        );
        assert_eq!(read_total(&root), used);
        let mut loaded = 0;
        for index in 0..8 {
            let entry = DiskEntry::new("group", format!("entry-{index}"));
            if let Some(bytes) = cache.load(&entry) {
                assert_eq!(bytes, payload(index));
                loaded += 1;
            }
        }
        assert!(loaded > 0);
        let freed = DiskCache::clear(&root).unwrap();
        assert_eq!(freed, used);
        assert_eq!(scan(&root), 0);
        assert_eq!(read_total(&root), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn reopening_a_populated_cache_reads_the_recorded_total() {
        let root = test_root("reopen");
        let cache = DiskCache::open(&root, 1024, 512).unwrap();
        let entry = DiskEntry::new("group", "entry");
        cache.save(&entry, &payload(1)).unwrap();
        let total = read_total(&root);
        std::fs::create_dir_all(root.join("stray")).unwrap();
        std::fs::write(root.join("stray").join("foreign.bin"), vec![0u8; 4096]).unwrap();
        let reopened = DiskCache::open(&root, 1024, 512).unwrap();
        assert_eq!(read_total(&root), total);
        assert_eq!(reopened.load(&entry), Some(payload(1)));
        std::fs::remove_file(root.join(TOTAL_FILE)).unwrap();
        let _ = DiskCache::open(&root, 1024, 512).unwrap();
        assert_eq!(read_total(&root), total + 4096);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn disk_cache_concurrent_instances_share_one_budget() {
        let root = test_root("concurrent");
        let budget = 512;
        let retain = 256;
        let mut threads = Vec::new();
        for worker in 0..4usize {
            let root = root.clone();
            threads.push(std::thread::spawn(move || {
                let cache = DiskCache::open(&root, budget, retain).unwrap();
                for index in 0..40usize {
                    let entry =
                        DiskEntry::new(format!("worker-{worker}"), format!("entry-{index}"));
                    cache.save(&entry, &payload(worker * 100 + index)).unwrap();
                    let _ = cache.load(&entry);
                }
                cache
            }));
        }
        let caches = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>();
        let used = scan(&root);
        assert!(
            used <= budget,
            "cache kept {used} bytes over its {budget} byte budget"
        );
        assert_eq!(read_total(&root), used);
        for cache in &caches {
            let entry = DiskEntry::new("worker-0", "entry-0");
            if let Some(bytes) = cache.load(&entry) {
                assert_eq!(bytes, payload(0));
            }
            cache.discard(&entry);
        }
        let used = scan(&root);
        assert_eq!(read_total(&root), used);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
