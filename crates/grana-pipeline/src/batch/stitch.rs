use std::path::Path;

use grana_exec::Cancel;
use grana_i18n::Fault;
use grana_i18n::stage::Stage;
use grana_image::Source;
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
    let folder = grana_stitch::folder(dataset.path()).map_err(|error| Fault::Read {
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
        .channel(dataset.scene(), &spec.channel)
        .map_err(|error| Fault::Read {
            path: dataset.path().display().to_string(),
            detail: error.to_string(),
        })?;
    let tiles = folder.tiles().to_vec();
    let folder = output.join(STITCHED).join(dataset.key());
    let path = folder.join(format!(
        "{}-{}x{}-c{}-s{}.ome.zarr",
        grana_scene::slug(&dataset.title()),
        spec.rows,
        spec.columns,
        spec.channel,
        dataset.scene()
    ));
    if current(&path, &tiles) {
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
        rows: spec.rows,
        columns: spec.columns,
        channel,
        series: dataset.scene(),
    };
    match grana_stitch::stitch(&request, cancel) {
        Ok(_) => {}
        Err(_) if cancel.cancelled() => return Ok(()),
        Err(error) => return Err(Fault::external(error.to_string())),
    }
    dataset.set_stitched(path);
    Ok(())
}

fn current(path: &Path, tiles: &[Source]) -> bool {
    let Ok(stitched) = std::fs::metadata(path).and_then(|metadata| metadata.modified()) else {
        return false;
    };
    tiles.iter().all(|tile| {
        tile.path()
            .and_then(|path| std::fs::metadata(path).ok())
            .and_then(|metadata| metadata.modified().ok())
            .is_some_and(|modified| modified <= stitched)
    })
}
