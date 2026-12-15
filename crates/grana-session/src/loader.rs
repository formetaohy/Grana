use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering as AtomicOrdering};

use grana_sync::RwLock;

use grana_exec::{Cancel, Executor, Job, Pipe, Poll, Priority, Role, Sender, Submission};
use grana_image::{Format, Image, Plate, Series, Source};
use grana_pipeline::Channels;
use grana_scene::Drifts;
use grana_volume::{BrickRequest, CHANNEL_LIMIT, Fingerprint, PackedBrick, Pyramid, Reel};

fn poisoned(_: grana_sync::Poisoned) -> grana_i18n::Fault {
    grana_i18n::Fault::InternalFault {
        subject: "the dataset loader".to_string(),
        detail: "a lock was poisoned by a panicked holder".to_string(),
    }
}

const INBOX: usize = 1024;

pub struct Opened {
    pub name: String,
    pub pyramid: Pyramid,
    pub format: Option<Format>,
    pub series: Vec<Series>,
    pub selected: usize,
    pub fingerprint: Option<Fingerprint>,
    pub remote: bool,
    pub labels: Vec<String>,
    pub labels_error: Option<grana_i18n::Fault>,
    pub tables: grana_image::Tables,
    pub tables_error: Option<grana_i18n::Fault>,
    pub plate: Option<Plate>,
    pub field: usize,
    pub imports: grana_format::ims::Imported,
    pub imports_error: Option<grana_i18n::Fault>,
    pub transfer: Option<Arc<grana_image::Transfer>>,
}

pub enum Event {
    Opened(Box<Opened>),
    FingerprintReady(Fingerprint),
    FingerprintFailed(grana_i18n::Fault),
    Brick {
        generation: u64,
        request: BrickRequest,
        bytes: u64,
        data: PackedBrick,
    },
    ReadFailed {
        generation: u64,
        request: BrickRequest,
        detail: String,
        retryable: bool,
    },
    Failed(grana_i18n::Fault),
}

pub enum Accepted {
    Sent(Cancel),
    Full,
}

pub struct Loader {
    events: Pipe<Event>,
    sender: Sender<Event>,
    reader: &'static Executor,
    shared: Arc<Shared>,
    source: Source,
}

struct Shared {
    time: AtomicU32,
    frames: AtomicU32,
    drifts: RwLock<Drifts>,
    channels: RwLock<Option<Arc<Channels>>>,
    building: RwLock<Option<Job>>,
    generation: AtomicU64,
    closed: AtomicBool,
}

impl Shared {
    fn reel(&self) -> Option<Reel> {
        let frames = self.frames.load(AtomicOrdering::Relaxed);
        (frames > 0).then(|| Reel::new(frames, self.time.load(AtomicOrdering::Relaxed)))
    }

    fn live(&self, time: u32) -> bool {
        self.reel().is_none_or(|reel| reel.live(time))
    }
}

fn superseded(shared: &Shared, generation: u64, time: u32, cancel: &Cancel) -> bool {
    shared.closed.load(AtomicOrdering::Relaxed)
        || cancel.cancelled()
        || shared.generation.load(AtomicOrdering::Relaxed) != generation
        || !shared.live(time)
}

struct Loss {
    generation: u64,
    request: BrickRequest,
    events: Sender<Event>,
    disarmed: AtomicBool,
}

impl Loss {
    fn disarm(&self) {
        self.disarmed.store(true, AtomicOrdering::Relaxed);
    }
}

impl Drop for Loss {
    fn drop(&mut self) {
        if self.disarmed.load(AtomicOrdering::Relaxed) {
            return;
        }
        if !self.events.offer(Event::ReadFailed {
            generation: self.generation,
            request: self.request,
            detail: "the brick read task was lost".to_string(),
            retryable: true,
        }) {
            grana_log::alert!(
                "the brick read task for level {} at {:?} was lost and its report could not be queued",
                self.request.level,
                self.request.coord
            );
        }
    }
}

impl Loader {
    pub fn file(path: PathBuf) -> Self {
        Self::file_series(path, 0)
    }

    pub fn file_series(path: PathBuf, series: usize) -> Self {
        Self::open(Source::file_series(path, series))
    }

    pub fn remote(url: String) -> Self {
        Self::open(Source::remote(url))
    }

    pub fn remote_series(url: String, series: usize) -> Self {
        Self::open(Source::remote_series(url, series))
    }

    fn open(source: Source) -> Self {
        let remote = source.is_remote();
        let (sender, events) = Pipe::new(INBOX);
        let shared = Arc::new(Shared {
            time: AtomicU32::new(0),
            frames: AtomicU32::new(0),
            drifts: RwLock::new(Drifts::new()),
            channels: RwLock::new(None),
            building: RwLock::new(None),
            generation: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        });
        let reader = Executor::lane(Role::Read);
        let opening = source.clone();
        let opening_sender = sender.clone();
        let opening_failed = sender.clone();
        let opening_shared = Arc::clone(&shared);
        if let Err(fault) = reader.submit_with(Priority::Immediate, move |cancel| {
            let opened = grana_exec::contain(|| {
                open(
                    opening,
                    remote,
                    &opening_shared,
                    cancel,
                    &opening_sender,
                    reader,
                )
            });
            if let Err(fault) = opened {
                opening_sender.send_until(
                    Event::Failed(grana_i18n::Fault::external(
                        fault.describe("opening the dataset").to_string(),
                    )),
                    || cancel.cancelled(),
                );
            }
        }) {
            opening_failed.send(Event::Failed(fault));
        }
        Self {
            events,
            sender,
            reader,
            shared,
            source,
        }
    }

    pub fn poll(&self) -> Option<Event> {
        match self.events.poll() {
            Poll::Event(event) => Some(event),
            Poll::Empty | Poll::Closed => None,
        }
    }

    pub fn generation(&self) -> u64 {
        self.shared.generation.load(AtomicOrdering::Relaxed)
    }

    pub fn invalidate(&self) {
        self.shared.generation.fetch_add(1, AtomicOrdering::Relaxed);
    }

    pub fn submit(&self, priority: Priority, request: BrickRequest) -> Accepted {
        let generation = self.generation();
        let shared = Arc::clone(&self.shared);
        let events = self.sender.clone();
        let loss = Arc::new(Loss {
            generation,
            request,
            events: self.sender.clone(),
            disarmed: AtomicBool::new(false),
        });
        let guarded = Arc::clone(&loss);
        let submission = self.reader.try_submit(priority, move |cancel| {
            let outcome = grana_exec::contain(|| {
                read(request, generation, &shared, cancel, &events);
            });
            if let Err(fault) = outcome {
                events.send_until(
                    Event::ReadFailed {
                        generation,
                        request,
                        detail: fault.describe("reading a brick").to_string(),
                        retryable: false,
                    },
                    || cancel.cancelled(),
                );
            }
            guarded.disarm();
        });
        match submission {
            Ok(Submission::Sent(job)) => Accepted::Sent(job.token()),
            Ok(Submission::Full) => {
                loss.disarm();
                Accepted::Full
            }
            Err(fault) => {
                loss.disarm();
                if !self.sender.offer(Event::Failed(fault)) {
                    grana_log::alert!("the loader could not report a submission failure");
                }
                Accepted::Full
            }
        }
    }

    pub fn set_time(&self, time: u32) {
        self.shared.time.store(time, AtomicOrdering::Relaxed);
        let Some(channels) = self.channels() else {
            return;
        };
        materialize_scan(
            channels.image_shared(),
            Arc::clone(&self.shared),
            self.reader,
        );
    }

    pub fn set_drifts(&self, drifts: Drifts) -> Result<(), grana_i18n::Fault> {
        *self.shared.drifts.write().map_err(poisoned)? = drifts;
        Ok(())
    }

    pub fn drifts(&self) -> Result<Drifts, grana_i18n::Fault> {
        Ok(self.shared.drifts.read().map_err(poisoned)?.clone())
    }

    pub fn source(&self) -> Source {
        self.source.clone()
    }

    pub(crate) fn set_channels(&self, channels: Channels) {
        let frames = channels.pyramid().frame_count();
        *self.shared.channels.write_or_reset(|channels| {
            *channels = None;
            grana_log::alert!("{}", poisoned(grana_sync::Poisoned));
        }) = Some(Arc::new(channels));
        self.shared.frames.store(frames, AtomicOrdering::Relaxed);
    }

    pub fn channels(&self) -> Option<Arc<Channels>> {
        self.shared
            .channels
            .read_or_reset(|channels| {
                *channels = None;
                grana_log::alert!("{}", poisoned(grana_sync::Poisoned));
            })
            .clone()
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.shared.closed.store(true, AtomicOrdering::Relaxed);
    }
}

fn open(
    source: Source,
    remote: bool,
    shared: &Arc<Shared>,
    cancel: &Cancel,
    sender: &Sender<Event>,
    lane: &'static Executor,
) {
    let stopped = || shared.closed.load(AtomicOrdering::Relaxed) || cancel.cancelled();
    let fail = |detail: grana_i18n::Fault| {
        sender.send_until(Event::Failed(detail), stopped);
    };
    let plate = match grana_image::plate(&source) {
        Ok(plate) => plate,
        Err(detail) => return fail(grana_i18n::Fault::external(detail.to_string())),
    };
    let source = match grana_image::resolve_series(&source) {
        Ok(source) => source,
        Err(detail) => return fail(grana_i18n::Fault::external(detail.to_string())),
    };
    let field = plate.as_ref().map_or(0, |plate| {
        source
            .group()
            .and_then(|group| {
                plate
                    .fields()
                    .iter()
                    .position(|field| field.path() == group)
            })
            .unwrap_or(0)
    });
    let reader = match Image::open(&source) {
        Ok(reader) => reader,
        Err(detail) => return fail(grana_i18n::Fault::external(detail.to_string())),
    };
    let count = reader.pyramid().channel_count();
    if count > CHANNEL_LIMIT {
        return fail(grana_i18n::Fault::DatasetChannels {
            count,
            limit: CHANNEL_LIMIT,
        });
    }
    let format = reader.format().expect("a file image declares its format");
    let (labels, labels_error) = match reader.labels() {
        Ok(labels) => (labels.names().map(str::to_string).collect(), None),
        Err(detail) => (
            Vec::new(),
            Some(grana_i18n::Fault::external(detail.to_string())),
        ),
    };
    let (tables, tables_error) = match reader.tables() {
        Ok(tables) => {
            let missed = tables.missed().to_vec();
            let unsupported = tables.unsupported().to_vec();
            let fault = match (missed.is_empty(), unsupported.is_empty()) {
                (true, true) => None,
                (false, true) => Some(grana_i18n::Fault::external(format!(
                    "the remote store cannot list {} table entries, which were left unread",
                    missed.join(", ")
                ))),
                (true, false) => Some(grana_i18n::Fault::external(format!(
                    "the store holds {} elements, which are not decoded",
                    unsupported.join(", ")
                ))),
                (false, false) => Some(grana_i18n::Fault::external(format!(
                    "the remote store cannot list {} table entries, which were left unread; the store holds {} elements, which are not decoded",
                    missed.join(", "),
                    unsupported.join(", ")
                ))),
            };
            (tables, fault)
        }
        Err(detail) => (
            grana_image::Tables::empty(),
            Some(grana_i18n::Fault::external(detail.to_string())),
        ),
    };
    let (imports, imports_error) = match (reader.format(), source.path()) {
        (Some(Format::Ims), Some(path)) => match grana_format::ims::imported(path) {
            Ok(imported) => (imported, None),
            Err(detail) => (
                grana_format::ims::Imported::default(),
                Some(grana_i18n::Fault::ImportsObjects {
                    path: path.display().to_string(),
                    detail: detail.to_string(),
                }),
            ),
        },
        _ => (grana_format::ims::Imported::default(), None),
    };
    let opened = Event::Opened(Box::new(Opened {
        name: reader.name().to_string(),
        pyramid: reader.pyramid().clone(),
        format: Some(format),
        series: reader.series().to_vec(),
        selected: reader.selected(),
        fingerprint: None,
        remote,
        labels,
        labels_error,
        tables,
        tables_error,
        plate,
        field,
        imports,
        imports_error,
        transfer: reader.transfer(),
    }));
    if cancel.cancelled() || shared.closed.load(AtomicOrdering::Relaxed) {
        return;
    }
    if std::env::var_os("GRANA_TRACE").is_some() {
        for channel in reader.pyramid().channels() {
            let noise = channel.statistics().noise();
            eprintln!(
                "noise channel={} value={:.3e} gradient={:.3e}",
                channel.name(),
                noise.value(),
                noise.gradient(),
            );
        }
    }
    let image = Arc::new(reader);
    let stored = Arc::new(Channels::stored(Arc::clone(&image)));
    let frames = stored.pyramid().frame_count();
    *shared.channels.write_or_reset(|channels| {
        *channels = None;
        grana_log::alert!("{}", poisoned(grana_sync::Poisoned));
    }) = Some(stored);
    shared.frames.store(frames, AtomicOrdering::Relaxed);
    if !sender.send_until(opened, &stopped) {
        return;
    }
    materialize_scan(Arc::clone(&image), Arc::clone(shared), lane);
    fingerprint_scan(image, Arc::clone(shared), sender, lane);
}

fn materialize_scan(image: Arc<Image>, shared: Arc<Shared>, lane: &'static Executor) {
    let inside = Arc::clone(&shared);
    let mut guard = shared.building.write_or_reset(|building| {
        *building = None;
        grana_log::alert!("{}", poisoned(grana_sync::Poisoned));
    });
    if let Some(job) = guard.take() {
        job.cancel();
    }
    let submission = lane.submit_with(Priority::Background, move |cancel| {
        let stopped = || inside.closed.load(AtomicOrdering::Relaxed) || cancel.cancelled();
        let target = || inside.time.load(AtomicOrdering::Relaxed);
        let start = target();
        match grana_exec::contain(|| image.materialize(start, &target, &stopped)) {
            Ok(Ok(_)) => {}
            Ok(Err(detail)) => {
                grana_log::error!(
                    target: "grana::session",
                    %detail,
                    "the pyramid build stopped on a read failure"
                );
            }
            Err(fault) => {
                grana_log::error!(
                    target: "grana::session",
                    "{}",
                    fault.describe("building the pyramid").to_string()
                );
            }
        }
    });
    *guard = match submission {
        Ok(job) => Some(job),
        Err(fault) => {
            grana_log::error!(
                target: "grana::session",
                %fault,
                "the pyramid build could not be queued"
            );
            None
        }
    };
}

fn fingerprint_scan(
    image: Arc<grana_image::Image>,
    shared: Arc<Shared>,
    sender: &Sender<Event>,
    lane: &'static Executor,
) {
    let ready = sender.clone();
    let failed = sender.clone();
    let submitted = lane.submit_with(Priority::Background, move |cancel| {
        let stopped = || shared.closed.load(AtomicOrdering::Relaxed) || cancel.cancelled();
        match grana_exec::contain(|| image.fingerprint_until(&stopped)) {
            Ok(Ok(Some(full))) => {
                ready.send_until(Event::FingerprintReady(full), &stopped);
            }
            Ok(Ok(None)) => {}
            Ok(Err(detail)) => {
                failed.send_until(
                    Event::FingerprintFailed(grana_i18n::Fault::DatasetFingerprint {
                        detail: detail.to_string(),
                    }),
                    &stopped,
                );
            }
            Err(fault) => {
                failed.send_until(
                    Event::FingerprintFailed(grana_i18n::Fault::external(
                        fault.describe("fingerprinting the dataset").to_string(),
                    )),
                    &stopped,
                );
            }
        }
    });
    if let Err(fault) = submitted {
        sender.send(Event::FingerprintFailed(fault));
    }
}

fn read(
    request: BrickRequest,
    generation: u64,
    shared: &Shared,
    cancel: &Cancel,
    events: &Sender<Event>,
) {
    let stopped = || superseded(shared, generation, request.time, cancel);
    if stopped() {
        return;
    }
    let channels = match shared.channels.read().map_err(poisoned) {
        Ok(held) => held.clone(),
        Err(fault) => {
            events.send_until(Event::Failed(fault), &stopped);
            return;
        }
    };
    let Some(channels) = channels else {
        events.send_until(
            Event::Failed(grana_i18n::Fault::InternalFault {
                subject: "the dataset loader".to_string(),
                detail: "a brick was submitted before the dataset finished opening".to_string(),
            }),
            &stopped,
        );
        return;
    };
    let base = channels.pyramid().channel_count();
    let warps = match shared.drifts.read().map_err(poisoned) {
        Ok(held) => held.warps(request.time, base),
        Err(fault) => {
            events.send_until(Event::Failed(fault), &stopped);
            return;
        }
    };
    match channels.read_brick(
        request.time,
        request.level,
        request.coord,
        &warps,
        request.channels,
    ) {
        Ok(data) => {
            if stopped() {
                return;
            }
            let bytes = data.bytes();
            let packed = PackedBrick::of(&data, channels.pyramid(), request.channels);
            events.send_until(
                Event::Brick {
                    generation,
                    request,
                    bytes,
                    data: packed,
                },
                stopped,
            );
        }
        Err(error) => {
            if stopped() {
                return;
            }
            events.send_until(
                Event::ReadFailed {
                    generation,
                    request,
                    detail: error.to_string(),
                    retryable: error.retryable(),
                },
                stopped,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    const TIMEOUT: Duration = Duration::from_secs(60);

    fn dataset() -> Option<PathBuf> {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/data/tcyx.ome.zarr");
        path.exists().then_some(path)
    }

    #[test]
    fn a_loader_opens_and_delivers_submitted_bricks() {
        crate::test_ledger();
        let Some(path) = dataset() else {
            eprintln!("the zarr fixture is absent, skipping");
            return;
        };
        let loader = Loader::file(path);
        let mut pyramid = None;
        let deadline = Instant::now() + TIMEOUT;
        while pyramid.is_none() {
            assert!(Instant::now() < deadline, "the dataset never opened");
            let Some(event) = loader.poll() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            match event {
                Event::Opened(opened) => pyramid = Some(opened.pyramid),
                Event::Failed(fault) => panic!("the dataset failed to open: {fault}"),
                _ => {}
            }
        }
        let pyramid = pyramid.expect("the pyramid is known");
        let channels = loader
            .channels()
            .expect("the opened loader publishes its channels");
        let level = pyramid.levels().len() - 1;
        let extent = pyramid.level(level).extent();
        let center = grana_volume::BrickCoord::new(
            extent.x().div_ceil(2 * grana_volume::BRICK_SIDE).max(1) - 1,
            extent.y().div_ceil(2 * grana_volume::BRICK_SIDE).max(1) - 1,
            extent.z().div_ceil(2 * grana_volume::BRICK_SIDE).max(1) - 1,
        );
        let request = BrickRequest::new(0, level, center);
        let mut delivered = false;
        let mut attempts = 0usize;
        while !delivered && attempts < 4 {
            attempts += 1;
            let accepted = loader.submit(Priority::Demand, request);
            let token = match accepted {
                Accepted::Sent(token) => token,
                Accepted::Full => panic!("an idle reader lane accepts one brick"),
            };
            assert!(!token.cancelled());
            let deadline = Instant::now() + TIMEOUT;
            loop {
                assert!(Instant::now() < deadline, "the brick never arrived");
                let Some(event) = loader.poll() else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                match event {
                    Event::Brick {
                        request: arrived, ..
                    } if arrived == request => {
                        delivered = true;
                        break;
                    }
                    Event::ReadFailed { detail, .. } => panic!("the brick read failed: {detail}"),
                    Event::Failed(fault) => panic!("the loader failed: {fault}"),
                    _ => {}
                }
            }
        }
        assert!(delivered, "the submitted brick arrived");
        let _ = channels;
    }
}
