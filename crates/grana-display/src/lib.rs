mod camera;
mod color;
mod flight;
mod material;
mod palette;
mod shading;
mod size;
mod slice;
mod surface;

pub use camera::{APERTURE_LIMIT, Camera, CameraProjection, CameraState, FOCUS_LIMIT, Ray, Tile};
pub use color::{ColorState, Coloring, Extent, merged};
pub use flight::Flight;
pub use material::Material;
pub use palette::{
    CATEGORICAL, GROUP_NEUTRAL, Palette, categorical, group_tint, identity, label_colors,
};
pub use shading::{AZIMUTH_LIMIT, DEFAULT_AZIMUTH, DEFAULT_ELEVATION, ELEVATION_LIMIT, Shading};
pub use size::OutputSize;
pub use slice::{Plane, Slice};
pub use surface::SurfaceSize;
