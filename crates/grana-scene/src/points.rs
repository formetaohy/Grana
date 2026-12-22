use std::sync::{Arc, OnceLock};

use grana_core::{Reach, Space};
use grana_measure::{Child, Frame, FrameSource, Kind, Objects, Points, RelationRow};
use grana_object::{IntensityTable, ObjectId, ObjectIds};
use grana_warp::Warps;

use crate::annotation::AnnotationTag;
use crate::scene::Scene;

pub trait PointSampler: Send + Sync {
    fn sample(
        &self,
        time: u32,
        points: &[[f32; 3]],
        reach: Reach,
        warps: &Warps,
    ) -> Result<IntensityTable, grana_base::fault::Fault>;
}

pub struct PointsSource {
    frames: u32,
    channels: Vec<String>,
    space: Space,
    step: f32,
    sampler: Arc<dyn PointSampler>,
    reach: Reach,
    warps: Vec<Warps>,
    entries: Vec<(Option<u32>, [f32; 3])>,
    fault: OnceLock<grana_base::fault::Fault>,
}

impl PointsSource {
    pub fn new(scene: &Scene, sampler: Arc<dyn PointSampler>, reach: Reach) -> Self {
        let entries = scene
            .annotations
            .iter()
            .filter(|annotation| annotation.visible())
            .filter(|annotation| annotation.kind().tag() == AnnotationTag::Point)
            .map(|annotation| (annotation.frame(), annotation.kind().anchor()))
            .collect();
        Self {
            frames: scene.frame_count(),
            channels: scene
                .dataset
                .channels()
                .iter()
                .map(|channel| channel.name().to_string())
                .collect(),
            space: scene.space(),
            step: scene.dataset.voxel_size().min_element(),
            sampler,
            reach,
            warps: (0..scene.frame_count())
                .map(|time| scene.drift_warps(time))
                .collect(),
            entries,
            fault: OnceLock::new(),
        }
    }

    pub fn fault(&self) -> Option<&grana_base::fault::Fault> {
        self.fault.get()
    }

    fn points(&self, time: u32) -> Points {
        let mut positions = Vec::new();
        let mut ids = Vec::new();
        for (index, (frame, position)) in self.entries.iter().enumerate() {
            if frame.is_none_or(|frame| frame == time) {
                positions.push(*position);
                ids.push(ObjectId::new(
                    u32::try_from(index + 1).expect("a measurement point lies inside the id space"),
                ));
            }
        }
        if positions.is_empty() {
            return self.unsampled();
        }
        let ids = ObjectIds::checked(ids).expect("every measurement point holds its own id");
        match self
            .sampler
            .sample(time, &positions, self.reach, &self.warps[time as usize])
        {
            Ok(intensities) => {
                if intensities.channels() != self.channels.len() {
                    let _ = self
                        .fault
                        .set(grana_base::fault::Fault::PointSamplerChannels {
                            measured: intensities.channels(),
                            channels: self.channels.len(),
                        });
                    return self.unsampled();
                }
                Points::new(Arc::from(positions), ids, intensities)
            }
            Err(fault) => {
                let _ = self.fault.set(fault);
                self.unsampled()
            }
        }
    }

    fn unsampled(&self) -> Points {
        Points::new(
            Arc::from(Vec::new()),
            ObjectIds::empty(),
            IntensityTable::empty(self.channels.len()),
        )
    }
}

impl FrameSource for PointsSource {
    fn frames(&self) -> u32 {
        self.frames
    }

    fn kind(&self) -> Kind {
        Kind::Points
    }

    fn channels(&self) -> &[String] {
        &self.channels
    }

    fn space(&self) -> Space {
        self.space
    }

    fn step(&self) -> f32 {
        self.step
    }

    fn relations(&self) -> Vec<RelationRow<'_>> {
        Vec::new()
    }

    fn children(&self) -> Vec<Child<'_>> {
        Vec::new()
    }

    fn visit(&self, time: u32, visit: &mut dyn FnMut(Frame<'_>)) {
        let points = self.points(time);
        visit(Frame::new(time, Objects::Points(&points), &[], &[]));
    }
}
