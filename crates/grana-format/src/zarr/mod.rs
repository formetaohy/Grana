mod archive;
mod array_write;
mod axes;
mod chunk;
mod collection;
mod consolidate;
mod draft;
mod element;
mod error;
mod field;
mod frame;
mod hcs;
mod identity;
mod image;
mod journal;
mod label;
mod matrix;
mod metadata;
mod naming;
mod outline;
mod ozx;
mod parallel;
mod plan;
mod root;
mod scene;
mod scene_write;
mod schema;
mod selection;
mod shape;
mod space;
mod spatial;
mod spatial_write;
mod tables;
mod tile;
mod transform;
mod validate;
mod witness;
mod write;

pub use archive::Archive;
pub use array_write::{ArraySpec, write_array};
pub use collection::{Collection, Series, collection};
pub use error::Error;
pub use grana_net::Transfer;
pub use hcs::{
    Field, Kind as GroupKind, Plate, Well, group_path, kind as group_kind, open as open_plate,
};
pub use image::{GroupImage, Image, outlines};
pub use journal::directory as checkpoint_directory;
pub use label::{
    ArchiveSpec as LabelArchiveSpec, Label, LabelSpec, Labels, Written, archive_names,
    read_archive as read_label_archive, write as write_labels,
    write_archive as write_label_archive, write_group_labels,
};
pub use outline::Outline;
pub use ozx::is_archive;
pub use root::Root;
pub use scene::{SceneAxis, SceneInfo, SceneMember, SceneSystem, SceneTransform};
pub use scene_write::{ScenePlacement, SceneWriter};
pub use selection::Selection;
pub use space::{image_space, label_space};
pub use spatial::{
    Elements, Inventory, Points, PolygonShape, ShapeRef, Shapes, TableInventory,
    images as spatial_images, inventory as spatial_inventory, validate_spatial,
};
pub use spatial_write::{
    CircleRow, LabelFill, PointRow, PointsSpec, PolygonRow, ShapeKind, ShapesSpec, SpatialFormat,
    SpatialImageSpec, SpatialLabelSpec, SpatialStore, TableColumn, TableEmbed, TableMatrix,
    TableSpec, TableUns,
};
pub use tables::{Cell, DataFrame, Embed, Matrix, Raw, Table, Tables, Uns};

pub fn spatial_tables(root: &Root) -> Result<Tables, Error> {
    tables::read_at(root, "/")
}
pub use tile::{Decode, clear as clear_decode_cache, drain as drain_decode};
pub use validate::{
    Kind as ValidationKind, Validation, calibration_name, validate as validate_store,
    validate_group as validate_store_group, validate_url as validate_remote_store,
    validate_url_group as validate_remote_group,
};
pub use write::{
    Resume, resume_chunks, write_image, write_image_budgeted, write_image_resumable,
    write_image_resumable_budgeted,
};
