use glam::Vec3;
use grana_geometry::{Bvh, PackedMesh, Primitive};

use crate::Shape;

pub struct Overlap {
    left: Vec<bool>,
    right: Vec<bool>,
}

impl Overlap {
    pub fn left(&self) -> &[bool] {
        &self.left
    }

    pub fn right(&self) -> &[bool] {
        &self.right
    }
}

pub fn overlap(left: &Shape, right: &Shape) -> Overlap {
    let mut result = Overlap {
        left: vec![false; left.objects()],
        right: vec![false; right.objects()],
    };
    let touch = touch(left, right);
    let left_bvh = build(left);
    let right_bvh = build(right);
    probe(left, &right_bvh, touch, true, &mut result);
    probe(right, &left_bvh, touch, false, &mut result);
    result
}

fn touch(left: &Shape, right: &Shape) -> f32 {
    let diagonal = |shape: &Shape| {
        shape.bounds().map_or(0.0, |(low, high)| {
            Vec3::from(high).distance(Vec3::from(low))
        })
    };
    diagonal(left).max(diagonal(right)).max(1.0) * 1.0e-6
}

fn build(shape: &Shape) -> Bvh {
    match shape {
        Shape::Spots(spots) => Bvh::new(
            spots
                .iter()
                .enumerate()
                .map(|(object, spot)| (object as u32, Primitive::ellipsoid(spot.ellipsoid()))),
        ),
        Shape::Mesh(mesh) => mesh_bvh(mesh),
    }
}

fn mesh_bvh(mesh: &PackedMesh) -> Bvh {
    let mut primitives = Vec::with_capacity(mesh.triangle_count());
    for object in 0..mesh.object_count() {
        let triangles = mesh.groups()[object].index_count() as usize / 3;
        for triangle in 0..triangles {
            let points = mesh.triangle(object, triangle).map(Vec3::from);
            primitives.push((object as u32, Primitive::triangle(points)));
        }
    }
    Bvh::new(primitives)
}

fn probe(shape: &Shape, target: &Bvh, touch: f32, source_left: bool, result: &mut Overlap) {
    let mut mark = |source: usize, owner: u32| {
        let owner = owner as usize;
        if source_left {
            result.left[source] = true;
            if let Some(slot) = result.right.get_mut(owner) {
                *slot = true;
            }
        } else {
            result.right[source] = true;
            if let Some(slot) = result.left.get_mut(owner) {
                *slot = true;
            }
        }
    };
    if target.is_empty() {
        return;
    }
    match shape {
        Shape::Spots(spots) => {
            for (object, spot) in spots.iter().enumerate() {
                let ellipsoid = spot.ellipsoid();
                let center = Vec3::from(spot.center());
                for owner in target.containing(center) {
                    mark(object, owner);
                }
                if let Some((distance, owner, at)) = target.nearest_at(center) {
                    if distance <= touch {
                        mark(object, owner);
                    } else {
                        let offset = at - center;
                        let reach = radial(ellipsoid.radii(), offset);
                        if distance <= reach + touch {
                            mark(object, owner);
                        }
                    }
                }
            }
        }
        Shape::Mesh(mesh) => {
            for object in 0..mesh.object_count() {
                let vertices = mesh.groups()[object].vertex_count() as usize;
                for vertex in 0..vertices {
                    let point = Vec3::from(mesh.position(object, vertex));
                    for owner in target.containing(point) {
                        mark(object, owner);
                    }
                    if let Some((distance, owner, _)) = target.nearest_at(point)
                        && distance <= touch
                    {
                        mark(object, owner);
                    }
                }
            }
        }
    }
}

fn radial(radii: [f32; 3], offset: Vec3) -> f32 {
    let length = offset.length();
    if length <= f32::MIN_POSITIVE {
        return 0.0;
    }
    let mut total = 0.0f32;
    for axis in 0..3 {
        let component = offset[axis] / length / radii[axis];
        total += component * component;
    }
    if total <= f32::MIN_POSITIVE {
        0.0
    } else {
        total.sqrt().recip()
    }
}
