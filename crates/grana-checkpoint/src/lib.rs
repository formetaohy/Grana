use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

const MANIFEST: &str = "checkpoint.toml";
const LEDGER: &str = "ledger.toml";
const VERSION: u32 = 1;
const LEDGER_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("failed to prepare the checkpoint {}: {detail}", path.display())]
    Prepare { path: PathBuf, detail: String },
    #[error("failed to read {path}: {detail}")]
    Read { path: PathBuf, detail: String },
    #[error("failed to write the checkpoint {path}: {detail}")]
    Write { path: PathBuf, detail: String },
    #[error("the checkpoint path `{path}` lies outside the checkpoint root {}", root.display())]
    Outside { path: String, root: PathBuf },
    #[error("the checkpoint block {index} does not follow the previous block")]
    Order { index: usize },
    #[error("the checkpoint already records {key}")]
    Duplicate { key: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    saved: usize,
    damaged: usize,
    orphans: usize,
    stale: bool,
    last: Option<usize>,
}

impl Report {
    pub fn saved(&self) -> usize {
        self.saved
    }

    pub fn damaged(&self) -> usize {
        self.damaged
    }

    pub fn orphans(&self) -> usize {
        self.orphans
    }

    pub fn stale(&self) -> bool {
        self.stale
    }

    pub fn last_index(&self) -> Option<usize> {
        self.last
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    fingerprint: String,
    #[serde(default, rename = "block")]
    blocks: Vec<Block>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    index: usize,
    #[serde(default)]
    value: Option<String>,
    #[serde(default, rename = "file")]
    files: Vec<BlockFile>,
}

impl Block {
    pub fn index(&self) -> usize {
        self.index
    }

    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    pub fn files(&self) -> &[BlockFile] {
        &self.files
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockFile {
    path: String,
    bytes: u64,
    sha256: String,
}

impl BlockFile {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

pub struct Checkpoint {
    directory: PathBuf,
    root: PathBuf,
    fingerprint: String,
    blocks: Vec<Block>,
    report: Report,
}

impl Checkpoint {
    pub fn open(
        directory: &Path,
        root: &Path,
        fingerprint: &str,
        resume: bool,
    ) -> Result<Self, Error> {
        assert!(
            !fingerprint.is_empty(),
            "a checkpoint names the fingerprint it stores"
        );
        let manifest_path = directory.join(MANIFEST);
        let _ = grana_file::recover_inside(directory);
        let mut report = Report::default();
        if !resume {
            if let Some(old) = read_manifest(&manifest_path) {
                remove_recorded(root, &old.blocks);
                report.stale = true;
            }
            clear_directory(directory)?;
            let checkpoint = Self {
                directory: directory.to_path_buf(),
                root: root.to_path_buf(),
                fingerprint: fingerprint.to_string(),
                blocks: Vec::new(),
                report,
            };
            checkpoint.write()?;
            return Ok(checkpoint);
        }
        if !directory.exists() {
            create_directory(directory)?;
            let checkpoint = Self {
                directory: directory.to_path_buf(),
                root: root.to_path_buf(),
                fingerprint: fingerprint.to_string(),
                blocks: Vec::new(),
                report,
            };
            checkpoint.write()?;
            return Ok(checkpoint);
        }
        if !manifest_path.is_file() {
            let orphans = clean_directory(directory, &[])?;
            report.orphans = orphans;
            report.stale = orphans > 0;
            let checkpoint = Self {
                directory: directory.to_path_buf(),
                root: root.to_path_buf(),
                fingerprint: fingerprint.to_string(),
                blocks: Vec::new(),
                report,
            };
            checkpoint.write()?;
            return Ok(checkpoint);
        }
        let parsed = read_manifest(&manifest_path);
        let Some(manifest) = parsed.filter(|held| held.version == VERSION) else {
            report.stale = true;
            clear_directory(directory)?;
            let checkpoint = Self {
                directory: directory.to_path_buf(),
                root: root.to_path_buf(),
                fingerprint: fingerprint.to_string(),
                blocks: Vec::new(),
                report,
            };
            checkpoint.write()?;
            return Ok(checkpoint);
        };
        if manifest.fingerprint != fingerprint {
            report.stale = true;
            remove_recorded(root, &manifest.blocks);
            clear_directory(directory)?;
            let checkpoint = Self {
                directory: directory.to_path_buf(),
                root: root.to_path_buf(),
                fingerprint: fingerprint.to_string(),
                blocks: Vec::new(),
                report,
            };
            checkpoint.write()?;
            return Ok(checkpoint);
        }
        let mut ordered = manifest.blocks;
        ordered.sort_by_key(|block| block.index);
        let mut kept = Vec::new();
        let mut dropped = Vec::new();
        let mut broken = false;
        let mut expected: Option<usize> = None;
        for block in ordered {
            let contiguous = match expected {
                None => true,
                Some(next) => block.index == next,
            };
            if broken || !contiguous || !verified(root, &block) {
                dropped.push(block);
                broken = true;
                continue;
            }
            expected = Some(block.index + 1);
            kept.push(block);
        }
        report.damaged = dropped.len();
        remove_recorded(root, &dropped);
        let keep = kept_paths(
            root,
            directory,
            kept.iter().flat_map(|block| block.files.iter()),
        );
        report.orphans = clean_directory(directory, &keep)?;
        report.saved = kept.len();
        report.last = kept.last().map(Block::index);
        let checkpoint = Self {
            directory: directory.to_path_buf(),
            root: root.to_path_buf(),
            fingerprint: manifest.fingerprint,
            blocks: kept,
            report,
        };
        checkpoint.write()?;
        Ok(checkpoint)
    }

    pub fn report(&self) -> &Report {
        &self.report
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn value(&self, index: usize) -> Option<&str> {
        self.blocks
            .iter()
            .find(|block| block.index == index)
            .and_then(Block::value)
    }

    pub fn last_index(&self) -> Option<usize> {
        self.blocks.last().map(Block::index)
    }

    pub fn record(
        &mut self,
        index: usize,
        value: Option<&str>,
        files: &[PathBuf],
    ) -> Result<(), Error> {
        if let Some(last) = self.blocks.last()
            && index <= last.index
        {
            return Err(Error::Order { index });
        }
        let mut records = Vec::with_capacity(files.len());
        for file in files {
            let relative = relative(&self.root, file)?;
            let metadata = std::fs::metadata(file).map_err(|error| Error::Read {
                path: file.clone(),
                detail: error.to_string(),
            })?;
            let digest = grana_file::sha256(file).map_err(|error| Error::Read {
                path: file.clone(),
                detail: error.to_string(),
            })?;
            records.push(BlockFile {
                path: relative,
                bytes: metadata.len(),
                sha256: hex(&digest),
            });
        }
        self.blocks.push(Block {
            index,
            value: value.map(str::to_string),
            files: records,
        });
        self.write()
    }

    pub fn retain_last(&mut self) -> Result<(), Error> {
        if self.blocks.len() <= 1 {
            return Ok(());
        }
        let dropped = self.blocks[..self.blocks.len() - 1].to_vec();
        remove_recorded(&self.root, &dropped);
        let last = self.blocks.pop().expect("the last block exists");
        self.blocks = vec![last];
        self.write()
    }

    pub fn complete(self) -> Result<(), Error> {
        match std::fs::remove_dir_all(&self.directory) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Error::Write {
                path: self.directory,
                detail: error.to_string(),
            }),
        }
    }

    fn write(&self) -> Result<(), Error> {
        create_directory(&self.directory)?;
        let manifest = Manifest {
            version: VERSION,
            fingerprint: self.fingerprint.clone(),
            blocks: self.blocks.clone(),
        };
        let text = toml::to_string_pretty(&manifest).map_err(|error| Error::Write {
            path: self.directory.join(MANIFEST),
            detail: error.to_string(),
        })?;
        let path = self.directory.join(MANIFEST);
        grana_file::write(&path, text.as_bytes()).map_err(|error| Error::Write {
            path,
            detail: error.to_string(),
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerManifest {
    version: u32,
    fingerprint: String,
    #[serde(default, rename = "record")]
    records: Vec<LedgerRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerRecord {
    key: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default, rename = "file")]
    files: Vec<BlockFile>,
}

impl LedgerRecord {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    pub fn files(&self) -> &[BlockFile] {
        &self.files
    }
}

pub struct Ledger {
    directory: PathBuf,
    root: PathBuf,
    fingerprint: String,
    records: Vec<LedgerRecord>,
    report: Report,
}

impl Ledger {
    pub fn open(
        directory: &Path,
        root: &Path,
        fingerprint: &str,
        resume: bool,
    ) -> Result<Self, Error> {
        assert!(
            !fingerprint.is_empty(),
            "a checkpoint names the fingerprint it stores"
        );
        let manifest_path = directory.join(LEDGER);
        let _ = grana_file::recover_inside(directory);
        let mut report = Report::default();
        if !resume {
            if let Some(old) = read_ledger(&manifest_path) {
                remove_recorded_ledger(root, &old.records);
                report.stale = true;
            }
            clear_directory(directory)?;
            let ledger = Self::fresh(directory, root, fingerprint, report);
            ledger.write()?;
            return Ok(ledger);
        }
        if !directory.exists() {
            create_directory(directory)?;
            let ledger = Self::fresh(directory, root, fingerprint, report);
            ledger.write()?;
            return Ok(ledger);
        }
        if !manifest_path.is_file() {
            let orphans = clean_directory_named(directory, LEDGER, &[])?;
            report.orphans = orphans;
            report.stale = orphans > 0;
            let ledger = Self::fresh(directory, root, fingerprint, report);
            ledger.write()?;
            return Ok(ledger);
        }
        let parsed = read_ledger(&manifest_path);
        let Some(manifest) = parsed.filter(|held| held.version == LEDGER_VERSION) else {
            report.stale = true;
            clear_directory(directory)?;
            let ledger = Self::fresh(directory, root, fingerprint, report);
            ledger.write()?;
            return Ok(ledger);
        };
        if manifest.fingerprint != fingerprint {
            report.stale = true;
            remove_recorded_ledger(root, &manifest.records);
            clear_directory(directory)?;
            let ledger = Self::fresh(directory, root, fingerprint, report);
            ledger.write()?;
            return Ok(ledger);
        }
        let mut kept = Vec::new();
        let mut dropped = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for record in manifest.records {
            if record.key.is_empty()
                || !seen.insert(record.key.clone())
                || !verified_files(root, &record.files)
            {
                dropped.push(record);
                continue;
            }
            kept.push(record);
        }
        report.damaged = dropped.len();
        remove_recorded_ledger(root, &dropped);
        let keep = kept_paths(
            root,
            directory,
            kept.iter().flat_map(|record| record.files.iter()),
        );
        report.orphans = clean_directory_named(directory, LEDGER, &keep)?;
        report.saved = kept.len();
        let ledger = Self {
            directory: directory.to_path_buf(),
            root: root.to_path_buf(),
            fingerprint: manifest.fingerprint,
            records: kept,
            report,
        };
        ledger.write()?;
        Ok(ledger)
    }

    fn fresh(directory: &Path, root: &Path, fingerprint: &str, report: Report) -> Self {
        Self {
            directory: directory.to_path_buf(),
            root: root.to_path_buf(),
            fingerprint: fingerprint.to_string(),
            records: Vec::new(),
            report,
        }
    }

    pub fn report(&self) -> &Report {
        &self.report
    }

    pub fn records(&self) -> &[LedgerRecord] {
        &self.records
    }

    pub fn contains(&self, key: &str) -> bool {
        self.records.iter().any(|record| record.key == key)
    }

    pub fn value(&self, key: &str) -> Option<&str> {
        self.records
            .iter()
            .find(|record| record.key == key)
            .and_then(LedgerRecord::value)
    }

    pub fn record(
        &mut self,
        key: &str,
        value: Option<&str>,
        files: &[PathBuf],
    ) -> Result<(), Error> {
        if self.contains(key) {
            return Err(Error::Duplicate {
                key: key.to_string(),
            });
        }
        let mut records = Vec::with_capacity(files.len());
        for file in files {
            let relative = relative(&self.root, file)?;
            let metadata = std::fs::metadata(file).map_err(|error| Error::Read {
                path: file.clone(),
                detail: error.to_string(),
            })?;
            let digest = grana_file::sha256(file).map_err(|error| Error::Read {
                path: file.clone(),
                detail: error.to_string(),
            })?;
            records.push(BlockFile {
                path: relative,
                bytes: metadata.len(),
                sha256: hex(&digest),
            });
        }
        self.records.push(LedgerRecord {
            key: key.to_string(),
            value: value.map(str::to_string),
            files: records,
        });
        self.write()
    }

    pub fn forget(&mut self, key: &str) -> Result<(), Error> {
        let Some(index) = self.records.iter().position(|record| record.key == key) else {
            return Ok(());
        };
        let record = self.records.remove(index);
        remove_recorded_ledger(&self.root, std::slice::from_ref(&record));
        self.write()
    }

    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) -> Result<(), Error> {
        let mut dropped = Vec::new();
        let mut held = Vec::with_capacity(self.records.len());
        for record in self.records.drain(..) {
            if keep(&record.key) {
                held.push(record);
            } else {
                dropped.push(record);
            }
        }
        self.records = held;
        if dropped.is_empty() {
            return Ok(());
        }
        remove_recorded_ledger(&self.root, &dropped);
        self.write()
    }

    pub fn complete(&mut self) -> Result<(), Error> {
        match std::fs::remove_dir_all(&self.directory) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Error::Write {
                    path: self.directory.clone(),
                    detail: error.to_string(),
                });
            }
        }
        self.records.clear();
        Ok(())
    }

    fn write(&self) -> Result<(), Error> {
        create_directory(&self.directory)?;
        let manifest = LedgerManifest {
            version: LEDGER_VERSION,
            fingerprint: self.fingerprint.clone(),
            records: self.records.clone(),
        };
        let path = self.directory.join(LEDGER);
        let text = toml::to_string_pretty(&manifest).map_err(|error| Error::Write {
            path: path.clone(),
            detail: error.to_string(),
        })?;
        grana_file::write(&path, text.as_bytes()).map_err(|error| Error::Write {
            path,
            detail: error.to_string(),
        })
    }
}

pub fn peek_ledger(directory: &Path, root: &Path, fingerprint: &str) -> Option<Report> {
    if !directory.exists() {
        return None;
    }
    let manifest = read_ledger(&directory.join(LEDGER));
    let Some(manifest) = manifest.filter(|held| held.version == LEDGER_VERSION) else {
        let orphans = count_entries_named(directory, LEDGER);
        return Some(Report {
            orphans,
            stale: true,
            ..Report::default()
        });
    };
    if manifest.fingerprint != fingerprint {
        return Some(Report {
            stale: true,
            ..Report::default()
        });
    }
    Some(evaluate_ledger(directory, root, manifest))
}

fn read_ledger(path: &Path) -> Option<LedgerManifest> {
    let text = std::fs::read_to_string(path).ok()?;
    toml::from_str::<LedgerManifest>(&text).ok()
}

fn evaluate_ledger(directory: &Path, root: &Path, manifest: LedgerManifest) -> Report {
    let mut kept = Vec::new();
    let mut damaged = 0usize;
    let mut seen = std::collections::HashSet::new();
    for record in manifest.records {
        if record.key.is_empty()
            || !seen.insert(record.key.clone())
            || !verified_files(root, &record.files)
        {
            damaged += 1;
            continue;
        }
        kept.push(record);
    }
    let keep = kept_paths(
        root,
        directory,
        kept.iter().flat_map(|record| record.files.iter()),
    );
    let orphans = count_orphans_named(directory, LEDGER, &keep);
    Report {
        saved: kept.len(),
        damaged,
        orphans,
        stale: false,
        last: None,
    }
}

fn remove_recorded_ledger(root: &Path, records: &[LedgerRecord]) {
    for record in records {
        for file in &record.files {
            if let Some(path) = resolve(root, &file.path) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

pub fn matches(directory: &Path, fingerprint: &str) -> bool {
    let path = directory.join(MANIFEST);
    read_manifest(&path)
        .is_some_and(|manifest| manifest.version == VERSION && manifest.fingerprint == fingerprint)
}

pub fn peek(directory: &Path, root: &Path, fingerprint: &str) -> Option<Report> {
    if !directory.exists() {
        return None;
    }
    let manifest = read_manifest(&directory.join(MANIFEST));
    let Some(manifest) = manifest.filter(|held| held.version == VERSION) else {
        let orphans = count_entries(directory);
        return Some(Report {
            orphans,
            stale: true,
            ..Report::default()
        });
    };
    if manifest.fingerprint != fingerprint {
        return Some(Report {
            stale: true,
            ..Report::default()
        });
    }
    Some(evaluate(directory, root, manifest))
}

pub fn diagnose(directory: &Path, root: &Path) -> Option<Report> {
    if !directory.exists() {
        return None;
    }
    let manifest_path = directory.join(MANIFEST);
    let Some(manifest) = read_manifest(&manifest_path) else {
        let orphans = count_entries(directory);
        return Some(Report {
            orphans,
            stale: true,
            ..Report::default()
        });
    };
    if manifest.version != VERSION {
        return Some(Report {
            damaged: manifest.blocks.len(),
            stale: true,
            ..Report::default()
        });
    }
    Some(evaluate(directory, root, manifest))
}

fn evaluate(directory: &Path, root: &Path, manifest: Manifest) -> Report {
    let mut ordered = manifest.blocks;
    ordered.sort_by_key(|block| block.index);
    let mut kept = Vec::new();
    let mut damaged = 0usize;
    let mut broken = false;
    let mut expected: Option<usize> = None;
    for block in ordered {
        let contiguous = match expected {
            None => true,
            Some(next) => block.index == next,
        };
        if broken || !contiguous || !verified(root, &block) {
            damaged += 1;
            broken = true;
            continue;
        }
        expected = Some(block.index + 1);
        kept.push(block);
    }
    let keep = kept_paths(
        root,
        directory,
        kept.iter().flat_map(|block| block.files.iter()),
    );
    let orphans = count_orphans(directory, &keep);
    Report {
        saved: kept.len(),
        damaged,
        orphans,
        stale: false,
        last: kept.last().map(Block::index),
    }
}

fn read_manifest(path: &Path) -> Option<Manifest> {
    let text = std::fs::read_to_string(path).ok()?;
    toml::from_str::<Manifest>(&text).ok()
}

fn create_directory(directory: &Path) -> Result<(), Error> {
    std::fs::create_dir_all(directory).map_err(|error| Error::Prepare {
        path: directory.to_path_buf(),
        detail: error.to_string(),
    })
}

fn clear_directory(directory: &Path) -> Result<(), Error> {
    match std::fs::remove_dir_all(directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Error::Prepare {
                path: directory.to_path_buf(),
                detail: error.to_string(),
            });
        }
    }
    create_directory(directory)
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn relative(root: &Path, file: &Path) -> Result<String, Error> {
    let canonical_root = grana_file::canonical(root).map_err(|error| Error::Read {
        path: root.to_path_buf(),
        detail: error.to_string(),
    })?;
    let canonical_file = grana_file::canonical(file).map_err(|error| Error::Read {
        path: file.to_path_buf(),
        detail: error.to_string(),
    })?;
    let stripped = canonical_file
        .strip_prefix(&canonical_root)
        .map_err(|_| Error::Outside {
            path: file.display().to_string(),
            root: root.to_path_buf(),
        })?;
    let parts = stripped
        .components()
        .map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .filter(|parts| !parts.is_empty())
        .ok_or_else(|| Error::Outside {
            path: file.display().to_string(),
            root: root.to_path_buf(),
        })?;
    Ok(parts.join("/"))
}

fn resolve(root: &Path, relative: &str) -> Option<PathBuf> {
    if relative.is_empty() || relative.starts_with('/') || relative.contains('\\') {
        return None;
    }
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') {
            return None;
        }
        path.push(part);
    }
    Some(path)
}

fn verified(root: &Path, block: &Block) -> bool {
    verified_files(root, &block.files)
}

fn verified_files(root: &Path, files: &[BlockFile]) -> bool {
    files.iter().all(|record| {
        let Some(path) = resolve(root, &record.path) else {
            return false;
        };
        let Ok(metadata) = std::fs::metadata(&path) else {
            return false;
        };
        if metadata.len() != record.bytes {
            return false;
        }
        matches!(grana_file::sha256(&path), Ok(digest) if hex(&digest) == record.sha256)
    })
}

fn remove_recorded(root: &Path, blocks: &[Block]) {
    for block in blocks {
        for record in &block.files {
            if let Some(path) = resolve(root, &record.path) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

fn kept_paths<'a>(
    root: &Path,
    directory: &Path,
    files: impl Iterator<Item = &'a BlockFile>,
) -> Vec<PathBuf> {
    let canonical_directory = grana_file::canonical(directory).ok();
    let mut kept = Vec::new();
    for record in files {
        let Some(path) = resolve(root, &record.path) else {
            continue;
        };
        let Some(canonical) = grana_file::canonical(&path).ok() else {
            continue;
        };
        if canonical_directory
            .as_ref()
            .is_some_and(|base| canonical.starts_with(base))
        {
            kept.push(canonical);
        }
    }
    kept
}

fn clean_directory(directory: &Path, keep: &[PathBuf]) -> Result<usize, Error> {
    clean_directory_named(directory, MANIFEST, keep)
}

fn clean_directory_named(
    directory: &Path,
    manifest_name: &str,
    keep: &[PathBuf],
) -> Result<usize, Error> {
    let manifest = directory.join(manifest_name);
    let canonical_manifest = grana_file::canonical(&manifest).ok();
    let mut removed = 0usize;
    clean_entries(directory, &canonical_manifest, keep, &mut removed)?;
    Ok(removed)
}

fn clean_entries(
    directory: &Path,
    manifest: &Option<PathBuf>,
    keep: &[PathBuf],
    removed: &mut usize,
) -> Result<(), Error> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(Error::Prepare {
                path: directory.to_path_buf(),
                detail: error.to_string(),
            });
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| Error::Prepare {
            path: directory.to_path_buf(),
            detail: error.to_string(),
        })?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| Error::Prepare {
            path: path.clone(),
            detail: error.to_string(),
        })?;
        if metadata.is_dir() {
            clean_entries(&path, manifest, keep, removed)?;
            let _ = std::fs::remove_dir(&path);
            continue;
        }
        let canonical = grana_file::canonical(&path).ok();
        if manifest
            .as_ref()
            .is_some_and(|held| Some(held) == canonical.as_ref())
        {
            continue;
        }
        if let Some(canonical) = &canonical
            && keep.contains(canonical)
        {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            *removed += 1;
        }
    }
    Ok(())
}

fn count_entries(directory: &Path) -> usize {
    count_entries_named(directory, MANIFEST)
}

fn count_entries_named(directory: &Path, manifest_name: &str) -> usize {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return 0;
    };
    let mut count = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            count += count_entries_named(&path, manifest_name);
        } else if path.file_name().is_none_or(|name| name != manifest_name) {
            count += 1;
        }
    }
    count
}

fn count_orphans(directory: &Path, keep: &[PathBuf]) -> usize {
    count_orphans_named(directory, MANIFEST, keep)
}

fn count_orphans_named(directory: &Path, manifest_name: &str, keep: &[PathBuf]) -> usize {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return 0;
    };
    let manifest = directory.join(manifest_name);
    let canonical_manifest = grana_file::canonical(&manifest).ok();
    let mut count = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            count += count_orphans_named(&path, manifest_name, keep);
            continue;
        }
        let canonical = grana_file::canonical(&path).ok();
        if canonical_manifest
            .as_ref()
            .is_some_and(|held| Some(held) == canonical.as_ref())
        {
            continue;
        }
        if let Some(canonical) = &canonical
            && keep.contains(canonical)
        {
            continue;
        }
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("grana-checkpoint-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn resume_verifies_digests_cleans_orphans_and_reports_damage() {
        let root = workspace("resume");
        let directory = root.join(".checkpoint");
        let first = root.join("first.bin");
        let second = root.join("second.bin");
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();
        {
            let mut checkpoint = Checkpoint::open(&directory, &root, "fp-one", false).unwrap();
            checkpoint
                .record(0, Some("step zero"), std::slice::from_ref(&first))
                .unwrap();
            checkpoint
                .record(1, Some("step one"), std::slice::from_ref(&second))
                .unwrap();
        }
        std::fs::write(directory.join("orphan.tmp"), b"orphan").unwrap();
        {
            let checkpoint = Checkpoint::open(&directory, &root, "fp-one", true).unwrap();
            assert_eq!(checkpoint.report().saved(), 2);
            assert_eq!(checkpoint.report().orphans(), 1);
            assert!(!checkpoint.report().stale());
            assert_eq!(checkpoint.value(0), Some("step zero"));
            assert_eq!(checkpoint.value(1), Some("step one"));
            assert_eq!(checkpoint.last_index(), Some(1));
            assert!(!directory.join("orphan.tmp").exists());
        }
        std::fs::write(&second, b"damaged").unwrap();
        {
            let checkpoint = Checkpoint::open(&directory, &root, "fp-one", true).unwrap();
            assert_eq!(checkpoint.report().saved(), 1);
            assert_eq!(checkpoint.report().damaged(), 1);
            assert_eq!(checkpoint.last_index(), Some(0));
            assert_eq!(checkpoint.value(1), None);
            assert!(!second.exists());
        }
        std::fs::write(&second, b"second").unwrap();
        {
            let checkpoint = Checkpoint::open(&directory, &root, "fp-two", true).unwrap();
            assert!(checkpoint.report().stale());
            assert_eq!(checkpoint.report().saved(), 0);
            assert_eq!(checkpoint.last_index(), None);
            assert!(!first.exists());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn retain_last_drops_old_blocks_and_complete_removes_the_store() {
        let root = workspace("retain");
        let directory = root.join("store");
        let first = directory.join("step-0001.grana");
        let second = directory.join("step-0002.grana");
        let mut checkpoint = Checkpoint::open(&directory, &directory, "fp", false).unwrap();
        std::fs::write(&first, b"one").unwrap();
        std::fs::write(&second, b"two").unwrap();
        checkpoint
            .record(1, None, std::slice::from_ref(&first))
            .unwrap();
        checkpoint
            .record(2, None, std::slice::from_ref(&second))
            .unwrap();
        checkpoint.retain_last().unwrap();
        assert_eq!(checkpoint.blocks().len(), 1);
        assert_eq!(checkpoint.last_index(), Some(2));
        assert!(!first.exists());
        assert!(second.exists());
        let reopened = Checkpoint::open(&directory, &directory, "fp", true).unwrap();
        assert_eq!(reopened.last_index(), Some(2));
        assert_eq!(reopened.blocks()[0].files()[0].path(), "step-0002.grana");
        drop(reopened);
        checkpoint.complete().unwrap();
        assert!(!directory.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ledger_resumes_keyed_records_drops_damage_and_cleans_orphans() {
        let root = workspace("ledger");
        let directory = root.join(".checkpoint");
        let first = directory.join("work/first.bin");
        let second = directory.join("work/second.bin");
        {
            let mut ledger = Ledger::open(&directory, &directory, "fp-one", false).unwrap();
            std::fs::create_dir_all(directory.join("work")).unwrap();
            std::fs::write(&first, b"first").unwrap();
            std::fs::write(&second, b"second").unwrap();
            ledger
                .record("first", Some("one"), std::slice::from_ref(&first))
                .unwrap();
            ledger
                .record("second", None, std::slice::from_ref(&second))
                .unwrap();
            assert!(ledger.contains("first"));
            assert_eq!(ledger.value("first"), Some("one"));
            assert!(matches!(
                ledger.record("first", None, &[]),
                Err(Error::Duplicate { .. })
            ));
        }
        std::fs::write(directory.join("work/orphan.tmp"), b"orphan").unwrap();
        {
            let ledger = Ledger::open(&directory, &directory, "fp-one", true).unwrap();
            assert_eq!(ledger.report().saved(), 2);
            assert_eq!(ledger.report().orphans(), 1);
            assert!(!ledger.report().stale());
            assert!(!directory.join("work/orphan.tmp").exists());
        }
        std::fs::write(&second, b"damaged").unwrap();
        {
            let mut ledger = Ledger::open(&directory, &directory, "fp-one", true).unwrap();
            assert_eq!(ledger.report().saved(), 1);
            assert_eq!(ledger.report().damaged(), 1);
            assert!(!ledger.contains("second"));
            assert!(!second.exists());
            ledger.forget("first").unwrap();
            assert!(!first.exists());
        }
        {
            let ledger = Ledger::open(&directory, &directory, "fp-two", true).unwrap();
            assert!(ledger.report().stale());
            assert_eq!(ledger.report().saved(), 0);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn diagnose_reports_saved_damaged_and_orphan_blocks() {
        let root = workspace("diagnose");
        let directory = root.join(".checkpoint");
        let file = root.join("block.bin");
        std::fs::write(&file, b"block").unwrap();
        {
            let mut checkpoint = Checkpoint::open(&directory, &root, "fp", false).unwrap();
            checkpoint
                .record(0, None, std::slice::from_ref(&file))
                .unwrap();
        }
        std::fs::write(directory.join("stray"), b"stray").unwrap();
        let report = diagnose(&directory, &root).unwrap();
        assert_eq!(report.saved(), 1);
        assert_eq!(report.damaged(), 0);
        assert_eq!(report.orphans(), 1);
        assert_eq!(report.last_index(), Some(0));
        std::fs::write(&file, b"changed").unwrap();
        let report = diagnose(&directory, &root).unwrap();
        assert_eq!(report.saved(), 0);
        assert_eq!(report.damaged(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
