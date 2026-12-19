use serde_json::{Map, Value};

use crate::zarr::Error;
use crate::zarr::naming;
use crate::zarr::transform::Affine;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AxisSpec {
    pub name: String,
    pub channel: bool,
    pub unit: Option<String>,
}

impl AxisSpec {
    pub(crate) fn spatial(name: &str) -> Self {
        Self {
            name: name.to_string(),
            channel: false,
            unit: None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct NamedTransform {
    pub output_name: String,
    pub input: Vec<AxisSpec>,
    pub output: Vec<AxisSpec>,
    pub affine: Affine,
}

impl NamedTransform {
    pub(crate) fn spatial_output(&self) -> bool {
        let spatial = self.output.iter().filter(|axis| !axis.channel).count();
        (2..=3).contains(&spatial)
    }
}

fn metadata_error(path: &str, detail: impl Into<String>) -> Error {
    Error::Metadata {
        path: path.to_string(),
        detail: detail.into(),
    }
}

fn unsupported(path: &str, detail: impl Into<String>) -> Error {
    Error::Unsupported {
        path: path.to_string(),
        detail: detail.into(),
    }
}

pub(crate) fn element_axes(
    path: &str,
    value: Option<&Value>,
    label: bool,
) -> Result<Vec<AxisSpec>, Error> {
    let entries = value
        .and_then(Value::as_array)
        .ok_or_else(|| metadata_error(path, "the spatial raster lists no axes"))?;
    let names = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let axis = entry
                .as_object()
                .ok_or_else(|| metadata_error(path, "a spatial raster axis is not a json object"))?;
            if axis.contains_key("unit") {
                return Err(metadata_error(
                    path,
                    "a spatial raster axis carries a unit; units belong to the coordinate system endpoints",
                ));
            }
            let name = axis
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| metadata_error(path, "a spatial raster axis names no dimension"))?;
            let kind = axis
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| metadata_error(path, "a spatial raster axis names no type"))?;
            let channel = match name {
                "c" if kind == "channel" => true,
                "x" | "y" | "z" if kind == "space" => false,
                other => {
                    return Err(metadata_error(
                        path,
                        format!("the spatial raster axis `{other}` with type `{kind}` is not supported"),
                    ));
                }
            };
            let spec = AxisSpec {
                name: name.to_string(),
                channel,
                unit: None,
            };
            if entries[..index].iter().any(|held| {
                held.get("name").and_then(Value::as_str) == Some(spec.name.as_str())
            }) {
                return Err(metadata_error(
                    path,
                    format!("the spatial raster names the axis `{}` twice", spec.name),
                ));
            }
            Ok(spec)
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let valid = match (label, names.len()) {
        (true, 2) => names.iter().map(|a| a.name.as_str()).eq(["y", "x"]),
        (true, 3) => names.iter().map(|a| a.name.as_str()).eq(["z", "y", "x"]),
        (false, 3) => names.iter().map(|a| a.name.as_str()).eq(["c", "y", "x"]),
        (false, 4) => names
            .iter()
            .map(|a| a.name.as_str())
            .eq(["c", "z", "y", "x"]),
        _ => false,
    };
    if !valid {
        return Err(metadata_error(
            path,
            format!(
                "the spatial {} axes are {:?}",
                if label { "label" } else { "image" },
                names.iter().map(|a| a.name.as_str()).collect::<Vec<_>>()
            ),
        ));
    }
    Ok(names)
}

fn endpoint_axes(path: &str, value: &Value, key: &str) -> Result<Vec<AxisSpec>, Error> {
    let object = value.as_object().ok_or_else(|| {
        metadata_error(
            path,
            format!("the `{key}` coordinate system is not an object"),
        )
    })?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            metadata_error(path, format!("the `{key}` coordinate system names no name"))
        })?;
    let _ = name;
    let axes = object
        .get("axes")
        .and_then(Value::as_array)
        .filter(|axes| !axes.is_empty())
        .ok_or_else(|| {
            metadata_error(path, format!("the `{key}` coordinate system lists no axes"))
        })?;
    let mut specs = Vec::with_capacity(axes.len());
    for axis in axes {
        let axis = axis.as_object().ok_or_else(|| {
            metadata_error(
                path,
                format!("an axis of the `{key}` endpoint is not an object"),
            )
        })?;
        let name = axis
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| {
                metadata_error(
                    path,
                    format!("an axis of the `{key}` endpoint names no dimension"),
                )
            })?;
        let kind = axis.get("type").and_then(Value::as_str).ok_or_else(|| {
            metadata_error(
                path,
                format!("an axis of the `{key}` endpoint names no type"),
            )
        })?;
        let (channel, unit) = match (name, kind) {
            ("c", "channel") => {
                if axis.contains_key("unit") {
                    return Err(metadata_error(
                        path,
                        format!("a channel axis of the `{key}` endpoint carries a unit"),
                    ));
                }
                (true, None)
            }
            ("x" | "y" | "z", "space") => {
                let unit = axis.get("unit").and_then(Value::as_str).ok_or_else(|| {
                    metadata_error(
                        path,
                        format!("a space axis of the `{key}` endpoint carries no unit"),
                    )
                })?;
                (false, Some(unit.to_string()))
            }
            _ => {
                return Err(metadata_error(
                    path,
                    format!(
                        "the axis `{name}` with type `{kind}` in the `{key}` endpoint is not supported"
                    ),
                ));
            }
        };
        let spec = AxisSpec {
            name: name.to_string(),
            channel,
            unit,
        };
        if specs.iter().any(|held: &AxisSpec| held.name == spec.name) {
            return Err(metadata_error(
                path,
                format!("the `{key}` endpoint names the axis `{}` twice", spec.name),
            ));
        }
        specs.push(spec);
    }
    Ok(specs)
}

fn endpoint_name(value: &Value, key: &str, path: &str) -> Result<String, Error> {
    value
        .as_object()
        .and_then(|object| object.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .ok_or_else(|| metadata_error(path, format!("the `{key}` coordinate system names no name")))
}

pub(crate) fn transforms(
    path: &str,
    value: Option<&Value>,
    input_axes: &[AxisSpec],
) -> Result<Vec<NamedTransform>, Error> {
    let list = value
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
        .ok_or_else(|| metadata_error(path, "the element lists no coordinate transformations"))?;
    let mut found = Vec::with_capacity(list.len());
    for entry in list {
        let input = entry
            .get("input")
            .ok_or_else(|| metadata_error(path, "a coordinate transformation names no input"))?;
        let output = entry
            .get("output")
            .ok_or_else(|| metadata_error(path, "a coordinate transformation names no output"))?;
        let input_specs = endpoint_axes(path, input, "input")?;
        let output_specs = endpoint_axes(path, output, "output")?;
        let _ = endpoint_name(input, "input", path)?;
        let output_name = endpoint_name(output, "output", path)?;
        if !naming::valid(&output_name) {
            return Err(metadata_error(
                path,
                format!("the coordinate system `{output_name}` is not a valid name"),
            ));
        }
        if found
            .iter()
            .any(|held: &NamedTransform| held.output_name == output_name)
        {
            return Err(metadata_error(
                path,
                format!("the coordinate system `{output_name}` is named twice"),
            ));
        }
        if input_specs.len() != input_axes.len()
            || input_specs.iter().zip(input_axes).any(|(held, expected)| {
                held.name != expected.name || held.channel != expected.channel
            })
        {
            return Err(metadata_error(
                path,
                "the input coordinate system does not describe the element axes",
            ));
        }
        let (affine, resolved_input, resolved_output) = entry_affine(path, entry)?;
        if resolved_input != input_specs || resolved_output != output_specs {
            return Err(metadata_error(
                path,
                "the coordinate transformation endpoints disagree with its body",
            ));
        }
        found.push(NamedTransform {
            output_name,
            input: input_specs,
            output: output_specs,
            affine,
        });
    }
    Ok(found)
}

fn entry_affine(
    path: &str,
    value: &Value,
) -> Result<(Affine, Vec<AxisSpec>, Vec<AxisSpec>), Error> {
    let input_value = value
        .get("input")
        .ok_or_else(|| metadata_error(path, "a coordinate transformation names no input"))?;
    let output_value = value
        .get("output")
        .ok_or_else(|| metadata_error(path, "a coordinate transformation names no output"))?;
    let input = endpoint_axes(path, input_value, "input")?;
    let output = endpoint_axes(path, output_value, "output")?;
    let _ = endpoint_name(input_value, "input", path)?;
    let _ = endpoint_name(output_value, "output", path)?;
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| metadata_error(path, "a coordinate transformation names no type"))?;
    let same_axes = |detail: &str| -> Result<(), Error> {
        if input == output {
            Ok(())
        } else {
            Err(metadata_error(
                path,
                format!("a spatialdata `{kind}` transform {detail}"),
            ))
        }
    };
    let affine = match kind {
        "identity" => {
            same_axes("keeps its axes")?;
            Affine::identity(input.len())
        }
        "scale" => {
            same_axes("keeps its axes")?;
            Affine::scale(&vector(path, value, "scale", input.len())?)
        }
        "translation" => {
            same_axes("keeps its axes")?;
            Affine::translation(&vector(path, value, "translation", input.len())?)
        }
        "affine" => {
            let rows = value
                .get("affine")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    metadata_error(path, "a spatialdata affine transform holds no matrix")
                })?;
            if rows.len() != output.len() {
                return Err(metadata_error(
                    path,
                    format!(
                        "a spatialdata affine transform holds {} rows for {} output axes",
                        rows.len(),
                        output.len()
                    ),
                ));
            }
            let mut affine = Affine::zero(output.len(), input.len());
            for (row, entries) in rows.iter().enumerate() {
                let entries = entries.as_array().ok_or_else(|| {
                    metadata_error(path, "a spatialdata affine matrix row is not an array")
                })?;
                if entries.len() != input.len() + 1 {
                    return Err(metadata_error(
                        path,
                        format!(
                            "a spatialdata affine row holds {} entries for {} input axes",
                            entries.len(),
                            input.len()
                        ),
                    ));
                }
                let numbers = entries
                    .iter()
                    .map(|entry| entry.as_f64().filter(|number| number.is_finite()))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| {
                        metadata_error(path, "a spatialdata affine entry is not finite")
                    })?;
                for (column, number) in numbers.iter().take(input.len()).enumerate() {
                    affine.set(row, column, *number);
                }
                affine.add_offset(row, numbers[input.len()]);
            }
            affine
        }
        "mapAxis" => map_axis(path, value, &input, &output)?,
        "sequence" => {
            let list = value
                .get("transformations")
                .and_then(Value::as_array)
                .filter(|list| !list.is_empty())
                .ok_or_else(|| {
                    metadata_error(path, "a spatialdata sequence lists no transformations")
                })?;
            let mut affine = Affine::identity(input.len());
            let mut current = input.clone();
            for child in list {
                let (step, child_input, child_output) = entry_affine(path, child)?;
                if child_input != current {
                    return Err(metadata_error(
                        path,
                        "a spatialdata sequence step does not start at the axes of the previous step",
                    ));
                }
                affine = step
                    .composite(&affine)
                    .map_err(|detail| metadata_error(path, detail))?;
                current = child_output;
            }
            if current != output {
                return Err(metadata_error(
                    path,
                    "a spatialdata sequence does not end at the output axes",
                ));
            }
            affine
        }
        other => {
            return Err(unsupported(
                path,
                format!("the spatialdata coordinate transformation `{other}` is not supported"),
            ));
        }
    };
    Ok((affine, input, output))
}

fn map_axis(
    path: &str,
    value: &Value,
    input: &[AxisSpec],
    output: &[AxisSpec],
) -> Result<Affine, Error> {
    let mapping = value
        .get("mapAxis")
        .and_then(Value::as_object)
        .ok_or_else(|| metadata_error(path, "a spatialdata mapAxis transform holds no mapping"))?;
    if mapping.len() > input.len() || output.len() != input.len() {
        return Err(metadata_error(
            path,
            "a spatialdata mapAxis transform maps a different number of axes",
        ));
    }
    for (key, source) in mapping {
        let source = source.as_str().ok_or_else(|| {
            metadata_error(path, "a spatialdata mapAxis value is not an axis name")
        })?;
        if !input.iter().any(|axis| axis.name == *key)
            || !input.iter().any(|axis| axis.name == source)
        {
            return Err(metadata_error(
                path,
                "a spatialdata mapAxis entry names an axis outside the input",
            ));
        }
    }
    let mut affine = Affine::zero(output.len(), input.len());
    let mut used = vec![false; input.len()];
    for (row, axis) in output.iter().enumerate() {
        let source = mapping
            .get(&axis.name)
            .and_then(Value::as_str)
            .unwrap_or(axis.name.as_str());
        let column = input
            .iter()
            .position(|held| held.name == source)
            .ok_or_else(|| {
                metadata_error(path, "a spatialdata mapAxis output names no input axis")
            })?;
        if used[column] {
            return Err(metadata_error(
                path,
                "a spatialdata mapAxis transform uses an input axis twice",
            ));
        }
        if input[column].channel != axis.channel {
            return Err(metadata_error(
                path,
                "a spatialdata mapAxis transform changes an axis kind",
            ));
        }
        used[column] = true;
        affine.set(row, column, 1.0);
    }
    if used.iter().any(|held| !held) {
        return Err(metadata_error(
            path,
            "a spatialdata mapAxis transform leaves an input axis unused",
        ));
    }
    Ok(affine)
}

fn vector(path: &str, value: &Value, key: &str, count: usize) -> Result<Vec<f64>, Error> {
    let entries = value.get(key).and_then(Value::as_array).ok_or_else(|| {
        metadata_error(
            path,
            format!("a spatialdata `{key}` transform holds no vector"),
        )
    })?;
    if entries.len() != count {
        return Err(metadata_error(
            path,
            format!(
                "a spatialdata `{key}` transform holds {} entries for {count} axes",
                entries.len()
            ),
        ));
    }
    entries
        .iter()
        .map(|entry| {
            entry
                .as_f64()
                .filter(|number| number.is_finite())
                .ok_or_else(|| {
                    metadata_error(path, format!("a spatialdata `{key}` entry is not finite"))
                })
        })
        .collect()
}

pub(crate) fn dataset_transform(
    path: &str,
    entry: &Value,
    dimensions: usize,
) -> Result<(Vec<f64>, Vec<f64>), Error> {
    let transforms = entry
        .get("coordinateTransformations")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            metadata_error(
                path,
                "a spatial raster dataset lists no coordinate transformations",
            )
        })?;
    if transforms.is_empty() || transforms.len() > 2 {
        return Err(metadata_error(
            path,
            "a spatial raster level transform sequence is not a scale optionally followed by a translation",
        ));
    }
    let first = &transforms[0];
    if first.get("type").and_then(Value::as_str) != Some("scale") {
        return Err(metadata_error(
            path,
            "a spatial raster level transform does not start with a scale",
        ));
    }
    if first.get("input").is_some() || first.get("output").is_some() {
        return Err(metadata_error(
            path,
            "a spatial raster level scale carries coordinate systems",
        ));
    }
    let scale = vector(path, first, "scale", dimensions)?;
    let translation = if let Some(second) = transforms.get(1) {
        if second.get("type").and_then(Value::as_str) != Some("translation") {
            return Err(metadata_error(
                path,
                "a spatial raster level transform continues with something other than a translation",
            ));
        }
        if second.get("input").is_some() || second.get("output").is_some() {
            return Err(metadata_error(
                path,
                "a spatial raster level translation carries coordinate systems",
            ));
        }
        vector(path, second, "translation", dimensions)?
    } else {
        vec![0.0; dimensions]
    };
    Ok((scale, translation))
}

pub(crate) fn specs_from_attributes(
    path: &str,
    axes: Option<&Value>,
) -> Result<Vec<AxisSpec>, Error> {
    let names = axes
        .and_then(Value::as_array)
        .ok_or_else(|| metadata_error(path, "the spatial element lists no axes"))?;
    let mut specs = Vec::with_capacity(names.len());
    for name in names {
        let name = name
            .as_str()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| metadata_error(path, "a spatial element axis is not a name"))?;
        specs.push(AxisSpec::spatial(name));
    }
    let valid = specs
        .iter()
        .map(|axis| axis.name.as_str())
        .collect::<Vec<_>>();
    if !valid.iter().all(|name| matches!(*name, "x" | "y" | "z"))
        || specs.len() < 2
        || specs.len() > 3
    {
        return Err(metadata_error(
            path,
            format!("the spatial element axes are {valid:?}"),
        ));
    }
    Ok(specs)
}

pub(crate) fn attributes_transforms(
    path: &str,
    attributes: &Map<String, Value>,
    input_axes: &[AxisSpec],
) -> Result<Vec<NamedTransform>, Error> {
    transforms(
        path,
        attributes.get("coordinateTransformations"),
        input_axes,
    )
}
