use std::collections::HashMap;
use std::sync::Mutex;

use grana_volume::VoxelData;
use zarrs::array::data_type::{
    bfloat16, float16, float32, float64, int8, int16, int32, int64, uint8, uint16, uint32, uint64,
};
use zarrs::array::{Array, ArraySubset};
use zarrs::storage::ReadableStorageTraits;

use crate::zarr::Error;
use crate::zarr::element;
use crate::zarr::hcs;
use crate::zarr::root::Root;
use crate::zarr::transform::Matrices;

const DIMENSION_LIMIT: u64 = 64;

pub(crate) struct Source<'a> {
    root: &'a Root,
    group: &'a str,
    held: Mutex<HashMap<String, Vec<Vec<f64>>>>,
}

impl<'a> Source<'a> {
    pub(crate) fn new(root: &'a Root, group: &'a str) -> Self {
        Self {
            root,
            group,
            held: Mutex::new(HashMap::new()),
        }
    }
}

impl Matrices for Source<'_> {
    fn resolve(&self, path: &str) -> Result<Vec<Vec<f64>>, Error> {
        let array_path = hcs::join(self.group, path);
        {
            let held = self.held.lock().map_err(|_| Error::Poisoned)?;
            if let Some(matrix) = held.get(&array_path) {
                return Ok(matrix.clone());
            }
        }
        let matrix = load(self.root, self.group, path)?;
        let mut held = self.held.lock().map_err(|_| Error::Poisoned)?;
        Ok(held.entry(array_path).or_insert_with(|| matrix).clone())
    }
}

fn load(root: &Root, group: &str, path: &str) -> Result<Vec<Vec<f64>>, Error> {
    let array_path = hcs::join(group, path);
    let tag = root.tag(&array_path);
    let array: Array<dyn ReadableStorageTraits> = Array::open(root.readable(), &array_path)
        .map_err(|error| Error::Open {
            path: tag.clone(),
            detail: error.to_string(),
        })?;
    let shape = array.shape();
    if shape.len() != 2 {
        return Err(Error::Unsupported {
            path: tag.clone(),
            detail: "a transform matrix array is not two-dimensional".to_string(),
        });
    }
    if shape[0] == 0 || shape[1] == 0 || shape[0] > DIMENSION_LIMIT || shape[1] > DIMENSION_LIMIT {
        return Err(Error::Unsupported {
            path: tag.clone(),
            detail: "the transform matrix array lies outside the supported range".to_string(),
        });
    }
    let data_type = array.data_type();
    let numeric = [
        uint8(),
        uint16(),
        uint32(),
        uint64(),
        int8(),
        int16(),
        int32(),
        int64(),
        float32(),
        float64(),
        float16(),
        bfloat16(),
    ]
    .contains(data_type);
    if !numeric {
        return Err(Error::Unsupported {
            path: tag.clone(),
            detail: format!("the transform matrix data type `{data_type}` does not hold numbers"),
        });
    }
    let subset = ArraySubset::new_with_ranges(&[0..shape[0], 0..shape[1]]);
    let data = element::retrieve(&array, &subset, &tag)?;
    let values: Vec<f64> = match &data {
        VoxelData::U8(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::U16(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::U32(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::U64(values) => values.iter().map(|value| *value as f64).collect(),
        VoxelData::I8(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::I16(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::I32(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::I64(values) => values.iter().map(|value| *value as f64).collect(),
        VoxelData::F32(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::F64(values) => values.clone(),
    };
    let (rows, columns) = (shape[0] as usize, shape[1] as usize);
    if values.len() != rows * columns {
        return Err(Error::Unsupported {
            path: tag,
            detail: "the transform matrix array disagrees with its shape".to_string(),
        });
    }
    Ok(values
        .chunks(columns)
        .map(|row| row.to_vec())
        .collect::<Vec<_>>())
}
