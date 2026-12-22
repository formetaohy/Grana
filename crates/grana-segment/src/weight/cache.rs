use std::path::PathBuf;

use crate::weight::Error;
use crate::weight::model::Model;

pub(crate) fn stored() -> Result<PathBuf, Error> {
    Ok(directory()?.join(Model::FILE))
}

fn directory() -> Result<PathBuf, Error> {
    let base = grana_base::dir::cache()
        .ok_or_else(|| Error::storage("the system holds no cache directory"))?;
    Ok(base.join("models").join("cellpose-sam"))
}
