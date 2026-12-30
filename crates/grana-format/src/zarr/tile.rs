use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use grana_core::{Extent, NoData, VoxelData};
use grana_store::Pages;
use zarrs::array::{Array, ArraySubset};
use zarrs::storage::ReadableStorageTraits;

use crate::zarr::Error;
use crate::zarr::axes::Layout;
use crate::zarr::element::Element;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Decode {
    decoded: u64,
    requested: u64,
    spent: u64,
    loading: u64,
    blocks: u64,
    bypassed: u64,
}

impl Decode {
    pub fn decoded_bytes(self) -> u64 {
        self.decoded
    }

    pub fn requested_bytes(self) -> u64 {
        self.requested
    }

    pub fn spent(self) -> u64 {
        self.spent
    }

    pub fn loading(self) -> u64 {
        self.loading
    }

    pub fn blocks(self) -> u64 {
        self.blocks
    }

    pub fn bypassed(self) -> u64 {
        self.bypassed
    }

    pub fn amplification(self) -> f32 {
        if self.requested == 0 {
            0.0
        } else {
            self.decoded as f32 / self.requested as f32
        }
    }

    pub(crate) fn merged(self, other: Self) -> Self {
        Self {
            decoded: self.decoded + other.decoded,
            requested: self.requested + other.requested,
            spent: self.spent + other.spent,
            loading: self.loading + other.loading,
            blocks: self.blocks + other.blocks,
            bypassed: self.bypassed + other.bypassed,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    identity: u64,
    level: u32,
    time: u32,
    channel: u32,
    coord: [u32; 3],
}

struct Block {
    data: VoxelData,
    extent: Extent,
}

impl Block {
    fn side(&self, axis: usize) -> u32 {
        [self.extent.x(), self.extent.y(), self.extent.z()][axis]
    }
}

#[derive(Default)]
pub(crate) struct Counters {
    decoded: AtomicU64,
    requested: AtomicU64,
    spent: AtomicU64,
    loading: AtomicU64,
    counted: AtomicU64,
    bypassed: AtomicU64,
}

impl Counters {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn merge(&self, gain: &Decode) {
        if gain.decoded > 0 {
            self.decoded.fetch_add(gain.decoded, Ordering::Relaxed);
        }
        if gain.requested > 0 {
            self.requested.fetch_add(gain.requested, Ordering::Relaxed);
        }
        if gain.loading > 0 {
            self.loading.fetch_add(gain.loading, Ordering::Relaxed);
        }
        if gain.blocks > 0 {
            self.counted.fetch_add(gain.blocks, Ordering::Relaxed);
        }
        if gain.bypassed > 0 {
            self.bypassed.fetch_add(gain.bypassed, Ordering::Relaxed);
        }
    }

    pub(crate) fn stats(&self) -> Decode {
        Decode {
            decoded: self.decoded.load(Ordering::Relaxed),
            requested: self.requested.load(Ordering::Relaxed),
            spent: self.spent.load(Ordering::Relaxed),
            loading: self.loading.load(Ordering::Relaxed),
            blocks: self.counted.load(Ordering::Relaxed),
            bypassed: self.bypassed.load(Ordering::Relaxed),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Store<'a> {
    pub(crate) counters: &'a Counters,
    pub(crate) identity: Option<u64>,
}

pub(crate) struct Unit<'a> {
    pub(crate) identity: Option<u64>,
    pub(crate) level: usize,
    pub(crate) array: &'a Array<dyn ReadableStorageTraits>,
    pub(crate) layout: &'a Layout,
    pub(crate) path: &'a str,
    pub(crate) shape: [u32; 3],
    pub(crate) channels: u32,
    pub(crate) no_data: NoData,
    pub(crate) element: Element,
}

type Cache = Pages<Key, Block, Error>;

static PAGES: OnceLock<Cache> = OnceLock::new();

const DECODE_CACHE: u64 = 512 << 20;

fn pages() -> &'static Cache {
    PAGES.get_or_init(|| Pages::sharded(DECODE_CACHE, |block: &Block| block.data.bytes(), 1))
}

pub fn clear() -> u64 {
    pages().drain()
}

pub fn drain() -> u64 {
    match PAGES.get() {
        Some(cache) => cache.drain(),
        None => 0,
    }
}

pub(crate) fn read(
    unit: &Unit<'_>,
    time: u32,
    channel: u32,
    component: u32,
    ranges: &[Range<u32>; 3],
    counters: &Counters,
) -> Result<VoxelData, Error> {
    let started = std::time::Instant::now();
    let mut gain = Decode::default();
    let held = serve(unit, time, channel, component, ranges, &mut gain);
    counters.merge(&gain);
    counters
        .spent
        .fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
    held
}

fn serve(
    unit: &Unit<'_>,
    time: u32,
    channel: u32,
    component: u32,
    ranges: &[Range<u32>; 3],
    gain: &mut Decode,
) -> Result<VoxelData, Error> {
    let element = unit.element;
    let format = element.format();
    assert!(
        (component as usize) < element.components(),
        "a voxel view names a component of its element"
    );
    let extents = [0, 1, 2].map(|axis| ranges[axis].end - ranges[axis].start);
    let voxels = grana_core::voxel_count(extents, format.bytes()).ok_or_else(|| Error::Region {
        array: unit.path.to_string(),
        detail: "the requested region exceeds the voxel budget".to_string(),
    })?;
    gain.requested += voxels as u64 * format.bytes() as u64;
    let channels = match unit.channels > 1 && unit.layout.channel_outer() {
        true => unit.channels,
        false => 1,
    };
    let group = channel / channels;
    let base = group * channels;
    let available = u32::try_from(unit.layout.channel_count())
        .expect("the channel count fits the supported range");
    let span = channels.min(available - base);
    let mut output = VoxelData::filled(unit.no_data, voxels);
    let cache = pages();
    let shape = unit.shape;
    let sized = grana_core::voxel_count(shape, format.bytes()).is_some_and(|count| {
        count as u64 * format.bytes() as u64 * element.components() as u64 * u64::from(channels)
            <= cache.capacity()
    });
    let identity = unit.identity.filter(|_| sized);
    if identity.is_none() {
        gain.bypassed += 1;
    }
    let first = [0, 1, 2].map(|axis| ranges[axis].start / shape[axis]);
    let last = [0, 1, 2].map(|axis| (ranges[axis].end - 1) / shape[axis]);
    let depth = last[2] - first[2] + 1;
    let offset = ((u64::from(ranges[0].start) * 31
        + u64::from(ranges[1].start) * 17
        + u64::from(ranges[2].start))
        % u64::from(depth)) as u32;
    for step in 0..depth {
        let z = first[2] + (step + offset) % depth;
        for y in first[1]..=last[1] {
            for x in first[0]..=last[0] {
                let coord = [x, y, z];
                let origin = [x * shape[0], y * shape[1], z * shape[2]];
                let block = match identity {
                    Some(identity) => cache.load(
                        Key {
                            identity,
                            level: unit.level as u32,
                            time,
                            channel: group,
                            coord,
                        },
                        || block(unit, time, base, span, origin, gain),
                    )?,
                    None => Arc::new(block(unit, time, base, span, origin, gain)?),
                };
                copy(Stage {
                    block: &block,
                    origin,
                    output: &mut output,
                    ranges,
                    components: element.components(),
                    component: component as usize,
                    channel: (channel - base) as usize,
                });
            }
        }
    }
    Ok(output)
}

fn block(
    unit: &Unit<'_>,
    time: u32,
    channel: u32,
    channels: u32,
    origin: [u32; 3],
    gain: &mut Decode,
) -> Result<Block, Error> {
    let data = decode(unit, time, channel, channels, origin, gain)?;
    let layout = unit.layout;
    let shape = unit.shape;
    Ok(Block {
        data,
        extent: Extent::new(
            shape[0].min(layout.extent.x() - origin[0]),
            shape[1].min(layout.extent.y() - origin[1]),
            shape[2].min(layout.extent.z() - origin[2]),
        ),
    })
}

fn decode(
    unit: &Unit<'_>,
    time: u32,
    channel: u32,
    channels: u32,
    origin: [u32; 3],
    gain: &mut Decode,
) -> Result<VoxelData, Error> {
    let layout = unit.layout;
    let limits = [layout.extent.x(), layout.extent.y(), layout.extent.z()];
    let ranges = [0, 1, 2].map(|axis| {
        let start = origin[axis];
        start..(origin[axis] + unit.shape[axis]).min(limits[axis])
    });
    let ranges = layout.ranges_channels(
        u64::from(time),
        u64::from(channel)..u64::from(channel) + u64::from(channels),
        ranges[0].clone(),
        ranges[1].clone(),
        ranges[2].clone(),
    );
    let subset = ArraySubset::new_with_ranges(&ranges);
    let started = std::time::Instant::now();
    let data = crate::zarr::element::retrieve(unit.array, &subset, unit.path)?;
    gain.loading += started.elapsed().as_nanos() as u64;
    gain.decoded += data.bytes();
    gain.blocks += 1;
    Ok(data)
}

struct Stage<'a> {
    block: &'a Block,
    origin: [u32; 3],
    output: &'a mut VoxelData,
    ranges: &'a [Range<u32>; 3],
    components: usize,
    component: usize,
    channel: usize,
}

struct Span {
    base: usize,
    extent: [usize; 3],
    origin: [usize; 3],
    length: [usize; 3],
}

fn copy(stage: Stage<'_>) {
    let Stage {
        block,
        origin,
        output,
        ranges,
        components,
        component,
        channel,
    } = stage;
    let mut source_origin = [0usize; 3];
    let mut target_origin = [0usize; 3];
    let mut length = [0usize; 3];
    for axis in 0..3 {
        let start = origin[axis].max(ranges[axis].start);
        let end = (origin[axis] + block.side(axis)).min(ranges[axis].end);
        if start >= end {
            return;
        }
        source_origin[axis] = (start - origin[axis]) as usize;
        target_origin[axis] = (start - ranges[axis].start) as usize;
        length[axis] = (end - start) as usize;
    }
    let volume =
        (block.extent.x() as usize) * (block.extent.y() as usize) * (block.extent.z() as usize);
    let source = Span {
        base: channel * volume * components,
        extent: [
            block.extent.x() as usize,
            block.extent.y() as usize,
            block.extent.z() as usize,
        ],
        origin: source_origin,
        length,
    };
    let target = Span {
        base: 0,
        extent: [
            (ranges[0].end - ranges[0].start) as usize,
            (ranges[1].end - ranges[1].start) as usize,
            (ranges[2].end - ranges[2].start) as usize,
        ],
        origin: target_origin,
        length,
    };
    copy_box(&block.data, &source, output, &target, components, component);
}

fn copy_box(
    source: &VoxelData,
    source_span: &Span,
    target: &mut VoxelData,
    target_span: &Span,
    components: usize,
    component: usize,
) {
    macro_rules! boxed {
        ($variant:ident) => {
            if let (VoxelData::$variant(source), VoxelData::$variant(target)) =
                (source, &mut *target)
            {
                rows(
                    source,
                    source_span,
                    target,
                    target_span,
                    components,
                    component,
                );
            }
        };
    }
    boxed!(U8);
    boxed!(U16);
    boxed!(U32);
    boxed!(U64);
    boxed!(I8);
    boxed!(I16);
    boxed!(I32);
    boxed!(I64);
    boxed!(F32);
    boxed!(F64);
    assert_eq!(
        source.format(),
        target.format(),
        "a voxel copy keeps its format"
    );
}

fn rows<T: Copy>(
    source: &[T],
    source_span: &Span,
    target: &mut [T],
    target_span: &Span,
    components: usize,
    component: usize,
) {
    let length = source_span.length;
    for z in 0..length[2] {
        for y in 0..length[1] {
            let at = source_span.origin[0]
                + source_span.extent[0]
                    * (source_span.origin[1]
                        + y
                        + source_span.extent[1] * (source_span.origin[2] + z));
            let to = target_span.origin[0]
                + target_span.extent[0]
                    * (target_span.origin[1]
                        + y
                        + target_span.extent[1] * (target_span.origin[2] + z));
            if components == 1 {
                let base = source_span.base + at;
                target[to..to + length[0]].copy_from_slice(&source[base..base + length[0]]);
            } else {
                for x in 0..length[0] {
                    target[to + x] = source[source_span.base + (at + x) * components + component];
                }
            }
        }
    }
}
