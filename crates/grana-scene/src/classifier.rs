use grana_base::fault::Fault;
use grana_measure::{ColocMetric, Measurement, RelationField, channel_keys, is_classifier_key};

use crate::{ObjectSetId, Scene};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassifierColumn {
    key: String,
    label: String,
}

impl ClassifierColumn {
    fn new(key: String, label: String) -> Self {
        Self { key, label }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn label(&self) -> &str {
        &self.label
    }
}

pub(crate) fn columns(scene: &Scene, id: ObjectSetId) -> Result<Vec<ClassifierColumn>, Fault> {
    let set = scene.objects.get(id).ok_or(Fault::SetLeft)?;
    let names = scene.dataset.channels()[..set.measured_channels()]
        .iter()
        .map(|channel| channel.name().to_string())
        .collect::<Vec<_>>();
    let keys = channel_keys(&names);
    let mut columns = Vec::new();
    let mut push = |key: String, label: String| {
        if !is_classifier_key(&key)
            && !columns
                .iter()
                .any(|column: &ClassifierColumn| column.key == key)
        {
            columns.push(ClassifierColumn::new(key, label));
        }
    };
    for measurement in set.measurements() {
        if measurement != Measurement::SpineType {
            push(measurement.key(&keys), measurement.label(&names));
        }
    }
    for relation in set.relations() {
        let Some(target) = scene.objects.get(relation.target()) else {
            continue;
        };
        for field in RelationField::CONTINUOUS {
            let column = field.column(relation.key(), target.name(), relation.shift());
            push(column.key().to_string(), column.label().to_string());
        }
    }
    if let Some(coloc) = set.object_coloc() {
        for metric in ColocMetric::ALL {
            let column = metric.column(coloc.pair(), &names, &keys);
            push(column.key().to_string(), column.label().to_string());
        }
    }
    for child in scene.objects.child_sets(id) {
        let Some(child) = scene.objects.get(child) else {
            continue;
        };
        for field in child.child_fields() {
            let column = field.column(child.key().as_str(), child.name(), &names, &keys);
            push(column.key().to_string(), column.label().to_string());
        }
    }
    for column in set.external_columns() {
        if !column.is_categorical() {
            push(column.key().to_string(), column.label().to_string());
        }
    }
    for formula in set.formula_columns() {
        push(formula.key().to_string(), formula.label().to_string());
    }
    Ok(columns)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use grana_core::{
        Calibration, ChannelInfo, Extent, Intensity, Level, Pyramid, Spacing, Statistics,
        VoxelFormat,
    };
    use grana_measure::{Aggregate, Group, Unit};
    use grana_object::{IntensityTable, Spot, SpotSet};

    use super::*;
    use crate::{Coloring, ColumnKey, Dataset, FormulaColumn, ObjectFrame, ObjectKind};

    #[test]
    fn classifier_trains_and_colors_on_external_and_formula_columns() {
        let level = Level::new(Extent::new(8, 8, 2), Spacing::new(1.0, 1.0, 1.0));
        let channel = ChannelInfo::new(
            "Channel 1",
            [1.0, 0.0, 0.0],
            Statistics::of(Intensity::new(0.0, 1.0), 2),
            VoxelFormat::U8,
        );
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![channel],
            1,
            1.0,
            Calibration::Uncalibrated,
        );
        let mut scene = Scene::new(Dataset::synthetic("synthetic", pyramid));
        let set = scene.add_object(ObjectKind::Spots, 0);
        let ids = scene.objects.get(set).unwrap().id_source().commit(4);
        let spots = (0..4)
            .map(|index| Spot::new([index as f32, 0.0, 0.0], 0.5, 10.0 + index as f32))
            .collect();
        let frame = ObjectFrame::Spots(Arc::new(SpotSet::new(
            0,
            ids.clone(),
            spots,
            IntensityTable::new(1, vec![None; 4]),
        )));
        scene.install(set, 0, frame).unwrap();
        let values = [0.0, 1.0, 10.0, 11.0]
            .into_iter()
            .enumerate()
            .map(|(index, value)| (ids.get(index).unwrap(), value))
            .collect();
        scene.set_external_columns(
            set,
            vec![crate::ExternalColumn::new(
                "score",
                "csv_score",
                Unit::Count,
                values,
            )],
        );
        let formula = FormulaColumn::new("double", "double_score", "csv_score * 2").unwrap();
        scene.set_formula_columns(set, vec![formula]).unwrap();
        let features = vec!["csv_score".to_string(), "double_score".to_string()];
        scene.train_classifier(set, &features, &[2, 3]).unwrap();
        assert_eq!(
            scene
                .objects
                .get(set)
                .unwrap()
                .classifier()
                .unwrap()
                .features(),
            features.as_slice()
        );
        let table = scene.table(set, Group::Object, Aggregate::MEAN).unwrap();
        let catalog = scene
            .object_columns(set)
            .unwrap()
            .into_iter()
            .map(|column| column.key().to_string())
            .collect::<std::collections::BTreeSet<_>>();
        let actual = table
            .columns()
            .iter()
            .map(|column| column.key().to_string())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(catalog, actual);
        let mut track_actual = std::collections::BTreeSet::new();
        for aggregate in Aggregate::ALL {
            let held = scene.table(set, Group::Track, aggregate).unwrap();
            for column in held.columns() {
                track_actual.insert(column.key().to_string());
            }
        }
        let track_catalog = scene
            .track_columns(set)
            .unwrap()
            .into_iter()
            .map(|column| column.key().to_string())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(track_catalog, track_actual);
        let column = table.column("classifier_class").unwrap();
        let codes = table.materialize(column);
        assert_eq!(
            codes
                .iter()
                .map(|code| code.present().unwrap() as u32)
                .collect::<Vec<_>>(),
            vec![0, 0, 1, 1]
        );
        let mut coloring = Coloring::new();
        coloring.set_metric(Some(ColumnKey::new(grana_measure::CLASS_KEY)));
        let object = scene.objects.get_mut(set).unwrap();
        assert!(object.set_object_coloring(coloring));
        let colors = scene
            .object_colors(scene.objects.get(set).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(colors.len(), 4);
        assert_ne!(colors[0], colors[2]);
        let near = ids.get(1).unwrap();
        let uncertain = scene.uncertain_objects(set, 0, 8).unwrap();
        assert!(!uncertain.is_empty());
        assert!(scene.correct_classifier(set, &[near], Some(1)).unwrap());
        assert_eq!(
            scene
                .objects
                .get(set)
                .unwrap()
                .classifier()
                .unwrap()
                .correction(near),
            Some(1)
        );
        let table = scene.table(set, Group::Object, Aggregate::MEAN).unwrap();
        let column = table.column("classifier_class").unwrap();
        let codes = table.materialize(column);
        assert_eq!(codes[1].present().unwrap() as u32, 1);
        let probability = table.column("classifier_probability").unwrap();
        assert_eq!(table.materialize(probability)[1].present().unwrap(), 1.0);
        let p0 = table.materialize(table.column("classifier_probability_0").unwrap());
        let p1 = table.materialize(table.column("classifier_probability_1").unwrap());
        assert_eq!(p0[1].present(), Some(0.0));
        assert_eq!(p1[1].present(), Some(1.0));
        assert!(p0[0].present().unwrap() > p1[0].present().unwrap());
        assert!(p1[2].present().unwrap() > p0[2].present().unwrap());
        assert!(
            (p0[0].present().unwrap() + p1[0].present().unwrap() - 1.0).abs() < 1.0e-9,
            "class probabilities cover the unit interval"
        );
        scene.refine_classifier(set).unwrap();
        let table = scene.table(set, Group::Object, Aggregate::MEAN).unwrap();
        let column = table.column("classifier_class").unwrap();
        let codes = table.materialize(column);
        assert_eq!(codes[1].present().unwrap() as u32, 1);
        assert!(!scene.uncertain_objects(set, 0, 8).unwrap().contains(&near));
        assert!(scene.correct_classifier(set, &[near], None).unwrap());
        assert_eq!(
            scene
                .objects
                .get(set)
                .unwrap()
                .classifier()
                .unwrap()
                .correction(near),
            None
        );
        let table = scene.table(set, Group::Object, Aggregate::MEAN).unwrap();
        let column = table.column("classifier_class").unwrap();
        assert_eq!(table.materialize(column)[1].present().unwrap() as u32, 1);
    }

    #[test]
    fn numeric_and_track_columns_color_through_the_measurement_table() {
        use grana_object::{Track, TrackId, TrackNode, TrackSet};

        let level = Level::new(Extent::new(8, 8, 2), Spacing::new(1.0, 1.0, 1.0));
        let channel = ChannelInfo::new(
            "Channel 1",
            [1.0, 0.0, 0.0],
            Statistics::of(Intensity::new(0.0, 1.0), 2),
            VoxelFormat::U8,
        );
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![channel],
            2,
            0.5,
            Calibration::Uncalibrated,
        );
        let mut scene = Scene::new(Dataset::synthetic("synthetic", pyramid));
        let set = scene.add_object(ObjectKind::Spots, 0);
        let first = scene.objects.get(set).unwrap().id_source().commit(2);
        let second = scene.objects.get(set).unwrap().id_source().commit(2);
        let frame = |ids: &grana_object::ObjectIds, centers: [[f32; 3]; 2]| {
            let spots = centers
                .into_iter()
                .enumerate()
                .map(|(index, center)| Spot::new(center, 0.5, 10.0 + index as f32))
                .collect::<Vec<_>>();
            ObjectFrame::Spots(Arc::new(SpotSet::new(
                0,
                ids.clone(),
                spots,
                IntensityTable::new(1, vec![None; 2]),
            )))
        };
        scene
            .install(set, 0, frame(&first, [[0.0, 0.0, 0.0], [3.0, 0.0, 0.0]]))
            .unwrap();
        scene
            .install(set, 1, frame(&second, [[0.0, 0.0, 0.0], [0.0, 4.0, 0.0]]))
            .unwrap();
        let values = vec![
            (first.get(0).unwrap(), 1.0),
            (first.get(1).unwrap(), 10.0),
            (second.get(0).unwrap(), 3.0),
            (second.get(1).unwrap(), 30.0),
        ];
        scene.set_external_columns(
            set,
            vec![crate::ExternalColumn::new(
                "score",
                "csv_score",
                Unit::Count,
                values,
            )],
        );
        let formula = FormulaColumn::new("double", "double_score", "csv_score * 2").unwrap();
        scene.set_formula_columns(set, vec![formula]).unwrap();
        let table = scene.table(set, Group::Object, Aggregate::MEAN).unwrap();
        for column in scene.object_columns(set).unwrap() {
            assert!(
                table.column(column.key()).is_some(),
                "the object catalog lists the table column {}",
                column.key()
            );
        }
        let mut coloring = Coloring::new();
        coloring.set_metric(Some(ColumnKey::new("csv_score")));
        assert!(scene.set_object_coloring(set, coloring.clone()));
        let colors = scene
            .object_colors(scene.objects.get(set).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(colors.len(), 2);
        assert_ne!(colors[0], colors[1]);
        assert!(
            scene
                .object_extent(scene.objects.get(set).unwrap())
                .unwrap()
                .is_some()
        );
        coloring.set_metric(Some(ColumnKey::new(grana_measure::neighbour_key())));
        assert!(scene.set_object_coloring(set, coloring));
        assert!(
            scene
                .object_extent(scene.objects.get(set).unwrap())
                .unwrap()
                .is_some()
        );
        assert!(
            scene
                .object_colors(scene.objects.get(set).unwrap())
                .unwrap()
                .is_some()
        );
        assert!(scene.set_label_metric(set, Some(ColumnKey::new("csv_score"))));
        let labels = scene
            .label_values(scene.objects.get(set).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(labels.as_slice(), &[1.0, 10.0]);
        let tracks = TrackSet::new(
            0.5,
            vec![
                Track::new(
                    TrackId::new(1),
                    vec![
                        TrackNode::new(0, first.get(0).unwrap(), [0.0, 0.0, 0.0]),
                        TrackNode::new(1, second.get(0).unwrap(), [3.0, 4.0, 0.0]),
                    ],
                ),
                Track::new(
                    TrackId::new(2),
                    vec![
                        TrackNode::new(0, first.get(1).unwrap(), [0.0, 0.0, 0.0]),
                        TrackNode::new(1, second.get(1).unwrap(), [0.0, 1.0, 0.0]),
                    ],
                ),
            ],
        );
        scene.install_tracks(set, tracks).unwrap();
        let track_columns = scene.track_columns(set).unwrap();
        for key in ["length_um", "duration_s", "csv_score", "double_score"] {
            assert!(
                track_columns.iter().any(|column| column.key() == key),
                "the track catalog lists {key}"
            );
        }
        let mut actual_track_keys = std::collections::BTreeSet::new();
        for aggregate in Aggregate::ALL {
            let table = scene.table(set, Group::Track, aggregate).unwrap();
            for column in table.columns() {
                actual_track_keys.insert(column.key().to_string());
            }
        }
        let catalog_track_keys = track_columns
            .iter()
            .map(|column| column.key().to_string())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(catalog_track_keys, actual_track_keys);
        let mut coloring = Coloring::new();
        coloring.set_metric(Some(ColumnKey::new("length_um")));
        assert!(scene.set_track_coloring(set, coloring.clone()));
        let colors = scene
            .track_colors(scene.objects.get(set).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(colors.len(), 2);
        assert_ne!(colors[0], colors[1]);
        assert!(
            scene
                .track_extent(scene.objects.get(set).unwrap())
                .unwrap()
                .is_some()
        );
        coloring.set_metric(Some(ColumnKey::new("csv_score")));
        assert!(scene.set_track_coloring(set, coloring));
        let colors = scene
            .track_colors(scene.objects.get(set).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(colors.len(), 2);
        assert_ne!(colors[0], colors[1]);
        let table = scene.table(set, Group::Object, Aggregate::MEAN).unwrap();
        let column = |key: &str| table.materialize(table.column(key).unwrap());
        let speed = column("instant_speed_um_s");
        assert_eq!(speed[0].present(), None);
        assert_eq!(speed[1].present(), None);
        assert!((speed[2].present().unwrap() - 10.0).abs() < 1.0e-9);
        assert!((speed[3].present().unwrap() - 2.0).abs() < 1.0e-9);
        let acceleration = column("instant_acceleration_um_s2");
        assert!(acceleration.iter().all(|value| value.present().is_none()));
        let displacement = column("start_displacement_um");
        assert!((displacement[2].present().unwrap() - 5.0).abs() < 1.0e-9);
        assert!((displacement[3].present().unwrap() - 1.0).abs() < 1.0e-9);
        let age = column("track_age_s");
        assert!((age[2].present().unwrap() - 0.5).abs() < 1.0e-9);
        let generation = column("generation");
        assert!(generation.iter().all(|value| value.present() == Some(0.0)));
        let root = column("root_track");
        assert_eq!(root[0].present(), Some(1.0));
        assert_eq!(root[1].present(), Some(2.0));
        let division = column("division_frame");
        assert!(division.iter().all(|value| value.present().is_none()));
        let cycle = column("cell_cycle_s");
        assert!(cycle.iter().all(|value| value.present().is_none()));
        let tracks_table = scene.table(set, Group::Track, Aggregate::MEAN).unwrap();
        let track_value = |track: TrackId, key: &str| {
            let row = tracks_table.row_of_track(track).unwrap() as usize;
            tracks_table.materialize(tracks_table.column(key).unwrap())[row].present()
        };
        assert!(
            (track_value(TrackId::new(1), "instant_speed_um_s_mean").unwrap() - 10.0).abs()
                < 1.0e-9
        );
        assert!(
            (track_value(TrackId::new(2), "instant_speed_um_s_mean").unwrap() - 2.0).abs() < 1.0e-9
        );
        assert_eq!(
            track_value(TrackId::new(1), "start_displacement_um_mean"),
            Some(2.5)
        );
        assert_eq!(
            track_value(TrackId::new(2), "start_displacement_um_mean"),
            Some(0.5)
        );
        assert_eq!(track_value(TrackId::new(2), "generation_mean"), Some(0.0));
        let maximum_table = scene.table(set, Group::Track, Aggregate::MAXIMUM).unwrap();
        let maximum_row = maximum_table.row_of_track(TrackId::new(1)).unwrap() as usize;
        assert_eq!(
            maximum_table.materialize(maximum_table.column("start_displacement_um_max").unwrap())
                [maximum_row]
                .present(),
            Some(5.0)
        );
        let parent = Track::new(
            TrackId::new(1),
            vec![
                TrackNode::new(0, grana_object::ObjectId::new(101), [0.0, 0.0, 0.0]),
                TrackNode::new(1, grana_object::ObjectId::new(102), [1.0, 0.0, 0.0]),
            ],
        );
        let first_daughter = Track::new(
            TrackId::new(2),
            vec![TrackNode::new(
                2,
                grana_object::ObjectId::new(103),
                [0.0, 0.0, 0.0],
            )],
        );
        let second_daughter = Track::new(
            TrackId::new(3),
            vec![TrackNode::new(
                2,
                grana_object::ObjectId::new(104),
                [2.0, 0.0, 0.0],
            )],
        );
        let linked = TrackSet::try_with_links(
            0.5,
            vec![parent, first_daughter, second_daughter],
            vec![
                grana_object::TrackLink::new(
                    TrackId::new(1),
                    TrackId::new(2),
                    grana_object::Link::Division,
                ),
                grana_object::TrackLink::new(
                    TrackId::new(1),
                    TrackId::new(3),
                    grana_object::Link::Division,
                ),
            ],
        )
        .unwrap();
        assert_eq!(linked.generation(TrackId::new(1)), Some(0));
        assert_eq!(linked.generation(TrackId::new(2)), Some(1));
        assert_eq!(linked.generation(TrackId::new(3)), Some(1));
        assert_eq!(linked.root(TrackId::new(2)), Some(TrackId::new(1)));
        assert_eq!(linked.division_frame(TrackId::new(1)), Some(3));
        assert_eq!(linked.division_frame(TrackId::new(2)), None);
        assert!((linked.cell_cycle(TrackId::new(1)).unwrap() - 1.0).abs() < 1.0e-9);
    }
}
