use super::invalidation::{Invalidation, Invalidations};
use super::*;
use crate::schema::{Layer, Style};
use std::sync::Arc;

const INSTANCE_DIFF_LIMIT: usize = 128;

const SPLAT_REACH: f32 = 3.0;

struct LayerCache {
    styles: Arc<[Style]>,
    bounds: (glam::Vec3, glam::Vec3),
}

struct ChunkCache {
    style: u64,
    geometry: u64,
    active: bool,
    styles: Arc<Vec<crate::splat::SplatStyle>>,
    bounds: (glam::Vec3, glam::Vec3),
}

#[derive(Default)]
pub(super) struct Restyle {
    layers: HashMap<crate::schema::LayerKey, LayerCache>,
    splats: HashMap<u64, ChunkCache>,
}

impl Restyle {
    pub(super) fn diff_meshes(
        &mut self,
        time: u32,
        layers: &[Layer],
        invalidations: &mut Invalidations,
        emit: bool,
    ) {
        let mut present = HashSet::new();
        for layer in layers {
            present.insert(layer.key);
            let bounds = layer_union(layer);
            let Some(previous) = self.layers.get_mut(&layer.key) else {
                self.layers.insert(
                    layer.key,
                    LayerCache {
                        styles: Arc::clone(&layer.styles),
                        bounds,
                    },
                );
                continue;
            };
            let held = std::mem::replace(&mut previous.styles, Arc::clone(&layer.styles));
            previous.bounds = bounds;
            if Arc::ptr_eq(&held, &layer.styles) {
                continue;
            }
            if held.len() != layer.styles.len() {
                if emit {
                    invalidations.push(Invalidation {
                        time,
                        low: bounds.0,
                        high: bounds.1,
                    });
                }
                continue;
            }
            let changed = held
                .iter()
                .zip(layer.styles.iter())
                .enumerate()
                .filter_map(|(index, (before, after))| (before != after).then_some(index))
                .collect::<Vec<_>>();
            if changed.len() > INSTANCE_DIFF_LIMIT {
                if emit {
                    invalidations.push(Invalidation {
                        time,
                        low: bounds.0,
                        high: bounds.1,
                    });
                }
                continue;
            }
            if emit {
                for index in changed {
                    let (low, high) = object_bounds(layer, index).unwrap_or(bounds);
                    invalidations.push(Invalidation { time, low, high });
                }
            }
        }
        self.layers.retain(|key, cache| {
            if present.contains(key) {
                return true;
            }
            if emit {
                invalidations.push(Invalidation {
                    time,
                    low: cache.bounds.0,
                    high: cache.bounds.1,
                });
            }
            false
        });
    }

    pub(super) fn diff_splats(
        &mut self,
        time: u32,
        splats: crate::splat::Splats<'_>,
        invalidations: &mut Invalidations,
        emit: bool,
    ) {
        let mut present = HashSet::new();
        for chunk in splats.chunks() {
            present.insert(chunk.key());
            let data = chunk.data();
            let bounds = chunk_bounds(chunk);
            let next = ChunkCache {
                style: data.style_stamp(),
                geometry: data.geometry_stamp(),
                active: chunk.active(),
                styles: Arc::clone(data.styles()),
                bounds,
            };
            let Some(previous) = self.splats.insert(chunk.key(), next) else {
                continue;
            };
            let restyled = previous.style != data.style_stamp();
            let restaged = previous.geometry != data.geometry_stamp()
                || previous.active != chunk.active()
                || previous.styles.len() != data.len();
            if restaged || changed_count(&previous.styles, data.style()) > INSTANCE_DIFF_LIMIT {
                if emit {
                    let low = previous.bounds.0.min(bounds.0);
                    let high = previous.bounds.1.max(bounds.1);
                    invalidations.push(Invalidation { time, low, high });
                }
                continue;
            }
            if !restyled {
                continue;
            }
            for (index, (before, after)) in
                previous.styles.iter().zip(data.style().iter()).enumerate()
            {
                if before == after {
                    continue;
                }
                if !emit {
                    continue;
                }
                let Some(geometry) = data.geometry().get(index) else {
                    invalidations.push(Invalidation {
                        time,
                        low: bounds.0,
                        high: bounds.1,
                    });
                    continue;
                };
                let (low, high) = splat_bounds(geometry);
                invalidations.push(Invalidation { time, low, high });
            }
        }
        self.splats.retain(|key, cache| {
            if present.contains(key) {
                return true;
            }
            if emit {
                invalidations.push(Invalidation {
                    time,
                    low: cache.bounds.0,
                    high: cache.bounds.1,
                });
            }
            false
        });
    }
}

fn changed_count(before: &[crate::splat::SplatStyle], after: &[crate::splat::SplatStyle]) -> usize {
    before
        .iter()
        .zip(after.iter())
        .filter(|(held, next)| held != next)
        .count()
}

fn object_bounds(layer: &Layer, index: usize) -> Option<(glam::Vec3, glam::Vec3)> {
    let group = layer.mesh.groups().get(index)?;
    let low = glam::Vec3::from(group.min());
    let high = low + UNIT * glam::Vec3::from(group.scale());
    Some((low, high))
}

fn layer_union(layer: &Layer) -> (glam::Vec3, glam::Vec3) {
    let mut low = glam::Vec3::splat(f32::INFINITY);
    let mut high = glam::Vec3::splat(f32::NEG_INFINITY);
    let mut empty = true;
    for index in 0..layer.objects() {
        if let Some((object_low, object_high)) = object_bounds(layer, index) {
            low = low.min(object_low);
            high = high.max(object_high);
            empty = false;
        }
    }
    if empty {
        return (glam::Vec3::ZERO, glam::Vec3::ZERO);
    }
    (low, high)
}

fn splat_bounds(geometry: &crate::splat::SplatGeometry) -> (glam::Vec3, glam::Vec3) {
    let center = glam::Vec3::from(geometry.center());
    let reach = SPLAT_REACH * glam::Vec3::from(geometry.sigma());
    (center - reach, center + reach)
}

fn chunk_bounds(chunk: &crate::splat::SplatChunk) -> (glam::Vec3, glam::Vec3) {
    let mut low = glam::Vec3::splat(f32::INFINITY);
    let mut high = glam::Vec3::splat(f32::NEG_INFINITY);
    for geometry in chunk.data().geometry() {
        let (splat_low, splat_high) = splat_bounds(geometry);
        low = low.min(splat_low);
        high = high.max(splat_high);
    }
    if chunk.is_empty() {
        return (glam::Vec3::ZERO, glam::Vec3::ZERO);
    }
    (low, high)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{LayerKey, Style};
    use grana_geometry::{Mesh, MeshVertex, PackedMesh};

    fn quad(object: u32, offset: f32) -> (Vec<MeshVertex>, Vec<u32>) {
        let origin = [offset, offset, offset];
        let vertices = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ]
        .into_iter()
        .map(|corner| {
            MeshVertex::new(
                [
                    corner[0] + origin[0],
                    corner[1] + origin[1],
                    corner[2] + origin[2],
                ],
                [0.0, 0.0, 1.0],
                object,
            )
        })
        .collect::<Vec<_>>();
        (vertices, vec![0, 1, 2, 0, 2, 3])
    }

    fn layer(objects: usize) -> Layer {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for object in 0..objects {
            let (mut corners, tris) = quad(object as u32, object as f32 * 4.0);
            let base = vertices.len() as u32;
            vertices.append(&mut corners);
            indices.extend(tris.iter().map(|index| index + base));
        }
        let mesh = PackedMesh::new(Mesh::new(vertices, indices));
        let styles = (0..objects)
            .map(|_| Style::new([0.5, 0.5, 0.5], true, false, 1.0))
            .collect::<Vec<_>>();
        Layer::new(
            LayerKey::new(1, 0, 0),
            1,
            1,
            Arc::new(mesh),
            Arc::from(styles),
            0,
        )
    }

    fn count(queue: &Invalidations) -> usize {
        queue.len()
    }

    #[test]
    fn an_unchanged_layer_emits_no_invalidation() {
        let mut restyle = Restyle::default();
        let layer = layer(2);
        let mut queue = Invalidations::new();
        restyle.diff_meshes(0, std::slice::from_ref(&layer), &mut queue, true);
        restyle.diff_meshes(0, std::slice::from_ref(&layer), &mut queue, true);
        assert_eq!(count(&queue), 0);
    }

    #[test]
    fn a_selected_object_emits_exactly_its_footprint() {
        let mut restyle = Restyle::default();
        let layer = layer(2);
        let mut queue = Invalidations::new();
        restyle.diff_meshes(0, std::slice::from_ref(&layer), &mut queue, true);
        let mut styles = layer.styles.to_vec();
        styles[1] = Style::new([0.5, 0.5, 0.5], true, true, 1.0);
        let mutated = Layer::new(
            layer.key(),
            layer.geometry(),
            layer.look(),
            Arc::clone(&layer.mesh),
            Arc::from(styles),
            0,
        );
        restyle.diff_meshes(0, std::slice::from_ref(&mutated), &mut queue, true);
        assert_eq!(count(&queue), 1);
        let item = queue.first().expect("one footprint was queued");
        let expected = object_bounds(&mutated, 1).expect("the object exists");
        assert_eq!(item.low, expected.0);
        assert_eq!(item.high, expected.1);
    }

    #[test]
    fn a_vanished_layer_emits_its_cached_footprint() {
        let mut restyle = Restyle::default();
        let layer = layer(1);
        let mut queue = Invalidations::new();
        restyle.diff_meshes(0, std::slice::from_ref(&layer), &mut queue, true);
        restyle.diff_meshes(0, &[], &mut queue, true);
        assert_eq!(count(&queue), 1);
    }

    #[test]
    fn a_quiet_frame_updates_caches_without_emitting() {
        let mut restyle = Restyle::default();
        let layer = layer(2);
        let mut queue = Invalidations::new();
        restyle.diff_meshes(0, std::slice::from_ref(&layer), &mut queue, true);
        let mut styles = layer.styles.to_vec();
        styles[0] = Style::new([1.0, 0.5, 0.5], true, false, 1.0);
        let mutated = Layer::new(
            layer.key(),
            layer.geometry(),
            layer.look(),
            Arc::clone(&layer.mesh),
            Arc::from(styles.clone()),
            0,
        );
        restyle.diff_meshes(0, std::slice::from_ref(&mutated), &mut queue, false);
        assert_eq!(count(&queue), 0);
        restyle.diff_meshes(0, std::slice::from_ref(&mutated), &mut queue, true);
        assert_eq!(count(&queue), 0);
        styles[1] = Style::new([0.5, 0.5, 0.5], true, true, 1.0);
        let next = Layer::new(
            layer.key(),
            layer.geometry(),
            layer.look(),
            Arc::clone(&layer.mesh),
            Arc::from(styles),
            0,
        );
        restyle.diff_meshes(0, std::slice::from_ref(&next), &mut queue, true);
        assert_eq!(count(&queue), 1);
    }

    #[test]
    fn a_splat_footprint_spans_three_sigma() {
        let geometry = crate::splat::SplatGeometry::gaussian([1.0, 2.0, 3.0], [0.5, 0.25, 2.0]);
        let (low, high) = splat_bounds(&geometry);
        assert_eq!(low, glam::Vec3::new(-0.5, 1.25, -3.0));
        assert_eq!(high, glam::Vec3::new(2.5, 2.75, 9.0));
    }
}
