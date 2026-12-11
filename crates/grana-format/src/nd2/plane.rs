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
        return Err(Error::metadata(
            path,
            format!(
                "the chunk index says '{name}' but the chunk is '{}'",
                found.name
            ),
        ));
    }
    if found.payload_offset.saturating_add(found.data_len) > store.length() {
        return Err(Error::metadata(
            path,
            format!("frame chunk {name} extends past the end of the file"),
        ));
    }
    Ok(FrameChunk {
        payload_offset: found.payload_offset,
        data_len: found.data_len,
    })
}

pub(crate) fn raw(store: &Store, chunk: &FrameChunk, frame_bytes: usize) -> Result<Vec<u8>, Error> {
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
    let image = dicom_toolkit_jpeg2000::Image::new(
        data,
        &dicom_toolkit_jpeg2000::DecodeSettings::default(),
    )
    .map_err(|error| {
        Error::read(
            path,
            format!("the JPEG 2000 codestream is invalid: {error}"),
        )
    })?;
    let raw = image.decode_native().map_err(|error| {
        Error::read(
            path,
            format!("the JPEG 2000 codestream is invalid: {error}"),
        )
    })?;
    Ok(DecodedPlane {
        width: raw.width,
        height: raw.height,
        components: u32::from(raw.num_components),
        bit_depth: raw.bit_depth,
        sample_bytes: usize::from(raw.bytes_per_sample),
        data: raw.data,
    })
}

pub(crate) fn jp2(
    store: &Store,
    chunk: &FrameChunk,
    frame: u32,
    width: u32,
    height: u32,
    components: u32,
    sample_bytes: usize,
) -> Result<Vec<u8>, Error> {
    let path = store.path();
    if chunk.data_len < 8 {
        return Err(Error::metadata(
            path,
            format!("frame {frame} holds no pixel block"),
        ));
    }
    let packed_len = usize::try_from(chunk.data_len - 8)
        .map_err(|_| Error::metadata(path, format!("frame {frame} is too large")))?;
    let packed = store.read(chunk.payload_offset + 8, packed_len)?;
    let decoded = codestream(&packed, path)?;
    let rows = u64::from(width)
        .checked_mul(u64::from(components))
        .and_then(|samples| samples.checked_mul(sample_bytes as u64));
    if decoded.width != width
        || decoded.height != height
        || decoded.components != components
        || decoded.sample_bytes != sample_bytes
        || rows.is_none_or(|row| decoded.data.len() as u64 != row * u64::from(height))
    {
        return Err(Error::metadata(
            path,
            format!(
                "frame {frame} decodes to {} by {} with {} components instead of {width} by {height} with {components}",
                decoded.width, decoded.height, decoded.components
            ),
        ));
    }
    Ok(decoded.data)
}

pub(crate) fn decoded(
    store: &Store,
    chunk: &FrameChunk,
    frame: u32,
    frame_bytes: usize,
) -> Result<Vec<u8>, Error> {
    let path = store.path();
    if chunk.data_len < 8 {
        return Err(Error::metadata(
            path,
            format!("frame {frame} holds no pixel block"),
        ));
    }
    let packed_len = usize::try_from(chunk.data_len - 8)
        .map_err(|_| Error::metadata(path, format!("frame {frame} is too large")))?;
    let packed = store.read(chunk.payload_offset + 8, packed_len)?;
    codec::inflate(&packed, frame_bytes).map_err(|detail| Error::read(path, detail))
}
