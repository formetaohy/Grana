use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use grana_image::{Image, Source};
use grana_volume::{Calibration, VoxelFormat};
use serde::Deserialize;

#[derive(Deserialize)]
struct Corpus {
    dataset: Vec<Dataset>,
}

#[derive(Deserialize)]
struct Dataset {
    name: String,
    path: String,
    license: String,
    source: String,
    series: usize,
    #[serde(default)]
    names: Option<Vec<String>>,
    extent: [u32; 3],
    channels: usize,
    frames: u32,
    format: String,
    container: String,
    #[serde(default)]
    family: Option<String>,
    spacing: [f32; 3],
    calibration: String,
    stored: usize,
    interval: f32,
    #[serde(default)]
    placement: Option<[f32; 3]>,
    channel_names: Vec<String>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    intensity: Option<[f32; 2]>,
    digest: String,
    #[serde(default)]
    extra_digests: Vec<String>,
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/data")
}

fn corpus() -> Corpus {
    let path = root().join("corpus.toml");
    let text = std::fs::read_to_string(&path).expect("the corpus manifest reads");
    toml::from_str(&text).expect("the corpus manifest parses")
}

fn format(name: &str) -> VoxelFormat {
    match name {
        "u8" => VoxelFormat::U8,
        "u16" => VoxelFormat::U16,
        "i8" => VoxelFormat::I8,
        "i16" => VoxelFormat::I16,
        "f32" => VoxelFormat::F32,
        other => panic!("the corpus declares the unknown sample format {other}"),
    }
}

fn container(name: &str) -> grana_image::Format {
    match name {
        "tiff" => grana_image::Format::Tiff,
        "czi" => grana_image::Format::Czi,
        "zarr" => grana_image::Format::Zarr,
        "readout" => grana_image::Format::Readout,
        other => panic!("the corpus declares the unknown container {other}"),
    }
}

fn calibration(name: &str) -> Calibration {
    match name {
        "recorded" => Calibration::Recorded,
        "inferred" => Calibration::Inferred,
        "assumed" => Calibration::Assumed,
        "declared" => Calibration::Declared,
        "uncalibrated" => Calibration::Uncalibrated,
        other => panic!("the corpus declares the unknown calibration {other}"),
    }
}

fn family(name: &str) -> grana_readout::Family {
    match name {
        "nikon" => grana_readout::Family::Nikon,
        "leica" => grana_readout::Family::Leica,
        "olympus" => grana_readout::Family::Olympus,
        "zeiss" => grana_readout::Family::Zeiss,
        "imaris" => grana_readout::Family::Imaris,
        "electron" => grana_readout::Family::Electron,
        "slide" => grana_readout::Family::Slide,
        "plate" => grana_readout::Family::Plate,
        other => panic!("the corpus declares the unknown family {other}"),
    }
}

fn digest(image: &Image) -> String {
    let pyramid = image.pyramid();
    let extent = pyramid.level(0).extent();
    let width = extent.x().min(16);
    let height = extent.y().min(16);
    let x = (extent.x() - width) / 2;
    let y = (extent.y() - height) / 2;
    let z = extent.z() / 2;
    let ranges = [x..x + width, y..y + height, z..z + 1];
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for channel in 0..pyramid.channel_count() {
        let data = image
            .read_region(0, 0, channel, &ranges, &grana_warp::Warp::IDENTITY)
            .expect("the corpus centre reads");
        for byte in data.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

fn near(actual: f32, expected: f32) -> bool {
    (actual - expected).abs() <= 1.0e-4 * expected.abs().max(1.0)
}

fn open(path: &Path, series: usize) -> Image {
    let source = grana_image::resolve_series(&Source::file_series(path.to_path_buf(), series))
        .unwrap_or_else(|error| panic!("{} series {series}: {error}", path.display()));
    Image::open_with_cache(&source, None)
        .unwrap_or_else(|error| panic!("{} series {series}: {error}", path.display()))
}

#[test]
fn the_corpus_opens_with_the_properties_its_manifest_declares() {
    for dataset in corpus().dataset {
        assert!(
            !dataset.license.is_empty(),
            "{} declares its license",
            dataset.name
        );
        assert!(
            dataset.source.starts_with("https://"),
            "{} declares its source",
            dataset.name
        );
        let path = root().join(&dataset.path);
        assert_eq!(
            grana_image::series_count(&path).expect("the corpus counts its series"),
            dataset.series,
            "{}",
            dataset.name
        );
        let names = grana_image::series_names(&path).expect("the corpus names its series");
        match &dataset.names {
            Some(declared) => assert_eq!(
                names,
                declared.iter().cloned().map(Some).collect::<Vec<_>>(),
                "{}",
                dataset.name
            ),
            None => assert!(
                names.iter().all(Option::is_none),
                "{} has unnamed series",
                dataset.name
            ),
        }
        let image = open(&path, 0);
        assert_eq!(
            image.format(),
            Some(container(&dataset.container)),
            "{}",
            dataset.name
        );
        if let Some(declared) = &dataset.family {
            assert_eq!(image.family(), Some(family(declared)), "{}", dataset.name);
        }
        let pyramid = image.pyramid();
        let level = pyramid.level(0);
        let extent = level.extent();
        assert_eq!(
            [extent.x(), extent.y(), extent.z()],
            dataset.extent,
            "{} extent",
            dataset.name
        );
        assert_eq!(
            pyramid.channel_count(),
            dataset.channels,
            "{} channels",
            dataset.name
        );
        assert!(
            pyramid
                .channels()
                .iter()
                .all(|channel| channel.format() == format(&dataset.format)),
            "{} sample format",
            dataset.name
        );
        assert_eq!(
            pyramid.frame_count(),
            dataset.frames,
            "{} frames",
            dataset.name
        );
        assert_eq!(
            pyramid.stored(),
            dataset.stored,
            "{} stored levels",
            dataset.name
        );
        assert!(
            near(pyramid.frame_interval(), dataset.interval),
            "{} interval {}",
            dataset.name,
            pyramid.frame_interval()
        );
        let spacing = level.spacing();
        for (actual, expected, axis) in [
            (spacing.x(), dataset.spacing[0], "x"),
            (spacing.y(), dataset.spacing[1], "y"),
            (spacing.z(), dataset.spacing[2], "z"),
        ] {
            assert!(
                near(actual, expected),
                "{} spacing {axis} {actual}",
                dataset.name
            );
        }
        assert_eq!(
            pyramid.calibration(),
            calibration(&dataset.calibration),
            "{} calibration",
            dataset.name
        );
        if let Some(placement) = dataset.placement {
            for (actual, expected) in pyramid.placement().into_iter().zip(placement) {
                assert!(
                    near(actual, expected),
                    "{} placement {actual}",
                    dataset.name
                );
            }
        }
        assert_eq!(
            pyramid
                .channels()
                .iter()
                .map(|channel| channel.name())
                .collect::<Vec<_>>(),
            dataset
                .channel_names
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            "{} channel names",
            dataset.name
        );
        assert_eq!(
            image
                .labels()
                .expect("the corpus reads its labels")
                .names()
                .collect::<Vec<_>>(),
            dataset
                .labels
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            "{} labels",
            dataset.name
        );
        if let Some(intensity) = dataset.intensity {
            let measured = pyramid.channels()[0].statistics().intensity();
            assert!(
                near(measured.min(), intensity[0]) && near(measured.max(), intensity[1]),
                "{} intensity {:?}",
                dataset.name,
                measured
            );
        }
        assert_eq!(digest(&image), dataset.digest, "{} digest", dataset.name);
        assert_eq!(
            dataset.extra_digests.len(),
            dataset.series.saturating_sub(1),
            "{} declares every series digest",
            dataset.name
        );
        for (offset, expected) in dataset.extra_digests.iter().enumerate() {
            assert_eq!(
                digest(&open(&path, offset + 1)),
                *expected,
                "{} series {} digest",
                dataset.name,
                offset + 1
            );
        }
        let mut session = grana_session::Session::new();
        assert!(
            matches!(
                session.begin_load(path.clone()),
                grana_session::Transfer::Started
            ),
            "{} starts opening in a session",
            dataset.name
        );
        let deadline = Instant::now() + Duration::from_secs(120);
        while session.scene().is_none() {
            session.poll();
            std::thread::sleep(Duration::from_millis(2));
            assert!(
                Instant::now() < deadline,
                "{} never opens in a session",
                dataset.name
            );
        }
        let scene = session.scene().expect("the corpus opens in a session");
        assert_eq!(
            scene.frame_count(),
            dataset.frames,
            "{} session frames",
            dataset.name
        );
        assert_eq!(
            scene.dataset.pyramid().channel_count(),
            dataset.channels,
            "{} session channels",
            dataset.name
        );
    }
}
