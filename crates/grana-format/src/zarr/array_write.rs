use std::path::Path;
use std::sync::Arc;

use grana_base::sync::Cancel;
use grana_core::{Extent, NoData, VoxelData, VoxelFormat};
use zarrs::array::codec::ZstdCodec;
use zarrs::array::{ArrayBuilder, ArrayBytes};
use zarrs::filesystem::FilesystemStore;

use crate::archive::{Block, Filler};
use crate::zarr::chunk::Chunk;
use crate::zarr::error::Error;
use crate::zarr::write::{fill_value, sample_type, staged_into};
use crate::zarr::{parallel, shape};

pub struct ArraySpec<'a> {
    pub extent: Extent,
    pub sample: VoxelFormat,
    pub no_data: NoData,
    pub fill: &'a Filler<'a>,
    pub cancel: &'a Cancel,
    pub progress: &'a mut dyn FnMut(usize, usize),
}

pub fn write_array(path: &Path, spec: &mut ArraySpec<'_>) -> Result<u64, Error> {
    let fault = |detail: String| Error::Write {
        path: path.display().to_string(),
        detail,
    };
    assert!(
        spec.no_data.format() == spec.sample,
        "a bare array fills with its own voxel format"
    );
    let extent = spec.extent;
    let dims = [extent.x(), extent.y(), extent.z()];
    if dims.contains(&0) {
        return Err(fault(
            "a bare zarr array holds at least one voxel".to_string(),
        ));
    }
    let expected = u64::from(dims[0]) * u64::from(dims[1]) * u64::from(dims[2]);
    grana_file::require(path, expected * spec.sample.bytes() as u64)
        .map_err(|error| fault(error.to_string()))?;
    let atomic = grana_file::Atomic::directory(path).map_err(|error| fault(error.to_string()))?;
    let store =
        Arc::new(FilesystemStore::new(atomic.staging()).map_err(|error| fault(error.to_string()))?);
    let shard = shape::shard(dims);
    let inner = shape::inner(dims);
    let block_shape = Chunk::new(shard);
    let shape_zyx = [u64::from(dims[2]), u64::from(dims[1]), u64::from(dims[0])];
    let chunk_shape = vec![
        u64::from(shard[2]),
        u64::from(shard[1]),
        u64::from(shard[0]),
    ];
    let subchunk_shape = vec![
        u64::from(inner[2]),
        u64::from(inner[1]),
        u64::from(inner[0]),
    ];
    let array = ArrayBuilder::new(
        shape_zyx.to_vec(),
        chunk_shape,
        sample_type(spec.sample),
        fill_value(spec.no_data),
    )
    .subchunk_shape(subchunk_shape)
    .bytes_to_bytes_codecs(vec![Arc::new(ZstdCodec::new(3, false))])
    .dimension_names(Some(vec![
        "z".to_string(),
        "y".to_string(),
        "x".to_string(),
    ]))
    .build(store.clone(), "/")
    .map_err(|error| fault(format!("failed to build the array: {error}")))?;
    array
        .store_metadata()
        .map_err(|error| fault(format!("failed to write the array metadata: {error}")))?;
    let counts = [
        dims[0].div_ceil(shard[0]) as usize,
        dims[1].div_ceil(shard[1]) as usize,
        dims[2].div_ceil(shard[2]) as usize,
    ];
    let total = counts[0] * counts[1] * counts[2];
    let fill = spec.fill;
    let sample = spec.sample;
    let no_data = spec.no_data;
    let cancel = spec.cancel;
    parallel::write_each(total, spec.progress, |index| {
        if cancel.cancelled() {
            return Err("the write was cancelled".to_string());
        }
        let column = index % counts[0];
        let row = (index / counts[0]) % counts[1];
        let plane = index / (counts[0] * counts[1]);
        let origin = [
            column as u32 * shard[0],
            row as u32 * shard[1],
            plane as u32 * shard[2],
        ];
        let length = [
            (dims[0] - origin[0]).min(shard[0]),
            (dims[1] - origin[1]).min(shard[1]),
            (dims[2] - origin[2]).min(shard[2]),
        ];
        let block = Block {
            level: 0,
            frame: 0,
            channel: 0,
            origin,
            extent: length,
        };
        let data = fill(block)?;
        block.check(sample, &data);
        let data = data.cast(sample);
        let staged = match length == shard {
            true => data,
            false => {
                let mut staged = VoxelData::filled(no_data, block_shape.voxels());
                staged_into(&mut staged, shard, length, &data);
                staged
            }
        };
        array
            .store_chunk(
                &[plane as u64, row as u64, column as u64],
                ArrayBytes::new_flen(staged.to_le_bytes()),
            )
            .map_err(|error| format!("failed to write a chunk: {error}"))?;
        Ok((block_shape.voxels() * sample.bytes()) as u64)
    })
    .map_err(&fault)?;
    if cancel.cancelled() {
        return Err(fault("the write was cancelled".to_string()));
    }
    let bytes = grana_file::bytes(atomic.staging()).map_err(|error| fault(error.to_string()))?;
    atomic.commit().map_err(|error| fault(error.to_string()))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_array_round_trips_partial_chunks() {
        let path = std::env::temp_dir().join(format!(
            "grana-array-write-test-{}.zarr",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        let extent = Extent::new(70, 40, 35);
        let fill = |block: Block| -> Result<VoxelData, String> {
            let mut values = Vec::with_capacity(block.voxels());
            for z in 0..block.extent[2] {
                for y in 0..block.extent[1] {
                    for x in 0..block.extent[0] {
                        let at = [
                            block.origin[0] + x,
                            block.origin[1] + y,
                            block.origin[2] + z,
                        ];
                        values.push(((at[0] + 3 * at[1] + 5 * at[2]) % 251) as u8);
                    }
                }
            }
            Ok(VoxelData::U8(values))
        };
        let cancel = Cancel::new();
        let mut progress = |_: usize, _: usize| {};
        let mut spec = ArraySpec {
            extent,
            sample: VoxelFormat::U8,
            no_data: NoData::U8(0),
            fill: &fill,
            cancel: &cancel,
            progress: &mut progress,
        };
        write_array(&path, &mut spec).unwrap();
        let validation = crate::zarr::validate_store(&path).unwrap();
        assert_eq!(validation.kind(), crate::zarr::ValidationKind::Array);
        let store = Arc::new(FilesystemStore::new(&path).unwrap());
        let array = zarrs::array::Array::open(store, "/").unwrap();
        assert_eq!(array.shape(), &[35, 40, 70]);
        let read = array
            .retrieve_array_subset::<Vec<u8>>(&zarrs::array::ArraySubset::new_with_ranges(&[
                0..35,
                0..40,
                0..70,
            ]))
            .unwrap();
        for z in 0..35u64 {
            for y in 0..40u64 {
                for x in 0..70u64 {
                    let at = (x + 70 * (y + 40 * z)) as usize;
                    assert_eq!(read[at], ((x + 3 * y + 5 * z) % 251) as u8);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&path);
    }
}
