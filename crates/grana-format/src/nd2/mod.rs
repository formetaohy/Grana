mod binary;
mod check;
mod codec;
mod container;
mod error;
mod image;
mod legacy;
mod lv;
mod meta;
mod plane;
mod store;
mod variant;

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::OnceLock;

pub(crate) use check::check;
pub use error::Error;
pub use image::{Image, Scene, dataset_name, scene_count, scenes};

pub(crate) const FORMAT_ID: &str = "nd2";

pub(crate) type Cache = grana_store::Pages<(u64, u64), Vec<u8>, Error>;

pub(crate) fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(|| Cache::new(512 << 20, |samples: &Vec<u8>| samples.len() as u64))
}

pub fn is_nd2(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 12];
    if file.read_exact(&mut head).is_err() {
        return false;
    }
    if head[..4] == container::CHUNK_MAGIC_BYTES {
        return true;
    }
    if head != legacy::SIGNATURE {
        return false;
    }
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("nd2"))
    {
        return true;
    }
    let Ok(len) = file.metadata().map(|meta| meta.len()) else {
        return false;
    };
    if len < 40 || file.seek(SeekFrom::Start(len - 40)).is_err() {
        return false;
    }
    let mut tail = [0u8; 32];
    file.read_exact(&mut tail).is_ok() && &tail == legacy::BOX_MAP_SIGNATURE
}
