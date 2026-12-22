use grana_base::sync::Cancel;
use std::collections::BTreeSet;
use std::ops::Range;

use grana_base::fault::Fault;
use grana_core::{Level, NoData, Region};
use grana_measure::{ColocPair, ObjectColocValue};
use grana_object::ObjectAnchor;

use crate::coloc::ColocRead;
use crate::schedule;
use crate::work;

pub(crate) type LabelRead<'a> = dyn Fn(&[Range<u32>; 3]) -> Result<Vec<u32>, Fault> + Sync + 'a;

pub(crate) const OBJECT_COLOC_FIELDS: usize = 6;

const TILE: [u32; 3] = [128, 128, 16];

pub fn object_coloc_level(
    pyramid: &grana_core::Pyramid,
    frames: u32,
    region: Region,
    anchors: &dyn Fn(u32) -> Vec<ObjectAnchor>,
) -> usize {
    pyramid
        .fit_level_by(work::OBJECT_COLOC_VOXELS, |level| {
            let info = pyramid.level(level);
            region.voxel_range(info)?;
            let mut total = 0u64;
            for time in 0..frames {
                for anchor in anchors(time) {
                    total += anchor_voxels(info, region, anchor.bounds());
                    if total > work::OBJECT_COLOC_VOXELS {
                        return Some(total);
                    }
                }
            }
            Some(total)
        })
        .unwrap_or(pyramid.level_count() - 1)
}

pub struct ObjectColocScan {
    pair: ColocPair,
    level: usize,
    no_data: [Option<NoData>; 2],
    tiles: Vec<[Range<u32>; 3]>,
    objects: usize,
}

impl ObjectColocScan {
    pub fn new(
        pair: ColocPair,
        level: usize,
        info: Level,
        region: Region,
        objects: usize,
        no_data: [Option<NoData>; 2],
        anchors: &[ObjectAnchor],
    ) -> Self {
        assert!(
            objects > 0,
            "an object colocalization measures at least one object"
        );
        let tiles = object_coloc_tiles(info, region, anchors);
        Self {
            pair,
            level,
            no_data,
            tiles,
            objects,
        }
    }

    pub fn level(&self) -> usize {
        self.level
    }

    pub fn slice(
        &self,
        workers: usize,
        cancel: &Cancel,
        labels: &LabelRead<'_>,
        read: &ColocRead<'_>,
        time: u32,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Option<Vec<ObjectColocValue>>, Fault> {
        let mut totals = vec![0.0f64; self.objects * OBJECT_COLOC_FIELDS];
        let mut pairs: Vec<Vec<(f64, f64)>> = vec![Vec::new(); self.objects];
        let workers = schedule::workers(workers);
        let mut done = 0usize;
        let completed = schedule::ordered(
            schedule::Run {
                total: self.tiles.len(),
                workers,
                cancel,
            },
            workers,
            Tile::new,
            |tile, index, _| {
                tile.accumulate(
                    &self.tiles[index],
                    &TileContext {
                        labels,
                        read,
                        time,
                        pair: self.pair,
                        objects: self.objects,
                        no_data: self.no_data,
                    },
                )
            },
            |delivery| match delivery {
                schedule::Delivery::Progress { .. } => Ok(()),
                schedule::Delivery::Unit { value, .. } => {
                    merge(&mut totals, &mut pairs, value);
                    done += 1;
                    progress(done, self.tiles.len());
                    Ok(())
                }
            },
            |_| {},
        )?;
        if !completed {
            return Ok(None);
        }
        Ok(Some(object_values(&totals, &pairs)))
    }
}

fn object_coloc_tiles(
    info: Level,
    region: Region,
    anchors: &[ObjectAnchor],
) -> Vec<[Range<u32>; 3]> {
    let Some(ranges) = region.voxel_range(info) else {
        return Vec::new();
    };
    let origin = [0, 1, 2].map(|axis| ranges[axis].start);
    let mut tiles = BTreeSet::new();
    for anchor in anchors {
        let bounds = anchor.bounds();
        let low = info.voxel_of(bounds.min());
        let high = info.voxel_of(bounds.max());
        let mut cell = [(0u32, 0u32); 3];
        let mut empty = false;
        for axis in 0..3 {
            let start = (low[axis].floor() as i64)
                .clamp(i64::from(ranges[axis].start), i64::from(ranges[axis].end));
            let end = ((high[axis].ceil() as i64) + 1)
                .clamp(i64::from(ranges[axis].start), i64::from(ranges[axis].end));
            if end <= start {
                empty = true;
                break;
            }
            let first = (start as u32 - origin[axis]) / TILE[axis];
            let last = (end as u32 - 1 - origin[axis]) / TILE[axis];
            cell[axis] = (first, last);
        }
        if empty {
            continue;
        }
        for z in cell[2].0..=cell[2].1 {
            for y in cell[1].0..=cell[1].1 {
                for x in cell[0].0..=cell[0].1 {
                    tiles.insert((x, y, z));
                }
            }
        }
    }
    tiles
        .into_iter()
        .map(|(x, y, z)| {
            [0, 1, 2].map(|axis| {
                let first =
                    u64::from(origin[axis]) + u64::from([x, y, z][axis]) * u64::from(TILE[axis]);
                let start =
                    u32::try_from(first).expect("a colocalization tile starts inside the range");
                let end = (first + u64::from(TILE[axis])).min(u64::from(ranges[axis].end)) as u32;
                start..end
            })
        })
        .collect()
}

fn anchor_voxels(info: Level, region: Region, bounds: grana_geometry::Bounds) -> u64 {
    let Some(ranges) = region.voxel_range(info) else {
        return 0;
    };
    let low = info.voxel_of(bounds.min());
    let high = info.voxel_of(bounds.max());
    (0..3)
        .map(|axis| {
            let start = (low[axis].floor() as i64)
                .clamp(i64::from(ranges[axis].start), i64::from(ranges[axis].end));
            let end = ((high[axis].ceil() as i64) + 1)
                .clamp(i64::from(ranges[axis].start), i64::from(ranges[axis].end));
            (end - start).max(0) as u64
        })
        .product()
}

struct TileContext<'a> {
    labels: &'a LabelRead<'a>,
    read: &'a ColocRead<'a>,
    time: u32,
    pair: ColocPair,
    objects: usize,
    no_data: [Option<NoData>; 2],
}

struct Contribution {
    label: u32,
    sums: [f64; OBJECT_COLOC_FIELDS],
    pairs: Vec<(f64, f64)>,
}

struct Tile {
    sums: Vec<f64>,
    pairs: Vec<Vec<(f64, f64)>>,
    touched: Vec<u32>,
}

impl Tile {
    fn new() -> Self {
        Self {
            sums: Vec::new(),
            pairs: Vec::new(),
            touched: Vec::new(),
        }
    }

    fn accumulate(
        &mut self,
        ranges: &[Range<u32>; 3],
        context: &TileContext<'_>,
    ) -> Result<Vec<Contribution>, Fault> {
        let TileContext {
            labels,
            read,
            time,
            pair,
            objects,
            no_data,
        } = *context;
        if self.sums.is_empty() {
            self.sums = vec![0.0; objects * OBJECT_COLOC_FIELDS];
            self.pairs = vec![Vec::new(); objects];
        }
        assert_eq!(
            self.sums.len(),
            objects * OBJECT_COLOC_FIELDS,
            "an object colocalization scans one object count"
        );
        let dims = [0, 1, 2].map(|axis| ranges[axis].end - ranges[axis].start);
        let voxels = dims.iter().map(|dim| *dim as usize).product::<usize>();
        let labels = labels(ranges)?;
        assert_eq!(
            labels.len(),
            voxels,
            "a label tile covers the voxels of its ranges"
        );
        if labels.iter().all(|label| *label == 0) {
            return Ok(Vec::new());
        }
        let a = read(time, pair.a(), ranges)?;
        let b = read(time, pair.b(), ranges)?;
        assert!(
            a.voxel_count() == voxels && b.voxel_count() == voxels,
            "an object colocalization tile carries both channels voxel for voxel"
        );
        for (index, label) in labels.iter().enumerate() {
            if *label == 0 {
                continue;
            }
            let object = (*label - 1) as usize;
            assert!(
                object < objects,
                "an object colocalization label names an object of its set"
            );
            let base = object * OBJECT_COLOC_FIELDS;
            if no_data[0].is_some_and(|no_data| no_data.holds(&a, index))
                || no_data[1].is_some_and(|no_data| no_data.holds(&b, index))
            {
                continue;
            }
            if self.sums[base] == 0.0 {
                self.touched.push(*label);
            }
            let first = a.wide_value(index);
            let second = b.wide_value(index);
            self.sums[base] += 1.0;
            self.sums[base + 1] += first;
            self.sums[base + 2] += second;
            self.sums[base + 3] += first * first;
            self.sums[base + 4] += second * second;
            self.sums[base + 5] += first * second;
            self.pairs[object].push((first, second));
        }
        Ok(self.take())
    }

    fn take(&mut self) -> Vec<Contribution> {
        self.touched.sort_unstable();
        let mut drained = Vec::with_capacity(self.touched.len());
        for label in self.touched.drain(..) {
            let base = (label as usize - 1) * OBJECT_COLOC_FIELDS;
            let mut sums = [0.0; OBJECT_COLOC_FIELDS];
            sums.copy_from_slice(&self.sums[base..base + OBJECT_COLOC_FIELDS]);
            self.sums[base..base + OBJECT_COLOC_FIELDS].fill(0.0);
            let pairs = std::mem::take(&mut self.pairs[(label as usize) - 1]);
            drained.push(Contribution { label, sums, pairs });
        }
        drained
    }
}

fn merge(totals: &mut [f64], pairs: &mut [Vec<(f64, f64)>], values: Vec<Contribution>) {
    for contribution in values {
        let object = (contribution.label as usize) - 1;
        let base = object * OBJECT_COLOC_FIELDS;
        for (target, value) in totals[base..base + OBJECT_COLOC_FIELDS]
            .iter_mut()
            .zip(&contribution.sums)
        {
            *target += value;
        }
        pairs[object].extend(contribution.pairs);
    }
}

fn object_values(totals: &[f64], pairs: &[Vec<(f64, f64)>]) -> Vec<ObjectColocValue> {
    totals
        .as_chunks::<OBJECT_COLOC_FIELDS>()
        .0
        .iter()
        .enumerate()
        .map(|(object, fields)| {
            let mut value = ObjectColocValue::new(
                fields[0] as u64,
                [fields[1], fields[2], fields[3], fields[4], fields[5]],
            );
            value.finish_ranks(&pairs[object]);
            value
        })
        .collect()
}
