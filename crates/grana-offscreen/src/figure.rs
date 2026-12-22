use glam::Vec3;
use grana_canvas::{Instance, Mark};
use grana_display::Camera;
use grana_figure::annotate::{
    AnnotationItem, Caption, Label, Legend, PlacedAnnotation, PlacedLabel,
};

pub(crate) struct Figure<'a> {
    pub(crate) viewport: &'a crate::Viewport,
    pub(crate) camera: &'a Camera,
    pub(crate) labels: &'a [Label],
    pub(crate) annotations: &'a [AnnotationItem],
    pub(crate) world: Vec3,
    pub(crate) legends: &'a [Legend],
    pub(crate) caption: Option<&'a Caption>,
    pub(crate) backdrop: bool,
    pub(crate) scale_bar: bool,
    pub(crate) space: grana_core::Space,
    pub(crate) directions: Option<grana_core::Directions>,
    pub(crate) anatomy: grana_core::Anatomy,
}

struct Prepared {
    size: [u32; 2],
    world_per_point: f32,
    labels: Vec<PlacedLabel>,
    annotations: Vec<PlacedAnnotation>,
}

fn prepare(figure: &Figure<'_>, scratch: &mut grana_figure::annotate::LabelScratch) -> Prepared {
    let [_, _, width, height] = figure.viewport.region;
    let size = [width, height];
    let rect = grana_canvas::Rect::from_min_size(
        grana_canvas::Vec2::ZERO,
        grana_canvas::Vec2::new(
            figure.viewport.points()[2].max(1.0),
            figure.viewport.points()[3].max(1.0),
        ),
    );
    let aspect = rect.width() / rect.height().max(1.0e-3);
    let view_projection = figure
        .camera
        .view_projection(aspect, 0.5 * figure.world.length());
    let labels = grana_figure::annotate::volume_labels(
        figure.labels,
        view_projection,
        grana_figure::annotate::Depth::new(figure.camera),
        rect,
        scratch,
    );
    let annotations =
        grana_figure::annotate::volume_annotations(figure.annotations, view_projection, rect);
    let world_per_point = 2.0 * figure.camera.distance() * (0.5 * figure.camera.fov_y()).tan()
        / rect.height().max(1.0e-3);
    Prepared {
        size,
        world_per_point,
        labels,
        annotations,
    }
}

pub(crate) fn instances(
    ui: &mut grana_canvas::Canvas,
    figure: Figure<'_>,
    scratch: &mut grana_figure::annotate::LabelScratch,
) -> Vec<Instance> {
    let prepared = prepare(&figure, scratch);
    assert_eq!(
        prepared.size, figure.viewport.size,
        "the figure covers the export"
    );
    grana_figure::annotate::instances(
        ui,
        prepared.size,
        figure.viewport.pixels_per_point,
        prepared.world_per_point,
        grana_figure::annotate::Contents {
            space: figure.space,
            legends: figure.legends,
            caption: figure.caption,
            labels: &prepared.labels,
            annotations: &prepared.annotations,
            scale_bar: figure.scale_bar,
            directions: figure.directions,
            anatomy: figure.anatomy,
            camera: Some(figure.camera),
        },
        figure.backdrop,
    )
}

pub(crate) fn marks(
    ui: &mut grana_canvas::Canvas,
    figure: Figure<'_>,
    scratch: &mut grana_figure::annotate::LabelScratch,
) -> Vec<Mark> {
    let prepared = prepare(&figure, scratch);
    assert_eq!(
        prepared.size, figure.viewport.size,
        "the figure covers the export"
    );
    grana_figure::annotate::marks(
        ui,
        prepared.size,
        figure.viewport.pixels_per_point,
        prepared.world_per_point,
        grana_figure::annotate::Contents {
            space: figure.space,
            legends: figure.legends,
            caption: figure.caption,
            labels: &prepared.labels,
            annotations: &prepared.annotations,
            scale_bar: figure.scale_bar,
            directions: figure.directions,
            anatomy: figure.anatomy,
            camera: Some(figure.camera),
        },
        figure.backdrop,
    )
}
