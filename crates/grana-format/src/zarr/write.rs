use grana_base::sync::Cancel;
use std::path::Path;
use std::sync::Arc;

use crate::archive::{Block, Fill, Filler, ImageSpec, Written};
use grana_core::{Level, NoData, Placement, VoxelData, VoxelFormat, VoxelSemantics};
use serde_json::{Value, json};
use zarrs::array::codec::ZstdCodec;
use zarrs::array::{Array, ArrayBuilder, ArrayBytes, ArraySubset, FillValue, data_type};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;

use crate::zarr::archive::Archive;
use crate::zarr::chunk::Chunk;
use crate::zarr::error::Error;
use crate::zarr::journal::{self, Journal};
use crate::zarr::parallel;
use crate::zarr::plan::{Located, Plan};
use crate::zarr::shape;

pub(crate) const CANCELLED: &str = "the write was cancelled";
const AXIS_NAMES: [&str; 5] = ["t", "c", "z", "y", "x"];

pub fn write_image(path: &Path, spec: &mut ImageSpec<'_>) -> Result<Written, Error> {
    write_image_budgeted(path, spec, None)
}

pub fn write_image_budgeted(
    path: &Path,
    spec: &mut ImageSpec<'_>,
    memory: Option<u64>,
) -> Result<Written, Error> {
    spec.check();
    let expected =
        crate::zarr::space::image_space(spec.levels, spec.frames, spec.channels.len(), spec.sample);
    let mut archive = Archive::create(path, expected)?;
    archive.image_budgeted(spec, memory)?;
    let bytes = archive.commit()?;
    Ok(Written::new(
        path.to_path_buf(),
        spec.name.to_string(),
        spec.channels.len(),
        spec.frames,
        spec.levels.len(),
        bytes,
    ))
}

#[derive(Clone, Copy)]
pub struct Resume<'a> {
    fingerprint: &'a str,
    resume: bool,
}

impl<'a> Resume<'a> {
    pub fn new(fingerprint: &'a str, resume: bool) -> Self {
        assert!(!fingerprint.is_empty(), "a resume names its fingerprint");
        Self {
            fingerprint,
            resume,
        }
    }

    pub fn fingerprint(&self) -> &str {
        self.fingerprint
    }

    pub fn enabled(&self) -> bool {
        self.resume
    }
}

pub fn write_image_resumable(
    path: &Path,
    spec: &mut ImageSpec<'_>,
    resume: Resume<'_>,
) -> Result<Written, Error> {
    write_image_resumable_budgeted(path, spec, resume, None)
}

pub fn write_image_resumable_budgeted(
    path: &Path,
    spec: &mut ImageSpec<'_>,
    resume: Resume<'_>,
    memory: Option<u64>,
) -> Result<Written, Error> {
    spec.check();
    let expected =
        crate::zarr::space::image_space(spec.levels, spec.frames, spec.channels.len(), spec.sample);
    let journal = Journal::open(path, resume.fingerprint, resume.resume)?;
    let mut archive = Archive::resumable(path, expected, journal)?;
    archive.image_budgeted(spec, memory)?;
    let resumed = archive.resumed();
    let bytes = archive.commit()?;
    Ok(Written::new(
        path.to_path_buf(),
        spec.name.to_string(),
        spec.channels.len(),
        spec.frames,
        spec.levels.len(),
        bytes,
    )
    .with_resumed(resumed))
}

pub fn resume_chunks(output: &Path, fingerprint: &str) -> usize {
    journal::saved(output, fingerprint)
}

pub(crate) fn build(
    path: &Path,
    spec: &mut ImageSpec<'_>,
    journal: Option<&Journal>,
    memory: Option<u64>,
) -> Result<(), String> {
    build_group(path, "/", spec, journal, memory)
}

pub(crate) fn build_group(
    path: &Path,
    group: &str,
    spec: &mut ImageSpec<'_>,
    journal: Option<&Journal>,
    memory: Option<u64>,
) -> Result<(), String> {
    assert!(
        spec.interval.is_some(),
        "an OME-Zarr image declares its frame interval"
    );
    let store = Arc::new(
        FilesystemStore::new(path).map_err(|error| format!("failed to open the store: {error}"))?,
    );
    let mut builder = GroupBuilder::new();
    builder.attributes(attributes(spec));
    let built = builder
        .build(store.clone(), group)
        .map_err(|error| format!("failed to write the image group {group}: {error}"))?;
    built
        .store_metadata()
        .map_err(|error| format!("failed to write the metadata of {group}: {error}"))?;
    if group == "/"
        && let Some((name, text)) = spec.sidecar
    {
        std::fs::write(path.join(name), text)
            .map_err(|error| format!("failed to write the {name} sidecar: {error}"))?;
    }
    let sample = spec.sample;
    let frames = spec.frames;
    let channels = spec.channels.len();
    let fill = spec.fill;
    let cancel = spec.cancel;
    let no_data = spec.channels[0].no_data;
    let semantics = spec
        .channels
        .iter()
        .map(|channel| channel.semantics)
        .collect::<Vec<_>>();
    let fills = spec
        .channels
        .iter()
        .map(|channel| channel.no_data)
        .collect::<Vec<_>>();
    let default_threads = parallel::threads();
    let plans = spec
        .levels
        .iter()
        .enumerate()
        .map(|(level, held)| {
            let (block, subchunk, threads) = choose_block(
                extent(*held),
                sample.bytes() as u64,
                memory,
                default_threads,
            )?;
            Ok((
                Plan::new(level, extent(*held), block, subchunk, frames, channels),
                threads,
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let total = plans
        .iter()
        .map(|(plan, _)| Plan::count(plan))
        .sum::<usize>();
    let progress: &mut dyn FnMut(usize, usize) = &mut *spec.progress;
    let mut base = 0;
    let mut previous: Option<Array<FilesystemStore>> = None;
    for (level, (plan, threads)) in plans.iter().enumerate() {
        if cancel.cancelled() {
            return Err(CANCELLED.to_string());
        }
        let array = ArrayBuilder::new(
            shape(spec.levels[level], frames, channels),
            chunk_shape(plan).to_vec(),
            sample_type(sample),
            fill_value(no_data),
        )
        .subchunk_shape(subchunk_shape(plan).to_vec())
        .bytes_to_bytes_codecs(vec![Arc::new(ZstdCodec::new(3, false))])
        .dimension_names(Some(
            AXIS_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>(),
        ))
        .build(
            store.clone(),
            &crate::zarr::hcs::join(group, &level.to_string()),
        )
        .map_err(|error| format!("failed to build level {level}: {error}"))?;
        array
            .store_metadata()
            .map_err(|error| format!("failed to write the metadata of level {level}: {error}"))?;
        match (fill, level) {
            (Fill::EveryLevel(filler), _) | (Fill::FinestLevel(filler), 0) => {
                fill_level(
                    &array,
                    plan,
                    filler,
                    sample,
                    &fills,
                    &mut LevelProgress {
                        base,
                        total,
                        cancel,
                        progress,
                        threads: *threads,
                    },
                    journal,
                )?;
            }
            (Fill::FinestLevel(_), _) => {
                let child = previous
                    .as_ref()
                    .expect("a derived level follows its written child");
                derive_level(
                    &array,
                    &LevelData {
                        plan,
                        sample,
                        semantics: &semantics,
                        no_data: &fills,
                    },
                    child,
                    &plans[level - 1].0,
                    &mut LevelProgress {
                        base,
                        total,
                        cancel,
                        progress,
                        threads: *threads,
                    },
                    journal,
                )?;
            }
        }
        base += plan.count();
        previous = Some(array);
    }
    Ok(())
}

struct LevelProgress<'a> {
    base: usize,
    total: usize,
    cancel: &'a Cancel,
    progress: &'a mut dyn FnMut(usize, usize),
    threads: usize,
}

struct LevelData<'a> {
    plan: &'a Plan,
    sample: VoxelFormat,
    semantics: &'a [VoxelSemantics],
    no_data: &'a [NoData],
}

fn fill_level(
    array: &Array<FilesystemStore>,
    plan: &Plan,
    fill: &Filler<'_>,
    sample: VoxelFormat,
    no_data: &[NoData],
    progress: &mut LevelProgress<'_>,
    journal: Option<&Journal>,
) -> Result<(), String> {
    let block = plan.block();
    let voxels = block.voxels();
    let report = progress.base;
    let total = progress.total;
    let failure = grana_base::sync::Mutex::new(None::<String>);
    parallel::write_each_threads(
        plan.count(),
        progress.threads,
        &mut |done, _| {
            if failure.lock_or_reset(|slot| *slot = None).is_none() {
                if let Some(journal) = journal
                    && let Err(detail) = journal.flush()
                {
                    *failure.lock_or_reset(|slot| *slot = None) = Some(detail);
                }
                (progress.progress)(report + done, total);
            }
        },
        |index| {
            if failure.lock_or_reset(|slot| *slot = None).is_some() {
                return Err(CANCELLED.to_string());
            }
            let located = plan.locate(index);
            let indices = plan.indices(&located);
            let key = array.chunk_key(&indices).as_str().to_string();
            if let Some(journal) = journal
                && journal.skip(&key)
            {
                return Ok(0);
            }
            let data = staged(
                block,
                &located,
                plan.level(),
                sample,
                fill,
                no_data[located.channel as usize],
            )?;
            array
                .store_chunk(&indices, ArrayBytes::new_flen(data.to_le_bytes()))
                .map_err(|error| format!("failed to write a chunk: {error}"))?;
            if let Some(journal) = journal {
                let path = journal.staging().join(&key);
                if path.is_file() {
                    journal.record(&key, &path)?;
                }
            }
            Ok((voxels * sample.bytes()) as u64)
        },
    )?;
    if let Some(detail) = failure.lock_or_reset(|slot| *slot = None).take() {
        return Err(detail);
    }
    if let Some(journal) = journal {
        journal.flush()?;
    }
    Ok(())
}

fn derive_level(
    array: &Array<FilesystemStore>,
    level: &LevelData<'_>,
    child: &Array<FilesystemStore>,
    source: &Plan,
    progress: &mut LevelProgress<'_>,
    journal: Option<&Journal>,
) -> Result<(), String> {
    let LevelData {
        plan,
        sample,
        semantics,
        no_data,
    } = level;
    let block = plan.block();
    let voxels = block.voxels();
    let report = progress.base;
    let total = progress.total;
    let cancel = progress.cancel;
    let factor = [0, 1, 2].map(|axis| {
        if plan.extent()[axis] < source.extent()[axis] {
            2u32
        } else {
            1u32
        }
    });
    let failure = grana_base::sync::Mutex::new(None::<String>);
    parallel::write_each_threads(
        plan.count(),
        progress.threads,
        &mut |done, _| {
            if failure.lock_or_reset(|slot| *slot = None).is_none() {
                if let Some(journal) = journal
                    && let Err(detail) = journal.flush()
                {
                    *failure.lock_or_reset(|slot| *slot = None) = Some(detail);
                }
                (progress.progress)(report + done, total);
            }
        },
        |index| {
            if failure.lock_or_reset(|slot| *slot = None).is_some() {
                return Err(CANCELLED.to_string());
            }
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            let located = plan.locate(index);
            let indices = plan.indices(&located);
            let key = array.chunk_key(&indices).as_str().to_string();
            if let Some(journal) = journal
                && journal.skip(&key)
            {
                return Ok(0);
            }
            let data = derived(Derive {
                block,
                located: &located,
                factor,
                sample: *sample,
                child,
                source,
                semantics: semantics[located.channel as usize],
                no_data: no_data[located.channel as usize],
            })?;
            array
                .store_chunk(&indices, ArrayBytes::new_flen(data.to_le_bytes()))
                .map_err(|error| format!("failed to write a chunk: {error}"))?;
            if let Some(journal) = journal {
                let path = journal.staging().join(&key);
                if path.is_file() {
                    journal.record(&key, &path)?;
                }
            }
            Ok((voxels * sample.bytes()) as u64)
        },
    )?;
    if let Some(detail) = failure.lock_or_reset(|slot| *slot = None).take() {
        return Err(detail);
    }
    if let Some(journal) = journal {
        journal.flush()?;
    }
    Ok(())
}

fn request(plan: usize, located: &Located) -> Block {
    Block {
        level: plan,
        frame: located.frame,
        channel: located.channel as usize,
        origin: located.origin,
        extent: located.length,
    }
}

pub(crate) fn staged(
    block: Chunk,
    located: &Located,
    level: usize,
    sample: VoxelFormat,
    fill: &Filler<'_>,
    no_data: NoData,
) -> Result<VoxelData, String> {
    let extent = block.shape();
    let held = request(level, located);
    let data = fill(held)?;
    held.check(sample, &data);
    let data = data.cast(sample);
    if (0..3).all(|axis| located.length[axis] == extent[axis]) {
        return Ok(data);
    }
    let mut staged = VoxelData::filled(no_data, block.voxels());
    staged_into(&mut staged, extent, located.length, &data);
    Ok(staged)
}

pub(crate) fn staged_into(
    target: &mut VoxelData,
    extent: [u32; 3],
    length: [u32; 3],
    data: &VoxelData,
) {
    for plane in 0..length[2] {
        target.blit(
            data,
            Placement::new(length[0], [0, plane * length[1]]),
            Placement::new(extent[0], [0, plane * extent[1]]),
            length[0],
            length[1],
        );
    }
}

struct Derive<'a> {
    block: Chunk,
    located: &'a Located,
    factor: [u32; 3],
    sample: VoxelFormat,
    child: &'a Array<FilesystemStore>,
    source: &'a Plan,
    semantics: VoxelSemantics,
    no_data: NoData,
}

fn derived(derive: Derive<'_>) -> Result<VoxelData, String> {
    let Derive {
        block,
        located,
        factor,
        sample,
        child,
        source,
        semantics,
        no_data,
    } = derive;
    let extent = block.shape();
    let count =
        (located.length[0] as usize) * (located.length[1] as usize) * (located.length[2] as usize);
    let mut values = Vec::with_capacity(count);
    reduce(
        child,
        source,
        located,
        factor,
        semantics,
        no_data,
        &mut values,
    )?;
    let mut cursor = 0;
    let sampled = VoxelData::from_values(sample, count, || {
        let value = values[cursor];
        cursor += 1;
        value
    });
    if (0..3).all(|axis| located.length[axis] == extent[axis]) {
        return Ok(sampled);
    }
    let mut staged = VoxelData::filled(no_data, block.voxels());
    staged_into(&mut staged, extent, located.length, &sampled);
    Ok(staged)
}

fn reduce(
    child: &Array<FilesystemStore>,
    source: &Plan,
    located: &Located,
    factor: [u32; 3],
    semantics: VoxelSemantics,
    no_data: NoData,
    values: &mut Vec<f64>,
) -> Result<(), String> {
    let extent = source.extent();
    let width = located.length[0] as usize;
    let origin = [
        factor[0] * located.origin[0],
        factor[1] * located.origin[1],
        factor[2] * located.origin[2],
    ];
    let end = [
        (factor[0] * (located.origin[0] + located.length[0])).min(extent[0]),
        (factor[1] * (located.origin[1] + located.length[1])).min(extent[1]),
        (factor[2] * (located.origin[2] + located.length[2])).min(extent[2]),
    ];
    let covered = [end[0] - origin[0], end[1] - origin[1], end[2] - origin[2]];
    let plane = covered[0] as usize * covered[1] as usize;
    let depth = slab(source.extent());
    let reduction = semantics.reduction();
    let fill = no_data.value();
    let absent = no_data.declared();
    let mut z = 0u32;
    while z < located.length[2] {
        let held = depth.min(located.length[2] - z);
        let low = origin[2] + factor[2] * z;
        let high = (low + factor[2] * held).min(end[2]);
        let ranges = [
            u64::from(located.frame)..u64::from(located.frame) + 1,
            u64::from(located.channel)..u64::from(located.channel) + 1,
            u64::from(low)..u64::from(high),
            u64::from(origin[1])..u64::from(end[1]),
            u64::from(origin[0])..u64::from(end[0]),
        ];
        let read = retrieve(child, &ArraySubset::new_with_ranges(&ranges))?;
        let depth_z = (high - low) as usize;
        for slice in 0..held {
            for y in 0..located.length[1] {
                let rows = (factor[1] * y)..(factor[1] * y + factor[1]).min(covered[1]);
                for x in 0..located.length[0] {
                    let columns = (factor[0] * x)..(factor[0] * x + factor[0]).min(covered[0]);
                    let mut children = [0.0f64; 8];
                    let mut present = 0usize;
                    for dz in
                        (factor[2] * slice)..((factor[2] * slice + factor[2]).min(depth_z as u32))
                    {
                        for row in rows.clone() {
                            for column in columns.clone() {
                                let at = column as usize
                                    + covered[0] as usize * (row as usize)
                                    + plane * dz as usize;
                                if absent.is_some_and(|no_data| no_data.holds(&read, at)) {
                                    continue;
                                }
                                children[present] = read.wide_value(at);
                                present += 1;
                            }
                        }
                    }
                    debug_assert!(present > 0 || children.iter().all(|value| *value == 0.0));
                    values.push(if present == 0 {
                        fill
                    } else {
                        reduction.combine(&children[..present], fill)
                    });
                }
            }
        }
        z += held;
    }
    debug_assert_eq!(
        values.len(),
        width * located.length[1] as usize * located.length[2] as usize
    );
    Ok(())
}

fn retrieve(array: &Array<FilesystemStore>, subset: &ArraySubset) -> Result<VoxelData, String> {
    let failed =
        |error: zarrs::array::ArrayError| format!("failed to read the finer level back: {error}");
    let held = array.data_type();
    if held == &data_type::uint8() {
        Ok(VoxelData::U8(
            array
                .retrieve_array_subset::<Vec<u8>>(subset)
                .map_err(failed)?,
        ))
    } else if held == &data_type::uint16() {
        Ok(VoxelData::U16(
            array
                .retrieve_array_subset::<Vec<u16>>(subset)
                .map_err(failed)?,
        ))
    } else if held == &data_type::uint32() {
        Ok(VoxelData::U32(
            array
                .retrieve_array_subset::<Vec<u32>>(subset)
                .map_err(failed)?,
        ))
    } else if held == &data_type::uint64() {
        Ok(VoxelData::U64(
            array
                .retrieve_array_subset::<Vec<u64>>(subset)
                .map_err(failed)?,
        ))
    } else if held == &data_type::int8() {
        Ok(VoxelData::I8(
            array
                .retrieve_array_subset::<Vec<i8>>(subset)
                .map_err(failed)?,
        ))
    } else if held == &data_type::int16() {
        Ok(VoxelData::I16(
            array
                .retrieve_array_subset::<Vec<i16>>(subset)
                .map_err(failed)?,
        ))
    } else if held == &data_type::int32() {
        Ok(VoxelData::I32(
            array
                .retrieve_array_subset::<Vec<i32>>(subset)
                .map_err(failed)?,
        ))
    } else if held == &data_type::int64() {
        Ok(VoxelData::I64(
            array
                .retrieve_array_subset::<Vec<i64>>(subset)
                .map_err(failed)?,
        ))
    } else if held == &data_type::float32() {
        Ok(VoxelData::F32(
            array
                .retrieve_array_subset::<Vec<f32>>(subset)
                .map_err(failed)?,
        ))
    } else if held == &data_type::float64() {
        Ok(VoxelData::F64(
            array
                .retrieve_array_subset::<Vec<f64>>(subset)
                .map_err(failed)?,
        ))
    } else {
        Err(format!(
            "the finer level stores the unsupported data type `{held}`"
        ))
    }
}

fn slab(extent: [u32; 3]) -> u32 {
    let inner = shape::inner(extent)[2];
    if inner.is_multiple_of(2) {
        inner / 2
    } else {
        inner
    }
}

pub(crate) fn sample_type(sample: VoxelFormat) -> zarrs::array::DataType {
    match sample {
        VoxelFormat::U8 => data_type::uint8(),
        VoxelFormat::U16 => data_type::uint16(),
        VoxelFormat::U32 => data_type::uint32(),
        VoxelFormat::U64 => data_type::uint64(),
        VoxelFormat::I8 => data_type::int8(),
        VoxelFormat::I16 => data_type::int16(),
        VoxelFormat::I32 => data_type::int32(),
        VoxelFormat::I64 => data_type::int64(),
        VoxelFormat::F32 => data_type::float32(),
        VoxelFormat::F64 => data_type::float64(),
    }
}

pub(crate) fn fill_value(no_data: NoData) -> FillValue {
    match no_data {
        NoData::U8(value) => FillValue::from(value),
        NoData::U16(value) => FillValue::from(value),
        NoData::U32(value) => FillValue::from(value),
        NoData::U64(value) => FillValue::from(value),
        NoData::I8(value) => FillValue::from(value),
        NoData::I16(value) => FillValue::from(value),
        NoData::I32(value) => FillValue::from(value),
        NoData::I64(value) => FillValue::from(value),
        NoData::F32(value) => FillValue::from(value),
        NoData::F64(value) => FillValue::from(value),
    }
}

fn extent(level: Level) -> [u32; 3] {
    shape::extent(level)
}

fn block_candidates(extent: [u32; 3]) -> Vec<([u32; 3], [u32; 3])> {
    let mut chunk = shape::shard(extent);
    let mut subchunk = shape::inner(extent);
    let mut found = Vec::new();
    loop {
        found.push((chunk, subchunk));
        let Some(axis) = (0..3)
            .filter(|axis| chunk[*axis] > 1)
            .max_by_key(|axis| chunk[*axis])
        else {
            break;
        };
        let factor = chunk[axis] / subchunk[axis];
        if factor > 1 {
            chunk[axis] = subchunk[axis] * (factor / 2).max(1);
        } else {
            let next = (chunk[axis] / 2).max(1);
            chunk[axis] = next;
            subchunk[axis] = next;
        }
    }
    found
}

fn choose_block(
    extent: [u32; 3],
    bytes: u64,
    memory: Option<u64>,
    default_threads: usize,
) -> Result<(Chunk, Chunk, usize), String> {
    let Some(limit) = memory else {
        return Ok((
            Chunk::new(shape::shard(extent)),
            Chunk::new(shape::inner(extent)),
            default_threads,
        ));
    };
    let candidates = block_candidates(extent);
    for (chunk, subchunk) in &candidates {
        let voxels = u64::from(chunk[0])
            .saturating_mul(u64::from(chunk[1]))
            .saturating_mul(u64::from(chunk[2]));
        let per_thread = voxels.saturating_mul(bytes).saturating_mul(8);
        if per_thread == 0 || per_thread > limit {
            continue;
        }
        let threads = default_threads.min((limit / per_thread).max(1) as usize);
        return Ok((Chunk::new(*chunk), Chunk::new(*subchunk), threads));
    }
    let (chunk, _) = candidates
        .last()
        .copied()
        .expect("a block candidate list holds its smallest shape");
    let voxels = u64::from(chunk[0])
        .saturating_mul(u64::from(chunk[1]))
        .saturating_mul(u64::from(chunk[2]));
    let needed = voxels.saturating_mul(bytes).saturating_mul(8);
    Err(format!(
        "the output write needs at least {needed} bytes of host memory per chunk, above the {limit} bytes left by the memory budget; raise --memory-budget, lower --jobs or process a smaller extent"
    ))
}

fn chunk_shape(plan: &Plan) -> [u64; 5] {
    let shape = plan.block().shape();
    [
        1,
        1,
        u64::from(shape[2]),
        u64::from(shape[1]),
        u64::from(shape[0]),
    ]
}

fn subchunk_shape(plan: &Plan) -> [u64; 5] {
    let shape = plan.subchunk().shape();
    [
        1,
        1,
        u64::from(shape[2]),
        u64::from(shape[1]),
        u64::from(shape[0]),
    ]
}

fn shape(level: Level, frames: u32, channels: usize) -> Vec<u64> {
    let extent = level.extent();
    vec![
        u64::from(frames),
        channels as u64,
        u64::from(extent.z()),
        u64::from(extent.y()),
        u64::from(extent.x()),
    ]
}

fn attributes(spec: &ImageSpec<'_>) -> serde_json::Map<String, Value> {
    let measured = spec.calibration.measured();
    let axes = crate::zarr::schema::axes(measured, spec.orientations);
    let matrix = crate::zarr::schema::placement(spec.levels[0], 3);
    let inverse = crate::zarr::schema::inverse(matrix);
    let rotated = crate::zarr::schema::rotated(spec.levels[0], 3);
    let schema = crate::zarr::schema::Schema::placed(rotated);
    let datasets = spec
        .levels
        .iter()
        .enumerate()
        .map(|(level, value)| {
            let basis = value.basis();
            let step = [basis.step(0), basis.step(1), basis.step(2)].map(f64::from);
            let spacing = if measured {
                step
            } else {
                let base = spec.levels[0].voxel().map(f64::from);
                [0, 1, 2].map(|axis| step[axis] / base[axis])
            };
            let center = value.voxel_center([0.0, 0.0, 0.0]);
            let point =
                [0, 1, 2].map(|axis| f64::from(spec.placement[axis]) + f64::from(center[axis]));
            let translation = [0, 1, 2].map(|row| {
                (0..3)
                    .map(|column| inverse[row][column] * point[column])
                    .sum::<f64>()
            });
            let scale = [
                f64::from(
                    spec.interval
                        .expect("an OME-Zarr image declares its frame interval"),
                ),
                1.0,
                spacing[2],
                spacing[1],
                spacing[0],
            ];
            let translation = [0.0, 0.0, translation[0], translation[1], translation[2]];
            crate::zarr::schema::dataset(schema, &level.to_string(), &scale, &translation)
        })
        .collect::<Vec<_>>();
    let ome = json!({
        "version": schema.version(),
        "multiscales": crate::zarr::schema::multiscales(
            schema,
            spec.name,
            &axes,
            datasets,
            rotated.then_some(crate::zarr::schema::Display {
                matrix,
                dropped: vec![0, 1],
                spatial: 3,
                measured,
                orientations: crate::zarr::schema::oriented(spec.orientations, matrix, 3),
            }),
        ),
        "omero": omero(spec.channels),
    });
    let mut attributes = serde_json::Map::new();
    attributes.insert("ome".to_string(), ome);
    attributes.insert(
        crate::archive::ANNOTATION.to_string(),
        Value::Object(annotations(spec.channels, spec.calibration)),
    );
    attributes
}

pub(crate) fn omero(channels: &[crate::archive::Channel<'_>]) -> Value {
    let channels = channels
        .iter()
        .map(|channel| {
            json!({
                "label": channel.name,
                "color": format!(
                    "{:02X}{:02X}{:02X}",
                    tint(channel.tint[0]),
                    tint(channel.tint[1]),
                    tint(channel.tint[2]),
                ),
                "window": {
                    "min": f64::from(channel.data.min()),
                    "max": f64::from(channel.data.max()),
                    "start": f64::from(channel.window.min()),
                    "end": f64::from(channel.window.max()),
                },
            })
        })
        .collect::<Vec<_>>();
    json!({ "channels": channels })
}

pub(crate) fn annotations(
    channels: &[crate::archive::Channel<'_>],
    calibration: grana_core::Calibration,
) -> serde_json::Map<String, Value> {
    let mut grana = crate::archive::annotation_values(calibration);
    let tables = channels
        .iter()
        .map(|channel| channel.color_table)
        .collect::<Vec<_>>();
    if tables.iter().any(Option::is_some) {
        grana.insert(
            crate::archive::COLOR_TABLES.to_string(),
            crate::archive::color_table_values(&tables),
        );
    }
    let priors = channels
        .iter()
        .map(|channel| crate::archive::ChannelPrior {
            illumination: channel.illumination,
            background: Some(channel.background),
        })
        .collect::<Vec<_>>();
    if priors.iter().any(|prior| !prior.empty()) {
        grana.insert(
            crate::archive::PRIOR.to_string(),
            crate::archive::prior_values(&priors),
        );
    }
    let appearances = channels
        .iter()
        .map(|channel| channel.appearance)
        .collect::<Vec<_>>();
    if appearances.iter().any(Option::is_some) {
        grana.insert(
            crate::archive::APPEARANCE.to_string(),
            crate::archive::appearance_values(&appearances),
        );
    }
    grana
}

fn tint(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::Channel;
    use grana_core::{
        Calibration, Extent, Intensity, NoData, Orientation, Spacing, VoxelData, VoxelFormat,
    };

    #[test]
    fn written_image_keeps_anatomical_orientation() {
        let path = std::env::temp_dir().join(format!(
            "grana-zarr-orientation-test-{}.ome.zarr",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        let levels = [Level::new(
            Extent::new(2, 2, 1),
            Spacing::new(1.0, 1.0, 1.0),
        )];
        let channel = Channel {
            name: "DAPI",
            tint: [1.0, 1.0, 1.0],
            data: Intensity::new(0.0, 255.0),
            window: Intensity::new(0.0, 255.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U8(0),
            semantics: VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U8(vec![1; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let orientations = [
            Some(Orientation::LeftToRight),
            Some(Orientation::AnteriorToPosterior),
            Some(Orientation::InferiorToSuperior),
        ];
        let mut spec = ImageSpec {
            name: "oriented",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [0.0; 3],
            frames: 1,
            interval: Some(1.0),
            sample: VoxelFormat::U8,
            calibration: Calibration::Declared,
            orientations,
            fill: Fill::EveryLevel(&fill),
            cancel: &cancel,
            progress: &mut progress,
            sidecar: None,
            metadata: &[],
        };
        write_image(&path, &mut spec).unwrap();
        let image = crate::zarr::Image::open(&path).unwrap();
        assert_eq!(image.pyramid().orientations(), orientations);
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn written_image_round_trips_rotation_translation_and_orientations() {
        let path = std::env::temp_dir().join(format!(
            "grana-zarr-rotation-test-{}.ome.zarr",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        let basis = grana_core::Basis::new([[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
        let level = Level::of(Extent::new(4, 3, 2), basis);
        let levels = [level];
        let channel = Channel {
            name: "DAPI",
            tint: [1.0, 1.0, 1.0],
            data: Intensity::new(0.0, 255.0),
            window: Intensity::new(0.0, 255.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U8(0),
            semantics: VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U8(vec![1; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let orientations = [
            Some(Orientation::LeftToRight),
            Some(Orientation::AnteriorToPosterior),
            Some(Orientation::InferiorToSuperior),
        ];
        let mut spec = ImageSpec {
            name: "rotated",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [10.0, 20.0, 30.0],
            frames: 1,
            interval: Some(2.0),
            sample: VoxelFormat::U8,
            calibration: Calibration::Declared,
            orientations,
            fill: Fill::EveryLevel(&fill),
            cancel: &cancel,
            progress: &mut progress,
            sidecar: None,
            metadata: &[],
        };
        write_image(&path, &mut spec).unwrap();
        let report = crate::zarr::validate_store(&path).unwrap();
        assert_eq!(report.version(), "0.6");
        assert_eq!(report.systems(), 2);
        assert!(report.transforms() >= 2);
        let image = crate::zarr::Image::open(&path).unwrap();
        assert_eq!(image.pyramid().orientations(), orientations);
        let read = image.pyramid().level(0);
        assert_eq!(read.extent(), level.extent());
        for axis in 0..3 {
            for component in 0..3 {
                let got = read.basis().column(axis)[component];
                let want = level.basis().column(axis)[component];
                assert!((got - want).abs() < 1.0e-4, "{got} != {want}");
            }
        }
        for (got, want) in image
            .pyramid()
            .placement()
            .into_iter()
            .zip([10.0f32, 20.0, 30.0])
        {
            assert!((got - want).abs() < 1.0e-4, "{got} != {want}");
        }
        let metadata_path = path.join("zarr.json");
        let mut document: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
        document["attributes"]["ome"]["multiscales"][0]["coordinateSystems"][1]["axes"][0]["orientation"]
            ["value"] = serde_json::json!("left-to-right");
        std::fs::write(&metadata_path, serde_json::to_vec(&document).unwrap()).unwrap();
        let error = crate::zarr::validate_store(&path).unwrap_err().to_string();
        assert!(error.contains("orientation"), "{error}");
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn budgeted_write_rejects_a_memory_budget_below_one_chunk() {
        let path = std::env::temp_dir().join(format!(
            "grana-zarr-budget-test-{}.ome.zarr",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        let levels = [Level::new(
            Extent::new(4, 4, 1),
            Spacing::new(1.0, 1.0, 1.0),
        )];
        let channel = Channel {
            name: "DAPI",
            tint: [1.0, 1.0, 1.0],
            data: Intensity::new(0.0, 255.0),
            window: Intensity::new(0.0, 255.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::F32(0.0),
            semantics: VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::F32(vec![1.0; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let mut spec = ImageSpec {
            name: "budget",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [0.0; 3],
            frames: 1,
            interval: Some(1.0),
            sample: VoxelFormat::F32,
            calibration: Calibration::Declared,
            orientations: [None; 3],
            fill: Fill::EveryLevel(&fill),
            cancel: &cancel,
            progress: &mut progress,
            sidecar: None,
            metadata: &[],
        };
        let error = write_image_budgeted(&path, &mut spec, Some(1))
            .err()
            .expect("the low memory budget fails")
            .to_string();
        assert!(error.contains("host memory"), "{error}");
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn resumable_image_reuses_verified_chunks_after_interruption() {
        let path = std::env::temp_dir().join(format!(
            "grana-zarr-resume-test-{}.ome.zarr",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        let _ = std::fs::remove_dir_all(crate::zarr::checkpoint_directory(&path));
        let levels = [Level::new(
            Extent::new(512, 512, 32),
            Spacing::new(1.0, 1.0, 1.0),
        )];
        let channel = Channel {
            name: "DAPI",
            tint: [1.0, 1.0, 1.0],
            data: Intensity::new(0.0, 255.0),
            window: Intensity::new(0.0, 255.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U8(0),
            semantics: VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let interrupted = std::sync::atomic::AtomicUsize::new(0);
        let fill = |block: Block| -> Result<VoxelData, String> {
            if interrupted.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 1 {
                return Err("interrupted".to_string());
            }
            Ok(VoxelData::U8(vec![7; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let mut spec = ImageSpec {
            name: "resume",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [0.0; 3],
            frames: 1,
            interval: Some(1.0),
            sample: VoxelFormat::U8,
            calibration: Calibration::Declared,
            orientations: [None; 3],
            fill: Fill::EveryLevel(&fill),
            cancel: &cancel,
            progress: &mut progress,
            sidecar: None,
            metadata: &[],
        };
        assert!(write_image_resumable(&path, &mut spec, Resume::new("fp", false)).is_err());
        assert_eq!(resume_chunks(&path, "fp"), 1);
        let filled = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U8(vec![7; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let mut spec = ImageSpec {
            name: "resume",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [0.0; 3],
            frames: 1,
            interval: Some(1.0),
            sample: VoxelFormat::U8,
            calibration: Calibration::Declared,
            orientations: [None; 3],
            fill: Fill::EveryLevel(&filled),
            cancel: &cancel,
            progress: &mut progress,
            sidecar: None,
            metadata: &[],
        };
        let written = write_image_resumable(&path, &mut spec, Resume::new("fp", true)).unwrap();
        assert_eq!(written.resumed(), 1);
        assert!(!crate::zarr::checkpoint_directory(&path).exists());
        let image = crate::zarr::Image::open(&path).unwrap();
        assert_eq!(image.pyramid().level(0).extent(), Extent::new(512, 512, 32));
        let _ = std::fs::remove_dir_all(&path);
    }
}
