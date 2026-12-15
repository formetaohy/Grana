use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{Duration, SystemTime};

use grana_archive::{Block, Channel, Fill, ImageSpec};
use grana_format::zarr::Image;
use grana_volume::{Extent, Intensity, Level, Spacing, VoxelData, VoxelFormat};

static ONCE: Once = Once::new();

fn ledger() {
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn directory(name: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("grana-zarr-identity-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    path
}

fn write_dataset(path: &Path, base: u16) {
    let levels = [Level::new(
        Extent::checked(16, 16, 1).expect("the extent is valid"),
        Spacing::new(1.0, 1.0, 1.0),
    )];
    let filler = move |block: Block| {
        let mut values = Vec::with_capacity(block.voxels());
        for z in 0..block.extent[2] {
            for y in 0..block.extent[1] {
                for x in 0..block.extent[0] {
                    let at = (block.origin[0] + x) + 16 * (block.origin[1] + y) + 256 * z;
                    values.push(base + at as u16);
                }
            }
        }
        Ok(VoxelData::U16(values))
    };
    let channel = Channel {
        name: "channel",
        tint: [0.8, 0.8, 0.8],
        data: Intensity::new(0.0, 4096.0),
        window: Intensity::new(0.0, 4096.0),
        background: 0.0,
        color_table: None,
        illumination: None,
        appearance: None,
        no_data: grana_volume::NoData::zero(VoxelFormat::U16),
        semantics: grana_volume::VoxelSemantics::Scalar,
    };
    let cancel = grana_sync::Cancel::new();
    let mut progress = |_: usize, _: usize| {};
    let mut spec = ImageSpec {
        name: "identity",
        channels: std::slice::from_ref(&channel),
        levels: &levels,
        placement: [0.0; 3],
        frames: 1,
        interval: Some(1.0),
        sample: VoxelFormat::U16,
        calibration: grana_volume::Calibration::Declared,
        fill: Fill::EveryLevel(&filler),
        cancel: &cancel,
        progress: &mut progress,
        sidecar: None,
    };
    grana_format::zarr::write_image(path, &mut spec).expect("the dataset writes");
}

fn backdate_chunks(path: &Path) {
    let backdated = SystemTime::now() - Duration::from_secs(2 * 60 * 60);
    for entry in std::fs::read_dir(path)
        .expect("the dataset lists")
        .flatten()
    {
        let level = entry.path();
        if !level.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(&level)
            .expect("the level lists")
            .flatten()
        {
            let file = file.path();
            if file.is_file() {
                let _ = std::fs::File::options()
                    .write(true)
                    .open(&file)
                    .and_then(|handle| handle.set_modified(backdated));
            }
        }
    }
}

fn read_plane(image: &Image) -> Vec<u16> {
    match image
        .read_region(0, 0, 0, 0..16, 0..16, 0..1)
        .expect("the dataset reads")
    {
        VoxelData::U16(values) => values,
        other => panic!("the dataset holds u16 voxels, not {other:?}"),
    }
}

#[test]
fn rewriting_the_same_path_never_serves_stale_blocks() {
    ledger();
    let root = directory("rewrite").join("image.ome.zarr");
    write_dataset(&root, 0);
    let first = Image::open(&root).expect("the first dataset opens");
    let first_identity = first
        .identity()
        .expect("a local dataset names its identity");
    let first_plane = read_plane(&first);
    assert_eq!(first_plane[0], 0);
    let first_again = read_plane(&first);
    assert_eq!(
        first_again, first_plane,
        "a repeated read serves the cached block"
    );
    std::fs::remove_dir_all(&root).expect("the first dataset is removed");
    write_dataset(&root, 1000);
    backdate_chunks(&root);
    let second = Image::open(&root).expect("the rewritten dataset opens");
    let second_identity = second
        .identity()
        .expect("a rewritten local dataset names its identity");
    assert_ne!(
        first_identity, second_identity,
        "a rewritten dataset carries a new identity"
    );
    let second_plane = read_plane(&second);
    assert_eq!(
        second_plane[0], 1000,
        "a rewritten dataset reads its new voxels instead of the cached ones"
    );
    for (index, value) in second_plane.iter().enumerate() {
        let x = (index % 16) as u16;
        let y = (index / 16) as u16;
        assert_eq!(
            *value,
            1000 + x + 16 * y,
            "every voxel of the rewritten dataset reads back"
        );
    }
}

#[test]
fn parallel_datasets_in_one_process_have_distinct_identities() {
    ledger();
    let root = directory("siblings");
    let first = root.join("first.ome.zarr");
    let second = root.join("second.ome.zarr");
    write_dataset(&first, 0);
    write_dataset(&second, 0);
    let first = Image::open(&first).expect("the first dataset opens");
    let second = Image::open(&second).expect("the second dataset opens");
    assert_ne!(
        first.identity(),
        second.identity(),
        "two sibling datasets never share an identity"
    );
}
