use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::core::region::{self, ResolutionLevel};
use crate::core::{ImageInfo, PixelType, Plane, PlaneIndex};
use grana_core::{
    Calibration, ChannelInfo, Extent, Illumination, Intensity, Level, Measured, NoData, Pyramid,
    Spacing, VoxelData, VoxelFormat, name_of, tint_for_name, tint_of,
};

use crate::readout::error::Error;
use crate::readout::family::Family;
use crate::readout::open;
use crate::readout::plane::{self, View};
use crate::readout::probe;
use crate::readout::reader::{self, Readers};
use crate::readout::scene::{self, Scene};

const RED: [f32; 3] = [1.0, 0.0, 0.0];
const GREEN: [f32; 3] = [0.0, 1.0, 0.0];
const BLUE: [f32; 3] = [0.0, 0.0, 1.0];

pub struct Image {
    path: PathBuf,
    family: Family,
    format_id: String,
    name: String,
    index: u32,
    scenes: Vec<Scene>,
    frames: u32,
    pixel: PixelType,
    samples: u32,
    views: Vec<View>,
    pyramid: Pyramid,
    readers: Readers,
    source: u64,
}

impl Image {
    pub fn open(path: &Path, series: usize) -> Result<Self, Error> {
        Self::open_with(path, series, false)
    }

    pub fn open_with(path: &Path, series: usize, time_pages: bool) -> Result<Self, Error> {
        Self::open_selected(path, series, time_pages, None)
    }

    pub fn open_selected(
        path: &Path,
        series: usize,
        time_pages: bool,
        channels: Option<&[String]>,
    ) -> Result<Self, Error> {
        let document = open::open_with(path, time_pages)?;
        let scenes = scene::describe(path, &document.info)?;
        let image = document.info.images.get(series).ok_or_else(|| {
            crate::error::Error::unsupported(
                crate::error::Format::Readout,
                path,
                format!(
                    "the file holds {} images but image {series} was requested",
                    document.info.images.len()
                ),
            )
        })?;
        let scene = &scenes[series];
        let samples = image.samples_per_pixel.max(1);
        let format = format_of(image.pixel_type).ok_or_else(|| {
            crate::error::Error::unsupported(
                crate::error::Format::Readout,
                path,
                "the image stores a sample type grana cannot read",
            )
        })?;
        let views = views(image, format);
        let (unit, calibration) = spacing(path, image)?;
        let levels = levels(path, image, unit)?;
        let frames = scene.frames();
        let interval = interval(path, image)?;
        let identity_path = PathBuf::from(&document.info.path);
        let mut dataset = document.dataset;
        let source = source_identity(&identity_path, image.index)?;
        let regional = document.family.regional();
        let deferrable = views
            .first()
            .is_some_and(|view| integer_range(view.format).is_some());
        let selected = match (channels, deferrable) {
            (Some(wanted), true) => views
                .iter()
                .enumerate()
                .map(|(index, view)| {
                    wanted
                        .iter()
                        .any(|name| name == &identity(image, *view, index).0)
                })
                .collect::<Vec<_>>(),
            _ => vec![true; views.len()],
        };
        let defer_color = color_components(image)
            && u64::from(image.size_x) * u64::from(image.size_y) > (32 << 20)
            && views
                .iter()
                .all(|view| integer_range(view.format).is_some());
        let probes = if defer_color {
            vec![None; views.len()]
        } else {
            probe::measure(
                &mut *dataset,
                probe::Probe {
                    path,
                    info: image,
                    views: &views,
                    source,
                    frames,
                    regional,
                    selected: &selected,
                },
            )?
        };
        let channels = probes
            .into_iter()
            .zip(&views)
            .enumerate()
            .map(|(index, (probe, view))| match probe {
                Some(probe) => channel(image, *view, index, probe),
                None => placeholder(image, *view, index),
            })
            .collect();
        let stored = levels.len();
        let pyramid = Pyramid::new(levels, stored, channels, frames, interval, calibration);
        Ok(Self {
            path: path.to_path_buf(),
            family: document.family,
            format_id: document.info.format.id.clone(),
            name: scene
                .name()
                .map(str::to_string)
                .unwrap_or_else(|| scene::dataset_name(path)),
            index: image.index,
            scenes,
            frames,
            pixel: image.pixel_type,
            samples,
            views,
            pyramid,
            readers: Readers::new(path.to_path_buf(), time_pages, dataset, reader::limit()),
            source,
        })
    }

    pub fn family(&self) -> Family {
        self.family
    }

    pub fn format_id(&self) -> &str {
        &self.format_id
    }

    pub fn stamp(&self) -> u64 {
        self.source
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn scenes(&self) -> &[Scene] {
        &self.scenes
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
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
        let extent = self.extent(level)?;
        if time >= self.frames {
            return Err(crate::error::Error::region(
                crate::error::Format::Readout,
                &self.path,
                "the requested frame lies outside the image",
            ));
        }
        let view = *self.views.get(channel).ok_or_else(|| {
            crate::error::Error::region(
                crate::error::Format::Readout,
                &self.path,
                "the requested channel lies outside the image",
            )
        })?;
        let ranges = [x, y, z];
        self.clamp(&ranges, extent)?;
        let dimensions = std::array::from_fn(|axis| ranges[axis].end - ranges[axis].start);
        let count = grana_core::voxel_count(dimensions, view.format.bytes()).ok_or_else(|| {
            crate::error::Error::region(
                crate::error::Format::Readout,
                &self.path,
                "the requested region exceeds the voxel budget",
            )
        })?;
        let mut data = VoxelData::filled(NoData::zero(view.format), count);
        match &mut data {
            VoxelData::U8(values) => self.read_planes(time, level, view, &ranges, values)?,
            VoxelData::U16(values) => self.read_planes(time, level, view, &ranges, values)?,
            VoxelData::U32(values) => self.read_planes(time, level, view, &ranges, values)?,
            VoxelData::U64(values) => self.read_planes(time, level, view, &ranges, values)?,
            VoxelData::I8(values) => self.read_planes(time, level, view, &ranges, values)?,
            VoxelData::I16(values) => self.read_planes(time, level, view, &ranges, values)?,
            VoxelData::I32(values) => self.read_planes(time, level, view, &ranges, values)?,
            VoxelData::I64(values) => self.read_planes(time, level, view, &ranges, values)?,
            VoxelData::F32(values) => self.read_planes(time, level, view, &ranges, values)?,
            VoxelData::F64(values) => self.read_planes(time, level, view, &ranges, values)?,
        }
        Ok(data)
    }

    fn read_planes<T: plane::Sample>(
        &self,
        time: u32,
        level: usize,
        view: View,
        ranges: &[Range<u32>; 3],
        values: &mut [T],
    ) -> Result<(), Error> {
        let x = &ranges[0];
        let y = &ranges[1];
        let z = &ranges[2];
        let slice = (x.end - x.start) as usize * (y.end - y.start) as usize;
        let depth = (z.end - z.start) as usize;
        assert_eq!(
            values.len(),
            slice * depth,
            "a plane block covers exactly the requested region"
        );
        for (index, target) in values.chunks_mut(slice).enumerate() {
            if self.family.regional() {
                let plane = self.region(
                    time,
                    level,
                    view,
                    z.start + index as u32,
                    plane::Window::new(x.start, y.start, x.end - x.start, y.end - y.start),
                )?;
                plane::rows(
                    &plane,
                    view.sample,
                    &(0..(x.end - x.start)),
                    &(0..(y.end - y.start)),
                    target,
                );
            } else {
                let plane = self.plane(time, level, view, z.start + index as u32)?;
                plane::rows(&plane, view.sample, x, y, target);
            }
        }
        Ok(())
    }

    fn extent(&self, level: usize) -> Result<Extent, Error> {
        self.pyramid
            .levels()
            .get(level)
            .map(|level| level.extent())
            .ok_or_else(|| {
                crate::error::Error::unsupported(crate::error::Format::Readout,
                    &self.path,
                    format!(
                        "the microscope image stores {} resolution levels but level {level} was requested",
                        self.pyramid.level_count()
                    ),
                )
            })
    }

    fn clamp(&self, ranges: &[Range<u32>; 3], extent: Extent) -> Result<(), Error> {
        let [x, y, z] = ranges;
        if x.end <= x.start || y.end <= y.start || z.end <= z.start {
            return Err(crate::error::Error::region(
                crate::error::Format::Readout,
                &self.path,
                "a requested region is empty",
            ));
        }
        if x.end > extent.x() || y.end > extent.y() || z.end > extent.z() {
            return Err(crate::error::Error::region(
                crate::error::Format::Readout,
                &self.path,
                "the requested region leaves the image",
            ));
        }
        Ok(())
    }

    fn region(
        &self,
        time: u32,
        level: usize,
        view: View,
        z: u32,
        window: plane::Window,
    ) -> Result<Arc<Plane>, Error> {
        let key = plane::Key::window(
            self.source,
            u32::try_from(level).expect("a pyramid holds fewer than 4G levels"),
            time,
            view.channel,
            z,
            window,
        );
        plane::planes().load(key, || self.load_region(key, view))
    }

    fn load_region(&self, key: plane::Key, view: View) -> Result<Plane, Error> {
        let window = crate::core::region::Region::new(key.x, key.y, key.width, key.height);
        let plane = self.readers.with(|dataset| {
            dataset
                .read_region(
                    self.index,
                    PlaneIndex {
                        c: view.channel,
                        z: key.depth,
                        t: key.time,
                    },
                    key.level,
                    window,
                )
                .map_err(|error| {
                    crate::error::Error::read(
                        crate::error::Format::Readout,
                        &self.path,
                        error.to_string(),
                    )
                })
        })?;
        if plane.pixel_type != self.pixel || plane.samples_per_pixel != self.samples {
            return Err(crate::error::Error::read(
                crate::error::Format::Readout,
                &self.path,
                "a region disagrees with the declared sample type",
            ));
        }
        if plane.width != window.width || plane.height != window.height {
            return Err(crate::error::Error::read(
                crate::error::Format::Readout,
                &self.path,
                "a region disagrees with the requested extent",
            ));
        }
        if plane.data.len() != plane.expected_len() {
            return Err(crate::error::Error::read(
                crate::error::Format::Readout,
                &self.path,
                "a region holds an unexpected size",
            ));
        }
        Ok(plane)
    }

    fn plane(&self, time: u32, level: usize, view: View, z: u32) -> Result<Arc<Plane>, Error> {
        let extent = self.extent(level)?;
        let key = plane::Key::plane(
            self.source,
            u32::try_from(level).expect("a pyramid holds fewer than 4G levels"),
            time,
            view.channel,
            z,
            extent.x(),
            extent.y(),
        );
        plane::planes().load(key, || self.load_plane(key, view))
    }

    fn load_plane(&self, key: plane::Key, view: View) -> Result<Plane, Error> {
        let extent = self.extent(key.level as usize)?;
        let plane = self.readers.with(|dataset| {
            dataset
                .read_plane_level(
                    self.index,
                    PlaneIndex {
                        c: view.channel,
                        z: key.depth,
                        t: key.time,
                    },
                    key.level,
                )
                .map_err(|error| {
                    crate::error::Error::read(
                        crate::error::Format::Readout,
                        &self.path,
                        error.to_string(),
                    )
                })
        })?;
        if plane.pixel_type != self.pixel || plane.samples_per_pixel != self.samples {
            return Err(crate::error::Error::read(
                crate::error::Format::Readout,
                &self.path,
                "a plane disagrees with the declared sample type",
            ));
        }
        if plane.width != extent.x() || plane.height != extent.y() {
            return Err(crate::error::Error::read(
                crate::error::Format::Readout,
                &self.path,
                "a plane disagrees with the declared extent",
            ));
        }
        if plane.data.len() != plane.expected_len() {
            return Err(crate::error::Error::read(
                crate::error::Format::Readout,
                &self.path,
                "a plane holds an unexpected size",
            ));
        }
        Ok(plane)
    }
}

fn levels(path: &Path, image: &ImageInfo, unit: Spacing) -> Result<Vec<Level>, Error> {
    let base = Extent::checked(image.size_x, image.size_y, image.size_z).ok_or_else(|| {
        crate::error::Error::unsupported(
            crate::error::Format::Readout,
            path,
            "the image extent is outside the supported range",
        )
    })?;
    region::levels_of(image)
        .iter()
        .map(|level| {
            let extent = level_extent(path, level, base)?;
            let scale = |axis: u32, finest: u32| finest as f32 / axis as f32;
            Ok(Level::new(
                extent,
                Spacing::new(
                    unit.x() * scale(extent.x(), base.x()),
                    unit.y() * scale(extent.y(), base.y()),
                    unit.z() * scale(extent.z(), base.z()),
                ),
            ))
        })
        .collect()
}

fn level_extent(path: &Path, level: &ResolutionLevel, base: Extent) -> Result<Extent, Error> {
    let size = [level.size_x, level.size_y, level.size_z.unwrap_or(base.z())];
    if size.contains(&0) {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Readout,
            path,
            format!("resolution level {} declares an empty extent", level.level),
        ));
    }
    Extent::checked(size[0], size[1], size[2]).ok_or_else(|| {
        crate::error::Error::unsupported(
            crate::error::Format::Readout,
            path,
            format!(
                "resolution level {} declares an extent outside the supported range",
                level.level
            ),
        )
    })
}

fn views(image: &ImageInfo, format: VoxelFormat) -> Vec<View> {
    let channels = image.size_c.max(1);
    let samples = image.samples_per_pixel.max(1);
    (0..channels)
        .flat_map(|channel| {
            (0..samples).map(move |sample| View {
                channel,
                sample: sample as usize,
                format,
            })
        })
        .collect()
}

fn identity(
    image: &ImageInfo,
    view: View,
    index: usize,
) -> (String, [f32; 3], Option<Illumination>) {
    let source = image
        .channels
        .iter()
        .find(|channel| channel.index == view.channel);
    let base = source
        .and_then(|channel| channel.name.as_deref().or(channel.fluorophore.as_deref()))
        .filter(|name| !name.trim().is_empty())
        .map_or_else(|| name_of(view.channel), str::to_string);
    let (name, tint) = if image.samples_per_pixel <= 1 {
        let tint = source
            .and_then(|channel| channel.color.as_deref())
            .and_then(color)
            .or_else(|| tint_for_name(&base))
            .unwrap_or_else(|| tint_of(index as u32));
        (base, tint)
    } else {
        let (suffix, tint) = match view.sample {
            0 => ("Red", RED),
            1 => ("Green", GREEN),
            _ => ("Blue", BLUE),
        };
        (format!("{base} {suffix}"), tint)
    };
    let illumination = source
        .and_then(|channel| channel.acquisition_mode.as_deref())
        .and_then(Illumination::of);
    (name, tint, illumination)
}

fn color_components(image: &ImageInfo) -> bool {
    if image.samples_per_pixel > 1 {
        return true;
    }
    if image.size_c != 3 {
        return false;
    }
    let primaries = ["#0000ff", "#00ff00", "#ff0000"];
    let mut colors = image
        .channels
        .iter()
        .filter_map(|channel| channel.color.as_deref())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>();
    colors.sort();
    colors.len() == 3
        && colors
            .iter()
            .zip(primaries)
            .all(|(held, want)| held == want)
}

fn channel(image: &ImageInfo, view: View, index: usize, probe: Measured) -> ChannelInfo {
    let (name, tint, illumination) = identity(image, view, index);
    let info =
        ChannelInfo::measured(name, tint, probe, view.format).with_illumination(illumination);
    if color_components(image) {
        info.with_color()
            .with_window(Intensity::new(0.0, view.format.display_maximum()))
    } else {
        info
    }
}

fn placeholder(image: &ImageInfo, view: View, index: usize) -> ChannelInfo {
    let (name, tint, illumination) = identity(image, view, index);
    let range = integer_range(view.format)
        .expect("a deferred channel is measured over an integer intensity range");
    let info =
        ChannelInfo::declared(name, tint, range, view.format).with_illumination(illumination);
    if color_components(image) {
        info.with_color()
            .with_window(Intensity::new(0.0, view.format.display_maximum()))
    } else {
        info
    }
}

fn integer_range(format: VoxelFormat) -> Option<Intensity> {
    Some(match format {
        VoxelFormat::U8 => Intensity::new(0.0, f32::from(u8::MAX)),
        VoxelFormat::U16 => Intensity::new(0.0, f32::from(u16::MAX)),
        VoxelFormat::U32 => Intensity::new(0.0, u32::MAX as f32),
        VoxelFormat::U64 => Intensity::new(0.0, u64::MAX as f32),
        VoxelFormat::I8 => Intensity::new(f32::from(i8::MIN), f32::from(i8::MAX)),
        VoxelFormat::I16 => Intensity::new(f32::from(i16::MIN), f32::from(i16::MAX)),
        VoxelFormat::I32 => Intensity::new(i32::MIN as f32, i32::MAX as f32),
        VoxelFormat::I64 => Intensity::new(i64::MIN as f32, i64::MAX as f32),
        VoxelFormat::F32 | VoxelFormat::F64 => return None,
    })
}

fn format_of(pixel: PixelType) -> Option<VoxelFormat> {
    match pixel {
        PixelType::Uint8 => Some(VoxelFormat::U8),
        PixelType::Uint16 => Some(VoxelFormat::U16),
        PixelType::Uint32 => Some(VoxelFormat::U32),
        PixelType::Uint64 => Some(VoxelFormat::U64),
        PixelType::Int8 => Some(VoxelFormat::I8),
        PixelType::Int16 => Some(VoxelFormat::I16),
        PixelType::Int32 => Some(VoxelFormat::I32),
        PixelType::Int64 => Some(VoxelFormat::I64),
        PixelType::Float => Some(VoxelFormat::F32),
        PixelType::Double => Some(VoxelFormat::F64),
        _ => None,
    }
}

fn spacing(path: &Path, image: &ImageInfo) -> Result<(Spacing, Calibration), Error> {
    let axis = |value: Option<f64>, name: &str| -> Result<Option<f32>, Error> {
        match value {
            None => Ok(None),
            Some(value) => {
                let scaled = value as f32;
                if value.is_finite() && value > 0.0 && scaled.is_finite() && scaled > 0.0 {
                    Ok(Some(scaled))
                } else {
                    Err(crate::error::Error::unsupported(
                        crate::error::Format::Readout,
                        path,
                        format!("the image declares an invalid physical size on its {name} axis"),
                    ))
                }
            }
        }
    };
    let Some(x) = axis(image.physical_size.x, "x")? else {
        if image.physical_size.y.is_some() || image.physical_size.z.is_some() {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Readout,
                path,
                "the image declares physical sizes on some axes but not on x",
            ));
        }
        return Ok((Spacing::new(1.0, 1.0, 1.0), Calibration::Uncalibrated));
    };
    let y = axis(image.physical_size.y, "y")?.unwrap_or(x);
    let Some(z) = axis(image.physical_size.z, "z")? else {
        let calibration = if image.size_z > 1 {
            Calibration::Assumed
        } else {
            Calibration::Recorded
        };
        return Ok((Spacing::new(x, y, x), calibration));
    };
    Ok((Spacing::new(x, y, z), Calibration::Recorded))
}

fn interval(path: &Path, image: &ImageInfo) -> Result<f32, Error> {
    match image.time_increment_s {
        None => Ok(1.0),
        Some(value) => {
            let scaled = value as f32;
            if value.is_finite() && value > 0.0 && scaled.is_finite() && scaled > 0.0 {
                Ok(scaled)
            } else {
                Err(crate::error::Error::unsupported(
                    crate::error::Format::Readout,
                    path,
                    "the image declares an invalid time increment",
                ))
            }
        }
    }
}

fn source_identity(path: &Path, index: u32) -> Result<u64, Error> {
    let metadata = std::fs::metadata(path).map_err(|error| {
        crate::error::Error::read(crate::error::Format::Readout, path, error.to_string())
    })?;
    let hash = grana_file::identity(path, &metadata);
    Ok(grana_file::mix(hash, u64::from(index)))
}

fn color(value: &str) -> Option<[f32; 3]> {
    let hex = value.strip_prefix('#')?;
    let bytes = hex.as_bytes();
    if bytes.len() != 6 {
        return None;
    }
    let component = |pair: &[u8]| {
        let text = std::str::from_utf8(pair).ok()?;
        u8::from_str_radix(text, 16)
            .ok()
            .map(|value| f32::from(value) / 255.0)
    };
    Some([
        component(&bytes[0..2])?,
        component(&bytes[2..4])?,
        component(&bytes[4..6])?,
    ])
}
