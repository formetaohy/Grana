use std::collections::BTreeMap;

use grana_display::Coloring;
use grana_figure::LegendDomain;
use grana_object::{ObjectId, ObjectIdSource, ObjectIds, SampleStatistics, SpotSet};
use grana_scene::{Dataset, ObjectColor, ObjectFrame, ObjectKind, ObjectSetId, Scene};
use grana_volume::{
    Calibration, ChannelInfo, Extent, Intensity, Level, Pyramid, Spacing, Statistics, VoxelFormat,
    VoxelSemantics,
};

#[test]
fn deleting_an_object_keeps_every_other_object_its_colour() {
    let mut scene = spots_scene();
    let set = scene
        .objects
        .iter()
        .next()
        .map(|set| set.id())
        .expect("the scene holds the spot set");
    let mut coloring = Coloring::new();
    assert!(coloring.set_metric(Some(ObjectColor::Identity)));
    assert!(scene.set_object_coloring(set, coloring));
    let before = colours(&scene, set);
    assert_eq!(before.len(), 4, "the identity colours cover every object");
    let removed = scene
        .objects
        .get(set)
        .and_then(|set| set.frame_shared(0))
        .and_then(|frame| frame.ids().get(1))
        .expect("the frame holds a second object");
    assert!(
        scene
            .delete_objects(set, &[(0, vec![removed])])
            .expect("the object set accepts the deletion")
    );
    let after = colours(&scene, set);
    assert_eq!(after.len(), before.len() - 1);
    assert!(
        !after.contains_key(&removed),
        "the deleted object lost its colour"
    );
    for (id, colour) in &after {
        assert_eq!(
            before.get(id),
            Some(colour),
            "the object {id:?} changed colour after its neighbour left"
        );
    }
    let legend = grana_figure::legends(&scene)
        .into_iter()
        .next()
        .expect("the identity legend follows the set");
    let LegendDomain::Categorical { colors } = legend.domain else {
        panic!("identity colouring draws a categorical legend");
    };
    assert_eq!(
        colors,
        after
            .values()
            .copied()
            .take(colors.len())
            .collect::<Vec<_>>(),
        "the legend swatches name the colours the objects carry"
    );
}

fn colours(scene: &Scene, set: ObjectSetId) -> BTreeMap<ObjectId, [f32; 3]> {
    let colours = scene
        .object_colors(scene.objects.get(set).expect("the set exists"))
        .expect("an identity coloured set names its colours");
    let frame = scene
        .objects
        .get(set)
        .and_then(|set| set.frame_shared(scene.time()))
        .expect("the set holds the current frame");
    frame
        .ids()
        .as_slice()
        .iter()
        .copied()
        .zip(colours)
        .collect()
}

fn spots_scene() -> Scene {
    let level = Level::new(Extent::new(32, 32, 8), Spacing::new(0.5, 0.5, 1.0));
    let channels = vec![ChannelInfo::new(
        "signal",
        [1.0, 1.0, 1.0],
        Statistics::declared(Intensity::new(0.0, 1.0), VoxelSemantics::Scalar),
        VoxelFormat::U8,
    )];
    let pyramid = Pyramid::new(vec![level], 1, channels, 1, 1.0, Calibration::Recorded);
    let mut scene = Scene::new(Dataset::synthetic("spots", pyramid));
    let set = scene.add_object(ObjectKind::Spots, 0);
    let ids = ObjectIdSource::new().allocate(4);
    let spots = (0..4)
        .map(|index| grana_object::Spot::new([index as f32, 0.0, 0.0], 1.0, 0.5))
        .collect::<Vec<_>>();
    let statistics = vec![Some(SampleStatistics::new(1.0, 0.0, 2.0, 0.0, 1.0)); spots.len()];
    scene.install(
        set,
        0,
        ObjectFrame::from_spots(SpotSet::new(
            0,
            ObjectIds::new(ids.as_slice().to_vec()),
            spots,
            grana_object::IntensityTable::new(1, statistics),
        )),
    );
    scene
}
