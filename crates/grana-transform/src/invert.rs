use grana_base::sync::Cancel;
use grana_image::{Error, Image};
use grana_warp::Warp;

pub(crate) struct Inversion {
    masks: Vec<Vec<Vec<bool>>>,
}

impl Inversion {
    pub(crate) fn measure(image: &Image, threshold: f64, cancel: &Cancel) -> Result<Self, Error> {
        let pyramid = image.pyramid();
        let extent = pyramid.level(0).extent();
        let mut masks = Vec::with_capacity(pyramid.frame_count() as usize);
        for frame in 0..pyramid.frame_count() {
            let mut channels = Vec::with_capacity(pyramid.channel_count());
            for channel in 0..pyramid.channel_count() {
                let no_data = pyramid.channels()[channel].no_data();
                let mut slices = Vec::with_capacity(extent.z() as usize);
                for slice in 0..extent.z() {
                    if cancel.cancelled() {
                        return Err(Error::Resolved {
                            detail: "the transform was cancelled".to_string(),
                        });
                    }
                    let ranges = [0..extent.x(), 0..extent.y(), slice..slice + 1];
                    let data = image.read_region(frame, 0, channel, &ranges, &Warp::IDENTITY)?;
                    let mut sum = 0.0f64;
                    let mut count = 0u64;
                    data.for_each_present_wide(no_data, |value| {
                        if value.is_finite() {
                            sum += value;
                            count += 1;
                        }
                    });
                    slices.push(count > 0 && sum / count as f64 > threshold);
                }
                channels.push(slices);
            }
            masks.push(channels);
        }
        Ok(Self { masks })
    }

    pub(crate) fn flips(&self, frame: u32, channel: usize, slice: u32) -> bool {
        self.masks[frame as usize][channel][slice as usize]
    }
}
