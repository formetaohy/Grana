use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use grana_base::sync::Mutex;

use crate::Result;
use crate::error::Error;
use crate::model::Model;

pub(crate) struct Resident {
    pub(crate) model: Arc<Model>,
    pub(crate) execution: Mutex<()>,
    path: PathBuf,
    stamp: Option<grana_file::Stamp>,
}

static RESIDENT: OnceLock<Mutex<Option<Arc<Resident>>>> = OnceLock::new();

pub(crate) fn acquire(path: &Path) -> Result<Arc<Resident>> {
    let resident = RESIDENT.get_or_init(|| Mutex::new(None));
    let mut guard = resident.lock().map_err(|_| Error::Poisoned)?;
    let stamp = grana_file::Stamp::held(path);
    if let Some(held) = guard.as_ref()
        && held.path == path
        && held.stamp == stamp
    {
        grana_base::info!(target: "grana::segment", cache = "hit", "the segmentation model is already resident");
        return Ok(Arc::clone(held));
    }
    grana_base::info!(target: "grana::segment", cache = "miss", "the segmentation model is not resident");
    let model = Arc::new(Model::open(path)?);
    let held = Arc::new(Resident {
        path: path.to_path_buf(),
        stamp,
        model,
        execution: Mutex::new(()),
    });
    *guard = Some(Arc::clone(&held));
    Ok(held)
}
