use crate::VoxelData;

const PAIRS_FLOOR: usize = 256;

const MEDIAN_VARIANCE: f64 = 0.4549364231;

const SECOND_WHITE: f64 = 6.0;

const GRADIENT_WHITE: f64 = 2.0;

const LAG_RATIO: f64 = 16.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Noise {
    value: f32,
    gradient: f32,
}

impl Noise {
    pub fn of(value: f32, gradient: f32) -> Self {
        assert!(
            value.is_finite() && value >= 0.0,
            "a channel noise variance is a non negative finite value"
        );
        assert!(
            gradient.is_finite() && gradient >= 0.0,
            "a channel gradient noise variance is a non negative finite value"
        );
        Self { value, gradient }
    }

    pub(crate) fn silence() -> Self {
        Self::of(0.0, 0.0)
    }

    pub fn value(self) -> f32 {
        self.value
    }

    pub fn gradient(self) -> f32 {
        self.gradient
    }

    pub fn quiet(self) -> bool {
        self.value <= 0.0 && self.gradient <= 0.0
    }

    pub(crate) fn loudness(self) -> f32 {
        self.value.max(self.gradient)
    }

    pub(crate) fn scaled(self, factor: f32) -> Self {
        assert!(
            factor.is_finite() && factor >= 0.0,
            "a noise rescaling factor is a non negative finite value"
        );
        Self::of(self.value * factor, self.gradient * factor)
    }
}

pub(crate) fn measure(blocks: &[(u32, u32, u32, &VoxelData)], span: f32) -> Noise {
    if span <= 0.0 || !span.is_finite() {
        return Noise::silence();
    }
    let mut first = Vec::new();
    let mut second = Vec::new();
    for &(width, height, depth, data) in blocks {
        collect(data, width, height, depth, &mut first, &mut second);
    }
    if first.len() < PAIRS_FLOOR || second.len() < PAIRS_FLOOR {
        return Noise::silence();
    }
    let e1 = expected(&mut first);
    let e2 = expected(&mut second);
    if std::env::var_os("GRANA_TRACE").is_some() {
        eprintln!(
            "noise measure pairs={} e1={e1:.4e} e2={e2:.4e}",
            first.len()
        );
    }
    if e1 <= 0.0 {
        return Noise::silence();
    }
    let variance = if e2 > e1 * LAG_RATIO {
        (LAG_RATIO * e1 - e2) / ((LAG_RATIO - 1.0) * SECOND_WHITE)
    } else {
        e1 / SECOND_WHITE
    };
    if variance <= 0.0 || !variance.is_finite() {
        return Noise::silence();
    }
    let gradient = variance * GRADIENT_WHITE;
    let scale = f64::from(span) * f64::from(span);
    Noise::of((variance / scale) as f32, (gradient / scale) as f32)
}

fn collect(
    data: &VoxelData,
    width: u32,
    height: u32,
    depth: u32,
    first: &mut Vec<f64>,
    second: &mut Vec<f64>,
) {
    let usable = [width >= 6, height >= 6, depth >= 6];
    if !usable.contains(&true) {
        return;
    }
    let ceiling = match data {
        VoxelData::U8(_) | VoxelData::I8(_) => 254.0,
        VoxelData::U16(_) | VoxelData::I16(_) => 65534.0,
        _ => f64::INFINITY,
    };
    let width = width as usize;
    let height = height as usize;
    let depth = depth as usize;
    let plane = width * height;
    if data.voxel_count() < plane * depth {
        return;
    }
    for z in 0..depth {
        for y in 0..height {
            let row = z * plane + y * width;
            for x in 0..width {
                let index = row + x;
                let center = data.wide_value(index);
                if !center.is_finite() {
                    continue;
                }
                for (axis, held) in usable.iter().enumerate() {
                    if !held {
                        continue;
                    }
                    let step = match axis {
                        0 => 1,
                        1 => width,
                        _ => plane,
                    };
                    let interior = match axis {
                        0 => (2..width - 2).contains(&x),
                        1 => (2..height - 2).contains(&y),
                        _ => (2..depth - 2).contains(&z),
                    };
                    if !interior {
                        continue;
                    }
                    let low = data.wide_value(index - step);
                    let high = data.wide_value(index + step);
                    push(first, low, center, high, ceiling);
                    let outer_low = data.wide_value(index - 2 * step);
                    let outer_high = data.wide_value(index + 2 * step);
                    push(second, outer_low, center, outer_high, ceiling);
                }
            }
        }
    }
}

fn push(squares: &mut Vec<f64>, low: f64, center: f64, high: f64, ceiling: f64) {
    if !low.is_finite() || !center.is_finite() || !high.is_finite() {
        return;
    }
    if low == center && center == high {
        squares.push(0.0);
        return;
    }
    if low >= ceiling || center >= ceiling || high >= ceiling {
        return;
    }
    let curved = high - 2.0 * center + low;
    squares.push(curved * curved);
}

fn expected(squares: &mut [f64]) -> f64 {
    assert!(!squares.is_empty(), "a noise quantile samples pairs");
    let middle = squares.len() / 2;
    let median = if squares.len() % 2 == 1 {
        *squares
            .select_nth_unstable_by(middle, |left, right| {
                left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal)
            })
            .1
    } else {
        let (lower, pivot, _) = squares.select_nth_unstable_by(middle, |left, right| {
            left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal)
        });
        let low = lower
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, |best, value| best.max(value));
        0.5 * (low + *pivot)
    };
    median / MEDIAN_VARIANCE
}
