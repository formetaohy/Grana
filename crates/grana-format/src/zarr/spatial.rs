use crate::zarr::Error;
use crate::zarr::root::Root;

pub fn images(root: &Root) -> Result<Vec<String>, Error> {
    root.children("/images").map_err(|error| match error {
        Error::Open { path, detail } if root.path().is_none() => Error::Unsupported {
            path,
            detail: format!("a remote SpatialData store cannot enumerate its images: {detail}"),
        },
        other => other,
    })
}
