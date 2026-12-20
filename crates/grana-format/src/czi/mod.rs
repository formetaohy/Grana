mod binary;
mod check;
mod codec;
mod directory;
mod error;
mod header;
mod image;
mod layout;
mod metadata;
mod plane;
mod segment;
mod store;

use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

pub(crate) use check::check;
pub use error::Error;
pub use image::{Image, Scene, dataset_name, scene_count, scenes};

pub(crate) const FORMAT_ID: &str = "czi";

pub fn is_czi(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 10];
    file.read_exact(&mut head).is_ok() && &head == b"ZISRAWFILE"
}

pub(crate) type Cache = grana_store::Pages<(u64, u64), Vec<u8>, Error>;

pub(crate) fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(|| Cache::new(512 << 20, |samples: &Vec<u8>| samples.len() as u64))
}
