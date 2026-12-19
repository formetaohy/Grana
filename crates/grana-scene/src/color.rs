use grana_display::Extent;
use grana_measure::{
    ChildField, ColocMetric, ColocPair, Measurement, Objects, RelationField, Unit,
};
use grana_object::RelationFrame;

use crate::object::ObjectFrame;
use crate::object_set::ObjectSetId;
use crate::track_color::relation_value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectColor {
    Identity,
    Measurement(Measurement),
    Relation {
        target: ObjectSetId,
        field: RelationField,
        shift: i32,
    },
    Child {
        target: ObjectSetId,
        field: ChildField,
    },
    Coloc {
        pair: ColocPair,
        metric: ColocMetric,
    },
    ClassifierClass,
    ClassifierProbability,
    External(u32),
    Formula(u32),
}

impl ObjectColor {
    pub fn unit(self) -> Unit {
        match self {
            Self::Identity => Unit::Count,
            Self::Measurement(measurement) => measurement.unit(),
            Self::Relation { field, .. } => field.unit(),
            Self::Child { field, .. } => field.unit(),
            Self::Coloc { .. }
            | Self::ClassifierClass
            | Self::ClassifierProbability
            | Self::External(_)
            | Self::Formula(_) => Unit::Count,
        }
    }

    pub fn categorical(self) -> bool {
        matches!(
            self,
            Self::Identity
                | Self::External(_)
                | Self::Measurement(Measurement::SpineType)
                | Self::ClassifierClass
        )
    }

    pub fn decimals(self) -> u8 {
        match self {
            Self::Identity => 0,
            Self::Measurement(measurement) => measurement.decimals(),
            Self::Relation { field, .. } => field.decimals(),
            Self::Child { field, .. } => field.decimals(),
            Self::Coloc { .. } => 3,
            Self::ClassifierClass => 0,
            Self::ClassifierProbability => 3,
            Self::External(_) => 0,
            Self::Formula(_) => 3,
        }
    }

    pub fn relation(self) -> Option<(ObjectSetId, i32)> {
        match self {
            Self::Identity
            | Self::Measurement(_)
            | Self::Child { .. }
            | Self::Coloc { .. }
            | Self::ClassifierClass
            | Self::ClassifierProbability
            | Self::External(_)
            | Self::Formula(_) => None,
            Self::Relation { target, shift, .. } => Some((target, shift)),
        }
    }

    pub fn target(self) -> Option<ObjectSetId> {
        self.relation().map(|(target, _)| target)
    }

    pub fn value(
        self,
        objects: Objects<'_>,
        relation: Option<&RelationFrame>,
        object: usize,
        step: f32,
    ) -> f64 {
        match self {
            Self::Identity => object as f64,
            Self::Measurement(measurement) => measurement.value(objects, object, step),
            Self::Relation { field, .. } => {
                relation_value(field, relation, Some(objects.id(object)))
            }
            Self::Child { .. } => {
                panic!("a child aggregate is read from the objects of its parent set")
            }
            Self::Coloc { .. } => {
                panic!("an object colocalization is read from the colocalization of its set")
            }
            Self::ClassifierClass | Self::ClassifierProbability => {
                panic!("a classifier metric is read from the classifier of its set")
            }
            Self::External(_) => {
                panic!("an external column color is read from the external columns of its set")
            }
            Self::Formula(_) => {
                panic!("a formula color is read from the measurement table of its set")
            }
        }
    }

    pub(crate) fn extent(
        self,
        frame: &ObjectFrame,
        relation: Option<&RelationFrame>,
        step: f32,
    ) -> Option<Extent> {
        if matches!(
            self,
            Self::ClassifierClass
                | Self::ClassifierProbability
                | Self::Coloc { .. }
                | Self::External(_)
                | Self::Formula(_)
        ) {
            return None;
        }
        let objects = frame.objects();
        (0..frame.object_count()).fold(None, |accumulated, object| {
            let value = self.value(objects, relation, object, step);
            if !value.is_finite() {
                return accumulated;
            }
            let value = value as f32;
            Some(match accumulated {
                None => (value, value),
                Some((minimum, maximum)) => (minimum.min(value), maximum.max(value)),
            })
        })
    }
}
