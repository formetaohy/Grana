use grana_base::sync::Cancel;

use grana_analysis::localization::LocalizationSpec;
use grana_core::Region;
use grana_scene::{ObjectSetId, Revision};

use super::localization_window::LocalizationWindow;
use crate::event::Event;
use grana_base::fault::Fault;

pub struct LocalizationReportRequest {
    set: ObjectSetId,
    revision: Revision,
    window: LocalizationWindow,
    spec: LocalizationSpec,
    region: Option<Region>,
    pixel: f32,
    grouped: bool,
}

impl LocalizationReportRequest {
    pub fn new(
        set: ObjectSetId,
        revision: Revision,
        window: LocalizationWindow,
        spec: LocalizationSpec,
        region: Option<Region>,
        pixel: f32,
        grouped: bool,
    ) -> Self {
        assert!(
            !window.is_empty(),
            "a localization report names the frames of its range"
        );
        assert!(
            pixel.is_finite() && pixel > 0.0,
            "a localization report knows its positive camera pixel"
        );
        Self {
            set,
            revision,
            window,
            spec,
            region,
            pixel,
            grouped,
        }
    }
}

pub fn localization_report(
    request: LocalizationReportRequest,
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let LocalizationReportRequest {
        set,
        revision,
        window,
        spec,
        region,
        pixel,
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
    let Some(found) = grana_analysis::localization::localization_report(
        &window,
        spec,
        pixel,
        grouped,
        region,
        &mut report,
    )?
    else {
        sink(Event::Done);
        return Ok(());
    };
    if cancel.cancelled() {
        sink(Event::Done);
        return Ok(());
    }
    sink(Event::LocalizationReport {
        set,
        revision,
        report: Box::new(found),
    });
    sink(Event::Done);
    Ok(())
}
