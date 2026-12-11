use std::collections::HashMap;

use grana_object::LocalizationFilter;

use super::LocalizationSource;
use super::fit::{PARAMETERS, fit};
use super::report::NeNa;

const BINS: usize = 1000;

const MINIMUM_PAIRS: f64 = 100.0;

const FLOOR: f64 = 1.0e-9;

pub(super) fn measure(
    source: &dyn LocalizationSource,
    filter: LocalizationFilter,
    reach: f32,
    sigma: f32,
    grouped: bool,
    report: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<Option<NeNa>>, String> {
    if source.len() < 2 {
        return Ok(Some(None));
    }
    let Some(counts) = histogram(source, filter, reach, grouped, report)? else {
        return Ok(None);
    };
    let total: f64 = counts.iter().sum();
    if total < MINIMUM_PAIRS {
        return Ok(Some(None));
    }
    let width = f64::from(reach) * 1000.0 / BINS as f64;
    let bins = (0..BINS)
        .map(|bin| ((bin as f64 + 0.5) * width) as f32)
        .collect::<Vec<_>>();
    let area = (1..BINS)
        .map(|bin| 0.5 * (counts[bin] + counts[bin - 1]) * width)
        .sum::<f64>();
    let peak = counts
        .iter()
        .enumerate()
        .max_by(|left, right| left.1.total_cmp(right.1))
        .map_or(0.0, |(bin, _)| (bin as f64 + 0.5) * width);
    let reach = f64::from(reach) * 1000.0;
    let sigma = f64::from(sigma).max(FLOOR);
    let model = |distance: f64, parameters: &[f64; PARAMETERS]| {
        let [amplitude, scale, short_amplitude, short_center, short_scale] = *parameters;
        let single = amplitude * distance / (2.0 * scale * scale)
            * (-(distance * distance) / (4.0 * scale * scale)).exp();
        let short = short_amplitude / (short_scale * (2.0 * std::f64::consts::PI).sqrt())
            * (-0.5 * ((distance - short_center) / short_scale).powi(2)).exp();
        single + short
    };
    let starts = [
        [0.8 * area, sigma, 0.1 * area, 2.0 * sigma, sigma],
        [
            0.8 * area,
            peak / 2.0f64.sqrt(),
            0.1 * area,
            0.7 * reach,
            0.3 * reach,
        ],
        [0.8 * area, sigma, 0.1 * area, 0.5 * reach, sigma],
    ];
    let Some((parameters, _)) = fit(&bins, &counts, &starts, model) else {
        return Err("the next-frame neighbour distances do not fit a NeNA model".to_string());
    };
    let precision = parameters[1];
    if !(precision.is_finite() && precision > FLOOR) || precision > reach {
        return Err(format!(
            "the next-frame neighbour distances fit the precision {precision:.3} nm"
        ));
    }
    let fitted = bins
        .iter()
        .map(|value| model(f64::from(*value), &parameters) as f32)
        .collect();
    let counted = counts.iter().map(|value| *value as f32).collect();
    Ok(Some(Some(NeNa::new(
        bins,
        counted,
        fitted,
        precision as f32,
    ))))
}

fn histogram(
    source: &dyn LocalizationSource,
    filter: LocalizationFilter,
    reach: f32,
    grouped: bool,
    report: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<Vec<f64>>, String> {
    assert!(
        reach.is_finite() && reach > 0.0,
        "a next-frame neighbour distance reaches a positive length"
    );
    let frames = source.len();
    let pairs = frames - 1;
    let mut counts = vec![0.0f64; BINS];
    let mut current = source.frame(0, filter).points(grouped);
    let mut following = source.frame(1, filter).points(grouped);
    for pair in 0..pairs {
        if !report(pair, pairs) {
            return Ok(None);
        }
        if source.time(pair + 1) == source.time(pair) + 1 {
            let lattice = Lattice::new(&following, reach);
            accumulate(&current, &lattice, reach, &mut counts);
        }
        current = std::mem::take(&mut following);
        if pair + 2 < frames {
            following = source.frame(pair + 2, filter).points(grouped);
        }
        if counts.iter().any(|count| !count.is_finite()) {
            return Err("the next-frame neighbour histogram overflows".to_string());
        }
    }
    report(pairs, pairs);
    Ok(Some(counts))
}

fn accumulate(source: &[super::Point], target: &Lattice<'_>, reach: f32, counts: &mut [f64]) {
    let width = f64::from(reach) / BINS as f64;
    for point in source {
        let mut nearest = f64::INFINITY;
        target.visit_near(*point, reach, |other| {
            if other.group != point.group {
                return;
            }
            let x = f64::from(point.center[0]) - f64::from(other.center[0]);
            let y = f64::from(point.center[1]) - f64::from(other.center[1]);
            let distance = (x * x + y * y).sqrt();
            if distance < f64::from(reach) {
                nearest = nearest.min(distance);
            }
        });
        if nearest.is_finite() {
            let bin = (nearest / width) as usize;
            counts[bin.min(BINS - 1)] += 1.0;
        }
    }
}

struct Lattice<'a> {
    low: [f32; 2],
    cell: f32,
    dims: [i64; 2],
    points: &'a [super::Point],
    cells: HashMap<[i64; 2], Vec<u32>>,
}

impl<'a> Lattice<'a> {
    fn new(points: &'a [super::Point], cell: f32) -> Self {
        assert!(
            cell.is_finite() && cell > 0.0,
            "a neighbour lattice spans a positive cell"
        );
        if points.is_empty() {
            return Self {
                low: [0.0; 2],
                cell,
                dims: [1, 1],
                points,
                cells: HashMap::new(),
            };
        }
        let mut low = [f32::INFINITY; 2];
        let mut high = [f32::NEG_INFINITY; 2];
        for point in points {
            for (axis, value) in point.center.iter().enumerate() {
                low[axis] = low[axis].min(*value);
                high[axis] = high[axis].max(*value);
            }
        }
        let dims = [0, 1].map(|axis| cells((high[axis] - low[axis]) / cell));
        let mut lattice = Self {
            low,
            cell,
            dims,
            points,
            cells: HashMap::new(),
        };
        for (index, point) in points.iter().enumerate() {
            let slot = lattice.coord(point.center);
            lattice.cells.entry(slot).or_default().push(index as u32);
        }
        lattice
    }

    fn coord(&self, center: [f32; 2]) -> [i64; 2] {
        [0, 1].map(|axis| {
            (((center[axis] - self.low[axis]) / self.cell) as i64).clamp(0, self.dims[axis] - 1)
        })
    }

    fn visit_near(&self, point: super::Point, reach: f32, mut visit: impl FnMut(&super::Point)) {
        let center = [0, 1].map(|axis| {
            let probe = (point.center[axis] - self.low[axis]) / self.cell;
            if probe.is_finite() {
                (probe.floor() as i64).clamp(0, self.dims[axis] - 1)
            } else {
                0
            }
        });
        for row in (center[1] - 1)..=(center[1] + 1) {
            if !(0..self.dims[1]).contains(&row) {
                continue;
            }
            for column in (center[0] - 1)..=(center[0] + 1) {
                if !(0..self.dims[0]).contains(&column) {
                    continue;
                }
                let Some(cell) = self.cells.get(&[column, row]) else {
                    continue;
                };
                for index in cell {
                    let other = &self.points[*index as usize];
                    let x = other.center[0] - point.center[0];
                    let y = other.center[1] - point.center[1];
                    if x * x + y * y <= reach * reach {
                        visit(other);
                    }
                }
            }
        }
    }
}

fn cells(span: f32) -> i64 {
    let count = span.ceil();
    if count >= i64::MAX as f32 {
        i64::MAX
    } else if count <= 0.0 {
        1
    } else {
        count as i64 + 1
    }
}
