use grana_base::sync::Cancel;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use grana_format::readout::localization::{self, Localization};
use grana_object::{
    IntensityTable, LocalizationSpec, ObjectIdSource, SampleAccumulator, Spot, SpotSet,
};
use grana_scene::{Alignment, ObjectFrame, ObjectSetId, Revision, Scene};

use super::localization_window::LocalizationWindow;
use crate::channels::Channels;
use crate::event::Event;
use grana_base::fault::Fault;

pub struct RenderPlan {
    pub revision: Revision,
    pub spec: LocalizationSpec,
    pub window: LocalizationWindow,
    pub pixel: f32,
    pub grouped: bool,
}

pub fn render_plan(scene: &Scene, set: ObjectSetId) -> Result<RenderPlan, Fault> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    if object.kind() != grana_scene::ObjectKind::Spots {
        return Err(Fault::SuperresSpotSet);
    }
    let source = object
        .localization()
        .ok_or(Fault::LocalizationTableRender)?;
    let spec = source.spec().fitted(scene.frame_count());
    let window = LocalizationWindow::of(object, spec.frames())?;
    if window.is_empty() {
        return Err(Fault::LocalizationNoFrames);
    }
    let pixel = source.pixel() * 0.001;
    if !(pixel.is_finite() && pixel > 0.0) {
        return Err(Fault::LocalizationCamera);
    }
    Ok(RenderPlan {
        revision: object.revision(),
        spec,
        window,
        pixel,
        grouped: !source.clustered(),
    })
}

pub struct ClusterPlan {
    pub revision: Revision,
    pub clusters: grana_object::ClusterSpec,
    pub filter: grana_object::LocalizationFilter,
    pub window: LocalizationWindow,
    pub grouped: bool,
}

pub fn cluster_plan(scene: &Scene, set: ObjectSetId) -> Result<ClusterPlan, Fault> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    if object.kind() != grana_scene::ObjectKind::Spots {
        return Err(Fault::MoleculeSpotSet);
    }
    let source = object
        .localization()
        .ok_or(Fault::LocalizationTableCluster)?;
    let window = LocalizationWindow::of(object, [0, scene.frame_count() - 1])?;
    if window.is_empty() {
        return Err(Fault::LocalizationNoFrames);
    }
    Ok(ClusterPlan {
        revision: object.revision(),
        clusters: source.clusters(),
        filter: source.spec().filter(),
        window,
        grouped: !source.clustered(),
    })
}

const TILE: u32 = 64;
pub(super) const SAMPLE_LEVEL: usize = 0;

pub struct LocalizationRequest {
    file: String,
    alignment: Alignment,
    ids: ObjectIdSource,
}

impl LocalizationRequest {
    pub fn new(file: &str, alignment: Alignment, ids: ObjectIdSource) -> Self {
        assert!(
            !file.trim().is_empty(),
            "an import names a localization table"
        );
        Self {
            file: file.to_string(),
            alignment,
            ids,
        }
    }

    pub fn file(&self) -> &str {
        &self.file
    }
}

pub fn localization(
    reader: &Channels,
    request: LocalizationRequest,
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let pyramid = reader.pyramid();
    let level = pyramid.level(SAMPLE_LEVEL);
    let frames = pyramid.frame_count();
    let path = Path::new(&request.file);
    let mut carry_on = |_done: u64, _total: u64| !cancel.cancelled();
    let Some(mut table) =
        localization::open(path, level, frames, &mut carry_on).map_err(|error| Fault::Read {
            path: request.file.clone(),
            detail: error.to_string(),
        })?
    else {
        return Ok(());
    };
    sink(Event::Localization {
        pixel: table.pixel(),
        width: table.width(),
        height: table.height(),
        volume: table.volume(),
        photons: table.photons(),
        alignment: request.alignment.clone(),
    });
    let total = table.rows();
    let mut done = 0u64;
    loop {
        if cancel.cancelled() {
            return Ok(());
        }
        let Some(frame) = table.next(&mut carry_on).map_err(|error| Fault::Read {
            path: request.file.clone(),
            detail: error.to_string(),
        })?
        else {
            break;
        };
        let time = frame.time();
        let rows = frame.rows();
        done += rows.len() as u64;
        if let Some(set) = spots(reader, time, rows, &request.alignment, &request.ids, cancel)? {
            sink(Event::Frame {
                time,
                frame: ObjectFrame::Spots(Arc::new(set)),
            });
        }
        sink(Event::Progress {
            time,
            done: done.min(usize::MAX as u64) as usize,
            total: total.min(usize::MAX as u64) as usize,
        });
    }
    if cancel.cancelled() {
        return Ok(());
    }
    sink(Event::Done);
    Ok(())
}

fn spots(
    reader: &Channels,
    time: u32,
    entries: &[Localization],
    alignment: &Alignment,
    ids: &ObjectIdSource,
    cancel: &Cancel,
) -> Result<Option<SpotSet>, Fault> {
    if entries.is_empty() {
        return Ok(None);
    }
    let spots = entries
        .iter()
        .map(|entry| {
            Spot::grouped(
                alignment.place(time, entry.center()),
                entry.sigma(),
                entry.quality(),
                entry.group(),
            )
        })
        .collect::<Vec<_>>();
    let sampling = alignment.sampling(time, reader.pyramid().channel_count());
    let intensities = intensities(reader, time, &spots, &sampling, cancel)?;
    Ok(Some(SpotSet::new(
        0,
        ids.commit(spots.len()),
        spots,
        intensities,
    )))
}

pub(super) fn intensities(
    reader: &Channels,
    time: u32,
    spots: &[Spot],
    warps: &grana_warp::Warps,
    cancel: &Cancel,
) -> Result<IntensityTable, Fault> {
    let channels = reader.pyramid().channel_count();
    let level = reader.pyramid().level(SAMPLE_LEVEL);
    let extent = level.extent();
    let dims = [extent.x(), extent.y(), extent.z()];
    let mut voxels = Vec::with_capacity(spots.len());
    let mut tiles = BTreeMap::<[u32; 3], Vec<usize>>::new();
    for (index, spot) in spots.iter().enumerate() {
        let centre = level.voxel_of(spot.center());
        let voxel = [0, 1, 2].map(|axis| {
            (centre[axis] - 0.5)
                .round()
                .clamp(0.0, (dims[axis] - 1) as f32) as u32
        });
        voxels.push(voxel);
        tiles
            .entry([0, 1, 2].map(|axis| voxel[axis] / TILE))
            .or_default()
            .push(index);
    }
    let mut values = vec![None; spots.len() * channels];
    for (tile, members) in tiles {
        let low = [0, 1, 2].map(|axis| tile[axis] * TILE);
        let high = [0, 1, 2].map(|axis| low[axis].saturating_add(TILE).min(dims[axis]));
        let ranges = [low[0]..high[0], low[1]..high[1], low[2]..high[2]];
        let size = [0, 1, 2].map(|axis| (high[axis] - low[axis]) as usize);
        for channel in 0..channels {
            let data = reader
                .read_region(time, SAMPLE_LEVEL, channel, &ranges, warps, cancel)
                .map_err(|error| Fault::external(error.to_string()))?;
            if data.voxel_count() != size.iter().product::<usize>() {
                return Err(Fault::TileExtent);
            }
            let mut samples = vec![0.0f64; data.voxel_count()];
            let no_data = reader.pyramid().channels()[channel].no_data();
            data.write_wide_values_absent_as_nan(no_data, &mut samples);
            for object in &members {
                let voxel = voxels[*object];
                let local = [0, 1, 2].map(|axis| (voxel[axis] - low[axis]) as usize);
                let index = local[0] + size[0] * (local[1] + size[1] * local[2]);
                let mut accumulator = SampleAccumulator::new();
                accumulator.push(samples[index]);
                values[*object * channels + channel] = accumulator.statistics();
            }
        }
    }
    Ok(IntensityTable::new(channels, values))
}
