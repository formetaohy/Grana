use grana_base::fault::Fault;
use rustfft::num_complex::Complex32 as Complex;

use crate::drift::{Cube, correlation, signed_index};

const SEGMENT_POINTS: usize = 12_000;
const SEGMENT_LIMIT: usize = 32;
const GRID: usize = 256;
const AXIAL_GRID: usize = 256;
const MINIMUM_POINTS: usize = 100;
const MINIMUM_SPAN: f32 = 1.0e-3;
const WEIGHT_FLOOR: f64 = 1.0e-3;
const PEAK_EPSILON: f32 = 1.0e-12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalizationPoint {
    center: [f32; 3],
    precision: [f32; 3],
}

impl LocalizationPoint {
    pub fn new(center: [f32; 3], precision: [f32; 3]) -> Self {
        assert!(
            center.iter().all(|value| value.is_finite()),
            "a localization point lies at a finite center"
        );
        assert!(
            precision
                .iter()
                .all(|value| value.is_finite() && *value > 0.0),
            "a localization point carries a positive precision"
        );
        Self { center, precision }
    }

    pub fn center(&self) -> [f32; 3] {
        self.center
    }

    pub fn precision(&self) -> [f32; 3] {
        self.precision
    }
}

pub trait LocalizationFrames: Send + Sync {
    fn frames(&self) -> usize;

    fn total(&self) -> Result<usize, Fault>;

    fn points(&self, time: u32) -> Result<Vec<LocalizationPoint>, Fault>;
}

impl LocalizationFrames for Vec<Vec<LocalizationPoint>> {
    fn frames(&self) -> usize {
        self.len()
    }

    fn total(&self) -> Result<usize, Fault> {
        Ok(self.iter().map(Vec::len).sum())
    }

    fn points(&self, time: u32) -> Result<Vec<LocalizationPoint>, Fault> {
        Ok(self.get(time as usize).cloned().unwrap_or_default())
    }
}

pub struct LocalizationDrift {
    offsets: Vec<[f32; 3]>,
    segments: usize,
    fallback: usize,
}

impl LocalizationDrift {
    pub fn offsets(&self) -> &[[f32; 3]] {
        &self.offsets
    }

    pub fn segments(&self) -> usize {
        self.segments
    }

    pub fn fallback(&self) -> usize {
        self.fallback
    }
}

pub fn localization_drift(
    frames: &dyn LocalizationFrames,
    reference: u32,
    report: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<LocalizationDrift>, Fault> {
    let count = frames.frames();
    if count < 2 {
        return Err(Fault::DriftOneFrame);
    }
    if reference as usize >= count {
        return Err(Fault::DriftReference {
            frames: count,
            reference,
        });
    }
    let mut low = [f32::INFINITY; 3];
    let mut high = [f32::NEG_INFINITY; 3];
    let mut total = 0usize;
    for time in 0..count {
        let points = frames.points(time as u32)?;
        total += points.len();
        for point in &points {
            let center = point.center();
            for axis in 0..3 {
                low[axis] = low[axis].min(center[axis]);
                high[axis] = high[axis].max(center[axis]);
            }
        }
    }
    if total < MINIMUM_POINTS {
        return Err(Fault::DriftPoints { points: total });
    }
    let layout = Segmentation::new(count, reference, total);
    let lateral_span = (high[0] - low[0]).max(high[1] - low[1]);
    let lateral_bin = lateral_span.max(MINIMUM_SPAN) / GRID as f32;
    let axial_measured = high[2] - low[2] >= MINIMUM_SPAN;
    let axial_bin = ((high[2] - low[2]) / AXIAL_GRID as f32).max(MINIMUM_SPAN / AXIAL_GRID as f32);
    let mut segments = (0..layout.len())
        .map(|_| None::<Segment>)
        .collect::<Vec<_>>();
    for time in 0..count {
        let slot = &mut segments[layout.segment(time)];
        let points = frames.points(time as u32)?;
        if points.is_empty() {
            continue;
        }
        let target = slot.get_or_insert_with(|| Segment {
            center: layout.center(layout.segment(time)),
            lateral: vec![0.0f32; GRID * GRID],
            axial: if axial_measured {
                vec![0.0f32; AXIAL_GRID]
            } else {
                Vec::new()
            },
        });
        for point in &points {
            let center = point.center();
            let column = (((center[0] - low[0]) / lateral_bin).floor() as isize)
                .clamp(0, GRID as isize - 1) as usize;
            let row = (((center[1] - low[1]) / lateral_bin).floor() as isize)
                .clamp(0, GRID as isize - 1) as usize;
            target.lateral[column + GRID * row] += 1.0;
            if axial_measured {
                let layer = (((center[2] - low[2]) / axial_bin).floor() as isize)
                    .clamp(0, AXIAL_GRID as isize - 1) as usize;
                target.axial[layer] += 1.0;
            }
        }
    }
    if segments[layout.reference].is_none() {
        return Err(Fault::DriftReferenceEmpty);
    }
    let active = segments.into_iter().flatten().collect::<Vec<_>>();
    if active.len() < 2 {
        return Err(Fault::DriftUnresolved {
            solved: active.len(),
            segments: layout.len(),
            frames: count,
        });
    }
    let lateral_spectra = active
        .iter()
        .map(|segment| spectrum(&segment.lateral, [GRID, GRID, 1]))
        .collect::<Vec<_>>();
    let axial_spectra = axial_measured.then(|| {
        active
            .iter()
            .map(|segment| spectrum(&segment.axial, [1, 1, AXIAL_GRID]))
            .collect::<Vec<_>>()
    });
    let pairs = active.len() * (active.len() - 1) / 2;
    let total_steps = pairs + 1;
    let mut workspace_lateral = Cube::new([GRID, GRID, 1]);
    let mut workspace_axial = axial_measured.then(|| Cube::new([1, 1, AXIAL_GRID]));
    let mut measurements = Vec::with_capacity(pairs);
    let mut axial_coherence = false;
    let mut done = 0usize;
    for first in 1..active.len() {
        for second in 0..first {
            let lateral_correlation = correlation(&active[second].lateral, &active[first].lateral);
            let lateral_weight = f64::from(lateral_correlation.max(0.0)) + WEIGHT_FLOOR;
            let lateral_shift = correlate(
                &lateral_spectra[second],
                &lateral_spectra[first],
                &mut workspace_lateral,
            );
            let (axial, axial_weight) = match (&axial_spectra, &mut workspace_axial) {
                (Some(spectra), Some(workspace)) => {
                    let held = correlation(&active[second].axial, &active[first].axial);
                    if held > 0.0 {
                        axial_coherence = true;
                    }
                    let shift = correlate(&spectra[second], &spectra[first], workspace);
                    (
                        f64::from(shift[2]) * f64::from(axial_bin),
                        f64::from(held.max(0.0)) + WEIGHT_FLOOR,
                    )
                }
                _ => (0.0, WEIGHT_FLOOR),
            };
            measurements.push(Measurement {
                first,
                second,
                lateral: [
                    f64::from(lateral_shift[0]) * f64::from(lateral_bin),
                    f64::from(lateral_shift[1]) * f64::from(lateral_bin),
                ],
                axial,
                lateral_weight,
                axial_weight,
            });
            done += 1;
            if !report(done, total_steps) {
                return Ok(None);
            }
        }
    }
    if measurements
        .iter()
        .all(|measurement| measurement.lateral_weight <= WEIGHT_FLOOR)
    {
        return Err(Fault::DriftUnresolved {
            solved: 0,
            segments: layout.len(),
            frames: count,
        });
    }
    let lateral = solve(
        &measurements,
        active.len(),
        |measurement| measurement.lateral_weight,
        |measurement| measurement.lateral,
    )
    .ok_or(Fault::DriftUnresolved {
        solved: 0,
        segments: layout.len(),
        frames: count,
    })?;
    let solve_axial = axial_measured && axial_coherence;
    let axial = if solve_axial {
        solve(
            &measurements,
            active.len(),
            |measurement| measurement.axial_weight,
            |measurement| [measurement.axial],
        )
        .ok_or(Fault::DriftUnresolved {
            solved: 0,
            segments: layout.len(),
            frames: count,
        })?
    } else {
        vec![[0.0]; active.len()]
    };
    let centers = active
        .iter()
        .map(|segment| segment.center)
        .collect::<Vec<_>>();
    let shifts = (0..active.len())
        .map(|index| {
            [
                lateral[index][0] as f32,
                lateral[index][1] as f32,
                axial[index][0] as f32,
            ]
        })
        .collect::<Vec<_>>();
    let offsets = interpolate(&centers, &shifts, count);
    if !report(total_steps, total_steps) {
        return Ok(None);
    }
    let anchor = offsets[reference as usize];
    if !anchor.iter().all(|value| value.is_finite()) {
        return Err(Fault::DriftNonFinite);
    }
    Ok(Some(LocalizationDrift {
        offsets: offsets
            .into_iter()
            .map(|offset| {
                [0, 1, 2].map(|axis| {
                    if axis == 2 && !solve_axial {
                        0.0
                    } else {
                        offset[axis] - anchor[axis]
                    }
                })
            })
            .collect(),
        segments: layout.len(),
        fallback: 0,
    }))
}

struct Segmentation {
    frames: usize,
    length: usize,
    reference: usize,
}

impl Segmentation {
    fn new(frames: usize, reference: u32, total: usize) -> Self {
        let segments = total
            .div_ceil(SEGMENT_POINTS)
            .clamp(2, SEGMENT_LIMIT)
            .min(frames);
        let length = frames.div_ceil(segments);
        let count = frames.div_ceil(length);
        Self {
            frames,
            length,
            reference: (reference as usize / length).min(count - 1),
        }
    }

    fn len(&self) -> usize {
        self.frames.div_ceil(self.length)
    }

    fn center(&self, segment: usize) -> f32 {
        let start = segment * self.length;
        let end = ((segment + 1) * self.length).min(self.frames);
        start as f32 + (end - start - 1) as f32 * 0.5
    }

    fn segment(&self, time: usize) -> usize {
        time / self.length
    }
}

struct Segment {
    center: f32,
    lateral: Vec<f32>,
    axial: Vec<f32>,
}

struct Measurement {
    first: usize,
    second: usize,
    lateral: [f64; 2],
    axial: f64,
    lateral_weight: f64,
    axial_weight: f64,
}

fn spectrum(values: &[f32], dims: [usize; 3]) -> Cube {
    let mean = values.iter().map(|value| f64::from(*value)).sum::<f64>() / values.len() as f64;
    let mut cube = Cube::new(dims);
    for (slot, value) in cube.values.iter_mut().zip(values) {
        *slot = Complex::new(*value - mean as f32, 0.0);
    }
    cube.transform(false);
    cube
}

fn correlate(reference: &Cube, moving: &Cube, workspace: &mut Cube) -> [f32; 3] {
    assert_eq!(
        reference.values.len(),
        moving.values.len(),
        "a correlation pairs spectra of one grid"
    );
    assert_eq!(
        reference.values.len(),
        workspace.values.len(),
        "a correlation workspace matches its spectra"
    );
    for (slot, (left, right)) in workspace
        .values
        .iter_mut()
        .zip(reference.values.iter().zip(&moving.values))
    {
        *slot = left * right.conj();
    }
    workspace.transform(true);
    let dims = workspace.dims;
    let mut best = [0usize; 3];
    let mut peak = f32::NEG_INFINITY;
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                let at = [x, y, z];
                let value = workspace.values[workspace.index(at)].re;
                if value > peak {
                    peak = value;
                    best = at;
                }
            }
        }
    }
    [0, 1, 2].map(|axis| {
        if dims[axis] < 2 {
            return 0.0;
        }
        let mut before = best;
        before[axis] = (best[axis] + dims[axis] - 1) % dims[axis];
        let mut after = best;
        after[axis] = (best[axis] + 1) % dims[axis];
        let low = workspace.values[workspace.index(before)].re;
        let high = workspace.values[workspace.index(after)].re;
        let curvature = low - 2.0 * peak + high;
        let offset = if curvature.abs() > PEAK_EPSILON {
            (0.5 * (low - high) / curvature).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let signed = signed_index(best[axis], dims[axis]) as f32 + offset;
        -signed
    })
}

fn solve<const AXES: usize>(
    measurements: &[Measurement],
    count: usize,
    weight: impl Fn(&Measurement) -> f64,
    delta: impl Fn(&Measurement) -> [f64; AXES],
) -> Option<Vec<[f64; AXES]>> {
    let size = count - 1;
    let mut matrix = vec![vec![0.0f64; size]; size];
    let mut right = vec![[0.0f64; AXES]; size];
    for measurement in measurements {
        let held = weight(measurement);
        let shift = delta(measurement);
        let first = measurement.first;
        let second = measurement.second;
        matrix[first - 1][first - 1] += held;
        for axis in 0..AXES {
            right[first - 1][axis] += held * shift[axis];
        }
        if second > 0 {
            matrix[second - 1][second - 1] += held;
            matrix[first - 1][second - 1] -= held;
            matrix[second - 1][first - 1] -= held;
            for axis in 0..AXES {
                right[second - 1][axis] -= held * shift[axis];
            }
        }
    }
    let shifts = eliminate(&matrix, &right)?;
    let mut solved = vec![[0.0f64; AXES]; count];
    solved[1..].copy_from_slice(&shifts);
    Some(solved)
}

fn eliminate<const AXES: usize>(
    matrix: &[Vec<f64>],
    right: &[[f64; AXES]],
) -> Option<Vec<[f64; AXES]>> {
    let size = matrix.len();
    let mut rows = matrix.to_vec();
    let mut values = right.to_vec();
    for column in 0..size {
        let pivot = (column..size).max_by(|&left, &right| {
            rows[left][column]
                .abs()
                .total_cmp(&rows[right][column].abs())
        })?;
        if rows[pivot][column].abs() <= f64::EPSILON {
            return None;
        }
        rows.swap(column, pivot);
        values.swap(column, pivot);
        for row in column + 1..size {
            let factor = rows[row][column] / rows[column][column];
            if factor == 0.0 {
                continue;
            }
            let pivot = rows[column].clone();
            for (slot, value) in rows[row].iter_mut().enumerate().skip(column) {
                *value -= factor * pivot[slot];
            }
            for axis in 0..AXES {
                values[row][axis] -= factor * values[column][axis];
            }
        }
    }
    let mut solution = vec![[0.0f64; AXES]; size];
    for row in (0..size).rev() {
        for axis in 0..AXES {
            let mut sum = values[row][axis];
            for column in row + 1..size {
                sum -= rows[row][column] * solution[column][axis];
            }
            solution[row][axis] = sum / rows[row][row];
        }
    }
    solution
        .iter()
        .all(|value| value.iter().all(|entry| entry.is_finite()))
        .then_some(solution)
}

fn interpolate(centers: &[f32], shifts: &[[f32; 3]], frames: usize) -> Vec<[f32; 3]> {
    let mut offsets = Vec::with_capacity(frames);
    for time in 0..frames {
        let time = time as f32;
        let first = centers[0];
        let last = centers[centers.len() - 1];
        let sample = if time <= first {
            shifts[0]
        } else if time >= last {
            shifts[shifts.len() - 1]
        } else {
            let mut at = 0usize;
            while centers[at + 1] <= time {
                at += 1;
            }
            let left = centers[at];
            let right = centers[at + 1];
            let weight = if right > left {
                ((time - left) / (right - left)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            [0, 1, 2]
                .map(|axis| shifts[at][axis] + weight * (shifts[at + 1][axis] - shifts[at][axis]))
        };
        offsets.push(sample);
    }
    offsets
}
