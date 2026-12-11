const LOWER: f64 = 2.0;
const UPPER: f64 = 98.0;
const EPSILON: f32 = 1.0e-7;

pub(crate) fn plane(values: &[f32]) -> Vec<f32> {
    let (low, high) = percentiles(values);
    let span = high - low + EPSILON;
    values
        .iter()
        .map(|value| ((value - low) / span).clamp(0.0, 1.0))
        .collect()
}

fn percentiles(values: &[f32]) -> (f32, f32) {
    assert!(
        !values.is_empty(),
        "a normalized plane holds at least one value"
    );
    let mut work = values.to_vec();
    (quantile(&mut work, LOWER), quantile(&mut work, UPPER))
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
