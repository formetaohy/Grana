use std::path::PathBuf;

use grana_core::Spacing;
use grana_format::readout;
use grana_format::zarr;

use crate::{Error, Source};

#[derive(Clone, Debug)]
pub struct Field {
    name: String,
    row: usize,
    column: usize,
    index: usize,
    series: usize,
    group: Option<String>,
    planes_missing: u64,
}

impl Field {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn row(&self) -> usize {
        self.row
    }

    pub fn column(&self) -> usize {
        self.column
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn series(&self) -> usize {
        self.series
    }

    pub fn group(&self) -> Option<&str> {
        self.group.as_deref()
    }

    pub fn planes_missing(&self) -> u64 {
        self.planes_missing
    }
}

#[derive(Clone, Debug)]
pub struct Well {
    label: String,
    row: usize,
    column: usize,
    fields: Vec<Field>,
    planes_missing: u64,
}

impl Well {
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn row(&self) -> usize {
        self.row
    }

    pub fn column(&self) -> usize {
        self.column
    }

    pub fn fields(&self) -> &[Field] {
        &self.fields
    }

    pub fn field(&self, index: usize) -> Option<&Field> {
        self.fields.get(index)
    }

    pub fn planes_missing(&self) -> u64 {
        self.planes_missing
    }
}

#[derive(Clone, Debug)]
enum Location {
    Zarr {
        local: Option<PathBuf>,
        remote: Option<String>,
    },
    Hcs(PathBuf),
}

#[derive(Clone, Debug)]
pub struct Plate {
    name: String,
    format: String,
    id: Option<String>,
    plate_type: Option<String>,
    rows: usize,
    columns: usize,
    row_names: Vec<String>,
    column_names: Vec<String>,
    wells: Vec<Well>,
    fields: Vec<Field>,
    field_files: Vec<Vec<PathBuf>>,
    planes_expected: u64,
    planes_absent: u64,
    planes_missing: u64,
    complete: bool,
    location: Location,
    spacing: Option<Spacing>,
}

impl Plate {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn format(&self) -> &str {
        &self.format
    }

    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub fn plate_type(&self) -> Option<&str> {
        self.plate_type.as_deref()
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn row_names(&self) -> &[String] {
        &self.row_names
    }

    pub fn column_names(&self) -> &[String] {
        &self.column_names
    }

    pub fn wells(&self) -> &[Well] {
        &self.wells
    }

    pub fn fields(&self) -> &[Field] {
        &self.fields
    }

    pub fn field(&self, series: usize) -> Option<&Field> {
        self.fields.get(series)
    }

    pub fn field_files(&self, series: usize) -> &[PathBuf] {
        self.field_files.get(series).map_or(&[], Vec::as_slice)
    }

    pub fn len(&self) -> usize {
        self.fields.len()
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    pub fn planes_expected(&self) -> u64 {
        self.planes_expected
    }

    pub fn planes_absent(&self) -> u64 {
        self.planes_absent
    }

    pub fn planes_missing(&self) -> u64 {
        self.planes_missing
    }

    pub fn complete(&self) -> bool {
        self.complete
    }

    pub fn with_spacing(mut self, spacing: Option<Spacing>) -> Self {
        self.spacing = spacing;
        self
    }

    pub fn field_source(&self, series: usize) -> Result<Source, Error> {
        let field = self.field(series).ok_or_else(|| Error::Resolved {
            detail: format!(
                "the plate holds {} fields of view and field {series} was requested",
                self.fields.len()
            ),
        })?;
        match &self.location {
            Location::Zarr { local, remote } => {
                let group = field
                    .group()
                    .ok_or_else(|| Error::Resolved {
                        detail: "a zarr plate field names no group".to_string(),
                    })?
                    .to_string();
                match (local, remote) {
                    (Some(path), None) => {
                        Ok(Source::file_group(path.clone(), series, group)
                            .with_spacing(self.spacing))
                    }
                    (None, Some(url)) => {
                        Ok(Source::remote_group(url.clone(), series, group)
                            .with_spacing(self.spacing))
                    }
                    _ => Err(Error::Resolved {
                        detail: "a zarr plate names no single location".to_string(),
                    }),
                }
            }
            Location::Hcs(path) => {
                Ok(Source::file_series(path.clone(), series).with_spacing(self.spacing))
            }
        }
    }

    pub(crate) fn from_zarr(
        plate: &zarr::Plate,
        local: Option<PathBuf>,
        remote: Option<String>,
    ) -> Self {
        let fields: Vec<Field> = plate
            .fields()
            .iter()
            .map(|field| Field {
                name: field.name().to_string(),
                row: field.row(),
                column: field.column(),
                index: field.index(),
                series: field.series(),
                group: Some(field.path().to_string()),
                planes_missing: 0,
            })
            .collect();
        let wells: Vec<Well> = plate
            .wells()
            .iter()
            .map(|well| Well {
                label: well.label().to_string(),
                row: well.row(),
                column: well.column(),
                fields: well
                    .fields()
                    .iter()
                    .map(|field| Field {
                        name: field.name().to_string(),
                        row: field.row(),
                        column: field.column(),
                        index: field.index(),
                        series: field.series(),
                        group: Some(field.path().to_string()),
                        planes_missing: 0,
                    })
                    .collect(),
                planes_missing: 0,
            })
            .collect();
        let row_names = (0..plate.rows())
            .map(|row| plate.row_name(row).unwrap_or_default().to_string())
            .collect();
        let column_names = (0..plate.columns())
            .map(|column| plate.column_name(column).unwrap_or_default().to_string())
            .collect();
        Self {
            name: plate.name().to_string(),
            format: "zarr".to_string(),
            id: None,
            plate_type: None,
            rows: plate.rows(),
            columns: plate.columns(),
            row_names,
            column_names,
            wells,
            fields,
            planes_expected: 0,
            planes_absent: 0,
            planes_missing: 0,
            complete: true,
            location: Location::Zarr { local, remote },
            spacing: None,
            field_files: Vec::new(),
        }
    }

    pub(crate) fn from_hcs(path: PathBuf, dataset: readout::PlateDataset) -> Result<Self, Error> {
        let summary = dataset.summary();
        let info = dataset.info();
        let name = summary
            .name
            .clone()
            .or_else(|| summary.id.clone())
            .unwrap_or_else(|| readout::dataset_name(&path));
        let mut wells = Vec::with_capacity(summary.wells.len());
        let mut fields = Vec::with_capacity(info.images.len());
        for well in &summary.wells {
            let mut well_fields = Vec::with_capacity(well.images.len());
            for (index, image) in well.images.iter().enumerate() {
                let info = info
                    .images
                    .get(*image as usize)
                    .ok_or_else(|| Error::Resolved {
                        detail: format!(
                            "the plate well {} names image {image}, which the reader does not list",
                            well.well
                        ),
                    })?;
                let field = Field {
                    name: info
                        .name
                        .clone()
                        .unwrap_or_else(|| format!("{} field {}", well.well, index + 1)),
                    row: well.row_index as usize,
                    column: well.column_index as usize,
                    index,
                    series: *image as usize,
                    group: None,
                    planes_missing: {
                        let (listed, all) = grana_format::core::plate::missing_planes(info);
                        match all {
                            true => info.plane_count,
                            false => listed.len() as u64,
                        }
                    },
                };
                well_fields.push(field.clone());
                fields.push(field);
            }
            wells.push(Well {
                label: well.well.clone(),
                row: well.row_index as usize,
                column: well.column_index as usize,
                fields: well_fields,
                planes_missing: well.planes_missing,
            });
        }
        fields.sort_by_key(Field::series);
        let row_names = (0..summary.rows)
            .map(grana_format::core::plate::row_name)
            .collect();
        let column_names = (0..summary.columns)
            .map(|column| format!("{:02}", column + 1))
            .collect();
        let field_files = (0..info.images.len())
            .map(|series| dataset.field_files(series).to_vec())
            .collect();
        Ok(Self {
            name,
            format: dataset.format().to_string(),
            id: summary.id.clone(),
            plate_type: summary.plate_type.clone(),
            rows: summary.rows as usize,
            columns: summary.columns as usize,
            row_names,
            column_names,
            wells,
            fields,
            field_files,
            planes_expected: summary.planes_expected,
            planes_absent: summary.planes_absent,
            planes_missing: summary.planes_missing,
            complete: summary.complete,
            location: Location::Hcs(path),
            spacing: None,
        })
    }
}
