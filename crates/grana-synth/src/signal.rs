use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Kind {
    Uniform,
    Impulse {
        voxel: [f32; 3],
    },
    Step {
        axis: Axis,
        position: f32,
    },
    Plane {
        axis: Axis,
        frequency: f32,
        phase: Option<f32>,
    },
    Spheres {
        radius: f32,
        spacing: f32,
    },
}

impl Kind {
    pub fn unit(&self, position: [f32; 3], extent: [u32; 3]) -> f32 {
        match *self {
            Self::Uniform => 1.0,
            Self::Impulse { voxel } => {
                let inside = position
                    .iter()
                    .zip(voxel)
                    .all(|(at, center)| (*at - center).abs() < 0.5);
                if inside { 1.0 } else { 0.0 }
            }
            Self::Step {
                axis,
                position: cut,
            } => {
                let at = position[axis.index()] / extent[axis.index()] as f32;
                if at < cut { 1.0 } else { 0.0 }
            }
            Self::Plane {
                axis,
                frequency,
                phase,
            } => {
                let cycles = frequency * position[axis.index()] / extent[axis.index()] as f32;
                let phase = phase.unwrap_or(0.0);
                0.5 + 0.5 * (2.0 * std::f32::consts::PI * (cycles + phase)).sin()
            }
            Self::Spheres { radius, spacing } => {
                let folded = position.map(|at| {
                    let offset = at % spacing;
                    (offset - 0.5 * spacing).abs()
                });
                let distance =
                    (folded[0] * folded[0] + folded[1] * folded[1] + folded[2] * folded[2]).sqrt();
                if distance <= radius { 1.0 } else { 0.0 }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Signal {
    #[serde(flatten)]
    pub kind: Kind,
    pub baseline: Option<f32>,
    pub amplitude: Option<f32>,
}

impl Signal {
    pub fn value(&self, position: [f32; 3], extent: [u32; 3]) -> f32 {
        let base = self.baseline.unwrap_or(0.0);
        let scale = self.amplitude.unwrap_or(1.0);
        base + scale * self.kind.unit(position, extent)
    }
}
