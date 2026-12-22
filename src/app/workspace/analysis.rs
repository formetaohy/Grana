use grana_base::sync::Cancel;
use grana_pipeline::replay::{Env as ReplayEnv, ReplayError, Work, plan};
use grana_scene::{ObjectSetId, Scene};

use crate::app::workspace::Fault;
use crate::app::workspace::state::Workspace;

impl Workspace {
    pub(crate) fn detect(&mut self, set: ObjectSetId) -> Result<(), Fault> {
        let root = self
            .scene()
            .and_then(|scene| scene.detection_root(set))
            .ok_or_else(|| Fault::external("the object set left the scene".to_string()))?;
        let channels = self
            .analysis_channels()
            .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
        let store = self.store();
        let env = ReplayEnv {
            channels: &channels,
            store: &store,
            workers: 0,
            memory: None,
            path: None,
            group: None,
            output: None,
        };
        let work = {
            let scene = self
                .scene()
                .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
            plan::detect(scene, &env, root).map_err(ReplayError::into_fault)?
        };
        let scene = self
            .scene_mut()
            .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
        plan::begin_detect(scene, root)?;
        run_work(scene, &work)
    }

    pub(crate) fn track(&mut self, set: ObjectSetId) -> Result<(), Fault> {
        let work = {
            let scene = self
                .scene()
                .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
            plan::track(scene, set).map_err(ReplayError::into_fault)?
        };
        let Some(work) = work else {
            return Ok(());
        };
        let scene = self
            .scene_mut()
            .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
        run_work(scene, &work)
    }
}

fn run_work(scene: &mut Scene, work: &Work) -> Result<(), Fault> {
    let cancel = Cancel::new();
    let mut failure = None;
    work.run(&cancel, &mut |event| {
        if failure.is_some() {
            return;
        }
        if let Err(fault) = work.apply(scene, event) {
            failure = Some(fault);
        }
    })?;
    if let Some(fault) = failure {
        return Err(fault);
    }
    work.settle(scene)?;
    Ok(())
}
