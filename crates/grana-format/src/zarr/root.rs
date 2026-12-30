use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use grana_base::sync::Mutex;
use grana_net::{Client, Presence, Span, Target, Transfer};
use grana_store::Pages;
use zarrs::array::{Array, ArraySubset};
use zarrs::filesystem::FilesystemStore;
use zarrs::storage::byte_range::{ByteRange, ByteRangeIterator};
use zarrs::storage::{
    Bytes, ListableStorageTraits, MaybeBytes, MaybeBytesIterator, ReadableListableStorageTraits,
    ReadableStorageTraits, StorageError, StoreKey, StoreKeys, StoreKeysPrefixes, StorePrefix,
};

use crate::zarr::Error;
use crate::zarr::ozx::{self, ZipStore};
use crate::zarr::selection::Selection;
use crate::zarr::witness::{self, Local};

const BLOCK_LIMIT: u64 = 64 << 20;
const PROBE_TTL: Duration = Duration::from_secs(60);
const METADATA_TTL: Duration = Duration::from_secs(300);
const METADATA_CACHE: u64 = 32 << 20;
const MARKERS: [&str; 5] = ["zarr.json", ".zgroup", ".zattrs", ".zarray", ".zmetadata"];

#[derive(Clone)]
pub struct Root {
    store: Store,
    origin: Origin,
    selection: Selection,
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
        if !path.exists() {
            return Err(Error::Open {
                path: path.display().to_string(),
                detail: "the dataset path does not exist".to_string(),
            });
        }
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
                selection: Selection::new(),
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
            selection: Selection::new(),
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
            selection: Selection::new(),
        })
    }

    pub fn with_selection(mut self, selection: Selection) -> Self {
        self.selection = selection;
        self
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub(crate) fn selection_hint(&self, group: &str) -> String {
        const KINDS: [&str; 5] = ["images", "labels", "shapes", "points", "tables"];
        let group = group.trim_matches('/');
        let mut known = Vec::new();
        let mut exact = Vec::new();
        if let Store::Remote(store) = &self.store {
            let held = store
                .derived
                .lock_or_reset(|held| *held = Derived::default());
            for kind in KINDS {
                if let Some(names) = held.entries.get(kind) {
                    for name in names {
                        known.push(format!("--select {kind}/{name}"));
                    }
                }
            }
            if !group.is_empty()
                && !KINDS.contains(&group)
                && let Some(names) = held.entries.get(group)
            {
                for name in names {
                    exact.push(format!("--select {group}/{name}"));
                }
            }
        }
        let covered = match group.is_empty() {
            true => !known.is_empty(),
            false if KINDS.contains(&group) => {
                let prefix = format!("--select {group}/");
                known.iter().any(|entry| entry.starts_with(&prefix))
            }
            false => !exact.is_empty(),
        };
        let mut parts = known;
        parts.extend(exact);
        if !covered {
            match group.is_empty() {
                true => {
                    if parts.is_empty() {
                        for kind in KINDS {
                            parts.push(format!("--select {kind}/<name>"));
                        }
                    }
                }
                false => parts.insert(0, format!("--select {group}/<name>")),
            }
        }
        if parts.is_empty() {
            for kind in KINDS {
                parts.push(format!("--select {kind}/<name>"));
            }
        }
        parts.join(" ")
    }

    pub fn path(&self) -> Option<&Path> {
        match &self.origin {
            Origin::Local(path) => Some(path),
            Origin::Archive(_) | Origin::Remote { .. } => None,
        }
    }

    pub(crate) fn can_list(&self) -> bool {
        matches!(self.store, Store::Local(_) | Store::Zip(_))
    }

    pub(crate) fn attributes(
        &self,
        group: &str,
    ) -> Result<serde_json::Map<String, serde_json::Value>, Error> {
        let trimmed = group.trim_matches('/');
        let base = if trimmed.is_empty() {
            String::new()
        } else {
            format!("{trimmed}/")
        };
        let readable = self.readable();
        let read = |name: &str| -> Result<Option<Vec<u8>>, Error> {
            let key = StoreKey::new(name).map_err(|error| Error::Open {
                path: self.tag(group),
                detail: error.to_string(),
            })?;
            readable
                .get(&key)
                .map(|value| value.map(|bytes| bytes.to_vec()))
                .map_err(|error| Error::Read {
                    array: self.tag(group),
                    detail: error.to_string(),
                })
        };
        let parse = |name: &str, bytes: &[u8]| -> Result<serde_json::Value, Error> {
            serde_json::from_slice(bytes).map_err(|error| Error::Metadata {
                path: self.tag(group),
                detail: format!("the metadata of `{name}` is not JSON: {error}"),
            })
        };
        let v3 = format!("{base}zarr.json");
        if let Some(bytes) = read(&v3)? {
            let document = parse(&v3, &bytes)?;
            let array = document
                .get("node_type")
                .and_then(serde_json::Value::as_str)
                == Some("array");
            let attributes = match document.get("attributes") {
                Some(serde_json::Value::Object(attributes)) => attributes.clone(),
                Some(_) => {
                    return Err(Error::Metadata {
                        path: self.tag(group),
                        detail: format!(
                            "the metadata `{v3}` carries a non-object attributes field"
                        ),
                    });
                }
                None if array => serde_json::Map::new(),
                None => {
                    return Err(Error::Metadata {
                        path: self.tag(group),
                        detail: format!("the metadata `{v3}` carries no attributes object"),
                    });
                }
            };
            if array {
                let shape = json_shape(document.get("shape"));
                let names = dimension_names(document.get("dimension_names"));
                return self.bare_attributes(group, attributes, names, shape, 3);
            }
            return Ok(attributes);
        }
        let v2_array = format!("{base}.zarray");
        if let Some(bytes) = read(&v2_array)? {
            let document = parse(&v2_array, &bytes)?;
            let shape = json_shape(document.get("shape"));
            let v2_attrs = format!("{base}.zattrs");
            let attributes = match read(&v2_attrs)? {
                Some(bytes) => match parse(&v2_attrs, &bytes)? {
                    serde_json::Value::Object(attributes) => attributes,
                    _ => {
                        return Err(Error::Metadata {
                            path: self.tag(group),
                            detail: format!("the metadata `{v2_attrs}` is not an object"),
                        });
                    }
                },
                None => serde_json::Map::new(),
            };
            let names = dimension_names(attributes.get("_ARRAY_DIMENSIONS"));
            return self.bare_attributes(group, attributes, names, shape, 2);
        }
        let v2 = format!("{base}.zattrs");
        if let Some(bytes) = read(&v2)? {
            let document = parse(&v2, &bytes)?;
            return document
                .as_object()
                .cloned()
                .ok_or_else(|| Error::Metadata {
                    path: self.tag(group),
                    detail: format!("the metadata `{v2}` is not an object"),
                });
        }
        let v2_group = format!("{base}.zgroup");
        if read(&v2_group)?.is_some() {
            return Ok(serde_json::Map::new());
        }
        Err(Error::Open {
            path: self.tag(group),
            detail: format!("the group holds neither {v3} nor {v2_group}"),
        })
    }

    fn bare_attributes(
        &self,
        group: &str,
        mut attributes: serde_json::Map<String, serde_json::Value>,
        names: Option<Vec<String>>,
        shape: Option<Vec<u64>>,
        format: u32,
    ) -> Result<serde_json::Map<String, serde_json::Value>, Error> {
        let tag = self.tag(group);
        if ["multiscales", "ome", "spatialdata_attrs", "plate", "well"]
            .iter()
            .any(|key| attributes.contains_key(*key))
        {
            return Ok(attributes);
        }
        let shape = shape.ok_or_else(|| Error::Metadata {
            path: tag.clone(),
            detail: format!("the Zarr v{format} array metadata lists no shape"),
        })?;
        let axes = match names {
            Some(names) if names.len() == shape.len() && names.iter().all(|name| !name.is_empty()) => {
                names.iter().map(|name| axis_value(name)).collect::<Vec<_>>()
            }
            _ => default_axes(shape.len()).ok_or_else(|| Error::Unsupported {
                path: tag.clone(),
                detail: format!(
                    "a bare Zarr array with {} dimensions needs dimension names in _ARRAY_DIMENSIONS or dimension_names",
                    shape.len()
                ),
            })?,
        };
        attributes.insert(
            "multiscales".to_string(),
            serde_json::json!([{
                "version": "0.4",
                "axes": axes,
                "datasets": [{ "path": "" }]
            }]),
        );
        let grana = attributes
            .entry("grana".to_string())
            .or_insert_with(|| serde_json::json!({}));
        if let Some(grana) = grana.as_object_mut()
            && !grana.contains_key("calibration")
        {
            grana.insert("calibration".to_string(), serde_json::json!("uncalibrated"));
        }
        Ok(attributes)
    }

    pub fn array_format(&self) -> Result<Option<u32>, Error> {
        self.bare_format("/")
    }

    pub(crate) fn bare_format(&self, group: &str) -> Result<Option<u32>, Error> {
        let trimmed = group.trim_matches('/');
        let base = if trimmed.is_empty() {
            String::new()
        } else {
            format!("{trimmed}/")
        };
        let readable = self.readable();
        let read = |name: String| -> Result<Option<Vec<u8>>, Error> {
            let key = StoreKey::new(name).map_err(|error| Error::Open {
                path: self.tag(group),
                detail: error.to_string(),
            })?;
            readable
                .get(&key)
                .map(|value| value.map(|bytes| bytes.to_vec()))
                .map_err(|error| Error::Read {
                    array: self.tag(group),
                    detail: error.to_string(),
                })
        };
        let v3 = format!("{base}zarr.json");
        if let Some(bytes) = read(v3.clone())? {
            let document: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|error| Error::Metadata {
                    path: self.tag(group),
                    detail: format!("the metadata of `{v3}` is not JSON: {error}"),
                })?;
            let array = document
                .get("node_type")
                .and_then(serde_json::Value::as_str)
                == Some("array");
            return Ok(array.then_some(3));
        }
        Ok(read(format!("{base}.zarray"))?.map(|_| 2))
    }

    pub(crate) fn zarr_format(&self) -> Result<u32, Error> {
        let readable = self.readable();
        let read = |name: &str| -> Result<Option<Vec<u8>>, Error> {
            let key = StoreKey::new(name).map_err(|error| Error::Open {
                path: self.display(),
                detail: error.to_string(),
            })?;
            readable
                .get(&key)
                .map(|value| value.map(|bytes| bytes.to_vec()))
                .map_err(|error| Error::Read {
                    array: self.display(),
                    detail: error.to_string(),
                })
        };
        if let Some(bytes) = read("zarr.json")? {
            let document: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|error| Error::Metadata {
                    path: self.tag("/"),
                    detail: format!("the zarr metadata is not valid json: {error}"),
                })?;
            let format = document
                .get("zarr_format")
                .and_then(serde_json::Value::as_u64)
                .and_then(|format| u32::try_from(format).ok())
                .ok_or_else(|| Error::Metadata {
                    path: self.tag("/"),
                    detail: "the zarr.json root names no zarr format".to_string(),
                })?;
            return Ok(format);
        }
        if read(".zgroup")?.is_some() || read(".zarray")?.is_some() {
            return Ok(2);
        }
        Err(Error::Metadata {
            path: self.tag("/"),
            detail: "the store holds neither zarr.json nor .zgroup".to_string(),
        })
    }

    pub(crate) fn is_remote(&self) -> bool {
        matches!(self.origin, Origin::Remote { .. })
    }

    pub(crate) fn parallel<R: Send>(&self, tasks: usize, body: impl FnOnce() -> R + Send) -> R {
        if !self.is_remote() || tasks < 2 {
            return body();
        }
        remote_parallel(tasks, body)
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
        match self.children_optional(group)? {
            Some(names) => Ok(names),
            None => Err(Error::Open {
                path: self.tag(group),
                detail: format!(
                    "the remote group `{}` cannot be enumerated without consolidated metadata, element metadata, a grana manifest or a server listing; write consolidated metadata or a grana manifest beside the dataset, or open an s3:// location that supports listing, or select explicit elements with {}",
                    group.trim_matches('/'),
                    self.selection_hint(group)
                ),
            }),
        }
    }

    pub(crate) fn children_optional(&self, group: &str) -> Result<Option<Vec<String>>, Error> {
        let trimmed = group.trim_matches('/');
        let listed = match &self.store {
            Store::Remote(store) => {
                store
                    .children_optional(trimmed)
                    .map_err(|detail| Error::Open {
                        path: self.tag(group),
                        detail,
                    })?
            }
            Store::Local(_) | Store::Zip(_) => Some(self.listed_children(group)?),
        };
        let explicit = self.selection.children(trimmed);
        Ok(match (listed, explicit) {
            (None, None) => None,
            (Some(names), None) | (None, Some(names)) => Some(names),
            (Some(mut names), Some(mut explicit)) => {
                names.append(&mut explicit);
                names.sort();
                names.dedup();
                Some(names)
            }
        })
    }

    fn listed_children(&self, group: &str) -> Result<Vec<String>, Error> {
        let origin = self.tag(group);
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
        let readable = self.readable();
        for child in self.children(group)? {
            let path = if group.is_empty() {
                child
            } else {
                format!("{}/{}", group.trim_matches('/'), child)
            };
            let read =
                |name: &str, keys: &mut BTreeSet<String>| -> Result<Option<Vec<u8>>, Error> {
                    let relative = format!("{path}/{name}");
                    let key = StoreKey::new(relative.clone()).map_err(|error| Error::Open {
                        path: self.tag(&path),
                        detail: error.to_string(),
                    })?;
                    let value = readable.get(&key).map_err(|error| Error::Read {
                        array: self.tag(&path),
                        detail: error.to_string(),
                    })?;
                    if value.is_some() {
                        keys.insert(relative);
                    }
                    Ok(value.map(|bytes| bytes.to_vec()))
                };
            if let Some(metadata) = read("zarr.json", keys)? {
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
                    Some("group") => {
                        let _ = read(".zattrs", keys)?;
                        self.collect_keys(&path, keys)?;
                    }
                    Some(other) => {
                        return Err(Error::Unsupported {
                            path: self.tag(&path),
                            detail: format!("the zarr node type `{other}` is not supported"),
                        });
                    }
                    None => {}
                }
                continue;
            }
            if let Some(metadata) = read(".zarray", keys)? {
                let document: serde_json::Value =
                    serde_json::from_slice(&metadata).map_err(|error| Error::Metadata {
                        path: self.tag(&path),
                        detail: format!("the zarr metadata is not valid json: {error}"),
                    })?;
                let _ = read(".zattrs", keys)?;
                let shape = json_u64_array(&document, "shape", &self.tag(&path))?;
                let chunks = json_u64_array(&document, "chunks", &self.tag(&path))?;
                if shape.len() != chunks.len() || shape.contains(&0) {
                    continue;
                }
                let separator = document
                    .get("dimension_separator")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(".");
                let counts = shape
                    .iter()
                    .zip(&chunks)
                    .map(|(length, chunk)| length.div_ceil((*chunk).max(1)))
                    .collect::<Vec<_>>();
                if counts.contains(&0) || chunks.contains(&0) {
                    continue;
                }
                let mut indices = vec![0u64; shape.len()];
                loop {
                    let name = indices
                        .iter()
                        .map(u64::to_string)
                        .collect::<Vec<_>>()
                        .join(separator);
                    keys.insert(format!("{path}/{name}"));
                    let mut axis = shape.len();
                    loop {
                        if axis == 0 {
                            break;
                        }
                        axis -= 1;
                        indices[axis] += 1;
                        if indices[axis] < counts[axis] {
                            break;
                        }
                        indices[axis] = 0;
                    }
                    if indices.iter().all(|value| *value == 0) {
                        break;
                    }
                }
                continue;
            }
            if read(".zgroup", keys)?.is_some() {
                let _ = read(".zattrs", keys)?;
                self.collect_keys(&path, keys)?;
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
                let probed = remote_parallel(keys.len(), || {
                    keys.par_iter()
                        .map(|key| {
                            store.probe(key).map_err(|error| Error::Read {
                                array: tag.clone(),
                                detail: error.to_string(),
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()
                })?;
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

pub(crate) fn remote_parallel<R: Send>(tasks: usize, body: impl FnOnce() -> R + Send) -> R {
    if tasks < 2 {
        return body();
    }
    let threads = tasks.min(64);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|index| format!("grana-remote-{index}"))
        .build()
        .expect("the remote metadata pool starts");
    pool.install(body)
}

enum Block {
    Ready(Arc<Vec<u8>>),
    Ranged,
    Missing,
}

struct CachedBlock {
    presence: Presence,
    kind: Block,
}

enum Hierarchy {
    Unloaded,
    Absent,
    Loaded(BTreeMap<String, BTreeSet<String>>),
}

#[derive(Default)]
struct Derived {
    entries: BTreeMap<String, BTreeSet<String>>,
    attempted: HashSet<String>,
}

struct MetadataEntry {
    bytes: Vec<u8>,
    presence: Presence,
}

pub(crate) struct RemoteStore {
    target: Target,
    created: Instant,
    client: Arc<Client>,
    probes: Mutex<HashMap<String, (Presence, Instant)>>,
    blocks: Pages<String, CachedBlock, String>,
    metadata: Pages<String, Option<MetadataEntry>, String>,
    transfer: Arc<Transfer>,
    hierarchy: Mutex<Hierarchy>,
    derived: Mutex<Derived>,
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
    let blocks = Pages::scoped(512 << 20, &LIVE, |entry: &CachedBlock| match &entry.kind {
        Block::Ready(bytes) => bytes.len() as u64,
        Block::Ranged | Block::Missing => 1,
    });
    let metadata = Pages::scoped(METADATA_CACHE, &LIVE, |entry: &Option<MetadataEntry>| {
        entry.as_ref().map_or(0, |held| held.bytes.len() as u64)
    });
    let transfer = Arc::new(Transfer::default());
    let mut held = stores.lock().map_err(|_| Error::Poisoned)?;
    held.retain(|_, held| held.strong_count() > 0);
    if let Some(store) = held.get(key.as_str()).and_then(Weak::upgrade) {
        return Ok(store);
    }
    let store = Arc::new(RemoteStore {
        target: target.clone(),
        created: Instant::now(),
        client,
        probes,
        blocks,
        metadata,
        transfer,
        hierarchy: Mutex::new(Hierarchy::Unloaded),
        derived: Mutex::new(Derived::default()),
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
    fn derived_children(&self, trimmed: &str) -> Result<Option<Vec<String>>, String> {
        {
            let held = self
                .derived
                .lock_or_reset(|held| *held = Derived::default());
            if held.attempted.contains(trimmed) || held.entries.contains_key(trimmed) {
                return Ok(Some(
                    held.entries
                        .get(trimmed)
                        .map(|names| names.iter().cloned().collect())
                        .unwrap_or_default(),
                ));
            }
        }
        if !trimmed.is_empty() {
            let root_pending = {
                let held = self
                    .derived
                    .lock_or_reset(|held| *held = Derived::default());
                !held.attempted.contains("")
            };
            if root_pending && let Some(derived) = self.derive_group("")? {
                let mut held = self
                    .derived
                    .lock_or_reset(|held| *held = Derived::default());
                held.attempted.insert(String::new());
                for (parent, names) in derived {
                    held.entries.entry(parent).or_default().extend(names);
                }
                if held.entries.contains_key(trimmed) {
                    return Ok(Some(
                        held.entries
                            .get(trimmed)
                            .map(|names| names.iter().cloned().collect())
                            .unwrap_or_default(),
                    ));
                }
            }
        }
        let derived = self.derive_group(trimmed)?;
        if let Some(derived) = derived {
            let mut held = self
                .derived
                .lock_or_reset(|held| *held = Derived::default());
            held.attempted.insert(trimmed.to_string());
            for (parent, names) in derived {
                held.entries.entry(parent).or_default().extend(names);
            }
            return Ok(Some(
                held.entries
                    .get(trimmed)
                    .map(|names| names.iter().cloned().collect())
                    .unwrap_or_default(),
            ));
        }
        Ok(None)
    }

    fn children_optional(&self, group: &str) -> Result<Option<Vec<String>>, String> {
        let trimmed = group.trim_matches('/');
        {
            let mut held = self
                .hierarchy
                .lock_or_reset(|held| *held = Hierarchy::Unloaded);
            if matches!(*held, Hierarchy::Unloaded) {
                *held = match self.load_consolidated()? {
                    Some(hierarchy) => Hierarchy::Loaded(hierarchy),
                    None => Hierarchy::Absent,
                };
            }
            if let Hierarchy::Loaded(hierarchy) = &*held {
                return Ok(Some(
                    hierarchy
                        .get(trimmed)
                        .map(|names| names.iter().cloned().collect())
                        .unwrap_or_default(),
                ));
            }
        }
        let derived = self.derived_children(trimmed)?;
        if self.target.s3_parts().is_some() {
            let location = if trimmed.is_empty() {
                self.target.display().to_string()
            } else {
                self.target.join(trimmed)
            };
            let listed = self
                .client
                .list_children(&location)
                .map_err(|error| error.to_string())?;
            let mut names = derived.unwrap_or_default();
            names.extend(
                listed
                    .into_iter()
                    .filter(|name| !MARKERS.contains(&name.as_str())),
            );
            names.sort();
            names.dedup();
            return Ok(Some(names));
        }
        Ok(derived)
    }

    fn metadata_attributes(
        &self,
        group: &str,
    ) -> Result<Option<serde_json::Map<String, serde_json::Value>>, String> {
        let base = if group.is_empty() {
            String::new()
        } else {
            format!("{group}/")
        };
        let zarr_json = format!("{base}zarr.json");
        let key = StoreKey::new(zarr_json.clone()).map_err(|error| error.to_string())?;
        if let Some(bytes) = self.get(&key).map_err(|error| error.to_string())? {
            let document: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|error| format!("the metadata of `{zarr_json}` is not JSON: {error}"))?;
            let attributes = document
                .get("attributes")
                .and_then(serde_json::Value::as_object)
                .cloned()
                .unwrap_or_default();
            return Ok(Some(attributes));
        }
        let zattrs = format!("{base}.zattrs");
        let key = StoreKey::new(zattrs.clone()).map_err(|error| error.to_string())?;
        if let Some(bytes) = self.get(&key).map_err(|error| error.to_string())? {
            let document: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|error| format!("the metadata of `{zattrs}` is not JSON: {error}"))?;
            let attributes = document
                .as_object()
                .cloned()
                .ok_or_else(|| format!("the metadata of `{zattrs}` is not an object"))?;
            return Ok(Some(attributes));
        }
        Ok(None)
    }

    fn derive_group(
        &self,
        group: &str,
    ) -> Result<Option<BTreeMap<String, BTreeSet<String>>>, String> {
        let mut derived = BTreeMap::<String, BTreeSet<String>>::new();
        let Some(attributes) = self.metadata_attributes(group)? else {
            return self.derive_parts(group);
        };
        let fields = attributes
            .get("ome")
            .and_then(serde_json::Value::as_object)
            .unwrap_or(&attributes);
        let mut paths = Vec::new();
        collect_paths(fields, &mut paths);
        let mut names = BTreeSet::new();
        for path in paths {
            add_relative_path(&mut derived, group, &path, &mut names);
        }
        let multiscale = fields.contains_key("multiscales");
        if multiscale {
            for optional in ["labels", "tables"] {
                let child = if group.is_empty() {
                    optional.to_string()
                } else {
                    format!("{group}/{optional}")
                };
                if self.metadata_attributes(&child)?.is_some() {
                    names.insert(optional.to_string());
                }
            }
        }
        if group.is_empty()
            && fields
                .get("bioformats2raw.layout")
                .and_then(serde_json::Value::as_u64)
                == Some(3)
            && let Some(ome) = self.metadata_attributes("OME")?
        {
            names.insert("OME".to_string());
            let ome_fields = ome
                .get("ome")
                .and_then(serde_json::Value::as_object)
                .unwrap_or(&ome);
            let mut series = Vec::new();
            collect_paths(ome_fields, &mut series);
            for path in series {
                add_relative_path(&mut derived, group, &path, &mut names);
            }
        }
        if group.is_empty() && attributes.contains_key("spatialdata_attrs") {
            self.derive_spatialdata(&attributes, &mut derived, &mut names)?;
        }
        if names.is_empty() {
            if attributes
                .get("encoding-type")
                .and_then(serde_json::Value::as_str)
                == Some("dict")
            {
                let Some(children) = dict_children(&attributes)? else {
                    return Ok(None);
                };
                derived
                    .entry(group.to_string())
                    .or_default()
                    .extend(children);
                return Ok(Some(derived));
            }
            let leaf = [
                "encoding-type",
                "encoding-version",
                "multiscales",
                "image-label",
            ]
            .iter()
            .any(|key| attributes.contains_key(*key));
            return Ok(leaf.then_some(derived));
        }
        derived.entry(group.to_string()).or_default().extend(names);
        Ok(Some(derived))
    }

    fn derive_spatialdata(
        &self,
        attributes: &serde_json::Map<String, serde_json::Value>,
        derived: &mut BTreeMap<String, BTreeSet<String>>,
        names: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        const KINDS: [&str; 5] = ["images", "labels", "shapes", "points", "tables"];
        for kind in KINDS {
            if self.metadata_attributes(kind)?.is_some() {
                names.insert(kind.to_string());
                derived
                    .entry(String::new())
                    .or_default()
                    .insert(kind.to_string());
            }
        }
        if let Some(children) = attributes
            .get(crate::archive::ANNOTATION)
            .and_then(|value| value.get("children"))
            .and_then(serde_json::Value::as_object)
        {
            for (parent, value) in children {
                let Some(list) = value.as_array() else {
                    continue;
                };
                let parent = parent.trim_matches('/').to_string();
                for child in list.iter().filter_map(serde_json::Value::as_str) {
                    let child = child.trim_matches('/');
                    if child.is_empty() || child.contains('/') {
                        continue;
                    }
                    derived
                        .entry(parent.clone())
                        .or_default()
                        .insert(child.to_string());
                    if parent.is_empty() {
                        names.insert(child.to_string());
                    }
                }
            }
        }
        for kind in KINDS {
            for name in listed_names(attributes, kind) {
                derived
                    .entry(String::new())
                    .or_default()
                    .insert(kind.to_string());
                derived.entry(kind.to_string()).or_default().insert(name);
            }
            if let Some(attrs) = self.metadata_attributes(kind)? {
                for name in listed_names(&attrs, kind) {
                    derived.entry(kind.to_string()).or_default().insert(name);
                }
            }
        }
        let known_tables = derived
            .get("tables")
            .map(|held| held.iter().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        for table in known_tables {
            let Some(attrs) = self.metadata_attributes(&format!("tables/{table}"))? else {
                continue;
            };
            let mut regions = Vec::new();
            match attrs.get("region") {
                Some(serde_json::Value::String(name)) => regions.push(name.clone()),
                Some(serde_json::Value::Array(list)) => {
                    for name in list.iter().filter_map(serde_json::Value::as_str) {
                        regions.push(name.to_string());
                    }
                }
                Some(serde_json::Value::Object(region)) => {
                    if let Some(path) = region.get("path").and_then(serde_json::Value::as_str) {
                        regions.push(path.to_string());
                    }
                }
                _ => {}
            }
            for region in regions {
                let region = region.trim_matches('/');
                let region = region.rsplit('/').next().unwrap_or(region);
                if region.is_empty() || region.contains('/') {
                    continue;
                }
                for kind in ["images", "labels", "shapes", "points"] {
                    if self
                        .metadata_attributes(&format!("{kind}/{region}"))?
                        .is_some()
                    {
                        derived
                            .entry(kind.to_string())
                            .or_default()
                            .insert(region.to_string());
                    }
                }
            }
        }
        for kind in KINDS {
            let elements = derived
                .get(kind)
                .map(|held| held.iter().cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            for name in elements {
                let path = format!("{kind}/{name}");
                match kind {
                    "images" | "labels" => {
                        if let Some(attrs) = self.metadata_attributes(&path)? {
                            let fields = attrs
                                .get("ome")
                                .and_then(serde_json::Value::as_object)
                                .unwrap_or(&attrs);
                            let mut paths = Vec::new();
                            collect_paths(fields, &mut paths);
                            let mut direct = BTreeSet::new();
                            for entry in paths {
                                add_relative_path(derived, &path, &entry, &mut direct);
                            }
                        }
                    }
                    "shapes" => {
                        derived
                            .entry(path)
                            .or_default()
                            .insert("shapes.parquet".to_string());
                    }
                    "points" => {
                        derived
                            .entry(path)
                            .or_default()
                            .insert("points.parquet".to_string());
                    }
                    "tables" => {
                        for slot in [
                            "X", "obs", "var", "layers", "obsm", "obsp", "varm", "varp", "uns",
                            "raw",
                        ] {
                            if self
                                .metadata_attributes(&format!("{path}/{slot}"))?
                                .is_some()
                            {
                                derived
                                    .entry(path.clone())
                                    .or_default()
                                    .insert(slot.to_string());
                            }
                        }
                        if self
                            .metadata_attributes(&format!("{path}/uns/spatialdata_attrs"))?
                            .is_some()
                        {
                            derived
                                .entry(format!("{path}/uns"))
                                .or_default()
                                .insert("spatialdata_attrs".to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn derive_parts(
        &self,
        group: &str,
    ) -> Result<Option<BTreeMap<String, BTreeSet<String>>>, String> {
        if !group.ends_with("points.parquet") {
            return Ok(None);
        }
        let mut names = BTreeSet::new();
        for index in 0..100_000u64 {
            let path = format!("{group}/part.{index}.parquet");
            match self.probe(&path).map_err(|error| error.to_string())? {
                Presence::Missing => break,
                Presence::Object { .. } => {
                    names.insert(format!("part.{index}.parquet"));
                }
            }
        }
        let mut derived = BTreeMap::new();
        derived.insert(group.to_string(), names);
        Ok(Some(derived))
    }

    fn load_consolidated(&self) -> Result<Option<BTreeMap<String, BTreeSet<String>>>, String> {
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
                let Some(bytes) = self.get(&key).map_err(|error| error.to_string())? else {
                    return Ok(None);
                };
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
        Ok(Some(hierarchy))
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

    fn metadata(&self, key: &str) -> Result<Arc<Option<MetadataEntry>>, StorageError> {
        let bucket = self.created.elapsed().as_secs() / METADATA_TTL.as_secs();
        let name = format!("{key}\u{0}{bucket}");
        let target = self.url(key);
        let client = Arc::clone(&self.client);
        let transfer = Arc::clone(&self.transfer);
        let probes = &self.probes;
        let loaded = key.to_string();
        self.metadata
            .load(name, move || {
                let fetched = client
                    .get(&target, None)
                    .map_err(|error| error.to_string())?;
                let Some(fetched) = fetched else {
                    probes
                        .lock_or_reset(|held| held.clear())
                        .insert(loaded, (Presence::Missing, Instant::now()));
                    return Ok(None);
                };
                transfer.record(fetched.bytes.len() as u64, fetched.resumed);
                let presence = Presence::Object {
                    size: Some(fetched.bytes.len() as u64),
                    etag: fetched.etag,
                    last_modified: fetched.last_modified,
                };
                probes
                    .lock_or_reset(|held| held.clear())
                    .insert(loaded, (presence.clone(), Instant::now()));
                Ok(Some(MetadataEntry {
                    bytes: fetched.bytes,
                    presence,
                }))
            })
            .map_err(StorageError::Other)
    }

    fn probe_matches(&self, key: &str, expected: &Presence) -> Result<bool, StorageError> {
        let fresh = {
            let held = self.probes.lock_or_reset(|held| held.clear());
            held.get(key)
                .filter(|(_, at)| at.elapsed() < PROBE_TTL)
                .map(|(presence, _)| presence.clone())
        };
        let current = match fresh {
            Some(presence) => presence,
            None => self.probe(key)?,
        };
        Ok(fingerprint(&current) == fingerprint(expected))
    }

    fn block(&self, key: &StoreKey) -> Result<Option<Arc<CachedBlock>>, StorageError> {
        let cache_key = key.as_str().to_string();
        if let Some(entry) = self.blocks.fetch(&cache_key) {
            if self.probe_matches(&cache_key, &entry.presence)? {
                return match entry.kind {
                    Block::Missing => Ok(None),
                    _ => Ok(Some(entry)),
                };
            }
            self.blocks.remove(&cache_key);
        }
        let target = self.url(key.as_str());
        let client = Arc::clone(&self.client);
        let transfer = Arc::clone(&self.transfer);
        let probes = &self.probes;
        let loaded = cache_key.clone();
        let entry = self
            .blocks
            .load(cache_key, move || {
                let remember = |presence: Presence| {
                    probes
                        .lock_or_reset(|held| held.clear())
                        .insert(loaded.clone(), (presence.clone(), Instant::now()));
                };
                let fetched = match client.get_bounded(&target, BLOCK_LIMIT) {
                    Ok(Some(fetched)) => fetched,
                    Ok(None) => {
                        let presence = Presence::Missing;
                        remember(presence.clone());
                        return Ok(CachedBlock {
                            presence,
                            kind: Block::Missing,
                        });
                    }
                    Err(grana_net::Error::Size { .. }) => {
                        let presence = client.probe(&target).map_err(|error| error.to_string())?;
                        remember(presence.clone());
                        return Ok(CachedBlock {
                            presence,
                            kind: Block::Ranged,
                        });
                    }
                    Err(error) => return Err(error.to_string()),
                };
                let presence = Presence::Object {
                    size: Some(fetched.bytes.len() as u64),
                    etag: fetched.etag,
                    last_modified: fetched.last_modified,
                };
                transfer.record(fetched.bytes.len() as u64, fetched.resumed);
                remember(presence.clone());
                Ok(CachedBlock {
                    presence,
                    kind: Block::Ready(Arc::new(fetched.bytes)),
                })
            })
            .map_err(StorageError::Other)?;
        match entry.kind {
            Block::Missing => Ok(None),
            _ => Ok(Some(entry)),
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

fn is_metadata(key: &str) -> bool {
    key.rsplit('/')
        .next()
        .is_some_and(|name| MARKERS.contains(&name))
}

impl ReadableStorageTraits for RemoteStore {
    fn get(&self, key: &StoreKey) -> Result<MaybeBytes, StorageError> {
        if is_metadata(key.as_str()) {
            let entry = self.metadata(key.as_str())?;
            let Some(held) = entry.as_ref() else {
                return Ok(None);
            };
            self.probes
                .lock_or_reset(|held| held.clear())
                .entry(key.as_str().to_string())
                .or_insert_with(|| (held.presence.clone(), Instant::now()));
            return Ok(Some(Bytes::from(held.bytes.clone())));
        }
        match self.block(key)? {
            Some(entry) => match &entry.kind {
                Block::Ready(block) => Ok(Some(Bytes::copy_from_slice(block))),
                Block::Ranged => Ok(self.fetch(key, None)?.map(Bytes::from)),
                Block::Missing => Ok(None),
            },
            None => Ok(None),
        }
    }

    fn get_partial_many<'a>(
        &'a self,
        key: &StoreKey,
        byte_ranges: ByteRangeIterator<'a>,
    ) -> Result<MaybeBytesIterator<'a>, StorageError> {
        let ranges = byte_ranges.collect::<Vec<_>>();
        let Some(entry) = self.block(key)? else {
            return Ok(None);
        };
        let mut values = Vec::with_capacity(ranges.len());
        match &entry.kind {
            Block::Ready(block) => {
                for range in ranges {
                    values.push(Ok(slice(block, range)?));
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
            Block::Missing => return Ok(None),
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

fn listed_names(
    attributes: &serde_json::Map<String, serde_json::Value>,
    kind: &str,
) -> Vec<String> {
    let mut names = BTreeSet::new();
    let nested = attributes.get("ome").and_then(serde_json::Value::as_object);
    for fields in [Some(attributes), nested].into_iter().flatten() {
        let Some(list) = fields.get(kind).and_then(serde_json::Value::as_array) else {
            continue;
        };
        for name in list.iter().filter_map(serde_json::Value::as_str) {
            let name = name.trim_matches('/');
            if !name.is_empty() && !name.contains('/') {
                names.insert(name.to_string());
            }
        }
    }
    names.into_iter().collect()
}

fn dict_children(
    attributes: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<BTreeSet<String>>, String> {
    if let Some(keys) = attributes.get("dict:keys") {
        let list = keys
            .as_array()
            .ok_or_else(|| "the dict:keys attribute is not a list".to_string())?;
        let mut children = BTreeSet::new();
        for (index, key) in list.iter().enumerate() {
            if !key.is_string() {
                return Err("a dict:keys entry is not a string".to_string());
            }
            children.insert(format!("item_{index}"));
        }
        return Ok(Some(children));
    }
    if let Some(keys) = attributes.get("keys") {
        let list = keys
            .as_array()
            .ok_or_else(|| "the keys attribute is not a list".to_string())?;
        let mut children = BTreeSet::new();
        for key in list {
            let key = key
                .as_str()
                .ok_or_else(|| "a keys entry is not a string".to_string())?;
            children.insert(key.to_string());
        }
        return Ok(Some(children));
    }
    Ok(None)
}

fn collect_paths(fields: &serde_json::Map<String, serde_json::Value>, out: &mut Vec<String>) {
    if let Some(multiscales) = fields
        .get("multiscales")
        .and_then(serde_json::Value::as_array)
    {
        for multiscale in multiscales {
            if let Some(datasets) = multiscale
                .get("datasets")
                .and_then(serde_json::Value::as_array)
            {
                for dataset in datasets {
                    if let Some(path) = dataset.get("path").and_then(serde_json::Value::as_str) {
                        out.push(path.to_string());
                    }
                }
            }
        }
    }
    for key in ["labels", "tables", "series"] {
        if let Some(entries) = fields.get(key).and_then(serde_json::Value::as_array) {
            for entry in entries {
                if let Some(path) = entry.as_str() {
                    out.push(path.to_string());
                }
            }
        }
    }
    if let Some(wells) = fields
        .get("plate")
        .and_then(|plate| plate.get("wells"))
        .and_then(serde_json::Value::as_array)
    {
        for well in wells {
            if let Some(path) = well.get("path").and_then(serde_json::Value::as_str) {
                out.push(path.to_string());
            }
        }
    }
    if let Some(images) = fields
        .get("well")
        .and_then(|well| well.get("images"))
        .and_then(serde_json::Value::as_array)
    {
        for image in images {
            if let Some(path) = image.get("path").and_then(serde_json::Value::as_str) {
                out.push(path.to_string());
            }
        }
    }
}

fn add_relative_path(
    derived: &mut BTreeMap<String, BTreeSet<String>>,
    group: &str,
    path: &str,
    direct: &mut BTreeSet<String>,
) {
    let components = path
        .trim_matches('/')
        .split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .collect::<Vec<_>>();
    if components.is_empty() {
        return;
    }
    let mut parent = group.to_string();
    for component in components {
        derived
            .entry(parent.clone())
            .or_default()
            .insert(component.to_string());
        if parent == group {
            direct.insert(component.to_string());
        }
        parent = if parent.is_empty() {
            component.to_string()
        } else {
            format!("{parent}/{component}")
        };
    }
}

fn json_shape(value: Option<&serde_json::Value>) -> Option<Vec<u64>> {
    value?
        .as_array()?
        .iter()
        .map(serde_json::Value::as_u64)
        .collect()
}

fn dimension_names(value: Option<&serde_json::Value>) -> Option<Vec<String>> {
    let entries = value?.as_array()?;
    entries
        .iter()
        .map(|entry| entry.as_str().map(str::to_string))
        .collect()
}

fn axis_value(name: &str) -> serde_json::Value {
    let lower = name.to_ascii_lowercase();
    let (name, kind) = match lower.as_str() {
        "x" | "y" | "z" => (lower, "space"),
        "t" | "time" => ("t".to_string(), "time"),
        "c" | "channel" => ("c".to_string(), "channel"),
        _ => (name.to_string(), "other"),
    };
    serde_json::json!({ "name": name, "type": kind })
}

fn default_axes(dimensions: usize) -> Option<Vec<serde_json::Value>> {
    let names: &[&str] = match dimensions {
        2 => &["y", "x"],
        3 => &["z", "y", "x"],
        4 => &["c", "z", "y", "x"],
        5 => &["t", "c", "z", "y", "x"],
        _ => return None,
    };
    Some(names.iter().map(|name| axis_value(name)).collect())
}

fn json_u64_array(document: &serde_json::Value, name: &str, path: &str) -> Result<Vec<u64>, Error> {
    let entries = document
        .get(name)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| Error::Metadata {
            path: path.to_string(),
            detail: format!("the zarr metadata lists no {name}"),
        })?;
    entries
        .iter()
        .map(|entry| {
            entry.as_u64().ok_or_else(|| Error::Metadata {
                path: path.to_string(),
                detail: format!("the zarr {name} holds a non-integer entry"),
            })
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn remote_metadata_cache_deduplicates_concurrent_reads() {
        let root =
            std::env::temp_dir().join(format!("grana-zarr-metadata-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let document = serde_json::json!({
            "zarr_format": 3,
            "node_type": "group",
            "attributes": { "answer": 42 }
        });
        std::fs::write(
            root.join("zarr.json"),
            serde_json::to_vec(&document).unwrap(),
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&requests);
        let served = root.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buffer = [0u8; 4096];
                let Ok(read) = stream.read(&mut buffer) else {
                    continue;
                };
                let request = String::from_utf8_lossy(&buffer[..read]);
                let mut lines = request.lines();
                let Some(first) = lines.next() else {
                    continue;
                };
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("/");
                let path = path.split('?').next().unwrap_or("/");
                counted.fetch_add(1, Ordering::Relaxed);
                let file = served.join(path.trim_start_matches('/'));
                let response = if file.is_file() {
                    let bytes = std::fs::read(&file).unwrap_or_default();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"{}\"\r\nConnection: close\r\n\r\n",
                        bytes.len(),
                        bytes.len()
                    );
                    let mut out = head.into_bytes();
                    if method != "HEAD" {
                        out.extend_from_slice(&bytes);
                    }
                    out
                } else {
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_vec()
                };
                let _ = stream.write_all(&response);
            }
        });
        let url = format!("http://{address}");
        let remote = super::Root::remote(&url).unwrap();
        let workers = (0..8)
            .map(|_| {
                let remote = remote.clone();
                std::thread::spawn(move || {
                    let attributes = crate::zarr::hcs::attributes(&remote, "/").unwrap();
                    attributes.get("answer").and_then(serde_json::Value::as_u64)
                })
            })
            .collect::<Vec<_>>();
        for worker in workers {
            assert_eq!(worker.join().unwrap(), Some(42));
        }
        assert_eq!(requests.load(Ordering::Relaxed), 1);
        let again = crate::zarr::hcs::attributes(&remote, "/").unwrap();
        assert_eq!(
            again.get("answer").and_then(serde_json::Value::as_u64),
            Some(42)
        );
        assert_eq!(requests.load(Ordering::Relaxed), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
