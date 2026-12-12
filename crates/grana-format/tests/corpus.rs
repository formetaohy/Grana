use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

fn data_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/data")
        .canonicalize()
        .expect("the corpus directory exists")
}

fn digest_plane(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn voxel_bytes(data: &grana_volume::VoxelData) -> Vec<u8> {
    match data {
        grana_volume::VoxelData::U8(v) => bytemuck::cast_slice(v).to_vec(),
        grana_volume::VoxelData::U16(v) => bytemuck::cast_slice(v).to_vec(),
        grana_volume::VoxelData::U32(v) => bytemuck::cast_slice(v).to_vec(),
        grana_volume::VoxelData::U64(v) => bytemuck::cast_slice(v).to_vec(),
        grana_volume::VoxelData::I8(v) => bytemuck::cast_slice(v).to_vec(),
        grana_volume::VoxelData::I16(v) => bytemuck::cast_slice(v).to_vec(),
        grana_volume::VoxelData::I32(v) => bytemuck::cast_slice(v).to_vec(),
        grana_volume::VoxelData::I64(v) => bytemuck::cast_slice(v).to_vec(),
        grana_volume::VoxelData::F32(v) => bytemuck::cast_slice(v).to_vec(),
        grana_volume::VoxelData::F64(v) => bytemuck::cast_slice(v).to_vec(),
    }
}

struct Golden {
    bytes: u64,
    digest: String,
}

fn goldens() -> std::collections::HashMap<String, Golden> {
    let text = include_str!("corpus.golden.toml");
    let table = text
        .parse::<toml::Table>()
        .expect("the corpus golden file parses as toml");
    table
        .into_iter()
        .map(|(name, entry)| {
            let entry = entry
                .as_table()
                .unwrap_or_else(|| panic!("the corpus golden entry {name} is a table"));
            let bytes = entry
                .get("bytes")
                .and_then(toml::Value::as_integer)
                .unwrap_or_else(|| {
                    panic!("the corpus golden entry {name} declares its byte count")
                });
            let digest = entry
                .get("digest")
                .and_then(toml::Value::as_str)
                .unwrap_or_else(|| panic!("the corpus golden entry {name} declares its digest"));
            (
                name,
                Golden {
                    bytes: u64::try_from(bytes).expect("a byte count is positive"),
                    digest: digest.to_string(),
                },
            )
        })
        .collect()
}

fn verify(
    name: &str,
    outcome: Result<Vec<u8>, String>,
    goldens: &std::collections::HashMap<String, Golden>,
) {
    let bytes = match outcome {
        Ok(bytes) => bytes,
        Err(detail) => panic!("the corpus entry {name} fails to read: {detail}"),
    };
    let Some(golden) = goldens.get(name) else {
        panic!(
            "the corpus entry {name} is missing from the golden file; expected digest {}",
            digest_plane(&bytes)
        );
    };
    let digest = digest_plane(&bytes);
    assert_eq!(
        bytes.len() as u64,
        golden.bytes,
        "the corpus entry {name} reads {} bytes but the golden file expects {}",
        bytes.len(),
        golden.bytes
    );
    assert_eq!(
        digest, golden.digest,
        "the corpus entry {name} digests to {digest} but the golden file expects {}",
        golden.digest
    );
}

fn read_level(image: &impl LevelReader, channel_limit: usize) -> Result<Vec<u8>, String> {
    let pyramid = image.pyramid();
    let channels = pyramid.channels().len().min(channel_limit);
    let level = pyramid.level(0);
    let extent = level.extent();
    let mut out = Vec::new();
    for channel in 0..channels {
        let data = image
            .read_region(
                0,
                0,
                channel,
                0..extent.x().min(512),
                0..extent.y().min(512),
                0..extent.z().min(8),
            )
            .map_err(|error| error.to_string())?;
        out.extend(voxel_bytes(&data));
    }
    Ok(out)
}

trait LevelReader {
    fn pyramid(&self) -> &grana_volume::Pyramid;
    fn read_region(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        x: std::ops::Range<u32>,
        y: std::ops::Range<u32>,
        z: std::ops::Range<u32>,
    ) -> Result<grana_volume::VoxelData, Box<dyn std::error::Error>>;
}

macro_rules! reader {
    ($type:ty) => {
        impl LevelReader for $type {
            fn pyramid(&self) -> &grana_volume::Pyramid {
                self.pyramid()
            }
            fn read_region(
                &self,
                time: u32,
                level: usize,
                channel: usize,
                x: std::ops::Range<u32>,
                y: std::ops::Range<u32>,
                z: std::ops::Range<u32>,
            ) -> Result<grana_volume::VoxelData, Box<dyn std::error::Error>> {
                <$type>::read_region(self, time, level, channel, x, y, z)
                    .map_err(|error| Box::new(error) as Box<dyn std::error::Error>)
            }
        }
    };
}

reader!(grana_format::tiff::Image);
reader!(grana_format::ims::Image);
reader!(grana_format::czi::Image);
reader!(grana_format::nd2::Image);
reader!(grana_format::lif::Image);

fn array_group(path: &Path) -> String {
    let mut frontier = vec![path.to_path_buf()];
    while let Some(node) = frontier.pop() {
        let multiscale = std::fs::read_to_string(node.join(".zattrs"))
            .map(|attrs| attrs.contains("\"multiscales\""))
            .unwrap_or(false);
        if multiscale {
            let relative = node
                .strip_prefix(path)
                .map(|relative| {
                    relative
                        .components()
                        .filter_map(|component| match component {
                            std::path::Component::Normal(part) => {
                                Some(part.to_string_lossy().into_owned())
                            }
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_default();
            return format!("/{relative}");
        }
        if let Ok(entries) = std::fs::read_dir(&node) {
            let mut children: Vec<PathBuf> = entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.is_dir())
                .collect();
            children.sort();
            frontier.extend(children);
        }
    }
    "/".to_string()
}

fn read_zarr(path: &Path) -> Result<Vec<u8>, String> {
    let group = array_group(path);
    let root = grana_format::zarr::Root::local(path).map_err(|error| error.to_string())?;
    let image =
        grana_format::zarr::Image::open_root(root, &group).map_err(|error| error.to_string())?;
    let pyramid = image.pyramid();
    let channels = pyramid.channels().len().min(4);
    let level = pyramid.level(0);
    let extent = level.extent();
    let mut out = Vec::new();
    for channel in 0..channels {
        let data = image
            .read_region(
                0,
                0,
                channel,
                0..extent.x().min(512),
                0..extent.y().min(512),
                0..extent.z().min(8),
            )
            .map_err(|error| error.to_string())?;
        out.extend(voxel_bytes(&data));
    }
    Ok(out)
}

#[test]
fn corpus_digests() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
    let goldens = goldens();
    let mut exercised = std::collections::HashSet::new();
    let root = data_root();
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("the corpus lists")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();
    for entry in entries {
        let name = entry
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let lower = name.to_lowercase();
        let outcome = if lower.ends_with(".tif") || lower.ends_with(".tiff") {
            grana_format::tiff::Image::open(&entry, 0)
                .map_err(|error| error.to_string())
                .and_then(|image| read_level(&image, 4))
        } else if lower.ends_with(".ims") {
            grana_format::ims::Image::open(&entry, 0)
                .map_err(|error| error.to_string())
                .and_then(|image| read_level(&image, 4))
        } else if lower.ends_with(".czi") {
            grana_format::czi::Image::open(&entry, 0)
                .map_err(|error| error.to_string())
                .and_then(|image| read_level(&image, 4))
        } else if lower.ends_with(".nd2") {
            grana_format::nd2::Image::open(&entry, 0)
                .map_err(|error| error.to_string())
                .and_then(|image| read_level(&image, 4))
        } else if lower.ends_with(".lif") {
            grana_format::lif::Image::open(&entry, 0)
                .map_err(|error| error.to_string())
                .and_then(|image| read_level(&image, 4))
        } else if lower.ends_with(".zarr") {
            read_zarr(&entry)
        } else {
            continue;
        };
        exercised.insert(name.clone());
        verify(&name, outcome, &goldens);
    }
    for name in goldens.keys() {
        assert!(
            exercised.contains(name),
            "the golden entry {name} names no file in the corpus directory"
        );
    }
}
