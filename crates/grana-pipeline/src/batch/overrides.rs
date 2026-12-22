use std::sync::Arc;

use grana_base::fault::Fault;
use grana_protocol::Protocol;

use super::DatasetEntry;

pub(super) fn prepare(protocol: &Protocol) -> Vec<Option<Arc<Protocol>>> {
    protocol
        .overrides()
        .iter()
        .map(|entry| {
            let effective = entry.protocol().clone().without_overrides();
            (effective.stitch() == protocol.stitch()).then(|| Arc::new(effective))
        })
        .collect()
}

pub(super) fn resolve(
    protocol: &Protocol,
    prepared: &[Option<Arc<Protocol>>],
    dataset: &DatasetEntry,
) -> Result<Option<Arc<Protocol>>, Fault> {
    let mut matched = protocol
        .overrides()
        .iter()
        .zip(prepared)
        .filter(|(entry, _)| dataset.matches_override(entry));
    let Some((_, effective)) = matched.next() else {
        return Ok(None);
    };
    if matched.next().is_some() {
        return Err(invalid(
            dataset,
            "two dataset overrides replace this dataset",
        ));
    }
    match effective {
        Some(effective) => Ok(Some(Arc::clone(effective))),
        None => Err(invalid(
            dataset,
            "a dataset override restitches the batch, which runs before the override",
        )),
    }
}

fn invalid(dataset: &DatasetEntry, detail: &str) -> Fault {
    Fault::InvalidOverride {
        path: dataset.path().display().to_string(),
        detail: detail.to_string(),
    }
}
