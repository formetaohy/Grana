use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use grana_core::{
    Calibration, Census, ChannelInfo, Extent, Illumination, Intensity, Level, Measured, NoData,
    Pyramid, Spacing, Statistics, VoxelData, VoxelFormat, VoxelSemantics, name_of, tint_for_name,
    tint_of,
};

use crate::ome::{Image as OmeImage, StagePosition, TiffData};

use crate::tiff::directory::{self, Directory};
use crate::tiff::error::Error;
use crate::tiff::fileset::{File, Fileset};
use crate::tiff::imagej::ImageJ;
use crate::tiff::page::{Access, Page, Plane, Scratch, Source as PageSource};
use crate::tiff::planes::{Dialect, Planes};
use crate::tiff::store::Store;
use crate::tiff::tag::{
    TAG_IMAGE_DESCRIPTION, TAG_RESOLUTION_UNIT, TAG_X_RESOLUTION, TAG_Y_RESOLUTION,
};

const RED: [f32; 3] = [1.0, 0.0, 0.0];
const GREEN: [f32; 3] = [0.0, 1.0, 0.0];
const BLUE: [f32; 3] = [0.0, 0.0, 1.0];

const MASK: u64 = 4;

const MPP: &str = "MPP";

const DEFAULT_ORDER: &str = "XYZCT";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Series {
    extent: Extent,
    channels: usize,
    frames: u32,
    name: Option<String>,
}

impl Series {
    fn new(extent: Extent, channels: usize, frames: u32, name: Option<String>) -> Self {
        Self {
            extent,
            channels,
            frames,
            name,
        }
    }

    pub fn extent(&self) -> Extent {
        self.extent
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

pub struct Image {
    path: PathBuf,
    name: String,
    pyramid: Pyramid,
    levels: Vec<LevelPages>,
    series: Vec<Series>,
    files: Fileset,
    stamp: u64,
    annotations: Vec<(String, String)>,
}

struct LevelPages {
    extent: Extent,
    planes: Planes,
    slots: Vec<Slot>,
    depth: usize,
    format: VoxelFormat,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Slot {
    file: usize,
    page: usize,
}

struct Request {
    access: Access,
    time: u32,
    level: usize,
    channel: u32,
    x: Range<u32>,
    y: Range<u32>,
    z: Range<u32>,
}

impl Image {
    pub fn open(path: &Path, series: usize) -> Result<Self, Error> {
        Self::open_with_pages(path, series, false)
    }

    pub fn open_time_pages(path: &Path, series: usize) -> Result<Self, Error> {
        Self::open_with_pages(path, series, true)
    }

    fn open_with_pages(path: &Path, series: usize, time_pages: bool) -> Result<Self, Error> {
        let first = File::open(path)?;
        let described = describe(&first, path)?;
        let mut imagej = described.imagej;
        if let Some(mm) = read_mm_summary(&first, path)? {
            match &mut imagej {
                Some(ij) => ij.set_mm(mm),
                None => imagej = Some(ImageJ::with_mm(mm)),
            }
        }
        if described.ome.binary_only {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Tiff,
                path,
                "the OME-TIFF leaves its pixels in a companion file the metadata names",
            ));
        }
        let images = described.ome.images;
        let ome = match images.get(series) {
            Some(ome) => Some(ome),
            None if series == 0 => None,
            None => {
                return Err(crate::error::Error::unsupported(
                    crate::error::Format::Tiff,
                    path,
                    format!(
                        "the image holds {} series and series {} was requested",
                        images.len(),
                        series + 1
                    ),
                ));
            }
        };
        if ome.is_some_and(|ome| ome.binary_only) {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Tiff,
                path,
                "the OME-TIFF leaves its pixels in a companion file the metadata names",
            ));
        }
        let files = Fileset::open(first, described.ome.uuid, ome)?;
        let (base_file, base_page) = selected_page(&files, ome)?;
        let page = files.file(base_file).page(base_page, 0)?;
        let chunky = page.channels() > 1;
        let format = page.format();
        let samples = page.channels();
        let stacked = if images.is_empty() {
            stacked(files.root(), &page)?
        } else {
            0
        };
        let mut sizes = counts(ome, imagej.as_ref(), stacked, samples, chunky, path)?;
        if time_pages && ome.is_none() {
            sizes = [
                u32::try_from(stacked).unwrap_or(1).max(1),
                if chunky { samples } else { 1 },
                1,
            ];
        }
        let declared = declared(&images, &page, sizes, path)?;
        let dialect = match (ome, imagej) {
            (Some(ome), _) => Dialect::Ome(ome.dimension_order.as_deref().unwrap_or(DEFAULT_ORDER)),
            (None, Some(_)) => Dialect::ImageJ,
            (None, None) => Dialect::Ome(DEFAULT_ORDER),
        };
        let planes =
            Planes::new([sizes[2], sizes[1], sizes[0]], chunky, dialect).map_err(|detail| {
                crate::error::Error::metadata(crate::error::Format::Tiff, path, detail)
            })?;
        let placed = assign(&files, ome, &planes, format, path)?;
        if placed.len() != planes.count() as usize {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                format!(
                    "the OME-TIFF series describes {} planes and its files hold {}",
                    planes.count(),
                    placed.len()
                ),
            ));
        }
        let mut pages: HashSet<(usize, usize)> = HashSet::with_capacity(placed.len());
        for slot in placed.values() {
            if !pages.insert((slot.file, slot.page)) {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Tiff,
                    path,
                    "the OME-TIFF metadata maps two planes onto one TIFF page",
                ));
            }
        }
        let mut deepest = usize::MAX;
        for slot in placed.values() {
            deepest = deepest.min(files.file(slot.file).page(slot.page, 0)?.sub_ifds.len());
        }
        let deepest = if placed.is_empty() { 0 } else { deepest };
        let chained = if ome.is_none() && files.count() == 1 && planes.count() == 1 {
            chained_levels(files.root(), base_page, format, path)?
        } else {
            Vec::new()
        };
        if deepest > 0 && !chained.is_empty() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the TIFF image keeps resolution levels both after the base page and in its sub-IFDs",
            ));
        }
        let mut levels = vec![gather(&files, &planes, &placed, format, 0, path)?];
        for page in &chained {
            levels.push(level_page(files.root(), *page, &planes, format, path)?);
        }
        for level in 1..=deepest {
            let deeper = gather(&files, &planes, &placed, format, level, path)?;
            levels.push(deeper);
        }
        for (level, held) in levels.iter().enumerate().skip(1) {
            let previous = &levels[level - 1];
            if held.extent.x() >= previous.extent.x()
                || held.extent.y() >= previous.extent.y()
                || held.extent.z() > previous.extent.z()
            {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Tiff,
                    path,
                    format!(
                        "resolution level {level} does not hold fewer pixels than level {}",
                        level - 1
                    ),
                ));
            }
        }
        let settings = crate::tiff::metamorph::parse(
            files.file(base_file).directory(),
            &files.file(base_file).store,
            path,
        )?;
        let (spacing, derived) = spacing(
            ome,
            imagej.as_ref(),
            files.file(base_file),
            path,
            [page.width, page.height, sizes[2]],
            settings.as_ref(),
        )?;
        let extents = levels.iter().map(|level| level.extent).collect::<Vec<_>>();
        let lookup = |key: &str| ome.and_then(|ome| ome.annotation(key));
        let calibration = crate::archive::calibration_from(lookup)
            .map_err(|detail| {
                crate::error::Error::metadata(crate::error::Format::Tiff, path, detail)
            })?
            .unwrap_or(derived);
        let mut fallback = Vec::with_capacity(extents.len());
        let mut held = spacing;
        for (index, extent) in extents.iter().enumerate() {
            if index > 0 {
                let previous = extents[index - 1];
                held = Spacing::new(
                    held.x() * step(previous.x(), extent.x()),
                    held.y() * step(previous.y(), extent.y()),
                    held.z() * step(previous.z(), extent.z()),
                );
            }
            fallback.push(Level::new(*extent, held));
        }
        let (pyramid_levels, placement, calibration) = match ome {
            Some(ome) => {
                let placed = crate::archive::levels_from(lookup, &extents).map_err(|detail| {
                    crate::error::Error::metadata(crate::error::Format::Tiff, path, detail)
                })?;
                match placed {
                    Some(geometry) => (
                        geometry.levels().to_vec(),
                        geometry.placement(),
                        calibration,
                    ),
                    None => {
                        let levels = if calibration.measured() {
                            match crate::archive::spacings_from(lookup, &extents).map_err(
                                |detail| {
                                    crate::error::Error::metadata(
                                        crate::error::Format::Tiff,
                                        path,
                                        detail,
                                    )
                                },
                            )? {
                                Some(spacings) => extents
                                    .iter()
                                    .zip(spacings)
                                    .map(|(extent, spacing)| Level::new(*extent, spacing))
                                    .collect::<Vec<_>>(),
                                None => fallback,
                            }
                        } else {
                            match crate::archive::relatives_from(lookup, &extents).map_err(
                                |detail| {
                                    crate::error::Error::metadata(
                                        crate::error::Format::Tiff,
                                        path,
                                        detail,
                                    )
                                },
                            )? {
                                Some(factors) => extents
                                    .iter()
                                    .zip(factors)
                                    .map(|(extent, factor)| {
                                        Level::new(
                                            *extent,
                                            Spacing::new(
                                                spacing.x() * factor[0],
                                                spacing.y() * factor[1],
                                                spacing.z() * factor[2],
                                            ),
                                        )
                                    })
                                    .collect::<Vec<_>>(),
                                None => fallback,
                            }
                        };
                        let placement = placement(Some(ome), levels[0], sizes[2], path)?;
                        (levels, placement, calibration)
                    }
                }
            }
            None => (fallback, [0.0; 3], derived),
        };
        let declared_tables = match lookup(crate::archive::COLOR_TABLES) {
            Some(text) => crate::archive::color_tables_from_text(text).map_err(|detail| {
                crate::error::Error::metadata(crate::error::Format::Tiff, path, detail)
            })?,
            None => Vec::new(),
        };
        let declared_appearances = match lookup(crate::archive::APPEARANCE) {
            Some(text) => crate::archive::appearance_from_text(text).map_err(|detail| {
                crate::error::Error::metadata(crate::error::Format::Tiff, path, detail)
            })?,
            None => Vec::new(),
        };
        let appearance = |channel: usize| {
            declared_appearances
                .iter()
                .find(|(held, _)| *held == channel)
                .map(|(_, appearance)| appearance.clone())
        };
        if let Some((channel, _)) = declared_tables
            .iter()
            .find(|(channel, _)| *channel >= sizes[1] as usize)
        {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                format!(
                    "the grana annotation colours the channel {channel} and the image holds {} channels",
                    sizes[1]
                ),
            ));
        }
        let mut channels = Vec::with_capacity(sizes[1] as usize);
        for index in 0..sizes[1] {
            let info = ome.and_then(|ome| ome.channels.get(index as usize));
            let name = info
                .and_then(|channel| channel.name.clone())
                .filter(|name| !name.is_empty())
                .or_else(|| {
                    (index == 0)
                        .then(|| settings.as_ref().and_then(|settings| settings.name.clone()))
                        .flatten()
                })
                .unwrap_or_else(|| sample_name(samples, index));
            let tint = info
                .and_then(|channel| channel.tint)
                .or_else(|| tint_for_name(&name))
                .unwrap_or_else(|| sample_tint(samples, index));
            let illumination = info.and_then(|channel| {
                Illumination::of_fields([
                    channel.illumination_type.as_deref(),
                    channel.contrast_method.as_deref(),
                    channel.acquisition_mode.as_deref(),
                ])
            });
            let color_table = match declared_tables
                .iter()
                .find(|(held, _)| *held == index as usize)
            {
                Some((_, table)) => Some(table.clone()),
                None => match levels[0].planes.chunky() {
                    true => page.color.label_color_table(),
                    false => {
                        let raster = levels[0].planes.index(0, index, 0);
                        let slot = levels[0].slots[raster];
                        files
                            .file(slot.file)
                            .page(slot.page, 0)?
                            .color
                            .label_color_table()
                    }
                },
            };
            let sampled = sample_range(&files, &levels, index, sizes[0])?;
            if let Some(color_table) = color_table {
                let info = ChannelInfo::declared(name, tint, color_table.indices(), format)
                    .with_color_table(color_table);
                let info = match declared_tables
                    .iter()
                    .any(|(held, _)| *held == index as usize)
                {
                    true => info,
                    false => match &sampled {
                        Some(sampled) => info.with_background(sampled.background()),
                        None => info,
                    },
                };
                let info = info.with_illumination(illumination);
                let info = match appearance(index as usize) {
                    Some(appearance) => info.with_appearance(appearance),
                    None => info,
                };
                channels.push(info);
                continue;
            }
            let window = window(lookup, index as usize, path)?;
            let has_window = window.is_some();
            let sampled = sampled.ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Tiff,
                    path,
                    "a TIFF channel exposes no voxel to census",
                )
            })?;
            let info = match window {
                Some(held) => {
                    let noise = sampled.noise_at(held.data.span());
                    let statistics = match sampled.statistics().semantics() {
                        VoxelSemantics::Empty => Statistics::empty(),
                        semantics => Statistics::declared(held.data, semantics).with_noise(noise),
                    };
                    let statistics = match held.background {
                        Some(background) => statistics.with_background(background),
                        None => statistics,
                    };
                    ChannelInfo::new(name, tint, statistics, format)
                        .with_window(held.window)
                        .with_measured(sampled)
                }
                None => ChannelInfo::measured(name, tint, sampled, format),
            };
            let info = info.with_illumination(illumination);
            let info = match appearance(index as usize) {
                Some(appearance) => info.with_appearance(appearance),
                None => info,
            };
            let info = if samples > 1 {
                let info = info.with_color();
                match has_window {
                    true => info,
                    false => {
                        info.with_window(grana_core::Intensity::new(0.0, format.display_maximum()))
                    }
                }
            } else {
                info
            };
            channels.push(info);
        }
        let interval = ome
            .and_then(|ome| ome.interval)
            .or_else(|| imagej.and_then(|imagej| imagej.interval()))
            .unwrap_or(1.0);
        let name = ome
            .and_then(|ome| ome.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| dataset_name(path));
        let stored = pyramid_levels.len();
        let stamp = files.stamp();
        let orientations = [0, 1, 2].map(|axis| {
            lookup(&format!("orientation.{axis}")).and_then(grana_core::Orientation::from_name)
        });
        Ok(Self {
            path: path.to_path_buf(),
            name,
            pyramid: Pyramid::placed(
                pyramid_levels,
                stored,
                channels,
                sizes[0],
                interval,
                placement,
                calibration,
            )
            .with_orientations(orientations),
            levels,
            series: declared,
            files,
            stamp,
            annotations: ome.map(|ome| ome.annotations.clone()).unwrap_or_default(),
        })
    }

    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    pub fn annotation(&self, key: &str) -> Option<&str> {
        self.annotations
            .iter()
            .find(|(held, _)| held == key)
            .map(|(_, value)| value.as_str())
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn series(&self) -> &[Series] {
        &self.series
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    pub fn empty(
        &self,
        time: u32,
        level: usize,
        coord: grana_core::BrickCoord,
    ) -> Result<Option<NoData>, Error> {
        let Some(held) = self.levels.get(level) else {
            return Ok(None);
        };
        if time >= held.planes.frames() {
            return Ok(None);
        }
        let grid = grana_core::BrickGrid::new(held.extent);
        let counts = grid.counts();
        if coord.x() >= counts[0] || coord.y() >= counts[1] || coord.z() >= counts[2] {
            return Ok(None);
        }
        let ranges = grid.padded_range(coord);
        let region = [
            (ranges[0].start, ranges[0].end),
            (ranges[1].start, ranges[1].end),
        ];
        let mut blank = NoData::zero(held.format);
        let mut blocks = Vec::new();
        for channel in 0..held.planes.channels() {
            for z in ranges[2].clone() {
                let plane = held.planes.index(time, channel, z);
                let Some(slot) = held.slots.get(plane).copied() else {
                    return Ok(None);
                };
                let file = self.files.file(slot.file);
                let page = file.page(slot.page, held.depth)?;
                blank = page.blank();
                let layout = page.layout();
                let sample = if page.planar { channel } else { 0 };
                layout.covering(
                    &region,
                    held.extent.x(),
                    held.extent.y(),
                    sample,
                    &mut blocks,
                );
                if blocks.iter().any(|block| block.count > 0) {
                    return Ok(None);
                }
            }
        }
        Ok(Some(blank))
    }

    pub fn stored_bytes(&self) -> u64 {
        (0..self.files.count())
            .map(|index| self.files.file(index).store.length())
            .sum()
    }

    pub fn scan_plane(&self, time: u32, channel: u32, z: u32) -> Result<VoxelData, Error> {
        let level = &self.levels[0];
        let extent = level.extent;
        if time < level.planes.frames() && channel < level.planes.channels() && z < extent.z() {
            let raster = level.planes.index(time, channel, z);
            if let Some(slot) = level.slots.get(raster).copied() {
                let volume = self.files.file(slot.file);
                let page = volume.page(slot.page, level.depth)?;
                let source = PageSource {
                    store: &volume.store,
                    path: &volume.path,
                    identity: volume.identity(),
                };
                let mut scratch = Scratch::default();
                if let Some(data) = page.scan_whole(&source, &mut scratch)? {
                    return Ok(data);
                }
            }
        }
        region(
            &self.files,
            &self.levels,
            &Request {
                access: Access::Scan,
                time,
                level: 0,
                channel,
                x: 0..extent.x(),
                y: 0..extent.y(),
                z: z..z + 1,
            },
        )
    }

    pub fn read_region(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        x: Range<u32>,
        y: Range<u32>,
        z: Range<u32>,
    ) -> Result<VoxelData, Error> {
        region(
            &self.files,
            &self.levels,
            &Request {
                access: Access::Region,
                time,
                level,
                channel: u32::try_from(channel).map_err(|_| {
                    crate::error::Error::unsupported(
                        crate::error::Format::Tiff,
                        &self.path,
                        "the requested channel is out of range",
                    )
                })?,
                x,
                y,
                z,
            },
        )
    }
}

fn selected_page(files: &Fileset, ome: Option<&OmeImage>) -> Result<(usize, usize), Error> {
    let Some(block) = ome.and_then(|ome| ome.tiff_data.first()) else {
        return Ok((0, 0));
    };
    let index = files.resolve(block)?;
    files.file(index).page(block.ifd as usize, 0)?;
    Ok((index, block.ifd as usize))
}

fn stacked(volume: &File, base: &Page) -> Result<usize, Error> {
    let mut count = 0;
    for index in 0..volume.page_count() {
        let held = volume.page(index, 0)?;
        if held.width != base.width || held.height != base.height {
            break;
        }
        count += 1;
    }
    Ok(count)
}

fn chained_levels(
    volume: &File,
    base: usize,
    format: VoxelFormat,
    path: &Path,
) -> Result<Vec<usize>, Error> {
    if base >= volume.page_count() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Tiff,
            path,
            "the TIFF series holds no page",
        ));
    }
    let first = volume.page(base, 0)?;
    if !first.tiled {
        return Ok(Vec::new());
    }
    let mut levels = Vec::new();
    let mut previous = first;
    for index in base + 1..volume.page_count() {
        let page = volume.page(index, 0)?;
        if page.subfile & MASK != 0 || !page.tiled {
            continue;
        }
        if page.format() != format
            || page.samples != previous.samples
            || page.planar != previous.planar
            || page.compression != previous.compression
        {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Tiff,
                path,
                format!(
                    "the TIFF page {index} disagrees on its sample layout with the level before it"
                ),
            ));
        }
        if page.width >= previous.width || page.height >= previous.height {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                format!(
                    "the TIFF page {index} does not hold fewer pixels than the level before it"
                ),
            ));
        }
        levels.push(index);
        previous = page;
    }
    Ok(levels)
}

fn level_page(
    volume: &File,
    page: usize,
    planes: &Planes,
    format: VoxelFormat,
    path: &Path,
) -> Result<LevelPages, Error> {
    let held = volume.page(page, 0)?;
    if held.format() != format {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Tiff,
            path,
            "the resolution levels disagree on the voxel type",
        ));
    }
    let slots = vec![
        Slot { file: 0, page };
        usize::try_from(planes.count())
            .expect("a plane count fits this platform's addresses")
    ];
    Ok(LevelPages {
        extent: Extent::checked(held.width, held.height, planes.depth()).ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the TIFF page extent is outside the supported range",
            )
        })?,
        planes: planes.clone(),
        slots,
        depth: 0,
        format,
    })
}

fn assign(
    files: &Fileset,
    ome: Option<&OmeImage>,
    planes: &Planes,
    format: VoxelFormat,
    path: &Path,
) -> Result<HashMap<usize, Slot>, Error> {
    let blocks = ome.map_or(&[][..], |ome| ome.tiff_data.as_slice());
    let mut raster: Vec<(usize, usize, usize)> = Vec::new();
    for block in blocks {
        let file = files.resolve(block)?;
        place(
            block,
            file,
            planes,
            files.file(file).page_count(),
            &mut raster,
            path,
        )?;
    }
    if blocks.is_empty() {
        let limit = files.root().page_count().min(planes.count() as usize);
        raster.extend((0..limit).map(|page| (0, page, page)));
    }
    let mut placed: HashMap<usize, Slot> = HashMap::with_capacity(raster.len());
    for (file, index, page) in raster {
        let volume = files.file(file);
        if page >= volume.page_count() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the OME-TIFF metadata names a missing TIFF page",
            ));
        }
        let held = volume.page(page, 0)?;
        if held.format() != format {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Tiff,
                path,
                "the TIFF pages of one series disagree on their voxel type",
            ));
        }
        if index >= planes.count() as usize {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the OME-TIFF metadata places a plane outside the declared pixels",
            ));
        }
        let slot = Slot { file, page };
        match placed.entry(index) {
            Entry::Occupied(held) => {
                if *held.get() != slot {
                    return Err(crate::error::Error::metadata(
                        crate::error::Format::Tiff,
                        path,
                        "the OME-TIFF metadata places two TIFF pages on one plane",
                    ));
                }
            }
            Entry::Vacant(held) => {
                held.insert(slot);
            }
        }
    }
    Ok(placed)
}

fn place(
    block: &TiffData,
    file: usize,
    planes: &Planes,
    pages: usize,
    raster: &mut Vec<(usize, usize, usize)>,
    path: &Path,
) -> Result<(), Error> {
    if block.z >= planes.depth() || block.c >= planes.channels() || block.t >= planes.frames() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Tiff,
            path,
            "the OME-TIFF TiffData starts outside the declared pixels",
        ));
    }
    let start = planes.index(block.t, block.c, block.z);
    let count = if block.planes == 0 {
        pages
            .saturating_sub(block.ifd as usize)
            .min(planes.count() as usize - start)
    } else {
        block.planes as usize
    };
    if count == 0 {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Tiff,
            path,
            "the OME-TIFF TiffData names no plane",
        ));
    }
    for offset in 0..count as u32 {
        let index = start + offset as usize;
        if index >= planes.count() as usize {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the OME-TIFF TiffData runs past the declared pixels",
            ));
        }
        raster.push((file, index, block.ifd as usize + offset as usize));
    }
    Ok(())
}

fn gather(
    files: &Fileset,
    planes: &Planes,
    placed: &HashMap<usize, Slot>,
    format: VoxelFormat,
    level: usize,
    path: &Path,
) -> Result<LevelPages, Error> {
    let mut ordered = placed.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|(index, _)| **index);
    let mut slots = Vec::with_capacity(ordered.len());
    let mut extent: Option<Extent> = None;
    for (_, slot) in ordered {
        let page = files.file(slot.file).page(slot.page, level)?;
        if page.format() != format {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Tiff,
                path,
                "the resolution levels disagree on the voxel type",
            ));
        }
        extent = Some(match extent {
            None => Extent::checked(page.width, page.height, planes.depth()).ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Tiff,
                    path,
                    "the TIFF page extent is outside the supported range",
                )
            })?,
            Some(held) if held.x() == page.width && held.y() == page.height => held,
            Some(_) => {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Tiff,
                    path,
                    "the pages of one resolution level disagree on their size",
                ));
            }
        });
        slots.push(*slot);
    }
    let Some(extent) = extent else {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Tiff,
            path,
            "the OME-TIFF series holds no planes",
        ));
    };
    Ok(LevelPages {
        extent,
        planes: planes.clone(),
        slots,
        depth: level,
        format,
    })
}

fn counts(
    ome: Option<&OmeImage>,
    imagej: Option<&ImageJ>,
    pages: usize,
    samples: u32,
    chunky: bool,
    path: &Path,
) -> Result<[u32; 3], Error> {
    let Some(ome) = ome else {
        if let Some(mm) = imagej.and_then(ImageJ::mm)
            && let Some(z) = mm.slices
        {
            let ch = if chunky {
                samples
            } else {
                mm.channels.unwrap_or(1).max(1)
            };
            let per_t = u64::from(z) * u64::from(if chunky { 1 } else { ch });
            if per_t > 0 && (pages as u64).is_multiple_of(per_t) && pages as u64 >= per_t {
                return Ok([(pages as u64 / per_t) as u32, ch, z]);
            }
        }
        return match imagej.and_then(ImageJ::sizes) {
            Some(sizes) => {
                let channels = if chunky { samples } else { sizes[1] };
                if chunky && sizes[1] > 1 && sizes[1] != samples {
                    return Err(crate::error::Error::metadata(
                        crate::error::Format::Tiff,
                        path,
                        format!(
                            "the ImageJ metadata declares {} channels and the pages carry {samples} samples",
                            sizes[1]
                        ),
                    ));
                }
                let total = u64::from(sizes[2])
                    * u64::from(sizes[0])
                    * if chunky { 1 } else { u64::from(channels) };
                if total != pages as u64 {
                    return Err(crate::error::Error::metadata(
                        crate::error::Format::Tiff,
                        path,
                        format!(
                            "the ImageJ metadata describes {total} planes and the image holds {pages}"
                        ),
                    ));
                }
                Ok([sizes[0], channels, sizes[2]])
            }
            None => {
                let depth = u32::try_from(pages).map_err(|_| {
                    crate::error::Error::metadata(
                        crate::error::Format::Tiff,
                        path,
                        "the TIFF stacks more pages than a volume holds",
                    )
                })?;
                Ok([1, if chunky { samples } else { 1 }, depth.max(1)])
            }
        };
    };
    let size_c = ome.size_c.unwrap_or(1);
    let size_t = ome.size_t.unwrap_or(1);
    if size_c == 0 || size_t == 0 {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Tiff,
            path,
            "the OME metadata declares a zero length channel or time axis",
        ));
    }
    if chunky && samples != size_c {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Tiff,
            path,
            format!(
                "the TIFF pages carry {samples} samples but the image describes {size_c} channels"
            ),
        ));
    }
    Ok([size_t, size_c, ome.size_z.unwrap_or(1)])
}

fn step(previous: u32, extent: u32) -> f32 {
    let ratio = previous as f32 / extent.max(1) as f32;
    let nearest = ratio.round().max(1.0);
    if (ratio - nearest).abs() <= 0.05 * nearest {
        nearest
    } else {
        ratio
    }
}

fn spacing(
    ome: Option<&OmeImage>,
    imagej: Option<&ImageJ>,
    volume: &File,
    path: &Path,
    extent: [u32; 3],
    settings: Option<&crate::tiff::metamorph::Settings>,
) -> Result<(Spacing, Calibration), Error> {
    let physical = ome.map(|ome| ome.physical).unwrap_or([None; 3]);
    let declared = imagej.and_then(ImageJ::unit);
    let (meta_x, meta_y) = settings
        .map(|settings| settings.pixel_size_um)
        .unwrap_or((None, None));
    let x_tag = scale(volume, TAG_X_RESOLUTION, path, declared)?;
    let y_tag = scale(volume, TAG_Y_RESOLUTION, path, declared)?;
    let lateral = physical[0].is_some() || meta_x.is_some() || x_tag.is_some();
    if !lateral {
        let bounded = match volume
            .directory()
            .ascii(&volume.store, TAG_IMAGE_DESCRIPTION, path)?
        {
            Some(text) => crate::tiff::bounding::bounding_box(&text, extent).map_err(|detail| {
                crate::error::Error::metadata(crate::error::Format::Tiff, path, detail)
            })?,
            None => None,
        };
        return Ok(match bounded {
            Some(spacing) => (spacing, Calibration::Inferred),
            None => (Spacing::new(1.0, 1.0, 1.0), Calibration::Uncalibrated),
        });
    }
    let meta = |value: Option<f64>| {
        value.and_then(|value| {
            let value = value as f32;
            (value.is_finite() && value > 0.0).then_some(value)
        })
    };
    let x = physical[0].or(meta(meta_x)).or(x_tag).unwrap_or(1.0);
    let y = physical[1].or(meta(meta_y)).or(y_tag).unwrap_or(x);
    let axial = physical[2].or_else(|| imagej.and_then(ImageJ::spacing));
    let depth = extent[2];
    let Some(z) = axial else {
        if depth <= 1 {
            return Ok((Spacing::new(x, y, x), Calibration::Recorded));
        }
        return Ok(match ome.and_then(axial_step) {
            Some(z) => (Spacing::new(x, y, z), Calibration::Inferred),
            None => (Spacing::new(x, y, x), Calibration::Assumed),
        });
    };
    Ok((Spacing::new(x, y, z), Calibration::Recorded))
}

fn axial_step(ome: &OmeImage) -> Option<f32> {
    let mut planes = ome
        .planes
        .iter()
        .filter_map(|plane| match plane.position[2]? {
            StagePosition::Micrometres(z) => Some((plane.z, z)),
            StagePosition::ReferenceFrame(_) => None,
        })
        .collect::<Vec<_>>();
    planes.sort_by_key(|plane| plane.0);
    planes.dedup_by_key(|plane| plane.0);
    let mut step: Option<f32> = None;
    for pair in planes.windows(2) {
        if pair[1].0 != pair[0].0 + 1 {
            return None;
        }
        let delta = pair[1].1 - pair[0].1;
        if !delta.is_finite() || delta <= 0.0 {
            return None;
        }
        match step {
            Some(step) if (step - delta).abs() > step * 1.0e-3 => return None,
            Some(_) => {}
            None => step = Some(delta),
        }
    }
    step
}

fn placement(
    ome: Option<&OmeImage>,
    level: Level,
    depth: u32,
    path: &Path,
) -> Result<[f32; 3], Error> {
    let Some(ome) = ome else {
        return Ok([0.0; 3]);
    };
    let plane = ome
        .planes
        .iter()
        .filter(|plane| plane.position.iter().any(Option::is_some))
        .min_by_key(|plane| (plane.t, plane.c, plane.z));
    let Some(plane) = plane else {
        return Ok([0.0; 3]);
    };
    if plane.z >= depth {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Tiff,
            path,
            "the OME plane position lies outside the declared depth",
        ));
    }
    let step = level.basis().column(2)[2];
    let reach = 0.5 * (f64::from(depth) - 1.0 - 2.0 * f64::from(plane.z)) * f64::from(step);
    let mut placed = [0.0f32; 3];
    for (axis, (slot, position)) in placed.iter_mut().zip(plane.position).enumerate() {
        let Some(StagePosition::Micrometres(position)) = position else {
            continue;
        };
        let value = f64::from(position) + if axis == 2 { reach } else { 0.0 };
        if !value.is_finite() || value.abs() > f64::from(f32::MAX) {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the OME plane position is outside the supported range",
            ));
        }
        *slot = value as f32;
    }
    Ok(placed)
}

fn scale(
    volume: &File,
    tag: u16,
    path: &Path,
    declared: Option<f32>,
) -> Result<Option<f32>, Error> {
    Ok(mpp(volume, path)?.or(resolution(volume, tag, path, declared)?))
}

fn mpp(volume: &File, path: &Path) -> Result<Option<f32>, Error> {
    let Some(text) = volume
        .directory()
        .ascii(&volume.store, TAG_IMAGE_DESCRIPTION, path)?
    else {
        return Ok(None);
    };
    let Some(field) = text
        .split('|')
        .find_map(|field| field.trim().strip_prefix(MPP))
    else {
        return Ok(None);
    };
    let value = field
        .trim_start()
        .strip_prefix('=')
        .map(str::trim)
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the TIFF image description carries no usable MPP",
            )
        })?;
    Ok(Some(value))
}

fn resolution(
    volume: &File,
    tag: u16,
    path: &Path,
    declared: Option<f32>,
) -> Result<Option<f32>, Error> {
    let directory = volume.directory();
    let Some(value) = directory.rational(&volume.store, tag, path)? else {
        return Ok(None);
    };
    if value == 0.0 {
        return Ok(None);
    }
    if !(value.is_finite() && value > 0.0) {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Tiff,
            path,
            "the TIFF resolution declares a value outside the magnitudes it holds",
        ));
    }
    let unit = directory
        .integer(&volume.store, TAG_RESOLUTION_UNIT, path)?
        .unwrap_or(2);
    if unit == 2 && [1.0, 72.0, 96.0, 150.0, 300.0, 600.0].contains(&value) {
        return Ok(None);
    }
    let micrometres = match unit {
        1 => match declared {
            Some(declared) => f64::from(declared),
            None => return Ok(None),
        },
        2 if value < 1.0 => return Ok(None),
        2 => 25_400.0,
        3 if value < 1.0 => return Ok(None),
        3 => 10_000.0,
        other => {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                format!("the TIFF resolution unit {other} is not supported"),
            ));
        }
    };
    let spacing = (micrometres / value) as f32;
    if !(spacing.is_finite() && spacing > 0.0) {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Tiff,
            path,
            "the TIFF resolution declares a spacing outside the magnitudes it holds",
        ));
    }
    Ok(Some(spacing))
}

struct Description {
    ome: crate::ome::Metadata,
    imagej: Option<ImageJ>,
}

fn read_mm_summary(
    volume: &File,
    path: &Path,
) -> Result<Option<crate::tiff::imagej::MicroManager>, Error> {
    let directory = volume.directory();
    let Some(raw_counts) = directory.byte_prefix(&volume.store, 50838, 1 << 20, path)? else {
        return Ok(None);
    };
    if raw_counts.len() < 8 {
        return Ok(None);
    }
    let be = directory.big_endian();
    let counts: Vec<u64> = raw_counts
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| u64::from(directory::u32_at(chunk, be)))
        .collect();
    let Some(&header_len) = counts.first() else {
        return Ok(None);
    };
    if !(12..=(16 << 20)).contains(&header_len) {
        return Ok(None);
    }
    let header_len_usize = header_len as usize;
    let Some(header) = directory.byte_prefix(&volume.store, 50839, header_len_usize, path)? else {
        return Ok(None);
    };
    if header.len() < header_len_usize {
        return Ok(None);
    }
    Ok(crate::tiff::imagej::mm_from_binary(
        &counts,
        &header[..header_len_usize],
        be,
        |pos, len| {
            directory
                .byte_range(&volume.store, 50839, pos, len, path)
                .ok()
                .flatten()
        },
    ))
}

fn describe(volume: &File, path: &Path) -> Result<Description, Error> {
    let text = volume
        .directory()
        .ascii(&volume.store, TAG_IMAGE_DESCRIPTION, path)?;
    let imagej = match &text {
        Some(text) => ImageJ::parse(text).map_err(|detail| {
            crate::error::Error::metadata(crate::error::Format::Tiff, path, detail)
        })?,
        None => None,
    };
    let ome = parse_metadata(text.as_deref(), path)?;
    Ok(Description { ome, imagej })
}

fn parse_metadata(description: Option<&str>, path: &Path) -> Result<crate::ome::Metadata, Error> {
    let Some(text) = description else {
        return Ok(crate::ome::Metadata {
            images: Vec::new(),
            binary_only: false,
            uuid: None,
        });
    };
    if !text.trim_start().starts_with('<') {
        return Ok(crate::ome::Metadata {
            images: Vec::new(),
            binary_only: false,
            uuid: None,
        });
    }
    crate::ome::parse(text)
        .map_err(|detail| crate::error::Error::metadata(crate::error::Format::Tiff, path, detail))
}

pub fn series_count(path: &Path) -> Result<usize, Error> {
    Ok(series_names(path)?.len().max(1))
}

pub fn series_names(path: &Path) -> Result<Vec<Option<String>>, Error> {
    let store = Store::open(path)?;
    let header = directory::header(&store, path)?;
    let directory = Directory::read(&store, &header, header.first, path)?;
    let description = directory.ascii(&store, TAG_IMAGE_DESCRIPTION, path)?;
    Ok(parse_metadata(description.as_deref(), path)?
        .images
        .into_iter()
        .map(|ome| ome.name)
        .collect())
}
fn declared(
    images: &[OmeImage],
    page: &Page,
    sizes: [u32; 3],
    path: &Path,
) -> Result<Vec<Series>, Error> {
    let extent = |x: u32, y: u32, z: u32| {
        Extent::checked(x, y, z).ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the image extent is outside the supported range",
            )
        })
    };
    if images.is_empty() {
        return Ok(vec![Series::new(
            extent(page.width, page.height, sizes[2])?,
            sizes[1] as usize,
            sizes[0],
            None,
        )]);
    }
    images
        .iter()
        .map(|ome| {
            Ok(Series::new(
                extent(
                    ome.size_x.filter(|value| *value > 0).unwrap_or(page.width),
                    ome.size_y.filter(|value| *value > 0).unwrap_or(page.height),
                    ome.size_z.filter(|value| *value > 0).unwrap_or(1),
                )?,
                usize::try_from(ome.size_c.filter(|value| *value > 0).unwrap_or(1)).unwrap_or(1),
                ome.size_t.filter(|value| *value > 0).unwrap_or(1),
                ome.name.clone().filter(|name| !name.is_empty()),
            ))
        })
        .collect()
}

fn sample_name(samples: u32, index: u32) -> String {
    match (samples, index) {
        (3 | 4, 0) => "Red".to_string(),
        (3 | 4, 1) => "Green".to_string(),
        (3 | 4, 2) => "Blue".to_string(),
        _ => name_of(index),
    }
}

fn sample_tint(samples: u32, index: u32) -> [f32; 3] {
    match (samples, index) {
        (3 | 4, 0) => RED,
        (3 | 4, 1) => GREEN,
        (3 | 4, 2) => BLUE,
        _ => tint_of(index),
    }
}

fn region(files: &Fileset, levels: &[LevelPages], request: &Request) -> Result<VoxelData, Error> {
    let Some(level) = levels.get(request.level) else {
        return Err(Error::Region {
            format: crate::error::Format::Tiff,
            path: PathBuf::new(),
            detail: "the requested resolution level does not exist".to_string(),
        });
    };
    let extent = level.extent;
    if request.time >= level.planes.frames() {
        return Err(Error::Region {
            format: crate::error::Format::Tiff,
            path: PathBuf::new(),
            detail: "the requested frame does not exist".to_string(),
        });
    }
    if request.channel >= level.planes.channels() {
        return Err(Error::Region {
            format: crate::error::Format::Tiff,
            path: PathBuf::new(),
            detail: "the requested channel does not exist".to_string(),
        });
    }
    if request.x.start >= request.x.end
        || request.x.end > extent.x()
        || request.y.start >= request.y.end
        || request.y.end > extent.y()
        || request.z.start >= request.z.end
        || request.z.end > extent.z()
    {
        return Err(Error::Region {
            format: crate::error::Format::Tiff,
            path: PathBuf::new(),
            detail: "the region lies outside the image extent".to_string(),
        });
    }
    let dimensions = [
        request.x.end - request.x.start,
        request.y.end - request.y.start,
        request.z.end - request.z.start,
    ];
    let height = dimensions[1];
    let count =
        grana_core::voxel_count(dimensions, level.format.bytes()).ok_or_else(|| Error::Region {
            format: crate::error::Format::Tiff,
            path: PathBuf::new(),
            detail: "the region exceeds the voxel budget".to_string(),
        })?;
    let mut data = VoxelData::filled(NoData::zero(level.format), count);
    let mut scratch = Scratch::default();
    for z in request.z.clone() {
        let raster = level.planes.index(request.time, request.channel, z);
        let slot = *level.slots.get(raster).ok_or_else(|| Error::Region {
            format: crate::error::Format::Tiff,
            path: PathBuf::new(),
            detail: "the series holds no such plane".to_string(),
        })?;
        let volume = files.file(slot.file);
        let page = volume.page(slot.page, level.depth)?;
        let layout = page.layout();
        let source = PageSource {
            store: &volume.store,
            path: &volume.path,
            identity: volume.identity(),
        };
        let plane = Plane {
            access: request.access,
            layout,
            source: &source,
            level: request.level,
            page: slot.page,
            channel: request.channel,
            chunky: level.planes.chunky(),
            x: (request.x.start, request.x.end),
            y: (request.y.start, request.y.end),
        };
        page.read_plane(
            &plane,
            &mut data,
            (z - request.z.start) * height,
            &mut scratch,
        )?;
    }
    Ok(data)
}

fn sample_range(
    files: &Fileset,
    levels: &[LevelPages],
    channel: u32,
    frames: u32,
) -> Result<Option<Measured>, Error> {
    let Some(level) = levels.first() else {
        return Ok(None);
    };
    let mut census = Census::of(level.extent, frames);
    let measured = census.measure(None, |time, ranges| {
        region(
            files,
            levels,
            &Request {
                access: Access::Region,
                time,
                level: 0,
                channel,
                x: ranges[0].clone(),
                y: ranges[1].clone(),
                z: ranges[2].clone(),
            },
        )
    })?;
    Ok(Some(measured))
}

struct Window {
    data: Intensity,
    window: Intensity,
    background: Option<f32>,
}

fn window<'a>(
    lookup: impl Fn(&str) -> Option<&'a str>,
    channel: usize,
    path: &Path,
) -> Result<Option<Window>, Error> {
    let read = |key: &str| -> Result<Option<f32>, Error> {
        let Some(text) = lookup(&format!("channel.{channel}.{key}")) else {
            return Ok(None);
        };
        let value = text.parse::<f32>().map_err(|error| {
            crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                format!("the recorded channel {key} is invalid: {error}"),
            )
        })?;
        if !value.is_finite() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                format!("the recorded channel {key} is not finite"),
            ));
        }
        Ok(Some(value))
    };
    let range = |low: Option<f32>, high: Option<f32>| -> Result<Option<Intensity>, Error> {
        match (low, high) {
            (Some(low), Some(high)) if low < high => Ok(Some(Intensity::new(low, high))),
            (Some(_), Some(_)) => Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the recorded channel range is inverted",
            )),
            (None, None) => Ok(None),
            _ => Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the recorded channel range is partial",
            )),
        }
    };
    let data = range(read("data.min")?, read("data.max")?)?;
    let window = range(read("window.min")?, read("window.max")?)?;
    Ok(match (data, window) {
        (Some(data), Some(window)) => Some(Window {
            data,
            window,
            background: read("data.background")?,
        }),
        _ => None,
    })
}

pub fn dataset_name(path: &Path) -> String {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return "OME-TIFF".to_string();
    };
    let lower = name.to_ascii_lowercase();
    for suffix in [".ome.tiff", ".ome.tif", ".tiff", ".tif"] {
        if lower.ends_with(suffix) {
            return name[..name.len() - suffix.len()].to_string();
        }
    }
    name.to_string()
}
