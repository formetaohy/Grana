use std::path::{Path, PathBuf};
use std::sync::Once;

use grana_exec::Cancel;
use grana_image::{Image, Source};
use grana_optics::{Kernel, MeasuredPsf, Psf};
use grana_volume::{Extent, Spacing};
use grana_warp::Warp;
use hdf5_pure::FileBuilder;

const SIDE: usize = 24;
const SCALE: f32 = 1000.0;

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn truth() -> Vec<f32> {
    let blobs = [
        ([7.0, 8.0, 7.0], 1.1f32, 1.0f32),
        ([16.0, 15.0, 9.0], 1.1, 1.0),
        ([9.0, 16.0, 17.0], 1.1, 1.0),
        ([17.0, 8.0, 18.0], 1.1, 1.0),
        ([12.0, 12.0, 12.0], 0.8, 1.2),
    ];
    let mut values = vec![0.02f32; SIDE * SIDE * SIDE];
    for z in 0..SIDE {
        for y in 0..SIDE {
            for x in 0..SIDE {
                let point = [x as f32, y as f32, z as f32];
                let mut total = 0.02f32;
                for (center, sigma, amplitude) in blobs {
                    let distance = [0, 1, 2]
                        .map(|axis| point[axis] - center[axis])
                        .iter()
                        .map(|value| value * value)
                        .sum::<f32>();
                    total += amplitude * (-distance / (2.0 * sigma * sigma)).exp();
                }
                values[x + SIDE * (y + SIDE * z)] = total;
            }
        }
    }
    values
}

fn sample(values: &[f32], point: [f64; 3]) -> f32 {
    let mut base = [0usize; 3];
    let mut fraction = [0.0f64; 3];
    for axis in 0..3 {
        let room = (SIDE - 2) as f64;
        let floor = point[axis].floor();
        let held = floor.clamp(0.0, room) as usize;
        base[axis] = held;
        fraction[axis] = (point[axis] - held as f64).clamp(0.0, 1.0);
    }
    let mut total = 0.0f64;
    for corner in 0..8usize {
        let mut weight = 1.0f64;
        let mut index = [0usize; 3];
        for axis in 0..3 {
            let high = (corner >> axis) & 1 == 1;
            weight *= if high {
                fraction[axis]
            } else {
                1.0 - fraction[axis]
            };
            index[axis] = (base[axis] + usize::from(high)).min(SIDE - 1);
        }
        total += weight * f64::from(values[index[0] + SIDE * (index[1] + SIDE * index[2])]);
    }
    total as f32
}

fn kernel() -> Kernel {
    let sigma = [0.8, 0.8, 2.2];
    let half = [2u32, 2, 5];
    let dims = half.map(|value| 2 * value + 1);
    let mut values = vec![0.0f32; (dims[0] * dims[1] * dims[2]) as usize];
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                let offset = [
                    x as f64 - half[0] as f64,
                    y as f64 - half[1] as f64,
                    z as f64 - half[2] as f64,
                ];
                let distance = (offset[0] / sigma[0]).powi(2)
                    + (offset[1] / sigma[1]).powi(2)
                    + (offset[2] / sigma[2]).powi(2);
                values[(x + dims[0] * (y + dims[1] * z)) as usize] = (-0.5 * distance).exp() as f32;
            }
        }
    }
    Kernel::from_values(dims, values)
}

fn blur(values: &[f32], kernel: &Kernel) -> Vec<f32> {
    let dims = kernel.dims();
    let taps = kernel.values();
    let half = dims.map(|extent| (extent / 2) as i64);
    let side = SIDE as i64;
    let at = |index: i64| index.clamp(0, side - 1) as usize;
    let mut out = vec![0.0f32; values.len()];
    for z in 0..side {
        for y in 0..side {
            for x in 0..side {
                let mut total = 0.0f64;
                for tz in 0..dims[2] as i64 {
                    for ty in 0..dims[1] as i64 {
                        for tx in 0..dims[0] as i64 {
                            let tap = tx + dims[0] as i64 * (ty + dims[1] as i64 * tz);
                            let source = at(x + tx - half[0])
                                + SIDE * (at(y + ty - half[1]) + SIDE * at(z + tz - half[2]));
                            total += f64::from(taps[tap as usize]) * f64::from(values[source]);
                        }
                    }
                }
                out[(x + side * (y + side * z)) as usize] = total as f32;
            }
        }
    }
    out
}

fn turned(truth: &[f32]) -> Vec<f32> {
    let mut held = vec![0.0f32; SIDE * SIDE * SIDE];
    for z in 0..SIDE {
        for y in 0..SIDE {
            for x in 0..SIDE {
                let point = [x as f64, 23.0 - z as f64, y as f64];
                held[x + SIDE * (y + SIDE * z)] = sample(truth, point);
            }
        }
    }
    held
}

fn write_bdv(root: &Path, registered: bool) {
    let truth = truth();
    let kernel = kernel();
    let views = [blur(&truth, &kernel), blur(&turned(&truth), &kernel)];
    let mut builder = FileBuilder::new();
    let mut time = builder.create_group("t00000");
    for (setup, view) in views.iter().enumerate() {
        let cells: Vec<u16> = view
            .iter()
            .map(|value| (value * SCALE).round().clamp(0.0, f32::from(u16::MAX)) as u16)
            .collect();
        let mut group = time.create_group(&format!("s{setup:02}"));
        let mut level = group.create_group("0");
        level
            .create_dataset("cells")
            .with_u16_data(&cells)
            .with_shape(&[SIDE as u64, SIDE as u64, SIDE as u64])
            .with_chunks(&[4, 8, 8])
            .with_deflate(4);
        group.add_group(level.finish());
        time.add_group(group.finish());
    }
    builder.add_group(time.finish());
    builder
        .write(root.join("views.h5"))
        .expect("the fixture writes");
    let second = if registered {
        r#"<ViewRegistration timepoint="0" setup="1"><ViewTransform type="affine"><affine>1 0 0 0 0 1 0 23 0 0 1 0</affine></ViewTransform><ViewTransform type="affine"><affine>1 0 0 0 0 0 -1 0 0 1 0 0</affine></ViewTransform></ViewRegistration>"#
    } else {
        ""
    };
    std::fs::write(
        root.join("views.xml"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<SpimData version="0.2">
<BasePath type="relative">.</BasePath>
<SequenceDescription>
<ImageLoader format="bdv.hdf5">
<hdf5 type="relative">views.h5</hdf5>
</ImageLoader>
<ViewSetups>
<ViewSetup><id>0</id><name>angle 0</name><voxelSize><size>1 1 1</size><unit>micrometer</unit></voxelSize></ViewSetup>
<ViewSetup><id>1</id><name>angle 1</name><voxelSize><size>1 1 1</size><unit>micrometer</unit></voxelSize></ViewSetup>
</ViewSetups>
<Timepoints type="range"><first>0</first><last>0</last></Timepoints>
</SequenceDescription>
<ViewRegistrations>
<ViewRegistration timepoint="0" setup="0"><ViewTransform type="affine"><affine>1 0 0 0 0 1 0 0 0 0 1 0</affine></ViewTransform></ViewRegistration>
{second}
</ViewRegistrations>
</SpimData>
"#
        ),
    )
    .expect("the manifest writes");
}

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("grana-stitch-bdv-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the scratch directory is writable");
    root
}

fn rmse(values: &[f32], truth: &[f32]) -> f64 {
    let margin = 3i64;
    let side = SIDE as i64;
    let mut total = 0.0f64;
    let mut count = 0.0f64;
    for z in margin..side - margin {
        for y in margin..side - margin {
            for x in margin..side - margin {
                let index = (x + side * (y + side * z)) as usize;
                let delta = f64::from(values[index]) - f64::from(truth[index]);
                total += delta * delta;
                count += 1.0;
            }
        }
    }
    (total / count).sqrt()
}

#[test]
fn a_bdv_dataset_deconvolves_through_its_registrations() {
    ledger();
    let root = scratch("pair");
    write_bdv(&root, true);
    let xml = root.join("views.xml");
    let psf = Psf::measured(MeasuredPsf::new(
        Spacing::new(1.0, 1.0, 1.0),
        vec![kernel()],
    ));
    let dataset = grana_stitch::load_bdv(&xml, 0, &|_| psf.clone()).expect("the dataset loads");
    assert_eq!(dataset.views().len(), 2);
    assert_eq!(dataset.extent(), Extent::new(24, 24, 24));
    assert_eq!(dataset.origin(), [0.0, 0.0, 0.0]);
    assert_eq!(dataset.spacing().axes(), [1.0, 1.0, 1.0]);

    let warp = dataset.views()[1].warp();
    let viewer = Image::open(&Source::file_series(xml.clone(), 1))
        .expect("the registered view opens for display");
    assert_eq!(
        viewer.warp(),
        warp,
        "the display chain keeps the view registration"
    );
    for point in [[3.0, 5.0, 7.0], [11.5, 11.5, 11.5], [20.0, 4.0, 18.0]] {
        let model = [point[0] - 0.5, 23.0 - (point[2] - 0.5), point[1] - 0.5];
        let physical = model.map(|value| value + 0.5);
        let placed = warp.placed(physical);
        for axis in 0..3 {
            assert!(
                (placed[axis] - point[axis]).abs() < 1e-4,
                "the gather warp inverts the registration on axis {axis}: {placed:?} against {point:?}"
            );
        }
    }

    if grana_restore::Restorer::shared().is_err() {
        let _ = std::fs::remove_dir_all(&root);
        return;
    }
    let output = root.join("deconvolved.zarr");
    grana_stitch::deconvolve_to(
        &dataset,
        &output,
        0,
        0,
        &grana_stitch::Settings::new(25, 0.0),
        &Cancel::default(),
    )
    .expect("the views deconvolve");
    let image = Image::open(&Source::file(output.clone())).expect("the output opens");
    let extent = image.pyramid().level(0).extent();
    assert_eq!(extent, Extent::new(24, 24, 24));
    let ranges = [0..extent.x(), 0..extent.y(), 0..extent.z()];
    let data = image
        .read_region(0, 0, 0, &ranges, &Warp::IDENTITY)
        .expect("the output reads");
    let restored: Vec<f32> = (0..extent.voxel_count() as usize)
        .map(|index| data.value(index) / SCALE)
        .collect();
    let truth = truth();
    let blurred = blur(&truth, &kernel());
    let restored_error = rmse(&restored, &truth);
    let blurred_error = rmse(&blurred, &truth);
    assert!(
        restored_error < blurred_error * 0.75,
        "the file-level restoration beats the blurred view: {restored_error} against {blurred_error}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_view_without_registration_is_rejected() {
    ledger();
    let root = scratch("missing");
    write_bdv(&root, false);
    let psf = Psf::measured(MeasuredPsf::new(
        Spacing::new(1.0, 1.0, 1.0),
        vec![kernel()],
    ));
    let error = match grana_stitch::load_bdv(&root.join("views.xml"), 0, &|_| psf.clone()) {
        Ok(_) => panic!("the unregistered view is refused"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("no registration"),
        "the rejection names the gap: {error}"
    );
    let _ = std::fs::remove_dir_all(&root);
}
