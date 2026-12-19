use grana_i18n::Fault;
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

    use grana_measure::{Aggregate, Group, Unit};
    use grana_object::{IntensityTable, Spot, SpotSet};
    use grana_volume::{
        Calibration, ChannelInfo, Extent, Intensity, Level, Pyramid, Spacing, Statistics,
        VoxelFormat,
    };

    use super::*;
    use crate::{Coloring, Dataset, FormulaColumn, ObjectColor, ObjectFrame, ObjectKind};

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
        coloring.set_metric(Some(ObjectColor::ClassifierClass));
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
}
