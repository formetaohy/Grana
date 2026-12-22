use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use grana_base::sync::Mutex;

use crate::PackedMesh;
use grana_base::exec::{Executor, Job, Priority, Role};

use crate::lod::mesh::LodSelection;
use crate::lod::{ClusterLod, LodView};

const TARGET_PIXELS: f32 = 1.0;

#[derive(Clone)]
pub struct LodMesh {
    mesh: Arc<PackedMesh>,
    key: u64,
}

impl LodMesh {
    pub fn base(mesh: Arc<PackedMesh>) -> Self {
        Self { mesh, key: 0 }
    }

    pub fn mesh(&self) -> &Arc<PackedMesh> {
        &self.mesh
    }

    pub fn key(&self) -> u64 {
        self.key
    }
}

struct Selection {
    current: Option<(LodView, LodMesh)>,
    requested: Option<LodView>,
    running: bool,
    failed: bool,
}

impl Selection {
    fn new() -> Self {
        Self {
            current: None,
            requested: None,
            running: false,
            failed: false,
        }
    }
}

struct SelectGuard(std::sync::Weak<SharedLod>);

fn poisoned_selection(selection: &mut Selection) {
    *selection = Selection::new();
    selection.failed = true;
    grana_base::alert!(
        "the cluster lod selection lock was poisoned; the full resolution mesh is kept"
    );
}

impl Drop for SelectGuard {
    fn drop(&mut self) {
        let Some(shared) = self.0.upgrade() else {
            return;
        };
        let mut selection = shared.selection.lock_or_reset(poisoned_selection);
        if selection.running {
            selection.running = false;
            if std::thread::panicking() {
                selection.failed = true;
                grana_base::alert!(
                    "the cluster lod selection failed; the full resolution mesh is kept"
                );
            }
        }
    }
}

pub struct SharedLod {
    ready: OnceLock<Option<Arc<ClusterLod>>>,
    selection: Mutex<Selection>,
    failure: Mutex<Option<String>>,
    building: AtomicBool,
    revision: AtomicU64,
    build_job: Mutex<Option<Job>>,
    select_job: Mutex<Option<Job>>,
}

impl SharedLod {
    pub fn new() -> Self {
        Self {
            ready: OnceLock::new(),
            selection: Mutex::new(Selection::new()),
            failure: Mutex::new(None),
            building: AtomicBool::new(false),
            revision: AtomicU64::new(0),
            build_job: Mutex::new(None),
            select_job: Mutex::new(None),
        }
    }

    pub fn watch(&self, job: Job) {
        *self.build_job.lock_or_reset(|job| *job = None) = Some(job);
    }

    pub fn begin(&self) -> bool {
        self.ready.get().is_none()
            && self
                .failure
                .lock_or_reset(|failure| *failure = None)
                .is_none()
            && !self.building.swap(true, Ordering::AcqRel)
    }

    pub fn fail(&self, detail: String) {
        {
            let mut failure = self.failure.lock_or_reset(|failure| *failure = None);
            if failure.is_none() {
                *failure = Some(detail.clone());
            }
        }
        self.building.store(false, Ordering::Release);
        self.revision.fetch_add(1, Ordering::AcqRel);
        grana_base::error!(target: "grana::lod", %detail, "the cluster lod build failed");
        grana_base::alert!(
            "the cluster lod build failed: {detail}; the full resolution mesh is kept"
        );
    }

    pub fn abandon_build(&self) {
        self.building.store(false, Ordering::Release);
    }

    pub fn failed(&self) -> bool {
        self.failure
            .lock_or_reset(|failure| *failure = None)
            .is_some()
    }

    pub fn set(&self, lod: Option<ClusterLod>) {
        let _ = self.ready.set(lod.map(Arc::new));
        self.building.store(false, Ordering::Release);
        self.revision.fetch_add(1, Ordering::AcqRel);
    }

    pub fn ready(&self) -> bool {
        self.ready.get().is_some_and(Option::is_some)
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn bytes(&self) -> u64 {
        let hierarchy = self
            .ready
            .get()
            .and_then(Option::as_ref)
            .map_or(0, |lod| lod.bytes());
        let selected = self
            .selection
            .lock_or_reset(poisoned_selection)
            .current
            .as_ref()
            .map_or(0, |(_, mesh)| mesh.mesh().byte_length() as u64);
        hierarchy + selected
    }

    pub fn mesh(self: &Arc<Self>, source: &Arc<PackedMesh>, view: LodView) -> LodMesh {
        let Some(lod) = self.ready.get().and_then(Option::as_ref) else {
            return LodMesh::base(Arc::clone(source));
        };
        let lod = Arc::clone(lod);
        let (current, start) = {
            let mut selection = self.selection.lock_or_reset(poisoned_selection);
            if let Some((cached, mesh)) = selection.current.as_ref()
                && *cached == view
            {
                return mesh.clone();
            }
            let start = if selection.running {
                selection.requested = Some(view);
                false
            } else if selection.failed {
                false
            } else {
                selection.running = true;
                selection.requested = Some(view);
                true
            };
            (selection.current.clone(), start)
        };
        if start {
            let target = Arc::downgrade(self);
            let source = Arc::clone(source);
            let submitted =
                Executor::lane(Role::Compute).submit_with(Priority::Demand, move |cancel| {
                    let _guard = SelectGuard(std::sync::Weak::clone(&target));
                    let mut view = view;
                    loop {
                        if cancel.cancelled() {
                            break;
                        }
                        let mesh = lod.select(&source, TARGET_PIXELS, |bounds| view.error(bounds));
                        let Some(shared) = target.upgrade() else {
                            break;
                        };
                        let Some(next) = shared.complete_selection(view, mesh) else {
                            break;
                        };
                        view = next;
                    }
                });
            match submitted {
                Ok(job) => {
                    *self.select_job.lock_or_reset(|job| *job = None) = Some(job);
                }
                Err(fault) => {
                    let mut selection = self.selection.lock_or_reset(poisoned_selection);
                    selection.failed = true;
                    selection.running = false;
                    grana_base::alert!("{fault}");
                }
            }
        }
        current
            .map(|(_, mesh)| mesh)
            .unwrap_or_else(|| LodMesh::base(Arc::clone(source)))
    }

    fn complete_selection(&self, view: LodView, selection: LodSelection) -> Option<LodView> {
        let key = selection.key();
        let mesh = LodMesh {
            mesh: Arc::new(selection.into_mesh()),
            key,
        };
        let mut selection = self.selection.lock_or_reset(poisoned_selection);
        if selection.requested == Some(view) {
            let unchanged = selection
                .current
                .as_ref()
                .is_some_and(|(installed, held)| *installed == view && held.key() == key);
            if !unchanged {
                selection.current = Some((view, mesh));
                self.revision.fetch_add(1, Ordering::AcqRel);
            }
            selection.requested = None;
            selection.running = false;
            return None;
        }
        match selection.requested {
            Some(requested) => Some(requested),
            None => {
                selection.running = false;
                None
            }
        }
    }
}

impl Default for SharedLod {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SharedLod {
    fn drop(&mut self) {
        if let Ok(job) = self.build_job.get_mut()
            && let Some(job) = job.take()
        {
            job.cancel();
        }
        if let Ok(job) = self.select_job.get_mut()
            && let Some(job) = job.take()
        {
            job.cancel();
        }
    }
}

impl std::fmt::Debug for SharedLod {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SharedLod")
            .field("ready", &self.ready())
            .field("failed", &self.failed())
            .field("revision", &self.revision())
            .field("bytes", &self.bytes())
            .finish()
    }
}
