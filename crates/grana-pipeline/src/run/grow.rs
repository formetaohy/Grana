use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

use grana_analysis::{CellField, CellSeed, GrowField, Growth, cell_band, cell_level};
use grana_object::{CellParams, CellSet, ObjectIdSource, Roi, SurfaceSet};
use grana_scene::{Drifts, ObjectFrame, ObjectSource};
use grana_volume::Region;
use grana_warp::Warp;

use crate::channels::Channels;
use crate::event::Event;
use crate::run::domain::Domain;
use crate::run::labelled;
use crate::run::level::Leveling;

pub struct GrowRequest {
    channel: usize,
    ids: ObjectIdSource,
    params: CellParams,
    region: Region,
    drifts: Drifts,
    roi: Option<Roi>,
    sources: ObjectSource,
}

impl GrowRequest {
    pub fn new(
        channel: usize,
        ids: ObjectIdSource,
        params: CellParams,
        region: Region,
        drifts: Drifts,
        roi: Option<Roi>,
        sources: ObjectSource,
    ) -> Self {
        Self {
            channel,
            ids,
            params,
            region,
            drifts,
            roi,
            sources,
        }
    }
}

struct Field<'a> {
    reader: &'a Channels,
    time: u32,
    level: usize,
    channel: usize,
    no_data: Option<grana_volume::NoData>,
    warp: &'a Warp,
    leveling: &'a Leveling,
}

impl CellField for Field<'_> {
    fn values(&self, ranges: &[Range<u32>; 3]) -> Result<Vec<f32>, String> {
        let values = self
            .reader
            .read_region(self.time, self.level, self.channel, ranges, self.warp)
            .map_err(|error| error.to_string())?;
        Ok(self.leveling.apply(&values, self.no_data))
    }
}

pub fn grow(
    reader: &Channels,
    request: GrowRequest,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) -> Result<(), String> {
    let pyramid = reader.pyramid();
    if request.channel >= pyramid.channel_count() {
        return Err(format!(
            "the dataset has {} channels but channel {} was requested",
            pyramid.channel_count(),
            request.channel
        ));
    }
    if pyramid.channels()[request.channel].intensity().span() <= 0.0 {
        return Err("the cell membrane channel has no intensity range".to_string());
    }
    let mut radius = 0.0f32;
    for time in 0..request.sources.frames() {
        let Some(frame) = request.sources.frame(time) else {
            continue;
        };
        if !matches!(frame.as_ref(), ObjectFrame::Surfaces(_)) {
            return Err("the cells grow from a surface object set".to_string());
        }
        for detection in frame.detections() {
            radius = radius.max(detection.radius());
        }
    }
    let frames = pyramid.frame_count();
    let total = frames as usize;
    sink(Event::Progress {
        time: 0,
        done: 0,
        total,
    });
    if !(radius.is_finite() && radius > 0.0) {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        sink(Event::Done);
        return Ok(());
    }
    let Some(level) = cell_level(pyramid, request.region, request.params, radius) else {
        return Err("the dataset is too large to grow cells at any resolution level".to_string());
    };
    let info = pyramid.level(level);
    grana_analysis::applied::nucleus(info.spacing(), request.params.grain()).report("cell grain");
    let ranges = request
        .region
        .voxel_range(info)
        .ok_or_else(|| "the cell growth region overlaps no voxel".to_string())?;
    let band = cell_band(
        info,
        &ranges,
        request.params,
        request.params.reach() * radius,
    );
    let domain = Domain::new(request.region, info);
    let channels = pyramid.channel_count();
    let width = ranges[0].end - ranges[0].start;
    let height = ranges[1].end - ranges[1].start;
    for time in 0..frames {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(frame) = request.sources.frame(time) else {
            continue;
        };
        let ObjectFrame::Surfaces(nuclei) = frame.as_ref() else {
            return Err("the cells grow from a surface object set".to_string());
        };
        if nuclei.is_empty() {
            continue;
        }
        let mask = domain.mask(request.roi.as_ref(), time)?;
        let warp = request.drifts.warp(request.channel, time);
        let leveling = Leveling::at(
            reader,
            time,
            request.channel,
            level,
            &ranges,
            mask.as_ref(),
            warp,
        )?;
        let seeds = frame
            .detections()
            .into_iter()
            .map(|detection| CellSeed::new(detection.centroid(), detection.radius()))
            .collect::<Vec<_>>();
        let field = Field {
            reader,
            time,
            level,
            channel: request.channel,
            no_data: reader.pyramid().channels()[request.channel].no_data(),
            warp,
            leveling: &leveling,
        };
        let Some(mut growth) = Growth::new(
            GrowField {
                level: info,
                ranges: ranges.clone(),
                params: request.params,
                band,
                mask: mask.as_ref(),
                seeds: &seeds,
            },
            &field,
            cancel,
        )?
        else {
            sink(Event::Progress {
                time,
                done: time as usize + 1,
                total,
            });
            continue;
        };
        let mut surfaces = labelled::Surfaces::new(level, info, &reader.no_data());
        let mut halted = false;
        for index in 0..growth.bands() {
            if cancel.load(Ordering::Relaxed) {
                halted = true;
                break;
            }
            let Some(band) = growth.band(index)? else {
                halted = true;
                break;
            };
            let extent = [
                ranges[0].clone(),
                ranges[1].clone(),
                band.start()..band.start() + band.planes(),
            ];
            let mut data = Vec::with_capacity(channels);
            for channel in 0..channels {
                data.push(
                    reader
                        .read_region(
                            time,
                            level,
                            channel,
                            &extent,
                            request.drifts.warp(channel, time),
                        )
                        .map_err(|error| error.to_string())?,
                );
            }
            let span = (band.labels().len() / (width as usize * height as usize)) as u32;
            let truncated = grana_analysis::truncated_objects(
                band.labels(),
                [ranges[0].start, ranges[1].start, band.start()],
                [width, height, band.core()],
                [width, height, span],
                |cell| {
                    (0..3).any(|axis| {
                        cell[axis] < ranges[axis].start || cell[axis] >= ranges[axis].end
                    }) || mask.as_ref().is_some_and(|mask| !mask.contains_cell(cell))
                },
            );
            surfaces.push(
                [ranges[0].start, ranges[1].start, band.start()],
                [width, height, band.core()],
                band.labels(),
                &data,
                &truncated,
            );
        }
        if halted {
            return Ok(());
        }
        let Some(bodies) = surfaces.finish() else {
            sink(Event::Progress {
                time,
                done: time as usize + 1,
                total,
            });
            continue;
        };
        let cells = cells(nuclei, bodies, &growth.nuclei());
        sink(Event::Frame {
            time,
            frame: ObjectFrame::Cells(cells).committed(&request.ids),
        });
        sink(Event::Progress {
            time,
            done: time as usize + 1,
            total,
        });
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    sink(Event::Done);
    Ok(())
}

fn cells(nuclei: &SurfaceSet, bodies: SurfaceSet, grown: &[usize]) -> CellSet {
    assert_eq!(
        bodies.object_count(),
        grown.len(),
        "every grown body holds its nucleus"
    );
    let held = grown
        .iter()
        .map(|nucleus| nuclei.objects()[*nucleus])
        .collect::<Vec<_>>();
    let ids = grown
        .iter()
        .map(|nucleus| {
            nuclei
                .id(*nucleus)
                .expect("a grown cell names the nucleus it grew from")
        })
        .collect::<Vec<_>>();
    CellSet::new(bodies, held, ids)
}
