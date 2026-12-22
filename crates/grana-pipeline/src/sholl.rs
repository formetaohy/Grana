use grana_core::Space;
use grana_measure::{Unit, csv, header_of};
use grana_object::Sholl;
use grana_scene::{ObjectFrame, ObjectSetId, Scene};

struct Sample {
    time: u32,
    object: u32,
    sholl: Sholl,
}

pub struct Sweep {
    step: f32,
    space: Space,
    samples: Vec<Sample>,
}

impl Sweep {
    pub fn step(&self) -> f32 {
        self.step
    }

    pub fn space(&self) -> Space {
        self.space
    }

    pub fn objects(&self) -> usize {
        self.samples.len()
    }

    pub fn shells(&self) -> usize {
        self.samples
            .iter()
            .map(|sample| sample.sholl.radii().len())
            .max()
            .unwrap_or(0)
    }

    pub fn summary(&self) -> Vec<(f32, f32, f32, f32)> {
        let shells = self.shells();
        let count = self.samples.len() as f32;
        (0..shells)
            .map(|shell| {
                let values = self
                    .samples
                    .iter()
                    .map(|sample| {
                        sample
                            .sholl
                            .intersections()
                            .get(shell)
                            .map_or(0.0, |count| *count as f32)
                    })
                    .collect::<Vec<_>>();
                let mean = values.iter().sum::<f32>() / count;
                let variance = values
                    .iter()
                    .map(|value| (value - mean) * (value - mean))
                    .sum::<f32>()
                    / count;
                let deviation = variance.sqrt() / count.sqrt();
                (
                    (shell + 1) as f32 * self.step,
                    mean,
                    (mean - deviation).max(0.0),
                    mean + deviation,
                )
            })
            .collect()
    }

    pub fn text(&self) -> String {
        let radius = header_of("radius_um", Unit::length(self.space));
        let mut text = csv::line(&["frame", "object", &radius, "intersections"]);
        for sample in &self.samples {
            let frame = (sample.time + 1).to_string();
            let object = sample.object.to_string();
            for (radius, intersections) in sample
                .sholl
                .radii()
                .iter()
                .zip(sample.sholl.intersections())
            {
                let radius = format!("{radius:.4}");
                let intersections = intersections.to_string();
                text.push_str(&csv::line(&[&frame, &object, &radius, &intersections]));
            }
        }
        text
    }
}

pub fn sweep(scene: &Scene, set: ObjectSetId) -> Result<Option<Sweep>, grana_base::fault::Fault> {
    let Some(object) = scene.objects.get(set) else {
        return Ok(None);
    };
    let step = object.sholl_step();
    let mut samples = Vec::new();
    for time in 0..object.frame_count() {
        let Some(frame) = object.frame_shared(time)? else {
            continue;
        };
        let ObjectFrame::Filaments(filaments) = frame.as_ref() else {
            return Ok(None);
        };
        for (index, skeleton) in filaments.skeletons().iter().enumerate() {
            let Some(sholl) = skeleton.sholl(step) else {
                continue;
            };
            samples.push(Sample {
                time,
                object: filaments
                    .id(index)
                    .expect("every filament of a frame carries its id")
                    .raw(),
                sholl,
            });
        }
    }
    Ok(Some(Sweep {
        step,
        space: scene.space(),
        samples,
    }))
}
