mod atlas;
mod color;
mod geometry;
mod icon;
mod image;
mod paint;
mod record;
mod recorder;
mod render;
mod style;
mod text;
mod theme;

use grana_gpu::Pipelines;
use paint::{Clip, Instances};

pub use atlas::Atlas;
pub use color::Color;
pub use geometry::{Band, Corners, Edges, Rect};
pub use glam::Vec2;
pub use icon::{Icon, IconStyle};
pub use image::ImageAtlas;
pub use paint::{Instance, Painter};
pub use record::Mark;
pub use recorder::Recorder;
pub use render::{Figure, Renderer};
pub use style::{Border, Fill, State, Surface};
pub use text::{Align, Text, TextLayout, TextStyle};
pub use theme::{Level, Palette, Role, Theme, TypeStyle};

pub struct Canvas {
    renderer: Renderer,
    text: Text,
    images: ImageAtlas,
    theme: Theme,
    scale: f32,
}

impl Canvas {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        pipelines: &Pipelines,
    ) -> Self {
        Self {
            renderer: Renderer::new(device, queue, format, pipelines),
            text: Text::new(device),
            images: ImageAtlas::new(device),
            theme: Theme::dark(),
            scale: 1.0,
        }
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn text(&mut self) -> &mut Text {
        &mut self.text
    }

    pub fn flush(&mut self, queue: &wgpu::Queue) {
        self.text.flush(queue);
        self.images.flush(queue);
    }

    pub fn renderer_and_atlas(&mut self) -> (&mut Renderer, &Atlas, &ImageAtlas) {
        (&mut self.renderer, self.text.atlas(), &self.images)
    }

    pub fn figure_instances(
        &mut self,
        size: Vec2,
        pixels_per_point: f32,
        mut content: impl FnMut(&mut Painter),
    ) -> Vec<Instance> {
        self.text.set_pixels_per_point(pixels_per_point);
        let clip = Clip::new(Rect::from_min_size(Vec2::ZERO, size), Corners::ZERO);
        let mut instances = Instances::default();
        let mut generations = (self.text.generation(), self.images.generation());
        let mut passes = 0;
        loop {
            instances.clear();
            {
                let mut painter =
                    Painter::new(&mut instances, &mut self.text, &mut self.images, clip, None);
                content(&mut painter);
            }
            passes += 1;
            let current = (self.text.generation(), self.images.generation());
            if current == generations {
                break;
            }
            assert!(
                passes < 4,
                "the figure working set exceeds the atlas capacity"
            );
            generations = current;
        }
        self.text.set_pixels_per_point(self.scale);
        instances.material
    }

    pub fn figure_marks(
        &mut self,
        size: Vec2,
        pixels_per_point: f32,
        content: impl FnOnce(&mut Painter),
    ) -> Vec<Mark> {
        self.text.set_pixels_per_point(pixels_per_point);
        let clip = Clip::new(Rect::from_min_size(Vec2::ZERO, size), Corners::ZERO);
        let mut instances = Instances::default();
        let mut marks = Vec::new();
        {
            let mut painter = Painter::new(
                &mut instances,
                &mut self.text,
                &mut self.images,
                clip,
                Some(&mut marks),
            );
            content(&mut painter);
        }
        self.text.set_pixels_per_point(self.scale);
        marks
    }
}
