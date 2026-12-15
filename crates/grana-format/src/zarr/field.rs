use std::ops::Range;

use grana_volume::{VoxelData, voxel_count};
use grana_warp::{Grid, Warp};
use zarrs::array::{Array, ArraySubset};
use zarrs::storage::ReadableStorageTraits;

use crate::zarr::Error;
use crate::zarr::axes::component;
use crate::zarr::element;
use crate::zarr::hcs;
use crate::zarr::metadata::{AxisKind, FieldTransform};
use crate::zarr::root::Root;
use crate::zarr::transform::FieldKind;

const LIMIT: f64 = 1_048_576.0;

fn unsupported(path: &str, detail: impl Into<String>) -> Error {
    Error::Unsupported {
        path: path.to_string(),
        detail: detail.into(),
    }
}

struct Diagonals {
    before_scale: [f64; 3],
    before_offset: [f64; 3],
    after_scale: [f64; 3],
    after_offset: [f64; 3],
}

fn spatial_positions(axes: &[crate::zarr::metadata::Axis]) -> Vec<(usize, usize)> {
    axes.iter()
        .enumerate()
        .filter(|(_, axis)| axis.kind() == AxisKind::Space)
        .filter_map(|(position, axis)| component(axis.name()).map(|world| (world, position)))
        .collect()
}

fn diagonals(path: &str, spec: &FieldTransform) -> Result<Diagonals, Error> {
    let input = spatial_positions(&spec.input_axes);
    let output = spatial_positions(&spec.output_axes);
    let mut result = Diagonals {
        before_scale: [1.0; 3],
        before_offset: [0.0; 3],
        after_scale: [1.0; 3],
        after_offset: [0.0; 3],
    };
    let before_rows = match (spec.before.rows(), spec.before.columns()) {
        (rows, columns) if rows == spec.input_axes.len() && columns == spec.input_axes.len() => {
            input
                .iter()
                .map(|(world, position)| (*world, *position, *position))
                .collect::<Vec<_>>()
        }
        (rows, columns) if rows == input.len() && columns == spec.input_axes.len() => input
            .iter()
            .enumerate()
            .map(|(row, (world, position))| (*world, row, *position))
            .collect::<Vec<_>>(),
        _ => {
            return Err(unsupported(
                path,
                "the transform before a displacement field is not a spatial placement",
            ));
        }
    };
    for (world, row, column) in &before_rows {
        for other in 0..spec.before.columns() {
            if other != *column && spec.before.linear(*row, other) != 0.0 {
                return Err(unsupported(
                    path,
                    "the transform before a displacement field mixes its axes",
                ));
            }
        }
        result.before_scale[*world] = spec.before.linear(*row, *column);
        result.before_offset[*world] = spec.before.offset(*row);
    }
    let after_columns = match (spec.after.rows(), spec.after.columns()) {
        (rows, columns) if rows == spec.output_axes.len() && columns == spec.output_axes.len() => {
            output
                .iter()
                .map(|(world, position)| (*world, *position, *position))
                .collect::<Vec<_>>()
        }
        (rows, columns) if rows == spec.output_axes.len() && columns == output.len() => output
            .iter()
            .enumerate()
            .map(|(column, (world, position))| (*world, *position, column))
            .collect::<Vec<_>>(),
        _ => {
            return Err(unsupported(
                path,
                "the transform after a displacement field is not a spatial placement",
            ));
        }
    };
    for (world, row, column) in &after_columns {
        for other in 0..spec.after.columns() {
            if other != *column && spec.after.linear(*row, other) != 0.0 {
                return Err(unsupported(
                    path,
                    "the transform after a displacement field mixes its axes",
                ));
            }
        }
        result.after_scale[*world] = spec.after.linear(*row, *column);
        result.after_offset[*world] = spec.after.offset(*row);
    }
    Ok(result)
}

fn finite(path: &str, value: f64, what: &str) -> Result<f64, Error> {
    if value.is_finite() && value.abs() <= LIMIT {
        Ok(value)
    } else {
        Err(unsupported(
            path,
            format!("the displacement field {what} lies outside the supported range"),
        ))
    }
}

pub(crate) fn load(root: &Root, group: &str, spec: &FieldTransform) -> Result<Warp, Error> {
    let tag = root.tag(group);
    let diagonals = diagonals(&tag, spec)?;
    let field_group = hcs::join(group, &spec.path);
    let field_tag = root.tag(&field_group);
    let attributes = hcs::attributes(root, &field_group)?;
    let metadata = crate::zarr::metadata::parse(root, &field_group, &attributes)?;
    let axes = match &metadata.source.name {
        Some(name) => metadata
            .systems
            .iter()
            .find(|system| system.name() == name)
            .map(|system| system.axes().to_vec())
            .unwrap_or_else(|| metadata.axes.clone()),
        None => metadata.axes.clone(),
    };
    let dataset = metadata
        .source
        .datasets
        .first()
        .ok_or_else(|| unsupported(&field_tag, "the displacement field lists no dataset"))?;
    if dataset.scale.len() != axes.len() || dataset.translation.len() != axes.len() {
        return Err(unsupported(
            &field_tag,
            "the displacement field scales do not cover its axes",
        ));
    }
    let array_path = hcs::join(&field_group, &dataset.path);
    let array: Array<dyn ReadableStorageTraits> = Array::open(root.readable(), &array_path)
        .map_err(|error| Error::Open {
            path: array_path.clone(),
            detail: error.to_string(),
        })?;
    let element = element::of(&field_tag, &array)?;
    if !matches!(
        element.format(),
        grana_volume::VoxelFormat::F32 | grana_volume::VoxelFormat::F64
    ) || element.components() != 1
    {
        return Err(unsupported(
            &field_tag,
            "the displacement field does not hold floating point vectors",
        ));
    }
    let shape = array.shape();
    if shape.len() != axes.len() {
        return Err(unsupported(
            &field_tag,
            "the displacement field array disagrees with its axes",
        ));
    }
    let expected = match spec.kind {
        FieldKind::Displacements => "displacement",
        FieldKind::Coordinates => "coordinate",
    };
    let mut component_axis = None;
    let mut spatial: [usize; 3] = [usize::MAX; 3];
    let mut present = [false; 3];
    for (position, axis) in axes.iter().enumerate() {
        if axis.declared_type() == Some(expected) {
            if component_axis.replace(position).is_some() {
                return Err(unsupported(
                    &field_tag,
                    "the displacement field declares its vector axis twice",
                ));
            }
            continue;
        }
        match axis.kind() {
            AxisKind::Space => {
                let Some(world) = component(axis.name()) else {
                    return Err(unsupported(
                        &field_tag,
                        "the displacement field names a spatial axis outside x, y and z",
                    ));
                };
                if present[world] {
                    return Err(unsupported(
                        &field_tag,
                        "the displacement field names a spatial axis twice",
                    ));
                }
                present[world] = true;
                spatial[world] = position;
            }
            _ => {
                if shape[position] != 1 {
                    return Err(unsupported(
                        &field_tag,
                        "the displacement field varies along a non-spatial axis",
                    ));
                }
            }
        }
    }
    let Some(component_axis) = component_axis else {
        return Err(unsupported(
            &field_tag,
            "the displacement field declares no vector axis",
        ));
    };
    if axes[component_axis].discrete() != Some(true) {
        return Err(unsupported(
            &field_tag,
            "the displacement field vector axis is not discrete",
        ));
    }
    for (position, axis) in axes.iter().enumerate() {
        if axis.kind() == AxisKind::Space && position < component_axis {
            return Err(unsupported(
                &field_tag,
                "the displacement field vector axis follows a spatial axis",
            ));
        }
        if axis.kind() == AxisKind::Time && position > component_axis {
            return Err(unsupported(
                &field_tag,
                "the displacement field vector axis precedes the time axis",
            ));
        }
    }
    let expected = match spec.kind {
        FieldKind::Displacements => {
            if spec.input_axes.len() != spec.output_axes.len() {
                return Err(unsupported(
                    &field_tag,
                    "a displacement field joins coordinate systems of different dimensions",
                ));
            }
            spec.input_axes.len()
        }
        FieldKind::Coordinates => spec.output_axes.len(),
    };
    if shape[component_axis] as usize != expected {
        return Err(unsupported(
            &field_tag,
            "the displacement field vectors do not cover the output axes",
        ));
    }
    for (slot, column) in dataset.columns.iter().enumerate() {
        for other in 0..3 {
            let value = column[other];
            if other != slot && value.abs() > 1.0e-9 * (1.0 + column[slot].abs()) {
                return Err(unsupported(
                    &field_tag,
                    "the displacement field placement mixes its axes",
                ));
            }
        }
    }
    let input_spatial = spatial_positions(&spec.input_axes);
    for world in 0..3 {
        if !present[world] {
            continue;
        }
        let position = spatial[world];
        let input_axis = input_spatial
            .iter()
            .find(|(held, _)| *held == world)
            .map(|(_, held)| *held);
        let Some(input_position) = input_axis else {
            return Err(unsupported(
                &field_tag,
                "the displacement field spans an axis the image does not",
            ));
        };
        if spec.input_axes[input_position].unit() != axes[position].unit() {
            return Err(unsupported(
                &field_tag,
                "the displacement field and the image disagree on a spatial unit",
            ));
        }
        let column = dataset.columns[world][world];
        let expected_column = dataset.scale[position] * axes[position].factor();
        if (column - expected_column).abs() > 1.0e-9 * (1.0 + expected_column.abs()) {
            return Err(unsupported(
                &field_tag,
                "the displacement field placement disagrees with its scales",
            ));
        }
    }
    let mut dims = [1u32; 3];
    for world in 0..3 {
        if present[world] {
            dims[world] = u32::try_from(shape[spatial[world]])
                .map_err(|_| unsupported(&field_tag, "the displacement field axis is too long"))?;
        }
    }
    if voxel_count(dims, 4).is_none() {
        return Err(unsupported(
            &field_tag,
            "the displacement field exceeds the supported size",
        ));
    }
    let nodes = dims[0] as usize * dims[1] as usize * dims[2] as usize;
    let output_positions = spatial_positions(&spec.output_axes);
    let mut vectors = vec![[0.0f32; 3]; nodes];
    let subset_shape: Vec<u64> = shape
        .iter()
        .enumerate()
        .map(|(position, extent)| {
            if position == component_axis {
                1
            } else {
                *extent
            }
        })
        .collect();
    let mut strides = vec![1u64; shape.len()];
    for axis in (0..shape.len().saturating_sub(1)).rev() {
        strides[axis] = strides[axis + 1] * subset_shape[axis + 1];
    }
    for output_position in 0..spec.output_axes.len() {
        let ranges: Vec<Range<u64>> = shape
            .iter()
            .enumerate()
            .map(|(position, extent)| {
                if position == component_axis {
                    output_position as u64..output_position as u64 + 1
                } else if present
                    .iter()
                    .enumerate()
                    .any(|(world, held)| *held && spatial[world] == position)
                {
                    0..*extent
                } else {
                    0..1
                }
            })
            .collect();
        let subset = ArraySubset::new_with_ranges(&ranges);
        let data = element::retrieve(&array, &subset, &array_path)?;
        let values: Vec<f32> = match &data {
            VoxelData::F32(values) => values.clone(),
            VoxelData::F64(values) => values.iter().map(|value| *value as f32).collect(),
            other => {
                return Err(unsupported(
                    &field_tag,
                    format!(
                        "the displacement field reads as {:?}, not floating point",
                        other.format()
                    ),
                ));
            }
        };
        if values.len() != nodes {
            return Err(unsupported(
                &field_tag,
                "the displacement field component disagrees with its grid",
            ));
        }
        let Some(world) = output_positions
            .iter()
            .find(|(_, position)| *position == output_position)
            .map(|(world, _)| *world)
        else {
            continue;
        };
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let mut flat = 0usize;
                    for (world_axis, held) in present.iter().enumerate() {
                        if *held {
                            flat += [x, y, z][world_axis] as usize
                                * strides[spatial[world_axis]] as usize;
                        }
                    }
                    let node = (x + dims[0] * (y + dims[1] * z)) as usize;
                    vectors[node][world] = values[flat];
                }
            }
        }
    }
    let origin = [0, 1, 2].map(|world| {
        if present[world] {
            dataset.translation[spatial[world]]
        } else {
            0.0
        }
    });
    let step = [0, 1, 2].map(|world| {
        if present[world] {
            dataset.scale[spatial[world]]
        } else {
            1.0
        }
    });
    for world in 0..3 {
        if present[world] && (step[world] == 0.0 || !step[world].is_finite()) {
            return Err(unsupported(
                &field_tag,
                "the displacement field steps by zero or a non-finite distance",
            ));
        }
    }
    let values = warp_values(
        &field_tag,
        spec,
        &diagonals,
        &Lattice {
            dims,
            origin,
            step,
            present,
            vectors: &vectors,
        },
    )?;
    let mut grid_origin = [0.0f32; 3];
    let mut grid_step = [1.0f32; 3];
    for world in 0..3 {
        let (raw_origin, raw_step) = if spec.inverted {
            (
                (origin[world] - diagonals.before_offset[world]) / diagonals.before_scale[world],
                step[world] / diagonals.before_scale[world],
            )
        } else {
            (
                diagonals.after_offset[world] + diagonals.after_scale[world] * origin[world],
                diagonals.after_scale[world] * step[world],
            )
        };
        grid_origin[world] = finite(&field_tag, raw_origin, "origin")? as f32;
        grid_step[world] = finite(&field_tag, raw_step, "step")? as f32;
        if grid_step[world] == 0.0 {
            return Err(unsupported(
                &field_tag,
                "the displacement field collapses an axis",
            ));
        }
        if !grid_origin[world].is_finite() || !grid_step[world].is_finite() {
            return Err(unsupported(
                &field_tag,
                "the displacement field lies outside the supported range",
            ));
        }
    }
    Ok(Warp::field(
        Grid::new(dims, grid_origin, grid_step, values).interpolated(spec.interpolation),
    ))
}

struct Lattice<'a> {
    dims: [u32; 3],
    origin: [f64; 3],
    step: [f64; 3],
    present: [bool; 3],
    vectors: &'a [[f32; 3]],
}

fn warp_values(
    path: &str,
    spec: &FieldTransform,
    diagonals: &Diagonals,
    lattice: &Lattice<'_>,
) -> Result<Vec<[f32; 3]>, Error> {
    let &Lattice {
        dims,
        origin,
        step,
        present,
        vectors,
    } = lattice;
    let mut sampler = None;
    if spec.kind == FieldKind::Coordinates {
        for vector in vectors {
            for value in vector {
                finite(path, f64::from(*value), "value")?;
            }
        }
        let mut sampled_origin = [0.0f32; 3];
        let mut sampled_step = [1.0f32; 3];
        for axis in 0..3 {
            sampled_origin[axis] = finite(path, origin[axis], "origin")? as f32;
            sampled_step[axis] = finite(path, step[axis], "step")? as f32;
        }
        sampler = Some(
            Grid::new(dims, sampled_origin, sampled_step, vectors.to_vec())
                .interpolated(spec.interpolation),
        );
    }
    let mut values = Vec::with_capacity(vectors.len());
    for (index, vector) in vectors.iter().enumerate() {
        let node = [
            (index as u32 % dims[0]) as f64,
            ((index as u32 / dims[0]) % dims[1]) as f64,
            (index as u32 / (dims[0] * dims[1])) as f64,
        ];
        let point = [0, 1, 2].map(|axis| origin[axis] + node[axis] * step[axis]);
        let offset = [0, 1, 2].map(|axis| {
            let raw = match spec.kind {
                FieldKind::Displacements => f64::from(vector[axis]),
                FieldKind::Coordinates => {
                    let grid = sampler.as_ref().expect("a coordinate field samples");
                    let mut solved = point;
                    for _ in 0..8 {
                        let held = grid.sample(solved.map(|value| value as f32));
                        let correction = [0, 1, 2].map(|a| point[a] - f64::from(held[a]));
                        if correction.iter().all(|value| *value == 0.0) {
                            break;
                        }
                        solved = [0, 1, 2].map(|a| solved[a] + correction[a]);
                    }
                    if spec.inverted {
                        f64::from(vector[axis]) - point[axis]
                    } else {
                        solved[axis] - point[axis]
                    }
                }
            };
            let scaled = if spec.inverted {
                if present[axis] && diagonals.before_scale[axis] == 0.0 {
                    return Err(unsupported(
                        path,
                        "the displacement field transform collapses an axis",
                    ));
                }
                raw / diagonals.before_scale[axis]
            } else if matches!(spec.kind, FieldKind::Displacements) {
                if present[axis] && diagonals.after_scale[axis] == 0.0 {
                    return Err(unsupported(
                        path,
                        "the displacement field transform collapses an axis",
                    ));
                }
                -diagonals.after_scale[axis] * raw
            } else {
                diagonals.after_scale[axis] * raw
            };
            finite(path, scaled, "value").map(|value| value as f32)
        });
        let mut resolved = [0.0f32; 3];
        for (axis, part) in offset.into_iter().enumerate() {
            resolved[axis] = part?;
        }
        values.push(resolved);
    }
    Ok(values)
}
