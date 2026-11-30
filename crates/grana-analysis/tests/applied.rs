use grana_analysis::applied::{self, Limit};
use grana_volume::{Reach, Spacing};

fn close(held: f32, wanted: f32) -> bool {
    (held - wanted).abs() <= 1.0e-6
}

#[test]
fn an_anisotropic_grid_reports_the_values_every_scan_applies() {
    let spacing = Spacing::new(0.3, 0.3, 1.0);
    let grain = applied::grain(spacing, Reach::uniform(2.0));
    assert!(
        (0..3).all(|axis| close(grain.value(axis), [0.9, 0.9, 2.0][axis])),
        "a two micrometre grain ends at {:?}",
        [0, 1, 2].map(|axis| grain.value(axis))
    );
    assert_eq!(grain.limit(0), Some(Limit::Grain));
    assert_eq!(grain.limit(1), Some(Limit::Grain));
    assert_eq!(grain.limit(2), None);
    let spot = applied::spot(spacing, Reach::uniform(0.3));
    assert!(
        (0..3).all(|axis| close(spot.sigma(axis), [0.15, 0.15, 0.5][axis])),
        "a sub-voxel spot keeps a half-voxel kernel on every axis"
    );
    assert_eq!(spot.limit(2), Some(Limit::Floor));
    let nucleus = applied::nucleus(spacing, Reach::uniform(0.1));
    assert!(
        (0..3).all(|axis| nucleus.voxels(axis) == 0.0),
        "a grain below half a voxel applies a delta kernel"
    );
    assert_eq!(nucleus.limit(0), Some(Limit::Floor));
    let radius = applied::radius(spacing, 10.0).expect("a positive radius applies");
    assert!(
        close(radius.value(), 2.4),
        "the narrowest axis caps a radius"
    );
    assert_eq!(radius.limit(), Some(Limit::Radius));
    assert_eq!(radius.reach(), [8, 8, 3]);
}
