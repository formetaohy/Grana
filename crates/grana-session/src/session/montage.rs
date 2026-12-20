use grana_i18n::task::Label;
use grana_sync::Cancel;
use std::path::PathBuf;

use grana_image::{Plate, Source};
use grana_raster::{Cell, Group, Sheet};
use grana_text::Fonts;

use crate::task::{Poll, Progress};

const TILE: [u32; 2] = [192, 144];
const SAMPLE: u32 = 256;

pub(super) struct Montage {
    task: Progress<Result<PathBuf, grana_i18n::Fault>>,
}

impl Montage {
    pub(super) fn start(plate: &Plate, base: &Source, path: PathBuf) -> Self {
        let plate = plate.clone();
        let base = base.clone();
        let target = path;
        let task = Progress::spawn(grana_exec::Role::Write, move |cancel, progress| {
            compose(&plate, &base, &target, cancel, progress)
        });
        Self { task }
    }

    pub(super) fn label(&self) -> Label {
        Label::Montage
    }

    pub(super) fn progress(&self) -> (usize, usize) {
        self.task.progress()
    }

    pub(super) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }

    pub(super) fn poll(&mut self) -> Poll<Result<PathBuf, grana_i18n::Fault>> {
        let outcome = crate::task::folded(self.task.poll(), "the plate montage");
        match &outcome {
            Poll::Event(Ok(path)) => {
                grana_log::info!(target: "grana::session", path = %path.display(), "the plate montage was written");
            }
            Poll::Event(Err(detail)) => {
                grana_log::error!(target: "grana::session", %detail, "the plate montage failed");
            }
            Poll::Empty | Poll::Closed => {}
        }
        outcome
    }
}

fn raster_fault(error: grana_raster::Error) -> grana_i18n::Fault {
    match error {
        grana_raster::Error::Write { path, detail } => grana_i18n::Fault::Write {
            path: path.display().to_string(),
            detail,
        },
        other => grana_i18n::Fault::external(other.to_string()),
    }
}
fn compose(
    plate: &Plate,
    base: &Source,
    path: &std::path::Path,
    cancel: &Cancel,
    mut progress: impl FnMut(usize, usize),
) -> Result<PathBuf, grana_i18n::Fault> {
    let columns = plate.columns();
    let rows = plate.rows();
    let total = plate.len();
    let mut images = Vec::with_capacity(rows * columns);
    let mut titles = Vec::with_capacity(rows * columns);
    let mut details = Vec::with_capacity(rows * columns);
    for row in 0..rows {
        for column in 0..columns {
            let label = format!(
                "{}{}",
                plate.row_name(row).unwrap_or_default(),
                plate.column_name(column).unwrap_or_default()
            );
            let well = plate.well(row, column);
            let fields = well.map_or(0, |well| well.fields().len());
            titles.push(label);
            details.push(match fields {
                0 => "empty".to_string(),
                1 => "1 field".to_string(),
                count => format!("{count} fields"),
            });
            let Some(field) = well.and_then(|well| well.fields().first()) else {
                images.push(None);
                continue;
            };
            if cancel.cancelled() {
                return Err(grana_i18n::Fault::Cancelled);
            }
            let source = field_source(base, field.series(), field.path());
            let image =
                grana_preview::thumbnail(&source, SAMPLE).map_err(grana_i18n::Fault::external)?;
            images.push(Some(image.raster()));
            progress(images.len(), total);
        }
    }
    let cells = images
        .iter()
        .zip(&titles)
        .zip(&details)
        .map(|((image, title), detail)| Cell {
            image: image.as_ref(),
            title,
            detail,
            accent: None,
        })
        .collect::<Vec<_>>();
    let groups = [Group {
        name: format!(
            "{} · {rows} × {columns} wells · {total} fields",
            plate.name()
        ),
        table: None,
        cells,
    }];
    let raster = Sheet::grid(TILE, columns as u32).compose(&mut Fonts::system(), &groups);
    grana_raster::write(path, &raster).map_err(raster_fault)?;
    Ok(path.to_path_buf())
}

fn field_source(base: &Source, series: usize, group: &str) -> Source {
    let group = group.to_string();
    let selection = base.selection().clone();
    match base {
        Source::File { path, .. } => {
            Source::file_group(path.clone(), series, group).with_selection(selection)
        }
        Source::Remote { url, .. } => {
            Source::remote_group(url.clone(), series, group).with_selection(selection)
        }
    }
}
