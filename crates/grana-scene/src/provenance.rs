use std::collections::BTreeSet;

use grana_base::fault::Fault;
use grana_core::Stretch;
use grana_measure::{Filter, FilterRule, Group, Lasso, Table};
use grana_object::{
    FilamentEdit, LocalizationParams, MaskEdit, ObjectIds, SpineEdit, SpotEdit, SurfaceEdit,
    TrackSet,
};
use grana_plugin_api::Pinned;

use crate::curation::Curation;
use crate::object::{ObjectKind, ObjectParams};
use crate::object_set::ObjectSetId;
use crate::seed::Seeds;
use crate::segment::SegmentParams;

#[derive(Clone, Debug, PartialEq)]
pub struct FilterRange {
    key: String,
    rule: FilterRule,
}

impl FilterRange {
    pub fn new(key: &str, minimum: f64, maximum: f64) -> Self {
        assert!(
            !key.trim().is_empty(),
            "a filter range names a measurement column"
        );
        Self {
            key: key.to_string(),
            rule: FilterRule::range(minimum, maximum),
        }
    }

    pub fn categories(key: &str, selected: impl IntoIterator<Item = u32>) -> Self {
        assert!(
            !key.trim().is_empty(),
            "a categorical filter names a measurement column"
        );
        Self {
            key: key.to_string(),
            rule: FilterRule::categories(selected),
        }
    }

    pub fn from_filter(key: &str, filter: &Filter) -> Self {
        Self {
            key: key.to_string(),
            rule: filter.rule().clone(),
        }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn rule(&self) -> &FilterRule {
        &self.rule
    }

    pub fn range(&self) -> Option<(f64, f64)> {
        self.rule.range_of()
    }

    pub fn codes(&self) -> Option<&[u32]> {
        self.rule.codes()
    }

    fn filter(&self, table: &Table) -> Result<Filter, Fault> {
        let column = table.column(&self.key).ok_or_else(|| Fault::FilterColumn {
            key: self.key.clone(),
        })?;
        Ok(Filter::of(column, self.rule.clone()))
    }

    fn migrate(&self, stretch: Stretch) -> Option<Self> {
        match &self.rule {
            FilterRule::Range { minimum, maximum } => {
                let factor = factor_of(&self.key, stretch)?;
                Some(Self::new(&self.key, minimum * factor, maximum * factor))
            }
            FilterRule::Categories(codes) => {
                Some(Self::categories(&self.key, codes.iter().copied()))
            }
        }
    }
}

fn factor_of(key: &str, stretch: Stretch) -> Option<f64> {
    grana_measure::dimension_of(key).migrate(stretch)
}

#[derive(Clone, Debug, PartialEq)]
pub struct LassoPath {
    x: String,
    y: String,
    points: Vec<[f32; 2]>,
}

impl LassoPath {
    pub fn new(x: &str, y: &str, points: Vec<[f32; 2]>) -> Option<Self> {
        let finite = points.iter().flatten().all(|value| value.is_finite());
        if x == y || x.trim().is_empty() || y.trim().is_empty() || points.len() < 3 || !finite {
            return None;
        }
        Some(Self {
            x: x.to_string(),
            y: y.to_string(),
            points,
        })
    }

    pub fn x(&self) -> &str {
        &self.x
    }

    pub fn y(&self) -> &str {
        &self.y
    }

    pub fn points(&self) -> &[[f32; 2]] {
        &self.points
    }

    fn path(&self, table: &Table) -> Result<Lasso, Fault> {
        let axis = |key: &str| {
            table.column(key).ok_or_else(|| Fault::LassoColumn {
                key: key.to_string(),
            })
        };
        Lasso::new(axis(&self.x)?, axis(&self.y)?, self.points.clone())
            .ok_or(Fault::LassoDegenerate)
    }

    fn migrate(&self, stretch: Stretch) -> Option<Self> {
        let x = factor_of(&self.x, stretch)?;
        let y = factor_of(&self.y, stretch)?;
        Some(Self {
            x: self.x.clone(),
            y: self.y.clone(),
            points: self
                .points
                .iter()
                .map(|point| [point[0] * x as f32, point[1] * y as f32])
                .collect(),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Criteria {
    group: Group,
    filters: Vec<FilterRange>,
    lasso: Option<LassoPath>,
}

impl Criteria {
    pub fn new(group: Group, filters: Vec<FilterRange>, lasso: Option<LassoPath>) -> Self {
        assert!(
            group != Group::Timepoint,
            "a derived object set filters objects or tracks"
        );
        assert!(
            !filters.is_empty() || lasso.is_some(),
            "a derived object set filters at least one measurement"
        );
        Self {
            group,
            filters,
            lasso,
        }
    }

    pub fn group(&self) -> Group {
        self.group
    }

    pub fn filters(&self) -> &[FilterRange] {
        &self.filters
    }

    pub fn lasso(&self) -> Option<&LassoPath> {
        self.lasso.as_ref()
    }

    fn migrate(&self, stretch: Stretch) -> Option<Self> {
        let filters = self
            .filters
            .iter()
            .map(|filter| filter.migrate(stretch))
            .collect::<Option<Vec<_>>>()?;
        let lasso = match &self.lasso {
            Some(lasso) => Some(lasso.migrate(stretch)?),
            None => None,
        };
        Some(Self::new(self.group, filters, lasso))
    }

    pub fn keep(
        &self,
        table: &Table,
        tracks: Option<&TrackSet>,
        groups: &[Vec<Option<u32>>],
        ids: &[ObjectIds],
    ) -> Result<Vec<Vec<bool>>, Fault> {
        let filters = self
            .filters
            .iter()
            .map(|filter| filter.filter(table))
            .collect::<Result<Vec<_>, Fault>>()?;
        let lasso = match &self.lasso {
            Some(lasso) => Some(lasso.path(table)?),
            None => None,
        };
        let mut keep = ids
            .iter()
            .map(|ids| vec![false; ids.len()])
            .collect::<Vec<_>>();
        let matched = table.matching(&filters, lasso.as_ref(), None);
        if self.group == Group::Molecule {
            let admitted = matched
                .into_iter()
                .filter_map(|row| table.observation(row as usize).molecule())
                .collect::<BTreeSet<_>>();
            for (time, groups) in groups.iter().enumerate() {
                for (index, group) in groups.iter().enumerate() {
                    if group.is_some_and(|group| admitted.contains(&group)) {
                        keep[time][index] = true;
                    }
                }
            }
            return Ok(keep);
        }
        for row in matched {
            let observation = table.observation(row as usize);
            match self.group {
                Group::Object => {
                    if let (Some(time), Some(object)) = (observation.time(), observation.object())
                        && let Some(mask) = keep.get_mut(time as usize)
                        && let Some(index) = ids[time as usize].index_of(object)
                    {
                        mask[index] = true;
                    }
                }
                Group::Track => {
                    let Some(track) = observation
                        .track()
                        .and_then(|id| tracks.and_then(|tracks| tracks.track(id)))
                    else {
                        continue;
                    };
                    for node in track.nodes() {
                        if let Some(mask) = keep.get_mut(node.time() as usize)
                            && let Some(index) = ids[node.time() as usize].index_of(node.id())
                        {
                            mask[index] = true;
                        }
                    }
                }
                Group::Timepoint => unreachable!("a derived object set filters no timepoints"),
                Group::Molecule => unreachable!("a molecule set keeps its localizations whole"),
            }
        }
        Ok(keep)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IntensitySource {
    #[default]
    Statistics,
    Sampled,
}

impl IntensitySource {
    pub fn index(self) -> u8 {
        match self {
            Self::Statistics => 0,
            Self::Sampled => 1,
        }
    }

    pub fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::Statistics),
            1 => Some(Self::Sampled),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetOperator {
    Intersect,
    Difference,
    Union,
}

impl SetOperator {
    pub const ALL: [Self; 3] = [Self::Intersect, Self::Difference, Self::Union];

    pub fn name(self) -> &'static str {
        match self {
            Self::Intersect => "intersect",
            Self::Difference => "difference",
            Self::Union => "union",
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            Self::Intersect => "intersection",
            Self::Difference => "difference",
            Self::Union => "union",
        }
    }

    pub fn index(self) -> u8 {
        match self {
            Self::Intersect => 0,
            Self::Difference => 1,
            Self::Union => 2,
        }
    }

    pub fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::Intersect),
            1 => Some(Self::Difference),
            2 => Some(Self::Union),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Provenance {
    Detection,
    Traced {
        channel: usize,
    },
    Segmented {
        params: SegmentParams,
    },
    Imported {
        label: String,
    },
    Interop {
        file: String,
        related: Vec<String>,
    },
    Localized {
        params: LocalizationParams,
    },
    Attached {
        file: String,
        intensities: IntensitySource,
    },
    Filtered {
        source: ObjectSetId,
        criteria: Criteria,
    },
    Copied {
        source: ObjectSetId,
    },
    Edited {
        source: ObjectSetId,
        edits: Vec<SurfaceEdit>,
    },
    FilamentEdited {
        source: ObjectSetId,
        edits: Vec<FilamentEdit>,
    },
    Spines {
        source: ObjectSetId,
        edits: Vec<SpineEdit>,
    },
    SpotEdited {
        source: ObjectSetId,
        edits: Vec<SpotEdit>,
    },
    Masked {
        source: ObjectSetId,
        strokes: Vec<MaskEdit>,
    },
    Merged {
        parts: Vec<Recipe>,
    },
    Boolean {
        operator: SetOperator,
        left: ObjectSetId,
        right: ObjectSetId,
    },
    Transformed {
        source: ObjectSetId,
        pinned: Pinned,
        params: Vec<f32>,
    },
}

impl Provenance {
    pub fn algorithm(&self) -> grana_object::Algorithm {
        match self {
            Self::Detection => grana_object::Algorithm::Detection,
            Self::Traced { .. } => grana_object::Algorithm::Tracing,
            Self::Segmented { .. } => grana_object::Algorithm::Segmentation,
            Self::Imported { .. } => grana_object::Algorithm::Import,
            Self::Interop { .. } => grana_object::Algorithm::Interop,
            Self::Localized { .. } => grana_object::Algorithm::Detection,
            Self::Attached { .. } => grana_object::Algorithm::Attachment,
            Self::Filtered { .. } => grana_object::Algorithm::Filter,
            Self::Copied { .. } => grana_object::Algorithm::Copy,
            Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::Spines { .. }
            | Self::SpotEdited { .. } => grana_object::Algorithm::Edit,
            Self::Masked { .. } => grana_object::Algorithm::Mask,
            Self::Merged { .. } => grana_object::Algorithm::Merge,
            Self::Boolean { .. } => grana_object::Algorithm::Boolean,
            Self::Transformed { .. } => grana_object::Algorithm::Plugin,
        }
    }

    pub fn detection() -> Self {
        Self::Detection
    }

    pub fn traced(channel: usize) -> Self {
        Self::Traced { channel }
    }

    pub fn is_traced(&self) -> bool {
        matches!(self, Self::Traced { .. })
    }

    pub(crate) fn traced_channel(&self) -> Option<usize> {
        match self {
            Self::Traced { channel } => Some(*channel),
            _ => None,
        }
    }

    pub fn segmented(params: SegmentParams) -> Self {
        Self::Segmented { params }
    }

    pub fn imported(label: &str) -> Self {
        Self::Imported {
            label: label.to_string(),
        }
    }

    pub fn interop(file: &str, related: Vec<String>) -> Self {
        assert!(!file.trim().is_empty(), "an imported graph names its file");
        assert!(
            related.iter().all(|path| !path.trim().is_empty()),
            "a related object names its path"
        );
        Self::Interop {
            file: file.to_string(),
            related,
        }
    }

    pub fn related(&self) -> &[String] {
        match self {
            Self::Interop { related, .. } => related,
            _ => &[],
        }
    }

    pub fn localized(params: LocalizationParams) -> Self {
        Self::Localized { params }
    }

    pub fn localization_params(&self) -> Option<LocalizationParams> {
        match self {
            Self::Localized { params } => Some(*params),
            _ => None,
        }
    }

    pub fn attached(file: &str, intensities: IntensitySource) -> Self {
        Self::Attached {
            file: file.to_string(),
            intensities,
        }
    }

    pub fn segment(&self) -> Option<&SegmentParams> {
        match self {
            Self::Segmented { params } => Some(params),
            _ => None,
        }
    }

    pub fn is_imported(&self) -> bool {
        matches!(self, Self::Imported { .. })
    }

    pub fn is_attached(&self) -> bool {
        matches!(self, Self::Attached { .. })
    }

    pub fn is_external(&self) -> bool {
        matches!(
            self,
            Self::Imported { .. } | Self::Interop { .. } | Self::Attached { .. }
        )
    }

    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Imported { label } => Some(label),
            _ => None,
        }
    }

    pub fn file(&self) -> Option<&str> {
        match self {
            Self::Interop { file, .. } | Self::Attached { file, .. } => Some(file),
            _ => None,
        }
    }

    pub fn is_localized(&self) -> bool {
        matches!(self, Self::Localized { .. })
    }

    pub fn intensities(&self) -> Option<IntensitySource> {
        match self {
            Self::Attached { intensities, .. } => Some(*intensities),
            _ => None,
        }
    }

    pub fn is_merged(&self) -> bool {
        matches!(self, Self::Merged { .. })
    }

    pub fn edits(&self) -> &[SurfaceEdit] {
        match self {
            Self::Edited { edits, .. } => edits,
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Filtered { .. }
            | Self::Copied { .. }
            | Self::FilamentEdited { .. }
            | Self::Spines { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => &[],
        }
    }

    pub fn filament_edits(&self) -> &[FilamentEdit] {
        match self {
            Self::FilamentEdited { edits, .. } => edits,
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Filtered { .. }
            | Self::Copied { .. }
            | Self::Edited { .. }
            | Self::Spines { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => &[],
        }
    }

    pub fn spot_edits(&self) -> &[SpotEdit] {
        match self {
            Self::SpotEdited { edits, .. } => edits,
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Filtered { .. }
            | Self::Copied { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::Spines { .. }
            | Self::Masked { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => &[],
        }
    }

    pub fn strokes(&self) -> &[MaskEdit] {
        match self {
            Self::Masked { strokes, .. } => strokes,
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Filtered { .. }
            | Self::Copied { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::Spines { .. }
            | Self::SpotEdited { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => &[],
        }
    }

    pub fn editing(&self) -> Option<(ObjectSetId, &[SurfaceEdit])> {
        match self {
            Self::Edited { source, edits } => Some((*source, edits)),
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Filtered { .. }
            | Self::Copied { .. }
            | Self::FilamentEdited { .. }
            | Self::Spines { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => None,
        }
    }

    pub fn filament_editing(&self) -> Option<(ObjectSetId, &[FilamentEdit])> {
        match self {
            Self::FilamentEdited { source, edits } => Some((*source, edits)),
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Filtered { .. }
            | Self::Copied { .. }
            | Self::Edited { .. }
            | Self::Spines { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => None,
        }
    }

    pub fn spines(&self) -> Option<(ObjectSetId, &[SpineEdit])> {
        match self {
            Self::Spines { source, edits } => Some((*source, edits)),
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Filtered { .. }
            | Self::Copied { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => None,
        }
    }

    pub fn spot_editing(&self) -> Option<(ObjectSetId, &[SpotEdit])> {
        match self {
            Self::SpotEdited { source, edits } => Some((*source, edits)),
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Filtered { .. }
            | Self::Copied { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::Spines { .. }
            | Self::Masked { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => None,
        }
    }

    pub fn is_spot_edited(&self) -> bool {
        matches!(self, Self::SpotEdited { .. })
    }

    pub fn is_spines(&self) -> bool {
        matches!(self, Self::Spines { .. })
    }

    pub fn masking(&self) -> Option<(ObjectSetId, &[MaskEdit])> {
        match self {
            Self::Masked { source, strokes } => Some((*source, strokes)),
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Filtered { .. }
            | Self::Copied { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::Spines { .. }
            | Self::SpotEdited { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => None,
        }
    }

    pub fn boolean(&self) -> Option<(SetOperator, ObjectSetId, ObjectSetId)> {
        match self {
            Self::Boolean {
                operator,
                left,
                right,
            } => Some((*operator, *left, *right)),
            _ => None,
        }
    }

    pub fn is_boolean(&self) -> bool {
        matches!(self, Self::Boolean { .. })
    }

    pub fn transformed(&self) -> Option<(ObjectSetId, &Pinned, &[f32])> {
        match self {
            Self::Transformed {
                source,
                pinned,
                params,
            } => Some((*source, pinned, params)),
            _ => None,
        }
    }

    pub fn labelled(&self) -> bool {
        matches!(
            self,
            Self::Segmented { .. } | Self::Imported { .. } | Self::Masked { .. }
        )
    }

    pub fn source(&self) -> Option<ObjectSetId> {
        match self {
            Self::Filtered { source, .. }
            | Self::Copied { source }
            | Self::Edited { source, .. }
            | Self::FilamentEdited { source, .. }
            | Self::Spines { source, .. }
            | Self::SpotEdited { source, .. }
            | Self::Masked { source, .. }
            | Self::Transformed { source, .. } => Some(*source),
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. } => None,
        }
    }

    pub fn criteria(&self) -> Option<&Criteria> {
        match self {
            Self::Filtered { criteria, .. } => Some(criteria),
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Copied { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::Spines { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => None,
        }
    }

    pub fn parts(&self) -> &[Recipe] {
        match self {
            Self::Merged { parts } => parts,
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Filtered { .. }
            | Self::Copied { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::Spines { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => &[],
        }
    }

    pub(crate) fn scaled(&self, stretch: Stretch) -> Result<Self, grana_base::fault::Fault> {
        Ok(match self {
            Self::Segmented { params } => Self::Segmented {
                params: params.scaled(stretch)?,
            },
            Self::Filtered { source, criteria } => match criteria.migrate(stretch) {
                Some(criteria) => Self::Filtered {
                    source: *source,
                    criteria,
                },
                None => Self::Copied { source: *source },
            },
            Self::Merged { parts } => Self::Merged {
                parts: parts
                    .iter()
                    .map(|part| part.scaled(stretch))
                    .collect::<Result<Vec<_>, grana_base::fault::Fault>>()?,
            },
            Self::Detection
            | Self::Traced { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Copied { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::Spines { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => self.clone(),
        })
    }

    pub fn references(&self, set: ObjectSetId) -> bool {
        match self {
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. } => false,
            Self::Filtered { source, .. }
            | Self::Copied { source }
            | Self::Edited { source, .. }
            | Self::FilamentEdited { source, .. }
            | Self::Spines { source, .. }
            | Self::SpotEdited { source, .. }
            | Self::Masked { source, .. }
            | Self::Transformed { source, .. } => *source == set,
            Self::Boolean { left, right, .. } => *left == set || *right == set,
            Self::Merged { parts } => parts.iter().any(|part| part.provenance().references(set)),
        }
    }

    pub fn depends_on(&self, set: ObjectSetId) -> bool {
        match self {
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Copied { .. } => false,
            Self::Filtered { source, .. }
            | Self::Edited { source, .. }
            | Self::FilamentEdited { source, .. }
            | Self::Spines { source, .. }
            | Self::SpotEdited { source, .. }
            | Self::Masked { source, .. }
            | Self::Transformed { source, .. } => *source == set,
            Self::Boolean { left, right, .. } => *left == set || *right == set,
            Self::Merged { parts } => parts.iter().any(|part| part.provenance().depends_on(set)),
        }
    }

    pub(crate) fn forget_copied(&mut self, removed: &[ObjectSetId]) {
        match self {
            Self::Copied { source } if removed.contains(source) => *self = Self::Detection,
            Self::Edited { source, .. } if removed.contains(source) => *self = Self::Detection,
            Self::FilamentEdited { source, .. } if removed.contains(source) => {
                *self = Self::Detection
            }
            Self::Spines { source, .. } if removed.contains(source) => *self = Self::Detection,
            Self::SpotEdited { source, .. } if removed.contains(source) => *self = Self::Detection,
            Self::Masked { source, .. } if removed.contains(source) => *self = Self::Detection,
            Self::Boolean { left, right, .. }
                if removed.contains(left) || removed.contains(right) =>
            {
                *self = Self::Detection
            }
            Self::Transformed { source, .. } if removed.contains(source) => *self = Self::Detection,
            Self::Merged { parts } => {
                for part in parts {
                    part.provenance.forget_copied(removed);
                }
            }
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. }
            | Self::Filtered { .. }
            | Self::Copied { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::Spines { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Boolean { .. }
            | Self::Transformed { .. } => {}
        }
    }

    pub fn sources(&self) -> Vec<ObjectSetId> {
        let mut sources = Vec::new();
        self.collect_sources(&mut sources);
        sources
    }

    fn collect_sources(&self, sources: &mut Vec<ObjectSetId>) {
        match self {
            Self::Detection
            | Self::Traced { .. }
            | Self::Segmented { .. }
            | Self::Imported { .. }
            | Self::Interop { .. }
            | Self::Localized { .. }
            | Self::Attached { .. } => {}
            Self::Filtered { source, .. }
            | Self::Copied { source }
            | Self::Edited { source, .. }
            | Self::FilamentEdited { source, .. }
            | Self::Spines { source, .. }
            | Self::SpotEdited { source, .. }
            | Self::Masked { source, .. }
            | Self::Transformed { source, .. } => sources.push(*source),
            Self::Boolean { left, right, .. } => {
                sources.push(*left);
                sources.push(*right);
            }
            Self::Merged { parts } => {
                for part in parts {
                    part.provenance().collect_sources(sources);
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    name: String,
    channel: usize,
    params: ObjectParams,
    seeds: Seeds,
    curation: Curation,
    provenance: Provenance,
}

impl Recipe {
    pub fn new(
        name: String,
        channel: usize,
        params: ObjectParams,
        seeds: Seeds,
        curation: Curation,
        provenance: Provenance,
    ) -> Self {
        assert!(
            !name.trim().is_empty(),
            "a merged part names its object set"
        );
        match &seeds {
            Seeds::Points(frames) => {
                assert!(
                    params.kind() == ObjectKind::Surfaces
                        || params.kind() == ObjectKind::Filaments
                        || frames.iter().all(Vec::is_empty),
                    "only a surface or filament part carries seed points"
                );
                assert!(
                    frames
                        .iter()
                        .flatten()
                        .all(|seed| seed.iter().all(|value| value.is_finite())),
                    "a merged part seeds finite points"
                );
            }
            Seeds::Source(_) => assert!(
                matches!(
                    params.kind(),
                    ObjectKind::Surfaces | ObjectKind::Cells | ObjectKind::Filaments
                ),
                "only a surface, cell or filament part seeds from another object set"
            ),
        }
        Self {
            name,
            channel,
            params,
            seeds,
            curation,
            provenance,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn channel(&self) -> usize {
        self.channel
    }

    pub fn kind(&self) -> ObjectKind {
        self.params.kind()
    }

    pub fn params(&self) -> ObjectParams {
        self.params
    }

    pub fn seeds(&self) -> &Seeds {
        &self.seeds
    }

    pub fn curation(&self) -> &Curation {
        &self.curation
    }

    pub fn provenance(&self) -> &Provenance {
        &self.provenance
    }

    pub(crate) fn scaled(&self, stretch: Stretch) -> Result<Self, grana_base::fault::Fault> {
        Ok(Self {
            name: self.name.clone(),
            channel: self.channel,
            params: self.params.scaled(stretch),
            seeds: self.seeds.scaled(stretch),
            curation: self.curation.scaled(stretch),
            provenance: self.provenance.scaled(stretch)?,
        })
    }

    pub(crate) fn forget_copied(&mut self, removed: &[ObjectSetId]) {
        if let Seeds::Source(source) = &self.seeds
            && removed.contains(source)
        {
            self.seeds = Seeds::Points(Vec::new());
        }
        self.provenance.forget_copied(removed);
    }
}
