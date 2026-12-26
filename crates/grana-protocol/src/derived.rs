use grana_core::{ChannelInfo, Intensity, Spacing};
use grana_optics::{Kernel, MeasuredPsf, Psf, PsfParams};
use grana_scene::{
    DerivedSpec as SceneDerivedSpec, Scene, Term as SceneTerm, mask_info, mask_intensity,
    pixel_classifier_info, presence_info,
};

use crate::stage::Staged;
use crate::{
    BooleanOperator, DerivedSpec, Protocol, ProtocolError, RestoreSpec as ProtocolRestoreSpec,
};

impl Protocol {
    pub fn derived_infos(&self, base: &[ChannelInfo]) -> Result<Vec<ChannelInfo>, ProtocolError> {
        let mut channels = base.to_vec();
        let mut infos = Vec::with_capacity(self.derived().len());
        for spec in self.derived() {
            let source = position(&channels, spec.channel()).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "the derived channel {} derives from the missing channel {}",
                    spec.name(),
                    spec.channel()
                ))
            })?;
            for operand in spec.operands() {
                let Some(at) = position(&channels, operand) else {
                    return Err(ProtocolError::Invalid(format!(
                        "the derived channel {} reads the missing channel {}",
                        spec.name(),
                        operand
                    )));
                };
                if matches!(spec, DerivedSpec::Boolean(_))
                    && channels[at].semantics() != grana_core::VoxelSemantics::Presence
                {
                    return Err(ProtocolError::Invalid(format!(
                        "the boolean channel {} combines the channel {operand}, which carries no presence",
                        spec.name()
                    )));
                }
            }
            if let DerivedSpec::Distance(distance) = spec {
                if let Some(set) = &distance.set {
                    if !self.sets.iter().any(|candidate| candidate.key == *set) {
                        return Err(ProtocolError::Invalid(format!(
                            "the distance channel {} names the missing object set {set}",
                            distance.name
                        )));
                    }
                } else if !matches!(
                    channels[source].semantics(),
                    grana_core::VoxelSemantics::Presence | grana_core::VoxelSemantics::Label
                ) {
                    return Err(ProtocolError::Invalid(format!(
                        "the distance channel {} derives from the channel {}, which carries no label or mask",
                        distance.name, distance.channel
                    )));
                }
            }
            let info = match spec {
                DerivedSpec::Mask(mask) => mask_info(&mask.name, mask.tint, &channels[source]),
                DerivedSpec::Restore(restore) => restore_info(restore),
                DerivedSpec::Smooth(smooth) => {
                    operator_info(&smooth.name, smooth.tint, smooth.intensity)
                }
                DerivedSpec::Threshold(threshold) => presence_info(&threshold.name, threshold.tint),
                DerivedSpec::Median(median) => {
                    operator_info(&median.name, median.tint, median.intensity)
                }
                DerivedSpec::Morphology(morphology) => {
                    if channels[source].semantics() == grana_core::VoxelSemantics::Presence
                        && !morphology.operator.kind().subtracts()
                    {
                        presence_info(&morphology.name, morphology.tint)
                    } else {
                        operator_info(&morphology.name, morphology.tint, morphology.intensity)
                    }
                }
                DerivedSpec::Enhance(enhancement) => {
                    operator_info(&enhancement.name, enhancement.tint, enhancement.intensity)
                }
                DerivedSpec::Background(background) => {
                    operator_info(&background.name, background.tint, background.intensity)
                }
                DerivedSpec::Ratio(ratio) => {
                    operator_info(&ratio.name, ratio.tint, ratio.intensity)
                }
                DerivedSpec::Bleach(bleach) => {
                    operator_info(&bleach.name, bleach.tint, bleach.intensity)
                }
                DerivedSpec::Linear(linear) => {
                    operator_info(&linear.name, linear.tint, linear.intensity)
                }
                DerivedSpec::Stain(stain) => {
                    operator_info(&stain.name, stain.tint, stain.intensity)
                }
                DerivedSpec::Boolean(boolean) => presence_info(&boolean.name, boolean.tint),
                DerivedSpec::Plugin(plugin) => {
                    operator_info(&plugin.name, plugin.tint, plugin.intensity)
                }
                DerivedSpec::PixelClassifier(classifier) => {
                    pixel_classifier_info(&classifier.name, classifier.tint)
                }
                DerivedSpec::Distance(distance) => grana_scene::distance_info(
                    &distance.name,
                    distance.tint,
                    Intensity::new(distance.intensity[0], distance.intensity[1]),
                ),
            };
            channels.push(info.clone());
            infos.push(info);
        }
        Ok(infos)
    }

    pub fn derived_specs(
        &self,
        scene: &Scene,
        staged: &Staged,
    ) -> Result<Vec<SceneDerivedSpec>, ProtocolError> {
        let channels = scene.dataset.channels();
        let base = channels
            .len()
            .checked_sub(self.derived().len())
            .ok_or_else(|| {
                ProtocolError::Invalid(
                    "the scene holds fewer channels than the protocol derives".to_string(),
                )
            })?;
        self.derived()
            .iter()
            .enumerate()
            .map(|(index, spec)| {
                let operand = |name: &str| -> Result<usize, ProtocolError> {
                    let at = position(channels, name).ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "the derived channel {} reads a channel of the dataset that the protocol does not stage",
                            spec.name()
                        ))
                    })?;
                    if at >= base + index {
                        return Err(ProtocolError::Invalid(format!(
                            "the derived channel {} reads a channel that follows it",
                            spec.name()
                        )));
                    }
                    Ok(at)
                };
                let source = operand(spec.channel())?;
                Ok(match spec {
                    DerivedSpec::Mask(mask) => {
                        let position = self
                            .sets()
                            .iter()
                            .position(|set| set.key == mask.set)
                            .ok_or_else(|| {
                                ProtocolError::Invalid(format!(
                                    "the mask channel {} masks an object set that the protocol does not stage",
                                    mask.name
                                ))
                            })?;
                        SceneDerivedSpec::masked(
                            staged.set(position),
                            source,
                            mask.name.clone(),
                            mask.tint,
                            mask_intensity(&channels[source]),
                        )
                    }
                    DerivedSpec::Restore(restore) => SceneDerivedSpec::restored(
                        source,
                        restore.name.clone(),
                        restore.tint,
                        Intensity::new(restore.intensity[0], restore.intensity[1]),
                        psf(restore)?,
                        restore.iterations,
                    ),
                    DerivedSpec::Smooth(smooth) => SceneDerivedSpec::smoothed(
                        source,
                        smooth.name.clone(),
                        smooth.tint,
                        Intensity::new(smooth.intensity[0], smooth.intensity[1]),
                        smooth.sigma,
                    ),
                    DerivedSpec::Threshold(threshold) => SceneDerivedSpec::thresholded(
                        source,
                        threshold.name.clone(),
                        threshold.tint,
                        threshold.threshold,
                    ),
                    DerivedSpec::Median(median) => SceneDerivedSpec::median_filtered(
                        source,
                        median.name.clone(),
                        median.tint,
                        Intensity::new(median.intensity[0], median.intensity[1]),
                        median.radius,
                    ),
                    DerivedSpec::Morphology(morphology) => SceneDerivedSpec::morphological(
                        morphology.operator.kind(),
                        source,
                        morphology.name.clone(),
                        morphology.tint,
                        Intensity::new(morphology.intensity[0], morphology.intensity[1]),
                        morphology.radius,
                    ),
                    DerivedSpec::Enhance(enhancement) => SceneDerivedSpec::enhanced(
                        enhancement.operator.kind(),
                        source,
                        enhancement.name.clone(),
                        enhancement.tint,
                        Intensity::new(enhancement.intensity[0], enhancement.intensity[1]),
                        enhancement.sigma,
                    ),
                    DerivedSpec::Background(background) => {
                        SceneDerivedSpec::background_subtracted(
                            source,
                            background.name.clone(),
                            background.tint,
                            Intensity::new(background.intensity[0], background.intensity[1]),
                            background.radius,
                        )
                    }
                    DerivedSpec::Ratio(ratio) => {
                        let denominator = operand(&ratio.denominator)?;
                        SceneDerivedSpec::ratio(
                            source,
                            denominator,
                            ratio.name.clone(),
                            ratio.tint,
                            Intensity::new(ratio.intensity[0], ratio.intensity[1]),
                        )
                    }
                    DerivedSpec::Bleach(bleach) => SceneDerivedSpec::bleached(
                        source,
                        bleach.name.clone(),
                        bleach.tint,
                        Intensity::new(bleach.intensity[0], bleach.intensity[1]),
                    ),
                    DerivedSpec::Linear(linear) => SceneDerivedSpec::linear(
                        linear
                            .terms
                            .iter()
                            .map(|term| {
                                operand(&term.channel)
                                    .map(|at| SceneTerm::new(at, term.coefficient))
                            })
                            .collect::<Result<Vec<SceneTerm>, ProtocolError>>()?,
                        linear.offset,
                        linear.name.clone(),
                        linear.tint,
                        Intensity::new(linear.intensity[0], linear.intensity[1]),
                    ),
                    DerivedSpec::Stain(stain) => SceneDerivedSpec::stained(
                        stain.stain.kind(),
                        [
                            operand(&stain.channels[0])?,
                            operand(&stain.channels[1])?,
                            operand(&stain.channels[2])?,
                        ],
                        stain.name.clone(),
                        stain.tint,
                        Intensity::new(stain.intensity[0], stain.intensity[1]),
                    ),
                    DerivedSpec::Boolean(boolean) => SceneDerivedSpec::boolean(
                        operator(boolean.operator),
                        boolean
                            .channels
                            .iter()
                            .map(|channel| operand(channel))
                            .collect::<Result<Vec<usize>, ProtocolError>>()?,
                        boolean.name.clone(),
                        boolean.tint,
                    ),
                    DerivedSpec::Distance(distance) => match &distance.set {
                        Some(key) => {
                            let position = self
                                .sets
                                .iter()
                                .position(|set| set.key == *key)
                                .ok_or_else(|| {
                                    ProtocolError::Invalid(format!(
                                        "the distance channel {} names an object set that the protocol does not stage",
                                        distance.name
                                    ))
                                })?;
                            SceneDerivedSpec::distance_from_set(
                                staged.set(position),
                                source,
                                distance.name.clone(),
                                distance.tint,
                                distance.max_distance,
                            )
                        }
                        None => SceneDerivedSpec::distanced(
                            source,
                            distance.name.clone(),
                            distance.tint,
                            distance.max_distance,
                        ),
                    },
                    DerivedSpec::Plugin(plugin) => SceneDerivedSpec::processed(
                        source,
                        plugin.name.clone(),
                        plugin.tint,
                        Intensity::new(plugin.intensity[0], plugin.intensity[1]),
                        grana_plugin_api::Pinned::new(plugin.plugin.clone(), plugin.sha256),
                        plugin.params.clone(),
                    ),
                    DerivedSpec::PixelClassifier(classifier) => {
                        let channels = classifier
                            .channels
                            .iter()
                            .map(|channel| operand(channel))
                            .collect::<Result<Vec<usize>, ProtocolError>>()?;
                        let frames = scene.frame_count();
                        let strokes = classifier
                            .strokes
                            .iter()
                            .filter(|stroke| stroke.frame < frames)
                            .map(|stroke| {
                                let built = if stroke.correction {
                                    grana_scene::PixelStroke::corrected(
                                        stroke.frame,
                                        class(stroke.class),
                                        stroke.radius,
                                        stroke.points.clone(),
                                    )
                                } else {
                                    grana_scene::PixelStroke::new(
                                        stroke.frame,
                                        class(stroke.class),
                                        stroke.radius,
                                        stroke.points.clone(),
                                    )
                                };
                                built.map_err(|fault| {
                                    ProtocolError::Invalid(format!(
                                        "the pixel classifier {} carries a malformed stroke: {fault}",
                                        classifier.name
                                    ))
                                })
                            })
                            .collect::<Result<Vec<grana_scene::PixelStroke>, ProtocolError>>()?;
                        let model = classifier
                            .model
                            .as_ref()
                            .map(|model| {
                                let features = channels.len()
                                    * if classifier.sigma.is_some() { 2 } else { 1 };
                                grana_scene::PixelModel::restore(
                                    features,
                                    classifier.classes.len(),
                                    grana_scene::PixelModelState {
                                        mean: model.mean.clone(),
                                        scale: model.scale.clone(),
                                        weights: model.weights.clone(),
                                        bias: model.bias.clone(),
                                        counts: model
                                            .counts
                                            .iter()
                                            .map(|count| *count as usize)
                                            .collect(),
                                        accuracy: model.accuracy,
                                    },
                                )
                                .map_err(|fault| {
                                    ProtocolError::Invalid(format!(
                                        "the pixel classifier {} carries a malformed model: {fault}",
                                        classifier.name
                                    ))
                                })
                            })
                            .transpose()?;
                        let spec = grana_scene::PixelClassifierSpec::new(
                            channels,
                            classifier.sigma,
                            classifier.classes.clone(),
                            classifier.target,
                            strokes,
                            model,
                        )
                        .and_then(|spec| spec.with_output(classifier.output.output()))
                        .map_err(|fault| {
                            ProtocolError::Invalid(format!(
                                "the pixel classifier {} is malformed: {fault}",
                                classifier.name
                            ))
                        })?;
                        SceneDerivedSpec::pixel_classified(
                            spec,
                            classifier.name.clone(),
                            classifier.tint,
                        )
                    }
                })
            })
            .collect()
    }
}

fn operator(operator: BooleanOperator) -> grana_scene::BooleanOperator {
    match operator {
        BooleanOperator::And => grana_scene::BooleanOperator::And,
        BooleanOperator::Or => grana_scene::BooleanOperator::Or,
    }
}

fn class(class: Option<u32>) -> grana_scene::PixelStrokeClass {
    match class {
        Some(class) => grana_scene::PixelStrokeClass::Class(class),
        None => grana_scene::PixelStrokeClass::Erase,
    }
}

fn position(channels: &[ChannelInfo], name: &str) -> Option<usize> {
    channels.iter().position(|channel| channel.name() == name)
}

fn operator_info(name: &str, tint: [f32; 3], intensity: [f32; 2]) -> ChannelInfo {
    ChannelInfo::declared(
        name,
        tint,
        Intensity::new(intensity[0], intensity[1]),
        grana_core::VoxelFormat::F32,
    )
}

fn restore_info(spec: &ProtocolRestoreSpec) -> ChannelInfo {
    ChannelInfo::declared(
        spec.name.clone(),
        spec.tint,
        Intensity::new(spec.intensity[0], spec.intensity[1]),
        grana_core::VoxelFormat::F32,
    )
}

fn psf(spec: &ProtocolRestoreSpec) -> Result<Psf, ProtocolError> {
    let Some(measured) = &spec.measured else {
        let params = PsfParams::checked(
            spec.numerical_aperture,
            spec.wavelength,
            spec.immersion,
            spec.sample,
            spec.depth,
        )
        .ok_or_else(|| {
            ProtocolError::Invalid(format!(
                "the optics of the restored channel {} lie outside the physical range",
                spec.name
            ))
        })?;
        return Ok(Psf::theoretical(params));
    };
    let invalid = || {
        ProtocolError::Invalid(format!(
            "the measured point spread function of the restored channel {} is malformed",
            spec.name
        ))
    };
    let dims = measured.dims;
    let voxels = (dims[0] as usize) * (dims[1] as usize) * (dims[2] as usize);
    let layers = measured.values.len() / voxels.max(1);
    if voxels == 0
        || measured.values.len() % voxels != 0
        || !(1..=16).contains(&layers)
        || dims
            .iter()
            .any(|extent| *extent % 2 == 0 || !(1..=63).contains(extent))
        || measured
            .values
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
        || measured
            .values
            .chunks(voxels)
            .any(|values| values.iter().sum::<f32>() <= 0.0)
    {
        return Err(invalid());
    }
    let kernels = measured
        .values
        .chunks(voxels)
        .map(|values| Kernel::from_values(dims, values.to_vec()))
        .collect::<Vec<_>>();
    if kernels.is_empty()
        || !measured
            .spacing
            .iter()
            .all(|value| value.is_finite() && *value > 0.0)
    {
        return Err(invalid());
    }
    Ok(Psf::measured(MeasuredPsf::new(
        Spacing::new(
            measured.spacing[0],
            measured.spacing[1],
            measured.spacing[2],
        ),
        kernels,
    )))
}
