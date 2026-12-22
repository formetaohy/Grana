use grana_image::Selection;

use crate::Error;
use crate::command::SelectionArgs;

const SELECTION_HINT: &str =
    "pass a zarr group or element path such as --group images/dapi or --select tables/table";

pub(crate) fn resolve(arguments: SelectionArgs) -> Result<(Option<String>, Selection), Error> {
    resolve_parts(arguments.group, &arguments.select)
}

pub(crate) fn resolve_parts(
    group: Option<String>,
    select: &[String],
) -> Result<(Option<String>, Selection), Error> {
    let mut selection = Selection::new();
    for path in select {
        selection
            .insert(path)
            .map_err(|error| Error::invalid_hint(error.to_string(), SELECTION_HINT))?;
    }
    let group = match group {
        Some(group) => {
            let trimmed = group.trim().trim_matches('/');
            if trimmed.is_empty() {
                return Err(Error::invalid_hint(
                    "--group needs a zarr group path",
                    "pass --group images/dapi",
                ));
            }
            selection
                .insert(trimmed)
                .map_err(|error| Error::invalid_hint(error.to_string(), SELECTION_HINT))?;
            Some(format!("/{trimmed}"))
        }
        None => None,
    };
    Ok((group, selection))
}
