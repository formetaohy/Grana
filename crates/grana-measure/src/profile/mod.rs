mod distance;
use std::ops::Range;

pub use distance::{DISTANCE_BIN_LIMIT, DistanceBin, DistanceProfile, DistanceSide, DistanceStat};
use glam::Vec3;
use grana_base::fault::Fault;
use grana_core::{Extent, Stretch, VoxelData};

const SAMPLE_LIMIT: usize = 4096;
const CHUNK_SPAN: f32 = 64.0;
const PADDING: u32 = 1;
const FLOOR: f32 = 1.0e-6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    from: [f32; 3],
    to: [f32; 3],
}

impl Line {
    pub fn new(from: [f32; 3], to: [f32; 3]) -> Self {
        assert!(
            from.iter().chain(&to).all(|value| value.is_finite()),
            "a profile line spans finite world points"
        );
        assert!(from != to, "a profile line spans two distinct world points");
        Self { from, to }
    }

    pub fn from(self) -> [f32; 3] {
        self.from
    }

    pub fn to(self) -> [f32; 3] {
        self.to
    }

    pub fn length(self) -> f32 {
        Vec3::from(self.to).distance(Vec3::from(self.from))
    }

    pub fn direction(self) -> Vec3 {
        (Vec3::from(self.to) - Vec3::from(self.from)) / self.length()
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        Self::new(stretch.dot(self.from), stretch.dot(self.to))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleContext {
    frame: u32,
    digest: u64,
}

impl SampleContext {
    pub fn new(frame: u32, digest: u64) -> Self {
        Self { frame, digest }
    }

    pub fn frame(self) -> u32 {
        self.frame
    }

    pub fn digest(self) -> u64 {
        self.digest
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    offset: f32,
    values: Vec<f32>,
}

impl Sample {
    pub fn new(offset: f32, values: Vec<f32>) -> Self {
        assert!(
            offset.is_finite() && offset >= 0.0,
            "a profile sample stands at a non-negative distance"
        );
        Self { offset, values }
    }

    pub fn offset(&self) -> f32 {
        self.offset
    }

    pub fn values(&self) -> &[f32] {
        &self.values
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    line: Line,
    spacing: f32,
    names: Vec<String>,
    samples: Vec<Sample>,
    context: SampleContext,
}

impl Profile {
    pub fn new(
        line: Line,
        spacing: f32,
        names: Vec<String>,
        samples: Vec<Sample>,
        context: SampleContext,
    ) -> Self {
        assert!(
            spacing.is_finite() && spacing > 0.0,
            "a profile samples at a positive spacing"
        );
        assert!(!names.is_empty(), "a profile carries at least one channel");
        assert!(!samples.is_empty(), "a profile carries at least one sample");
        assert!(
            samples
                .iter()
                .all(|sample| sample.values.len() == names.len()),
            "every profile sample measures every channel"
        );
        assert!(
            samples
                .windows(2)
                .all(|pair| pair[0].offset <= pair[1].offset),
            "profile samples stand in order along the line"
        );
        Self {
            line,
            spacing,
            names,
            samples,
            context,
        }
    }

    pub fn context(&self) -> SampleContext {
        self.context
    }

    pub fn line(&self) -> Line {
        self.line
    }

    pub fn spacing(&self) -> f32 {
        self.spacing
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }

    pub fn length(&self) -> f32 {
        self.samples.last().map_or(0.0, |sample| sample.offset)
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        let ratio = stretch.stretched_length(self.line.direction().to_array());
        Self::new(
            self.line.scaled(stretch),
            self.spacing * ratio,
            self.names.clone(),
            self.samples
                .iter()
                .map(|sample| Sample::new(sample.offset * ratio, sample.values.clone()))
                .collect(),
            self.context,
        )
    }

    pub fn range(&self, channel: usize) -> Option<(f32, f32)> {
        let mut low = f32::INFINITY;
        let mut high = f32::NEG_INFINITY;
        for sample in &self.samples {
            let value = *sample.values.get(channel)?;
            if value.is_finite() {
                low = low.min(value);
                high = high.max(value);
            }
        }
        (low <= high).then_some((low, high))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Kymograph {
    line: Line,
    spacing: f32,
    names: Vec<String>,
    contexts: Vec<SampleContext>,
    frames: Vec<Vec<Sample>>,
}

impl Kymograph {
    pub fn try_new(
        line: Line,
        spacing: f32,
        names: Vec<String>,
        contexts: Vec<SampleContext>,
        frames: Vec<Vec<Sample>>,
    ) -> Option<Self> {
        if !(spacing.is_finite() && spacing > 0.0)
            || names.is_empty()
            || names.iter().any(|name| name.trim().is_empty())
            || contexts.len() != frames.len()
            || frames.is_empty()
        {
            return None;
        }
        let offsets = frames
            .first()?
            .iter()
            .map(Sample::offset)
            .collect::<Vec<_>>();
        if offsets.is_empty() || offsets.windows(2).any(|pair| pair[0] > pair[1]) {
            return None;
        }
        for (index, context) in contexts.iter().enumerate() {
            if context.frame() as usize != index {
                return None;
            }
            let frame = frames.get(index)?;
            if frame.len() != offsets.len() {
                return None;
            }
            if frame.iter().zip(&offsets).any(|(sample, offset)| {
                sample.offset() != *offset || sample.values().len() != names.len()
            }) {
                return None;
            }
        }
        Some(Self {
            line,
            spacing,
            names,
            contexts,
            frames,
        })
    }

    pub fn from_profiles(profiles: Vec<Profile>) -> Self {
        let first = profiles
            .first()
            .expect("a kymograph samples at least one frame");
        let line = first.line();
        let spacing = first.spacing();
        let names = first.names().to_vec();
        let mut contexts = Vec::with_capacity(profiles.len());
        let mut frames = Vec::with_capacity(profiles.len());
        for profile in profiles {
            assert_eq!(profile.line(), line, "kymograph profiles share their line");
            assert_eq!(
                profile.spacing(),
                spacing,
                "kymograph profiles share their spacing"
            );
            assert_eq!(
                profile.names(),
                names,
                "kymograph profiles share their channels"
            );
            contexts.push(profile.context());
            frames.push(profile.samples().to_vec());
        }
        Self::try_new(line, spacing, names, contexts, frames)
            .expect("kymograph profiles cover contiguous frames along one line")
    }

    pub fn line(&self) -> Line {
        self.line
    }

    pub fn spacing(&self) -> f32 {
        self.spacing
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn sample_count(&self) -> usize {
        self.frames[0].len()
    }

    pub fn length(&self) -> f32 {
        self.frames[0].last().map_or(0.0, |sample| sample.offset())
    }

    pub fn samples(&self, time: usize) -> Option<&[Sample]> {
        self.frames.get(time).map(Vec::as_slice)
    }

    pub fn context(&self, time: usize) -> Option<SampleContext> {
        self.contexts.get(time).copied()
    }

    pub fn range(&self, channel: usize) -> Option<(f32, f32)> {
        self.names.get(channel)?;
        let mut low = f32::INFINITY;
        let mut high = f32::NEG_INFINITY;
        for frame in &self.frames {
            for sample in frame {
                let value = *sample.values().get(channel)?;
                if value.is_finite() {
                    low = low.min(value);
                    high = high.max(value);
                }
            }
        }
        (low <= high).then_some((low, high))
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        let ratio = stretch.stretched_length(self.line.direction().to_array());
        let frames = self
            .frames
            .iter()
            .map(|frame| {
                frame
                    .iter()
                    .map(|sample| Sample::new(sample.offset() * ratio, sample.values().to_vec()))
                    .collect()
            })
            .collect();
        Self::try_new(
            self.line.scaled(stretch),
            self.spacing * ratio,
            self.names.clone(),
            self.contexts.clone(),
            frames,
        )
        .expect("a scaled kymograph keeps its shape")
    }
}

pub trait Source {
    fn extent(&self) -> Extent;

    fn voxel(&self) -> [f32; 3];

    fn read(&self, channel: usize, ranges: &[Range<u32>; 3]) -> Result<VoxelData, Fault>;
}

pub fn sample(
    source: &impl Source,
    line: Line,
    spacing: f32,
    names: &[String],
    context: SampleContext,
) -> Result<Profile, Fault> {
    if names.is_empty() {
        return Err(Fault::ProfileChannels);
    }
    let extent = source.extent();
    let voxel = source.voxel();
    if voxel
        .iter()
        .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return Err(Fault::ProfileVoxelSize);
    }
    let length = line.length();
    let requested = spacing.max(FLOOR);
    let mut step = requested;
    let mut count = ((length / step).ceil() as usize + 1).max(2);
    if count > SAMPLE_LIMIT {
        count = SAMPLE_LIMIT;
        step = length / (count - 1) as f32;
    }
    let direction = line.direction();
    let origin = Vec3::from(line.from());
    let half = Vec3::new(
        0.5 * extent.x() as f32 * voxel[0],
        0.5 * extent.y() as f32 * voxel[1],
        0.5 * extent.z() as f32 * voxel[2],
    );
    let size = Vec3::new(voxel[0], voxel[1], voxel[2]);
    let limits = Vec3::new(extent.x() as f32, extent.y() as f32, extent.z() as f32);
    let offsets = (0..count)
        .map(|index| (index as f32 * step).min(length))
        .collect::<Vec<_>>();
    let points = offsets
        .iter()
        .map(|offset| {
            let world = origin + direction * *offset;
            let index = (world + half) / size - Vec3::splat(0.5);
            index.clamp(Vec3::ZERO, limits - Vec3::ONE)
        })
        .collect::<Vec<_>>();
    let groups = groups(&points);
    let mut values = vec![vec![0.0f32; names.len()]; count];
    for group in groups {
        let ranges = ranges(&points, &group, &limits)?;
        for (channel, _) in names.iter().enumerate() {
            let data = source.read(channel, &ranges)?;
            for index in &group {
                let local = points[*index]
                    - Vec3::new(
                        ranges[0].start as f32,
                        ranges[1].start as f32,
                        ranges[2].start as f32,
                    );
                values[*index][channel] = interpolate(&data, &ranges, local)?;
            }
        }
    }
    let samples = offsets
        .into_iter()
        .zip(values)
        .map(|(offset, values)| Sample::new(offset, values))
        .collect::<Vec<_>>();
    Ok(Profile::new(line, step, names.to_vec(), samples, context))
}

fn groups(points: &[Vec3]) -> Vec<Vec<usize>> {
    let mut groups = Vec::new();
    let mut current = Vec::new();
    let mut low = Vec3::splat(f32::INFINITY);
    let mut high = Vec3::splat(f32::NEG_INFINITY);
    for (index, point) in points.iter().enumerate() {
        let next_low = low.min(*point);
        let next_high = high.max(*point);
        if !current.is_empty() && (next_high - next_low).max_element() > CHUNK_SPAN {
            groups.push(std::mem::take(&mut current));
            low = *point;
            high = *point;
        } else {
            low = next_low;
            high = next_high;
        }
        current.push(index);
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

fn ranges(points: &[Vec3], group: &[usize], limits: &Vec3) -> Result<[Range<u32>; 3], Fault> {
    let mut low = Vec3::splat(f32::INFINITY);
    let mut high = Vec3::splat(f32::NEG_INFINITY);
    for index in group {
        low = low.min(points[*index]);
        high = high.max(points[*index]);
    }
    let ranges: [Range<u32>; 3] = std::array::from_fn(|axis| {
        let start = (low[axis].floor().max(0.0) as u32).saturating_sub(PADDING);
        let end = (high[axis].ceil().max(0.0) as u32)
            .saturating_add(PADDING + 1)
            .min(limits[axis] as u32);
        start..end
    });
    if ranges.iter().any(|range| range.start >= range.end) {
        return Err(Fault::ProfileOutside);
    }
    Ok(ranges)
}

fn interpolate(data: &VoxelData, ranges: &[Range<u32>; 3], local: Vec3) -> Result<f32, Fault> {
    let size = [
        ranges[0].end - ranges[0].start,
        ranges[1].end - ranges[1].start,
        ranges[2].end - ranges[2].start,
    ];
    if size.contains(&0) {
        return Err(Fault::ProfileNoVoxel);
    }
    let within = |axis: usize| local[axis].clamp(0.0, (size[axis] - 1) as f32);
    let x = within(0);
    let y = within(1);
    let z = within(2);
    let floor = |value: f32, limit: u32| {
        let low = value.floor().max(0.0) as u32;
        low.min(limit.saturating_sub(1))
    };
    let x0 = floor(x, size[0]);
    let y0 = floor(y, size[1]);
    let z0 = floor(z, size[2]);
    let x1 = (x0 + 1).min(size[0] - 1);
    let y1 = (y0 + 1).min(size[1] - 1);
    let z1 = (z0 + 1).min(size[2] - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let fz = z - z0 as f32;
    let stride = |z: u32, y: u32, x: u32| (x + y * size[0] + z * size[0] * size[1]) as usize;
    let corner = |x: u32, y: u32, z: u32| data.value(stride(z, y, x));
    let c00 = corner(x0, y0, z0) * (1.0 - fx) + corner(x1, y0, z0) * fx;
    let c10 = corner(x0, y1, z0) * (1.0 - fx) + corner(x1, y1, z0) * fx;
    let c01 = corner(x0, y0, z1) * (1.0 - fx) + corner(x1, y0, z1) * fx;
    let c11 = corner(x0, y1, z1) * (1.0 - fx) + corner(x1, y1, z1) * fx;
    let c0 = c00 * (1.0 - fy) + c10 * fy;
    let c1 = c01 * (1.0 - fy) + c11 * fy;
    Ok(c0 * (1.0 - fz) + c1 * fz)
}
