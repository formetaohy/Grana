use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Extent {
    x: u32,
    y: u32,
    z: u32,
}

impl Extent {
    pub const fn new(x: u32, y: u32, z: u32) -> Self {
        assert!(
            x > 0 && y > 0 && z > 0,
            "extent dimensions must be positive"
        );
        assert!(
            Self::checked(x, y, z).is_some(),
            "the extent voxel count must fit in u64"
        );
        Self { x, y, z }
    }

    pub const fn checked(x: u32, y: u32, z: u32) -> Option<Self> {
        if x == 0 || y == 0 || z == 0 {
            return None;
        }
        match (x as u64).checked_mul(y as u64) {
            Some(stem) => match stem.checked_mul(z as u64) {
                Some(_) => Some(Self { x, y, z }),
                None => None,
            },
            None => None,
        }
    }

    pub const fn x(self) -> u32 {
        self.x
    }

    pub const fn y(self) -> u32 {
        self.y
    }

    pub const fn z(self) -> u32 {
        self.z
    }

    pub const fn voxel_count(self) -> u64 {
        self.x as u64 * self.y as u64 * self.z as u64
    }

    pub const fn max_dimension(self) -> u32 {
        let mut max = self.x;
        if self.y > max {
            max = self.y;
        }
        if self.z > max {
            max = self.z;
        }
        max
    }

    pub fn slabs(self, budget: u64) -> Vec<[Range<u32>; 3]> {
        assert!(budget > 0, "a slab budget covers at least one voxel");
        let limits = [self.x, self.y, self.z];
        let plane = u64::from(limits[0]) * u64::from(limits[1]);
        let steps = if plane <= budget {
            let slab = (budget / plane).min(u64::from(limits[2])) as u32;
            [limits[0], limits[1], slab.max(1)]
        } else {
            let across = limits[0].min(1024);
            let down = ((budget / u64::from(across)) as u32).clamp(1, limits[1]);
            [across, down, 1]
        };
        let mut held = Vec::new();
        let mut z = 0;
        while z < limits[2] {
            let zend = (z + steps[2]).min(limits[2]);
            let mut y = 0;
            while y < limits[1] {
                let yend = (y + steps[1]).min(limits[1]);
                let mut x = 0;
                while x < limits[0] {
                    let xend = (x + steps[0]).min(limits[0]);
                    held.push([x..xend, y..yend, z..zend]);
                    x = xend;
                }
                y = yend;
            }
            z = zend;
        }
        held
    }

    pub const fn index(self, x: u32, y: u32, z: u32) -> u64 {
        assert!(
            x < self.x && y < self.y && z < self.z,
            "voxel index out of bounds"
        );
        x as u64 + self.x as u64 * (y as u64 + self.y as u64 * z as u64)
    }
}
