use grana_i18n::Fault;
use grana_measure::PlotAxis;
use grana_scene::{Measure, ObjectSetId, Scene};

use crate::Protocol;

impl Protocol {
    pub fn present_measure(
        &self,
        sets: &[ObjectSetId],
        measure: &mut Measure,
        scene: &Scene,
    ) -> Result<(), Fault> {
        let Some(index) = self.sets.iter().position(|set| set.measure.is_some()) else {
            return Ok(());
        };
        let Some(spec) = self.sets[index].measure.as_ref() else {
            return Ok(());
        };
        let Some(id) = sets.get(index).copied() else {
            return Err(Fault::external(format!(
                "the object set {} is missing from the scene",
                self.sets[index].name
            )));
        };
        measure.select(id, scene);
        measure.set_plugin(spec.plugin());
        measure.set_group(spec.group(), scene);
        measure.set_aggregate(spec.aggregate(), scene);
        measure.set_roi(scene.region_scope());
        measure.settle(scene);
        if let Some(fault) = measure.take_fault() {
            return Err(fault);
        }
        let target = match spec.target() {
            None => None,
            Some(key) => Some(
                scene
                    .objects
                    .iter()
                    .find(|set| set.key().as_str() == key)
                    .map(|set| set.id())
                    .ok_or_else(|| {
                        Fault::external(format!(
                            "the statistics pair with the object set {key}, which the scene does not hold"
                        ))
                    })?,
            ),
        };
        measure.set_target(target, scene);
        let Some(table) = measure.table() else {
            return Ok(());
        };
        let resolved = spec.resolve(table).map_err(Fault::external)?;
        let identity = table.identity_columns();
        let columns = table.columns().len();
        measure.show_all_columns();
        for column in identity..columns {
            if !resolved.shown.contains(&column) {
                measure.set_column_visible(column, false);
            }
        }
        for filter in &resolved.filters {
            measure.set_gate(filter.column(), filter.minimum(), filter.maximum());
        }
        measure.set_sort(resolved.sort);
        measure.set_scope(spec.scope());
        measure.set_visibility(spec.visible());
        if let Some(view) = spec.view() {
            measure.set_view(view);
        }
        if let Some(axes) = resolved.axes {
            measure.set_axis(PlotAxis::X, axes[0]);
            measure.set_axis(PlotAxis::Y, axes[1]);
        }
        if let Some(lasso) = resolved.lasso {
            measure.set_lasso(Some(lasso));
        }
        Ok(())
    }
}
