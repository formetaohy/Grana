mod camera;
mod color;
mod material;
mod palette;
mod shading;
mod size;
mod slice;

pub use camera::{APERTURE_LIMIT, Camera, CameraProjection, CameraState, FOCUS_LIMIT};
pub use color::{ColorState, Coloring, Extent, merged};
pub use material::Material;
pub use palette::{CATEGORICAL, GROUP_NEUTRAL, Palette, categorical, group_tint, identity};
pub use shading::{AZIMUTH_LIMIT, DEFAULT_AZIMUTH, DEFAULT_ELEVATION, ELEVATION_LIMIT, Shading};
pub use size::OutputSize;
pub use slice::{Plane, Slice};
