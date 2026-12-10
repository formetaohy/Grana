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
    let mut held = values.to_vec();
    (quantile(&mut held, LOWER), quantile(&mut held, UPPER))
}

fn quantile(held: &mut [f32], percent: f64) -> f32 {
    let position = (held.len() - 1) as f64 * percent / 100.0;
    let lower = position.floor() as usize;
    let upper = (lower + 1).min(held.len() - 1);
    let weight = (position - lower as f64) as f32;
    let ranked =
        |held: &mut [f32], rank: usize| *held.select_nth_unstable_by(rank, f32::total_cmp).1;
    let low = ranked(held, lower);
    let high = ranked(held, upper);
    low + (high - low) * weight
}
