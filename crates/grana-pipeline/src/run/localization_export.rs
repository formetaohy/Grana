use std::path::Path;

use grana_analysis::localization::LocalizationSource;
use grana_format::readout::localization::{Metadata, Table};
use grana_scene::{ObjectSetId, Scene};

use super::localization::RenderPlan;
use grana_base::fault::Fault;

pub fn localization_table(
    scene: &Scene,
    set: ObjectSetId,
    plan: &RenderPlan,
    path: &Path,
) -> Result<u64, Fault> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let source = object
        .localization()
        .ok_or(Fault::LocalizationTableRender)?;
    let level = scene.dataset.pyramid().level(0);
    let corner = level.origin();
    let center = level.center();
    let origin = [corner[0], corner[1], center[2]];
    let metadata = Metadata::new(
        scene.frame_count(),
        source.width(),
        source.height(),
        plan.pixel,
        source.volume(),
        origin,
    );
    let mut table =
        Table::new(path, metadata).map_err(|error| Fault::external(error.to_string()))?;
    let filter = plan.spec.filter();
    let mut rows = 0u64;
    for index in 0..plan.window.len() {
        let time = plan.window.time(index);
        for spot in plan.window.frame(index, filter).iter() {
            if table
                .push(
                    time,
                    spot.center(),
                    spot.sigma(),
                    spot.quality(),
                    spot.group(),
                )
                .map_err(|error| Fault::external(error.to_string()))?
            {
                rows += 1;
            }
        }
    }
    table
        .write()
        .map_err(|error| Fault::external(error.to_string()))?;
    Ok(rows)
}
