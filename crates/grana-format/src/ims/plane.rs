use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use grana_base::sync::Mutex;
use grana_core::VoxelFormat;
use hdf5_pure::{Datatype, DatatypeByteOrder, Layout};

use crate::ims::Error;
use crate::ims::codec;
use crate::ims::store::Store;

const MAX_CHUNK_BYTES: u64 = 256 << 20;
const CACHE_BYTES: usize = 64 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChunkRef {
    offset: [u64; 3],
    address: u64,
    size: u64,
    mask: u32,
}

enum Storage {
    Contiguous {
        address: u64,
    },
    Chunked {
        chunk: [u64; 3],
        chunks: HashMap<(u64, u64, u64), ChunkRef>,
        filters: Vec<(u16, Vec<u32>)>,
        fill: Vec<u8>,
    },
    Library,
}

pub(crate) struct PlaneDataset {
    path: String,
    shape: [u64; 3],
    format: VoxelFormat,
    big_endian: bool,
    storage: Storage,
}

pub(crate) struct ChunkCache {
    inner: Mutex<CacheInner>,
}

#[derive(Default)]
struct CacheInner {
    entries: HashMap<u64, Arc<Vec<u8>>>,
    order: VecDeque<u64>,
    bytes: usize,
}

impl ChunkCache {
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(CacheInner::default()),
        }
    }

    fn get(&self, address: u64) -> Option<Arc<Vec<u8>>> {
        let inner = self.inner.lock_or_reset(|inner| inner.clear());
        inner.entries.get(&address).cloned()
    }

    fn put(&self, address: u64, data: Arc<Vec<u8>>) {
        if data.len() > CACHE_BYTES {
            return;
        }
        let mut inner = self.inner.lock_or_reset(|inner| inner.clear());
        if let Some(old) = inner.entries.insert(address, Arc::clone(&data)) {
            inner.bytes -= old.len();
        } else {
            inner.order.push_back(address);
        }
        inner.bytes += data.len();
        while inner.bytes > CACHE_BYTES {
            let Some(oldest) = inner.order.pop_front() else {
                break;
            };
            if let Some(evicted) = inner.entries.remove(&oldest) {
                inner.bytes -= evicted.len();
            }
        }
    }
}

impl CacheInner {
    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }
}

pub(crate) fn voxel_format(datatype: &Datatype) -> Option<(VoxelFormat, bool)> {
    match datatype {
        Datatype::FixedPoint {
            size,
            byte_order,
            layout,
        } => {
            let big_endian = matches!(byte_order, DatatypeByteOrder::BigEndian);
            let format = match (size, layout.signed) {
                (1, false) => VoxelFormat::U8,
                (1, true) => VoxelFormat::I8,
                (2, false) => VoxelFormat::U16,
                (2, true) => VoxelFormat::I16,
                (4, false) => VoxelFormat::U32,
                (4, true) => VoxelFormat::I32,
                (8, false) => VoxelFormat::U64,
                (8, true) => VoxelFormat::I64,
                _ => return None,
            };
            Some((format, big_endian))
        }
        Datatype::FloatingPoint {
            size, byte_order, ..
        } => {
            let big_endian = matches!(byte_order, DatatypeByteOrder::BigEndian);
            let format = match size {
                4 => VoxelFormat::F32,
                8 => VoxelFormat::F64,
                _ => return None,
            };
            Some((format, big_endian))
        }
        _ => None,
    }
}

impl PlaneDataset {
    pub(crate) fn open(store: &Store, path: &str) -> Result<Self, Error> {
        let file_path = store.path();
        let dataset = store.h5().dataset(path).map_err(|error| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                file_path,
                format!("{path}: {error}"),
            )
        })?;
        let shape = dataset.shape().map_err(|error| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                file_path,
                format!("{path}: {error}"),
            )
        })?;
        let rank = shape.len();
        let shape: [u64; 3] = match shape.as_slice() {
            [z, y, x] => [*z, *y, *x],
            [y, x] => [1, *y, *x],
            other => {
                return Err(crate::error::Error::read(
                    crate::error::Format::Ims,
                    file_path,
                    format!("{path}: shape {other:?}, expected (z, y, x)"),
                ));
            }
        };
        let datatype = dataset.datatype().map_err(|error| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                file_path,
                format!("{path}: {error}"),
            )
        })?;
        let (format, big_endian) = voxel_format(&datatype).ok_or_else(|| {
            crate::error::Error::unsupported(
                crate::error::Format::Ims,
                file_path,
                format!("{path}: sample type {datatype}"),
            )
        })?;
        let fill = fill_bytes(store, path, &dataset, format, big_endian)?;
        let storage = match dataset.layout().map_err(|error| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                file_path,
                format!("{path}: {error}"),
            )
        })? {
            Layout::Contiguous {
                address: Some(address),
                ..
            } => Storage::Contiguous { address },
            Layout::Chunked { chunk_shape, .. } if chunk_shape.len() == rank => {
                chunked_storage(store, path, &dataset, &chunk_shape, format, fill.clone())?
            }
            _ => Storage::Library,
        };
        let file_len = store.length();
        let outside = |detail: String| {
            crate::error::Error::read(crate::error::Format::Ims, file_path, detail)
        };
        match &storage {
            Storage::Contiguous { address } => {
                let needed = shape[0]
                    .checked_mul(shape[1])
                    .and_then(|cells| cells.checked_mul(shape[2]))
                    .and_then(|cells| cells.checked_mul(format.bytes() as u64))
                    .ok_or_else(|| outside(format!("{path}: plane size overflows")))?;
                if address.checked_add(needed).is_none_or(|end| end > file_len) {
                    return Err(outside(format!(
                        "{path}: the plane data runs past the end of the {file_len}-byte file (truncated)"
                    )));
                }
            }
            Storage::Chunked { chunks, .. } => {
                for chunk in chunks.values() {
                    if chunk
                        .address
                        .checked_add(chunk.size)
                        .is_none_or(|end| end > file_len)
                    {
                        return Err(outside(format!(
                            "{path}: chunk {:?} runs past the end of the {file_len}-byte file (truncated)",
                            chunk.offset
                        )));
                    }
                }
            }
            Storage::Library => {}
        }
        Ok(Self {
            path: path.to_string(),
            shape,
            format,
            big_endian,
            storage,
        })
    }

    pub(crate) fn shape(&self) -> [u64; 3] {
        self.shape
    }

    pub(crate) fn format(&self) -> VoxelFormat {
        self.format
    }

    pub(crate) fn read_region(
        &self,
        store: &Store,
        cache: &ChunkCache,
        z: u64,
        region: (u64, u64, u64, u64),
        full: (u64, u64),
    ) -> Result<Vec<u8>, Error> {
        let path = store.path();
        let (rx, ry, rw, rh) = region;
        let (width, height) = full;
        let [sz, sy, sx] = self.shape;
        if z >= sz || width > sx || height > sy {
            return Err(crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!(
                    "{}: plane z={z} {width}x{height} outside the stored extent {sz}x{sy}x{sx}",
                    self.path
                ),
            ));
        }
        let inside = rx.checked_add(rw).is_some_and(|end| end <= width)
            && ry.checked_add(rh).is_some_and(|end| end <= height)
            && rw > 0
            && rh > 0;
        if !inside {
            return Err(crate::error::Error::region(
                crate::error::Format::Ims,
                path,
                format!("region {rx},{ry},{rw},{rh} is outside the {width} x {height} plane"),
            ));
        }
        let bps = self.format.bytes() as u64;
        let row = usize::try_from(rw.checked_mul(bps).ok_or_else(|| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                "the requested row overflows",
            )
        })?)
        .map_err(|_| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                "the requested row overflows",
            )
        })?;
        let mut out = vec![0u8; row * rh as usize];
        match &self.storage {
            Storage::Contiguous { address } => {
                self.read_contiguous(store, *address, z, region, &mut out)?;
            }
            Storage::Chunked { .. } => {
                let mut decoder = crate::zstd::Decoder::new();
                self.read_chunked(store, cache, z, region, &mut decoder, &mut out)?;
            }
            Storage::Library => {
                self.read_library(store, z, region, &mut out)?;
            }
        }
        if self.big_endian && bps > 1 {
            swap_samples(&mut out, bps as usize);
        }
        Ok(out)
    }

    fn read_contiguous(
        &self,
        store: &Store,
        address: u64,
        z: u64,
        (rx, ry, rw, rh): (u64, u64, u64, u64),
        out: &mut [u8],
    ) -> Result<(), Error> {
        let path = store.path();
        let [_, sy, sx] = self.shape;
        let bps = self.format.bytes() as u64;
        let overflow = || {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("{}: plane address overflows", self.path),
            )
        };
        let plane = sy
            .checked_mul(sx)
            .and_then(|cells| cells.checked_mul(bps))
            .ok_or_else(&overflow)?;
        let base = address
            .checked_add(z.checked_mul(plane).ok_or_else(&overflow)?)
            .ok_or_else(&overflow)?;
        let row = (rw * bps) as usize;
        if rx == 0 && rw == sx {
            let skip = ry
                .checked_mul(sx)
                .and_then(|cells| cells.checked_mul(bps))
                .ok_or_else(&overflow)?;
            let at = base.checked_add(skip).ok_or_else(&overflow)?;
            let bytes = store.read(at, out.len())?;
            out.copy_from_slice(&bytes);
        } else {
            for y in 0..rh {
                let at = base
                    .checked_add(
                        ((ry + y) * sx + rx)
                            .checked_mul(bps)
                            .ok_or_else(&overflow)?,
                    )
                    .ok_or_else(&overflow)?;
                let bytes = store.read(at, row)?;
                out[y as usize * row..(y as usize + 1) * row].copy_from_slice(&bytes);
            }
        }
        Ok(())
    }

    fn read_chunked(
        &self,
        store: &Store,
        cache: &ChunkCache,
        z: u64,
        (rx, ry, rw, rh): (u64, u64, u64, u64),
        decoder: &mut crate::zstd::Decoder,
        out: &mut [u8],
    ) -> Result<(), Error> {
        let path = store.path();
        let Storage::Chunked {
            chunk,
            chunks,
            filters,
            fill,
        } = &self.storage
        else {
            return Err(crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("{}: chunked storage vanished", self.path),
            ));
        };
        fill_region(out, fill);
        let bps = self.format.bytes() as u64;
        let [cz, cy, cx] = *chunk;
        let chunk_bytes = usize::try_from(chunk_span_bytes(*chunk, bps).ok_or_else(|| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("{}: chunk size overflows", self.path),
            )
        })?)
        .map_err(|_| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("{}: chunk size overflows", self.path),
            )
        })?;
        let overflow = || {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("{}: chunk address overflows", self.path),
            )
        };
        let ry_end = ry.checked_add(rh).ok_or_else(&overflow)?;
        let rx_end = rx.checked_add(rw).ok_or_else(&overflow)?;
        let zi_first = z / cz;
        let y_first = ry / cy;
        let y_last = (ry_end - 1) / cy;
        let x_first = rx / cx;
        let x_last = (rx_end - 1) / cx;
        for zi in zi_first..=zi_first {
            for yi in y_first..=y_last {
                for xi in x_first..=x_last {
                    let key = (zi * cz, yi * cy, xi * cx);
                    let Some(chunk_ref) = chunks.get(&key) else {
                        continue;
                    };
                    let off = chunk_ref.offset;
                    let Some(window) = chunk_window(off, [cz, cy, cx], z, (rx, ry, rx_end, ry_end))
                        .map_err(|()| overflow())?
                    else {
                        continue;
                    };
                    let (zi_in, x0, x1, y0, y1) =
                        (window.zi, window.x0, window.x1, window.y0, window.y1);
                    let decoded = match cache.get(chunk_ref.address) {
                        Some(held) => held,
                        None => {
                            let raw = store
                                .read(chunk_ref.address, chunk_ref.size as usize)
                                .map_err(|_| {
                                    crate::error::Error::read(
                                        crate::error::Format::Ims,
                                        path,
                                        format!(
                                            "{}: chunk {off:?} lies past the end of the file",
                                            self.path
                                        ),
                                    )
                                })?;
                            let decoded = codec::unfilter(
                                raw,
                                filters,
                                chunk_ref.mask,
                                bps as usize,
                                chunk_bytes,
                                decoder,
                            )
                            .map_err(|detail| {
                                crate::error::Error::read(
                                    crate::error::Format::Ims,
                                    path,
                                    format!("{}: chunk {off:?}: {detail}", self.path),
                                )
                            })?;
                            if decoded.len() != chunk_bytes {
                                return Err(crate::error::Error::read(
                                    crate::error::Format::Ims,
                                    path,
                                    format!(
                                        "{}: chunk {off:?} decoded to {} bytes, expected {chunk_bytes}",
                                        self.path,
                                        decoded.len()
                                    ),
                                ));
                            }
                            let decoded = Arc::new(decoded);
                            cache.put(chunk_ref.address, Arc::clone(&decoded));
                            decoded
                        }
                    };
                    let n = usize::try_from((x1 - x0).checked_mul(bps).ok_or_else(&overflow)?)
                        .map_err(|_| overflow())?;
                    for y in y0..y1 {
                        let src = zi_in
                            .checked_mul(cy)
                            .and_then(|rows| rows.checked_add(y - off[1]))
                            .and_then(|rows| rows.checked_mul(cx))
                            .and_then(|cells| cells.checked_add(x0 - off[2]))
                            .and_then(|cells| cells.checked_mul(bps))
                            .ok_or_else(&overflow)?;
                        let dst = (y - ry)
                            .checked_mul(rw)
                            .and_then(|cells| cells.checked_add(x0 - rx))
                            .and_then(|cells| cells.checked_mul(bps))
                            .ok_or_else(&overflow)?;
                        let src = usize::try_from(src).map_err(|_| overflow())?;
                        let dst = usize::try_from(dst).map_err(|_| overflow())?;
                        let source = decoded.get(src..src + n).ok_or_else(&overflow)?;
                        let target = out.get_mut(dst..dst + n).ok_or_else(&overflow)?;
                        target.copy_from_slice(source);
                    }
                }
            }
        }
        Ok(())
    }

    fn read_library(
        &self,
        store: &Store,
        z: u64,
        (rx, ry, rw, rh): (u64, u64, u64, u64),
        out: &mut [u8],
    ) -> Result<(), Error> {
        let path = store.path();
        let [_, _, sx] = self.shape;
        let bps = self.format.bytes() as u64;
        let dataset = store.h5().dataset(&self.path).map_err(|error| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("{}: {error}", self.path),
            )
        })?;
        let raw = dataset.read_raw_rows(z, 1).map_err(|error| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("{}: {error}", self.path),
            )
        })?;
        let srow = (sx * bps) as usize;
        let row = (rw * bps) as usize;
        if raw.len() < srow * (ry + rh) as usize {
            return Err(crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("{}: plane z={z} is short", self.path),
            ));
        }
        let skip = (rx * bps) as usize;
        for y in 0..rh as usize {
            let src = (ry as usize + y) * srow + skip;
            out[y * row..(y + 1) * row].copy_from_slice(&raw[src..src + row]);
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ChunkWindow {
    zi: u64,
    x0: u64,
    x1: u64,
    y0: u64,
    y1: u64,
}

fn chunk_window(
    off: [u64; 3],
    size: [u64; 3],
    z: u64,
    region: (u64, u64, u64, u64),
) -> Result<Option<ChunkWindow>, ()> {
    let (rx, ry, rx_end, ry_end) = region;
    let z_end = off[0].checked_add(size[0]).ok_or(())?;
    let y_end = off[1].checked_add(size[1]).ok_or(())?;
    let x_end = off[2].checked_add(size[2]).ok_or(())?;
    if z < off[0]
        || z >= z_end
        || off[1] >= ry_end
        || y_end <= ry
        || off[2] >= rx_end
        || x_end <= rx
    {
        return Ok(None);
    }
    Ok(Some(ChunkWindow {
        zi: z - off[0],
        x0: off[2].max(rx),
        x1: x_end.min(rx_end),
        y0: off[1].max(ry),
        y1: y_end.min(ry_end),
    }))
}

fn chunk_span_bytes(chunk: [u64; 3], bps: u64) -> Option<u64> {
    chunk[0]
        .checked_mul(chunk[1])?
        .checked_mul(chunk[2])?
        .checked_mul(bps)
}

fn fill_bytes(
    store: &Store,
    path: &str,
    dataset: &hdf5_pure::Dataset,
    format: VoxelFormat,
    big_endian: bool,
) -> Result<Vec<u8>, Error> {
    let file_path = store.path();
    let size = format.bytes();
    macro_rules! typed {
        ($type:ty) => {{
            let value: Option<$type> = dataset.fill_value().map_err(|error| {
                crate::error::Error::read(
                    crate::error::Format::Ims,
                    file_path,
                    format!("{path}: {error}"),
                )
            })?;
            match value {
                Some(value) if big_endian => value.to_be_bytes().to_vec(),
                Some(value) => value.to_le_bytes().to_vec(),
                None => vec![0u8; size],
            }
        }};
    }
    Ok(match format {
        VoxelFormat::U8 => typed!(u8),
        VoxelFormat::U16 => typed!(u16),
        VoxelFormat::U32 => typed!(u32),
        VoxelFormat::U64 => typed!(u64),
        VoxelFormat::I8 => typed!(i8),
        VoxelFormat::I16 => typed!(i16),
        VoxelFormat::I32 => typed!(i32),
        VoxelFormat::I64 => typed!(i64),
        VoxelFormat::F32 => typed!(f32),
        VoxelFormat::F64 => typed!(f64),
    })
}

fn fill_region(out: &mut [u8], fill: &[u8]) {
    if fill.iter().all(|byte| *byte == 0) {
        return;
    }
    if let [byte] = fill {
        out.fill(*byte);
        return;
    }
    for element in out.chunks_exact_mut(fill.len()) {
        element.copy_from_slice(fill);
    }
}

fn chunked_storage(
    store: &Store,
    path: &str,
    dataset: &hdf5_pure::Dataset,
    chunk_shape: &[u64],
    format: VoxelFormat,
    fill: Vec<u8>,
) -> Result<Storage, Error> {
    let file_path = store.path();
    let chunks = match dataset.chunks() {
        Ok(list) => list,
        Err(_) => return Ok(Storage::Library),
    };
    let chunk_bytes = match chunk_shape {
        [cz, cy, cx] => chunk_span_bytes([*cz, *cy, *cx], format.bytes() as u64),
        [cy, cx] => chunk_span_bytes([1, *cy, *cx], format.bytes() as u64),
        _ => None,
    };
    let Some(chunk_bytes) = chunk_bytes else {
        return Err(crate::error::Error::read(
            crate::error::Format::Ims,
            file_path,
            format!("{path}: chunk size overflows"),
        ));
    };
    if chunk_bytes > MAX_CHUNK_BYTES {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Ims,
            file_path,
            format!("{path}: chunks of {chunk_bytes} bytes exceed the supported size"),
        ));
    }
    let chunk = match chunk_shape {
        [cz, cy, cx] => [*cz, *cy, *cx],
        [cy, cx] => [1, *cy, *cx],
        _ => [1, 1, 1],
    };
    let rank2 = chunk_shape.len() == 2;
    let mut refs = HashMap::with_capacity(chunks.len());
    for entry in &chunks {
        let offset = if rank2 {
            [
                0,
                entry.offset.first().copied().unwrap_or(0),
                entry.offset.get(1).copied().unwrap_or(0),
            ]
        } else {
            [
                entry.offset.first().copied().unwrap_or(0),
                entry.offset.get(1).copied().unwrap_or(0),
                entry.offset.get(2).copied().unwrap_or(0),
            ]
        };
        if offset
            .iter()
            .zip(chunk)
            .any(|(start, size)| size == 0 || start % size != 0)
        {
            return Err(crate::error::Error::read(
                crate::error::Format::Ims,
                file_path,
                format!("{path}: chunk offset {offset:?} breaks the chunk grid"),
            ));
        }
        let reference = ChunkRef {
            offset,
            address: entry.address,
            size: entry.storage_size,
            mask: entry.filter_mask,
        };
        if refs
            .insert((offset[0], offset[1], offset[2]), reference)
            .is_some()
        {
            return Err(crate::error::Error::read(
                crate::error::Format::Ims,
                file_path,
                format!("{path}: chunk offset {offset:?} is recorded twice"),
            ));
        }
    }
    let mut filters = Vec::new();
    for filter in dataset.filter_pipeline() {
        if !codec::supported(filter.id) {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Ims,
                file_path,
                format!(
                    "{path}: chunks use the unsupported HDF5 filter {}",
                    filter.id
                ),
            ));
        }
        filters.push((filter.id, filter.client_data));
    }
    Ok(Storage::Chunked {
        chunk,
        chunks: refs,
        filters,
        fill,
    })
}

fn swap_samples(data: &mut [u8], bps: usize) {
    if bps <= 1 {
        return;
    }
    for sample in data.chunks_exact_mut(bps) {
        sample.reverse();
    }
}
