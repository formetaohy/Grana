const LOWER: f64 = 1.0;
const UPPER: f64 = 99.0;
const EPSILON: f32 = 1.0e-7;
const SAMPLE_LIMIT: usize = 1_000_000;

pub(crate) fn stack(planes: &[Vec<f32>]) -> Vec<Vec<f32>> {
    let borrowed = planes
        .iter()
        .map(|plane| plane.as_slice())
        .collect::<Vec<_>>();
    let (low, high) = percentiles(&borrowed);
    planes
        .iter()
        .map(|plane| stretch(plane, low, high))
        .collect()
}

fn stretch(values: &[f32], low: f32, high: f32) -> Vec<f32> {
    let span = high - low + EPSILON;
    values
        .iter()
        .map(|value| ((value - low) / span).clamp(0.0, 1.0))
        .collect()
}

fn percentiles(planes: &[&[f32]]) -> (f32, f32) {
    let total: usize = planes.iter().map(|plane| plane.len()).sum();
    assert!(total > 0, "a normalized plane holds at least one value");
    let stride = (total / SAMPLE_LIMIT).max(1);
    let mut sample = Vec::with_capacity(total.div_ceil(stride));
    for plane in planes {
        sample.extend(plane.iter().step_by(stride).copied());
    }
    (quantile(&mut sample, LOWER), quantile(&mut sample, UPPER))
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
