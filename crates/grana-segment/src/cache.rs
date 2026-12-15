use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use grana_gpu::{Claim, Consumer, Ledger};
use grana_sync::Mutex;

use crate::Error;
use crate::Result;
use crate::model::Model;

struct Resident {
    path: PathBuf,
    model: Arc<Model>,
    claim: Claim,
}

static RESIDENT: OnceLock<Mutex<Option<Resident>>> = OnceLock::new();

fn claim_resident(ledger: &Arc<Ledger>, bytes: u64) -> Result<Claim> {
    ledger.claim(Consumer::Inference, bytes).ok_or_else(|| {
        Error::input(format!(
            "the segmentation model needs {:.1} GiB of graphics memory, above the {:.1} GiB the graphics allowance leaves free; free graphics memory or segment on a smaller device",
            bytes as f64 / (1u64 << 30) as f64,
            ledger.spare() as f64 / (1u64 << 30) as f64,
        ))
    })
}

pub(crate) fn acquire(path: &Path, ledger: &Arc<Ledger>) -> Result<Arc<Model>> {
    let resident = RESIDENT.get_or_init(|| Mutex::new(None));
    {
        let mut guard = resident.lock().map_err(|_| Error::Poisoned)?;
        if let Some(held) = guard.as_mut()
            && held.path == path
        {
            if !Arc::ptr_eq(held.claim.ledger(), ledger) {
                held.claim = claim_resident(ledger, held.model.resident_bytes())?;
            }
            grana_log::info!(target: "grana::segment", cache = "hit", "the segmentation model is already resident");
            return Ok(Arc::clone(&held.model));
        }
    }
    grana_log::info!(target: "grana::segment", cache = "miss", "the segmentation model is not resident");
    let model = Arc::new(Model::open(path)?);
    let claim = claim_resident(ledger, model.resident_bytes())?;
    let mut guard = resident.lock().map_err(|_| Error::Poisoned)?;
    if let Some(held) = guard.as_ref()
        && held.path == path
    {
        grana_log::info!(target: "grana::segment", cache = "hit", "the segmentation model is already resident");
        return Ok(Arc::clone(&held.model));
    }
    *guard = Some(Resident {
        path: path.to_path_buf(),
        model: Arc::clone(&model),
        claim,
    });
    Ok(model)
}
