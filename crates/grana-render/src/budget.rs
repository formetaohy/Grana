const SPLAT_SHARE: u64 = 8;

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
    pub(crate) lanes: u32,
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
            lanes: grana_volume::CHANNEL_LIMIT as u32,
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

    pub fn lanes(self) -> u32 {
        self.lanes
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

    pub fn set_lanes(&mut self, value: u32) {
        self.lanes = value;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Manifest {
    pub(crate) size: [u32; 2],
    pub(crate) temporal: bool,
    pub(crate) volume: bool,
    pub(crate) surfaces: bool,
    pub(crate) translucent: bool,
    pub(crate) lanes: usize,
    pub(crate) layers: u64,
    pub(crate) rays: u64,
}

impl Manifest {
    pub(crate) fn of(size: [u32; 2], demand: Demand, slice: bool, layers: u64, rays: u64) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a frame target covers a non empty view"
        );
        Self {
            size,
            temporal: demand.temporal,
            volume: demand.volume && !slice,
            surfaces: demand.surfaces && !slice,
            translucent: demand.transparent && !slice,
            lanes: if demand.temporal && !slice {
                demand.lanes.max(1) as usize
            } else {
                0
            },
            layers: if demand.transparent && !slice {
                layers
            } else {
                0
            },
            rays: if demand.temporal && !slice {
                rays.clamp(crate::lane::RAY_MIN, crate::lane::RAY_SLOTS)
            } else {
                crate::lane::RAY_MIN
            },
        }
    }

    pub(crate) fn bytes(self) -> u64 {
        self.textures() + self.fragments()
    }

    fn textures(self) -> u64 {
        let mut textures = crate::target::SceneTarget::bytes_of(self.size);
        if self.temporal {
            textures += crate::temporal::History::size(self.size)
                + crate::wavefront::bytes_of(self.size)
                + crate::renderer::residency::FadeTarget::bytes_of(self.size);
        }
        if self.volume {
            textures += crate::target::Volume::bytes_of(self.size);
        }
        if self.temporal {
            textures += crate::lane::bytes_of(self.size, self.lanes.max(1), self.rays);
        }
        if self.surfaces {
            textures += crate::target::NormalTarget::bytes_of(self.size)
                + crate::ao::bytes_of(self.size)
                + crate::surface::Target::bytes_of(self.size);
        }
        textures
    }

    fn fragments(self) -> u64 {
        match self.translucent {
            true => {
                crate::fragment::layered(self.size, self.layers.max(crate::fragment::LAYER_MIN))
            }
            false => 0,
        }
    }
}

pub(crate) struct Limits {
    pub(crate) total: u64,
    pub(crate) ceiling: u64,
    pub(crate) size: [u32; 2],
    pub(crate) demand: Demand,
    pub(crate) slice: bool,
    pub(crate) surface: u64,
    pub(crate) held: u64,
    pub(crate) splats: u64,
    pub(crate) least: u64,
}

pub(crate) fn split(limits: Limits) -> Result<Split, String> {
    let Limits {
        total,
        ceiling,
        size,
        demand,
        slice,
        surface,
        held,
        splats,
        least,
    } = assert_consistent(limits);
    let fixed = Manifest::of(
        size,
        demand,
        slice,
        crate::fragment::LAYER_MIN,
        crate::lane::RAY_MIN,
    )
    .textures();
    let allowance = total
        .saturating_sub(splats)
        .saturating_sub(least)
        .saturating_sub(surface)
        .saturating_sub(fixed);
    let layers = crate::fragment::affordable(size, allowance);
    let fragment_cost = match demand.transparent && !slice {
        true => crate::fragment::layered(size, layers.max(crate::fragment::LAYER_MIN)),
        false => 0,
    };
    let rays = affordable_rays(size, demand, slice, allowance.saturating_sub(fragment_cost));
    let manifest = Manifest::of(size, demand, slice, layers, rays);
    let frames = manifest.bytes().saturating_add(held);
    if frames.saturating_add(splats).saturating_add(surface) >= total {
        return Err(format!(
            "a {} × {} view needs {:.1} MiB of frame targets, {:.1} MiB of splats and {:.1} MiB of surfaces, above the {:.1} MiB render budget; shorten the window or close running analyses",
            size[0],
            size[1],
            frames as f64 / (1u64 << 20) as f64,
            splats as f64 / (1u64 << 20) as f64,
            surface as f64 / (1u64 << 20) as f64,
            total as f64 / (1u64 << 20) as f64
        ));
    }
    let residency = total
        .saturating_sub(frames)
        .saturating_sub(splats)
        .saturating_sub(surface)
        .min(ceiling);
    Ok(Split {
        residency,
        frames,
        layers,
        rays,
        surface,
    })
}

fn affordable_rays(size: [u32; 2], demand: Demand, slice: bool, allowance: u64) -> u64 {
    if !demand.temporal || slice {
        return crate::lane::RAY_MIN;
    }
    let lanes = demand.lanes.max(1) as usize;
    (crate::lane::RAY_MIN..=crate::lane::RAY_SLOTS)
        .take_while(|rays| crate::lane::bytes_of(size, lanes, *rays) <= allowance)
        .last()
        .unwrap_or(crate::lane::RAY_MIN)
}

fn assert_consistent(limits: Limits) -> Limits {
    assert!(
        limits.total > 0,
        "a renderer needs a positive texture budget"
    );
    assert!(
        limits.ceiling > 0,
        "a renderer keeps a positive residency ceiling"
    );
    limits
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Split {
    pub(crate) residency: u64,
    pub(crate) frames: u64,
    pub(crate) layers: u64,
    pub(crate) rays: u64,
    pub(crate) surface: u64,
}
