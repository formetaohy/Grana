mod edit;
mod topology;

use std::sync::Arc;

use grana_geometry::{
    Bounds, Geometry, Mesh, MeshGeometry, MeshProbe, PackedMesh, Reframe, SurfaceShape,
};
use grana_lod::{ClusterLod, LodMesh, LodView, SharedLod, worth};
use grana_store::SpillStore;
use grana_volume::Stretch;

use crate::{IntensityTable, ObjectId, ObjectIds};

pub use edit::{SurfaceEdit, SurfaceEditKind};
pub use topology::{Basin, BasinParts, Seam, SurfacePatches, SurfaceTopology, TopologyInfo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Truncation {
    Complete,
    Truncated,
}

impl Truncation {
    pub fn truncated(self) -> bool {
        self == Self::Truncated
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Occupancy {
    voxels: u64,
    volume: f64,
}

impl Occupancy {
    pub fn new(voxels: u64, volume: f64) -> Self {
        assert!(voxels > 0, "an occupancy holds at least one voxel");
        assert!(
            volume.is_finite() && volume > 0.0,
            "an occupancy volume is a positive volume"
        );
        Self { voxels, volume }
    }

    pub fn voxels(self) -> u64 {
        self.voxels
    }

    pub fn volume(self) -> f64 {
        self.volume
    }

    fn scaled(self, factor: f64) -> Self {
        Self::new(self.voxels, self.volume * factor)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceMeasure {
    area: f64,
    enclosed: f64,
}

impl SurfaceMeasure {
    pub fn new(area: f64, enclosed: f64) -> Self {
        assert!(
            area.is_finite() && area > 0.0,
            "a surface area is a positive area"
        );
        assert!(
            enclosed.is_finite() && enclosed >= 0.0,
            "a closed surface encloses a non negative volume"
        );
        Self { area, enclosed }
    }

    pub fn area(self) -> f64 {
        self.area
    }

    pub fn enclosed(self) -> f64 {
        self.enclosed
    }

    pub fn sphericity(self) -> f64 {
        let sphere = std::f64::consts::PI.cbrt() * (6.0 * self.enclosed).powf(2.0 / 3.0);
        (sphere / self.area).clamp(0.0, 1.0)
    }

    fn scaled(self, factor: f64) -> Self {
        Self::new(
            self.area * factor * factor,
            self.enclosed * factor * factor * factor,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceStatistics {
    occupancy: Occupancy,
    surface: SurfaceMeasure,
    centroid: [f32; 3],
    bounds: Bounds,
    shape: Option<SurfaceShape>,
    truncation: Truncation,
}

impl SurfaceStatistics {
    pub fn new(
        occupancy: Occupancy,
        surface: SurfaceMeasure,
        centroid: [f32; 3],
        bounds: Bounds,
        shape: Option<SurfaceShape>,
        truncation: Truncation,
    ) -> Self {
        assert!(
            centroid.iter().all(|value| value.is_finite()),
            "a surface centroid must be finite"
        );
        Self {
            occupancy,
            surface,
            centroid,
            bounds,
            shape,
            truncation,
        }
    }

    pub fn occupancy(self) -> Occupancy {
        self.occupancy
    }

    pub fn surface(self) -> SurfaceMeasure {
        self.surface
    }

    pub fn voxel_count(self) -> u64 {
        self.occupancy.voxels()
    }

    pub fn volume(self) -> f64 {
        self.occupancy.volume()
    }

    pub fn area(self) -> f64 {
        self.surface.area()
    }

    pub fn enclosed(self) -> f64 {
        self.surface.enclosed()
    }

    pub fn sphericity(self) -> f64 {
        self.surface.sphericity()
    }

    pub fn centroid(self) -> [f32; 3] {
        self.centroid
    }

    pub fn bounds(self) -> Bounds {
        self.bounds
    }

    pub fn shape(self) -> Option<SurfaceShape> {
        self.shape
    }

    pub fn truncation(self) -> Truncation {
        self.truncation
    }

    pub fn truncated(self) -> bool {
        self.truncation.truncated()
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        assert!(
            stretch.is_uniform(),
            "a surface statistic only follows a uniform voxel size; a per-axis change remeasures its geometry"
        );
        let factor = f64::from(stretch.x());
        Self {
            occupancy: self.occupancy.scaled(factor * factor * factor),
            surface: self.surface.scaled(factor),
            centroid: stretch.dot(self.centroid),
            bounds: self.bounds.scaled(stretch),
            shape: self.shape.map(|shape| shape.scaled(stretch.x())),
            ..self
        }
    }

    pub fn rebased(self, reframe: &Reframe<'_>) -> Self {
        Self {
            centroid: reframe.point(self.centroid),
            bounds: reframe.bounds(self.bounds),
            ..self
        }
    }
}

#[derive(Clone, Debug)]
pub struct SurfaceSet {
    level: usize,
    ids: ObjectIds,
    geometry: MeshGeometry,
    objects: Vec<SurfaceStatistics>,
    intensities: IntensityTable,
    topology: Option<Geometry<SurfaceTopology>>,
    leaves: Vec<Vec<u32>>,
    removed: Vec<u32>,
    triangles: usize,
    lod: Arc<SharedLod>,
}

impl SurfaceSet {
    pub fn new(
        level: usize,
        ids: ObjectIds,
        mesh: Mesh,
        objects: Vec<SurfaceStatistics>,
        intensities: IntensityTable,
    ) -> Self {
        let triangles = mesh.triangle_count();
        let geometry = PackedMesh::new(mesh);
        assert!(
            agrees(&probe_of(&geometry), &ids, &objects, &intensities),
            "every packed surface names an object"
        );
        Self {
            level,
            ids,
            geometry: MeshGeometry::resident(geometry),
            objects,
            intensities,
            topology: None,
            leaves: Vec::new(),
            removed: Vec::new(),
            triangles,
            lod: Arc::new(SharedLod::new()),
        }
    }

    pub fn paged(
        level: usize,
        ids: ObjectIds,
        store: &Arc<SpillStore>,
        mesh: Mesh,
        objects: Vec<SurfaceStatistics>,
        intensities: IntensityTable,
    ) -> Result<Self, grana_geometry::Error> {
        let triangles = mesh.triangle_count();
        let geometry = PackedMesh::new(mesh);
        assert!(
            agrees(&probe_of(&geometry), &ids, &objects, &intensities),
            "every packed surface names an object"
        );
        Ok(Self {
            level,
            ids,
            geometry: MeshGeometry::paged(store, geometry)?,
            objects,
            intensities,
            topology: None,
            leaves: Vec::new(),
            removed: Vec::new(),
            triangles,
            lod: Arc::new(SharedLod::new()),
        })
    }

    pub fn from_geometry(
        level: usize,
        ids: ObjectIds,
        geometry: MeshGeometry,
        objects: Vec<SurfaceStatistics>,
        intensities: IntensityTable,
    ) -> Result<Option<Self>, grana_geometry::Error> {
        if !agrees(&geometry.probe(), &ids, &objects, &intensities) {
            return Ok(None);
        }
        let triangles = geometry.probe().triangles;
        Ok(Some(Self {
            level,
            ids,
            geometry,
            objects,
            intensities,
            topology: None,
            leaves: Vec::new(),
            removed: Vec::new(),
            triangles,
            lod: Arc::new(SharedLod::new()),
        }))
    }

    pub fn reidentified(&self, ids: ObjectIds) -> Self {
        assert_eq!(
            ids.len(),
            self.objects.len(),
            "a reidentified surface set names every surface"
        );
        Self {
            ids,
            ..self.clone()
        }
    }

    pub fn scaled(&self, stretch: Stretch) -> Result<Self, grana_geometry::Error> {
        let packed = self.geometry.load()?;
        let geometry = self.geometry.replace(packed.scaled(stretch))?;
        let objects = match stretch.is_uniform() {
            true => self
                .objects
                .iter()
                .map(|object| object.scaled(stretch))
                .collect(),
            false => remeasured(&packed, stretch, &self.objects),
        };
        let topology = match self.topology.as_ref() {
            Some(topology) => Some(topology.replace(topology.load()?.scaled(stretch))?),
            None => None,
        };
        Ok(Self {
            level: self.level,
            ids: self.ids.clone(),
            geometry,
            objects,
            intensities: self.intensities.clone(),
            topology,
            leaves: self.leaves.clone(),
            removed: self.removed.clone(),
            triangles: self.triangles,
            lod: Arc::new(SharedLod::new()),
        })
    }

    pub fn rebased(&self, reframe: &Reframe<'_>) -> Result<Self, grana_geometry::Error> {
        let packed = self.geometry.load()?;
        let geometry = self.geometry.replace(packed.rebased(reframe))?;
        let objects = self
            .objects
            .iter()
            .map(|object| object.rebased(reframe))
            .collect();
        let topology = match self.topology.as_ref() {
            Some(topology) => Some(topology.replace(topology.load()?.rebased(reframe))?),
            None => None,
        };
        Ok(Self {
            level: self.level,
            ids: self.ids.clone(),
            geometry,
            objects,
            intensities: self.intensities.clone(),
            topology,
            leaves: self.leaves.clone(),
            removed: self.removed.clone(),
            triangles: self.triangles,
            lod: Arc::new(SharedLod::new()),
        })
    }

    pub fn with_cut(mut self, leaves: Vec<Vec<u32>>, removed: Vec<u32>) -> Self {
        assert_eq!(
            leaves.len(),
            self.objects.len(),
            "every cut surface names the watershed basins it holds"
        );
        assert!(
            removed.windows(2).all(|pair| pair[0] < pair[1]),
            "removed watershed basins are ordered and unique"
        );
        self.leaves = leaves;
        self.removed = removed;
        self
    }

    pub fn with_topology(
        mut self,
        topology: Geometry<SurfaceTopology>,
    ) -> Result<Self, grana_geometry::Error> {
        let loaded = topology.load()?;
        assert!(
            loaded.level() == self.level,
            "a surface topology describes the level of its set"
        );
        let basins = loaded.basins().len() as u32;
        assert!(
            self.leaves.iter().flatten().all(|basin| *basin < basins),
            "a cut surface names the watershed basins of its topology"
        );
        assert!(
            self.removed.iter().all(|basin| *basin < basins),
            "a removed surface names the watershed basins of its topology"
        );
        self.topology = Some(topology);
        Ok(self)
    }

    pub fn topology(&self) -> Option<&Geometry<SurfaceTopology>> {
        self.topology.as_ref()
    }

    pub fn leaves(&self) -> &[Vec<u32>] {
        &self.leaves
    }

    pub fn removed(&self) -> &[u32] {
        &self.removed
    }

    pub fn cuttable(&self) -> bool {
        self.topology.is_some()
    }

    pub fn level(&self) -> usize {
        self.level
    }

    pub fn geometry(&self) -> Result<Arc<PackedMesh>, grana_geometry::Error> {
        self.geometry.load()
    }

    pub fn geometry_bytes(&self) -> Vec<u8> {
        self.geometry
            .copy()
            .expect("a packed mesh geometry re-encodes deterministically")
    }

    pub fn topology_bytes(&self) -> Option<Vec<u8>> {
        self.topology.as_ref().map(|topology| {
            topology
                .copy()
                .expect("a surface topology re-encodes deterministically")
        })
    }

    pub fn triangles(&self) -> usize {
        self.triangles
    }

    pub fn lod_ready(&self) -> bool {
        self.lod.ready()
    }

    pub fn lod_revision(&self) -> u64 {
        self.lod.revision()
    }

    pub fn adaptive_mesh(&self, view: Option<LodView>) -> Result<LodMesh, grana_geometry::Error> {
        let base = self.geometry.load()?;
        if worth(&base) && self.lod.begin() {
            let source = Arc::clone(&base);
            let lod = Arc::downgrade(&self.lod);
            let job = grana_exec::Executor::lane(grana_exec::Role::Compute).submit_with(
                grana_exec::Priority::Background,
                move |cancel| {
                    if cancel.cancelled() {
                        return;
                    }
                    let built = ClusterLod::build(&source)
                        .expect("an object surface builds its cluster lod");
                    let built = built.clustered().then_some(built);
                    if !cancel.cancelled()
                        && let Some(lod) = lod.upgrade()
                    {
                        lod.set(built);
                    }
                },
            );
            self.lod.watch(job);
        }
        Ok(match view {
            Some(view) => self.lod.mesh(&base, view),
            None => LodMesh::base(base),
        })
    }

    pub fn bytes(&self) -> u64 {
        self.geometry.bytes()
            + self.lod.bytes()
            + self
                .topology
                .as_ref()
                .map_or(0, |topology| topology.bytes())
            + (self.ids.len() * size_of::<ObjectId>()) as u64
            + (self.objects.len() * size_of::<SurfaceStatistics>()) as u64
            + self.intensities.bytes()
    }

    pub fn objects(&self) -> &[SurfaceStatistics] {
        &self.objects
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

    pub fn intensities(&self) -> &IntensityTable {
        &self.intensities
    }

    pub fn object(&self, index: usize) -> Option<SurfaceStatistics> {
        self.objects.get(index).copied()
    }

    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    pub fn empty(level: usize, channels: usize) -> Self {
        Self::new(
            level,
            ObjectIds::empty(),
            Mesh::new(Vec::new(), Vec::new()),
            Vec::new(),
            IntensityTable::empty(channels),
        )
    }

    pub fn without(&self, object: usize) -> Result<Option<Self>, grana_geometry::Error> {
        if object >= self.objects.len() {
            return Ok(None);
        }
        let packed = self.geometry.load()?;
        let dropped = packed
            .groups()
            .get(object)
            .map_or(0, |group| group.index_count() as usize / 3);
        let Some(geometry) = self.geometry.without(object)? else {
            return Ok(None);
        };
        let Some(ids) = self.ids.without(object) else {
            return Ok(None);
        };
        let mut objects = self.objects.clone();
        objects.remove(object);
        let intensities = self.intensities.without(object);
        let mut removed = self.removed.clone();
        let mut leaves = self.leaves.clone();
        if let Some(mut pruned) = (object < leaves.len()).then(|| leaves.remove(object)) {
            removed.append(&mut pruned);
            removed.sort_unstable();
            removed.dedup();
        }
        Ok(Some(Self {
            level: self.level,
            ids,
            geometry,
            objects,
            intensities,
            topology: self.topology.clone(),
            leaves,
            removed,
            triangles: self.triangles.saturating_sub(dropped),
            lod: Arc::new(SharedLod::new()),
        }))
    }

    pub fn retain(&self, keep: &[bool]) -> Result<Self, grana_geometry::Error> {
        assert_eq!(
            keep.len(),
            self.objects.len(),
            "the kept objects cover every surface"
        );
        let packed = self.geometry.load()?;
        let triangles = keep
            .iter()
            .enumerate()
            .filter(|(_, kept)| **kept)
            .filter_map(|(object, _)| packed.groups().get(object))
            .map(|group| group.index_count() as usize / 3)
            .sum();
        let geometry = self.geometry.retain(keep)?;
        let carries = self.leaves.len() == self.objects.len();
        let kept_count = keep.iter().filter(|kept| **kept).count();
        let mut objects = Vec::with_capacity(kept_count);
        let mut leaves = Vec::with_capacity(kept_count);
        let mut removed = self.removed.clone();
        for (object, kept) in keep.iter().enumerate() {
            if *kept {
                objects.push(self.objects[object]);
                if carries {
                    leaves.push(self.leaves[object].clone());
                }
            } else if carries {
                removed.extend_from_slice(&self.leaves[object]);
            }
        }
        if carries {
            removed.sort_unstable();
            removed.dedup();
        }
        Ok(Self {
            level: self.level,
            ids: self.ids.retained(keep),
            geometry,
            objects,
            intensities: self.intensities.retain(keep),
            topology: self.topology.clone(),
            leaves,
            removed,
            triangles,
            lod: Arc::new(SharedLod::new()),
        })
    }

    pub fn edited(
        &self,
        edits: &[(usize, Option<&Self>)],
    ) -> Result<Option<Self>, grana_geometry::Error> {
        if edits.is_empty() {
            return Ok(Some(self.clone()));
        }
        assert!(
            edits.iter().all(|(object, _)| *object < self.objects.len()),
            "an edited surface names an object of its set"
        );
        for (_, replacement) in edits {
            if let Some(replacement) = replacement {
                assert!(
                    replacement.object_count() == 1,
                    "an edited surface replaces one object with one surface"
                );
                assert_eq!(
                    replacement.level, self.level,
                    "an edited surface keeps the level of its object set"
                );
            }
        }
        let replacements = edits
            .iter()
            .map(|(object, replacement)| {
                Ok((
                    *object,
                    replacement
                        .map(|replacement| replacement.geometry.load())
                        .transpose()?,
                ))
            })
            .collect::<Result<Vec<_>, grana_geometry::Error>>()?;
        let base = self.geometry.load()?;
        let packed = replacements
            .iter()
            .map(|(object, mesh)| (*object, mesh.as_deref()))
            .collect::<Vec<_>>();
        let edited = base.edited(&packed);
        let triangles = edited.triangle_count();
        let geometry = self.geometry.replace(edited)?;
        let dropped = edits
            .iter()
            .filter(|(_, replacement)| replacement.is_none())
            .map(|(object, _)| *object)
            .collect::<std::collections::BTreeSet<_>>();
        let kept = (0..self.objects.len())
            .map(|object| !dropped.contains(&object))
            .collect::<Vec<_>>();
        let replaced = edits.iter().any(|(_, replacement)| replacement.is_some());
        let channels = self.intensities.channels();
        let mut objects = Vec::with_capacity(self.objects.len() - dropped.len());
        let mut values = Vec::with_capacity(objects.capacity() * channels);
        for object in 0..self.objects.len() {
            if dropped.contains(&object) {
                continue;
            }
            let held = edits
                .iter()
                .find(|(target, _)| *target == object)
                .and_then(|(_, replacement)| replacement.as_ref());
            match held {
                Some(replacement) => {
                    objects.push(replacement.objects[0]);
                    values.extend(
                        (0..channels).map(|channel| replacement.intensities.object(0, channel)),
                    );
                }
                None => {
                    objects.push(self.objects[object]);
                    values.extend(
                        (0..channels).map(|channel| self.intensities.object(object, channel)),
                    );
                }
            }
        }
        let intensities = IntensityTable::new(channels, values);
        let cuttable = !replaced && self.leaves.len() == self.objects.len();
        let mut leaves = Vec::new();
        let mut removed = self.removed.clone();
        if cuttable {
            for (object, basins) in self.leaves.iter().enumerate() {
                if dropped.contains(&object) {
                    removed.extend_from_slice(basins);
                } else {
                    leaves.push(basins.clone());
                }
            }
            removed.sort_unstable();
            removed.dedup();
        }
        let topology = if cuttable {
            self.topology.clone()
        } else {
            None
        };
        Ok(Some(Self {
            level: self.level,
            ids: self.ids.retained(&kept),
            geometry,
            objects,
            intensities,
            topology,
            leaves,
            removed,
            triangles,
            lod: Arc::new(SharedLod::new()),
        }))
    }

    pub fn merge(&self, other: &Self) -> Result<Self, grana_geometry::Error> {
        assert_eq!(
            self.level, other.level,
            "a merged surface set holds one resolution level"
        );
        let ids = self
            .ids
            .appended(&other.ids)
            .expect("two merged surface sets name disjoint objects");
        let geometry = self.geometry.merge(&other.geometry)?;
        let mut objects = self.objects.clone();
        objects.extend_from_slice(&other.objects);
        let intensities = self.intensities.merge(&other.intensities);
        let grown = match (self.topology.as_ref(), other.topology.as_ref()) {
            (Some(left), Some(right)) => {
                assert_eq!(
                    self.leaves.len(),
                    self.objects.len(),
                    "a cut surface set names the basins of every object"
                );
                assert_eq!(
                    other.leaves.len(),
                    other.objects.len(),
                    "a cut surface set names the basins of every object"
                );
                let carried = left.load()?;
                let absorbed = right.load()?;
                match carried.merge(&absorbed) {
                    Some(merged) => Some((left.replace(merged)?, carried.basins().len() as u32)),
                    None => None,
                }
            }
            _ => None,
        };
        let (topology, leaves, removed) = match grown {
            Some((topology, base)) => {
                let mut leaves = self.leaves.clone();
                leaves.extend(unions(&other.leaves, base));
                let mut removed = self.removed.clone();
                removed.extend(other.removed.iter().map(|basin| basin + base));
                removed.sort_unstable();
                removed.dedup();
                (Some(topology), leaves, removed)
            }
            None => (None, Vec::new(), Vec::new()),
        };
        Ok(Self {
            level: self.level,
            ids,
            geometry,
            objects,
            intensities,
            topology,
            leaves,
            removed,
            triangles: self.triangles + other.triangles,
            lod: Arc::new(SharedLod::new()),
        })
    }
}

fn unions(leaves: &[Vec<u32>], base: u32) -> Vec<Vec<u32>> {
    leaves
        .iter()
        .map(|leaves| leaves.iter().map(|basin| basin + base).collect())
        .collect()
}

impl PartialEq for SurfaceSet {
    fn eq(&self, other: &Self) -> bool {
        self.level == other.level
            && self.ids == other.ids
            && self.geometry == other.geometry
            && self.objects == other.objects
            && self.intensities == other.intensities
            && self.leaves == other.leaves
            && self.removed == other.removed
    }
}

fn agrees(
    probe: &MeshProbe,
    ids: &ObjectIds,
    objects: &[SurfaceStatistics],
    intensities: &IntensityTable,
) -> bool {
    probe.objects == objects.len()
        && (probe.objects == 0) == objects.is_empty()
        && intensities.objects() == objects.len()
        && ids.len() == objects.len()
}

fn probe_of(mesh: &PackedMesh) -> MeshProbe {
    MeshProbe {
        objects: mesh.object_count(),
        triangles: mesh.triangle_count(),
    }
}

fn remeasured(
    packed: &PackedMesh,
    stretch: Stretch,
    held: &[SurfaceStatistics],
) -> Vec<SurfaceStatistics> {
    let groups = packed.groups();
    held.iter()
        .enumerate()
        .map(|(object, held)| {
            let group = groups[object];
            let positions = (0..group.vertex_count() as usize)
                .map(|vertex| stretch.dot(packed.position(object, vertex)))
                .collect::<Vec<_>>();
            let triangles = (0..group.index_count() as usize / 3)
                .map(|triangle| packed.triangle_vertices(object, triangle))
                .collect::<Vec<_>>();
            SurfaceStatistics::new(
                Occupancy::new(
                    held.voxel_count(),
                    held.volume() * f64::from(stretch.volume()),
                ),
                SurfaceMeasure::new(
                    grana_geometry::surface_area(&positions, &triangles),
                    grana_geometry::enclosed_volume(&positions, &triangles),
                ),
                stretch.dot(held.centroid()),
                held.bounds().scaled(stretch),
                SurfaceShape::of(&positions, &triangles),
                held.truncation(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_geometry::{Mesh, MeshVertex};

    fn cube() -> SurfaceSet {
        let corners = (0..8)
            .map(|bits: usize| {
                let sign = |bit: usize| if bits & (1 << bit) == 0 { -1.0 } else { 1.0 };
                [sign(0), sign(1), sign(2)]
            })
            .collect::<Vec<_>>();
        let faces = [
            [0u32, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
            [0, 1, 5],
            [0, 5, 4],
            [2, 6, 7],
            [2, 7, 3],
            [0, 4, 6],
            [0, 6, 2],
            [1, 3, 7],
            [1, 7, 5],
        ];
        let vertices = corners
            .iter()
            .map(|corner| MeshVertex::new(*corner, [0.0, 0.0, 1.0], 0))
            .collect::<Vec<_>>();
        SurfaceSet::new(
            0,
            ObjectIds::new(vec![ObjectId::new(1)]),
            Mesh::new(vertices, faces.iter().flatten().copied().collect()),
            vec![SurfaceStatistics::new(
                Occupancy::new(8, 8.0),
                SurfaceMeasure::new(24.0, 8.0),
                [0.0; 3],
                Bounds::new([-1.0; 3], [1.0; 3]),
                None,
                Truncation::Complete,
            )],
            IntensityTable::new(1, vec![None]),
        )
    }

    #[test]
    fn a_per_axis_recalibration_remeasures_the_surface_it_shows() {
        let scaled = cube()
            .scaled(Stretch::new(2.0, 3.0, 4.0))
            .expect("a packed cube redisplays at another voxel size");
        let object = scaled.objects()[0];
        assert_eq!(object.voxel_count(), 8);
        assert!(
            (object.volume() - 192.0).abs() < 1.0e-3,
            "a stretched cube encloses {} of its voxels",
            object.volume()
        );
        assert!(
            (object.area() - 208.0).abs() < 1.0e-3,
            "a stretched cube shows {} of surface",
            object.area()
        );
        assert!(
            (object.sphericity() - 0.7739).abs() < 1.0e-3,
            "a stretched cube reads its own shape: {}",
            object.sphericity()
        );
    }
}
