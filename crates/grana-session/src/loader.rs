use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, RwLock};

use grana_exec::{Cancel, Executor, Pipe, Poll, Priority, Role, Sender};
use grana_image::{Format, Image, Plate, Series, Source};
use grana_pipeline::Channels;
use grana_scene::Drifts;
use grana_volume::{
    BrickRequest, CHANNEL_LIMIT, Fingerprint, PackedBrick, Pyramid, Reel, VolumeSeries,
};

const INBOX: usize = 1024;

const BATCH: usize = 8;

pub struct Opened {
    pub name: String,
    pub pyramid: Pyramid,
    pub format: Option<Format>,
    pub series: Vec<Series>,
    pub selected: usize,
    pub fingerprint: Fingerprint,
    pub remote: bool,
    pub labels: Vec<String>,
    pub labels_error: Option<String>,
    pub plate: Option<Plate>,
    pub field: usize,
    pub imports: grana_readout::Imported,
    pub imports_error: Option<String>,
    pub transfer: Option<Arc<grana_image::Transfer>>,
}

pub enum Event {
    Opened(Box<Opened>),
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
    Failed(String),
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

    fn set_plan(&self, wanted: &[BrickRequest]) {
        let mut planned = self
            .planned
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if planned.as_slice() == wanted {
            return;
        }
        {
            let mut held = self
                .wanted
                .write()
                .unwrap_or_else(|error| error.into_inner());
            held.clear();
            held.extend(wanted.iter().copied());
        }
        planned.clear();
        planned.extend_from_slice(wanted);
    }

    fn wants(&self, request: &BrickRequest) -> bool {
        self.wanted
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .contains(request)
    }

    fn shed(&self, request: BrickRequest) {
        self.shed
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(request);
    }
}

fn superseded(shared: &Shared, generation: u64, time: u32, cancel: &Cancel) -> bool {
    shared.closed.load(AtomicOrdering::Relaxed)
        || cancel.cancelled()
        || shared.generation.load(AtomicOrdering::Relaxed) != generation
        || !shared.live(time)
}

impl Loader {
    pub fn memory(series: VolumeSeries) -> (Self, Opened) {
        let source = Source::memory(series);
        let image = Image::open(&source).expect("an in-memory volume opens");
        let opened = Opened {
            name: image.name().to_string(),
            pyramid: image.pyramid().clone(),
            format: None,
            series: image.series().to_vec(),
            selected: image.selected(),
            fingerprint: image
                .fingerprint()
                .expect("an in-memory volume fingerprints"),
            remote: false,
            labels: Vec::new(),
            labels_error: None,
            plate: None,
            field: 0,
            imports: grana_readout::Imported::default(),
            imports_error: None,
            transfer: None,
        };
        let channels = Arc::new(Channels::stored(Arc::new(image)));
        let frames = channels.pyramid().frame_count();
        let (sender, events) = Pipe::new(INBOX);
        (
            Self {
                events,
                sender,
                reader: Executor::lane(Role::Read),
                shared: Arc::new(Shared {
                    time: AtomicU32::new(0),
                    frames: AtomicU32::new(frames),
                    drifts: RwLock::new(Drifts::new()),
                    channels: RwLock::new(Some(channels)),
                    generation: AtomicU64::new(0),
                    wanted: RwLock::new(HashSet::new()),
                    planned: Mutex::new(Vec::new()),
                    shed: Mutex::new(Vec::new()),
                    closed: AtomicBool::new(false),
                }),
                source,
            },
            opened,
        )
    }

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
        let opening_shared = Arc::clone(&shared);
        reader.submit_with(Priority::Immediate, move |cancel| {
            let opened = grana_exec::contain(|| {
                open(opening, remote, &opening_shared, cancel, &opening_sender)
            });
            if let Err(fault) = opened {
                opening_sender
                    .send_until(Event::Failed(fault.describe("opening the dataset")), || {
                        cancel.cancelled()
                    });
            }
        });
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
        self.shared.set_plan(wanted);
    }

    pub fn take_shed(&self) -> Vec<BrickRequest> {
        std::mem::take(
            &mut *self
                .shared
                .shed
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        )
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
            let batch = crate::schedule::order(&live);
            let shared = Arc::clone(&self.shared);
            let events = self.sender.clone();
            self.reader
                .submit_batch(priority, batch, BATCH, move |cancel, request| {
                    let outcome = grana_exec::contain(|| {
                        read(request, generation, &shared, cancel, &events);
                    });
                    if let Err(fault) = outcome {
                        events.send_until(
                            Event::ReadFailed {
                                generation,
                                request,
                                detail: fault.describe("reading a brick"),
                                retryable: false,
                            },
                            || cancel.cancelled(),
                        );
                    }
                });
        }
        true
    }

    pub fn set_time(&self, time: u32) {
        self.shared.time.store(time, AtomicOrdering::Relaxed);
    }

    pub fn set_drifts(&self, drifts: Drifts) {
        *self
            .shared
            .drifts
            .write()
            .unwrap_or_else(|error| error.into_inner()) = drifts;
    }

    pub fn drifts(&self) -> Drifts {
        self.shared
            .drifts
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    pub fn source(&self) -> Source {
        self.source.clone()
    }

    pub fn set_channels(&self, channels: Channels) {
        let frames = channels.pyramid().frame_count();
        *self
            .shared
            .channels
            .write()
            .unwrap_or_else(|error| error.into_inner()) = Some(Arc::new(channels));
        self.shared.frames.store(frames, AtomicOrdering::Relaxed);
    }

    pub fn channels(&self) -> Option<Arc<Channels>> {
        self.shared
            .channels
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.shared.closed.store(true, AtomicOrdering::Relaxed);
    }
}

fn open(source: Source, remote: bool, shared: &Shared, cancel: &Cancel, sender: &Sender<Event>) {
    let stopped = || shared.closed.load(AtomicOrdering::Relaxed) || cancel.cancelled();
    let fail = |detail: String| {
        sender.send_until(Event::Failed(detail), stopped);
    };
    let plate = match grana_image::plate(&source) {
        Ok(plate) => plate,
        Err(detail) => return fail(detail.to_string()),
    };
    let source = match grana_image::resolve_series(&source) {
        Ok(source) => source,
        Err(detail) => return fail(detail.to_string()),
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
        Err(detail) => return fail(detail.to_string()),
    };
    let count = reader.pyramid().channel_count();
    if count > CHANNEL_LIMIT {
        return fail(format!(
            "the dataset has {count} channels, grana displays at most {CHANNEL_LIMIT}"
        ));
    }
    let format = reader.format().expect("a file image declares its format");
    let fingerprint = match reader.fingerprint() {
        Ok(fingerprint) => fingerprint,
        Err(detail) => return fail(format!("the dataset cannot be fingerprinted: {detail}")),
    };
    let (labels, labels_error) = match reader.labels() {
        Ok(labels) => (labels.names().map(str::to_string).collect(), None),
        Err(detail) => (Vec::new(), Some(detail.to_string())),
    };
    let (imports, imports_error) = match (reader.family(), source.path()) {
        (Some(grana_readout::Family::Imaris), Some(path)) => match grana_readout::imported(path) {
            Ok(imported) => (imported, None),
            Err(detail) => (
                grana_readout::Imported::default(),
                Some(format!(
                    "the objects of {} could not be read: {detail}",
                    path.display()
                )),
            ),
        },
        _ => (grana_readout::Imported::default(), None),
    };
    let opened = Event::Opened(Box::new(Opened {
        name: reader.name().to_string(),
        pyramid: reader.pyramid().clone(),
        format: Some(format),
        series: reader.series().to_vec(),
        selected: reader.selected(),
        fingerprint,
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
    let reader = Arc::new(Channels::stored(Arc::new(reader)));
    let frames = reader.pyramid().frame_count();
    *shared
        .channels
        .write()
        .unwrap_or_else(|error| error.into_inner()) = Some(reader);
    shared.frames.store(frames, AtomicOrdering::Relaxed);
    sender.send_until(opened, stopped);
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
    if !shared.wants(&request) {
        shared.shed(request);
        return;
    }
    let Some(channels) = shared
        .channels
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
    else {
        return;
    };
    let base = channels.pyramid().channel_count();
    let warps = shared
        .drifts
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .warps(request.time, base);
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
            if !shared.wants(&request) {
                shared.shed(request);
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
            if !shared.wants(&request) {
                shared.shed(request);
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
    use std::time::{Duration, Instant};

    use grana_volume::{BrickGrid, Channel, Extent, Spacing, Volume, VoxelData};

    use super::*;

    fn opened() -> (Loader, Vec<BrickRequest>) {
        let extent = Extent::new(128, 128, 64);
        let volume = Volume::new(
            extent,
            Spacing::new(1.0, 1.0, 1.0),
            vec![Channel::new(
                "signal",
                [0.3, 0.6, 1.0],
                VoxelData::U16(vec![0; extent.voxel_count() as usize]),
            )],
        );
        let (loader, _) = Loader::memory(VolumeSeries::new(vec![volume], 1.0));
        let grid = BrickGrid::new(extent);
        let requests = (0..grid.count())
            .map(|index| BrickRequest::new(0, 0, grid.coord(index)))
            .collect();
        (loader, requests)
    }

    fn drain(loader: &Loader) -> (Vec<BrickRequest>, Vec<BrickRequest>, bool) {
        let mut delivered = Vec::new();
        let mut failed = false;
        while let Some(event) = loader.poll() {
            match event {
                Event::Brick { request, .. } => delivered.push(request),
                Event::ReadFailed { .. } => failed = true,
                Event::Opened(_) | Event::Failed(_) => {}
            }
        }
        (delivered, loader.take_shed(), failed)
    }

    fn settle(loader: &Loader, expected: usize) -> (Vec<BrickRequest>, Vec<BrickRequest>) {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut delivered = Vec::new();
        let mut shed = Vec::new();
        while delivered.len() + shed.len() < expected {
            let (held, dropped, failed) = drain(loader);
            assert!(!failed, "an in-memory brick never fails to read");
            delivered.extend(held);
            shed.extend(dropped);
            assert!(
                Instant::now() < deadline,
                "the loader settled {} of {expected} reads",
                delivered.len() + shed.len()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        (delivered, shed)
    }

    #[test]
    fn a_read_a_plan_lets_go_costs_no_bytes() {
        let (loader, requests) = opened();
        loader.plan(&[]);
        assert!(loader.request(&requests, &[]));
        let (delivered, shed) = settle(&loader, requests.len());
        assert!(
            delivered.is_empty(),
            "{} reads ran under a plan that wanted none of them",
            delivered.len()
        );
        assert_eq!(shed.len(), requests.len(), "every read was let go");

        let wanted = &requests[..1];
        loader.plan(wanted);
        assert!(loader.request(wanted, &[]));
        let (delivered, shed) = settle(&loader, wanted.len());
        assert_eq!(delivered, wanted, "the read the plan wants is delivered");
        assert!(shed.is_empty(), "a wanted read is never let go");
    }
}
