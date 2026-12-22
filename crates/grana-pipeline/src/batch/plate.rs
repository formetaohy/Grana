use std::collections::BTreeMap;
use std::path::Path;

use grana_base::fault::Fault;
use grana_core::Space;
use grana_figure::{PlateCell, PlateField, PlateLayout, PlateSheet, plan_plate};
use grana_graphics::Raster;
use grana_report::{PlatePage, PlatePanel, PlateSample};
use serde::{Deserialize, Serialize};

use super::pipeline::capture_files;
use super::{Plan, Row, thumbnail_path};

const CELL: [u32; 2] = [256, 256];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlateMeta {
    pub name: String,
    pub format: String,
    pub rows: usize,
    pub columns: usize,
    pub row_names: Vec<String>,
    pub column_names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlateReportOptions {
    pub layout: PlateLayout,
    pub wells: Vec<String>,
    pub field: Option<usize>,
    pub total_fields: usize,
    pub meta: Option<PlateMeta>,
}

impl Default for PlateReportOptions {
    fn default() -> Self {
        Self {
            layout: PlateLayout::Well,
            wells: Vec::new(),
            field: None,
            total_fields: 0,
            meta: None,
        }
    }
}

impl PlateReportOptions {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn filtered(&self) -> bool {
        !self.wells.is_empty() || self.field.is_some()
    }

    pub fn scope(&self) -> String {
        grana_report::copy::batch_plate_scope(&self.wells.join(","), self.field)
    }
}

pub(super) struct Built {
    pub panels: Vec<PlatePanel>,
    pub pages: Vec<grana_graphics::vector::Page>,
}

struct Thumbnails<'a> {
    plan: &'a Plan,
    snapshot: Option<String>,
    cache: BTreeMap<usize, Option<Raster>>,
}

impl<'a> Thumbnails<'a> {
    fn new(plan: &'a Plan) -> Self {
        let snapshot = capture_files(&plan.protocol, "snapshot", Some("png"))
            .into_iter()
            .next();
        Self {
            plan,
            snapshot,
            cache: BTreeMap::new(),
        }
    }

    fn get(&mut self, index: usize) -> Result<Option<Raster>, Fault> {
        if !self.cache.contains_key(&index) {
            let dataset = &self.plan.datasets[index];
            let folder = self.plan.output.join(dataset.folder());
            let mut candidates = Vec::new();
            if let Some(file) = self.snapshot.as_deref() {
                candidates.push(folder.join(file));
            }
            if dataset.well_key().is_some() {
                candidates.push(thumbnail_path(&folder));
            }
            let mut found = None;
            for path in candidates {
                if !path.is_file() {
                    continue;
                }
                let raster = grana_graphics::read(&path).map_err(|error| Fault::Read {
                    path: path.display().to_string(),
                    detail: error.to_string(),
                })?;
                found = Some(raster);
                break;
            }
            self.cache.insert(index, found);
        }
        Ok(self.cache.get(&index).and_then(Option::as_ref).cloned())
    }
}

fn write_png(path: &Path, raster: &Raster) -> Result<(), Fault> {
    let bytes = grana_graphics::encode(raster).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    grana_file::write(path, &bytes).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })
}

fn dimensions(
    options: &PlateReportOptions,
    name: &str,
    fields: &[PlateField],
) -> (usize, usize, Vec<String>, Vec<String>) {
    if let Some(meta) = &options.meta
        && meta.name == name
    {
        return (
            meta.rows.max(1),
            meta.columns.max(1),
            meta.row_names.clone(),
            meta.column_names.clone(),
        );
    }
    let rows = fields
        .iter()
        .map(|field| field.row + 1)
        .max()
        .unwrap_or(1)
        .max(1);
    let columns = fields
        .iter()
        .map(|field| field.column + 1)
        .max()
        .unwrap_or(1)
        .max(1);
    let row_names = (0..rows)
        .map(|row| grana_format::core::plate::row_name(row as u32))
        .collect::<Vec<_>>();
    let column_names = (0..columns)
        .map(|column| format!("{:02}", column + 1))
        .collect();
    (rows, columns, row_names, column_names)
}

fn page_key(layout: PlateLayout, plan: &Plan, index: usize) -> (usize, usize, usize, String) {
    let dataset = &plan.datasets[index];
    let well = dataset
        .well_key()
        .expect("a plate dataset carries its well key");
    match layout {
        PlateLayout::Well => (well.row(), well.column(), 0, well.label().to_string()),
        PlateLayout::Field => (
            well.row(),
            well.column(),
            well.field(),
            well.label().to_string(),
        ),
    }
}

pub(super) fn build(
    plan: &Plan,
    rows: &[Option<Row>],
    samples: &[PlateSample],
    produced: &mut Vec<String>,
) -> Result<Built, Fault> {
    let table = grana_report::plate_table_of(samples);
    let mut groups = BTreeMap::<String, Vec<usize>>::new();
    for (index, dataset) in plan.datasets.iter().enumerate() {
        if dataset.well_key().is_some() {
            groups
                .entry(dataset.group().to_string())
                .or_default()
                .push(index);
        }
    }
    if groups.is_empty() {
        return Ok(Built {
            panels: Vec::new(),
            pages: Vec::new(),
        });
    }
    let mut thumbnails = Thumbnails::new(plan);
    let layout = plan.plate_report.layout;
    let total_plate_fields = match plan.plate_report.total_fields {
        0 => plan
            .datasets
            .iter()
            .filter(|dataset| dataset.well_key().is_some())
            .count(),
        total => total,
    };
    let mut panels = Vec::new();
    let mut pages = Vec::new();
    for (ordinal, (name, indices)) in groups.into_iter().enumerate() {
        let mut fields = Vec::with_capacity(indices.len());
        for index in &indices {
            let dataset = &plan.datasets[*index];
            let well = dataset
                .well_key()
                .expect("a plate dataset carries its well key");
            fields.push(PlateField {
                well: well.label().to_string(),
                row: well.row(),
                column: well.column(),
                field: well.field(),
            });
        }
        let (plate_rows, plate_columns, row_names, column_names) =
            dimensions(&plan.plate_report, &name, &fields);
        let Some(grid) = plan_plate(
            plate_rows,
            plate_columns,
            &row_names,
            &column_names,
            &fields,
            layout,
            plan.plate_report.filtered(),
        ) else {
            continue;
        };
        let mut images = Vec::with_capacity(grid.cells.len());
        for cell in &grid.cells {
            let found = match (cell.well.as_deref(), cell.field) {
                (Some(well), Some(field)) => fields
                    .iter()
                    .position(|candidate| {
                        candidate.well == well
                            && candidate.row == cell.row.unwrap_or_default()
                            && candidate.column == cell.column.unwrap_or_default()
                            && candidate.field == field
                    })
                    .map(|position| indices[position]),
                _ => None,
            };
            images.push(match found {
                Some(index) => thumbnails.get(index)?,
                None => None,
            });
        }
        let cells = grid
            .cells
            .iter()
            .zip(images.iter())
            .map(|(cell, image)| PlateCell {
                label: cell.label.clone(),
                detail: cell.detail.clone(),
                image: image.as_ref(),
                world_per_point: 0.0,
                space: Space::Voxel,
            })
            .collect::<Vec<_>>();
        let wells = fields
            .iter()
            .map(|field| (field.row, field.column, field.well.as_str()))
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let scope = plan.plate_report.scope();
        let fact_layout = (
            grana_report::copy::batch_plate_layout().to_string(),
            layout.label().to_string(),
        );
        let fact_filter = (
            grana_report::copy::batch_plate_filter().to_string(),
            scope.clone(),
        );
        let fact_fields = (
            grana_report::copy::batch_plate_fields().to_string(),
            grana_report::copy::ratio_value(indices.len(), total_plate_fields),
        );
        let facts = vec![fact_layout, fact_filter, fact_fields];
        let mut footer = vec![
            format!(
                "plate {name} rows={plate_rows} columns={plate_columns} wells={wells} fields={}",
                indices.len()
            ),
            format!(
                "layout {} cells={} rendered={}",
                layout.name(),
                grid.cells.len(),
                indices.len()
            ),
            format!(
                "selection {scope}; fields {} of {total_plate_fields}",
                indices.len()
            ),
            "artifacts plate.csv report.html report.pdf".to_string(),
        ];
        if let Some(table) = table.as_ref() {
            footer.push(format!(
                "plate.csv {} wells, {} rows",
                table
                    .rows()
                    .iter()
                    .filter(|row| row.first().is_some_and(|value| value == &name))
                    .count(),
                table.rows().len()
            ));
        }
        let title = format!("Plate {name}");
        let format = plan
            .plate_report
            .meta
            .as_ref()
            .filter(|meta| meta.name == name)
            .map_or_else(|| "plate".to_string(), |meta| meta.format.clone());
        let subtitle = format!(
            "{format} · {} × {} plate · {} wells · {} fields · [{}]",
            plate_rows,
            plate_columns,
            wells,
            indices.len(),
            layout.name()
        );
        let sheet = PlateSheet {
            title: name.clone(),
            subtitle: subtitle.clone(),
            row_labels: grid.row_labels,
            column_labels: grid.column_labels,
            columns: grid.columns,
            cell_size: CELL,
            cells,
            legends: Vec::new(),
            footer,
            scale: grana_figure::Scale::default(),
        };
        let overview = grana_figure::plate_page(&sheet)?;
        let overview_raster = grana_page::rasterize(&overview)?;
        let overview_png = grana_graphics::encode(&overview_raster)
            .map_err(|error| Fault::external(error.to_string()))?;
        let artifact = match ordinal {
            0 => super::artifact::PLATE_OVERVIEW.to_string(),
            other => format!(
                "{}-{}.png",
                super::artifact::PLATE_OVERVIEW.trim_end_matches(".png"),
                other + 1
            ),
        };
        write_png(&plan.output.join(&artifact), &overview_raster)?;
        produced.push(artifact);
        pages.push(overview.clone());
        let plate_table = table
            .as_ref()
            .map(|table| table.for_plate(&name))
            .filter(|table| !table.is_empty());
        if let Some(table) = &plate_table {
            let summary_title = grana_report::copy::batch_plate_page_title(&name, layout.label());
            pages.extend(
                grana_report::plate_summary_pages(&summary_title, &facts, table)
                    .map_err(Fault::external)?,
            );
        }
        let mut grouped = BTreeMap::<(usize, usize, usize, String), Vec<usize>>::new();
        for index in &indices {
            let key = page_key(layout, plan, *index);
            grouped.entry(key).or_default().push(*index);
        }
        let mut panel_pages = Vec::new();
        for (key, mut records) in grouped {
            records.sort_by_key(|index| {
                let dataset = &plan.datasets[*index];
                let well = dataset
                    .well_key()
                    .expect("a plate dataset carries its well key");
                (well.field(), dataset.scene(), dataset.title())
            });
            let label = match layout {
                PlateLayout::Well => key.3.clone(),
                PlateLayout::Field => format!("{} · field {}", key.3, key.2 + 1),
            };
            let detail = match layout {
                PlateLayout::Well => format!("{} fields", records.len()),
                PlateLayout::Field => {
                    let objects = records
                        .iter()
                        .filter_map(|index| rows.get(*index).and_then(Option::as_ref))
                        .map(|row| row.objects)
                        .sum::<usize>();
                    grana_report::copy::batch_objects(objects)
                }
            };
            panel_pages.push(PlatePage {
                label: label.clone(),
                detail: detail.clone(),
                records: records.clone(),
            });
            let mut detail_images = Vec::with_capacity(records.len());
            let mut detail_meta = Vec::with_capacity(records.len());
            for index in &records {
                let dataset = &plan.datasets[*index];
                let well = dataset
                    .well_key()
                    .expect("a plate dataset carries its well key");
                let row = rows.get(*index).and_then(Option::as_ref);
                let status = row.map_or("queued", |row| row.status.name());
                let objects = row.map_or(0, |row| row.objects);
                let cell_label = match layout {
                    PlateLayout::Well => format!("field {}", well.field() + 1),
                    PlateLayout::Field => dataset.title(),
                };
                detail_images.push(thumbnails.get(*index)?);
                detail_meta.push((
                    cell_label,
                    format!("{status} · {}", grana_report::copy::batch_objects(objects)),
                ));
            }
            let detail_cells = detail_meta
                .iter()
                .zip(detail_images.iter())
                .map(|((label, detail), image)| PlateCell {
                    label: label.clone(),
                    detail: detail.clone(),
                    image: image.as_ref(),
                    world_per_point: 0.0,
                    space: Space::Voxel,
                })
                .collect::<Vec<_>>();
            let count = detail_cells.len();
            let columns = (count as f64).sqrt().ceil() as usize;
            let sheet = PlateSheet {
                title: format!("{name} · {label}"),
                subtitle: format!("{} · {detail}", layout.label()),
                row_labels: Vec::new(),
                column_labels: Vec::new(),
                columns: columns.clamp(1, 3),
                cell_size: CELL,
                cells: detail_cells,
                legends: Vec::new(),
                footer: Vec::new(),
                scale: grana_figure::Scale::default(),
            };
            pages.push(grana_figure::plate_page(&sheet)?);
        }
        panels.push(PlatePanel {
            name,
            title,
            subtitle,
            layout: layout.name().to_string(),
            facts,
            overview: Some(overview_png),
            table: plate_table,
            pages: panel_pages,
        });
    }
    Ok(Built { panels, pages })
}
