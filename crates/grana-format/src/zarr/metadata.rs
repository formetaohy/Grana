use std::collections::HashSet;

use grana_core::Calibration;
use serde_json::{Map, Value};

use crate::zarr::Error;
use crate::zarr::root::Root;
use crate::zarr::schema::Schema;
use crate::zarr::transform::{self, Affine, Matrices};

const DEPENDENCE_TOLERANCE: f64 = 1.0e-9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AxisKind {
    Space,
    Time,
    Channel,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AxisUnit {
    Space(f64),
    Time(f64),
}

#[derive(Clone, Debug)]
pub(crate) struct Axis {
    name: String,
    kind: AxisKind,
    unit: Option<AxisUnit>,
    declared: Option<String>,
    discrete: Option<bool>,
    orientation: Option<String>,
}

const ANATOMICAL_ORIENTATIONS: [&str; 24] = [
    "left-to-right",
    "right-to-left",
    "anterior-to-posterior",
    "posterior-to-anterior",
    "inferior-to-superior",
    "superior-to-inferior",
    "dorsal-to-ventral",
    "ventral-to-dorsal",
    "dorsal-to-palmar",
    "palmar-to-dorsal",
    "dorsal-to-plantar",
    "plantar-to-dorsal",
    "rostral-to-caudal",
    "caudal-to-rostral",
    "cranial-to-caudal",
    "caudal-to-cranial",
    "proximal-to-distal",
    "distal-to-proximal",
    "superficial-to-deep",
    "deep-to-superficial",
    "apical-to-basal",
    "basal-to-apical",
    "apex-to-base",
    "base-to-apex",
];

impl Axis {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn kind(&self) -> AxisKind {
        self.kind
    }

    pub(crate) fn factor(&self) -> f64 {
        match self.unit {
            Some(AxisUnit::Space(factor)) | Some(AxisUnit::Time(factor)) => factor,
            None => 1.0,
        }
    }

    pub(crate) fn declared_type(&self) -> Option<&str> {
        self.declared.as_deref()
    }

    pub(crate) fn discrete(&self) -> Option<bool> {
        self.discrete
    }

    pub(crate) fn unit(&self) -> Option<AxisUnit> {
        self.unit
    }

    pub(crate) fn orientation(&self) -> Option<grana_core::Orientation> {
        self.orientation
            .as_deref()
            .and_then(grana_core::Orientation::from_name)
    }

    pub(crate) fn json(&self) -> Value {
        let kind = match self.kind {
            AxisKind::Space => "space",
            AxisKind::Time => "time",
            AxisKind::Channel => "channel",
            AxisKind::Other => self.declared.as_deref().unwrap_or("other"),
        };
        let unit = match self.unit {
            Some(AxisUnit::Space(_)) => Some("micrometer"),
            Some(AxisUnit::Time(_)) => Some("second"),
            None => None,
        };
        let mut axis = Map::new();
        axis.insert("name".to_string(), Value::String(self.name.clone()));
        axis.insert("type".to_string(), Value::String(kind.to_string()));
        if let Some(unit) = unit {
            axis.insert("unit".to_string(), Value::String(unit.to_string()));
        }
        if let Some(discrete) = self.discrete {
            axis.insert("discrete".to_string(), Value::Bool(discrete));
        }
        if let Some(orientation) = &self.orientation {
            axis.insert(
                "orientation".to_string(),
                serde_json::json!({ "type": "anatomical", "value": orientation }),
            );
        }
        Value::Object(axis)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Metadata {
    pub name: Option<String>,
    pub version: String,
    pub minor: u32,
    pub system: Option<String>,
    pub axes: Vec<Axis>,
    pub datasets: Vec<Dataset>,
    pub source: Intrinsic,
    pub systems: Vec<System>,
    pub links: Vec<CoordinateLink>,
    pub channels: Vec<ChannelMetadata>,
    pub label_image: bool,
    pub calibration: Option<Calibration>,
    pub field: Option<FieldTransform>,
    pub transforms: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct CoordinateLink {
    pub target: String,
    pub affine: Affine,
}

#[derive(Clone, Debug)]
pub(crate) struct FieldTransform {
    pub kind: transform::FieldKind,
    pub interpolation: grana_warp::Interpolation,
    pub path: String,
    pub before: Affine,
    pub after: Affine,
    pub inverted: bool,
    pub input_axes: Vec<Axis>,
    pub output_axes: Vec<Axis>,
}

pub(crate) fn spatial_signature(axes: &[Axis]) -> Vec<(String, Option<AxisUnit>)> {
    axes.iter()
        .filter(|axis| axis.kind == AxisKind::Space)
        .map(|axis| (axis.name.clone(), axis.unit))
        .collect()
}

#[derive(Clone, Debug)]
pub(crate) struct Intrinsic {
    pub name: Option<String>,
    pub datasets: Vec<Dataset>,
}

#[derive(Clone, Debug)]
pub(crate) struct Dataset {
    pub path: String,
    pub scale: Vec<f64>,
    pub translation: Vec<f64>,
    pub columns: [[f64; 3]; 3],
    pub origin: [f64; 3],
    pub placed: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct ChannelMetadata {
    pub label: Option<String>,
    pub tint: [f32; 3],
    pub window: Option<[f32; 2]>,
    pub color_table: Option<grana_core::ColorTable>,
    pub prior: crate::archive::ChannelPrior,
    pub appearance: Option<grana_core::Appearance>,
}

#[derive(Clone, Debug)]
pub(crate) struct System {
    name: String,
    axes: Vec<Axis>,
}

impl System {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn axes(&self) -> &[Axis] {
        &self.axes
    }
}

pub(crate) fn parse(
    root: &Root,
    group: &str,
    attributes: &Map<String, Value>,
) -> Result<Metadata, Error> {
    let tag = root.tag(group);
    let path = tag.as_str();
    let matrices = crate::zarr::matrix::Source::new(root, group);
    let (version, fields) = match attributes.get("ome") {
        Some(Value::Object(ome)) => {
            let version = ome
                .get("version")
                .and_then(Value::as_str)
                .ok_or_else(|| metadata_error(path, "the ome metadata names no version"))?;
            (version.to_string(), ome)
        }
        Some(_) => {
            return Err(metadata_error(
                path,
                "the ome metadata is not a json object",
            ));
        }
        None => ("0.4".to_string(), attributes),
    };
    let (minor, multiscales, systems, links, frame, datasets, source, label_image) =
        if version == DRAFT_VERSION {
            let (frame, datasets, source, label_image) =
                spatial_draft_layout(path, attributes, fields)?;
            (
                5,
                None,
                Vec::new(),
                Vec::new(),
                frame,
                datasets,
                source,
                label_image,
            )
        } else {
            let minor = minor_version(path, &version)?;
            if minor > 6 {
                return Err(Error::Unsupported {
                    path: path.to_string(),
                    detail: format!("OME-Zarr 0.{minor} is not supported"),
                });
            }
            let multiscales = fields
                .get("multiscales")
                .and_then(Value::as_array)
                .and_then(|multiscales| multiscales.first())
                .cloned()
                .ok_or_else(|| absent(path, attributes, fields))?;
            let schema = Schema::of(minor);
            let systems = coordinate_systems(path, &multiscales)?;
            let (frame, intrinsic, links) = match schema {
                Schema::Named => {
                    let (frame, system, links) =
                        named(path, &multiscales, schema, &systems, &matrices)?;
                    (frame, Some(system), links)
                }
                Schema::Direct => (
                    direct(path, &multiscales, schema, &matrices)?,
                    None,
                    Vec::new(),
                ),
            };
            let datasets = placed(path, &multiscales, &frame, &matrices)?;
            let source = match &intrinsic {
                Some(system) => Intrinsic {
                    name: Some(system.name.clone()),
                    datasets: placed(
                        path,
                        &multiscales,
                        &intrinsic_frame(schema, system),
                        &matrices,
                    )?,
                },
                None => Intrinsic {
                    name: None,
                    datasets: datasets.clone(),
                },
            };
            (
                minor,
                Some(multiscales),
                systems,
                links,
                frame,
                datasets,
                source,
                fields.contains_key("image-label"),
            )
        };
    let axes = frame.source.clone();
    let system = frame.system.clone();
    let spatial_raster = version == DRAFT_VERSION || attributes.contains_key("spatialdata_attrs");
    let mut channels = channels(path, fields.get("omero"), spatial_raster)?;
    for (channel, color_table) in color_tables(path, attributes)? {
        let Some(held) = channels.get_mut(channel) else {
            return Err(metadata_error(
                path,
                format!(
                    "the grana metadata colours the channel {channel} and the omero metadata describes {} channels",
                    channels.len()
                ),
            ));
        };
        held.color_table = Some(color_table);
        held.window = None;
    }
    for (channel, prior) in priors(path, attributes)? {
        let Some(held) = channels.get_mut(channel) else {
            return Err(metadata_error(
                path,
                format!(
                    "the grana metadata records the prior of channel {channel} and the omero metadata describes {} channels",
                    channels.len()
                ),
            ));
        };
        held.prior = prior;
    }
    for (channel, appearance) in appearances(path, attributes)? {
        let Some(held) = channels.get_mut(channel) else {
            return Err(metadata_error(
                path,
                format!(
                    "the grana metadata records the appearance of channel {channel} and the omero metadata describes {} channels",
                    channels.len()
                ),
            ));
        };
        held.appearance = Some(appearance);
    }
    let transforms = fields
        .get("multiscales")
        .and_then(Value::as_array)
        .and_then(|multiscales| multiscales.first())
        .and_then(|multiscale| multiscale.get("coordinateTransformations"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
        + datasets.len();
    Ok(Metadata {
        name: multiscales
            .as_ref()
            .and_then(|multiscales| multiscales.get("name"))
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        version,
        minor,
        system,
        axes,
        datasets,
        source,
        systems,
        links,
        channels,
        label_image,
        calibration: calibration(path, attributes)?,
        field: frame.field.clone(),
        transforms,
    })
}

pub(crate) const DRAFT_VERSION: &str = "0.5-dev-spatialdata";

fn spatial_element_version(
    path: &str,
    attributes: &Map<String, Value>,
    expected: &str,
) -> Result<(), Error> {
    let attrs = attributes
        .get("spatialdata_attrs")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            metadata_error(
                path,
                "the spatial element carries no spatialdata_attrs metadata",
            )
        })?;
    let version = attrs
        .get("version")
        .and_then(Value::as_str)
        .ok_or_else(|| metadata_error(path, "the spatialdata_attrs object names no version"))?;
    if version != expected {
        return Err(Error::Unsupported {
            path: path.to_string(),
            detail: format!("the spatial element version `{version}` is not supported"),
        });
    }
    Ok(())
}

fn spatial_draft_layout(
    path: &str,
    attributes: &Map<String, Value>,
    fields: &Map<String, Value>,
) -> Result<(Frame, Vec<Dataset>, Intrinsic, bool), Error> {
    spatial_element_version(path, attributes, "0.3")?;
    let multiscales = fields
        .get("multiscales")
        .and_then(Value::as_array)
        .ok_or_else(|| metadata_error(path, "the spatial raster lists no multiscales metadata"))?;
    if multiscales.len() != 1 {
        return Err(metadata_error(
            path,
            format!(
                "the spatial raster lists {} multiscales entries, not one",
                multiscales.len()
            ),
        ));
    }
    let multiscale = &multiscales[0];
    let label_image = fields.contains_key("image-label");
    if label_image {
        let label = fields
            .get("image-label")
            .and_then(Value::as_object)
            .ok_or_else(|| metadata_error(path, "the spatial label metadata is not an object"))?;
        if label.get("version").and_then(Value::as_str) != Some("0.5") {
            return Err(metadata_error(
                path,
                "the spatial label metadata is not raster version 0.5",
            ));
        }
        if fields.contains_key("omero") {
            return Err(metadata_error(
                path,
                "a spatial label element carries omero metadata",
            ));
        }
    }
    let specs = crate::zarr::draft::element_axes(path, multiscale.get("axes"), label_image)?;
    let raw_axes = multiscale
        .get("axes")
        .and_then(Value::as_array)
        .expect("the element axes were validated");
    let axes = specs
        .iter()
        .zip(raw_axes)
        .map(|(spec, raw)| {
            let orientation = axis_orientation(path, raw)?;
            Ok(Axis {
                name: spec.name.clone(),
                kind: if spec.channel {
                    AxisKind::Channel
                } else {
                    AxisKind::Space
                },
                unit: None,
                declared: Some(if spec.channel { "channel" } else { "space" }.to_string()),
                discrete: None,
                orientation: if spec.channel {
                    None
                } else {
                    orientation.map(|value| value.name().to_string())
                },
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let transforms =
        crate::zarr::draft::transforms(path, multiscale.get("coordinateTransformations"), &specs)?;
    let source_spatial = specs
        .iter()
        .filter(|axis| !axis.channel)
        .map(|axis| axis.name.clone())
        .collect::<Vec<_>>();
    let suitable = |entry: &crate::zarr::draft::NamedTransform| {
        entry.spatial_output()
            && source_spatial.iter().all(|name| {
                entry
                    .output
                    .iter()
                    .any(|axis| !axis.channel && axis.name == *name)
            })
    };
    let chosen = transforms
        .iter()
        .find(|entry| entry.output_name == "global" && suitable(entry))
        .or_else(|| transforms.iter().find(|entry| suitable(entry)))
        .ok_or_else(|| Error::Unsupported {
            path: path.to_string(),
            detail: "the spatial raster maps into no spatial coordinate system".to_string(),
        })?;
    let target_axes = chosen
        .output
        .iter()
        .map(|spec| Axis {
            name: spec.name.clone(),
            kind: if spec.channel {
                AxisKind::Channel
            } else {
                AxisKind::Space
            },
            unit: None,
            declared: Some(if spec.channel { "channel" } else { "space" }.to_string()),
            discrete: None,
            orientation: None,
        })
        .collect::<Vec<_>>();
    let frame = Frame {
        schema: Schema::Direct,
        source: axes,
        target: target_axes,
        system: Some(chosen.output_name.clone()),
        display: true,
        placed: true,
        global: chosen.affine.clone(),
        field: None,
    };
    let entries = multiscale
        .get("datasets")
        .and_then(Value::as_array)
        .filter(|entries| !entries.is_empty())
        .ok_or_else(|| metadata_error(path, "the spatial raster lists no dataset"))?;
    let mut datasets = Vec::with_capacity(entries.len());
    for entry in entries {
        let name = path_of(path, entry)?;
        let (scale, _) = crate::zarr::draft::dataset_transform(path, entry, frame.source.len())?;
        let local = Affine::scale(&scale);
        let total = frame
            .global
            .composite(&local)
            .map_err(|detail| metadata_error(path, detail))?;
        datasets.push(compose(Placement {
            path,
            name,
            total: &total,
            source: &frame.source,
            target: &frame.target,
            display: true,
            entry: None,
            placed: true,
        })?);
    }
    let source = Intrinsic {
        name: None,
        datasets: datasets.clone(),
    };
    Ok((frame, datasets, source, label_image))
}

fn calibration(path: &str, attributes: &Map<String, Value>) -> Result<Option<Calibration>, Error> {
    let Some(entry) = attributes.get(crate::archive::ANNOTATION) else {
        return Ok(None);
    };
    let Some(entry) = entry.as_object() else {
        return Err(metadata_error(
            path,
            "the grana annotation is not an object".to_string(),
        ));
    };
    let Some(held) = entry.get("calibration") else {
        return Ok(None);
    };
    let Some(name) = held.as_str() else {
        return Err(metadata_error(
            path,
            "the grana calibration is not a string".to_string(),
        ));
    };
    crate::archive::calibration_of(name)
        .map(Some)
        .ok_or_else(|| {
            metadata_error(
                path,
                format!("the grana metadata names the unknown calibration `{name}`"),
            )
        })
}

fn color_tables(
    path: &str,
    attributes: &Map<String, Value>,
) -> Result<Vec<(usize, grana_core::ColorTable)>, Error> {
    let value = attributes
        .get(crate::archive::ANNOTATION)
        .and_then(Value::as_object)
        .and_then(|entry| entry.get(crate::archive::COLOR_TABLES));
    crate::archive::color_tables_from(value).map_err(|detail| metadata_error(path, detail))
}

fn priors(
    path: &str,
    attributes: &Map<String, Value>,
) -> Result<Vec<(usize, crate::archive::ChannelPrior)>, Error> {
    let value = attributes
        .get(crate::archive::ANNOTATION)
        .and_then(Value::as_object)
        .and_then(|entry| entry.get(crate::archive::PRIOR));
    crate::archive::prior_of(value).map_err(|detail| metadata_error(path, detail))
}

fn appearances(
    path: &str,
    attributes: &Map<String, Value>,
) -> Result<Vec<(usize, grana_core::Appearance)>, Error> {
    let value = attributes
        .get(crate::archive::ANNOTATION)
        .and_then(Value::as_object)
        .and_then(|entry| entry.get(crate::archive::APPEARANCE));
    crate::archive::appearance_of(value).map_err(|detail| metadata_error(path, detail))
}

fn minor_version(path: &str, version: &str) -> Result<u32, Error> {
    let mut parts = version.split('.');
    let major = parts
        .next()
        .filter(|major| major.chars().all(|character| character.is_ascii_digit()))
        .and_then(|major| major.parse::<u32>().ok())
        .ok_or_else(|| {
            metadata_error(path, format!("the OME-Zarr version `{version}` is invalid"))
        })?;
    let minor = parts
        .next()
        .filter(|minor| minor.chars().all(|character| character.is_ascii_digit()))
        .and_then(|minor| minor.parse::<u32>().ok())
        .unwrap_or(0);
    if major != 0 {
        return Err(metadata_error(
            path,
            format!("the OME-Zarr version `{version}` is not supported"),
        ));
    }
    Ok(minor)
}

pub(crate) fn absent(
    path: &str,
    attributes: &Map<String, Value>,
    fields: &Map<String, Value>,
) -> Error {
    let collection = fields
        .get("bioformats2raw.layout")
        .or_else(|| attributes.get("bioformats2raw.layout"))
        .is_some();
    let plate = fields
        .get("plate")
        .or_else(|| attributes.get("plate"))
        .is_some();
    let detail = if collection {
        "the dataset is a bioformats2raw image collection; open one of its image groups instead"
    } else if plate {
        "high content screening plates are not supported; open a field of view instead"
    } else {
        "the group has no multiscales metadata"
    };
    metadata_error(path, detail)
}

struct Frame {
    schema: Schema,
    source: Vec<Axis>,
    target: Vec<Axis>,
    system: Option<String>,
    display: bool,
    placed: bool,
    global: Affine,
    field: Option<FieldTransform>,
}

fn direct(
    path: &str,
    multiscale: &Value,
    schema: Schema,
    matrices: &dyn Matrices,
) -> Result<Frame, Error> {
    let axes = axes_of(path, multiscale.get("axes"))?;
    let declared = multiscale.get("coordinateTransformations").is_some();
    let (global, field) = global_of(
        path,
        multiscale.get("coordinateTransformations"),
        &axes,
        matrices,
    )?;
    Ok(Frame {
        schema,
        source: axes.clone(),
        target: axes,
        system: None,
        display: false,
        placed: declared,
        global,
        field,
    })
}

fn global_of(
    path: &str,
    value: Option<&Value>,
    axes: &[Axis],
    matrices: &dyn Matrices,
) -> Result<(Affine, Option<FieldTransform>), Error> {
    let dimensions = axes.len();
    let Some(value) = value else {
        return Ok((Affine::identity(dimensions), None));
    };
    let entries: Vec<&Value> = match value {
        Value::Array(entries) if !entries.is_empty() => entries.iter().collect(),
        Value::Array(_) => {
            return Err(metadata_error(
                path,
                "the coordinate transformation list is empty",
            ));
        }
        Value::Object(_) => vec![value],
        _ => {
            return Err(metadata_error(
                path,
                "a coordinate transformation is not a json object or array",
            ));
        }
    };
    let mut global = Affine::identity(dimensions);
    let mut field = None;
    for entry in entries {
        if transform::contains_field(entry) {
            let input = endpoint(path, entry.get("input"))?;
            let output = endpoint(path, entry.get("output"))?;
            if let (Some(input), Some(output)) = (&input, &output)
                && input != output
            {
                return Err(Error::Unsupported {
                    path: path.to_string(),
                    detail: "a displacement field of an unnamed coordinate system maps the system onto itself".to_string(),
                });
            }
        }
        let (before, step, after) =
            transform::extract(path, entry, dimensions, dimensions, matrices)?;
        let composed = after
            .composite(&before)
            .map_err(|error| metadata_error(path, error))?;
        global = composed
            .composite(&global)
            .map_err(|error| metadata_error(path, error))?;
        if let Some(step) = step {
            if field.is_some() {
                return Err(Error::Unsupported {
                    path: path.to_string(),
                    detail: "the image declares more than one displacement field".to_string(),
                });
            }
            field = Some(FieldTransform {
                kind: step.kind,
                interpolation: step.interpolation,
                path: step.path,
                before,
                after,
                inverted: false,
                input_axes: axes.to_vec(),
                output_axes: axes.to_vec(),
            });
        }
    }
    Ok((global, field))
}

fn named(
    path: &str,
    multiscale: &Value,
    schema: Schema,
    systems: &[System],
    matrices: &dyn Matrices,
) -> Result<(Frame, System, Vec<CoordinateLink>), Error> {
    let mut intrinsic: Option<String> = None;
    for dataset in entries(path, multiscale)? {
        let name = path_of(path, dataset)?;
        let declared = dataset_form(path, name, dataset)?;
        match &intrinsic {
            None => intrinsic = Some(declared),
            Some(held) if *held == declared => {}
            Some(held) => {
                return Err(metadata_error(
                    path,
                    format!(
                        "the dataset `{name}` maps into the coordinate system `{declared}`, \
                         not the intrinsic coordinate system `{held}` of the other datasets"
                    ),
                ));
            }
        }
    }
    let intrinsic = intrinsic.expect("the datasets list at least one level");
    let source = systems
        .iter()
        .find(|system| system.name == intrinsic)
        .cloned()
        .ok_or_else(|| {
            metadata_error(
                path,
                format!("the coordinate system `{intrinsic}` is not declared"),
            )
        })?;
    let (global, target, shown, field, links) =
        display(path, multiscale, systems, &intrinsic, matrices)?;
    let system = target.name.clone();
    Ok((
        Frame {
            schema,
            source: source.axes.clone(),
            target: target.axes,
            system: Some(system),
            display: shown,
            placed: true,
            global,
            field,
        },
        source,
        links,
    ))
}

fn dataset_form(path: &str, name: &str, dataset: &Value) -> Result<String, Error> {
    let transforms = dataset
        .get("coordinateTransformations")
        .and_then(Value::as_array)
        .filter(|transforms| transforms.len() == 1)
        .ok_or_else(|| {
            metadata_error(
                path,
                format!("the dataset `{name}` does not hold exactly one coordinate transformation"),
            )
        })?;
    let transform = transforms[0].as_object().ok_or_else(|| {
        metadata_error(
            path,
            format!("the coordinate transformation of `{name}` is not a json object"),
        )
    })?;
    let input = transform
        .get("input")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            metadata_error(
                path,
                format!("the input of the transform of `{name}` is not a json object"),
            )
        })?;
    let stored = input
        .get("path")
        .and_then(Value::as_str)
        .filter(|held| !held.is_empty())
        .ok_or_else(|| {
            metadata_error(
                path,
                format!("the transform of `{name}` names no input array path"),
            )
        })?;
    if stored != name {
        return Err(metadata_error(
            path,
            format!("the transform of `{name}` starts at another dataset"),
        ));
    }
    let output = transform
        .get("output")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            metadata_error(
                path,
                format!("the output of the transform of `{name}` is not a json object"),
            )
        })?;
    if let Some(stored) = output.get("path").filter(|held| !held.is_null())
        && stored.as_str().is_some_and(|held| !held.is_empty())
    {
        return Err(metadata_error(
            path,
            format!(
                "the transform of `{name}` ends in another group, not a named coordinate system"
            ),
        ));
    }
    let intrinsic = output
        .get("name")
        .and_then(Value::as_str)
        .filter(|held| !held.is_empty())
        .ok_or_else(|| {
            metadata_error(
                path,
                format!("the transform of `{name}` names no intrinsic coordinate system"),
            )
        })?
        .to_string();
    let kind = transform
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| metadata_error(path, format!("the transform of `{name}` names no type")))?;
    let formed = match kind {
        "scale" | "identity" => true,
        "sequence" => {
            let children = transform
                .get("transformations")
                .and_then(Value::as_array)
                .map(|children| {
                    children
                        .iter()
                        .map(|child| child.get("type").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                });
            matches!(
                children.as_deref(),
                Some([Some("scale")]) | Some([Some("scale"), Some("translation")])
            )
        }
        _ => false,
    };
    if !formed {
        return Err(metadata_error(
            path,
            format!(
                "the transform of `{name}` is not a scale, an identity, or a sequence of a scale and a translation; rotation, affine and other transformations belong under multiscales coordinateTransformations"
            ),
        ));
    }
    Ok(intrinsic)
}

fn intrinsic_frame(schema: Schema, system: &System) -> Frame {
    Frame {
        schema,
        source: system.axes.clone(),
        target: system.axes.clone(),
        system: None,
        display: false,
        placed: true,
        global: Affine::identity(system.axes.len()),
        field: None,
    }
}

fn placed(
    path: &str,
    multiscale: &Value,
    frame: &Frame,
    matrices: &dyn Matrices,
) -> Result<Vec<Dataset>, Error> {
    let named = frame.schema == Schema::Named;
    entries(path, multiscale)?
        .iter()
        .map(|entry| {
            let name = path_of(path, entry)?;
            let dimensions = frame.source.len();
            let declared = entry.get("coordinateTransformations");
            let local = match declared {
                Some(value) => transforms(path, value, dimensions, dimensions, matrices)?,
                None if named => {
                    return Err(metadata_error(
                        path,
                        format!("the dataset `{name}` names no coordinate transformation"),
                    ));
                }
                None => Affine::identity(dimensions),
            };
            let total = frame.global.composite(&local).map_err(|error| {
                metadata_error(
                    path,
                    format!("the transforms of `{name}` do not compose: {error}"),
                )
            })?;
            compose(Placement {
                path,
                name,
                total: &total,
                source: &frame.source,
                target: &frame.target,
                display: frame.display,
                entry: named.then_some(entry),
                placed: frame.placed || declared.is_some(),
            })
        })
        .collect()
}

struct Placement<'a> {
    path: &'a str,
    name: &'a str,
    total: &'a Affine,
    source: &'a [Axis],
    target: &'a [Axis],
    display: bool,
    entry: Option<&'a Value>,
    placed: bool,
}

fn compose(placement: Placement<'_>) -> Result<Dataset, Error> {
    let Placement {
        path,
        name,
        total,
        source,
        target,
        display,
        entry,
        placed,
    } = placement;
    if total.columns() != source.len() {
        return Err(metadata_error(
            path,
            format!(
                "the transform of `{name}` covers {} of {} axes",
                total.columns(),
                source.len()
            ),
        ));
    }
    let source_axes = space_axes(path, source)?;
    let target_axes = space_axes(path, target)?;
    let stored = source_axes.iter().filter(|axis| axis.is_some()).count();
    let shown = target_axes.iter().filter(|axis| axis.is_some()).count();
    if !(2..=3).contains(&stored) || shown < stored {
        return Err(Error::Unsupported {
            path: path.to_string(),
            detail: format!("the coordinate system of `{name}` does not carry its spatial axes"),
        });
    }
    for axis in 0..total.columns() {
        if source_axes.iter().flatten().any(|held| *held == axis) {
            continue;
        }
        for row in target_axes.iter().flatten() {
            if total.linear(*row, axis).abs() > DEPENDENCE_TOLERANCE {
                return Err(Error::Unsupported {
                    path: path.to_string(),
                    detail: format!("the placement of `{name}` depends on a time or channel axis"),
                });
            }
        }
    }
    let mut columns = [[0.0; 3]; 3];
    let mut origin = [0.0; 3];
    for component in 0..3 {
        let Some(row) = target_axes[component] else {
            continue;
        };
        let factor = if display {
            target[row].factor()
        } else {
            source[row].factor()
        };
        origin[component] = total.offset(row) * factor;
        for axis in 0..3 {
            let Some(input) = source_axes[axis] else {
                continue;
            };
            columns[axis][component] = total.linear(row, input) * factor;
        }
    }
    if stored == 2 {
        if let Some(row) = target_axes[2] {
            for input in source_axes.iter().take(2).flatten() {
                if total.linear(row, *input).abs() > DEPENDENCE_TOLERANCE {
                    return Err(Error::Unsupported {
                        path: path.to_string(),
                        detail: format!(
                            "the placement of `{name}` tilts its plane out of the plane"
                        ),
                    });
                }
            }
        }
        let spacing = (0..3)
            .map(|component| columns[0][component].abs().max(columns[1][component].abs()))
            .filter(|value| *value > 0.0)
            .fold(f64::INFINITY, f64::min);
        let spacing = if spacing.is_finite() { spacing } else { 1.0 };
        columns[2] = [0.0, 0.0, spacing];
    }
    let determinant = determinant(&columns);
    let volume = length(&columns[0]) * length(&columns[1]) * length(&columns[2]);
    if !determinant.is_finite() || determinant.abs() <= 1.0e-9 * volume || volume <= 0.0 {
        return Err(Error::Unsupported {
            path: path.to_string(),
            detail: format!("the placement of `{name}` is not invertible"),
        });
    }
    let fallback_scale = |dimensions: usize| {
        (0..dimensions)
            .map(|axis| {
                if axis < total.rows() && axis < total.columns() {
                    total.linear(axis, axis)
                } else {
                    1.0
                }
            })
            .collect::<Vec<f64>>()
    };
    let fallback_translation = |dimensions: usize| {
        (0..dimensions)
            .map(|axis| {
                if axis < total.rows() {
                    total.offset(axis)
                } else {
                    0.0
                }
            })
            .collect()
    };
    let (scale, translation) = match entry {
        Some(entry) => components(
            path,
            name,
            entry,
            source.len(),
            &fallback_scale,
            &fallback_translation,
        )?,
        None => (
            fallback_scale(source.len()),
            fallback_translation(source.len()),
        ),
    };
    Ok(Dataset {
        path: name.to_string(),
        scale,
        translation,
        columns,
        origin,
        placed,
    })
}

pub(crate) fn space_axes(path: &str, axes: &[Axis]) -> Result<[Option<usize>; 3], Error> {
    let mut found = [None; 3];
    for (slot, axis) in axes.iter().enumerate() {
        if axis.kind() != AxisKind::Space {
            continue;
        }
        let Some(index) = crate::zarr::axes::component(axis.name()) else {
            continue;
        };
        if found[index].is_some() {
            return Err(metadata_error(
                path,
                format!("the coordinate system names the axis `{index}` twice"),
            ));
        }
        found[index] = Some(slot);
    }
    Ok(found)
}

fn components(
    path: &str,
    name: &str,
    entry: &Value,
    dimensions: usize,
    fallback_scale: &dyn Fn(usize) -> Vec<f64>,
    fallback_translation: &dyn Fn(usize) -> Vec<f64>,
) -> Result<(Vec<f64>, Vec<f64>), Error> {
    let mut scale = None;
    let mut translation = None;
    if let Some(transforms) = entry
        .get("coordinateTransformations")
        .and_then(Value::as_array)
    {
        for transform in transforms {
            collect(transform, &mut scale, &mut translation);
        }
    }
    let scale = match scale {
        Some(values) if values.len() != dimensions => {
            return Err(metadata_error(
                path,
                format!(
                    "the scale of `{name}` holds {} components for {dimensions} axes",
                    values.len()
                ),
            ));
        }
        Some(values) => values,
        None => fallback_scale(dimensions),
    };
    let translation = match translation {
        Some(values) if values.len() != dimensions => {
            return Err(metadata_error(
                path,
                format!(
                    "the translation of `{name}` holds {} components for {dimensions} axes",
                    values.len()
                ),
            ));
        }
        Some(values) => values,
        None => fallback_translation(dimensions),
    };
    Ok((scale, translation))
}

fn collect(transform: &Value, scale: &mut Option<Vec<f64>>, translation: &mut Option<Vec<f64>>) {
    match transform.get("type").and_then(Value::as_str) {
        Some("scale") => {
            if let Some(values) = vector(transform, "scale") {
                *scale = Some(values);
            }
        }
        Some("translation") => {
            if let Some(values) = vector(transform, "translation") {
                *translation = Some(values);
            }
        }
        Some("sequence") => {
            if let Some(entries) = transform.get("transformations").and_then(Value::as_array) {
                for entry in entries {
                    collect(entry, scale, translation);
                }
            }
        }
        _ => {}
    }
}

fn vector(value: &Value, key: &str) -> Option<Vec<f64>> {
    let values = value.get(key)?.as_array()?;
    values
        .iter()
        .map(Value::as_f64)
        .collect::<Option<Vec<f64>>>()
        .filter(|values| values.iter().all(|value| value.is_finite()))
}

fn determinant(columns: &[[f64; 3]; 3]) -> f64 {
    let [x, y, z] = columns;
    x[0] * (y[1] * z[2] - y[2] * z[1]) - y[0] * (x[1] * z[2] - x[2] * z[1])
        + z[0] * (x[1] * y[2] - x[2] * y[1])
}

fn length(vector: &[f64; 3]) -> f64 {
    vector.iter().map(|value| value * value).sum::<f64>().sqrt()
}

pub(crate) fn standard_axes(measured: bool) -> Result<Vec<Axis>, String> {
    axes_of(
        "the label archive",
        Some(&Value::Array(crate::zarr::schema::axes(
            measured, [None; 3],
        ))),
    )
    .map_err(|error| error.to_string())
}

pub(crate) fn coordinate_systems(path: &str, value: &Value) -> Result<Vec<System>, Error> {
    let Some(value) = value.get("coordinateSystems") else {
        return Ok(Vec::new());
    };
    let systems = value
        .as_array()
        .filter(|systems| !systems.is_empty())
        .ok_or_else(|| {
            metadata_error(
                path,
                "the multiscales coordinateSystems is not a non-empty array",
            )
        })?;
    let mut found = Vec::with_capacity(systems.len());
    for system in systems {
        let object = system
            .as_object()
            .ok_or_else(|| metadata_error(path, "a coordinate system is not a json object"))?;
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| metadata_error(path, "a coordinate system names no name"))?;
        if found.iter().any(|held: &System| held.name == name) {
            return Err(metadata_error(
                path,
                format!("the coordinate system `{name}` is declared twice"),
            ));
        }
        let axes = axes_of(path, object.get("axes"))?;
        found.push(System {
            name: name.to_string(),
            axes,
        });
    }
    Ok(found)
}

fn entries<'a>(path: &str, multiscale: &'a Value) -> Result<&'a Vec<Value>, Error> {
    let datasets = multiscale
        .get("datasets")
        .and_then(Value::as_array)
        .ok_or_else(|| metadata_error(path, "the multiscales metadata lists no dataset"))?;
    if datasets.is_empty() {
        return Err(metadata_error(path, "the multiscales list has no datasets"));
    }
    Ok(datasets)
}

fn path_of<'a>(path: &str, entry: &'a Value) -> Result<&'a str, Error> {
    entry
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| metadata_error(path, "a dataset names no array path"))
}

fn transforms(
    path: &str,
    value: &Value,
    input: usize,
    output: usize,
    matrices: &dyn Matrices,
) -> Result<Affine, Error> {
    match value {
        Value::Array(transforms) => {
            let mut total = Affine::identity(input);
            for entry in transforms {
                let inner = transform::parse(path, entry, input, output, matrices)?;
                total = inner
                    .composite(&total)
                    .map_err(|error| metadata_error(path, error))?;
            }
            Ok(total)
        }
        Value::Object(_) => transform::parse(path, value, input, output, matrices),
        _ => Err(metadata_error(
            path,
            "a coordinate transformation is not a json object or array",
        )),
    }
}

type Displayed = (
    Affine,
    System,
    bool,
    Option<FieldTransform>,
    Vec<CoordinateLink>,
);

fn display(
    path: &str,
    multiscale: &Value,
    systems: &[System],
    intrinsic: &str,
    matrices: &dyn Matrices,
) -> Result<Displayed, Error> {
    let source = system(path, systems, intrinsic)?;
    let fallback = || {
        (
            Affine::identity(source.axes.len()),
            source.clone(),
            false,
            None,
            Vec::new(),
        )
    };
    let transforms = match multiscale.get("coordinateTransformations") {
        None => {
            if let Some(system) = systems.iter().find(|system| system.name != intrinsic) {
                return Err(metadata_error(
                    path,
                    format!(
                        "the coordinate system `{}` is not connected to the intrinsic coordinate \
                         system `{intrinsic}`",
                        system.name
                    ),
                ));
            }
            return Ok(fallback());
        }
        Some(value) => value
            .as_array()
            .filter(|transforms| !transforms.is_empty())
            .ok_or_else(|| {
                metadata_error(
                    path,
                    "the multiscales coordinateTransformations is not a non-empty array",
                )
            })?,
    };
    let mut chosen: Option<(Affine, System)> = None;
    let mut field: Option<FieldTransform> = None;
    let mut links: Vec<CoordinateLink> = Vec::new();
    let mut edges: Vec<(String, String)> = Vec::new();
    let mut names: HashSet<String> = HashSet::new();
    for transform in transforms {
        if !transform.is_object() {
            return Err(metadata_error(
                path,
                "a multiscales coordinate transformation is not a json object",
            ));
        }
        if let Some(value) = transform.get("name") {
            let name = value.as_str().filter(|name| !name.is_empty()).ok_or_else(|| {
                metadata_error(
                    path,
                    "the name of a multiscales coordinate transformation is not a non-empty string",
                )
            })?;
            if !names.insert(name.to_string()) {
                return Err(metadata_error(
                    path,
                    format!("the coordinate transformation `{name}` is named twice"),
                ));
            }
        }
        let input = endpoint_of(path, transform, "input")?;
        let output = endpoint_of(path, transform, "output")?;
        let (input_name, output_name) = match (input, output) {
            (Endpoint::Named(input), Endpoint::Named(output)) => (input, output),
            (Endpoint::Labels, Endpoint::Named(name))
            | (Endpoint::Named(name), Endpoint::Labels) => {
                if name != intrinsic {
                    return Err(metadata_error(
                        path,
                        format!(
                            "a coordinate transformation to a labels group must reference the intrinsic coordinate system `{intrinsic}`"
                        ),
                    ));
                }
                labels_form(path, transform)?;
                let dimensions = source.axes.len();
                transform::parse(path, transform, dimensions, dimensions, matrices)?;
                continue;
            }
            (Endpoint::Labels, Endpoint::Labels) => {
                return Err(metadata_error(
                    path,
                    "a multiscales coordinate transformation must reference the intrinsic coordinate system",
                ));
            }
        };
        declared(path, systems, &input_name)?;
        declared(path, systems, &output_name)?;
        edges.push((input_name.clone(), output_name.clone()));
        if input_name != intrinsic && output_name != intrinsic {
            return Err(metadata_error(
                path,
                format!(
                    "the coordinate transformation from `{input_name}` to `{output_name}` must reference the intrinsic coordinate system `{intrinsic}`"
                ),
            ));
        }
        let input_system = system(path, systems, &input_name)?;
        let output_system = system(path, systems, &output_name)?;
        if transform::contains_field(transform) {
            if chosen.is_some() {
                return Err(Error::Unsupported {
                    path: path.to_string(),
                    detail: "the image declares a second display transform".to_string(),
                });
            }
            let (affine, target, spec) = field_display(
                path,
                transform,
                systems,
                intrinsic,
                &input_name,
                &output_name,
                matrices,
            )?;
            chosen = Some((affine, target));
            field = Some(spec);
            continue;
        }
        let affine = transform::parse(
            path,
            transform,
            input_system.axes.len(),
            output_system.axes.len(),
            matrices,
        )?;
        check_orientation_mapping(path, input_system, output_system, &affine)?;
        let (name, invert) = match (input_name == intrinsic, output_name == intrinsic) {
            (true, false) => (output_name.clone(), false),
            (false, true) => (input_name.clone(), true),
            _ => continue,
        };
        let link = match invert {
            false => affine.clone(),
            true => affine.inverse().map_err(|error| Error::Unsupported {
                path: path.to_string(),
                detail: format!("the coordinate transformation is not invertible: {error}"),
            })?,
        };
        if links.iter().all(|held| held.target != name) {
            links.push(CoordinateLink {
                target: name.clone(),
                affine: link,
            });
        }
        if chosen.is_some() {
            continue;
        }
        let target = system(path, systems, &name)?;
        let spaces = target
            .axes
            .iter()
            .filter(|axis| axis.kind() == AxisKind::Space)
            .count();
        if !(2..=3).contains(&spaces) || target.axes.len() != spaces {
            continue;
        }
        let affine = if invert {
            affine.inverse().map_err(|error| Error::Unsupported {
                path: path.to_string(),
                detail: format!("the display transform is not invertible: {error}"),
            })?
        } else {
            affine
        };
        chosen = Some((affine, target.clone()));
    }
    connected(path, systems, intrinsic, &edges)?;
    Ok(match chosen {
        Some((affine, target)) => (affine, target, true, field, links),
        None => {
            let (affine, target, display, field, _) = fallback();
            (affine, target, display, field, links)
        }
    })
}

fn system<'a>(path: &str, systems: &'a [System], name: &str) -> Result<&'a System, Error> {
    systems
        .iter()
        .find(|system| system.name == name)
        .ok_or_else(|| {
            metadata_error(
                path,
                format!("the coordinate system `{name}` is not declared"),
            )
        })
}

fn check_orientation_mapping(
    path: &str,
    input: &System,
    output: &System,
    affine: &Affine,
) -> Result<(), Error> {
    const TOLERANCE: f64 = 1.0e-4;
    let source = space_axes(path, &input.axes)?;
    let target = space_axes(path, &output.axes)?;
    let rows = (0..3)
        .filter(|component| target[*component].is_some())
        .collect::<Vec<_>>();
    let columns = (0..3)
        .filter(|component| source[*component].is_some())
        .collect::<Vec<_>>();
    if rows.len() != columns.len() {
        return Ok(());
    }
    let mut mapping = Vec::with_capacity(rows.len());
    let mut used = HashSet::new();
    for row in &rows {
        let row_axis = target[*row].expect("the target row is present");
        let mut found = None;
        for column in &columns {
            let column_axis = source[*column].expect("the source column is present");
            let value = affine.linear(row_axis, column_axis);
            if value.abs() > 1.0 - TOLERANCE {
                if found.is_some() {
                    return Ok(());
                }
                found = Some((*column, value.signum()));
            } else if value.abs() > TOLERANCE {
                return Ok(());
            }
        }
        let Some((column, sign)) = found else {
            return Ok(());
        };
        if !used.insert(column) {
            return Ok(());
        }
        mapping.push((*row, column, sign));
    }
    if used.len() != columns.len() {
        return Ok(());
    }
    for (row, column, sign) in mapping {
        let output_axis = target[row].expect("the target row is present");
        let input_axis = source[column].expect("the source column is present");
        let Some(input_orientation) = input.axes[input_axis].orientation() else {
            continue;
        };
        let Some(output_orientation) = output.axes[output_axis].orientation() else {
            continue;
        };
        let mapped = if sign > 0.0 {
            input_orientation
        } else {
            input_orientation.reversed()
        };
        if mapped != output_orientation {
            return Err(metadata_error(
                path,
                format!(
                    "the orientation `{}` of the `{}` axis disagrees with the coordinate transformation from `{}` to `{}`",
                    output_orientation.name(),
                    output.axes[output_axis].name(),
                    input.name(),
                    output.name()
                ),
            ));
        }
    }
    Ok(())
}

enum Endpoint {
    Named(String),
    Labels,
}

fn endpoint_of(path: &str, transform: &Value, key: &str) -> Result<Endpoint, Error> {
    let value = transform.get(key).ok_or_else(|| {
        metadata_error(
            path,
            format!("a coordinate transformation names no `{key}` coordinate system"),
        )
    })?;
    let object = value.as_object().ok_or_else(|| {
        metadata_error(
            path,
            format!("the `{key}` endpoint of a coordinate transformation is not a json object"),
        )
    })?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .filter(|held| !held.is_empty())
        .ok_or_else(|| {
            metadata_error(
                path,
                format!(
                    "the `{key}` endpoint of a coordinate transformation names no coordinate system"
                ),
            )
        })?
        .to_string();
    match object.get("path") {
        None | Some(Value::Null) => Ok(Endpoint::Named(name)),
        Some(Value::String(stored)) if stored.is_empty() => Ok(Endpoint::Named(name)),
        Some(Value::String(stored)) => {
            let trimmed = stored.trim();
            if trimmed.starts_with('/')
                || trimmed.contains('\\')
                || trimmed.split('/').any(|part| part == "..")
            {
                return Err(metadata_error(
                    path,
                    format!("the `{key}` endpoint path `{stored}` is not a relative group path"),
                ));
            }
            let trimmed = trimmed.trim_end_matches('/');
            if let Some(rest) = trimmed.strip_prefix("labels/") {
                if rest.is_empty() || rest.split('/').any(str::is_empty) {
                    return Err(metadata_error(
                        path,
                        format!("the `{key}` endpoint path `{stored}` is not a labels group"),
                    ));
                }
                Ok(Endpoint::Labels)
            } else {
                Err(Error::Unsupported {
                    path: path.to_string(),
                    detail: format!(
                        "a coordinate transformation references the group `{stored}`, not a child labels group"
                    ),
                })
            }
        }
        Some(_) => Err(metadata_error(
            path,
            format!("the `{key}` endpoint path of a coordinate transformation is not a string"),
        )),
    }
}

fn labels_form(path: &str, transform: &Value) -> Result<(), Error> {
    let unsupported = |other: &str| Error::Unsupported {
        path: path.to_string(),
        detail: format!(
            "a transform to a labels coordinate system is a `{other}`, not an identity, a scale, a translation or a sequence of a scale and a translation"
        ),
    };
    match transform.get("type").and_then(Value::as_str) {
        Some("identity" | "scale" | "translation") => Ok(()),
        Some("sequence") => {
            let children = transform
                .get("transformations")
                .and_then(Value::as_array)
                .filter(|children| !children.is_empty())
                .ok_or_else(|| {
                    metadata_error(path, "a sequence transform lists no transformations")
                })?;
            if children.len() > 2 {
                return Err(metadata_error(
                    path,
                    "a labels transform sequence holds more than a scale and a translation",
                ));
            }
            let mut scales = 0usize;
            let mut translations = 0usize;
            for child in children {
                match child.get("type").and_then(Value::as_str) {
                    Some("scale") => scales += 1,
                    Some("translation") => translations += 1,
                    Some(other) => return Err(unsupported(other)),
                    None => return Err(metadata_error(path, "a sequence transform names no type")),
                }
            }
            if scales > 1 || translations > 1 || (scales == 0 && translations == 0) {
                return Err(metadata_error(
                    path,
                    "a labels transform sequence is not a scale followed by a translation",
                ));
            }
            Ok(())
        }
        Some(other) => Err(unsupported(other)),
        None => Err(metadata_error(
            path,
            "a coordinate transformation names no type",
        )),
    }
}

fn declared(path: &str, systems: &[System], name: &str) -> Result<(), Error> {
    if systems.iter().any(|system| system.name == name) {
        Ok(())
    } else {
        Err(metadata_error(
            path,
            format!("the coordinate system `{name}` is not declared"),
        ))
    }
}

fn connected(
    path: &str,
    systems: &[System],
    intrinsic: &str,
    edges: &[(String, String)],
) -> Result<(), Error> {
    let mut reached = vec![intrinsic.to_string()];
    let mut frontier = vec![intrinsic.to_string()];
    while let Some(current) = frontier.pop() {
        for (from, to) in edges {
            let next = if from == &current {
                Some(to.clone())
            } else if to == &current {
                Some(from.clone())
            } else {
                None
            };
            if let Some(next) = next
                && !reached.contains(&next)
            {
                reached.push(next.clone());
                frontier.push(next);
            }
        }
    }
    for system in systems {
        if !reached.contains(&system.name) {
            return Err(metadata_error(
                path,
                format!(
                    "the coordinate system `{}` is not connected to the intrinsic coordinate \
                     system `{intrinsic}`",
                    system.name
                ),
            ));
        }
    }
    Ok(())
}

fn field_display(
    path: &str,
    transform: &Value,
    systems: &[System],
    intrinsic: &str,
    input_name: &str,
    output_name: &str,
    matrices: &dyn Matrices,
) -> Result<(Affine, System, FieldTransform), Error> {
    let unsupported = |detail: String| Error::Unsupported {
        path: path.to_string(),
        detail,
    };
    let input_system = systems
        .iter()
        .find(|system| system.name == input_name)
        .ok_or_else(|| {
            metadata_error(
                path,
                format!("the coordinate system `{input_name}` is not declared"),
            )
        })?;
    let output_system = systems
        .iter()
        .find(|system| system.name == output_name)
        .ok_or_else(|| {
            metadata_error(
                path,
                format!("the coordinate system `{output_name}` is not declared"),
            )
        })?;
    if spatial_signature(&input_system.axes) != spatial_signature(&output_system.axes) {
        return Err(unsupported(
            "a displacement field joins coordinate systems with different spatial axes".to_string(),
        ));
    }
    if transform.get("type").and_then(Value::as_str) == Some("bijection") {
        let (key, shown_system, intrinsic_system) = if output_name == intrinsic {
            ("forward", input_system, output_system)
        } else {
            ("inverse", output_system, input_system)
        };
        let side = transform
            .get(key)
            .ok_or_else(|| metadata_error(path, format!("a bijection transform names no {key}")))?;
        if transform::contains_field(side) {
            let (before, step, after) = transform::extract(
                path,
                side,
                shown_system.axes.len(),
                intrinsic_system.axes.len(),
                matrices,
            )?;
            let step = step.expect("a bijection side carrying a field extracts its step");
            let composed = after
                .composite(&before)
                .map_err(|error| metadata_error(path, error))?;
            let affine = composed.inverse().map_err(|error| {
                unsupported(format!("the display transform is not invertible: {error}"))
            })?;
            let spec = FieldTransform {
                kind: step.kind,
                interpolation: step.interpolation,
                path: step.path,
                before,
                after,
                inverted: true,
                input_axes: shown_system.axes.clone(),
                output_axes: intrinsic_system.axes.clone(),
            };
            return Ok((affine, shown_system.clone(), spec));
        }
    }
    let (before, step, after) = transform::extract(
        path,
        transform,
        input_system.axes.len(),
        output_system.axes.len(),
        matrices,
    )?;
    let step = step.expect("a transform carrying a field extracts its step");
    let composed = after
        .composite(&before)
        .map_err(|error| metadata_error(path, error))?;
    let spec = FieldTransform {
        kind: step.kind,
        interpolation: step.interpolation,
        path: step.path,
        before,
        after,
        inverted: output_name == intrinsic && input_name != intrinsic,
        input_axes: input_system.axes.clone(),
        output_axes: output_system.axes.clone(),
    };
    if spec.inverted {
        let affine = composed.inverse().map_err(|error| {
            unsupported(format!("the display transform is not invertible: {error}"))
        })?;
        Ok((affine, input_system.clone(), spec))
    } else {
        Ok((composed, output_system.clone(), spec))
    }
}

fn endpoint(path: &str, value: Option<&Value>) -> Result<Option<String>, Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    let Some(object) = value.as_object() else {
        return Err(metadata_error(
            path,
            "a transform endpoint is not an object",
        ));
    };
    if object
        .get("path")
        .is_some_and(|value| !value.is_null() && value.as_str() != Some(""))
    {
        return Ok(None);
    }
    Ok(object
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned))
}

fn axes_of(path: &str, value: Option<&Value>) -> Result<Vec<Axis>, Error> {
    let axes = value
        .and_then(Value::as_array)
        .ok_or_else(|| metadata_error(path, "the metadata lists no axes"))?;
    let axes = axes
        .iter()
        .map(|axis| axis_of(path, axis))
        .collect::<Result<Vec<_>, Error>>()?;
    for (index, axis) in axes.iter().enumerate() {
        if axes[..index].iter().any(|held| held.name == axis.name) {
            return Err(metadata_error(
                path,
                format!("the coordinate system names the axis `{}` twice", axis.name),
            ));
        }
    }
    Ok(axes)
}

fn axis_of(path: &str, value: &Value) -> Result<Axis, Error> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| metadata_error(path, "an axis names no dimension"))?;
    let declared = value.get("type").and_then(Value::as_str).map(str::to_owned);
    let kind = match declared.as_deref() {
        Some("space") => AxisKind::Space,
        Some("time") => AxisKind::Time,
        Some("channel") => AxisKind::Channel,
        Some(_) => AxisKind::Other,
        None => match name {
            "x" | "y" | "z" => AxisKind::Space,
            "t" => AxisKind::Time,
            "c" => AxisKind::Channel,
            _ => AxisKind::Other,
        },
    };
    let unit = match (kind, value.get("unit").and_then(Value::as_str)) {
        (AxisKind::Other, _) | (_, None) => None,
        (kind, Some(unit)) => Some(unit_of(path, kind, unit)?),
    };
    let discrete = match value.get("discrete") {
        None => None,
        Some(Value::Bool(held)) => Some(*held),
        Some(_) => {
            return Err(metadata_error(
                path,
                format!("the axis `{name}` discrete flag is not a boolean"),
            ));
        }
    };
    let orientation = orientation_of(
        path,
        name,
        kind == AxisKind::Space,
        value.get("orientation"),
    )?;
    Ok(Axis {
        name: name.to_string(),
        kind,
        unit,
        declared,
        discrete,
        orientation,
    })
}

pub(crate) fn axis_orientation(
    path: &str,
    axis: &Value,
) -> Result<Option<grana_core::Orientation>, Error> {
    let name = axis.get("name").and_then(Value::as_str).unwrap_or("?");
    let declared = axis.get("type").and_then(Value::as_str);
    let spatial = match declared {
        Some("space") => true,
        Some(_) => false,
        None => matches!(name, "x" | "y" | "z"),
    };
    let orientation = orientation_of(path, name, spatial, axis.get("orientation"))?;
    Ok(orientation.and_then(|name| grana_core::Orientation::from_name(&name)))
}

fn orientation_of(
    path: &str,
    name: &str,
    spatial: bool,
    value: Option<&Value>,
) -> Result<Option<String>, Error> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(entry)) => {
            if !spatial {
                return Err(metadata_error(
                    path,
                    format!("the non-spatial axis `{name}` carries an orientation"),
                ));
            }
            let domain = entry.get("type").and_then(Value::as_str);
            if domain != Some("anatomical") {
                return Err(metadata_error(
                    path,
                    format!("the orientation of axis `{name}` is not anatomical"),
                ));
            }
            let direction = entry.get("value").and_then(Value::as_str);
            let Some(direction) = direction
                .filter(|value| ANATOMICAL_ORIENTATIONS.iter().any(|known| known == value))
            else {
                return Err(metadata_error(
                    path,
                    format!("the orientation of axis `{name}` is not a known direction"),
                ));
            };
            Ok(Some(direction.to_string()))
        }
        Some(_) => Err(metadata_error(
            path,
            format!("the axis `{name}` orientation is not a json object"),
        )),
    }
}

fn unit_of(path: &str, kind: AxisKind, unit: &str) -> Result<AxisUnit, Error> {
    match kind {
        AxisKind::Space => space_factor(unit)
            .map(AxisUnit::Space)
            .ok_or_else(|| metadata_error(path, format!("the unit `{unit}` is not supported"))),
        AxisKind::Time => time_factor(unit)
            .map(AxisUnit::Time)
            .ok_or_else(|| metadata_error(path, format!("the unit `{unit}` is not supported"))),
        AxisKind::Channel => Err(metadata_error(
            path,
            format!("the channel axis carries the unit `{unit}`"),
        )),
        AxisKind::Other => Err(metadata_error(
            path,
            format!("the axis unit `{unit}` is not a space or time unit"),
        )),
    }
}

fn space_factor(unit: &str) -> Option<f64> {
    Some(match unit {
        "Å" | "angstrom" => 1e-4,
        "attometer" => 1e-12,
        "cm" | "centimeter" => 1e4,
        "decimeter" => 1e5,
        "exameter" => 1e24,
        "femtometer" => 1e-9,
        "foot" | "ft" => 304_800.0,
        "gigameter" => 1e15,
        "hectometer" => 1e8,
        "in" | "inch" => 25_400.0,
        "kilometer" => 1e9,
        "megameter" => 1e12,
        "m" | "meter" => 1e6,
        "µm" | "μm" | "um" | "micrometer" => 1.0,
        "mile" => 1_609_344_000.0,
        "mm" | "millimeter" => 1e3,
        "nm" | "nanometer" => 1e-3,
        "parsec" => 3.085_677_581_491_367e22,
        "petameter" => 1e21,
        "pm" | "picometer" => 1e-6,
        "terameter" => 1e18,
        "unit" => 1.0,
        "yard" | "yd" => 914_400.0,
        "yoctometer" => 1e-18,
        "yottameter" => 1e30,
        "zeptometer" => 1e-15,
        "zettameter" => 1e27,
        _ => return None,
    })
}

fn time_factor(unit: &str) -> Option<f64> {
    Some(match unit {
        "attosecond" => 1e-18,
        "centisecond" => 1e-2,
        "day" => 86_400.0,
        "decisecond" => 1e-1,
        "exasecond" => 1e18,
        "femtosecond" => 1e-15,
        "gigasecond" => 1e9,
        "hectosecond" => 1e2,
        "h" | "hour" => 3_600.0,
        "kilosecond" => 1e3,
        "megasecond" => 1e6,
        "µs" | "μs" | "us" | "microsecond" => 1e-6,
        "ms" | "millisecond" => 1e-3,
        "min" | "minute" => 60.0,
        "ns" | "nanosecond" => 1e-9,
        "petasecond" => 1e15,
        "picosecond" => 1e-12,
        "s" | "second" => 1.0,
        "terasecond" => 1e12,
        "yoctosecond" => 1e-24,
        "yottasecond" => 1e24,
        "zeptosecond" => 1e-21,
        "zettasecond" => 1e21,
        _ => return None,
    })
}

fn channels(
    path: &str,
    omero: Option<&Value>,
    spatial: bool,
) -> Result<Vec<ChannelMetadata>, Error> {
    let Some(channels) = omero
        .and_then(|omero| omero.get("channels"))
        .and_then(Value::as_array)
    else {
        return Ok(Vec::new());
    };
    channels
        .iter()
        .enumerate()
        .map(|(index, channel)| {
            let color = channel
                .get("color")
                .and_then(Value::as_str)
                .unwrap_or("FFFFFF");
            let tint = color_of(path, color)?;
            let window = channel
                .get("window")
                .and_then(Value::as_object)
                .and_then(|window| {
                    let value = |key: &str| {
                        window
                            .get(key)
                            .and_then(Value::as_f64)
                            .map(|value| value as f32)
                    };
                    valid_range(value("start"), value("end"))
                });
            let label = match channel.get("label") {
                Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
                Some(Value::Number(number)) => Some(number.to_string()),
                _ if spatial => Some(index.to_string()),
                _ => None,
            };
            let appearance = channel
                .get("active")
                .and_then(Value::as_bool)
                .map(|enabled| grana_core::Appearance::new(None, 1.0, enabled));
            Ok(ChannelMetadata {
                label,
                tint,
                window,
                color_table: None,
                prior: crate::archive::ChannelPrior::none(),
                appearance,
            })
        })
        .collect()
}

fn color_of(path: &str, color: &str) -> Result<[f32; 3], Error> {
    let digits = color.trim_start_matches('#');
    if digits.len() != 6 || !digits.chars().all(|digit| digit.is_ascii_hexdigit()) {
        return Err(metadata_error(
            path,
            format!("the channel color `{color}` is not an rgb hex triple"),
        ));
    }
    let channel = |index: usize| {
        u8::from_str_radix(&digits[index..index + 2], 16).expect("the digits are hexadecimal")
            as f32
            / 255.0
    };
    Ok([channel(0), channel(2), channel(4)])
}

fn valid_range(min: Option<f32>, max: Option<f32>) -> Option<[f32; 2]> {
    let range = [min?, max?];
    (range[0].is_finite() && range[1].is_finite() && range[0] < range[1]).then_some(range)
}

fn metadata_error(path: &str, detail: impl Into<String>) -> Error {
    Error::Metadata {
        path: path.to_string(),
        detail: detail.into(),
    }
}
