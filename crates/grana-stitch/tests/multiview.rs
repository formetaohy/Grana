use std::path::{Path, PathBuf};
use std::sync::Once;

use grana_exec::Cancel;
use grana_image::{Image, Source};
use grana_optics::{Psf, PsfParams};
use grana_volume::{Extent, Spacing};
use grana_warp::Warp;

const SIZE: [u32; 3] = [20, 16, 9];
const LEDGER: u64 = 1 << 30;

struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("grana-multiview-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("views")).expect("the scratch directory is writable");
        Self { root }
    }

    fn view(&self, name: &str) -> PathBuf {
        let spec = self.root.join(format!("{name}.toml"));
        let [x, y, z] = SIZE;
        std::fs::write(
            &spec,
            format!(
                "name = \"{name}\"
extent = [{x}, {y}, {z}]
spacing = [1.0, 1.0, 1.0]
format = \"f32\"
signal = {{ kind = \"spheres\", radius = 3.0, spacing = 10.0, baseline = 0.1, amplitude = 0.6 }}
",
            ),
        )
        .expect("the spec is writable");
        let path = self.root.join("views").join(format!("{name}.zarr"));
        grana_synth::synthesize_file(&spec, &path).expect("the view is synthesised");
        path
    }

    fn output(&self) -> PathBuf {
        self.root.join("deconvolved.zarr")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(LEDGER));
}

fn read(path: &Path) -> (Extent, Vec<f32>) {
    let image = Image::open(&Source::file(path.to_path_buf())).expect("the dataset opens");
    let extent = image.pyramid().level(0).extent();
    let ranges = [0..extent.x(), 0..extent.y(), 0..extent.z()];
    let data = image
        .read_region(0, 0, 0, &ranges, &Warp::IDENTITY)
        .expect("the region reads");
    let count = extent.voxel_count() as usize;
    (extent, (0..count).map(|index| data.value(index)).collect())
}

fn gradient_energy(values: &[f32], extent: Extent) -> f64 {
    let dims = [extent.x() as usize, extent.y() as usize];
    let mut total = 0.0f64;
    for z in 0..extent.z() as usize {
        for y in 0..extent.y() as usize {
            for x in 0..extent.x() as usize {
                let index = x + dims[0] * (y + dims[1] * z);
                if x + 1 < dims[0] {
                    let delta = f64::from(values[index + 1] - values[index]);
                    total += delta * delta;
                }
                if y + 1 < dims[1] {
                    let delta = f64::from(values[index + dims[0]] - values[index]);
                    total += delta * delta;
                }
            }
        }
    }
    total
}

#[test]
fn two_views_deconvolve_to_a_readable_volume() {
    if grana_restore::Restorer::shared().is_err() {
        return;
    }
    ledger();
    let scratch = Scratch::new("pair");
    let first = scratch.view("view_a");
    let second = scratch.view("view_b");
    let psf = Psf::theoretical(PsfParams::new(1.2, 0.52, 1.33, 1.33, 0.0));
    let dataset = grana_stitch::Dataset::new(
        vec![
            grana_stitch::View::new(Source::file(first.clone()), 0, Warp::IDENTITY, psf.clone()),
            grana_stitch::View::rotated(
                Source::file(second.clone()),
                0,
                [0.0, 0.0, 1.0],
                0.0,
                [0.0; 3],
                psf,
            ),
        ],
        Extent::new(SIZE[0], SIZE[1], SIZE[2]),
        Spacing::new(1.0, 1.0, 1.0),
        [0.0; 3],
    );
    let summary = grana_stitch::deconvolve_to(
        &dataset,
        &scratch.output(),
        0,
        0,
        &grana_stitch::Settings::new(8, 0.0),
        &Cancel::default(),
    )
    .expect("the views deconvolve");
    assert_eq!(
        [summary.width(), summary.height(), summary.depth()],
        SIZE,
        "the deconvolved volume keeps the dataset extent"
    );
    let (input_extent, input) = read(&first);
    let (extent, values) = read(&scratch.output());
    assert_eq!(
        extent, input_extent,
        "the written volume keeps the view extent"
    );
    assert!(
        values
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0),
        "the deconvolved volume stays physical"
    );
    let mean = |slice: &[f32]| slice.iter().sum::<f32>() / slice.len() as f32;
    let ratio = mean(&values) / mean(&input);
    assert!(
        (0.5..=2.0).contains(&ratio),
        "the deconvolution keeps the signal level: {ratio}"
    );
    assert!(
        gradient_energy(&values, extent) > gradient_energy(&input, input_extent),
        "the deconvolved volume is sharper than its views"
    );
}
