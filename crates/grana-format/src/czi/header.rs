use std::path::Path;

use crate::czi::Error;
use crate::czi::binary::i64_at;
use crate::czi::segment;
use crate::czi::store::Store;

const FILE_NAME: &[u8] = b"ZISRAWFILE";
const HEADER_DATA: usize = 80;

pub(crate) struct Header {
    pub(crate) directory: u64,
    pub(crate) metadata: u64,
}

pub(crate) fn read(store: &Store, path: &Path) -> Result<Header, Error> {
    let segment = segment::read(store, 0, path)?;
    if !segment.is(FILE_NAME) {
        return Err(crate::error::Error::open(
            crate::error::Format::Czi,
            path,
            "the file does not start with ZISRAWFILE",
        ));
    }
    let data = store.read(segment.data_offset(), HEADER_DATA)?;
    let major = i64_at(&data, 0).ok_or_else(|| {
        crate::error::Error::open(
            crate::error::Format::Czi,
            path,
            "the file header is truncated",
        )
    })?;
    if major != 1 {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Czi,
            path,
            format!("the CZI file version {major} is not supported"),
        ));
    }
    let directory = i64_at(&data, 52)
        .filter(|position| *position > 0)
        .ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "the file header has no subblock directory",
            )
        })?;
    let metadata = i64_at(&data, 60)
        .filter(|position| *position >= 0)
        .ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "the file header has an invalid metadata position",
            )
        })?;
    Ok(Header {
        directory: directory as u64,
        metadata: metadata as u64,
    })
}
