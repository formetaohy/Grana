use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use grana_sync::Mutex;

use grana_file::modified;

use crate::Error;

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
    bytes: Accounting,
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
        recover(&root)?;
        Ok(Self {
            bytes: accounting(&root)?,
            root,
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
        grana_file::write(&path, payload).map_err(|error| cache_error(&path, error))?;
        self.touch(&path);
        self.grow(payload.len() as u64, replaced);
        Ok(())
    }

    pub fn clear(root: &Path) -> std::io::Result<u64> {
        let root = match grana_file::canonical(root) {
            Ok(root) => root,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        let mut freed = 0;
        let entries = match std::fs::read_dir(&root) {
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
        reset(&root).map_err(|error| std::io::Error::other(error.to_string()))?;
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

fn reset(root: &Path) -> Result<(), Error> {
    let accounts = ACCOUNTING
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()?;
    if let Some(account) = accounts.get(root) {
        *bytes_lock(account) = Some(0);
    }
    Ok(())
}
