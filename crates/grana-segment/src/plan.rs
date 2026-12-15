use crate::Result;
use crate::error::Error;

pub(crate) const BATCH: usize = 4;

const WORKSPACE_PER_TILE: u64 = 192 << 20;
const DRIVER_OVERHEAD: u64 = 256 << 20;

#[derive(Clone, Copy, Debug)]
pub struct Plan {
    peak: u64,
}

impl Plan {
    pub fn bytes(self) -> u64 {
        self.peak
    }

    pub(crate) fn batch(self) -> usize {
        BATCH
    }

    pub(crate) fn of(spare: u64) -> Result<Self> {
        let peak = Self::estimate();
        if peak > spare {
            return Err(Error::input(format!(
                "the segmentation workspace needs {:.1} GiB of graphics memory, above the {:.1} GiB the renderer leaves free; segment a smaller region",
                peak as f64 / (1u64 << 30) as f64,
                spare as f64 / (1u64 << 30) as f64,
            )));
        }
        Ok(Self { peak })
    }

    pub(crate) fn estimate() -> u64 {
        BATCH as u64 * WORKSPACE_PER_TILE + DRIVER_OVERHEAD
    }
}

#[cfg(test)]
mod tests {
    use super::Plan;

    #[test]
    fn the_plan_covers_only_the_transient_workspace() {
        assert_eq!(Plan::estimate(), (4 * 192 + 256) << 20);
        assert!(Plan::of(Plan::estimate()).is_ok());
        assert!(Plan::of(Plan::estimate() - 1).is_err());
    }
}
