use std::sync::Arc;

use grana_display::SurfaceSize;
use grana_editor::Message;
use grana_gpu::{Gpu, LostReport};
use grana_ui::Ui;
use winit::window::Window;

const MINIMUM_BUDGET: u64 = 256 << 20;

pub(super) struct Surface {
    pub(super) window: Arc<Window>,
    pub(super) ui: Ui<Message>,
    gpu: Gpu,
    size: SurfaceSize,
}

impl Surface {
    pub(super) fn new(window: Arc<Window>, gpu: Gpu, ui: Ui<Message>) -> Self {
        let size = SurfaceSize::new(gpu.size(), window.scale_factor() as f32)
            .expect("a window opens with a surface");
        let mut ui = ui;
        ui.resize(size.physical());
        Self {
            window,
            ui,
            gpu,
            size,
        }
    }

    pub(super) fn synchronized(&self) -> bool {
        let size = self.window.inner_size();
        size.width == 0 || size.height == 0 || self.size.physical() == [size.width, size.height]
    }

    pub(super) fn synchronize(&mut self) -> SurfaceSize {
        let inner = self.window.inner_size();
        if inner.width == 0 || inner.height == 0 {
            return self.size;
        }
        let size = SurfaceSize::new(
            [inner.width, inner.height],
            self.window.scale_factor() as f32,
        )
        .expect("a window holds a surface");
        if size == self.size {
            return self.size;
        }
        self.gpu.resize(size.physical());
        self.ui.resize(size.physical());
        self.size = size;
        size
    }

    pub(super) fn device(&self) -> &wgpu::Device {
        &self.gpu.device
    }

    pub(super) fn queue(&self) -> &wgpu::Queue {
        &self.gpu.queue
    }

    pub(super) fn lost(&self) -> Option<LostReport> {
        self.gpu.lost()
    }

    pub(super) fn budget(&self) -> u64 {
        self.gpu.ledger().total()
    }

    pub(super) fn budget_capped(&self, cap: Option<u64>) -> u64 {
        let limit = self.budget();
        cap.map_or(limit, |cap| cap.min(limit).max(MINIMUM_BUDGET))
    }

    pub(super) fn pace(&mut self, paced: bool) {
        self.gpu.pace(paced);
    }

    pub(super) fn acquire(&mut self) -> Option<wgpu::SurfaceTexture> {
        self.gpu.acquire()
    }

    pub(super) fn present(&self, frame: wgpu::SurfaceTexture) {
        self.gpu.queue.present(frame);
    }
}
