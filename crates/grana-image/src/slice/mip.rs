use rayon::prelude::*;

use grana_volume::{NoData, Reduction, VoxelData, VoxelSemantics, VoxelValue};

use crate::slice::Plane;
use crate::slice::store::mix;

const REVISION: u32 = 2;

pub(crate) fn stamp(state: u64) -> u64 {
    let mut hash = mix(state, &REVISION.to_le_bytes());
    for semantics in [
        VoxelSemantics::Scalar,
        VoxelSemantics::Label,
        VoxelSemantics::Presence,
    ] {
        hash = mix(hash, &[semantics.code(), semantics.reduction().code()]);
    }
    hash
}

pub(crate) fn reduce(
    lower: &Plane,
    upper: Option<&Plane>,
    width: u32,
    height: u32,
    reduction: Reduction,
    fill: NoData,
) -> Plane {
    if let Some(upper) = upper {
        assert_eq!(
            lower.width(),
            upper.width(),
            "the two slices of a reduction share their width"
        );
        assert_eq!(
            lower.height(),
            upper.height(),
            "the two slices of a reduction share their height"
        );
    }
    assert!(
        width <= lower.width() && height <= lower.height(),
        "a reduced slice holds fewer pixels than the slices it averages"
    );
    let declared = fill.declared();
    let format = lower.data().format();
    if let Some(upper) = upper {
        assert_eq!(
            format,
            upper.data().format(),
            "the two slices of a reduction share their format"
        );
    }
    let child = [lower.width(), lower.height()];
    macro_rules! arms {
        ($($variant:ident),*) => {
            match (lower.data(), upper.map(Plane::data)) {
                $(
                    (VoxelData::$variant(lower), None) => {
                        let data = reduced(
                            lower,
                            None,
                            child[0],
                            child[1],
                            width,
                            height,
                            reduction,
                            match fill {
                                NoData::$variant(value) => value,
                                _ => unreachable!("a reduction fills with the format of its level"),
                            },
                            declared,
                        );
                        Plane::new(width, height, VoxelData::$variant(data))
                    }
                    (VoxelData::$variant(lower), Some(VoxelData::$variant(upper))) => {
                        let data = reduced(
                            lower,
                            Some(upper),
                            child[0],
                            child[1],
                            width,
                            height,
                            reduction,
                            match fill {
                                NoData::$variant(value) => value,
                                _ => unreachable!("a reduction fills with the format of its level"),
                            },
                            declared,
                        );
                        Plane::new(width, height, VoxelData::$variant(data))
                    }
                )*
                _ => panic!("the two slices of a reduction share their format"),
            }
        };
    }
    arms!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
}

fn index(width: u32, height: u32, x: u32, y: u32) -> usize {
    assert!(x < width && y < height, "a sample lies inside its slice");
    x as usize + width as usize * y as usize
}

#[allow(clippy::too_many_arguments)]
fn reduced<T: VoxelValue>(
    lower: &[T],
    upper: Option<&[T]>,
    width: u32,
    height: u32,
    out_width: u32,
    out_height: u32,
    reduction: Reduction,
    fill: T,
    no_data: Option<NoData>,
) -> Vec<T> {
    let x_step = if out_width < width { 2u32 } else { 1u32 };
    let y_step = if out_height < height { 2u32 } else { 1u32 };
    if out_width == 0 {
        return Vec::new();
    }
    let mut held = vec![fill; (out_width as usize) * (out_height as usize)];
    held.par_chunks_mut(out_width as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let line = (y_step * y as u32).min(height - 1);
            for (x, held) in row.iter_mut().enumerate() {
                let base = (x_step * x as u32).min(width - 1);
                let mut values = [0.0f64; 8];
                let mut present = 0usize;
                for slice in [Some(lower), upper].into_iter().flatten() {
                    for offset in 0..y_step {
                        let at = (line + offset).min(height - 1);
                        for step in 0..x_step {
                            let value =
                                slice[index(width, height, (base + step).min(width - 1), at)];
                            if no_data.is_some_and(|no_data| value.is_no_data(no_data)) {
                                continue;
                            }
                            values[present] = value.to_f64();
                            present += 1;
                        }
                    }
                }
                *held = if present == 0 {
                    fill
                } else {
                    T::from_f64(reduction.combine(&values[..present], fill.to_f64()))
                };
            }
        });
    held
}
