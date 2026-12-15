use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::Path;

use grana_volume::{Calibration, Extent, Spacing};

use crate::czi::Error;
use crate::czi::directory::{Dimension, Entry, PixelType};
use crate::czi::metadata::{ImageMetadata, Metadata};
use crate::czi::plane::Tile;

const MINIFICATION_FLOOR: f64 = 1.5;
const MINIFICATION_CEILING: f64 = 1.0e6;

pub(crate) type PlaneKey = (u32, u32, u32);

pub(crate) struct Plan {
    tiles: Vec<Tile>,
    by_x: Vec<u32>,
    right: Vec<u32>,
    by_y: Vec<u32>,
    top: Vec<u32>,
}

impl Plan {
    pub(crate) fn tile(&self, index: usize) -> &Tile {
        &self.tiles[index]
    }

    pub(crate) fn overlapping(&self, x: Range<u32>, y: Range<u32>) -> Vec<usize> {
        let rows = band(
            &self.tiles,
            &self.by_y,
            &self.top,
            &y,
            |tile| tile.y,
            |tile| tile.height,
        );
        let columns = band(
            &self.tiles,
            &self.by_x,
            &self.right,
            &x,
            |tile| tile.x,
            |tile| tile.width,
        );
        let mut found = Vec::new();
        let (mut row, mut column) = (0, 0);
        while row < rows.len() && column < columns.len() {
            match rows[row].cmp(&columns[column]) {
                std::cmp::Ordering::Equal => {
                    found.push(rows[row]);
                    row += 1;
                    column += 1;
                }
                std::cmp::Ordering::Less => row += 1,
                std::cmp::Ordering::Greater => column += 1,
            }
        }
        found
    }
}

fn band(
    tiles: &[Tile],
    sorted: &[u32],
    prefix: &[u32],
    range: &Range<u32>,
    start: impl Fn(&Tile) -> u32,
    size: impl Fn(&Tile) -> u32,
) -> Vec<usize> {
    let end = sorted.partition_point(|&index| start(&tiles[index as usize]) < range.end);
    let mut found = Vec::new();
    for (slot, &index) in sorted[..end].iter().enumerate().rev() {
        if prefix[slot] <= range.start {
            break;
        }
        let tile = &tiles[index as usize];
        if start(tile) < range.end && start(tile).saturating_add(size(tile)) > range.start {
            found.push(index as usize);
        }
    }
    found.sort_unstable();
    found
}

fn axis_index(
    tiles: &[Tile],
    start: impl Fn(&Tile) -> u32,
    size: impl Fn(&Tile) -> u32,
) -> (Vec<u32>, Vec<u32>) {
    let mut sorted: Vec<u32> = (0..tiles.len() as u32).collect();
    sorted.sort_by_key(|&index| {
        let tile = &tiles[index as usize];
        (start(tile), index)
    });
    let mut prefix = Vec::with_capacity(sorted.len());
    let mut furthest = 0;
    for &index in &sorted {
        let tile = &tiles[index as usize];
        furthest = furthest.max(start(tile).saturating_add(size(tile)));
        prefix.push(furthest);
    }
    (sorted, prefix)
}

pub(crate) struct LevelLayout {
    pub(crate) extent: Extent,
    pub(crate) spacing: Spacing,
    pub(crate) plans: HashMap<PlaneKey, Plan>,
}

pub(crate) struct SceneLayout {
    pub(crate) name: Option<String>,
    pub(crate) pixels: Vec<PixelType>,
    pub(crate) frames: u32,
    pub(crate) levels: Vec<LevelLayout>,
    pub(crate) calibration: Calibration,
}

pub(crate) struct Layout {
    pub(crate) scenes: Vec<SceneLayout>,
    pub(crate) interval: f32,
}

impl Layout {
    pub(crate) fn of(entries: Vec<Entry>, metadata: &Metadata, path: &Path) -> Result<Self, Error> {
        let scenes = group(entries, path)?;
        let count = scenes.len();
        let checked = metadata.images.len() == count;
        let mut layouts = Vec::with_capacity(count);
        for (index, (_, mut groups)) in scenes.into_iter().enumerate() {
            let image = checked.then(|| &metadata.images[index]);
            layouts.push(assemble(image, &mut groups, metadata, path)?);
        }
        Ok(Self {
            scenes: layouts,
            interval: metadata.interval.unwrap_or(1.0),
        })
    }
}

pub(crate) fn scene_count(entries: Vec<Entry>, path: &Path) -> Result<usize, Error> {
    Ok(group(entries, path)?.len())
}

fn group(
    entries: Vec<Entry>,
    path: &Path,
) -> Result<BTreeMap<u32, BTreeMap<u32, Vec<Entry>>>, Error> {
    let mut scenes: BTreeMap<u32, BTreeMap<u32, Vec<Entry>>> = BTreeMap::new();
    for entry in entries {
        if entry.file_part != 0 {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Czi,
                path,
                "the CZI image is split over several files",
            ));
        }
        axes(&entry, path)?;
        let scale = minification(&entry, path)?;
        let scene = u32::try_from(entry.start(Dimension::Scene)).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "a CZI subblock starts before the image along the scene axis",
            )
        })?;
        scenes
            .entry(scene)
            .or_default()
            .entry(scale)
            .or_default()
            .push(entry);
    }
    if scenes.is_empty() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Czi,
            path,
            "the CZI image holds no pixels",
        ));
    }
    for (index, scene) in scenes.keys().enumerate() {
        if usize::try_from(*scene).ok() != Some(index) {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "the CZI scenes are not numbered from zero",
            ));
        }
    }
    Ok(scenes)
}

struct Context<'a> {
    path: &'a Path,
    low: [i32; 2],
    logical_extent: [u32; 2],
    frames: u32,
    channels: u32,
    base_depth: u32,
    spacing: Spacing,
    pixels: &'a [PixelType],
}

fn assemble(
    image: Option<&ImageMetadata>,
    groups: &mut BTreeMap<u32, Vec<Entry>>,
    metadata: &Metadata,
    path: &Path,
) -> Result<SceneLayout, Error> {
    let base = groups.remove(&1).ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Czi,
            path,
            "the CZI image holds no full resolution subblocks",
        )
    })?;
    let mut low = [i32::MAX; 2];
    let mut high = [i64::MIN; 2];
    let mut channels = 0;
    let mut frames = 0;
    let mut depth = 0;
    for entry in &base {
        let starts = [entry.start(Dimension::X), entry.start(Dimension::Y)];
        let sizes = [entry.size(Dimension::X), entry.size(Dimension::Y)];
        for axis in 0..2 {
            low[axis] = low[axis].min(starts[axis]);
            high[axis] = high[axis].max(i64::from(starts[axis]) + i64::from(sizes[axis]));
        }
        let channel_start = u32::try_from(entry.start(Dimension::C)).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "a CZI channel index is negative",
            )
        })?;
        channels = channels.max(channel_start.checked_add(1).ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "a CZI channel index is too large",
            )
        })?);
        let frame_start = u32::try_from(entry.start(Dimension::T)).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "a CZI frame index is negative",
            )
        })?;
        frames = frames.max(frame_start.checked_add(1).ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "a CZI frame index is too large",
            )
        })?);
        let planes = entry
            .start(Dimension::Z)
            .cast_unsigned()
            .checked_add(entry.stored(Dimension::Z))
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Czi,
                    path,
                    "a CZI subblock axis length is too large",
                )
            })?;
        depth = depth.max(planes);
    }
    if channels as usize > base.len() || frames as usize > base.len() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Czi,
            path,
            "the CZI subblocks claim more planes than they hold",
        ));
    }
    let extent = Extent::checked(
        u32::try_from(high[0] - i64::from(low[0])).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "the CZI subblock extent is too large",
            )
        })?,
        u32::try_from(high[1] - i64::from(low[1])).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "the CZI subblock extent is too large",
            )
        })?,
        depth,
    )
    .ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Czi,
            path,
            "the CZI subblock extent is too large",
        )
    })?;
    if let Some(image) = image {
        if image.size_x.is_some_and(|size| size != extent.x())
            || image.size_y.is_some_and(|size| size != extent.y())
        {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "the CZI metadata disagrees with the subblock extent",
            ));
        }
        if image.size_c.is_some_and(|count| count != channels)
            || image.size_t.is_some_and(|count| count != frames)
            || image.size_z.is_some_and(|count| count != depth)
        {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "the CZI metadata disagrees with the subblock axis lengths",
            ));
        }
    }
    let mut pixels = vec![None; channels as usize];
    for entry in &base {
        let channel = u32::try_from(entry.start(Dimension::C)).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "a CZI channel index is negative",
            )
        })? as usize;
        match &pixels[channel] {
            Some(known) if *known != entry.pixel => {
                return Err(crate::error::Error::unsupported(
                    crate::error::Format::Czi,
                    path,
                    "the CZI channels disagree on their pixel type",
                ));
            }
            Some(_) => {}
            None => pixels[channel] = Some(entry.pixel),
        }
    }
    let pixels: Vec<PixelType> = pixels
        .into_iter()
        .enumerate()
        .map(|(channel, pixel)| {
            pixel.ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Czi,
                    path,
                    format!("the CZI image has no subblock for channel {channel}"),
                )
            })
        })
        .collect::<Result<_, Error>>()?;
    let lateral = metadata.spacing[0].is_some() || metadata.spacing[1].is_some();
    if !lateral {
        let context = Context {
            path,
            low,
            logical_extent: [extent.x(), extent.y()],
            frames,
            channels,
            base_depth: depth,
            spacing: Spacing::new(1.0, 1.0, 1.0),
            pixels: &pixels,
        };
        return levels(&context, &base, groups, Calibration::Uncalibrated, image);
    }
    let fallback = metadata
        .spacing
        .iter()
        .flatten()
        .next()
        .copied()
        .unwrap_or(1.0);
    let spacing = metadata.spacing.map(|value| value.unwrap_or(fallback));
    let calibration = match (
        metadata.spacing[0].is_some() && metadata.spacing[1].is_some(),
        metadata.spacing[2].is_some() || depth <= 1,
    ) {
        (true, true) => Calibration::Recorded,
        _ => Calibration::Assumed,
    };
    let context = Context {
        path,
        low,
        logical_extent: [extent.x(), extent.y()],
        frames,
        channels,
        base_depth: depth,
        spacing: Spacing::new(spacing[0], spacing[1], spacing[2]),
        pixels: &pixels,
    };
    levels(&context, &base, groups, calibration, image)
}

fn levels(
    context: &Context<'_>,
    base: &[Entry],
    groups: &BTreeMap<u32, Vec<Entry>>,
    calibration: Calibration,
    image: Option<&ImageMetadata>,
) -> Result<SceneLayout, Error> {
    let path = context.path;
    let mut levels = vec![assemble_level(context, base, 1)?];
    for (scale, entries) in groups.iter() {
        let level = assemble_level(context, entries, *scale)?;
        let previous = levels.last().expect("the base level is present");
        if level.extent.x() > previous.extent.x()
            || level.extent.y() > previous.extent.y()
            || level.extent.z() > previous.extent.z()
            || level.spacing.x() < previous.spacing.x()
            || level.spacing.y() < previous.spacing.y()
            || level.spacing.z() < previous.spacing.z()
        {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                format!("the CZI resolution level {scale} does not coarsen the pyramid"),
            ));
        }
        levels.push(level);
    }
    Ok(SceneLayout {
        name: image.and_then(|image| image.name.clone()),
        pixels: context.pixels.to_vec(),
        frames: context.frames,
        levels,
        calibration,
    })
}

fn assemble_level(
    context: &Context<'_>,
    entries: &[Entry],
    scale: u32,
) -> Result<LevelLayout, Error> {
    let mut plans: HashMap<PlaneKey, Plan> = HashMap::new();
    let mut high = [0; 2];
    let mut depth = 0;
    for entry in entries {
        let time = entry.start(Dimension::T) as u32;
        let channel = entry.start(Dimension::C) as u32;
        let plane = entry.start(Dimension::Z) as u32;
        if time >= context.frames || channel >= context.channels {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Czi,
                context.path,
                "a resolution level exceeds the base plane layout",
            ));
        }
        if context.pixels[channel as usize] != entry.pixel {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Czi,
                context.path,
                "the resolution levels disagree on the pixel type",
            ));
        }
        let position = [
            position(context, entry.start(Dimension::X), context.low[0], scale)?,
            position(context, entry.start(Dimension::Y), context.low[1], scale)?,
        ];
        let size = [entry.stored(Dimension::X), entry.stored(Dimension::Y)];
        for axis in 0..2 {
            let end = position[axis].checked_add(size[axis]).ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Czi,
                    context.path,
                    "a resolution level is too large",
                )
            })?;
            high[axis] = high[axis].max(end);
        }
        let planes = entry.stored(Dimension::Z);
        let limit = plane.checked_add(planes).ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                context.path,
                "a resolution level is too deep",
            )
        })?;
        if limit > context.base_depth {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Czi,
                context.path,
                "a subblock reaches past the planes the image declares",
            ));
        }
        depth = depth.max(limit);
        let tile = Tile {
            position: entry.position,
            x: position[0],
            y: position[1],
            width: size[0],
            height: size[1],
            depth: planes,
            plane,
            mosaic: entry.start(Dimension::Mosaic),
            pixel: entry.pixel,
            compression: entry.compression,
        };
        for held in plane..limit {
            plans
                .entry((time, channel, held))
                .or_insert(Plan {
                    tiles: Vec::new(),
                    by_x: Vec::new(),
                    right: Vec::new(),
                    by_y: Vec::new(),
                    top: Vec::new(),
                })
                .tiles
                .push(tile);
        }
    }
    if high[0] == 0 || high[1] == 0 || depth == 0 {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Czi,
            context.path,
            "a resolution level holds no pixels",
        ));
    }
    for plan in plans.values_mut() {
        plan.tiles
            .sort_by_key(|tile| (tile.mosaic, tile.plane, tile.position));
        let _count = u32::try_from(plan.tiles.len()).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                context.path,
                "a resolution level is too large",
            )
        })?;
        let (by_y, top) = axis_index(&plan.tiles, |tile| tile.y, |tile| tile.height);
        let (by_x, right) = axis_index(&plan.tiles, |tile| tile.x, |tile| tile.width);
        plan.by_y = by_y;
        plan.top = top;
        plan.by_x = by_x;
        plan.right = right;
    }
    let declared = u64::from(context.frames)
        .checked_mul(u64::from(context.channels))
        .and_then(|planes| planes.checked_mul(u64::from(depth)));
    if declared != Some(plans.len() as u64) {
        for time in 0..context.frames {
            for channel in 0..context.channels {
                for plane in 0..depth {
                    if !plans.contains_key(&(time, channel, plane)) {
                        return Err(crate::error::Error::metadata(
                            crate::error::Format::Czi,
                            context.path,
                            format!(
                                "the CZI image has no subblock for channel {channel}, frame {time}, plane {plane}"
                            ),
                        ));
                    }
                }
            }
        }
        return Err(crate::error::Error::metadata(
            crate::error::Format::Czi,
            context.path,
            "a resolution level declares more planes than the image holds",
        ));
    }
    let extent = Extent::checked(high[0], high[1], depth).ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Czi,
            context.path,
            "a resolution level is too large",
        )
    })?;
    let spacing = Spacing::new(
        context.spacing.x() * context.logical_extent[0] as f32 / extent.x() as f32,
        context.spacing.y() * context.logical_extent[1] as f32 / extent.y() as f32,
        context.spacing.z() * context.base_depth as f32 / extent.z() as f32,
    );
    Ok(LevelLayout {
        extent,
        spacing,
        plans,
    })
}

fn position(context: &Context<'_>, start: i32, low: i32, scale: u32) -> Result<u32, Error> {
    let offset = i64::from(start) - i64::from(low);
    if offset < 0 {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Czi,
            context.path,
            "a resolution level lies before the base bounding box",
        ));
    }
    if offset % i64::from(scale) != 0 {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Czi,
            context.path,
            "a resolution level tile is not aligned to the level grid",
        ));
    }
    u32::try_from(offset / i64::from(scale)).map_err(|_| {
        crate::error::Error::metadata(
            crate::error::Format::Czi,
            context.path,
            "a resolution level is too large",
        )
    })
}

fn minification(entry: &Entry, path: &Path) -> Result<u32, Error> {
    if entry.is_full_resolution() {
        return Ok(1);
    }
    let size = [entry.size(Dimension::X), entry.size(Dimension::Y)];
    let stored = [entry.stored(Dimension::X), entry.stored(Dimension::Y)];
    let scales = [0, 1].map(|axis| (f64::from(size[axis]) / f64::from(stored[axis])).round());
    if scales
        .iter()
        .any(|scale| !(MINIFICATION_FLOOR..=MINIFICATION_CEILING).contains(scale))
    {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Czi,
            path,
            "a CZI subblock shrinks by a factor outside the resolution levels",
        ));
    }
    if scales[0] != scales[1] {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Czi,
            path,
            "a CZI resolution level minifies its axes by different factors",
        ));
    }
    let scale = scales[0] as u32;
    for axis in 0..2 {
        if stored[axis] != size[axis].div_ceil(scale) && stored[axis] != size[axis] / scale {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Czi,
                path,
                "a CZI resolution level does not shrink its subblocks by its factor",
            ));
        }
    }
    Ok(scale)
}

fn axes(entry: &Entry, path: &Path) -> Result<(), Error> {
    for dimension in [Dimension::C, Dimension::T, Dimension::Scene] {
        if entry.size(dimension) != 1 {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Czi,
                path,
                format!(
                    "a CZI subblock holds {} planes along {}",
                    entry.size(dimension),
                    dimension.label()
                ),
            ));
        }
        if entry.start(dimension) < 0 {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                format!(
                    "a CZI subblock starts before the image along {}",
                    dimension.label()
                ),
            ));
        }
    }
    for dimension in [Dimension::Z, Dimension::Block] {
        if entry.start(dimension) < 0 {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                format!(
                    "a CZI subblock starts before the image along {}",
                    dimension.label()
                ),
            ));
        }
    }
    for axis in &entry.axes {
        if let Dimension::Block = axis.dimension
            && axis.start < 0
        {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "a CZI subblock starts before the image along B",
            ));
        }
        if let Dimension::Other(code) = axis.dimension
            && axis.size > 1
        {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Czi,
                path,
                format!("the CZI dimension `{}` is not supported", char::from(code)),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::czi::directory::{Axis, Compression};

    fn entry(x: (i32, u32, u32), y: (i32, u32, u32), z: (i32, u32, u32)) -> Entry {
        let axis = |dimension, (start, size, stored): (i32, u32, u32)| Axis {
            dimension,
            start,
            size,
            stored,
        };
        Entry {
            position: 0,
            pixel: PixelType::Gray16,
            compression: Compression::None,
            file_part: 0,
            axes: vec![
                axis(Dimension::X, x),
                axis(Dimension::Y, y),
                axis(Dimension::C, (0, 1, 1)),
                axis(Dimension::T, (0, 1, 1)),
                axis(Dimension::Z, z),
            ],
        }
    }

    fn context(pixels: &[PixelType], depth: u32) -> Context<'_> {
        Context {
            path: Path::new("image.czi"),
            low: [0, 0],
            logical_extent: [8, 8],
            frames: 1,
            channels: 1,
            base_depth: depth,
            spacing: Spacing::new(1.0, 1.0, 1.0),
            pixels,
        }
    }

    #[test]
    fn unclassifiable_shrinkage_is_rejected_not_dropped() {
        let barely = entry((0, 100, 99), (0, 100, 99), (0, 1, 1));
        assert!(minification(&barely, Path::new("image.czi")).is_err());
        let halved = entry((0, 100, 50), (0, 100, 50), (0, 1, 1));
        assert_eq!(
            minification(&halved, Path::new("image.czi")).expect("a clean halving"),
            2
        );
    }

    #[test]
    fn misaligned_level_tiles_are_rejected() {
        let held = [PixelType::Gray16];
        let context = context(&held, 1);
        assert!(position(&context, 3, 0, 2).is_err());
        assert_eq!(position(&context, 4, 0, 2).expect("aligned"), 2);
    }

    #[test]
    fn far_flung_planes_fail_the_integrity_count_at_once() {
        let held = [PixelType::Gray16];
        let context = context(&held, 50_000_001);
        let far = entry((0, 8, 8), (0, 8, 8), (50_000_000, 1, 1));
        assert!(assemble_level(&context, &[far], 1).is_err());
    }
}
