use std::sync::Arc;

use grana_core::Stretch;
use grana_measure::RelationField;
use grana_object::{ObjectId, RelationFrame, Roi, Shape};

use crate::object_set::ObjectSetId;
use crate::source::ObjectSource;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaskFilter {
    target: ObjectSetId,
    shift: i32,
    field: RelationField,
    range: [f64; 2],
}

impl MaskFilter {
    pub fn new(
        target: ObjectSetId,
        shift: i32,
        field: RelationField,
        minimum: f64,
        maximum: f64,
    ) -> Self {
        assert!(
            RelationField::CONTINUOUS.contains(&field),
            "an analysis mask keeps a continuous relation field"
        );
        assert!(
            minimum.is_finite() && maximum.is_finite() && minimum <= maximum,
            "an analysis mask keeps a finite range of relation values"
        );
        Self {
            target,
            shift,
            field,
            range: [minimum, maximum],
        }
    }

    pub fn target(self) -> ObjectSetId {
        self.target
    }

    pub fn shift(self) -> i32 {
        self.shift
    }

    pub fn field(self) -> RelationField {
        self.field
    }

    pub fn range(self) -> [f64; 2] {
        self.range
    }

    pub fn holds(self, frame: &RelationFrame, source: ObjectId) -> bool {
        let value = self.field.measure(frame, source);
        value.is_finite() && value >= self.range[0] && value <= self.range[1]
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        let factor = self
            .field
            .unit()
            .dimension()
            .migrate(stretch)
            .unwrap_or(1.0);
        Self::new(
            self.target,
            self.shift,
            self.field,
            self.range[0] * factor,
            self.range[1] * factor,
        )
    }
}

pub(crate) struct RelationGate {
    frames: Vec<Option<Arc<RelationFrame>>>,
    source: String,
    target: String,
}

impl RelationGate {
    pub(crate) fn new(
        frames: Vec<Option<Arc<RelationFrame>>>,
        source: String,
        target: String,
    ) -> Self {
        Self {
            frames,
            source,
            target,
        }
    }
}

pub(crate) struct MaskGate {
    source: ObjectSource,
    filter: Option<MaskFilter>,
    relation: Option<RelationGate>,
}

impl MaskGate {
    pub(crate) fn new(
        source: ObjectSource,
        filter: Option<MaskFilter>,
        relation: Option<RelationGate>,
    ) -> Arc<Self> {
        assert_eq!(
            filter.is_some(),
            relation.is_some(),
            "an analysis mask filter carries the relation it reads"
        );
        Arc::new(Self {
            source,
            filter,
            relation,
        })
    }

    pub(crate) fn frames(&self) -> u32 {
        self.source.frames()
    }

    pub(crate) fn shape(&self, time: u32) -> Result<Option<Shape>, grana_base::fault::Fault> {
        let Some(frame) = self.source.frame(time)? else {
            return Ok(None);
        };
        if !self.source.filtered() && self.filter.is_none() {
            return frame
                .shape()
                .map(Some)
                .map_err(|error| grana_base::fault::Fault::external(error.to_string()));
        }
        let objects = frame.object_count();
        let ids = frame.ids();
        let mut keep = (0..objects)
            .map(|object| self.source.visible_object(time, object))
            .collect::<Result<Vec<_>, grana_base::fault::Fault>>()?;
        if let Some(filter) = self.filter
            && keep.iter().any(|kept| *kept)
        {
            let relation = self
                .relation
                .as_ref()
                .expect("an analysis mask filter carries the relation it reads");
            let measured = relation
                .frames
                .get(time as usize)
                .and_then(Option::as_deref)
                .ok_or_else(|| grana_base::fault::Fault::MaskRelationMissing {
                    source: relation.source.clone(),
                    target: relation.target.clone(),
                    time,
                })?;
            if measured.sources() != ids {
                return Err(grana_base::fault::Fault::MaskRelationMismatch {
                    source: relation.source.clone(),
                    target: relation.target.clone(),
                    time,
                });
            }
            for (object, id) in ids.as_slice().iter().enumerate() {
                keep[object] &= filter.holds(measured, *id);
            }
        }
        let frame = if keep.iter().all(|kept| *kept) {
            frame
        } else {
            let Some(retained) = frame
                .retain(&keep)
                .map_err(|error| grana_base::fault::Fault::external(error.to_string()))?
            else {
                return Ok(None);
            };
            Arc::new(retained)
        };
        frame
            .shape()
            .map(Some)
            .map_err(|error| grana_base::fault::Fault::external(error.to_string()))
    }

    pub(crate) fn roi(self: &Arc<Self>) -> Roi {
        let gate = Arc::clone(self);
        let frames = self.frames() as usize;
        Roi::paged(frames, move |time| gate.shape(time))
    }
}
