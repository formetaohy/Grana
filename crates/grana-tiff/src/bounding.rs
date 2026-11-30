use grana_volume::Spacing;

const NANOMETRE: f32 = 1.0e-3;
const NANOMETRE_SPACING: std::ops::RangeInclusive<f32> = 1.0..=100.0;

pub(crate) fn bounding_box(text: &str, extent: [u32; 3]) -> Option<Spacing> {
    let voxels = spans(text)?
        .iter()
        .zip(extent)
        .map(|(span, length)| match length > 1 {
            true => Some(span / (length - 1) as f32),
            false => None,
        })
        .collect::<Vec<_>>();
    let x = voxels.first().copied().flatten()?;
    let y = voxels.get(1).copied().flatten()?;
    let scale = match NANOMETRE_SPACING.contains(&x.max(y)) {
        true => NANOMETRE,
        false => 1.0,
    };
    let z = voxels.get(2).copied().flatten().unwrap_or(x);
    let spacing = [x, y, z].map(|value| value * scale);
    spacing
        .iter()
        .all(|value| value.is_finite() && *value > 0.0)
        .then(|| Spacing::new(spacing[0], spacing[1], spacing[2]))
}

fn spans(text: &str) -> Option<[f32; 3]> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("BoundingBox"))?;
    let numbers = line
        .split_whitespace()
        .skip(1)
        .map(|token| token.trim_matches(char::from(0)).parse::<f64>().ok())
        .collect::<Option<Vec<f64>>>()?;
    let [min_x, max_x, min_y, max_y, min_z, max_z]: [f64; 6] = numbers.try_into().ok()?;
    let spans = [max_x - min_x, max_y - min_y, max_z - min_z];
    spans
        .iter()
        .all(|span| span.is_finite() && *span > 0.0)
        .then(|| spans.map(|span| span as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_avizo_bounding_box_infers_voxel_spacing() {
        let spacing = bounding_box("BoundingBox 0 19430 0 16230 0 7240\n\0", [1944, 1624, 363])
            .expect("the description carries a bounding box");
        assert!((spacing.x() - 0.010).abs() < 1.0e-6);
        assert!((spacing.y() - 0.010).abs() < 1.0e-6);
        assert!((spacing.z() - 0.020).abs() < 1.0e-6);
    }
}
