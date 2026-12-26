const LOWER: f64 = 1.0;
const UPPER: f64 = 99.0;
const MINIMUM_SPAN: f32 = 1.0e-3;
const SAMPLE_LIMIT: usize = 1_000_000;

pub(crate) fn stride(total: usize) -> usize {
    (total / SAMPLE_LIMIT).max(1)
}

pub(crate) fn collect(plane: &[f32], start: usize, stride: usize, sample: &mut Vec<f32>) {
    let first = (stride - start % stride) % stride;
    sample.extend(plane[first..].iter().step_by(stride).copied());
}

pub(crate) struct Normalization {
    low: f32,
    high: f32,
}

impl Normalization {
    pub(crate) fn measure(work: &mut [f32]) -> Self {
        assert!(
            !work.is_empty(),
            "a normalized volume holds at least one value"
        );
        Self {
            low: quantile(work, LOWER),
            high: quantile(work, UPPER),
        }
    }

    pub(crate) fn normalise(&self, plane: &[f32], target: &mut Vec<f32>) {
        target.clear();
        target.reserve(plane.len());
        let span = self.high - self.low;
        if span <= MINIMUM_SPAN {
            target.resize(plane.len(), 0.0);
            return;
        }
        target.extend(plane.iter().map(|value| (value - self.low) / span));
    }
}

fn quantile(work: &mut [f32], percent: f64) -> f32 {
    let position = (work.len() - 1) as f64 * percent / 100.0;
    let lower = position.floor() as usize;
    let upper = (lower + 1).min(work.len() - 1);
    let weight = (position - lower as f64) as f32;
    let low_value = take(work, lower);
    let high_value = if upper == lower {
        low_value
    } else {
        take(work, upper)
    };
    low_value + (high_value - low_value) * weight
}

fn take(work: &mut [f32], index: usize) -> f32 {
    *work.select_nth_unstable_by(index, f32::total_cmp).1
}
