use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use grana_net::{Client, Presence, Span, Target, Transfer};
use grana_store::Pages;
use grana_sync::Mutex;
use zarrs::array::{Array, ArraySubset};
use zarrs::filesystem::FilesystemStore;
use zarrs::storage::byte_range::{ByteRange, ByteRangeIterator};
use zarrs::storage::{
    Bytes, ListableStorageTraits, MaybeBytes, MaybeBytesIterator, ReadableListableStorageTraits,
    ReadableStorageTraits, StorageError, StoreKey, StoreKeys, StoreKeysPrefixes, StorePrefix,
};

use crate::zarr::Error;
use crate::zarr::ozx::{self, ZipStore};
use crate::zarr::witness::{self, Local};

const BLOCK_LIMIT: u64 = 64 << 20;
const PROBE_TTL: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Root {
    store: Store,
    origin: Origin,
}

#[derive(Clone)]
enum Store {
    Local(Arc<FilesystemStore>),
    Zip(Arc<ZipStore>),
    Remote(Arc<RemoteStore>),
}

#[derive(Clone)]
enum Origin {
    Local(PathBuf),
    Archive(PathBuf),
    Remote { target: Target },
}

impl Root {
    pub fn local(path: &Path) -> Result<Self, Error> {
        if path.is_file() {
            if !ozx::is_archive(path) {
                return Err(Error::Open {
                    path: path.display().to_string(),
                    detail: "the destination is a file that is not an .ozx archive".to_string(),
                });
            }
            let store = ZipStore::open(path)?;
            return Ok(Self {
                store: Store::Zip(store),
                origin: Origin::Archive(path.to_path_buf()),
            });
        }
        grana_file::recover(path).map_err(|error| Error::Open {
            path: path.display().to_string(),
            detail: format!("failed to recover the dataset: {error}"),
        })?;
        let store = FilesystemStore::new(path).map_err(|error| Error::Open {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        Ok(Self {
            store: Store::Local(Arc::new(store)),
            origin: Origin::Local(path.to_path_buf()),
        })
    }

    pub fn remote(url: &str) -> Result<Self, Error> {
        let target = Target::parse(url).map_err(|error| Error::Unsupported {
            path: url.to_string(),
            detail: error.to_string(),
        })?;
        let store = shared(&target)?;
        Ok(Self {
            store: Store::Remote(store),
            origin: Origin::Remote { target },
        })
    }

    pub fn path(&self) -> Option<&Path> {
        match &self.origin {
            Origin::Local(path) => Some(path),
            Origin::Archive(_) | Origin::Remote { .. } => None,
        }
    }

    pub fn display(&self) -> String {
        match &self.origin {
            Origin::Local(path) | Origin::Archive(path) => path.display().to_string(),
            Origin::Remote { target } => target.display().to_string(),
        }
    }

    pub fn transfer(&self) -> Option<Arc<Transfer>> {
        match &self.store {
            Store::Local(_) | Store::Zip(_) => None,
            Store::Remote(store) => Some(Arc::clone(&store.transfer)),
        }
    }

    pub fn name(&self) -> String {
        self.name_at("/")
    }

    pub(crate) fn name_at(&self, group: &str) -> String {
        let name = match &self.origin {
            Origin::Local(path) | Origin::Archive(path) => path
                .join(group.trim_start_matches('/'))
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string),
            Origin::Remote { .. } => self.tag(group).rsplit('/').next().map(str::to_string),
        };
        let name = name.unwrap_or_else(|| "OME-Zarr".to_string());
        let name = name.strip_suffix(".ozx").unwrap_or(&name);
        let name = name.strip_suffix(".zarr").unwrap_or(name);
        let name = name.strip_suffix(".ome").unwrap_or(name);
        if name.is_empty() {
            "OME-Zarr".to_string()
        } else {
            name.to_string()
        }
    }

    pub fn tag(&self, group: &str) -> String {
        match &self.origin {
            Origin::Local(path) | Origin::Archive(path) => path
                .join(group.trim_start_matches('/'))
                .display()
                .to_string(),
            Origin::Remote { target } => {
                let group = group.trim_matches('/');
                if group.is_empty() {
                    target.display().to_string()
                } else {
                    target.join(group)
                }
            }
        }
    }

    pub(crate) fn witness(&self, directory: &str) -> Witness {
        match &self.store {
            Store::Local(_) => {
                let root = self.path().expect("a local root names its directory");
                Witness::Local(Local::new(root))
            }
            Store::Zip(store) => Witness::Archive {
                store: Arc::clone(store),
            },
            Store::Remote(store) => Witness::Remote {
                store: Arc::clone(store),
                tag: self.tag(directory),
            },
        }
    }

    pub(crate) fn children(&self, group: &str) -> Result<Vec<String>, Error> {
        let origin = self.tag(group);
        if let Store::Remote(store) = &self.store {
            let trimmed = group.trim_matches('/');
            return store.children(trimmed).map_err(|detail| Error::Open {
                path: origin,
                detail,
            });
        }
        const MARKERS: [&str; 3] = ["zarr.json", ".zgroup", ".zattrs"];
        let trimmed = group.trim_matches('/');
        let base = if trimmed.is_empty() {
            String::new()
        } else {
            format!("{trimmed}/")
        };
        let prefix = StorePrefix::new(base.clone()).map_err(|error| Error::Open {
            path: origin.clone(),
            detail: error.to_string(),
        })?;
        let listed = self
            .listable()
            .list_dir(&prefix)
            .map_err(|error| Error::Open {
                path: origin.clone(),
                detail: format!("failed to list the group: {error}"),
            })?;
        let mut found = BTreeSet::new();
        for prefix in listed.prefixes() {
            let name = prefix.as_str().trim_end_matches('/');
            if let Some(rest) = name.strip_prefix(&base)
                && let Some(first) = rest.split('/').next()
                && !first.is_empty()
            {
                found.insert(first.to_string());
            }
        }
        for key in listed.keys() {
            let name = key.as_str();
            if let Some(rest) = name.strip_prefix(&base)
                && !rest.contains('/')
                && !MARKERS.contains(&rest)
            {
                found.insert(rest.to_string());
            }
        }
        Ok(found.into_iter().collect())
    }

    pub fn keys(&self) -> Result<Vec<String>, Error> {
        let mut keys = BTreeSet::new();
        let readable = self.readable();
        for marker in ["zarr.json", ".zgroup", ".zattrs", ".zmetadata"] {
            let key = StoreKey::new(marker).map_err(|error| Error::Open {
                path: self.display(),
                detail: error.to_string(),
            })?;
            if readable
                .get(&key)
                .map_err(|error| Error::Read {
                    array: self.display(),
                    detail: error.to_string(),
                })?
                .is_some()
            {
                keys.insert(marker.to_string());
            }
        }
        self.collect_keys("", &mut keys)?;
        Ok(keys.into_iter().collect())
    }

    fn collect_keys(&self, group: &str, keys: &mut BTreeSet<String>) -> Result<(), Error> {
        for child in self.children(group)? {
            let path = if group.is_empty() {
                child
            } else {
                format!("{}/{}", group.trim_matches('/'), child)
            };
            let metadata_key =
                StoreKey::new(format!("{path}/zarr.json")).map_err(|error| Error::Open {
                    path: self.tag(&path),
                    detail: error.to_string(),
                })?;
            let metadata = self
                .readable()
                .get(&metadata_key)
                .map_err(|error| Error::Read {
                    array: self.tag(&path),
                    detail: error.to_string(),
                })?;
            let Some(metadata) = metadata else {
                continue;
            };
            keys.insert(format!("{path}/zarr.json"));
            let document: serde_json::Value =
                serde_json::from_slice(&metadata).map_err(|error| Error::Metadata {
                    path: self.tag(&path),
                    detail: format!("the zarr metadata is not valid json: {error}"),
                })?;
            match document
                .get("node_type")
                .and_then(serde_json::Value::as_str)
            {
                Some("array") => {
                    let array =
                        Array::open(self.readable(), &format!("/{path}")).map_err(|error| {
                            Error::Open {
                                path: self.tag(&path),
                                detail: error.to_string(),
                            }
                        })?;
                    let shape = array.shape();
                    if shape.contains(&0) {
                        continue;
                    }
                    let ranges = shape.iter().map(|length| 0..*length).collect::<Vec<_>>();
                    let subset = ArraySubset::new_with_ranges(&ranges);
                    let Some(chunks) =
                        array
                            .chunks_in_array_subset(&subset)
                            .map_err(|error| Error::Read {
                                array: self.tag(&path),
                                detail: error.to_string(),
                            })?
                    else {
                        continue;
                    };
                    for indices in chunks.indices() {
                        keys.insert(array.chunk_key(&indices).as_str().to_string());
                    }
                }
                Some("group") => self.collect_keys(&path, keys)?,
                Some(other) => {
                    return Err(Error::Unsupported {
                        path: self.tag(&path),
                        detail: format!("the zarr node type `{other}` is not supported"),
                    });
                }
                None => {}
            }
        }
        Ok(())
    }

    pub(crate) fn readable(&self) -> Arc<dyn ReadableStorageTraits> {
        match &self.store {
            Store::Local(store) => store.clone(),
            Store::Zip(store) => store.clone(),
            Store::Remote(store) => store.clone(),
        }
    }

    pub(crate) fn listable(&self) -> Arc<dyn ReadableListableStorageTraits> {
        match &self.store {
            Store::Local(store) => store.clone(),
            Store::Zip(store) => store.clone(),
            Store::Remote(store) => store.clone(),
        }
    }
}

pub(crate) enum Witness {
    Local(Local),
    Archive {
        store: Arc<ZipStore>,
    },
    Remote {
        store: Arc<RemoteStore>,
        tag: String,
    },
}

impl Witness {
    pub(crate) fn stamp(&self, keys: impl Iterator<Item = String>) -> Result<Option<u64>, Error> {
        match self {
            Self::Local(local) => {
                use rayon::prelude::*;

                let keys = keys.collect::<Vec<_>>();
                let probed = keys
                    .par_iter()
                    .map(|key| local.metadata(key))
                    .collect::<std::io::Result<Vec<_>>>()
                    .map_err(|error| Error::Read {
                        array: local.root().display().to_string(),
                        detail: error.to_string(),
                    })?;
                let mut hash = witness::START;
                for (key, metadata) in keys.iter().zip(probed) {
                    hash = witness::mix(hash, key.as_bytes());
                    match metadata {
                        Some((length, modified, created)) => {
                            hash = witness::mix(hash, &[1]);
                            hash = witness::mix(hash, &length.to_le_bytes());
                            hash = witness::mix(hash, &modified.to_le_bytes());
                            hash = witness::mix(hash, &created.to_le_bytes());
                        }
                        None => hash = witness::mix(hash, &[0]),
                    }
                }
                Ok(Some(hash))
            }
            Self::Archive { store } => {
                let mut hash = witness::START;
                for key in keys {
                    hash = witness::mix(hash, key.as_bytes());
                    match store.entry(&key) {
                        Some((size, crc32)) => {
                            hash = witness::mix(hash, &[1]);
                            hash = witness::mix(hash, &size.to_le_bytes());
                            hash = witness::mix(hash, &crc32.to_le_bytes());
                        }
                        None => hash = witness::mix(hash, &[0]),
                    }
                }
                Ok(Some(hash))
            }
            Self::Remote { store, tag } => {
                use rayon::prelude::*;

                let keys = keys.collect::<Vec<_>>();
                let probed = keys
                    .par_iter()
                    .map(|key| {
                        store.probe(key).map_err(|error| Error::Read {
                            array: tag.clone(),
                            detail: error.to_string(),
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut hash = witness::START;
                for (key, probed) in keys.iter().zip(probed) {
                    hash = witness::mix(hash, key.as_bytes());
                    match probed {
                        Presence::Missing => hash = witness::mix(hash, &[0]),
                        Presence::Object {
                            size: Some(size),
                            etag,
                            last_modified,
                        } => {
                            let Some(validator) = etag.as_deref().or(last_modified.as_deref())
                            else {
                                return Ok(None);
                            };
                            hash = witness::mix(hash, &[1]);
                            hash = witness::mix(hash, &size.to_le_bytes());
                            hash = witness::mix(hash, validator.as_bytes());
                        }
                        Presence::Object { size: None, .. } => return Ok(None),
                    }
                }
                Ok(Some(hash))
            }
        }
    }
}

enum Block {
    Ready(Arc<Vec<u8>>),
    Ranged,
}

pub(crate) struct RemoteStore {
    target: Target,
    client: Arc<Client>,
    probes: Mutex<HashMap<String, (Presence, Instant)>>,
    blocks: Pages<String, Vec<u8>, String>,
    transfer: Arc<Transfer>,
    hierarchy: Mutex<Option<BTreeMap<String, BTreeSet<String>>>>,
}

impl Drop for RemoteStore {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

static LIVE: AtomicUsize = AtomicUsize::new(0);

fn shared(target: &Target) -> Result<Arc<RemoteStore>, Error> {
    static STORES: OnceLock<Mutex<HashMap<String, Weak<RemoteStore>>>> = OnceLock::new();
    let stores = STORES.get_or_init(|| Mutex::new(HashMap::new()));
    let key = target.display().to_string();
    {
        let mut held = stores.lock().map_err(|_| Error::Poisoned)?;
        held.retain(|_, held| held.strong_count() > 0);
        if let Some(store) = held.get(key.as_str()).and_then(Weak::upgrade) {
            return Ok(store);
        }
    }
    let client = Client::shared();
    let probes = Mutex::new(HashMap::new());
    let blocks = Pages::scoped(512 << 20, &LIVE, |bytes: &Vec<u8>| bytes.len() as u64);
    let transfer = Arc::new(Transfer::default());
    let mut held = stores.lock().map_err(|_| Error::Poisoned)?;
    held.retain(|_, held| held.strong_count() > 0);
    if let Some(store) = held.get(key.as_str()).and_then(Weak::upgrade) {
        return Ok(store);
    }
    let store = Arc::new(RemoteStore {
        target: target.clone(),
        client,
        probes,
        blocks,
        transfer,
        hierarchy: Mutex::new(None),
    });
    LIVE.fetch_add(1, Ordering::Relaxed);
    held.insert(key, Arc::downgrade(&store));
    Ok(store)
}

fn fingerprint(presence: &Presence) -> String {
    match presence {
        Presence::Missing => String::new(),
        Presence::Object {
            size,
            etag,
            last_modified,
        } => format!("{size:?}\u{0}{etag:?}\u{0}{last_modified:?}"),
    }
}

impl RemoteStore {
    fn children(&self, group: &str) -> Result<Vec<String>, String> {
        if self.target.s3_parts().is_some() {
            const MARKERS: [&str; 5] = ["zarr.json", ".zgroup", ".zattrs", ".zarray", ".zmetadata"];
            let trimmed = group.trim_matches('/');
            let location = if trimmed.is_empty() {
                self.target.display().to_string()
            } else {
                self.target.join(trimmed)
            };
            let listed = self
                .client
                .list_children(&location)
                .map_err(|error| error.to_string())?;
            return Ok(listed
                .into_iter()
                .filter(|name| !MARKERS.contains(&name.as_str()))
                .collect());
        }
        let hierarchy = {
            let mut held = self.hierarchy.lock_or_reset(|held| *held = None);
            if held.is_none() {
                *held = Some(self.load_hierarchy()?);
            }
            held.as_ref().expect("the hierarchy loaded").clone()
        };
        Ok(hierarchy
            .get(group)
            .map(|names| names.iter().cloned().collect())
            .unwrap_or_default())
    }

    fn load_hierarchy(&self) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
        let root_key = StoreKey::new("zarr.json").map_err(|error| error.to_string())?;
        let metadata = match self.get(&root_key).map_err(|error| error.to_string())? {
            Some(bytes) => {
                let document: serde_json::Value = serde_json::from_slice(&bytes)
                    .map_err(|error| format!("the root zarr metadata is not JSON: {error}"))?;
                document
                    .get("consolidated_metadata")
                    .and_then(|held| held.get("metadata"))
                    .and_then(serde_json::Value::as_object)
                    .map(|held| held.keys().cloned().collect::<Vec<_>>())
            }
            None => None,
        };
        let keys = match metadata {
            Some(keys) => keys,
            None => {
                let key = StoreKey::new(".zmetadata").map_err(|error| error.to_string())?;
                let bytes = self
                    .get(&key)
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| {
                        "a remote store cannot enumerate its groups without consolidated metadata"
                            .to_string()
                    })?;
                let document: serde_json::Value = serde_json::from_slice(&bytes)
                    .map_err(|error| format!("the consolidated metadata is not JSON: {error}"))?;
                document
                    .get("metadata")
                    .and_then(serde_json::Value::as_object)
                    .ok_or_else(|| {
                        "the remote consolidated metadata holds no metadata map".to_string()
                    })?
                    .keys()
                    .cloned()
                    .collect()
            }
        };
        let mut hierarchy = BTreeMap::<String, BTreeSet<String>>::new();
        for key in keys {
            let key = key.trim_matches('/');
            if key.is_empty() {
                continue;
            }
            let path = ["/zarr.json", "/.zgroup", "/.zattrs", "/.zarray"]
                .iter()
                .find_map(|suffix| key.strip_suffix(suffix))
                .or_else(|| {
                    matches!(key, "zarr.json" | ".zgroup" | ".zattrs" | ".zarray").then_some("")
                })
                .unwrap_or(key);
            if path.is_empty() {
                continue;
            }
            if path.ends_with(".json") || path.ends_with(".zarray") || path.ends_with(".zgroup") {
                return Err(format!(
                    "the consolidated metadata names an unknown key `{key}`"
                ));
            }
            let (parent, child) = match path.rsplit_once('/') {
                Some((parent, child)) => (parent, child),
                None => ("", path),
            };
            hierarchy
                .entry(parent.to_string())
                .or_default()
                .insert(child.to_string());
        }
        Ok(hierarchy)
    }

    fn url(&self, key: &str) -> String {
        self.target.join(key)
    }

    fn fetch(&self, key: &StoreKey, span: Option<Span>) -> Result<Option<Vec<u8>>, StorageError> {
        let fetched = self
            .client
            .get(&self.url(key.as_str()), span)
            .map_err(|error| StorageError::Other(error.to_string()))?;
        let Some(fetched) = fetched else {
            return Ok(None);
        };
        self.transfer
            .record(fetched.bytes.len() as u64, fetched.resumed);
        Ok(Some(fetched.bytes))
    }

    fn probe(&self, key: &str) -> Result<Presence, StorageError> {
        if let Some((probed, at)) = self.probes.lock_or_reset(|held| held.clear()).get(key)
            && at.elapsed() < PROBE_TTL
        {
            return Ok(probed.clone());
        }
        let probed = self
            .client
            .probe(&self.url(key))
            .map_err(|error| StorageError::Other(error.to_string()))?;
        self.probes
            .lock_or_reset(|held| held.clear())
            .insert(key.to_string(), (probed.clone(), Instant::now()));
        Ok(probed)
    }

    fn size(&self, key: &StoreKey) -> Result<Option<u64>, StorageError> {
        Ok(self.probe(key.as_str())?.size())
    }

    fn name(&self, key: &StoreKey) -> String {
        let mut name = self.target.display().to_string();
        name.push('\u{0}');
        name.push_str(key.as_str());
        name
    }

    fn block(&self, key: &StoreKey) -> Result<Option<Block>, StorageError> {
        let presence = self.probe(key.as_str())?;
        let name = format!("{}\u{0}{}", self.name(key), fingerprint(&presence));
        if let Some(block) = self.blocks.fetch(&name) {
            return Ok(Some(Block::Ready(block)));
        }
        match presence {
            Presence::Missing => Ok(None),
            Presence::Object {
                size: Some(size), ..
            } if size > BLOCK_LIMIT => Ok(Some(Block::Ranged)),
            Presence::Object { .. } => {
                let target = self.url(key.as_str());
                let client = Arc::clone(&self.client);
                let transfer = Arc::clone(&self.transfer);
                let block = self
                    .blocks
                    .load(name, move || {
                        let fetched = client
                            .get(&target, None)
                            .map_err(|error| error.to_string())?
                            .ok_or_else(|| {
                                format!("`{target}` vanished between its probe and its read")
                            })?;
                        transfer.record(fetched.bytes.len() as u64, fetched.resumed);
                        Ok::<Vec<u8>, String>(fetched.bytes)
                    })
                    .map_err(StorageError::Other)?;
                Ok(Some(Block::Ready(block)))
            }
        }
    }

    fn ranged(&self, key: &StoreKey, range: ByteRange) -> Result<MaybeBytes, StorageError> {
        let size = match self.probe(key.as_str())? {
            Presence::Missing => return Ok(None),
            Presence::Object { size, .. } => size,
        };
        let span = span(range, size)?;
        let target = self.url(key.as_str());
        let Some(fetched) = self
            .client
            .get(&target, Some(span))
            .map_err(|error| StorageError::Other(error.to_string()))?
        else {
            return Ok(None);
        };
        self.transfer
            .record(fetched.bytes.len() as u64, fetched.resumed);
        Ok(Some(Bytes::from(fetched.bytes)))
    }
}

impl ReadableStorageTraits for RemoteStore {
    fn get(&self, key: &StoreKey) -> Result<MaybeBytes, StorageError> {
        match self.block(key)? {
            Some(Block::Ready(block)) => Ok(Some(Bytes::copy_from_slice(&block))),
            Some(Block::Ranged) => Ok(self.fetch(key, None)?.map(Bytes::from)),
            None => Ok(None),
        }
    }

    fn get_partial_many<'a>(
        &'a self,
        key: &StoreKey,
        byte_ranges: ByteRangeIterator<'a>,
    ) -> Result<MaybeBytesIterator<'a>, StorageError> {
        let ranges = byte_ranges.collect::<Vec<_>>();
        let Some(block) = self.block(key)? else {
            return Ok(None);
        };
        let mut values = Vec::with_capacity(ranges.len());
        match block {
            Block::Ready(block) => {
                for range in ranges {
                    values.push(Ok(slice(&block, range)?));
                }
            }
            Block::Ranged => {
                for range in ranges {
                    match self.ranged(key, range)? {
                        Some(bytes) => values.push(Ok(bytes)),
                        None => return Ok(None),
                    }
                }
            }
        }
        Ok(Some(Box::new(values.into_iter())))
    }

    fn size_key(&self, key: &StoreKey) -> Result<Option<u64>, StorageError> {
        self.size(key)
    }

    fn supports_get_partial(&self) -> bool {
        true
    }
}

impl ListableStorageTraits for RemoteStore {
    fn list(&self) -> Result<StoreKeys, StorageError> {
        Err(unsupported())
    }

    fn list_prefix(&self, _prefix: &StorePrefix) -> Result<StoreKeys, StorageError> {
        Err(unsupported())
    }

    fn list_dir(&self, _prefix: &StorePrefix) -> Result<StoreKeysPrefixes, StorageError> {
        Err(unsupported())
    }

    fn size_prefix(&self, _prefix: &StorePrefix) -> Result<u64, StorageError> {
        Err(unsupported())
    }
}

fn span(range: ByteRange, size: Option<u64>) -> Result<Span, StorageError> {
    let required = || {
        StorageError::Other(
            "the byte range counts from the end of a key whose size stays unknown".to_string(),
        )
    };
    match range {
        ByteRange::FromStart(offset, None) => Ok(Span::From(offset)),
        ByteRange::FromStart(_, Some(0)) => Err(empty()),
        ByteRange::FromStart(offset, Some(length)) => {
            Ok(Span::Between(offset, offset + length - 1))
        }
        ByteRange::Suffix(0) => Err(empty()),
        ByteRange::Suffix(length) => {
            let size = size.ok_or_else(required)?;
            if size == 0 {
                return Err(empty());
            }
            Ok(Span::Between(size.saturating_sub(length), size - 1))
        }
    }
}

fn slice(block: &[u8], range: ByteRange) -> Result<Bytes, StorageError> {
    let size = block.len() as u64;
    let span = span(range, Some(size))?;
    let (start, end) = match span {
        Span::From(start) => (start, size.saturating_sub(1)),
        Span::Between(start, end) => (start, end),
    };
    if start > end || end >= size {
        return Err(StorageError::Other(format!(
            "the byte range {start}-{end} lies outside the {size} stored bytes"
        )));
    }
    Ok(Bytes::copy_from_slice(
        &block[start as usize..=end as usize],
    ))
}

fn empty() -> StorageError {
    StorageError::Other("the byte range is empty".to_string())
}

fn unsupported() -> StorageError {
    StorageError::Unsupported("a remote store cannot list its keys".to_string())
}
