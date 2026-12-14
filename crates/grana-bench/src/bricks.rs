use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use grana_exec::{Executor, Priority, Role};
use grana_image::Image;
use grana_volume::{BrickGrid, ChannelSet, PackedBrick};
use grana_warp::Warps;

#[derive(Clone, Debug)]
pub struct Config {
    pub dataset: PathBuf,
    pub level: Option<usize>,
    pub bricks: usize,
    pub repeats: usize,
    pub reads: Vec<usize>,
    pub seed: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            dataset: PathBuf::new(),
            level: None,
            bricks: 256,
            repeats: 3,
            reads: vec![1, 2, 4, 8, 16],
            seed: 0x9e37_79b9_7f4a_7c15,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Quantiles {
    pub count: usize,
    pub mean_ms: f64,
    pub p50_ms: f64,
    pub p90_ms: f64,
    pub max_ms: f64,
}

#[derive(Clone, Debug)]
pub struct Run {
    pub workers: usize,
    pub repeat: usize,
    pub bricks: usize,
    pub wall_ms: f64,
    pub bytes: u64,
    pub bricks_per_second: f64,
    pub megabytes_per_second: f64,
    pub checksum: u64,
    pub checksums_match: bool,
    pub latency: Quantiles,
    pub queue: Quantiles,
    pub read: Quantiles,
    pub pack: Quantiles,
    pub utilization: f32,
    pub saturated: f64,
    pub cache_hit_rate: f32,
    pub decoded_bytes: u64,
    pub amplification: f32,
    pub plane_served: u64,
    pub plane_reused: u64,
    pub plane_built: u64,
    pub plane_disk_bytes: u64,
    pub plane_computed_bytes: u64,
}

#[derive(Clone, Debug)]
pub struct Report {
    pub dataset: String,
    pub level: usize,
    pub grid: [u32; 3],
    pub channels: usize,
    pub brick_bytes: u64,
    pub logical_cores: usize,
    pub open_ms: f64,
    pub runs: Vec<Run>,
}

#[derive(Clone, Copy)]
struct Sample {
    wait_ns: u64,
    read_ns: u64,
    pack_ns: u64,
    bytes: u64,
    checksum: u64,
}

fn quantiles(samples: &[u64]) -> Quantiles {
    if samples.is_empty() {
        return Quantiles {
            count: 0,
            mean_ms: 0.0,
            p50_ms: 0.0,
            p90_ms: 0.0,
            max_ms: 0.0,
        };
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let rank = |per_mille: usize| {
        let index = (sorted.len() * per_mille / 1000).min(sorted.len() - 1);
        sorted[index] as f64 / 1.0e6
    };
    let mean = sorted.iter().map(|value| *value as u128).sum::<u128>() as f64
        / sorted.len() as f64
        / 1.0e6;
    Quantiles {
        count: sorted.len(),
        mean_ms: mean,
        p50_ms: rank(500),
        p90_ms: rank(900),
        max_ms: sorted[sorted.len() - 1] as f64 / 1.0e6,
    }
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut value = *state;
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

fn order(count: usize, seed: u64) -> Vec<u32> {
    let mut values = (0..count as u32).collect::<Vec<_>>();
    let mut state = seed;
    for index in (1..count).rev() {
        let swap = (splitmix64(&mut state) as usize) % (index + 1);
        values.swap(index, swap);
    }
    values
}

fn hash(data: &grana_volume::VoxelData) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    data.for_each_le_bytes(&mut |bytes| {
        for byte in bytes {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
        }
    });
    hash
}

pub fn run(config: &Config) -> Result<Report, String> {
    if config.bricks == 0 {
        return Err("the brick burst holds at least one brick".to_string());
    }
    if config.repeats == 0 {
        return Err("the sweep repeats at least once".to_string());
    }
    if config.reads.is_empty() || config.reads.contains(&0) {
        return Err("every read lane runs at least one worker".to_string());
    }
    grana_store::Budget::shared().set_total(
        grana_gpu::physical_memory().ok_or("the system reports no physical memory".to_string())?,
    );
    let opening = Instant::now();
    let image = Image::open(&grana_image::Source::file(config.dataset.clone()))
        .map_err(|error| format!("{}: {error}", config.dataset.display()))?;
    let open_ms = opening.elapsed().as_secs_f64() * 1000.0;
    let pyramid = image.pyramid().clone();
    let level = config.level.unwrap_or(0);
    if level >= pyramid.level_count() {
        return Err(format!(
            "level {level} lies outside the {} pyramid levels",
            pyramid.level_count()
        ));
    }
    let grid = BrickGrid::new(pyramid.level(level).extent());
    let total = grid.count();
    if total == 0 {
        return Err("the level holds no bricks".to_string());
    }
    let image = Arc::new(image);
    let mut runs = Vec::new();
    let logical = std::thread::available_parallelism().map_or(0, |count| count.get());
    let mut reference = None;
    for repeat in 0..config.repeats {
        for &workers in &config.reads {
            let outcome = burst(
                &image,
                level,
                &grid,
                config.bricks.min(total),
                config.seed,
                workers,
            )?;
            let checksum = outcome
                .samples
                .iter()
                .fold(0xcbf2_9ce4_8422_2325u64, |acc, sample| {
                    (acc ^ sample.checksum).wrapping_mul(0x100_0000_01b3)
                });
            let reference = reference.get_or_insert(checksum);
            let telemetry = outcome.executor.telemetry();
            let wall = outcome.wall.as_secs_f64();
            let latency: Vec<u64> = outcome
                .samples
                .iter()
                .map(|sample| sample.wait_ns + sample.read_ns + sample.pack_ns)
                .collect();
            let queue: Vec<u64> = outcome
                .samples
                .iter()
                .map(|sample| sample.wait_ns)
                .collect();
            let read: Vec<u64> = outcome
                .samples
                .iter()
                .map(|sample| sample.read_ns)
                .collect();
            let pack: Vec<u64> = outcome
                .samples
                .iter()
                .map(|sample| sample.pack_ns)
                .collect();
            let service_ns: u128 = outcome
                .samples
                .iter()
                .map(|sample| (sample.read_ns + sample.pack_ns) as u128)
                .sum();
            let saturated = service_ns as f64 / (wall * 1.0e9 * workers as f64).max(1.0);
            drop(outcome.executor);
            runs.push(Run {
                workers,
                repeat,
                bricks: outcome.samples.len(),
                wall_ms: wall * 1000.0,
                bytes: outcome.bytes,
                bricks_per_second: outcome.samples.len() as f64 / wall,
                megabytes_per_second: outcome.bytes as f64 / wall / (1024.0 * 1024.0),
                checksum,
                checksums_match: checksum == *reference,
                latency: quantiles(&latency),
                queue: quantiles(&queue),
                read: quantiles(&read),
                pack: quantiles(&pack),
                utilization: telemetry.utilization(),
                saturated,
                cache_hit_rate: outcome.hit_rate,
                decoded_bytes: outcome.decoded,
                amplification: outcome.amplification,
                plane_served: outcome.reuse.served(),
                plane_reused: outcome.reuse.hits,
                plane_built: outcome.reuse.built,
                plane_disk_bytes: outcome.reuse.disk_bytes,
                plane_computed_bytes: outcome.reuse.computed_bytes,
            });
        }
    }
    Ok(Report {
        dataset: config.dataset.display().to_string(),
        level,
        grid: grid.counts(),
        channels: pyramid.channel_count(),
        brick_bytes: runs
            .first()
            .map_or(0, |run| run.bytes / run.bricks.max(1) as u64),
        logical_cores: logical,
        open_ms,
        runs,
    })
}

struct Outcome {
    samples: Vec<Sample>,
    bytes: u64,
    wall: Duration,
    decoded: u64,
    amplification: f32,
    hit_rate: f32,
    reuse: grana_image::PlaneReuse,
    executor: Arc<Executor>,
}

fn burst(
    image: &Arc<Image>,
    level: usize,
    grid: &BrickGrid,
    count: usize,
    seed: u64,
    workers: usize,
) -> Result<Outcome, String> {
    grana_format::zarr::drain_decode();
    let meter = grana_store::Pool::Decode.meter();
    let hits_before = meter.hits();
    let misses_before = meter.misses();
    let executor = Arc::new(Executor::new(Role::Read, workers));
    let warps = Warps::new(
        (0..image.pyramid().channel_count())
            .map(|_| grana_warp::Warp::IDENTITY)
            .collect(),
    );
    let indices = order(grid.count(), seed);
    let decode_before = image.decode().map(|decode| {
        (
            decode.decoded_bytes(),
            decode.amplification(),
            decode.requested_bytes(),
        )
    });
    let reuse_before = image.plane_reuse();
    let samples = Arc::new(
        (0..count)
            .map(|_| std::sync::Mutex::new(None::<Sample>))
            .collect::<Vec<_>>(),
    );
    let done = Arc::new(AtomicUsize::new(0));
    let failed = Arc::new(std::sync::Mutex::new(None::<String>));
    let wall = Instant::now();
    for (index, &brick) in indices.iter().take(count).enumerate() {
        let coord = grid.coord(brick as usize);
        let slot = Arc::clone(&samples);
        let done = Arc::clone(&done);
        let failed = Arc::clone(&failed);
        let image = Arc::clone(image);
        let warps = warps.clone();
        let queued = Instant::now();
        executor
            .submit_with(Priority::Demand, move |cancel| {
                let started = Instant::now();
                let outcome = (|| {
                    let data = image.read_brick(0, level, coord, &warps)?;
                    let read_ns = started.elapsed().as_nanos() as u64;
                    let packing = Instant::now();
                    let _ = PackedBrick::of(&data, image.pyramid(), ChannelSet::ALL);
                    let pack_ns = packing.elapsed().as_nanos() as u64;
                    let checksum = data
                        .channels()
                        .iter()
                        .map(hash)
                        .fold(0xcbf2_9ce4_8422_2325u64, |acc, value| {
                            (acc ^ value).wrapping_mul(0x100_0000_01b3)
                        });
                    Ok::<_, grana_image::Error>((read_ns, pack_ns, data.bytes(), checksum))
                })();
                let wait_ns = started.saturating_duration_since(queued).as_nanos() as u64;
                match outcome {
                    Ok((read_ns, pack_ns, bytes, checksum)) if !cancel.cancelled() => {
                        *slot[index].lock().expect("the sample lock is held") = Some(Sample {
                            wait_ns,
                            read_ns,
                            pack_ns,
                            bytes,
                            checksum,
                        });
                    }
                    Ok(_) => {}
                    Err(error) => {
                        let mut held = failed.lock().expect("the failure lock is held");
                        if held.is_none() {
                            *held = Some(format!("brick {coord:?}: {error}"));
                        }
                    }
                }
                done.fetch_add(1, Ordering::Relaxed);
            })
            .map_err(|fault| fault.to_string())?;
    }
    let deadline = Instant::now() + Duration::from_secs(3600);
    while done.load(Ordering::Relaxed) < count {
        if Instant::now() > deadline {
            return Err("the brick burst never finished".to_string());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let wall = wall.elapsed();
    if let Some(failure) = failed.lock().expect("the failure lock is held").clone() {
        return Err(failure);
    }
    let mut collected = Vec::with_capacity(count);
    for slot in samples.iter() {
        if let Some(sample) = slot.lock().expect("the sample lock is held").take() {
            collected.push(sample);
        }
    }
    let bytes = collected.iter().map(|sample| sample.bytes).sum();
    let (decoded, amplification) = match (decode_before, image.decode()) {
        (Some((before_bytes, _, before_requested)), Some(after)) => {
            let gained = after.decoded_bytes().saturating_sub(before_bytes);
            let asked = after.requested_bytes().saturating_sub(before_requested);
            (
                gained,
                if asked > 0 {
                    gained as f32 / asked as f32
                } else {
                    0.0
                },
            )
        }
        _ => (0, 0.0),
    };
    let hits = meter.hits().saturating_sub(hits_before);
    let misses = meter.misses().saturating_sub(misses_before);
    let hit_rate = if hits + misses == 0 {
        0.0
    } else {
        hits as f32 / (hits + misses) as f32
    };
    Ok(Outcome {
        samples: collected,
        bytes,
        wall,
        decoded,
        amplification,
        hit_rate,
        reuse: image.plane_reuse().delta(reuse_before),
        executor,
    })
}
