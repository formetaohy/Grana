use std::path::PathBuf;

use grana_archive::{Block, Channel as WriteChannel, Fill, ImageSpec};
use grana_exec::Cancel;
use grana_image::{Image, Source};
use grana_volume::{
    Calibration, Extent, Intensity, Level, NoData, Spacing, VoxelData, VoxelFormat, VoxelSemantics,
};

use crate::Error;
use crate::compute::RegistrationCheckpoint;
use crate::fusion::{self, Sampler, View};
use crate::mosaic::{self, Edge, Offset, Plane, Side};

const CANCELLED: &str = "the stitch was cancelled";

const REGISTRATION_SIDE: u32 = 1024;
const FEATHER: f32 = 32.0;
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
    offsets: Vec<[i64; 2]>,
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

    pub fn offsets(&self) -> &[[i64; 2]] {
        &self.offsets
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
    pub(crate) offsets: Vec<[i64; 2]>,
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
    let peak = grana_log::memory::meter().peak;
    if peak > budget {
        return Err(Error::new(memory_detail(peak, budget)));
    }
    let live = grana_log::memory::meter().bytes;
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
                    let peak = grana_log::memory::meter().peak;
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
                Ok(VoxelData::F32(values))
            };
            let mut report = |done: usize, total: usize| progress(Stage::Write, done, total);
            let mut image = ImageSpec {
                name: &name,
                channels: &channels,
                levels: &levels,
                placement: mosaic.placement,
                frames: mosaic.frames,
                interval: Some(mosaic.interval),
                sample: grana_volume::VoxelFormat::F32,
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
        let peak = grana_log::memory::meter().peak;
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
            memory_budget.map(|budget| budget.saturating_sub(grana_log::memory::meter().bytes)),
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
                    no_data: NoData::zero(VoxelFormat::F32),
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
                let peak = grana_log::memory::meter().peak;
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
            Ok(VoxelData::F32(values))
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
            sample: grana_volume::VoxelFormat::F32,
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

fn levels_of(extent: Extent, spacing: Spacing) -> Vec<grana_volume::Level> {
    let mut levels = vec![grana_volume::Level::new(extent, spacing)];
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
    feather: f32,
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
            let source = at_series(source, request.series);
            let image = Image::open_with_cache(&source, None).map_err(|error| {
                Error::new(format!("failed to open {}: {error}", source.label()))
            })?;
            if !image.warp().identity() {
                return Err(Error::new(format!(
                    "{} carries a warp of its own, which a mosaic cannot compose",
                    source.label()
                )));
            }
            if image.selected() != request.series {
                return Err(Error::new(format!(
                    "{} holds {} series and series {} was chosen",
                    source.label(),
                    image.series().len(),
                    request.series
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
            let solution = match cached {
                Some(text) => {
                    registration_resumed += 1;
                    decode_solution(&text)?
                }
                None => {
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
        let mut min = Offset::new(i64::MAX, i64::MAX);
        let mut max = Offset::new(i64::MIN, i64::MIN);
        for positions in &positions {
            for offset in positions {
                min.x = min.x.min(offset.x);
                min.y = min.y.min(offset.y);
                max.x = max.x.max(offset.x + i64::from(extent.x()));
                max.y = max.y.max(offset.y + i64::from(extent.y()));
            }
        }
        let width = u32::try_from(max.x - min.x)
            .map_err(|_| Error::new("the mosaic is wider than the image format holds"))?;
        let height = u32::try_from(max.y - min.y)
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
        let feather = (extent.x().min(extent.y()) as f32 / 8.0).clamp(1.0, FEATHER);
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
            feather,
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
                let merged = |pick: fn(&grana_volume::ChannelInfo) -> Intensity| {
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
                    data: merged(grana_volume::ChannelInfo::intensity),
                    window: merged(grana_volume::ChannelInfo::display),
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
                    no_data: NoData::zero(VoxelFormat::F32),
                    semantics: VoxelSemantics::Scalar,
                }
            })
            .collect()
    }

    fn offsets(&self) -> Vec<[i64; 2]> {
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
                View::new(source, corner, grana_warp::Warp::IDENTITY, self.feather)
            })
            .collect::<Vec<_>>();
        let grid = fusion::Grid::new([0.0; 3], self.spacing);
        fusion::blend(&grid, fusion::Region::new(origin, length), &views, out)
            .map_err(|error| error.to_string())
    }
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
        let x = x.parse::<i64>().map_err(|_| {
            Error::new(format!(
                "the registration checkpoint holds the invalid offset {part}"
            ))
        })?;
        let y = y.parse::<i64>().map_err(|_| {
            Error::new(format!(
                "the registration checkpoint holds the invalid offset {part}"
            ))
        })?;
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
    let mut edges = Vec::new();
    for row in 0..request.rows {
        for column in 0..request.columns {
            let tile = row * request.columns + column;
            if column + 1 < request.columns {
                let next = tile + 1;
                let offset = mosaic::estimate(&planes[tile], &planes[next], Side::Right).map_err(
                    |error| {
                        Error::new(format!(
                            "the tiles {} and {} do not register: {error}",
                            tile + 1,
                            next + 1
                        ))
                    },
                )?;
                edges.push(Edge::new(tile, next, offset));
            }
            if row + 1 < request.rows {
                let next = tile + request.columns;
                let offset = mosaic::estimate(&planes[tile], &planes[next], Side::Below).map_err(
                    |error| {
                        Error::new(format!(
                            "the tiles {} and {} do not register: {error}",
                            tile + 1,
                            next + 1
                        ))
                    },
                )?;
                edges.push(Edge::new(tile, next, offset));
            }
        }
    }
    let solved = mosaic::solve(images.len(), &edges)?;
    Ok(FrameSolution::Solved(
        solved
            .iter()
            .map(|offset| {
                Offset::new(
                    (offset.x as f64 * scale[0]).round() as i64,
                    (offset.y as f64 * scale[1]).round() as i64,
                )
            })
            .collect(),
    ))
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
    use std::path::Path;

    #[test]
    fn stitch_resume_reuses_verified_registration_frames_and_removes_checkpoints() {
        let root = std::env::temp_dir().join(format!("grana-stitch-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/data/nikon_brightfield.nd2");
        let first = root.join("a.nd2");
        let second = root.join("b.nd2");
        std::fs::copy(&source, &first).unwrap();
        std::fs::copy(&source, &second).unwrap();
        let tiles = vec![
            Source::file_series(first, 0),
            Source::file_series(second, 0),
        ];
        let request = Request {
            tiles: tiles.clone(),
            output: root.join("stitched.ome.zarr"),
            rows: 1,
            columns: 2,
            channel: 0,
            series: 0,
            scene: false,
        };
        let cancel = Cancel::new();
        let fingerprint = crate::fingerprint(
            &tiles,
            crate::Options {
                rows: 1,
                columns: 2,
                channel: 0,
                series: 0,
                scene: false,
            },
            &cancel,
        )
        .unwrap();
        let interrupted = {
            let stop = cancel.clone();
            let mut progress = |stage: Stage, _: usize, _: usize| {
                if stage == Stage::Write {
                    stop.trigger();
                }
            };
            stitch_resumable(&request, &fingerprint, false, &cancel, &mut progress)
        };
        assert!(interrupted.is_err());
        let registration = crate::compute::saved_registration(&request.output, &fingerprint);
        assert!(registration > 0);
        let mut progress = |_: Stage, _: usize, _: usize| {};
        let summary =
            stitch_resumable(&request, &fingerprint, true, &Cancel::new(), &mut progress).unwrap();
        assert!(summary.resumed() >= registration as u64);
        assert_eq!(
            crate::compute::saved_registration(&request.output, &fingerprint),
            0
        );
        let _ = std::fs::remove_dir_all(&root);
    }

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
        grana_synth::synthesize_file(&spec, &first).unwrap();
        grana_synth::synthesize_file(&spec, &second).unwrap();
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

    #[test]
    fn stitch_scene_writes_placed_tile_members_and_validates() {
        let root = std::env::temp_dir().join(format!("grana-stitch-scene-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/data/nikon_brightfield.nd2");
        let first = root.join("a.nd2");
        let second = root.join("b.nd2");
        std::fs::copy(&source, &first).unwrap();
        std::fs::copy(&source, &second).unwrap();
        let tiles = vec![
            Source::file_series(first, 0),
            Source::file_series(second, 0),
        ];
        let output = root.join("scene.ome.zarr");
        let request = Request {
            tiles,
            output: output.clone(),
            rows: 1,
            columns: 2,
            channel: 0,
            series: 0,
            scene: true,
        };
        let mut progress = |_: Stage, _: usize, _: usize| {};
        let summary = stitch(&request, &Cancel::new(), &mut progress).unwrap();
        assert!(summary.bytes() > 0);
        let report = grana_format::zarr::validate_store(&output).unwrap();
        let scene = report.scene().expect("the stitch scene reports its graph");
        assert_eq!(scene.systems().len(), 1);
        assert_eq!(scene.transforms().len(), 2);
        assert_eq!(scene.members().len(), 2);
        assert!(scene.members().iter().all(|member| member.connected()));
        assert_eq!(
            scene
                .members()
                .iter()
                .map(|member| member.path())
                .collect::<Vec<_>>(),
            vec!["tile-0", "tile-1"]
        );
        let image = grana_format::zarr::Image::open(&output).unwrap();
        assert_eq!(
            image.pyramid().level(0).extent(),
            grana_volume::Extent::new(summary.width(), summary.height(), summary.depth())
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
