use std::path::PathBuf;
use std::sync::Once;

use grana_archive::{Block, Channel, Fill, ImageSpec};
use grana_format::zarr::Image;
use grana_volume::{
    Extent, Intensity, Level, NoData, Spacing, VoxelData, VoxelFormat, VoxelSemantics,
};

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn directory(name: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("grana-zarr-derived-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    path.join("image.ome.zarr")
}

#[test]
fn a_derived_level_skips_no_data_and_reduces_by_channel_semantics() {
    ledger();
    let path = directory("semantics");
    let levels = [
        Level::new(
            Extent::checked(4, 4, 1).expect("the fine extent is valid"),
            Spacing::new(1.0, 1.0, 1.0),
        ),
        Level::new(
            Extent::checked(2, 2, 1).expect("the coarse extent is valid"),
            Spacing::new(2.0, 2.0, 1.0),
        ),
    ];
    let fine = [7u16, 2, 6, 4, 7, 7, 8, 10, 7, 7, 3, 3, 7, 7, 1, 9];
    let filler = move |block: Block| {
        assert_eq!(
            block.level, 0,
            "the derived level reads the written finest level"
        );
        let mut values = Vec::with_capacity(block.voxels());
        for z in 0..block.extent[2] {
            for y in 0..block.extent[1] {
                for x in 0..block.extent[0] {
                    let at = (block.origin[0] + x)
                        + 4 * ((block.origin[1] + y) + 4 * (block.origin[2] + z));
                    values.push(fine[at as usize]);
                }
            }
        }
        Ok(VoxelData::U16(values))
    };
    let channel = Channel {
        name: "channel",
        tint: [0.8, 0.8, 0.8],
        data: Intensity::new(0.0, 10.0),
        window: Intensity::new(0.0, 10.0),
        background: 0.0,
        color_table: None,
        illumination: None,
        appearance: None,
        no_data: NoData::U16(7),
        semantics: VoxelSemantics::Scalar,
    };
    let cancel = grana_sync::Cancel::new();
    let mut progress = |_: usize, _: usize| {};
    let mut spec = ImageSpec {
        name: "derived",
        channels: std::slice::from_ref(&channel),
        levels: &levels,
        placement: [0.0; 3],
        frames: 1,
        interval: Some(1.0),
        sample: VoxelFormat::U16,
        calibration: grana_volume::Calibration::Declared,
        fill: Fill::FinestLevel(&filler),
        cancel: &cancel,
        progress: &mut progress,
        sidecar: None,
    };
    grana_format::zarr::write_image(&path, &mut spec).expect("the derived dataset writes");
    let image = Image::open(&path).expect("the derived dataset opens");
    assert_eq!(image.pyramid().level_count(), 2);
    assert_eq!(
        image.pyramid().channels()[0].no_data(),
        Some(NoData::U16(7))
    );
    let coarse = image
        .read_region(0, 1, 0, 0..2, 0..2, 0..1)
        .expect("the derived level reads");
    let VoxelData::U16(values) = coarse else {
        panic!("the derived dataset holds u16 voxels");
    };
    assert_eq!(
        values,
        vec![2, 7, 7, 4],
        "no-data children leave the mean and a pure no-data bin keeps the fill"
    );
}
