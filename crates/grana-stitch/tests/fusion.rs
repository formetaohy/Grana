use std::path::{Path, PathBuf};
use std::sync::Once;

use grana_exec::Cancel;
use grana_image::{Image, Source};
use grana_volume::{Extent, Level};

const SIZE: [u32; 3] = [32, 20, 13];
const LEDGER: u64 = 1 << 30;
const DARK: f32 = 0.2;
const BRIGHT: f32 = 0.6;
const AMPLITUDE: f32 = 0.6;

struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("grana-stitch-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("tiles")).expect("the scratch directory is writable");
        Self { root }
    }

    fn tile(&self, name: &str, baseline: f32) -> PathBuf {
        let spec = self.root.join(format!("{name}.toml"));
        let [x, y, z] = SIZE;
        std::fs::write(
            &spec,
            format!(
                "name = \"{name}\"
extent = [{x}, {y}, {z}]
spacing = [1.0, 1.0, 1.0]
                 format = \"f32\"
signal = {{ kind = \"spheres\", radius = 3.0, spacing = 12.0,                  baseline = {baseline}, amplitude = {AMPLITUDE} }}
"
            ),
        )
        .expect("the spec is writable");
        let path = self.root.join("tiles").join(format!("{name}.zarr"));
        grana_synth::synthesize_file(&spec, &path).expect("the tile is synthesised");
        path
    }

    fn output(&self) -> PathBuf {
        self.root.join("stitched.zarr")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn tile_extent() -> Extent {
    Extent::new(SIZE[0], SIZE[1], SIZE[2])
}

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(LEDGER));
}

fn read(path: &Path) -> (Level, Vec<f32>) {
    let image = Image::open(&Source::file(path.to_path_buf())).expect("the dataset opens");
    let level = image.pyramid().level(0);
    let extent = level.extent();
    let ranges = [0..extent.x(), 0..extent.y(), 0..extent.z()];
    let data = image
        .read_region(0, 0, 0, &ranges, &grana_warp::Warp::IDENTITY)
        .expect("the region reads");
    let count = extent.voxel_count() as usize;
    (level, (0..count).map(|index| data.value(index)).collect())
}

fn at(values: &[f32], extent: Extent, index: [u32; 3]) -> f32 {
    let dims = [extent.x() as usize, extent.y() as usize];
    values[index[0] as usize + dims[0] * (index[1] as usize + dims[1] * index[2] as usize)]
}

fn contributors(offsets: &[[i64; 2]], x: u32, y: u32) -> Vec<usize> {
    offsets
        .iter()
        .enumerate()
        .filter(|(_, offset)| {
            let low = [offset[0], offset[1]];
            (0..2).all(|axis| {
                let held = i64::from(if axis == 0 { x } else { y }) - low[axis];
                (0..i64::from(SIZE[axis])).contains(&held)
            })
        })
        .map(|(index, _)| index)
        .collect()
}

#[test]
fn stitching_one_overlapping_pair_keeps_the_shared_signal() {
    ledger();
    let scratch = Scratch::new("overlap");
    let tiles = [scratch.tile("tile_a", 0.3), scratch.tile("tile_b", 0.3)];
    let summary = grana_stitch::stitch(
        &grana_stitch::Request {
            tiles: tiles
                .iter()
                .map(|path| Source::file(path.clone()))
                .collect(),
            output: scratch.output(),
            rows: 1,
            columns: 2,
            channel: 0,
            series: 0,
        },
        &Cancel::default(),
    )
    .expect("the pair stitches");
    assert_eq!(summary.depth(), SIZE[2]);
    assert_eq!(summary.offsets().len(), 2);

    let sources = tiles.iter().map(|path| read(path).1).collect::<Vec<_>>();
    let (level, fused) = read(&scratch.output());
    let extent = level.extent();
    assert_eq!(extent.x(), summary.width());
    assert_eq!(extent.y(), summary.height());
    let mut shared = 0usize;
    for z in 0..extent.z() {
        for y in 0..extent.y() {
            for x in 0..extent.x() {
                let held = at(&fused, extent, [x, y, z]);
                let held_by = contributors(summary.offsets(), x, y);
                if held_by.is_empty() {
                    assert_eq!(held, 0.0, "no tile covers {x},{y},{z}");
                    continue;
                }
                let local = |tile: usize| {
                    [
                        (x as i64 - summary.offsets()[tile][0]) as u32,
                        (y as i64 - summary.offsets()[tile][1]) as u32,
                        z,
                    ]
                };
                let expected = held_by
                    .iter()
                    .map(|tile| at(&sources[*tile], tile_extent(), local(*tile)))
                    .collect::<Vec<_>>();
                assert!(
                    expected
                        .iter()
                        .all(|value| (value - expected[0]).abs() < 1.0e-6),
                    "the identical tiles hold one shared signal at {x},{y},{z}: {expected:?}"
                );
                assert!(
                    (held - expected[0]).abs() < 1.0e-5,
                    "the fused voxel at {x},{y},{z} keeps the shared signal: {held} against {}",
                    expected[0]
                );
                if held != 0.0 {
                    shared += 1;
                }
            }
        }
    }
    assert!(
        shared >= (SIZE[0] * SIZE[1] * SIZE[2]) as usize,
        "the mosaic covers at least one tile: {shared}"
    );
}

#[test]
fn stitching_an_overlap_of_two_gains_keeps_the_weighted_mean() {
    ledger();
    let scratch = Scratch::new("gain");
    let tiles = [scratch.tile("tile_a", DARK), scratch.tile("tile_b", BRIGHT)];
    let summary = grana_stitch::stitch(
        &grana_stitch::Request {
            tiles: tiles
                .iter()
                .map(|path| Source::file(path.clone()))
                .collect(),
            output: scratch.output(),
            rows: 1,
            columns: 2,
            channel: 0,
            series: 0,
        },
        &Cancel::default(),
    )
    .expect("the pair stitches");
    let sources = tiles.iter().map(|path| read(path).1).collect::<Vec<_>>();
    let (level, fused) = read(&scratch.output());
    let extent = level.extent();
    let mut blended = 0usize;
    for z in 0..extent.z() {
        for y in 0..extent.y() {
            for x in 0..extent.x() {
                let held = at(&fused, extent, [x, y, z]);
                let held_by = contributors(summary.offsets(), x, y);
                if held_by.is_empty() {
                    continue;
                }
                let local = |tile: usize| {
                    [
                        (x as i64 - summary.offsets()[tile][0]) as u32,
                        (y as i64 - summary.offsets()[tile][1]) as u32,
                        z,
                    ]
                };
                let expected = held_by
                    .iter()
                    .map(|tile| at(&sources[*tile], tile_extent(), local(*tile)))
                    .collect::<Vec<_>>();
                let low = expected.iter().copied().fold(f32::INFINITY, f32::min);
                let high = expected.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                assert!(
                    held >= low - 1.0e-5 && held <= high + 1.0e-5,
                    "the fused voxel at {x},{y},{z} stays between its sources: {held} in {low}..{high}"
                );
                if held_by.len() > 1 && high - low > 1.0e-3 {
                    assert!(
                        held > low + 1.0e-5 && held < high - 1.0e-5,
                        "the overlap blends instead of hard pasting at {x},{y},{z}: {held} in {low}..{high}"
                    );
                    blended += 1;
                }
            }
        }
    }
    assert!(
        blended >= SIZE[0] as usize,
        "the overlap blends over a whole seam: {blended}"
    );
}
