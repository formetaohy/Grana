use grana_display::Camera;
use grana_render::{Delivery, Frame, FrameInfo, FrameParts, Overlay, Renderer, SlotId};
use grana_scene::Scene;
use wgpu::{Device, Queue, TextureView};

use crate::view::RenderedScene;

pub struct View<'a> {
    pub slot: SlotId,
    pub scene: &'a Scene,
    pub camera: &'a Camera,
    pub size: [u32; 2],
    pub delivery: Delivery,
    pub overlays: &'a [Overlay<'a>],
}

pub struct FrameRequest<'a> {
    pub slot: SlotId,
    pub target: &'a TextureView,
    pub scene: &'a Scene,
    pub rendered: &'a RenderedScene,
    pub camera: &'a Camera,
    pub size: [u32; 2],
    pub delivery: Delivery,
    pub overlays: &'a [Overlay<'a>],
    pub transparent: bool,
    pub floor: Option<usize>,
}

pub fn draw(
    renderer: &mut Renderer,
    device: &Device,
    queue: &Queue,
    request: FrameRequest<'_>,
) -> Result<FrameInfo, String> {
    if let Some(floor) = request.floor {
        renderer.set_export_floor(floor);
    }
    renderer.set_transparent(request.transparent);
    let scene = request.rendered.frame(request.overlays);
    renderer.draw(
        device,
        queue,
        Frame::new(FrameParts {
            slot: request.slot,
            target: request.target,
            size: request.size,
            camera: request.camera,
            viewport: [0, 0, request.size[0], request.size[1]],
            time: request.scene.time(),
            region: request.scene.region,
            clip: request.scene.clip,
            exposure: request.scene.exposure,
            scene: &scene,
            delivery: request.delivery,
        }),
    )
}
