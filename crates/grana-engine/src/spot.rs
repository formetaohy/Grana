use std::collections::BTreeMap;
use std::sync::Arc;

use grana_object::{ObjectId, Spot, SpotSet, SpotWeight};
use grana_render::{SplatGeometry, SplatStyle};
use grana_volume::srgb_to_linear;

const RAW_PIXELS: f32 = 3.0;
const CELL_PIXELS: f32 = 4.0;
const SAMPLE_LIMIT: usize = 1024;
pub(crate) const AGGREGATE_FLOOR: usize = 512;
pub(crate) const SPLAT_LIMIT: usize = 1 << 21;
const LADDER: u8 = 4;

const SELECTED_COLOR: [f32; 3] = [1.00, 0.93, 0.62];
const SELECTED_SCALE: f32 = 1.3;
const EMPTY: u32 = u32::MAX;

pub(crate) const STANDALONE: u32 = u32::MAX;

pub(crate) const LEVEL_COUNT: u8 = LADDER + 1;

const _: () = assert!(LEVEL_COUNT == grana_render::SPLAT_LEVELS);

#[derive(Clone)]
pub(crate) struct Frame {
    pub(crate) time: u32,
    pub(crate) spots: Arc<SpotSet>,
}

impl Frame {
    pub(crate) fn new(time: u32, spots: Arc<SpotSet>) -> Self {
        Self { time, spots }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Full,
    Level(u8),
}

impl Choice {
    pub(crate) fn level(self) -> u8 {
        match self {
            Self::Full => 0,
            Self::Level(level) => level,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Spots,
    Cells,
}

#[derive(Clone, Copy)]
pub(crate) struct Look<'a> {
    pub(crate) color: &'a dyn Fn(usize, &Spot) -> [f32; 3],
    pub(crate) visible: &'a dyn Fn(u32, usize) -> bool,
    pub(crate) weight: Option<SpotWeight>,
    pub(crate) categorical: bool,
}

#[derive(Clone)]
pub(crate) struct Geometry {
    pub(crate) cells: Arc<Vec<SplatGeometry>>,
    pub(crate) paint: Paint,
    pub(crate) members: Option<Vec<u32>>,
}

#[derive(Clone)]
pub(crate) enum Paint {
    Spots { time: u32, spots: Arc<SpotSet> },
    Cells { cells: Vec<CellPaint> },
}

#[derive(Clone, Copy)]
pub(crate) struct CellPaint {
    count: u32,
    radiance: [f32; 3],
    weight: f32,
}

#[derive(Default)]
pub(crate) struct Detections {
    pub(crate) geometry: Vec<SplatGeometry>,
    pub(crate) style: Vec<SplatStyle>,
    pub(crate) members: Vec<u32>,
}

impl Detections {
    fn push(&mut self, geometry: SplatGeometry, style: SplatStyle, member: Option<ObjectId>) {
        self.geometry.push(geometry);
        self.style.push(style);
        self.members.push(match member {
            Some(id) => id.raw(),
            None => STANDALONE,
        });
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Ladder {
    diameter: f32,
    cells: [f32; LADDER as usize],
}

impl Ladder {
    pub(crate) fn over(frames: &[Frame]) -> Option<Self> {
        let total = frames.iter().map(|frame| frame.spots.len()).sum::<usize>();
        if total == 0 {
            return None;
        }
        let stride = total.div_ceil(SAMPLE_LIMIT).max(1);
        let mut radii = Vec::with_capacity(total.div_ceil(stride) + frames.len());
        let mut seen = 0usize;
        for frame in frames {
            for (index, spot) in frame.spots.spots().iter().enumerate() {
                if frame.spots.polygon(index).is_some() {
                    continue;
                }
                if seen.is_multiple_of(stride) {
                    radii.push(spot.equivalent_radius());
                }
                seen += 1;
            }
        }
        if radii.is_empty() {
            return None;
        }
        radii.sort_unstable_by(f32::total_cmp);
        let diameter = 2.0 * radii[radii.len() / 2];
        if !(diameter.is_finite() && diameter > 0.0) {
            return None;
        }
        let mut cells = [0.0f32; LADDER as usize];
        for (slot, exponent) in cells.iter_mut().zip(1..=LADDER) {
            *slot = diameter * 2f32.powi(i32::from(exponent));
        }
        Some(Self { diameter, cells })
    }

    pub(crate) fn cell(&self, level: u8) -> f32 {
        assert!(
            (1..=LADDER).contains(&level),
            "a proxy level names one of the ladder rungs"
        );
        self.cells[level as usize - 1]
    }

    pub(crate) fn diameter(&self) -> f32 {
        self.diameter
    }
}

pub(crate) fn choose(
    projected: bool,
    aggregated: bool,
    ladder: Option<Ladder>,
    world_per_pixel: f32,
) -> Choice {
    let usable = world_per_pixel.is_finite() && world_per_pixel > 0.0;
    if !projected && (!aggregated || !usable) {
        return Choice::Full;
    }
    let Some(ladder) = ladder else {
        return if projected {
            Choice::Level(1)
        } else {
            Choice::Full
        };
    };
    if !projected {
        let pixels = ladder.diameter() / world_per_pixel;
        if !pixels.is_finite() || pixels >= RAW_PIXELS {
            return Choice::Full;
        }
    }
    let wanted = if usable {
        CELL_PIXELS * world_per_pixel
    } else {
        ladder.diameter()
    };
    for level in 1..=LADDER {
        if ladder.cell(level) >= wanted {
            return Choice::Level(level);
        }
    }
    Choice::Level(LADDER)
}

pub(crate) fn kind(frames: &[Frame], choice: Choice) -> Kind {
    match choice {
        Choice::Full if frames.len() == 1 && frames[0].spots.len() <= SPLAT_LIMIT => Kind::Spots,
        _ => Kind::Cells,
    }
}

pub(crate) fn geometry(
    frames: &[Frame],
    kind: Kind,
    level: u8,
    look: Look<'_>,
    pickable: bool,
) -> Geometry {
    match kind {
        Kind::Spots => spots(&frames[0]),
        Kind::Cells => cells(frames, level, look, pickable),
    }
}

pub(crate) fn styles(paint: &Paint, opacity: f32, look: Look<'_>) -> Vec<SplatStyle> {
    match paint {
        Paint::Spots { time, spots } => {
            let mut palette = Palette::default();
            spots
                .spots()
                .iter()
                .enumerate()
                .filter(|(index, _)| spots.polygon(*index).is_none())
                .map(|(index, spot)| {
                    let alpha = if (look.visible)(*time, index) {
                        let weight = look.weight.map_or(1.0, |scale| scale.of(spot));
                        (opacity * weight).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    SplatStyle::new(palette.radiance((look.color)(index, spot)), alpha)
                })
                .collect()
        }
        Paint::Cells { cells } => cells
            .iter()
            .map(|cell| SplatStyle::new(cell.radiance, cell.alpha(opacity)))
            .collect(),
    }
}

fn spots(frame: &Frame) -> Geometry {
    let entries = frame.spots.spots();
    let cells = entries
        .iter()
        .enumerate()
        .filter(|(index, _)| frame.spots.polygon(*index).is_none())
        .map(|(_, spot)| SplatGeometry::gaussian(spot.center(), spot.sigma()))
        .collect::<Vec<_>>();
    let members = frame
        .spots
        .ids()
        .as_slice()
        .iter()
        .enumerate()
        .filter(|(index, _)| frame.spots.polygon(*index).is_none())
        .map(|(_, id)| id.raw())
        .collect::<Vec<_>>();
    Geometry {
        cells: Arc::new(cells),
        paint: Paint::Spots {
            time: frame.time,
            spots: Arc::clone(&frame.spots),
        },
        members: Some(members),
    }
}

fn cells(frames: &[Frame], level: u8, look: Look<'_>, pickable: bool) -> Geometry {
    let level = level.max(1);
    let Some(ladder) = Ladder::over(frames) else {
        return Geometry {
            cells: Arc::new(Vec::new()),
            paint: Paint::Cells { cells: Vec::new() },
            members: None,
        };
    };
    let mut grid = Grid::new(ladder.cell(level));
    let mut palette = Palette::default();
    for frame in frames {
        for (index, spot) in frame.spots.spots().iter().enumerate() {
            if frame.spots.polygon(index).is_some() || !(look.visible)(frame.time, index) {
                continue;
            }
            let radiance = palette.radiance((look.color)(index, spot));
            let weight = look.weight.map_or(1.0, |scale| scale.of(spot));
            let member = pickable.then(|| frame.spots.id(index)).flatten();
            grid.add(member, spot, radiance, look.categorical, weight);
        }
    }
    let (cells, paint) = grid.finish();
    let members = pickable.then(|| {
        grid.cells
            .values()
            .map(|cell| cell.member)
            .collect::<Vec<_>>()
    });
    Geometry {
        cells: Arc::new(cells),
        paint: Paint::Cells { cells: paint },
        members,
    }
}

pub(crate) fn highlights<F>(
    spots: &SpotSet,
    selected: &[ObjectId],
    opacity: f32,
    visible: F,
) -> Detections
where
    F: Fn(usize) -> bool,
{
    let entries = spots.spots();
    let mut palette = Palette::default();
    let mut detections = Detections::default();
    let highlight = palette.radiance(SELECTED_COLOR);
    for id in selected {
        let Some(index) = spots.index_of(*id) else {
            continue;
        };
        let Some(spot) = entries.get(index) else {
            continue;
        };
        if !visible(index) || spots.polygon(index).is_some() {
            continue;
        }
        let sigma = spot.sigma().map(|value| SELECTED_SCALE * value);
        detections.push(
            SplatGeometry::gaussian(spot.center(), sigma),
            SplatStyle::new(highlight, opacity),
            Some(*id),
        );
    }
    detections
}

impl CellPaint {
    fn alpha(&self, opacity: f32) -> f32 {
        (1.0 - (1.0 - opacity * self.weight).powi(self.count as i32)).clamp(0.0, 1.0)
    }
}

#[derive(Default)]
struct Palette {
    cached: Option<([f32; 3], [f32; 3])>,
}

impl Palette {
    fn radiance(&mut self, color: [f32; 3]) -> [f32; 3] {
        match self.cached {
            Some((key, radiance)) if key == color => radiance,
            _ => {
                let radiance = srgb_to_linear(color);
                self.cached = Some((color, radiance));
                radiance
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Cell {
    count: u32,
    sum: [f64; 3],
    square: [f64; 3],
    sigma: [f64; 3],
    radiance: [f64; 3],
    weight: f64,
    nearest: [f64; 3],
    member: u32,
    reach: f64,
    categorical: bool,
}

impl Cell {
    const EMPTY: Self = Self {
        count: 0,
        sum: [0.0; 3],
        square: [0.0; 3],
        sigma: [0.0; 3],
        radiance: [0.0; 3],
        weight: 0.0,
        nearest: [0.0; 3],
        member: EMPTY,
        reach: f64::INFINITY,
        categorical: false,
    };
}

struct Grid {
    cell: f32,
    cells: BTreeMap<[i64; 3], Cell>,
}

impl Grid {
    fn new(cell: f32) -> Self {
        assert!(
            cell.is_finite() && cell > 0.0,
            "an aggregation cell spans a positive length"
        );
        Self {
            cell,
            cells: BTreeMap::new(),
        }
    }

    fn slot(&self, point: [f32; 3]) -> [i64; 3] {
        point.map(|value| (value / self.cell).floor() as i64)
    }

    fn add(
        &mut self,
        member: Option<ObjectId>,
        spot: &Spot,
        radiance: [f32; 3],
        categorical: bool,
        weight: f32,
    ) {
        let center = spot.center();
        let at = self.slot(center);
        let sigma = spot.sigma();
        let cell = self.cells.entry(at).or_insert(Cell::EMPTY);
        if member.is_some() || categorical {
            let reach = [0, 1, 2]
                .map(|axis| {
                    let offset =
                        f64::from(center[axis]) - (at[axis] as f64 + 0.5) * f64::from(self.cell);
                    offset * offset
                })
                .into_iter()
                .sum::<f64>();
            if reach < cell.reach {
                cell.reach = reach;
                if let Some(member) = member {
                    cell.member = member.raw();
                }
                cell.nearest = radiance.map(f64::from);
                cell.categorical = categorical;
            }
        }
        cell.count += 1;
        cell.weight += f64::from(weight);
        for axis in 0..3 {
            let value = f64::from(center[axis]);
            cell.sum[axis] += value;
            cell.square[axis] += value * value;
            cell.sigma[axis] += f64::from(sigma[axis]).powi(2);
            cell.radiance[axis] += f64::from(radiance[axis]);
        }
    }

    fn finish(&self) -> (Vec<SplatGeometry>, Vec<CellPaint>) {
        let mut geometry = Vec::with_capacity(self.cells.len());
        let mut paint = Vec::with_capacity(self.cells.len());
        for cell in self.cells.values() {
            let count = f64::from(cell.count);
            let center = [0, 1, 2].map(|axis| (cell.sum[axis] / count) as f32);
            let sigma = [0, 1, 2].map(|axis| {
                let mean = cell.sum[axis] / count;
                let variance = (cell.square[axis] / count - mean * mean).max(0.0);
                ((variance + cell.sigma[axis] / count).sqrt() as f32).max(f32::MIN_POSITIVE)
            });
            let radiance = if cell.categorical {
                cell.nearest.map(|value| value as f32)
            } else {
                cell.radiance.map(|sum| (sum / count) as f32)
            };
            let weight = ((cell.weight / count) as f32).clamp(0.0, 1.0);
            geometry.push(SplatGeometry::gaussian(center, sigma));
            paint.push(CellPaint {
                count: cell.count,
                radiance,
                weight,
            });
        }
        (geometry, paint)
    }
}
