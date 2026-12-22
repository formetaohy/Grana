pub fn gaussian_half(sigma: f32, radius: usize) -> Vec<f32> {
    assert!(
        sigma.is_finite() && sigma > 0.0,
        "a gaussian kernel carries a positive finite sigma"
    );
    let scale = -0.5 / (f64::from(sigma) * f64::from(sigma));
    let weights = (0..=radius)
        .map(|offset| (scale * (offset as f64).powi(2)).exp())
        .collect::<Vec<f64>>();
    let total = weights[0] + 2.0 * weights[1..].iter().sum::<f64>();
    weights
        .into_iter()
        .map(|weight| (weight / total) as f32)
        .collect()
}

pub fn gaussian(sigma: f32, radius: usize) -> Vec<f32> {
    let half = gaussian_half(sigma, radius);
    let mut kernel = Vec::with_capacity(2 * radius + 1);
    kernel.extend(half[1..].iter().rev().copied());
    kernel.extend_from_slice(&half);
    kernel
}
