use serde_json::Value;

use crate::zarr::Error;

#[derive(Clone, Debug)]
pub(crate) struct Affine {
    rows: usize,
    columns: usize,
    linear: Vec<f64>,
    offset: Vec<f64>,
}

impl Affine {
    pub(crate) fn identity(dimensions: usize) -> Self {
        let mut affine = Self::zero(dimensions, dimensions);
        for axis in 0..dimensions {
            affine.set(axis, axis, 1.0);
        }
        affine
    }

    pub(crate) fn zero(rows: usize, columns: usize) -> Self {
        Self {
            rows,
            columns,
            linear: vec![0.0; rows * columns],
            offset: vec![0.0; rows],
        }
    }

    pub(crate) fn scale(values: &[f64]) -> Self {
        let mut affine = Self::zero(values.len(), values.len());
        for (axis, value) in values.iter().enumerate() {
            affine.set(axis, axis, *value);
        }
        affine
    }

    pub(crate) fn translation(values: &[f64]) -> Self {
        let mut affine = Self::zero(values.len(), values.len());
        for (axis, value) in values.iter().enumerate() {
            affine.set(axis, axis, 1.0);
            affine.offset[axis] = *value;
        }
        affine
    }

    pub(crate) fn rotation(matrix: &[Vec<f64>]) -> Result<Self, String> {
        let dimensions = matrix.len();
        if matrix.iter().any(|row| row.len() != dimensions) {
            return Err("a rotation matrix is square".to_string());
        }
        let mut affine = Self::zero(dimensions, dimensions);
        for (row, values) in matrix.iter().enumerate() {
            for (column, value) in values.iter().enumerate() {
                affine.set(row, column, *value);
            }
        }
        Ok(affine)
    }

    pub(crate) fn map_axis(permutation: &[usize]) -> Result<Self, String> {
        let dimensions = permutation.len();
        let mut seen = vec![false; dimensions];
        for axis in permutation {
            if *axis >= dimensions || seen[*axis] {
                return Err("an axis permutation names every axis exactly once".to_string());
            }
            seen[*axis] = true;
        }
        let mut affine = Self::zero(dimensions, dimensions);
        for (output, input) in permutation.iter().enumerate() {
            affine.set(output, *input, 1.0);
        }
        Ok(affine)
    }

    pub(crate) fn project(
        input: usize,
        output: usize,
        dropped: &[usize],
        created: &[usize],
    ) -> Result<Self, String> {
        let mut kept = Vec::with_capacity(input);
        for axis in 0..input {
            if !dropped.contains(&axis) {
                kept.push(axis);
            }
        }
        if dropped.iter().any(|axis| *axis >= input) {
            return Err("a dropped input axis lies outside the input".to_string());
        }
        if created.iter().any(|axis| *axis >= output) {
            return Err("a created output axis lies outside the output".to_string());
        }
        if kept.len() + created.len() != output {
            return Err(format!(
                "a projection keeps {} and creates {} axes for {output} outputs",
                kept.len(),
                created.len()
            ));
        }
        let mut affine = Self::zero(output, input);
        let mut kept = kept.into_iter();
        for axis in 0..output {
            if created.contains(&axis) {
                continue;
            }
            let input = kept
                .next()
                .ok_or_else(|| "a projection lists fewer kept axes than outputs".to_string())?;
            affine.set(axis, input, 1.0);
        }
        Ok(affine)
    }

    pub(crate) fn rows(&self) -> usize {
        self.rows
    }

    pub(crate) fn columns(&self) -> usize {
        self.columns
    }

    pub(crate) fn linear(&self, row: usize, column: usize) -> f64 {
        self.linear[row * self.columns + column]
    }

    pub(crate) fn offset(&self, row: usize) -> f64 {
        self.offset[row]
    }

    pub(crate) fn set(&mut self, row: usize, column: usize, value: f64) {
        self.linear[row * self.columns + column] = value;
    }

    pub(crate) fn add_offset(&mut self, row: usize, value: f64) {
        self.offset[row] += value;
    }

    pub(crate) fn composite(&self, inner: &Affine) -> Result<Affine, String> {
        if self.columns != inner.rows {
            return Err(format!(
                "a transform of {} columns meets a transform of {} rows",
                self.columns, inner.rows
            ));
        }
        let mut result = Affine::zero(self.rows, inner.columns);
        for row in 0..self.rows {
            for column in 0..inner.columns {
                let mut value = 0.0;
                for shared in 0..self.columns {
                    value += self.linear(row, shared) * inner.linear(shared, column);
                }
                result.set(row, column, value);
            }
            let mut value = self.offset(row);
            for shared in 0..self.columns {
                value += self.linear(row, shared) * inner.offset(shared);
            }
            result.add_offset(row, value);
        }
        Ok(result)
    }

    pub(crate) fn inverse(&self) -> Result<Affine, String> {
        if self.rows != self.columns {
            return Err("only a square transform is invertible".to_string());
        }
        let dimensions = self.rows;
        let mut matrix = vec![0.0; dimensions * 2 * dimensions];
        let mut column_scale = vec![0.0f64; dimensions];
        for row in 0..dimensions {
            for column in 0..dimensions {
                let value = self.linear(row, column);
                if !value.is_finite() {
                    return Err("a coordinate transform is not invertible".to_string());
                }
                matrix[row * 2 * dimensions + column] = value;
                column_scale[column] = column_scale[column].max(value.abs());
            }
            matrix[row * 2 * dimensions + dimensions + row] = 1.0;
        }
        let width = 2 * dimensions;
        for pivot in 0..dimensions {
            let best = (pivot..dimensions)
                .max_by(|left, right| {
                    matrix[*left * width + pivot]
                        .abs()
                        .total_cmp(&matrix[*right * width + pivot].abs())
                })
                .expect("a pivot row exists");
            if matrix[best * width + pivot].abs()
                <= f64::EPSILON * dimensions as f64 * column_scale[pivot]
            {
                return Err("a coordinate transform is not invertible".to_string());
            }
            if best != pivot {
                for column in 0..width {
                    matrix.swap(pivot * width + column, best * width + column);
                }
            }
            let scale = matrix[pivot * width + pivot];
            for column in 0..width {
                matrix[pivot * width + column] /= scale;
            }
            for row in 0..dimensions {
                if row == pivot {
                    continue;
                }
                let factor = matrix[row * width + pivot];
                if factor == 0.0 {
                    continue;
                }
                for column in 0..width {
                    matrix[row * width + column] -= factor * matrix[pivot * width + column];
                }
            }
        }
        let mut inverse = Affine::zero(dimensions, dimensions);
        for row in 0..dimensions {
            for column in 0..dimensions {
                inverse.set(row, column, matrix[row * width + dimensions + column]);
            }
        }
        let mut offset = vec![0.0; dimensions];
        for (row, slot) in offset.iter_mut().enumerate() {
            for column in 0..dimensions {
                *slot -= inverse.linear(row, column) * self.offset(column);
            }
        }
        for (row, value) in offset.into_iter().enumerate() {
            inverse.add_offset(row, value);
        }
        Ok(inverse)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldKind {
    Displacements,
    Coordinates,
}

#[derive(Clone, Debug)]
pub(crate) struct FieldStep {
    pub kind: FieldKind,
    pub interpolation: grana_warp::Interpolation,
    pub path: String,
}

pub(crate) fn contains_field(value: &Value) -> bool {
    match value.get("type").and_then(Value::as_str) {
        Some("displacements" | "coordinates") => true,
        Some("sequence") => value
            .get("transformations")
            .and_then(Value::as_array)
            .is_some_and(|entries| entries.iter().any(contains_field)),
        Some("bijection") => {
            value.get("forward").is_some_and(contains_field)
                || value.get("inverse").is_some_and(contains_field)
        }
        _ => false,
    }
}

pub(crate) fn extract(
    path: &str,
    value: &Value,
    input: usize,
    output: usize,
) -> Result<(Affine, Option<FieldStep>, Affine), Error> {
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| detail(path, "a coordinate transformation names no type"))?;
    match kind {
        "displacements" | "coordinates" => {
            let step = field_step(path, value, kind)?;
            Ok((
                Affine::identity(input),
                Some(step),
                Affine::identity(output),
            ))
        }
        "sequence" => extract_sequence(path, value, input, output),
        "bijection" => {
            let forward = value
                .get("forward")
                .ok_or_else(|| detail(path, "a bijection transform names no forward"))?;
            if contains_field(forward) {
                extract(path, forward, input, output)
            } else if contains_field(value) {
                Err(Error::Unsupported {
                    path: path.to_string(),
                    detail: "a bijection whose displacement field lies in its inverse is not \
                             supported"
                        .to_string(),
                })
            } else {
                Ok((
                    parse(path, value, input, output)?,
                    None,
                    Affine::identity(output),
                ))
            }
        }
        _ => Ok((
            parse(path, value, input, output)?,
            None,
            Affine::identity(output),
        )),
    }
}

fn field_step(path: &str, value: &Value, kind: &str) -> Result<FieldStep, Error> {
    let field_path = value
        .get("path")
        .and_then(Value::as_str)
        .filter(|held| !held.is_empty())
        .ok_or_else(|| detail(path, "a displacement field names no path"))?
        .to_string();
    let held = || FieldStep {
        kind: if kind == "displacements" {
            FieldKind::Displacements
        } else {
            FieldKind::Coordinates
        },
        interpolation: grana_warp::Interpolation::Linear,
        path: field_path.clone(),
    };
    match value.get("interpolation") {
        None => Ok(held()),
        Some(Value::String(interpolation)) if interpolation == "linear" => Ok(held()),
        Some(Value::String(interpolation)) if interpolation == "nearest" => {
            let mut step = held();
            step.interpolation = grana_warp::Interpolation::Nearest;
            Ok(step)
        }
        Some(Value::String(interpolation))
            if interpolation == "bspline-cubic" || interpolation == "cubic" =>
        {
            let mut step = held();
            step.interpolation = grana_warp::Interpolation::CubicBspline;
            Ok(step)
        }
        Some(Value::String(_)) => Err(Error::Unsupported {
            path: path.to_string(),
            detail: format!(
                "the `{kind}` field interpolation is not linear, nearest, cubic or bspline-cubic"
            ),
        }),
        Some(_) => Err(detail(
            path,
            "a displacement field interpolation is not a string",
        )),
    }
}

fn extract_sequence(
    path: &str,
    value: &Value,
    input: usize,
    output: usize,
) -> Result<(Affine, Option<FieldStep>, Affine), Error> {
    let transformations = value
        .get("transformations")
        .and_then(Value::as_array)
        .ok_or_else(|| detail(path, "a sequence transform lists no transforms"))?;
    let unsupported = |detail: String| Error::Unsupported {
        path: path.to_string(),
        detail,
    };
    let mut before = Affine::identity(input);
    let mut step: Option<FieldStep> = None;
    let mut after = Affine::identity(input);
    let mut current = input;
    for entry in transformations {
        let (inner_input, inner_output) =
            dimensions(path, entry, current, output).map_err(unsupported)?;
        let (child_before, child_step, child_after) =
            extract(path, entry, inner_input, inner_output)?;
        match (&step, &child_step) {
            (None, None) => {
                let plain = child_after
                    .composite(&child_before)
                    .and_then(|plain| plain.composite(&before))
                    .map_err(unsupported)?;
                before = plain;
                after = Affine::identity(inner_output);
            }
            (None, Some(child)) => {
                before = child_before.composite(&before).map_err(unsupported)?;
                after = child_after;
                step = Some(child.clone());
            }
            (Some(_), None) => {
                let plain = child_after.composite(&child_before).map_err(unsupported)?;
                after = plain.composite(&after).map_err(unsupported)?;
            }
            (Some(_), Some(_)) => {
                return Err(unsupported(
                    "a transform sequence carries more than one displacement field".to_string(),
                ));
            }
        }
        current = inner_output;
    }
    if current != output {
        return Err(detail(
            path,
            format!("a sequence transform ends on {current} of {output} outputs"),
        ));
    }
    Ok((before, step, after))
}

pub(crate) fn parse(
    path: &str,
    value: &Value,
    input: usize,
    output: usize,
) -> Result<Affine, Error> {
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| detail(path, "a coordinate transformation names no type"))?;
    let unsupported = |detail: String| detail.into_error(path);
    let affine = match kind {
        "identity" => {
            require_same(input, output).map_err(unsupported)?;
            Affine::identity(input)
        }
        "scale" => {
            require_same(input, output).map_err(unsupported)?;
            Affine::scale(&numbers(path, value, "scale", input)?)
        }
        "translation" => {
            require_same(input, output).map_err(unsupported)?;
            Affine::translation(&numbers(path, value, "translation", input)?)
        }
        "affine" => {
            let rows = matrix(path, value, "affine")?;
            let mut affine = Affine::zero(output, input);
            if rows.len() != output || rows.iter().any(|row| row.len() != input + 1) {
                return Err(detail(
                    path,
                    format!("an affine transform is not {output} by {}", input + 1),
                ));
            }
            for (row, values) in rows.iter().enumerate() {
                for (column, value) in values.iter().take(input).enumerate() {
                    affine.set(row, column, *value);
                }
                affine.add_offset(row, values[input]);
            }
            affine
        }
        "rotation" => {
            require_same(input, output).map_err(unsupported)?;
            let rows = matrix(path, value, "rotation")?;
            Affine::rotation(&rows).map_err(unsupported)?
        }
        "mapAxis" => {
            require_same(input, output).map_err(unsupported)?;
            let permutation = value
                .get("mapAxis")
                .and_then(Value::as_array)
                .ok_or_else(|| detail(path, "a mapAxis transform holds no permutation"))?
                .iter()
                .map(|entry| {
                    entry
                        .as_u64()
                        .and_then(|axis| usize::try_from(axis).ok())
                        .ok_or_else(|| detail(path, "a mapAxis permutation is not an index"))
                })
                .collect::<Result<Vec<_>, Error>>()?;
            if permutation.len() != input {
                return Err(detail(
                    path,
                    format!(
                        "a mapAxis permutation orders {} axes for {input} inputs",
                        permutation.len()
                    ),
                ));
            }
            Affine::map_axis(&permutation).map_err(unsupported)?
        }
        "projectAxis" => {
            let dropped = indices(path, value, "droppedInputs")?;
            let created = indices(path, value, "createdOutputs")?;
            Affine::project(input, output, &dropped, &created).map_err(unsupported)?
        }
        "sequence" => {
            let transformations = value
                .get("transformations")
                .and_then(Value::as_array)
                .ok_or_else(|| detail(path, "a sequence transform lists no transforms"))?;
            let mut total = Affine::identity(input);
            let mut current = input;
            for entry in transformations {
                let (inner_input, inner_output) =
                    dimensions(path, entry, current, output).map_err(unsupported)?;
                let inner = parse(path, entry, inner_input, inner_output)?;
                total = inner.composite(&total).map_err(unsupported)?;
                current = inner_output;
            }
            if current != output {
                return Err(detail(
                    path,
                    format!("a sequence transform ends on {current} of {output} outputs"),
                ));
            }
            total
        }
        "byDimension" => {
            let transformations = value
                .get("transformations")
                .and_then(Value::as_array)
                .ok_or_else(|| detail(path, "a byDimension transform lists no transforms"))?;
            let mut total = Affine::zero(output, input);
            let mut written = vec![false; output];
            for entry in transformations {
                let inputs = indices(path, entry, "inputAxes")?;
                let outputs = indices(path, entry, "outputAxes")?;
                let inner = parse(path, entry, inputs.len(), outputs.len())?;
                for (row, output_axis) in outputs.iter().enumerate() {
                    if *output_axis >= output {
                        return Err(detail(path, "a byDimension output axis is out of range"));
                    }
                    if written[*output_axis] {
                        return Err(detail(
                            path,
                            "a byDimension transform writes the same output axis twice",
                        ));
                    }
                    written[*output_axis] = true;
                    for (column, input_axis) in inputs.iter().enumerate() {
                        if *input_axis >= input {
                            return Err(detail(path, "a byDimension input axis is out of range"));
                        }
                        total.set(*output_axis, *input_axis, inner.linear(row, column));
                    }
                    total.add_offset(*output_axis, inner.offset(row));
                }
            }
            if written.iter().any(|held| !held) {
                return Err(detail(
                    path,
                    "a byDimension transform leaves an output axis unwritten",
                ));
            }
            total
        }
        "bijection" => {
            let forward = value
                .get("forward")
                .ok_or_else(|| detail(path, "a bijection transform names no forward"))?;
            parse(path, forward, input, output)?
        }
        "coordinates" | "displacements" => {
            return Err(Error::Unsupported {
                path: path.to_string(),
                detail: format!("the `{kind}` coordinate transformation is not supported"),
            });
        }
        other => {
            return Err(detail(
                path,
                format!("the coordinate transformation `{other}` is not supported"),
            ));
        }
    };
    Ok(affine)
}

trait Failure {
    fn into_error(self, path: &str) -> Error;
}

impl Failure for String {
    fn into_error(self, path: &str) -> Error {
        Error::Unsupported {
            path: path.to_string(),
            detail: self,
        }
    }
}

fn require_same(input: usize, output: usize) -> Result<(), String> {
    if input == output {
        Ok(())
    } else {
        Err(format!(
            "a transform of {input} dimensions cannot name {output} outputs"
        ))
    }
}

fn dimensions(
    path: &str,
    value: &Value,
    input: usize,
    output: usize,
) -> Result<(usize, usize), String> {
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("a coordinate transformation in `{path}` names no type"))?;
    let count = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_array)
            .map(|values| values.len())
    };
    Ok(match kind {
        "scale" | "translation" => {
            let dimensions = count(kind)
                .ok_or_else(|| format!("the `{kind}` transform of `{path}` holds no vector"))?;
            (dimensions, dimensions)
        }
        "mapAxis" => {
            let dimensions = count("mapAxis").ok_or_else(|| {
                format!("the `mapAxis` transform of `{path}` holds no permutation")
            })?;
            (dimensions, dimensions)
        }
        "rotation" => {
            let dimensions = value
                .get("rotation")
                .and_then(Value::as_array)
                .map(Vec::len)
                .ok_or_else(|| format!("the `rotation` transform of `{path}` holds no matrix"))?;
            (dimensions, dimensions)
        }
        "affine" => {
            let rows = value
                .get("affine")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("the `affine` transform of `{path}` holds no matrix"))?;
            let columns = rows
                .first()
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            (columns.saturating_sub(1), rows.len())
        }
        "identity" => (input, input),
        "projectAxis" => {
            let dropped = count("droppedInputs").unwrap_or(0);
            let created = count("createdOutputs").unwrap_or(0);
            let kept = input
                .checked_sub(dropped)
                .ok_or_else(|| format!("a projection of `{path}` drops {dropped} of {input}"))?;
            (input, kept + created)
        }
        _ => (input, output),
    })
}

fn numbers(path: &str, value: &Value, key: &str, count: usize) -> Result<Vec<f64>, Error> {
    let values = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| detail(path, format!("the `{key}` transform holds no vector")))?;
    if values.len() != count {
        return Err(detail(
            path,
            format!(
                "the `{key}` transform holds {} components for {count} axes",
                values.len()
            ),
        ));
    }
    values
        .iter()
        .map(|value| {
            value
                .as_f64()
                .filter(|value| value.is_finite())
                .ok_or_else(|| detail(path, format!("the `{key}` transform is not finite")))
        })
        .collect()
}

fn matrix(path: &str, value: &Value, key: &str) -> Result<Vec<Vec<f64>>, Error> {
    let stored = value
        .get(key)
        .ok_or_else(|| detail(path, format!("the `{key}` transform holds no matrix")))?;
    let rows = stored
        .as_array()
        .ok_or_else(|| detail(path, format!("the `{key}` transform is not a matrix")))?;
    rows.iter()
        .map(|row| {
            row.as_array()
                .ok_or_else(|| detail(path, format!("a `{key}` matrix row is not an array")))?
                .iter()
                .map(|value| {
                    value
                        .as_f64()
                        .filter(|value| value.is_finite())
                        .ok_or_else(|| {
                            detail(path, format!("a `{key}` matrix entry is not finite"))
                        })
                })
                .collect()
        })
        .collect()
}

fn indices(path: &str, value: &Value, key: &str) -> Result<Vec<usize>, Error> {
    let values = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| detail(path, format!("a wrapper transform holds no `{key}`")))?;
    values
        .iter()
        .map(|entry| {
            entry
                .as_u64()
                .and_then(|axis| usize::try_from(axis).ok())
                .ok_or_else(|| detail(path, format!("a `{key}` entry is not an axis index")))
        })
        .collect()
}

fn detail(path: &str, detail: impl Into<String>) -> Error {
    Error::Metadata {
        path: path.to_string(),
        detail: detail.into(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn parsed(value: Value) -> Result<Affine, Error> {
        parse("image", &value, 3, 3)
    }

    #[test]
    fn by_dimension_rejects_duplicated_and_unwritten_axes() {
        let duplicated = json!({
            "type": "byDimension",
            "transformations": [
                {"type": "scale", "scale": [2.0], "inputAxes": [0], "outputAxes": [0]},
                {"type": "scale", "scale": [3.0], "inputAxes": [0], "outputAxes": [0]},
                {"type": "scale", "scale": [4.0], "inputAxes": [1], "outputAxes": [1]},
                {"type": "scale", "scale": [5.0], "inputAxes": [2], "outputAxes": [2]}
            ]
        });
        assert!(
            parsed(duplicated).is_err(),
            "an output axis written twice is rejected"
        );
        let unwritten = json!({
            "type": "byDimension",
            "transformations": [
                {"type": "scale", "scale": [2.0], "inputAxes": [0], "outputAxes": [0]},
                {"type": "scale", "scale": [3.0], "inputAxes": [1], "outputAxes": [1]}
            ]
        });
        assert!(
            parsed(unwritten).is_err(),
            "an output axis left unwritten is rejected"
        );
        let complete = json!({
            "type": "byDimension",
            "transformations": [
                {"type": "scale", "scale": [2.0], "inputAxes": [0], "outputAxes": [0]},
                {"type": "scale", "scale": [3.0], "inputAxes": [1], "outputAxes": [1]},
                {"type": "scale", "scale": [4.0], "inputAxes": [2], "outputAxes": [2]}
            ]
        });
        let affine = parsed(complete).expect("every output axis written once parses");
        assert_eq!(affine.linear(0, 0), 2.0);
        assert_eq!(affine.linear(1, 1), 3.0);
        assert_eq!(affine.linear(2, 2), 4.0);
    }

    #[test]
    fn a_sequence_extracts_its_field_between_affine_steps() {
        let value = json!({
            "type": "sequence",
            "transformations": [
                {"type": "scale", "scale": [2.0, 3.0, 4.0]},
                {"type": "displacements", "path": "field", "interpolation": "linear"},
                {"type": "translation", "translation": [10.0, 20.0, 30.0]}
            ]
        });
        let (before, step, after) = extract("image", &value, 3, 3).expect("the field extracts");
        let step = step.expect("the sequence carries its field");
        assert_eq!(step.path, "field");
        assert_eq!(step.kind, FieldKind::Displacements);
        assert_eq!(step.interpolation, grana_warp::Interpolation::Linear);
        assert_eq!(before.linear(0, 0), 2.0);
        assert_eq!(before.linear(1, 1), 3.0);
        assert_eq!(before.linear(2, 2), 4.0);
        assert_eq!(after.offset(0), 10.0);
        assert_eq!(after.offset(2), 30.0);
    }

    #[test]
    fn a_nearest_field_extracts_with_its_interpolation() {
        let value = json!({
            "type": "coordinates",
            "path": "field",
            "interpolation": "nearest"
        });
        let (_, step, _) = extract("image", &value, 3, 3).expect("the nearest field extracts");
        let step = step.expect("the transform carries its field");
        assert_eq!(step.interpolation, grana_warp::Interpolation::Nearest);
    }

    #[test]
    fn a_cubic_bspline_field_extracts_with_its_interpolation() {
        for spelling in ["bspline-cubic", "cubic"] {
            let value = json!({
                "type": "displacements",
                "path": "field",
                "interpolation": spelling
            });
            let (_, step, _) = extract("image", &value, 3, 3).expect("the cubic field extracts");
            let step = step.expect("the transform carries its field");
            assert_eq!(step.interpolation, grana_warp::Interpolation::CubicBspline);
        }
        let value = json!({
            "type": "displacements",
            "path": "field",
            "interpolation": "bspline-cubic"
        });
        let (_, step, _) = extract("image", &value, 3, 3).expect("the cubic field extracts");
        let step = step.expect("the transform carries its field");
        assert_eq!(step.interpolation, grana_warp::Interpolation::CubicBspline);
    }

    #[test]
    fn a_non_linear_field_is_refused() {
        let value = json!({
            "type": "displacements",
            "path": "field",
            "interpolation": "windowed-sinc"
        });
        assert!(
            extract("image", &value, 3, 3).is_err(),
            "a field sampling grana cannot honour is refused at the probe"
        );
    }

    #[test]
    fn a_bijection_extracts_the_field_of_its_forward_direction() {
        let value = json!({
            "type": "bijection",
            "forward": {"type": "displacements", "path": "field", "interpolation": "nearest"},
            "inverse": {"type": "affine", "affine": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]}
        });
        assert!(contains_field(&value));
        let (_, step, _) = extract("image", &value, 3, 3).expect("the forward field extracts");
        let step = step.expect("the bijection carries its field");
        assert_eq!(step.path, "field");
        assert_eq!(step.interpolation, grana_warp::Interpolation::Nearest);
    }

    #[test]
    fn a_bijection_with_its_field_only_in_the_inverse_is_refused() {
        let value = json!({
            "type": "bijection",
            "forward": {"type": "affine", "affine": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]},
            "inverse": {"type": "displacements", "path": "field"}
        });
        assert!(contains_field(&value));
        assert!(
            extract("image", &value, 3, 3).is_err(),
            "a field extraction cannot half apply the inverse direction"
        );
    }

    #[test]
    fn scale_vector_length_is_enforced() {
        let short = json!({"type": "scale", "scale": [1.0, 2.0]});
        assert!(
            parsed(short).is_err(),
            "a scale vector shorter than the axes is rejected"
        );
        let exact = json!({"type": "scale", "scale": [1.0, 2.0, 3.0]});
        assert!(parsed(exact).is_ok());
    }
}
