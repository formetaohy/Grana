use std::sync::Arc;

use grana_core::Stretch;
use grana_geometry::lod::{LodMesh, LodView};
use grana_geometry::{PackedMesh, Reframe};

use crate::intensity::IntensityTable;
use crate::surface::{SurfaceSet, SurfaceStatistics};
use crate::{ObjectId, ObjectIds};
use grana_base::fault::Fault;

#[derive(Clone, Debug)]
pub struct CellSet {
    bodies: SurfaceSet,
    nuclei: Vec<SurfaceStatistics>,
    nucleus_ids: Vec<ObjectId>,
}

impl PartialEq for CellSet {
    fn eq(&self, other: &Self) -> bool {
        self.bodies == other.bodies
            && self.nuclei == other.nuclei
            && self.nucleus_ids == other.nucleus_ids
    }
}

impl CellSet {
    pub fn new(
        bodies: SurfaceSet,
        nuclei: Vec<SurfaceStatistics>,
        nucleus_ids: Vec<ObjectId>,
    ) -> Self {
        assert_eq!(
            nuclei.len(),
            bodies.object_count(),
            "every cell body holds exactly one nucleus"
        );
        assert_eq!(
            nucleus_ids.len(),
            nuclei.len(),
            "every nucleus is named by its object id"
        );
        Self {
            bodies,
            nuclei,
            nucleus_ids,
        }
    }

    pub fn level(&self) -> usize {
        self.bodies.level()
    }

    pub fn bodies(&self) -> &SurfaceSet {
        &self.bodies
    }

    pub fn ids(&self) -> &ObjectIds {
        self.bodies.ids()
    }

    pub fn id(&self, object: usize) -> Option<ObjectId> {
        self.bodies.id(object)
    }

    pub fn index_of(&self, id: ObjectId) -> Option<usize> {
        self.bodies.index_of(id)
    }

    pub fn nuclei(&self) -> &[SurfaceStatistics] {
        &self.nuclei
    }

    pub fn nucleus_ids(&self) -> &[ObjectId] {
        &self.nucleus_ids
    }

    pub fn object_count(&self) -> usize {
        self.bodies.object_count()
    }

    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    pub fn body(&self, index: usize) -> SurfaceStatistics {
        self.bodies.objects()[index]
    }

    pub fn nucleus(&self, index: usize) -> SurfaceStatistics {
        self.nuclei[index]
    }

    pub fn geometry(&self) -> Result<Arc<PackedMesh>, grana_geometry::Error> {
        self.bodies.geometry()
    }

    pub fn reidentified(&self, ids: ObjectIds) -> Self {
        Self::new(
            self.bodies.reidentified(ids),
            self.nuclei.clone(),
            self.nucleus_ids.clone(),
        )
    }

    pub fn scaled_bodies(&self, stretch: Stretch) -> Result<Self, Fault> {
        Ok(Self {
            bodies: self
                .bodies
                .scaled(stretch)
                .map_err(|error| Fault::external(error.to_string()))?,
            nuclei: self.nuclei.clone(),
            nucleus_ids: self.nucleus_ids.clone(),
        })
    }

    pub fn renucleated(
        &self,
        ids: &ObjectIds,
        objects: &[SurfaceStatistics],
    ) -> Result<Self, Fault> {
        assert_eq!(
            ids.len(),
            objects.len(),
            "the nucleus ids name every object of the set they come from"
        );
        let mut nuclei = Vec::with_capacity(self.nucleus_ids.len());
        for (cell, nucleus) in self.nucleus_ids.iter().enumerate() {
            let index = ids.index_of(*nucleus).ok_or(Fault::NucleusLeft {
                nucleus: nucleus.raw(),
                cell,
            })?;
            nuclei.push(objects[index]);
        }
        Ok(Self {
            bodies: self.bodies.clone(),
            nuclei,
            nucleus_ids: self.nucleus_ids.clone(),
        })
    }

    pub fn rebased(&self, reframe: &Reframe<'_>) -> Result<Self, grana_geometry::Error> {
        Ok(Self {
            bodies: self.bodies.rebased(reframe)?,
            nuclei: self
                .nuclei
                .iter()
                .map(|nucleus| nucleus.rebased(reframe))
                .collect(),
            nucleus_ids: self.nucleus_ids.clone(),
        })
    }

    pub fn lod_revision(&self) -> u64 {
        self.bodies.lod_revision()
    }

    pub fn adaptive_mesh(&self, view: Option<LodView>) -> Result<LodMesh, grana_geometry::Error> {
        self.bodies.adaptive_mesh(view)
    }

    pub fn intensities(&self) -> &IntensityTable {
        self.bodies.intensities()
    }

    pub fn bytes(&self) -> Result<u64, grana_store::Error> {
        self.bodies.bytes()
    }

    pub fn without(&self, object: usize) -> Result<Option<Self>, grana_geometry::Error> {
        let Some(bodies) = self.bodies.without(object)? else {
            return Ok(None);
        };
        let mut nuclei = self.nuclei.clone();
        nuclei.remove(object);
        let mut nucleus_ids = self.nucleus_ids.clone();
        nucleus_ids.remove(object);
        Ok(Some(Self::new(bodies, nuclei, nucleus_ids)))
    }

    pub fn retain(&self, keep: &[bool]) -> Result<Self, grana_geometry::Error> {
        assert_eq!(
            keep.len(),
            self.object_count(),
            "the kept cells cover every cell of the frame"
        );
        let bodies = self.bodies.retain(keep)?;
        let mut nuclei = Vec::with_capacity(keep.iter().filter(|kept| **kept).count());
        let mut nucleus_ids = Vec::with_capacity(nuclei.capacity());
        for (object, kept) in keep.iter().enumerate() {
            if *kept {
                nuclei.push(self.nuclei[object]);
                nucleus_ids.push(self.nucleus_ids[object]);
            }
        }
        Ok(Self::new(bodies, nuclei, nucleus_ids))
    }

    pub fn edited(
        &self,
        edits: &[(usize, Option<&SurfaceSet>)],
    ) -> Result<Option<Self>, grana_geometry::Error> {
        if edits.is_empty() {
            return Ok(Some(self.clone()));
        }
        let Some(bodies) = self.bodies.edited(edits)? else {
            return Ok(None);
        };
        if bodies.is_empty() {
            return Ok(None);
        }
        let dropped = edits
            .iter()
            .filter(|(_, replacement)| replacement.is_none())
            .map(|(object, _)| *object)
            .collect::<std::collections::BTreeSet<_>>();
        let kept = self.object_count() - dropped.len();
        let mut nuclei = Vec::with_capacity(kept);
        let mut nucleus_ids = Vec::with_capacity(kept);
        for object in 0..self.object_count() {
            if dropped.contains(&object) {
                continue;
            }
            nuclei.push(self.nuclei[object]);
            nucleus_ids.push(self.nucleus_ids[object]);
        }
        Ok(Some(Self::new(bodies, nuclei, nucleus_ids)))
    }

    pub fn merge(&self, other: &Self) -> Result<Self, grana_geometry::Error> {
        assert_eq!(
            self.level(),
            other.level(),
            "merged cell sets share one resolution level"
        );
        let bodies = self.bodies.merge(&other.bodies)?;
        let mut nuclei = self.nuclei.clone();
        nuclei.extend_from_slice(&other.nuclei);
        let mut nucleus_ids = self.nucleus_ids.clone();
        nucleus_ids.extend_from_slice(&other.nucleus_ids);
        Ok(Self::new(bodies, nuclei, nucleus_ids))
    }
}
