use grana_volume::Spacing;

const NANOMETRE: f32 = 1.0e-3;
const NANOMETRE_SPACING: std::ops::RangeInclusive<f32> = 1.0..=100.0;

pub(crate) fn bounding_box(text: &str, extent: [u32; 3]) -> Result<Option<Spacing>, String> {
    let Some(spans) = spans(text)? else {
        return Ok(None);
    };
    let voxels = spans
        .iter()
        .zip(extent)
        .map(|(span, length)| match length > 1 {
            true => Some(span / (length - 1) as f32),
            false => None,
        })
        .collect::<Vec<_>>();
    let (Some(x), Some(y)) = (
        voxels.first().copied().flatten(),
        voxels.get(1).copied().flatten(),
    ) else {
        return Ok(None);
    };
    let scale = match NANOMETRE_SPACING.contains(&x.max(y)) {
        true => NANOMETRE,
        false => 1.0,
    };
    let z = voxels.get(2).copied().flatten().unwrap_or(x);
    let spacing = [x, y, z].map(|value| value * scale);
    Ok(spacing
        .iter()
        .all(|value| value.is_finite() && *value > 0.0)
        .then(|| Spacing::new(spacing[0], spacing[1], spacing[2])))
}

fn spans(text: &str) -> Result<Option<[f32; 3]>, String> {
    let Some(line) = text
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("BoundingBox"))
    else {
        return Ok(None);
    };
    let tokens: Vec<&str> = line.split_whitespace().skip(1).collect();
    let mut numbers = Vec::with_capacity(tokens.len());
    for token in &tokens {
        let cleaned = token.trim_matches(char::from(0));
        numbers.push(cleaned.parse::<f64>().map_err(|error| {
            format!("the TIFF BoundingBox declares `{token}` outside the numbers it holds: {error}")
        })?);
    }
    let [min_x, max_x, min_y, max_y, min_z, max_z]: [f64; 6] =
        numbers.try_into().map_err(|_| {
            format!(
                "the TIFF BoundingBox declares {} numbers instead of six bounds",
                tokens.len()
            )
        })?;
    let spans = [max_x - min_x, max_y - min_y, max_z - min_z];
    if !spans.iter().all(|span| span.is_finite() && *span > 0.0) {
        return Err(
            "the TIFF BoundingBox declares a bound range outside its valid spans".to_string(),
        );
    }
    Ok(Some(spans.map(|span| span as f32)))
}
