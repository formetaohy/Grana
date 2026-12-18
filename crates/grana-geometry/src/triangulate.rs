pub fn triangulate(rings: &[&[[f32; 2]]]) -> Vec<[u32; 3]> {
    assert!(!rings.is_empty(), "a polygon carries an outer ring");
    let mut vertices = Vec::new();
    let mut holes = Vec::with_capacity(rings.len().saturating_sub(1));
    for (index, ring) in rings.iter().enumerate() {
        assert!(
            ring.len() >= 3,
            "a polygon ring holds at least three points"
        );
        if index > 0 {
            holes.push(vertices.len() / 2);
        }
        let orientation = signed_area(ring);
        let forward = if index == 0 {
            orientation > 0.0
        } else {
            orientation < 0.0
        };
        if orientation == 0.0 {
            continue;
        }
        if forward {
            for point in *ring {
                vertices.push(f64::from(point[0]));
                vertices.push(f64::from(point[1]));
            }
        } else {
            for point in ring.iter().rev() {
                vertices.push(f64::from(point[0]));
                vertices.push(f64::from(point[1]));
            }
        }
        if index > 0 && orientation == 0.0 {
            holes.pop();
        }
    }
    if holes.len() + 1 != rings.len() {
        return Vec::new();
    }
    let indices = match earcutr::earcut(&vertices, &holes, 2) {
        Ok(indices) => indices,
        Err(_) => return Vec::new(),
    };
    indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|triangle| {
            let a = u32::try_from(triangle[0]).ok()?;
            let b = u32::try_from(triangle[1]).ok()?;
            let c = u32::try_from(triangle[2]).ok()?;
            Some([a, b, c])
        })
        .collect()
}

fn signed_area(ring: &[[f32; 2]]) -> f64 {
    let mut total = 0.0f64;
    for (index, current) in ring.iter().enumerate() {
        let next = ring[(index + 1) % ring.len()];
        total +=
            f64::from(current[0]) * f64::from(next[1]) - f64::from(next[0]) * f64::from(current[1]);
    }
    0.5 * total
}
