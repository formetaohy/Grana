pub fn distance_field(
    present: &[bool],
    dims: [usize; 3],
    spacing: [f32; 3],
    limit: f32,
) -> Vec<f32> {
    let count = dims[0] * dims[1] * dims[2];
    assert_eq!(present.len(), count, "a distance field covers its block");
    assert!(
        limit.is_finite() && limit > 0.0,
        "a distance field caps its range at a positive distance"
    );
    let mut field = vec![f32::MAX; count];
    for (value, occupied) in field.iter_mut().zip(present) {
        if *occupied {
            *value = 0.0;
        }
    }
    let weights = spacing.map(|step| f64::from(step) * f64::from(step));
    for (axis, weight) in weights.into_iter().enumerate() {
        transform(&mut field, dims, axis, weight);
    }
    field
        .into_iter()
        .map(|value| match value.is_finite() {
            true => value.sqrt().min(limit),
            false => limit,
        })
        .collect()
}

fn transform(field: &mut [f32], dims: [usize; 3], axis: usize, weight: f64) {
    let [width, height, depth] = dims;
    let plane = width * height;
    let length = dims[axis];
    if length < 2 {
        return;
    }
    let mut line = vec![0.0f64; length];
    let mut locations = vec![0usize; length];
    let mut boundaries = vec![0.0f64; length + 1];
    match axis {
        0 => {
            for z in 0..depth {
                for y in 0..height {
                    let base = z * plane + y * width;
                    load(&mut line, field, base, 1);
                    transform_line(&mut line, weight, &mut locations, &mut boundaries);
                    store(&line, field, base, 1);
                }
            }
        }
        1 => {
            for z in 0..depth {
                for x in 0..width {
                    let base = z * plane + x;
                    load(&mut line, field, base, width);
                    transform_line(&mut line, weight, &mut locations, &mut boundaries);
                    store(&line, field, base, width);
                }
            }
        }
        _ => {
            for y in 0..height {
                for x in 0..width {
                    let base = y * width + x;
                    load(&mut line, field, base, plane);
                    transform_line(&mut line, weight, &mut locations, &mut boundaries);
                    store(&line, field, base, plane);
                }
            }
        }
    }
}

fn load(line: &mut [f64], field: &[f32], base: usize, stride: usize) {
    for (position, value) in line.iter_mut().enumerate() {
        let sample = field[base + position * stride];
        *value = if sample == 0.0 {
            0.0
        } else if sample.is_finite() && sample < f32::MAX {
            f64::from(sample)
        } else {
            f64::INFINITY
        };
    }
}

fn store(line: &[f64], field: &mut [f32], base: usize, stride: usize) {
    for (position, value) in line.iter().enumerate() {
        field[base + position * stride] = if value.is_finite() {
            *value as f32
        } else {
            f32::MAX
        };
    }
}

fn transform_line(line: &mut [f64], weight: f64, locations: &mut [usize], boundaries: &mut [f64]) {
    let length = line.len();
    let mut size = 0usize;
    for position in 0..length {
        if !line[position].is_finite() {
            continue;
        }
        if size == 0 {
            locations[0] = position;
            boundaries[0] = f64::NEG_INFINITY;
            boundaries[1] = f64::INFINITY;
            size = 1;
            continue;
        }
        let mut boundary = crossing(line, locations[size - 1], position, weight);
        while size >= 2 && boundary <= boundaries[size - 1] {
            size -= 1;
            boundary = crossing(line, locations[size - 1], position, weight);
        }
        locations[size] = position;
        boundaries[size] = boundary;
        boundaries[size + 1] = f64::INFINITY;
        size += 1;
    }
    if size == 0 {
        line.fill(f64::INFINITY);
        return;
    }
    let mut slot = 0usize;
    for position in 0..length {
        while boundaries[slot + 1] < position as f64 {
            slot += 1;
        }
        let distance = position as f64 - locations[slot] as f64;
        line[position] = weight * distance * distance + line[locations[slot]];
    }
}

fn crossing(line: &[f64], anchor: usize, position: usize, weight: f64) -> f64 {
    ((line[position] + weight * (position * position) as f64)
        - (line[anchor] + weight * (anchor * anchor) as f64))
        / (2.0 * weight * (position as f64 - anchor as f64))
}
