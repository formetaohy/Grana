use std::collections::HashMap;
use std::sync::Arc;

use grana_measure::{
    Aggregate, Child, ChildField, ColocMetric, Column, Frame, FrameSource, Group, Grouping, Kind,
    Measured, Measurement, ObjectColoc, Objects, RelationRow, Table, Unit, channel_keys,
};
use grana_object::{RelationFrame, TrackSet};
use grana_volume::Space;

use crate::object::{ObjectFrame, ObjectKind};
use crate::object_set::ObjectSetId;
use crate::objects::members_of;
use crate::scene::Scene;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeasureKey {
    set: ObjectSetId,
    revision: u64,
    group: Group,
    aggregate: Aggregate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BasisKey {
    set: ObjectSetId,
    revision: u64,
}

impl MeasureKey {
    pub fn of(scene: &Scene, set: ObjectSetId, group: Group, aggregate: Aggregate) -> Option<Self> {
        Some(Self {
            set,
            revision: scene.table_revision(set)?,
            group,
            aggregate,
        })
    }

    pub(crate) fn basis(self) -> BasisKey {
        BasisKey {
            set: self.set,
            revision: self.revision,
        }
    }

    pub fn group(self) -> Group {
        self.group
    }

    pub fn aggregate(self) -> Aggregate {
        self.aggregate
    }
}

struct RelationSource {
    key: String,
    target: String,
    shift: i32,
    frames: Vec<Option<Arc<RelationFrame>>>,
}

struct ChildSource {
    key: String,
    name: String,
    fields: Vec<ChildField>,
    frames: Vec<Option<Arc<ObjectFrame>>>,
    members: Vec<Option<Arc<RelationFrame>>>,
}

struct TableSource {
    kind: Kind,
    channels: Vec<String>,
    space: Space,
    step: f32,
    relations: Vec<RelationSource>,
    children: Vec<ChildSource>,
    frames: Vec<Option<Arc<ObjectFrame>>>,
}

impl FrameSource for TableSource {
    fn frames(&self) -> u32 {
        self.frames.len() as u32
    }

    fn kind(&self) -> Kind {
        self.kind
    }

    fn has_contours(&self) -> bool {
        self.frames.iter().flatten().any(|frame| {
            frame
                .spots()
                .is_some_and(|set| set.polygons().iter().any(Option::is_some))
        })
    }

    fn channels(&self) -> &[String] {
        &self.channels
    }

    fn space(&self) -> Space {
        self.space
    }

    fn step(&self) -> f32 {
        self.step
    }

    fn relations(&self) -> Vec<RelationRow<'_>> {
        self.relations
            .iter()
            .map(|relation| RelationRow::new(&relation.key, &relation.target, relation.shift, None))
            .collect()
    }

    fn children(&self) -> Vec<Child<'_>> {
        self.children
            .iter()
            .map(|child| Child::new(&child.key, &child.name, child.fields.clone(), None, None))
            .collect()
    }

    fn visit(&self, time: u32, visit: &mut dyn FnMut(Frame<'_>)) {
        let Some(objects) = self.frames.get(time as usize).cloned().flatten() else {
            return;
        };
        let relation_frames = self
            .relations
            .iter()
            .map(|relation| relation.frames.get(time as usize).cloned().flatten())
            .collect::<Vec<Option<Arc<RelationFrame>>>>();
        let relations = self
            .relations
            .iter()
            .zip(&relation_frames)
            .map(|(relation, frame)| {
                RelationRow::new(
                    &relation.key,
                    &relation.target,
                    relation.shift,
                    frame.as_deref(),
                )
            })
            .collect::<Vec<_>>();
        let child_frames = self
            .children
            .iter()
            .map(|child| child.frames.get(time as usize).cloned().flatten())
            .collect::<Vec<Option<Arc<ObjectFrame>>>>();
        let children = self
            .children
            .iter()
            .zip(&child_frames)
            .map(|(child, frame)| {
                let members = frame.as_ref().and_then(|frame| {
                    child
                        .members
                        .get(time as usize)
                        .and_then(Option::as_deref)
                        .filter(|relation| relation.sources() == frame.ids())
                        .map(members_of)
                });
                Child::new(
                    &child.key,
                    &child.name,
                    child.fields.clone(),
                    frame.as_ref().map(|frame| frame.objects()),
                    members,
                )
            })
            .collect::<Vec<_>>();
        visit(Frame::new(time, objects.objects(), &relations, &children));
    }
}

pub struct TableRequest {
    key: MeasureKey,
    source: TableSource,
    tracks: Option<TrackSet>,
    frame_interval: f32,
    classifier: Option<grana_measure::Classifier>,
    external: Vec<crate::ExternalColumn>,
    formulas: Vec<crate::FormulaColumn>,
    grouping: Grouping,
    coloc: Option<Arc<ObjectColoc>>,
    basis: Option<Arc<Table>>,
    retained: Vec<String>,
    plugin: Option<(grana_plugin_api::Pinned, Vec<f32>)>,
}

pub enum TableRequestOutcome {
    Ready(Box<TableRequest>),
    Missing,
    Ungrouped,
}

impl TableRequest {
    pub fn available(scene: &Scene, id: ObjectSetId, group: Group) -> bool {
        let Some(set) = scene.objects.get(id) else {
            return false;
        };
        match group {
            Group::Track => set.track_style().is_some(),
            Group::Molecule => crate::measure::molecule_grouping(scene, id),
            Group::Object | Group::Timepoint => true,
        }
    }

    pub fn of(
        scene: &Scene,
        id: ObjectSetId,
        group: Group,
        aggregate: Aggregate,
    ) -> Result<TableRequestOutcome, grana_i18n::Fault> {
        let Some(set) = scene.objects.get(id) else {
            return Ok(TableRequestOutcome::Missing);
        };
        match group {
            Group::Track if set.track_style().is_none() => {
                return Ok(TableRequestOutcome::Ungrouped);
            }
            Group::Molecule if !crate::measure::molecule_grouping(scene, id) => {
                return Ok(TableRequestOutcome::Ungrouped);
            }
            _ => {}
        }
        let relations = set
            .relations()
            .iter()
            .map(|relation| RelationSource {
                key: relation.key().to_string(),
                target: scene
                    .objects
                    .get(relation.target())
                    .map_or_else(|| "target".to_string(), |target| target.name().to_string()),
                shift: relation.shift(),
                frames: relation.shared_frames().to_vec(),
            })
            .collect();
        let children = match group {
            Group::Object => {
                let mut held = Vec::new();
                for child in scene.objects.child_sets(id) {
                    if let Some(source) = child_source(&scene.objects, id, child)? {
                        held.push(source);
                    }
                }
                held
            }
            Group::Track | Group::Timepoint | Group::Molecule => Vec::new(),
        };
        let channels = scene.dataset.channels()[..set.measured_channels()]
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>();
        let key = MeasureKey::of(scene, id, group, aggregate)
            .expect("a present object set carries a table revision");
        let plain = set.plain_source();
        let mut owned = Vec::with_capacity(plain.frames() as usize);
        for time in 0..plain.frames() {
            owned.push(plain.frame(time)?);
        }
        Ok(TableRequestOutcome::Ready(Box::new(Self {
            key,
            source: TableSource {
                kind: kind_of(set.kind()),
                channels,
                space: scene.space(),
                step: set.sholl_step(),
                relations,
                children,
                frames: owned,
            },
            tracks: set.tracks().map(|layer| layer.set().clone()),
            frame_interval: scene.dataset.frame_interval(),
            classifier: set.classifier().cloned(),
            external: set.external_columns().to_vec(),
            formulas: set.formula_columns().to_vec(),
            grouping: set.grouping().clone(),
            coloc: set.shared_object_coloc(),
            basis: None,
            retained: Vec::new(),
            plugin: None,
        })))
    }

    pub(crate) fn with_basis(mut self, basis: Arc<Table>) -> Self {
        self.basis = Some(basis);
        self
    }

    pub(crate) fn with_retained(mut self, retained: Vec<String>) -> Self {
        self.retained = retained;
        self
    }

    pub fn with_plugin(mut self, plugin: Option<(grana_plugin_api::Pinned, Vec<f32>)>) -> Self {
        self.plugin = plugin;
        self
    }

    pub fn key(&self) -> MeasureKey {
        self.key
    }

    pub fn build(self) -> Result<Table, grana_i18n::Fault> {
        let Self {
            key,
            source,
            tracks,
            frame_interval,
            classifier,
            external,
            formulas,
            grouping,
            coloc,
            basis,
            retained,
            plugin,
        } = self;
        let keys = channel_keys(source.channels());
        let source: Arc<dyn FrameSource> = Arc::new(source);
        let tracks = tracks.map(Arc::new);
        let group = key.group();
        let aggregate = key.aggregate();
        let mut table = Table::build(
            Arc::clone(&source),
            tracks.clone(),
            frame_interval,
            group,
            aggregate,
            basis,
        );
        if let Some(classifier) = &classifier {
            match group {
                Group::Object => {
                    let classes = classifier.class_codes(&table, &keys);
                    table = table.with_column(classifier.class_column(), classes);
                    let probabilities = classifier.scores(&table, &keys);
                    table = table.with_column(classifier.probability_column(), probabilities);
                }
                Group::Track | Group::Timepoint | Group::Molecule => {
                    let classes = aggregate_classes(
                        source.as_ref(),
                        tracks.as_deref(),
                        group,
                        &table,
                        classifier,
                    );
                    table = table.with_column(classifier.class_column(), classes);
                    let column = classifier.aggregate_column(aggregate);
                    let values = aggregate_scores(
                        source.as_ref(),
                        tracks.as_deref(),
                        aggregate,
                        group,
                        &table,
                        classifier,
                    );
                    table = table.with_column(column, values);
                }
            }
        }
        if let Some(coloc) = &coloc {
            for metric in ColocMetric::ALL {
                let column = metric.column(coloc.pair(), source.channels(), &keys);
                let values = match group {
                    Group::Object => {
                        let mut values = vec![Measured::ABSENT; table.rows()];
                        source.visit_all(&mut |frame: Frame<'_>| {
                            for object in 0..frame.objects().count() {
                                let Some(row) = table.row_of_object(frame.time(), object) else {
                                    continue;
                                };
                                values[row as usize] = coloc
                                    .metric(frame.time(), object, metric)
                                    .map_or(Measured::ABSENT, |value| Measured::new(value, 1));
                            }
                        });
                        values
                    }
                    Group::Track | Group::Timepoint | Group::Molecule => aggregate_coloc(
                        source.as_ref(),
                        tracks.as_deref(),
                        aggregate,
                        group,
                        &table,
                        coloc,
                        metric,
                    ),
                };
                table = table.with_column(column, values);
            }
        }
        for column in &external {
            if table.column(column.key()).is_some() {
                continue;
            }
            if let Some(categories) = column.categories() {
                let values = match group {
                    Group::Object => {
                        let mut values = vec![Measured::ABSENT; table.rows()];
                        source.visit_all(&mut |frame: Frame<'_>| {
                            for object in 0..frame.objects().count() {
                                let id = frame.objects().id(object);
                                if let Some(code) = column.code(id)
                                    && let Some(row) = table.row_of_object(frame.time(), object)
                                {
                                    values[row as usize] = Measured::new(f64::from(code), 1);
                                }
                            }
                        });
                        values
                    }
                    Group::Track | Group::Timepoint | Group::Molecule => aggregate_categories(
                        source.as_ref(),
                        tracks.as_deref(),
                        group,
                        &table,
                        column,
                    ),
                };
                table = table.with_column(
                    Column::categorical(column.label(), column.key(), categories.to_vec()),
                    values,
                );
                continue;
            }
            let values = match group {
                Group::Object => {
                    let mut values = vec![Measured::ABSENT; table.rows()];
                    source.visit_all(&mut |frame: Frame<'_>| {
                        for object in 0..frame.objects().count() {
                            let id = frame.objects().id(object);
                            if let Some(value) = column.value(id)
                                && let Some(row) = table.row_of_object(frame.time(), object)
                            {
                                values[row as usize] = Measured::new(value, 1);
                            }
                        }
                    });
                    values
                }
                Group::Track | Group::Timepoint | Group::Molecule => aggregate_external(
                    source.as_ref(),
                    tracks.as_deref(),
                    aggregate,
                    group,
                    &table,
                    column,
                ),
            };
            table = table.with_column(
                Column::new(column.label(), column.key(), column.unit(), 3),
                values,
            );
        }
        if group == Group::Object
            && let Some((column, classes)) = grouping.apply(&table, &keys)
        {
            table = table.with_column(column, classes);
        }
        for formula in &formulas {
            let key = formula.key();
            if table.column(key).is_some() {
                return Err(grana_i18n::Fault::FormulaDuplicate {
                    key: key.to_string(),
                });
            }
            let dependencies = formula.formula().keys();
            let mut columns = Vec::with_capacity(dependencies.len());
            for dependency in dependencies {
                let Some(column) = table.column(dependency) else {
                    return Err(grana_i18n::Fault::FormulaMissing {
                        key: dependency.clone(),
                    });
                };
                columns.push(table.materialize(column));
            }
            let mut values = Vec::with_capacity(table.rows());
            for row in 0..table.rows() {
                let mut inputs = Vec::with_capacity(columns.len());
                let mut support = u32::MAX;
                let mut present = true;
                for column in &columns {
                    let measured = column[row];
                    inputs.push(measured.present());
                    match measured.present() {
                        Some(_) => support = support.min(measured.support()),
                        None => present = false,
                    }
                }
                let measured = if present {
                    formula
                        .formula()
                        .evaluate(&inputs)
                        .map_or(Measured::ABSENT, |value| {
                            Measured::new(value, if support == u32::MAX { 1 } else { support })
                        })
                } else {
                    Measured::ABSENT
                };
                values.push(measured);
            }
            table = table.with_column(
                Column::new(formula.label(), key, Unit::Count, 3).prominent(),
                values,
            );
        }
        let plugin_values = match &plugin {
            None => None,
            Some((_, _)) if group != Group::Object => {
                return Err(grana_i18n::Fault::external(
                    "a plugin measure needs the object grouping".to_string(),
                ));
            }
            Some((pinned, params)) => Some((
                pinned.clone(),
                plugin_values(&table, &keys, pinned, params)?,
            )),
        };
        let resident = if retained.is_empty() {
            crate::measure::default_retained(&table)
        } else {
            retained
                .iter()
                .filter_map(|key| table.column(key))
                .collect()
        };
        table.retain(resident.iter().copied());
        table.materialize_many(&resident);
        if let Some((pinned, values)) = plugin_values {
            let label = pinned.name().to_string();
            let key = format!(
                "plugin_{}",
                label
                    .chars()
                    .map(|character| {
                        if character.is_ascii_alphanumeric() {
                            character
                        } else {
                            '_'
                        }
                    })
                    .collect::<String>()
            );
            table = table.with_column(Column::new(label, key, Unit::Count, 3), values);
        }
        Ok(table)
    }
}

fn plugin_values(
    table: &Table,
    keys: &[String],
    pinned: &grana_plugin_api::Pinned,
    params: &[f32],
) -> Result<Vec<Measured>, grana_i18n::Fault> {
    let invalid = |detail: String| grana_i18n::Fault::external(detail);
    let runtime = grana_plugin_api::installed()
        .ok_or_else(|| invalid("the plugin runtime is not installed".to_string()))?;
    let column = |key: &str| {
        table
            .column(key)
            .ok_or_else(|| invalid(format!("the measuring table has no {key} column")))
            .map(|column| table.materialize(column))
    };
    let ids = column("object")?;
    let frames = column("frame")?;
    let mut positions = Vec::with_capacity(3);
    for axis in 0..3 {
        positions.push(column(&Measurement::Position(axis).key(keys))?);
    }
    let volumes = match table.column(&Measurement::Volume.key(keys)) {
        Some(volume) => table.materialize(volume),
        None => {
            let diameters = column(&Measurement::Diameter.key(keys))?;
            diameters
                .iter()
                .map(|measured| {
                    measured
                        .present()
                        .map_or(grana_measure::Measured::ABSENT, |diameter| {
                            grana_measure::Measured::new(
                                std::f64::consts::PI / 6.0 * diameter * diameter * diameter,
                                1,
                            )
                        })
                })
                .collect::<Vec<_>>()
                .into()
        }
    };
    let volumes: &[Measured] = &volumes;
    let mut rows = Vec::with_capacity(table.rows());
    for row in 0..table.rows() {
        let value = |values: &[Measured], name: &str| -> Result<f64, grana_i18n::Fault> {
            values[row]
                .present()
                .ok_or_else(|| invalid(format!("the measuring table lacks a {name} at row {row}")))
        };
        let id = value(&ids, "object")?;
        let frame = value(&frames, "frame")?;
        let position = [
            value(&positions[0], "position")? as f32,
            value(&positions[1], "position")? as f32,
            value(&positions[2], "position")? as f32,
        ];
        rows.push(grana_plugin_api::MeasureRow {
            id: id as u64,
            frame: frame as u32,
            position,
            volume: value(volumes, "volume")? as f32,
        });
    }
    let measured = runtime
        .measure(pinned, &rows, params)
        .map_err(|failure| invalid(failure.to_string()))?;
    Ok(measured
        .into_iter()
        .map(|value| Measured::new(f64::from(value), 1))
        .collect())
}

fn aggregate_external(
    source: &dyn FrameSource,
    tracks: Option<&TrackSet>,
    aggregate: Aggregate,
    group: Group,
    table: &Table,
    column: &crate::ExternalColumn,
) -> Vec<Measured> {
    match group {
        Group::Object => Vec::new(),
        Group::Track => {
            let Some(tracks) = tracks else {
                return Vec::new();
            };
            let mut collected = vec![Vec::<f64>::new(); tracks.len()];
            source.visit_all(&mut |frame: Frame<'_>| {
                for object in 0..frame.objects().count() {
                    let Some(track) = tracks.track_at(frame.time(), frame.objects().id(object))
                    else {
                        continue;
                    };
                    let Some(row) = table.row_of_track(track) else {
                        continue;
                    };
                    if let Some(value) = column.value(frame.objects().id(object)) {
                        collected[row as usize].push(value);
                    }
                }
            });
            collected
                .iter()
                .map(|values| aggregate.apply(values))
                .collect()
        }
        Group::Timepoint => {
            let rows = (0..table.rows())
                .filter_map(|row| table.observation(row).time().map(|time| (time, row)))
                .collect::<HashMap<_, _>>();
            let mut collected = vec![Vec::<f64>::new(); table.rows()];
            source.visit_all(&mut |frame: Frame<'_>| {
                let Some(row) = rows.get(&frame.time()).copied() else {
                    return;
                };
                let values = &mut collected[row];
                for object in 0..frame.objects().count() {
                    if let Some(value) = column.value(frame.objects().id(object)) {
                        values.push(value);
                    }
                }
            });
            collected
                .iter()
                .map(|values| aggregate.apply(values))
                .collect()
        }
        Group::Molecule => aggregate_members(source, aggregate, table, |_, objects, index| {
            column.value(objects.id(index))
        }),
    }
}

fn aggregate_categories(
    source: &dyn FrameSource,
    tracks: Option<&TrackSet>,
    group: Group,
    table: &Table,
    column: &crate::ExternalColumn,
) -> Vec<Measured> {
    let mut collected = match group {
        Group::Object => Vec::new(),
        Group::Track => {
            let Some(tracks) = tracks else {
                return vec![Measured::ABSENT; table.rows()];
            };
            let mut collected = vec![Vec::<u32>::new(); tracks.len()];
            source.visit_all(&mut |frame: Frame<'_>| {
                for object in 0..frame.objects().count() {
                    let Some(track) = tracks.track_at(frame.time(), frame.objects().id(object))
                    else {
                        continue;
                    };
                    let Some(row) = table.row_of_track(track) else {
                        continue;
                    };
                    if let Some(code) = column.code(frame.objects().id(object)) {
                        collected[row as usize].push(code);
                    }
                }
            });
            collected
        }
        Group::Timepoint => {
            let rows = (0..table.rows())
                .filter_map(|row| table.observation(row).time().map(|time| (time, row)))
                .collect::<HashMap<_, _>>();
            let mut collected = vec![Vec::<u32>::new(); table.rows()];
            source.visit_all(&mut |frame: Frame<'_>| {
                let Some(row) = rows.get(&frame.time()).copied() else {
                    return;
                };
                for object in 0..frame.objects().count() {
                    if let Some(code) = column.code(frame.objects().id(object)) {
                        collected[row].push(code);
                    }
                }
            });
            collected
        }
        Group::Molecule => {
            let mut rows = HashMap::with_capacity(table.rows());
            for row in 0..table.rows() {
                if let Some(molecule) = table.observation(row).molecule() {
                    rows.insert(molecule, row);
                }
            }
            let mut collected = vec![Vec::<u32>::new(); table.rows()];
            source.visit_all(&mut |frame: Frame<'_>| {
                let objects = frame.objects();
                for index in 0..objects.count() {
                    let Some(molecule) = objects.molecule(index) else {
                        continue;
                    };
                    let Some(row) = rows.get(&molecule).copied() else {
                        continue;
                    };
                    if let Some(code) = column.code(objects.id(index)) {
                        collected[row].push(code);
                    }
                }
            });
            collected
        }
    };
    collected
        .drain(..)
        .map(|codes| mode_category(&codes))
        .collect()
}

fn mode_category(codes: &[u32]) -> Measured {
    if codes.is_empty() {
        return Measured::ABSENT;
    }
    let mut counts = HashMap::<u32, u32>::new();
    for code in codes {
        *counts.entry(*code).or_default() += 1;
    }
    let (code, support) = counts
        .into_iter()
        .max_by(|(left_code, left_count), (right_code, right_count)| {
            left_count.cmp(right_count).then(right_code.cmp(left_code))
        })
        .expect("a non empty category sample names a mode");
    Measured::new(f64::from(code), support)
}

fn aggregate_scores(
    source: &dyn FrameSource,
    tracks: Option<&TrackSet>,
    aggregate: Aggregate,
    group: Group,
    table: &Table,
    classifier: &grana_measure::Classifier,
) -> Vec<Measured> {
    match group {
        Group::Object => Vec::new(),
        Group::Track => {
            let Some(tracks) = tracks else {
                return Vec::new();
            };
            let mut collected = vec![Vec::<f64>::new(); tracks.len()];
            source.visit_all(&mut |frame: Frame<'_>| {
                for object in 0..frame.objects().count() {
                    let Some(track) = tracks.track_at(frame.time(), frame.objects().id(object))
                    else {
                        continue;
                    };
                    let Some(row) = table.row_of_track(track) else {
                        continue;
                    };
                    collected[row as usize].push(classifier.score(
                        frame.objects(),
                        object,
                        table.step(),
                    ));
                }
            });
            collected
                .iter()
                .map(|values| aggregate.apply(values))
                .collect()
        }
        Group::Timepoint => {
            let rows = (0..table.rows())
                .filter_map(|row| table.observation(row).time().map(|time| (time, row)))
                .collect::<HashMap<_, _>>();
            let mut collected = vec![Vec::<f64>::new(); table.rows()];
            source.visit_all(&mut |frame: Frame<'_>| {
                let Some(row) = rows.get(&frame.time()).copied() else {
                    return;
                };
                let values = &mut collected[row];
                for object in 0..frame.objects().count() {
                    values.push(classifier.score(frame.objects(), object, table.step()));
                }
            });
            collected
                .iter()
                .map(|values| aggregate.apply(values))
                .collect()
        }
        Group::Molecule => aggregate_members(source, aggregate, table, |_, objects, index| {
            Some(classifier.score(objects, index, table.step()))
        }),
    }
}

fn aggregate_classes(
    source: &dyn FrameSource,
    tracks: Option<&TrackSet>,
    group: Group,
    table: &Table,
    classifier: &grana_measure::Classifier,
) -> Vec<Measured> {
    let collected = match group {
        Group::Object => Vec::new(),
        Group::Track => {
            let Some(tracks) = tracks else {
                return vec![Measured::ABSENT; table.rows()];
            };
            let mut collected = vec![Vec::<u32>::new(); tracks.len()];
            source.visit_all(&mut |frame: Frame<'_>| {
                for object in 0..frame.objects().count() {
                    let Some(track) = tracks.track_at(frame.time(), frame.objects().id(object))
                    else {
                        continue;
                    };
                    let Some(row) = table.row_of_track(track) else {
                        continue;
                    };
                    if let Some(code) = classifier.class_code(frame.objects(), object, table.step())
                    {
                        collected[row as usize].push(code);
                    }
                }
            });
            collected
        }
        Group::Timepoint => {
            let rows = (0..table.rows())
                .filter_map(|row| table.observation(row).time().map(|time| (time, row)))
                .collect::<HashMap<_, _>>();
            let mut collected = vec![Vec::<u32>::new(); table.rows()];
            source.visit_all(&mut |frame: Frame<'_>| {
                let Some(row) = rows.get(&frame.time()).copied() else {
                    return;
                };
                for object in 0..frame.objects().count() {
                    if let Some(code) = classifier.class_code(frame.objects(), object, table.step())
                    {
                        collected[row].push(code);
                    }
                }
            });
            collected
        }
        Group::Molecule => {
            let mut rows = HashMap::with_capacity(table.rows());
            for row in 0..table.rows() {
                if let Some(molecule) = table.observation(row).molecule() {
                    rows.insert(molecule, row);
                }
            }
            let mut collected = vec![Vec::<u32>::new(); table.rows()];
            source.visit_all(&mut |frame: Frame<'_>| {
                let objects = frame.objects();
                for index in 0..objects.count() {
                    let Some(molecule) = objects.molecule(index) else {
                        continue;
                    };
                    let Some(row) = rows.get(&molecule).copied() else {
                        continue;
                    };
                    if let Some(code) = classifier.class_code(objects, index, table.step()) {
                        collected[row].push(code);
                    }
                }
            });
            collected
        }
    };
    collected
        .into_iter()
        .map(|codes| mode_category(&codes))
        .collect()
}

fn aggregate_coloc(
    source: &dyn FrameSource,
    tracks: Option<&TrackSet>,
    aggregate: Aggregate,
    group: Group,
    table: &Table,
    coloc: &ObjectColoc,
    metric: ColocMetric,
) -> Vec<Measured> {
    match group {
        Group::Object => Vec::new(),
        Group::Track => {
            let Some(tracks) = tracks else {
                return Vec::new();
            };
            let mut collected = vec![Vec::<f64>::new(); tracks.len()];
            source.visit_all(&mut |frame: Frame<'_>| {
                for object in 0..frame.objects().count() {
                    let Some(track) = tracks.track_at(frame.time(), frame.objects().id(object))
                    else {
                        continue;
                    };
                    let Some(row) = table.row_of_track(track) else {
                        continue;
                    };
                    if let Some(value) = coloc.metric(frame.time(), object, metric) {
                        collected[row as usize].push(value);
                    }
                }
            });
            collected
                .iter()
                .map(|values| aggregate.apply(values))
                .collect()
        }
        Group::Timepoint => (0..table.rows())
            .map(|row| {
                let Some(time) = table.observation(row).time() else {
                    return Measured::ABSENT;
                };
                let values = coloc.objects(time).unwrap_or_default();
                let collected = values
                    .iter()
                    .filter_map(|value| value.metric(metric))
                    .collect::<Vec<_>>();
                aggregate.apply(&collected)
            })
            .collect(),
        Group::Molecule => aggregate_members(source, aggregate, table, |time, _, index| {
            coloc.metric(time, index, metric)
        }),
    }
}

fn aggregate_members(
    source: &dyn FrameSource,
    aggregate: Aggregate,
    table: &Table,
    value: impl Fn(u32, Objects<'_>, usize) -> Option<f64>,
) -> Vec<Measured> {
    let mut rows = HashMap::with_capacity(table.rows());
    for row in 0..table.rows() {
        if let Some(molecule) = table.observation(row).molecule() {
            rows.insert(molecule, row);
        }
    }
    let mut collected = vec![Vec::<f64>::new(); table.rows()];
    source.visit_all(&mut |frame: Frame<'_>| {
        let objects = frame.objects();
        for index in 0..objects.count() {
            let Some(molecule) = objects.molecule(index) else {
                continue;
            };
            let Some(at) = rows.get(&molecule).copied() else {
                continue;
            };
            if let Some(score) = value(frame.time(), objects, index) {
                collected[at].push(score);
            }
        }
    });
    collected
        .iter()
        .map(|values| aggregate.apply(values))
        .collect()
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

fn child_source(
    objects: &crate::objects::Objects,
    parent: ObjectSetId,
    child: ObjectSetId,
) -> Result<Option<ChildSource>, grana_i18n::Fault> {
    let Some(set) = objects.get(child) else {
        return Ok(None);
    };
    let Some(relation) = set.relation(parent, 0) else {
        return Ok(None);
    };
    let plain = set.plain_source();
    let mut frames = Vec::with_capacity(plain.frames() as usize);
    for time in 0..plain.frames() {
        frames.push(plain.frame(time)?);
    }
    Ok(Some(ChildSource {
        key: set.key().as_str().to_string(),
        name: set.name().to_string(),
        fields: set.child_fields(),
        frames,
        members: relation.shared_frames().to_vec(),
    }))
}
