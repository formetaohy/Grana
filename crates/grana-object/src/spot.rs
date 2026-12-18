use std::sync::Arc;

use grana_geometry::{Bounds, Ellipsoid, Mesh, MeshVertex, PackedMesh};
use grana_volume::Stretch;

use crate::{IntensityTable, ObjectId, ObjectIds, Polygon};

pub const RADIUS_PER_SIGMA: f32 = 1.177_410_1;

const OUTLINE_FRACTION: f32 = 0.04;

fn push_outline_segment(
    vertices: &mut Vec<MeshVertex>,
    indices: &mut Vec<u32>,
    from: [f32; 2],
    to: [f32; 2],
    z: f32,
    half: f32,
    object: u32,
) {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let length = (dx * dx + dy * dy).sqrt();
    if !(length.is_finite() && length > 0.0) || !(half.is_finite() && half > 0.0) {
        return;
    }
    let tx = dx / length * half;
    let ty = dy / length * half;
    let nx = -dy / length * half;
    let ny = dx / length * half;
    let corners = [
        [from[0] - tx - nx, from[1] - ty - ny],
        [from[0] - tx + nx, from[1] - ty + ny],
        [to[0] + tx + nx, to[1] + ty + ny],
        [to[0] + tx - nx, to[1] + ty - ny],
    ];
    let base = vertices.len() as u32;
    for [x, y] in corners {
        vertices.push(MeshVertex::new([x, y, z], [0.0, 0.0, 1.0], object));
    }
    indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    center: [f32; 3],
    sigma: [f32; 3],
    quality: f32,
    group: Option<u32>,
}

impl Spot {
    pub fn new(center: [f32; 3], radius: f32, quality: f32) -> Self {
        assert!(
            radius.is_finite() && radius > 0.0,
            "a spot radius must be a positive length"
        );
        let sigma = radius / RADIUS_PER_SIGMA;
        Self::gaussian(center, [sigma; 3], quality)
    }

    pub fn gaussian(center: [f32; 3], sigma: [f32; 3], quality: f32) -> Self {
        Self::grouped(center, sigma, quality, None)
    }

    pub fn grouped(center: [f32; 3], sigma: [f32; 3], quality: f32, group: Option<u32>) -> Self {
        assert!(
            center.iter().all(|value| value.is_finite()),
            "a spot center must be finite"
        );
        assert!(
            sigma.iter().all(|value| value.is_finite() && *value > 0.0),
            "a spot sigma is a positive length on every axis"
        );
        assert!(
            quality.is_finite(),
            "a spot quality must be a finite contrast"
        );
        assert_ne!(
            group,
            Some(u32::MAX),
            "a spot group never collides with the absent molecule marker"
        );
        Self {
            center,
            sigma,
            quality,
            group,
        }
    }

    pub fn center(self) -> [f32; 3] {
        self.center
    }

    pub fn sigma(self) -> [f32; 3] {
        self.sigma
    }

    pub fn radii(self) -> [f32; 3] {
        self.sigma.map(|value| value * RADIUS_PER_SIGMA)
    }

    pub fn ellipsoid(self) -> Ellipsoid {
        Ellipsoid::new(self.center, self.radii())
    }

    pub fn equivalent_radius(self) -> f32 {
        self.ellipsoid().equivalent_radius()
    }

    pub fn quality(self) -> f32 {
        self.quality
    }

    pub fn group(self) -> Option<u32> {
        self.group
    }

    pub fn anchor(self) -> crate::ObjectAnchor {
        let center = self.center;
        let reach = [0, 1, 2].map(|axis| self.sigma[axis] * RADIUS_PER_SIGMA);
        crate::ObjectAnchor::new(
            center,
            Bounds::new(
                [0, 1, 2].map(|axis| center[axis] - reach[axis]),
                [0, 1, 2].map(|axis| center[axis] + reach[axis]),
            ),
        )
    }

    pub fn moved(self, center: [f32; 3]) -> Self {
        Self::grouped(center, self.sigma, self.quality, self.group)
    }

    pub fn resized(self, radius: f32) -> Self {
        assert!(
            radius.is_finite() && radius > 0.0,
            "a spot radius must be a positive length"
        );
        let sigma = radius / RADIUS_PER_SIGMA;
        Self::grouped(self.center, [sigma; 3], self.quality, self.group)
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        Self::grouped(
            stretch.dot(self.center),
            stretch.dot(self.sigma),
            self.quality,
            self.group,
        )
    }

    pub(crate) fn with_group(self, group: Option<u32>) -> Self {
        Self { group, ..self }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpotSet {
    level: usize,
    ids: ObjectIds,
    spots: Arc<[Spot]>,
    polygons: Arc<[Option<Polygon>]>,
    sources: Vec<u32>,
    quality: Option<f32>,
    intensities: IntensityTable,
}

impl SpotSet {
    pub fn new(
        level: usize,
        ids: ObjectIds,
        spots: Vec<Spot>,
        intensities: IntensityTable,
    ) -> Self {
        assert_eq!(
            intensities.objects(),
            spots.len(),
            "every spot is measured in every channel"
        );
        assert_eq!(ids.len(), spots.len(), "every spot carries one object id");
        let quality = (!spots.is_empty())
            .then(|| spots.iter().map(|spot| spot.quality).sum::<f32>() / spots.len() as f32);
        Self {
            level,
            ids,
            spots: spots.into(),
            polygons: Arc::from([]),
            sources: Vec::new(),
            quality,
            intensities,
        }
    }

    pub fn with_polygons(mut self, polygons: Vec<Option<Polygon>>) -> Self {
        assert!(
            polygons.is_empty() || polygons.len() == self.spots.len(),
            "a polygon set names the contour of every spot or of none"
        );
        self.polygons = polygons.into();
        self
    }

    pub fn polygons(&self) -> &[Option<Polygon>] {
        &self.polygons
    }

    pub fn polygon(&self, object: usize) -> Option<&Polygon> {
        self.polygons.get(object).and_then(Option::as_ref)
    }

    pub fn polygon_mesh(&self) -> Option<Arc<PackedMesh>> {
        if !self.polygons.iter().any(Option::is_some) {
            return None;
        }
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for (object, spot) in self.spots.iter().enumerate() {
            let before = indices.len();
            if let Some(polygon) = self.polygon(object) {
                for triangle in polygon.triangles() {
                    let base = vertices.len() as u32;
                    for [x, y] in triangle {
                        vertices.push(MeshVertex::new(
                            [x, y, spot.center()[2]],
                            [0.0, 0.0, 1.0],
                            object as u32,
                        ));
                    }
                    indices.extend([base, base + 1, base + 2]);
                }
            }
            if indices.len() == before {
                let at = spot.center();
                let base = vertices.len() as u32;
                for _ in 0..3 {
                    vertices.push(MeshVertex::new(at, [0.0, 0.0, 1.0], object as u32));
                }
                indices.extend([base, base + 1, base + 2]);
            }
        }
        (!indices.is_empty()).then(|| Arc::new(PackedMesh::new(Mesh::new(vertices, indices))))
    }

    pub fn ellipsoid_mesh(&self) -> Option<Arc<PackedMesh>> {
        if self.spots.is_empty() {
            return None;
        }
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for (object, spot) in self.spots.iter().enumerate() {
            grana_geometry::push_ellipsoid(
                &mut vertices,
                &mut indices,
                spot.center(),
                spot.radii(),
                object as u32,
            );
        }
        Some(Arc::new(PackedMesh::new(Mesh::new(vertices, indices))))
    }

    pub fn polygon_outline_mesh(&self) -> Option<Arc<PackedMesh>> {
        if !self.polygons.iter().any(Option::is_some) {
            return None;
        }
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for (object, spot) in self.spots.iter().enumerate() {
            let before = indices.len();
            if let Some(polygon) = self.polygon(object) {
                let half = OUTLINE_FRACTION * spot.equivalent_radius();
                let z = spot.center()[2];
                for rings in polygon.parts() {
                    for ring in rings {
                        for index in 0..ring.len() {
                            let from = ring[index];
                            let to = ring[(index + 1) % ring.len()];
                            push_outline_segment(
                                &mut vertices,
                                &mut indices,
                                from,
                                to,
                                z,
                                half,
                                object as u32,
                            );
                        }
                    }
                }
            }
            if indices.len() == before {
                let at = spot.center();
                let base = vertices.len() as u32;
                for _ in 0..3 {
                    vertices.push(MeshVertex::new(at, [0.0, 0.0, 1.0], object as u32));
                }
                indices.extend([base, base + 1, base + 2]);
            }
        }
        (!indices.is_empty()).then(|| Arc::new(PackedMesh::new(Mesh::new(vertices, indices))))
    }

    pub fn level(&self) -> usize {
        self.level
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        let polygons = self
            .polygons
            .iter()
            .map(|entry| {
                entry.as_ref().map(|polygon| {
                    polygon.mapped(|point| [point[0] * stretch.x(), point[1] * stretch.y()])
                })
            })
            .collect::<Vec<_>>();
        Self::new(
            self.level,
            self.ids.clone(),
            self.spots.iter().map(|spot| spot.scaled(stretch)).collect(),
            self.intensities.clone(),
        )
        .with_sources(self.sources.clone())
        .with_polygons(polygons)
    }

    pub fn sources(&self) -> &[u32] {
        &self.sources
    }

    pub fn source(&self, object: usize) -> Option<u32> {
        self.sources.get(object).copied()
    }

    pub fn with_sources(mut self, sources: Vec<u32>) -> Self {
        assert!(
            sources.is_empty() || sources.len() == self.spots.len(),
            "a sourced spot set names the source label of every spot or of none"
        );
        self.sources = sources;
        self
    }

    pub fn ids(&self) -> &ObjectIds {
        &self.ids
    }

    pub fn id(&self, object: usize) -> Option<ObjectId> {
        self.ids.get(object)
    }

    pub fn index_of(&self, id: ObjectId) -> Option<usize> {
        self.ids.index_of(id)
    }

    pub fn spots(&self) -> &[Spot] {
        &self.spots
    }

    pub fn shared_spots(&self) -> Arc<[Spot]> {
        Arc::clone(&self.spots)
    }

    pub fn intensities(&self) -> &IntensityTable {
        &self.intensities
    }

    pub fn len(&self) -> usize {
        self.spots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spots.is_empty()
    }

    pub fn mean_quality(&self) -> Option<f32> {
        self.quality
    }

    pub fn without(&self, object: usize) -> Option<Self> {
        if object >= self.spots.len() {
            return None;
        }
        let mut spots = Vec::with_capacity(self.spots.len() - 1);
        spots.extend_from_slice(&self.spots[..object]);
        spots.extend_from_slice(&self.spots[object + 1..]);
        let mut sources = self.sources.clone();
        if !sources.is_empty() {
            sources.remove(object);
        }
        let mut polygons = self.polygons.to_vec();
        if !polygons.is_empty() {
            polygons.remove(object);
        }
        Some(
            Self::new(
                self.level,
                self.ids.without(object)?,
                spots,
                self.intensities.without(object),
            )
            .with_sources(sources)
            .with_polygons(polygons),
        )
    }

    pub fn retain(&self, keep: &[bool]) -> Self {
        assert_eq!(
            keep.len(),
            self.spots.len(),
            "the kept objects cover every spot"
        );
        let mut spots = Vec::with_capacity(keep.iter().filter(|kept| **kept).count());
        let mut sources = Vec::with_capacity(spots.capacity());
        let mut polygons = Vec::with_capacity(spots.capacity());
        for (object, kept) in keep.iter().enumerate() {
            if *kept {
                spots.push(self.spots[object]);
                if !self.sources.is_empty() {
                    sources.push(self.sources[object]);
                }
                if !self.polygons.is_empty() {
                    polygons.push(self.polygons[object].clone());
                }
            }
        }
        Self::new(
            self.level,
            self.ids.retained(keep),
            spots,
            self.intensities.retain(keep),
        )
        .with_sources(sources)
        .with_polygons(polygons)
    }

    pub fn merge(&self, other: &Self) -> Self {
        assert_eq!(
            self.level, other.level,
            "a merged spot set holds one resolution level"
        );
        let mut spots = Vec::with_capacity(self.spots.len() + other.spots.len());
        spots.extend_from_slice(&self.spots);
        spots.extend_from_slice(&other.spots);
        let ids = self
            .ids
            .appended(&other.ids)
            .unwrap_or_else(|| panic!("two merged spot sets name disjoint objects"));
        let sources = if !self.sources.is_empty() && !other.sources.is_empty() {
            let mut held = self.sources.clone();
            held.extend_from_slice(&other.sources);
            held
        } else {
            Vec::new()
        };
        let polygons = if self.polygons.is_empty() && other.polygons.is_empty() {
            Vec::new()
        } else {
            let mut held = Vec::with_capacity(self.spots.len() + other.spots.len());
            held.extend(self.polygons.iter().cloned());
            held.resize(self.spots.len(), None);
            held.extend(other.polygons.iter().cloned());
            held.resize(self.spots.len() + other.spots.len(), None);
            held
        };
        Self::new(
            self.level,
            ids,
            spots,
            self.intensities.merge(&other.intensities),
        )
        .with_sources(sources)
        .with_polygons(polygons)
    }

    pub fn appended(&self, spot: Spot) -> Self {
        let channels = self.intensities.channels();
        let id = self.ids.next();
        let ids = self
            .ids
            .appended(&ObjectIds::new([id]))
            .expect("an appended spot names a distinct object");
        let mut spots = self.spots.to_vec();
        spots.push(spot);
        let mut sources = self.sources.clone();
        if !sources.is_empty() {
            sources.push(0);
        }
        let mut polygons = self.polygons.to_vec();
        if !polygons.is_empty() {
            polygons.push(None);
        }
        Self::new(
            self.level,
            ids,
            spots,
            self.intensities
                .merge(&IntensityTable::new(channels, vec![None; channels])),
        )
        .with_sources(sources)
        .with_polygons(polygons)
    }

    pub fn replaced(&self, object: usize, spot: Spot) -> Self {
        assert!(
            object < self.spots.len(),
            "a replaced spot names an object of its set"
        );
        let mut spots = self.spots.to_vec();
        spots[object] = spot;
        let channels = self.intensities.channels();
        let mut values = self.intensities.values().to_vec();
        for channel in 0..channels {
            values[object * channels + channel] = None;
        }
        Self::new(
            self.level,
            self.ids.clone(),
            spots,
            IntensityTable::new(channels, values),
        )
        .with_sources(self.sources.clone())
        .with_polygons(self.polygons.to_vec())
    }

    pub fn reidentified(&self, ids: ObjectIds) -> Self {
        assert_eq!(
            ids.len(),
            self.spots.len(),
            "a reidentified spot set names every spot"
        );
        Self {
            ids,
            ..self.clone()
        }
    }

    pub fn regrouped(&self, groups: &[Option<u32>]) -> Self {
        assert_eq!(
            groups.len(),
            self.spots.len(),
            "the molecule of every spot is named"
        );
        let spots = self
            .spots
            .iter()
            .zip(groups)
            .map(|(spot, group)| spot.with_group(*group))
            .collect::<Vec<_>>();
        Self::new(
            self.level,
            self.ids.clone(),
            spots,
            self.intensities.clone(),
        )
        .with_sources(self.sources.clone())
        .with_polygons(self.polygons.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IntensityTable, ObjectId};

    fn sourced() -> SpotSet {
        SpotSet::new(
            0,
            ObjectIds::new([ObjectId::new(1), ObjectId::new(2), ObjectId::new(3)]),
            vec![
                Spot::new([0.0, 0.0, 0.0], 1.0, 0.0),
                Spot::new([1.0, 0.0, 0.0], 1.0, 0.0),
                Spot::new([2.0, 0.0, 0.0], 1.0, 0.0),
            ],
            IntensityTable::new(1, vec![None, None, None]),
        )
        .with_sources(vec![10, 20, 30])
    }

    #[test]
    fn sources_follow_retain_without_and_merge() {
        let set = sourced();
        assert_eq!(set.retain(&[true, false, true]).sources(), [10, 30]);
        assert_eq!(
            set.without(1).expect("the middle spot leaves").sources(),
            [10, 30]
        );
        let merged = set.merge(&sourced().reidentified(ObjectIds::new([
            ObjectId::new(4),
            ObjectId::new(5),
            ObjectId::new(6),
        ])));
        assert_eq!(merged.sources(), [10, 20, 30, 10, 20, 30]);
        let plain = SpotSet::new(
            0,
            ObjectIds::new([ObjectId::new(7)]),
            vec![Spot::new([3.0, 0.0, 0.0], 1.0, 0.0)],
            IntensityTable::new(1, vec![None]),
        );
        assert!(
            set.merge(&plain).sources().is_empty(),
            "a merge with an unsourced set drops the sources"
        );
    }

    #[test]
    fn a_polygon_spot_builds_a_flat_contour_mesh() {
        let polygon = Polygon::new(vec![vec![vec![
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 2.0],
            [0.0, 2.0],
        ]]]);
        let set = SpotSet::new(
            0,
            ObjectIds::new([ObjectId::new(1), ObjectId::new(2)]),
            vec![
                Spot::new([1.0, 1.0, 3.0], 1.0, 0.0),
                Spot::new([4.0, 4.0, 3.0], 1.0, 0.0),
            ],
            IntensityTable::new(1, vec![None, None]),
        )
        .with_polygons(vec![Some(polygon), None]);
        let mesh = set.polygon_mesh().expect("the contour builds a mesh");
        assert_eq!(mesh.object_count(), 2);
        assert!(mesh.triangle_count() >= 2);
        assert!(
            set.scaled(grana_volume::Stretch::new(2.0, 2.0, 2.0))
                .polygon(0)
                .is_some()
        );
    }
}
