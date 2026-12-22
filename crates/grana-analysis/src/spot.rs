use grana_base::fault::Fault;
use grana_core::Spacing;
use grana_object::{Spot, SpotEdit, SpotEditKind, SpotSet};

pub fn apply_spot_edit(set: &SpotSet, edit: &SpotEdit, voxel: Spacing) -> Result<SpotSet, Fault> {
    match edit.kind() {
        SpotEditKind::Add => {
            let center = edit.center().expect("a spot addition carries a center");
            let radius = edit.radius().expect("a spot addition carries a radius");
            Ok(set.appended(Spot::new(center, radius, 0.0)))
        }
        SpotEditKind::Move | SpotEditKind::Resize => {
            let anchors = set
                .spots()
                .iter()
                .map(|spot| spot.anchor())
                .collect::<Vec<_>>();
            let anchor = edit.object().expect("a spot edit carries an anchor");
            let resolved = grana_object::assign(&[anchor], &anchors, voxel);
            let Some(Some(index)) = resolved.first().copied() else {
                return Err(Fault::SpotEditMissing {
                    time: edit.frame(),
                    spots: set.len(),
                });
            };
            let spot = set.spots()[index];
            match edit.kind() {
                SpotEditKind::Move => Ok(set.replaced(
                    index,
                    spot.moved(edit.center().expect("a spot move carries a center")),
                )),
                SpotEditKind::Resize => Ok(set.replaced(
                    index,
                    spot.resized(edit.radius().expect("a spot resize carries a radius")),
                )),
                SpotEditKind::Add => unreachable!("an addition adds a spot"),
            }
        }
    }
}
