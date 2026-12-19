use std::path::{Path, PathBuf};

use crate::error::{Error, Format};
use crate::file::Store;

pub(crate) enum Bytes {
    File(Store),
    Memory(Vec<u8>),
}

pub(crate) struct Source {
    path: PathBuf,
    bytes: Bytes,
}

impl Source {
    pub(crate) fn open(path: &Path) -> Result<Self, Error> {
        let store = Store::open(Format::Dicom, path)?;
        Ok(Self {
            path: path.to_path_buf(),
            bytes: Bytes::File(store),
        })
    }

    pub(crate) fn memory(path: &Path, bytes: Vec<u8>) -> Self {
        Self {
            path: path.to_path_buf(),
            bytes: Bytes::Memory(bytes),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn len(&self) -> u64 {
        match &self.bytes {
            Bytes::File(store) => store.length(),
            Bytes::Memory(bytes) => bytes.len() as u64,
        }
    }

    pub(crate) fn read(&self, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
        match &self.bytes {
            Bytes::File(store) => store.read(offset, length),
            Bytes::Memory(bytes) => {
                let Some(end) = offset.checked_add(length as u64) else {
                    return Err(self.fault("the byte range overflows"));
                };
                let start =
                    usize::try_from(offset).map_err(|_| self.fault("the offset overflows"))?;
                let end = usize::try_from(end).map_err(|_| self.fault("the range overflows"))?;
                bytes
                    .get(start..end)
                    .map(<[u8]>::to_vec)
                    .ok_or_else(|| self.fault("the file ended before the requested range"))
            }
        }
    }

    pub(crate) fn fault(&self, detail: &str) -> Error {
        Error::metadata(Format::Dicom, &self.path, detail)
    }

    pub(crate) fn read_error(&self, detail: &str) -> Error {
        Error::read(Format::Dicom, &self.path, detail)
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        match self.bytes {
            Bytes::Memory(bytes) => bytes,
            Bytes::File(_) => panic!("only an in-memory DICOM source exposes its bytes"),
        }
    }
}
