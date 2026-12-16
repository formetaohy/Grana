#[derive(Clone, Debug, PartialEq)]
pub struct Polygon {
    parts: Vec<Vec<Vec<[f32; 2]>>>,
}

impl Polygon {
    pub fn new(parts: Vec<Vec<Vec<[f32; 2]>>>) -> Self {
        assert!(
            !parts.is_empty(),
            "a polygon holds at least one polygon part"
        );
        for rings in &parts {
            assert!(!rings.is_empty(), "a polygon part holds at least one ring");
            for ring in rings {
                assert!(
                    ring.len() >= 3,
                    "a polygon ring holds at least three points"
                );
                assert!(
                    ring.iter()
                        .all(|point| point[0].is_finite() && point[1].is_finite()),
                    "a polygon coordinate is finite"
                );
            }
        }
        Self { parts }
    }

    pub fn parts(&self) -> &[Vec<Vec<[f32; 2]>>] {
        &self.parts
    }

    pub fn centroid(&self) -> [f64; 2] {
        self.centroid_area().0
    }

    pub fn area(&self) -> f64 {
        self.centroid_area().1
    }

    pub fn perimeter(&self) -> f64 {
        self.parts
            .iter()
            .flatten()
            .map(|ring| {
                let mut total = 0.0f64;
                for (index, current) in ring.iter().enumerate() {
                    let next = ring[(index + 1) % ring.len()];
                    let dx = f64::from(next[0]) - f64::from(current[0]);
                    let dy = f64::from(next[1]) - f64::from(current[1]);
                    total += (dx * dx + dy * dy).sqrt();
                }
                total
            })
            .sum()
    }

    pub fn diameter(&self) -> f64 {
        let points = self
            .parts
            .iter()
            .flatten()
            .flatten()
            .map(|point| [f64::from(point[0]), f64::from(point[1])])
            .collect::<Vec<_>>();
        let hull = convex_hull(points);
        let distance = |a: [f64; 2], b: [f64; 2]| {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            (dx * dx + dy * dy).sqrt()
        };
        match hull.len() {
            0 | 1 => 0.0,
            2 => distance(hull[0], hull[1]),
            count => {
                let triangle = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
                    ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs()
                };
                let mut diameter = 0.0f64;
                let mut opposite = 1usize;
                for index in 0..count {
                    let next = (index + 1) % count;
                    let mut advance = opposite;
                    while triangle(hull[index], hull[next], hull[(advance + 1) % count])
                        > triangle(hull[index], hull[next], hull[advance])
                    {
                        advance = (advance + 1) % count;
                    }
                    opposite = advance;
                    diameter = diameter
                        .max(distance(hull[index], hull[opposite]))
                        .max(distance(hull[next], hull[opposite]));
                }
                diameter
            }
        }
    }

    pub fn triangles(&self) -> Vec<[[f32; 2]; 3]> {
        self.parts
            .iter()
            .flat_map(|rings| {
                let held = rings.iter().map(Vec::as_slice).collect::<Vec<_>>();
                let flat = rings.iter().flatten().copied().collect::<Vec<_>>();
                grana_geometry::triangulate(&held)
                    .into_iter()
                    .map(move |triangle| triangle.map(|index| flat[index as usize]))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn centroid_area(&self) -> ([f64; 2], f64) {
        let mut centroid = [0.0f64; 2];
        let mut area = 0.0f64;
        for rings in &self.parts {
            let mut part_centroid = [0.0f64; 2];
            let mut part_total = 0.0f64;
            for (index, ring) in rings.iter().enumerate() {
                let (ring_centroid, signed) = ring_centroid_area(ring);
                let magnitude = signed.abs();
                let weight = if index == 0 { magnitude } else { -magnitude };
                if magnitude == 0.0 {
                    continue;
                }
                part_centroid[0] += ring_centroid[0] * weight;
                part_centroid[1] += ring_centroid[1] * weight;
                part_total += weight;
            }
            let part_area = part_total.abs();
            if part_total.abs() > f64::EPSILON {
                part_centroid = [part_centroid[0] / part_total, part_centroid[1] / part_total];
            } else {
                part_centroid = [0.0, 0.0];
            }
            centroid[0] += part_centroid[0] * part_area;
            centroid[1] += part_centroid[1] * part_area;
            area += part_area;
        }
        if area > 0.0 {
            centroid = [centroid[0] / area, centroid[1] / area];
        }
        (centroid, area)
    }

    pub fn mapped(&self, map: impl Fn([f32; 2]) -> [f32; 2]) -> Self {
        let parts = self
            .parts
            .iter()
            .map(|rings| {
                rings
                    .iter()
                    .map(|ring| ring.iter().map(|point| map(*point)).collect())
                    .collect()
            })
            .collect();
        Self::new(parts)
    }
}

fn convex_hull(mut points: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    points.sort_by(|left, right| {
        left[0]
            .total_cmp(&right[0])
            .then(left[1].total_cmp(&right[1]))
    });
    points.dedup();
    if points.len() <= 2 {
        return points;
    }
    let cross = |origin: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        (a[0] - origin[0]) * (b[1] - origin[1]) - (a[1] - origin[1]) * (b[0] - origin[0])
    };
    let mut lower = Vec::new();
    for point in &points {
        while lower.len() >= 2
            && cross(lower[lower.len() - 2], lower[lower.len() - 1], *point) <= 0.0
        {
            lower.pop();
        }
        lower.push(*point);
    }
    let mut upper = Vec::new();
    for point in points.iter().rev() {
        while upper.len() >= 2
            && cross(upper[upper.len() - 2], upper[upper.len() - 1], *point) <= 0.0
        {
            upper.pop();
        }
        upper.push(*point);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn ring_centroid_area(ring: &[[f32; 2]]) -> ([f64; 2], f64) {
    let mut cross_sum = 0.0f64;
    let mut x_sum = 0.0f64;
    let mut y_sum = 0.0f64;
    for index in 0..ring.len() {
        let current = [f64::from(ring[index][0]), f64::from(ring[index][1])];
        let next_index = (index + 1) % ring.len();
        let next = [
            f64::from(ring[next_index][0]),
            f64::from(ring[next_index][1]),
        ];
        let cross = current[0] * next[1] - next[0] * current[1];
        cross_sum += cross;
        x_sum += (current[0] + next[0]) * cross;
        y_sum += (current[1] + next[1]) * cross;
    }
    let area = 0.5 * cross_sum;
    if area.abs() <= f64::EPSILON {
        ([f64::from(ring[0][0]), f64::from(ring[0][1])], 0.0)
    } else {
        ([x_sum / (6.0 * area), y_sum / (6.0 * area)], area)
    }
}

#[cfg(test)]
mod tests {
    use super::Polygon;

    #[test]
    fn a_square_contour_measures_its_geometry() {
        let square = Polygon::new(vec![vec![vec![
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 2.0],
            [0.0, 2.0],
        ]]]);
        assert!((square.area() - 4.0).abs() < 1.0e-5);
        assert!((square.perimeter() - 8.0).abs() < 1.0e-5);
        assert!((square.diameter() - 8.0f64.sqrt()).abs() < 1.0e-5);
        let triangles = square.triangles();
        assert_eq!(triangles.len(), 2);
        let area = triangles
            .iter()
            .map(|triangle| {
                let (a, b, c) = (triangle[0], triangle[1], triangle[2]);
                0.5 * ((f64::from(b[0]) - f64::from(a[0])) * (f64::from(c[1]) - f64::from(a[1]))
                    - (f64::from(b[1]) - f64::from(a[1])) * (f64::from(c[0]) - f64::from(a[0])))
            })
            .map(f64::abs)
            .sum::<f64>();
        assert!((area - square.area()).abs() < 1.0e-5);
    }

    #[test]
    fn a_hole_keeps_the_contour_perimeter_and_open_area() {
        let ring = Polygon::new(vec![vec![
            vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
            vec![[1.0, 1.0], [1.0, 3.0], [3.0, 3.0], [3.0, 1.0]],
        ]]);
        assert!((ring.area() - 12.0).abs() < 1.0e-5);
        assert!((ring.perimeter() - 24.0).abs() < 1.0e-5);
        assert!((ring.diameter() - 32.0f64.sqrt()).abs() < 1.0e-5);
        assert!(!ring.triangles().is_empty());
    }
}
