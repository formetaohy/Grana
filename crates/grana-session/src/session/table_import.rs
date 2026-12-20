use std::collections::HashSet;
use std::path::Path;

use grana_i18n::what::What;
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
        let Some(instances) = table
            .instance_values()
            .map_err(|error| Fault::external(error.to_string()))?
        else {
            continue;
        };
        let regions = table
            .region_values()
            .map_err(|error| Fault::external(error.to_string()))?;
        if table.region_key.is_some() && regions.is_none() {
            continue;
        }
        let mut table_rows = vec![None; instances.len()];
        let mut repeated = false;
        for (row, instance) in instances.iter().enumerate() {
            if let Some(regions) = &regions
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
        push_table_columns(held, table, &table_rows, &[])?;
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
            let proxy = match spots_of(table, box_center, placement) {
                Ok(proxy) => proxy,
                Err(fault) => {
                    self.notices.say(Message::error(Notice::fault(fault)));
                    continue;
                }
            };
            let Some(Proxy {
                spots: held,
                box_proxy,
            }) = proxy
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
            match table_columns(table, &row_ids, &GEOMETRY) {
                Ok(columns) if !columns.is_empty() => {
                    scene.set_external_columns(set, columns);
                }
                Ok(_) => {}
                Err(fault) => self.notices.say(Message::error(Notice::fault(fault))),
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
            let Some(instances) = table.instance_values().ok().flatten() else {
                continue;
            };
            let regions = table.region_values().ok().flatten();
            if table.region_key.is_some() && regions.is_none() {
                continue;
            }
            let row_ids: Vec<Option<ObjectId>> = instances
                .iter()
                .enumerate()
                .map(|(row, cell)| {
                    if let Some(regions) = &regions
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
            let Ok(columns) = table_columns(table, &row_ids, &[]) else {
                continue;
            };
            for column in columns {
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

type Spots = Vec<([f32; 3], [f32; 3])>;

struct Proxy {
    spots: Spots,
    box_proxy: bool,
}

const TABLE_PAGE: usize = 4096;

fn fault(error: impl std::fmt::Display) -> Fault {
    Fault::external(error.to_string())
}

fn spots_of(
    table: &Table,
    box_offset: [f32; 3],
    point_offset: [f32; 3],
) -> Result<Option<Proxy>, Fault> {
    if let Some(held) = roi_spots(table)? {
        let spots = held
            .into_iter()
            .map(|(center, sigma)| (shift_center(center, box_offset), sigma))
            .collect();
        return Ok(Some(Proxy {
            spots,
            box_proxy: true,
        }));
    }
    if !table.annotates() {
        let Some(held) = spatial_spots(table)? else {
            return Ok(None);
        };
        let spots = held
            .into_iter()
            .map(|(center, sigma)| (shift_center(center, point_offset), sigma))
            .collect();
        return Ok(Some(Proxy {
            spots,
            box_proxy: false,
        }));
    }
    Ok(None)
}

fn roi_spots(table: &Table) -> Result<Option<Spots>, Fault> {
    let mut columns = Vec::with_capacity(6);
    for name in GEOMETRY {
        let Some(column) = table.x_column(name).map_err(fault)? else {
            return Ok(None);
        };
        columns.push(column);
    }
    let rows = columns[0].len();
    if rows == 0 {
        return Ok(None);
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
            return Ok(None);
        }
        let center = [0, 1, 2].map(|axis| (values[axis] + 0.5 * values[axis + 3]) as f32);
        let sigma =
            [0, 1, 2].map(|axis| (0.5 * values[axis + 3] / f64::from(RADIUS_PER_SIGMA)) as f32);
        held.push((center, sigma));
    }
    Ok(Some(held))
}

fn spatial_spots(table: &Table) -> Result<Option<Spots>, Fault> {
    let sigma = 1.0 / RADIUS_PER_SIGMA;
    let total = table.row_count();
    let mut held = Vec::with_capacity(total);
    let mut start = 0;
    while start < total {
        let end = (start + TABLE_PAGE).min(total);
        let Some(embed) = table
            .read_obsm("spatial", start..end, None)
            .map_err(fault)?
        else {
            return Ok(None);
        };
        let Embed::Matrix(Matrix::Dense { cols, values, .. }) = embed else {
            return Ok(None);
        };
        if !(2..=3).contains(&cols) {
            return Ok(None);
        }
        for row in 0..(end - start) {
            let base = row * cols;
            let point = &values[base..base + cols];
            if !point.iter().all(|value| value.is_finite()) {
                return Ok(None);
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
        start = end;
    }
    Ok((!held.is_empty()).then_some(held))
}

fn table_columns(
    table: &Table,
    row_ids: &[Option<ObjectId>],
    exclude_x: &[&str],
) -> Result<Vec<ExternalColumn>, Fault> {
    let mut held = Vec::new();
    push_table_columns(&mut held, table, row_ids, exclude_x)?;
    Ok(held)
}

fn push_table_columns(
    held: &mut Vec<ExternalColumn>,
    table: &Table,
    row_ids: &[Option<ObjectId>],
    exclude_x: &[&str],
) -> Result<(), Fault> {
    if table.x_shape().is_some() {
        let index = table
            .read_var(Some(&[]), 0..table.var_count())
            .map_err(fault)?
            .index;
        let selected = index
            .iter()
            .enumerate()
            .filter_map(|(slot, cell)| match cell {
                Cell::Text(name) if !exclude_x.contains(&name.as_str()) => {
                    Some((slot, name.clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let slots = selected.iter().map(|(slot, _)| *slot).collect::<Vec<_>>();
        let mut builders = vec![Vec::<(ObjectId, f64)>::new(); selected.len()];
        let total = table.row_count();
        let mut start = 0;
        while start < total && !selected.is_empty() {
            let end = (start + TABLE_PAGE).min(total);
            if let Some(matrix) = table.read_x(start..end, Some(&slots)).map_err(fault)? {
                for (slot, (_, _)) in selected.iter().enumerate() {
                    let values = matrix.column(slot);
                    for (offset, value) in values.into_iter().enumerate() {
                        let row = start + offset;
                        let Some(id) = row_ids.get(row).copied().flatten() else {
                            continue;
                        };
                        if value.is_finite() {
                            builders[slot].push((id, value));
                        }
                    }
                }
            }
            start = end;
        }
        for ((_, name), pairs) in selected.into_iter().zip(builders) {
            if pairs.is_empty() {
                continue;
            }
            let key = unique_column_key(held, &table.name, &name);
            held.push(ExternalColumn::new(
                name.clone(),
                key,
                unit_of(&name),
                pairs,
            ));
        }
    }
    for name in table.obs_columns() {
        if table.instance_key.as_deref() == Some(name) || table.region_key.as_deref() == Some(name)
        {
            continue;
        }
        let mut values = Vec::new();
        let total = table.row_count();
        let mut start = 0;
        while start < total {
            let end = (start + TABLE_PAGE).min(total);
            let Some(page) = table.read_obs_column(name, start..end).map_err(fault)? else {
                values.clear();
                break;
            };
            values.extend(page);
            start = end;
        }
        if values.len() != total {
            continue;
        }
        push_cells_column(held, &table.name, name, &values, row_ids);
    }
    Ok(())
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

fn normalized_header(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut separator = false;
    for character in text.trim().chars() {
        if character.is_ascii_alphanumeric() {
            result.push(character.to_ascii_lowercase());
            separator = false;
        } else if !separator && !result.is_empty() {
            result.push('_');
            separator = true;
        }
    }
    while result.ends_with('_') {
        result.pop();
    }
    result
}

fn object_id_column(header: &[String]) -> Option<usize> {
    let normalized = header
        .iter()
        .map(|text| normalized_header(text))
        .collect::<Vec<_>>();
    normalized
        .iter()
        .position(|text| text == "object")
        .or_else(|| normalized.iter().position(|text| text == "object_id"))
        .or_else(|| normalized.iter().position(|text| text == "id"))
}

fn external_key(label: &str, held: &HashSet<String>) -> String {
    let normalized = normalized_header(label);
    let mut base = String::from("csv_");
    if normalized.is_empty() {
        base.push_str("column");
    } else {
        base.push_str(&normalized);
    }
    let mut key = base.clone();
    let mut suffix = 2usize;
    while held.contains(&key) {
        key = format!("{base}_{suffix}");
        suffix += 1;
    }
    key
}

fn external_columns(
    rows: &[Vec<String>],
    known: &HashSet<ObjectId>,
) -> Result<(Vec<ExternalColumn>, usize), Fault> {
    let Some(header_row) = rows.first() else {
        return Err(Fault::TableRows);
    };
    let header = header_row
        .iter()
        .map(|text| text.trim().to_string())
        .collect::<Vec<_>>();
    let id_column = object_id_column(&header).ok_or(Fault::TableObjectColumn)?;
    let mut seen = HashSet::new();
    let mut matched = Vec::new();
    for (index, row) in rows.iter().enumerate().skip(1) {
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        let number = index + 1;
        if row.len() > header.len() {
            return Err(Fault::external(format!(
                "row {number} holds {} fields where the header names {}",
                row.len(),
                header.len()
            )));
        }
        let raw = row.get(id_column).map_or("", |cell| cell.trim());
        let raw = raw
            .parse::<u32>()
            .map_err(|_| Fault::TableObjectId { row: number })?;
        let id = ObjectId::from_raw(raw).ok_or(Fault::TableObjectId { row: number })?;
        if !known.contains(&id) {
            continue;
        }
        if !seen.insert(id) {
            return Err(Fault::TableObjectTwice { object: id.raw() });
        }
        matched.push((id, index));
    }
    if matched.is_empty() {
        return Err(Fault::TableRows);
    }
    let mut keys = HashSet::new();
    let mut columns = Vec::new();
    for (column, label) in header.iter().enumerate() {
        if column == id_column {
            continue;
        }
        if label.is_empty() {
            return Err(Fault::external(
                "a column of the table carries no header".to_string(),
            ));
        }
        let values = matched
            .iter()
            .filter_map(|(id, row)| {
                let cell = rows[*row].get(column).map_or("", |cell| cell.trim());
                (!cell.is_empty()).then_some((*id, cell))
            })
            .collect::<Vec<_>>();
        if values.is_empty() {
            continue;
        }
        let key = external_key(label, &keys);
        let numeric = values
            .iter()
            .all(|(_, text)| text.parse::<f64>().is_ok_and(f64::is_finite));
        if numeric {
            let pairs = values
                .iter()
                .map(|(id, text)| {
                    (
                        *id,
                        text.parse::<f64>()
                            .expect("a numeric CSV field parses as a finite number"),
                    )
                })
                .collect();
            columns.push(ExternalColumn::new(
                label.clone(),
                key.clone(),
                Unit::Count,
                pairs,
            ));
        } else {
            let mut categories = Vec::new();
            let mut lookup = HashMap::<String, u32>::new();
            let mut codes = Vec::with_capacity(values.len());
            for (id, text) in values {
                let code = match lookup.get(text) {
                    Some(code) => *code,
                    None => {
                        let code = categories.len() as u32;
                        categories.push(text.to_string());
                        lookup.insert(text.to_string(), code);
                        code
                    }
                };
                codes.push((id, code));
            }
            columns.push(ExternalColumn::categorical(
                label.clone(),
                key.clone(),
                categories,
                codes,
            ));
        }
        keys.insert(key);
    }
    if columns.is_empty() {
        return Err(Fault::TableColumns);
    }
    Ok((columns, matched.len()))
}

impl Session {
    pub(super) fn choose_import_table(&mut self, set: ObjectSetId) {
        if self.loading.is_some() {
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        if scene.objects.get(set).is_none() {
            return;
        }
        let language = self.language;
        self.ask(
            Inquiry::choose(grana_i18n::dialog::open_table(language)).filter(
                grana_i18n::dialog::filter_table(language),
                &["csv", "tsv", "txt"],
            ),
            move |session, path| {
                if let Some(path) = path {
                    session.import_external_table(set, &path);
                }
            },
        );
    }

    pub(super) fn import_external_table(&mut self, set: ObjectSetId, path: &Path) {
        let subject = path.display().to_string();
        let outcome = (|| -> Result<(usize, usize), Fault> {
            let text = std::fs::read_to_string(path).map_err(|error| Fault::Read {
                path: subject.clone(),
                detail: error.to_string(),
            })?;
            let rows = grana_measure::csv::parse(&text)
                .map_err(|detail| Fault::external(format!("the table is malformed: {detail}")))?;
            let (known, existing) = {
                let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
                let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
                let mut known = HashSet::new();
                for frame in object.frames() {
                    let (_, frame) = frame?;
                    known.extend(frame.ids().as_slice().iter().copied());
                }
                (known, object.external_columns().to_vec())
            };
            let (columns, objects) = external_columns(&rows, &known)?;
            let imported = columns.len();
            let keys = columns
                .iter()
                .map(|column| column.key().to_string())
                .collect::<HashSet<_>>();
            let recording = self.begin_change(Edit::targeted(Action::ImportTable, set.raw()));
            let changed = {
                let scene = self.document.scene.as_mut().ok_or(Fault::DatasetNotOpen)?;
                let mut merged = existing
                    .into_iter()
                    .filter(|column| !keys.contains(column.key()))
                    .collect::<Vec<_>>();
                merged.extend(columns);
                scene.set_external_columns(set, merged)
            };
            if let Some(recording) = recording {
                self.commit_edit(recording);
            }
            if changed {
                self.touch();
            }
            Ok((imported, objects))
        })();
        match outcome {
            Ok((columns, objects)) => self
                .notices
                .say(Message::info(Notice::ImportedTable { columns, objects })),
            Err(fault) => self.notices.say(Message::error(Notice::context(
                What::Importing,
                subject,
                Notice::fault(fault),
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_table_imports_numeric_and_categorical_columns() {
        let rows = grana_measure::csv::parse("object,score,group\n1,2.5,A\n2,,B\n9,4,C\n3,7.5,A\n")
            .unwrap();
        let known = [1u32, 2, 3]
            .into_iter()
            .map(ObjectId::new)
            .collect::<HashSet<_>>();
        let (columns, objects) = external_columns(&rows, &known).unwrap();
        assert_eq!(objects, 3);
        assert_eq!(columns.len(), 2);
        assert_eq!(columns[0].key(), "csv_score");
        assert_eq!(columns[0].value(ObjectId::new(1)), Some(2.5));
        assert_eq!(columns[0].value(ObjectId::new(2)), None);
        assert_eq!(columns[1].key(), "csv_group");
        assert_eq!(columns[1].category(ObjectId::new(1)), Some("A"));
        assert_eq!(columns[1].category(ObjectId::new(2)), Some("B"));
        assert_eq!(columns[1].category(ObjectId::new(3)), Some("A"));
        let duplicate = grana_measure::csv::parse("object,score\n1,2\n1,3\n").unwrap();
        assert!(matches!(
            external_columns(&duplicate, &known),
            Err(Fault::TableObjectTwice { object: 1 })
        ));
    }
}
