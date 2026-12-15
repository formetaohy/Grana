use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use grana_sync::Mutex;

use crate::Error;
use crate::Result;
use crate::model::Model;

struct Resident {
    path: PathBuf,
    model: Arc<Model>,
}

static RESIDENT: OnceLock<Mutex<Option<Resident>>> = OnceLock::new();

pub(crate) fn acquire(path: &Path) -> Result<Arc<Model>> {
    let resident = RESIDENT.get_or_init(|| Mutex::new(None));
    {
        let guard = resident.lock().map_err(|_| Error::Poisoned)?;
        if let Some(resident) = guard.as_ref()
            && resident.path == path
        {
            grana_log::info!(target: "grana::segment", cache = "hit", "the segmentation model is already resident");
            return Ok(Arc::clone(&resident.model));
        }
    }
    grana_log::info!(target: "grana::segment", cache = "miss", "the segmentation model is not resident");
    let model = Arc::new(Model::open(path)?);
    let mut guard = resident.lock().map_err(|_| Error::Poisoned)?;
    if let Some(resident) = guard.as_ref()
        && resident.path == path
    {
        grana_log::info!(target: "grana::segment", cache = "hit", "the segmentation model is already resident");
        return Ok(Arc::clone(&resident.model));
    }
    *guard = Some(Resident {
        path: path.to_path_buf(),
        model: Arc::clone(&model),
    });
    Ok(model)
}
