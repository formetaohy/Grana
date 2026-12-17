mod annotation;
mod crosshair;
mod figure;
pub mod filament;
mod labels;
pub mod lineage;
mod link;
mod overlay;

pub use annotation::{
    Item as AnnotationItem, Part as AnnotationPart, Placed as PlacedAnnotation,
    collect as annotations, pick as pick_annotation, volume as volume_annotations,
};
pub use crosshair::{AXIS_COLORS, CrossLine, cross_lines, hit, project, section_frame};
pub use figure::{Contents, instances, marks};
pub use filament::{FilamentHit, FilamentOverlay, pick as pick_filament, plane_point};
pub use labels::{Depth, Label, LabelScratch, Placed as PlacedLabel, labels, volume_labels};
pub use link::{LinkStroke, link_stroke};
pub use overlay::{
    Caption, Handle, Legend, LegendDomain, Viewport, caption, handles, legends, paint,
};

pub fn value(value: f32, unit: grana_measure::Unit, decimals: u8) -> String {
    grana_measure::with_unit(f64::from(value), unit, decimals as usize)
}
