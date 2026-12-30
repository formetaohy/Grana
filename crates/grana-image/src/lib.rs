mod align;
mod error;
mod fingerprint;
mod identity;
mod image;
pub mod mask;
mod metric;
mod plate;
mod read;
mod reader;
mod region;
mod series;
mod slice;
mod source;
mod stats;
pub mod synth;

pub use error::Error;
pub use fingerprint::FINGERPRINT_COVERAGE;
pub use grana_format::zarr::{
    Cell, DataFrame, Decode, Elements, Embed, Inventory as SpatialInventory, Label, Labels, Matrix,
    Points, PolygonShape, Raw, Selection, ShapeRef, Shapes, Table, TableInventory, Tables,
    Transfer, clear_decode_cache,
};
pub use image::Image;
pub use metric::Metric;
pub use plate::{Field, Plate, Well};
pub use reader::{
    Format, dataset_name, is_image, is_remote, plate, plate_at, remote_digest, remote_series_count,
    remote_series_group, remote_series_names, resolve_series, series_count, series_group,
    series_names, spatial_inventory, spatial_tables, supported_extensions,
};
pub use series::Series;
pub use slice::PlaneReuse;
pub use source::Source;
pub use stats::SliceStatistics;

pub fn cache_root() -> Option<std::path::PathBuf> {
    slice::default_root()
}

pub fn clear_cache() -> std::io::Result<u64> {
    cache_root().map_or(Ok(0), |root| slice::clear(&root))
}

pub fn clear_cache_at(root: &std::path::Path) -> std::io::Result<u64> {
    slice::clear(root)
}
