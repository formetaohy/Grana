use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use grana_volume::{
    Calibration, Census, ChannelInfo, Extent, Level, Pyramid, Spacing, VoxelData, VoxelFormat,
    name_of, tint_of,
};
use hdf5_pure::AttrValue;

use crate::ims::Error;
use crate::ims::plane::{ChunkCache, PlaneDataset};
use crate::ims::store::Store;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    extent: Extent,
    channels: usize,
    frames: u32,
    name: Option<String>,
}

impl Scene {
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

struct LevelInfo {
    group: u32,
    extent: Extent,
}

struct Document {
    path: PathBuf,
    store: Store,
    levels: Vec<LevelInfo>,
    frames: u32,
    channels: u32,
    format: VoxelFormat,
    name: Option<String>,
    interval: f32,
    spacing: Spacing,
    calibration: Calibration,
    channel_names: Vec<String>,
    channel_tints: Vec<[f32; 3]>,
    channel_tables: Vec<Option<grana_volume::ColorTable>>,
    planes: Mutex<HashMap<String, Arc<PlaneDataset>>>,
    chunks: ChunkCache,
}

pub struct Image {
    path: PathBuf,
    name: String,
    scenes: Vec<Scene>,
    pyramid: Pyramid,
    document: Document,
}

pub fn scenes(path: &Path) -> Result<Vec<Scene>, Error> {
    Ok(Document::open(path)?.scene_list())
}

pub fn scene_count(path: &Path) -> Result<usize, Error> {
    Ok(Document::open(path)?.scene_list().len())
}

pub fn dataset_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("IMS")
        .to_string()
}

fn numbered(names: &[String], prefix: &str) -> Vec<u32> {
    let mut found: Vec<u32> = names
        .iter()
        .filter_map(|name| name.strip_prefix(prefix)?.trim().parse().ok())
        .collect();
    found.sort_unstable();
    found
}

fn attr_text(attribute: &AttrValue) -> Option<String> {
    let joined = |parts: &[String]| parts.concat().trim_end_matches('\0').trim().to_string();
    let value = match attribute {
        AttrValue::String(value)
        | AttrValue::AsciiString(value)
        | AttrValue::VarLenString(value)
        | AttrValue::VarLenAsciiString(value) => value.trim().to_string(),
        AttrValue::StringSized { value, .. } | AttrValue::AsciiStringSized { value, .. } => {
            value.trim().to_string()
        }
        AttrValue::StringArray(parts)
        | AttrValue::AsciiStringArray(parts)
        | AttrValue::VarLenStringArray(parts)
        | AttrValue::VarLenAsciiStringArray(parts)
        | AttrValue::VarLenAsciiCharArray(parts) => joined(parts),
        AttrValue::StringArraySized { values, .. }
        | AttrValue::AsciiStringArraySized { values, .. } => joined(values),
        _ => return None,
    };
    (!value.is_empty()).then_some(value)
}

fn attrs_text(attrs: &std::collections::HashMap<String, AttrValue>) -> BTreeMap<String, String> {
    attrs
        .iter()
        .filter_map(|(key, value)| attr_text(value).map(|text| (key.clone(), text)))
        .collect()
}

fn group_attrs(store: &Store, path: &str) -> Result<BTreeMap<String, String>, Error> {
    let file_path = store.path();
    let group = store.h5().group(path).map_err(|error| {
        crate::error::Error::read(
            crate::error::Format::Ims,
            file_path,
            format!("{path}: {error}"),
        )
    })?;
    let attrs = group.attrs().map_err(|error| {
        crate::error::Error::read(
            crate::error::Format::Ims,
            file_path,
            format!("{path}: {error}"),
        )
    })?;
    Ok(attrs_text(&attrs))
}

fn size_attr(
    path: &Path,
    attrs: &BTreeMap<String, String>,
    key: &str,
) -> Result<Option<u64>, Error> {
    match attrs.get(key) {
        None => Ok(None),
        Some(text) => text
            .trim()
            .parse::<u64>()
            .map(Some)
            .map_err(|error| {
                crate::error::Error::metadata(
                    crate::error::Format::Ims,
                    path,
                    format!("the IMS attribute `{key}={text}` is not a size: {error}"),
                )
            })
            .and_then(|value| {
                if value == Some(0) {
                    Err(crate::error::Error::metadata(
                        crate::error::Format::Ims,
                        path,
                        format!("the IMS attribute `{key}` declares an empty size"),
                    ))
                } else {
                    Ok(value)
                }
            }),
    }
}

fn extent_number(
    path: &Path,
    attrs: &BTreeMap<String, String>,
    key: &str,
) -> Result<Option<f64>, Error> {
    match attrs.get(key) {
        None => Ok(None),
        Some(text) => text.trim().parse::<f64>().map(Some).map_err(|error| {
            crate::error::Error::metadata(
                crate::error::Format::Ims,
                path,
                format!("the IMS attribute `{key}={text}` is not a number: {error}"),
            )
        }),
    }
}

fn unit_micrometres(path: &Path, unit: Option<&str>) -> Result<f64, Error> {
    Ok(match unit.map_or("", str::trim) {
        "" | "um" | "µm" | "μm" | "micron" | "microns" | "micrometer" | "micrometers"
        | "micrometre" | "micrometres" => 1.0,
        "nm" | "nanometer" | "nanometers" | "nanometre" | "nanometres" => 1e-3,
        "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => 1e3,
        "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => 1e4,
        "m" | "meter" | "meters" | "metre" | "metres" => 1e6,
        other => {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Ims,
                path,
                format!("the IMS length unit `{other}` is not supported"),
            ));
        }
    })
}

fn axis_step(
    path: &Path,
    image_info: &BTreeMap<String, String>,
    axis: usize,
    factor: f64,
) -> Result<Option<f32>, Error> {
    let low = extent_number(path, image_info, &format!("ExtMin{axis}"))?;
    let high = extent_number(path, image_info, &format!("ExtMax{axis}"))?;
    match (low, high) {
        (Some(low), Some(high)) => {
            let step = (high - low) * factor;
            if step.is_finite() && step > 0.0 {
                Ok(Some(step as f32))
            } else {
                Err(crate::error::Error::metadata(
                    crate::error::Format::Ims,
                    path,
                    format!(
                        "the IMS extent on axis {axis} declares a step outside its valid range"
                    ),
                ))
            }
        }
        (None, None) => Ok(None),
        _ => Err(crate::error::Error::metadata(
            crate::error::Format::Ims,
            path,
            format!("the IMS extent declares only one bound on axis {axis}"),
        )),
    }
}

fn color_of(text: Option<&String>) -> Option<[f32; 3]> {
    let text = text?;
    let values: Vec<f64> = text
        .split_whitespace()
        .filter_map(|part| part.parse().ok())
        .collect();
    if values.len() < 3
        || values
            .iter()
            .take(3)
            .any(|value| !(0.0..=1.0).contains(value))
    {
        return None;
    }
    Some([0, 1, 2].map(|index| (values[index] * 255.0).round() as u8 as f32 / 255.0))
}

fn color_table_of(
    store: &Store,
    path: &Path,
    channel: u32,
    declared: Option<&String>,
) -> Result<grana_volume::ColorTable, Error> {
    let dataset_path = format!("DataSetInfo/Channel {channel}/ColorTable");
    let invalid =
        |detail: String| crate::error::Error::metadata(crate::error::Format::Ims, path, detail);
    let dataset = store.h5().dataset(&dataset_path).map_err(|error| {
        crate::error::Error::read(
            crate::error::Format::Ims,
            path,
            format!("{dataset_path}: {error}"),
        )
    })?;
    let raw = dataset.read_raw().map_err(|error| {
        crate::error::Error::read(
            crate::error::Format::Ims,
            path,
            format!("{dataset_path}: {error}"),
        )
    })?;
    let text = std::str::from_utf8(&raw)
        .map_err(|_| invalid(format!("the color table of channel {channel} is not text")))?;
    parse_color_table(text, declared, path, channel)
}

fn parse_color_table(
    text: &str,
    declared: Option<&String>,
    path: &Path,
    channel: u32,
) -> Result<grana_volume::ColorTable, Error> {
    let invalid =
        |detail: String| crate::error::Error::metadata(crate::error::Format::Ims, path, detail);
    let mut values = Vec::new();
    for token in text.split_whitespace() {
        let value: f32 = token.parse().map_err(|_| {
            invalid(format!(
                "the color table of channel {channel} holds the non-number `{token}`"
            ))
        })?;
        if !(0.0..=1.0).contains(&value) {
            return Err(invalid(format!(
                "the color table of channel {channel} holds {value}, outside the srgb range"
            )));
        }
        values.push(value);
    }
    if !values.len().is_multiple_of(3) || values.is_empty() {
        return Err(invalid(format!(
            "the color table of channel {channel} does not hold whole colours"
        )));
    }
    let entries = values.len() / 3;
    let declared_entries = match declared {
        None => entries,
        Some(text) => text.trim().parse::<usize>().map_err(|_| {
            invalid(format!(
                "the color table length of channel {channel} is not a number"
            ))
        })?,
    };
    if declared_entries != entries {
        return Err(invalid(format!(
            "the color table of channel {channel} holds {entries} colours where {declared_entries} are declared"
        )));
    }
    if !(2..=grana_volume::ColorTable::LIMIT).contains(&entries) {
        return Err(invalid(format!(
            "the color table of channel {channel} holds {entries} colours outside two to {}",
            grana_volume::ColorTable::LIMIT
        )));
    }
    Ok(grana_volume::ColorTable::new(
        values
            .as_chunks::<3>()
            .0
            .iter()
            .map(|chunk| [chunk[0], chunk[1], chunk[2]])
            .collect(),
    ))
}

fn data_path(level: u32, time: u32, channel: u32) -> String {
    format!("DataSet/ResolutionLevel {level}/TimePoint {time}/Channel {channel}/Data")
}

fn parse_stamp(text: &str) -> Option<f64> {
    let (date, time) = text.trim().split_once(' ')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if leap {
                29
            } else {
                28
            }
        }
    };
    if day == 0 || day > month_days {
        return None;
    }
    let mut time_parts = time.split(':');
    let hour: u32 = time_parts.next()?.parse().ok()?;
    let minute: u32 = time_parts.next()?.parse().ok()?;
    let second_text = time_parts.next()?;
    if time_parts.next().is_some() || hour > 23 || minute > 59 {
        return None;
    }
    let (seconds, fraction) = match second_text.split_once('.') {
        Some((whole, digits)) => {
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            (whole.parse::<u32>().ok()?, digits)
        }
        None => (second_text.parse().ok()?, ""),
    };
    if seconds > 60 {
        return None;
    }
    let divisor = 10f64.powi(fraction.len() as i32);
    let micros: f64 = if fraction.is_empty() {
        0.0
    } else {
        fraction.parse::<f64>().ok()? / divisor
    };
    let days = days_from_civil(year, month, day);
    Some(days as f64 * 86400.0 + f64::from(hour * 3600 + minute * 60 + seconds) + micros)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

impl Document {
    fn open(path: &Path) -> Result<Self, Error> {
        let store = Store::open(path)?;
        let h5 = store.h5();
        if h5.group("DataSet").is_err() {
            if h5.group("Scene8").is_ok() || h5.group("Scene").is_ok() {
                return Err(crate::error::Error::unsupported(
                    crate::error::Format::Ims,
                    path,
                    "an Imaris scene file without image data holds objects but no image; open the .ims image the objects were made on",
                ));
            }
            return Err(crate::error::Error::metadata(
                crate::error::Format::Ims,
                path,
                "no DataSet group: not an Imaris 5 file, or the file is truncated",
            ));
        }
        let level_names = h5
            .group("DataSet")
            .map_err(|error| {
                crate::error::Error::read(
                    crate::error::Format::Ims,
                    path,
                    format!("DataSet: {error}"),
                )
            })?
            .groups()
            .map_err(|error| {
                crate::error::Error::read(
                    crate::error::Format::Ims,
                    path,
                    format!("DataSet: {error}"),
                )
            })?;
        let level_ids = numbered(&level_names, "ResolutionLevel");
        if level_ids.is_empty() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Ims,
                path,
                "DataSet holds no `ResolutionLevel N` group",
            ));
        }
        let first_level = level_ids[0];
        let level0 = format!("DataSet/ResolutionLevel {first_level}");
        let time_names = h5
            .group(&level0)
            .and_then(|group| group.groups())
            .map_err(|error| {
                crate::error::Error::read(
                    crate::error::Format::Ims,
                    path,
                    format!("{level0}: {error}"),
                )
            })?;
        let times = numbered(&time_names, "TimePoint");
        if times.is_empty() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Ims,
                path,
                format!("{level0} holds no `TimePoint N` group"),
            ));
        }
        let first_time = format!("{level0}/TimePoint {}", times[0]);
        let channel_names = h5
            .group(&first_time)
            .and_then(|group| group.groups())
            .map_err(|error| {
                crate::error::Error::read(
                    crate::error::Format::Ims,
                    path,
                    format!("{first_time}: {error}"),
                )
            })?;
        let channels = numbered(&channel_names, "Channel");
        if channels.is_empty() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Ims,
                path,
                format!("{first_time} holds no `Channel N` group"),
            ));
        }
        if times
            .iter()
            .enumerate()
            .any(|(index, held)| *held != index as u32)
            || channels
                .iter()
                .enumerate()
                .any(|(index, held)| *held != index as u32)
        {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Ims,
                path,
                "TimePoint / Channel groups are not numbered 0..n without gaps",
            ));
        }
        let mut info_groups: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        if let Ok(group) = h5.group("DataSetInfo")
            && let Ok(names) = group.groups()
        {
            for name in names {
                if let Ok(attrs) = group_attrs(&store, &format!("DataSetInfo/{name}")) {
                    info_groups.insert(name, attrs);
                }
            }
        }
        let image_info = info_groups.get("Image").cloned().unwrap_or_default();
        let factor = unit_micrometres(path, image_info.get("Unit").map(String::as_str))?;
        let mut levels = Vec::with_capacity(level_ids.len());
        let mut format: Option<VoxelFormat> = None;
        for (position, level) in level_ids.iter().enumerate() {
            let probe_path = data_path(*level, times[0], channels[0]);
            let probe = PlaneDataset::open(&store, &probe_path)?;
            let stored = probe.shape();
            if format.is_none() {
                format = Some(probe.format());
            }
            let group_path = format!(
                "DataSet/ResolutionLevel {level}/TimePoint {}/Channel 0",
                times[0]
            );
            let attrs = group_attrs(&store, &group_path).unwrap_or_default();
            let pick = |key: &str, axis: usize, stored_value: u64| -> Result<u64, Error> {
                if let Some(value) = size_attr(path, &attrs, key)? {
                    return Ok(value);
                }
                if position == 0 {
                    let image_key = ["X", "Y", "Z"][axis];
                    if let Some(value) = size_attr(path, &image_info, image_key)? {
                        return Ok(value);
                    }
                }
                Ok(stored_value)
            };
            let size_x = pick("ImageSizeX", 0, stored[2])?;
            let size_y = pick("ImageSizeY", 1, stored[1])?;
            let size_z = pick("ImageSizeZ", 2, stored[0])?;
            if size_x > stored[2] || size_y > stored[1] || size_z > stored[0] {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Ims,
                    path,
                    format!(
                        "image size {size_x}x{size_y}x{size_z} exceeds the stored extent {stored:?}"
                    ),
                ));
            }
            let extent = Extent::checked(
                u32::try_from(size_x).map_err(|_| {
                    crate::error::Error::metadata(
                        crate::error::Format::Ims,
                        path,
                        "the image extent overflows",
                    )
                })?,
                u32::try_from(size_y).map_err(|_| {
                    crate::error::Error::metadata(
                        crate::error::Format::Ims,
                        path,
                        "the image extent overflows",
                    )
                })?,
                u32::try_from(size_z).map_err(|_| {
                    crate::error::Error::metadata(
                        crate::error::Format::Ims,
                        path,
                        "the image extent overflows",
                    )
                })?,
            )
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Ims,
                    path,
                    "the image extent is outside the supported range",
                )
            })?;
            levels.push(LevelInfo {
                group: *level,
                extent,
            });
        }
        let format = format.expect("the first level declares its sample type");
        for level in &levels {
            for time in &times {
                for channel in &channels {
                    let plane =
                        PlaneDataset::open(&store, &data_path(level.group, *time, *channel))?;
                    if plane.format() != format {
                        return Err(crate::error::Error::metadata(
                            crate::error::Format::Ims,
                            path,
                            format!(
                                "{} stores a different sample type than level 0 channel 0",
                                data_path(level.group, *time, *channel)
                            ),
                        ));
                    }
                    let stored = plane.shape();
                    if stored[2] < u64::from(level.extent.x())
                        || stored[1] < u64::from(level.extent.y())
                        || stored[0] < u64::from(level.extent.z())
                    {
                        return Err(crate::error::Error::metadata(
                            crate::error::Format::Ims,
                            path,
                            format!(
                                "{}: stored extent {stored:?} is smaller than the image size",
                                data_path(level.group, *time, *channel)
                            ),
                        ));
                    }
                }
            }
        }
        let base = levels[0].extent;
        let x = axis_step(path, &image_info, 0, factor / f64::from(base.x()))?;
        let (spacing, calibration) = match x {
            None => {
                if extent_number(path, &image_info, "ExtMin1")?.is_some()
                    || extent_number(path, &image_info, "ExtMax1")?.is_some()
                    || extent_number(path, &image_info, "ExtMin2")?.is_some()
                    || extent_number(path, &image_info, "ExtMax2")?.is_some()
                {
                    return Err(crate::error::Error::metadata(
                        crate::error::Format::Ims,
                        path,
                        "the IMS extent declares bounds on some axes but not on x",
                    ));
                }
                (Spacing::new(1.0, 1.0, 1.0), Calibration::Uncalibrated)
            }
            Some(x) => {
                let y = axis_step(path, &image_info, 1, factor / f64::from(base.y()))?.unwrap_or(x);
                let z_step = match base.z() > 1 {
                    true => axis_step(path, &image_info, 2, factor / f64::from(base.z()))?,
                    false => None,
                };
                match z_step {
                    Some(z) => (Spacing::new(x, y, z), Calibration::Recorded),
                    None => {
                        let calibration = if base.z() > 1 {
                            Calibration::Assumed
                        } else {
                            Calibration::Recorded
                        };
                        (Spacing::new(x, y, x), calibration)
                    }
                }
            }
        };
        let mut stamps: Vec<f64> = Vec::new();
        let mut complete = true;
        if let Some(time_info) = info_groups.get("TimeInfo") {
            for index in 1..=times.len() {
                match time_info.get(&format!("TimePoint{index}")) {
                    Some(text) => {
                        let stamp = parse_stamp(text).ok_or_else(|| {
                            crate::error::Error::metadata(
                                crate::error::Format::Ims,
                                path,
                                format!("the IMS TimePoint{index} stamp `{text}` is invalid"),
                            )
                        })?;
                        stamps.push(stamp);
                    }
                    None => {
                        complete = false;
                        break;
                    }
                }
            }
        }
        let interval = if complete && stamps.len() == times.len() && times.len() > 1 {
            let span = stamps[stamps.len() - 1] - stamps[0];
            let step = span / (times.len() - 1) as f64;
            if step > 0.0 && step.is_finite() {
                step as f32
            } else {
                1.0
            }
        } else {
            1.0
        };
        let mut channel_names = Vec::with_capacity(channels.len());
        let mut channel_tints = Vec::with_capacity(channels.len());
        let mut channel_tables = Vec::with_capacity(channels.len());
        for channel in 0..channels.len() as u32 {
            let info = info_groups
                .get(&format!("Channel {channel}"))
                .cloned()
                .unwrap_or_default();
            let name = info
                .get("Name")
                .filter(|name| !name.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| name_of(channel));
            let tint = color_of(info.get("Color")).unwrap_or_else(|| tint_of(channel));
            let table = match info.get("ColorMode").map(String::as_str) {
                Some("TableColor") => Some(color_table_of(
                    &store,
                    path,
                    channel,
                    info.get("ColorTableLength"),
                )?),
                _ => None,
            };
            channel_names.push(name);
            channel_tints.push(tint);
            channel_tables.push(table);
        }
        let name = image_info
            .get("Name")
            .map(|held| {
                held.rsplit(['\\', '/'])
                    .next()
                    .unwrap_or(held.as_str())
                    .to_string()
            })
            .filter(|held| !held.trim().is_empty());
        Ok(Self {
            path: path.to_path_buf(),
            store,
            levels,
            frames: times.len() as u32,
            channels: channels.len() as u32,
            format,
            name,
            interval,
            spacing,
            calibration,
            channel_names,
            channel_tints,
            channel_tables,
            planes: Mutex::new(HashMap::new()),
            chunks: ChunkCache::new(),
        })
    }

    fn scene_list(&self) -> Vec<Scene> {
        vec![Scene::new(
            self.levels[0].extent,
            self.channels as usize,
            self.frames,
            self.name.clone(),
        )]
    }

    fn plane(&self, level: u32, time: u32, channel: u32) -> Result<Arc<PlaneDataset>, Error> {
        let key = data_path(level, time, channel);
        {
            let planes = self.planes.lock().map_err(|_| {
                crate::error::Error::read(
                    crate::error::Format::Ims,
                    &self.path,
                    "the plane cache lock was poisoned",
                )
            })?;
            if let Some(held) = planes.get(&key) {
                return Ok(Arc::clone(held));
            }
        }
        let plane = Arc::new(PlaneDataset::open(&self.store, &key)?);
        let mut planes = self.planes.lock().map_err(|_| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                &self.path,
                "the plane cache lock was poisoned",
            )
        })?;
        Ok(Arc::clone(planes.entry(key).or_insert(plane)))
    }

    fn region_data(
        &self,
        level: usize,
        time: u32,
        channel: u32,
        ranges: &[Range<u32>; 3],
    ) -> Result<VoxelData, Error> {
        let info = &self.levels[level];
        let plane = self.plane(info.group, time, channel)?;
        let mut bytes = Vec::new();
        for z in ranges[2].clone() {
            let part = plane.read_region(
                &self.store,
                &self.chunks,
                u64::from(z),
                (
                    u64::from(ranges[0].start),
                    u64::from(ranges[1].start),
                    u64::from(ranges[0].end - ranges[0].start),
                    u64::from(ranges[1].end - ranges[1].start),
                ),
                (u64::from(info.extent.x()), u64::from(info.extent.y())),
            )?;
            bytes.extend_from_slice(&part);
        }
        Ok(VoxelData::reinterpret(self.format, &bytes))
    }
}

impl Image {
    pub fn open(path: &Path, series: usize) -> Result<Self, Error> {
        let document = Document::open(path)?;
        if series > 0 {
            return Err(crate::error::Error::region(
                crate::error::Format::Ims,
                path,
                format!(
                    "the IMS image holds 1 scene and scene {} was requested",
                    series + 1
                ),
            ));
        }
        let base = document.levels[0].extent;
        let mut channels = Vec::with_capacity(document.channels as usize);
        for channel in 0..document.channels as usize {
            let mut census = Census::of(base, document.frames);
            let measured = census.measure(None, |time, ranges| {
                document.region_data(0, time, channel as u32, &ranges)
            })?;
            let name = document.channel_names[channel].clone();
            let tint = document.channel_tints[channel];
            let info = match &document.channel_tables[channel] {
                Some(table) => ChannelInfo::declared(name, tint, table.indices(), document.format)
                    .with_color_table(table.clone())
                    .with_background(measured.background()),
                None => ChannelInfo::measured(name, tint, measured, document.format),
            };
            channels.push(info);
        }
        let spacing = document.spacing;
        let levels: Vec<Level> = document
            .levels
            .iter()
            .map(|level| {
                let extent = level.extent;
                let scale = |axis: u32, finest: u32| finest as f32 / axis as f32;
                Level::new(
                    extent,
                    Spacing::new(
                        spacing.x() * scale(extent.x(), base.x()),
                        spacing.y() * scale(extent.y(), base.y()),
                        spacing.z() * scale(extent.z(), base.z()),
                    ),
                )
            })
            .collect();
        let stored = levels.len();
        let pyramid = Pyramid::new(
            levels,
            stored,
            channels,
            document.frames,
            document.interval,
            document.calibration,
        );
        let name = document.name.clone().unwrap_or_else(|| dataset_name(path));
        Ok(Self {
            path: path.to_path_buf(),
            name,
            scenes: document.scene_list(),
            pyramid,
            document,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn stamp(&self) -> u64 {
        self.document.store.identity()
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
        if level >= self.pyramid.level_count() {
            return Err(crate::error::Error::region(
                crate::error::Format::Ims,
                &self.path,
                "the requested resolution level does not exist",
            ));
        }
        if time >= self.document.frames {
            return Err(crate::error::Error::region(
                crate::error::Format::Ims,
                &self.path,
                "the requested frame does not exist",
            ));
        }
        if channel >= self.document.channels as usize {
            return Err(crate::error::Error::region(
                crate::error::Format::Ims,
                &self.path,
                "the requested channel does not exist",
            ));
        }
        let extent = self.pyramid.level(level).extent();
        let inside = x.start < x.end
            && x.end <= extent.x()
            && y.start < y.end
            && y.end <= extent.y()
            && z.start < z.end
            && z.end <= extent.z();
        if !inside {
            return Err(crate::error::Error::region(
                crate::error::Format::Ims,
                &self.path,
                "the region lies outside the image extent",
            ));
        }
        self.document
            .region_data(level, time, channel as u32, &[x, y, z])
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::parse_color_table;

    #[test]
    fn an_imaris_table_colour_parses_as_srgb_triples() {
        let path = Path::new("fixture.ims");
        let declared = "3".to_string();
        let table = parse_color_table(
            "0.000 0.000 0.000 0.196 0.631 0.169 0.008 0.008 0.008",
            Some(&declared),
            path,
            0,
        )
        .expect("the table colour parses");
        assert_eq!(table.indices().max(), 2.5);
        let short = parse_color_table("0.0 0.0 0.0 1.0", None, path, 0);
        assert!(short.is_err(), "a torn colour is refused");
        let declared_mismatch =
            parse_color_table("0.0 0.0 0.0 1.0 1.0 1.0", Some(&declared), path, 0);
        assert!(
            declared_mismatch.is_err(),
            "an undeclared length is refused"
        );
        let out_of_range = parse_color_table("0.0 0.0 0.0 1.5 0.0 0.0", None, path, 0);
        assert!(out_of_range.is_err(), "a component outside srgb is refused");
    }
}
