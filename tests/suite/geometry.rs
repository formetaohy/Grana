use glam::Vec3;
use grana_geometry::Hull;
use grana_lod::LodView;
use grana_object::{
    IntensityTable, Mask, SampleStatistics, SurfaceSet, SurfaceStatistics, Truncation,
};
use grana_volume::{Extent, Level, Region, Spacing};

#[test]
fn object_surfaces_share_cluster_lod_and_reduce_by_pixel_error() {
    let mesh = crate::support::torus(0, 96, 48, 0.0);
    let level = Level::new(Extent::new(32, 32, 8), Spacing::new(1.0, 1.0, 1.0));
    let corners = crate::support::mesh_bounds(&mesh);
    let set = SurfaceSet::new(
        0,
        crate::support::ids(1),
        mesh,
        vec![SurfaceStatistics::new(
            grana_object::Occupancy::new(8, level.voxel_volume() * 8.0),
            grana_object::SurfaceMeasure::new(0.24, level.voxel_volume() * 8.0),
            corners.center(),
            corners,
            None,
            Truncation::Complete,
        )],
        IntensityTable::new(
            1,
            vec![Some(SampleStatistics::new(
                5000.0, 0.0, 65_535.0, 1.0, 40_000.0,
            ))],
        ),
    );
    let view = LodView::new([100.0, 0.0, 0.0], 0.05, false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let first = set
        .adaptive_mesh(Some(view))
        .expect("the surface mesh loads");
    assert_eq!(
        first.mesh().triangle_count(),
        set.triangles(),
        "the surface draws its previous mesh while the cluster selection runs"
    );
    loop {
        let mesh = set
            .adaptive_mesh(Some(view))
            .expect("the surface mesh loads");
        if mesh.mesh().triangle_count() < set.triangles() {
            assert!(set.lod_ready(), "the reduced mesh precedes the cluster lod");
            assert_eq!(mesh.mesh().object_count(), 1);
            let again = set
                .adaptive_mesh(Some(view))
                .expect("the surface mesh loads");
            assert_eq!(again.key(), mesh.key());
            assert!(std::sync::Arc::ptr_eq(again.mesh(), mesh.mesh()));
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the object surface cluster lod never finished building"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
#[test]
fn rasterises_an_oriented_region_exactly() {
    let extent = Extent::new(24, 20, 16);
    let spacing = Spacing::new(0.5, 0.5, 0.5);
    let level = Level::new(extent, spacing);
    let region = Region::new(
        Vec3::new(0.5, -0.25, 0.75),
        [
            Vec3::new(1.0, 0.0, 1.0).normalize(),
            Vec3::Y,
            Vec3::new(-1.0, 0.0, 1.0).normalize(),
        ],
        Vec3::new(3.0, 2.5, 4.0),
    );
    let mask = Mask::boxed(region, level);
    let mut inside = 0;
    for z in 0..extent.z() {
        for y in 0..extent.y() {
            for x in 0..extent.x() {
                let centre = level.voxel_center([x as f32, y as f32, z as f32]);
                let expected = region.contains(Vec3::from(centre));
                assert_eq!(
                    mask.contains(centre),
                    expected,
                    "the voxel at {x},{y},{z} disagrees with the box"
                );
                inside += usize::from(expected);
            }
        }
    }
    assert!(inside > 0, "the tilted box holds no voxel");
    assert!(
        inside < extent.voxel_count() as usize,
        "the tilted box holds the whole volume"
    );
    let shaped = Level::new(Extent::new(40, 24, 12), Spacing::new(0.2, 0.3, 0.7));
    for (axis, up, right, count, half_width, half_height) in [
        (0, Vec3::Z, Vec3::Y, 40u32, 3.6f32, 4.2f32),
        (1, Vec3::Z, Vec3::X, 24u32, 4.0f32, 4.2f32),
        (2, -Vec3::Y, Vec3::X, 12u32, 4.0f32, 3.6f32),
    ] {
        let frame = shaped.slice_frame(axis);
        assert_eq!(frame.count(), count, "the slice spans axis {axis}");
        assert!(
            (Vec3::from(frame.up()) - up).length() < 1.0e-5,
            "slice {axis} raises {up:?} but holds {:?}",
            frame.up()
        );
        assert!(
            (Vec3::from(frame.right()) - right).length() < 1.0e-5,
            "slice {axis} runs {right:?} but holds {:?}",
            frame.right()
        );
        assert!(
            (frame.half_width() - half_width).abs() < 1.0e-4
                && (frame.half_height() - half_height).abs() < 1.0e-4,
            "slice {axis} covers {} by {}",
            frame.half_width(),
            frame.half_height()
        );
    }
}

#[test]
fn hulls_a_sphere_of_points() {
    let radius = 4.0f32;
    let mut points = Vec::new();
    for stack in 1..24u32 {
        let elevation = std::f32::consts::PI * stack as f32 / 24.0;
        for slice in 0..48u32 {
            let azimuth = std::f32::consts::TAU * slice as f32 / 48.0;
            points.push([
                radius * elevation.sin() * azimuth.cos(),
                radius * elevation.sin() * azimuth.sin(),
                radius * elevation.cos(),
            ]);
        }
    }
    let hull = Hull::of(&points).expect("a sphere of points carries a hull");
    let expected = 4.0 / 3.0 * std::f64::consts::PI * f64::from(radius).powi(3);
    let volume = hull.volume();
    assert!(
        volume < expected && volume > 0.9 * expected,
        "the hull holds {volume} of the sphere volume {expected}"
    );
    let diameter = hull.diameter();
    let expected = 2.0 * f64::from(radius);
    assert!(
        (diameter - expected).abs() < 0.05 * expected,
        "the hull diameter is {diameter} and not {expected}"
    );
}
