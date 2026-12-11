use std::ops::Range;

use crate::{Extent, Intensity, NoData};

pub(crate) const UNIT_MAXIMUM: f32 = 65535.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Depth {
    Byte,
    Word,
}

impl Depth {
    pub fn of(format: VoxelFormat) -> Self {
        match format.bytes() {
            1 => Self::Byte,
            _ => Self::Word,
        }
    }

    pub fn wider(self, other: Self) -> Self {
        match (self, other) {
            (Self::Byte, Self::Byte) => Self::Byte,
            (Self::Byte, Self::Word) | (Self::Word, Self::Byte) | (Self::Word, Self::Word) => {
                Self::Word
            }
        }
    }

    pub fn maximum(self) -> f32 {
        match self {
            Self::Byte => f32::from(u8::MAX),
            Self::Word => UNIT_MAXIMUM,
        }
    }

    pub fn bytes(self) -> usize {
        match self {
            Self::Byte => size_of::<u8>(),
            Self::Word => size_of::<u16>(),
        }
    }
}

pub(crate) trait Quantum: Copy + Ord + bytemuck::NoUninit + 'static {
    const ZERO: Self;

    fn of(unit: f32) -> Self;
}

impl Quantum for u8 {
    const ZERO: Self = 0;

    fn of(unit: f32) -> Self {
        unit.round() as u8
    }
}

impl Quantum for u16 {
    const ZERO: Self = 0;

    fn of(unit: f32) -> Self {
        unit.round() as u16
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VoxelFormat {
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum VoxelData {
    U8(Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
    U64(Vec<u64>),
    I8(Vec<i8>),
    I16(Vec<i16>),
    I32(Vec<i32>),
    I64(Vec<i64>),
    F32(Vec<f32>),
    F64(Vec<f64>),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct VoxelUnits<'a> {
    data: &'a VoxelData,
    units: Units,
}

#[derive(Clone, Copy, Debug)]
struct Units {
    minimum: f32,
    scale: f32,
    maximum: f32,
    no_data: Option<NoData>,
}

impl Units {
    fn new(intensity: Intensity, no_data: Option<NoData>, depth: Depth) -> Self {
        let span = intensity.span();
        let maximum = depth.maximum();
        Self {
            minimum: intensity.min(),
            scale: if span > 0.0 { maximum / span } else { 0.0 },
            maximum,
            no_data,
        }
    }

    fn unit(self, value: f32) -> f32 {
        if self.scale > 0.0 && value.is_finite() {
            ((value - self.minimum) * self.scale).clamp(0.0, self.maximum)
        } else {
            0.0
        }
    }

    fn held<T: VoxelValue>(self, value: T) -> bool {
        self.no_data
            .is_some_and(|no_data| value.is_no_data(no_data))
    }

    fn filled(self, fill: NoData) -> f32 {
        if self.no_data.is_some_and(|no_data| no_data.same(fill)) {
            0.0
        } else {
            self.unit(fill.sample())
        }
    }
}

pub(crate) fn fill_unit(
    intensity: Intensity,
    no_data: Option<NoData>,
    fill: NoData,
    depth: Depth,
) -> f32 {
    Units::new(intensity, no_data, depth).filled(fill)
}

pub trait VoxelValue: Copy + 'static {
    fn to_f32(self) -> f32;
    fn to_f64(self) -> f64;
    fn from_f32(value: f32) -> Self;
    fn from_f64(value: f64) -> Self;
    fn is_no_data(self, no_data: NoData) -> bool;
}

impl VoxelFormat {
    pub fn bytes(self) -> usize {
        match self {
            Self::U8 | Self::I8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::U32 | Self::I32 | Self::F32 => 4,
            Self::U64 | Self::I64 | Self::F64 => 8,
        }
    }

    pub fn display_maximum(self) -> f32 {
        match self {
            Self::U8 => f32::from(u8::MAX),
            Self::U16 => f32::from(u16::MAX),
            Self::U32 => u32::MAX as f32,
            Self::U64 => u64::MAX as f32,
            Self::I8 => f32::from(i8::MAX),
            Self::I16 => f32::from(i16::MAX),
            Self::I32 => i32::MAX as f32,
            Self::I64 => i64::MAX as f32,
            Self::F32 | Self::F64 => 1.0,
        }
    }

    pub fn code(self) -> u8 {
        match self {
            Self::U8 => 0,
            Self::U16 => 1,
            Self::F32 => 2,
            Self::U32 => 3,
            Self::I8 => 4,
            Self::I16 => 5,
            Self::I32 => 6,
            Self::F64 => 7,
            Self::U64 => 8,
            Self::I64 => 9,
        }
    }

    pub fn union(self, other: Self) -> Option<Self> {
        use VoxelFormat::{F32, F64, I8, I16, I32, I64, U8, U16, U32, U64};
        match (self, other) {
            (held, other) if held == other => Some(held),
            (U8, U16) | (U16, U8) => Some(U16),
            (U8 | U16, U32) | (U32, U8 | U16) => Some(U32),
            (U8 | U16 | U32, U64) | (U64, U8 | U16 | U32) => Some(U64),
            (I8, I16) | (I16, I8) => Some(I16),
            (I8 | I16, I32) | (I32, I8 | I16) => Some(I32),
            (I8 | I16 | I32, I64) | (I64, I8 | I16 | I32) => Some(I64),
            (U8, I8 | I16) | (I8 | I16, U8) => Some(I16),
            (U16, I8 | I16) | (I8 | I16, U16) => Some(I32),
            (U8 | U16, I32) | (I32, U8 | U16) => Some(I32),
            (U32, I8 | I16 | I32) | (I8 | I16 | I32, U32) => Some(I64),
            (U8 | U16 | U32, I64) | (I64, U8 | U16 | U32) => Some(I64),
            (U8 | U16, F32) | (F32, U8 | U16) => Some(F32),
            (I8 | I16, F32) | (F32, I8 | I16) => Some(F32),
            (U32 | I32, F32) | (F32, U32 | I32) => Some(F64),
            (U8 | U16 | U32, F64) | (F64, U8 | U16 | U32) => Some(F64),
            (I8 | I16 | I32, F64) | (F64, I8 | I16 | I32) => Some(F64),
            (F32, F64) | (F64, F32) => Some(F64),
            _ => None,
        }
    }
}

impl VoxelData {
    pub fn format(&self) -> VoxelFormat {
        match self {
            Self::U8(_) => VoxelFormat::U8,
            Self::U16(_) => VoxelFormat::U16,
            Self::U32(_) => VoxelFormat::U32,
            Self::U64(_) => VoxelFormat::U64,
            Self::I8(_) => VoxelFormat::I8,
            Self::I16(_) => VoxelFormat::I16,
            Self::I32(_) => VoxelFormat::I32,
            Self::I64(_) => VoxelFormat::I64,
            Self::F32(_) => VoxelFormat::F32,
            Self::F64(_) => VoxelFormat::F64,
        }
    }

    pub fn voxel_count(&self) -> usize {
        match self {
            Self::U8(data) => data.len(),
            Self::U16(data) => data.len(),
            Self::U32(data) => data.len(),
            Self::U64(data) => data.len(),
            Self::I8(data) => data.len(),
            Self::I16(data) => data.len(),
            Self::I32(data) => data.len(),
            Self::I64(data) => data.len(),
            Self::F32(data) => data.len(),
            Self::F64(data) => data.len(),
        }
    }

    pub fn bytes(&self) -> u64 {
        (self.voxel_count() * self.format().bytes()) as u64
    }

    pub fn filled(no_data: NoData, count: usize) -> Self {
        no_data.filled(count)
    }

    pub fn reinterpret(format: VoxelFormat, bytes: &[u8]) -> Self {
        Self::from_native_bytes(format, bytes.to_vec())
    }

    pub fn from_native_bytes(format: VoxelFormat, bytes: Vec<u8>) -> Self {
        assert!(
            bytes.len().is_multiple_of(format.bytes()),
            "the bytes hold whole samples of the format"
        );
        macro_rules! decode {
            ($variant:ident, $type:ty) => {
                Self::$variant(
                    bytes
                        .chunks_exact(size_of::<$type>())
                        .map(|sample| {
                            <$type>::from_ne_bytes(
                                sample.try_into().expect("a whole sample is read"),
                            )
                        })
                        .collect(),
                )
            };
        }
        match format {
            VoxelFormat::U8 => Self::U8(bytes),
            VoxelFormat::U16 => decode!(U16, u16),
            VoxelFormat::U32 => decode!(U32, u32),
            VoxelFormat::U64 => decode!(U64, u64),
            VoxelFormat::I8 => Self::I8(bytes.iter().map(|byte| *byte as i8).collect()),
            VoxelFormat::I16 => decode!(I16, i16),
            VoxelFormat::I32 => decode!(I32, i32),
            VoxelFormat::I64 => decode!(I64, i64),
            VoxelFormat::F32 => decode!(F32, f32),
            VoxelFormat::F64 => decode!(F64, f64),
        }
    }

    pub fn from_values(format: VoxelFormat, count: usize, mut next: impl FnMut() -> f64) -> Self {
        macro_rules! build {
            ($variant:ident, $type:ty, $minimum:expr, $maximum:expr) => {
                Self::$variant(
                    (0..count)
                        .map(|_| next().round().clamp($minimum, $maximum) as $type)
                        .collect(),
                )
            };
        }
        match format {
            VoxelFormat::U8 => build!(U8, u8, f64::from(u8::MIN), f64::from(u8::MAX)),
            VoxelFormat::U16 => build!(U16, u16, f64::from(u16::MIN), f64::from(u16::MAX)),
            VoxelFormat::U32 => build!(U32, u32, f64::from(u32::MIN), f64::from(u32::MAX)),
            VoxelFormat::U64 => build!(U64, u64, 0.0, u64::MAX as f64),
            VoxelFormat::I8 => build!(I8, i8, f64::from(i8::MIN), f64::from(i8::MAX)),
            VoxelFormat::I16 => build!(I16, i16, f64::from(i16::MIN), f64::from(i16::MAX)),
            VoxelFormat::I32 => build!(I32, i32, f64::from(i32::MIN), f64::from(i32::MAX)),
            VoxelFormat::I64 => build!(I64, i64, i64::MIN as f64, i64::MAX as f64),
            VoxelFormat::F32 => Self::F32((0..count).map(|_| next() as f32).collect()),
            VoxelFormat::F64 => Self::F64((0..count).map(|_| next()).collect()),
        }
    }

    pub fn cast(self, format: VoxelFormat) -> Self {
        if self.format() == format {
            return self;
        }
        assert_eq!(
            self.format().union(format),
            Some(format),
            "a voxel cast widens the sample type"
        );
        macro_rules! cast {
            ($data:expr) => {
                match format {
                    VoxelFormat::U8 => Self::U8($data.iter().map(|value| *value as u8).collect()),
                    VoxelFormat::U16 => {
                        Self::U16($data.iter().map(|value| *value as u16).collect())
                    }
                    VoxelFormat::U32 => {
                        Self::U32($data.iter().map(|value| *value as u32).collect())
                    }
                    VoxelFormat::U64 => {
                        Self::U64($data.iter().map(|value| *value as u64).collect())
                    }
                    VoxelFormat::I8 => Self::I8($data.iter().map(|value| *value as i8).collect()),
                    VoxelFormat::I16 => {
                        Self::I16($data.iter().map(|value| *value as i16).collect())
                    }
                    VoxelFormat::I32 => {
                        Self::I32($data.iter().map(|value| *value as i32).collect())
                    }
                    VoxelFormat::I64 => {
                        Self::I64($data.iter().map(|value| *value as i64).collect())
                    }
                    VoxelFormat::F32 => {
                        Self::F32($data.iter().map(|value| *value as f32).collect())
                    }
                    VoxelFormat::F64 => {
                        Self::F64($data.iter().map(|value| *value as f64).collect())
                    }
                }
            };
        }
        match &self {
            Self::U8(data) => cast!(data),
            Self::U16(data) => cast!(data),
            Self::U32(data) => cast!(data),
            Self::U64(data) => cast!(data),
            Self::I8(data) => cast!(data),
            Self::I16(data) => cast!(data),
            Self::I32(data) => cast!(data),
            Self::I64(data) => cast!(data),
            Self::F32(data) => cast!(data),
            Self::F64(data) => cast!(data),
        }
    }

    pub fn invert(&mut self) {
        match self {
            Self::U8(data) => data.iter_mut().for_each(|value| *value = !*value),
            Self::U16(data) => data.iter_mut().for_each(|value| *value = !*value),
            Self::U32(data) => data.iter_mut().for_each(|value| *value = !*value),
            Self::U64(data) => data.iter_mut().for_each(|value| *value = !*value),
            Self::I8(data) => data
                .iter_mut()
                .for_each(|value| *value = value.wrapping_neg()),
            Self::I16(data) => data
                .iter_mut()
                .for_each(|value| *value = value.wrapping_neg()),
            Self::I32(data) => data
                .iter_mut()
                .for_each(|value| *value = value.wrapping_neg()),
            Self::I64(data) => data
                .iter_mut()
                .for_each(|value| *value = value.wrapping_neg()),
            Self::F32(data) => data.iter_mut().for_each(|value| *value = 1.0 - *value),
            Self::F64(data) => data.iter_mut().for_each(|value| *value = 1.0 - *value),
        }
    }

    pub fn blit(&mut self, source: &Self, from: Placement, to: Placement, columns: u32, rows: u32) {
        assert_eq!(
            self.format(),
            source.format(),
            "a blit copies the same voxel format"
        );
        let from = from.usize();
        let to = to.usize();
        let columns = columns as usize;
        let rows = rows as usize;
        macro_rules! blit {
            ($variant:ident) => {
                if let (Self::$variant(target), Self::$variant(source)) = (&mut *self, source) {
                    blit_rows(target, to, source, from, columns, rows);
                }
            };
        }
        blit!(U8);
        blit!(U16);
        blit!(U32);
        blit!(U64);
        blit!(I8);
        blit!(I16);
        blit!(I32);
        blit!(I64);
        blit!(F32);
        blit!(F64);
    }

    pub fn to_le_bytes(&self) -> Vec<u8> {
        match self {
            Self::U8(data) => data.clone(),
            Self::I8(data) => data.iter().map(|value| *value as u8).collect(),
            Self::U16(data) => data.iter().flat_map(|value| value.to_le_bytes()).collect(),
            Self::U32(data) => data.iter().flat_map(|value| value.to_le_bytes()).collect(),
            Self::U64(data) => data.iter().flat_map(|value| value.to_le_bytes()).collect(),
            Self::I16(data) => data.iter().flat_map(|value| value.to_le_bytes()).collect(),
            Self::I32(data) => data.iter().flat_map(|value| value.to_le_bytes()).collect(),
            Self::I64(data) => data.iter().flat_map(|value| value.to_le_bytes()).collect(),
            Self::F32(data) => data.iter().flat_map(|value| value.to_le_bytes()).collect(),
            Self::F64(data) => data.iter().flat_map(|value| value.to_le_bytes()).collect(),
        }
    }

    pub fn for_each_le_bytes(&self, visit: &mut impl FnMut(&[u8])) {
        match self {
            Self::U8(data) => emit_le_bytes(data, visit),
            Self::U16(data) => emit_le_bytes(data, visit),
            Self::U32(data) => emit_le_bytes(data, visit),
            Self::U64(data) => emit_le_bytes(data, visit),
            Self::I8(data) => emit_le_bytes(data, visit),
            Self::I16(data) => emit_le_bytes(data, visit),
            Self::I32(data) => emit_le_bytes(data, visit),
            Self::I64(data) => emit_le_bytes(data, visit),
            Self::F32(data) => emit_le_bytes(data, visit),
            Self::F64(data) => emit_le_bytes(data, visit),
        }
    }

    pub fn from_le_bytes(format: VoxelFormat, bytes: &[u8]) -> Self {
        assert!(
            bytes.len().is_multiple_of(format.bytes()),
            "the bytes hold whole samples of the format"
        );
        macro_rules! decode {
            ($variant:ident, $type:ty) => {
                Self::$variant(
                    bytes
                        .chunks_exact(size_of::<$type>())
                        .map(|sample| {
                            <$type>::from_le_bytes(
                                sample.try_into().expect("a whole sample is read"),
                            )
                        })
                        .collect(),
                )
            };
        }
        match format {
            VoxelFormat::U8 => Self::U8(bytes.to_vec()),
            VoxelFormat::U16 => decode!(U16, u16),
            VoxelFormat::U32 => decode!(U32, u32),
            VoxelFormat::U64 => decode!(U64, u64),
            VoxelFormat::I8 => Self::I8(bytes.iter().map(|byte| *byte as i8).collect()),
            VoxelFormat::I16 => decode!(I16, i16),
            VoxelFormat::I32 => decode!(I32, i32),
            VoxelFormat::I64 => decode!(I64, i64),
            VoxelFormat::F32 => decode!(F32, f32),
            VoxelFormat::F64 => decode!(F64, f64),
        }
    }

    pub fn gather(&self, offset: usize, stride: usize, count: usize) -> Self {
        match self {
            Self::U8(data) => Self::U8(gather(data, offset, stride, count)),
            Self::U16(data) => Self::U16(gather(data, offset, stride, count)),
            Self::U32(data) => Self::U32(gather(data, offset, stride, count)),
            Self::U64(data) => Self::U64(gather(data, offset, stride, count)),
            Self::I8(data) => Self::I8(gather(data, offset, stride, count)),
            Self::I16(data) => Self::I16(gather(data, offset, stride, count)),
            Self::I32(data) => Self::I32(gather(data, offset, stride, count)),
            Self::I64(data) => Self::I64(gather(data, offset, stride, count)),
            Self::F32(data) => Self::F32(gather(data, offset, stride, count)),
            Self::F64(data) => Self::F64(gather(data, offset, stride, count)),
        }
    }

    pub fn range(&self) -> Intensity {
        let mut minimum = f64::INFINITY;
        let mut maximum = f64::NEG_INFINITY;
        self.for_each_wide(|value| {
            if value.is_finite() {
                if value < minimum {
                    minimum = value;
                }
                if value > maximum {
                    maximum = value;
                }
            }
        });
        if minimum > maximum {
            return Intensity::new(0.0, 0.0);
        }
        Intensity::new(
            minimum.clamp(-f64::from(f32::MAX), f64::from(f32::MAX)) as f32,
            maximum.clamp(-f64::from(f32::MAX), f64::from(f32::MAX)) as f32,
        )
    }

    pub(crate) fn units(
        &self,
        intensity: Intensity,
        no_data: Option<NoData>,
        depth: Depth,
    ) -> VoxelUnits<'_> {
        VoxelUnits {
            data: self,
            units: Units::new(intensity, no_data, depth),
        }
    }

    pub fn write_values(&self, out: &mut [f32]) {
        assert_eq!(
            out.len(),
            self.voxel_count(),
            "the destination must hold every voxel"
        );
        let mut index = 0;
        self.for_each_value(|value| {
            out[index] = value;
            index += 1;
        });
    }

    pub fn write_values_absent_as_nan(&self, no_data: Option<NoData>, out: &mut [f32]) {
        assert_eq!(
            out.len(),
            self.voxel_count(),
            "the destination must hold every voxel"
        );
        let Some(no_data) = no_data else {
            self.write_values(out);
            return;
        };
        macro_rules! held {
            ($($variant:ident),*) => {
                match self {
                    $(Self::$variant(data) => {
                        for (slot, value) in out.iter_mut().zip(data.iter()) {
                            *slot = match value.is_no_data(no_data) {
                                true => f32::NAN,
                                false => value.to_f32(),
                            };
                        }
                    })*
                }
            };
        }
        held!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
    }

    pub fn write_wide_values(&self, out: &mut [f64]) {
        assert_eq!(
            out.len(),
            self.voxel_count(),
            "the destination must hold every voxel"
        );
        let mut index = 0;
        self.for_each_wide(|value| {
            out[index] = value;
            index += 1;
        });
    }

    pub fn write_wide_values_absent_as_nan(&self, no_data: Option<NoData>, out: &mut [f64]) {
        assert_eq!(
            out.len(),
            self.voxel_count(),
            "the destination must hold every voxel"
        );
        let Some(no_data) = no_data else {
            self.write_wide_values(out);
            return;
        };
        macro_rules! held {
            ($($variant:ident),*) => {
                match self {
                    $(Self::$variant(data) => {
                        for (slot, value) in out.iter_mut().zip(data.iter()) {
                            *slot = match value.is_no_data(no_data) {
                                true => f64::NAN,
                                false => value.to_f64(),
                            };
                        }
                    })*
                }
            };
        }
        held!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
    }

    pub fn value(&self, index: usize) -> f32 {
        match self {
            Self::U8(data) => value_of(data, index),
            Self::U16(data) => value_of(data, index),
            Self::U32(data) => value_of(data, index),
            Self::U64(data) => value_of(data, index),
            Self::I8(data) => value_of(data, index),
            Self::I16(data) => value_of(data, index),
            Self::I32(data) => value_of(data, index),
            Self::I64(data) => value_of(data, index),
            Self::F32(data) => value_of(data, index),
            Self::F64(data) => value_of(data, index),
        }
    }

    pub fn wide_value(&self, index: usize) -> f64 {
        match self {
            Self::U8(data) => wide_of(data, index),
            Self::U16(data) => wide_of(data, index),
            Self::U32(data) => wide_of(data, index),
            Self::U64(data) => wide_of(data, index),
            Self::I8(data) => wide_of(data, index),
            Self::I16(data) => wide_of(data, index),
            Self::I32(data) => wide_of(data, index),
            Self::I64(data) => wide_of(data, index),
            Self::F32(data) => wide_of(data, index),
            Self::F64(data) => wide_of(data, index),
        }
    }

    pub fn region(&self, extent: Extent, x: Range<u32>, y: Range<u32>, z: Range<u32>) -> Self {
        assert!(
            x.start < x.end && x.end <= extent.x(),
            "the x range lies inside the extent"
        );
        assert!(
            y.start < y.end && y.end <= extent.y(),
            "the y range lies inside the extent"
        );
        assert!(
            z.start < z.end && z.end <= extent.z(),
            "the z range lies inside the extent"
        );
        match self {
            Self::U8(data) => Self::U8(extract(data, extent, &x, &y, &z)),
            Self::U16(data) => Self::U16(extract(data, extent, &x, &y, &z)),
            Self::U32(data) => Self::U32(extract(data, extent, &x, &y, &z)),
            Self::U64(data) => Self::U64(extract(data, extent, &x, &y, &z)),
            Self::I8(data) => Self::I8(extract(data, extent, &x, &y, &z)),
            Self::I16(data) => Self::I16(extract(data, extent, &x, &y, &z)),
            Self::I32(data) => Self::I32(extract(data, extent, &x, &y, &z)),
            Self::I64(data) => Self::I64(extract(data, extent, &x, &y, &z)),
            Self::F32(data) => Self::F32(extract(data, extent, &x, &y, &z)),
            Self::F64(data) => Self::F64(extract(data, extent, &x, &y, &z)),
        }
    }

    pub fn for_each_value(&self, visit: impl FnMut(f32)) {
        match self {
            Self::U8(data) => for_each(data, visit),
            Self::U16(data) => for_each(data, visit),
            Self::U32(data) => for_each(data, visit),
            Self::U64(data) => for_each(data, visit),
            Self::I8(data) => for_each(data, visit),
            Self::I16(data) => for_each(data, visit),
            Self::I32(data) => for_each(data, visit),
            Self::I64(data) => for_each(data, visit),
            Self::F32(data) => for_each(data, visit),
            Self::F64(data) => for_each(data, visit),
        }
    }

    fn for_each_wide(&self, visit: impl FnMut(f64)) {
        match self {
            Self::U8(data) => for_each_wide(data, visit),
            Self::U16(data) => for_each_wide(data, visit),
            Self::U32(data) => for_each_wide(data, visit),
            Self::U64(data) => for_each_wide(data, visit),
            Self::I8(data) => for_each_wide(data, visit),
            Self::I16(data) => for_each_wide(data, visit),
            Self::I32(data) => for_each_wide(data, visit),
            Self::I64(data) => for_each_wide(data, visit),
            Self::F32(data) => for_each_wide(data, visit),
            Self::F64(data) => for_each_wide(data, visit),
        }
    }

    pub fn for_each_present_wide(&self, no_data: Option<NoData>, mut visit: impl FnMut(f64)) {
        macro_rules! present {
            ($($variant:ident),*) => {
                match self {
                    $(Self::$variant(data) => data.iter().for_each(|value| {
                        if !no_data.is_some_and(|no_data| value.is_no_data(no_data)) {
                            visit(value.to_f64());
                        }
                    }),)*
                }
            };
        }
        present!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
    }

    pub fn sample(
        &self,
        dims: [usize; 3],
        position: [f64; 3],
        filter: crate::Filter,
        no_data: Option<NoData>,
    ) -> Option<f64> {
        macro_rules! held {
            ($($variant:ident),*) => {
                match self {
                    $(Self::$variant(data) => crate::resample(data, dims, position, filter, no_data),)*
                }
            };
        }
        held!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
    }

    pub fn set_value(&mut self, index: usize, value: f32) {
        macro_rules! held {
            ($($variant:ident),*) => {
                match self {
                    $(Self::$variant(data) => {
                        assert!(index < data.len(), "the voxel lies inside the volume");
                        data[index] = VoxelValue::from_f32(value);
                    })*
                }
            };
        }
        held!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
    }

    pub fn set_wide_value(&mut self, index: usize, value: f64) {
        macro_rules! held {
            ($($variant:ident),*) => {
                match self {
                    $(Self::$variant(data) => {
                        assert!(index < data.len(), "the voxel lies inside the volume");
                        data[index] = VoxelValue::from_f64(value);
                    })*
                }
            };
        }
        held!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
    }

    pub fn copy_voxel(&mut self, target: usize, source: &Self, at: usize) {
        assert_eq!(
            self.format(),
            source.format(),
            "a voxel copy keeps its format"
        );
        assert!(
            target < self.voxel_count() && at < source.voxel_count(),
            "a copied voxel lies inside both volumes"
        );
        macro_rules! held {
            ($($variant:ident),*) => {
                match (self, source) {
                    $( (Self::$variant(destination), Self::$variant(source)) => {
                        destination[target] = source[at];
                    })*
                    _ => unreachable!("a voxel copy keeps its format"),
                }
            };
        }
        held!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
    }
}

impl VoxelUnits<'_> {
    pub(crate) fn quantize<Q: Quantum>(&self, range: Range<usize>, out: &mut [Q]) {
        let count = range.end - range.start;
        assert!(
            range.start < range.end && range.end <= self.data.voxel_count(),
            "a quantized run covers voxels inside the data"
        );
        assert_eq!(
            out.len(),
            count,
            "a quantized run holds one slot per voxel it covers"
        );
        let units = self.units;
        let out = &mut out[..count];
        match self.data {
            VoxelData::U8(data) => quantize_range(&data[range], out, units),
            VoxelData::U16(data) => quantize_range(&data[range], out, units),
            VoxelData::U32(data) => quantize_range(&data[range], out, units),
            VoxelData::U64(data) => quantize_range(&data[range], out, units),
            VoxelData::I8(data) => quantize_range(&data[range], out, units),
            VoxelData::I16(data) => quantize_range(&data[range], out, units),
            VoxelData::I32(data) => quantize_range(&data[range], out, units),
            VoxelData::I64(data) => quantize_range(&data[range], out, units),
            VoxelData::F32(data) => quantize_range(&data[range], out, units),
            VoxelData::F64(data) => quantize_range(&data[range], out, units),
        }
    }

    pub(crate) fn quantize_pair(
        &self,
        other: &Self,
        range: Range<usize>,
        byte_out: &mut [u8],
        word_out: &mut [u16],
    ) {
        let count = range.end - range.start;
        assert!(
            range.start < range.end && range.end <= self.data.voxel_count(),
            "a quantized run covers voxels inside the data"
        );
        assert_eq!(
            byte_out.len(),
            count,
            "a quantized run holds one slot per voxel it covers"
        );
        assert_eq!(
            word_out.len(),
            count,
            "a quantized run holds one slot per voxel it covers"
        );
        assert!(
            std::ptr::eq(self.data, other.data),
            "a paired quantization reads one voxel run"
        );
        let (units, other_units) = (self.units, other.units);
        match self.data {
            VoxelData::U8(data) => {
                quantize_pair_range(&data[range], units, other_units, byte_out, word_out)
            }
            VoxelData::U16(data) => {
                quantize_pair_range(&data[range], units, other_units, byte_out, word_out)
            }
            VoxelData::U32(data) => {
                quantize_pair_range(&data[range], units, other_units, byte_out, word_out)
            }
            VoxelData::U64(data) => {
                quantize_pair_range(&data[range], units, other_units, byte_out, word_out)
            }
            VoxelData::I8(data) => {
                quantize_pair_range(&data[range], units, other_units, byte_out, word_out)
            }
            VoxelData::I16(data) => {
                quantize_pair_range(&data[range], units, other_units, byte_out, word_out)
            }
            VoxelData::I32(data) => {
                quantize_pair_range(&data[range], units, other_units, byte_out, word_out)
            }
            VoxelData::I64(data) => {
                quantize_pair_range(&data[range], units, other_units, byte_out, word_out)
            }
            VoxelData::F32(data) => {
                quantize_pair_range(&data[range], units, other_units, byte_out, word_out)
            }
            VoxelData::F64(data) => {
                quantize_pair_range(&data[range], units, other_units, byte_out, word_out)
            }
        }
    }
}

fn emit_le_bytes<T: bytemuck::Pod>(data: &[T], visit: &mut impl FnMut(&[u8])) {
    if cfg!(target_endian = "little") {
        visit(bytemuck::cast_slice(data));
        return;
    }
    let mut reversed = [0u8; 8];
    for value in data {
        let native = bytemuck::bytes_of(value);
        let slot = &mut reversed[..native.len()];
        for (target, byte) in slot.iter_mut().zip(native.iter().rev()) {
            *target = *byte;
        }
        visit(slot);
    }
}

fn quantize_pair_range<T: VoxelValue>(
    data: &[T],
    byte_units: Units,
    word_units: Units,
    byte_out: &mut [u8],
    word_out: &mut [u16],
) {
    for ((byte, word), raw) in byte_out.iter_mut().zip(word_out.iter_mut()).zip(data) {
        let value = raw.to_f32();
        *byte = match byte_units.held(*raw) {
            true => u8::ZERO,
            false => u8::of(byte_units.unit(value)),
        };
        *word = match word_units.held(*raw) {
            true => u16::ZERO,
            false => u16::of(word_units.unit(value)),
        };
    }
}

fn quantize_range<T: VoxelValue, Q: Quantum>(data: &[T], out: &mut [Q], units: Units) {
    if units.no_data.is_some() {
        for (slot, value) in out.iter_mut().zip(data) {
            *slot = match units.held(*value) {
                true => Q::ZERO,
                false => Q::of(units.unit(value.to_f32())),
            };
        }
        return;
    }
    for (slot, value) in out.iter_mut().zip(data) {
        *slot = Q::of(units.unit(value.to_f32()));
    }
}

fn for_each<T: VoxelValue>(data: &[T], mut visit: impl FnMut(f32)) {
    data.iter().for_each(|value| visit(value.to_f32()));
}

fn for_each_wide<T: VoxelValue>(data: &[T], mut visit: impl FnMut(f64)) {
    data.iter().for_each(|value| visit(value.to_f64()));
}

fn value_of<T: VoxelValue>(data: &[T], index: usize) -> f32 {
    assert!(index < data.len(), "the voxel lies inside the volume");
    data[index].to_f32()
}

fn wide_of<T: VoxelValue>(data: &[T], index: usize) -> f64 {
    assert!(index < data.len(), "the voxel lies inside the volume");
    data[index].to_f64()
}

fn gather<T: Copy>(data: &[T], offset: usize, stride: usize, count: usize) -> Vec<T> {
    assert!(
        stride > 0,
        "a gathered sample advances by at least one slot"
    );
    assert!(
        offset + stride * count.saturating_sub(1) < data.len(),
        "a gathered sample lies inside the data"
    );
    (0..count)
        .map(|index| data[offset + index * stride])
        .collect()
}

pub struct Placement {
    width: u32,
    origin: [u32; 2],
}

impl Placement {
    pub fn new(width: u32, origin: [u32; 2]) -> Self {
        Self { width, origin }
    }

    fn usize(self) -> (usize, [usize; 2]) {
        (self.width as usize, self.origin.map(|value| value as usize))
    }
}

fn blit_rows<T: Copy>(
    target: &mut [T],
    to: (usize, [usize; 2]),
    source: &[T],
    from: (usize, [usize; 2]),
    columns: usize,
    rows: usize,
) {
    let (target_width, target_origin) = to;
    let (source_width, source_origin) = from;
    assert!(
        source.len() >= source_width * (source_origin[1] + rows),
        "a blitted block holds its source rectangle"
    );
    for row in 0..rows {
        let start = (target_origin[1] + row) * target_width + target_origin[0];
        let at = (source_origin[1] + row) * source_width + source_origin[0];
        target[start..start + columns].copy_from_slice(&source[at..at + columns]);
    }
}

fn extract<T: Copy>(
    source: &[T],
    extent: Extent,
    x: &Range<u32>,
    y: &Range<u32>,
    z: &Range<u32>,
) -> Vec<T> {
    let width = (x.end - x.start) as usize;
    let mut values =
        Vec::with_capacity(width * (y.end - y.start) as usize * (z.end - z.start) as usize);
    for z in z.clone() {
        for y in y.clone() {
            let start = extent.index(x.start, y, z) as usize;
            values.extend_from_slice(&source[start..start + width]);
        }
    }
    values
}

macro_rules! value {
    ($type:ty, $minimum:expr, $maximum:expr, $variant:ident) => {
        impl VoxelValue for $type {
            fn to_f32(self) -> f32 {
                self as f32
            }

            fn to_f64(self) -> f64 {
                self as f64
            }

            fn from_f32(value: f32) -> Self {
                value.round().clamp($minimum as f32, $maximum as f32) as Self
            }

            fn from_f64(value: f64) -> Self {
                value.round().clamp($minimum as f64, $maximum as f64) as Self
            }

            fn is_no_data(self, no_data: NoData) -> bool {
                matches!(no_data, NoData::$variant(held) if held == self)
            }
        }
    };
}

value!(u8, u8::MIN, u8::MAX, U8);
value!(u16, u16::MIN, u16::MAX, U16);
value!(u32, u32::MIN, u32::MAX, U32);
value!(u64, u64::MIN, u64::MAX, U64);
value!(i8, i8::MIN, i8::MAX, I8);
value!(i16, i16::MIN, i16::MAX, I16);
value!(i32, i32::MIN, i32::MAX, I32);
value!(i64, i64::MIN, i64::MAX, I64);

impl VoxelValue for f32 {
    fn to_f32(self) -> f32 {
        self
    }

    fn to_f64(self) -> f64 {
        f64::from(self)
    }

    fn from_f32(value: f32) -> Self {
        value
    }

    fn from_f64(value: f64) -> Self {
        value as f32
    }

    fn is_no_data(self, no_data: NoData) -> bool {
        matches!(no_data, NoData::F32(held) if held == self || (held.is_nan() && self.is_nan()))
    }
}

impl VoxelValue for f64 {
    fn to_f32(self) -> f32 {
        self as f32
    }

    fn to_f64(self) -> f64 {
        self
    }

    fn from_f32(value: f32) -> Self {
        f64::from(value)
    }

    fn from_f64(value: f64) -> Self {
        value
    }

    fn is_no_data(self, no_data: NoData) -> bool {
        matches!(no_data, NoData::F64(held) if held == self || (held.is_nan() && self.is_nan()))
    }
}
