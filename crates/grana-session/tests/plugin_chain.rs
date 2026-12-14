use std::sync::Arc;

use grana_object::{IntensityTable, ObjectId, ObjectIds, Spot, SpotSet};
use grana_plugin_api::{Digest, Pinned};
use grana_plugin_host::Registry;
use grana_plugin_reference::{reference_manifest, reference_wasm};
use grana_scene::{Dataset, ObjectFrame, ObjectKind, Scene, TableRequest, TableRequestOutcome};
use grana_volume::{
    Calibration, ChannelInfo, Extent, Intensity, Level, Pyramid, Spacing, VoxelFormat,
};

#[test]
fn the_reference_plugin_transforms_spots_and_measures_them() {
    let mut registry = Registry::default();
    registry.register(reference_manifest(), reference_wasm().to_vec());
    let digest = Digest::of(reference_wasm());
    grana_plugin_api::install(Arc::new(registry)).expect("the test installs its runtime once");
    let pinned = Pinned::new("reference", digest);

    let pyramid = Pyramid::new(
        vec![Level::new(
            Extent::new(16, 16, 4),
            Spacing::new(1.0, 1.0, 1.0),
        )],
        1,
        vec![ChannelInfo::declared(
            "channel",
            [1.0, 0.0, 0.0],
            Intensity::new(0.0, 255.0),
            VoxelFormat::U8,
        )],
        1,
        1.0,
        Calibration::Uncalibrated,
    );
    let mut scene = Scene::new(Dataset::synthetic("fixture", pyramid));
    let source = scene.add_object(ObjectKind::Spots, 0);
    let spots = SpotSet::new(
        0,
        ObjectIds::new([ObjectId::new(1), ObjectId::new(2)]),
        vec![
            Spot::new([1.0, 1.0, 1.0], 2.0, 0.9),
            Spot::new([5.0, 5.0, 5.0], 1.0, 0.8),
        ],
        IntensityTable::new(1, vec![None, None]),
    );
    scene
        .objects
        .install(source, 0, ObjectFrame::Spots(Arc::new(spots)))
        .expect("the spot frame installs")
        .expect("the spot set is present");

    let params = vec![1.0, 0.0, 0.0, 1.5, 2.0];
    let transformed = scene
        .transformed_object(source, "transformed", pinned.clone(), params.clone())
        .expect("the transform derives a set")
        .expect("the source set stays in the scene");
    let records = scene
        .transform_spots(source)
        .expect("the source spots read as records");
    assert_eq!(records.len(), 2);
    let runtime = grana_plugin_api::installed().expect("the test runtime is installed");
    let moved = runtime
        .transform(&pinned, &records, &params)
        .expect("the reference plugin transforms the spots");
    assert_eq!(moved.len(), 1, "the small spot is dropped by the threshold");
    assert!(
        scene
            .apply_transform(transformed, &moved)
            .expect("the transform applies")
    );

    let set = scene
        .objects
        .get(transformed)
        .expect("the transformed set stays");
    assert_eq!(
        set.provenance().algorithm(),
        grana_object::Algorithm::Plugin,
        "the transformed set carries the plugin provenance"
    );
    let (_, recorded, _) = set
        .provenance()
        .transformed()
        .expect("the transformed set pins its plugin");
    assert_eq!(recorded.digest(), digest);
    let frame = set
        .frame_shared(0)
        .expect("the frame reads")
        .expect("one frame");
    let ObjectFrame::Spots(spots) = frame.as_ref() else {
        panic!("the transformed frame holds spots");
    };
    assert_eq!(spots.len(), 1);
    let spot = spots.spots()[0];
    assert_eq!(
        spot.center(),
        [2.0, 1.0, 1.0],
        "the plugin shifts the spot by one voxel"
    );
    assert!(
        spot.radii()
            .iter()
            .all(|radius| (radius - 4.0).abs() < 1.0e-4),
        "the plugin doubles the spot radius: {:?}",
        spot.radii()
    );

    let request = match TableRequest::of(
        &scene,
        transformed,
        grana_measure::Group::Object,
        grana_measure::Aggregate::MEAN,
    )
    .expect("the object table is requested")
    {
        TableRequestOutcome::Ready(request) => *request,
        TableRequestOutcome::Missing | TableRequestOutcome::Ungrouped => {
            panic!("the transformed set measures as objects")
        }
    };
    let table = request
        .with_plugin(Some((pinned, vec![2.0, 0.0])))
        .build()
        .expect("the plugin measure builds the table");
    let keys = grana_measure::channel_keys(&["channel".to_string()]);
    let volume_key = grana_measure::Measurement::Volume.key(&keys);
    let volume = match table.column(&volume_key) {
        Some(column) => table.materialize(column)[0]
            .present()
            .expect("the transformed spot carries a volume"),
        None => {
            let diameter_key = grana_measure::Measurement::Diameter.key(&keys);
            let diameter = table.materialize(
                table
                    .column(&diameter_key)
                    .expect("the diameter column exists"),
            )[0]
            .present()
            .expect("the transformed spot carries a diameter");
            std::f64::consts::PI / 6.0 * diameter.powi(3)
        }
    };
    let measured = table.materialize(
        table
            .column("plugin_reference")
            .expect("the plugin measure appends its column"),
    )[0]
    .present()
    .expect("the plugin measures the transformed spot");
    assert!(
        (measured - 2.0 * volume).abs() < 1.0e-3,
        "the plugin doubles the volume: measured {measured}, volume {volume}"
    );
}
