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
