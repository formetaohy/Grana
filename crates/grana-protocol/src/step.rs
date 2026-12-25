use grana_measure::ColocPair;
use grana_scene::{Criteria, MaskFilter, ObjectSetId};
use grana_warp::Warp;

use crate::MoleculesSpec;

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Drift {
        channel: usize,
        reference: u32,
        warps: Vec<Warp>,
    },
    AutoDrift {
        channel: usize,
        reference: u32,
        localization: Option<ObjectSetId>,
    },
    Register {
        reference: usize,
        warps: Vec<Warp>,
    },
    Detect {
        set: ObjectSetId,
        mask: Option<ObjectSetId>,
        mask_radius: f32,
        filter: Option<MaskFilter>,
    },
    Import {
        set: ObjectSetId,
    },
    Localize {
        set: ObjectSetId,
        molecules: MoleculesSpec,
    },
    Filter {
        set: ObjectSetId,
        source: ObjectSetId,
        criteria: Criteria,
    },
    Boolean {
        set: ObjectSetId,
        left: ObjectSetId,
        right: ObjectSetId,
        operator: grana_scene::SetOperator,
    },
    Copy {
        set: ObjectSetId,
        source: ObjectSetId,
    },
    Transform {
        set: ObjectSetId,
        source: ObjectSetId,
        pinned: grana_plugin_api::Pinned,
        params: Vec<f32>,
    },
    Edit {
        set: ObjectSetId,
        source: ObjectSetId,
    },
    Merge {
        set: ObjectSetId,
        part: ObjectSetId,
    },
    Relation {
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
        key: String,
    },
    Coloc {
        pair: usize,
        mask: Option<ObjectSetId>,
        mask_radius: f32,
        filter: Option<MaskFilter>,
    },
    ObjectColoc {
        set: ObjectSetId,
        pair: ColocPair,
    },
    Labels {
        set: ObjectSetId,
    },
    Present,
}

impl Step {
    pub fn installs(&self) -> Option<ObjectSetId> {
        match self {
            Self::Drift { .. } | Self::AutoDrift { .. } | Self::Register { .. } => None,
            Self::Detect { set, .. }
            | Self::Import { set }
            | Self::Filter { set, .. }
            | Self::Boolean { set, .. }
            | Self::Copy { set, .. }
            | Self::Transform { set, .. }
            | Self::Edit { set, .. }
            | Self::Merge { set, .. } => Some(*set),
            Self::Relation { .. }
            | Self::Coloc { .. }
            | Self::Localize { .. }
            | Self::ObjectColoc { .. }
            | Self::Labels { .. }
            | Self::Present => None,
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Drift { .. } => "drift",
            Self::AutoDrift { .. } => "align",
            Self::Register { .. } => "register",
            Self::Detect { .. } => "detect",
            Self::Import { .. } => "import",
            Self::Localize { .. } => "localize",
            Self::Filter { .. } => "filter",
            Self::Boolean { .. } => "boolean",
            Self::Copy { .. } => "copy",
            Self::Transform { .. } => "transform",
            Self::Edit { .. } => "edit",
            Self::Merge { .. } => "merge",
            Self::Relation { .. } => "relation",
            Self::Coloc { .. } => "coloc",
            Self::ObjectColoc { .. } => "object_coloc",
            Self::Labels { .. } => "labels",
            Self::Present => "present",
        }
    }

    pub fn touched_sets(&self) -> Vec<ObjectSetId> {
        let mut sets = Vec::new();
        let mut push = |id: ObjectSetId| {
            if !sets.contains(&id) {
                sets.push(id);
            }
        };
        match self {
            Self::Drift { .. }
            | Self::AutoDrift { .. }
            | Self::Register { .. }
            | Self::Coloc { .. }
            | Self::Present => {}
            Self::Detect { set, mask, .. } => {
                push(*set);
                if let Some(mask) = mask {
                    push(*mask);
                }
            }
            Self::Import { set }
            | Self::Localize { set, .. }
            | Self::ObjectColoc { set, .. }
            | Self::Labels { set } => push(*set),
            Self::Filter { set, source, .. }
            | Self::Copy { set, source }
            | Self::Transform { set, source, .. }
            | Self::Edit { set, source } => {
                push(*set);
                push(*source);
            }
            Self::Boolean {
                set, left, right, ..
            } => {
                push(*set);
                push(*left);
                push(*right);
            }
            Self::Merge { set, part } => {
                push(*set);
                push(*part);
            }
            Self::Relation { source, target, .. } => {
                push(*source);
                push(*target);
            }
        }
        sets
    }
}
