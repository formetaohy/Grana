use crate::zarr::Error;
use crate::zarr::root::Root;

pub fn images(root: &Root) -> Result<Vec<String>, Error> {
    if root.path().is_none() {
        return Err(Error::Unsupported {
            path: root.tag("/"),
            detail: "a remote SpatialData store cannot enumerate its images".to_string(),
        });
    }
    root.children("/images")
}
