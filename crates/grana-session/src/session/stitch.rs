use grana_i18n::what::What;
use std::sync::Arc;
use std::sync::mpsc;

use grana_exec::{Executor, Job, Role};
use grana_protocol::StitchSpec;
use grana_stitch::Folder;

use super::*;

use crate::task::{Poll, Task};
use crate::view::StitchView;

use grana_i18n::notice::Notice;

type Scanned = Result<(Arc<Folder>, bool), grana_i18n::Fault>;

#[derive(Clone)]
struct Grid {
    folder: Arc<Folder>,
    rows: usize,
    columns: usize,
    series: usize,
    channel: usize,
}

impl Grid {
    fn spec(&self) -> Option<StitchSpec> {
        let channel = self.folder.channels(self.series).get(self.channel)?;
        Some(StitchSpec::new(
            self.rows,
            self.columns,
            channel.clone(),
            self.series,
        ))
    }
}

enum Phase {
    Scanning {
        task: Task<Scanned>,
    },
    Ready {
        grid: Grid,
    },
    Running {
        grid: Grid,
        spec: StitchSpec,
        job: Job,
        outcome: mpsc::Receiver<Result<PathBuf, grana_i18n::Fault>>,
    },
}

pub struct Stitch {
    folder: PathBuf,
    output: PathBuf,
    phase: Phase,
}

impl Stitch {
    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Scanning { .. } | Phase::Running { .. })
    }

    pub fn view(&self) -> StitchView {
        let grid = match &self.phase {
            Phase::Scanning { .. } => None,
            Phase::Ready { grid } | Phase::Running { grid, .. } => Some(grid),
        };
        StitchView {
            folder: self.folder.display().to_string(),
            tiles: grid.map_or(0, |grid| grid.folder.count()),
            channels: grid.map_or_else(Vec::new, |grid| grid.folder.channels(grid.series).to_vec()),
            channel: grid.map_or(0, |grid| grid.channel),
            series: grid.map_or(0, |grid| grid.series),
            series_count: grid.map_or(0, |grid| grid.folder.series()),
            rows: grid.map_or(0, |grid| grid.rows),
            columns: grid.map_or(0, |grid| grid.columns),
            running: matches!(self.phase, Phase::Running { .. }),
            scanning: matches!(self.phase, Phase::Scanning { .. }),
        }
    }
}

impl Session {
    pub fn stitch(&self) -> Option<&Stitch> {
        self.stitch.as_ref()
    }

    pub fn stitching(&self) -> bool {
        self.stitch
            .as_ref()
            .is_some_and(|stitch| matches!(stitch.phase, Phase::Running { .. }))
    }

    fn open_mosaic(&mut self, path: PathBuf, spec: StitchSpec) {
        match self.begin_load(path) {
            Transfer::Started => self.stitch_spec = Some(spec),
            Transfer::Refused => {}
            Transfer::Held(held) => {
                self.notices
                    .say(Message::info(Notice::StitchWaitsFor(held[0].name.clone())));
            }
        }
    }

    pub(crate) fn begin_stitch(&mut self, folder: PathBuf) -> bool {
        if self.stitch.is_some() || self.reject_transfer() || !self.access().author() {
            return false;
        }
        let name = folder.file_name().map_or_else(
            || "stitched".to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let parent = folder.parent().unwrap_or(&folder).to_path_buf();
        let output = parent.join(format!("{name}-stitched.ome.zarr"));
        let scanning = folder.clone();
        let existing = output.clone();
        let task = Task::spawn(Role::Read, move |cancel, sink| {
            let scanned = grana_stitch::folder(&scanning)
                .map_err(|error| grana_i18n::Fault::external(error.to_string()));
            let outcome = scanned.map(|folder| {
                let fresh = grana_image::is_image(&existing)
                    && grana_stitch::current(
                        &existing,
                        folder.tiles(),
                        folder.rows(),
                        folder.columns(),
                        0,
                        0,
                        cancel,
                    );
                (folder, fresh)
            });
            sink(outcome);
        });
        self.stitch = Some(Stitch {
            folder,
            output,
            phase: Phase::Scanning { task },
        });
        true
    }

    pub(super) fn set_stitch_grid(&mut self, rows: usize, columns: usize) -> bool {
        let Some(Stitch {
            phase: Phase::Ready { grid },
            ..
        }) = self.stitch.as_mut()
        else {
            return false;
        };
        if rows == 0 || columns == 0 || rows.checked_mul(columns) != Some(grid.folder.count()) {
            return false;
        }
        grid.rows = rows;
        grid.columns = columns;
        true
    }

    pub(super) fn set_stitch_channel(&mut self, channel: usize) -> bool {
        let Some(Stitch {
            phase: Phase::Ready { grid },
            ..
        }) = self.stitch.as_mut()
        else {
            return false;
        };
        if channel >= grid.folder.channels(grid.series).len() {
            return false;
        }
        grid.channel = channel;
        true
    }

    pub(super) fn set_stitch_series(&mut self, series: usize) -> bool {
        let Some(Stitch {
            phase: Phase::Ready { grid },
            ..
        }) = self.stitch.as_mut()
        else {
            return false;
        };
        if series >= grid.folder.series() {
            return false;
        }
        grid.series = series;
        let channels = grid.folder.channels(series).len();
        grid.channel = grid.channel.min(channels.saturating_sub(1));
        true
    }

    pub(super) fn confirm_stitch(&mut self) -> bool {
        let Some(stitch) = self.stitch.as_mut() else {
            return false;
        };
        let Phase::Ready { grid } = &stitch.phase else {
            return false;
        };
        let grid = grid.clone();
        let Some(spec) = grid.spec() else {
            return false;
        };
        let request = (
            stitch.folder.clone(),
            stitch.output.clone(),
            grid.rows,
            grid.columns,
            grid.channel,
            grid.series,
        );
        let (sender, outcome) = mpsc::sync_channel(1);
        let job = match Executor::lane(Role::Compute).submit(move |cancel| {
            let (folder, output, rows, columns, channel, series) = request;
            let written = grana_stitch::folder(&folder)
                .and_then(|folder| {
                    if rows * columns != folder.count() {
                        return Err(grana_stitch::Error::new(
                            grana_i18n::Fault::StitchGrid {
                                columns,
                                rows,
                                tiles: folder.count(),
                            }
                            .to_string(),
                        ));
                    }
                    let request = grana_stitch::Request {
                        tiles: folder.tiles().to_vec(),
                        output: output.clone(),
                        rows,
                        columns,
                        channel,
                        series,
                    };
                    grana_stitch::stitch(&request, cancel).map(|_| output)
                })
                .map_err(|error| grana_i18n::Fault::external(error.to_string()));
            let _ = sender.send(written);
        }) {
            Ok(job) => job,
            Err(fault) => {
                grana_log::alert!("{fault}");
                return false;
            }
        };
        stitch.phase = Phase::Running {
            grid,
            spec,
            job,
            outcome,
        };
        true
    }

    pub(super) fn cancel_stitch(&mut self) -> bool {
        if let Some(Stitch {
            phase: Phase::Running { job, .. },
            ..
        }) = self.stitch.as_mut()
        {
            job.cancel();
        }
        self.stitch = None;
        true
    }

    pub(super) fn poll_stitch(&mut self) -> bool {
        if self.poll_stitch_scan() {
            return true;
        }
        let outcome = match self.stitch.as_ref().map(|stitch| &stitch.phase) {
            Some(Phase::Running { outcome, .. }) => outcome.try_recv(),
            _ => return false,
        };
        match outcome {
            Ok(Ok(path)) => {
                let Some(spec) = self.stitch.as_ref().and_then(|stitch| match &stitch.phase {
                    Phase::Running { spec, .. } => Some(spec.clone()),
                    _ => None,
                }) else {
                    return false;
                };
                grana_log::info!(target: "grana::session", path = %path.display(), "the stitched mosaic was written");
                self.stitch = None;
                if self.dirty() {
                    self.notices
                        .say(Message::info(Notice::StitchedMosaicReadyUnsavedAnalysis));
                } else {
                    self.open_mosaic(path, spec);
                }
                true
            }
            Ok(Err(detail)) => {
                grana_log::error!(target: "grana::session", %detail, "the stitch failed");
                self.retry_stitch();
                self.notices.say(Message::error(Notice::context(
                    What::Stitching,
                    self.dataset_name(),
                    Notice::fault(detail),
                )));
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                grana_log::error!(target: "grana::session", "the stitcher stopped before it wrote the mosaic");
                self.retry_stitch();
                self.notices
                    .say(Message::error(Notice::StitcherStoppedWroteMosaic));
                true
            }
        }
    }

    fn retry_stitch(&mut self) {
        let Some(stitch) = self.stitch.as_mut() else {
            return;
        };
        let grid = match &stitch.phase {
            Phase::Running { grid, .. } => grid.clone(),
            _ => return,
        };
        stitch.phase = Phase::Ready { grid };
    }

    fn poll_stitch_scan(&mut self) -> bool {
        let Some(Stitch {
            folder: _,
            output,
            phase,
        }) = self.stitch.as_ref()
        else {
            return false;
        };
        let Phase::Scanning { task } = phase else {
            return false;
        };
        let outcome = crate::task::folded(task.poll(), "scanning the tile folder");
        let output = output.clone();
        match outcome {
            Poll::Event(Ok((folder, fresh))) => {
                if folder.count() < 2 {
                    self.notices
                        .say(Message::error(Notice::TileFolderHoldsAtLeast));
                    self.stitch = None;
                    return true;
                }
                let grid = Grid {
                    rows: folder.rows(),
                    columns: folder.columns(),
                    series: 0,
                    channel: 0,
                    folder,
                };
                if fresh && let Some(spec) = grid.spec() {
                    self.stitch = None;
                    if self.dirty() {
                        self.notices
                            .say(Message::info(Notice::StitchedMosaicReadyUnsavedAnalysis));
                    } else {
                        self.open_mosaic(output, spec);
                    }
                    return true;
                }
                if let Some(stitch) = self.stitch.as_mut() {
                    stitch.phase = Phase::Ready { grid };
                }
                true
            }
            Poll::Event(Err(detail)) => {
                grana_log::error!(target: "grana::session", %detail, "the tile folder could not be scanned");
                self.notices.say(Message::error(Notice::context(
                    What::Stitching,
                    self.dataset_name(),
                    Notice::fault(detail),
                )));
                self.stitch = None;
                true
            }
            Poll::Empty => false,
            Poll::Closed => {
                grana_log::error!(target: "grana::session", "the tile scanner stopped before it finished");
                self.notices
                    .say(Message::error(Notice::TileFolderCouldBeScanned));
                self.stitch = None;
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_stitched_mosaic_captures_its_registration_in_the_protocol() {
        crate::test_ledger();
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/data/signed_z_series.ome.tif");
        if !source.exists() {
            return;
        }
        let root =
            std::env::temp_dir().join(format!("grana-stitch-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let tiles = root.join("tiles");
        std::fs::create_dir_all(&tiles).expect("the tile folder is created");
        std::fs::copy(&source, tiles.join("tile-1.tif")).expect("the first tile copies");
        std::fs::copy(&source, tiles.join("tile-2.tif")).expect("the second tile copies");
        let mut session = Session::new();
        assert!(matches!(session.open_path(tiles), Transfer::Started));
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut confirmed = false;
        while session.scene().is_none() {
            assert!(
                Instant::now() < deadline,
                "the stitched mosaic never opened"
            );
            session.poll();
            if !confirmed && let Some(stitch) = session.stitch() {
                let view = stitch.view();
                if !view.scanning && !view.running && view.tiles > 0 {
                    assert!(session.confirm_stitch(), "the grid confirms");
                    confirmed = true;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let scene = session
            .document
            .scene
            .as_mut()
            .expect("the stitched mosaic scene is open");
        let set = scene.add_object(grana_scene::ObjectKind::Spots, 0);
        let spots = grana_object::SpotSet::new(
            0,
            grana_object::ObjectIds::new([grana_object::ObjectId::new(1)]),
            vec![grana_object::Spot::new([1.0, 1.0, 1.0], 2.0, 0.9)],
            grana_object::IntensityTable::new(1, vec![None]),
        );
        scene
            .objects
            .install(set, 0, grana_scene::ObjectFrame::Spots(Arc::new(spots)))
            .expect("the spot frame installs")
            .expect("the spot set is present");
        let protocol = session
            .captured_protocol()
            .expect("a protocol captures the stitched mosaic");
        let stitch = protocol
            .stitch()
            .expect("the protocol records the tile registration");
        assert_eq!(stitch.tiles(), 2);
        assert_eq!(stitch.series(), 0);
        assert!(!stitch.channel().trim().is_empty());
        let text = protocol.to_toml().expect("the protocol serializes");
        assert_eq!(
            Protocol::from_toml(&text).expect("the protocol round-trips"),
            protocol
        );
        drop(session);
        let _ = std::fs::remove_dir_all(&root);
    }
}
