use std::path::PathBuf;

use grana_base::exec::Cancel;
use grana_core::{
    Calibration, Extent, Intensity, Level, NoData, Spacing, VoxelData, VoxelFormat, VoxelSemantics,
};
use grana_format::archive::{Block, Channel as WriteChannel, Fill, ImageSpec};
use grana_image::{Image, Source};

use crate::Error;
use crate::compute::RegistrationCheckpoint;
use crate::fusion::{self, Sampler, View};
use crate::mosaic::{self, Offset, Overlap, Plane, Side};

const CANCELLED: &str = "the stitch was cancelled";

const REGISTRATION_SIDE: u32 = 1024;
const LEVEL_LIMIT: usize = 6;
const LEVEL_FLOOR: u32 = 32;

pub struct Request {
    pub tiles: Vec<Source>,
    pub output: PathBuf,
    pub rows: usize,
    pub columns: usize,
    pub channel: usize,
    pub series: usize,
    pub scene: bool,
    /// Recorded tile centres in µm, when the input carries stage coordinates.
    pub positions_um: Option<Vec<[f64; 2]>>,
}

impl Request {
    pub fn options(&self) -> crate::Options {
        crate::Options {
            rows: self.rows,
            columns: self.columns,
            channel: self.channel,
            series: self.series,
            scene: self.scene,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Prepare,
    Register,
    Restore,
    Write,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Self::Prepare => "prepare",
            Self::Register => "register",
            Self::Restore => "restore",
            Self::Write => "write",
        }
    }
}

pub struct Summary {
    width: u32,
    height: u32,
    depth: u32,
    channels: usize,
    frames: u32,
    series: usize,
    levels: usize,
    bytes: u64,
    decoded_bytes: u64,
    decode_requested_bytes: u64,
    plane_hits: u64,
    plane_built: u64,
    offsets: Vec<[f64; 2]>,
    centers_um: Vec<[f64; 2]>,
    sample: VoxelFormat,
    spacing: [f32; 3],
    resumed: u64,
    peak_gpu_bytes: u64,
    retries: u32,
}

impl Summary {
    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn depth(&self) -> u32 {
        self.depth
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn series(&self) -> usize {
        self.series
    }

    pub fn levels(&self) -> usize {
        self.levels
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn decoded_bytes(&self) -> u64 {
        self.decoded_bytes
    }

    pub fn decode_requested_bytes(&self) -> u64 {
        self.decode_requested_bytes
    }

    pub fn plane_hits(&self) -> u64 {
        self.plane_hits
    }

    pub fn plane_built(&self) -> u64 {
        self.plane_built
    }

    pub fn offsets(&self) -> &[[f64; 2]] {
        &self.offsets
    }

    pub fn spacing(&self) -> [f32; 3] {
        self.spacing
    }

    pub fn centers_um(&self) -> &[[f64; 2]] {
        &self.centers_um
    }

    pub fn sample(&self) -> VoxelFormat {
        self.sample
    }

    pub fn resumed(&self) -> u64 {
        self.resumed
    }

    pub fn peak_gpu_bytes(&self) -> u64 {
        self.peak_gpu_bytes
    }

    pub fn retries(&self) -> u32 {
        self.retries
    }

    pub(crate) fn from_parts(parts: SummaryParts) -> Self {
        Self {
            width: parts.width,
            height: parts.height,
            depth: parts.depth,
            channels: parts.channels,
            frames: parts.frames,
            series: parts.series,
            levels: parts.levels,
            bytes: parts.bytes,
            decoded_bytes: parts.decoded_bytes,
            decode_requested_bytes: parts.decode_requested_bytes,
            plane_hits: parts.plane_hits,
            plane_built: parts.plane_built,
            offsets: parts.offsets,
            centers_um: parts.centers_um,
            sample: parts.sample,
            spacing: parts.spacing,
            resumed: parts.resumed,
            peak_gpu_bytes: parts.peak_gpu_bytes,
            retries: parts.retries,
        }
    }
}

pub(crate) struct SummaryParts {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) depth: u32,
    pub(crate) channels: usize,
    pub(crate) frames: u32,
    pub(crate) series: usize,
    pub(crate) levels: usize,
    pub(crate) bytes: u64,
    pub(crate) decoded_bytes: u64,
    pub(crate) decode_requested_bytes: u64,
    pub(crate) plane_hits: u64,
    pub(crate) plane_built: u64,
    pub(crate) offsets: Vec<[f64; 2]>,
    pub(crate) centers_um: Vec<[f64; 2]>,
    pub(crate) sample: VoxelFormat,
    pub(crate) spacing: [f32; 3],
    pub(crate) resumed: u64,
    pub(crate) peak_gpu_bytes: u64,
    pub(crate) retries: u32,
}

pub fn stitch(
    request: &Request,
    cancel: &Cancel,
    progress: &mut dyn FnMut(Stage, usize, usize),
) -> Result<Summary, Error> {
    stitch_run(request, None, None, cancel, progress)
}

pub fn stitch_resumable(
    request: &Request,
    fingerprint: &str,
    resume: bool,
    cancel: &Cancel,
    progress: &mut dyn FnMut(Stage, usize, usize),
) -> Result<Summary, Error> {
    stitch_run(
        request,
        Some(grana_format::zarr::Resume::new(fingerprint, resume)),
        None,
        cancel,
        progress,
    )
}

pub fn stitch_resumable_budgeted(
    request: &Request,
    fingerprint: &str,
    resume: bool,
    memory_budget: Option<u64>,
    cancel: &Cancel,
    progress: &mut dyn FnMut(Stage, usize, usize),
) -> Result<Summary, Error> {
    stitch_run(
        request,
        Some(grana_format::zarr::Resume::new(fingerprint, resume)),
        memory_budget,
        cancel,
        progress,
    )
}

fn memory_detail(peak: u64, budget: u64) -> String {
    format!(
        "the stitch exceeded the memory budget: peak_memory_bytes={peak} budget_bytes={budget}; raise --memory-budget or process a smaller extent, then rerun with --resume"
    )
}

fn check_memory_budget(budget: Option<u64>) -> Result<Option<u64>, Error> {
    let Some(budget) = budget else {
        return Ok(None);
    };
    let peak = grana_base::log::memory::meter().peak;
    if peak > budget {
        return Err(Error::new(memory_detail(peak, budget)));
    }
    let live = grana_base::log::memory::meter().bytes;
    if live > budget {
        return Err(Error::new(memory_detail(live, budget)));
    }
    Ok(Some(budget.saturating_sub(live)))
}

fn stitch_run(
    request: &Request,
    checkpoint: Option<grana_format::zarr::Resume<'_>>,
    memory_budget: Option<u64>,
    cancel: &Cancel,
    progress: &mut dyn FnMut(Stage, usize, usize),
) -> Result<Summary, Error> {
    if cancel.cancelled() {
        return Err(Error::new(CANCELLED));
    }
    let manifest = crate::manifest::text(&request.tiles, request.options(), cancel)?;
    let sidecar = manifest
        .as_deref()
        .map(|text| (crate::manifest::FILE, text));
    let mut registration = match checkpoint {
        Some(resume) => Some(RegistrationCheckpoint::open(
            &request.output,
            resume.fingerprint(),
            resume.enabled(),
        )?),
        None => None,
    };
    let mosaic = Mosaic::new(request, cancel, progress, registration.as_mut())?;
    let name = request.output.file_stem().map_or_else(
        || "stitched".to_string(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    let levels = mosaic.levels();
    let channels = mosaic.channels();
    let writer_budget = check_memory_budget(memory_budget)?;
    let (bytes, resumed) = match request.scene {
        true => write_scene(
            request,
            &mosaic,
            sidecar,
            checkpoint,
            memory_budget,
            writer_budget,
            cancel,
            progress,
        )?,
        false => {
            let fill = |block: Block| -> Result<VoxelData, String> {
                assert_eq!(block.level, 0, "a stitched mosaic fills its finest level");
                if cancel.cancelled() {
                    return Err(CANCELLED.to_string());
                }
                if let Some(budget) = memory_budget {
                    let peak = grana_base::log::memory::meter().peak;
                    if peak > budget {
                        return Err(memory_detail(peak, budget));
                    }
                }
                let mut values = vec![0.0f32; block.voxels()];
                mosaic.fill(
                    block.frame,
                    block.channel,
                    block.origin,
                    block.extent,
                    &mut values,
                )?;
                Ok(to_sample(values, mosaic.sample))
            };
            let mut report = |done: usize, total: usize| progress(Stage::Write, done, total);
            let mut image = ImageSpec {
                name: &name,
                channels: &channels,
                levels: &levels,
                placement: mosaic.placement,
                frames: mosaic.frames,
                interval: Some(mosaic.interval),
                sample: mosaic.sample,
                calibration: mosaic.calibration,
                orientations: [None; 3],
                fill: Fill::FinestLevel(&fill),
                cancel,
                progress: &mut report,
                sidecar,
                metadata: &[],
            };
            let written = match checkpoint {
                Some(resume) => grana_format::zarr::write_image_resumable_budgeted(
                    &request.output,
                    &mut image,
                    resume,
                    writer_budget,
                ),
                None => grana_format::zarr::write_image_budgeted(
                    &request.output,
                    &mut image,
                    writer_budget,
                ),
            }
            .map_err(|error| Error::new(error.to_string()))?;
            (written.bytes(), written.resumed())
        }
    };
    if let Some(budget) = memory_budget {
        let peak = grana_base::log::memory::meter().peak;
        if peak > budget {
            return Err(Error::new(memory_detail(peak, budget)));
        }
    }
    if let Some(registration) = registration {
        registration.complete()?;
    }
    let (decoded_bytes, decode_requested_bytes, plane_hits, plane_built) = mosaic.decode_totals();
    Ok(Summary {
        peak_gpu_bytes: 0,
        retries: 0,
        width: mosaic.extent.x(),
        height: mosaic.extent.y(),
        depth: mosaic.extent.z(),
        channels: channels.len(),
        frames: mosaic.frames,
        series: request.series,
        levels: levels.len(),
        bytes,
        decoded_bytes,
        decode_requested_bytes,
        plane_hits,
        plane_built,
        offsets: mosaic.offsets(),
        centers_um: mosaic.centers_um.clone(),
        sample: mosaic.sample,
        spacing: mosaic.spacing.axes(),
        resumed: resumed + mosaic.registration_resumed as u64,
    })
}

#[allow(clippy::too_many_arguments)]
fn write_scene(
    request: &Request,
    mosaic: &Mosaic,
    sidecar: Option<(&str, &str)>,
    checkpoint: Option<grana_format::zarr::Resume<'_>>,
    memory_budget: Option<u64>,
    writer_budget: Option<u64>,
    cancel: &Cancel,
    progress: &mut dyn FnMut(Stage, usize, usize),
) -> Result<(u64, u64), Error> {
    let positions = &mosaic.positions[0];
    if mosaic
        .positions
        .iter()
        .skip(1)
        .any(|frame| frame != positions)
    {
        return Err(Error::new(
            "a scene stitch requires every frame to share one registration; stitch a single frame or write a fused image",
        ));
    }
    let mut writer = match checkpoint {
        Some(resume) => {
            grana_format::zarr::SceneWriter::resumable(&request.output, resume, writer_budget)
        }
        None => grana_format::zarr::SceneWriter::create_budgeted(&request.output, writer_budget),
    }
    .map_err(|error| Error::new(error.to_string()))?;
    if let Some((name, text)) = sidecar {
        writer.sidecar(name, text);
    }
    let total = mosaic.images.len();
    let spacing = mosaic.spacing.axes();
    let canvas = mosaic.extent;
    for (index, image) in mosaic.images.iter().enumerate() {
        if cancel.cancelled() {
            return Err(Error::new(CANCELLED));
        }
        progress(Stage::Write, index, total);
        writer.set_memory(
            memory_budget
                .map(|budget| budget.saturating_sub(grana_base::log::memory::meter().bytes)),
        );
        let extent = image.pyramid().level(0).extent();
        let offset = positions[index];
        let placement = [
            mosaic.placement[0]
                + ((offset.x - mosaic.min.x) as f32 - 0.5 * canvas.x() as f32
                    + 0.5 * extent.x() as f32)
                    * spacing[0],
            mosaic.placement[1]
                + ((offset.y - mosaic.min.y) as f32 - 0.5 * canvas.y() as f32
                    + 0.5 * extent.y() as f32)
                    * spacing[1],
            mosaic.placement[2],
        ];
        let tile_levels = levels_of(extent, mosaic.spacing);
        let base = image.pyramid().channels();
        let channels = (0..base.len())
            .map(|channel| {
                let info = &base[channel];
                let data = info.intensity();
                WriteChannel {
                    name: info.name(),
                    tint: info.tint(),
                    data,
                    window: info.display(),
                    background: info.statistics().background().clamp(data.min(), data.max()),
                    color_table: info.color_table(),
                    illumination: info.illumination(),
                    appearance: info.appearance(),
                    no_data: NoData::zero(mosaic.sample),
                    semantics: VoxelSemantics::Scalar,
                }
            })
            .collect::<Vec<_>>();
        let fill = |block: Block| -> Result<VoxelData, String> {
            assert_eq!(block.level, 0, "a scene tile fills its finest level");
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            if let Some(budget) = memory_budget {
                let peak = grana_base::log::memory::meter().peak;
                if peak > budget {
                    return Err(memory_detail(peak, budget));
                }
            }
            let ranges = [
                block.origin[0]..block.origin[0] + block.extent[0],
                block.origin[1]..block.origin[1] + block.extent[1],
                block.origin[2]..block.origin[2] + block.extent[2],
            ];
            let data = image
                .read_region(
                    block.frame,
                    0,
                    block.channel,
                    &ranges,
                    &grana_warp::Warp::IDENTITY,
                )
                .map_err(|error| error.to_string())?;
            let values = (0..block.voxels())
                .map(|voxel| data.value(voxel))
                .collect::<Vec<f32>>();
            Ok(to_sample(values, mosaic.sample))
        };
        let mut report = |_: usize, _: usize| {};
        let group = format!("tile-{index}");
        let mut spec = ImageSpec {
            name: &group,
            channels: &channels,
            levels: &tile_levels,
            placement,
            frames: mosaic.frames,
            interval: Some(mosaic.interval),
            sample: mosaic.sample,
            calibration: mosaic.calibration,
            orientations: [None; 3],
            fill: Fill::FinestLevel(&fill),
            cancel,
            progress: &mut report,
            sidecar: None,
            metadata: &[],
        };
        writer
            .image(&group, &mut spec)
            .map_err(|error| Error::new(error.to_string()))?;
        progress(Stage::Write, index + 1, total);
    }
    let resumed = writer.resumed();
    let bytes = writer
        .commit()
        .map_err(|error| Error::new(error.to_string()))?;
    Ok((bytes, resumed))
}

fn levels_of(extent: Extent, spacing: Spacing) -> Vec<grana_core::Level> {
    let mut levels = vec![grana_core::Level::new(extent, spacing)];
    while levels.len() < LEVEL_LIMIT {
        let coarser = levels[levels.len() - 1].coarser();
        let coarse = coarser.extent();
        if coarse.max_dimension() < LEVEL_FLOOR || coarse == levels[levels.len() - 1].extent() {
            break;
        }
        levels.push(coarser);
    }
    levels
}

struct Mosaic {
    images: Vec<Image>,
    positions: Vec<Vec<Offset>>,
    min: Offset,
    extent: Extent,
    spacing: Spacing,
    calibration: Calibration,
    placement: [f32; 3],
    frames: u32,
    interval: f32,
    sample: VoxelFormat,
    centers_um: Vec<[f64; 2]>,
    registration_resumed: usize,
}

struct Reader<'a> {
    image: &'a Image,
    time: u32,
    channel: usize,
}

impl<'a> Reader<'a> {
    fn of(image: &'a Image, time: u32, channel: usize) -> Self {
        Self {
            image,
            time,
            channel,
        }
    }
}

impl Sampler for Reader<'_> {
    fn extent(&self) -> Extent {
        self.image.pyramid().level(0).extent()
    }

    fn spacing(&self) -> Spacing {
        self.image.pyramid().level(0).spacing()
    }

    fn read(&self, ranges: &[std::ops::Range<u32>; 3]) -> Result<Vec<f32>, Error> {
        let data = self
            .image
            .read_region(
                self.time,
                0,
                self.channel,
                ranges,
                &grana_warp::Warp::IDENTITY,
            )
            .map_err(|error| Error::new(error.to_string()))?;
        let count = ranges.iter().map(|range| range.len()).product::<usize>();
        Ok((0..count).map(|index| data.value(index)).collect())
    }
}

impl Mosaic {
    fn new(
        request: &Request,
        cancel: &Cancel,
        progress: &mut dyn FnMut(Stage, usize, usize),
        mut registration: Option<&mut RegistrationCheckpoint>,
    ) -> Result<Self, Error> {
        if request.rows == 0 || request.columns == 0 {
            return Err(Error::new(
                "a tile grid holds at least one row and one column",
            ));
        }
        if request.rows * request.columns != request.tiles.len() {
            return Err(Error::new(format!(
                "the grid holds {} tiles and {} were given",
                request.rows * request.columns,
                request.tiles.len()
            )));
        }
        if request.tiles.len() < 2 {
            return Err(Error::new("a mosaic spans at least two tiles"));
        }
        let mut images = Vec::with_capacity(request.tiles.len());
        for source in &request.tiles {
            let image = Image::open_with_cache(source, None).map_err(|error| {
                Error::new(format!("failed to open {}: {error}", source.label()))
            })?;
            if !image.warp().identity() {
                return Err(Error::new(format!(
                    "{} carries a warp of its own, which a mosaic cannot compose",
                    source.label()
                )));
            }
            if image.selected() != source.series() {
                return Err(Error::new(format!(
                    "{} holds {} series and series {} was chosen",
                    source.label(),
                    image.series().len(),
                    source.series()
                )));
            }
            images.push(image);
        }
        let base = images[0].pyramid();
        if base.channels().iter().any(|channel| channel.indexed()) {
            return Err(Error::new(
                "a mosaic blends overlapping tiles by weight while a label channel carries indices; stitch the intensities of the tiles instead",
            ));
        }
        let extent = base.level(0).extent();
        let spacing = base.level(0).spacing();
        let channels = base.channel_count();
        let frames = base.frame_count();
        if request.channel >= channels {
            return Err(Error::new(format!(
                "the tiles hold {channels} channels and channel {} was chosen",
                request.channel
            )));
        }
        for (index, image) in images.iter().enumerate() {
            let pyramid = image.pyramid();
            let path = request.tiles[index].label();
            if pyramid.channel_count() != channels {
                return Err(Error::new(format!(
                    "{path} holds {} channels and the first tile holds {channels}",
                    pyramid.channel_count()
                )));
            }
            if pyramid.frame_count() != frames {
                return Err(Error::new(format!(
                    "{path} holds {} frames and the first tile holds {frames}",
                    pyramid.frame_count()
                )));
            }
            let level = pyramid.level(0);
            if level.extent() != extent {
                return Err(Error::new(format!(
                    "{path} covers another extent than the first tile"
                )));
            }
            if level.spacing() != spacing {
                return Err(Error::new(format!(
                    "{path} carries another voxel spacing than the first tile"
                )));
            }
            for (channel, (held, first)) in
                pyramid.channels().iter().zip(base.channels()).enumerate()
            {
                if held.name() != first.name() {
                    return Err(Error::new(format!(
                        "{path} names channel {} another way than the first tile",
                        channel + 1
                    )));
                }
            }
        }
        let recorded = match &request.positions_um {
            Some(centers) => {
                if centers.len() != request.tiles.len() {
                    return Err(Error::new(format!(
                        "the mosaic records {} tile positions for {} tiles",
                        centers.len(),
                        request.tiles.len()
                    )));
                }
                Some(recorded_offsets(centers, spacing)?)
            }
            None => None,
        };
        let mut registration_level = 0;
        while registration_level + 1 < base.level_count()
            && (base.level(registration_level).extent().x() > REGISTRATION_SIDE
                || base.level(registration_level).extent().y() > REGISTRATION_SIDE)
        {
            registration_level += 1;
        }
        let held = base.level(registration_level).spacing();
        let scale = [
            f64::from(held.x()) / f64::from(spacing.x()),
            f64::from(held.y()) / f64::from(spacing.y()),
        ];
        let calibration = base.calibration();
        let placement = base.placement();
        let sample = base.channels()[0].format();
        let interval = base.frame_interval();
        let mut solved = Vec::with_capacity(frames as usize);
        let mut registration_resumed = 0usize;
        progress(Stage::Register, 0, frames as usize);
        for time in 0..frames {
            if cancel.cancelled() {
                return Err(Error::new(CANCELLED));
            }
            let cached = match registration.as_deref() {
                Some(checkpoint) if checkpoint.contains(time) => Some(checkpoint.value(time)?),
                _ => None,
            };
            let solution = match (cached, &recorded) {
                (Some(text), _) => {
                    registration_resumed += 1;
                    decode_solution(&text)?
                }
                (None, Some(offsets)) => {
                    let solution = FrameSolution::Solved(offsets.clone());
                    if let Some(checkpoint) = registration.as_deref_mut() {
                        checkpoint.record(time, &encode_solution(&solution))?;
                    }
                    solution
                }
                (None, None) => {
                    let solution =
                        frame_positions(&images, request, time, registration_level, scale)
                            .map_err(|error| Error::new(format!("frame {}: {error}", time + 1)))?;
                    if let Some(checkpoint) = registration.as_deref_mut() {
                        checkpoint.record(time, &encode_solution(&solution))?;
                    }
                    solution
                }
            };
            solved.push(solution);
            progress(Stage::Register, time as usize + 1, frames as usize);
        }
        let positions = propagate(solved)?;
        let mut min = Offset::new(f64::INFINITY, f64::INFINITY);
        let mut max = Offset::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
        for positions in &positions {
            for offset in positions {
                min.x = min.x.min(offset.x);
                min.y = min.y.min(offset.y);
                max.x = max.x.max(offset.x + f64::from(extent.x()));
                max.y = max.y.max(offset.y + f64::from(extent.y()));
            }
        }
        let width = u32::try_from((max.x - min.x).ceil() as i64)
            .map_err(|_| Error::new("the mosaic is wider than the image format holds"))?;
        let height = u32::try_from((max.y - min.y).ceil() as i64)
            .map_err(|_| Error::new("the mosaic is taller than the image format holds"))?;
        let canvas = Extent::checked(width, height, extent.z())
            .ok_or_else(|| Error::new("the mosaic is wider than the image format holds"))?;
        let origin = positions[0][0];
        let shift = [
            spacing.x()
                * (0.5 * width as f32 - (origin.x - min.x) as f32 - 0.5 * extent.x() as f32),
            spacing.y()
                * (0.5 * height as f32 - (origin.y - min.y) as f32 - 0.5 * extent.y() as f32),
            0.0,
        ];
        let placement = [
            placement[0] + shift[0],
            placement[1] + shift[1],
            placement[2],
        ];
        let centers_um = positions[0]
            .iter()
            .map(|offset| {
                [
                    f64::from(placement[0])
                        + (offset.x - min.x + 0.5 * f64::from(extent.x()) - 0.5 * f64::from(width))
                            * f64::from(spacing.x()),
                    f64::from(placement[1])
                        + (offset.y - min.y + 0.5 * f64::from(extent.y())
                            - 0.5 * f64::from(height))
                            * f64::from(spacing.y()),
                ]
            })
            .collect();
        Ok(Self {
            images,
            positions,
            min,
            extent: canvas,
            spacing,
            calibration,
            placement,
            frames,
            interval,
            sample,
            centers_um,
            registration_resumed,
        })
    }

    fn levels(&self) -> Vec<Level> {
        let mut levels = vec![Level::new(self.extent, self.spacing)];
        while levels.len() < LEVEL_LIMIT {
            let coarser = levels[levels.len() - 1].coarser();
            let extent = coarser.extent();
            if extent.max_dimension() < LEVEL_FLOOR || extent == levels[levels.len() - 1].extent() {
                break;
            }
            levels.push(coarser);
        }
        levels
    }

    fn channels(&self) -> Vec<WriteChannel<'_>> {
        let base = self.images[0].pyramid().channels();
        (0..base.len())
            .map(|channel| {
                let merged = |pick: fn(&grana_core::ChannelInfo) -> Intensity| {
                    self.images
                        .iter()
                        .map(|image| pick(&image.pyramid().channels()[channel]))
                        .reduce(|held, value| {
                            Intensity::new(held.min().min(value.min()), held.max().max(value.max()))
                        })
                        .expect("a mosaic holds a tile")
                };
                WriteChannel {
                    name: base[channel].name(),
                    tint: base[channel].tint(),
                    data: merged(grana_core::ChannelInfo::intensity),
                    window: merged(grana_core::ChannelInfo::display),
                    background: self
                        .images
                        .iter()
                        .map(|image| {
                            image.pyramid().channels()[channel]
                                .statistics()
                                .background()
                        })
                        .fold(f32::INFINITY, f32::min),
                    color_table: base[channel].color_table(),
                    illumination: base[channel].illumination(),
                    appearance: base[channel].appearance(),
                    no_data: NoData::zero(self.sample),
                    semantics: VoxelSemantics::Scalar,
                }
            })
            .collect()
    }

    fn offsets(&self) -> Vec<[f64; 2]> {
        self.positions[0]
            .iter()
            .map(|offset| [offset.x - self.min.x, offset.y - self.min.y])
            .collect()
    }

    fn decode_totals(&self) -> (u64, u64, u64, u64) {
        let mut decoded = 0u64;
        let mut requested = 0u64;
        let mut hits = 0u64;
        let mut built = 0u64;
        for image in &self.images {
            if let Some(decode) = image.decode() {
                decoded += decode.decoded_bytes();
                requested += decode.requested_bytes();
            }
            let reuse = image.plane_reuse();
            hits += reuse.hits;
            built += reuse.built;
        }
        (decoded, requested, hits, built)
    }

    fn fill(
        &self,
        time: u32,
        channel: usize,
        origin: [u32; 3],
        length: [u32; 3],
        out: &mut [f32],
    ) -> Result<(), String> {
        let sources = self
            .images
            .iter()
            .map(|image| Reader::of(image, time, channel))
            .collect::<Vec<_>>();
        let positions = &self.positions[time as usize];
        let views = sources
            .iter()
            .zip(positions)
            .map(|(source, offset)| {
                let corner = [
                    (offset.x - self.min.x) as f32 * self.spacing.x(),
                    (offset.y - self.min.y) as f32 * self.spacing.y(),
                    0.0,
                ];
                View::new(source, corner, grana_warp::Warp::IDENTITY, true)
            })
            .collect::<Vec<_>>();
        let grid = fusion::Grid::new([0.0; 3], self.spacing);
        fusion::blend(&grid, fusion::Region::new(origin, length), &views, out)
            .map_err(|error| error.to_string())
    }
}

fn recorded_offsets(centers: &[[f64; 2]], spacing: Spacing) -> Result<Vec<Offset>, Error> {
    let (sx, sy) = (f64::from(spacing.x()), f64::from(spacing.y()));
    if !(sx > 0.0 && sy > 0.0) {
        return Err(Error::new(
            "the tiles need a positive horizontal voxel spacing to place recorded positions",
        ));
    }
    let min_x = centers
        .iter()
        .map(|center| center[0])
        .fold(f64::INFINITY, f64::min);
    let min_y = centers
        .iter()
        .map(|center| center[1])
        .fold(f64::INFINITY, f64::min);
    if !(min_x.is_finite() && min_y.is_finite()) {
        return Err(Error::new("the recorded tile positions are not finite"));
    }
    Ok(centers
        .iter()
        .map(|center| {
            Offset::new(
                ((center[0] - min_x) / sx).round(),
                ((center[1] - min_y) / sy).round(),
            )
        })
        .collect())
}

pub(crate) fn at_series(source: &Source, series: usize) -> Source {
    match source {
        Source::File {
            path, group: None, ..
        } => Source::file_series(path.clone(), series),
        Source::Remote {
            url, group: None, ..
        } => Source::remote_series(url.clone(), series),
        held => held.clone(),
    }
}

fn plane(image: &Image, time: u32, level: usize, channel: usize) -> Result<Plane, Error> {
    let extent = image.pyramid().level(level).extent();
    let ranges = [0..extent.x(), 0..extent.y(), 0..extent.z()];
    let data = image
        .read_region(time, level, channel, &ranges, &grana_warp::Warp::IDENTITY)
        .map_err(|error| Error::new(error.to_string()))?;
    let pixels = extent.x() as usize * extent.y() as usize;
    let mut values = vec![f32::NEG_INFINITY; pixels];
    for slab in 0..extent.z() as usize {
        for (index, slot) in values.iter_mut().enumerate() {
            let value = data.value(slab * pixels + index);
            if value > *slot {
                *slot = value;
            }
        }
    }
    Ok(Plane::new(extent.x() as usize, extent.y() as usize, values))
}

enum FrameSolution {
    Blank,
    Solved(Vec<Offset>),
}

fn encode_solution(solution: &FrameSolution) -> String {
    match solution {
        FrameSolution::Blank => "blank".to_string(),
        FrameSolution::Solved(offsets) => offsets
            .iter()
            .map(|offset| format!("{},{}", offset.x, offset.y))
            .collect::<Vec<_>>()
            .join(";"),
    }
}

fn decode_solution(text: &str) -> Result<FrameSolution, Error> {
    let text = text.trim();
    if text == "blank" {
        return Ok(FrameSolution::Blank);
    }
    if text.is_empty() {
        return Err(Error::new(
            "the registration checkpoint holds an empty frame solution",
        ));
    }
    let mut offsets = Vec::new();
    for part in text.split(';') {
        let Some((x, y)) = part.split_once(',') else {
            return Err(Error::new(format!(
                "the registration checkpoint holds the invalid offset {part}"
            )));
        };
        let x = x.parse::<f64>().map_err(|_| {
            Error::new(format!(
                "the registration checkpoint holds the invalid offset {part}"
            ))
        })?;
        let y = y.parse::<f64>().map_err(|_| {
            Error::new(format!(
                "the registration checkpoint holds the invalid offset {part}"
            ))
        })?;
        if !x.is_finite() || !y.is_finite() {
            return Err(Error::new(format!(
                "the registration checkpoint holds a non-finite offset {part}"
            )));
        }
        offsets.push(Offset::new(x, y));
    }
    Ok(FrameSolution::Solved(offsets))
}

fn frame_positions(
    images: &[Image],
    request: &Request,
    time: u32,
    registration: usize,
    scale: [f64; 2],
) -> Result<FrameSolution, Error> {
    let planes = (0..images.len())
        .map(|index| plane(&images[index], time, registration, request.channel))
        .collect::<Result<Vec<_>, Error>>()?;
    if planes.iter().all(flat) {
        return Ok(FrameSolution::Blank);
    }
    let mut specs = Vec::new();
    for row in 0..request.rows {
        for column in 0..request.columns {
            let tile = row * request.columns + column;
            if column + 1 < request.columns {
                specs.push((tile, tile + 1, Side::Right));
            }
            if row + 1 < request.rows {
                specs.push((tile, tile + request.columns, Side::Below));
            }
        }
    }
    let overlaps = mosaic::parallel_map(&specs, |spec| {
        Overlap::new(spec.0, spec.1, spec.2, &planes[spec.0], &planes[spec.1])
    })
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    let solved = mosaic::solve(request.rows, request.columns, &overlaps)?;
    Ok(FrameSolution::Solved(
        solved
            .iter()
            .map(|offset| Offset::new(offset.x * scale[0], offset.y * scale[1]))
            .collect(),
    ))
}

fn to_sample(values: Vec<f32>, format: VoxelFormat) -> VoxelData {
    match format {
        VoxelFormat::U8 => VoxelData::U8(
            values
                .iter()
                .map(|v| v.round().clamp(0.0, f32::from(u8::MAX)) as u8)
                .collect(),
        ),
        VoxelFormat::U16 => VoxelData::U16(
            values
                .iter()
                .map(|v| v.round().clamp(0.0, f32::from(u16::MAX)) as u16)
                .collect(),
        ),
        VoxelFormat::U32 => VoxelData::U32(
            values
                .iter()
                .map(|v| v.round().clamp(0.0, u32::MAX as f32) as u32)
                .collect(),
        ),
        VoxelFormat::U64 => VoxelData::U64(
            values
                .iter()
                .map(|v| v.round().clamp(0.0, u64::MAX as f32) as u64)
                .collect(),
        ),
        VoxelFormat::I8 => VoxelData::I8(
            values
                .iter()
                .map(|v| v.round().clamp(f32::from(i8::MIN), f32::from(i8::MAX)) as i8)
                .collect(),
        ),
        VoxelFormat::I16 => VoxelData::I16(
            values
                .iter()
                .map(|v| v.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16)
                .collect(),
        ),
        VoxelFormat::I32 => VoxelData::I32(
            values
                .iter()
                .map(|v| v.round().clamp(i32::MIN as f32, i32::MAX as f32) as i32)
                .collect(),
        ),
        VoxelFormat::I64 => VoxelData::I64(
            values
                .iter()
                .map(|v| v.round().clamp(i64::MIN as f32, i64::MAX as f32) as i64)
                .collect(),
        ),
        VoxelFormat::F32 => VoxelData::F32(values),
        VoxelFormat::F64 => VoxelData::F64(values.into_iter().map(f64::from).collect()),
    }
}

fn flat(plane: &Plane) -> bool {
    let low = plane.values().iter().copied().fold(f32::INFINITY, f32::min);
    let high = plane
        .values()
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    !(high.is_finite() && low.is_finite() && high > low)
}

fn propagate(solved: Vec<FrameSolution>) -> Result<Vec<Vec<Offset>>, Error> {
    let Some(seed) = solved
        .iter()
        .position(|frame| matches!(frame, FrameSolution::Solved(_)))
    else {
        return Err(Error::new("every frame carries no signal to register"));
    };
    let mut last = match &solved[seed] {
        FrameSolution::Solved(offsets) => offsets.clone(),
        FrameSolution::Blank => unreachable!("the seed frame carries solved offsets"),
    };
    let mut positions = solved;
    for slot in positions.iter_mut().take(seed) {
        *slot = FrameSolution::Solved(last.clone());
    }
    for slot in positions.iter_mut().skip(seed) {
        match slot {
            FrameSolution::Solved(held) => last = held.clone(),
            FrameSolution::Blank => *slot = FrameSolution::Solved(last.clone()),
        }
    }
    Ok(positions
        .into_iter()
        .map(|slot| match slot {
            FrameSolution::Solved(offsets) => offsets,
            FrameSolution::Blank => unreachable!("every blank frame inherits offsets"),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stitch_scene_resumes_verified_member_chunks_after_interruption() {
        let root =
            std::env::temp_dir().join(format!("grana-stitch-scene-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let spec = root.join("tile.toml");
        std::fs::write(
            &spec,
            "name = \"tile\"\nextent = [300, 300, 1]\nspacing = [1.0, 1.0, 1.0]\nformat = \"u8\"\nsignal = { kind = \"plane\", axis = \"x\", frequency = 1.0, baseline = 0.1, amplitude = 0.8 }\n",
        )
        .unwrap();
        let first = root.join("a.ome.zarr");
        let second = root.join("b.ome.zarr");
        grana_image::synth::synthesize_file(&spec, &first).unwrap();
        grana_image::synth::synthesize_file(&spec, &second).unwrap();
        let tiles = vec![
            Source::file_series(first, 0),
            Source::file_series(second, 0),
        ];
        let output = root.join("scene-resumed.ome.zarr");
        let request = Request {
            tiles: tiles.clone(),
            output: output.clone(),
            rows: 1,
            columns: 2,
            channel: 0,
            series: 0,
            scene: true,
            positions_um: None,
        };
        let options = request.options();
        let fingerprint = crate::fingerprint(&tiles, options, &Cancel::new()).unwrap();
        let stop = Cancel::new();
        let trigger = stop.clone();
        let interrupted = stitch_resumable_budgeted(
            &request,
            &fingerprint,
            false,
            None,
            &stop,
            &mut |stage, done, _| {
                if stage == Stage::Write && done >= 1 {
                    trigger.trigger();
                }
            },
        );
        assert!(interrupted.is_err());
        assert!(!output.exists());
        assert!(crate::saved_registration(&output, &fingerprint) >= 1);
        let chunks = grana_format::zarr::resume_chunks(&output, &fingerprint);
        assert!(
            chunks >= 1,
            "the interrupted scene recorded {chunks} chunks"
        );
        let mut progress = |_: Stage, _: usize, _: usize| {};
        let summary = stitch_resumable_budgeted(
            &request,
            &fingerprint,
            true,
            Some(512 << 20),
            &Cancel::new(),
            &mut progress,
        )
        .unwrap();
        assert!(
            summary.resumed() as usize > chunks,
            "resumed {} for {chunks} chunks",
            summary.resumed()
        );
        assert_eq!(grana_format::zarr::resume_chunks(&output, &fingerprint), 0);
        let report = grana_format::zarr::validate_store(&output).unwrap();
        let scene = report.scene().expect("the stitch scene reports its graph");
        assert_eq!(scene.members().len(), 2);
        assert!(scene.members().iter().all(|member| member.connected()));
        let _ = std::fs::remove_dir_all(&root);
    }
}
