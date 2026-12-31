mod edit;
mod topology;

use std::sync::{Arc, Weak};

use grana_base::codec::Encoder;
use grana_core::Stretch;
use grana_geometry::lod::{ClusterLod, LodMesh, LodView, SharedLod, worth};
use grana_geometry::{Bounds, Mesh, MeshGeometry, MeshProbe, PackedMesh, Reframe, SurfaceShape};
use grana_store::SpillStore;

use crate::{IntensityTable, ObjectId, ObjectIds, VoxelLabels};

pub use edit::{SurfaceEdit, SurfaceEditKind};

struct BuildGuard {
    lod: Weak<SharedLod>,
    committed: bool,
}

impl Drop for BuildGuard {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let Some(lod) = self.lod.upgrade() else {
            return;
        };
        if std::thread::panicking() {
            lod.fail("the cluster lod build panicked".to_string());
        } else {
            lod.abandon_build();
        }
    }
}
pub use topology::{
    Basin, BasinParts, Seam, SurfacePatches, SurfaceTopology, TOPOLOGY_BYTES_LIMIT,
    TopologyGeometry, TopologyInfo, TopologyProbe,
};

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

struct SurfaceParts {
    ids: ObjectIds,
    geometry: MeshGeometry,
    objects: Vec<SurfaceStatistics>,
    intensities: IntensityTable,
    sources: Vec<u32>,
    topology: Option<TopologyGeometry>,
    leaves: Vec<Vec<u32>>,
    removed: Vec<u32>,
    lod: Arc<SharedLod>,
}

#[derive(Clone, Debug)]
pub struct SurfaceSet {
    level: usize,
    ids: ObjectIds,
    geometry: MeshGeometry,
    objects: Vec<SurfaceStatistics>,
    intensities: IntensityTable,
    sources: Vec<u32>,
    topology: Option<TopologyGeometry>,
    leaves: Vec<Vec<u32>>,
    removed: Vec<u32>,
    lod: Arc<SharedLod>,
    labels: Option<Arc<VoxelLabels>>,
}

impl SurfaceSet {
    pub fn new(
        level: usize,
        ids: ObjectIds,
        mesh: Mesh,
        objects: Vec<SurfaceStatistics>,
        intensities: IntensityTable,
    ) -> Self {
        let geometry = MeshGeometry::resident(PackedMesh::new(mesh));
        Self::from_parts(
            level,
            SurfaceParts {
                ids,
                geometry,
                objects,
                intensities,
                sources: Vec::new(),
                topology: None,
                leaves: Vec::new(),
                removed: Vec::new(),
                lod: Arc::new(SharedLod::new()),
            },
        )
    }

    pub fn paged(
        level: usize,
        ids: ObjectIds,
        store: &Arc<SpillStore>,
        mesh: Mesh,
        objects: Vec<SurfaceStatistics>,
        intensities: IntensityTable,
    ) -> Result<Self, grana_geometry::Error> {
        let geometry = MeshGeometry::paged(store, PackedMesh::new(mesh))?;
        Ok(Self::from_parts(
            level,
            SurfaceParts {
                ids,
                geometry,
                objects,
                intensities,
                sources: Vec::new(),
                topology: None,
                leaves: Vec::new(),
                removed: Vec::new(),
                lod: Arc::new(SharedLod::new()),
            },
        ))
    }

    pub fn from_geometry(
        level: usize,
        ids: ObjectIds,
        geometry: MeshGeometry,
        objects: Vec<SurfaceStatistics>,
        intensities: IntensityTable,
    ) -> Result<Option<Self>, grana_geometry::Error> {
        if !agrees(geometry.probe(), &ids, &objects, &intensities) {
            return Ok(None);
        }
        Ok(Some(Self::from_parts(
            level,
            SurfaceParts {
                ids,
                geometry,
                objects,
                intensities,
                sources: Vec::new(),
                topology: None,
                leaves: Vec::new(),
                removed: Vec::new(),
                lod: Arc::new(SharedLod::new()),
            },
        )))
    }

    fn from_parts(level: usize, parts: SurfaceParts) -> Self {
        let SurfaceParts {
            ids,
            geometry,
            objects,
            intensities,
            sources,
            topology,
            leaves,
            removed,
            lod,
        } = parts;
        assert!(
            agrees(geometry.probe(), &ids, &objects, &intensities),
            "every packed surface names an object"
        );
        assert!(
            sources.is_empty() || sources.len() == objects.len(),
            "a sourced surface set names the source label of every surface or of none"
        );
        assert!(
            leaves.is_empty() || leaves.len() == objects.len(),
            "a cut surface names the basins of its set or of none of it"
        );
        Self {
            level,
            ids,
            geometry,
            objects,
            intensities,
            sources,
            topology,
            leaves,
            removed,
            lod,
            labels: None,
        }
    }

    fn carry_labels(mut self, labels: Option<Arc<VoxelLabels>>) -> Self {
        self.labels = labels;
        self
    }

    pub fn with_label_map(mut self, labels: Arc<VoxelLabels>) -> Self {
        assert_eq!(
            labels.slots() as usize,
            self.objects.len(),
            "a source label map names every surface slot"
        );
        self.labels = Some(labels);
        self
    }

    pub fn label_map(&self) -> Option<&Arc<VoxelLabels>> {
        self.labels.as_ref()
    }

    pub fn reidentified(&self, ids: ObjectIds) -> Self {
        assert_eq!(
            ids.len(),
            self.objects.len(),
            "a reidentified surface set names every surface"
        );
        Self::from_parts(
            self.level,
            SurfaceParts {
                ids,
                geometry: self.geometry.clone(),
                objects: self.objects.clone(),
                intensities: self.intensities.clone(),
                sources: self.sources.clone(),
                topology: self.topology.clone(),
                leaves: self.leaves.clone(),
                removed: self.removed.clone(),
                lod: Arc::clone(&self.lod),
            },
        )
        .carry_labels(self.labels.clone())
    }

    pub fn scaled(&self, stretch: Stretch) -> Result<Self, grana_geometry::Error> {
        let geometry = self.geometry.scaled(stretch)?;
        let objects = match stretch.is_uniform() {
            true => self
                .objects
                .iter()
                .map(|object| object.scaled(stretch))
                .collect(),
            false => self.remeasured(stretch)?,
        };
        let topology = match self.topology.as_ref() {
            Some(topology) => Some(topology.scaled(stretch)?),
            None => None,
        };
        Ok(Self::from_parts(
            self.level,
            SurfaceParts {
                ids: self.ids.clone(),
                geometry,
                objects,
                intensities: self.intensities.clone(),
                sources: self.sources.clone(),
                topology,
                leaves: self.leaves.clone(),
                removed: self.removed.clone(),
                lod: Arc::new(SharedLod::new()),
            },
        )
        .carry_labels(self.labels.clone()))
    }

    pub fn rebased(&self, reframe: &Reframe<'_>) -> Result<Self, grana_geometry::Error> {
        let geometry = self.geometry.rebased(reframe)?;
        let objects = self
            .objects
            .iter()
            .map(|object| object.rebased(reframe))
            .collect();
        let topology = match self.topology.as_ref() {
            Some(topology) => Some(topology.rebased(reframe)?),
            None => None,
        };
        Ok(Self::from_parts(
            self.level,
            SurfaceParts {
                ids: self.ids.clone(),
                geometry,
                objects,
                intensities: self.intensities.clone(),
                sources: self.sources.clone(),
                topology,
                leaves: self.leaves.clone(),
                removed: self.removed.clone(),
                lod: Arc::new(SharedLod::new()),
            },
        ))
    }

    fn remeasured(
        &self,
        stretch: Stretch,
    ) -> Result<Vec<SurfaceStatistics>, grana_geometry::Error> {
        self.objects
            .iter()
            .enumerate()
            .map(|(object, held)| {
                let data = self.geometry.measure_group(object)?;
                let positions = data
                    .positions
                    .iter()
                    .map(|position| stretch.dot(*position))
                    .collect::<Vec<_>>();
                Ok(SurfaceStatistics::new(
                    Occupancy::new(
                        held.voxel_count(),
                        held.volume() * f64::from(stretch.volume()),
                    ),
                    SurfaceMeasure::new(
                        grana_geometry::surface_area(&positions, &data.triangles),
                        grana_geometry::enclosed_volume(&positions, &data.triangles),
                    ),
                    stretch.dot(held.centroid()),
                    held.bounds().scaled(stretch),
                    SurfaceShape::of(&positions, &data.triangles),
                    held.truncation(),
                ))
            })
            .collect()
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

    pub fn with_topology(mut self, topology: TopologyGeometry) -> Self {
        let probe = topology.probe();
        assert!(
            probe.level() == self.level,
            "a surface topology describes the level of its set"
        );
        assert!(
            self.leaves.is_empty() || self.leaves.len() == self.objects.len(),
            "a surface topology names the basins of its set or of none of it"
        );
        assert!(
            self.leaves
                .iter()
                .flatten()
                .all(|basin| (*basin as usize) < probe.basins()),
            "a cut surface names the watershed basins of its topology"
        );
        assert!(
            self.removed
                .iter()
                .all(|basin| (*basin as usize) < probe.basins()),
            "a removed surface names the watershed basins of its topology"
        );
        self.topology = Some(topology);
        self
    }

    pub fn without_topology(mut self) -> Self {
        self.topology = None;
        self.leaves.clear();
        self.removed.clear();
        self
    }

    pub fn topology(&self) -> Option<&TopologyGeometry> {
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

    pub fn write_geometry_blob(&self, writer: &mut Encoder<'_>) {
        self.geometry.write_blob(writer);
    }

    pub fn write_topology_blob(&self, writer: &mut Encoder<'_>) {
        match &self.topology {
            Some(topology) => topology.write_blob(writer),
            None => writer.fail("the surface topology is present"),
        }
    }

    pub fn triangles(&self) -> usize {
        self.geometry.probe().triangles
    }

    pub fn lod_revision(&self) -> u64 {
        self.lod.revision()
    }

    pub fn adaptive_mesh(&self, view: Option<LodView>) -> Result<LodMesh, grana_geometry::Error> {
        let base = self.geometry.load()?;
        if worth(&base) && self.lod.begin() {
            let source = Arc::clone(&base);
            let lod = Arc::downgrade(&self.lod);
            let submitted = grana_base::exec::Executor::lane(grana_base::exec::Role::Compute)
                .submit_with(grana_base::exec::Priority::Background, move |cancel| {
                    let mut guard = BuildGuard {
                        lod: Weak::clone(&lod),
                        committed: false,
                    };
                    if cancel.cancelled() {
                        return;
                    }
                    match ClusterLod::build(&source) {
                        Ok(built) => {
                            let built = built.clustered().then_some(built);
                            if !cancel.cancelled()
                                && let Some(shared) = lod.upgrade()
                            {
                                shared.set(built);
                                guard.committed = true;
                            }
                        }
                        Err(error) => {
                            if let Some(shared) = lod.upgrade() {
                                shared.fail(error.to_string());
                                guard.committed = true;
                            }
                        }
                    }
                });
            match submitted {
                Ok(job) => self.lod.watch(job),
                Err(fault) => self.lod.fail(fault.to_string()),
            }
        }
        Ok(match view {
            Some(view) => self.lod.mesh(&base, view),
            None => LodMesh::base(base),
        })
    }

    pub fn bytes(&self) -> Result<u64, grana_store::Error> {
        let topology = self
            .topology
            .as_ref()
            .map_or(Ok(0), |topology| topology.bytes())?;
        Ok(self.geometry.bytes()?
            + self.lod.bytes()
            + topology
            + (self.ids.len() * size_of::<ObjectId>()) as u64
            + (self.objects.len() * size_of::<SurfaceStatistics>()) as u64
            + self.intensities.bytes()
            + self.labels.as_ref().map_or(0, |labels| labels.bytes()))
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

    pub fn sources(&self) -> &[u32] {
        &self.sources
    }

    pub fn source(&self, object: usize) -> Option<u32> {
        self.sources.get(object).copied()
    }

    pub fn with_sources(mut self, sources: Vec<u32>) -> Self {
        assert!(
            sources.is_empty() || sources.len() == self.objects.len(),
            "a sourced surface set names the source label of every surface or of none"
        );
        self.sources = sources;
        self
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
        let Some(geometry) = self.geometry.without(object)? else {
            return Ok(None);
        };
        let Some(ids) = self.ids.without(object) else {
            return Ok(None);
        };
        let mut objects = self.objects.clone();
        objects.remove(object);
        let intensities = self.intensities.without(object);
        let mut sources = self.sources.clone();
        if !sources.is_empty() {
            sources.remove(object);
        }
        let mut removed = self.removed.clone();
        let mut leaves = self.leaves.clone();
        if let Some(mut pruned) = (object < leaves.len()).then(|| leaves.remove(object)) {
            removed.append(&mut pruned);
            removed.sort_unstable();
            removed.dedup();
        }
        let keep: Vec<bool> = (0..self.objects.len()).map(|slot| slot != object).collect();
        Ok(Some(
            Self::from_parts(
                self.level,
                SurfaceParts {
                    ids,
                    geometry,
                    objects,
                    intensities,
                    sources,
                    topology: self.topology.clone(),
                    leaves,
                    removed,
                    lod: Arc::new(SharedLod::new()),
                },
            )
            .carry_labels(
                self.labels
                    .as_ref()
                    .map(|labels| Arc::new(labels.retain(&keep))),
            ),
        ))
    }

    pub fn retain(&self, keep: &[bool]) -> Result<Self, grana_geometry::Error> {
        assert_eq!(
            keep.len(),
            self.objects.len(),
            "the kept objects cover every surface"
        );
        let probe = self.geometry.probe();
        assert_eq!(
            probe.objects,
            self.objects.len(),
            "surface geometry probes every surface"
        );
        let geometry = self.geometry.retain(keep)?;
        let carries = self.leaves.len() == self.objects.len();
        let kept_count = keep.iter().filter(|kept| **kept).count();
        let mut objects = Vec::with_capacity(kept_count);
        let mut leaves = Vec::with_capacity(kept_count);
        let mut sources = Vec::with_capacity(kept_count);
        let mut removed = self.removed.clone();
        for (object, kept) in keep.iter().enumerate() {
            if *kept {
                objects.push(self.objects[object]);
                if !self.sources.is_empty() {
                    sources.push(self.sources[object]);
                }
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
        Ok(Self::from_parts(
            self.level,
            SurfaceParts {
                ids: self.ids.retained(keep),
                geometry,
                objects,
                intensities: self.intensities.retain(keep),
                sources,
                topology: self.topology.clone(),
                leaves,
                removed,
                lod: Arc::new(SharedLod::new()),
            },
        )
        .carry_labels(
            self.labels
                .as_ref()
                .map(|labels| Arc::new(labels.retain(keep))),
        ))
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
                (
                    *object,
                    replacement.map(|replacement| &replacement.geometry),
                )
            })
            .collect::<Vec<_>>();
        let geometry = self.geometry.edited(&replacements)?;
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
        let mut sources = Vec::with_capacity(objects.capacity());
        let mut values = Vec::with_capacity(objects.capacity() * channels);
        for object in 0..self.objects.len() {
            if dropped.contains(&object) {
                continue;
            }
            if !self.sources.is_empty() {
                sources.push(self.sources[object]);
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
        let mut removed = Vec::new();
        if cuttable {
            removed = self.removed.clone();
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
        Ok(Some(Self::from_parts(
            self.level,
            SurfaceParts {
                ids: self.ids.retained(&kept),
                geometry,
                objects,
                intensities,
                sources,
                topology,
                leaves,
                removed,
                lod: Arc::new(SharedLod::new()),
            },
        )))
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
        let sources = if !self.sources.is_empty() && !other.sources.is_empty() {
            let mut held = self.sources.clone();
            held.extend_from_slice(&other.sources);
            held
        } else {
            Vec::new()
        };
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
                left.merge(right)?.map(|merged| {
                    (
                        merged,
                        u32::try_from(left.probe().basins()).expect(
                            "a surface topology holds fewer basins than the empty sentinel",
                        ),
                    )
                })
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
        Ok(Self::from_parts(
            self.level,
            SurfaceParts {
                ids,
                geometry,
                objects,
                intensities,
                sources,
                topology,
                leaves,
                removed,
                lod: Arc::new(SharedLod::new()),
            },
        ))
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
            && self.sources == other.sources
            && self.leaves == other.leaves
            && self.removed == other.removed
            && self.labels == other.labels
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
