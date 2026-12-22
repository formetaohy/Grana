use std::sync::atomic::{AtomicBool, Ordering};

use grana_base::fault::Fault;
use grana_base::sync::Cancel;

use crate::local::{BLOCK, Field, admits};
use crate::morphology;
use grana_object::Mask;

use super::bits::{Bits, Board, Grid, Growth, MaskInputs, SIDE};
use super::detection::Detection;
use super::{Gate, SurfaceBuilder, band, dims_of};

const RAISED_TOLERANCE: f32 = 0.5;

const LINE_WORDS: usize = (super::TILE_SIDE as usize).div_ceil(64);

pub(super) struct SurfaceMask<'a> {
    pub(super) solid: SolidMask,
    pub(super) field: &'a Field,
}

pub(super) enum SolidMask {
    Flooded(Box<Flooded>),
    Materialized(Bits),
}

pub(super) struct Flooded {
    foreground: Bits,
    admitted: Option<Bits>,
    grid: Grid,
}

impl SolidMask {
    pub(super) fn block_fill(&self, block: [i64; 3]) -> super::bits::BlockFill {
        match self {
            Self::Flooded(flooded) => {
                flooded
                    .grid
                    .block_fill(&flooded.foreground, flooded.admitted.as_ref(), block)
            }
            Self::Materialized(_) => super::bits::BlockFill::Mixed,
        }
    }

    pub(super) fn get(&self, voxel: [i64; 3], anchor: [i64; 3]) -> bool {
        let local = [0, 1, 2].map(|axis| voxel[axis] - anchor[axis]);
        if local.iter().any(|value| *value < 0) {
            return false;
        }
        let local = [0, 1, 2].map(|axis| local[axis] as usize);
        match self {
            Self::Flooded(flooded) => flooded.grid.is_solid(
                &flooded.foreground,
                flooded.admitted.as_ref(),
                local[0],
                local[1],
                local[2],
            ),
            Self::Materialized(bits) => bits.get(local[0], local[1], local[2]),
        }
    }
}

#[derive(Default)]
pub(super) struct MorphScratch {
    mask: Vec<bool>,
    scratch: Vec<bool>,
    distance: Vec<u32>,
}

pub(super) fn build<'a>(
    source: &super::detection::DetectionSource<'_>,
    roi: Option<&Mask>,
    progress: &mut dyn FnMut(usize, usize),
    step: usize,
    field: &'a Field,
    state: &mut Vec<MorphScratch>,
) -> Result<Option<SurfaceMask<'a>>, Fault> {
    let plan = source.plan();
    let dims = plan.dims();
    let blocks = plan.blocks();
    let gate = plan.gate(roi);
    let foreground = Board::new(dims);
    let raised = field.block().map(|_| Board::new(dims));
    let admitted = roi.map(|_| Board::new(dims));
    let occupied = (0..blocks[0] * blocks[1] * blocks[2])
        .map(|_| AtomicBool::new(false))
        .collect::<Vec<_>>();
    let per_row = plan.tiles[0] as usize * plan.tiles[1] as usize;
    let rows = plan.tiles[2] as usize;
    for row in 0..rows {
        let start = row * per_row;
        let core = plan.core_range(start)[2].clone();
        let detection = source
            .slab(core)
            .expect("a surface mask reads the detection rows of its tiles");
        let count = per_row.min(plan.tile_count - start);
        let row_pass = MaskRow {
            plan,
            gate: &gate,
            field,
            detection: &detection,
            foreground: &foreground,
            raised: raised.as_ref(),
            admitted: admitted.as_ref(),
            occupied: &occupied,
        };
        let mut report = band(progress, step, 35, 78);
        let mut done = 0usize;
        let completed = crate::schedule::ordered(
            crate::schedule::Run {
                total: count,
                workers: source.workers(),
                cancel: source.cancel(),
            },
            source.workers(),
            || (),
            |(), local, _| {
                row_pass.run(start + local);
                Ok::<(), Fault>(())
            },
            |delivery| {
                if let crate::schedule::Delivery::Unit { .. } = delivery {
                    done += 1;
                    report(done, count);
                }
                Ok(())
            },
            |()| {},
        )?;
        if !completed {
            return Ok(None);
        }
    }
    let foreground = foreground.finish();
    let raised = raised.map(Board::finish);
    let admitted = admitted.map(Board::finish);
    let grid = Grid::new(
        &MaskInputs {
            foreground: &foreground,
            admitted: admitted.as_ref(),
            growth: match (raised.as_ref(), field.block()) {
                (Some(raised), Some(field)) => Some(Growth { raised, field }),
                _ => None,
            },
        },
        &occupied
            .iter()
            .map(|word| word.load(Ordering::Relaxed))
            .collect::<Vec<_>>(),
        blocks,
        dims,
        source.workers(),
        source.cancel(),
    );
    let solid = if plan.opening.is_some() || plan.closing.is_some() {
        let run = MorphRun {
            plan,
            foreground: &foreground,
            admitted: admitted.as_ref(),
            grid: &grid,
            workers: source.workers(),
            cancel: source.cancel(),
        };
        let board = Board::new(dims);
        if !run.execute(&board, &mut band(progress, step, 75, 78), state)? {
            return Ok(None);
        }
        SolidMask::Materialized(board.finish())
    } else {
        SolidMask::Flooded(Box::new(Flooded {
            foreground,
            admitted,
            grid,
        }))
    };
    Ok(Some(SurfaceMask { solid, field }))
}

struct MaskRow<'a> {
    plan: &'a SurfaceBuilder,
    gate: &'a Gate<'a>,
    field: &'a Field,
    detection: &'a Detection<'a>,
    foreground: &'a Board,
    raised: Option<&'a Board>,
    admitted: Option<&'a Board>,
    occupied: &'a [AtomicBool],
}

impl MaskRow<'_> {
    fn run(&self, index: usize) {
        let plan = self.plan;
        let gate = self.gate;
        let field = self.field;
        let detection = self.detection;
        let foreground = self.foreground;
        let raised = self.raised;
        let admitted = self.admitted;
        let occupied = self.occupied;
        let core = plan.core_range(index);
        let core_dims = dims_of(&core);
        let rows = core_dims[0].div_ceil(64);
        assert!(rows <= LINE_WORDS, "a mask tile fits its words");
        let origin = [
            ((core[0].start as i64 - plan.anchor[0]).div_euclid(BLOCK)) as usize,
            ((core[1].start as i64 - plan.anchor[1]).div_euclid(BLOCK)) as usize,
            ((core[2].start as i64 - plan.anchor[2]).div_euclid(BLOCK)) as usize,
        ];
        let global = plan.blocks();
        let threshold = plan.threshold;
        let mut solid = [0u64; LINE_WORDS];
        let mut near = [0u64; LINE_WORDS];
        let mut inside = [0u64; LINE_WORDS];
        for z in 0..core_dims[2] {
            let voxel_z = core[2].start as i64 + z as i64;
            for y in 0..core_dims[1] {
                let voxel_y = core[1].start as i64 + y as i64;
                solid.fill(0);
                near.fill(0);
                inside.fill(0);
                let Some(line) = detection.row(voxel_y, voxel_z) else {
                    continue;
                };
                let base = detection.offset(core[0].start as i64);
                let mut field_row = field.row(crate::local::RowKey {
                    y: voxel_y,
                    z: voxel_z,
                });
                for x in 0..core_dims[0] {
                    let voxel_x = core[0].start as i64 + x as i64;
                    if admitted.is_some() && !gate.admits([voxel_x, voxel_y, voxel_z]) {
                        continue;
                    }
                    if admitted.is_some() {
                        inside[x / 64] |= 1 << (x % 64);
                    }
                    let Some(value) = line.get(base + x) else {
                        continue;
                    };
                    let score = field_row.score(voxel_x, *value);
                    if admits(score, threshold) {
                        solid[x / 64] |= 1 << (x % 64);
                        let block = [
                            origin[0] + x / SIDE,
                            origin[1] + y / SIDE,
                            origin[2] + z / SIDE,
                        ];
                        occupied[block[0] + global[0] * (block[1] + global[1] * block[2])]
                            .store(true, Ordering::Relaxed);
                    }
                    if raised.is_some() && score >= -RAISED_TOLERANCE {
                        near[x / 64] |= 1 << (x % 64);
                    }
                }
                foreground.or_row(
                    (core[0].start - plan.region[0].start) as usize,
                    (core[1].start - plan.region[1].start) as usize + y,
                    (core[2].start - plan.region[2].start) as usize + z,
                    &solid[..rows],
                    core_dims[0],
                );
                if let Some(raised) = raised {
                    raised.or_row(
                        (core[0].start - plan.region[0].start) as usize,
                        (core[1].start - plan.region[1].start) as usize + y,
                        (core[2].start - plan.region[2].start) as usize + z,
                        &near[..rows],
                        core_dims[0],
                    );
                }
                if let Some(admitted) = admitted {
                    admitted.or_row(
                        (core[0].start - plan.region[0].start) as usize,
                        (core[1].start - plan.region[1].start) as usize + y,
                        (core[2].start - plan.region[2].start) as usize + z,
                        &inside[..rows],
                        core_dims[0],
                    );
                }
            }
        }
    }
}

struct MorphRun<'a> {
    plan: &'a SurfaceBuilder,
    foreground: &'a Bits,
    admitted: Option<&'a Bits>,
    grid: &'a Grid,
    workers: usize,
    cancel: &'a Cancel,
}

impl MorphRun<'_> {
    fn execute(
        &self,
        solid: &Board,
        progress: &mut dyn FnMut(usize, usize),
        states: &mut Vec<MorphScratch>,
    ) -> Result<bool, Fault> {
        let total = self.plan.tile_count();
        let pad = self.plan.pad_morph();
        let mut done = 0usize;
        crate::schedule::ordered_into(
            crate::schedule::Run {
                total,
                workers: self.workers,
                cancel: self.cancel,
            },
            self.workers,
            states,
            MorphScratch::default,
            |scratch, index, _| {
                scratch.run(self, solid, index, pad);
                Ok::<(), Fault>(())
            },
            |delivery| {
                if let crate::schedule::Delivery::Unit { .. } = delivery {
                    done += 1;
                    progress(done, total);
                }
                Ok(())
            },
        )
    }
}

impl MorphScratch {
    fn run(&mut self, run: &MorphRun<'_>, solid: &Board, index: usize, pad: [u32; 3]) {
        let plan = run.plan;
        let foreground = run.foreground;
        let admitted = run.admitted;
        let grid = run.grid;
        let array = plan.array_range(index, pad);
        let core = plan.core_range(index);
        let dims = dims_of(&array);
        let core_dims = dims_of(&core);
        let count = dims[0] * dims[1] * dims[2];
        self.mask.clear();
        self.mask.resize(count, false);
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                let base = dims[0] * (y + dims[1] * z);
                for x in 0..dims[0] {
                    let voxel = [
                        array[0].start as i64 + x as i64 - plan.anchor[0],
                        array[1].start as i64 + y as i64 - plan.anchor[1],
                        array[2].start as i64 + z as i64 - plan.anchor[2],
                    ];
                    if voxel.iter().any(|value| *value < 0) {
                        continue;
                    }
                    self.mask[base + x] = grid.is_solid(
                        foreground,
                        admitted,
                        voxel[0] as usize,
                        voxel[1] as usize,
                        voxel[2] as usize,
                    );
                }
            }
        }
        self.scratch.clear();
        self.scratch.resize(count, false);
        self.distance.clear();
        self.distance.resize(count, 0);
        if let Some(element) = &plan.opening {
            morphology::open(
                &mut self.mask,
                &mut self.scratch,
                &mut self.distance,
                dims,
                element,
            );
        }
        if let Some(element) = &plan.closing {
            morphology::close(
                &mut self.mask,
                &mut self.scratch,
                &mut self.distance,
                dims,
                element,
            );
        }
        let origin = [
            (core[0].start - array[0].start) as usize,
            (core[1].start - array[1].start) as usize,
            (core[2].start - array[2].start) as usize,
        ];
        let mut line = [0u64; LINE_WORDS];
        let rows = core_dims[0].div_ceil(64);
        assert!(rows <= LINE_WORDS, "a morphology tile fits its words");
        for z in 0..core_dims[2] {
            for y in 0..core_dims[1] {
                line.fill(0);
                let base = dims[0] * (origin[1] + y + dims[1] * (origin[2] + z)) + origin[0];
                for x in 0..core_dims[0] {
                    if self.mask[base + x] {
                        line[x / 64] |= 1 << (x % 64);
                    }
                }
                solid.or_row(
                    (core[0].start - plan.region[0].start) as usize,
                    (core[1].start - plan.region[1].start) as usize + y,
                    (core[2].start - plan.region[2].start) as usize + z,
                    &line[..rows],
                    core_dims[0],
                );
            }
        }
    }
}
