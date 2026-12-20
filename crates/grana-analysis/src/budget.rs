use crate::schedule;
use crate::work;

const DEFAULT_BYTES: u64 = 2 << 30;
const MIN_LIMIT_BYTES: u64 = 64 << 20;

#[derive(Clone, Copy, Debug)]
pub struct Budget {
    workers: usize,
    bytes: u64,
}

impl Budget {
    pub fn new(workers: usize) -> Self {
        Self::with_bytes(workers, DEFAULT_BYTES)
    }

    pub fn with_limit(workers: usize, bytes: Option<u64>) -> Self {
        match bytes {
            Some(bytes) => Self::with_bytes(workers, bytes.max(MIN_LIMIT_BYTES)),
            None => Self::new(workers),
        }
    }

    pub fn with_bytes(workers: usize, bytes: u64) -> Self {
        assert!(bytes > 0, "an analysis budget holds at least one byte");
        Self {
            workers: schedule::workers(workers),
            bytes,
        }
    }

    pub fn workers(&self) -> usize {
        self.workers
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn window(&self, unit: u64) -> usize {
        (self.bytes / unit.max(1)).max(1) as usize
    }

    pub fn split(&self, window: usize, total: u32) -> Self {
        let concurrent = self.workers.min(window).min(total.max(1) as usize);
        Self {
            workers: (self.workers / concurrent).max(1),
            bytes: (self.bytes / concurrent as u64).max(1),
        }
    }

    pub(crate) fn worker_bytes(&self) -> u64 {
        (self.bytes / self.workers as u64).max(1)
    }

    pub fn voxels(&self) -> u64 {
        self.bytes / 2
    }

    pub(crate) fn surface_voxels(&self) -> u64 {
        (self.bytes.saturating_sub(work::SURFACE_FRAME_FLOOR_BYTES)
            / work::SURFACE_VOLUME_BYTES_PER_VOXEL)
            .max(1)
    }

    pub(crate) fn surface_volume(&self, voxels: u64) -> u64 {
        voxels.saturating_mul(work::SURFACE_VOLUME_BYTES_PER_VOXEL)
    }

    pub fn surface_frames(&self, voxels: u64) -> usize {
        self.window(
            self.surface_volume(voxels)
                .saturating_add(work::SURFACE_FRAME_FLOOR_BYTES),
        )
    }

    pub(crate) fn surface_frame(&self, volume: u64) -> Option<Self> {
        let bytes = self.bytes.checked_sub(volume)?;
        (bytes >= work::SURFACE_FRAME_FLOOR_BYTES).then(|| Self::with_bytes(self.workers, bytes))
    }

    pub(crate) fn detection_bytes(&self) -> u64 {
        self.bytes * 3 / 8
    }

    pub(crate) fn band_bytes(&self) -> u64 {
        self.bytes / 32
    }

    pub fn tile_bytes(&self) -> u64 {
        self.bytes / 8
    }

    pub(crate) fn histogram_bytes(&self) -> u64 {
        self.bytes / 8
    }

    pub(crate) fn read_voxels(&self) -> u64 {
        self.bytes / 128
    }

    pub(crate) fn filament_voxels(&self) -> u64 {
        self.bytes / 64
    }
}
