use grana_i18n::Fault;
use grana_object::{Spot, SpotEdit, SpotEditKind, SpotSet};
use grana_volume::Spacing;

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

#[cfg(test)]
mod tests {
    use super::*;
    use grana_geometry::Bounds;
    use grana_object::{IntensityTable, ObjectAnchor, ObjectIds, Spot};

    fn fixture() -> SpotSet {
        SpotSet::new(
            0,
            ObjectIds::new([grana_object::ObjectId::new(1)]),
            vec![Spot::new([1.0, 2.0, 3.0], 1.0, 0.5)],
            IntensityTable::new(1, vec![None]),
        )
    }

    fn anchor(spot: &Spot) -> ObjectAnchor {
        spot.anchor()
    }

    #[test]
    fn spot_edits_add_move_and_resize() {
        let set = fixture();
        let spacing = Spacing::new(1.0, 1.0, 1.0);
        let added = apply_spot_edit(&set, &SpotEdit::add(0, [5.0, 0.0, 0.0], 2.0), spacing)
            .expect("the spot adds");
        assert_eq!(added.len(), 2);
        assert_eq!(added.spots()[1].center(), [5.0, 0.0, 0.0]);
        assert!((added.spots()[1].equivalent_radius() - 2.0).abs() < 1.0e-4);
        let moved = apply_spot_edit(
            &added,
            &SpotEdit::move_to(0, anchor(&set.spots()[0]), [-1.0, 0.0, 0.0]),
            spacing,
        )
        .expect("the spot moves");
        assert_eq!(moved.spots()[0].center(), [-1.0, 0.0, 0.0]);
        let resized = apply_spot_edit(
            &moved,
            &SpotEdit::resize(0, anchor(&moved.spots()[0]), 3.0),
            spacing,
        )
        .expect("the spot resizes");
        assert!((resized.spots()[0].equivalent_radius() - 3.0).abs() < 1.0e-4);
    }

    #[test]
    fn a_spot_edit_that_misses_its_object_fails() {
        let set = fixture();
        let spacing = Spacing::new(1.0, 1.0, 1.0);
        let missing = apply_spot_edit(
            &set,
            &SpotEdit::resize(
                0,
                ObjectAnchor::new([100.0, 100.0, 100.0], Bounds::new([99.0; 3], [101.0; 3])),
                2.0,
            ),
            spacing,
        );
        assert!(matches!(missing, Err(Fault::SpotEditMissing { .. })));
    }
}
