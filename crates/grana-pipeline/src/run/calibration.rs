use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use grana_calibration::{Settings, calibrate as measure};
use grana_image::Image;

use crate::event::Event;
use grana_i18n::Fault;

pub fn calibrate(
    image: Arc<Image>,
    settings: Settings,
    iterations: u32,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    sink(Event::Progress {
        time: 0,
        done: 0,
        total: 1,
    });
    let calibration = match measure(&image, settings, cancel) {
        Ok(calibration) => calibration,
        Err(grana_calibration::Error::Cancelled) => return Ok(()),
        Err(error) => return Err(Fault::external(error.to_string())),
    };
    let beads = calibration.beads();
    let psf = calibration.psf().clone();
    sink(Event::Progress {
        time: 0,
        done: 1,
        total: 1,
    });
    sink(Event::Calibration {
        source: settings.channel(),
        psf: Box::new(psf),
        beads,
        iterations,
    });
    sink(Event::Done);
    Ok(())
}
