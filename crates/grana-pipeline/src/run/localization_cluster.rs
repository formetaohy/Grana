use grana_base::sync::Cancel;

use grana_analysis::localization::{ClusterSpec, LocalizationFilter};
use grana_scene::{ObjectSetId, Revision};

use super::localization_window::LocalizationWindow;
use crate::event::Event;
use grana_base::fault::Fault;

pub struct LocalizationClusterRequest {
    set: ObjectSetId,
    revision: Revision,
    window: LocalizationWindow,
    spec: ClusterSpec,
    filter: LocalizationFilter,
    grouped: bool,
}

impl LocalizationClusterRequest {
    pub fn new(
        set: ObjectSetId,
        revision: Revision,
        window: LocalizationWindow,
        spec: ClusterSpec,
        filter: LocalizationFilter,
        grouped: bool,
    ) -> Self {
        assert!(
            !window.is_empty(),
            "a molecule clustering names the frames of its range"
        );
        Self {
            set,
            revision,
            window,
            spec,
            filter,
            grouped,
        }
    }
}

pub fn localization_cluster(
    request: LocalizationClusterRequest,
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let LocalizationClusterRequest {
        set,
        revision,
        window,
        spec,
        filter,
        grouped,
    } = request;
    sink(Event::Progress {
        time: 0,
        done: 0,
        total: 0,
    });
    let mut report = |done: usize, total: usize| {
        sink(Event::Progress {
            time: 0,
            done,
            total,
        });
        !cancel.cancelled()
    };
    let Some(clusters) =
        grana_analysis::localization::cluster(&window, spec, filter, grouped, &mut report)?
    else {
        sink(Event::Done);
        return Ok(());
    };
    if cancel.cancelled() {
        sink(Event::Done);
        return Ok(());
    }
    sink(Event::LocalizationClusters {
        set,
        revision,
        clusters: Box::new(clusters),
    });
    sink(Event::Done);
    Ok(())
}
