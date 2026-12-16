use grana_object::ObjectId;
use grana_scene::ObjectSetId;

use crate::{AnnotationTool, MaskBrush};

#[derive(Clone, Copy, Debug, Default)]
pub enum Tool {
    #[default]
    Navigate,
    Point,
    Text,
    Distance(Option<[f32; 3]>),
    Region,
    Seed(ObjectSetId),
    Mask(MaskBrush),
}

impl Tool {
    pub(crate) fn annotate(tool: Option<AnnotationTool>) -> Self {
        match tool {
            Some(AnnotationTool::Point) => Self::Point,
            Some(AnnotationTool::Distance) => Self::Distance(None),
            Some(AnnotationTool::Text) => Self::Text,
            Some(AnnotationTool::Roi) => Self::Region,
            None => Self::Navigate,
        }
    }

    pub fn annotation(self) -> Option<AnnotationTool> {
        match self {
            Self::Point => Some(AnnotationTool::Point),
            Self::Distance(_) => Some(AnnotationTool::Distance),
            Self::Text => Some(AnnotationTool::Text),
            Self::Region => Some(AnnotationTool::Roi),
            _ => None,
        }
    }

    pub(crate) fn pending(self) -> Option<[f32; 3]> {
        match self {
            Self::Distance(point) => point,
            _ => None,
        }
    }

    pub fn seed(self) -> Option<ObjectSetId> {
        match self {
            Self::Seed(set) => Some(set),
            _ => None,
        }
    }

    pub fn mask(self) -> Option<MaskBrush> {
        match self {
            Self::Mask(brush) => Some(brush),
            _ => None,
        }
    }

    pub fn cancel(&mut self) -> bool {
        *self = match self {
            Self::Navigate => return false,
            Self::Distance(Some(_)) => Self::Distance(None),
            _ => Self::Navigate,
        };
        true
    }
}

pub(crate) type Node = (u32, ObjectId);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Lineage {
    #[default]
    Idle,
    Join(Node),
    Divide(Node, Option<Node>),
    Merge(Node, Option<Node>),
    Reparent(Node),
}
