use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_base::fault::Fault;
use grana_base::sync::Cancel;
use grana_core::{Calibration, Level, NoData, Orientation, VoxelData, VoxelFormat};
use grana_format::archive::Block;
use grana_format::zarr::{
    CircleRow, PointRow, PointsSpec, PolygonRow, ShapeKind, ShapesSpec, SpatialImageSpec,
    SpatialLabelSpec, SpatialStore, TableColumn, TableSpec,
};
use grana_measure::{Aggregate, Column, Group, Table};
use grana_scene::{ObjectSetId, ObjectSource, Scene, slug};
use grana_warp::Warps;

use crate::channels::Channels;
use crate::export::{ChannelLayer, LabelLayer, cropped_levels};

pub struct SpatialSummary {
    path: PathBuf,
    channels: usize,
    labels: usize,
    frames: u32,
    levels: usize,
    geometries: usize,
    tables: usize,
    bytes: u64,
}

impl SpatialSummary {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn labels(&self) -> usize {
        self.labels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn levels(&self) -> usize {
        self.levels
    }

    pub fn geometries(&self) -> usize {
        self.geometries
    }

    pub fn tables(&self) -> usize {
        self.tables
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

struct SpatialLabel {
    names: Vec<String>,
    layer: LabelLayer,
}

struct GeometryLayer {
    name: String,
    source: ObjectSource,
    two_dimensional: bool,
}

struct TableLayer {
    name: String,
    region: String,
    table: Table,
}

pub struct SpatialExport {
    image_names: Vec<String>,
    channels: Arc<Channels>,
    layers: Vec<ChannelLayer>,
    levels: Vec<Level>,
    origins: Vec<[u32; 3]>,
    placement: [f32; 3],
    frames: u32,
    calibration: Calibration,
    orientations: [Option<Orientation>; 3],
    drift: Vec<Warps>,
    labels: Vec<SpatialLabel>,
    geometries: Vec<GeometryLayer>,
    tables: Vec<TableLayer>,
}

struct Registry {
    used: HashSet<String>,
}

impl Registry {
    fn new() -> Self {
        Self {
            used: HashSet::new(),
        }
    }

    fn claim(&mut self, base: &str) -> String {
        let base = sanitize(base);
        let mut name = base.clone();
        let mut suffix = 2u32;
        while !self.used.insert(name.to_lowercase()) {
            name = format!("{base}-{suffix}");
            suffix += 1;
        }
        name
    }
}

fn sanitize(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_alphanumeric() || matches!(character, '-' | '_' | '.') {
            result.push(character);
        } else {
            result.push('-');
        }
    }
    while result.starts_with("__") {
        result.remove(0);
    }
    if result.is_empty() || result == "." || result == ".." {
        "element".to_string()
    } else {
        result
    }
}

fn sanitize_column(text: &str, used: &mut HashSet<String>) -> String {
    let mut base = sanitize(text);
    if base == "_index" {
        base = "column".to_string();
    }
    let mut name = base.clone();
    let mut suffix = 2u32;
    while !used.insert(name.to_lowercase()) {
        name = format!("{base}_{suffix}");
        suffix += 1;
    }
    name
}

impl SpatialExport {
    pub fn prepare(
        scene: &Scene,
        channels: Arc<Channels>,
        selected: &[ObjectSetId],
    ) -> Result<Self, Fault> {
        let stored = &scene.dataset.pyramid().levels()[..scene.dataset.stored_levels()];
        let cropped = cropped_levels(scene.region, stored)?;
        let layers = ChannelLayer::of(scene);
        if layers.is_empty() {
            return Err(Fault::NoChannelExport);
        }
        let frames = scene.frame_count();
        let placement = scene.dataset.pyramid().placement();
        let calibration = scene.dataset.pyramid().calibration();
        let orientations = scene.dataset.pyramid().orientations();
        let drift = (0..frames).map(|time| scene.drift_warps(time)).collect();
        let name = scene.dataset.name().to_string();
        let mut registry = Registry::new();
        let image_names = {
            let base = sanitize(&slug(&name));
            if frames == 1 {
                vec![registry.claim(&base)]
            } else {
                (0..frames)
                    .map(|time| registry.claim(&format!("{base}-t{time:04}")))
                    .collect()
            }
        };
        let two_dimensional = cropped
            .levels
            .first()
            .is_some_and(|level| level.extent().z() == 1);
        let mut labels = Vec::new();
        let mut geometries = Vec::new();
        let mut tables = Vec::new();
        for id in selected {
            let Some(set) = scene.objects.get(*id) else {
                return Err(Fault::SetLeft);
            };
            let mut objects = 0usize;
            for time in 0..frames {
                objects += set.object_count(time);
            }
            if objects == 0 {
                continue;
            }
            if let Some(layer) = LabelLayer::of(set, &cropped.levels)? {
                let base = sanitize(&slug(set.name()));
                let names = if layer.frames().len() == 1 {
                    vec![registry.claim(&base)]
                } else {
                    layer
                        .frames()
                        .iter()
                        .map(|time| registry.claim(&format!("{base}-t{time:04}")))
                        .collect()
                };
                labels.push(SpatialLabel { names, layer });
            }
            let base = sanitize(set.key().as_str());
            let geometry = registry.claim(&base);
            let table = registry.claim(&format!("{geometry}-table"));
            let measured = scene.table(*id, Group::Object, Aggregate::MEAN)?;
            geometries.push(GeometryLayer {
                name: geometry.clone(),
                source: set.source(),
                two_dimensional,
            });
            tables.push(TableLayer {
                name: table,
                region: geometry,
                table: measured,
            });
        }
        Ok(Self {
            image_names,
            channels,
            layers,
            levels: cropped.levels,
            origins: cropped.origins,
            placement,
            frames,
            calibration,
            orientations,
            drift,
            labels,
            geometries,
            tables,
        })
    }

    pub fn write(
        self,
        path: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<SpatialSummary, Fault> {
        let Self {
            image_names,
            channels,
            layers,
            levels,
            origins,
            placement,
            frames,
            calibration,
            orientations,
            drift,
            labels,
            geometries,
            tables,
        } = self;
        let sample = sample_of(&channels, &layers)?;
        let fills = layers
            .iter()
            .map(|layer| match layer.no_data.format() == sample {
                true => layer.no_data,
                false => NoData::of(sample, layer.no_data.value()),
            })
            .collect::<Vec<_>>();
        let common = common_fill(sample, &fills);
        let write_channels = layers
            .iter()
            .map(|layer| grana_format::archive::Channel {
                name: &layer.name,
                tint: layer.tint,
                data: layer.data,
                window: layer.window,
                background: layer.background,
                color_table: layer
                    .color_table
                    .as_ref()
                    .filter(|_| sample == VoxelFormat::U8),
                illumination: layer.illumination,
                appearance: layer.appearance.as_ref(),
                no_data: common,
                semantics: layer.semantics,
            })
            .collect::<Vec<_>>();
        let mut store = SpatialStore::create(path).map_err(external)?;
        let mut base = 0usize;
        let mut last_total = 0usize;
        for time in 0..frames {
            let filler = |block: Block| -> Result<VoxelData, String> {
                if cancel.cancelled() {
                    return Err(Fault::Cancelled.to_string());
                }
                let layer = layers.get(block.channel).ok_or_else(|| {
                    Fault::ExportChannel {
                        channel: block.channel,
                    }
                    .to_string()
                })?;
                let origin = origins
                    .get(block.level)
                    .ok_or_else(|| Fault::ExportLevel { level: block.level }.to_string())?;
                let start = [
                    block.origin[0] + origin[0],
                    block.origin[1] + origin[1],
                    block.origin[2] + origin[2],
                ];
                let ranges = [
                    start[0]..start[0] + block.extent[0],
                    start[1]..start[1] + block.extent[1],
                    start[2]..start[2] + block.extent[2],
                ];
                let warps = drift[time as usize].clone();
                channels
                    .read_region(time, block.level, layer.index, &ranges, &warps, cancel)
                    .map_err(|error| error.to_string())
            };
            let image_name = &image_names[time as usize];
            let mut report = |done: usize, total: usize| {
                last_total = total;
                progress(base + done, base + total);
            };
            let mut spec = SpatialImageSpec {
                name: image_name,
                channels: &write_channels,
                levels: &levels,
                placement,
                sample,
                calibration,
                orientations,
                fill: &filler,
                cancel,
                progress: &mut report,
            };
            store.image(&mut spec).map_err(external)?;
            base += last_total;
        }
        let mut label_count = 0usize;
        for spatial in &labels {
            let properties = spatial.layer.properties();
            let frames_list = spatial.layer.frames().to_vec();
            for (index, time) in frames_list.into_iter().enumerate() {
                let label_name = &spatial.names[index];
                let fill = |level: usize,
                            _frame: u32,
                            origin: [u32; 3],
                            extent: [u32; 3],
                            data: &mut [u32]| {
                    if cancel.cancelled() {
                        return Err(Fault::Cancelled.to_string());
                    }
                    spatial
                        .layer
                        .fill(level, time, origin, extent, data)
                        .map_err(|fault| fault.to_string())
                };
                let mut report = |done: usize, total: usize| {
                    last_total = total;
                    progress(base + done, base + total);
                };
                let mut spec = SpatialLabelSpec {
                    name: label_name,
                    labels: spatial.layer.labels(),
                    color: spatial.layer.color(),
                    opacity: spatial.layer.opacity(),
                    properties: &properties,
                    levels: &levels,
                    placement,
                    orientations,
                    calibration,
                    fill: &fill,
                    cancel,
                    progress: &mut report,
                };
                store.label(&mut spec).map_err(external)?;
                base += last_total;
                label_count += 1;
            }
        }
        let mut geometry_count = 0usize;
        let mut table_count = 0usize;
        let mut written: HashMap<&str, HashSet<i64>> = HashMap::new();
        for geometry in &geometries {
            let rows = geometry_rows(
                &geometry.source,
                frames,
                placement,
                geometry.two_dimensional,
            )?;
            if rows.ids.is_empty() {
                continue;
            }
            let ids = rows.ids.iter().copied().collect::<HashSet<_>>();
            if ids.len() != rows.ids.len() {
                return Err(external(format!(
                    "the SpatialData geometry `{}` repeats an object identifier",
                    geometry.name
                )));
            }
            if let Some(polygons) = rows.polygons {
                store
                    .shapes(&ShapesSpec {
                        name: geometry.name.clone(),
                        kind: ShapeKind::Polygons(polygons),
                        calibration,
                    })
                    .map_err(external)?;
            } else if let Some(circles) = rows.circles {
                store
                    .shapes(&ShapesSpec {
                        name: geometry.name.clone(),
                        kind: ShapeKind::Circles(circles),
                        calibration,
                    })
                    .map_err(external)?;
            } else {
                let points = rows
                    .points
                    .into_iter()
                    .zip(rows.ids)
                    .map(|(position, row_id)| PointRow { row_id, position })
                    .collect();
                store
                    .points(&PointsSpec {
                        name: geometry.name.clone(),
                        rows: points,
                        calibration,
                    })
                    .map_err(external)?;
            }
            written.insert(geometry.name.as_str(), ids);
            geometry_count += 1;
        }
        for layer in &tables {
            let Some(ids) = written.get(layer.region.as_str()) else {
                continue;
            };
            if layer.table.rows() == 0 {
                continue;
            }
            let spec = table_spec(layer)?;
            let table_ids = spec
                .columns
                .iter()
                .find_map(|column| match column {
                    TableColumn::Integer { name, values } if name == &spec.instance_key => {
                        Some(values.iter().copied().collect::<HashSet<_>>())
                    }
                    _ => None,
                })
                .expect("a SpatialData table carries its instance column");
            if table_ids != *ids {
                return Err(external(format!(
                    "the SpatialData table `{}` does not match the instances of `{}`",
                    layer.name, layer.region
                )));
            }
            store.table(&spec).map_err(external)?;
            table_count += 1;
        }
        let bytes = store.commit().map_err(external)?;
        Ok(SpatialSummary {
            path: path.to_path_buf(),
            channels: layers.len(),
            labels: label_count,
            frames,
            levels: levels.len(),
            geometries: geometry_count,
            tables: table_count,
            bytes,
        })
    }
}

fn external(error: impl std::fmt::Display) -> Fault {
    Fault::external(error.to_string())
}

struct GeometryRows {
    ids: Vec<i64>,
    points: Vec<[f64; 3]>,
    polygons: Option<Vec<PolygonRow>>,
    circles: Option<Vec<CircleRow>>,
}

fn geometry_rows(
    source: &ObjectSource,
    frames: u32,
    placement: [f32; 3],
    two_dimensional: bool,
) -> Result<GeometryRows, Fault> {
    let mut ids = Vec::new();
    let mut points = Vec::new();
    let mut polygons: Option<Vec<PolygonRow>> = None;
    let mut circles = Vec::new();
    let mut all_contours = two_dimensional;
    let mut has_spots = false;
    for time in 0..frames {
        let Some(frame) = source.frame(time)? else {
            continue;
        };
        if let Some(spots) = frame.spots() {
            has_spots = true;
            for index in 0..spots.len() {
                let Some(id) = frame.id_of(index) else {
                    continue;
                };
                let row_id = i64::from(id.raw());
                let spot = spots.spots()[index];
                let center = spot.center();
                ids.push(row_id);
                points.push([
                    f64::from(center[0]) + f64::from(placement[0]),
                    f64::from(center[1]) + f64::from(placement[1]),
                    f64::from(center[2]) + f64::from(placement[2]),
                ]);
                let radii = spot.radii();
                circles.push(CircleRow {
                    row_id,
                    center: [
                        f64::from(center[0]) + f64::from(placement[0]),
                        f64::from(center[1]) + f64::from(placement[1]),
                    ],
                    radius: f64::from((radii[0] + radii[1]) * 0.5),
                });
                let Some(contour) = spots.polygon(index) else {
                    all_contours = false;
                    continue;
                };
                if !all_contours {
                    continue;
                }
                let parts = contour
                    .parts()
                    .iter()
                    .map(|rings| {
                        rings
                            .iter()
                            .map(|ring| {
                                ring.iter()
                                    .map(|point| {
                                        [
                                            f64::from(point[0]) + f64::from(placement[0]),
                                            f64::from(point[1]) + f64::from(placement[1]),
                                        ]
                                    })
                                    .collect()
                            })
                            .collect()
                    })
                    .collect();
                polygons
                    .get_or_insert_with(Vec::new)
                    .push(PolygonRow { row_id, parts });
            }
        } else {
            for (index, center) in frame.centroids().into_iter().enumerate() {
                let Some(id) = frame.id_of(index) else {
                    continue;
                };
                ids.push(i64::from(id.raw()));
                points.push([
                    f64::from(center[0]) + f64::from(placement[0]),
                    f64::from(center[1]) + f64::from(placement[1]),
                    f64::from(center[2]) + f64::from(placement[2]),
                ]);
            }
        }
    }
    if !two_dimensional || !has_spots || !all_contours {
        polygons = None;
    }
    let circles = if has_spots && polygons.is_none() && two_dimensional {
        Some(circles)
    } else {
        None
    };
    Ok(GeometryRows {
        ids,
        points,
        polygons,
        circles,
    })
}

fn table_spec(layer: &TableLayer) -> Result<TableSpec, Fault> {
    let table = &layer.table;
    let rows = table.rows();
    let mut used = HashSet::new();
    used.insert("region".to_string());
    let columns = table.columns();
    let instance_index = columns.iter().position(|column| column.key() == "object");
    if instance_index.is_none() {
        used.insert("object".to_string());
    }
    let mut specs = vec![TableColumn::Categorical {
        name: "region".to_string(),
        categories: vec![layer.region.clone()],
        codes: vec![0; rows],
    }];
    for (slot, column) in columns.iter().enumerate() {
        if Some(slot) == instance_index {
            used.insert("object".to_string());
            let values = (0..rows)
                .map(|row| {
                    let value = table.value(row, slot).present().ok_or_else(|| {
                        external(format!(
                            "the object table row {row} lacks an instance identifier"
                        ))
                    })?;
                    if !value.is_finite()
                        || value.fract() != 0.0
                        || value < i64::MIN as f64
                        || value > i64::MAX as f64
                    {
                        return Err(external(format!(
                            "the object table row {row} has a non-integer instance identifier"
                        )));
                    }
                    Ok(value as i64)
                })
                .collect::<Result<Vec<_>, Fault>>()?;
            specs.push(TableColumn::Integer {
                name: "object".to_string(),
                values,
            });
            continue;
        }
        let name = sanitize_column(column.key(), &mut used);
        specs.push(column_spec(table, column, slot, name, rows));
    }
    if instance_index.is_none() {
        let values = (0..rows)
            .map(|row| {
                table
                    .observation(row)
                    .object()
                    .map(|id| i64::from(id.raw()))
                    .ok_or_else(|| {
                        external(format!(
                            "the object table row {row} lacks an object identifier"
                        ))
                    })
            })
            .collect::<Result<Vec<_>, Fault>>()?;
        specs.push(TableColumn::Integer {
            name: "object".to_string(),
            values,
        });
    }
    Ok(TableSpec {
        name: layer.name.clone(),
        regions: vec![layer.region.clone()],
        region_key: "region".to_string(),
        instance_key: "object".to_string(),
        rows,
        columns: specs,
        variables: Vec::new(),
        layers: Vec::new(),
        obsm: Vec::new(),
        uns: Vec::new(),
    })
}

fn column_spec(
    table: &Table,
    column: &Column,
    slot: usize,
    name: String,
    rows: usize,
) -> TableColumn {
    if let Some(categories) = column.categories() {
        let mut codes = Vec::with_capacity(rows);
        for row in 0..rows {
            let code = match table.value(row, slot).present() {
                Some(value)
                    if value.is_finite()
                        && value.fract() == 0.0
                        && value >= 0.0
                        && (value as usize) < categories.len() =>
                {
                    value as i32
                }
                _ => -1,
            };
            codes.push(code);
        }
        TableColumn::Categorical {
            name,
            categories: categories.to_vec(),
            codes,
        }
    } else {
        let values = (0..rows)
            .map(|row| table.value(row, slot).present().unwrap_or(f64::NAN))
            .collect();
        TableColumn::Numeric { name, values }
    }
}

fn common_fill(sample: VoxelFormat, fills: &[NoData]) -> NoData {
    let first = *fills
        .first()
        .expect("an exported image carries at least one channel");
    if fills.iter().all(|fill| fill.same(first)) {
        return first;
    }
    match sample {
        VoxelFormat::F32 | VoxelFormat::F64 => NoData::of(sample, f64::NAN),
        _ => first,
    }
}

fn sample_of(channels: &Channels, layers: &[ChannelLayer]) -> Result<VoxelFormat, Fault> {
    let mut sample: Option<VoxelFormat> = None;
    for layer in layers {
        let format = channels
            .pyramid()
            .channels()
            .get(layer.index)
            .ok_or(Fault::ExportChannel {
                channel: layer.index,
            })?
            .format();
        sample = Some(match sample {
            None => format,
            Some(held) => held.union(format).ok_or_else(|| Fault::VoxelTypes {
                held: format!("{held:?}"),
                format: format!("{format:?}"),
            })?,
        });
    }
    sample.ok_or(Fault::NoChannelExport)
}
