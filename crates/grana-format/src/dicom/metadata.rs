use grana_core::{Calibration, Orientation, Spacing, VoxelFormat, name_of, tint_of};

use crate::dicom::parse::{
    Element, Fragment, Value, collect, find, float, floats, number, text, texts,
};

use crate::dicom::source::Source;
use crate::error::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Compression {
    None,
    Rle,
    JpegBaseline,
    JpegExtended,
    JpegLossless,
    JpegLs,
    Jpeg2000,
}

impl Compression {
    pub(crate) fn encapsulated(self) -> bool {
        self != Self::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Photometric {
    Monochrome1,
    Monochrome2,
    Rgb,
    Ybr,
}

#[derive(Clone, Debug)]
pub(crate) enum Layout {
    Native {
        offset: u64,
        length: u32,
    },
    Encapsulated {
        offsets: Vec<u32>,
        fragments: Vec<Fragment>,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct Matrix {
    pub(crate) columns: u32,
    pub(crate) rows: u32,
    pub(crate) focal_planes: u32,
    pub(crate) across: u32,
    pub(crate) down: u32,
    pub(crate) tiles: Option<Vec<u32>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Header {
    pub(crate) rows: u32,
    pub(crate) columns: u32,
    pub(crate) matrix: Option<Matrix>,
    pub(crate) image_type: Vec<String>,
    pub(crate) samples: u32,
    pub(crate) channels: usize,
    pub(crate) channel_names: Vec<String>,
    pub(crate) frames: u32,
    pub(crate) times: u32,
    pub(crate) depths: u32,
    pub(crate) bits_allocated: u16,
    pub(crate) bits_stored: u16,
    pub(crate) high_bit: u16,
    pub(crate) signed: bool,
    pub(crate) format: VoxelFormat,
    pub(crate) bytes_per_sample: usize,
    pub(crate) compression: Compression,
    pub(crate) photometric: Photometric,
    pub(crate) planar: bool,
    pub(crate) invert: bool,
    pub(crate) big_endian: bool,
    pub(crate) layout: Layout,
    pub(crate) spacing: Spacing,
    pub(crate) calibration: Calibration,
    pub(crate) frame_interval: f32,
    pub(crate) series_name: Option<String>,
    pub(crate) series_uid: Option<String>,
    pub(crate) instance_number: Option<i64>,
    pub(crate) position: Option<[f64; 3]>,
    pub(crate) slice_spacing: Option<f32>,
    pub(crate) orientations: [Option<Orientation>; 3],
}

pub(crate) fn associated_type(image_type: &[String]) -> bool {
    image_type.iter().any(|kind| {
        kind.eq_ignore_ascii_case("LABEL")
            || kind.eq_ignore_ascii_case("OVERVIEW")
            || kind.eq_ignore_ascii_case("THUMBNAIL")
            || kind.eq_ignore_ascii_case("LOCALIZER")
            || kind.eq_ignore_ascii_case("REGIONLOCALIZER")
    })
}

pub(crate) fn parse(
    source: &Source,
    elements: &[Element],
    big_endian: bool,
    transfer_syntax: &str,
) -> Result<Header, Error> {
    let compression = compression_of(transfer_syntax).ok_or_else(|| {
        source.fault(&format!(
            "the DICOM transfer syntax {transfer_syntax} is not supported"
        ))
    })?;
    let rows = required(source, elements, 0x0028, 0x0010, big_endian, "rows")?;
    let columns = required(source, elements, 0x0028, 0x0011, big_endian, "columns")?;
    if rows == 0 || columns == 0 {
        return Err(source.fault("the DICOM image has an empty extent"));
    }
    let samples = number(
        find(elements, 0x0028, 0x0002)
            .ok_or_else(|| source.fault("the DICOM image omits SamplesPerPixel"))?,
        big_endian,
    )
    .ok_or_else(|| source.fault("the DICOM SamplesPerPixel is malformed"))?
    .max(1);
    let photometric_text = find(elements, 0x0028, 0x0004)
        .and_then(text)
        .unwrap_or_else(|| {
            if samples == 1 {
                "MONOCHROME2".to_string()
            } else {
                "RGB".to_string()
            }
        });
    let photometric = match photometric_text.to_ascii_uppercase().as_str() {
        "MONOCHROME1" => Photometric::Monochrome1,
        "MONOCHROME2" => Photometric::Monochrome2,
        "RGB" => Photometric::Rgb,
        "YBR_FULL" | "YBR_FULL_422" | "YBR_PARTIAL_422" | "YBR_PARTIAL_420" | "YBR_ICT"
        | "YBR_RCT" => Photometric::Ybr,
        other => {
            return Err(source.fault(&format!(
                "the DICOM photometric interpretation {other} is not supported"
            )));
        }
    };
    if samples != 1 && samples != 3 {
        return Err(source.fault(&format!(
            "the DICOM image stores {samples} samples per pixel; grana reads one or three"
        )));
    }
    if photometric != Photometric::Monochrome1
        && photometric != Photometric::Monochrome2
        && samples != 3
    {
        return Err(
            source.fault("a colour DICOM photometric interpretation needs three samples per pixel")
        );
    }
    if matches!(
        photometric,
        Photometric::Monochrome1 | Photometric::Monochrome2
    ) && samples != 1
    {
        return Err(source.fault("a monochrome DICOM image stores one sample per pixel"));
    }
    let planar =
        match find(elements, 0x0028, 0x0006).and_then(|element| number(element, big_endian)) {
            Some(0) | None => false,
            Some(1) => samples > 1,
            Some(other) => {
                return Err(source.fault(&format!(
                    "the DICOM planar configuration {other} is invalid"
                )));
            }
        };
    let frames = match find(elements, 0x0028, 0x0008) {
        Some(element) => number(element, big_endian)
            .filter(|count| *count > 0)
            .ok_or_else(|| source.fault("the DICOM frame count is malformed"))?,
        None => 1,
    };
    let bits_allocated = number(
        find(elements, 0x0028, 0x0100)
            .ok_or_else(|| source.fault("the DICOM image omits BitsAllocated"))?,
        big_endian,
    )
    .and_then(|value| u16::try_from(value).ok())
    .ok_or_else(|| source.fault("the DICOM BitsAllocated is malformed"))?;
    let bytes_per_sample = match bits_allocated {
        8 | 16 | 32 => (bits_allocated / 8) as usize,
        other => {
            return Err(source.fault(&format!(
                "the DICOM image stores {other} bits per sample; grana reads 8, 16 and 32"
            )));
        }
    };
    let bits_stored = match find(elements, 0x0028, 0x0101) {
        Some(element) => number(element, big_endian)
            .and_then(|value| u16::try_from(value).ok())
            .ok_or_else(|| source.fault("the DICOM BitsStored is malformed"))?,
        None => bits_allocated,
    };
    let high_bit = match find(elements, 0x0028, 0x0102) {
        Some(element) => number(element, big_endian)
            .and_then(|value| u16::try_from(value).ok())
            .ok_or_else(|| source.fault("the DICOM HighBit is malformed"))?,
        None => bits_stored.saturating_sub(1),
    };
    if bits_stored == 0
        || bits_stored > bits_allocated
        || high_bit >= bits_allocated
        || high_bit + 1 < bits_stored
    {
        return Err(source.fault("the DICOM bit layout is inconsistent"));
    }
    let signed = find(elements, 0x0028, 0x0103)
        .and_then(|element| number(element, big_endian))
        .unwrap_or(0)
        == 1;
    let format = match (bits_allocated, signed) {
        (8, false) => VoxelFormat::U8,
        (8, true) => VoxelFormat::I8,
        (16, false) => VoxelFormat::U16,
        (16, true) => VoxelFormat::I16,
        (32, false) => VoxelFormat::U32,
        (32, true) => VoxelFormat::I32,
        _ => {
            return Err(source.fault("the DICOM sample format is outside the supported range"));
        }
    };
    let pixel = elements
        .iter()
        .find(|entry| entry.tag() == (0x7FE0, 0x0010))
        .ok_or_else(|| source.fault("the DICOM file holds no PixelData element"))?;
    let layout = match &pixel.value {
        Value::Pixel { offset, length } => Layout::Native {
            offset: *offset,
            length: *length,
        },
        Value::Encapsulated { offsets, fragments } => Layout::Encapsulated {
            offsets: offsets.clone(),
            fragments: fragments.clone(),
        },
        _ => return Err(source.fault("the DICOM PixelData is malformed")),
    };
    if compression.encapsulated() && !matches!(layout, Layout::Encapsulated { .. }) {
        return Err(
            source.fault("a compressed DICOM transfer syntax needs encapsulated pixel data")
        );
    }
    if !compression.encapsulated() && matches!(layout, Layout::Encapsulated { .. }) {
        return Err(
            source.fault("an uncompressed DICOM transfer syntax holds encapsulated pixel data")
        );
    }
    if let Layout::Native { length, .. } = &layout {
        let frame_bytes = u64::from(rows)
            .checked_mul(u64::from(columns))
            .and_then(|pixels| pixels.checked_mul(u64::from(samples)))
            .and_then(|samples| samples.checked_mul(bytes_per_sample as u64))
            .ok_or_else(|| source.fault("the DICOM frame size overflows"))?;
        let needed = frame_bytes
            .checked_mul(u64::from(frames))
            .ok_or_else(|| source.fault("the DICOM pixel data size overflows"))?;
        if u64::from(*length) < needed {
            return Err(source.fault(&format!(
                "the DICOM PixelData holds {length} bytes and its geometry needs {needed}"
            )));
        }
    }
    let frame_time = find(elements, 0x0018, 0x1063).and_then(float);
    let frame_vector = find(elements, 0x0018, 0x1065)
        .map(floats)
        .unwrap_or_default();
    let temporal = find(elements, 0x0020, 0x0105)
        .and_then(|element| number(element, big_endian))
        .filter(|value| *value > 1 && frames % *value == 0);
    let positions = {
        let mut collected = Vec::new();
        collect(elements, 0x0020, 0x0032, &mut collected);
        collected
            .into_iter()
            .filter_map(|element| {
                let values = floats(element);
                (values.len() >= 3).then(|| [values[0], values[1], values[2]])
            })
            .collect::<Vec<_>>()
    };
    let (mut times, mut depths) = match temporal {
        Some(times) => (times, frames / times),
        None if (frame_time.is_some() || !frame_vector.is_empty()) && positions.len() <= 1 => {
            (frames, 1)
        }
        None => (1, frames),
    };
    let image_type = find(elements, 0x0008, 0x0008)
        .map(texts)
        .unwrap_or_default();
    let matrix = if associated_type(&image_type) {
        None
    } else {
        slide_matrix(source, elements, big_endian, columns, rows, frames)?
    };
    if matrix.is_some() {
        times = 1;
        depths = 1;
    }
    let pixel_spacing = find(elements, 0x0028, 0x0030)
        .map(floats)
        .unwrap_or_default();
    let mut z_mm = find(elements, 0x0018, 0x0088)
        .and_then(float)
        .filter(|value| value.is_finite() && *value > 0.0)
        .or_else(|| {
            find(elements, 0x0018, 0x0050)
                .and_then(float)
                .filter(|value| value.is_finite() && *value > 0.0)
        });
    if z_mm.is_none() && depths > 1 && positions.len() >= 2 {
        let delta = [
            positions[1][0] - positions[0][0],
            positions[1][1] - positions[0][1],
            positions[1][2] - positions[0][2],
        ];
        let distance = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
        if distance.is_finite() && distance > 0.001 {
            z_mm = Some(distance);
        }
    }
    let slice_spacing = z_mm
        .map(|value| (value * 1000.0) as f32)
        .filter(|value| value.is_finite() && *value > 0.0);
    let (mut spacing, mut calibration) = spacing_of(&pixel_spacing, z_mm, depths);
    if let Some(matrix) = &matrix
        && matrix.focal_planes > 1
    {
        let focal =
            focal_distance(elements, big_endian).filter(|value| value.is_finite() && *value > 0.0);
        spacing = Spacing::new(
            spacing.x(),
            spacing.y(),
            focal.map_or(spacing.x(), |value| value as f32),
        );
        calibration = match focal {
            Some(_) => Calibration::Recorded,
            None => Calibration::Assumed,
        };
    }
    let frame_interval = if times > 1 {
        let milliseconds = if frame_vector.len() >= frames as usize && !frame_vector.is_empty() {
            frame_vector.iter().sum::<f64>() / frame_vector.len() as f64
        } else {
            frame_time.unwrap_or(1000.0)
        };
        let interval = milliseconds * f64::from(depths.max(1)) / 1000.0;
        if interval.is_finite() && interval > 0.0 {
            interval as f32
        } else {
            1.0
        }
    } else {
        1.0
    };
    let channels = samples as usize;
    let channel_names = (0..channels)
        .map(|index| match photometric {
            Photometric::Rgb | Photometric::Ybr => {
                let suffix = ["Red", "Green", "Blue"][index.min(2)];
                format!("{} {suffix}", name_of(0))
            }
            _ => name_of(index as u32),
        })
        .collect::<Vec<_>>();
    let series_name = find(elements, 0x0008, 0x103e).and_then(text);
    let series_uid = find(elements, 0x0020, 0x000e).and_then(text);
    let instance_number = find(elements, 0x0020, 0x0013)
        .and_then(text)
        .and_then(|value| value.parse::<i64>().ok());
    let position = find(elements, 0x0020, 0x0032)
        .map(floats)
        .unwrap_or_default();
    let position = (position.len() >= 3).then(|| [position[0], position[1], position[2]]);
    let orientations = orientation_of(source, elements)?;
    Ok(Header {
        rows,
        columns,
        matrix,
        image_type,
        samples,
        channels,
        channel_names,
        frames,
        times,
        depths,
        bits_allocated,
        bits_stored,
        high_bit,
        signed,
        format,
        bytes_per_sample,
        compression,
        photometric,
        planar,
        invert: photometric == Photometric::Monochrome1,
        big_endian,
        layout,
        spacing,
        calibration,
        frame_interval,
        series_name,
        series_uid,
        instance_number,
        position,
        slice_spacing,
        orientations,
    })
}

fn focal_distance(elements: &[Element], big_endian: bool) -> Option<f64> {
    let element = find(elements, 0x0048, 0x0014)?;
    if element.vr == *b"FL"
        && let Value::Bytes(bytes) = &element.value
        && let Some(bytes) = bytes.first_chunk::<4>()
    {
        let value = match big_endian {
            true => f32::from_be_bytes(*bytes),
            false => f32::from_le_bytes(*bytes),
        };
        return Some(f64::from(value));
    }
    float(element)
}

fn slide_matrix(
    source: &Source,
    elements: &[Element],
    big_endian: bool,
    columns: u32,
    rows: u32,
    frames: u32,
) -> Result<Option<Matrix>, Error> {
    let total_columns = find(elements, 0x0048, 0x0006).and_then(|e| number(e, big_endian));
    let total_rows = find(elements, 0x0048, 0x0007).and_then(|e| number(e, big_endian));
    let (Some(total_columns), Some(total_rows)) = (total_columns, total_rows) else {
        if total_columns.is_some() || total_rows.is_some() {
            return Err(source.fault(
                "the DICOM WSI metadata declares only one of its total pixel matrix dimensions",
            ));
        }
        return Ok(None);
    };
    if total_columns == 0 || total_rows == 0 {
        return Err(source.fault("the DICOM WSI total pixel matrix is empty"));
    }
    let sparse = find(elements, 0x0020, 0x9311)
        .and_then(text)
        .is_some_and(|organization| organization.eq_ignore_ascii_case("TILED_SPARSE"));
    let focal_planes = find(elements, 0x0048, 0x0303)
        .and_then(|e| number(e, big_endian))
        .unwrap_or(1);
    if focal_planes == 0 {
        return Err(source.fault("the DICOM WSI declares zero focal planes"));
    }
    let across = total_columns.div_ceil(columns);
    let down = total_rows.div_ceil(rows);
    let cells = across
        .checked_mul(down)
        .ok_or_else(|| source.fault("the DICOM WSI tile grid holds too many tiles"))?;
    let mut matrix = Matrix {
        columns: total_columns,
        rows: total_rows,
        focal_planes,
        across,
        down,
        tiles: None,
    };
    if sparse {
        matrix.tiles = Some(sparse_tiles(
            source,
            elements,
            big_endian,
            [columns, rows],
            &matrix,
            frames,
        )?);
    } else {
        let expected = cells
            .checked_mul(focal_planes)
            .ok_or_else(|| source.fault("the DICOM WSI frame grid holds too many frames"))?;
        if expected != frames {
            return Err(source.fault(&format!(
                "the DICOM WSI tile grid {across}x{down} with {focal_planes} focal planes needs {expected} frames where NumberOfFrames is {frames}"
            )));
        }
    }
    Ok(Some(matrix))
}

fn sparse_tiles(
    source: &Source,
    elements: &[Element],
    big_endian: bool,
    [columns, rows]: [u32; 2],
    matrix: &Matrix,
    frames: u32,
) -> Result<Vec<u32>, Error> {
    let (across, down, focal_planes) = (matrix.across, matrix.down, matrix.focal_planes);
    let sequence = find(elements, 0x5200, 0x9230)
        .ok_or_else(|| source.fault("the sparse DICOM WSI holds no per-frame functional groups"))?;
    let Value::Sequence(items) = &sequence.value else {
        return Err(source.fault("the DICOM WSI per-frame functional groups are malformed"));
    };
    if items.len() != frames as usize {
        return Err(source.fault(&format!(
            "the DICOM WSI holds {} per-frame groups where NumberOfFrames is {frames}",
            items.len()
        )));
    }
    let mut positions = Vec::with_capacity(items.len());
    let mut offsets = Vec::new();
    for item in items {
        let planes = find(item, 0x0048, 0x021A)
            .ok_or_else(|| source.fault("a sparse DICOM WSI frame carries no slide position"))?;
        let Value::Sequence(planes) = &planes.value else {
            return Err(source.fault("a DICOM WSI frame slide position is malformed"));
        };
        let plane = planes
            .first()
            .ok_or_else(|| source.fault("a sparse DICOM WSI frame slide position is empty"))?;
        let column = find(plane, 0x0048, 0x021E)
            .and_then(|e| number(e, big_endian))
            .filter(|value| *value >= 1)
            .ok_or_else(|| source.fault("a sparse DICOM WSI frame carries no column position"))?
            - 1;
        let row = find(plane, 0x0048, 0x021F)
            .and_then(|e| number(e, big_endian))
            .filter(|value| *value >= 1)
            .ok_or_else(|| source.fault("a sparse DICOM WSI frame carries no row position"))?
            - 1;
        if column % columns != 0 || row % rows != 0 {
            return Err(
                source.fault("a sparse DICOM WSI tile position is not aligned to the tile grid")
            );
        }
        let across_at = column / columns;
        let down_at = row / rows;
        if across_at >= across || down_at >= down {
            return Err(source.fault("a sparse DICOM WSI tile lies outside the total pixel matrix"));
        }
        let offset = if focal_planes > 1 {
            let offset = find(plane, 0x0040, 0x074A)
                .and_then(float)
                .filter(|value| value.is_finite())
                .ok_or_else(|| {
                    source.fault("a sparse DICOM WSI frame carries no focal plane position")
                })?;
            offsets.push(offset);
            Some(offset)
        } else {
            None
        };
        positions.push((across_at, down_at, offset));
    }
    let order = if focal_planes > 1 {
        offsets.sort_by(f64::total_cmp);
        offsets.dedup_by(|left, right| left.total_cmp(right).is_eq());
        if offsets.len() != focal_planes as usize {
            return Err(source.fault(&format!(
                "the sparse DICOM WSI places {} focal planes where TotalPixelMatrixFocalPlanes is {focal_planes}",
                offsets.len()
            )));
        }
        offsets
    } else {
        vec![0.0]
    };
    let mut tiles = vec![u32::MAX; across as usize * down as usize * focal_planes as usize];
    for (index, (across_at, down_at, offset)) in positions.into_iter().enumerate() {
        let plane = match offset {
            Some(offset) => order
                .iter()
                .position(|value| value.total_cmp(&offset).is_eq())
                .ok_or_else(|| source.fault("a sparse DICOM WSI focal plane is unresolvable"))?,
            None => 0,
        };
        let slot_at =
            ((plane * down as usize + down_at as usize) * across as usize) + across_at as usize;
        let slot = &mut tiles[slot_at];
        if *slot != u32::MAX {
            return Err(source.fault("two sparse DICOM WSI frames share one tile position"));
        }
        *slot = u32::try_from(index).expect("a frame index fits u32");
    }
    Ok(tiles)
}

fn orientation_of(
    source: &Source,
    elements: &[Element],
) -> Result<[Option<Orientation>; 3], Error> {
    let mut collected = Vec::new();
    collect(elements, 0x0020, 0x0037, &mut collected);
    let Some(first) = collected.first() else {
        return Ok([None; 3]);
    };
    let reference = direction_cosines(source, first)?;
    for element in collected.iter().skip(1) {
        let held = direction_cosines(source, element)?;
        if held
            .iter()
            .zip(reference)
            .any(|(left, right)| (left - right).abs() > 1.0e-4)
        {
            return Err(source.fault(
                "the DICOM frames carry different image orientations; split them into separate series",
            ));
        }
    }
    Ok(orientations_of(reference))
}

fn direction_cosines(source: &Source, element: &Element) -> Result<[f64; 6], Error> {
    let values = floats(element);
    if values.len() < 6 {
        return Err(source.fault("the DICOM ImageOrientationPatient holds fewer than six values"));
    }
    let values: [f64; 6] = [
        values[0], values[1], values[2], values[3], values[4], values[5],
    ];
    let length = |slice: &[f64]| -> f64 {
        (slice[0] * slice[0] + slice[1] * slice[1] + slice[2] * slice[2]).sqrt()
    };
    let row = length(&values[0..3]);
    let column = length(&values[3..6]);
    if row < 1.0e-6 || column < 1.0e-6 {
        return Err(source.fault("the DICOM ImageOrientationPatient names a zero direction"));
    }
    Ok(values)
}

fn orientations_of(values: [f64; 6]) -> [Option<Orientation>; 3] {
    let row = [-values[0], -values[1], values[2]];
    let column = [-values[3], -values[4], values[5]];
    let normal = [
        row[1] * column[2] - row[2] * column[1],
        row[2] * column[0] - row[0] * column[2],
        row[0] * column[1] - row[1] * column[0],
    ];
    [row, column, normal].map(axis_orientation)
}

fn axis_orientation(vector: [f64; 3]) -> Option<Orientation> {
    let magnitude = vector.map(f64::abs);
    let axis = (0..3).max_by(|left, right| {
        magnitude[*left]
            .partial_cmp(&magnitude[*right])
            .unwrap_or(std::cmp::Ordering::Equal)
    })?;
    if magnitude[axis] < 0.5 {
        return None;
    }
    Some(match (axis, vector[axis] > 0.0) {
        (0, true) => Orientation::LeftToRight,
        (0, false) => Orientation::RightToLeft,
        (1, true) => Orientation::PosteriorToAnterior,
        (1, false) => Orientation::AnteriorToPosterior,
        (2, true) => Orientation::InferiorToSuperior,
        _ => Orientation::SuperiorToInferior,
    })
}

fn required(
    source: &Source,
    elements: &[Element],
    group: u16,
    element: u16,
    big_endian: bool,
    name: &str,
) -> Result<u32, Error> {
    let found = find(elements, group, element)
        .ok_or_else(|| source.fault(&format!("the DICOM image omits its {name}")))?;
    number(found, big_endian).ok_or_else(|| source.fault(&format!("the DICOM {name} is malformed")))
}

fn compression_of(uid: &str) -> Option<Compression> {
    Some(match uid {
        "1.2.840.10008.1.2"
        | "1.2.840.10008.1.2.1"
        | "1.2.840.10008.1.2.2"
        | "1.2.840.10008.1.2.1.99" => Compression::None,
        "1.2.840.10008.1.2.5" => Compression::Rle,
        "1.2.840.10008.1.2.4.50" => Compression::JpegBaseline,
        "1.2.840.10008.1.2.4.51" => Compression::JpegExtended,
        "1.2.840.10008.1.2.4.57" | "1.2.840.10008.1.2.4.70" => Compression::JpegLossless,
        "1.2.840.10008.1.2.4.80" | "1.2.840.10008.1.2.4.81" => Compression::JpegLs,
        "1.2.840.10008.1.2.4.90" | "1.2.840.10008.1.2.4.91" => Compression::Jpeg2000,
        _ => return None,
    })
}

fn spacing_of(pixel: &[f64], z_mm: Option<f64>, depths: u32) -> (Spacing, Calibration) {
    let positive = |value: Option<f64>| value.filter(|value| value.is_finite() && *value > 0.0);
    let row = positive(pixel.first().copied());
    let column = positive(pixel.get(1).copied());
    let (Some(row), Some(column)) = (row, column) else {
        return (Spacing::new(1.0, 1.0, 1.0), Calibration::Uncalibrated);
    };
    let x = (column * 1000.0) as f32;
    let y = (row * 1000.0) as f32;
    if !(x.is_finite() && x > 0.0 && y.is_finite() && y > 0.0) {
        return (Spacing::new(1.0, 1.0, 1.0), Calibration::Uncalibrated);
    }
    match z_mm
        .map(|value| (value * 1000.0) as f32)
        .filter(|value| value.is_finite() && *value > 0.0)
    {
        Some(z) => (Spacing::new(x, y, z), Calibration::Recorded),
        None if depths > 1 => (Spacing::new(x, y, x), Calibration::Assumed),
        None => (Spacing::new(x, y, x), Calibration::Recorded),
    }
}

impl Header {
    pub(crate) fn tint(&self, channel: usize) -> [f32; 3] {
        if matches!(self.photometric, Photometric::Rgb | Photometric::Ybr) {
            return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]][channel.min(2)];
        }
        tint_of(channel as u32)
    }
}
