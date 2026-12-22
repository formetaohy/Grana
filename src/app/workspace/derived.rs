use grana_core::{ChannelInfo, Intensity, VoxelSemantics};
use grana_scene::{BooleanOperator, DerivedSpec, EnhanceKind, MorphologyKind, Scene, Term};

use crate::app::workspace::Fault;
use crate::app::workspace::state::Workspace;

impl Workspace {
    fn scene_ref(&self) -> Result<&Scene, Fault> {
        self.scene()
            .ok_or_else(|| Fault::external("no dataset is open".to_string()))
    }

    pub(crate) fn add_smooth_channel(&mut self, source: usize, sigma: f32) -> Result<(), Fault> {
        let scene = self.scene_ref()?;
        let info = scene
            .dataset
            .channels()
            .get(source)
            .ok_or_else(|| Fault::external(format!("channel {source} does not exist")))?;
        if info.intensity().span() <= 0.0 {
            return Err(Fault::external(format!(
                "the channel {} has no intensity range to smooth",
                info.name()
            )));
        }
        let name = scene.unique_channel_name(&format!("{} smoothed", info.name()));
        let spec = DerivedSpec::smoothed(source, name, info.tint(), info.intensity(), sigma);
        self.scene_mut()
            .expect("the scene was checked")
            .add_derived(spec)?;
        self.relayout_channels();
        Ok(())
    }

    pub(crate) fn add_threshold_channel(
        &mut self,
        source: usize,
        threshold: f32,
    ) -> Result<(), Fault> {
        let scene = self.scene_ref()?;
        let info = scene
            .dataset
            .channels()
            .get(source)
            .ok_or_else(|| Fault::external(format!("channel {source} does not exist")))?;
        if info.intensity().span() <= 0.0 {
            return Err(Fault::external(format!(
                "the channel {} has no intensity range to threshold",
                info.name()
            )));
        }
        if !threshold.is_finite() {
            return Err(Fault::ThresholdValue {
                name: info.name().to_string(),
            });
        }
        let name = scene.unique_channel_name(&format!("{} threshold", info.name()));
        let spec = DerivedSpec::thresholded(source, name, info.tint(), threshold);
        self.scene_mut()
            .expect("the scene was checked")
            .add_derived(spec)?;
        self.relayout_channels();
        Ok(())
    }

    pub(crate) fn add_median_channel(&mut self, source: usize, radius: f32) -> Result<(), Fault> {
        let scene = self.scene_ref()?;
        let info = scene
            .dataset
            .channels()
            .get(source)
            .ok_or_else(|| Fault::external(format!("channel {source} does not exist")))?;
        let intensity = if info.intensity().span() > 0.0 {
            info.intensity()
        } else {
            Intensity::new(0.0, 1.0)
        };
        if !(radius.is_finite() && radius > 0.0) {
            return Err(Fault::MedianRadius {
                name: info.name().to_string(),
            });
        }
        let name = scene.unique_channel_name(&format!("{} median", info.name()));
        let spec = DerivedSpec::median_filtered(source, name, info.tint(), intensity, radius);
        self.scene_mut()
            .expect("the scene was checked")
            .add_derived(spec)?;
        self.relayout_channels();
        Ok(())
    }

    pub(crate) fn add_morphology_channel(
        &mut self,
        source: usize,
        kind: MorphologyKind,
        radius: f32,
    ) -> Result<(), Fault> {
        let scene = self.scene_ref()?;
        let info = scene
            .dataset
            .channels()
            .get(source)
            .ok_or_else(|| Fault::external(format!("channel {source} does not exist")))?;
        let suffix = match kind {
            MorphologyKind::Dilate => "dilated",
            MorphologyKind::Erode => "eroded",
            MorphologyKind::Open => "opened",
            MorphologyKind::Close => "closed",
            MorphologyKind::TopHat => "top hat",
            MorphologyKind::BlackHat => "black hat",
        };
        let name = scene.unique_channel_name(&format!("{} {suffix}", info.name()));
        let intensity = if kind.subtracts() {
            let span = info.intensity().span();
            Intensity::new(0.0, if span > 0.0 { span } else { 1.0 })
        } else if info.intensity().span() > 0.0 {
            info.intensity()
        } else {
            Intensity::new(0.0, 1.0)
        };
        if grana_scene::morphology_halo(
            kind,
            radius,
            scene.dataset.spacing(),
            scene.dataset.extent(),
        )
        .is_none()
        {
            return Err(Fault::MorphologyRadius { name });
        }
        let spec = DerivedSpec::morphological(kind, source, name, info.tint(), intensity, radius);
        self.scene_mut()
            .expect("the scene was checked")
            .add_derived(spec)?;
        self.relayout_channels();
        Ok(())
    }

    pub(crate) fn add_enhance_channel(
        &mut self,
        source: usize,
        kind: EnhanceKind,
        sigma: f32,
    ) -> Result<(), Fault> {
        let scene = self.scene_ref()?;
        let info = scene
            .dataset
            .channels()
            .get(source)
            .ok_or_else(|| Fault::external(format!("channel {source} does not exist")))?;
        let suffix = match kind {
            EnhanceKind::Gradient => "gradient",
            EnhanceKind::Tubeness => "tubeness",
            EnhanceKind::Dog => "band-pass",
        };
        let name = scene.unique_channel_name(&format!("{} {suffix}", info.name()));
        if grana_scene::enhancement_halo(sigma, scene.dataset.spacing(), scene.dataset.extent())
            .is_none()
        {
            return Err(Fault::EnhanceSigma { name });
        }
        let intensity = match kind {
            EnhanceKind::Tubeness => Intensity::new(0.0, 1.0),
            EnhanceKind::Gradient | EnhanceKind::Dog => {
                let channels = self
                    .analysis_channels()
                    .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
                channels
                    .enhancement_range(kind, &name, source, sigma, &grana_base::sync::Cancel::new())
                    .map_err(Fault::from)?
            }
        };
        let spec = DerivedSpec::enhanced(kind, source, name, info.tint(), intensity, sigma);
        self.scene_mut()
            .expect("the scene was checked")
            .add_derived(spec)?;
        self.relayout_channels();
        Ok(())
    }

    pub(crate) fn add_background_channel(
        &mut self,
        source: usize,
        radius: f32,
    ) -> Result<(), Fault> {
        let scene = self.scene_ref()?;
        let info = scene
            .dataset
            .channels()
            .get(source)
            .ok_or_else(|| Fault::external(format!("channel {source} does not exist")))?;
        let name = scene.unique_channel_name(&format!("{} background removed", info.name()));
        let max = info.intensity().max().max(0.0);
        let intensity = Intensity::new(0.0, if max > 0.0 { max } else { 1.0 });
        let spec = DerivedSpec::background_subtracted(source, name, info.tint(), intensity, radius);
        self.scene_mut()
            .expect("the scene was checked")
            .add_derived(spec)?;
        self.relayout_channels();
        Ok(())
    }

    pub(crate) fn add_ratio_channel(
        &mut self,
        numerator: usize,
        denominator: usize,
    ) -> Result<(), Fault> {
        if numerator == denominator {
            return Err(Fault::external(
                "a ratio channel divides two distinct channels".to_string(),
            ));
        }
        let (tint, name) =
            {
                let scene = self.scene_ref()?;
                let up = scene.dataset.channels().get(numerator).ok_or_else(|| {
                    Fault::external(format!("channel {numerator} does not exist"))
                })?;
                let down = scene.dataset.channels().get(denominator).ok_or_else(|| {
                    Fault::external(format!("channel {denominator} does not exist"))
                })?;
                let name = scene.unique_channel_name(&format!("{} / {}", up.name(), down.name()));
                (mixed_tint(&[up.tint(), down.tint()]), name)
            };
        let channels = self
            .analysis_channels()
            .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
        let intensity = channels
            .ratio_range(numerator, denominator, &grana_base::sync::Cancel::new())
            .map_err(Fault::from)?;
        let spec = DerivedSpec::ratio(numerator, denominator, name, tint, intensity);
        self.scene_mut()
            .expect("the scene was checked")
            .add_derived(spec)?;
        self.relayout_channels();
        Ok(())
    }

    pub(crate) fn add_arithmetic_channel(
        &mut self,
        terms: Vec<Term>,
        offset: f32,
    ) -> Result<(), Fault> {
        let (name, tint) = {
            let scene = self.scene_ref()?;
            let operands = arithmetic_operands(scene.dataset.channels(), &terms, offset)
                .ok_or_else(|| {
                    Fault::external(
                        "a linear channel sums named channels with finite coefficients".to_string(),
                    )
                })?;
            let name = scene.unique_channel_name(&arithmetic_name(&operands));
            let tints = operands
                .iter()
                .map(|(info, _)| info.tint())
                .collect::<Vec<_>>();
            (name, mixed_tint(&tints))
        };
        let channels = self
            .analysis_channels()
            .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
        let intensity = channels
            .linear_range(&terms, offset, &grana_base::sync::Cancel::new())
            .map_err(Fault::from)?;
        let spec = DerivedSpec::linear(terms, offset, name, tint, intensity);
        self.scene_mut()
            .expect("the scene was checked")
            .add_derived(spec)?;
        self.relayout_channels();
        Ok(())
    }

    pub(crate) fn add_boolean_channel(
        &mut self,
        operator: BooleanOperator,
        operands: Vec<usize>,
    ) -> Result<(), Fault> {
        let (name, tint) = {
            let scene = self.scene_ref()?;
            let held = presence_channels(scene.dataset.channels(), &operands).ok_or_else(|| {
                Fault::external(
                    "a boolean channel combines at least two presence channels".to_string(),
                )
            })?;
            let name = scene.unique_channel_name(&boolean_name(operator, &held));
            let tints = held.iter().map(|info| info.tint()).collect::<Vec<_>>();
            (name, mixed_tint(&tints))
        };
        let spec = DerivedSpec::boolean(operator, operands, name, tint);
        self.scene_mut()
            .expect("the scene was checked")
            .add_derived(spec)?;
        self.relayout_channels();
        Ok(())
    }

    pub(crate) fn add_distance_channel(&mut self, source: usize) -> Result<(), Fault> {
        let (name, tint, max_distance) = {
            let scene = self.scene_ref()?;
            let info = scene
                .dataset
                .channels()
                .get(source)
                .ok_or_else(|| Fault::external(format!("channel {source} does not exist")))?;
            if !matches!(
                info.semantics(),
                VoxelSemantics::Presence | VoxelSemantics::Label
            ) {
                return Err(Fault::external(format!(
                    "the channel {} is not a presence or label channel",
                    info.name()
                )));
            }
            (
                scene.unique_channel_name(&format!("{} distance", info.name())),
                info.tint(),
                default_distance(scene),
            )
        };
        let spec = DerivedSpec::distanced(source, name, tint, max_distance);
        self.scene_mut()
            .expect("the scene was checked")
            .add_derived(spec)?;
        self.relayout_channels();
        Ok(())
    }

    pub(crate) fn add_bleach_channel(&mut self, source: usize) -> Result<(), Fault> {
        let (name, tint, drifts) = {
            let scene = self.scene_ref()?;
            if source >= scene.base_channels() {
                return Err(Fault::external(
                    "bleach correction normalizes a stored channel".to_string(),
                ));
            }
            let info = scene
                .dataset
                .channels()
                .get(source)
                .ok_or_else(|| Fault::external(format!("channel {source} does not exist")))?;
            if info.intensity().span() <= 0.0 {
                return Err(Fault::external(format!(
                    "the channel {} has no intensity range to normalize",
                    info.name()
                )));
            }
            (
                scene.unique_channel_name(&format!("{} bleached", info.name())),
                info.tint(),
                scene.drifts().clone(),
            )
        };
        let channels = self
            .analysis_channels()
            .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
        let intensity = channels
            .bleach_range(source, &drifts)
            .map_err(Fault::from)?;
        let spec = DerivedSpec::bleached(source, name, tint, intensity);
        self.scene_mut()
            .expect("the scene was checked")
            .add_derived(spec)?;
        self.relayout_channels();
        Ok(())
    }

    pub(crate) fn remove_derived_channel(&mut self, channel: usize) -> Result<(), Fault> {
        self.scene_mut()
            .ok_or_else(|| Fault::external("no dataset is open".to_string()))?
            .remove_derived(channel)?;
        self.relayout_channels();
        Ok(())
    }
}

fn presence_channels<'a>(
    channels: &'a [ChannelInfo],
    operands: &[usize],
) -> Option<Vec<&'a ChannelInfo>> {
    if operands.len() < 2 {
        return None;
    }
    let held = operands
        .iter()
        .map(|operand| channels.get(*operand))
        .collect::<Option<Vec<&ChannelInfo>>>()?;
    held.iter()
        .all(|info| info.semantics() == VoxelSemantics::Presence)
        .then_some(held)
}

fn arithmetic_operands<'a>(
    channels: &'a [ChannelInfo],
    terms: &[Term],
    offset: f32,
) -> Option<Vec<(&'a ChannelInfo, f32)>> {
    if !offset.is_finite() || terms.is_empty() || grana_scene::linear_is_identity(terms, offset) {
        return None;
    }
    terms
        .iter()
        .map(|term| {
            channels
                .get(term.channel())
                .map(|info| (info, term.coefficient()))
        })
        .collect::<Option<Vec<(&ChannelInfo, f32)>>>()
}

fn arithmetic_name(operands: &[(&ChannelInfo, f32)]) -> String {
    let mut name = String::new();
    for (index, (info, coefficient)) in operands.iter().enumerate() {
        let negative = coefficient.is_sign_negative();
        match (index, negative) {
            (0, false) => {}
            (0, true) => name.push_str("- "),
            (_, false) => name.push_str(" + "),
            (_, true) => name.push_str(" - "),
        }
        let magnitude = coefficient.abs();
        if (magnitude - 1.0).abs() > f32::EPSILON {
            name.push_str(&format!("{magnitude} "));
        }
        name.push_str(info.name());
    }
    name
}

fn boolean_name(operator: BooleanOperator, operands: &[&ChannelInfo]) -> String {
    let word = match operator {
        BooleanOperator::And => "and",
        BooleanOperator::Or => "or",
    };
    operands
        .iter()
        .map(|info| info.name())
        .collect::<Vec<&str>>()
        .join(&format!(" {word} "))
}

fn default_distance(scene: &Scene) -> f32 {
    let limit = scene.distance_limit();
    let voxel = scene.dataset.spacing().min_element();
    (voxel * 8.0).min(limit)
}

fn mixed_tint(tints: &[[f32; 3]]) -> [f32; 3] {
    assert!(
        !tints.is_empty(),
        "a derived channel mixes the tints of the channels it reads"
    );
    [0, 1, 2].map(|axis| {
        (tints.iter().map(|tint| tint[axis]).sum::<f32>() / tints.len() as f32).clamp(0.0, 1.0)
    })
}
