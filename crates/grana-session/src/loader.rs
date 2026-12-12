use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering as AtomicOrdering};

use grana_sync::{Mutex, RwLock};

use grana_exec::{Cancel, Executor, Pipe, Poll, Priority, Role, Sender};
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

const SHED_CAPACITY: usize = crate::session::MAX_IN_FLIGHT + crate::session::MAX_PREFETCH;

const BATCH: usize = 2;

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
    generation: AtomicU64,
    wanted: RwLock<HashSet<BrickRequest>>,
    planned: Mutex<Vec<BrickRequest>>,
    shed: Mutex<Vec<BrickRequest>>,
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

    fn set_plan(&self, wanted: &[BrickRequest]) -> Result<(), grana_i18n::Fault> {
        let mut planned = self.planned.lock().map_err(poisoned)?;
        if planned.as_slice() == wanted {
            return Ok(());
        }
        {
            let mut held = self.wanted.write().map_err(poisoned)?;
            held.clear();
            held.extend(wanted.iter().copied());
        }
        planned.clear();
        planned.extend_from_slice(wanted);
        Ok(())
    }

    fn wants(&self, request: &BrickRequest) -> Result<bool, grana_i18n::Fault> {
        Ok(self.wanted.read().map_err(poisoned)?.contains(request))
    }

    fn shed(&self, request: BrickRequest) -> Result<bool, grana_i18n::Fault> {
        let mut shed = self.shed.lock().map_err(poisoned)?;
        if shed.contains(&request) {
            return Ok(true);
        }
        if shed.len() >= SHED_CAPACITY {
            return Ok(false);
        }
        shed.push(request);
        Ok(true)
    }
}

fn superseded(shared: &Shared, generation: u64, time: u32, cancel: &Cancel) -> bool {
    shared.closed.load(AtomicOrdering::Relaxed)
        || cancel.cancelled()
        || shared.generation.load(AtomicOrdering::Relaxed) != generation
        || !shared.live(time)
}

struct Losses {
    generation: u64,
    pending: Mutex<HashSet<BrickRequest>>,
    events: Sender<Event>,
}

impl Losses {
    fn track(generation: u64, batch: &[BrickRequest], events: Sender<Event>) -> Arc<Self> {
        Arc::new(Self {
            generation,
            pending: Mutex::new(batch.iter().copied().collect()),
            events,
        })
    }

    fn discard(&self, request: &BrickRequest) {
        self.pending.lock_or_reset(|_| {}).remove(request);
    }

    fn report(request: BrickRequest, generation: u64, events: &Sender<Event>) {
        if !events.offer(Event::ReadFailed {
            generation,
            request,
            detail: "the brick read task was lost".to_string(),
            retryable: true,
        }) {
            grana_log::alert!(
                "the brick read task for level {} at {:?} was lost and its report could not be queued",
                request.level,
                request.coord
            );
        }
    }
}

impl Drop for Losses {
    fn drop(&mut self) {
        let pending = self.pending.lock_or_reset(|_| {});
        for request in pending.iter() {
            Self::report(*request, self.generation, &self.events);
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
            generation: AtomicU64::new(0),
            wanted: RwLock::new(HashSet::new()),
            planned: Mutex::new(Vec::new()),
            shed: Mutex::new(Vec::new()),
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

    pub fn plan(&self, wanted: &[BrickRequest]) {
        if let Err(fault) = self.shared.set_plan(wanted) {
            grana_log::alert!("{fault}");
        }
    }

    pub(crate) fn take_shed(&self) -> Result<Vec<BrickRequest>, grana_i18n::Fault> {
        Ok(std::mem::take(
            &mut *self.shared.shed.lock().map_err(poisoned)?,
        ))
    }

    pub fn request(&self, demand: &[BrickRequest], prefetch: &[BrickRequest]) -> bool {
        if self.shared.closed.load(AtomicOrdering::Relaxed) {
            return false;
        }
        let generation = self.generation();
        for (priority, requests) in [(Priority::Demand, demand), (Priority::Background, prefetch)] {
            let live = requests
                .iter()
                .copied()
                .filter(|request| self.shared.live(request.time))
                .collect::<Vec<_>>();
            if live.is_empty() {
                continue;
            }
            let batch = grana_volume::read_order(&live);
            let shared = Arc::clone(&self.shared);
            let events = self.sender.clone();
            let failed = self.sender.clone();
            let losses = Losses::track(generation, &batch, self.sender.clone());
            let tracked = Arc::clone(&losses);
            match self
                .reader
                .try_submit_batch(priority, batch, BATCH, move |cancel, request| {
                    tracked.discard(&request);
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
                }) {
                Ok((_, unsent)) => {
                    for request in unsent {
                        losses.discard(&request);
                        match self.shared.shed(request) {
                            Ok(true) => {}
                            Ok(false) => {
                                if !failed.offer(Event::ReadFailed {
                                    generation,
                                    request,
                                    detail: "the loader shed queue is full".to_string(),
                                    retryable: true,
                                }) {
                                    grana_log::alert!(
                                        "the shed overflow report for level {} at {:?} could not be queued",
                                        request.level,
                                        request.coord
                                    );
                                }
                            }
                            Err(fault) => {
                                grana_log::alert!("{fault}");
                                failed.offer(Event::Failed(fault));
                            }
                        }
                    }
                }
                Err(fault) => {
                    failed.offer(Event::Failed(fault));
                }
            }
        }
        true
    }

    pub fn set_time(&self, time: u32) {
        self.shared.time.store(time, AtomicOrdering::Relaxed);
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
    fingerprint_scan(image, Arc::clone(shared), sender, lane);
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

fn check_wanted(
    shared: &Shared,
    request: &BrickRequest,
    events: &Sender<Event>,
    stopped: &dyn Fn() -> bool,
) -> bool {
    match shared.wants(request) {
        Ok(wanted) => wanted,
        Err(fault) => {
            events.send_until(Event::Failed(fault), stopped);
            false
        }
    }
}

fn shed_or_fail(
    shared: &Shared,
    generation: u64,
    request: BrickRequest,
    events: &Sender<Event>,
    stopped: &dyn Fn() -> bool,
) {
    match shared.shed(request) {
        Ok(true) => {}
        Ok(false) => {
            events.send_until(
                Event::ReadFailed {
                    generation,
                    request,
                    detail: "the loader shed queue is full".to_string(),
                    retryable: true,
                },
                stopped,
            );
        }
        Err(fault) => {
            events.send_until(Event::Failed(fault), stopped);
        }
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
    if !check_wanted(shared, &request, events, &stopped) {
        shed_or_fail(shared, generation, request, events, &stopped);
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
        shed_or_fail(shared, generation, request, events, &stopped);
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
            if !check_wanted(shared, &request, events, &stopped) {
                shed_or_fail(shared, generation, request, events, &stopped);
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
            if !check_wanted(shared, &request, events, &stopped) {
                shed_or_fail(shared, generation, request, events, &stopped);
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

    fn shared() -> Shared {
        Shared {
            time: AtomicU32::new(0),
            frames: AtomicU32::new(0),
            drifts: RwLock::new(Drifts::new()),
            channels: RwLock::new(None),
            generation: AtomicU64::new(0),
            wanted: RwLock::new(HashSet::new()),
            planned: Mutex::new(Vec::new()),
            shed: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
        }
    }

    #[test]
    fn a_full_shed_reports_overflow_instead_of_holding() {
        let shared = shared();
        for index in 0..SHED_CAPACITY as u32 {
            let request = BrickRequest::new(0, 0, grana_volume::BrickCoord::new(index, 0, 0));
            assert_eq!(shared.shed(request), Ok(true));
        }
        let extra = BrickRequest::new(0, 0, grana_volume::BrickCoord::new(u32::MAX, 0, 0));
        assert_eq!(shared.shed(extra), Ok(false));
    }
}
