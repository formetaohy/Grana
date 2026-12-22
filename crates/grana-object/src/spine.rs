use std::sync::Arc;

use glam::Vec3;
use grana_base::codec::Encoder;
use grana_base::fault::Fault;
use grana_core::Stretch;
use grana_geometry::{Bounds, Mesh, MeshGeometry, MeshProbe, MeshVertex, PackedMesh, Reframe};

use crate::skeleton::SpineKind;
use crate::{IntensityTable, ObjectAnchor, ObjectId, ObjectIds};

const EPSILON: f32 = 1.0e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpineEditKind {
    Add,
    Remove,
    Classify,
}

impl SpineEditKind {
    pub fn index(self) -> usize {
        match self {
            Self::Add => 0,
            Self::Remove => 1,
            Self::Classify => 2,
        }
    }

    pub fn verb(self) -> &'static str {
        match self {
            Self::Add => "addition",
            Self::Remove => "removal",
            Self::Classify => "classification",
        }
    }

    pub fn parse(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Add),
            1 => Some(Self::Remove),
            2 => Some(Self::Classify),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpineEdit {
    frame: u32,
    kind: SpineEditKind,
    anchor: Option<ObjectAnchor>,
    base: Option<[f32; 3]>,
    tip: Option<[f32; 3]>,
    neck_diameter: Option<f32>,
    head_diameter: Option<f32>,
    class: Option<SpineKind>,
}

impl SpineEdit {
    pub fn add(
        frame: u32,
        base: [f32; 3],
        tip: [f32; 3],
        neck_diameter: f32,
        head_diameter: f32,
    ) -> Self {
        Self::new(
            frame,
            SpineEditKind::Add,
            None,
            Some(base),
            Some(tip),
            Some(neck_diameter),
            Some(head_diameter),
            None,
        )
        .expect("a spine addition names finite points and positive diameters")
    }

    pub fn remove(frame: u32, anchor: ObjectAnchor) -> Self {
        Self::new(
            frame,
            SpineEditKind::Remove,
            Some(anchor),
            None,
            None,
            None,
            None,
            None,
        )
        .expect("a spine removal names an anchor")
    }

    pub fn classify(frame: u32, anchor: ObjectAnchor, class: SpineKind) -> Self {
        Self::new(
            frame,
            SpineEditKind::Classify,
            Some(anchor),
            None,
            None,
            None,
            None,
            Some(class),
        )
        .expect("a spine classification names an anchor and a class")
    }

    #[allow(clippy::too_many_arguments)]
    pub fn restored(
        frame: u32,
        kind: SpineEditKind,
        anchor: Option<ObjectAnchor>,
        base: Option<[f32; 3]>,
        tip: Option<[f32; 3]>,
        neck_diameter: Option<f32>,
        head_diameter: Option<f32>,
        class: Option<SpineKind>,
    ) -> Result<Self, Fault> {
        Self::new(
            frame,
            kind,
            anchor,
            base,
            tip,
            neck_diameter,
            head_diameter,
            class,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        frame: u32,
        kind: SpineEditKind,
        anchor: Option<ObjectAnchor>,
        base: Option<[f32; 3]>,
        tip: Option<[f32; 3]>,
        neck_diameter: Option<f32>,
        head_diameter: Option<f32>,
        class: Option<SpineKind>,
    ) -> Result<Self, Fault> {
        let value = || Fault::SpineEditValue {
            verb: kind.verb().to_string(),
        };
        match kind {
            SpineEditKind::Add => {
                let (Some(base), Some(tip), Some(neck), Some(head)) =
                    (base, tip, neck_diameter, head_diameter)
                else {
                    return Err(value());
                };
                let finite = base.iter().chain(&tip).all(|value| value.is_finite());
                let positive = neck.is_finite() && neck > 0.0 && head.is_finite() && head > 0.0;
                let distinct = Vec3::from(base).distance(Vec3::from(tip)) > EPSILON;
                if anchor.is_some() || class.is_some() || !finite || !positive || !distinct {
                    return Err(value());
                }
            }
            SpineEditKind::Remove => {
                if anchor.is_none()
                    || base.is_some()
                    || tip.is_some()
                    || neck_diameter.is_some()
                    || head_diameter.is_some()
                    || class.is_some()
                {
                    return Err(value());
                }
            }
            SpineEditKind::Classify => {
                if anchor.is_none()
                    || class.is_none()
                    || base.is_some()
                    || tip.is_some()
                    || neck_diameter.is_some()
                    || head_diameter.is_some()
                {
                    return Err(value());
                }
            }
        }
        Ok(Self {
            frame,
            kind,
            anchor,
            base,
            tip,
            neck_diameter,
            head_diameter,
            class,
        })
    }

    pub fn frame(&self) -> u32 {
        self.frame
    }

    pub fn kind(&self) -> SpineEditKind {
        self.kind
    }

    pub fn anchor(&self) -> Option<ObjectAnchor> {
        self.anchor
    }

    pub fn base(&self) -> Option<[f32; 3]> {
        self.base
    }

    pub fn tip(&self) -> Option<[f32; 3]> {
        self.tip
    }

    pub fn neck_diameter(&self) -> Option<f32> {
        self.neck_diameter
    }

    pub fn head_diameter(&self) -> Option<f32> {
        self.head_diameter
    }

    pub fn class(&self) -> Option<SpineKind> {
        self.class
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpineStatistics {
    kind: SpineKind,
    length: f64,
    head_diameter: f32,
    neck_diameter: f32,
    centroid: [f32; 3],
    bounds: Bounds,
}

impl SpineStatistics {
    pub fn new(
        kind: SpineKind,
        length: f64,
        head_diameter: f32,
        neck_diameter: f32,
        centroid: [f32; 3],
        bounds: Bounds,
    ) -> Self {
        assert!(
            length.is_finite() && length > 0.0,
            "a spine length is a positive length"
        );
        assert!(
            head_diameter.is_finite() && head_diameter > 0.0,
            "a spine head diameter is a positive length"
        );
        assert!(
            neck_diameter.is_finite() && neck_diameter > 0.0,
            "a spine neck diameter is a positive length"
        );
        assert!(
            centroid.iter().all(|value| value.is_finite()),
            "a spine centroid is finite"
        );
        Self {
            kind,
            length,
            head_diameter,
            neck_diameter,
            centroid,
            bounds,
        }
    }

    pub fn kind(self) -> SpineKind {
        self.kind
    }

    pub fn length(self) -> f64 {
        self.length
    }

    pub fn head_diameter(self) -> f32 {
        self.head_diameter
    }

    pub fn neck_diameter(self) -> f32 {
        self.neck_diameter
    }

    pub fn centroid(self) -> [f32; 3] {
        self.centroid
    }

    pub fn bounds(self) -> Bounds {
        self.bounds
    }

    pub fn with_kind(self, kind: SpineKind) -> Self {
        Self { kind, ..self }
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        let factor = stretch.scalar().unwrap_or_else(|| stretch.volume().cbrt());
        Self::new(
            self.kind,
            self.length * f64::from(factor),
            self.head_diameter * factor,
            self.neck_diameter * factor,
            stretch.dot(self.centroid),
            self.bounds.scaled(stretch),
        )
    }

    pub fn rebased(self, reframe: &Reframe<'_>) -> Self {
        Self::new(
            self.kind,
            self.length,
            self.head_diameter,
            self.neck_diameter,
            reframe.point(self.centroid),
            reframe.bounds(self.bounds),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpineSet {
    level: usize,
    ids: ObjectIds,
    geometry: MeshGeometry,
    objects: Vec<SpineStatistics>,
    sources: Vec<u32>,
    intensities: IntensityTable,
}

impl SpineSet {
    pub fn empty(level: usize, channels: usize) -> Self {
        let mesh = Mesh::new(Vec::new(), Vec::new());
        Self::new(
            level,
            ObjectIds::empty(),
            mesh,
            Vec::new(),
            IntensityTable::empty(channels),
        )
    }

    pub fn new(
        level: usize,
        ids: ObjectIds,
        mesh: Mesh,
        objects: Vec<SpineStatistics>,
        intensities: IntensityTable,
    ) -> Self {
        let geometry = MeshGeometry::resident(PackedMesh::new(mesh));
        Self::from_parts_sourced(level, ids, geometry, objects, Vec::new(), intensities)
    }

    pub fn from_geometry(
        level: usize,
        ids: ObjectIds,
        geometry: MeshGeometry,
        objects: Vec<SpineStatistics>,
        intensities: IntensityTable,
    ) -> Result<Option<Self>, grana_geometry::Error> {
        if !agrees(geometry.probe(), &ids, &objects, &intensities) {
            return Ok(None);
        }
        Ok(Some(Self::from_parts_sourced(
            level,
            ids,
            geometry,
            objects,
            Vec::new(),
            intensities,
        )))
    }

    fn from_parts_sourced(
        level: usize,
        ids: ObjectIds,
        geometry: MeshGeometry,
        objects: Vec<SpineStatistics>,
        sources: Vec<u32>,
        intensities: IntensityTable,
    ) -> Self {
        assert!(
            agrees(geometry.probe(), &ids, &objects, &intensities),
            "every packed spine names an object"
        );
        assert!(
            sources.is_empty() || sources.len() == objects.len(),
            "a sourced spine set names the source of every spine or of none"
        );
        Self {
            level,
            ids,
            geometry,
            objects,
            sources,
            intensities,
        }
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

    pub fn objects(&self) -> &[SpineStatistics] {
        &self.objects
    }

    pub fn object(&self, index: usize) -> Option<SpineStatistics> {
        self.objects.get(index).copied()
    }

    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    pub fn intensities(&self) -> &IntensityTable {
        &self.intensities
    }

    pub fn with_intensities(mut self, intensities: IntensityTable) -> Self {
        assert_eq!(
            intensities.channels(),
            self.intensities.channels(),
            "a spine intensity table covers every measured channel"
        );
        assert_eq!(
            intensities.objects(),
            self.objects.len(),
            "a spine intensity table measures every spine"
        );
        self.intensities = intensities;
        self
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
            "a sourced spine set names the source of every spine or of none"
        );
        self.sources = sources;
        self
    }

    pub fn reidentified(&self, ids: ObjectIds) -> Self {
        assert_eq!(
            ids.len(),
            self.objects.len(),
            "a reidentified spine set names every spine"
        );
        Self::from_parts_sourced(
            self.level,
            ids,
            self.geometry.clone(),
            self.objects.clone(),
            self.sources.clone(),
            self.intensities.clone(),
        )
    }

    pub fn scaled(&self, stretch: Stretch) -> Result<Self, Fault> {
        let geometry = self
            .geometry
            .scaled(stretch)
            .map_err(|error| Fault::external(error.to_string()))?;
        let objects = self
            .objects
            .iter()
            .map(|object| object.scaled(stretch))
            .collect();
        Ok(Self::from_parts_sourced(
            self.level,
            self.ids.clone(),
            geometry,
            objects,
            self.sources.clone(),
            self.intensities.clone(),
        ))
    }

    pub fn rebased(&self, reframe: &Reframe<'_>) -> Result<Self, grana_geometry::Error> {
        let geometry = self.geometry.rebased(reframe)?;
        let objects = self
            .objects
            .iter()
            .map(|object| object.rebased(reframe))
            .collect();
        Ok(Self::from_parts_sourced(
            self.level,
            self.ids.clone(),
            geometry,
            objects,
            self.sources.clone(),
            self.intensities.clone(),
        ))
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
        let mut sources = self.sources.clone();
        if !sources.is_empty() {
            sources.remove(object);
        }
        Ok(Self::from_geometry(
            self.level,
            ids,
            geometry,
            objects,
            self.intensities.without(object),
        )?
        .map(|held| held.with_sources(sources)))
    }

    pub fn retain(&self, keep: &[bool]) -> Result<Self, grana_geometry::Error> {
        assert_eq!(
            keep.len(),
            self.objects.len(),
            "the kept objects cover every spine"
        );
        let geometry = self.geometry.retain(keep)?;
        let mut objects = Vec::with_capacity(keep.iter().filter(|kept| **kept).count());
        let mut sources = Vec::with_capacity(objects.capacity());
        for (object, kept) in keep.iter().enumerate() {
            if *kept {
                objects.push(self.objects[object]);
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
            sources,
            self.intensities.retain(keep),
        ))
    }

    pub fn merge(&self, other: &Self) -> Result<Self, grana_geometry::Error> {
        assert_eq!(
            self.level, other.level,
            "a merged spine set holds one resolution level"
        );
        let ids = self
            .ids
            .appended(&other.ids)
            .expect("two merged spine sets name disjoint objects");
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
        Ok(Self::from_parts_sourced(
            self.level,
            ids,
            geometry,
            objects,
            sources,
            intensities,
        ))
    }

    pub fn reclassified(&self, object: usize, kind: SpineKind) -> Self {
        assert!(
            object < self.objects.len(),
            "a classified spine names a spine of its set"
        );
        let mut objects = self.objects.clone();
        objects[object] = objects[object].with_kind(kind);
        Self::from_parts_sourced(
            self.level,
            self.ids.clone(),
            self.geometry.clone(),
            objects,
            self.sources.clone(),
            self.intensities.clone(),
        )
    }

    pub fn appended(
        &self,
        statistics: SpineStatistics,
        vertices: Vec<MeshVertex>,
        indices: Vec<u32>,
        source: Option<u32>,
    ) -> Result<Self, grana_geometry::Error> {
        let addition = MeshGeometry::resident(PackedMesh::new(Mesh::new(vertices, indices)));
        assert_eq!(
            addition.probe().objects,
            1,
            "an appended spine carries one object mesh"
        );
        let geometry = self.geometry.merge(&addition)?;
        let id = self.ids.next();
        let ids = self
            .ids
            .appended(&ObjectIds::new(vec![id]))
            .expect("an appended spine names a distinct object");
        let mut objects = self.objects.clone();
        objects.push(statistics);
        let channels = self.intensities.channels();
        let intensities = self
            .intensities
            .merge(&IntensityTable::new(channels, vec![None; channels]));
        let mut sources = self.sources.clone();
        if source.is_some() || !sources.is_empty() {
            if sources.is_empty() {
                sources.resize(self.objects.len(), 0);
            }
            sources.push(source.unwrap_or(0));
        }
        Ok(Self::from_parts_sourced(
            self.level,
            ids,
            geometry,
            objects,
            sources,
            intensities,
        ))
    }

    pub fn bytes(&self) -> Result<u64, grana_store::Error> {
        self.geometry.bytes()
    }
}

fn agrees(
    probe: &MeshProbe,
    ids: &ObjectIds,
    objects: &[SpineStatistics],
    intensities: &IntensityTable,
) -> bool {
    probe.objects == objects.len()
        && (probe.objects == 0) == objects.is_empty()
        && intensities.objects() == objects.len()
        && ids.len() == objects.len()
}

pub fn spine_mesh(
    base: [f32; 3],
    tip: [f32; 3],
    neck_diameter: f32,
    head_diameter: f32,
    object: u32,
) -> (Vec<MeshVertex>, Vec<u32>) {
    let base = Vec3::from(base);
    let tip = Vec3::from(tip);
    let delta = tip - base;
    let length = delta.length();
    assert!(
        length > EPSILON,
        "a spinal process spans a positive distance"
    );
    let direction = delta / length;
    let neck = 0.5 * neck_diameter;
    let head = 0.5 * head_diameter;
    let head_center = base + direction * (0.78 * length);
    let neck_mid = base + direction * (0.42 * length);
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let points = [base.to_array(), neck_mid.to_array(), head_center.to_array()];
    let radii = [neck, neck * 0.85, head * 0.8];
    grana_geometry::push_tube(&mut vertices, &mut indices, &points, &radii, object);
    grana_geometry::push_sphere(
        &mut vertices,
        &mut indices,
        head_center.to_array(),
        head,
        object,
    );
    (vertices, indices)
}

pub fn spine_bounds(vertices: &[MeshVertex]) -> (Bounds, [f32; 3]) {
    let mut low = [f32::INFINITY; 3];
    let mut high = [f32::NEG_INFINITY; 3];
    let mut sum = [0.0f64; 3];
    for vertex in vertices {
        let point = vertex.position();
        for axis in 0..3 {
            low[axis] = low[axis].min(point[axis]);
            high[axis] = high[axis].max(point[axis]);
            sum[axis] += f64::from(point[axis]);
        }
    }
    let count = vertices.len().max(1) as f64;
    let centroid = [0, 1, 2].map(|axis| (sum[axis] / count) as f32);
    (Bounds::new(low, high), centroid)
}
