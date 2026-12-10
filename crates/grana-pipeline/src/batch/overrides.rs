use std::sync::Arc;

use grana_i18n::Fault;
use grana_protocol::{OverrideSpec, Protocol};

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
        .filter(|(entry, _)| matches(entry, dataset));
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
    Fault::InvalidCorrection {
        path: dataset.path().display().to_string(),
        detail: detail.to_string(),
    }
}

fn matches(entry: &OverrideSpec, dataset: &DatasetEntry) -> bool {
    entry.group().is_none_or(|group| group == dataset.group())
        && entry
            .scene_name()
            .is_none_or(|name| dataset.scene_name().as_deref() == Some(name))
        && entry.scene().is_none_or(|scene| scene == dataset.scene())
        && entry
            .well_row()
            .is_none_or(|row| dataset.well_row() == Some(row))
        && entry
            .well_column()
            .is_none_or(|column| dataset.well_column() == Some(column))
        && entry
            .well_field()
            .is_none_or(|field| dataset.well_field() == Some(field))
        && entry
            .plate()
            .is_none_or(|plate| dataset.plate_label() == Some(plate))
}
