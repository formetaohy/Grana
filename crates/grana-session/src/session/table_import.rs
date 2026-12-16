use grana_image::{Cell, Embed, Matrix, ShapeRef, Table};
use grana_measure::Unit;
use grana_object::{IntensityTable, ObjectId, ObjectIds, RADIUS_PER_SIGMA, Spot, SpotSet};
use grana_scene::{ExternalColumn, IntensitySource, ObjectKind};

use super::intensity::Sampler;
use super::*;

impl Session {
    pub(super) fn import_elements(&mut self, file: &str) {
        let channels = self.channels.clone();
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        assert!(
            scene.drifts().is_empty() && !scene.registration().aligned(),
            "element geometry stands in the frame the volume starts in"
        );
        let count = scene.dataset.channels().len();
        let mut sampler = channels
            .as_deref()
            .map(|channels| Sampler::new(channels, scene.drifts().clone(), 0));
        let elements = std::mem::take(&mut self.elements);
        for shapes in elements.shapes() {
            let mut spots = Vec::with_capacity(shapes.len());
            for index in 0..shapes.len() {
                let spot = match shapes.shape(index) {
                    ShapeRef::Circle { center, radii } => {
                        let sigma = [
                            (radii[0] / f64::from(RADIUS_PER_SIGMA)) as f32,
                            (radii[1] / f64::from(RADIUS_PER_SIGMA)) as f32,
                            (((radii[0] + radii[1]) * 0.5) / f64::from(RADIUS_PER_SIGMA)) as f32,
                        ];
                        Spot::gaussian([center[0] as f32, center[1] as f32, 0.0], sigma, 0.0)
                    }
                    ShapeRef::Polygon { centroid, area } => {
                        let radius = (area / std::f64::consts::PI).sqrt();
                        Spot::new(
                            [centroid[0] as f32, centroid[1] as f32, 0.0],
                            radius as f32,
                            0.0,
                        )
                    }
                };
                spots.push(spot);
            }
            if !spots.is_empty()
                && let Err(fault) = install_element_spots(
                    scene,
                    &mut sampler,
                    count,
                    shapes.name(),
                    file,
                    spots,
                    shapes.columns(),
                )
            {
                self.notices.say(Message::error(Notice::fault(fault)));
            }
        }
        for points in elements.points() {
            let spots = points
                .positions()
                .iter()
                .map(|position| {
                    Spot::new(
                        [position[0] as f32, position[1] as f32, position[2] as f32],
                        1.0,
                        0.0,
                    )
                })
                .collect::<Vec<_>>();
            if !spots.is_empty()
                && let Err(fault) = install_element_spots(
                    scene,
                    &mut sampler,
                    count,
                    points.name(),
                    file,
                    spots,
                    points.columns(),
                )
            {
                self.notices.say(Message::error(Notice::fault(fault)));
            }
        }
        self.elements = elements;
        self.touch();
    }
}

#[allow(clippy::too_many_arguments)]
fn install_element_spots(
    scene: &mut Scene,
    sampler: &mut Option<Sampler<'_>>,
    channels: usize,
    name: &str,
    file: &str,
    spots: Vec<Spot>,
    columns: &[(String, Vec<Cell>)],
) -> Result<(), Fault> {
    let set = scene.objects.attached(
        ObjectKind::Spots,
        name,
        file,
        IntensitySource::Sampled,
        &scene.dataset,
    );
    let Some(ids) = scene.objects.get(set).map(|held| held.id_source()) else {
        return Ok(());
    };
    let committed = ids.commit(spots.len());
    let mut intensities = Vec::with_capacity(spots.len() * channels);
    for spot in &spots {
        let radii = spot.radii();
        let radius = radii.iter().sum::<f32>() / radii.len() as f32;
        match sampler
            .as_mut()
            .map(|sampler| sampler.spot_at(0, spot.center(), radius.max(0.01)))
        {
            Some(Ok(sampled)) => intensities.extend(sampled.intensities),
            _ => intensities.extend(std::iter::repeat_n(None, channels)),
        }
    }
    let frame = ObjectFrame::Spots(Arc::new(SpotSet::new(
        0,
        committed.clone(),
        spots,
        IntensityTable::new(channels, intensities),
    )));
    if let Err(fault) = scene.objects.install(set, 0, frame) {
        scene.objects.remove(set);
        return Err(fault);
    }
    let row_ids: Vec<Option<ObjectId>> =
        (0..committed.len()).map(|row| committed.get(row)).collect();
    let mut held = Vec::new();
    for (column, values) in columns {
        let numbers = values
            .iter()
            .map(|cell| cell.number().unwrap_or(f64::NAN))
            .collect::<Vec<_>>();
        push_element_column(&mut held, name, column, numbers, &row_ids);
    }
    if !held.is_empty() {
        scene.set_external_columns(set, held);
    }
    Ok(())
}

fn push_element_column(
    held: &mut Vec<ExternalColumn>,
    element: &str,
    name: &str,
    values: Vec<f64>,
    row_ids: &[Option<ObjectId>],
) {
    let pairs = values
        .iter()
        .zip(row_ids.iter())
        .filter_map(|(value, id)| id.map(|id| (id, *value)))
        .filter(|(_, value)| value.is_finite())
        .collect::<Vec<_>>();
    if pairs.is_empty() {
        return;
    }
    let base = sanitize(&format!("ngff_{}_{}", element, name));
    let mut key = base.clone();
    let mut suffix = 2;
    while held.iter().any(|column| column.key() == key) {
        key = format!("{base}_{suffix}");
        suffix += 1;
    }
    held.push(ExternalColumn::new(
        name.to_string(),
        key,
        unit_of(name),
        pairs,
    ));
}

const GEOMETRY: [&str; 6] = [
    "x_micrometer",
    "y_micrometer",
    "z_micrometer",
    "len_x_micrometer",
    "len_y_micrometer",
    "len_z_micrometer",
];

impl Session {
    pub(super) fn import_tables(&mut self, file: &str) {
        let channels = self.channels.clone();
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        assert!(
            scene.drifts().is_empty() && !scene.registration().aligned(),
            "table geometry stands in the frame the volume starts in"
        );
        let count = scene.dataset.channels().len();
        let mut sampler = channels
            .as_deref()
            .map(|channels| Sampler::new(channels, scene.drifts().clone(), 0));
        let tables = std::mem::take(&mut self.tables);
        for table in tables.tables() {
            let Some(held) = spots_of(table) else {
                continue;
            };
            let set = scene.objects.attached(
                ObjectKind::Spots,
                &table.name,
                file,
                IntensitySource::Sampled,
                &scene.dataset,
            );
            let Some(ids) = scene.objects.get(set).map(|held| held.id_source()) else {
                continue;
            };
            let committed = ids.commit(held.len());
            let mut spots = Vec::with_capacity(held.len());
            let mut intensities = Vec::with_capacity(held.len() * count);
            for (center, sigma) in &held {
                spots.push(Spot::gaussian(*center, *sigma, 0.0));
                let radius = sigma
                    .iter()
                    .map(|value| value * RADIUS_PER_SIGMA)
                    .collect::<Vec<_>>();
                let radius = radius.iter().sum::<f32>() / radius.len() as f32;
                match sampler
                    .as_mut()
                    .map(|sampler| sampler.spot_at(0, *center, radius.max(0.01)))
                {
                    Some(Ok(sampled)) => intensities.extend(sampled.intensities),
                    _ => intensities.extend(std::iter::repeat_n(None, count)),
                }
            }
            let frame = ObjectFrame::Spots(Arc::new(SpotSet::new(
                0,
                committed.clone(),
                spots,
                IntensityTable::new(count, intensities),
            )));
            if let Err(fault) = scene.objects.install(set, 0, frame) {
                scene.objects.remove(set);
                self.notices.say(Message::error(Notice::fault(fault)));
                continue;
            }
            let row_ids: Vec<Option<ObjectId>> =
                (0..held.len()).map(|row| committed.get(row)).collect();
            let columns = table_columns(table, &row_ids, &GEOMETRY);
            if !columns.is_empty() {
                scene.set_external_columns(set, columns);
            }
        }
        self.tables = tables;
        self.touch();
    }

    pub(super) fn attach_feature_tables(
        &mut self,
        set: ObjectSetId,
        sources: &[u32],
        ids: &ObjectIds,
    ) {
        if sources.is_empty() {
            return;
        }
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        let label = object.provenance().label().map(str::to_string);
        let related = object.provenance().related().to_vec();
        if label.is_none() && related.is_empty() {
            return;
        }
        let mut merged = object.external_columns().to_vec();
        let mut touched = false;
        for table in self.tables.tables() {
            let annotated = label.as_deref().is_some_and(|label| {
                table.region_name.as_deref() == Some(label)
                    || table.region_path.as_deref() == Some(format!("labels/{label}").as_str())
            }) || related.iter().any(|path| binds_related(table, path));
            if !annotated {
                continue;
            }
            let Some(instances) = table.instance_values() else {
                continue;
            };
            let row_ids: Vec<Option<ObjectId>> = instances
                .iter()
                .map(|cell| {
                    instance_of(cell).and_then(|value| {
                        sources
                            .iter()
                            .position(|held| *held == value)
                            .and_then(|slot| ids.get(slot))
                    })
                })
                .collect();
            for column in table_columns(table, &row_ids, &[]) {
                match merged.iter_mut().find(|held| held.key() == column.key()) {
                    Some(held) => {
                        let mut values = held.values().to_vec();
                        values.extend_from_slice(column.values());
                        *held = ExternalColumn::new(
                            held.label().to_string(),
                            held.key().to_string(),
                            held.unit(),
                            values,
                        );
                    }
                    None => merged.push(column),
                }
                touched = true;
            }
        }
        if touched {
            scene.set_external_columns(set, merged);
        }
    }
}

fn binds_related(table: &Table, related: &str) -> bool {
    let plain = related
        .split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .collect::<Vec<_>>();
    if plain.is_empty() {
        return false;
    }
    let joined = plain.join("/");
    let path_match = table.region_path.as_deref().is_some_and(|region| {
        let region = region.trim_matches('/');
        joined == region
            || joined.ends_with(&format!("/{region}"))
            || region.ends_with(&format!("/{joined}"))
    });
    let last = plain[plain.len() - 1];
    let name_match = table
        .region_name
        .as_deref()
        .is_some_and(|name| name == last || name == stem(last))
        || table.region_path.as_deref().is_some_and(|region| {
            let tail = region
                .trim_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default();
            tail == last || stem(tail) == stem(last)
        });
    path_match || name_match
}

fn stem(segment: &str) -> &str {
    segment
        .strip_suffix(".ome.zarr")
        .or_else(|| segment.strip_suffix(".zarr"))
        .unwrap_or(segment)
}

fn spots_of(table: &Table) -> Option<Vec<([f32; 3], [f32; 3])>> {
    if let Some(held) = roi_spots(table) {
        return Some(held);
    }
    if table.region_name.is_none() && table.region_path.is_none() {
        return spatial_spots(table);
    }
    None
}

fn roi_spots(table: &Table) -> Option<Vec<([f32; 3], [f32; 3])>> {
    let mut columns = Vec::with_capacity(6);
    for name in GEOMETRY {
        columns.push(table.x_column(name)?);
    }
    let rows = columns[0].len();
    if rows == 0 {
        return None;
    }
    let mut held = Vec::with_capacity(rows);
    for row in 0..rows {
        let mut values = [0.0f64; 6];
        for (slot, column) in columns.iter().enumerate() {
            values[slot] = column[row];
        }
        if !values.iter().all(|value| value.is_finite())
            || values[3..].iter().any(|value| *value <= 0.0)
        {
            return None;
        }
        let center = [0, 1, 2].map(|axis| (values[axis] + 0.5 * values[axis + 3]) as f32);
        let sigma =
            [0, 1, 2].map(|axis| (0.5 * values[axis + 3] / f64::from(RADIUS_PER_SIGMA)) as f32);
        held.push((center, sigma));
    }
    Some(held)
}

fn spatial_spots(table: &Table) -> Option<Vec<([f32; 3], [f32; 3])>> {
    let (_, embed) = table.obsm.iter().find(|(name, _)| name == "spatial")?;
    let Embed::Matrix(Matrix::Dense { cols, values, .. }) = embed else {
        return None;
    };
    if *cols < 2 || *cols > 3 {
        return None;
    }
    let sigma = 1.0 / RADIUS_PER_SIGMA;
    let mut held = Vec::with_capacity(table.row_count());
    for row in 0..table.row_count() {
        let base = row * cols;
        let point = &values[base..base + cols];
        if !point.iter().all(|value| value.is_finite()) {
            return None;
        }
        held.push((
            [
                point[0] as f32,
                point[1] as f32,
                point.get(2).copied().unwrap_or(0.0) as f32,
            ],
            [sigma; 3],
        ));
    }
    (!held.is_empty()).then_some(held)
}

fn table_columns(
    table: &Table,
    row_ids: &[Option<ObjectId>],
    exclude_x: &[&str],
) -> Vec<ExternalColumn> {
    let mut held = Vec::new();
    if let Some(x) = &table.x {
        for (slot, cell) in table.var.index.iter().enumerate() {
            let Cell::Text(name) = cell else {
                continue;
            };
            if exclude_x.contains(&name.as_str()) {
                continue;
            }
            push_column(&mut held, table, name, x.column(slot), row_ids);
        }
    }
    for (name, values) in &table.obs.columns {
        if table.instance_key.as_deref() == Some(name.as_str())
            || table.region_key.as_deref() == Some(name.as_str())
        {
            continue;
        }
        let numbers = values
            .iter()
            .map(|cell| cell.number().unwrap_or(f64::NAN))
            .collect::<Vec<_>>();
        push_column(&mut held, table, name, numbers, row_ids);
    }
    held
}

fn push_column(
    held: &mut Vec<ExternalColumn>,
    table: &Table,
    name: &str,
    values: Vec<f64>,
    row_ids: &[Option<ObjectId>],
) {
    let pairs = values
        .iter()
        .zip(row_ids.iter())
        .filter_map(|(value, id)| id.map(|id| (id, *value)))
        .filter(|(_, value)| value.is_finite())
        .collect::<Vec<_>>();
    if pairs.is_empty() {
        return;
    }
    let base = sanitize(&format!("ngff_{}_{}", table.name, name));
    let mut key = base.clone();
    let mut suffix = 2;
    while held.iter().any(|column| column.key() == key) {
        key = format!("{base}_{suffix}");
        suffix += 1;
    }
    held.push(ExternalColumn::new(
        name.to_string(),
        key,
        unit_of(name),
        pairs,
    ));
}

fn sanitize(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect()
}

fn unit_of(name: &str) -> Unit {
    if name.contains("micrometer") {
        Unit::Micrometer
    } else if name.ends_with("_um3") || name.contains("volume") {
        Unit::CubicMicrometer
    } else if name.ends_with("_um2") || name.contains("area") {
        Unit::SquareMicrometer
    } else if name.ends_with("_um") {
        Unit::Micrometer
    } else {
        Unit::Count
    }
}

fn instance_of(cell: &Cell) -> Option<u32> {
    match cell {
        Cell::Number(value) => {
            if value.fract() == 0.0 && *value >= 0.0 && *value <= f64::from(u32::MAX) {
                Some(*value as u32)
            } else {
                None
            }
        }
        Cell::Text(text) => text.trim().parse::<u32>().ok(),
        Cell::Missing => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use arrow_array::{ArrayRef, BinaryArray, Float32Array, Float64Array, RecordBatch};
    use arrow_schema::{Field, Schema};
    use parquet::arrow::ArrowWriter;
    use parquet::file::metadata::KeyValue;
    use parquet::file::properties::WriterProperties;
    use zarrs::array::data_type::{float32, int64, string, uint8};
    use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
    use zarrs::filesystem::FilesystemStore;
    use zarrs::group::GroupBuilder;
    use zarrs::storage::ReadableWritableStorageTraits;

    use super::super::Session;
    use crate::Command;

    type Store = Arc<dyn ReadableWritableStorageTraits>;

    fn group(store: &Store, path: &str, attributes: serde_json::Value) {
        let mut builder = GroupBuilder::new();
        if let serde_json::Value::Object(object) = attributes {
            builder.attributes(object);
        }
        builder
            .build(store.clone(), path)
            .expect("the fixture group builds")
            .store_metadata()
            .expect("the fixture group metadata writes");
    }

    fn fill<T: zarrs::array::Element>(
        store: &Store,
        path: &str,
        shape: &[u64],
        dtype: zarrs::array::DataType,
        fill: FillValue,
        values: &[T],
    ) {
        let array = ArrayBuilder::new(shape.to_vec(), shape.to_vec(), dtype, fill)
            .build(store.clone(), path)
            .expect("the fixture array builds");
        array.store_metadata().expect("the array metadata writes");
        let ranges: Vec<_> = shape.iter().map(|extent| 0..*extent).collect();
        array
            .store_array_subset(&ArraySubset::new_with_ranges(&ranges), values)
            .expect("the values write");
    }

    fn fixture() -> PathBuf {
        let root = std::env::temp_dir()
            .join(format!("grana-session-tables-{}", std::process::id()))
            .join("image.ome.zarr");
        let _ = std::fs::remove_dir_all(root.parent().expect("the fixture has a parent"));
        std::fs::create_dir_all(&root).expect("the fixture directory is created");
        let store: Store = Arc::new(FilesystemStore::new(&root).expect("the fixture store opens"));
        group(
            &store,
            "/",
            serde_json::json!({
                "multiscales": [{
                    "version": "0.4",
                    "name": "fixture",
                    "axes": [
                        { "name": "c", "type": "channel" },
                        { "name": "z", "type": "space", "unit": "micrometer" },
                        { "name": "y", "type": "space", "unit": "micrometer" },
                        { "name": "x", "type": "space", "unit": "micrometer" },
                    ],
                    "datasets": [{
                        "path": "0",
                        "coordinateTransformations": [
                            { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0] }
                        ],
                    }],
                }],
                "omero": { "channels": [{ "label": "mask" }] },
            }),
        );
        fill::<u8>(
            &store,
            "/0",
            &[1, 4, 16, 16],
            uint8(),
            FillValue::from(0u8),
            &[10u8; 4 * 16 * 16],
        );
        group(&store, "/tables", serde_json::json!({ "tables": ["rois"] }));
        group(
            &store,
            "/tables/rois",
            serde_json::json!({
                "encoding-type": "anndata",
                "encoding-version": "0.1.0",
                "type": "roi_table",
            }),
        );
        group(
            &store,
            "/tables/rois/obs",
            serde_json::json!({
                "_index": "_index",
                "column-order": [],
                "encoding-type": "dataframe",
                "encoding-version": "0.2.0",
            }),
        );
        fill::<i64>(
            &store,
            "/tables/rois/obs/_index",
            &[2],
            int64(),
            FillValue::from(0i64),
            &[0, 1],
        );
        group(
            &store,
            "/tables/rois/var",
            serde_json::json!({
                "_index": "_index",
                "column-order": [],
                "encoding-type": "dataframe",
                "encoding-version": "0.2.0",
            }),
        );
        fill::<String>(
            &store,
            "/tables/rois/var/_index",
            &[7],
            string(),
            FillValue::from(String::new()),
            &[
                "x_micrometer".to_string(),
                "y_micrometer".to_string(),
                "z_micrometer".to_string(),
                "len_x_micrometer".to_string(),
                "len_y_micrometer".to_string(),
                "len_z_micrometer".to_string(),
                "score".to_string(),
            ],
        );
        fill::<f32>(
            &store,
            "/tables/rois/X",
            &[2, 7],
            float32(),
            FillValue::from(0.0f32),
            &[
                1.0, 2.0, 0.0, 4.0, 4.0, 2.0, 10.0, 5.0, 6.0, 0.0, 4.0, 4.0, 2.0, 20.0,
            ],
        );
        root
    }

    fn write_parquet(
        path: &std::path::Path,
        columns: Vec<(&str, ArrayRef)>,
        metadata: Vec<(String, String)>,
    ) {
        std::fs::create_dir_all(path.parent().expect("the parquet file has a parent"))
            .expect("the parquet directory creates");
        let fields = columns
            .iter()
            .map(|(name, values)| Field::new(*name, values.data_type().clone(), true))
            .collect::<Vec<_>>();
        let schema = Arc::new(Schema::new(fields));
        let properties = if metadata.is_empty() {
            WriterProperties::builder().build()
        } else {
            WriterProperties::builder()
                .set_key_value_metadata(Some(
                    metadata
                        .into_iter()
                        .map(|(key, value)| KeyValue::new(key, value))
                        .collect(),
                ))
                .build()
        };
        let file = std::fs::File::create(path).expect("the parquet file creates");
        let mut writer = ArrowWriter::try_new(file, schema.clone(), Some(properties))
            .expect("the parquet writer starts");
        let arrays = columns.into_iter().map(|(_, values)| values).collect();
        let batch = RecordBatch::try_new(schema, arrays).expect("the batch builds");
        writer.write(&batch).expect("the batch writes");
        writer.close().expect("the parquet file closes");
    }

    fn point_wkb(x: f64, y: f64) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.push(1);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&x.to_le_bytes());
        bytes.extend_from_slice(&y.to_le_bytes());
        bytes
    }

    fn polygon_wkb(ring: &[(f64, f64)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.push(1);
        bytes.extend_from_slice(&3u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&(ring.len() as u32).to_le_bytes());
        for (x, y) in ring {
            bytes.extend_from_slice(&x.to_le_bytes());
            bytes.extend_from_slice(&y.to_le_bytes());
        }
        bytes
    }

    fn spatial_fixture() -> PathBuf {
        let root = fixture();
        let store: Store = Arc::new(FilesystemStore::new(&root).expect("the fixture store opens"));
        group(&store, "/shapes", serde_json::json!({}));
        group(
            &store,
            "/shapes/circles",
            serde_json::json!({
                "encoding-type": "ngff:shapes",
                "axes": ["x", "y"],
                "coordinateTransformations": [{ "type": "identity" }],
            }),
        );
        let points = [point_wkb(1.0, 2.0), point_wkb(5.0, 6.0)];
        write_parquet(
            &root.join("shapes/circles/shapes.parquet"),
            vec![
                (
                    "geometry",
                    Arc::new(BinaryArray::from(vec![
                        points[0].as_slice(),
                        points[1].as_slice(),
                    ])) as ArrayRef,
                ),
                (
                    "radius",
                    Arc::new(Float64Array::from(vec![0.5, 1.0])) as ArrayRef,
                ),
                (
                    "score",
                    Arc::new(Float32Array::from(vec![10.0, 20.0])) as ArrayRef,
                ),
            ],
            vec![(
                "geo".to_string(),
                serde_json::json!({
                    "version": "1.0.0",
                    "primary_column": "geometry",
                    "columns": { "geometry": { "encoding": "WKB" } },
                })
                .to_string(),
            )],
        );
        group(
            &store,
            "/shapes/outlines",
            serde_json::json!({
                "encoding-type": "ngff:shapes",
                "axes": ["x", "y"],
                "coordinateTransformations": [{ "type": "identity" }],
            }),
        );
        let outline = polygon_wkb(&[(1.0, 1.0), (3.0, 1.0), (3.0, 3.0), (1.0, 3.0)]);
        write_parquet(
            &root.join("shapes/outlines/shapes.parquet"),
            vec![(
                "geometry",
                Arc::new(BinaryArray::from(vec![outline.as_slice()])) as ArrayRef,
            )],
            vec![(
                "geo".to_string(),
                serde_json::json!({
                    "version": "1.0.0",
                    "primary_column": "geometry",
                    "columns": { "geometry": { "encoding": "WKB" } },
                })
                .to_string(),
            )],
        );
        group(&store, "/points", serde_json::json!({}));
        group(
            &store,
            "/points/transcripts",
            serde_json::json!({
                "encoding-type": "ngff:points",
                "axes": ["x", "y"],
                "coordinateTransformations": [{ "type": "identity" }],
                "spatialdata_attrs": { "version": "0.2", "feature_key": "gene" },
            }),
        );
        write_parquet(
            &root.join("points/transcripts/points.parquet/part.0.parquet"),
            vec![
                (
                    "x",
                    Arc::new(Float64Array::from(vec![2.0, 3.0])) as ArrayRef,
                ),
                (
                    "y",
                    Arc::new(Float64Array::from(vec![4.0, 5.0])) as ArrayRef,
                ),
                (
                    "score",
                    Arc::new(Float32Array::from(vec![1.0, 2.0])) as ArrayRef,
                ),
            ],
            Vec::new(),
        );
        root
    }

    #[test]
    fn shapes_and_points_import_as_spot_objects() {
        crate::test_ledger();
        let path = spatial_fixture();
        let mut session = Session::new();
        session.execute(Command::OpenPath(path.clone()));
        until(
            &mut session,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the spatial fixture dataset",
        );
        assert!(!session.dirty(), "the imported elements start clean");
        let scene = session.scene().expect("the fixture opens");
        let frame = |name: &str| {
            let set = scene
                .objects
                .iter()
                .find(|held| held.name() == name)
                .unwrap_or_else(|| panic!("the element `{name}` imports as an object set"));
            let frame = set
                .frame_shared(0)
                .expect("the element frame reads")
                .expect("frame zero holds the element spots");
            let grana_scene::ObjectFrame::Spots(spots) = frame.as_ref() else {
                panic!("the element `{name}` imports as spots");
            };
            spots.clone()
        };
        let circles = frame("circles");
        assert_eq!(circles.len(), 2);
        assert_eq!(circles.spots()[0].center(), [1.0, 2.0, 0.0]);
        assert!(
            (circles.spots()[0].radii()[0] - 0.5).abs() < 1.0e-5,
            "the circle radius lands on the spot"
        );
        let outlines = frame("outlines");
        let centroid = outlines.spots()[0].center();
        assert!((centroid[0] - 2.0).abs() < 1.0e-5);
        assert!((centroid[1] - 2.0).abs() < 1.0e-5);
        assert!(
            (outlines.spots()[0].radii()[0] - (4.0f32 / std::f32::consts::PI).sqrt()).abs()
                < 1.0e-4
        );
        let transcripts = frame("transcripts");
        assert_eq!(transcripts.len(), 2);
        assert_eq!(transcripts.spots()[0].center(), [2.0, 4.0, 0.0]);
        assert_eq!(transcripts.spots()[1].center(), [3.0, 5.0, 0.0]);
        let set = scene
            .objects
            .iter()
            .find(|held| held.name() == "circles")
            .expect("the circles set stays");
        let column = set
            .external_columns()
            .iter()
            .find(|held| held.key() == "ngff_circles_score")
            .expect("the shape score column attaches");
        assert_eq!(
            column.value(circles.ids().get(0).expect("the first id")),
            Some(10.0)
        );
        assert_eq!(
            column.value(circles.ids().get(1).expect("the second id")),
            Some(20.0)
        );
        let _ = std::fs::remove_dir_all(path.parent().expect("the fixture has a parent"));
    }

    fn tracking_fixture() -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir()
            .join(format!("grana-session-tracks-{}", std::process::id()))
            .join("image.ome.zarr");
        let _ = std::fs::remove_dir_all(root.parent().expect("the fixture has a parent"));
        std::fs::create_dir_all(&root).expect("the fixture directory is created");
        let store: Store = Arc::new(FilesystemStore::new(&root).expect("the fixture store opens"));
        group(
            &store,
            "/",
            serde_json::json!({
                "multiscales": [{
                    "version": "0.4",
                    "name": "fixture",
                    "axes": [
                        { "name": "t", "type": "time" },
                        { "name": "c", "type": "channel" },
                        { "name": "z", "type": "space", "unit": "micrometer" },
                        { "name": "y", "type": "space", "unit": "micrometer" },
                        { "name": "x", "type": "space", "unit": "micrometer" },
                    ],
                    "datasets": [{
                        "path": "0",
                        "coordinateTransformations": [
                            { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0, 1.0] }
                        ],
                    }],
                }],
                "omero": { "channels": [{ "label": "signal" }] },
            }),
        );
        fill::<u8>(
            &store,
            "/0",
            &[2, 1, 4, 16, 16],
            uint8(),
            FillValue::from(0u8),
            &[10u8; 2 * 4 * 16 * 16],
        );
        group(
            &store,
            "/labels",
            serde_json::json!({ "labels": ["nuclei"] }),
        );
        group(
            &store,
            "/labels/nuclei",
            serde_json::json!({
                "image-label": { "version": "0.4" },
                "multiscales": [{
                    "axes": [
                        { "name": "z", "type": "space", "unit": "micrometer" },
                        { "name": "y", "type": "space", "unit": "micrometer" },
                        { "name": "x", "type": "space", "unit": "micrometer" },
                    ],
                    "datasets": [{
                        "path": "0",
                        "coordinateTransformations": [
                            { "type": "scale", "scale": [1.0, 1.0, 1.0] }
                        ],
                    }],
                }],
            }),
        );
        fill::<u8>(
            &store,
            "/labels/nuclei/0",
            &[4, 16, 16],
            uint8(),
            FillValue::from(0u8),
            &[0u8; 4 * 16 * 16],
        );
        group(
            &store,
            "/tables",
            serde_json::json!({ "tables": ["nuclei_features"] }),
        );
        group(
            &store,
            "/tables/nuclei_features",
            serde_json::json!({
                "encoding-type": "anndata",
                "encoding-version": "0.1.0",
                "type": "feature_table",
                "region": { "path": "../labels/nuclei" },
                "instance_key": "label",
            }),
        );
        group(
            &store,
            "/tables/nuclei_features/obs",
            serde_json::json!({
                "_index": "_index",
                "column-order": ["label", "score"],
                "encoding-type": "dataframe",
                "encoding-version": "0.2.0",
            }),
        );
        fill::<i64>(
            &store,
            "/tables/nuclei_features/obs/_index",
            &[3],
            int64(),
            FillValue::from(0i64),
            &[0, 1, 2],
        );
        fill::<i64>(
            &store,
            "/tables/nuclei_features/obs/label",
            &[3],
            int64(),
            FillValue::from(0i64),
            &[101, 102, 103],
        );
        fill::<f32>(
            &store,
            "/tables/nuclei_features/obs/score",
            &[3],
            float32(),
            FillValue::from(0.0f32),
            &[10.0, 99.0, 30.0],
        );
        group(
            &store,
            "/tables/nuclei_features/var",
            serde_json::json!({
                "_index": "_index",
                "column-order": [],
                "encoding-type": "dataframe",
                "encoding-version": "0.2.0",
            }),
        );
        fill::<String>(
            &store,
            "/tables/nuclei_features/var/_index",
            &[1],
            string(),
            FillValue::from(String::new()),
            &["unused".to_string()],
        );
        fill::<f32>(
            &store,
            "/tables/nuclei_features/X",
            &[3, 1],
            float32(),
            FillValue::from(0.0f32),
            &[0.0, 0.0, 0.0],
        );
        let geff_path = root
            .parent()
            .expect("the fixture has a parent")
            .join("tracks.geff");
        let lineage = grana_interop::Lineage::new(
            vec![
                grana_interop::Detection::new(0, 0, [2.0, 2.0, 2.0], [1.0; 3], 0.0),
                grana_interop::Detection::new(1, 0, [8.0, 8.0, 8.0], [1.0; 3], 0.0),
                grana_interop::Detection::new(2, 1, [3.0, 2.0, 2.0], [1.0; 3], 0.0),
            ],
            vec![grana_interop::Edge::new(0, 2)],
        )
        .expect("the lineage builds");
        let objects = grana_interop::Objects::new(
            grana_interop::Kind::Points,
            vec![grana_interop::Shape::Point; 3],
            vec![101, 102, 103],
            None,
            vec![grana_interop::Related::new(
                "labels",
                "../labels/nuclei",
                Some("seg_id"),
            )],
        );
        grana_interop::geff::write_objects(
            &geff_path,
            &lineage,
            &grana_interop::geff::Axes::new([1.0, 1.0, 1.0], 1.0),
            &objects,
        )
        .expect("the graph writes");
        (root, geff_path)
    }

    fn until(session: &mut Session, done: impl Fn(&Session) -> bool, what: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !done(session) {
            assert!(
                std::time::Instant::now() < deadline,
                "the session never reached {what}"
            );
            session.poll();
            session.sync_measure();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        session.poll();
        session.sync_measure();
    }

    #[test]
    fn an_roi_table_imports_as_spots_with_its_score_column() {
        crate::test_ledger();
        let path = fixture();
        let mut session = Session::new();
        session.execute(Command::OpenPath(path.clone()));
        until(
            &mut session,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the table fixture dataset",
        );
        let scene = session.scene().expect("the fixture opens");
        let set = scene
            .objects
            .iter()
            .find(|held| held.name() == "rois")
            .map(|held| held.id())
            .expect("the roi table imports as a spot set");
        let object = scene.objects.get(set).expect("the roi set stays");
        let frame = object
            .frame_shared(0)
            .expect("the roi frame reads")
            .expect("frame zero holds the roi spots");
        let grana_scene::ObjectFrame::Spots(spots) = frame.as_ref() else {
            panic!("the roi table imports as spots");
        };
        assert_eq!(spots.len(), 2);
        assert_eq!(spots.spots()[0].center(), [3.0, 4.0, 1.0]);
        assert_eq!(spots.spots()[1].center(), [7.0, 8.0, 1.0]);
        let column = object
            .external_columns()
            .iter()
            .find(|held| held.key() == "ngff_rois_score")
            .expect("the score column attaches");
        assert_eq!(
            column.value(spots.ids().get(0).expect("the first id")),
            Some(10.0)
        );
        assert_eq!(
            column.value(spots.ids().get(1).expect("the second id")),
            Some(20.0)
        );
        session.execute(Command::SetMeasureSet(Some(set)));
        until(
            &mut session,
            |session| {
                session
                    .measure()
                    .table()
                    .is_some_and(|table| table.column("ngff_rois_score").is_some())
            },
            "a measure table holding the score column",
        );
        let table = session.measure().table().expect("the measure table builds");
        let values = table.materialize(
            table
                .column("ngff_rois_score")
                .expect("the score column measures"),
        );
        assert_eq!(values[0].present(), Some(10.0));
        assert_eq!(values[1].present(), Some(20.0));
        let _ = std::fs::remove_dir_all(path.parent().expect("the fixture has a parent"));
    }

    #[test]
    fn a_feature_table_attaches_to_an_imported_track_set_through_its_segmentation() {
        crate::test_ledger();
        let (path, geff_path) = tracking_fixture();
        let mut session = Session::new();
        session.execute(Command::OpenPath(path.clone()));
        until(
            &mut session,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the tracking fixture dataset",
        );
        assert!(session.import_tracks(&geff_path), "the track graph imports");
        let key = "ngff_nuclei_features_score";
        let geff_label = geff_path
            .to_str()
            .expect("the fixture path is utf8")
            .to_string();
        until(
            &mut session,
            |session| {
                session
                    .scene()
                    .and_then(|scene| {
                        scene
                            .objects
                            .iter()
                            .find(|held| held.provenance().file() == Some(geff_label.as_str()))
                    })
                    .is_some_and(|held| {
                        held.external_columns()
                            .iter()
                            .any(|column| column.key() == key)
                    })
            },
            "the feature column attaching to the track set",
        );
        let scene = session.scene().expect("the fixture opens");
        let set = scene
            .objects
            .iter()
            .find(|held| held.provenance().file() == Some(geff_label.as_str()))
            .map(|held| held.id())
            .expect("the track set imports");
        let object = scene.objects.get(set).expect("the track set stays");
        assert_eq!(
            object.provenance().related(),
            ["../labels/nuclei".to_string()].as_slice()
        );
        let column = object
            .external_columns()
            .iter()
            .find(|held| held.key() == key)
            .expect("the feature column attaches");
        let frame = object
            .frame_shared(0)
            .expect("the track frame reads")
            .expect("frame zero holds the first detections");
        let grana_scene::ObjectFrame::Spots(spots) = frame.as_ref() else {
            panic!("the track graph imports as spots");
        };
        assert_eq!(spots.sources(), [101, 102]);
        assert_eq!(
            column.value(spots.ids().get(0).expect("the first id")),
            Some(10.0)
        );
        assert_eq!(
            column.value(spots.ids().get(1).expect("the second id")),
            Some(99.0)
        );
        session.execute(Command::SetMeasureSet(Some(set)));
        session.execute(Command::SetMeasureGroup(grana_measure::Group::Track));
        until(
            &mut session,
            |session| {
                session
                    .measure()
                    .table()
                    .is_some_and(|table| table.column(key).is_some())
            },
            "a track measure table holding the feature column",
        );
        let table = session.measure().table().expect("the measure table builds");
        let values = table.materialize(table.column(key).expect("the feature column measures"));
        let mut present = values
            .iter()
            .filter_map(|value| value.present())
            .collect::<Vec<_>>();
        present.sort_by(|left, right| left.partial_cmp(right).expect("features are ordered"));
        assert_eq!(
            present,
            [20.0, 99.0],
            "track features aggregate their detections"
        );
        let _ = std::fs::remove_dir_all(path.parent().expect("the fixture has a parent"));
    }
}
