mod branch;
mod edit;
pub(crate) mod tree;

use std::sync::Arc;

use crate::{IntensityTable, ObjectId, ObjectIds};
use glam::Vec3;
use grana_base::codec::Encoder;
use grana_base::fault::Fault;
use grana_core::Stretch;
use grana_geometry::{Bounds, Mesh, MeshGeometry, MeshProbe, MeshVertex, PackedMesh, Reframe};
use grana_store::SpillStore;

pub use branch::{FilamentBranches, SkeletonBranch};
pub use edit::{FilamentEdit, FilamentEditKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilamentTopology {
    branches: u32,
    terminals: u32,
    junctions: u32,
    nodes: u32,
}

impl FilamentTopology {
    pub fn new(branches: u32, terminals: u32, junctions: u32, nodes: u32) -> Self {
        assert!(branches > 0, "a filament holds at least one branch");
        assert!(
            terminals <= 2 * branches && junctions < branches,
            "a filament counts its terminals and junctions"
        );
        assert!(nodes > 0, "a filament holds at least one node");
        Self {
            branches,
            terminals,
            junctions,
            nodes,
        }
    }

    pub fn branches(self) -> u32 {
        self.branches
    }

    pub fn terminals(self) -> u32 {
        self.terminals
    }

    pub fn junctions(self) -> u32 {
        self.junctions
    }

    pub fn nodes(self) -> u32 {
        self.nodes
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skeleton {
    nodes: Vec<[f32; 4]>,
    edges: Vec<[u32; 2]>,
}

impl Skeleton {
    pub fn new(nodes: Vec<[f32; 4]>, edges: Vec<[u32; 2]>) -> Self {
        assert!(
            nodes
                .iter()
                .all(|node| node.iter().all(|value| value.is_finite())),
            "a skeleton node lies at a finite position with a finite radius"
        );
        assert!(
            nodes.iter().all(|node| node[3] > 0.0),
            "a skeleton node carries a positive radius"
        );
        assert!(
            edges.iter().all(|edge| {
                edge[0] != edge[1]
                    && (edge[0] as usize) < nodes.len()
                    && (edge[1] as usize) < nodes.len()
            }),
            "a skeleton edge joins two nodes it holds"
        );
        Self { nodes, edges }
    }

    pub fn nodes(&self) -> &[[f32; 4]] {
        &self.nodes
    }

    pub fn edges(&self) -> &[[u32; 2]] {
        &self.edges
    }

    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        let determinant = f64::from(stretch.volume());
        let mut spread = vec![[0.0f64; 2]; self.nodes.len()];
        for edge in &self.edges {
            let first = self.nodes[edge[0] as usize];
            let second = self.nodes[edge[1] as usize];
            let delta = [
                second[0] - first[0],
                second[1] - first[1],
                second[2] - first[2],
            ];
            let reach = f64::from(Vec3::from(delta).length());
            if !(reach.is_finite() && reach > 0.0) {
                continue;
            }
            let factor = transverse(stretch, delta, reach);
            for node in edge {
                let held = &mut spread[*node as usize];
                held[0] += reach * factor;
                held[1] += reach;
            }
        }
        let nodes = self
            .nodes
            .iter()
            .zip(&spread)
            .map(|(node, spread)| {
                let position = stretch.dot([node[0], node[1], node[2]]);
                let factor = match spread[1] > 0.0 {
                    true => spread[0] / spread[1],
                    false => determinant.cbrt(),
                };
                [
                    position[0],
                    position[1],
                    position[2],
                    (f64::from(node[3]) * factor) as f32,
                ]
            })
            .collect();
        Self {
            nodes,
            edges: self.edges.clone(),
        }
    }

    pub fn rebased(&self, reframe: &Reframe<'_>) -> Self {
        Self {
            nodes: self
                .nodes
                .iter()
                .map(|node| {
                    let position = reframe.point([node[0], node[1], node[2]]);
                    [position[0], position[1], position[2], node[3]]
                })
                .collect(),
            edges: self.edges.clone(),
        }
    }

    pub fn measures(&self) -> SkeletonMeasures {
        let mut length = 0.0f64;
        let mut weighted = 0.0f64;
        for edge in &self.edges {
            let first = self.nodes[edge[0] as usize];
            let second = self.nodes[edge[1] as usize];
            let delta = Vec3::new(
                second[0] - first[0],
                second[1] - first[1],
                second[2] - first[2],
            );
            let reach = delta.length();
            if !(reach.is_finite() && reach > 0.0) {
                continue;
            }
            let radius = f64::from(0.5 * (first[3] + second[3]));
            length += f64::from(reach);
            weighted += f64::from(reach) * 2.0 * radius;
        }
        SkeletonMeasures {
            length,
            diameter: weighted / length,
        }
    }
}

fn transverse(stretch: Stretch, delta: [f32; 3], reach: f64) -> f64 {
    let across = delta
        .iter()
        .zip(stretch.axes())
        .map(|(value, factor)| {
            let normalized = f64::from(*value) / f64::from(factor);
            normalized * normalized
        })
        .sum::<f64>()
        .sqrt()
        / reach;
    (f64::from(stretch.volume()) * across).sqrt()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkeletonMeasures {
    length: f64,
    diameter: f64,
}

impl SkeletonMeasures {
    pub fn length(self) -> f64 {
        self.length
    }

    pub fn diameter(self) -> f64 {
        self.diameter
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilamentStatistics {
    length: f64,
    diameter: f64,
    volume: f64,
    topology: FilamentTopology,
    centroid: [f32; 3],
    bounds: Bounds,
}

impl FilamentStatistics {
    pub fn new(
        length: f64,
        diameter: f64,
        volume: f64,
        topology: FilamentTopology,
        centroid: [f32; 3],
        bounds: Bounds,
    ) -> Self {
        assert!(
            length.is_finite() && length > 0.0,
            "a filament length is a positive length"
        );
        assert!(
            diameter.is_finite() && diameter > 0.0,
            "a filament diameter is a positive length"
        );
        assert!(
            volume.is_finite() && volume > 0.0,
            "a filament volume is a positive volume"
        );
        assert!(
            centroid.iter().all(|value| value.is_finite()),
            "a filament centroid must be finite"
        );
        Self {
            length,
            diameter,
            volume,
            topology,
            centroid,
            bounds,
        }
    }

    pub fn length(self) -> f64 {
        self.length
    }

    pub fn diameter(self) -> f64 {
        self.diameter
    }

    pub fn volume(self) -> f64 {
        self.volume
    }

    pub fn topology(self) -> FilamentTopology {
        self.topology
    }

    pub fn branches(self) -> u32 {
        self.topology.branches()
    }

    pub fn terminals(self) -> u32 {
        self.topology.terminals()
    }

    pub fn junctions(self) -> u32 {
        self.topology.junctions()
    }

    pub fn nodes(self) -> u32 {
        self.topology.nodes()
    }

    pub fn centroid(self) -> [f32; 3] {
        self.centroid
    }

    pub fn bounds(self) -> Bounds {
        self.bounds
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        assert!(
            stretch.is_uniform(),
            "a filament without a centreline only follows a uniform voxel size"
        );
        let factor = stretch.x();
        let scale = f64::from(factor);
        Self::new(
            self.length * scale,
            self.diameter * scale,
            self.volume * scale * scale * scale,
            self.topology,
            stretch.dot(self.centroid),
            self.bounds.scaled(stretch),
        )
    }

    pub fn remeasured(self, stretch: Stretch, measures: SkeletonMeasures) -> Self {
        Self::new(
            measures.length(),
            measures.diameter(),
            self.volume * f64::from(stretch.volume()),
            self.topology,
            stretch.dot(self.centroid),
            self.bounds.scaled(stretch),
        )
    }

    pub fn rebased(self, reframe: &Reframe<'_>) -> Self {
        Self::new(
            self.length,
            self.diameter,
            self.volume,
            self.topology,
            reframe.point(self.centroid),
            reframe.bounds(self.bounds),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FilamentSet {
    level: usize,
    ids: ObjectIds,
    geometry: MeshGeometry,
    objects: Vec<FilamentStatistics>,
    skeletons: Vec<Skeleton>,
    sources: Vec<u32>,
    intensities: IntensityTable,
}

impl FilamentSet {
    pub fn new(
        level: usize,
        ids: ObjectIds,
        mesh: Mesh,
        objects: Vec<FilamentStatistics>,
        skeletons: Vec<Skeleton>,
        intensities: IntensityTable,
    ) -> Self {
        let geometry = MeshGeometry::resident(PackedMesh::new(mesh));
        Self::from_parts(level, ids, geometry, objects, skeletons, intensities)
    }

    pub fn paged(
        level: usize,
        ids: ObjectIds,
        store: &Arc<SpillStore>,
        mesh: Mesh,
        objects: Vec<FilamentStatistics>,
        skeletons: Vec<Skeleton>,
        intensities: IntensityTable,
    ) -> Result<Self, grana_geometry::Error> {
        let geometry = MeshGeometry::paged(store, PackedMesh::new(mesh))?;
        Ok(Self::from_parts(
            level,
            ids,
            geometry,
            objects,
            skeletons,
            intensities,
        ))
    }

    pub fn from_geometry(
        level: usize,
        ids: ObjectIds,
        geometry: MeshGeometry,
        objects: Vec<FilamentStatistics>,
        skeletons: Vec<Skeleton>,
        intensities: IntensityTable,
    ) -> Result<Option<Self>, grana_geometry::Error> {
        if !agrees(geometry.probe(), &ids, &objects, &skeletons, &intensities) {
            return Ok(None);
        }
        Ok(Some(Self::from_parts(
            level,
            ids,
            geometry,
            objects,
            skeletons,
            intensities,
        )))
    }

    fn from_parts(
        level: usize,
        ids: ObjectIds,
        geometry: MeshGeometry,
        objects: Vec<FilamentStatistics>,
        skeletons: Vec<Skeleton>,
        intensities: IntensityTable,
    ) -> Self {
        Self::from_parts_sourced(
            level,
            ids,
            geometry,
            objects,
            skeletons,
            Vec::new(),
            intensities,
        )
    }

    fn from_parts_sourced(
        level: usize,
        ids: ObjectIds,
        geometry: MeshGeometry,
        objects: Vec<FilamentStatistics>,
        skeletons: Vec<Skeleton>,
        sources: Vec<u32>,
        intensities: IntensityTable,
    ) -> Self {
        assert!(
            agrees(geometry.probe(), &ids, &objects, &skeletons, &intensities),
            "every packed filament names an object"
        );
        assert!(
            sources.is_empty() || sources.len() == objects.len(),
            "a sourced filament set names the source label of every filament or of none"
        );
        Self {
            level,
            ids,
            geometry,
            objects,
            skeletons,
            sources,
            intensities,
        }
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
            "a sourced filament set names the source label of every filament or of none"
        );
        self.sources = sources;
        self
    }

    pub fn level(&self) -> usize {
        self.level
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

    pub fn geometry(&self) -> Result<Arc<PackedMesh>, grana_geometry::Error> {
        self.geometry.load()
    }

    pub fn write_geometry_blob(&self, writer: &mut Encoder<'_>) {
        self.geometry.write_blob(writer);
    }

    pub fn reidentified(&self, ids: ObjectIds) -> Self {
        assert_eq!(
            ids.len(),
            self.objects.len(),
            "a reidentified filament set names every filament"
        );
        Self::from_parts_sourced(
            self.level,
            ids,
            self.geometry.clone(),
            self.objects.clone(),
            self.skeletons.clone(),
            self.sources.clone(),
            self.intensities.clone(),
        )
    }

    pub fn scaled(&self, stretch: Stretch) -> Result<Self, Fault> {
        let geometry = self
            .geometry
            .scaled(stretch)
            .map_err(|error| Fault::external(error.to_string()))?;
        let mut objects = Vec::with_capacity(self.objects.len());
        let skeletons = self
            .skeletons
            .iter()
            .map(|skeleton| skeleton.scaled(stretch))
            .collect::<Vec<_>>();
        for (object, skeleton) in self.objects.iter().zip(&skeletons) {
            let remeasured = match skeleton.is_empty() {
                false => object.remeasured(stretch, skeleton.measures()),
                true if stretch.is_uniform() => object.scaled(stretch),
                true => {
                    return Err(Fault::FilamentRescale);
                }
            };
            objects.push(remeasured);
        }
        Ok(Self::from_parts_sourced(
            self.level,
            self.ids.clone(),
            geometry,
            objects,
            skeletons,
            self.sources.clone(),
            self.intensities.clone(),
        ))
    }

    pub fn skeletons(&self) -> &[Skeleton] {
        &self.skeletons
    }

    pub fn rebased(&self, reframe: &Reframe<'_>) -> Result<Self, grana_geometry::Error> {
        let geometry = self.geometry.rebased(reframe)?;
        let objects = self
            .objects
            .iter()
            .map(|object| object.rebased(reframe))
            .collect();
        let skeletons = self
            .skeletons
            .iter()
            .map(|skeleton| skeleton.rebased(reframe))
            .collect();
        Ok(Self::from_parts_sourced(
            self.level,
            self.ids.clone(),
            geometry,
            objects,
            skeletons,
            self.sources.clone(),
            self.intensities.clone(),
        ))
    }

    pub fn replace_object(
        &self,
        object: usize,
        skeleton: Skeleton,
        statistics: FilamentStatistics,
        vertices: Vec<MeshVertex>,
        indices: Vec<u32>,
    ) -> Result<Self, grana_geometry::Error> {
        assert!(
            object < self.objects.len(),
            "a replaced filament names an object of its set"
        );
        let replacement = MeshGeometry::resident(PackedMesh::new(Mesh::new(vertices, indices)));
        let geometry = self.geometry.edited(&[(object, Some(&replacement))])?;
        let mut objects = self.objects.clone();
        objects[object] = statistics;
        let mut skeletons = self.skeletons.clone();
        skeletons[object] = skeleton;
        let replaced = Self::from_geometry(
            self.level,
            self.ids.clone(),
            geometry,
            objects,
            skeletons,
            self.intensities.clone(),
        )?
        .expect("the replaced geometry names the same filament objects");
        Ok(replaced.with_sources(self.sources.clone()))
    }

    pub fn with_appended(
        &self,
        skeleton: Skeleton,
        statistics: FilamentStatistics,
        vertices: Vec<MeshVertex>,
        indices: Vec<u32>,
    ) -> Result<Self, grana_geometry::Error> {
        let replacement = MeshGeometry::resident(PackedMesh::new(Mesh::new(vertices, indices)));
        let geometry = self.geometry.merge(&replacement)?;
        let mut objects = self.objects.clone();
        objects.push(statistics);
        let mut skeletons = self.skeletons.clone();
        skeletons.push(skeleton);
        let mut ids = self.ids.to_vec();
        ids.push(self.ids.next());
        let ids = ObjectIds::new(ids);
        let channels = self.intensities.channels();
        let mut values = self.intensities.values().to_vec();
        values.extend(std::iter::repeat_n(None, channels));
        let intensities = IntensityTable::new(channels, values);
        let mut sources = self.sources.clone();
        if !sources.is_empty() {
            sources.push(0);
        }
        let appended =
            Self::from_geometry(self.level, ids, geometry, objects, skeletons, intensities)?
                .expect("the appended geometry names the drawn filament");
        Ok(appended.with_sources(sources))
    }

    pub fn bytes(&self) -> Result<u64, grana_store::Error> {
        self.geometry.bytes()
    }

    pub fn objects(&self) -> &[FilamentStatistics] {
        &self.objects
    }

    pub fn intensities(&self) -> &IntensityTable {
        &self.intensities
    }

    pub fn object(&self, index: usize) -> Option<FilamentStatistics> {
        self.objects.get(index).copied()
    }

    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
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
        let mut skeletons = self.skeletons.clone();
        skeletons.remove(object);
        let mut sources = self.sources.clone();
        if !sources.is_empty() {
            sources.remove(object);
        }
        Ok(Self::from_geometry(
            self.level,
            ids,
            geometry,
            objects,
            skeletons,
            self.intensities.without(object),
        )?
        .map(|held| held.with_sources(sources)))
    }

    pub fn retain(&self, keep: &[bool]) -> Result<Self, grana_geometry::Error> {
        assert_eq!(
            keep.len(),
            self.objects.len(),
            "the kept objects cover every filament"
        );
        let geometry = self.geometry.retain(keep)?;
        let mut objects = Vec::with_capacity(keep.iter().filter(|kept| **kept).count());
        let mut skeletons = Vec::with_capacity(objects.capacity());
        let mut sources = Vec::with_capacity(objects.capacity());
        for (object, kept) in keep.iter().enumerate() {
            if *kept {
                objects.push(self.objects[object]);
                skeletons.push(self.skeletons[object].clone());
                if !self.sources.is_empty() {
                    sources.push(self.sources[object]);
                }
            }
        }
        Ok(Self::from_parts_sourced(
            self.level,
            self.ids.retained(keep),
            geometry,
            objects,
            skeletons,
            sources,
            self.intensities.retain(keep),
        ))
    }

    pub fn merge(&self, other: &Self) -> Result<Self, grana_geometry::Error> {
        assert_eq!(
            self.level, other.level,
            "a merged filament set holds one resolution level"
        );
        let ids = self
            .ids
            .appended(&other.ids)
            .expect("two merged filament sets name disjoint objects");
        let geometry = self.geometry.merge(&other.geometry)?;
        let mut objects = self.objects.clone();
        objects.extend_from_slice(&other.objects);
        let mut skeletons = self.skeletons.clone();
        skeletons.extend_from_slice(&other.skeletons);
        let intensities = self.intensities.merge(&other.intensities);
        let sources = if !self.sources.is_empty() && !other.sources.is_empty() {
            let mut held = self.sources.clone();
            held.extend_from_slice(&other.sources);
            held
        } else {
            Vec::new()
        };
        Ok(Self::from_parts_sourced(
            self.level,
            ids,
            geometry,
            objects,
            skeletons,
            sources,
            intensities,
        ))
    }
}

fn agrees(
    probe: &MeshProbe,
    ids: &ObjectIds,
    objects: &[FilamentStatistics],
    skeletons: &[Skeleton],
    intensities: &IntensityTable,
) -> bool {
    probe.objects == objects.len()
        && (probe.objects == 0) == objects.is_empty()
        && skeletons.len() == objects.len()
        && intensities.objects() == objects.len()
        && ids.len() == objects.len()
}
