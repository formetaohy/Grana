use grana_volume::{NoData, VoxelData, VoxelFormat};
use zarrs::array::data_type::{
    bfloat16, bool, complex_float32, complex_float64, complex64, complex128, float16, float32,
    float64, int8, int16, int32, int64, uint8, uint16, uint32, uint64,
};
use zarrs::array::{Array, ArraySubset};
use zarrs::storage::ReadableStorageTraits;

use crate::zarr::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Element {
    format: VoxelFormat,
    components: usize,
}

impl Element {
    fn scalar(format: VoxelFormat) -> Self {
        Self {
            format,
            components: 1,
        }
    }

    fn paired(format: VoxelFormat) -> Self {
        Self {
            format,
            components: 2,
        }
    }

    pub(crate) fn format(self) -> VoxelFormat {
        self.format
    }

    pub(crate) fn components(self) -> usize {
        self.components
    }

    fn stored(self) -> usize {
        self.format.bytes() * self.components
    }
}

pub(crate) fn of(path: &str, array: &Array<dyn ReadableStorageTraits>) -> Result<Element, Error> {
    let data_type = array.data_type();
    let scalars = [
        (uint8(), VoxelFormat::U8),
        (uint16(), VoxelFormat::U16),
        (uint32(), VoxelFormat::U32),
        (uint64(), VoxelFormat::U64),
        (int8(), VoxelFormat::I8),
        (int16(), VoxelFormat::I16),
        (int32(), VoxelFormat::I32),
        (int64(), VoxelFormat::I64),
        (float32(), VoxelFormat::F32),
        (float64(), VoxelFormat::F64),
        (float16(), VoxelFormat::F32),
        (bfloat16(), VoxelFormat::F32),
        (bool(), VoxelFormat::U8),
    ];
    if let Some(format) = scalars
        .into_iter()
        .find_map(|(held, format)| (data_type == &held).then_some(format))
    {
        return Ok(Element::scalar(format));
    }
    if data_type == &complex64() || data_type == &complex_float32() {
        return Ok(Element::paired(VoxelFormat::F32));
    }
    if data_type == &complex128() || data_type == &complex_float64() {
        return Ok(Element::paired(VoxelFormat::F64));
    }
    Err(Error::Unsupported {
        path: path.to_string(),
        detail: format!("the voxel data type `{data_type}` is not supported"),
    })
}

pub(crate) fn label_type(path: &str, data_type: &zarrs::array::DataType) -> Result<(), Error> {
    let integer = [
        uint8(),
        uint16(),
        uint32(),
        uint64(),
        int8(),
        int16(),
        int32(),
        int64(),
    ]
    .contains(data_type);
    if integer {
        Ok(())
    } else {
        Err(Error::Unsupported {
            path: path.to_string(),
            detail: format!("the label data type `{data_type}` is not an integer label type"),
        })
    }
}

pub(crate) fn no_data(
    path: &str,
    array: &Array<dyn ReadableStorageTraits>,
    element: Element,
) -> Result<NoData, Error> {
    let data_type = array.data_type();
    let bytes = array.fill_value().as_ne_bytes();
    if data_type == &float16() {
        let at: [u8; 2] = bytes.try_into().map_err(|_| Error::Unsupported {
            path: path.to_string(),
            detail: "the fill value does not hold one sample of the voxel data type".to_string(),
        })?;
        return Ok(NoData::F32(half::f16::from_ne_bytes(at).to_f32()));
    }
    if data_type == &bfloat16() {
        let at: [u8; 2] = bytes.try_into().map_err(|_| Error::Unsupported {
            path: path.to_string(),
            detail: "the fill value does not hold one sample of the voxel data type".to_string(),
        })?;
        return Ok(NoData::F32(half::bf16::from_ne_bytes(at).to_f32()));
    }
    if bytes.len() != element.stored() {
        return Err(Error::Unsupported {
            path: path.to_string(),
            detail: "the fill value does not hold one sample of the voxel data type".to_string(),
        });
    }
    let width = element.format().bytes();
    let real = scalar_no_data(element.format(), &bytes[..width]);
    if element.components() == 1 {
        return Ok(real);
    }
    let imaginary = scalar_no_data(element.format(), &bytes[width..]);
    if components_agree(real, imaginary) {
        return Ok(real);
    }
    Err(Error::Unsupported {
        path: path.to_string(),
        detail: "the fill value of a complex voxel disagrees between its real and imaginary components and a scalar channel cannot hold both".to_string(),
    })
}

fn components_agree(real: NoData, imaginary: NoData) -> bool {
    match (real, imaginary) {
        (NoData::F32(real), NoData::F32(imaginary)) => {
            real == imaginary || (real.is_nan() && imaginary.is_nan())
        }
        (NoData::F64(real), NoData::F64(imaginary)) => {
            real == imaginary || (real.is_nan() && imaginary.is_nan())
        }
        _ => false,
    }
}

fn scalar_no_data(format: VoxelFormat, bytes: &[u8]) -> NoData {
    macro_rules! exact {
        ($width:expr, $type:ty, $variant:ident) => {{
            let at: [u8; $width] = bytes
                .try_into()
                .expect("a checked fill value holds one sample");
            NoData::$variant(<$type>::from_ne_bytes(at))
        }};
    }
    match format {
        VoxelFormat::U8 => exact!(1, u8, U8),
        VoxelFormat::U16 => exact!(2, u16, U16),
        VoxelFormat::U32 => exact!(4, u32, U32),
        VoxelFormat::U64 => exact!(8, u64, U64),
        VoxelFormat::I8 => exact!(1, i8, I8),
        VoxelFormat::I16 => exact!(2, i16, I16),
        VoxelFormat::I32 => exact!(4, i32, I32),
        VoxelFormat::I64 => exact!(8, i64, I64),
        VoxelFormat::F32 => exact!(4, f32, F32),
        VoxelFormat::F64 => exact!(8, f64, F64),
    }
}

pub(crate) fn retrieve(
    array: &Array<dyn ReadableStorageTraits>,
    subset: &ArraySubset,
    path: &str,
) -> Result<VoxelData, Error> {
    let mut read = |error: zarrs::array::ArrayError| Error::Read {
        array: path.to_string(),
        detail: error.to_string(),
    };
    let data_type = array.data_type();
    macro_rules! held {
        ($variant:ident, $type:ty) => {
            Ok(VoxelData::$variant(
                array
                    .retrieve_array_subset::<Vec<$type>>(subset)
                    .map_err(&mut read)?,
            ))
        };
    }
    if data_type == &uint8() {
        held!(U8, u8)
    } else if data_type == &uint16() {
        held!(U16, u16)
    } else if data_type == &uint32() {
        held!(U32, u32)
    } else if data_type == &uint64() {
        held!(U64, u64)
    } else if data_type == &int8() {
        held!(I8, i8)
    } else if data_type == &int16() {
        held!(I16, i16)
    } else if data_type == &int32() {
        held!(I32, i32)
    } else if data_type == &int64() {
        held!(I64, i64)
    } else if data_type == &float64() {
        held!(F64, f64)
    } else if data_type == &float32() {
        held!(F32, f32)
    } else if data_type == &float16() {
        Ok(VoxelData::F32(
            array
                .retrieve_array_subset::<Vec<half::f16>>(subset)
                .map_err(&mut read)?
                .into_iter()
                .map(half::f16::to_f32)
                .collect(),
        ))
    } else if data_type == &bfloat16() {
        Ok(VoxelData::F32(
            array
                .retrieve_array_subset::<Vec<half::bf16>>(subset)
                .map_err(&mut read)?
                .into_iter()
                .map(half::bf16::to_f32)
                .collect(),
        ))
    } else if data_type == &bool() {
        Ok(VoxelData::U8(
            array
                .retrieve_array_subset::<Vec<bool>>(subset)
                .map_err(&mut read)?
                .into_iter()
                .map(u8::from)
                .collect(),
        ))
    } else if data_type == &complex64() || data_type == &complex_float32() {
        Ok(VoxelData::F32(
            array
                .retrieve_array_subset::<Vec<num_complex::Complex32>>(subset)
                .map_err(&mut read)?
                .into_iter()
                .flat_map(|voxel| [voxel.re, voxel.im])
                .collect(),
        ))
    } else if data_type == &complex128() || data_type == &complex_float64() {
        Ok(VoxelData::F64(
            array
                .retrieve_array_subset::<Vec<num_complex::Complex64>>(subset)
                .map_err(&mut read)?
                .into_iter()
                .flat_map(|voxel| [voxel.re, voxel.im])
                .collect(),
        ))
    } else {
        Err(Error::Unsupported {
            path: path.to_string(),
            detail: format!("the voxel data type `{data_type}` is not supported"),
        })
    }
}
