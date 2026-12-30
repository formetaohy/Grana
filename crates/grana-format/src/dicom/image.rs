use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_core::{
    Calibration, Census, ChannelInfo, Extent, Intensity, Level, Pyramid, Spacing, VoxelData,
};
use grana_store::Pages;

use crate::dicom::FORMAT_ID;
use crate::dicom::frame;
use crate::dicom::metadata::{self, Header, Layout};
use crate::dicom::parse;
use crate::dicom::source::Source;
use crate::error::{Error, Format};

pub const EXTENSIONS: [&str; 2] = ["dcm", "dicom"];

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

struct Member {
    source: Arc<Source>,
    header: Arc<Header>,
}

type MemberFile = (PathBuf, Arc<Source>, Arc<Header>);
type FrameSlot = (usize, u32);

struct SlideLevel {
    member: usize,
    extent: Extent,
    spacing: Spacing,
    across: u32,
    down: u32,
    tiles: Option<Vec<u32>>,
}

struct Prepared {
    header: Arc<Header>,
    members: Vec<Member>,
    frame_map: Vec<FrameSlot>,
    levels: Vec<SlideLevel>,
}

pub struct Image {
    name: String,
    stamp: u64,
    location: PathBuf,
    scenes: Vec<Scene>,
    pyramid: Pyramid,
    header: Arc<Header>,
    members: Vec<Member>,
    frame_map: Vec<FrameSlot>,
    levels: Vec<SlideLevel>,
    frames: Arc<Pages<u64, Vec<u8>, Error>>,
}

fn cache_key(member: usize, frame: u32) -> u64 {
    (member as u64) << 32 | u64::from(frame)
}

fn channel_info(header: &Header, channel: usize, measured: grana_core::Measured) -> ChannelInfo {
    let info = ChannelInfo::measured(
        header.channel_names[channel].clone(),
        header.tint(channel),
        measured,
        header.format,
    );
    if header.samples > 1 {
        info.with_color()
            .with_window(Intensity::new(0.0, header.format.display_maximum()))
    } else {
        info
    }
}

fn declared_channel_info(header: &Header, channel: usize) -> ChannelInfo {
    let range = Intensity::new(0.0, header.format.display_maximum());
    let info = ChannelInfo::declared(
        header.channel_names[channel].clone(),
        header.tint(channel),
        range,
        header.format,
    );
    if header.samples > 1 {
        info.with_color().with_window(range)
    } else {
        info
    }
}

fn associated(header: &Header) -> bool {
    crate::dicom::metadata::associated_type(&header.image_type)
}

pub fn is_dicom(path: &Path) -> bool {
    if path.is_dir() {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    use std::io::Read;
    let mut head = [0u8; 132];
    let mut filled = 0usize;
    while filled < head.len() {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(_) => return false,
        }
    }
    if filled >= 132 && &head[128..132] == b"DICM" {
        return true;
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    if !EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(extension))
    {
        return false;
    }
    if filled < 8 {
        return false;
    }
    let little = u16::from_le_bytes([head[0], head[1]]);
    let big = u16::from_be_bytes([head[0], head[1]]);
    little <= 0x0010 || big <= 0x0010
}

pub fn is_directory(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    if dicomdir_path(path).is_some() {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.file_type().is_ok_and(|kind| kind.is_file()) && extension_dicom(&entry.path())
    })
}

fn dicomdir_path(path: &Path) -> Option<PathBuf> {
    std::fs::read_dir(path).ok()?.flatten().find_map(|entry| {
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            return None;
        }
        let name = entry.file_name();
        let name = name.to_str()?;
        name.eq_ignore_ascii_case("DICOMDIR").then(|| entry.path())
    })
}

fn dicomdir_files(path: &Path) -> Result<Vec<PathBuf>, Error> {
    let reference = dicomdir_path(path).expect("a DICOMDIR folder holds its directory file");
    let source = Source::open(&reference)?;
    let parsed = parse::parse(&source)?;
    let records = parse::find(&parsed.elements, 0x0004, 0x1220).ok_or_else(|| {
        Error::metadata(
            Format::Dicom,
            &reference,
            "the DICOMDIR holds no directory record sequence",
        )
    })?;
    let parse::Value::Sequence(records) = &records.value else {
        return Err(Error::metadata(
            Format::Dicom,
            &reference,
            "the DICOMDIR directory record sequence is malformed",
        ));
    };
    let mut files = Vec::new();
    for record in records {
        let kind = parse::find(record, 0x0004, 0x1430).and_then(parse::text);
        if !kind
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("IMAGE"))
        {
            continue;
        }
        let referenced = parse::find(record, 0x0004, 0x1500).ok_or_else(|| {
            Error::metadata(
                Format::Dicom,
                &reference,
                "a DICOMDIR image record carries no referenced file",
            )
        })?;
        let parts = parse::texts(referenced)
            .into_iter()
            .map(|part| part.trim().to_string())
            .collect::<Vec<_>>();
        if parts.is_empty()
            || parts.iter().any(|part| {
                part.is_empty()
                    || part == "."
                    || part == ".."
                    || part.contains(['/', '\\', ':', '\0'])
            })
        {
            return Err(Error::metadata(
                Format::Dicom,
                &reference,
                "a DICOMDIR referenced file path is not a safe relative path",
            ));
        }
        let file = parts
            .iter()
            .fold(path.to_path_buf(), |held, part| held.join(part));
        if !file.is_file() {
            return Err(Error::open(
                Format::Dicom,
                &file,
                "the DICOMDIR references a file that does not exist",
            ));
        }
        if !files.contains(&file) {
            files.push(file);
        }
    }
    if files.is_empty() {
        return Err(Error::unsupported(
            Format::Dicom,
            path,
            "the DICOMDIR references no image files",
        ));
    }
    Ok(files)
}

fn extension_dicom(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
}

pub fn dataset_name(path: &Path) -> String {
    let name = if path.is_dir() {
        path.file_name()
    } else {
        path.file_stem()
    };
    name.and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("dataset")
        .to_string()
}

pub fn scenes(path: &Path) -> Result<Vec<Scene>, Error> {
    if path.is_dir() {
        let groups = directory_groups(path)?;
        let mut scenes = Vec::with_capacity(groups.len());
        for group in groups {
            let prepared = prepare_group(path, group)?;
            scenes.push(scene_of(&prepared.header)?);
        }
        return Ok(scenes);
    }
    let (_, header) = load_file(path)?;
    Ok(vec![scene_of(&header)?])
}

pub fn scene_count(path: &Path) -> Result<usize, Error> {
    Ok(scenes(path)?.len())
}

fn scene_of(header: &Header) -> Result<Scene, Error> {
    let (extent, frames) = match &header.matrix {
        Some(matrix) => (
            Extent::checked(matrix.columns, matrix.rows, matrix.focal_planes),
            1,
        ),
        None => (
            Extent::checked(header.columns, header.rows, header.depths),
            header.times,
        ),
    };
    let extent = extent.ok_or_else(|| {
        Error::metadata(
            Format::Dicom,
            Path::new(""),
            "the DICOM extent is outside the supported range",
        )
    })?;
    Ok(Scene::new(
        extent,
        header.channels,
        frames,
        header.series_name.clone(),
    ))
}

fn load_file(path: &Path) -> Result<(Arc<Source>, Arc<Header>), Error> {
    let mut source = Arc::new(Source::open(path)?);
    let parsed = parse::parse(&source)?;
    if let Some(bytes) = parsed.deflated {
        source = Arc::new(Source::memory(path, bytes));
    }
    let header = metadata::parse(
        &source,
        &parsed.elements,
        parsed.syntax.big(),
        &parsed.transfer_syntax,
    )?;
    Ok((source, Arc::new(header)))
}

fn scan_dicom_files(directory: &Path, files: &mut Vec<PathBuf>) -> Result<(), Error> {
    let entries = std::fs::read_dir(directory).map_err(|error| {
        Error::open(
            Format::Dicom,
            directory,
            format!("the directory cannot be read: {error}"),
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            Error::open(
                Format::Dicom,
                directory,
                format!("the directory cannot be read: {error}"),
            )
        })?;
        let candidate = entry.path();
        let kind = entry.file_type().map_err(|error| {
            Error::open(
                Format::Dicom,
                &candidate,
                format!("the entry type cannot be read: {error}"),
            )
        })?;
        if kind.is_dir() {
            scan_dicom_files(&candidate, files)?;
        } else if kind.is_file()
            && !candidate
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("DICOMDIR"))
            && (extension_dicom(&candidate) || is_dicom(&candidate))
        {
            files.push(candidate);
        }
    }
    Ok(())
}

fn directory_groups(path: &Path) -> Result<Vec<Vec<MemberFile>>, Error> {
    let mut files = match dicomdir_path(path) {
        Some(_) => dicomdir_files(path)?,
        None => Vec::new(),
    };
    let mut scanned = Vec::new();
    scan_dicom_files(path, &mut scanned)?;
    scanned.sort();
    for file in scanned {
        if !files.contains(&file) {
            files.push(file);
        }
    }
    if files.is_empty() {
        return Err(Error::unsupported(
            Format::Dicom,
            path,
            "the folder holds no DICOM file",
        ));
    }
    let mut groups: Vec<(Option<String>, Vec<MemberFile>)> = Vec::new();
    for file in files {
        let (source, header) = load_file(&file)?;
        let key = header.series_uid.clone();
        match groups.iter_mut().find(|(held, _)| *held == key) {
            Some((_, members)) => members.push((file, source, header)),
            None => groups.push((key, vec![(file, source, header)])),
        }
    }
    Ok(groups.into_iter().map(|(_, members)| members).collect())
}

fn check_frame_layout(header: &Header, source: &Source, findings: &mut crate::validate::Findings) {
    let location = source.path();
    match &header.layout {
        Layout::Native { offset, length } => {
            let frame_bytes = u64::from(header.rows)
                .checked_mul(u64::from(header.columns))
                .and_then(|pixels| pixels.checked_mul(u64::from(header.samples)))
                .and_then(|samples| samples.checked_mul(header.bytes_per_sample as u64));
            let needed = frame_bytes.and_then(|bytes| bytes.checked_mul(u64::from(header.frames)));
            let end = offset.checked_add(u64::from(*length));
            let inside = end.is_some_and(|end| end <= source.len())
                && needed.is_some_and(|needed| needed <= u64::from(*length));
            if !inside {
                findings.error(
                    "pixel_range",
                    format!(
                        "{}: PixelData ({length} bytes at offset {offset}) does not hold {} frame(s) inside the {}-byte file (truncated)",
                        location.display(),
                        header.frames,
                        source.len()
                    ),
                    Some(*offset),
                );
            }
        }
        Layout::Encapsulated { offsets, fragments } => {
            for fragment in fragments {
                if fragment
                    .offset
                    .checked_add(u64::from(fragment.length))
                    .is_none_or(|end| end > source.len())
                {
                    findings.error(
                        "truncated_fragment",
                        format!(
                            "{}: an encapsulated pixel fragment at offset {} runs past the {}-byte file",
                            location.display(),
                            fragment.offset,
                            source.len()
                        ),
                        Some(fragment.offset),
                    );
                }
            }
            if !offsets.is_empty() && offsets.len() != header.frames as usize {
                findings.error(
                    "pixel_offset_table",
                    format!(
                        "{}: the frame offset table names {} frame(s) where BasicOffsetTable expects {}",
                        location.display(),
                        offsets.len(),
                        header.frames
                    ),
                    None,
                );
                return;
            }
            for frame in 0..header.frames {
                let selected = if !offsets.is_empty() {
                    let start = offsets[frame as usize];
                    let end = offsets.get(frame as usize + 1).copied().unwrap_or(u32::MAX);
                    fragments
                        .iter()
                        .filter(|fragment| {
                            fragment.relative >= u64::from(start)
                                && fragment.relative < u64::from(end)
                        })
                        .count()
                } else if header.frames == 1 {
                    fragments.len()
                } else if fragments.len() == header.frames as usize {
                    1
                } else {
                    0
                };
                if selected == 0 {
                    findings.error(
                        "missing_frame",
                        format!(
                            "{}: compressed frame {frame} names no encapsulated pixel fragment",
                            location.display()
                        ),
                        None,
                    );
                }
            }
        }
    }
}

fn check_series_positions(members: &[Member], findings: &mut crate::validate::Findings) {
    if members.len() < 2
        || !members
            .iter()
            .all(|member| member.header.position.is_some())
    {
        return;
    }
    let axis = (0..3)
        .max_by(|left, right| {
            let span = |axis: usize| {
                let low = members
                    .iter()
                    .filter_map(|member| member.header.position.map(|position| position[axis]))
                    .fold(f64::INFINITY, f64::min);
                let high = members
                    .iter()
                    .filter_map(|member| member.header.position.map(|position| position[axis]))
                    .fold(f64::NEG_INFINITY, f64::max);
                high - low
            };
            span(*left)
                .partial_cmp(&span(*right))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(2);
    let mut positions = members
        .iter()
        .filter_map(|member| member.header.position.map(|position| position[axis]))
        .collect::<Vec<_>>();
    positions.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
    let gaps = positions
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .collect::<Vec<_>>();
    let mut positive = gaps
        .iter()
        .copied()
        .filter(|gap| *gap > 1.0e-6)
        .collect::<Vec<_>>();
    positive.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
    let median = positive.get(positive.len() / 2).copied();
    let recorded = members[0]
        .header
        .slice_spacing
        .map(|spacing| f64::from(spacing) / 1000.0);
    for (index, gap) in gaps.iter().copied().enumerate() {
        if gap <= 1.0e-6 {
            findings.error(
                "duplicate_slice",
                format!(
                    "{} and {} share slice position {:.3} mm on axis {axis}",
                    members[index].source.path().display(),
                    members[index + 1].source.path().display(),
                    positions[index]
                ),
                None,
            );
            continue;
        }
        let expected = recorded.filter(|spacing| *spacing > 1.0e-6).or(median);
        let Some(expected) = expected else {
            continue;
        };
        let ratio = gap / expected;
        if ratio > 1.5 {
            let missing = (ratio.round() as i64 - 1).max(1);
            findings.error(
                "missing_slice",
                format!(
                    "gap of {gap:.3} mm between slice positions {:.3} and {:.3} mm on axis {axis} spans {missing} missing slice(s) at {expected:.3} mm spacing",
                    positions[index], positions[index + 1]
                ),
                None,
            );
        }
    }
}

#[derive(Default)]
struct Decoded {
    frames: u64,
    bytes: u64,
}

fn frame_offset(header: &Header, frame: u32) -> Option<u64> {
    match &header.layout {
        Layout::Native { offset, .. } => {
            let bytes = u64::from(header.rows)
                .checked_mul(u64::from(header.columns))?
                .checked_mul(u64::from(header.samples))?
                .checked_mul(header.bytes_per_sample as u64)?;
            offset.checked_add(u64::from(frame) * bytes)
        }
        Layout::Encapsulated { offsets, fragments } => {
            let selected: Vec<&crate::dicom::parse::Fragment> = if !offsets.is_empty() {
                let start = offsets.get(frame as usize).copied()?;
                let end = offsets.get(frame as usize + 1).copied().unwrap_or(u32::MAX);
                fragments
                    .iter()
                    .filter(|fragment| {
                        fragment.relative >= u64::from(start) && fragment.relative < u64::from(end)
                    })
                    .collect()
            } else if header.frames == 1 {
                fragments.iter().collect()
            } else if fragments.len() == header.frames as usize {
                vec![&fragments[frame as usize]]
            } else {
                Vec::new()
            };
            selected.first().map(|fragment| fragment.offset)
        }
    }
}

fn check_frames(
    source: &Source,
    header: &Header,
    findings: &mut crate::validate::Findings,
    decoded: &mut Decoded,
) {
    let expected = (header.rows as usize)
        .checked_mul(header.columns as usize)
        .and_then(|pixels| pixels.checked_mul(header.samples as usize))
        .and_then(|samples| samples.checked_mul(header.bytes_per_sample));
    for frame in 0..header.frames {
        let offset = frame_offset(header, frame);
        match frame::decode(source, header, frame) {
            Ok(buffer) => match expected {
                Some(expected) if buffer.len() == expected => {
                    decoded.frames += 1;
                    decoded.bytes += buffer.len() as u64;
                }
                Some(expected) => findings.error(
                    "frame_size",
                    format!(
                        "{}: decoded DICOM frame {frame} holds {} bytes where its header geometry needs {expected}",
                        source.path().display(),
                        buffer.len()
                    ),
                    offset,
                ),
                None => findings.error(
                    "frame_size",
                    format!(
                        "{}: the header geometry of DICOM frame {frame} overflows",
                        source.path().display()
                    ),
                    offset,
                ),
            },
            Err(error) => findings.error(
                "frame_decode",
                format!(
                    "{}: DICOM frame {frame} failed to decode: {error}",
                    source.path().display()
                ),
                offset,
            ),
        }
    }
}

pub(crate) fn check(path: &Path, depth: crate::validate::Depth) -> crate::core::model::CheckReport {
    let full = depth == crate::validate::Depth::Full;
    let mut findings = crate::validate::Findings::new(path, FORMAT_ID);
    findings
        .performed("DICOM header, transfer syntax, pixel data ranges and series metadata parsed");
    let mut decoded = Decoded::default();
    if path.is_dir() {
        let groups = match directory_groups(path) {
            Ok(groups) => groups,
            Err(error) => return crate::validate::failed_format_report(path, FORMAT_ID, &error),
        };
        findings
            .performed("every DICOM file in the folder parsed and grouped by SeriesInstanceUID");
        findings.performed(
            "every series frame lists slices in position order with matching sample layout, orientation and spacing",
        );
        findings.performed(
            "every native PixelData frame range and every encapsulated fragment address lies inside its file and every compressed frame names a fragment",
        );
        for group in groups {
            let prepared = match prepare_group(path, group) {
                Ok(prepared) => prepared,
                Err(error) => {
                    return crate::validate::failed_format_report(path, FORMAT_ID, &error);
                }
            };
            for member in &prepared.members {
                check_frame_layout(&member.header, &member.source, &mut findings);
                if full {
                    check_frames(&member.source, &member.header, &mut findings, &mut decoded);
                }
            }
            if prepared.levels.is_empty() {
                check_series_positions(&prepared.members, &mut findings);
            }
        }
    } else {
        findings.performed(
            "every native PixelData frame range and every encapsulated fragment address lies inside the file and every compressed frame names a fragment",
        );
        match load_file(path) {
            Ok((source, header)) => {
                check_frame_layout(&header, &source, &mut findings);
                if full {
                    check_frames(&source, &header, &mut findings, &mut decoded);
                }
            }
            Err(error) => return crate::validate::failed_format_report(path, FORMAT_ID, &error),
        }
    }
    if full {
        findings.performed(format!(
            "every DICOM frame decoded and its normalized sample buffer matches the header geometry ({} frames, {} bytes)",
            decoded.frames, decoded.bytes
        ));
    }
    findings.finish()
}

fn prepare_group(location: &Path, members: Vec<MemberFile>) -> Result<Prepared, Error> {
    if members.iter().any(|(_, _, header)| header.matrix.is_some()) {
        return prepare_slide(location, members);
    }
    let mut members = members;
    if members.len() == 1 {
        let (_, source, header) = members.pop().expect("a single member exists");
        let frames = header.frames;
        let frame_map = (0..frames).map(|frame| (0, frame)).collect();
        let member = Member {
            source,
            header: Arc::clone(&header),
        };
        return Ok(Prepared {
            header,
            members: vec![member],
            frame_map,
            levels: Vec::new(),
        });
    }
    let positioned = members
        .iter()
        .all(|(_, _, header)| header.position.is_some());
    if positioned {
        let axis = (0..3)
            .max_by(|left, right| {
                let span = |axis: usize| {
                    let low = members
                        .iter()
                        .filter_map(|(_, _, header)| header.position.map(|position| position[axis]))
                        .fold(f64::INFINITY, f64::min);
                    let high = members
                        .iter()
                        .filter_map(|(_, _, header)| header.position.map(|position| position[axis]))
                        .fold(f64::NEG_INFINITY, f64::max);
                    high - low
                };
                span(*left)
                    .partial_cmp(&span(*right))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap_or(0);
        members.sort_by(|left, right| {
            left.2.position.unwrap()[axis]
                .partial_cmp(&right.2.position.unwrap()[axis])
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.0.cmp(&right.0))
        });
    } else if members
        .iter()
        .all(|(_, _, header)| header.instance_number.is_some())
    {
        members.sort_by(|left, right| {
            left.2
                .instance_number
                .cmp(&right.2.instance_number)
                .then_with(|| left.0.cmp(&right.0))
        });
    }
    let first = Arc::clone(&members[0].2);
    for (_, _, header) in &members {
        let same = header.rows == first.rows
            && header.columns == first.columns
            && header.samples == first.samples
            && header.bits_allocated == first.bits_allocated
            && header.bits_stored == first.bits_stored
            && header.high_bit == first.high_bit
            && header.signed == first.signed
            && header.format == first.format;
        if !same {
            return Err(Error::metadata(
                Format::Dicom,
                location,
                "the DICOM files of one series measure different samples",
            ));
        }
        if header.orientations != first.orientations {
            return Err(Error::metadata(
                Format::Dicom,
                location,
                "the DICOM files of one series carry different image orientations",
            ));
        }
    }
    let total = members.iter().try_fold(0u32, |total, (_, _, header)| {
        total.checked_add(header.frames).ok_or_else(|| {
            Error::metadata(Format::Dicom, location, "the series frame count overflows")
        })
    })?;
    let mut frame_map = Vec::with_capacity(total as usize);
    let mut stored = Vec::with_capacity(members.len());
    for (index, (_, source, header)) in members.into_iter().enumerate() {
        for frame in 0..header.frames {
            frame_map.push((index, frame));
        }
        stored.push(Member {
            source,
            header: Arc::clone(&header),
        });
    }
    let mut combined = (*first).clone();
    combined.frames = total;
    combined.times = 1;
    combined.depths = total;
    combined.frame_interval = 1.0;
    let spacing = if first.calibration.measured() {
        let x = first.spacing.x();
        let y = first.spacing.y();
        let slice = first.slice_spacing.or_else(|| {
            let positions = stored
                .iter()
                .filter_map(|member| member.header.position)
                .collect::<Vec<_>>();
            if positions.len() < 2 {
                return None;
            }
            let axis = (0..3)
                .max_by(|left, right| {
                    let span = |axis: usize| {
                        let low = positions
                            .iter()
                            .map(|position| position[axis])
                            .fold(f64::INFINITY, f64::min);
                        let high = positions
                            .iter()
                            .map(|position| position[axis])
                            .fold(f64::NEG_INFINITY, f64::max);
                        high - low
                    };
                    span(*left)
                        .partial_cmp(&span(*right))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .unwrap_or(2);
            let mut sorted = positions
                .iter()
                .map(|position| position[axis])
                .collect::<Vec<_>>();
            sorted.sort_by(|left, right| {
                left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal)
            });
            let deltas = sorted
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs())
                .filter(|delta| *delta > 1.0e-6)
                .collect::<Vec<_>>();
            if deltas.is_empty() {
                return None;
            }
            let mean = deltas.iter().sum::<f64>() / deltas.len() as f64;
            let value = (mean * 1000.0) as f32;
            (value.is_finite() && value > 0.0).then_some(value)
        });
        match slice {
            Some(z) => (Spacing::new(x, y, z), Calibration::Recorded),
            None => (Spacing::new(x, y, x), Calibration::Assumed),
        }
    } else {
        (first.spacing, first.calibration)
    };
    combined.spacing = spacing.0;
    combined.calibration = spacing.1;
    Ok(Prepared {
        header: Arc::new(combined),
        members: stored,
        frame_map,
        levels: Vec::new(),
    })
}

fn prepare_slide(location: &Path, members: Vec<MemberFile>) -> Result<Prepared, Error> {
    let (mut primary, _): (Vec<MemberFile>, Vec<MemberFile>) = members
        .into_iter()
        .partition(|(_, _, header)| !associated(header));
    if primary.is_empty() {
        return Err(Error::unsupported(
            Format::Dicom,
            location,
            "the DICOM WSI series holds only label or overview images",
        ));
    }
    if primary.iter().any(|(_, _, header)| header.matrix.is_none()) {
        return Err(Error::metadata(
            Format::Dicom,
            location,
            "the DICOM series mixes WSI and non-WSI instances",
        ));
    }
    primary.sort_by(|left, right| {
        let area = |header: &Header| {
            let matrix = header
                .matrix
                .as_ref()
                .expect("a WSI header declares its pixel matrix");
            (
                u64::from(matrix.columns) * u64::from(matrix.rows),
                matrix.columns,
                matrix.rows,
            )
        };
        area(right.2.as_ref())
            .cmp(&area(left.2.as_ref()))
            .then_with(|| left.0.cmp(&right.0))
    });
    let first = Arc::clone(&primary[0].2);
    let mut stored = Vec::with_capacity(primary.len());
    let mut levels = Vec::with_capacity(primary.len());
    let mut previous: Option<(u32, u32)> = None;
    for (index, (_, source, header)) in primary.into_iter().enumerate() {
        let matrix = header
            .matrix
            .as_ref()
            .expect("every primary member is a WSI instance");
        if let Some((columns, rows)) = previous
            && (matrix.columns >= columns || matrix.rows >= rows)
        {
            return Err(Error::metadata(
                Format::Dicom,
                location,
                "the DICOM WSI pyramid levels do not coarsen in both axes",
            ));
        }
        previous = Some((matrix.columns, matrix.rows));
        let same = header.samples == first.samples
            && header.bits_allocated == first.bits_allocated
            && header.bits_stored == first.bits_stored
            && header.high_bit == first.high_bit
            && header.signed == first.signed
            && header.format == first.format
            && header.photometric == first.photometric
            && header.planar == first.planar
            && header.invert == first.invert
            && header.big_endian == first.big_endian
            && header.channel_names == first.channel_names;
        if !same {
            return Err(Error::metadata(
                Format::Dicom,
                location,
                "the DICOM WSI pyramid levels disagree on their pixel format",
            ));
        }
        let planes = first
            .matrix
            .as_ref()
            .expect("the primary WSI instance declares its pixel matrix");
        if matrix.focal_planes != planes.focal_planes {
            return Err(Error::metadata(
                Format::Dicom,
                location,
                "the DICOM WSI pyramid levels disagree on their focal plane count",
            ));
        }
        let extent =
            Extent::checked(matrix.columns, matrix.rows, matrix.focal_planes).ok_or_else(|| {
                Error::metadata(
                    Format::Dicom,
                    location,
                    "the DICOM WSI extent is outside the supported range",
                )
            })?;
        levels.push(SlideLevel {
            member: index,
            extent,
            spacing: header.spacing,
            across: matrix.across,
            down: matrix.down,
            tiles: matrix.tiles.clone(),
        });
        stored.push(Member {
            source,
            header: Arc::clone(&header),
        });
    }
    Ok(Prepared {
        header: first,
        members: stored,
        frame_map: Vec::new(),
        levels,
    })
}

impl Image {
    pub fn open(path: &Path, series: usize) -> Result<Self, Error> {
        if path.is_dir() {
            return Self::open_directory(path, series);
        }
        if series > 0 {
            return Err(Error::unsupported(
                Format::Dicom,
                path,
                format!("the DICOM file holds 1 image but image {series} was requested"),
            ));
        }
        let (source, header) = load_file(path)?;
        let (frame_map, levels) = match &header.matrix {
            Some(matrix) => {
                let extent = Extent::checked(matrix.columns, matrix.rows, matrix.focal_planes)
                    .ok_or_else(|| {
                        Error::metadata(
                            Format::Dicom,
                            path,
                            "the DICOM WSI extent is outside the supported range",
                        )
                    })?;
                (
                    Vec::new(),
                    vec![SlideLevel {
                        member: 0,
                        extent,
                        spacing: header.spacing,
                        across: matrix.across,
                        down: matrix.down,
                        tiles: matrix.tiles.clone(),
                    }],
                )
            }
            None => {
                let frames = header.frames;
                ((0..frames).map(|frame| (0, frame)).collect(), Vec::new())
            }
        };
        let member = Member {
            source,
            header: Arc::clone(&header),
        };
        Self::assemble(
            path,
            path.to_path_buf(),
            Arc::clone(&header),
            vec![member],
            frame_map,
            levels,
            vec![scene_of(&header)?],
        )
    }

    fn open_directory(path: &Path, series: usize) -> Result<Self, Error> {
        let groups = directory_groups(path)?;
        if series >= groups.len() {
            return Err(Error::unsupported(
                Format::Dicom,
                path,
                format!(
                    "the DICOM folder holds {} series and series {series} was requested",
                    groups.len()
                ),
            ));
        }
        let mut selected = None;
        let mut scenes = Vec::with_capacity(groups.len());
        for (index, group) in groups.into_iter().enumerate() {
            let prepared = prepare_group(path, group)?;
            scenes.push(scene_of(&prepared.header)?);
            if index == series {
                selected = Some(prepared);
            }
        }
        let prepared = selected.expect("the selected series exists");
        Self::assemble(
            path,
            path.to_path_buf(),
            prepared.header,
            prepared.members,
            prepared.frame_map,
            prepared.levels,
            scenes,
        )
    }

    fn assemble(
        name_path: &Path,
        location: PathBuf,
        header: Arc<Header>,
        members: Vec<Member>,
        frame_map: Vec<FrameSlot>,
        levels: Vec<SlideLevel>,
        scenes: Vec<Scene>,
    ) -> Result<Self, Error> {
        if !levels.is_empty() {
            return Self::assemble_slide(name_path, location, header, members, levels, scenes);
        }
        let extent =
            Extent::checked(header.columns, header.rows, header.depths).ok_or_else(|| {
                Error::metadata(
                    Format::Dicom,
                    &location,
                    "the DICOM extent is outside the supported range",
                )
            })?;
        let frames = Arc::new(Pages::new(256 << 20, |frame: &Vec<u8>| frame.len() as u64));
        let channels = (0..header.channels)
            .map(|channel| {
                let mut census = Census::of(extent, header.times);
                let reader = VoxelReader {
                    location: &location,
                    header: &header,
                    members: &members,
                    frame_map: &frame_map,
                    cache: &frames,
                };
                let measured =
                    census.measure(None, |time, ranges| reader.read(time, channel, &ranges))?;
                Ok(channel_info(&header, channel, measured))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let calibration = if header.calibration.measured() {
            header.calibration
        } else {
            Calibration::Uncalibrated
        };
        let pyramid = Pyramid::new(
            vec![Level::new(extent, header.spacing)],
            1,
            channels,
            header.times,
            header.frame_interval,
            calibration,
        )
        .with_orientations(header.orientations);
        let metadata = file_stamp(name_path)?;
        Ok(Self {
            name: dataset_name(name_path),
            stamp: metadata,
            location,
            scenes,
            pyramid,
            header,
            members,
            frame_map,
            levels,
            frames,
        })
    }

    fn assemble_slide(
        name_path: &Path,
        location: PathBuf,
        header: Arc<Header>,
        members: Vec<Member>,
        levels: Vec<SlideLevel>,
        scenes: Vec<Scene>,
    ) -> Result<Self, Error> {
        let extent = levels[0].extent;
        let frames = Arc::new(Pages::new(256 << 20, |frame: &Vec<u8>| frame.len() as u64));
        let defer_color = header.samples > 1
            && u64::from(extent.x()) * u64::from(extent.y()) > (32 << 20)
            && !matches!(
                header.format,
                grana_core::VoxelFormat::F32 | grana_core::VoxelFormat::F64
            );
        let mut channels = Vec::with_capacity(header.channels);
        for channel in 0..header.channels {
            if defer_color {
                channels.push(declared_channel_info(&header, channel));
                continue;
            }
            let mut census = Census::of(extent, 1);
            let reader = SlideReader {
                location: &location,
                members: &members,
                levels: &levels,
                cache: &frames,
            };
            let measured =
                census.measure(None, |_time, ranges| reader.read(0, channel, &ranges))?;
            channels.push(channel_info(&header, channel, measured));
        }
        let calibration = if header.calibration.measured() {
            header.calibration
        } else {
            Calibration::Uncalibrated
        };
        let pyramid = Pyramid::new(
            levels
                .iter()
                .map(|level| Level::new(level.extent, level.spacing))
                .collect(),
            levels.len(),
            channels,
            1,
            1.0,
            calibration,
        )
        .with_orientations(header.orientations);
        let metadata = file_stamp(name_path)?;
        Ok(Self {
            name: dataset_name(name_path),
            stamp: metadata,
            location,
            scenes,
            pyramid,
            header,
            members,
            frame_map: Vec::new(),
            levels,
            frames,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn stamp(&self) -> u64 {
        self.stamp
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
        self.validate(time, level, channel, &x, &y, &z)?;
        if self.levels.is_empty() {
            let reader = VoxelReader {
                location: &self.location,
                header: &self.header,
                members: &self.members,
                frame_map: &self.frame_map,
                cache: &self.frames,
            };
            return reader.read(time, channel, &[x, y, z]);
        }
        let reader = SlideReader {
            location: &self.location,
            members: &self.members,
            levels: &self.levels,
            cache: &self.frames,
        };
        reader.read(level, channel, &[x, y, z])
    }

    fn validate(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        x: &Range<u32>,
        y: &Range<u32>,
        z: &Range<u32>,
    ) -> Result<(), Error> {
        if level >= self.pyramid.level_count() {
            return Err(Error::region(
                Format::Dicom,
                &self.location,
                "the requested resolution level does not exist",
            ));
        }
        if time >= self.pyramid.frame_count() {
            return Err(Error::region(
                Format::Dicom,
                &self.location,
                "the requested frame does not exist",
            ));
        }
        if channel >= self.pyramid.channel_count() {
            return Err(Error::region(
                Format::Dicom,
                &self.location,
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
            return Err(Error::region(
                Format::Dicom,
                &self.location,
                "the region lies outside the image extent",
            ));
        }
        Ok(())
    }
}

fn file_stamp(path: &Path) -> Result<u64, Error> {
    let metadata = std::fs::metadata(path).map_err(|error| {
        Error::open(
            Format::Dicom,
            path,
            format!("the file cannot be read: {error}"),
        )
    })?;
    Ok(grana_file::identity(path, &metadata))
}

struct VoxelReader<'a> {
    location: &'a Path,
    header: &'a Header,
    members: &'a [Member],
    frame_map: &'a [FrameSlot],
    cache: &'a Pages<u64, Vec<u8>, Error>,
}

impl VoxelReader<'_> {
    fn read(
        &self,
        time: u32,
        channel: usize,
        ranges: &[Range<u32>; 3],
    ) -> Result<VoxelData, Error> {
        let dimensions = [
            ranges[0].end - ranges[0].start,
            ranges[1].end - ranges[1].start,
            ranges[2].end - ranges[2].start,
        ];
        let bytes_per_sample = self.header.bytes_per_sample;
        let voxels = grana_core::voxel_count(dimensions, bytes_per_sample).ok_or_else(|| {
            Error::region(
                Format::Dicom,
                self.location,
                "the requested region exceeds the voxel budget",
            )
        })?;
        let total = voxels.checked_mul(bytes_per_sample).ok_or_else(|| {
            Error::region(
                Format::Dicom,
                self.location,
                "the requested region exceeds the voxel budget",
            )
        })?;
        let mut out = vec![0u8; total];
        let width = (ranges[0].end - ranges[0].start) as usize;
        let height = (ranges[1].end - ranges[1].start) as usize;
        let out_row = width * bytes_per_sample;
        let slice = out_row * height;
        let columns = self.header.columns as usize;
        let samples = self.header.samples as usize;
        let pixel_stride = samples * bytes_per_sample;
        let row_stride = columns * pixel_stride;
        for (depth_index, depth) in ranges[2].clone().enumerate() {
            let global = time * self.header.depths + depth;
            let (member_index, local_frame) =
                *self.frame_map.get(global as usize).ok_or_else(|| {
                    Error::region(
                        Format::Dicom,
                        self.location,
                        "the requested frame does not exist",
                    )
                })?;
            let member = &self.members[member_index];
            let frame = self.cache.load(cache_key(member_index, local_frame), || {
                frame::decode(&member.source, &member.header, local_frame)
            })?;
            for (row_index, line) in ranges[1].clone().enumerate() {
                let target = depth_index * slice + row_index * out_row;
                for column in 0..width {
                    let source_x = ranges[0].start as usize + column;
                    let at = line as usize * row_stride
                        + source_x * pixel_stride
                        + channel * bytes_per_sample;
                    let to = target + column * bytes_per_sample;
                    out[to..to + bytes_per_sample]
                        .copy_from_slice(&frame[at..at + bytes_per_sample]);
                }
            }
        }
        Ok(VoxelData::reinterpret(self.header.format, &out))
    }
}

struct SlideReader<'a> {
    location: &'a Path,
    members: &'a [Member],
    levels: &'a [SlideLevel],
    cache: &'a Pages<u64, Vec<u8>, Error>,
}

impl SlideReader<'_> {
    fn read(
        &self,
        level: usize,
        channel: usize,
        ranges: &[Range<u32>; 3],
    ) -> Result<VoxelData, Error> {
        let slide = &self.levels[level];
        let member = &self.members[slide.member];
        let header = &member.header;
        let width = (ranges[0].end - ranges[0].start) as usize;
        let height = (ranges[1].end - ranges[1].start) as usize;
        let depth = (ranges[2].end - ranges[2].start) as usize;
        let bytes_per_sample = header.bytes_per_sample;
        let voxels = grana_core::voxel_count(
            [
                ranges[0].end - ranges[0].start,
                ranges[1].end - ranges[1].start,
                ranges[2].end - ranges[2].start,
            ],
            bytes_per_sample,
        )
        .ok_or_else(|| {
            Error::region(
                Format::Dicom,
                self.location,
                "the requested region exceeds the voxel budget",
            )
        })?;
        let mut out = vec![0u8; voxels * bytes_per_sample];
        let tile_columns = header.columns;
        let tile_rows = header.rows;
        let samples = header.samples as usize;
        let pixel_stride = samples * bytes_per_sample;
        let tile_rows_stride = tile_columns as usize * pixel_stride;
        let x_start = ranges[0].start;
        let y_start = ranges[1].start;
        let first_tile_x = x_start / tile_columns;
        let last_tile_x = (ranges[0].end - 1) / tile_columns;
        let first_tile_y = y_start / tile_rows;
        let last_tile_y = (ranges[1].end - 1) / tile_rows;
        if last_tile_x >= slide.across || last_tile_y >= slide.down {
            return Err(Error::region(
                Format::Dicom,
                self.location,
                "the region lies outside the slide extent",
            ));
        }
        let out_row = width * bytes_per_sample;
        let out_slice = out_row * height;
        let limit_x = slide.extent.x();
        let limit_y = slide.extent.y();
        let cells = slide.across.checked_mul(slide.down).ok_or_else(|| {
            Error::metadata(
                Format::Dicom,
                self.location,
                "the DICOM WSI tile count overflows",
            )
        })?;
        for depth_index in 0..depth {
            let z = ranges[2].start + depth_index as u32;
            for tile_y in first_tile_y..=last_tile_y {
                let tile_top = tile_y * tile_rows;
                let copy_y0 = tile_top.max(y_start);
                let copy_y1 = (tile_top + tile_rows).min(ranges[1].end).min(limit_y);
                if copy_y0 >= copy_y1 {
                    continue;
                }
                for tile_x in first_tile_x..=last_tile_x {
                    let tile_left = tile_x * tile_columns;
                    let copy_x0 = tile_left.max(x_start);
                    let copy_x1 = (tile_left + tile_columns).min(ranges[0].end).min(limit_x);
                    if copy_x0 >= copy_x1 {
                        continue;
                    }
                    let cell = tile_y
                        .checked_mul(slide.across)
                        .and_then(|row| row.checked_add(tile_x))
                        .ok_or_else(|| {
                            Error::metadata(
                                Format::Dicom,
                                self.location,
                                "the DICOM WSI tile index overflows",
                            )
                        })?;
                    let plane = z
                        .checked_mul(cells)
                        .and_then(|offset| offset.checked_add(cell))
                        .ok_or_else(|| {
                            Error::metadata(
                                Format::Dicom,
                                self.location,
                                "the DICOM WSI frame index overflows",
                            )
                        })?;
                    let frame_index = match &slide.tiles {
                        Some(tiles) => *tiles.get(plane as usize).ok_or_else(|| {
                            Error::metadata(
                                Format::Dicom,
                                self.location,
                                "the DICOM WSI tile grid is incomplete",
                            )
                        })?,
                        None => plane,
                    };
                    if frame_index == u32::MAX {
                        continue;
                    }
                    if frame_index >= header.frames {
                        return Err(Error::metadata(
                            Format::Dicom,
                            self.location,
                            format!(
                                "the DICOM WSI tile grid names frame {frame_index} where {} frames exist",
                                header.frames
                            ),
                        ));
                    }
                    let frame = self.cache.load(cache_key(slide.member, frame_index), || {
                        frame::decode(&member.source, header, frame_index)
                    })?;
                    let count = (copy_x1 - copy_x0) as usize;
                    for y in copy_y0..copy_y1 {
                        let local_y = (y - tile_top) as usize;
                        let local_x = (copy_x0 - tile_left) as usize;
                        let source_at = local_y * tile_rows_stride
                            + local_x * pixel_stride
                            + channel * bytes_per_sample;
                        let target_at = depth_index * out_slice
                            + (y - y_start) as usize * out_row
                            + (copy_x0 - x_start) as usize * bytes_per_sample;
                        for column in 0..count {
                            let from = source_at + column * pixel_stride;
                            let to = target_at + column * bytes_per_sample;
                            out[to..to + bytes_per_sample]
                                .copy_from_slice(&frame[from..from + bytes_per_sample]);
                        }
                    }
                }
            }
        }
        Ok(VoxelData::reinterpret(header.format, &out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_core::Orientation;

    fn element(group: u16, tag: u16, vr: [u8; 2], value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&group.to_le_bytes());
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&vr);
        let long = matches!(
            &vr,
            b"OB"
                | b"OD"
                | b"OF"
                | b"OL"
                | b"OV"
                | b"OW"
                | b"SQ"
                | b"SV"
                | b"UC"
                | b"UN"
                | b"UR"
                | b"UT"
                | b"UV"
        );
        if long {
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(&(value.len() as u32).to_le_bytes());
        } else {
            out.extend_from_slice(&(value.len() as u16).to_le_bytes());
        }
        out.extend_from_slice(value);
        out
    }

    fn text(group: u16, tag: u16, vr: [u8; 2], value: &str) -> Vec<u8> {
        let mut bytes = value.as_bytes().to_vec();
        if bytes.len() % 2 == 1 {
            bytes.push(b' ');
        }
        element(group, tag, vr, &bytes)
    }

    fn number(group: u16, tag: u16, value: u16) -> Vec<u8> {
        element(group, tag, *b"US", &value.to_le_bytes())
    }

    fn long_number(group: u16, tag: u16, value: u32) -> Vec<u8> {
        element(group, tag, *b"UL", &value.to_le_bytes())
    }

    fn sequence(group: u16, tag: u16, items: Vec<Vec<u8>>) -> Vec<u8> {
        let mut payload = Vec::new();
        for item in items {
            payload.extend_from_slice(&0xFFFEu16.to_le_bytes());
            payload.extend_from_slice(&0xE000u16.to_le_bytes());
            payload.extend_from_slice(&(item.len() as u32).to_le_bytes());
            payload.extend_from_slice(&item);
        }
        element(group, tag, *b"SQ", &payload)
    }

    fn iop(value: &str) -> Vec<u8> {
        text(0x0020, 0x0037, *b"DS", value)
    }

    fn dicom(
        rows: u16,
        columns: u16,
        frames: u32,
        orientation: Option<&str>,
        per_frame: Option<&[&str]>,
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(number(0x0028, 0x0010, rows));
        bytes.extend(number(0x0028, 0x0011, columns));
        bytes.extend(number(0x0028, 0x0002, 1));
        bytes.extend(text(0x0028, 0x0004, *b"CS", "MONOCHROME2"));
        bytes.extend(number(0x0028, 0x0100, 8));
        bytes.extend(number(0x0028, 0x0101, 8));
        bytes.extend(number(0x0028, 0x0102, 7));
        bytes.extend(number(0x0028, 0x0103, 0));
        if frames > 1 {
            bytes.extend(text(0x0028, 0x0008, *b"IS", &frames.to_string()));
        }
        if let Some(orientation) = orientation {
            bytes.extend(iop(orientation));
        }
        if let Some(values) = per_frame {
            let items = values
                .iter()
                .map(|value| sequence(0x0020, 0x9113, vec![iop(value)]))
                .collect();
            bytes.extend(sequence(0x5200, 0x9230, items));
        }
        let pixels = vec![7u8; rows as usize * columns as usize * frames as usize];
        bytes.extend(element(0x7FE0, 0x0010, *b"OB", &pixels));
        bytes
    }

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "grana-dicom-orientation-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn dicom_orientation_patient_sets_pyramid_axes() {
        let folder = root("single");
        let path = folder.join("axial.dcm");
        std::fs::write(&path, dicom(4, 5, 1, Some("1\\0\\0\\0\\1\\0"), None)).unwrap();
        let image = Image::open(&path, 0).unwrap();
        assert_eq!(
            image.pyramid().orientations(),
            [
                Some(Orientation::RightToLeft),
                Some(Orientation::AnteriorToPosterior),
                Some(Orientation::InferiorToSuperior),
            ]
        );
        let sagittal = folder.join("sagittal.dcm");
        std::fs::write(&sagittal, dicom(4, 5, 1, Some("0\\1\\0\\0\\0\\-1"), None)).unwrap();
        let image = Image::open(&sagittal, 0).unwrap();
        assert_eq!(
            image.pyramid().orientations(),
            [
                Some(Orientation::AnteriorToPosterior),
                Some(Orientation::SuperiorToInferior),
                Some(Orientation::LeftToRight),
            ]
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn dicom_multiframe_sequence_orientation_is_consistent() {
        let folder = root("frames");
        let path = folder.join("stack.dcm");
        let values = ["1\\0\\0\\0\\1\\0", "1\\0\\0\\0\\1\\0"];
        std::fs::write(&path, dicom(4, 5, 2, None, Some(&values))).unwrap();
        let image = Image::open(&path, 0).unwrap();
        assert_eq!(
            image.pyramid().orientations(),
            [
                Some(Orientation::RightToLeft),
                Some(Orientation::AnteriorToPosterior),
                Some(Orientation::InferiorToSuperior),
            ]
        );
        let mixed = folder.join("mixed.dcm");
        let values = ["1\\0\\0\\0\\1\\0", "0\\1\\0\\0\\0\\-1"];
        std::fs::write(&mixed, dicom(4, 5, 2, None, Some(&values))).unwrap();
        assert!(Image::open(&mixed, 0).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    fn positioned_dicom(
        instance: u16,
        position: &str,
        slice_spacing: &str,
        series: &str,
        pixel_bytes: usize,
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(text(0x0008, 0x103E, *b"LO", "stack"));
        bytes.extend(text(0x0020, 0x000E, *b"UI", series));
        bytes.extend(number(0x0020, 0x0013, instance));
        bytes.extend(text(0x0020, 0x0032, *b"DS", position));
        bytes.extend(iop("1\\0\\0\\0\\1\\0"));
        bytes.extend(text(0x0018, 0x0088, *b"DS", slice_spacing));
        bytes.extend(number(0x0028, 0x0010, 4));
        bytes.extend(number(0x0028, 0x0011, 4));
        bytes.extend(number(0x0028, 0x0002, 1));
        bytes.extend(text(0x0028, 0x0004, *b"CS", "MONOCHROME2"));
        bytes.extend(number(0x0028, 0x0100, 8));
        bytes.extend(number(0x0028, 0x0101, 8));
        bytes.extend(number(0x0028, 0x0102, 7));
        bytes.extend(number(0x0028, 0x0103, 0));
        bytes.extend(element(0x7FE0, 0x0010, *b"OB", &vec![7u8; pixel_bytes]));
        bytes
    }

    #[test]
    fn dicom_check_reports_missing_slices_and_truncated_pixel_ranges() {
        let folder = root("check");
        for (index, z) in [0.0, 5.0, 10.0].into_iter().enumerate() {
            std::fs::write(
                folder.join(format!("slice{index}.dcm")),
                positioned_dicom(index as u16, &format!("0\\0\\{z}"), "5", "1.2.3", 16),
            )
            .unwrap();
        }
        let report = check(&folder, crate::validate::Depth::Full);
        assert!(report.ok, "{:?}", report.findings);
        assert!(report.checks_performed.len() >= 5);
        assert!(
            report
                .checks_performed
                .iter()
                .any(|check| check.contains("3 frames, 48 bytes")),
            "{:?}",
            report.checks_performed
        );
        let headers = check(&folder, crate::validate::Depth::HeadersOnly);
        assert!(headers.ok, "{:?}", headers.findings);
        assert!(
            headers
                .checks_performed
                .iter()
                .all(|check| !check.contains("decoded")),
            "{:?}",
            headers.checks_performed
        );
        std::fs::remove_file(folder.join("slice2.dcm")).unwrap();
        std::fs::write(
            folder.join("slice2.dcm"),
            positioned_dicom(2, "0\\0\\20", "5", "1.2.3", 16),
        )
        .unwrap();
        let report = check(&folder, crate::validate::Depth::Full);
        assert!(!report.ok);
        let missing = report
            .findings
            .iter()
            .find(|finding| finding.code == "missing_slice")
            .expect("the gap between 10mm and 20mm reports missing slices");
        assert!(missing.message.contains("2 missing"), "{}", missing.message);
        let single = folder.join("truncated.dcm");
        let mut bytes = positioned_dicom(0, "0\\0\\0", "5", "1.2.4", 16);
        bytes.truncate(bytes.len() - 4);
        std::fs::write(&single, bytes).unwrap();
        let report = check(&single, crate::validate::Depth::Full);
        assert!(!report.ok);
        assert!(report.findings.iter().any(|finding| {
            finding.code == "pixel_range"
                || finding.code == "truncated"
                || finding.code == "missing_member"
        }));
        let _ = std::fs::remove_dir_all(&folder);
    }

    fn rle_dicom(corrupt: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(text(0x0002, 0x0010, *b"UI", "1.2.840.10008.1.2.5"));
        bytes.extend(number(0x0028, 0x0010, 4));
        bytes.extend(number(0x0028, 0x0011, 4));
        bytes.extend(number(0x0028, 0x0002, 1));
        bytes.extend(text(0x0028, 0x0004, *b"CS", "MONOCHROME2"));
        bytes.extend(number(0x0028, 0x0100, 8));
        bytes.extend(number(0x0028, 0x0101, 8));
        bytes.extend(number(0x0028, 0x0102, 7));
        bytes.extend(number(0x0028, 0x0103, 0));
        bytes.extend(0x7FE0u16.to_le_bytes());
        bytes.extend(0x0010u16.to_le_bytes());
        bytes.extend(*b"OB");
        bytes.extend([0, 0]);
        bytes.extend(u32::MAX.to_le_bytes());
        bytes.extend(0xFFFEu16.to_le_bytes());
        bytes.extend(0xE000u16.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        let mut frame = vec![0u8; 64];
        frame[..4].copy_from_slice(&1u32.to_le_bytes());
        frame[4..8].copy_from_slice(&64u32.to_le_bytes());
        if corrupt {
            frame.extend([0x80u8; 18]);
        } else {
            frame.push(15);
            frame.extend(1..=16u8);
            frame.push(0);
        }
        bytes.extend(0xFFFEu16.to_le_bytes());
        bytes.extend(0xE000u16.to_le_bytes());
        bytes.extend((frame.len() as u32).to_le_bytes());
        bytes.extend(frame);
        bytes.extend(0xFFFEu16.to_le_bytes());
        bytes.extend(0xE0DDu16.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes
    }

    #[test]
    fn dicom_full_check_decodes_compressed_frames_and_headers_only_stays_fast() {
        let folder = root("rle");
        let valid = folder.join("valid.dcm");
        std::fs::write(&valid, rle_dicom(false)).unwrap();
        let report = check(&valid, crate::validate::Depth::Full);
        assert!(report.ok, "{:?}", report.findings);
        assert!(
            report
                .checks_performed
                .iter()
                .any(|check| check.contains("1 frames, 16 bytes")),
            "{:?}",
            report.checks_performed
        );
        let corrupt = folder.join("corrupt.dcm");
        std::fs::write(&corrupt, rle_dicom(true)).unwrap();
        let headers = check(&corrupt, crate::validate::Depth::HeadersOnly);
        assert!(headers.ok, "{:?}", headers.findings);
        let full = check(&corrupt, crate::validate::Depth::Full);
        assert!(!full.ok);
        assert!(
            full.findings
                .iter()
                .any(|finding| finding.code == "frame_decode"),
            "{:?}",
            full.findings
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn dicom_series_orientation_must_agree() {
        let folder = root("series");
        std::fs::write(
            folder.join("a.dcm"),
            dicom(4, 5, 1, Some("1\\0\\0\\0\\1\\0"), None),
        )
        .unwrap();
        std::fs::write(
            folder.join("b.dcm"),
            dicom(4, 5, 1, Some("1\\0\\0\\0\\1\\0"), None),
        )
        .unwrap();
        let image = Image::open(&folder, 0).unwrap();
        assert_eq!(
            image.pyramid().orientations(),
            [
                Some(Orientation::RightToLeft),
                Some(Orientation::AnteriorToPosterior),
                Some(Orientation::InferiorToSuperior),
            ]
        );
        std::fs::write(
            folder.join("b.dcm"),
            dicom(4, 5, 1, Some("0\\1\\0\\0\\0\\-1"), None),
        )
        .unwrap();
        assert!(Image::open(&folder, 0).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn dicom_multifocal_slide_reads_every_focal_plane() {
        let folder = root("focal");
        let path = folder.join("slide.dcm");
        let mut pixels = Vec::new();
        for frame in 1..=4u8 {
            pixels.extend([frame; 4]);
        }
        let mut bytes = Vec::new();
        bytes.extend(number(0x0028, 0x0010, 2));
        bytes.extend(number(0x0028, 0x0011, 2));
        bytes.extend(number(0x0028, 0x0002, 1));
        bytes.extend(text(0x0028, 0x0004, *b"CS", "MONOCHROME2"));
        bytes.extend(number(0x0028, 0x0100, 8));
        bytes.extend(number(0x0028, 0x0101, 8));
        bytes.extend(number(0x0028, 0x0102, 7));
        bytes.extend(number(0x0028, 0x0103, 0));
        bytes.extend(text(0x0028, 0x0008, *b"IS", "4"));
        bytes.extend(long_number(0x0048, 0x0006, 4));
        bytes.extend(long_number(0x0048, 0x0007, 2));
        bytes.extend(number(0x0048, 0x0303, 2));
        bytes.extend(text(0x0020, 0x9311, *b"CS", "TILED_FULL"));
        bytes.extend(text(0x0028, 0x0030, *b"DS", "0.001\\0.001"));
        bytes.extend(element(0x0048, 0x0014, *b"FL", &2.5f32.to_le_bytes()));
        bytes.extend(element(0x7FE0, 0x0010, *b"OB", &pixels));
        std::fs::write(&path, bytes).unwrap();
        let image = Image::open(&path, 0).unwrap();
        assert_eq!(image.pyramid().level(0).extent(), Extent::new(4, 2, 2));
        assert!((image.pyramid().level(0).spacing().z() - 2.5).abs() < 1.0e-4);
        let data = image.read_region(0, 0, 0, 0..4, 0..2, 0..2).unwrap();
        let values = (0..16)
            .map(|index| data.wide_value(index))
            .collect::<Vec<_>>();
        assert_eq!(
            values,
            vec![
                1.0, 1.0, 2.0, 2.0, 1.0, 1.0, 2.0, 2.0, 3.0, 3.0, 4.0, 4.0, 3.0, 3.0, 4.0, 4.0
            ]
        );
        let report = check(&path, crate::validate::Depth::Full);
        assert!(report.ok, "{:?}", report.findings);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn dicomdir_index_resolves_nested_image_files() {
        let folder = root("dicomdir");
        let images = folder.join("IMAGES");
        std::fs::create_dir_all(&images).unwrap();
        std::fs::write(images.join("IMG0"), dicom(4, 5, 1, None, None)).unwrap();
        let mut record = text(0x0004, 0x1430, *b"CS", "IMAGE");
        record.extend(text(0x0004, 0x1500, *b"CS", "IMAGES\\IMG0"));
        let records = vec![text(0x0004, 0x1430, *b"CS", "PATIENT"), record];
        std::fs::write(folder.join("DICOMDIR"), sequence(0x0004, 0x1220, records)).unwrap();
        assert!(is_directory(&folder));
        let image = Image::open(&folder, 0).unwrap();
        assert_eq!(image.pyramid().level(0).extent(), Extent::new(5, 4, 1));
        let data = image.read_region(0, 0, 0, 0..5, 0..4, 0..1).unwrap();
        assert_eq!(data.wide_value(0), 7.0);
        let report = check(&folder, crate::validate::Depth::HeadersOnly);
        assert!(report.ok, "{:?}", report.findings);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
