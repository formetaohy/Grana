use std::collections::HashMap;
use std::ops::Range;

use super::seeded::FixedLabels;
use super::tile::TileScratch;
use super::{EMPTY, Measure, Tile, find, strides_of};
use crate::label::NEIGHBOURS;

impl Tile<'_> {
    pub(super) fn watershed(&mut self) {
        let (low, high) = self.space;
        self.fill_distance(low, high);
        let dims = self.dims;
        let strides = strides_of(dims);
        self.order.clear();
        for z in low[2]..high[2] {
            for y in low[1]..high[1] {
                let base = dims[0] * (y + dims[1] * z);
                for x in low[0]..high[0] {
                    if self.mask[base + x] {
                        self.order.push((base + x) as u32);
                    }
                }
            }
        }
        self.order_descending();
        for position in 0..self.order.len() {
            let index = self.order[position] as usize;
            let level = self.chamfer[index];
            let mut best = EMPTY;
            for axis in 0..3 {
                let coordinate = (index / strides[axis]) % dims[axis];
                for step in [-1i64, 1] {
                    let reached = coordinate as i64 + step;
                    if reached < 0 || reached >= dims[axis] as i64 {
                        continue;
                    }
                    let neighbour = (index as i64 + step * strides[axis] as i64) as usize;
                    if !self.mask[neighbour] {
                        continue;
                    }
                    let compete = best == EMPTY
                        || self.chamfer[neighbour] > self.chamfer[best as usize]
                        || (self.chamfer[neighbour] == self.chamfer[best as usize]
                            && neighbour < best as usize);
                    if compete {
                        best = neighbour as u32;
                    }
                }
            }
            if best != EMPTY
                && (self.chamfer[best as usize] > level
                    || (self.chamfer[best as usize] == level && (best as usize) < index))
            {
                assert!(
                    self.labels[best as usize] != EMPTY,
                    "the successor of a watershed voxel is labelled"
                );
                self.labels[index] = self.labels[best as usize];
            } else {
                self.labels[index] = self.create_node(0);
            }
        }
    }

    fn order_descending(&mut self) {
        let length = self.order.len();
        let scratch = &mut *self.scratch;
        let TileScratch {
            order,
            order_scratch,
            chamfer,
            ..
        } = scratch;
        order_scratch.clear();
        order_scratch.resize(length, 0);
        let mut counts = [0usize; 256];
        let mut offsets = [0usize; 256];
        let mut source_is_order = true;
        for shift in [0u32, 8, 16, 24] {
            counts.fill(0);
            {
                let source = if source_is_order {
                    &*order
                } else {
                    &*order_scratch
                };
                for index in source.iter() {
                    counts[((chamfer[*index as usize] >> shift) & 0xFF) as usize] += 1;
                }
            }
            let mut total = 0usize;
            for bucket in (0..256).rev() {
                offsets[bucket] = total;
                total += counts[bucket];
            }
            let (source, target) = if source_is_order {
                (&*order, &mut *order_scratch)
            } else {
                (&*order_scratch, &mut *order)
            };
            for index in source.iter() {
                let digit = ((chamfer[*index as usize] >> shift) & 0xFF) as usize;
                target[offsets[digit]] = *index;
                offsets[digit] += 1;
            }
            source_is_order = !source_is_order;
        }
        assert!(
            source_is_order,
            "four radix passes land in the order buffer"
        );
    }

    fn fill_distance(&mut self, low: [usize; 3], high: [usize; 3]) {
        let plan = self.pass.plan;
        let dims = self.dims;
        let strides = strides_of(dims);
        let count = dims[0] * dims[1] * dims[2];
        let limit = self.pass.limit;
        self.chamfer.clear();
        self.chamfer.resize(count, 0);
        let spans = spans(&self.mask, dims, low, high);
        for z in low[2]..high[2] {
            for y in low[1]..high[1] {
                let base = dims[0] * (y + dims[1] * z);
                for x in low[0]..high[0] {
                    self.chamfer[base + x] = if self.mask[base + x] { limit } else { 0 };
                }
            }
        }
        let anisotropy = [0, 1, 2].map(|axis| plan.metric(axis));
        for axis in 0..3 {
            let metric = f64::from(anisotropy[axis]);
            let weight = metric * metric;
            let reach = (f64::from(limit) / metric).ceil() as usize;
            let (first, second) = ((axis + 1) % 3, (axis + 2) % 3);
            let spans = &spans[axis];
            let mut line = vec![0.0f64; high[axis] - low[axis]];
            let mut envelope = super::Envelope::new();
            for position in low[second]..high[second] {
                for row in low[first]..high[first] {
                    let Some((minimum, maximum)) = spans.range(row + dims[first] * position) else {
                        continue;
                    };
                    let start = minimum.saturating_sub(reach).max(low[axis]);
                    let end = maximum
                        .saturating_add(reach)
                        .saturating_add(1)
                        .min(high[axis]);
                    let length = end - start;
                    let base =
                        strides[first] * row + strides[second] * position + strides[axis] * start;
                    for (step, slot) in line[..length].iter_mut().enumerate() {
                        let value = f64::from(self.chamfer[base + strides[axis] * step]);
                        *slot = value * value;
                    }
                    super::parabola(&mut line[..length], weight, &mut envelope);
                    for (step, value) in line[..length].iter().enumerate() {
                        let index = base + strides[axis] * step;
                        if self.mask[index] {
                            self.chamfer[index] = value.sqrt().min(f64::from(limit)) as u32;
                        }
                    }
                }
            }
        }
        let distance = self.pass.distance;
        for z in low[2]..high[2] {
            for y in low[1]..high[1] {
                let base = dims[0] * (y + dims[1] * z);
                for x in low[0]..high[0] {
                    let index = base + x;
                    if !self.mask[index] || self.chamfer[index] < limit {
                        continue;
                    }
                    let voxel = [
                        self.start[0] + x as i64,
                        self.start[1] + y as i64,
                        self.start[2] + z as i64,
                    ];
                    let value = distance.at(voxel);
                    if value > self.chamfer[index] {
                        self.chamfer[index] = value;
                    }
                }
            }
        }
    }

    pub(super) fn fixed_labels(&mut self, fixed: &FixedLabels) {
        let dims = self.dims;
        let start = self.start;
        let count = dims[0] * dims[1] * dims[2];
        self.labels.clear();
        self.labels.resize(count, EMPTY);
        self.mask.clear();
        self.mask.resize(count, false);
        self.chamfer.clear();
        self.necks.clear();
        self.seeds.clear();
        self.nodes.clear();
        self.accumulators.clear();
        let mut map = vec![EMPTY; fixed.labels() + 1];
        let mut low = [usize::MAX; 3];
        let mut high = [0usize; 3];
        let mut occupied = false;
        for z in 0..dims[2] {
            let voxel_z = start[2] + z as i64;
            for y in 0..dims[1] {
                let voxel_y = start[1] + y as i64;
                let base = dims[0] * (y + dims[1] * z);
                for x in 0..dims[0] {
                    let voxel_x = start[0] + x as i64;
                    let label = fixed.label([voxel_x, voxel_y, voxel_z]);
                    if label == 0 {
                        continue;
                    }
                    let slot = base + x;
                    let node = map[label as usize];
                    let node = if node == EMPTY {
                        let index = self.create_node(0);
                        self.nodes[index as usize].seed = label - 1;
                        map[label as usize] = index;
                        index
                    } else {
                        node
                    };
                    self.labels[slot] = node;
                    self.mask[slot] = true;
                    occupied = true;
                    low[0] = low[0].min(x);
                    low[1] = low[1].min(y);
                    low[2] = low[2].min(z);
                    high[0] = high[0].max(x + 1);
                    high[1] = high[1].max(y + 1);
                    high[2] = high[2].max(z + 1);
                }
            }
        }
        self.space = if occupied {
            let mut space = [0usize; 3];
            for axis in 0..3 {
                space[axis] = low[axis].saturating_sub(1);
            }
            let mut far = [0usize; 3];
            for axis in 0..3 {
                far[axis] = (high[axis] + 1).min(dims[axis]);
            }
            (space, far)
        } else {
            ([0; 3], [0; 3])
        };
    }

    pub(super) fn record_necks(&mut self) {
        let dims = self.dims;
        let strides = strides_of(dims);
        let (low, high) = self.space;
        let mut pairs: HashMap<(u32, u32), u32> = HashMap::new();
        for z in low[2]..high[2] {
            for y in low[1]..high[1] {
                for x in low[0]..high[0] {
                    let index = x + dims[0] * (y + dims[1] * z);
                    if !self.mask[index] {
                        continue;
                    }
                    for axis in 0..3 {
                        if [x, y, z][axis] + 1 >= dims[axis] {
                            continue;
                        }
                        let neighbour = index + strides[axis];
                        if !self.mask[neighbour] {
                            continue;
                        }
                        let label = self.labels[index];
                        let neighbour_label = self.labels[neighbour];
                        let left = find(&mut self.nodes, label);
                        let right = find(&mut self.nodes, neighbour_label);
                        if left == right {
                            continue;
                        }
                        let key = (left.min(right), left.max(right));
                        let neck = self.chamfer[index].min(self.chamfer[neighbour]);
                        let slot = pairs.entry(key).or_insert(0);
                        *slot = (*slot).max(neck);
                    }
                }
            }
        }
        let mut keys = pairs.keys().copied().collect::<Vec<_>>();
        keys.sort_unstable();
        for key in keys {
            self.necks.push((key.0, key.1, pairs[&key]));
        }
    }

    pub(super) fn accumulate(
        &mut self,
        core: &[Range<u32>; 3],
        array: &[Range<u32>; 3],
        measure: &Measure<'_>,
    ) -> Result<(), grana_base::fault::Fault> {
        let plan = self.pass.plan;
        let dims = self.dims;
        let core_dims = super::dims_of(core);
        let origin = [
            (core[0].start - array[0].start) as usize,
            (core[1].start - array[1].start) as usize,
            (core[2].start - array[2].start) as usize,
        ];
        let (space, far) = self.space;
        let span = [0, 1, 2].map(|axis| {
            space[axis].max(origin[axis])..far[axis].min(origin[axis] + core_dims[axis])
        });
        if span.iter().any(Range::is_empty) {
            return Ok(());
        }
        let ranges = [0, 1, 2].map(|axis| {
            let start = core[axis].start + (span[axis].start - origin[axis]) as u32;
            start..start + (span[axis].end - span[axis].start) as u32
        });
        let measured_dims = super::dims_of(&ranges);
        let measured_count = measured_dims[0] * measured_dims[1] * measured_dims[2];
        let channels = plan.channels.count();
        let mut measured = Vec::with_capacity(channels);
        for channel in 0..channels {
            if !plan.channels.measured(channel) {
                measured.push(None);
                continue;
            }
            let data = measure(channel, &ranges)?;
            assert_eq!(
                data.voxel_count(),
                measured_count,
                "the measured tile covers the requested region"
            );
            measured.push(Some(data));
        }
        for z in span[2].clone() {
            for y in span[1].clone() {
                for x in span[0].clone() {
                    let index = x + dims[0] * (y + dims[1] * z);
                    if !self.mask[index] {
                        continue;
                    }
                    let node = self.labels[index] as usize;
                    assert!(
                        node < self.nodes.len(),
                        "the accumulated voxel belongs to a tile node"
                    );
                    let local = (x - span[0].start)
                        + measured_dims[0]
                            * ((y - span[1].start) + measured_dims[1] * (z - span[2].start));
                    for (channel, data) in measured.iter().enumerate() {
                        let Some(data) = data else {
                            continue;
                        };
                        if plan
                            .channels
                            .no_data(channel)
                            .is_some_and(|no_data| no_data.holds(data, local))
                        {
                            continue;
                        }
                        self.accumulators[node * channels + channel].push(data.wide_value(local));
                    }
                    let voxel = [
                        core[0].start + (x - origin[0]) as u32,
                        core[1].start + (y - origin[1]) as u32,
                        core[2].start + (z - origin[2]) as u32,
                    ];
                    let reach = self.chamfer.get(index).copied().unwrap_or(0);
                    let cut = !self.nodes[node].truncated && self.cut(voxel, reach);
                    let stats = &mut self.nodes[node];
                    stats.voxels += 1;
                    stats.reach = stats.reach.max(reach);
                    stats.truncated |= cut;
                    for (axis, coordinate) in voxel.iter().enumerate() {
                        stats.sum[axis] += f64::from(*coordinate);
                        stats.low[axis] = stats.low[axis].min(*coordinate);
                        stats.high[axis] = stats.high[axis].max(*coordinate);
                    }
                }
            }
        }
        Ok(())
    }

    fn cut(&self, voxel: [u32; 3], reach: u32) -> bool {
        let plan = self.pass.plan;
        for axis in 0..3 {
            if plan.region[axis].end - plan.region[axis].start <= 1 {
                continue;
            }
            if voxel[axis] <= plan.region[axis].start || voxel[axis] + 1 >= plan.region[axis].end {
                return true;
            }
        }
        if reach > plan.widest() {
            return false;
        }
        let voxel = voxel.map(i64::from);
        NEIGHBOURS.iter().any(|offset| {
            let neighbour = [
                voxel[0] + offset[0],
                voxel[1] + offset[1],
                voxel[2] + offset[2],
            ];
            let Some(slot) = self.mask_index(neighbour) else {
                return false;
            };
            if self.mask[slot] {
                return false;
            }
            !self.gate.admits(neighbour)
                || self
                    .detection
                    .value(neighbour)
                    .is_none_or(|value| !value.is_finite())
        })
    }
}

struct Span {
    minimum: Vec<u32>,
    maximum: Vec<u32>,
}

impl Span {
    fn new(lines: usize) -> Self {
        Self {
            minimum: vec![u32::MAX; lines],
            maximum: vec![0; lines],
        }
    }

    fn include(&mut self, line: usize, coordinate: usize) {
        let coordinate = coordinate as u32;
        self.minimum[line] = self.minimum[line].min(coordinate);
        self.maximum[line] = self.maximum[line].max(coordinate);
    }

    fn range(&self, line: usize) -> Option<(usize, usize)> {
        (self.minimum[line] != u32::MAX)
            .then(|| (self.minimum[line] as usize, self.maximum[line] as usize))
    }
}

fn spans(mask: &[bool], dims: [usize; 3], low: [usize; 3], high: [usize; 3]) -> [Span; 3] {
    let mut spans = [
        Span::new(dims[1] * dims[2]),
        Span::new(dims[2] * dims[0]),
        Span::new(dims[0] * dims[1]),
    ];
    for z in low[2]..high[2] {
        for y in low[1]..high[1] {
            let base = dims[0] * (y + dims[1] * z);
            for x in low[0]..high[0] {
                if !mask[base + x] {
                    continue;
                }
                spans[0].include(y + dims[1] * z, x);
                spans[1].include(z + dims[2] * x, y);
                spans[2].include(x + dims[0] * y, z);
            }
        }
    }
    spans
}
