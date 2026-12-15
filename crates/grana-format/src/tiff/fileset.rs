use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use grana_ome::{Image as OmeImage, TiffData};
use grana_store::{Pages, Pool};
use grana_sync::Mutex;

use crate::tiff::directory::{self, Directory, Header};
use crate::tiff::error::Error;
use crate::tiff::page::Page;
use crate::tiff::store::{Handles, Store};
use crate::tiff::tag::TAG_IMAGE_DESCRIPTION;

const MEMO_LIMIT: usize = 1 << 16;

const EXTENSIONS: [&str; 5] = ["tif", "tiff", "tf2", "tf8", "btf"];

type PageCache = Pages<(u64, usize, usize), Page, Error>;
type MemoKey = (PathBuf, u64);

static PROBED: OnceLock<Mutex<HashMap<MemoKey, Option<String>>>> = OnceLock::new();

fn pages() -> &'static PageCache {
    static PAGES: OnceLock<PageCache> = OnceLock::new();
    PAGES.get_or_init(|| PageCache::pooled(Pool::Page, |page| page.bytes()))
}

pub(crate) struct File {
    pub(crate) path: PathBuf,
    pub(crate) store: Store,
    pub(crate) header: Header,
    pub(crate) ifds: Vec<u64>,
    first: Directory,
    identity: u64,
}

impl File {
    pub(crate) fn open(path: &Path) -> Result<Self, Error> {
        Self::open_with(path, None)
    }

    fn open_with(path: &Path, handles: Option<Arc<Handles>>) -> Result<Self, Error> {
        let store = match handles {
            Some(handles) => Store::open_with(path, handles)?,
            None => Store::open(path)?,
        };
        let header = directory::header(&store, path)?;
        let ifds = Directory::chain(&store, &header, path)?;
        let first = ifds
            .first()
            .map(|offset| Directory::read(&store, &header, *offset, path))
            .transpose()?
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Tiff,
                    path,
                    "the file holds no TIFF directory",
                )
            })?;
        let identity = store.identity();
        Ok(Self {
            path: path.to_path_buf(),
            store,
            header,
            ifds,
            first,
            identity,
        })
    }

    pub(crate) fn identity(&self) -> u64 {
        self.identity
    }

    pub(crate) fn page(&self, page: usize, level: usize) -> Result<Arc<Page>, Error> {
        let key = (self.identity, page, level);
        pages().load(key, || {
            let offset = self.offset(page, level)?;
            let directory = Directory::read(&self.store, &self.header, offset, &self.path)?;
            Page::new(&directory, &self.store, self.header.big_endian, &self.path)
        })
    }

    fn offset(&self, page: usize, level: usize) -> Result<u64, Error> {
        if level == 0 {
            return self.ifds.get(page).copied().ok_or_else(|| {
                crate::error::Error::read(
                    crate::error::Format::Tiff,
                    &self.path,
                    "the TIFF page is missing",
                )
            });
        }
        let base = self.page(page, 0)?;
        base.sub_ifds.get(level - 1).copied().ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Tiff,
                &self.path,
                "a TIFF page carries no reduced resolution image",
            )
        })
    }

    pub(crate) fn directory(&self) -> &Directory {
        &self.first
    }

    pub(crate) fn page_count(&self) -> usize {
        self.ifds.len()
    }
}

pub(crate) struct Fileset {
    path: PathBuf,
    members: Vec<File>,
    names: HashMap<String, usize>,
    signatures: HashMap<String, usize>,
}

impl Fileset {
    pub(crate) fn open(
        root: File,
        signature: Option<String>,
        ome: Option<&OmeImage>,
    ) -> Result<Self, Error> {
        let path = root.path.clone();
        let directory = path.parent().unwrap_or_else(|| Path::new("."));
        let inside_root = std::fs::canonicalize(directory).ok();
        let mut names = HashMap::new();
        let mut signatures = HashMap::new();
        let mut members = Vec::new();
        if let Some(signature) = &signature {
            signatures.insert(signature.clone(), 0);
        }
        record_name(&mut names, &path, 0);
        let handles = root.store.handles();
        members.push(root);
        let mut unresolved = Vec::new();
        for block in ome.map_or(&[][..], |ome| ome.tiff_data.as_slice()) {
            if block
                .uuid
                .as_deref()
                .is_some_and(|signature| signatures.contains_key(signature))
            {
                continue;
            }
            if let Some(name) = block.file.as_deref()
                && !named(&path, name)
                && !known(&names, name)
            {
                let sibling = directory.join(name);
                if !sibling.is_file() {
                    if block.uuid.is_none() {
                        return Err(crate::error::Error::metadata(
                            crate::error::Format::Tiff,
                            &path,
                            format!("the OME-TIFF series names the missing file `{name}`"),
                        ));
                    }
                } else {
                    let contained = inside_root.as_ref().is_some_and(|held_root| {
                        std::fs::canonicalize(&sibling)
                            .is_ok_and(|held| held.starts_with(held_root))
                    });
                    if !contained {
                        return Err(crate::error::Error::metadata(
                            crate::error::Format::Tiff,
                            &path,
                            format!(
                                "the OME-TIFF series names the file `{name}` outside its directory"
                            ),
                        ));
                    }
                    let index = members.len();
                    let file = File::open_with(&sibling, Some(Arc::clone(&handles)))?;
                    let signature = identify(&file).map_err(|detail| {
                        crate::error::Error::metadata(crate::error::Format::Tiff,
                            &path,
                            format!(
                                "the OME-TIFF file `{name}` carries no readable OME metadata: {detail}"
                            ),
                        )
                    })?;
                    if let Some(signature) = &signature
                        && let Some(held) = signatures.insert(signature.clone(), index)
                    {
                        return Err(crate::error::Error::metadata(
                            crate::error::Format::Tiff,
                            &path,
                            format!(
                                "the OME-TIFF files `{}` and `{name}` declare one UUID",
                                members[held].path.display()
                            ),
                        ));
                    }
                    record_name(&mut names, &sibling, index);
                    names.insert(name.to_string(), index);
                    members.push(file);
                }
            }
            if let Some(signature) = block.uuid.as_deref()
                && !signatures.contains_key(signature)
                && !unresolved.iter().any(|held: &String| held == signature)
            {
                unresolved.push(signature.to_string());
            }
        }
        if !unresolved.is_empty() {
            scan(
                directory,
                &handles,
                &mut members,
                &mut names,
                &mut signatures,
                &mut unresolved,
            )?;
            if let Some(missing) = unresolved.first() {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Tiff,
                    &path,
                    format!("the OME-TIFF series references the missing UUID `{missing}`"),
                ));
            }
        }
        Ok(Self {
            path,
            members,
            names,
            signatures,
        })
    }

    pub(crate) fn root(&self) -> &File {
        &self.members[0]
    }

    pub(crate) fn file(&self, index: usize) -> &File {
        &self.members[index]
    }

    pub(crate) fn count(&self) -> usize {
        self.members.len()
    }

    pub(crate) fn stamp(&self) -> u64 {
        let mut digests = self
            .members
            .iter()
            .map(|member| member.identity)
            .collect::<Vec<_>>();
        digests.sort_unstable();
        digests.iter().fold(grana_file::START, |hash, digest| {
            grana_file::mix(hash, *digest)
        })
    }

    pub(crate) fn resolve(&self, block: &TiffData) -> Result<usize, Error> {
        if let Some(signature) = block.uuid.as_deref() {
            return self.signatures.get(signature).copied().ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Tiff,
                    &self.path,
                    format!("the OME-TIFF series references the missing UUID `{signature}`"),
                )
            });
        }
        if let Some(name) = block.file.as_deref() {
            if named(&self.path, name) {
                return Ok(0);
            }
            if let Some(index) = self.names.get(name) {
                return Ok(*index);
            }
            if let Some(bare) = Path::new(name).file_name().and_then(|held| held.to_str())
                && let Some(index) = self.names.get(bare)
            {
                return Ok(*index);
            }
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                &self.path,
                format!("the OME-TIFF series names the missing file `{name}`"),
            ));
        }
        Ok(0)
    }
}

fn scan(
    directory: &Path,
    handles: &Arc<Handles>,
    members: &mut Vec<File>,
    names: &mut HashMap<String, usize>,
    signatures: &mut HashMap<String, usize>,
    unresolved: &mut Vec<String>,
) -> Result<(), Error> {
    let entries = fs::read_dir(directory).map_err(|error| {
        crate::error::Error::read(crate::error::Format::Tiff, directory, error.to_string())
    })?;
    let held = members
        .iter()
        .map(|member| member.path.clone())
        .collect::<std::collections::HashSet<_>>();
    let mut candidates = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            crate::error::Error::read(crate::error::Format::Tiff, directory, error.to_string())
        })?;
        let path = entry.path();
        if !path.is_file() || held.contains(&path) {
            continue;
        }
        let is_tiff_extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()));
        if is_tiff_extension {
            candidates.push(path);
        }
    }
    candidates.sort();
    for candidate in candidates {
        if unresolved.is_empty() {
            break;
        }
        if !looks_like_tiff(&candidate)? {
            continue;
        }
        let Some(signature) = signature(&candidate, handles)? else {
            continue;
        };
        if !unresolved.contains(&signature) {
            continue;
        }
        if let Some(held) = signatures.get(&signature) {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                &members[*held].path,
                format!(
                    "the OME-TIFF files `{}` and `{}` declare one UUID",
                    members[*held].path.display(),
                    candidate.display()
                ),
            ));
        }
        let file = File::open_with(&candidate, Some(Arc::clone(handles)))?;
        let index = members.len();
        signatures.insert(signature.clone(), index);
        record_name(names, &candidate, index);
        unresolved.retain(|held| *held != signature);
        members.push(file);
    }
    Ok(())
}

fn looks_like_tiff(path: &Path) -> Result<bool, Error> {
    use std::io::Read;
    let mut file = fs::File::open(path).map_err(|error| {
        crate::error::Error::open(crate::error::Format::Tiff, path, error.to_string())
    })?;
    let mut head = [0u8; 2];
    match file.read_exact(&mut head) {
        Ok(()) => Ok(&head == b"II" || &head == b"MM"),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(crate::error::Error::read(
            crate::error::Format::Tiff,
            path,
            error.to_string(),
        )),
    }
}

fn signature(path: &Path, handles: &Arc<Handles>) -> Result<Option<String>, Error> {
    let metadata = fs::metadata(path).map_err(|error| {
        crate::error::Error::open(crate::error::Format::Tiff, path, error.to_string())
    })?;
    let key = (
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
        grana_file::identity(path, &metadata),
    );
    let memo = PROBED.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(held) = memo.lock_or_reset(|held| held.clear()).get(&key) {
        return Ok(held.clone());
    }
    let store = Store::open_with(path, Arc::clone(handles))?;
    let header = directory::header(&store, path)?;
    let directory = Directory::read(&store, &header, header.first, path)?;
    let description = directory.ascii(&store, TAG_IMAGE_DESCRIPTION, path)?;
    let signature = grana_ome::parse(description.as_deref().unwrap_or_default())
        .map_err(|detail| crate::error::Error::metadata(crate::error::Format::Tiff, path, detail))?
        .uuid;
    let mut memo = memo.lock_or_reset(|held| held.clear());
    if memo.len() >= MEMO_LIMIT {
        memo.clear();
    }
    memo.insert(key, signature.clone());
    Ok(signature)
}

fn identify(file: &File) -> Result<Option<String>, String> {
    let description = file
        .directory()
        .ascii(&file.store, TAG_IMAGE_DESCRIPTION, &file.path)
        .map_err(|error| error.to_string())?;
    let metadata = grana_ome::parse(description.as_deref().unwrap_or_default())
        .map_err(|error| error.to_string())?;
    Ok(metadata.uuid)
}

fn record_name(names: &mut HashMap<String, usize>, path: &Path, index: usize) {
    if let Some(name) = path.file_name().and_then(|held| held.to_str()) {
        names.entry(name.to_string()).or_insert(index);
    }
}

fn known(names: &HashMap<String, usize>, file: &str) -> bool {
    if names.contains_key(file) {
        return true;
    }
    Path::new(file)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| names.contains_key(name))
}

fn named(path: &Path, file: &str) -> bool {
    let held = path.file_name().and_then(|held| held.to_str());
    if held == Some(file) {
        return true;
    }
    let bare = Path::new(file).file_name().and_then(|name| name.to_str());
    held.is_some() && held == bare
}
