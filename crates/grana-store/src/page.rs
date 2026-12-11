use std::any::Any;
use std::io::{Read, Seek, Write};
use std::marker::PhantomData;
use std::sync::Arc;

use crate::digest::{Digest, DigestWriter};
use crate::error::Error;
use crate::store::SpillStore;

pub trait Payload: Send + Sync + 'static {
    fn encode(&self) -> Vec<u8>;

    fn encode_to(&self, sink: &mut dyn Write) -> std::io::Result<()> {
        sink.write_all(&self.encode())
    }

    fn stored_bytes(&self) -> u64;

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync>;
}

fn digest_of(payload: &dyn Payload) -> Digest {
    let mut sink = DigestWriter::new();
    payload
        .encode_to(&mut sink)
        .expect("a digest sink never fails");
    sink.finish()
}

pub trait Decode: Payload + Sized {
    fn decode(bytes: &[u8]) -> Option<Self>;

    fn decode_reader<S: Read>(source: &mut S, length: usize) -> Option<Self> {
        let mut bytes = Vec::new();
        source
            .take(length as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() != length {
            return None;
        }
        Self::decode(&bytes)
    }

    fn validate<S: Read + Seek>(source: &mut S) -> bool {
        let Ok(length) = source.seek(std::io::SeekFrom::End(0)) else {
            return false;
        };
        let Ok(length) = usize::try_from(length) else {
            return false;
        };
        if source.seek(std::io::SeekFrom::Start(0)).is_err() {
            return false;
        }
        Self::decode_reader(source, length).is_some()
    }
}

pub struct StoreId<T> {
    raw: u32,
    payload: PhantomData<fn() -> T>,
}

impl<T> StoreId<T> {
    pub(crate) fn new(raw: u32) -> Self {
        Self {
            raw,
            payload: PhantomData,
        }
    }

    pub(crate) fn raw(self) -> u32 {
        self.raw
    }
}

impl<T> Clone for StoreId<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for StoreId<T> {}

impl<T> PartialEq for StoreId<T> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl<T> Eq for StoreId<T> {}

impl<T> std::hash::Hash for StoreId<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.raw.hash(state);
    }
}

impl<T> std::fmt::Debug for StoreId<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_tuple("StoreId").field(&self.raw).finish()
    }
}

pub struct Page<T> {
    store: Arc<SpillStore>,
    id: StoreId<T>,
}

impl<T: Decode> Page<T> {
    pub fn stored(store: &Arc<SpillStore>, payload: T) -> Result<Arc<Self>, Error> {
        let id = store.insert(payload)?;
        Ok(Arc::new(Self {
            store: Arc::clone(store),
            id,
        }))
    }

    pub fn from_spill(store: &Arc<SpillStore>, id: StoreId<T>) -> Arc<Self> {
        Arc::new(Self {
            store: Arc::clone(store),
            id,
        })
    }

    pub fn load(&self) -> Result<Arc<T>, Error> {
        self.store.load(self.id)
    }

    pub fn bytes(&self) -> Result<u64, Error> {
        Ok(self.store.bytes(self.id.raw())?.unwrap_or_default())
    }

    pub fn source(&self) -> crate::store::Source {
        self.store.source(self.id.raw())
    }

    pub fn seekable_source(&self) -> Result<Option<(u64, crate::store::RangeReader)>, Error> {
        self.store.seekable_source(self.id.raw())
    }
}

impl<T> Drop for Page<T> {
    fn drop(&mut self) {
        self.store.release(self.id.raw());
    }
}

pub enum Stored<T> {
    Resident(Arc<T>),
    Paged(Arc<Page<T>>),
}

impl<T: Decode> Stored<T> {
    pub fn resident(payload: T) -> Self {
        Self::Resident(Arc::new(payload))
    }

    pub fn paged(store: &Arc<SpillStore>, payload: T) -> Result<Self, Error> {
        Ok(Self::Paged(Page::stored(store, payload)?))
    }

    pub fn from_spill(store: &Arc<SpillStore>, id: StoreId<T>) -> Self {
        Self::Paged(Page::from_spill(store, id))
    }

    pub fn load(&self) -> Result<Arc<T>, Error> {
        match self {
            Self::Resident(payload) => Ok(Arc::clone(payload)),
            Self::Paged(page) => page.load(),
        }
    }

    pub fn bytes(&self) -> Result<u64, Error> {
        match self {
            Self::Resident(payload) => Ok(payload.stored_bytes()),
            Self::Paged(page) => page.bytes(),
        }
    }

    pub fn replace(&self, payload: T) -> Result<Self, Error> {
        Ok(match self {
            Self::Resident(_) => Self::resident(payload),
            Self::Paged(page) => Self::paged(&page.store(), payload)?,
        })
    }
}

impl<T> Page<T> {
    pub fn store(&self) -> Arc<SpillStore> {
        Arc::clone(&self.store)
    }

    pub fn digest(&self) -> Result<Digest, Error> {
        self.store.digest(self.id.raw())?.ok_or(Error::Unknown)
    }
}

impl<T> Clone for Stored<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Resident(payload) => Self::Resident(Arc::clone(payload)),
            Self::Paged(page) => Self::Paged(Arc::clone(page)),
        }
    }
}

impl<T: Decode + std::fmt::Debug> std::fmt::Debug for Stored<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Resident(payload) => formatter.debug_tuple("Resident").field(payload).finish(),
            Self::Paged(page) => formatter
                .debug_struct("Paged")
                .field("bytes", &page.bytes().ok())
                .finish(),
        }
    }
}

impl<T: Payload + PartialEq> PartialEq for Stored<T> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Resident(left), Self::Resident(right)) => {
                Arc::ptr_eq(left, right) || left == right
            }
            (Self::Paged(left), Self::Paged(right)) => {
                Arc::ptr_eq(left, right) || digests_equal(left, right)
            }
            (Self::Resident(payload), Self::Paged(page))
            | (Self::Paged(page), Self::Resident(payload)) => page
                .digest()
                .is_ok_and(|digest| digest == digest_of(payload.as_ref())),
        }
    }
}

fn digests_equal(left: &Page<impl Payload>, right: &Page<impl Payload>) -> bool {
    match (left.digest(), right.digest()) {
        (Ok(wanted), Ok(held)) => wanted == held,
        (Err(error), _) | (_, Err(error)) => {
            grana_log::alert!("the stored pages cannot be compared: {error}");
            false
        }
    }
}
