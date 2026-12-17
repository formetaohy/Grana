use grana_volume::{NoData, Reduction, VoxelData, VoxelSemantics, VoxelValue};

use crate::slice::Plane;
use crate::slice::store::mix;

const REVISION: u32 = 1;

pub(crate) fn stamp(state: u64) -> u64 {
    let mut hash = mix(state, &REVISION.to_le_bytes());
    for semantics in [
        VoxelSemantics::Scalar,
        VoxelSemantics::Label,
        VoxelSemantics::Presence,
        VoxelSemantics::Empty,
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
                        let data = reduced(SliceReduction {
                            lower,
                            upper: None,
                            width: child[0],
                            height: child[1],
                            out_width: width,
                            out_height: height,
                            reduction,
                            fill: match fill {
                                NoData::$variant(value) => value,
                                _ => unreachable!("a reduction fills with the format of its level"),
                            },
                            no_data: declared,
                        });
                        Plane::new(width, height, VoxelData::$variant(data))
                    }
                    (VoxelData::$variant(lower), Some(VoxelData::$variant(upper))) => {
                        let data = reduced(SliceReduction {
                            lower,
                            upper: Some(upper),
                            width: child[0],
                            height: child[1],
                            out_width: width,
                            out_height: height,
                            reduction,
                            fill: match fill {
                                NoData::$variant(value) => value,
                                _ => unreachable!("a reduction fills with the format of its level"),
                            },
                            no_data: declared,
                        });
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

struct SliceReduction<'a, T> {
    lower: &'a [T],
    upper: Option<&'a [T]>,
    width: u32,
    height: u32,
    out_width: u32,
    out_height: u32,
    reduction: Reduction,
    fill: T,
    no_data: Option<NoData>,
}

fn reduced<T: VoxelValue>(input: SliceReduction<'_, T>) -> Vec<T> {
    let SliceReduction {
        lower,
        upper,
        width,
        height,
        out_width,
        out_height,
        reduction,
        fill,
        no_data,
    } = input;
    let x_step = if out_width < width { 2u32 } else { 1u32 };
    let y_step = if out_height < height { 2u32 } else { 1u32 };
    let mut held = Vec::with_capacity((out_width as usize) * (out_height as usize));
    for y in 0..out_height {
        let line = y_step * y;
        for x in 0..out_width {
            let base = x_step * x;
            let mut values = [0.0f64; 8];
            let mut present = 0usize;
            for slice in [Some(lower), upper].into_iter().flatten() {
                for offset in 0..y_step {
                    let at = line + offset;
                    if at >= height {
                        continue;
                    }
                    for step in 0..x_step {
                        let column = base + step;
                        if column >= width {
                            continue;
                        }
                        let value = slice[index(width, height, column, at)];
                        if no_data.is_some_and(|no_data| value.is_no_data(no_data)) {
                            continue;
                        }
                        values[present] = value.to_f64();
                        present += 1;
                    }
                }
            }
            held.push(if present == 0 {
                fill
            } else {
                T::from_f64(reduction.combine(&values[..present], fill.to_f64()))
            });
        }
    }
    held
}

#[cfg(test)]
mod tests {
    use grana_volume::{NoData, Reduction, VoxelData};

    use super::{Plane, reduce};

    fn plane(width: u32, height: u32, values: Vec<u16>) -> Plane {
        Plane::new(width, height, VoxelData::U16(values))
    }

    fn reduced(
        values: Vec<u16>,
        width: u32,
        height: u32,
        out_width: u32,
        out_height: u32,
    ) -> Vec<u16> {
        let lower = plane(width, height, values);
        let out = reduce(
            &lower,
            None,
            out_width,
            out_height,
            Reduction::Average,
            NoData::U16(0),
        );
        match out.data() {
            VoxelData::U16(data) => data.clone(),
            other => panic!("the reduction keeps the u16 format, not {other:?}"),
        }
    }

    #[test]
    fn odd_width_edge_column_is_sampled_once() {
        let out = reduced(vec![10, 20, 30, 40, 100], 5, 1, 3, 1);
        assert_eq!(out, vec![15, 35, 100]);
    }

    #[test]
    fn odd_height_edge_row_is_sampled_once() {
        let out = reduced(vec![10, 20, 30, 40, 100], 1, 5, 1, 3);
        assert_eq!(out, vec![15, 35, 100]);
    }

    #[test]
    fn odd_two_dimensional_edge_is_sampled_once() {
        let values = vec![
            10, 20, 30, 40, 100, 10, 20, 30, 40, 100, 10, 20, 30, 40, 100, 10, 20, 30, 40, 100,
            200, 200, 200, 200, 200,
        ];
        let out = reduced(values, 5, 5, 3, 3);
        assert_eq!(
            out[2 * 3 + 2],
            200,
            "the corner bin holds only the corner voxel"
        );
        assert_eq!(out[0], 15);
        assert_eq!(out[2], 100);
    }

    #[test]
    fn even_halving_pairs_every_voxel_once() {
        let values = vec![2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30, 32];
        let out = reduced(values, 4, 4, 2, 2);
        assert_eq!(out, vec![7, 11, 23, 27]);
    }

    #[test]
    fn no_data_voxels_do_not_join_the_average() {
        let lower = plane(5, 1, vec![7, 7, 30, 50, 100]);
        let out = reduce(&lower, None, 3, 1, Reduction::Average, NoData::U16(7));
        match out.data() {
            VoxelData::U16(data) => {
                assert_eq!(data[0], 7, "a bin of pure no-data stays the fill value");
                assert_eq!(data[1], 40);
                assert_eq!(data[2], 100);
            }
            other => panic!("the reduction keeps the u16 format, not {other:?}"),
        }
    }

    #[test]
    fn presence_reduction_keeps_a_one_voxel_line_alive() {
        let mut values = vec![0u16; 16];
        values[4 + 1] = 1;
        values[2 * 4 + 2] = 1;
        let lower = plane(4, 4, values);
        let present = reduce(&lower, None, 2, 2, Reduction::Presence, NoData::U16(0));
        match present.data() {
            VoxelData::U16(data) => assert_eq!(
                data,
                &vec![1u16, 0, 0, 1],
                "one foreground voxel survives its coarse bin"
            ),
            other => panic!("the reduction keeps the u16 format, not {other:?}"),
        }
        let voted = reduce(&lower, None, 2, 2, Reduction::Dominant, NoData::U16(255));
        match voted.data() {
            VoxelData::U16(data) => assert_eq!(
                data,
                &vec![0u16, 0, 0, 0],
                "a majority vote erases the same line, which is why presence owns binary masks"
            ),
            other => panic!("the reduction keeps the u16 format, not {other:?}"),
        }
    }

    #[test]
    fn dominant_edge_vote_counts_once() {
        let lower = plane(5, 1, vec![1, 1, 2, 2, 3]);
        let out = reduce(&lower, None, 3, 1, Reduction::Dominant, NoData::U16(0));
        match out.data() {
            VoxelData::U16(data) => assert_eq!(data, &vec![1u16, 2, 3]),
            other => panic!("the reduction keeps the u16 format, not {other:?}"),
        }
    }
}
