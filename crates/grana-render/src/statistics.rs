#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    pub(crate) plans: u64,
    pub(crate) waits: u64,
    pub(crate) uploads: u64,
    pub(crate) superseded: u64,
    pub(crate) discarded: u64,
    pub(crate) evictions: u64,
    pub(crate) copies: u64,
    pub(crate) textures: u64,
    pub(crate) columns: u64,
    pub(crate) bricks: u64,
    pub(crate) chunks: u64,
    pub(crate) staged: u64,
    pub(crate) payload: u64,
    pub(crate) prefetched: u64,
    pub(crate) prefetch_hits: u64,
    pub(crate) frames: u64,
    pub(crate) splats: u64,
    pub(crate) splat_instances: u64,
    pub(crate) residency: u64,
    pub(crate) atlas: u64,
    pub(crate) resident: u64,
    pub(crate) times: usize,
    pub(crate) records: u64,
    pub(crate) surfaces: u64,
    pub(crate) unavailable: u64,
}

impl Statistics {
    pub fn plans(&self) -> u64 {
        self.plans
    }

    pub fn uploads(&self) -> u64 {
        self.uploads
    }

    pub fn superseded(&self) -> u64 {
        self.superseded
    }

    pub fn discarded(&self) -> u64 {
        self.discarded
    }

    pub fn copies(&self) -> u64 {
        self.copies
    }

    pub fn textures(&self) -> u64 {
        self.textures
    }

    pub fn columns(&self) -> u64 {
        self.columns
    }

    pub fn bricks(&self) -> u64 {
        self.bricks
    }

    pub fn chunks(&self) -> u64 {
        self.chunks
    }

    pub fn staged(&self) -> u64 {
        self.staged
    }

    pub fn payload(&self) -> u64 {
        self.payload
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn splats(&self) -> u64 {
        self.splats
    }

    pub fn atlas(&self) -> u64 {
        self.atlas
    }

    pub fn resident(&self) -> u64 {
        self.resident
    }

    pub fn times(&self) -> usize {
        self.times
    }

    pub fn surfaces(&self) -> u64 {
        self.surfaces
    }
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
