use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::thread::sleep;
use std::time::Duration;

use grana_base::sync::{Cancel, Mutex};
use quick_xml::Reader;
use quick_xml::events::Event as XmlEvent;
use serde::{Deserialize, Serialize};
use ureq::Agent;

use crate::Error;
use crate::s3;
use crate::stats;

const CACHE_LIMIT: usize = 4096;
const CACHE_DIR: &str = "http-cache";
const ENTRY_DIR: &str = "entries";
const BODY_DIR: &str = "bodies";
const BODY_CACHE_LIMIT: u64 = 512 << 20;
const BODY_ENTRY_LIMIT: u64 = 64 << 20;
const RANGE_DIR: &str = "ranges";
const RANGE_CACHE_LIMIT: u64 = 512 << 20;
const RANGE_ENTRY_LIMIT: u64 = 64 << 20;
const RANGE_CACHE_COUNT: usize = 65_536;
const LOCK_FILE: &str = "lock";
const LEDGER_FILE: &str = "usage.toml";
const LOCK_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheLimits {
    pub entries: usize,
    pub body_bytes: u64,
    pub range_bytes: u64,
    pub range_count: usize,
}

impl Default for CacheLimits {
    fn default() -> Self {
        Self {
            entries: CACHE_LIMIT,
            body_bytes: BODY_CACHE_LIMIT,
            range_bytes: RANGE_CACHE_LIMIT,
            range_count: RANGE_CACHE_COUNT,
        }
    }
}
const ATTEMPTS: u32 = 4;
const BACKOFF: Duration = Duration::from_millis(100);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const BODY_TIMEOUT: Duration = Duration::from_secs(120);
const BODY_LIMIT: u64 = 1 << 30;
const AGENT: &str = concat!("grana/", env!("CARGO_PKG_VERSION"));
const CHUNK: usize = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    From(u64),
    Between(u64, u64),
}

impl Span {
    fn header(self) -> String {
        match self {
            Self::From(start) => format!("bytes={start}-"),
            Self::Between(start, end) => format!("bytes={start}-{end}"),
        }
    }

    fn start(self) -> u64 {
        match self {
            Self::From(start) | Self::Between(start, _) => start,
        }
    }

    fn length(self) -> Option<u64> {
        match self {
            Self::From(_) => None,
            Self::Between(start, end) => Some(end - start + 1),
        }
    }

    fn advance(self, bytes: u64) -> Self {
        match self {
            Self::From(start) => Self::From(start + bytes),
            Self::Between(start, end) => Self::Between((start + bytes).min(end), end),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Presence {
    Missing,
    Object {
        size: Option<u64>,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetch {
    pub bytes: Vec<u8>,
    pub resumed: u64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub key: String,
    pub size: u64,
    pub etag: Option<String>,
}

#[derive(Default)]
struct ListedPage {
    objects: Vec<Listed>,
    prefixes: Vec<String>,
    truncated: bool,
    token: Option<String>,
}

struct Prepared {
    url: String,
    headers: Vec<(String, String)>,
}

struct Drain<'a> {
    url: &'a str,
    wanted: Option<Span>,
    validators: &'a mut Validators,
    limit: Option<u64>,
    revalidate: Option<&'a Presence>,
    revalidated: &'a mut bool,
}

#[derive(Clone, Default)]
struct Validators {
    etag: Option<String>,
    last_modified: Option<String>,
}

impl Validators {
    fn header(&self) -> Option<String> {
        self.etag.clone().or_else(|| self.last_modified.clone())
    }

    fn matches(&self, other: &Validators) -> bool {
        match (&self.etag, &other.etag) {
            (Some(left), Some(right)) => left == right,
            _ => match (&self.last_modified, &other.last_modified) {
                (Some(left), Some(right)) => left == right,
                _ => true,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct CacheEntry {
    url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_modified: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ranges: Vec<RangeEntry>,
    #[serde(default, skip_serializing_if = "is_zero")]
    accessed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RangeEntry {
    range: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_modified: Option<String>,
    body: String,
    bytes: u64,
    sha256: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    accessed: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Ledger {
    entries: usize,
    body_bytes: u64,
    range_bytes: u64,
    range_count: usize,
    #[serde(default)]
    dirty: bool,
}

struct HttpCache {
    root: Option<PathBuf>,
    limits: CacheLimits,
    entries: HashMap<String, CacheEntry>,
    ledger: Ledger,
}

struct Scanned {
    entries: HashMap<String, CacheEntry>,
    ledger: Ledger,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
static TEST_CACHE: OnceLock<PathBuf> = OnceLock::new();

fn cache_root() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(root) = TEST_CACHE.get() {
        return Some(root.clone());
    }
    grana_base::dir::cache()
}

fn cache_directory() -> Option<PathBuf> {
    cache_root().map(|root| root.join(CACHE_DIR))
}

fn entry_directory(root: &Path) -> PathBuf {
    root.join(ENTRY_DIR)
}

fn entry_name(url: &str) -> String {
    format!("{}.toml", hex(&grana_file::sha256_bytes(url.as_bytes())))
}

fn entry_location(root: &Path, url: &str) -> PathBuf {
    entry_directory(root).join(entry_name(url))
}

fn body_directory(root: &Path) -> PathBuf {
    root.join(BODY_DIR)
}

fn body_location(root: &Path, name: &str) -> PathBuf {
    body_directory(root).join(name)
}

fn range_directory(root: &Path) -> PathBuf {
    root.join(RANGE_DIR)
}

fn range_location(root: &Path, name: &str) -> PathBuf {
    range_directory(root).join(name)
}

fn read_entry_at(root: &Path, url: &str) -> Option<CacheEntry> {
    let path = entry_location(root, url);
    let text = std::fs::read_to_string(path).ok()?;
    let entry = toml::from_str::<CacheEntry>(&text).ok()?;
    (entry.url == url).then_some(entry)
}

fn write_entry_at(directory: &Path, entry: &CacheEntry) {
    let path = directory.join(entry_name(&entry.url));
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(text) = toml::to_string_pretty(entry) else {
        return;
    };
    let _ = grana_file::write(&path, text.as_bytes());
}

impl CacheEntry {
    fn has_body(&self) -> bool {
        self.body.is_some()
            && self.body_bytes.is_some()
            && self.body_sha256.is_some()
            && (self.etag.is_some() || self.last_modified.is_some())
    }

    fn body_present(&self, root: &Path) -> bool {
        let (Some(name), Some(bytes)) = (&self.body, self.body_bytes) else {
            return false;
        };
        let path = body_location(root, name);
        std::fs::metadata(&path).is_ok_and(|metadata| metadata.is_file() && metadata.len() == bytes)
    }

    fn validators(&self) -> Validators {
        Validators {
            etag: self.etag.clone(),
            last_modified: self.last_modified.clone(),
        }
    }
}

impl RangeEntry {
    fn validators(&self) -> Validators {
        Validators {
            etag: self.etag.clone(),
            last_modified: self.last_modified.clone(),
        }
    }

    fn body_present(&self, root: &Path) -> bool {
        let path = range_location(root, &self.body);
        std::fs::metadata(&path)
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() == self.bytes)
    }
}

fn blank_entry(url: &str) -> CacheEntry {
    CacheEntry {
        url: url.to_string(),
        size: None,
        etag: None,
        last_modified: None,
        body: None,
        body_bytes: None,
        body_sha256: None,
        ranges: Vec::new(),
        accessed: 0,
    }
}

fn ledger_location(root: &Path) -> PathBuf {
    root.join(LEDGER_FILE)
}

fn read_ledger(root: &Path) -> Option<Ledger> {
    let text = std::fs::read_to_string(ledger_location(root)).ok()?;
    let ledger = toml::from_str::<Ledger>(&text).ok()?;
    (!ledger.dirty).then_some(ledger)
}

fn write_ledger(root: &Path, ledger: &Ledger) {
    let Ok(text) = toml::to_string_pretty(ledger) else {
        return;
    };
    let _ = grana_file::write(&ledger_location(root), text.as_bytes());
}

fn lock_cache(root: &Path) -> Option<grana_file::Lease> {
    std::fs::create_dir_all(root).ok()?;
    grana_file::Lease::acquire_wait(&root.join(LOCK_FILE), LOCK_TIMEOUT).ok()
}

fn scan_entries(directory: &Path) -> Scanned {
    let mut scanned = Scanned {
        entries: HashMap::new(),
        ledger: Ledger::default(),
    };
    let Ok(files) = std::fs::read_dir(entry_directory(directory)) else {
        return scanned;
    };
    for file in files.flatten() {
        let path = file.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("toml") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(entry) = toml::from_str::<CacheEntry>(&text) else {
            let _ = std::fs::remove_file(path);
            continue;
        };
        if entry.body_present(directory) {
            scanned.ledger.body_bytes = scanned
                .ledger
                .body_bytes
                .saturating_add(entry.body_bytes.unwrap_or(0));
        }
        for range in &entry.ranges {
            if range.body_present(directory) {
                scanned.ledger.range_bytes = scanned.ledger.range_bytes.saturating_add(range.bytes);
                scanned.ledger.range_count += 1;
            }
        }
        scanned.entries.insert(entry.url.clone(), entry);
    }
    scanned.ledger.entries = scanned.entries.len();
    scanned
}

fn prune_locked(root: &Path, limits: CacheLimits) -> Scanned {
    let entry_dir = entry_directory(root);
    let body_dir = body_directory(root);
    let range_dir = range_directory(root);
    let mut entries = Vec::new();
    if let Ok(files) = std::fs::read_dir(&entry_dir) {
        for file in files.flatten() {
            let path = file.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("toml") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            match toml::from_str::<CacheEntry>(&text) {
                Ok(entry) => entries.push(entry),
                Err(_) => {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
    entries.sort_by(|left, right| {
        right
            .accessed
            .cmp(&left.accessed)
            .then_with(|| left.url.cmp(&right.url))
    });
    if entries.len() > limits.entries {
        let removed = entries.split_off(limits.entries);
        for entry in removed {
            let _ = std::fs::remove_file(entry_dir.join(entry_name(&entry.url)));
        }
    }
    let mut changed = std::collections::HashSet::new();
    let mut body_total = 0u64;
    for entry in &mut entries {
        let Some(bytes) = entry.body_bytes else {
            continue;
        };
        if !entry.has_body() || !entry.body_present(root) {
            entry.body = None;
            entry.body_bytes = None;
            entry.body_sha256 = None;
            changed.insert(entry.url.clone());
            continue;
        }
        if body_total.saturating_add(bytes) <= limits.body_bytes {
            body_total += bytes;
            continue;
        }
        entry.body = None;
        entry.body_bytes = None;
        entry.body_sha256 = None;
        changed.insert(entry.url.clone());
    }
    let mut order = Vec::new();
    for (entry_index, entry) in entries.iter().enumerate() {
        for (range_index, range) in entry.ranges.iter().enumerate() {
            order.push((range.accessed, entry_index, range_index));
        }
    }
    order.sort_by_key(|left| std::cmp::Reverse(left.0));
    let mut kept_ranges = std::collections::HashSet::new();
    let mut range_total = 0u64;
    let mut range_count = 0usize;
    for (_, entry_index, range_index) in order {
        let range = &entries[entry_index].ranges[range_index];
        if !range.body_present(root)
            || range_count >= limits.range_count
            || range_total.saturating_add(range.bytes) > limits.range_bytes
        {
            continue;
        }
        range_total += range.bytes;
        range_count += 1;
        kept_ranges.insert((entry_index, range_index));
    }
    for (entry_index, entry) in entries.iter_mut().enumerate() {
        let before = entry.ranges.len();
        let mut index = 0usize;
        entry.ranges.retain(|_| {
            let kept = kept_ranges.contains(&(entry_index, index));
            index += 1;
            kept
        });
        if entry.ranges.len() != before {
            changed.insert(entry.url.clone());
        }
    }
    for entry in &entries {
        if changed.contains(&entry.url) {
            write_entry_at(&entry_dir, entry);
        }
    }
    let kept_bodies = entries
        .iter()
        .filter_map(|entry| entry.body.clone())
        .collect::<std::collections::HashSet<_>>();
    let kept_range_files = entries
        .iter()
        .flat_map(|entry| entry.ranges.iter().map(|range| range.body.clone()))
        .collect::<std::collections::HashSet<_>>();
    for (directory, kept) in [(&body_dir, &kept_bodies), (&range_dir, &kept_range_files)] {
        let Ok(files) = std::fs::read_dir(directory) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if kept.contains(&name) || grana_file::artifact(&file.file_name()) {
                continue;
            }
            let _ = std::fs::remove_file(file.path());
        }
    }
    let mut entries_map = HashMap::new();
    let mut ledger = Ledger::default();
    for entry in entries {
        if let Some(bytes) = entry.body_bytes.filter(|_| entry.body.is_some()) {
            ledger.body_bytes = ledger.body_bytes.saturating_add(bytes);
        }
        for range in &entry.ranges {
            ledger.range_bytes = ledger.range_bytes.saturating_add(range.bytes);
            ledger.range_count += 1;
        }
        entries_map.insert(entry.url.clone(), entry);
    }
    ledger.entries = entries_map.len();
    Scanned {
        entries: entries_map,
        ledger,
    }
}

impl HttpCache {
    fn exceeds(ledger: &Ledger, limits: CacheLimits) -> bool {
        ledger.entries > limits.entries
            || ledger.body_bytes > limits.body_bytes
            || ledger.range_bytes > limits.range_bytes
            || ledger.range_count > limits.range_count
    }

    fn scan(root: Option<PathBuf>, limits: CacheLimits) -> Self {
        let Some(directory) = root.as_deref() else {
            return Self {
                root,
                limits,
                entries: HashMap::new(),
                ledger: Ledger::default(),
            };
        };
        let scanned = scan_entries(directory);
        Self {
            root,
            limits,
            entries: scanned.entries,
            ledger: scanned.ledger,
        }
    }

    fn load(root: Option<PathBuf>, limits: CacheLimits) -> Self {
        let Some(directory) = root.as_deref() else {
            return Self::scan(root, limits);
        };
        let Some(_lease) = lock_cache(directory) else {
            return Self::scan(root, limits);
        };
        let scanned = prune_locked(directory, limits);
        write_ledger(directory, &scanned.ledger);
        Self {
            root,
            limits,
            entries: scanned.entries,
            ledger: scanned.ledger,
        }
    }

    fn reconcile(&mut self, root: &Path) -> Ledger {
        if let Some(ledger) = read_ledger(root) {
            return ledger;
        }
        let scanned = prune_locked(root, self.limits);
        write_ledger(root, &scanned.ledger);
        self.entries = scanned.entries;
        scanned.ledger
    }

    fn entry(&mut self, url: &str) -> Option<&CacheEntry> {
        if let Some(root) = self.root.clone() {
            match read_entry_at(&root, url) {
                Some(entry) => {
                    self.entries.insert(url.to_string(), entry);
                }
                None => {
                    self.entries.remove(url);
                    return None;
                }
            }
        }
        self.entries.get(url)
    }

    fn presence(&mut self, url: &str) -> Option<Presence> {
        let entry = self.entry(url)?;
        Some(Presence::Object {
            size: entry.size,
            etag: entry.etag.clone(),
            last_modified: entry.last_modified.clone(),
        })
    }

    fn cached_body(&mut self, url: &str) -> Option<(Presence, Validators)> {
        let root = self.root.clone()?;
        let entry = self.entry(url)?;
        if !entry.has_body() || !entry.body_present(&root) {
            return None;
        }
        let presence = Presence::Object {
            size: entry.size,
            etag: entry.etag.clone(),
            last_modified: entry.last_modified.clone(),
        };
        let validators = entry.validators();
        if let Some(entry) = self.entries.get_mut(url) {
            entry.accessed = now();
        }
        Some((presence, validators))
    }

    fn load_body(&mut self, url: &str) -> Option<Vec<u8>> {
        let root = self.root.clone()?;
        let (name, expected_bytes, expected_sha) = {
            let entry = self.entry(url)?;
            if !entry.has_body() {
                return None;
            }
            (
                entry.body.clone()?,
                entry.body_bytes?,
                entry.body_sha256.clone()?,
            )
        };
        let path = body_location(&root, &name);
        let bytes = std::fs::read(&path).ok()?;
        if bytes.len() as u64 != expected_bytes
            || hex(&grana_file::sha256_bytes(&bytes)) != expected_sha
        {
            let _ = std::fs::remove_file(path);
            self.discard_body(url, &name);
            return None;
        }
        if let Some(entry) = self.entries.get_mut(url) {
            entry.accessed = now();
        }
        Some(bytes)
    }

    fn discard_body(&mut self, url: &str, body_name: &str) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some(_lease) = lock_cache(&root) else {
            return;
        };
        let ledger = self.reconcile(&root);
        let Some(mut entry) = read_entry_at(&root, url) else {
            return;
        };
        if entry.body.as_deref() != Some(body_name) {
            return;
        }
        let bytes = entry.body_bytes.unwrap_or(0);
        let mut dirty = ledger;
        dirty.dirty = true;
        write_ledger(&root, &dirty);
        entry.body = None;
        entry.body_bytes = None;
        entry.body_sha256 = None;
        write_entry_at(&entry_directory(&root), &entry);
        let mut updated = ledger;
        updated.body_bytes = updated.body_bytes.saturating_sub(bytes);
        updated.dirty = false;
        write_ledger(&root, &updated);
        self.entries.insert(url.to_string(), entry);
        self.ledger = updated;
    }

    fn store_body(&mut self, url: &str, bytes: &[u8], validators: &Validators) -> bool {
        if bytes.len() as u64 > BODY_ENTRY_LIMIT {
            return false;
        }
        if validators.etag.is_none() && validators.last_modified.is_none() {
            return false;
        }
        let Some(root) = self.root.clone() else {
            return false;
        };
        let digest = hex(&grana_file::sha256_bytes(bytes));
        let mut key = Vec::new();
        key.extend_from_slice(url.as_bytes());
        key.push(0);
        if let Some(etag) = &validators.etag {
            key.extend_from_slice(etag.as_bytes());
        }
        key.push(0);
        if let Some(last_modified) = &validators.last_modified {
            key.extend_from_slice(last_modified.as_bytes());
        }
        key.push(0);
        key.extend_from_slice(digest.as_bytes());
        let name = format!("{}.bin", hex(&grana_file::sha256_bytes(&key)));
        let Some(_lease) = lock_cache(&root) else {
            return false;
        };
        let ledger = self.reconcile(&root);
        let previous_entry = read_entry_at(&root, url);
        let existed = entry_location(&root, url).is_file();
        let previous_body = previous_entry
            .as_ref()
            .and_then(|entry| entry.body_bytes)
            .unwrap_or(0);
        let directory = body_directory(&root);
        if std::fs::create_dir_all(&directory).is_err() {
            return false;
        }
        let path = body_location(&root, &name);
        let mut dirty = ledger;
        dirty.dirty = true;
        write_ledger(&root, &dirty);
        if !path.is_file() && grana_file::write(&path, bytes).is_err() {
            write_ledger(&root, &ledger);
            return false;
        }
        let mut entry = previous_entry.unwrap_or_else(|| blank_entry(url));
        entry.etag = validators.etag.clone();
        entry.last_modified = validators.last_modified.clone();
        entry.body = Some(name);
        entry.body_bytes = Some(bytes.len() as u64);
        entry.body_sha256 = Some(digest);
        entry.accessed = now();
        write_entry_at(&entry_directory(&root), &entry);
        let mut updated = ledger;
        updated.entries = updated.entries.saturating_add(usize::from(!existed));
        updated.body_bytes = updated
            .body_bytes
            .saturating_sub(previous_body)
            .saturating_add(bytes.len() as u64);
        updated.dirty = false;
        if Self::exceeds(&updated, self.limits) {
            let pruned = prune_locked(&root, self.limits);
            write_ledger(&root, &pruned.ledger);
            self.entries = pruned.entries;
            self.ledger = pruned.ledger;
        } else {
            write_ledger(&root, &updated);
            self.entries.insert(url.to_string(), entry);
            self.ledger = updated;
        }
        true
    }

    fn remember(&mut self, url: &str, presence: &Presence) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some(_lease) = lock_cache(&root) else {
            return;
        };
        let ledger = self.reconcile(&root);
        match presence {
            Presence::Missing => {
                let Some(entry) = read_entry_at(&root, url) else {
                    self.entries.remove(url);
                    return;
                };
                let mut dirty = ledger;
                dirty.dirty = true;
                write_ledger(&root, &dirty);
                let _ = std::fs::remove_file(entry_location(&root, url));
                if let Some(name) = &entry.body {
                    let _ = std::fs::remove_file(body_location(&root, name));
                }
                for range in &entry.ranges {
                    let _ = std::fs::remove_file(range_location(&root, &range.body));
                }
                let mut updated = ledger;
                updated.entries = updated.entries.saturating_sub(1);
                updated.body_bytes = updated
                    .body_bytes
                    .saturating_sub(entry.body_bytes.unwrap_or(0));
                for range in &entry.ranges {
                    updated.range_bytes = updated.range_bytes.saturating_sub(range.bytes);
                    updated.range_count = updated.range_count.saturating_sub(1);
                }
                updated.dirty = false;
                write_ledger(&root, &updated);
                self.entries.remove(url);
                self.ledger = updated;
            }
            Presence::Object {
                size,
                etag,
                last_modified,
            } if etag.is_some() || last_modified.is_some() => {
                let stamp = now();
                let Some(existing) = read_entry_at(&root, url) else {
                    let entry = CacheEntry {
                        url: url.to_string(),
                        size: *size,
                        etag: etag.clone(),
                        last_modified: last_modified.clone(),
                        body: None,
                        body_bytes: None,
                        body_sha256: None,
                        ranges: Vec::new(),
                        accessed: stamp,
                    };
                    let mut dirty = ledger;
                    dirty.dirty = true;
                    write_ledger(&root, &dirty);
                    write_entry_at(&entry_directory(&root), &entry);
                    let mut updated = ledger;
                    updated.entries = updated.entries.saturating_add(1);
                    updated.dirty = false;
                    write_ledger(&root, &updated);
                    self.entries.insert(url.to_string(), entry);
                    self.ledger = updated;
                    return;
                };
                let unchanged = existing.size == *size
                    && existing.etag == *etag
                    && existing.last_modified == *last_modified;
                if unchanged {
                    if existing.accessed != stamp {
                        let mut touched = existing;
                        touched.accessed = stamp;
                        write_entry_at(&entry_directory(&root), &touched);
                        self.entries.insert(url.to_string(), touched);
                    } else {
                        self.entries.insert(url.to_string(), existing);
                    }
                    self.ledger = ledger;
                    return;
                }
                let mut dirty = ledger;
                dirty.dirty = true;
                write_ledger(&root, &dirty);
                if let Some(name) = &existing.body {
                    let _ = std::fs::remove_file(body_location(&root, name));
                }
                for range in &existing.ranges {
                    let _ = std::fs::remove_file(range_location(&root, &range.body));
                }
                let entry = CacheEntry {
                    url: url.to_string(),
                    size: *size,
                    etag: etag.clone(),
                    last_modified: last_modified.clone(),
                    body: None,
                    body_bytes: None,
                    body_sha256: None,
                    ranges: Vec::new(),
                    accessed: stamp,
                };
                write_entry_at(&entry_directory(&root), &entry);
                let mut updated = ledger;
                updated.body_bytes = updated
                    .body_bytes
                    .saturating_sub(existing.body_bytes.unwrap_or(0));
                for range in &existing.ranges {
                    updated.range_bytes = updated.range_bytes.saturating_sub(range.bytes);
                    updated.range_count = updated.range_count.saturating_sub(1);
                }
                updated.dirty = false;
                write_ledger(&root, &updated);
                self.entries.insert(url.to_string(), entry);
                self.ledger = updated;
            }
            Presence::Object { .. } => {}
        }
    }

    fn cached_range(&mut self, url: &str, range: &str) -> Option<Validators> {
        let root = self.root.clone()?;
        let held = {
            let entry = self.entry(url)?;
            entry
                .ranges
                .iter()
                .find(|held| held.range == range)
                .cloned()?
        };
        if held.etag.is_none() && held.last_modified.is_none() {
            return None;
        }
        if !held.body_present(&root) {
            self.remove_range(url, range);
            return None;
        }
        if let Some(entry) = self.entries.get_mut(url)
            && let Some(found) = entry.ranges.iter_mut().find(|held| held.range == range)
        {
            found.accessed = now();
        }
        Some(held.validators())
    }

    fn load_range(&mut self, url: &str, range: &str) -> Option<Vec<u8>> {
        let root = self.root.clone()?;
        let held = {
            let entry = self.entry(url)?;
            entry
                .ranges
                .iter()
                .find(|held| held.range == range)?
                .clone()
        };
        let path = range_location(&root, &held.body);
        let bytes = std::fs::read(&path).ok();
        let valid = bytes.as_ref().is_some_and(|bytes| {
            bytes.len() as u64 == held.bytes && hex(&grana_file::sha256_bytes(bytes)) == held.sha256
        });
        if !valid {
            let _ = std::fs::remove_file(path);
            self.discard_range(url, range, &held.body);
            return None;
        }
        if let Some(entry) = self.entries.get_mut(url)
            && let Some(found) = entry.ranges.iter_mut().find(|held| held.range == range)
        {
            found.accessed = now();
        }
        bytes
    }

    fn discard_range(&mut self, url: &str, range: &str, body_name: &str) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some(_lease) = lock_cache(&root) else {
            return;
        };
        let ledger = self.reconcile(&root);
        let Some(mut entry) = read_entry_at(&root, url) else {
            return;
        };
        let Some(position) = entry
            .ranges
            .iter()
            .position(|held| held.range == range && held.body == body_name)
        else {
            return;
        };
        let removed = entry.ranges.remove(position);
        let mut dirty = ledger;
        dirty.dirty = true;
        write_ledger(&root, &dirty);
        write_entry_at(&entry_directory(&root), &entry);
        let mut updated = ledger;
        updated.range_bytes = updated.range_bytes.saturating_sub(removed.bytes);
        updated.range_count = updated.range_count.saturating_sub(1);
        updated.dirty = false;
        write_ledger(&root, &updated);
        self.entries.insert(url.to_string(), entry);
        self.ledger = updated;
    }

    fn store_range(
        &mut self,
        url: &str,
        range: &str,
        bytes: &[u8],
        validators: &Validators,
    ) -> bool {
        if bytes.len() as u64 > RANGE_ENTRY_LIMIT {
            return false;
        }
        let Some(validator) = validators.header() else {
            return false;
        };
        let Some(root) = self.root.clone() else {
            return false;
        };
        let mut key = Vec::new();
        key.extend_from_slice(url.as_bytes());
        key.push(0);
        key.extend_from_slice(range.as_bytes());
        key.push(0);
        key.extend_from_slice(validator.as_bytes());
        let name = format!("{}.bin", hex(&grana_file::sha256_bytes(&key)));
        let digest = hex(&grana_file::sha256_bytes(bytes));
        let Some(_lease) = lock_cache(&root) else {
            return false;
        };
        let ledger = self.reconcile(&root);
        let previous_entry = read_entry_at(&root, url);
        let existed = entry_location(&root, url).is_file();
        let previous = previous_entry
            .as_ref()
            .and_then(|entry| entry.ranges.iter().find(|held| held.range == range))
            .map(|held| held.bytes);
        let directory = range_directory(&root);
        if std::fs::create_dir_all(&directory).is_err() {
            return false;
        }
        let path = range_location(&root, &name);
        let mut dirty = ledger;
        dirty.dirty = true;
        write_ledger(&root, &dirty);
        if !path.is_file() && grana_file::write(&path, bytes).is_err() {
            write_ledger(&root, &ledger);
            return false;
        }
        let mut entry = previous_entry.unwrap_or_else(|| blank_entry(url));
        if let Some(position) = entry.ranges.iter().position(|held| held.range == range) {
            entry.ranges.remove(position);
        }
        entry.ranges.push(RangeEntry {
            range: range.to_string(),
            etag: validators.etag.clone(),
            last_modified: validators.last_modified.clone(),
            body: name,
            bytes: bytes.len() as u64,
            sha256: digest,
            accessed: now(),
        });
        write_entry_at(&entry_directory(&root), &entry);
        let mut updated = ledger;
        updated.entries = updated.entries.saturating_add(usize::from(!existed));
        match previous {
            Some(previous) => {
                updated.range_bytes = updated
                    .range_bytes
                    .saturating_sub(previous)
                    .saturating_add(bytes.len() as u64);
            }
            None => {
                updated.range_bytes = updated.range_bytes.saturating_add(bytes.len() as u64);
                updated.range_count = updated.range_count.saturating_add(1);
            }
        }
        updated.dirty = false;
        if Self::exceeds(&updated, self.limits) {
            let pruned = prune_locked(&root, self.limits);
            write_ledger(&root, &pruned.ledger);
            self.entries = pruned.entries;
            self.ledger = pruned.ledger;
        } else {
            write_ledger(&root, &updated);
            self.entries.insert(url.to_string(), entry);
            self.ledger = updated;
        }
        true
    }

    fn remove_range(&mut self, url: &str, range: &str) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some(_lease) = lock_cache(&root) else {
            return;
        };
        let ledger = self.reconcile(&root);
        let Some(mut entry) = read_entry_at(&root, url) else {
            return;
        };
        let Some(position) = entry.ranges.iter().position(|held| held.range == range) else {
            return;
        };
        let removed = entry.ranges.remove(position);
        let mut dirty = ledger;
        dirty.dirty = true;
        write_ledger(&root, &dirty);
        write_entry_at(&entry_directory(&root), &entry);
        let _ = std::fs::remove_file(range_location(&root, &removed.body));
        let mut updated = ledger;
        updated.range_bytes = updated.range_bytes.saturating_sub(removed.bytes);
        updated.range_count = updated.range_count.saturating_sub(1);
        updated.dirty = false;
        write_ledger(&root, &updated);
        self.entries.insert(url.to_string(), entry);
        self.ledger = updated;
    }

    fn forget_body(&mut self, url: &str) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some(_lease) = lock_cache(&root) else {
            return;
        };
        let ledger = self.reconcile(&root);
        let Some(mut entry) = read_entry_at(&root, url) else {
            return;
        };
        if entry.body.is_none() && entry.body_bytes.is_none() && entry.body_sha256.is_none() {
            return;
        }
        let bytes = entry.body_bytes.unwrap_or(0);
        let mut dirty = ledger;
        dirty.dirty = true;
        write_ledger(&root, &dirty);
        if let Some(name) = entry.body.take() {
            let _ = std::fs::remove_file(body_location(&root, &name));
        }
        entry.body_bytes = None;
        entry.body_sha256 = None;
        write_entry_at(&entry_directory(&root), &entry);
        let mut updated = ledger;
        updated.body_bytes = updated.body_bytes.saturating_sub(bytes);
        updated.dirty = false;
        write_ledger(&root, &updated);
        self.entries.insert(url.to_string(), entry);
        self.ledger = updated;
    }
}

pub fn clear_cache() -> std::io::Result<u64> {
    let Some(root) = cache_directory() else {
        return Ok(0);
    };
    if !root.exists() {
        return Ok(0);
    }
    let bytes = grana_file::bytes(&root)?;
    let _lease = grana_file::Lease::acquire_wait(&root.join(LOCK_FILE), LOCK_TIMEOUT)?;
    std::fs::remove_dir_all(&root)?;
    Ok(bytes)
}

static SHARED: OnceLock<Arc<Client>> = OnceLock::new();

pub struct Client {
    agent: Agent,
    cache: Mutex<HttpCache>,
}

enum Outcome<S, T> {
    Ready(T),
    Retry(Error, S, Option<Duration>),
    Refuse(Error),
}

enum Body {
    Complete,
    Truncated(Error),
    Refused(Error),
}

trait Store {
    fn held(&self) -> u64;

    fn expect(&mut self, total: u64);

    fn absorb(&mut self, bytes: &[u8]) -> Result<(), Error>;

    fn reset(&mut self) -> Result<(), Error>;
}

impl Store for Vec<u8> {
    fn held(&self) -> u64 {
        self.len() as u64
    }

    fn expect(&mut self, _total: u64) {}

    fn absorb(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.extend_from_slice(bytes);
        Ok(())
    }

    fn reset(&mut self) -> Result<(), Error> {
        self.clear();
        Ok(())
    }
}

struct Sink<'a> {
    file: File,
    path: &'a Path,
    url: &'a str,
    written: u64,
    total: u64,
    cancel: &'a Cancel,
    progress: &'a mut dyn FnMut(u64, u64),
}

impl Sink<'_> {
    fn failed(&self, detail: String) -> Error {
        Error::Transport {
            url: self.url.to_string(),
            detail,
        }
    }
}

impl Store for Sink<'_> {
    fn held(&self) -> u64 {
        self.written
    }

    fn expect(&mut self, total: u64) {
        self.total = total;
    }

    fn absorb(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if self.cancel.cancelled() {
            return Err(Error::Stopped {
                url: self.url.to_string(),
            });
        }
        let held = format!("`{}`", self.path.display());
        self.file
            .write_all(bytes)
            .map_err(|error| self.failed(format!("{held}: {error}")))?;
        self.written += bytes.len() as u64;
        (self.progress)(self.written, self.total);
        Ok(())
    }

    fn reset(&mut self) -> Result<(), Error> {
        let held = format!("`{}`", self.path.display());
        self.file
            .set_len(0)
            .and_then(|()| self.file.seek(SeekFrom::Start(0)).map(|_| ()))
            .map_err(|error| self.failed(format!("{held}: {error}")))?;
        self.written = 0;
        Ok(())
    }
}

impl Client {
    pub fn new() -> Self {
        Self::with_cache(cache_directory(), CacheLimits::default())
    }

    pub fn with_cache(root: Option<PathBuf>, limits: CacheLimits) -> Self {
        let config = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(RESPONSE_TIMEOUT))
            .timeout_recv_body(Some(BODY_TIMEOUT))
            .user_agent(AGENT)
            .build();
        Self {
            agent: Agent::new_with_config(config),
            cache: Mutex::new(HttpCache::load(root, limits)),
        }
    }

    pub fn shared() -> Arc<Self> {
        Arc::clone(SHARED.get_or_init(|| Arc::new(Self::new())))
    }

    fn cached(&self, url: &str) -> Option<Presence> {
        let mut cache = self.cache.lock_or_reset(|held| {
            let root = held.root.clone();
            let limits = held.limits;
            *held = HttpCache::scan(root, limits);
        });
        cache.presence(url)
    }

    fn cached_body(&self, url: &str) -> Option<(Presence, Validators)> {
        let mut cache = self.cache.lock_or_reset(|held| {
            let root = held.root.clone();
            let limits = held.limits;
            *held = HttpCache::scan(root, limits);
        });
        cache.cached_body(url)
    }

    fn load_body(&self, url: &str) -> Option<Vec<u8>> {
        let mut cache = self.cache.lock_or_reset(|held| {
            let root = held.root.clone();
            let limits = held.limits;
            *held = HttpCache::scan(root, limits);
        });
        cache.load_body(url)
    }

    fn cached_range(&self, url: &str, range: &str) -> Option<Validators> {
        let mut cache = self.cache.lock_or_reset(|held| {
            let root = held.root.clone();
            let limits = held.limits;
            *held = HttpCache::scan(root, limits);
        });
        cache.cached_range(url, range)
    }

    fn load_range(&self, url: &str, range: &str) -> Option<Vec<u8>> {
        let mut cache = self.cache.lock_or_reset(|held| {
            let root = held.root.clone();
            let limits = held.limits;
            *held = HttpCache::scan(root, limits);
        });
        cache.load_range(url, range)
    }

    fn store_range(&self, url: &str, range: &str, bytes: &[u8], validators: &Validators) {
        let mut cache = self.cache.lock_or_reset(|held| {
            let root = held.root.clone();
            let limits = held.limits;
            *held = HttpCache::scan(root, limits);
        });
        cache.store_range(url, range, bytes, validators);
    }

    fn forget_range(&self, url: &str, range: &str) {
        let mut cache = self.cache.lock_or_reset(|held| {
            let root = held.root.clone();
            let limits = held.limits;
            *held = HttpCache::scan(root, limits);
        });
        cache.remove_range(url, range);
    }

    fn store_body(&self, url: &str, bytes: &[u8], validators: &Validators) {
        let mut cache = self.cache.lock_or_reset(|held| {
            let root = held.root.clone();
            let limits = held.limits;
            *held = HttpCache::scan(root, limits);
        });
        cache.store_body(url, bytes, validators);
    }

    fn forget_body(&self, url: &str) {
        let mut cache = self.cache.lock_or_reset(|held| {
            let root = held.root.clone();
            let limits = held.limits;
            *held = HttpCache::scan(root, limits);
        });
        cache.forget_body(url);
    }

    fn remember(&self, url: &str, presence: &Presence) {
        let mut cache = self.cache.lock_or_reset(|held| {
            let root = held.root.clone();
            let limits = held.limits;
            *held = HttpCache::scan(root, limits);
        });
        cache.remember(url, presence);
    }

    pub fn get(&self, url: &str, span: Option<Span>) -> Result<Option<Fetch>, Error> {
        let range_key = span.map(Span::header);
        let cached = match (span, &range_key) {
            (None, _) => self.cached_body(url),
            (Some(_), Some(range)) => self.cached_range(url, range).map(|validators| {
                (
                    Presence::Object {
                        size: None,
                        etag: validators.etag.clone(),
                        last_modified: validators.last_modified.clone(),
                    },
                    validators,
                )
            }),
            (Some(_), None) => None,
        };
        let mut revalidated = false;
        let mut validators = cached
            .as_ref()
            .map(|(_, validators)| validators.clone())
            .unwrap_or_default();
        let fetched = attempt(Vec::new(), |held| {
            self.drain(
                Drain {
                    url,
                    wanted: span,
                    validators: &mut validators,
                    limit: Some(BODY_LIMIT),
                    revalidate: cached.as_ref().map(|(presence, _)| presence),
                    revalidated: &mut revalidated,
                },
                held,
            )
        })?;
        if revalidated {
            let body = match &range_key {
                Some(range) => self.load_range(url, range),
                None => self.load_body(url),
            };
            if let Some(bytes) = body {
                stats::hit_cache();
                return Ok(Some(Fetch {
                    resumed: bytes.len() as u64,
                    bytes,
                    etag: validators.etag,
                    last_modified: validators.last_modified,
                }));
            }
            match &range_key {
                Some(range) => self.forget_range(url, range),
                None => self.forget_body(url),
            }
            let mut validators = Validators::default();
            let mut revalidated = false;
            let fetched = attempt(Vec::new(), |held| {
                self.drain(
                    Drain {
                        url,
                        wanted: span,
                        validators: &mut validators,
                        limit: Some(BODY_LIMIT),
                        revalidate: None,
                        revalidated: &mut revalidated,
                    },
                    held,
                )
            })?;
            return Ok(fetched.map(|(bytes, resumed)| {
                self.store(url, &range_key, &bytes, &validators);
                Fetch {
                    bytes,
                    resumed,
                    etag: validators.etag,
                    last_modified: validators.last_modified,
                }
            }));
        }
        Ok(fetched.map(|(bytes, resumed)| {
            self.store(url, &range_key, &bytes, &validators);
            Fetch {
                bytes,
                resumed,
                etag: validators.etag,
                last_modified: validators.last_modified,
            }
        }))
    }

    fn store(&self, url: &str, range: &Option<String>, bytes: &[u8], validators: &Validators) {
        match range {
            Some(range) => {
                self.store_range(url, range, bytes, validators);
            }
            None => self.store_body(url, bytes, validators),
        }
    }

    pub fn probe(&self, url: &str) -> Result<Presence, Error> {
        let cached = self.cached(url);
        attempt((), |()| self.head(url, cached.as_ref()))
    }

    fn prepare(
        method: &str,
        location: &str,
        query: &[(&str, String)],
        extra: &[(&str, String)],
    ) -> Result<Prepared, Error> {
        if location.starts_with("s3://") {
            let (bucket, key) = s3::parse_location(location)?;
            let config = s3::configured();
            if !config.ready() {
                return Err(Error::S3 {
                    detail: "the s3 storage needs an endpoint, region and credentials; run `grana config s3 set`"
                        .to_string(),
                });
            }
            let signed = s3::signed(&config, method, &bucket, &key, query, extra)?;
            return Ok(Prepared {
                url: signed.url,
                headers: signed.headers,
            });
        }
        Ok(Prepared {
            url: location.to_string(),
            headers: Vec::new(),
        })
    }

    pub fn list_children(&self, location: &str) -> Result<Vec<String>, Error> {
        let (bucket, key) = s3::parse_location(location)?;
        let prefix = if key.is_empty() {
            String::new()
        } else {
            format!("{}/", key.trim_end_matches('/'))
        };
        let mut names = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..10_000 {
            let page = self.list_page(location, &bucket, &prefix, Some("/"), token.as_deref())?;
            for object in page.objects {
                if let Some(name) = object.key.strip_prefix(&prefix)
                    && !name.is_empty()
                {
                    names.push(name.to_string());
                }
            }
            for common in page.prefixes {
                if let Some(name) = common.strip_prefix(&prefix)
                    && !name.is_empty()
                {
                    names.push(name.trim_end_matches('/').to_string());
                }
            }
            if !page.truncated {
                break;
            }
            token = page.token;
            if token.is_none() {
                break;
            }
        }
        names.sort();
        names.dedup();
        Ok(names)
    }

    pub fn list_objects(&self, location: &str) -> Result<Vec<Listed>, Error> {
        let (bucket, key) = s3::parse_location(location)?;
        let prefix = if key.is_empty() {
            String::new()
        } else {
            format!("{}/", key.trim_end_matches('/'))
        };
        let mut objects = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..100_000 {
            let page = self.list_page(location, &bucket, &prefix, None, token.as_deref())?;
            objects.extend(page.objects);
            if !page.truncated {
                break;
            }
            token = page.token;
            if token.is_none() {
                break;
            }
        }
        Ok(objects)
    }

    fn list_page(
        &self,
        location: &str,
        bucket: &str,
        prefix: &str,
        delimiter: Option<&str>,
        token: Option<&str>,
    ) -> Result<ListedPage, Error> {
        let config = s3::configured();
        if !config.ready() {
            return Err(Error::S3 {
                detail: "the s3 storage needs an endpoint, region and credentials; run `grana config s3 set`"
                    .to_string(),
            });
        }
        let mut query = vec![
            ("list-type", "2".to_string()),
            ("prefix", prefix.to_string()),
        ];
        if let Some(delimiter) = delimiter {
            query.push(("delimiter", delimiter.to_string()));
        }
        if let Some(token) = token {
            query.push(("continuation-token", token.to_string()));
        }
        let mut last = None;
        for round in 0..ATTEMPTS {
            let signed = s3::signed(&config, "GET", bucket, "", &query, &[])?;
            let mut request = self
                .agent
                .get(&signed.url)
                .header("Accept-Encoding", "identity");
            for (name, value) in &signed.headers {
                request = request.header(name.as_str(), value.as_str());
            }
            let mut wait = None;
            stats::request();
            match request.call() {
                Ok(mut response) => {
                    let status = response.status().as_u16();
                    if retryable(status) {
                        wait = retry_after(&response);
                        last = Some(Error::Status {
                            url: location.to_string(),
                            status,
                        });
                    } else if !(200..300).contains(&status) {
                        return Err(Error::Status {
                            url: location.to_string(),
                            status,
                        });
                    } else {
                        let bytes = read_all(&mut response, &format!("s3://{bucket}/{prefix}"))?;
                        return parse_listing(&format!("s3://{bucket}/{prefix}"), &bytes);
                    }
                }
                Err(error) => {
                    last = Some(Error::Transport {
                        url: location.to_string(),
                        detail: error.to_string(),
                    });
                }
            }
            if round + 1 < ATTEMPTS {
                sleep(wait.unwrap_or(BACKOFF * (1u32 << round)));
            }
        }
        Err(last.unwrap_or_else(|| Error::S3 {
            detail: "the listing ended without a response".to_string(),
        }))
    }

    pub fn download(
        &self,
        url: &str,
        path: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<u64, Error> {
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)
            .map_err(|error| Error::Transport {
                url: url.to_string(),
                detail: format!("`{}`: {error}", path.display()),
            })?;
        let sink = Sink {
            file,
            path,
            url,
            written: 0,
            total: 0,
            cancel,
            progress,
        };
        let mut validators = Validators::default();
        let mut revalidated = false;
        let Some((sink, _)) = attempt(sink, |sink| {
            self.drain(
                Drain {
                    url,
                    wanted: None,
                    validators: &mut validators,
                    limit: None,
                    revalidate: None,
                    revalidated: &mut revalidated,
                },
                sink,
            )
        })?
        else {
            return Err(Error::Status {
                url: url.to_string(),
                status: 404,
            });
        };
        Ok(sink.written)
    }

    fn drain<S: Store>(&self, request: Drain<'_>, mut store: S) -> Outcome<S, Option<(S, u64)>> {
        let Drain {
            url,
            wanted,
            validators,
            limit,
            revalidate,
            revalidated,
        } = request;
        let base = store.held();
        if let Some(length) = wanted.and_then(Span::length)
            && base >= length
        {
            return Outcome::Ready(Some((store, base)));
        }
        let resume = wanted.is_none() && base > 0;
        let span = match wanted {
            Some(span) => Some(span.advance(base)),
            None if resume => Some(Span::From(base)),
            None => None,
        };
        let extra = span
            .map(|span| vec![("range", span.header())])
            .unwrap_or_default();
        let prepared = match Self::prepare("GET", url, &[], &extra) {
            Ok(prepared) => prepared,
            Err(error) => return Outcome::Refuse(error),
        };
        let mut request = self.agent.get(&prepared.url);
        for (name, value) in &prepared.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        if !url.starts_with("s3://")
            && let Some(span) = span
        {
            request = request.header("Range", span.header());
        }
        if span.is_some() || url.starts_with("s3://") {
            request = request.header("Accept-Encoding", "identity");
        }
        if base > 0
            && let Some(if_range) = validators.header()
        {
            request = request.header("If-Range", if_range);
        }
        if let Some(presence) = revalidate {
            request = conditional(request, Some(presence));
        }
        stats::request();
        let mut response = match request.call() {
            Ok(response) => response,
            Err(error) => return classify(url, error, store),
        };
        let status = response.status().as_u16();
        if matches!(status, 404 | 410) {
            return Outcome::Ready(None);
        }
        if status == 304 {
            let Some(Presence::Object {
                etag,
                last_modified,
                ..
            }) = revalidate
            else {
                return Outcome::Refuse(status_error(url, status));
            };
            *validators = Validators {
                etag: etag.clone(),
                last_modified: last_modified.clone(),
            };
            *revalidated = true;
            return Outcome::Ready(Some((store, base)));
        }
        if status == 412 && span.is_some() {
            return changed(url, wanted, store);
        }
        if retryable(status) {
            return Outcome::Retry(status_error(url, status), store, retry_after(&response));
        }
        if !(200..300).contains(&status) {
            return Outcome::Refuse(status_error(url, status));
        }
        let (span, base) = match (span, status) {
            (Some(_), 206) => (span, base),
            (Some(_), _) if wanted.is_some() => {
                return Outcome::Refuse(Error::Range {
                    url: url.to_string(),
                    detail: "the server answered the byte range with a whole response".to_string(),
                });
            }
            (Some(_), _) => match store.reset() {
                Ok(()) => (None, 0),
                Err(error) => return Outcome::Refuse(error),
            },
            (None, _) => (None, base),
        };
        let seen = Validators {
            etag: header(&response, "etag"),
            last_modified: header(&response, "last-modified"),
        };
        if base > 0 && seen.header().is_some() && !validators.matches(&seen) {
            return changed(url, wanted, store);
        }
        if seen.header().is_some() {
            *validators = seen.clone();
        }
        let want = match span {
            Some(span) => match expected(url, &response, span) {
                Ok(length) => Some(length),
                Err(error) => return Outcome::Refuse(error),
            },
            None => header(&response, "content-length").and_then(|value| value.parse().ok()),
        };
        if let Some(want) = want {
            store.expect(base.saturating_add(want));
        }
        let observed_size = if status == 206 {
            range_of(&response).and_then(|range| range.total)
        } else {
            header(&response, "content-length").and_then(|value| value.parse().ok())
        };
        let observed_etag = seen.etag.clone();
        let observed_last_modified = seen.last_modified.clone();
        match read(&mut response, url, want, &mut store, limit) {
            Body::Complete => {
                let size = observed_size.or_else(|| (status != 206).then(|| store.held()));
                self.remember(
                    url,
                    &Presence::Object {
                        size,
                        etag: observed_etag,
                        last_modified: observed_last_modified,
                    },
                );
                Outcome::Ready(Some((store, base)))
            }
            Body::Truncated(error) => Outcome::Retry(error, store, None),
            Body::Refused(error) => Outcome::Refuse(error),
        }
    }

    fn head(&self, url: &str, cached: Option<&Presence>) -> Outcome<(), Presence> {
        let prepared = match Self::prepare("HEAD", url, &[], &[]) {
            Ok(prepared) => prepared,
            Err(error) => return Outcome::Refuse(error),
        };
        let mut request = self.agent.head(&prepared.url);
        for (name, value) in &prepared.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        request = conditional(request, cached);
        stats::request();
        let response = match request.call() {
            Ok(response) => response,
            Err(error) => return classify(url, error, ()),
        };
        let status = response.status().as_u16();
        if status == 304 {
            return match cached {
                Some(presence) => {
                    stats::hit_cache();
                    Outcome::Ready(presence.clone())
                }
                None => Outcome::Refuse(status_error(url, status)),
            };
        }
        if matches!(status, 404 | 410) {
            self.remember(url, &Presence::Missing);
            return Outcome::Ready(Presence::Missing);
        }
        if retryable(status) {
            return Outcome::Retry(status_error(url, status), (), retry_after(&response));
        }
        if matches!(status, 403 | 405 | 501) {
            return self.head_ranged(url, cached);
        }
        if !(200..300).contains(&status) {
            return Outcome::Refuse(status_error(url, status));
        }
        let size = header(&response, "content-length").and_then(|value| value.parse().ok());
        let presence = presence(&response, size);
        self.remember(url, &presence);
        Outcome::Ready(presence)
    }

    fn head_ranged(&self, url: &str, cached: Option<&Presence>) -> Outcome<(), Presence> {
        let range = Span::Between(0, 0).header();
        let extra = [("range", range.clone())];
        let prepared = match Self::prepare("GET", url, &[], &extra) {
            Ok(prepared) => prepared,
            Err(error) => return Outcome::Refuse(error),
        };
        let mut request = self
            .agent
            .get(&prepared.url)
            .header("Accept-Encoding", "identity");
        for (name, value) in &prepared.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        if !url.starts_with("s3://") {
            request = request.header("Range", &range);
        }
        request = conditional(request, cached);
        stats::request();
        let response = match request.call() {
            Ok(response) => response,
            Err(error) => return classify(url, error, ()),
        };
        let status = response.status().as_u16();
        if status == 304 {
            return match cached {
                Some(presence) => {
                    stats::hit_cache();
                    Outcome::Ready(presence.clone())
                }
                None => Outcome::Refuse(status_error(url, status)),
            };
        }
        if matches!(status, 404 | 410) {
            self.remember(url, &Presence::Missing);
            return Outcome::Ready(Presence::Missing);
        }
        if retryable(status) {
            return Outcome::Retry(status_error(url, status), (), retry_after(&response));
        }
        if !(200..300).contains(&status) {
            return Outcome::Refuse(status_error(url, status));
        }
        let size = match status {
            206 => range_of(&response).and_then(|range| range.total),
            _ => header(&response, "content-length").and_then(|value| value.parse().ok()),
        };
        let presence = presence(&response, size);
        self.remember(url, &presence);
        Outcome::Ready(presence)
    }
}

fn conditional<B>(
    mut request: ureq::RequestBuilder<B>,
    cached: Option<&Presence>,
) -> ureq::RequestBuilder<B> {
    let Some(Presence::Object {
        etag,
        last_modified,
        ..
    }) = cached
    else {
        return request;
    };
    if let Some(etag) = etag {
        request = request.header("If-None-Match", etag.as_str());
    } else if let Some(last_modified) = last_modified {
        request = request.header("If-Modified-Since", last_modified.as_str());
    }
    request
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Presence {
    pub fn size(&self) -> Option<u64> {
        match self {
            Self::Missing => None,
            Self::Object { size, .. } => *size,
        }
    }
}

fn changed<S: Store>(
    url: &str,
    wanted: Option<Span>,
    mut store: S,
) -> Outcome<S, Option<(S, u64)>> {
    let error = Error::Range {
        url: url.to_string(),
        detail: "the source changed while a partial read was in flight".to_string(),
    };
    match wanted {
        Some(_) => Outcome::Refuse(error),
        None => match store.reset() {
            Ok(()) => Outcome::Retry(error, store, None),
            Err(reset) => Outcome::Refuse(reset),
        },
    }
}

fn attempt<S, T>(seed: S, mut call: impl FnMut(S) -> Outcome<S, T>) -> Result<T, Error> {
    let mut held = seed;
    for round in 0..ATTEMPTS {
        match call(held) {
            Outcome::Ready(value) => return Ok(value),
            Outcome::Refuse(error) => return Err(error),
            Outcome::Retry(error, retained, wait) => {
                if round + 1 == ATTEMPTS {
                    return Err(error);
                }
                stats::retry();
                held = retained;
                sleep(
                    wait.unwrap_or(BACKOFF * (1u32 << round))
                        .min(MAX_RETRY_AFTER),
                );
            }
        }
    }
    unreachable!("the retry loop returns on its final round")
}

fn classify<S, T>(url: &str, error: ureq::Error, held: S) -> Outcome<S, T> {
    if matches!(error, ureq::Error::StatusCode(_)) {
        return Outcome::Refuse(Error::Transport {
            url: url.to_string(),
            detail: error.to_string(),
        });
    }
    Outcome::Retry(
        Error::Transport {
            url: url.to_string(),
            detail: error.to_string(),
        },
        held,
        None,
    )
}

fn retry_after(response: &ureq::http::Response<ureq::Body>) -> Option<Duration> {
    header(response, "retry-after").and_then(|value| parse_retry_after(&value))
}

fn parse_retry_after(value: &str) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER));
    }
    let normalized = value
        .strip_suffix(" GMT")
        .map_or_else(|| value.to_string(), |head| format!("{head} +0000"));
    let target =
        time::PrimitiveDateTime::parse(&normalized, &time::format_description::well_known::Rfc2822)
            .ok()?
            .assume_utc();
    let seconds = (target - time::OffsetDateTime::now_utc())
        .whole_seconds()
        .max(0) as u64;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

fn status_error(url: &str, status: u16) -> Error {
    Error::Status {
        url: url.to_string(),
        status,
    }
}

fn presence(response: &ureq::http::Response<ureq::Body>, size: Option<u64>) -> Presence {
    Presence::Object {
        size,
        etag: header(response, "etag"),
        last_modified: header(response, "last-modified"),
    }
}

fn expected(
    url: &str,
    response: &ureq::http::Response<ureq::Body>,
    span: Span,
) -> Result<u64, Error> {
    let range = range_of(response).ok_or_else(|| Error::Range {
        url: url.to_string(),
        detail: "the partial response carries no usable content-range".to_string(),
    })?;
    if range.start != span.start() {
        return Err(Error::Range {
            url: url.to_string(),
            detail: format!(
                "the server answered the byte range {}-{} instead of one starting at {}",
                range.start,
                range.end,
                span.start()
            ),
        });
    }
    let awaited = span
        .length()
        .or_else(|| range.total.map(|total| total.saturating_sub(span.start())));
    let sent = range.end - range.start + 1;
    if let Some(awaited) = awaited
        && sent != awaited
    {
        return Err(Error::Range {
            url: url.to_string(),
            detail: format!("the server answered {sent} of the requested {awaited} bytes"),
        });
    }
    Ok(sent)
}

fn read<S: Store>(
    response: &mut ureq::http::Response<ureq::Body>,
    url: &str,
    want: Option<u64>,
    store: &mut S,
    limit: Option<u64>,
) -> Body {
    let already = store.held();
    let exceeds = limit.is_some_and(|limit| {
        already > limit
            || want.is_some_and(|want| already.checked_add(want).is_none_or(|end| end > limit))
    });
    if exceeds {
        return Body::Refused(Error::Size {
            url: url.to_string(),
        });
    }
    let guard = match (limit, want) {
        (_, Some(want)) => want.saturating_add(1),
        (Some(limit), None) => limit.saturating_sub(already).saturating_add(1),
        (None, None) => u64::MAX,
    };
    let mut reader = response.body_mut().with_config().limit(guard).reader();
    let mut buffer = [0u8; CHUNK];
    let mut gained: u64 = 0;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                gained += count as u64;
                if want.is_some_and(|want| gained > want) {
                    return Body::Refused(Error::Range {
                        url: url.to_string(),
                        detail: "the server sent more bytes than its declared range".to_string(),
                    });
                }
                if let Err(error) = store.absorb(&buffer[..count]) {
                    return Body::Refused(error);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Body::Truncated(transport(url, error.into())),
        }
    }
    match want {
        Some(want) if gained != want => Body::Truncated(Error::Range {
            url: url.to_string(),
            detail: format!("the server sent {gained} of the {want} bytes still awaited"),
        }),
        _ if limit.is_some_and(|limit| store.held() > limit) => Body::Refused(Error::Size {
            url: url.to_string(),
        }),
        _ => Body::Complete,
    }
}

#[derive(Clone, Copy, Debug)]
struct Range {
    start: u64,
    end: u64,
    total: Option<u64>,
}

fn range_of(response: &ureq::http::Response<ureq::Body>) -> Option<Range> {
    let value = header(response, "content-range")?;
    let rest = value.trim().strip_prefix("bytes")?.trim_start();
    let (span, total) = rest.split_once('/')?;
    let (start, end) = span.split_once('-')?;
    let start = start.trim().parse().ok()?;
    let end = end.trim().parse().ok()?;
    if end < start {
        return None;
    }
    let total = match total.trim() {
        "*" => None,
        total => Some(total.parse().ok()?),
    };
    Some(Range { start, end, total })
}

fn retryable(status: u16) -> bool {
    matches!(status, 408 | 425 | 429 | 500..=599)
}

fn transport(url: &str, error: ureq::Error) -> Error {
    match error {
        ureq::Error::BodyExceedsLimit(_) => Error::Size {
            url: url.to_string(),
        },
        error => Error::Transport {
            url: url.to_string(),
            detail: error.to_string(),
        },
    }
}

fn header(response: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

fn read_all(response: &mut ureq::http::Response<ureq::Body>, url: &str) -> Result<Vec<u8>, Error> {
    const LIST_LIMIT: u64 = 64 << 20;
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(LIST_LIMIT + 1)
        .reader();
    let mut buffer = [0u8; CHUNK];
    let mut bytes = Vec::new();
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                bytes.extend_from_slice(&buffer[..count]);
                if bytes.len() as u64 > LIST_LIMIT {
                    return Err(Error::Size {
                        url: url.to_string(),
                    });
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(Error::Transport {
                    url: url.to_string(),
                    detail: error.to_string(),
                });
            }
        }
    }
    Ok(bytes)
}

fn parse_listing(url: &str, bytes: &[u8]) -> Result<ListedPage, Error> {
    let mut reader = Reader::from_reader(bytes);
    let mut buffer = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut value = String::new();
    let mut page = ListedPage::default();
    let mut current: Option<Listed> = None;
    let mut common = String::new();
    loop {
        let event = reader
            .read_event_into(&mut buffer)
            .map_err(|error| Error::Listing {
                url: url.to_string(),
                detail: error.to_string(),
            })?;
        match event {
            XmlEvent::Start(start) => {
                value.clear();
                stack.push(local_name(start.name().as_ref()));
            }
            XmlEvent::Text(text) => {
                value.push_str(&xml_text(&String::from_utf8_lossy(text.as_ref())));
            }
            XmlEvent::CData(text) => {
                value.push_str(&String::from_utf8_lossy(text.as_ref()));
            }
            XmlEvent::End(_) => {
                let name = stack.pop().unwrap_or_default();
                let trimmed = value.trim().to_string();
                match name.as_str() {
                    "Contents" => {
                        if let Some(object) = current.take() {
                            page.objects.push(object);
                        }
                    }
                    "CommonPrefixes" => {
                        if !common.is_empty() {
                            page.prefixes.push(std::mem::take(&mut common));
                        }
                    }
                    "Key" if stack.iter().any(|held| held == "Contents") => {
                        current
                            .get_or_insert_with(|| Listed {
                                key: String::new(),
                                size: 0,
                                etag: None,
                            })
                            .key = trimmed;
                    }
                    "Size" if stack.iter().any(|held| held == "Contents") => {
                        let size = trimmed.parse::<u64>().map_err(|_| Error::Listing {
                            url: url.to_string(),
                            detail: format!("the object size `{trimmed}` is not a number"),
                        })?;
                        if let Some(object) = current.as_mut() {
                            object.size = size;
                        }
                    }
                    "ETag" if stack.iter().any(|held| held == "Contents") => {
                        if let Some(object) = current.as_mut() {
                            object.etag = Some(trimmed);
                        }
                    }
                    "Prefix" if stack.iter().any(|held| held == "CommonPrefixes") => {
                        common = trimmed;
                    }
                    "IsTruncated" => page.truncated = trimmed.eq_ignore_ascii_case("true"),
                    "NextContinuationToken" => {
                        page.token = (!trimmed.is_empty()).then_some(trimmed);
                    }
                    _ => {}
                }
                value.clear();
            }
            XmlEvent::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(page)
}

fn local_name(bytes: &[u8]) -> String {
    let name = String::from_utf8_lossy(bytes);
    name.rsplit(':').next().unwrap_or(&name).to_string()
}

fn xml_text(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn parse_range(range: Option<&str>) -> Option<(usize, usize)> {
        let rest = range?.strip_prefix("bytes=")?;
        let (start, end) = rest.split_once('-')?;
        Some((start.parse().ok()?, end.parse().ok()?))
    }

    fn serve_object() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let body = (0..2048u32)
                .map(|value| (value % 251) as u8)
                .collect::<Vec<_>>();
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while let Ok(read) = stream.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                    if request.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&request);
                let mut lines = text.lines();
                let first = lines.next().unwrap_or("");
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");
                let mut range = None;
                let mut conditional = false;
                for line in lines {
                    let Some((name, value)) = line.split_once(':') else {
                        continue;
                    };
                    let name = name.trim().to_ascii_lowercase();
                    let value = value.trim();
                    if name == "range" {
                        range = Some(value.to_string());
                    }
                    if name == "if-none-match" && value == "\"v1\"" {
                        conditional = true;
                    }
                }
                let response = if path != "/object" {
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_vec()
                } else if conditional && range.is_some() {
                    b"HTTP/1.1 304 Not Modified\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n"
                        .to_vec()
                } else if let Some((start, end)) = parse_range(range.as_deref()) {
                    if end >= body.len() || start > end {
                        b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec()
                    } else {
                        let slice = &body[start..=end];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
                            slice.len(),
                            body.len()
                        );
                        let mut out = head.into_bytes();
                        if method != "HEAD" {
                            out.extend_from_slice(slice);
                        }
                        out
                    }
                } else {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let mut out = head.into_bytes();
                    if method != "HEAD" {
                        out.extend_from_slice(&body);
                    }
                    out
                };
                let _ = stream.write_all(&response);
            }
        });
        format!("http://{address}/object")
    }

    #[test]
    fn range_body_cache_reuses_on_304_across_clients() {
        let root =
            std::env::temp_dir().join(format!("grana-net-range-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        TEST_CACHE.set(root.clone()).unwrap();
        let url = serve_object();
        let first = Client::new();
        let fetched = first
            .get(&url, Some(Span::Between(0, 1023)))
            .unwrap()
            .unwrap();
        assert_eq!(fetched.bytes.len(), 1024);
        assert_eq!(fetched.resumed, 0);
        let cache = root.join(CACHE_DIR);
        assert!(cache.join(ENTRY_DIR).is_dir());
        assert!(cache.join(RANGE_DIR).is_dir());
        let second = Client::new();
        let full = second.get(&url, None).unwrap().unwrap();
        assert_eq!(full.bytes.len(), 2048);
        let third = Client::new();
        let resumed = third
            .get(&url, Some(Span::Between(0, 1023)))
            .unwrap()
            .unwrap();
        assert_eq!(resumed.bytes, fetched.bytes);
        assert_eq!(resumed.resumed, 1024);
        let body = third.get(&url, None).unwrap().unwrap();
        assert_eq!(body.bytes, full.bytes);
        assert!(cache.join(BODY_DIR).is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    const BUDGET_OBJECT: usize = 3000;
    const BUDGET_LIMIT: u64 = 4096;

    fn serve_budget_objects() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let body = (0..BUDGET_OBJECT)
                .map(|value| (value % 251) as u8)
                .collect::<Vec<_>>();
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while let Ok(read) = stream.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                    if request.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&request);
                let mut lines = text.lines();
                let first = lines.next().unwrap_or("");
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");
                let mut range = None;
                let mut conditional = false;
                for line in lines {
                    let Some((name, value)) = line.split_once(':') else {
                        continue;
                    };
                    let name = name.trim().to_ascii_lowercase();
                    let value = value.trim();
                    if name == "range" {
                        range = Some(value.to_string());
                    }
                    if name == "if-none-match" && value == "\"v1\"" {
                        conditional = true;
                    }
                }
                let response = if !matches!(path, "/a" | "/b" | "/c") {
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_vec()
                } else if conditional && range.is_some() {
                    b"HTTP/1.1 304 Not Modified\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n"
                        .to_vec()
                } else if let Some((start, end)) = parse_range(range.as_deref()) {
                    if end >= body.len() || start > end {
                        b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec()
                    } else {
                        let slice = &body[start..=end];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
                            slice.len(),
                            body.len()
                        );
                        let mut out = head.into_bytes();
                        if method != "HEAD" {
                            out.extend_from_slice(slice);
                        }
                        out
                    }
                } else {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let mut out = head.into_bytes();
                    if method != "HEAD" {
                        out.extend_from_slice(&body);
                    }
                    out
                };
                let _ = stream.write_all(&response);
            }
        });
        format!("http://{address}")
    }

    #[test]
    #[ignore = "spawned by the cross-process budget test"]
    fn budget_worker() {
        let Ok(root) = std::env::var("GRANA_TEST_CACHE_ROOT") else {
            return;
        };
        let url = std::env::var("GRANA_TEST_CACHE_URL").unwrap();
        let kind = std::env::var("GRANA_TEST_CACHE_KIND").unwrap();
        let limits = CacheLimits {
            entries: 64,
            body_bytes: BUDGET_LIMIT,
            range_bytes: BUDGET_LIMIT,
            range_count: 64,
        };
        let client = Client::with_cache(Some(PathBuf::from(root)), limits);
        let fetched = match kind.as_str() {
            "body" => client.get(&url, None),
            "range" => client.get(&url, Some(Span::Between(0, BUDGET_OBJECT as u64 - 1))),
            other => panic!("unknown cache kind {other}"),
        }
        .unwrap()
        .unwrap();
        assert_eq!(fetched.bytes.len(), BUDGET_OBJECT);
    }

    fn spawn_budget_workers(base: &str, root: &Path, kind: &str) {
        let executable = std::env::current_exe().unwrap();
        let mut children = Vec::new();
        for name in ["a", "b", "c"] {
            let child = std::process::Command::new(&executable)
                .args([
                    "--exact",
                    "client::tests::budget_worker",
                    "--ignored",
                    "--nocapture",
                ])
                .env("GRANA_TEST_CACHE_ROOT", root)
                .env("GRANA_TEST_CACHE_URL", format!("{base}/{name}"))
                .env("GRANA_TEST_CACHE_KIND", kind)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            children.push(child);
        }
        for child in children {
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "a budget worker failed: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    fn directory_bytes(directory: &Path) -> u64 {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return 0;
        };
        entries
            .flatten()
            .filter(|entry| {
                !entry.file_name().to_string_lossy().starts_with('.')
                    && entry.metadata().is_ok_and(|metadata| metadata.is_file())
            })
            .filter_map(|entry| entry.metadata().ok())
            .map(|metadata| metadata.len())
            .sum()
    }

    fn serve_retry() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut attempts = 0u32;
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while let Ok(read) = stream.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                    if request.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                attempts += 1;
                let response = if attempts == 1 {
                    b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                } else {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nETag: \"v1\"\r\nConnection: close\r\n\r\nok".to_vec()
                };
                let _ = stream.write_all(&response);
            }
        });
        format!("http://{address}/retry")
    }

    #[test]
    fn retry_after_accepts_seconds_and_http_dates() {
        assert_eq!(parse_retry_after("2"), Some(Duration::from_secs(2)));
        assert_eq!(parse_retry_after("999"), Some(MAX_RETRY_AFTER));
        assert_eq!(
            parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT"),
            Some(Duration::ZERO)
        );
        assert_eq!(parse_retry_after("garbage"), None);
    }

    #[test]
    fn retry_after_header_controls_backoff() {
        let root = std::env::temp_dir().join(format!(
            "grana-net-retry-after-{}-{}",
            std::process::id(),
            now()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let client = Client::with_cache(Some(root.clone()), CacheLimits::default());
        let url = serve_retry();
        let started = std::time::Instant::now();
        let fetched = client.get(&url, None).unwrap().unwrap();
        assert_eq!(fetched.bytes, b"ok");
        assert!(
            started.elapsed() >= Duration::from_millis(900),
            "the client did not wait for Retry-After"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cross_process_cache_respects_the_shared_budget() {
        let base = serve_budget_objects();
        for (kind, directory) in [("body", BODY_DIR), ("range", RANGE_DIR)] {
            let root = std::env::temp_dir().join(format!(
                "grana-net-budget-{kind}-{}-{}",
                std::process::id(),
                now()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            spawn_budget_workers(&base, &root, kind);
            let held = directory_bytes(&root.join(directory));
            assert!(held > 0, "the {kind} cache evicted every entry");
            assert!(
                held <= BUDGET_LIMIT,
                "the {kind} cache holds {held} bytes for a {BUDGET_LIMIT} byte budget"
            );
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}
