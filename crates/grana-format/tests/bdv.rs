use std::path::{Path, PathBuf};

use hdf5_pure::FileBuilder;

fn directory(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("grana-bdv-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path
}

fn cells(dims: [u16; 3]) -> Vec<u16> {
    let [z, y, x] = dims;
    let mut held = Vec::new();
    for zz in 0..z {
        for yy in 0..y {
            for xx in 0..x {
                held.push(zz * 100 + yy * 10 + xx);
            }
        }
    }
    held
}

fn write_dataset(root: &Path, loader: &str) {
    let mut builder = FileBuilder::new();
    let mut time = builder.create_group("t00000");
    for setup in 0..2u32 {
        let mut group = time.create_group(&format!("s{setup:02}"));
        for (level, (dims, chunks)) in [([3u16, 4, 5], [2u64, 2, 3]), ([2, 2, 3], [1, 2, 3])]
            .iter()
            .enumerate()
        {
            let shape = dims.iter().map(|held| u64::from(*held)).collect::<Vec<_>>();
            let mut level_group = group.create_group(&level.to_string());
            level_group
                .create_dataset("cells")
                .with_u16_data(&cells(*dims))
                .with_shape(&shape)
                .with_chunks(chunks)
                .with_deflate(4);
            group.add_group(level_group.finish());
        }
        time.add_group(group.finish());
    }
    builder.add_group(time.finish());
    builder
        .write(root.join("views.h5"))
        .expect("the fixture file writes");
    std::fs::write(
        root.join("views.xml"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<SpimData version="0.2">
<BasePath type="relative">.</BasePath>
<SequenceDescription>
<ImageLoader format="{loader}">
<hdf5 type="relative">views.h5</hdf5>
</ImageLoader>
<ViewSetups>
<ViewSetup><id>0</id><name>angle 0</name><voxelSize><size>0.5 0.25 2.0</size><unit>micrometer</unit></voxelSize><attributes><channel>0</channel></attributes></ViewSetup>
<ViewSetup><id>1</id><name>angle 1</name><voxelSize><size>0.5 0.25 2.0</size><unit>micrometer</unit></voxelSize><attributes><channel>0</channel></attributes></ViewSetup>
</ViewSetups>
<Timepoints type="range"><first>0</first><last>0</last></Timepoints>
</SequenceDescription>
<ViewRegistrations>
<ViewRegistration timepoint="0" setup="0"><ViewTransform type="affine"><affine>1 0 0 1 0 1 0 2 0 0 1 3</affine></ViewTransform></ViewRegistration>
<ViewRegistration timepoint="0" setup="1"><ViewTransform type="affine"><affine>1 0 0 10 0 1 0 0 0 0 1 0</affine></ViewTransform><ViewTransform type="affine"><affine>2 0 0 0 0 1 0 0 0 0 1 0</affine></ViewTransform></ViewRegistration>
</ViewRegistrations>
</SpimData>
"#
        ),
    )
    .expect("the fixture xml writes");
}

#[test]
fn a_bdv_dataset_reads_its_views_levels_and_registrations() {
    let root = directory("pair");
    write_dataset(&root, "bdv.hdf5");
    let xml = root.join("views.xml");
    assert!(grana_format::bdv::is_bdv(&xml));

    let data = grana_format::bdv::xml::parse(&xml).expect("the manifest parses");
    assert_eq!(data.timepoints, [0]);
    assert_eq!(data.setups.len(), 2);
    assert_eq!(data.setups[0].voxel, Some([0.5, 0.25, 2.0]));
    assert_eq!(data.setups[0].unit.as_deref(), Some("micrometer"));
    let first = data
        .registrations
        .iter()
        .find(|held| held.setup == 0)
        .expect("the first registration");
    assert_eq!(first.composed().apply([1.0, 2.0, 3.0]), [2.0, 4.0, 6.0]);
    let second = data
        .registrations
        .iter()
        .find(|held| held.setup == 1)
        .expect("the second registration");
    assert_eq!(
        second.composed().apply([1.0, 2.0, 3.0]),
        [12.0, 2.0, 3.0],
        "the last listed transform applies first"
    );

    let image = grana_format::bdv::Image::open(&xml, 0).expect("the first view opens");
    assert_eq!(image.scenes().len(), 2);
    assert_eq!(image.scenes()[1].name(), Some("angle 1"));
    assert_eq!(
        image.warp(0).translation(),
        [-0.5, -0.5, -6.0],
        "the view registration reaches the display warp"
    );
    let second_warp = grana_format::bdv::Image::open(&xml, 1)
        .expect("the second view opens")
        .warp(0)
        .translation();
    assert!(
        second_warp[0] != image.warp(0).translation()[0],
        "each view carries its own registration"
    );
    assert_eq!(image.scenes()[0].extent().x(), 5);
    assert_eq!(image.scenes()[0].extent().y(), 4);
    assert_eq!(image.scenes()[0].extent().z(), 3);
    let pyramid = image.pyramid();
    assert_eq!(pyramid.level_count(), 2);
    assert_eq!(pyramid.frame_count(), 1);
    assert_eq!(pyramid.channel_count(), 1);
    let fine = pyramid.level(0).spacing().axes();
    assert!((fine[0] - 0.5).abs() < 1e-6);
    assert!((fine[1] - 0.25).abs() < 1e-6);
    assert!((fine[2] - 2.0).abs() < 1e-6);
    let coarse = pyramid.level(1).spacing().axes();
    assert!((coarse[0] - 0.5 * 5.0 / 3.0).abs() < 1e-6, "{coarse:?}");
    assert!((coarse[1] - 0.5).abs() < 1e-6, "{coarse:?}");
    assert!((coarse[2] - 3.0).abs() < 1e-6, "{coarse:?}");

    let region = image
        .read_region(0, 0, 0, 1..3, 1..3, 1..2)
        .expect("the region reads");
    let grana_volume::VoxelData::U16(values) = region else {
        panic!("the cells read back as their stored type");
    };
    assert_eq!(values, [111, 112, 121, 122]);

    let coarse_values = image
        .read_region(0, 1, 0, 0..3, 0..2, 0..2)
        .expect("the coarse level reads");
    let grana_volume::VoxelData::U16(values) = coarse_values else {
        panic!("the coarse cells read back as their stored type");
    };
    assert_eq!(values[values.len() - 1], 112);

    let second = grana_format::bdv::Image::open(&xml, 1).expect("the second view opens");
    assert_eq!(second.scenes()[1].extent(), image.scenes()[1].extent());
}

#[test]
fn the_h5py_written_fixture_opens_when_supplied() {
    let Some(root) = std::env::var_os("GRANA_BDV_SAMPLE") else {
        return;
    };
    let xml = PathBuf::from(root).join("views.xml");
    let image = grana_format::bdv::Image::open(&xml, 0).expect("the h5py fixture opens");
    let region = image
        .read_region(0, 0, 0, 1..3, 1..3, 1..2)
        .expect("the region reads");
    let grana_volume::VoxelData::U16(values) = region else {
        panic!("the cells read back as their stored type");
    };
    assert_eq!(values, [111, 112, 121, 122]);
}

#[test]
fn an_unknown_loader_format_is_rejected_by_name() {
    let root = directory("loader");
    write_dataset(&root, "bdv.n5");
    let error = grana_format::bdv::Image::open(&root.join("views.xml"), 0)
        .expect_err("the N5 loader is refused");
    assert!(
        error.to_string().contains("bdv.n5"),
        "the rejection names the loader: {error}"
    );
}

#[test]
fn a_view_index_past_the_setups_is_rejected() {
    let root = directory("range");
    write_dataset(&root, "bdv.hdf5");
    let error = grana_format::bdv::Image::open(&root.join("views.xml"), 2)
        .expect_err("the third view does not exist");
    assert!(
        error.to_string().contains("view 2"),
        "the rejection names the view: {error}"
    );
}
