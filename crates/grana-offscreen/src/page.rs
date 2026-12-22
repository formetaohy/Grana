use std::path::PathBuf;

use crate::plan::{Destination, Plan};

pub(crate) fn write(plan: &Plan) -> Option<Result<PathBuf, grana_base::fault::Fault>> {
    let Destination::Chart { path, page } = plan.destination() else {
        return None;
    };
    Some((|| {
        crate::plan::validate(plan)?;
        grana_page::write_page(page, path)
    })())
}
