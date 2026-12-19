use std::path::{Path, PathBuf};

use grana_i18n::Fault;
use grana_scene::{ObjectSetId, Scene};
use grana_ui::Ui;

use crate::surface::Surface;

pub(crate) fn write(
    surface: &Surface<'_>,
    scene: &Scene,
    set: ObjectSetId,
    path: &Path,
    size: [u32; 2],
) -> Result<PathBuf, Fault> {
    let Surface {
        device,
        queue,
        format,
        pipelines,
    } = *surface;
    let Some(object) = scene.objects.get(set) else {
        return Err(Fault::LineageSetMissing);
    };
    let Some(tracks) = object.tracks().map(|layer| layer.set()) else {
        return Err(Fault::LineageNone {
            name: object.name().to_string(),
        });
    };
    let frames = scene.frame_count();
    if tracks
        .tracks()
        .iter()
        .flat_map(|track| track.nodes())
        .any(|node| node.time() >= frames)
    {
        return Err(Fault::LineageFrame {
            name: object.name().to_string(),
            frames: frames as usize,
        });
    }
    let page = grana_figure::lineage::page_size(tracks.len(), size[0])
        .map_err(|error| Fault::external(error.to_string()))?;
    if page != size {
        return Err(Fault::LineagePoints {
            tracks: tracks.len(),
            wide: page[0],
            tall: page[1],
            width: size[0],
            height: size[1],
        });
    }
    let page_format =
        grana_page::Format::of(path).ok_or_else(|| grana_page::Format::fault(path))?;
    let palette = scene.track_colors(object)?;
    let slots = tracks
        .tracks()
        .iter()
        .enumerate()
        .map(|(index, track)| (track.id(), index))
        .collect::<std::collections::HashMap<_, _>>();
    let colors = tracks
        .layout()
        .order()
        .iter()
        .map(|track| {
            slots
                .get(track)
                .and_then(|index| {
                    palette
                        .as_ref()
                        .and_then(|colors| colors.get(*index).copied())
                })
                .unwrap_or_else(|| object.color())
        })
        .collect::<Vec<_>>();
    let mut ui: Ui<()> = Ui::new(device, queue, format, pipelines);
    ui.resize(size);
    let marks = grana_figure::lineage::marks(
        &mut ui,
        size,
        &grana_figure::lineage::Lineage {
            title: object.name(),
            set: tracks,
            colors: &colors,
            frames: scene.frame_count(),
            time: scene.time(),
        },
    );
    grana_page::write(path, page_format, size, &marks)?;
    Ok(path.to_path_buf())
}
