use grana_image::{Cell, Embed, Matrix, PolygonShape, ShapeRef, Table, Tables};
use grana_measure::Unit;
use grana_object::{IntensityTable, ObjectId, ObjectIds, Polygon, RADIUS_PER_SIGMA, Spot, SpotSet};
use grana_scene::{ExternalColumn, IntensitySource, ObjectKind};

use super::intensity::Sampler;
use super::*;

impl Session {
    pub(super) fn import_elements(&mut self, file: &str) {
        let channels = self.channels.clone();
        let tables = std::mem::take(&mut self.tables);
        let Some(scene) = self.document.scene.as_mut() else {
            self.tables = tables;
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
        let center = scene.dataset.pyramid().placement();
        for shapes in elements.shapes() {
            match shapes_to_spots(shapes, center) {
                Ok((spots, polygons)) => {
                    if !spots.is_empty()
                        && let Err(fault) = install_element_spots(
                            scene,
                            &mut sampler,
                            count,
                            shapes.name(),
                            file,
                            spots,
                            polygons,
                            shapes.row_ids(),
                            shapes.columns(),
                            &tables,
                        )
                    {
                        self.notices.say(Message::error(Notice::fault(fault)));
                    }
                }
                Err(fault) => self.notices.say(Message::error(Notice::fault(fault))),
            }
        }
        for points in elements.points() {
            let spots = points
                .positions()
                .iter()
                .map(|position| {
                    Spot::new(
                        [
                            position[0] as f32 - center[0],
                            position[1] as f32 - center[1],
                            position[2] as f32 - center[2],
                        ],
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
                    Vec::new(),
                    points.row_ids(),
                    points.columns(),
                    &tables,
                )
            {
                self.notices.say(Message::error(Notice::fault(fault)));
            }
        }
        self.elements = elements;
        self.tables = tables;
        self.touch();
    }
}

fn convert_polygon(polygon: &PolygonShape, center: [f32; 3]) -> Result<Polygon, Fault> {
    let mut parts = Vec::with_capacity(polygon.parts().len());
    for rings in polygon.parts() {
        let mut held_rings = Vec::with_capacity(rings.len());
        for ring in rings {
            let mut held_ring = Vec::with_capacity(ring.len());
            for point in ring {
                let x = point[0] as f32 - center[0];
                let y = point[1] as f32 - center[1];
                if !x.is_finite() || !y.is_finite() {
                    return Err(Fault::external(
                        "a polygon coordinate lies outside the float range".to_string(),
                    ));
                }
                held_ring.push([x, y]);
            }
            held_rings.push(held_ring);
        }
        parts.push(held_rings);
    }
    Ok(Polygon::new(parts))
}

fn polygon_radius(polygon: &Polygon) -> f64 {
    let centroid = polygon.centroid();
    polygon
        .parts()
        .iter()
        .flatten()
        .flatten()
        .map(|point| {
            let dx = f64::from(point[0]) - centroid[0];
            let dy = f64::from(point[1]) - centroid[1];
            (dx * dx + dy * dy).sqrt()
        })
        .fold(0.0f64, f64::max)
}

fn shapes_to_spots(
    shapes: &grana_image::Shapes,
    center: [f32; 3],
) -> Result<(Vec<Spot>, Vec<Option<Polygon>>), Fault> {
    let mut spots = Vec::with_capacity(shapes.len());
    let mut polygons = Vec::with_capacity(shapes.len());
    for index in 0..shapes.len() {
        match shapes.shape(index) {
            ShapeRef::Circle { center: at, radii } => {
                let sigma = [
                    (radii[0] / f64::from(RADIUS_PER_SIGMA)) as f32,
                    (radii[1] / f64::from(RADIUS_PER_SIGMA)) as f32,
                    (((radii[0] + radii[1]) * 0.5) / f64::from(RADIUS_PER_SIGMA)) as f32,
                ];
                spots.push(Spot::gaussian(
                    [
                        at[0] as f32 - center[0],
                        at[1] as f32 - center[1],
                        -center[2],
                    ],
                    sigma,
                    0.0,
                ));
                polygons.push(None);
            }
            ShapeRef::Polygon {
                polygon, centroid, ..
            } => {
                let converted = convert_polygon(polygon, center)?;
                let radius = polygon_radius(&converted);
                if !radius.is_finite() || radius <= 0.0 {
                    return Err(Fault::external(
                        "a polygon does not enclose a positive radius".to_string(),
                    ));
                }
                spots.push(Spot::new(
                    [
                        centroid[0] as f32 - center[0],
                        centroid[1] as f32 - center[1],
                        -center[2],
                    ],
                    radius as f32,
                    0.0,
                ));
                polygons.push(Some(converted));
            }
        }
    }
    Ok((spots, polygons))
}

#[allow(clippy::too_many_arguments)]
fn install_element_spots(
    scene: &mut Scene,
    sampler: &mut Option<Sampler<'_>>,
    channels: usize,
    name: &str,
    file: &str,
    spots: Vec<Spot>,
    polygons: Vec<Option<Polygon>>,
    row_ids: &[Cell],
    columns: &[(String, Vec<Cell>)],
    tables: &Tables,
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
    let frame = ObjectFrame::Spots(Arc::new(
        SpotSet::new(
            0,
            committed.clone(),
            spots,
            IntensityTable::new(channels, intensities),
        )
        .with_polygons(polygons),
    ));
    if let Err(fault) = scene.objects.install(set, 0, frame) {
        scene.objects.remove(set);
        return Err(fault);
    }
    let object_ids: Vec<Option<ObjectId>> =
        (0..committed.len()).map(|row| committed.get(row)).collect();
    let mut held = Vec::new();
    for (column, values) in columns {
        push_cells_column(&mut held, name, column, values, &object_ids);
    }
    bind_tables_to_element(&mut held, tables, name, row_ids, &object_ids)?;
    if !held.is_empty() {
        scene.set_external_columns(set, held);
    }
    Ok(())
}

fn instance_key(cell: &Cell) -> Option<String> {
    match cell {
        Cell::Missing => None,
        Cell::Text(text) => Some(format!("t:{text}")),
        Cell::Number(value) if value.is_finite() && value.fract() == 0.0 => {
            Some(format!("n:{}", *value as i128))
        }
        Cell::Number(value) if value.is_finite() => Some(format!("n:{value}")),
        Cell::Number(_) => None,
    }
}

fn path_name(path: &str) -> &str {
    let tail = path.trim_matches('/').rsplit('/').next().unwrap_or(path);
    tail.strip_suffix(".ome.zarr")
        .or_else(|| tail.strip_suffix(".zarr"))
        .unwrap_or(tail)
}

fn table_names_element(table: &Table, name: &str) -> bool {
    table.region_names.iter().any(|held| held == name)
        || table
            .region_paths
            .iter()
            .any(|path| path_name(path) == name)
}

fn region_cell_matches(cell: &Cell, name: &str) -> bool {
    match cell {
        Cell::Text(text) => text == name || path_name(text) == name,
        _ => false,
    }
}

fn bind_tables_to_element(
    held: &mut Vec<ExternalColumn>,
    tables: &Tables,
    element: &str,
    row_ids: &[Cell],
    object_ids: &[Option<ObjectId>],
) -> Result<(), Fault> {
    assert_eq!(
        row_ids.len(),
        object_ids.len(),
        "every element row carries one object id"
    );
    let mut index: HashMap<String, Option<usize>> = HashMap::new();
    for (row, cell) in row_ids.iter().enumerate() {
        let Some(key) = instance_key(cell) else {
            continue;
        };
        index
            .entry(key)
            .and_modify(|slot| *slot = None)
            .or_insert(Some(row));
    }
    for table in tables.tables() {
        if !table_names_element(table, element) {
            continue;
        }
        let Some(instances) = table.instance_column() else {
            continue;
        };
        let regions = table.region_values();
        if table.region_key.is_some() && regions.is_none() {
            continue;
        }
        let mut table_rows = vec![None; instances.len()];
        let mut repeated = false;
        for (row, instance) in instances.iter().enumerate() {
            if let Some(regions) = regions
                && !region_cell_matches(&regions[row], element)
            {
                continue;
            }
            let Some(key) = instance_key(instance) else {
                continue;
            };
            if let Some(slot) = index.get(&key) {
                match slot {
                    Some(element_row) => table_rows[row] = object_ids[*element_row],
                    None => repeated = true,
                }
            }
        }
        if repeated {
            return Err(Fault::external(format!(
                "the table `{}` annotates `{element}` through repeated row identifiers",
                table.name
            )));
        }
        push_table_columns(held, table, &table_rows, &[]);
    }
    Ok(())
}

fn cell_label(cell: &Cell) -> Option<String> {
    match cell {
        Cell::Text(text) => Some(text.clone()),
        Cell::Number(value) if value.is_finite() => Some(format!("{value}")),
        Cell::Number(_) | Cell::Missing => None,
    }
}

fn unique_column_key(held: &[ExternalColumn], prefix: &str, name: &str) -> String {
    let base = sanitize(&format!("ngff_{prefix}_{name}"));
    let mut key = base.clone();
    let mut suffix = 2;
    while held.iter().any(|column| column.key() == key) {
        key = format!("{base}_{suffix}");
        suffix += 1;
    }
    key
}

fn push_cells_column(
    held: &mut Vec<ExternalColumn>,
    prefix: &str,
    name: &str,
    cells: &[Cell],
    row_ids: &[Option<ObjectId>],
) {
    if cells.iter().any(|cell| matches!(cell, Cell::Text(_))) {
        let categories = cells
            .iter()
            .filter_map(cell_label)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let codes = cells
            .iter()
            .zip(row_ids)
            .filter_map(|(cell, id)| {
                let label = cell_label(cell)?;
                let code = categories.binary_search(&label).ok()? as u32;
                Some(((*id)?, code))
            })
            .collect::<Vec<_>>();
        if codes.is_empty() {
            return;
        }
        let key = unique_column_key(held, prefix, name);
        held.push(ExternalColumn::categorical(
            name.to_string(),
            key,
            categories,
            codes,
        ));
        return;
    }
    let values = cells
        .iter()
        .map(|cell| cell.number().unwrap_or(f64::NAN))
        .collect::<Vec<_>>();
    push_column(held, prefix, name, values, row_ids);
}

fn push_column(
    held: &mut Vec<ExternalColumn>,
    prefix: &str,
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
    let key = unique_column_key(held, prefix, name);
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
        let box_center = bounds_center(scene);
        let placement = scene.dataset.pyramid().placement();
        for table in tables.tables() {
            let Some(Proxy {
                spots: held,
                box_proxy,
            }) = spots_of(table, box_center, placement)
            else {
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
            if box_proxy && let Some(installed) = scene.objects.get_mut(set) {
                installed.set_visible(false);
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
        let candidates = label
            .iter()
            .cloned()
            .chain(related.iter().flat_map(|path| related_names(path)))
            .collect::<Vec<_>>();
        for table in self.tables.tables() {
            let annotated = label
                .as_deref()
                .is_some_and(|label| table_names_element(table, label))
                || related.iter().any(|path| binds_related(table, path));
            if !annotated {
                continue;
            }
            let Some(instances) = table.instance_column() else {
                continue;
            };
            let regions = table.region_values();
            if table.region_key.is_some() && regions.is_none() {
                continue;
            }
            let row_ids: Vec<Option<ObjectId>> = instances
                .iter()
                .enumerate()
                .map(|(row, cell)| {
                    if let Some(regions) = regions
                        && !candidates
                            .iter()
                            .any(|name| region_cell_matches(&regions[row], name))
                    {
                        return None;
                    }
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
                    Some(held) => *held = held.merged(&column),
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

fn related_names(related: &str) -> Vec<String> {
    let plain = related
        .split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .collect::<Vec<_>>();
    if plain.is_empty() {
        return Vec::new();
    }
    let last = plain[plain.len() - 1];
    let mut names = vec![last.to_string()];
    let stemmed = stem(last);
    if stemmed != last {
        names.push(stemmed.to_string());
    }
    names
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
    let path_match = table.region_paths.iter().any(|region| {
        let region = region.trim_matches('/');
        joined == region
            || joined.ends_with(&format!("/{region}"))
            || region.ends_with(&format!("/{joined}"))
    });
    let last = plain[plain.len() - 1];
    let name_match = table
        .region_names
        .iter()
        .any(|name| name == last || name == stem(last))
        || table.region_paths.iter().any(|region| {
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

fn bounds_center(scene: &Scene) -> [f32; 3] {
    let pyramid = scene.dataset.pyramid();
    let placement = pyramid.placement();
    let basis = pyramid.level(0).basis();
    let columns = [0, 1, 2].map(|axis| basis.column(axis));
    std::array::from_fn(|component| {
        placement[component] + 0.5 * columns.iter().map(|column| column[component]).sum::<f32>()
    })
}

fn shift_center(center: [f32; 3], offset: [f32; 3]) -> [f32; 3] {
    [
        center[0] - offset[0],
        center[1] - offset[1],
        center[2] - offset[2],
    ]
}

struct Proxy {
    spots: Vec<([f32; 3], [f32; 3])>,
    box_proxy: bool,
}

fn spots_of(table: &Table, box_offset: [f32; 3], point_offset: [f32; 3]) -> Option<Proxy> {
    if let Some(held) = roi_spots(table) {
        let spots = held
            .into_iter()
            .map(|(center, sigma)| (shift_center(center, box_offset), sigma))
            .collect();
        return Some(Proxy {
            spots,
            box_proxy: true,
        });
    }
    if !table.annotates() {
        let held = spatial_spots(table)?;
        let spots = held
            .into_iter()
            .map(|(center, sigma)| (shift_center(center, point_offset), sigma))
            .collect();
        return Some(Proxy {
            spots,
            box_proxy: false,
        });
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
    push_table_columns(&mut held, table, row_ids, exclude_x);
    held
}

fn push_table_columns(
    held: &mut Vec<ExternalColumn>,
    table: &Table,
    row_ids: &[Option<ObjectId>],
    exclude_x: &[&str],
) {
    if let Some(x) = &table.x {
        for (slot, cell) in table.var.index.iter().enumerate() {
            let Cell::Text(name) = cell else {
                continue;
            };
            if exclude_x.contains(&name.as_str()) {
                continue;
            }
            push_column(held, &table.name, name, x.column(slot), row_ids);
        }
    }
    for (name, values) in &table.obs.columns {
        if table.instance_key.as_deref() == Some(name.as_str())
            || table.region_key.as_deref() == Some(name.as_str())
        {
            continue;
        }
        push_cells_column(held, &table.name, name, values, row_ids);
    }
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

    use arrow_array::{ArrayRef, BinaryArray, Float32Array, Float64Array, Int64Array, RecordBatch};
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
        group(
            &store,
            "/tables",
            serde_json::json!({ "tables": ["rois", "first", "second"] }),
        );
        for (name, region, instances, scores) in [
            ("first", "circles", [10i64, 11], [100.0f32, 200.0f32]),
            ("second", "transcripts", [0i64, 1], [300.0f32, 400.0f32]),
        ] {
            let table = format!("/tables/{name}");
            group(
                &store,
                &table,
                serde_json::json!({
                    "encoding-type": "anndata",
                    "encoding-version": "0.1.0",
                    "type": "feature_table",
                    "region": region,
                    "region_key": "region",
                    "instance_key": "instance_id",
                }),
            );
            let kinds = match name {
                "first" => ["Beta", "Alpha"],
                "second" => ["Gamma", "Delta"],
                _ => unreachable!("the fixture names two tables"),
            };
            group(
                &store,
                &format!("{table}/obs"),
                serde_json::json!({
                    "_index": "obs_id",
                    "column-order": ["region", "instance_id", "score", "kind"],
                    "encoding-type": "dataframe",
                    "encoding-version": "0.2.0",
                }),
            );
            fill::<String>(
                &store,
                &format!("{table}/obs/obs_id"),
                &[2],
                string(),
                FillValue::from(String::new()),
                &["r0".to_string(), "r1".to_string()],
            );
            fill::<String>(
                &store,
                &format!("{table}/obs/region"),
                &[2],
                string(),
                FillValue::from(String::new()),
                &[region.to_string(), region.to_string()],
            );
            fill::<i64>(
                &store,
                &format!("{table}/obs/instance_id"),
                &[2],
                int64(),
                FillValue::from(0i64),
                &instances,
            );
            fill::<f32>(
                &store,
                &format!("{table}/obs/score"),
                &[2],
                float32(),
                FillValue::from(0.0f32),
                &scores,
            );
            fill::<String>(
                &store,
                &format!("{table}/obs/kind"),
                &[2],
                string(),
                FillValue::from(String::new()),
                &[kinds[0].to_string(), kinds[1].to_string()],
            );
            group(
                &store,
                &format!("{table}/var"),
                serde_json::json!({
                    "_index": "_index",
                    "column-order": [],
                    "encoding-type": "dataframe",
                    "encoding-version": "0.2.0",
                }),
            );
            fill::<String>(
                &store,
                &format!("{table}/var/_index"),
                &[1],
                string(),
                FillValue::from(String::new()),
                &["unused".to_string()],
            );
        }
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
                (
                    "__index_level_0__",
                    Arc::new(Int64Array::from(vec![10i64, 11])) as ArrayRef,
                ),
            ],
            vec![
                (
                    "geo".to_string(),
                    serde_json::json!({
                        "version": "1.0.0",
                        "primary_column": "geometry",
                        "columns": { "geometry": { "encoding": "WKB" } },
                    })
                    .to_string(),
                ),
                (
                    "pandas".to_string(),
                    serde_json::json!({
                        "index_columns": ["__index_level_0__"],
                        "columns": [],
                    })
                    .to_string(),
                ),
            ],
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
        assert_eq!(circles.spots()[0].center(), [-6.5, -5.5, -1.5]);
        assert!(
            (circles.spots()[0].radii()[0] - 0.5).abs() < 1.0e-5,
            "the circle radius lands on the spot"
        );
        let outlines = frame("outlines");
        let centroid = outlines.spots()[0].center();
        assert!((centroid[0] + 5.5).abs() < 1.0e-5);
        assert!((centroid[1] + 5.5).abs() < 1.0e-5);
        assert!(
            (outlines.spots()[0].radii()[0] - 2.0f32.sqrt()).abs() < 1.0e-4,
            "the spot proxy encloses the real polygon contour"
        );
        let polygon = outlines
            .polygon(0)
            .expect("the polygon keeps its real contour");
        assert_eq!(
            polygon.parts(),
            [vec![vec![
                [-6.5, -6.5],
                [-4.5, -6.5],
                [-4.5, -4.5],
                [-6.5, -4.5],
            ]]]
        );
        let transcripts = frame("transcripts");
        assert_eq!(transcripts.len(), 2);
        assert_eq!(transcripts.spots()[0].center(), [-5.5, -3.5, -1.5]);
        assert_eq!(transcripts.spots()[1].center(), [-4.5, -2.5, -1.5]);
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
        let bound = set
            .external_columns()
            .iter()
            .find(|held| held.key() == "ngff_first_score")
            .expect("the region table binds to the shapes through their row identifiers");
        assert_eq!(
            bound.value(circles.ids().get(0).expect("the first id")),
            Some(100.0)
        );
        assert_eq!(
            bound.value(circles.ids().get(1).expect("the second id")),
            Some(200.0)
        );
        let labels = set
            .external_columns()
            .iter()
            .find(|held| held.key() == "ngff_first_kind")
            .expect("the categorical obs column attaches");
        assert_eq!(
            labels.categories(),
            Some(["Alpha".to_string(), "Beta".to_string()].as_slice())
        );
        assert_eq!(
            labels.category(circles.ids().get(0).expect("the first id")),
            Some("Beta")
        );
        assert_eq!(
            labels.category(circles.ids().get(1).expect("the second id")),
            Some("Alpha")
        );
        let points = scene
            .objects
            .iter()
            .find(|held| held.name() == "transcripts")
            .expect("the transcripts set stays");
        let bound = points
            .external_columns()
            .iter()
            .find(|held| held.key() == "ngff_second_score")
            .expect("the region table binds to the points");
        assert_eq!(
            bound.value(transcripts.ids().get(0).expect("the first id")),
            Some(300.0)
        );
        assert_eq!(
            bound.value(transcripts.ids().get(1).expect("the second id")),
            Some(400.0)
        );
        let outlined = scene
            .objects
            .iter()
            .find(|held| held.name() == "outlines")
            .map(|held| held.id())
            .expect("the outlines set stays");
        let circles_id = set.id();
        let kind_index = set
            .external_columns()
            .iter()
            .position(|column| column.key() == "ngff_first_kind")
            .expect("the categorical column colors") as u32;
        let mut coloring = grana_display::Coloring::new();
        coloring.set_metric(Some(grana_scene::ObjectColor::External(kind_index)));
        session.execute(Command::SetMeasureSet(Some(outlined)));
        until(
            &mut session,
            |session| {
                session.measure().table().is_some_and(|table| {
                    table
                        .columns()
                        .iter()
                        .any(|column| column.label() == "perimeter")
                })
            },
            "a contour measure table",
        );
        let table = session.measure().table().expect("the contour table builds");
        let area = table.materialize(
            table
                .columns()
                .iter()
                .position(|column| column.label() == "area")
                .expect("the contour table measures area"),
        );
        let perimeter = table.materialize(
            table
                .columns()
                .iter()
                .position(|column| column.label() == "perimeter")
                .expect("the contour table measures perimeter"),
        );
        let diameter = table.materialize(
            table
                .columns()
                .iter()
                .position(|column| column.label() == "diameter")
                .expect("the contour table measures diameter"),
        );
        assert_eq!(area[0].present(), Some(4.0));
        assert_eq!(perimeter[0].present(), Some(8.0));
        assert!(
            (diameter[0].present().expect("a contour diameter") - 8.0f64.sqrt()).abs() < 1.0e-4
        );
        session.execute(Command::SetMeasureSet(Some(circles_id)));
        session.execute(Command::SetGrouping {
            set: circles_id,
            grouping: grana_measure::Grouping::Category {
                column: "ngff_first_kind".to_string(),
            },
        });
        until(
            &mut session,
            |session| {
                session
                    .measure()
                    .table()
                    .is_some_and(|table| table.column("class").is_some())
            },
            "a categorized measure table",
        );
        let table = session
            .measure()
            .table()
            .expect("the categorized table builds");
        let kind = table
            .column("ngff_first_kind")
            .expect("the categorical column measures");
        assert_eq!(
            table.columns()[kind].categories(),
            Some(["Alpha".to_string(), "Beta".to_string()].as_slice())
        );
        let values = table.materialize(kind);
        assert_eq!(values[0].present(), Some(1.0));
        assert_eq!(values[1].present(), Some(0.0));
        let class = table.column("class").expect("the class column groups");
        assert_eq!(
            table.columns()[class].categories(),
            Some(["Alpha".to_string(), "Beta".to_string()].as_slice())
        );
        session.execute(Command::SetObjectColoring {
            set: circles_id,
            coloring,
        });
        let scene = session.scene().expect("the categorized scene stays");
        let colors = scene
            .object_colors(
                scene
                    .objects
                    .get(circles_id)
                    .expect("the circles set stays"),
            )
            .expect("the categories color")
            .expect("the colored objects carry colors");
        assert_eq!(colors[0], grana_display::categorical(1));
        assert_eq!(colors[1], grana_display::categorical(0));
        let project = grana_project::Project::capture(
            scene,
            &grana_scene::Measure::new(),
            grana_project::Source::Synthetic {
                name: "fixture".to_string(),
            },
            grana_project::ViewState {
                camera: grana_display::CameraState {
                    pivot: [0.0; 3],
                    yaw: 0.0,
                    pitch: 0.0,
                    distance: 1.0,
                    fov_y: 35.0f32.to_radians(),
                    projection: grana_display::CameraProjection::Perspective,
                    aperture: 0.0,
                    focus: 1.0,
                    slice: None,
                },
                timeline: grana_animation::Timeline::new(30, 1.0),
                export: grana_project::Export::NATIVE,
            },
            Vec::new(),
            Vec::new(),
            grana_volume::Fingerprint::new([0; 32]),
        );
        let project_path = path
            .parent()
            .expect("the fixture has a parent")
            .join("fixture.grana");
        let cancel = grana_exec::Cancel::new();
        project
            .write(&project_path, &cancel, &mut |_, _| {})
            .expect("the project writes");
        let store = grana_store::SpillStore::temporary(64 << 20).expect("the spill store opens");
        let restored = grana_project::Project::read(&project_path, store, &cancel, &mut |_, _| {})
            .expect("the project reads");
        let restored_set = restored
            .scene
            .sets()
            .iter()
            .find(|held| held.name() == "circles")
            .expect("the categorized set persists");
        let restored_column = restored_set
            .external()
            .iter()
            .find(|column| column.key() == "ngff_first_kind")
            .expect("the categorical column persists");
        assert_eq!(
            restored_column.categories(),
            Some(["Alpha".to_string(), "Beta".to_string()].as_slice())
        );
        assert_eq!(
            restored_set.grouping(),
            &grana_measure::Grouping::Category {
                column: "ngff_first_kind".to_string(),
            }
        );
        assert_eq!(
            restored_set.object_color().metric,
            Some(grana_scene::ObjectColor::External(kind_index))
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
                "column-order": ["label", "score", "kind"],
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
        fill::<String>(
            &store,
            "/tables/nuclei_features/obs/kind",
            &[3],
            string(),
            FillValue::from(String::new()),
            &["Beta".to_string(), "Alpha".to_string(), "Beta".to_string()],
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
        assert_eq!(spots.spots()[0].center(), [-5.0, -4.0, -1.0]);
        assert_eq!(spots.spots()[1].center(), [-1.0, 0.0, -1.0]);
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

    #[test]
    fn categorical_columns_drive_category_plots_and_filters_in_order() {
        crate::test_ledger();
        let path = spatial_fixture();
        let mut session = Session::new();
        session.execute(Command::OpenPath(path.clone()));
        until(
            &mut session,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the spatial fixture dataset",
        );
        let set = session
            .scene()
            .and_then(|scene| {
                scene
                    .objects
                    .iter()
                    .find(|held| held.name() == "circles")
                    .map(|held| held.id())
            })
            .expect("the circles set imports");
        session.execute(Command::SetMeasureSet(Some(set)));
        until(
            &mut session,
            |session| {
                session.measure().table().is_some_and(|table| {
                    table.column("ngff_first_kind").is_some()
                        && table.column("ngff_circles_score").is_some()
                })
            },
            "a measure table holding the categorical column",
        );
        let table = session.measure().table().expect("the measure table builds");
        let kind = table
            .column("ngff_first_kind")
            .expect("the categorical column measures");
        let score = table
            .column("ngff_circles_score")
            .expect("the score column measures");
        session.execute(Command::SetMeasureView(
            grana_measure::MeasureView::Histogram,
        ));
        session.execute(Command::SetPlotAxis {
            axis: grana_measure::PlotAxis::X,
            column: kind,
        });
        until(
            &mut session,
            |session| session.measure().plot().is_some(),
            "a category histogram",
        );
        let plot = session.measure().plot().expect("the histogram builds");
        let grana_measure::Plot::Categories(categories) = plot else {
            panic!("a categorical column plots as category counts");
        };
        assert_eq!(categories.view(), grana_measure::MeasureView::Histogram);
        assert_eq!(
            categories.categories().labels(),
            ["Alpha".to_string(), "Beta".to_string()]
        );
        assert_eq!(categories.count(0), 1);
        assert_eq!(categories.count(1), 1);
        session.execute(Command::SetCategoryGate {
            column: kind,
            categories: vec![1],
        });
        until(
            &mut session,
            |session| session.measure().rows().len() == 1,
            "a category filter",
        );
        let row = session.measure().rows()[0] as usize;
        let table = session.measure().table().expect("the table stays");
        assert_eq!(
            table.materialize(kind)[row].present(),
            Some(1.0),
            "the filter keeps the selected category"
        );
        session.execute(Command::SetMeasureView(
            grana_measure::MeasureView::Distribution,
        ));
        until(
            &mut session,
            |session| {
                matches!(
                    session.measure().plot(),
                    Some(grana_measure::Plot::Categories(categories))
                        if categories.view() == grana_measure::MeasureView::Distribution
                )
            },
            "a category distribution",
        );
        let Some(grana_measure::Plot::Categories(categories)) = session.measure().plot() else {
            unreachable!("the category distribution was awaited");
        };
        assert_eq!(categories.total(), 2);
        assert_eq!(categories.gated_total(), 1);
        assert_eq!(categories.gated(0), 0);
        assert_eq!(categories.gated(1), 1);
        session.execute(Command::SetMeasureView(grana_measure::MeasureView::Scatter));
        session.execute(Command::SetPlotAxis {
            axis: grana_measure::PlotAxis::X,
            column: kind,
        });
        session.execute(Command::SetPlotAxis {
            axis: grana_measure::PlotAxis::Y,
            column: score,
        });
        until(
            &mut session,
            |session| {
                matches!(
                    session.measure().plot(),
                    Some(grana_measure::Plot::Scatter(scatter))
                        if scatter.x_categories().is_some()
                )
            },
            "a categorical scatter",
        );
        let Some(grana_measure::Plot::Scatter(scatter)) = session.measure().plot() else {
            unreachable!("the category scatter was awaited");
        };
        let labels = scatter
            .x_categories()
            .expect("the x axis carries its categories");
        assert_eq!(labels.labels(), ["Alpha".to_string(), "Beta".to_string()]);
        assert_eq!(scatter.x_bins(), 2);
        assert_eq!(scatter.x_low(), -0.5);
        assert_eq!(scatter.x_high(), 1.5);
        assert_eq!(scatter.total_at(0, 0) + scatter.total_at(0, 1), 1);
        assert_eq!(scatter.total_at(1, 0) + scatter.total_at(1, 1), 1);
        let _ = std::fs::remove_dir_all(path.parent().expect("the fixture has a parent"));
    }

    #[test]
    fn external_columns_round_trip_through_the_protocol() {
        crate::test_ledger();
        let (path, geff_path) = tracking_fixture();
        let geff_label = geff_path
            .to_str()
            .expect("the fixture path is utf8")
            .to_string();
        let key = "ngff_nuclei_features_kind";
        let mut session = Session::new();
        session.execute(Command::OpenPath(path.clone()));
        until(
            &mut session,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the tracking fixture dataset",
        );
        assert!(session.import_tracks(&geff_path), "the track graph imports");
        until(
            &mut session,
            |session| {
                session.scene().is_some_and(|scene| {
                    scene.objects.iter().any(|held| {
                        held.provenance().file() == Some(geff_label.as_str())
                            && held
                                .external_columns()
                                .iter()
                                .any(|column| column.key() == key)
                    })
                })
            },
            "the categorical feature column attaching to the track set",
        );
        let set = session
            .scene()
            .and_then(|scene| {
                scene
                    .objects
                    .iter()
                    .find(|held| held.provenance().file() == Some(geff_label.as_str()))
                    .map(|held| {
                        let index = held
                            .external_columns()
                            .iter()
                            .position(|column| column.key() == key)
                            .expect("the categorical column attaches")
                            as u32;
                        (held.id(), index)
                    })
            })
            .expect("the track set imports");
        let (set_id, column_index) = set;
        let grouping = grana_measure::Grouping::Category {
            column: key.to_string(),
        };
        session.execute(Command::SetGrouping {
            set: set_id,
            grouping: grouping.clone(),
        });
        let mut coloring = grana_display::Coloring::new();
        coloring.set_metric(Some(grana_scene::ObjectColor::External(column_index)));
        session.execute(Command::SetObjectColoring {
            set: set_id,
            coloring,
        });
        session.execute(Command::CaptureProtocol);
        let protocol = session
            .protocol()
            .expect("the session captures its protocol")
            .clone();
        let text = protocol.to_toml().expect("the protocol serializes");
        assert!(
            text.contains(key),
            "the protocol carries the external column"
        );
        assert!(
            text.contains("external = true"),
            "the protocol carries the external coloring"
        );
        assert!(
            text.contains("kind = \"category\""),
            "the protocol carries the category grouping"
        );
        let restored = grana_protocol::Protocol::from_toml(&text)
            .expect("the protocol round-trips through TOML");
        assert_eq!(
            restored
                .to_toml()
                .expect("the restored protocol serializes"),
            text,
            "the protocol serialization is canonical"
        );
        let mut replay = Session::new();
        replay.execute(Command::OpenPath(path.clone()));
        until(
            &mut replay,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the replay dataset",
        );
        replay.set_protocol(restored);
        replay.execute(Command::ApplyProtocol);
        until(
            &mut replay,
            |session| {
                !session.replaying()
                    && session.scene().is_some_and(|scene| {
                        scene.objects.iter().any(|held| {
                            held.provenance().file() == Some(geff_label.as_str())
                                && held
                                    .external_columns()
                                    .iter()
                                    .any(|column| column.key() == key)
                                && held.grouping() == &grouping
                                && held.object_coloring().metric()
                                    == Some(grana_scene::ObjectColor::External(column_index))
                        })
                    })
            },
            "the replayed category grouping and coloring",
        );
        let _ = std::fs::remove_dir_all(path.parent().expect("the fixture has a parent"));
    }
}
