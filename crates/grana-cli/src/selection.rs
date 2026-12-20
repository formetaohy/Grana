use grana_image::Selection;

use crate::Error;
use crate::command::SelectionArgs;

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
            .map_err(|error| Error::invalid(error.to_string()))?;
    }
    let group = match group {
        Some(group) => {
            let trimmed = group.trim().trim_matches('/');
            if trimmed.is_empty() {
                return Err(Error::invalid("--group needs a zarr group path"));
            }
            selection
                .insert(trimmed)
                .map_err(|error| Error::invalid(error.to_string()))?;
            Some(format!("/{trimmed}"))
        }
        None => None,
    };
    Ok((group, selection))
}
