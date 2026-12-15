use glam::{Mat4, Vec3, Vec4};

use crate::temporal::TILE;

const NEAR: f32 = 1.0e-5;
const MARGIN: f32 = 2.0;
const EDGES: [(usize, usize); 12] = [
    (0, 1),
    (2, 3),
    (4, 5),
    (6, 7),
    (0, 2),
    (1, 3),
    (4, 6),
    (5, 7),
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Bounds {
    low: [f32; 3],
    high: [f32; 3],
}

impl Bounds {
    pub(super) fn new(low: [f32; 3], high: [f32; 3]) -> Self {
        assert!(
            low.iter().chain(high.iter()).all(|value| value.is_finite()),
            "an arrival spans a finite box"
        );
        assert!(
            (0..3).all(|axis| low[axis] <= high[axis]),
            "an arrival box is ordered"
        );
        Self { low, high }
    }

    fn corners(self) -> [Vec4; 8] {
        [0, 1, 2, 3, 4, 5, 6, 7].map(|corner| {
            Vec4::new(
                if corner & 1 == 0 {
                    self.low[0]
                } else {
                    self.high[0]
                },
                if corner & 2 == 0 {
                    self.low[1]
                } else {
                    self.high[1]
                },
                if corner & 4 == 0 {
                    self.low[2]
                } else {
                    self.high[2]
                },
                1.0,
            )
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Reach {
    #[default]
    None,
    Tiles,
    Everywhere,
}

#[derive(Default)]
pub(super) struct Footprint {
    size: [u32; 2],
    tiles: [u32; 2],
    reach: Reach,
    words: Vec<u32>,
}

impl Footprint {
    pub(super) fn mark(
        &mut self,
        bounds: &[Bounds],
        view_projection: Mat4,
        region: [u32; 4],
    ) -> Reach {
        self.fit(region);
        for bounds in bounds {
            if self.cover(*bounds, view_projection) {
                self.reach = Reach::Everywhere;
                return self.reach;
            }
        }
        self.reach = match self.words.iter().any(|word| *word != 0) {
            true => Reach::Tiles,
            false => Reach::None,
        };
        self.reach
    }

    pub(super) fn words(&self) -> &[u32] {
        &self.words
    }

    pub(super) fn tiles(&self) -> [u32; 2] {
        self.tiles
    }

    fn fit(&mut self, region: [u32; 4]) {
        self.size = [region[2].max(1), region[3].max(1)];
        self.tiles = [self.size[0].div_ceil(TILE), self.size[1].div_ceil(TILE)];
        let total = (self.tiles[0] * self.tiles[1]) as usize;
        self.words = vec![0; total.div_ceil(32)];
        self.reach = Reach::None;
    }

    fn cover(&mut self, bounds: Bounds, view_projection: Mat4) -> bool {
        let clip = bounds.corners().map(|corner| view_projection * corner);
        if clip.iter().any(|point| !point.is_finite()) {
            return true;
        }
        let mut points = Vec::with_capacity(20);
        for point in clip {
            if point.w > NEAR {
                points.push(point);
            }
        }
        for (first, second) in EDGES {
            let (low, high) = (clip[first], clip[second]);
            let (under, over) = (low.w - NEAR, high.w - NEAR);
            if (under <= 0.0) == (over <= 0.0) {
                continue;
            }
            points.push(low + (high - low) * (-under / (over - under)));
        }
        if points.is_empty() {
            return false;
        }
        let mut minimum = [f32::INFINITY; 2];
        let mut maximum = [f32::NEG_INFINITY; 2];
        for point in points {
            let ndc = Vec3::new(point.x, point.y, point.z) / point.w;
            if !ndc.is_finite() {
                return true;
            }
            minimum[0] = minimum[0].min((ndc.x * 0.5 + 0.5) * self.size[0] as f32);
            minimum[1] = minimum[1].min((0.5 - ndc.y * 0.5) * self.size[1] as f32);
            maximum[0] = maximum[0].max((ndc.x * 0.5 + 0.5) * self.size[0] as f32);
            maximum[1] = maximum[1].max((0.5 - ndc.y * 0.5) * self.size[1] as f32);
        }
        self.fill(minimum, maximum);
        false
    }

    fn fill(&mut self, minimum: [f32; 2], maximum: [f32; 2]) {
        let low = [
            (minimum[0] - MARGIN).floor().max(0.0),
            (minimum[1] - MARGIN).floor().max(0.0),
        ];
        let high = [
            (maximum[0] + MARGIN).ceil().min(self.size[0] as f32),
            (maximum[1] + MARGIN).ceil().min(self.size[1] as f32),
        ];
        if low[0] >= high[0] || low[1] >= high[1] {
            return;
        }
        let first = [low[0] as u32 / TILE, low[1] as u32 / TILE];
        let last = [
            (high[0] as u32 - 1).min(self.size[0] - 1) / TILE,
            (high[1] as u32 - 1).min(self.size[1] - 1) / TILE,
        ];
        for row in first[1]..=last[1] {
            for column in first[0]..=last[0] {
                let index = row * self.tiles[0] + column;
                let slot = (index / 32) as usize;
                if let Some(word) = self.words.get_mut(slot) {
                    *word |= 1 << (index % 32);
                }
            }
        }
    }

    pub(super) fn renew(&mut self, stream: Stream<'_>) -> Renewal {
        if stream.reset {
            return Renewal {
                global: true,
                masked: false,
            };
        }
        if !stream.regenerated {
            return Renewal::default();
        }
        let continuous = stream
            .previous
            .is_some_and(|previous| previous + 1 == stream.epoch);
        if !continuous || stream.flood || stream.bounds.is_empty() {
            return Renewal {
                global: true,
                masked: false,
            };
        }
        match self.mark(stream.bounds, stream.projection, stream.region) {
            Reach::Everywhere => Renewal {
                global: true,
                masked: false,
            },
            Reach::Tiles => Renewal {
                global: false,
                masked: true,
            },
            Reach::None => Renewal::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Renewal {
    pub(super) global: bool,
    pub(super) masked: bool,
}

pub(super) struct Stream<'a> {
    pub(super) reset: bool,
    pub(super) regenerated: bool,
    pub(super) previous: Option<u64>,
    pub(super) epoch: u64,
    pub(super) flood: bool,
    pub(super) bounds: &'a [Bounds],
    pub(super) projection: Mat4,
    pub(super) region: [u32; 4],
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGION: [u32; 4] = [0, 0, 128, 128];

    fn orthographic() -> Mat4 {
        Mat4::orthographic_rh(-1.0, 1.0, -1.0, 1.0, 0.1, 100.0)
    }

    fn perspective() -> Mat4 {
        Mat4::perspective_rh(60f32.to_radians(), 1.0, 0.1, 100.0)
    }

    fn marked(footprint: &Footprint, column: u32, row: u32) -> bool {
        let index = row * footprint.tiles[0] + column;
        footprint.words[index as usize / 32] & (1 << (index % 32)) != 0
    }

    fn count(footprint: &Footprint) -> u32 {
        footprint.words.iter().map(|word| word.count_ones()).sum()
    }

    #[test]
    fn a_box_marks_the_tiles_its_projection_covers_with_a_margin() {
        let mut footprint = Footprint::default();
        let bounds = Bounds::new([-0.5, -0.5, -50.0], [0.5, 0.5, -40.0]);
        let reach = footprint.mark(&[bounds], orthographic(), REGION);
        assert_eq!(reach, Reach::Tiles);
        assert_eq!(footprint.tiles, [8, 8]);
        assert_eq!(footprint.words.len(), 2);
        for row in 1..=6 {
            for column in 1..=6 {
                assert!(marked(&footprint, column, row), "{column}:{row}");
            }
        }
        assert!(!marked(&footprint, 0, 0));
        assert!(!marked(&footprint, 7, 7));
    }

    #[test]
    fn a_centre_box_never_marks_a_corner_tile() {
        let mut footprint = Footprint::default();
        let bounds = Bounds::new([-0.01, -0.01, -50.0], [0.01, 0.01, -40.0]);
        assert_eq!(
            footprint.mark(&[bounds], orthographic(), REGION),
            Reach::Tiles
        );
        assert!(marked(&footprint, 4, 4) || marked(&footprint, 3, 3));
        assert!(!marked(&footprint, 0, 7));
    }

    #[test]
    fn a_box_behind_the_eye_marks_nothing() {
        let mut footprint = Footprint::default();
        let bounds = Bounds::new([-0.1, -0.1, 5.0], [0.1, 0.1, 6.0]);
        assert_eq!(
            footprint.mark(&[bounds], perspective(), REGION),
            Reach::None
        );
        assert!(footprint.words.is_empty() || footprint.words.iter().all(|word| *word == 0));
    }

    #[test]
    fn a_box_straddling_the_eye_still_invalidates_pixels() {
        let mut footprint = Footprint::default();
        let bounds = Bounds::new([-0.2, -0.2, -0.5], [0.2, 0.2, 0.5]);
        assert_ne!(
            footprint.mark(&[bounds], perspective(), REGION),
            Reach::None
        );
    }

    #[test]
    fn an_empty_arrival_set_marks_nothing() {
        let mut footprint = Footprint::default();
        assert_eq!(footprint.mark(&[], orthographic(), REGION), Reach::None);
    }

    #[test]
    fn a_degenerate_projection_asks_for_every_pixel() {
        let mut footprint = Footprint::default();
        let bounds = Bounds::new([-0.5, -0.5, -50.0], [0.5, 0.5, -40.0]);
        let broken = Mat4::from_cols_array(&[f32::NAN; 16]);
        assert_eq!(footprint.mark(&[bounds], broken, REGION), Reach::Everywhere);
    }

    #[test]
    fn the_footprint_follows_the_region_size() {
        let mut footprint = Footprint::default();
        let bounds = Bounds::new([-0.5, -0.5, -50.0], [0.5, 0.5, -40.0]);
        assert_eq!(
            footprint.mark(&[bounds], orthographic(), [8, 12, 640, 480]),
            Reach::Tiles
        );
        assert_eq!(footprint.tiles, [40, 30]);
        assert_eq!(footprint.words.len(), 38);
    }

    fn stream<'a>(bounds: &'a [Bounds], projection: Mat4) -> Stream<'a> {
        Stream {
            reset: false,
            regenerated: true,
            previous: Some(4),
            epoch: 5,
            flood: false,
            bounds,
            projection,
            region: REGION,
        }
    }

    #[test]
    fn a_frame_without_new_bricks_keeps_every_sample() {
        let mut footprint = Footprint::default();
        let bounds = [Bounds::new([-0.5, -0.5, -50.0], [0.5, 0.5, -40.0])];
        let renewal = footprint.renew(Stream {
            regenerated: false,
            ..stream(&bounds, orthographic())
        });
        assert_eq!(renewal, Renewal::default());
        assert!(footprint.words.is_empty());
    }

    #[test]
    fn a_camera_change_starts_over_under_any_arrival() {
        let mut footprint = Footprint::default();
        let bounds = [Bounds::new([-0.5, -0.5, -50.0], [0.5, 0.5, -40.0])];
        let renewal = footprint.renew(Stream {
            reset: true,
            ..stream(&bounds, orthographic())
        });
        assert_eq!(
            renewal,
            Renewal {
                global: true,
                masked: false
            }
        );
    }

    #[test]
    fn the_first_arrival_starts_over() {
        let mut footprint = Footprint::default();
        let bounds = [Bounds::new([-0.5, -0.5, -50.0], [0.5, 0.5, -40.0])];
        let renewal = footprint.renew(Stream {
            previous: None,
            ..stream(&bounds, orthographic())
        });
        assert!(renewal.global, "no rendered frame proves the old samples");
    }

    #[test]
    fn bricks_arriving_after_a_gap_start_over() {
        let mut footprint = Footprint::default();
        let bounds = [Bounds::new([-0.5, -0.5, -50.0], [0.5, 0.5, -40.0])];
        let renewal = footprint.renew(Stream {
            previous: Some(3),
            ..stream(&bounds, orthographic())
        });
        assert!(
            renewal.global,
            "a skipped arrival cannot be placed against the held samples"
        );
    }

    #[test]
    fn flooding_arrivals_start_over() {
        let mut footprint = Footprint::default();
        let bounds = [Bounds::new([-0.5, -0.5, -50.0], [0.5, 0.5, -40.0])];
        let renewal = footprint.renew(Stream {
            flood: true,
            ..stream(&bounds, orthographic())
        });
        assert!(renewal.global);
        assert!(!renewal.masked);
    }

    #[test]
    fn bricks_inside_the_view_invalidate_their_tiles_only() {
        let mut footprint = Footprint::default();
        let bounds = [Bounds::new([-0.5, -0.5, -50.0], [0.5, 0.5, -40.0])];
        let renewal = footprint.renew(stream(&bounds, orthographic()));
        assert_eq!(
            renewal,
            Renewal {
                global: false,
                masked: true
            }
        );
        assert!(footprint.words.iter().any(|word| *word != 0));
        let total = footprint.tiles[0] * footprint.tiles[1];
        assert!(
            count(&footprint) > 0 && count(&footprint) < total,
            "half the frame is left converged"
        );
    }

    #[test]
    fn bricks_outside_the_view_keep_every_sample() {
        let mut footprint = Footprint::default();
        let bounds = [Bounds::new([-0.1, -0.1, 5.0], [0.1, 0.1, 6.0])];
        let renewal = footprint.renew(stream(&bounds, perspective()));
        assert_eq!(renewal, Renewal::default());
    }

    #[test]
    fn bricks_filling_the_view_invalidate_every_tile() {
        let mut footprint = Footprint::default();
        let bounds = [Bounds::new([-4.0, -4.0, -50.0], [4.0, 4.0, -40.0])];
        let renewal = footprint.renew(stream(&bounds, orthographic()));
        assert!(renewal.masked);
        let total = footprint.tiles[0] * footprint.tiles[1];
        assert_eq!(count(&footprint), total, "every tile carries new data");
    }
}
