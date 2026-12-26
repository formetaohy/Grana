use std::path::Path;

use crate::stage::Stage;
use grana_base::exec::Cancel;
use grana_base::fault::Fault;
use grana_protocol::StitchSpec;
use grana_stitch::Request;

use super::{DatasetEntry, Event, Progress};

pub(super) const STITCHED: &str = ".stitch";

pub(super) fn place(
    output: &Path,
    dataset: &mut DatasetEntry,
    spec: &StitchSpec,
    progress: &Progress<'_>,
    cancel: &Cancel,
) -> Result<(), Fault> {
    let series = spec.series();
    let folder =
        grana_stitch::folder_series(dataset.path(), series).map_err(|error| Fault::Read {
            path: dataset.path().display().to_string(),
            detail: error.to_string(),
        })?;
    if folder.count() != spec.tiles() {
        return Err(Fault::TileCount {
            path: dataset.path().display().to_string(),
            tiles: folder.count(),
            grid: spec.tiles(),
        });
    }
    let channel = folder
        .channel(spec.channel())
        .map_err(|error| Fault::Read {
            path: dataset.path().display().to_string(),
            detail: error.to_string(),
        })?;
    let tiles = folder.tiles().to_vec();
    let positions_um = folder.positions_um().map(<[[f64; 2]]>::to_vec);
    let folder = output.join(STITCHED).join(dataset.key());
    let path = folder.join(format!(
        "{}-{}x{}-c{}-s{}.ome.zarr",
        grana_scene::slug(&dataset.title()),
        spec.rows(),
        spec.columns(),
        spec.channel(),
        series
    ));
    if grana_stitch::current(
        &path,
        &tiles,
        grana_stitch::Options {
            rows: spec.rows(),
            columns: spec.columns(),
            channel,
            series,
            scene: false,
        },
        cancel,
    ) {
        dataset.set_stitched(path);
        return Ok(());
    }
    let _ = progress.events.send(Event::Step {
        index: progress.index,
        label: Stage::Stitching {
            tiles: tiles.len(),
            dataset: dataset.title(),
        },
    });
    std::fs::create_dir_all(&folder).map_err(|error| Fault::Create {
        path: folder.display().to_string(),
        detail: error.to_string(),
    })?;
    let request = Request {
        tiles,
        output: path.clone(),
        rows: spec.rows(),
        columns: spec.columns(),
        channel,
        series,
        scene: false,
        positions_um,
    };
    let mut report = |_: grana_stitch::Stage, done: usize, total: usize| {
        let _ = progress.events.send(Event::Progress {
            index: progress.index,
            done,
            total,
        });
    };
    match grana_stitch::stitch(&request, cancel, &mut report) {
        Ok(_) => {}
        Err(_) if cancel.cancelled() => return Ok(()),
        Err(error) => return Err(Fault::external(error.to_string())),
    }
    dataset.set_stitched(path);
    Ok(())
}
