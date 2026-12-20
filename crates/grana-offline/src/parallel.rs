use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use grana_gpu::Headless;
use grana_i18n::Fault;
use grana_sync::Cancel;
use grana_video::Timing;

use crate::checkpoint::{self, ChunkRecord, Chunks, FrameFile, hex};
use crate::export::Footprint;
use crate::offline::{Offline, Outcome};
use crate::plan::{Destination, Plan, Pose};
use crate::task::{Bricks, Surfaces, Task};

const MAX_WORKERS: usize = 8;
const MAX_ATTEMPTS: u32 = 3;

#[derive(Clone)]
pub struct ChunkReport {
    pub index: usize,
    pub first: usize,
    pub frames: usize,
    pub elapsed_ms: f64,
    pub peak_gpu_bytes: u64,
    pub budget_bytes: u64,
    pub attempts: u32,
    pub complete: bool,
    pub resumed: bool,
    pub detail: Option<String>,
}

pub enum ChunkEvent {
    Started {
        index: usize,
        first: usize,
        frames: usize,
        budget_bytes: u64,
    },
    Retry {
        index: usize,
        attempt: u32,
        detail: String,
        freed_bytes: u64,
    },
    Finished {
        report: ChunkReport,
    },
}

pub enum Update {
    Progress { frame: u32, total: u32 },
    Chunk(ChunkEvent),
}

pub struct ParallelOutcome {
    pub outcome: Outcome,
    pub chunks: Vec<ChunkReport>,
    pub peak_gpu_bytes: u64,
    pub budget_bytes: u64,
    pub resumed: u32,
    pub timing: Timing,
    pub workers: usize,
}

pub fn parallel_workers(
    plan: &Plan,
    pyramid: &grana_volume::Pyramid,
    budget: u64,
    memory: Option<u64>,
    jobs: Option<usize>,
) -> usize {
    if !matches!(
        plan.destination(),
        Destination::Movie { .. } | Destination::Sequence { .. }
    ) {
        return 1;
    }
    let frames = plan.frame_count();
    if frames < 2 {
        return 1;
    }
    let jobs_cap = jobs.unwrap_or(usize::MAX).max(1);
    if jobs_cap == 1 {
        return 1;
    }
    let Ok(headless) = Headless::shared() else {
        return 1;
    };
    let Ok(footprint) = Footprint::of(&headless.device, headless.format(), plan.output_size())
    else {
        return 1;
    };
    let minimum = footprint
        .bytes()
        .saturating_add(pyramid.brick_bytes().max(1).saturating_mul(2));
    if budget <= minimum {
        return 1;
    }
    let available = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1);
    let cap = available.min(MAX_WORKERS).min(frames).min(jobs_cap);
    let size = plan.output_size();
    let frame_bytes = u64::from(size[0])
        .saturating_mul(u64::from(size[1]))
        .saturating_mul(4);
    let per_worker = footprint
        .bytes()
        .saturating_add(pyramid.brick_bytes().max(1).saturating_mul(2))
        .saturating_add(frame_bytes.saturating_mul(4))
        .max(64 << 20);
    let memory_cap = memory.map_or(usize::MAX, |bytes| (bytes / per_worker).max(1) as usize);
    ((budget / minimum) as usize)
        .clamp(1, cap.max(1))
        .min(memory_cap)
        .max(1)
}

struct Base {
    plan: Plan,
    scene: grana_scene::Scene,
    bricks: Arc<dyn Bricks>,
    surfaces: Arc<dyn Surfaces>,
    language: grana_i18n::Language,
    memory: Option<u64>,
}

enum ChunkKind {
    Sequence { stem: String },
    Frames { stem: String },
}

struct Job {
    index: usize,
    first: usize,
    poses: Vec<Pose>,
    temp: PathBuf,
    kind: ChunkKind,
}

enum Message {
    Started {
        index: usize,
        first: usize,
        frames: usize,
        budget_bytes: u64,
    },
    Retry {
        index: usize,
        attempt: u32,
        detail: String,
        freed_bytes: u64,
    },
    Finished {
        report: ChunkReport,
        timing: Timing,
        progress_frames: usize,
    },
}

pub fn run(
    task: Task,
    budget: u64,
    cancel: &Cancel,
    notify: &mut dyn FnMut(Update),
) -> ParallelOutcome {
    let workers = parallel_workers(
        &task.plan,
        task.scene.dataset.pyramid(),
        budget,
        task.memory,
        task.jobs,
    )
    .max(1);
    let total = task.plan.frame_count();
    let fingerprint = task.plan.fingerprint();
    let size = task.plan.output_size();
    let transparent = task.plan.transparent();
    let fps = task.plan.fps();
    let destination = task.plan.destination();
    let sequence = matches!(destination, Destination::Sequence { .. });
    if !sequence && !matches!(destination, Destination::Movie { .. }) {
        let mut offline = match Offline::headless_with_budget(budget) {
            Ok(offline) => offline,
            Err(detail) => {
                return ParallelOutcome {
                    outcome: Outcome::Failed { detail },
                    chunks: Vec::new(),
                    peak_gpu_bytes: 0,
                    budget_bytes: budget,
                    resumed: 0,
                    timing: Timing::default(),
                    workers: 1,
                };
            }
        };
        let outcome = offline.run(task, cancel, &mut |frame, total| {
            notify(Update::Progress { frame, total });
        });
        return ParallelOutcome {
            outcome,
            chunks: Vec::new(),
            peak_gpu_bytes: offline.peak_gpu_bytes(),
            budget_bytes: budget,
            resumed: offline.resumed(),
            timing: offline.timing(),
            workers: 1,
        };
    }
    enum Final {
        Sequence(grana_video::Sequence),
        Movie(grana_video::MovieFrames),
    }
    let metadata = crate::export::movie_metadata(&task.plan, &task.scene);
    let (mut sink, start, resumed) = match task.plan.destination() {
        Destination::Sequence { directory, stem } => {
            let started = match grana_video::Sequence::start(
                directory,
                stem,
                total as u32,
                &fingerprint,
                task.plan.resume(),
            ) {
                Ok(started) => started,
                Err(error) => {
                    return ParallelOutcome {
                        outcome: Outcome::Failed {
                            detail: Fault::external(error.to_string()),
                        },
                        chunks: Vec::new(),
                        peak_gpu_bytes: 0,
                        budget_bytes: budget,
                        resumed: 0,
                        timing: Timing::default(),
                        workers,
                    };
                }
            };
            let start = started.start as usize;
            if start == total {
                let _ = std::fs::remove_dir_all(chunk_directory(directory));
                return match started.sequence.finish() {
                    Ok(path) => ParallelOutcome {
                        outcome: Outcome::Complete { path },
                        chunks: Vec::new(),
                        peak_gpu_bytes: 0,
                        budget_bytes: budget,
                        resumed: started.resumed,
                        timing: Timing::default(),
                        workers,
                    },
                    Err(error) => ParallelOutcome {
                        outcome: Outcome::Failed {
                            detail: Fault::external(error.to_string()),
                        },
                        chunks: Vec::new(),
                        peak_gpu_bytes: 0,
                        budget_bytes: budget,
                        resumed: started.resumed,
                        timing: Timing::default(),
                        workers,
                    },
                };
            }
            (Final::Sequence(started.sequence), start, started.resumed)
        }
        Destination::Movie { path } => {
            let started = match grana_video::MovieFrames::start(grana_video::MovieSpec {
                path,
                size,
                fps,
                transparent,
                frames: total as u32,
                fingerprint: &fingerprint,
                metadata: metadata.as_ref(),
                resume: task.plan.resume(),
            }) {
                Ok(started) => started,
                Err(error) => {
                    return ParallelOutcome {
                        outcome: Outcome::Failed {
                            detail: Fault::external(error.to_string()),
                        },
                        chunks: Vec::new(),
                        peak_gpu_bytes: 0,
                        budget_bytes: budget,
                        resumed: 0,
                        timing: Timing::default(),
                        workers,
                    };
                }
            };
            let start = started.start as usize;
            if start == total {
                let _ = std::fs::remove_dir_all(chunk_directory(path));
                return match started.frames.finish() {
                    Ok((path, timing)) => ParallelOutcome {
                        outcome: Outcome::Complete { path },
                        chunks: Vec::new(),
                        peak_gpu_bytes: 0,
                        budget_bytes: budget,
                        resumed: started.resumed,
                        timing,
                        workers,
                    },
                    Err(error) => ParallelOutcome {
                        outcome: Outcome::Failed {
                            detail: Fault::external(error.to_string()),
                        },
                        chunks: Vec::new(),
                        peak_gpu_bytes: 0,
                        budget_bytes: budget,
                        resumed: started.resumed,
                        timing: Timing::default(),
                        workers,
                    },
                };
            }
            (Final::Movie(started.frames), start, started.resumed)
        }
        _ => unreachable!("the parallel scheduler handles movies and sequences"),
    };
    let remaining = total - start;
    let workers = workers.min(remaining).max(1);
    let chunk_budget = budget / workers as u64;
    let base = Arc::new(Base {
        plan: task.plan,
        scene: task.scene,
        bricks: task.bricks,
        surfaces: task.surfaces,
        language: task.language,
        memory: task.memory,
    });
    let kind = match base.plan.destination() {
        Destination::Sequence { stem, .. } => ChunkKind::Sequence { stem: stem.clone() },
        Destination::Movie { .. } => ChunkKind::Frames {
            stem: "frame".to_string(),
        },
        _ => unreachable!("the parallel scheduler handles movies and sequences"),
    };
    let times = base
        .plan
        .poses()
        .iter()
        .map(|pose| pose.time)
        .collect::<Vec<_>>();
    let chunk_directory = match base.plan.destination() {
        Destination::Sequence { directory, .. } => chunk_directory(directory),
        Destination::Movie { path } => chunk_directory(path),
        _ => unreachable!("the parallel scheduler handles movies and sequences"),
    };
    let mut checkpoint = match Chunks::open(
        chunk_directory,
        &fingerprint,
        total,
        base.plan.resume(),
        &times,
    ) {
        Ok(checkpoint) => checkpoint,
        Err(detail) => {
            return ParallelOutcome {
                outcome: Outcome::Failed {
                    detail: Fault::external(detail),
                },
                chunks: Vec::new(),
                peak_gpu_bytes: 0,
                budget_bytes: budget,
                resumed,
                timing: Timing::default(),
                workers,
            };
        }
    };
    let layout = checkpoint::layout(total);
    let mut jobs = Vec::new();
    let mut reports: Vec<Option<ChunkReport>> = (0..layout.len()).map(|_| None).collect();
    let mut completed_frames = 0usize;
    let mut resumed = resumed;
    for (index, (from, to)) in layout.iter().copied().enumerate() {
        if to <= start {
            continue;
        }
        if checkpoint.completed(index).is_some() {
            let reused = to - start.max(from);
            completed_frames += reused;
            resumed = resumed.saturating_add(reused as u32);
            let report = ChunkReport {
                index,
                first: from,
                frames: to - from,
                elapsed_ms: 0.0,
                peak_gpu_bytes: 0,
                budget_bytes: chunk_budget,
                attempts: 0,
                complete: true,
                resumed: true,
                detail: None,
            };
            notify(Update::Chunk(ChunkEvent::Finished {
                report: report.clone(),
            }));
            reports[index] = Some(report);
            notify(Update::Progress {
                frame: (start + completed_frames) as u32,
                total: total as u32,
            });
            continue;
        }
        let poses = base.plan.poses()[from..to].to_vec();
        let temp = checkpoint.chunk_dir(index);
        let kind = match &kind {
            ChunkKind::Sequence { stem } => ChunkKind::Sequence { stem: stem.clone() },
            ChunkKind::Frames { stem } => ChunkKind::Frames { stem: stem.clone() },
        };
        jobs.push(Job {
            index,
            first: from,
            poses,
            temp,
            kind,
        });
    }
    let queue = Mutex::new(jobs.iter().map(|job| job.index).collect::<VecDeque<_>>());
    let (sender, receiver) = channel::<Message>();
    let mut total_timing = Timing::default();
    let mut peak_gpu_bytes = 0u64;
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let base = Arc::clone(&base);
            let sender = sender.clone();
            let queue = &queue;
            let jobs = &jobs;
            let cancel = cancel.clone();
            scope.spawn(move || {
                worker(&base, jobs, queue, chunk_budget, &cancel, &sender);
            });
        }
        drop(sender);
        while let Ok(message) = receiver.recv() {
            match message {
                Message::Started {
                    index,
                    first,
                    frames,
                    budget_bytes,
                } => notify(Update::Chunk(ChunkEvent::Started {
                    index,
                    first,
                    frames,
                    budget_bytes,
                })),
                Message::Retry {
                    index,
                    attempt,
                    detail,
                    freed_bytes,
                } => {
                    grana_metric::retry();
                    notify(Update::Chunk(ChunkEvent::Retry {
                        index,
                        attempt,
                        detail,
                        freed_bytes,
                    }));
                }
                Message::Finished {
                    mut report,
                    timing,
                    mut progress_frames,
                } => {
                    if report.complete && !report.resumed {
                        let recorded = jobs
                            .iter()
                            .find(|job| job.index == report.index)
                            .ok_or_else(|| format!("chunk {} has no job", report.index))
                            .and_then(collect_record)
                            .and_then(|record| checkpoint.record(record));
                        if let Err(detail) = recorded {
                            report.complete = false;
                            report.detail = Some(detail);
                            progress_frames = 0;
                        }
                    }
                    completed_frames += progress_frames;
                    total_timing.add(timing);
                    peak_gpu_bytes = peak_gpu_bytes.max(report.peak_gpu_bytes);
                    grana_metric::observe_gpu(peak_gpu_bytes);
                    let index = report.index;
                    notify(Update::Chunk(ChunkEvent::Finished {
                        report: ChunkReport {
                            index: report.index,
                            first: report.first,
                            frames: report.frames,
                            elapsed_ms: report.elapsed_ms,
                            peak_gpu_bytes: report.peak_gpu_bytes,
                            budget_bytes: report.budget_bytes,
                            attempts: report.attempts,
                            complete: report.complete,
                            resumed: report.resumed,
                            detail: report.detail.clone(),
                        },
                    }));
                    reports[index] = Some(report);
                    notify(Update::Progress {
                        frame: (start + completed_frames) as u32,
                        total: total as u32,
                    });
                }
            }
        }
    });
    if cancel.cancelled() {
        return ParallelOutcome {
            outcome: Outcome::Cancelled,
            chunks: reports.into_iter().flatten().collect(),
            peak_gpu_bytes,
            budget_bytes: budget,
            resumed,
            timing: total_timing,
            workers,
        };
    }
    let mut failure: Option<String> = None;
    let mut written = start;
    for (index, (_from, to)) in layout.iter().copied().enumerate() {
        if to <= start {
            continue;
        }
        let Some(report) = reports[index].as_ref() else {
            failure = Some(format!("chunk {index} never reported"));
            break;
        };
        if !report.complete {
            failure = Some(
                report
                    .detail
                    .clone()
                    .unwrap_or_else(|| format!("chunk {index} failed")),
            );
            break;
        }
        let Some(record) = checkpoint.completed(index) else {
            failure = Some(format!("chunk {index} has no checkpoint record"));
            break;
        };
        let directory = checkpoint.chunk_dir(index);
        for (offset, file) in record.files.iter().enumerate() {
            let global = record.first + offset;
            if global < start {
                continue;
            }
            let pose = &base.plan.poses()[global];
            assert_eq!(pose.time, file.time, "a chunk frame keeps its time");
            let path = directory.join(&file.file);
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    failure = Some(format!("failed to read {}: {error}", path.display()));
                    break;
                }
            };
            let pushed = match &mut sink {
                Final::Sequence(sequence) => sequence.push(pose.time, &bytes),
                Final::Movie(frames) => frames.push_png(pose.time, &bytes),
            };
            if let Err(error) = pushed {
                failure = Some(error.to_string());
                break;
            }
            written += 1;
            notify(Update::Progress {
                frame: written as u32,
                total: total as u32,
            });
        }
        if failure.is_some() {
            break;
        }
    }
    let outcome = match failure {
        Some(detail) => Outcome::Failed {
            detail: Fault::external(detail),
        },
        None => match sink {
            Final::Sequence(sequence) => match sequence.finish() {
                Ok(path) => Outcome::Complete { path },
                Err(error) => Outcome::Failed {
                    detail: Fault::external(error.to_string()),
                },
            },
            Final::Movie(frames) => match frames.finish() {
                Ok((path, timing)) => {
                    total_timing.add(timing);
                    Outcome::Complete { path }
                }
                Err(error) => Outcome::Failed {
                    detail: Fault::external(error.to_string()),
                },
            },
        },
    };
    if matches!(outcome, Outcome::Complete { .. })
        && let Err(detail) = checkpoint.cleanup()
    {
        grana_log::alert!("{detail}");
    }
    ParallelOutcome {
        outcome,
        chunks: reports.into_iter().flatten().collect(),
        peak_gpu_bytes,
        budget_bytes: budget,
        resumed,
        timing: total_timing,
        workers,
    }
}

fn worker(
    base: &Base,
    jobs: &[Job],
    queue: &Mutex<VecDeque<usize>>,
    chunk_budget: u64,
    cancel: &Cancel,
    sender: &Sender<Message>,
) {
    loop {
        if cancel.cancelled() {
            break;
        }
        let next = {
            let mut held = queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            held.pop_front()
        };
        let Some(index) = next else {
            break;
        };
        let Some(job) = jobs.iter().find(|job| job.index == index) else {
            continue;
        };
        let mut attempts = 0u32;
        let mut elapsed_ms = 0.0f64;
        let mut peak = 0u64;
        let mut timing = Timing::default();
        loop {
            attempts += 1;
            if attempts == 1 {
                let _ = sender.send(Message::Started {
                    index,
                    first: job.first,
                    frames: job.poses.len(),
                    budget_bytes: chunk_budget,
                });
            }
            if cancel.cancelled() {
                let report = ChunkReport {
                    index,
                    first: job.first,
                    frames: job.poses.len(),
                    elapsed_ms,
                    peak_gpu_bytes: peak,
                    budget_bytes: chunk_budget,
                    attempts,
                    complete: false,
                    resumed: false,
                    detail: Some("cancelled".to_string()),
                };
                let _ = sender.send(Message::Finished {
                    report,
                    timing,
                    progress_frames: 0,
                });
                return;
            }
            let started = Instant::now();
            let attempt_budget = (chunk_budget >> (attempts.saturating_sub(1)).min(4)).max(1);
            let result = run_chunk(base, job, attempt_budget, base.memory, cancel);
            let spent = started.elapsed().as_secs_f64() * 1.0e3;
            elapsed_ms += spent;
            match result {
                Ok((outcome, chunk_peak, chunk_timing)) => {
                    peak = peak.max(chunk_peak);
                    timing.add(chunk_timing);
                    match outcome {
                        Outcome::Complete { .. } => {
                            let report = ChunkReport {
                                index,
                                first: job.first,
                                frames: job.poses.len(),
                                elapsed_ms,
                                peak_gpu_bytes: peak,
                                budget_bytes: attempt_budget,
                                attempts,
                                complete: true,
                                resumed: false,
                                detail: None,
                            };
                            let _ = sender.send(Message::Finished {
                                report,
                                timing,
                                progress_frames: job.poses.len(),
                            });
                            break;
                        }
                        Outcome::Failed { detail } => {
                            let detail = detail.to_string();
                            let _ = std::fs::remove_dir_all(&job.temp);
                            if attempts < MAX_ATTEMPTS && !cancel.cancelled() {
                                let freed = evict_decode_cache();
                                let _ = sender.send(Message::Retry {
                                    index,
                                    attempt: attempts + 1,
                                    detail: detail.clone(),
                                    freed_bytes: freed,
                                });
                                continue;
                            }
                            let report = ChunkReport {
                                index,
                                first: job.first,
                                frames: job.poses.len(),
                                elapsed_ms,
                                peak_gpu_bytes: peak,
                                budget_bytes: attempt_budget,
                                attempts,
                                complete: false,
                                resumed: false,
                                detail: Some(detail),
                            };
                            let _ = sender.send(Message::Finished {
                                report,
                                timing,
                                progress_frames: 0,
                            });
                            break;
                        }
                        Outcome::Cancelled => {
                            let _ = std::fs::remove_dir_all(&job.temp);
                            let report = ChunkReport {
                                index,
                                first: job.first,
                                frames: job.poses.len(),
                                elapsed_ms,
                                peak_gpu_bytes: peak,
                                budget_bytes: attempt_budget,
                                attempts,
                                complete: false,
                                resumed: false,
                                detail: Some("cancelled".to_string()),
                            };
                            let _ = sender.send(Message::Finished {
                                report,
                                timing,
                                progress_frames: 0,
                            });
                            return;
                        }
                        Outcome::Picture { .. } => unreachable!("a chunk renders no bare picture"),
                    }
                }
                Err(detail) => {
                    let _ = std::fs::remove_dir_all(&job.temp);
                    if attempts < MAX_ATTEMPTS && !cancel.cancelled() {
                        let freed = evict_decode_cache();
                        let _ = sender.send(Message::Retry {
                            index,
                            attempt: attempts + 1,
                            detail: detail.clone(),
                            freed_bytes: freed,
                        });
                        continue;
                    }
                    let report = ChunkReport {
                        index,
                        first: job.first,
                        frames: job.poses.len(),
                        elapsed_ms,
                        peak_gpu_bytes: peak,
                        budget_bytes: attempt_budget,
                        attempts,
                        complete: false,
                        resumed: false,
                        detail: Some(detail),
                    };
                    let _ = sender.send(Message::Finished {
                        report,
                        timing,
                        progress_frames: 0,
                    });
                    break;
                }
            }
        }
    }
}

fn run_chunk(
    base: &Base,
    job: &Job,
    chunk_budget: u64,
    memory_budget: Option<u64>,
    cancel: &Cancel,
) -> Result<(Outcome, u64, Timing), String> {
    let destination = match &job.kind {
        ChunkKind::Sequence { stem } => Destination::Sequence {
            directory: job.temp.clone(),
            stem: stem.clone(),
        },
        ChunkKind::Frames { stem } => Destination::Frames {
            directory: job.temp.clone(),
            stem: stem.clone(),
        },
    };
    let plan = base.plan.chunk(
        destination,
        job.poses.clone(),
        &format!("chunk-{}", job.index),
    );
    let mut offline =
        Offline::headless_with_budget(chunk_budget).map_err(|fault| fault.to_string())?;
    let task = Task {
        plan,
        scene: base.scene.snapshot().into_scene(),
        bricks: Arc::clone(&base.bricks),
        surfaces: Arc::clone(&base.surfaces),
        language: base.language,
        budget: Some(chunk_budget),
        memory: memory_budget,
        jobs: None,
    };
    let outcome = offline.run(task, cancel, &mut |_, _| {});
    Ok((outcome, offline.peak_gpu_bytes(), offline.timing()))
}

fn evict_decode_cache() -> u64 {
    let freed = grana_format::zarr::clear_decode_cache();
    if freed > 0 {
        grana_metric::observe_evicted(freed);
    }
    freed
}

fn chunk_directory(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_string());
    path.with_file_name(format!(".{name}.chunks"))
}

fn collect_record(job: &Job) -> Result<ChunkRecord, String> {
    let files = chunk_frames(&job.temp)?;
    if files.len() != job.poses.len() {
        return Err(format!(
            "chunk {} wrote {} frames instead of {}",
            job.index,
            files.len(),
            job.poses.len()
        ));
    }
    let mut records = Vec::with_capacity(files.len());
    for (pose, path) in job.poses.iter().zip(files.iter()) {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("the chunk frame {} has no name", path.display()))?
            .to_string();
        let metadata = std::fs::metadata(path)
            .map_err(|error| format!("failed to inspect {}: {error}", path.display()))?;
        let digest = grana_file::sha256(path)
            .map_err(|error| format!("failed to digest {}: {error}", path.display()))?;
        records.push(FrameFile {
            time: pose.time,
            file: name,
            bytes: metadata.len(),
            sha256: hex(&digest),
        });
    }
    Ok(ChunkRecord {
        index: job.index,
        first: job.first,
        frames: job.poses.len(),
        files: records,
    })
}

fn chunk_frames(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(directory)
        .map_err(|error| format!("failed to read {}: {error}", directory.display()))?;
    let mut files = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("failed to read {}: {error}", directory.display()))?;
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) == Some("png") {
            files.push(path);
        }
    }
    files.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    Ok(files)
}
