use std::fs;
use std::io;
use std::path::PathBuf;

const FNV_BASE: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

pub(crate) const START: u64 = FNV_BASE;

pub(crate) struct Local {
    root: PathBuf,
}

impl Local {
    pub(crate) fn new(root: &std::path::Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    pub(crate) fn root(&self) -> &std::path::Path {
        &self.root
    }

    pub(crate) fn metadata(&self, key: &str) -> io::Result<Option<(u64, u128, u128)>> {
        let path = self.root.join(key);
        if let Ok(held) = witnessed().lock()
            && let Some(probed) = held.get(&path)
        {
            return Ok(*probed);
        }
        let probed = match fs::metadata(&path) {
            Ok(metadata) => Some((
                metadata.len(),
                grana_file::modified(&metadata),
                grana_file::created(&metadata),
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if let Ok(mut held) = witnessed().lock() {
            held.insert(path, probed);
        }
        Ok(probed)
    }
}

pub(crate) fn seed(base: &std::path::Path, entries: &[(String, u64, u128, u128)]) {
    if let Ok(mut held) = witnessed().lock() {
        for (key, length, modified, created) in entries {
            held.entry(base.join(key))
                .or_insert(Some((*length, *modified, *created)));
        }
    }
}

type Witnessed = std::collections::HashMap<PathBuf, Option<(u64, u128, u128)>>;

fn witnessed() -> &'static std::sync::Mutex<Witnessed> {
    static WITNESSED: std::sync::OnceLock<std::sync::Mutex<Witnessed>> = std::sync::OnceLock::new();
    WITNESSED.get_or_init(|| std::sync::Mutex::new(Witnessed::new()))
}

pub(crate) fn mix(hash: u64, bytes: &[u8]) -> u64 {
    let mut hash = hash;
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::{Local, seed};

    #[test]
    fn seeded_entries_serve_without_touching_the_disk() {
        let root = std::env::temp_dir()
            .join(format!("grana-witness-seed-{}", std::process::id()))
            .join("absent");
        seed(
            &root,
            &[("0".to_string(), 7, 11, 13), ("c/1".to_string(), 9, 17, 19)],
        );
        let local = Local::new(&root);
        assert_eq!(
            local.metadata("0").expect("the seeded entry reads"),
            Some((7, 11, 13)),
            "a manifest walk seeds the stamp of the plane it inventoried"
        );
        assert_eq!(
            local.metadata("c/1").expect("the seeded entry reads"),
            Some((9, 17, 19))
        );
    }
}
