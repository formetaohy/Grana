use glam::DVec3;

pub(crate) fn signed_volume(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> f64 {
    let base = match positions.first() {
        Some(point) => DVec3::from(point.map(f64::from)),
        None => return 0.0,
    };
    let mut sum = 0.0f64;
    for triangle in triangles {
        let [first, second, third] = triangle.map(|index| point(positions, index) - base);
        sum += first.dot(second.cross(third));
    }
    sum / 6.0
}

pub fn enclosed_volume(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> f64 {
    signed_volume(positions, triangles).abs()
}

pub fn surface_area(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> f64 {
    let mut sum = 0.0f64;
    for triangle in triangles {
        let [first, second, third] = triangle.map(|index| point(positions, index));
        sum += (second - first).cross(third - first).length();
    }
    sum / 2.0
}

fn point(positions: &[[f32; 3]], index: u32) -> DVec3 {
    DVec3::from(positions[index as usize].map(f64::from))
}
