const SPLAT_SHARE: u64 = 8;

pub const DEFAULT_BUDGET: u64 = 4 << 30;

pub fn splat_budget(total: u64) -> u64 {
    (total / SPLAT_SHARE).max(1)
}

pub(crate) fn splat_reservation(total: u64, demand: Demand) -> u64 {
    if demand.splats {
        splat_budget(total)
    } else {
        0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Demand {
    pub(crate) surfaces: bool,
    pub(crate) volume: bool,
    pub(crate) transparent: bool,
    pub(crate) splats: bool,
    pub(crate) temporal: bool,
}

impl Demand {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn full() -> Self {
        Self {
            surfaces: true,
            volume: true,
            transparent: true,
            splats: true,
            temporal: true,
        }
    }

    pub fn surfaces(self) -> bool {
        self.surfaces
    }

    pub fn volume(self) -> bool {
        self.volume
    }

    pub fn transparent(self) -> bool {
        self.transparent
    }

    pub fn splats(self) -> bool {
        self.splats
    }

    pub fn temporal(self) -> bool {
        self.temporal
    }

    pub(crate) fn union(self, other: Self) -> Self {
        Self {
            surfaces: self.surfaces || other.surfaces,
            volume: self.volume || other.volume,
            transparent: self.transparent || other.transparent,
            splats: self.splats || other.splats,
            temporal: self.temporal || other.temporal,
        }
    }

    pub fn set_surfaces(&mut self, value: bool) {
        self.surfaces = value;
    }

    pub fn set_volume(&mut self, value: bool) {
        self.volume = value;
    }

    pub fn set_transparent(&mut self, value: bool) {
        self.transparent = value;
    }

    pub fn set_splats(&mut self, value: bool) {
        self.splats = value;
    }

    pub fn set_temporal(&mut self, value: bool) {
        self.temporal = value;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameBudget {
    pub(crate) size: [u32; 2],
    pub(crate) demand: Demand,
}

impl FrameBudget {
    pub fn new(size: [u32; 2], demand: Demand) -> Self {
        Self { size, demand }
    }
}

pub(crate) fn images(size: [u32; 2], demand: Demand, slice: bool) -> u64 {
    assert!(
        size[0] > 0 && size[1] > 0,
        "a frame target covers a non empty view"
    );
    let mut bytes = crate::target::SceneTarget::bytes_of(size);
    if demand.temporal {
        bytes += crate::temporal::History::size(size);
    }
    if demand.volume && !slice {
        bytes += crate::target::Volume::bytes_of(size);
    }
    if demand.surfaces && !slice {
        bytes += crate::target::NormalTarget::bytes_of(size)
            + crate::ao::bytes_of(size)
            + crate::surface::Target::bytes_of(size);
    }
    bytes
}

pub(crate) fn fragments(size: [u32; 2], demand: Demand, slice: bool, layers: u64) -> u64 {
    if demand.transparent && !slice {
        crate::fragment::layered(size, layers.max(crate::fragment::LAYER_MIN))
    } else {
        0
    }
}
