use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use grana_sync::Mutex;

use grana_file::modified;

use crate::Error;

const STAGING: &str = "staging";
const PART_SUFFIX: &str = ".part";
const STALE: std::time::Duration = std::time::Duration::from_secs(60);

static NONCE: AtomicU64 = AtomicU64::new(0);
static ACCOUNTING: OnceLock<Mutex<HashMap<PathBuf, Accounting>>> = OnceLock::new();

type Accounting = Arc<Mutex<Option<u64>>>;

fn bytes_lock(account: &Accounting) -> grana_sync::MutexGuard<'_, Option<u64>> {
    account.lock_or_reset(|total| {
        *total = None;
        grana_log::alert!("the disk cache byte accounting was reset after a lock was poisoned");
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
    staging: PathBuf,
    bytes: Accounting,
    recent: Mutex<HashMap<PathBuf, u64>>,
    tick: AtomicU64,
    budget: u64,
    retain: u64,
}

impl DiskCache {
    pub fn open(root: &Path, budget: u64, retain: u64) -> Result<Self, Error> {
        assert!(budget >= retain, "a disk cache retains within its budget");
        let staging = root.join(STAGING);
        std::fs::create_dir_all(&staging).map_err(|error| Error::Create {
            path: staging.clone(),
            detail: error.to_string(),
        })?;
        sweep(&staging);
        Ok(Self {
            root: root.to_path_buf(),
            staging,
            bytes: accounting(root)?,
            recent: Mutex::new(HashMap::new()),
            tick: AtomicU64::new(0),
            budget,
            retain,
        })
    }

    pub fn load(&self, entry: &DiskEntry) -> Option<Vec<u8>> {
        let path = self.path(entry);
        let bytes = std::fs::read(&path).ok()?;
        self.touch(&path);
        Some(bytes)
    }

    pub fn save(&self, entry: &DiskEntry, payload: &[u8]) -> Result<(), Error> {
        let path = self.path(entry);
        let Some(parent) = path.parent() else {
            return Err(Error::Cache {
                path: path.clone(),
                detail: "the cache entry has no parent directory".to_string(),
            });
        };
        std::fs::create_dir_all(parent).map_err(|error| cache_error(&path, error))?;
        std::fs::create_dir_all(&self.staging).map_err(|error| cache_error(&path, error))?;
        let replaced = match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => metadata.len(),
            _ => 0,
        };
        if replaced == payload.len() as u64
            && replaced > 0
            && std::fs::read(&path).is_ok_and(|held| held == payload)
        {
            self.touch(&path);
            return Ok(());
        }
        let nonce = NONCE.fetch_add(1, Ordering::Relaxed);
        let staging = self
            .staging
            .join(format!("{:08x}-{nonce:016x}.part", std::process::id()));
        let written = (|| {
            let mut file = File::create(&staging)?;
            file.write_all(payload)
        })();
        if let Err(error) = written {
            let _ = std::fs::remove_file(&staging);
            return Err(cache_error(&path, error));
        }
        if let Err(error) = std::fs::rename(&staging, &path) {
            let _ = std::fs::remove_file(&staging);
            return Err(cache_error(&path, error));
        }
        self.touch(&path);
        self.grow(payload.len() as u64, replaced);
        Ok(())
    }

    pub fn clear(root: &Path) -> std::io::Result<u64> {
        let mut freed = 0;
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let metadata = entry.metadata()?;
            if metadata.is_dir() {
                freed += directory_bytes(&path);
                remove(&path, true)?;
            } else {
                freed += metadata.len();
                remove(&path, false)?;
            }
        }
        reset(root).map_err(|error| std::io::Error::other(error.to_string()))?;
        Ok(freed)
    }

    pub fn discard(&self, entry: &DiskEntry) {
        let path = self.path(entry);
        self.forget(&path);
        let length = std::fs::metadata(&path)
            .ok()
            .filter(|metadata| metadata.is_file())
            .map_or(0, |metadata| metadata.len());
        if length > 0 && remove(&path, false).is_ok() {
            let mut guard = bytes_lock(&self.bytes);
            if let Some(total) = guard.as_mut() {
                *total = total.saturating_sub(length);
            }
        }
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

    fn grow(&self, length: u64, replaced: u64) {
        let mut guard = bytes_lock(&self.bytes);
        if guard.is_none() {
            drop(guard);
            let scanned = self.scan();
            guard = bytes_lock(&self.bytes);
            if guard.is_none() {
                *guard = Some(scanned);
            }
        }
        let Some(total) = guard.as_mut() else {
            return;
        };
        *total = total.saturating_sub(replaced).saturating_add(length);
        let over = *total > self.budget;
        drop(guard);
        if over {
            self.evict();
        }
    }

    fn scan(&self) -> u64 {
        self.entries().iter().map(|(_, length, _)| *length).sum()
    }

    fn evict(&self) {
        {
            let mut guard = bytes_lock(&self.bytes);
            if guard.is_none() {
                drop(guard);
                let scanned = self.scan();
                guard = bytes_lock(&self.bytes);
                if guard.is_none() {
                    *guard = Some(scanned);
                }
            }
        }
        let mut entries = self.entries();
        entries.sort_by_key(|entry| entry.0);
        for (_, length, path) in entries {
            {
                let guard = bytes_lock(&self.bytes);
                match guard.as_ref() {
                    Some(total) if *total <= self.retain => return,
                    Some(_) => {}
                    None => {
                        grana_log::alert!(
                            "the disk cache eviction stopped because its byte total is unknown"
                        );
                        return;
                    }
                }
            }
            if std::fs::remove_file(&path).is_ok() {
                self.forget(&path);
                let mut guard = bytes_lock(&self.bytes);
                if let Some(total) = guard.as_mut() {
                    *total = total.saturating_sub(length);
                }
            }
        }
    }

    fn entries(&self) -> Vec<(Recency, u64, PathBuf)> {
        let recent = self.recent.lock_or_reset(|recent| recent.clear()).clone();
        let mut entries = Vec::new();
        let Ok(directories) = std::fs::read_dir(&self.root) else {
            return entries;
        };
        for directory in directories.flatten() {
            if directory.file_name() == OsStr::new(STAGING) {
                continue;
            }
            let Ok(files) = std::fs::read_dir(directory.path()) else {
                continue;
            };
            for file in files.flatten() {
                let Ok(metadata) = file.metadata() else {
                    continue;
                };
                if !metadata.is_file() {
                    continue;
                }
                let path = file.path();
                let recency = match recent.get(&path) {
                    Some(tick) => Recency {
                        touched: 1,
                        stamp: u128::from(*tick),
                    },
                    None => Recency {
                        touched: 0,
                        stamp: modified(&metadata),
                    },
                };
                entries.push((recency, metadata.len(), path));
            }
        }
        entries
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Recency {
    touched: u8,
    stamp: u128,
}

fn accounting(root: &Path) -> Result<Accounting, Error> {
    let mut accounts = ACCOUNTING
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()?;
    Ok(Arc::clone(accounts.entry(root.to_path_buf()).or_default()))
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

fn sweep(staging: &Path) {
    let Ok(entries) = std::fs::read_dir(staging) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.ends_with(PART_SUFFIX) {
            continue;
        }
        let stale = entry
            .metadata()
            .ok()
            .filter(|metadata| metadata.is_file())
            .and_then(|metadata| grana_file::age(&metadata))
            .is_some_and(|age| age > STALE);
        if !stale {
            continue;
        }
        if let Err(error) = std::fs::remove_file(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            grana_log::alert!(
                "the stale staging file `{}` could not be removed: {error}",
                path.display()
            );
        }
    }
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

fn reset(root: &Path) -> Result<(), Error> {
    let accounts = ACCOUNTING
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()?;
    if let Some(account) = accounts.get(root) {
        *bytes_lock(account) = Some(0);
    }
    Ok(())
}
