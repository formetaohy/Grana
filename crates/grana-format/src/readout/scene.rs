use std::path::Path;
use std::sync::OnceLock;

use crate::core::FileInfo;
use grana_core::Extent;

use crate::readout::error::Error;
use crate::readout::open;

const RGB_SAMPLES: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    extent: Extent,
    channels: usize,
    frames: u32,
    name: Option<String>,
}

impl Scene {
    fn new(extent: Extent, channels: usize, frames: u32, name: Option<String>) -> Self {
        Self {
            extent,
            channels,
            frames,
            name,
        }
    }

    pub fn extent(&self) -> Extent {
        self.extent
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

pub fn scenes(path: &Path) -> Result<Vec<Scene>, Error> {
    let document = open::open(path)?;
    describe(path, &document.info)
}

pub fn scene_count(path: &Path) -> Result<usize, Error> {
    scenes(path).map(|scenes| scenes.len())
}

pub fn is_supported(path: &Path) -> bool {
    if plain_tiff(path) && !crate::tiff::family::is_slide_tiff(path) {
        return false;
    }
    open::registry().detect(path).is_ok()
}

pub fn has_extension(path: &Path) -> bool {
    if plain_tiff(path) && !crate::tiff::family::is_slide_tiff(path) {
        return false;
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    extensions().iter().any(|known| {
        let suffix = format!(".{}", known.to_ascii_lowercase());
        lower.len() > suffix.len() && lower.ends_with(&suffix)
    })
}

fn plain_tiff(path: &Path) -> bool {
    !path.is_dir()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("tif") || extension.eq_ignore_ascii_case("tiff")
            })
}

pub fn extensions() -> &'static [String] {
    static EXTENSIONS: OnceLock<Vec<String>> = OnceLock::new();
    EXTENSIONS.get_or_init(|| {
        open::registry()
            .descriptors()
            .into_iter()
            .flat_map(|descriptor| descriptor.extensions)
            .collect()
    })
}

pub fn dataset_name(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let inner = crate::core::gzip::strip_gz(name);
    Path::new(inner)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("dataset")
        .to_string()
}

pub(crate) fn describe(path: &Path, info: &FileInfo) -> Result<Vec<Scene>, Error> {
    if info.images.is_empty() {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Readout,
            path,
            "the file holds no image",
        ));
    }
    info.images
        .iter()
        .map(|image| {
            let extent = Extent::checked(
                positive(path, image.size_x, "width")?,
                positive(path, image.size_y, "height")?,
                positive(path, image.size_z, "depth")?,
            )
            .ok_or_else(|| {
                crate::error::Error::unsupported(
                    crate::error::Format::Readout,
                    path,
                    "the image extent is outside the supported range",
                )
            })?;
            Ok(Scene::new(
                extent,
                channel_count(path, image.size_c, image.samples_per_pixel)?,
                image.size_t.max(1),
                image.name.clone().filter(|name| !name.trim().is_empty()),
            ))
        })
        .collect()
}

pub(crate) fn channel_count(path: &Path, channels: u32, samples: u32) -> Result<usize, Error> {
    let channels = usize::try_from(channels.max(1)).map_err(|_| {
        crate::error::Error::unsupported(
            crate::error::Format::Readout,
            path,
            "the image declares too many channels",
        )
    })?;
    match samples {
        1 => Ok(channels),
        RGB_SAMPLES => Ok(channels * RGB_SAMPLES as usize),
        other => Err(crate::error::Error::unsupported(
            crate::error::Format::Readout,
            path,
            format!("the image stores {other} samples per pixel"),
        )),
    }
}

fn positive(path: &Path, value: u32, axis: &str) -> Result<u32, Error> {
    if value == 0 {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Readout,
            path,
            format!("the image declares an empty {axis}"),
        ));
    }
    Ok(value)
}
