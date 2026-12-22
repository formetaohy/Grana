use glam::Vec2;
use grana_canvas::{Canvas, Instance, Mark, Rect};
use grana_core::{Anatomy, Directions, Space};
use grana_display::Camera;

use crate::annotate::annotation::{self, Placed as PlacedAnnotation};
use crate::annotate::labels::{self, Placed as PlacedLabel};
use crate::annotate::overlay::{self, Caption, Legend, Placed};

pub struct Contents<'a> {
    pub space: Space,
    pub legends: &'a [Legend],
    pub caption: Option<&'a Caption>,
    pub labels: &'a [PlacedLabel],
    pub annotations: &'a [PlacedAnnotation],
    pub scale_bar: bool,
    pub directions: Option<Directions>,
    pub anatomy: Anatomy,
    pub camera: Option<&'a Camera>,
}

pub fn instances(
    ui: &mut Canvas,
    size: [u32; 2],
    pixels_per_point: f32,
    world_per_point: f32,
    contents: Contents<'_>,
    backdrop: bool,
) -> Vec<Instance> {
    let points = Vec2::new(
        size[0] as f32 / pixels_per_point,
        size[1] as f32 / pixels_per_point,
    );
    let rect = Rect::from_min_size(Vec2::ZERO, points);
    let placed = contents
        .caption
        .map(|caption| Placed::new(ui.text(), caption, rect));
    ui.figure_instances(points, pixels_per_point, |painter| {
        overlay::figure(
            painter,
            rect,
            world_per_point,
            contents.space,
            contents.legends,
            placed.as_ref(),
            overlay::Frame {
                backdrop,
                scale: contents.scale_bar,
                directions: contents.directions,
                anatomy: contents.anatomy,
                camera: contents.camera,
            },
        );
        labels::paint(painter, rect, contents.labels);
        annotation::paint(painter, rect, contents.annotations);
    })
}

pub fn marks(
    ui: &mut Canvas,
    size: [u32; 2],
    pixels_per_point: f32,
    world_per_point: f32,
    contents: Contents<'_>,
    backdrop: bool,
) -> Vec<Mark> {
    let points = Vec2::new(
        size[0] as f32 / pixels_per_point,
        size[1] as f32 / pixels_per_point,
    );
    let rect = Rect::from_min_size(Vec2::ZERO, points);
    let placed = contents
        .caption
        .map(|caption| Placed::new(ui.text(), caption, rect));
    ui.figure_marks(points, pixels_per_point, |painter| {
        overlay::figure(
            painter,
            rect,
            world_per_point,
            contents.space,
            contents.legends,
            placed.as_ref(),
            overlay::Frame {
                backdrop,
                scale: contents.scale_bar,
                directions: contents.directions,
                anatomy: contents.anatomy,
                camera: contents.camera,
            },
        );
        labels::paint(painter, rect, contents.labels);
        annotation::paint(painter, rect, contents.annotations);
    })
}
