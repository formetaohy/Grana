use grana_core::Space;
use grana_measure::{
    Aggregate, CLASS_KEY, CLASS_LABEL, ChildField, ChildMetric, ColocMetric, Column, Grouping,
    Kind, Measurement, NEIGHBOUR_LABEL, OBJECT_KEY, PROBABILITY_KEY, PROBABILITY_LABEL,
    RelationField, TrackMeasurement, Unit, channel_keys, neighbour_key,
};

use crate::external::ExternalColumn;
use crate::formula::FormulaColumn;
use crate::object::ObjectKind;
use crate::object_set::ObjectSet;
use crate::scene::Scene;
use crate::state::{SceneState, SetState};

struct RelationMeta {
    key: String,
    target: String,
    shift: i32,
}

struct ChildMeta {
    key: String,
    name: String,
    fields: Vec<ChildField>,
}

struct Meta<'a> {
    kind: ObjectKind,
    channels: Vec<String>,
    space: Space,
    contours: bool,
    relations: Vec<RelationMeta>,
    children: Vec<ChildMeta>,
    external: &'a [ExternalColumn],
    formulas: &'a [FormulaColumn],
    classes: Option<&'a [String]>,
    grouping: &'a Grouping,
    coloc: Option<&'a grana_measure::ObjectColoc>,
}

fn kind_of(kind: ObjectKind) -> Kind {
    match kind {
        ObjectKind::Spots => Kind::Spots,
        ObjectKind::Surfaces => Kind::Surfaces,
        ObjectKind::Filaments => Kind::Filaments,
        ObjectKind::Spines => Kind::Spines,
        ObjectKind::Cells => Kind::Cells,
    }
}

fn measurements(kind: ObjectKind, channels: usize, contours: bool) -> Vec<Measurement> {
    kind_of(kind)
        .measurements(channels)
        .into_iter()
        .filter(|measurement| {
            contours
                || kind != ObjectKind::Spots
                || !matches!(measurement, Measurement::Area | Measurement::Perimeter)
        })
        .collect()
}

fn child_fields(kind: ObjectKind, channels: usize) -> Vec<ChildField> {
    let metrics = kind
        .measurements(channels)
        .into_iter()
        .filter_map(ChildMetric::of)
        .collect::<Vec<_>>();
    ChildField::fields(&metrics)
}

fn object_catalog(meta: &Meta<'_>) -> Vec<Column> {
    let channels = &meta.channels;
    let keys = channel_keys(channels);
    let space = meta.space;
    let mut columns = vec![
        Column::new("frame", "frame", Unit::Count, 0),
        Column::new("time", "time_s", Unit::Second, 3),
        Column::new("object", OBJECT_KEY, Unit::Count, 0),
        Column::new("label", "label", Unit::Count, 0),
        Column::new("track", "track", Unit::Count, 0),
    ];
    let measured = measurements(meta.kind, channels.len(), meta.contours);
    for measurement in &measured {
        columns.push(measurement.column(channels, &keys).with_unit(space));
    }
    for relation in &meta.relations {
        for field in RelationField::ALL {
            columns.push(
                field
                    .column(&relation.key, &relation.target, relation.shift)
                    .with_unit(space),
            );
        }
    }
    for child in &meta.children {
        for field in &child.fields {
            columns.push(
                field
                    .column(&child.key, &child.name, channels, &keys)
                    .with_unit(space),
            );
        }
    }
    columns.push(
        Column::new(NEIGHBOUR_LABEL, neighbour_key(), Unit::Micrometer, 3)
            .possibly_absent()
            .with_unit(space),
    );
    if let Some(coloc) = meta.coloc {
        for metric in ColocMetric::ALL {
            columns.push(metric.column(coloc.pair(), channels, &keys));
        }
    }
    for column in meta.external {
        if columns.iter().any(|held| held.key() == column.key()) {
            continue;
        }
        if let Some(categories) = column.categories() {
            columns.push(Column::categorical(
                column.label(),
                column.key(),
                categories.to_vec(),
            ));
        } else {
            columns.push(Column::new(column.label(), column.key(), column.unit(), 3));
        }
    }
    let grouped = match meta.grouping {
        Grouping::Threshold(_) => false,
        Grouping::Quantile(quantile) => measured.contains(&quantile.measurement()),
        Grouping::Category { column } => meta
            .external
            .iter()
            .any(|held| held.key() == column && held.is_categorical()),
        Grouping::Rules(_) => true,
    };
    if grouped {
        columns.push(meta.grouping.column());
    }
    for formula in meta.formulas {
        columns.push(Column::new(formula.label(), formula.key(), Unit::Count, 3).prominent());
    }
    if let Some(classes) = meta.classes {
        columns.push(Column::categorical(
            CLASS_LABEL,
            CLASS_KEY,
            classes.to_vec(),
        ));
        columns.push(Column::new(
            PROBABILITY_LABEL,
            PROBABILITY_KEY,
            Unit::Count,
            3,
        ));
        for (class, name) in classes.iter().enumerate() {
            columns.push(Column::new(
                format!("{PROBABILITY_LABEL} · {name}"),
                format!("{PROBABILITY_KEY}_{class}"),
                Unit::Count,
                3,
            ));
        }
    }
    columns
}

fn track_catalog(meta: &Meta<'_>, aggregate: Aggregate) -> Vec<Column> {
    let channels = &meta.channels;
    let keys = channel_keys(channels);
    let space = meta.space;
    let mut columns = TrackMeasurement::ALL
        .iter()
        .map(|field| field.column().with_unit(space))
        .collect::<Vec<_>>();
    let measured = measurements(meta.kind, channels.len(), meta.contours)
        .into_iter()
        .filter(|measurement| measurement.aggregates())
        .collect::<Vec<_>>();
    for measurement in &measured {
        let base = measurement.aggregate_column(channels, &keys, aggregate);
        columns.push(
            Column::new(
                format!("{} · {}", base.label(), aggregate.name()),
                base.key(),
                base.unit().in_space(space),
                base.decimals(),
            )
            .possibly_absent(),
        );
    }
    for relation in &meta.relations {
        for field in RelationField::CONTINUOUS {
            let base = field.column(&relation.key, &relation.target, relation.shift);
            let key = format!("{}_{}", base.key(), aggregate.key());
            columns.push(Column::new(
                format!("{} · {}", base.label(), aggregate.name()),
                key,
                base.unit().in_space(space),
                base.decimals(),
            ));
        }
    }
    columns.push(Column::new(
        format!("{NEIGHBOUR_LABEL} · {}", aggregate.name()),
        format!("{}_{}", neighbour_key(), aggregate.key()),
        Unit::Micrometer.in_space(space),
        3,
    ));
    if let Some(coloc) = meta.coloc {
        for metric in ColocMetric::ALL {
            columns.push(metric.column(coloc.pair(), channels, &keys));
        }
    }
    for column in meta.external {
        if columns.iter().any(|held| held.key() == column.key()) {
            continue;
        }
        if let Some(categories) = column.categories() {
            columns.push(Column::categorical(
                column.label(),
                column.key(),
                categories.to_vec(),
            ));
        } else {
            columns.push(Column::new(column.label(), column.key(), column.unit(), 3));
        }
    }
    for formula in meta.formulas {
        columns.push(Column::new(formula.label(), formula.key(), Unit::Count, 3).prominent());
    }
    if let Some(classes) = meta.classes {
        columns.push(Column::categorical(
            CLASS_LABEL,
            CLASS_KEY,
            classes.to_vec(),
        ));
        columns.push(Column::new(
            format!("{PROBABILITY_LABEL} {}", aggregate.name()),
            format!("{PROBABILITY_KEY}_{}", aggregate.key()),
            Unit::Count,
            3,
        ));
        for (class, name) in classes.iter().enumerate() {
            columns.push(Column::new(
                format!("{PROBABILITY_LABEL} {} · {name}", aggregate.name()),
                format!("{PROBABILITY_KEY}_{class}_{}", aggregate.key()),
                Unit::Count,
                3,
            ));
        }
    }
    columns
}

fn scene_meta<'a>(scene: &'a Scene, set: &'a ObjectSet) -> Meta<'a> {
    let channels = scene.dataset.channels()[..set.measured_channels()]
        .iter()
        .map(|channel| channel.name().to_string())
        .collect::<Vec<_>>();
    let relations = set
        .relations()
        .iter()
        .map(|relation| RelationMeta {
            key: relation.key().to_string(),
            target: scene
                .objects
                .get(relation.target())
                .map_or_else(|| "target".to_string(), |target| target.name().to_string()),
            shift: relation.shift(),
        })
        .collect();
    let children = scene
        .objects
        .child_sets(set.id())
        .into_iter()
        .filter_map(|id| scene.objects.get(id))
        .map(|child| ChildMeta {
            key: child.key().as_str().to_string(),
            name: child.name().to_string(),
            fields: child.child_fields(),
        })
        .collect();
    Meta {
        kind: set.kind(),
        channels,
        space: scene.space(),
        contours: set.has_contours(),
        relations,
        children,
        external: set.external_columns(),
        formulas: set.formula_columns(),
        classes: set.classifier().map(|classifier| classifier.classes()),
        grouping: set.grouping(),
        coloc: set.object_coloc(),
    }
}

pub(crate) fn object_columns(scene: &Scene, set: &ObjectSet) -> Vec<Column> {
    object_catalog(&scene_meta(scene, set))
}

pub(crate) fn scene_track_columns(scene: &Scene, set: &ObjectSet) -> Vec<Column> {
    let meta = scene_meta(scene, set);
    let mut columns = Vec::new();
    for aggregate in Aggregate::ALL {
        for column in track_catalog(&meta, aggregate) {
            if !columns
                .iter()
                .any(|held: &Column| held.key() == column.key())
            {
                columns.push(column);
            }
        }
    }
    columns
}

fn state_meta<'a>(state: &'a SceneState, set: &'a SetState, channels: Vec<String>) -> Meta<'a> {
    let relations = set
        .relations()
        .iter()
        .map(|relation| RelationMeta {
            key: relation.key().to_string(),
            target: state
                .sets()
                .iter()
                .find(|candidate| candidate.id() == relation.target())
                .map_or_else(|| "target".to_string(), |target| target.name().to_string()),
            shift: relation.shift(),
        })
        .collect();
    let measured = set
        .frames()
        .iter()
        .flatten()
        .map(crate::frame::Frame::intensity_channels)
        .next()
        .unwrap_or(channels.len())
        .min(channels.len());
    let channels = channels[..measured].to_vec();
    let count = channels.len();
    let children = state
        .sets()
        .iter()
        .filter(|child| {
            child.id() != set.id()
                && child
                    .relations()
                    .iter()
                    .any(|relation| relation.target() == set.id() && relation.shift() == 0)
        })
        .map(|child| ChildMeta {
            key: child.key().as_str().to_string(),
            name: child.name().to_string(),
            fields: child_fields(child.kind(), count),
        })
        .collect();
    let contours = set
        .frames()
        .iter()
        .flatten()
        .any(crate::frame::Frame::has_contours);
    Meta {
        kind: set.kind(),
        channels,
        space: Space::Physical,
        contours,
        relations,
        children,
        external: set.external(),
        formulas: set.formulas(),
        classes: set
            .classifier()
            .as_ref()
            .map(|classifier| classifier.classes.as_slice()),
        grouping: set.grouping(),
        coloc: set.object_coloc(),
    }
}

pub(crate) fn state_object_columns(
    state: &SceneState,
    set: &SetState,
    channels: &[String],
) -> Vec<Column> {
    object_catalog(&state_meta(state, set, channels.to_vec()))
}

pub(crate) fn state_track_columns_all(
    state: &SceneState,
    set: &SetState,
    channels: &[String],
) -> Vec<Column> {
    let meta = state_meta(state, set, channels.to_vec());
    let mut columns = Vec::new();
    for aggregate in Aggregate::ALL {
        for column in track_catalog(&meta, aggregate) {
            if !columns
                .iter()
                .any(|held: &Column| held.key() == column.key())
            {
                columns.push(column);
            }
        }
    }
    columns
}

pub(crate) fn scene_track_aggregate(scene: &Scene, set: &ObjectSet, key: &str) -> Aggregate {
    let meta = scene_meta(scene, set);
    let mean = track_catalog(&meta, Aggregate::MEAN);
    let mean_keys = mean
        .iter()
        .map(|column| column.key())
        .collect::<std::collections::HashSet<_>>();
    let Some((base, aggregate)) = Aggregate::ALL
        .into_iter()
        .filter(|aggregate| *aggregate != Aggregate::MEAN)
        .find_map(|aggregate| {
            key.strip_suffix(&format!("_{}", aggregate.key()))
                .map(|base| (base, aggregate))
        })
    else {
        return Aggregate::MEAN;
    };
    let suffix = format!("{base}_mean");
    if mean_keys.contains(suffix.as_str()) {
        aggregate
    } else {
        Aggregate::MEAN
    }
}
