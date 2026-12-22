use grana_core::{Reach, Spacing};

pub(crate) const FWHM_PER_SIGMA: f32 = 2.354_82;

const GRAIN_LIMIT: f32 = 3.0;
const NUCLEUS_LIMIT: f32 = 4.0;
const NUCLEUS_FLOOR: f32 = 0.5;
const SPOT_FLOOR: f32 = 0.5;
const RADIUS_LIMIT: f32 = 8.0;
pub(crate) const RADIUS_QUANTUM: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Grain,
    Radius,
    Floor,
    Ceiling,
    Step,
}

impl Limit {
    pub fn constant(self) -> &'static str {
        match self {
            Self::Grain => "3 voxels",
            Self::Radius => "8 voxels of the narrowest axis",
            Self::Floor => "half a voxel",
            Self::Ceiling => "4 voxels",
            Self::Step => "32 voxels of the narrowest axis",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Applied {
    requested: [f32; 3],
    applied: [f32; 3],
    sigma: [f32; 3],
    voxels: [f32; 3],
    limits: [Option<Limit>; 3],
}

impl Applied {
    fn empty(requested: [f32; 3]) -> Self {
        Self {
            requested,
            applied: requested,
            sigma: [0.0; 3],
            voxels: [0.0; 3],
            limits: [None; 3],
        }
    }

    pub fn applied(self) -> [f32; 3] {
        self.applied
    }

    pub fn sigma(self) -> [f32; 3] {
        self.sigma
    }

    pub fn voxels(self) -> [f32; 3] {
        self.voxels
    }

    pub fn limits(self) -> [Option<Limit>; 3] {
        self.limits
    }

    pub fn limited(self) -> bool {
        self.limits.iter().any(Option::is_some)
    }

    pub fn report(self, parameter: &str) {
        if !self.limited() {
            return;
        }
        grana_base::warn!(
            target: "grana::analysis",
            parameter,
            requested = ?self.requested,
            applied = ?self.applied,
            rules = ?self.limits.map(|limit| limit.map(Limit::constant)),
            "the voxel grid limited a request"
        );
    }
}

pub fn grain(spacing: Spacing, grain: Reach) -> Applied {
    let mut applied = Applied::empty(grain.axes());
    for (axis, (requested, step)) in grain.axes().iter().zip(spacing.axes()).enumerate() {
        let raw = requested / step;
        let voxels = raw.min(GRAIN_LIMIT);
        let world = voxels * step;
        applied.voxels[axis] = voxels;
        applied.sigma[axis] = world;
        applied.applied[axis] = if voxels == raw { *requested } else { world };
        applied.limits[axis] = (voxels < raw).then_some(Limit::Grain);
    }
    applied
}

pub fn nucleus(spacing: Spacing, grain: Reach) -> Applied {
    let mut applied = Applied::empty(grain.axes());
    for (axis, (requested, step)) in grain.axes().iter().zip(spacing.axes()).enumerate() {
        let requested = *requested;
        let raw = requested / step;
        let limit = if raw < NUCLEUS_FLOOR && raw > 0.0 {
            Some(Limit::Floor)
        } else if raw > NUCLEUS_LIMIT {
            Some(Limit::Ceiling)
        } else {
            None
        };
        let voxels = if raw < NUCLEUS_FLOOR {
            0.0
        } else {
            raw.min(NUCLEUS_LIMIT)
        };
        let world = voxels * step;
        applied.voxels[axis] = voxels;
        applied.sigma[axis] = world;
        applied.applied[axis] = if limit.is_none() { requested } else { world };
        applied.limits[axis] = limit;
    }
    applied
}

pub fn spot(spacing: Spacing, diameter: Reach) -> Applied {
    let mut applied = Applied::empty(diameter.axes());
    for (axis, (requested, step)) in diameter.axes().iter().zip(spacing.axes()).enumerate() {
        let requested = *requested;
        let sigma = requested / FWHM_PER_SIGMA;
        let floor = SPOT_FLOOR * step;
        let world = sigma.max(floor);
        let voxels = (sigma / step).max(SPOT_FLOOR);
        let limited = sigma < floor;
        applied.sigma[axis] = world;
        applied.voxels[axis] = voxels;
        applied.applied[axis] = if limited {
            floor * FWHM_PER_SIGMA
        } else {
            requested
        };
        applied.limits[axis] = limited.then_some(Limit::Floor);
    }
    applied
}

pub fn radius(spacing: Spacing, radius: f32) -> Option<AppliedRadius> {
    if !(radius.is_finite() && radius > 0.0) {
        return None;
    }
    let narrowest = spacing.min_element();
    let limit = RADIUS_LIMIT * narrowest;
    let clamped = radius.min(limit);
    let quantum = (clamped / narrowest * RADIUS_QUANTUM).round() as u32;
    Some(AppliedRadius {
        requested: radius,
        applied: clamped,
        quantum,
        reach: spacing.axes().map(|step| (clamped / step).ceil() as u32),
        limit: (clamped < radius).then_some(Limit::Radius),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppliedRadius {
    requested: f32,
    applied: f32,
    quantum: u32,
    reach: [u32; 3],
    limit: Option<Limit>,
}

impl AppliedRadius {
    pub fn value(self) -> f32 {
        self.applied
    }

    pub fn quantum(self) -> u32 {
        self.quantum
    }

    pub fn reach(self) -> [u32; 3] {
        self.reach
    }

    pub fn limit(self) -> Option<Limit> {
        self.limit
    }

    pub fn report(self, parameter: &str) {
        let Some(limit) = self.limit else {
            return;
        };
        grana_base::warn!(
            target: "grana::analysis",
            parameter,
            requested = self.requested,
            applied = self.applied,
            rule = limit.constant(),
            "the voxel grid limited a request"
        );
    }
}

pub(crate) fn sigma(diameter: Reach) -> Reach {
    Reach::of(diameter.axes().map(|value| value / FWHM_PER_SIGMA))
}

pub fn step(spacing: Spacing, step: [u32; 3]) {
    let axes = [spacing.x(), spacing.y(), spacing.z()];
    let maximum = axes.iter().copied().fold(0.0f32, f32::max);
    let requested = axes.map(|value| ((maximum / value).round() as u32).max(1));
    if (0..3).all(|axis| requested[axis] <= step[axis]) {
        return;
    }
    grana_base::warn!(
        target: "grana::analysis",
        parameter = "filament working voxel",
        ?requested,
        applied = ?step,
        rule = Limit::Step.constant(),
        "the voxel grid limited a request"
    );
}
