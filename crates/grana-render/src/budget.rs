use grana_gpu::Memory;

const FLOOR: u64 = 256 << 20;

const CEILING: u64 = 4 << 30;

const DISCRETE_SHARE: u64 = 3;

const INTEGRATED_SHARE: u64 = 8;

const SCENE_BYTES: u64 = 12;

const FADE_BYTES: u64 = 8;

const NORMAL_BYTES: u64 = 4;

const AO_BYTES: u64 = 2;

const SURFACE_BYTES: u64 = 16;

const VOLUME_BYTES: u64 = 4;

const SPLAT_SHARE: u64 = 8;

pub fn texture_budget(memory: &Memory) -> u64 {
    let pool = memory.pool();
    let (pool, share) = if memory.integrated() {
        (
            pool.local().saturating_add(pool.non_local()),
            INTEGRATED_SHARE,
        )
    } else {
        (pool.local(), DISCRETE_SHARE)
    };
    let held = (pool / share).clamp(FLOOR, CEILING);
    match grana_gpu::cap() {
        Some(cap) => held.min((cap / 2).max(FLOOR)),
        None => held,
    }
}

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
pub(crate) struct Frames {
    pub(crate) textures: u64,
    pub(crate) fragments: u64,
}

impl Frames {
    pub(crate) fn of(size: [u32; 2], demand: Demand, layers: u64) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a frame target covers a non empty view"
        );
        let fragments = if demand.transparent {
            crate::fragment::layered(size, layers)
        } else {
            0
        };
        Self {
            textures: textures(size, demand),
            fragments,
        }
    }

    pub(crate) fn bytes(self) -> u64 {
        self.textures + self.fragments
    }
}

fn textures(size: [u32; 2], demand: Demand) -> u64 {
    let pixels = u64::from(size[0]) * u64::from(size[1]);
    let half = u64::from(size[0].div_ceil(2)) * u64::from(size[1].div_ceil(2));
    let mut textures = pixels * SCENE_BYTES;
    if demand.temporal {
        textures += crate::temporal::History::size(size) + pixels * FADE_BYTES;
        textures += crate::wavefront::bytes_of(size);
    }
    if demand.volume {
        textures += pixels * VOLUME_BYTES;
        textures += pixels * u64::from(demand.lanes) * crate::lane::LANE_BYTES;
    }
    if demand.surfaces {
        textures += pixels * (NORMAL_BYTES + AO_BYTES) + half * (AO_BYTES + SURFACE_BYTES);
    }
    textures
}

pub(crate) struct Limits {
    pub(crate) total: u64,
    pub(crate) ceiling: u64,
    pub(crate) size: [u32; 2],
    pub(crate) demand: Demand,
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
        surface,
        held,
        splats,
        least,
    } = limits;
    assert!(total > 0, "a renderer needs a positive texture budget");
    assert!(ceiling > 0, "a renderer keeps a positive residency ceiling");
    let allowance = total
        .saturating_sub(splats)
        .saturating_sub(least)
        .saturating_sub(surface);
    let layers =
        crate::fragment::affordable(size, allowance.saturating_sub(textures(size, demand)));
    let single = Frames::of(size, demand, layers).bytes().max(held);
    if single.saturating_add(splats).saturating_add(surface) >= total {
        return Err(format!(
            "a {} × {} view needs {:.1} MiB of frame targets, {:.1} MiB of splats and {:.1} MiB of surfaces, above the {:.1} MiB render budget; shorten the window or close running analyses",
            size[0],
            size[1],
            single as f64 / (1u64 << 20) as f64,
            splats as f64 / (1u64 << 20) as f64,
            surface as f64 / (1u64 << 20) as f64,
            total as f64 / (1u64 << 20) as f64
        ));
    }
    let residency = total
        .saturating_sub(single)
        .saturating_sub(splats)
        .saturating_sub(surface)
        .min(ceiling);
    Ok(Split {
        residency,
        frames: single,
        layers,
        surface,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Split {
    pub(crate) residency: u64,
    pub(crate) frames: u64,
    pub(crate) layers: u64,
    pub(crate) surface: u64,
}

pub(crate) fn fragment_allowance(grant: u64, size: [u32; 2], demand: Demand) -> u64 {
    grant.saturating_sub(textures(size, demand))
}
