#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    pub plans: u64,
    pub(crate) waits: u64,
    pub uploads: u64,
    pub superseded: u64,
    pub discarded: u64,
    pub(crate) evictions: u64,
    pub copies: u64,
    pub textures: u64,
    pub columns: u64,
    pub bricks: u64,
    pub chunks: u64,
    pub staged: u64,
    pub payload: u64,
    pub(crate) prefetched: u64,
    pub(crate) prefetch_hits: u64,
    pub frames: u64,
    pub splats: u64,
    pub(crate) splat_instances: u64,
    pub(crate) residency: u64,
    pub atlas: u64,
    pub resident: u64,
    pub times: usize,
    pub(crate) records: u64,
    pub surfaces: u64,
    pub(crate) unavailable: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Transfer {
    pub(super) copies: u64,
    pub(super) textures: u64,
    pub(super) columns: u64,
    pub(super) bricks: u64,
    pub(super) chunks: u64,
    pub(super) staged: u64,
    pub(super) payload: u64,
}

impl Transfer {
    pub(super) fn add(&mut self, counters: grana_gpu::Counters) {
        self.copies += counters.copies;
        self.textures += counters.textures;
        self.columns += counters.columns;
        self.bricks += counters.bricks;
        self.chunks += counters.chunks;
        self.staged += counters.staged;
        self.payload += counters.payload;
    }
}
