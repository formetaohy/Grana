#[derive(Clone, Copy)]
pub(super) struct View {
    pub(super) region: [u32; 4],
    pub(super) height: u32,
    pub(super) aspect: f32,
}

impl View {
    pub(super) fn new(pixel: [u32; 4], surface: [u32; 2]) -> Self {
        assert!(inside(pixel, surface), "the view lies on the surface");
        let width = pixel[2].max(1);
        let height = pixel[3].max(1);
        Self {
            region: pixel,
            height,
            aspect: width as f32 / height as f32,
        }
    }
}

fn inside(region: [u32; 4], size: [u32; 2]) -> bool {
    region[2] > 0
        && region[3] > 0
        && region[0] + region[2] <= size[0]
        && region[1] + region[3] <= size[1]
}
