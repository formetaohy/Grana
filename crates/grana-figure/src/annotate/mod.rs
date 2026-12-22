mod annotation;
mod copy;
mod crosshair;
mod figure;
mod labels;
pub mod lineage;
mod link;
mod overlay;

pub use annotation::{
    Item as AnnotationItem, Placed as PlacedAnnotation, collect as annotations,
    volume as volume_annotations,
};
pub use figure::{Contents, instances, marks};
pub use labels::{Depth, Label, LabelScratch, Placed as PlacedLabel, labels, volume_labels};
pub use link::{LinkStroke, link_stroke};
pub use overlay::{Caption, Legend, LegendDomain, caption, legends};

pub fn value(value: f32, unit: grana_measure::Unit, decimals: u8) -> String {
    grana_measure::with_unit(f64::from(value), unit, decimals as usize)
}
