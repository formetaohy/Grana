use std::ops::Range;
use std::sync::OnceLock;

use grana_store::{Pages, Pool};
use grana_volume::VoxelFormat;
use openreadout_core::{PixelType, Plane};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub(crate) source: u64,
    pub(crate) level: u32,
    pub(crate) time: u32,
    pub(crate) channel: u32,
    pub(crate) depth: u32,
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Window {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Window {
    pub(crate) fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

impl Key {
    pub(crate) fn window(
        source: u64,
        level: u32,
        time: u32,
        channel: u32,
        depth: u32,
        window: Window,
    ) -> Self {
        Self {
            source,
            level,
            time,
            channel,
            depth,
            x: window.x,
            y: window.y,
            width: window.width,
            height: window.height,
        }
    }

    pub(crate) fn plane(
        source: u64,
        level: u32,
        time: u32,
        channel: u32,
        depth: u32,
        width: u32,
        height: u32,
    ) -> Self {
        Self::window(
            source,
            level,
            time,
            channel,
            depth,
            Window::new(0, 0, width, height),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) channel: u32,
    pub(crate) sample: usize,
    pub(crate) format: VoxelFormat,
}

pub(crate) fn planes() -> &'static Pages<Key, Plane, crate::readout::error::Error> {
    static PLANES: OnceLock<Pages<Key, Plane, crate::readout::error::Error>> = OnceLock::new();
    PLANES.get_or_init(|| Pages::pooled(Pool::Readout, |plane: &Plane| plane.data.len() as u64))
}

pub(crate) trait Sample: Send + Sized {
    fn sample(plane: &Plane, at: usize) -> Self;

    fn row(plane: &Plane, at: usize, stride: usize, out: &mut [Self]) {
        for (column, value) in out.iter_mut().enumerate() {
            *value = Self::sample(plane, at + column * stride);
        }
    }
}

fn widened(plane: &Plane, at: usize) -> f64 {
    plane.pixel_type.sample_f64(&plane.data[at..])
}

macro_rules! native {
    ($type:ty, $pixel:ident) => {
        impl Sample for $type {
            fn sample(plane: &Plane, at: usize) -> Self {
                if plane.pixel_type == PixelType::$pixel {
                    let width = size_of::<$type>();
                    <$type>::from_le_bytes(
                        plane.data[at..at + width]
                            .try_into()
                            .expect("a sample holds its bytes"),
                    )
                } else {
                    widened(plane, at) as $type
                }
            }

            fn row(plane: &Plane, at: usize, stride: usize, out: &mut [Self]) {
                let width = size_of::<$type>();
                if cfg!(target_endian = "little")
                    && plane.pixel_type == PixelType::$pixel
                    && stride == width
                    && at % width == 0
                {
                    out.copy_from_slice(bytemuck::cast_slice(
                        &plane.data[at..at + out.len() * width],
                    ));
                } else {
                    for (column, value) in out.iter_mut().enumerate() {
                        *value = Self::sample(plane, at + column * stride);
                    }
                }
            }
        }
    };
}

impl Sample for u8 {
    fn sample(plane: &Plane, at: usize) -> Self {
        if plane.pixel_type == PixelType::Uint8 {
            plane.data[at]
        } else {
            widened(plane, at) as u8
        }
    }

    fn row(plane: &Plane, at: usize, stride: usize, out: &mut [Self]) {
        if plane.pixel_type == PixelType::Uint8 && stride == 1 {
            out.copy_from_slice(&plane.data[at..at + out.len()]);
        } else {
            for (column, value) in out.iter_mut().enumerate() {
                *value = Self::sample(plane, at + column * stride);
            }
        }
    }
}

impl Sample for i8 {
    fn sample(plane: &Plane, at: usize) -> Self {
        if plane.pixel_type == PixelType::Int8 {
            plane.data[at] as i8
        } else {
            widened(plane, at) as i8
        }
    }

    fn row(plane: &Plane, at: usize, stride: usize, out: &mut [Self]) {
        if plane.pixel_type == PixelType::Int8 && stride == 1 {
            out.copy_from_slice(bytemuck::cast_slice(&plane.data[at..at + out.len()]));
        } else {
            for (column, value) in out.iter_mut().enumerate() {
                *value = Self::sample(plane, at + column * stride);
            }
        }
    }
}

native!(u16, Uint16);
native!(u32, Uint32);
native!(u64, Uint64);
native!(i16, Int16);
native!(i32, Int32);
native!(i64, Int64);
native!(f32, Float);
native!(f64, Double);

pub(crate) fn rows<T: Sample>(
    plane: &Plane,
    sample: usize,
    x: &Range<u32>,
    y: &Range<u32>,
    target: &mut [T],
) {
    let width = (x.end - x.start) as usize;
    let height = (y.end - y.start) as usize;
    assert_eq!(
        target.len(),
        width * height,
        "a plane rectangle fills exactly the requested voxels"
    );
    let samples = plane.samples_per_pixel as usize;
    let bytes = plane.pixel_type.bytes_per_sample();
    let row_bytes = plane.row_bytes();
    for (row, line) in y.clone().enumerate() {
        let start = row_bytes * line as usize + (x.start as usize * samples + sample) * bytes;
        let slot = row * width;
        T::row(
            plane,
            start,
            samples * bytes,
            &mut target[slot..slot + width],
        );
    }
}
