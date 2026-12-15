use crate::nd2::Error;
use crate::nd2::codec;
use crate::nd2::container;
use crate::nd2::store::Store;

#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameChunk {
    pub(crate) payload_offset: u64,
    pub(crate) data_len: u64,
}

pub(crate) fn frame_chunk(
    store: &Store,
    chunk_offset: u64,
    frame: u32,
) -> Result<FrameChunk, Error> {
    let path = store.path();
    let name = format!("ImageDataSeq|{frame}!");
    let found = container::header(store, chunk_offset)?;
    if found.name != name {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Nd2,
            path,
            format!(
                "the chunk index says '{name}' but the chunk is '{}'",
                found.name
            ),
        ));
    }
    if found.payload_offset.saturating_add(found.data_len) > store.length() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Nd2,
            path,
            format!("frame chunk {name} extends past the end of the file"),
        ));
    }
    Ok(FrameChunk {
        payload_offset: found.payload_offset,
        data_len: found.data_len,
    })
}

pub(crate) fn raw(
    store: &Store,
    chunk: &FrameChunk,
    frame: u32,
    frame_bytes: usize,
) -> Result<Vec<u8>, Error> {
    let path = store.path();
    if chunk.data_len < 8 {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Nd2,
            path,
            format!("frame {frame} holds no pixel block"),
        ));
    }
    let available = usize::try_from(chunk.data_len - 8).map_err(|_| {
        crate::error::Error::metadata(
            crate::error::Format::Nd2,
            path,
            format!("frame {frame} is too large"),
        )
    })?;
    if available < frame_bytes {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Nd2,
            path,
            format!(
                "frame {frame} holds {} bytes and its geometry needs {frame_bytes}",
                chunk.data_len - 8
            ),
        ));
    }
    store.read(chunk.payload_offset + 8, frame_bytes)
}

pub(crate) struct DecodedPlane {
    pub width: u32,
    pub height: u32,
    pub components: u32,
    pub bit_depth: u8,
    pub sample_bytes: usize,
    pub data: Vec<u8>,
}

pub(crate) fn codestream(data: &[u8], path: &std::path::Path) -> Result<DecodedPlane, Error> {
    let decoded = crate::jpeg2000::decode(data).map_err(|detail| {
        crate::error::Error::read(
            crate::error::Format::Nd2,
            path,
            format!("the JPEG 2000 codestream is invalid: {detail}"),
        )
    })?;
    Ok(DecodedPlane {
        width: decoded.width,
        height: decoded.height,
        components: decoded.components,
        bit_depth: decoded.bit_depth,
        sample_bytes: decoded.sample_bytes,
        data: decoded.data,
    })
}

pub(crate) fn decoded(
    store: &Store,
    chunk: &FrameChunk,
    frame: u32,
    frame_bytes: usize,
) -> Result<Vec<u8>, Error> {
    let path = store.path();
    if chunk.data_len < 8 {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Nd2,
            path,
            format!("frame {frame} holds no pixel block"),
        ));
    }
    let packed_len = usize::try_from(chunk.data_len - 8).map_err(|_| {
        crate::error::Error::metadata(
            crate::error::Format::Nd2,
            path,
            format!("frame {frame} is too large"),
        )
    })?;
    let packed = store.read(chunk.payload_offset + 8, packed_len)?;
    codec::inflate(&packed, frame_bytes)
        .map_err(|detail| crate::error::Error::read(crate::error::Format::Nd2, path, detail))
}
