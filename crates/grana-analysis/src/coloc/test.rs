use grana_base::sync::Cancel;

use grana_measure::{ColocSignificance, SplitMix64};

use crate::schedule;

use super::scan::FrameSample;

pub(super) const SEED: u64 = 0x9e37_79b9_7f4a_7c15;

const EPSILON: f64 = 1.0e-12;
const MINIMUM: u64 = 3;

pub(super) struct Input<'a> {
    pub frames: &'a [FrameSample],
    pub dims: [u32; 3],
    pub block: [u32; 3],
    pub blocks: u64,
    pub randomizations: u32,
    pub seed: u64,
    pub workers: usize,
    pub cancel: &'a Cancel,
}

pub(super) fn permutation(
    input: Input<'_>,
    progress: &mut dyn FnMut(usize, usize),
) -> Option<ColocSignificance> {
    let observed = observed_pearson(input.frames)?;
    let shifts = frames_centres(input.frames);
    let randomizations = input.randomizations;
    let frames = input.frames;
    let dims = input.dims;
    let block = input.block;
    let blocks = usize::try_from(input.blocks).expect("a colocalization block count fits usize");
    let base = input.seed;
    let workers = schedule::workers(input.workers);
    let total = randomizations as usize;
    let mut count = 0u64;
    let mut done = 0usize;
    let completed = schedule::ordered(
        schedule::Run {
            total,
            workers,
            cancel: input.cancel,
        },
        workers,
        || TestWorker::new(blocks, frames.first().map_or(0, |frame| frame.a.len())),
        |worker, index, _| {
            let randomization =
                u32::try_from(index).expect("a colocalization randomization fits the u32 range");
            Ok(worker.randomize(
                frames,
                &shifts,
                dims,
                block,
                observed,
                randomization_seed(base, randomization),
            ))
        },
        |delivery| match delivery {
            schedule::Delivery::Progress { .. } => Ok(()),
            schedule::Delivery::Unit { value, .. } => {
                if value {
                    count += 1;
                }
                done += 1;
                progress(done, total);
                Ok(())
            }
        },
        |_| {},
    )
    .ok()?;
    if !completed {
        return None;
    }
    let p = (1.0 + count as f64) / (1.0 + f64::from(randomizations));
    Some(ColocSignificance::new(p, randomizations))
}

#[derive(Clone, Copy, Default)]
struct Totals {
    count: u64,
    mean_a: f64,
    mean_b: f64,
    m2_a: f64,
    m2_b: f64,
    co: f64,
}

impl Totals {
    fn push(&mut self, a: f64, b: f64) {
        self.count += 1;
        let n = self.count as f64;
        let f = (n - 1.0) / n;
        let dx = a - self.mean_a;
        let dy = b - self.mean_b;
        self.mean_a += dx / n;
        self.mean_b += dy / n;
        self.m2_a += dx * dx * f;
        self.m2_b += dy * dy * f;
        self.co += dx * dy * f;
    }

    fn pearson(self) -> Option<f64> {
        if self.count < MINIMUM || self.m2_a <= 0.0 || self.m2_b <= 0.0 {
            return None;
        }
        let value = self.co / (self.m2_a * self.m2_b).sqrt();
        value.is_finite().then(|| value.clamp(-1.0, 1.0))
    }
}

fn frames_centres(frames: &[FrameSample]) -> Vec<[f64; 2]> {
    frames
        .iter()
        .map(|frame| {
            let mut a = 0.0f64;
            let mut b = 0.0f64;
            for &index in &frame.included {
                let index = index as usize;
                a += frame.a[index];
                b += frame.b[index];
            }
            let count = frame.included.len().max(1) as f64;
            [a / count, b / count]
        })
        .collect()
}

fn observed_pearson(frames: &[FrameSample]) -> Option<f64> {
    let mut observed = Totals::default();
    for frame in frames {
        for index in &frame.included {
            let index = *index as usize;
            observed.push(frame.a[index], frame.b[index]);
        }
    }
    observed.pearson()
}

struct TestWorker {
    order: Vec<u32>,
    shuffled: Vec<f64>,
}

impl TestWorker {
    fn new(blocks: usize, voxels: usize) -> Self {
        Self {
            order: (0..blocks as u32).collect(),
            shuffled: vec![0.0f64; voxels],
        }
    }

    fn randomize(
        &mut self,
        frames: &[FrameSample],
        shifts: &[[f64; 2]],
        dims: [u32; 3],
        block: [u32; 3],
        observed: f64,
        seed: u64,
    ) -> bool {
        let mut rng = SplitMix64::new(seed);
        let partition = Partition::new(dims, block);
        for (slot, value) in self.order.iter_mut().enumerate() {
            *value = slot as u32;
        }
        partition.shuffle(&mut self.order, &mut rng);
        let mut n = 0u64;
        let mut sa = 0.0f64;
        let mut sb = 0.0f64;
        let mut saa = 0.0f64;
        let mut sbb = 0.0f64;
        let mut sab = 0.0f64;
        for (frame, shift) in frames.iter().zip(shifts) {
            fill(
                &mut self.shuffled,
                &frame.a,
                dims,
                block,
                &partition,
                &self.order,
            );
            let [shift_a, shift_b] = *shift;
            for index in &frame.included {
                let index = *index as usize;
                let x = self.shuffled[index] - shift_a;
                let y = frame.b[index] - shift_b;
                n += 1;
                sa += x;
                sb += y;
                saa += x * x;
                sbb += y * y;
                sab += x * y;
            }
        }
        if n < MINIMUM {
            return false;
        }
        let count = n as f64;
        let var_a = saa - sa * sa / count;
        let var_b = sbb - sb * sb / count;
        if var_a <= 0.0 || var_b <= 0.0 {
            return false;
        }
        let pearson = (sab - sa * sb / count) / (var_a * var_b).sqrt();
        pearson.is_finite() && pearson.clamp(-1.0, 1.0) >= observed - EPSILON
    }
}

fn randomization_seed(base: u64, randomization: u32) -> u64 {
    SplitMix64::new(base ^ (u64::from(randomization) << 1 | 1)).next_u64()
}

fn shuffle(order: &mut [u32], rng: &mut SplitMix64) {
    for index in (1..order.len()).rev() {
        let other = rng.below(index + 1);
        order.swap(index, other);
    }
}

struct Partition {
    blocks: [u32; 3],
    groups: Vec<Vec<u32>>,
}

impl Partition {
    fn new(dims: [u32; 3], block: [u32; 3]) -> Self {
        let blocks = [
            dims[0].div_ceil(block[0]),
            dims[1].div_ceil(block[1]),
            dims[2].div_ceil(block[2]),
        ];
        let total = (blocks[0] * blocks[1] * blocks[2]) as usize;
        let mut groups: Vec<Vec<u32>> = Vec::new();
        let mut shapes: Vec<[u32; 3]> = Vec::new();
        for id in 0..total as u32 {
            let shape = self_shape(id, blocks, dims, block);
            match shapes.iter().position(|held| *held == shape) {
                Some(slot) => groups[slot].push(id),
                None => {
                    shapes.push(shape);
                    groups.push(vec![id]);
                }
            }
        }
        Self { blocks, groups }
    }

    fn shuffle(&self, order: &mut [u32], rng: &mut SplitMix64) {
        for group in &self.groups {
            let mut values: Vec<u32> = group.iter().map(|slot| order[*slot as usize]).collect();
            shuffle(&mut values, rng);
            for (slot, value) in group.iter().zip(values) {
                order[*slot as usize] = value;
            }
        }
    }

    fn shape(&self, id: u32, dims: [u32; 3], block: [u32; 3]) -> [u32; 3] {
        self_shape(id, self.blocks, dims, block)
    }
}

fn self_shape(id: u32, blocks: [u32; 3], dims: [u32; 3], block: [u32; 3]) -> [u32; 3] {
    let at = decode(id, blocks);
    [0, 1, 2].map(|axis| block[axis].min(dims[axis] - at[axis] * block[axis]))
}

fn fill(
    shuffled: &mut [f64],
    source: &[f64],
    dims: [u32; 3],
    block: [u32; 3],
    partition: &Partition,
    order: &[u32],
) {
    let strides = [
        1usize,
        dims[0] as usize,
        dims[0] as usize * dims[1] as usize,
    ];
    for (destination, origin_id) in order.iter().enumerate() {
        let origin = decode(*origin_id, partition.blocks);
        let target = decode(destination as u32, partition.blocks);
        let size = partition.shape(*origin_id, dims, block);
        assert_eq!(
            size,
            partition.shape(destination as u32, dims, block),
            "a block permutation only exchanges blocks of one shape"
        );
        for local_z in 0..size[2] {
            let z = target[2] * block[2] + local_z;
            let source_z = origin[2] * block[2] + local_z;
            for local_y in 0..size[1] {
                let y = target[1] * block[1] + local_y;
                let source_y = origin[1] * block[1] + local_y;
                for local_x in 0..size[0] {
                    let x = target[0] * block[0] + local_x;
                    let source_x = origin[0] * block[0] + local_x;
                    let target_index =
                        x as usize + strides[1] * y as usize + strides[2] * z as usize;
                    let source_index = source_x as usize
                        + strides[1] * source_y as usize
                        + strides[2] * source_z as usize;
                    shuffled[target_index] = source[source_index];
                }
            }
        }
    }
}

fn decode(index: u32, blocks: [u32; 3]) -> [u32; 3] {
    [
        index % blocks[0],
        (index / blocks[0]) % blocks[1],
        index / (blocks[0] * blocks[1]),
    ]
}
