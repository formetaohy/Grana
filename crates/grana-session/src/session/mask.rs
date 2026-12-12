use grana_i18n::what::What;
use grana_pipeline::Channels;
use grana_scene::{BooleanOperator, BooleanSpec, DerivedSpec, ObjectSetId, Operation, Term};
use grana_volume::{ChannelInfo, ChannelSet, Damage, Intensity, VoxelSemantics};

use super::derived::{PendingChannel, calibrate};

use super::*;

use grana_i18n::notice::Notice;
impl Session {
    pub(super) fn install_channels(&mut self) {
        let Some(image) = self
            .source
            .as_ref()
            .and_then(Loader::channels)
            .map(|channels| channels.image_shared())
        else {
            return;
        };
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        let render = Channels::render(Arc::clone(&image), scene);
        self.channels = Some(Arc::new(Channels::analysis(image, scene)));
        if let Some(loader) = self.source.as_ref() {
            loader.set_channels(render);
        }
    }

    pub(super) fn add_mask_channel(&mut self, set: ObjectSetId) {
        if self.recipe.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayBuildsOwnMask));
            return;
        }
        let name = {
            let Some(scene) = self.scene.as_mut() else {
                return;
            };
            let channel = if scene.selected < scene.base_channels() {
                scene.selected
            } else {
                scene
                    .objects
                    .get(set)
                    .map_or(scene.selected, |object| object.channel())
            };
            match scene.add_mask(set, channel) {
                Ok(channel) => scene.dataset.channels()[channel].name().to_string(),
                Err(detail) => {
                    self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        self.object_name(set),
                        Notice::fault(detail),
                    )));
                    return;
                }
            }
        };
        self.relayout_channels();
        self.notices
            .say(Message::info(Notice::MaskedChannelCounts(name)));
    }

    pub(super) fn add_restore_channel(&mut self, source: usize, psf: Psf, iterations: u32) -> bool {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return false;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices
                .say(Message::error(Notice::OpenDatasetRestoring));
            return false;
        };
        let (fundus, name) = {
            let Some(scene) = self.scene.as_mut() else {
                return false;
            };
            if source >= scene.base_channels() {
                self.notices
                    .say(Message::error(Notice::RestoredChannelRestoresStoredChannel));
                return false;
            }
            let fundus = scene.dataset.channels()[source].clone();
            let name = scene.unique_channel_name(&format!("{} restored", fundus.name()));
            (fundus, name)
        };
        let restoring = psf.clone();
        let task = calibrate(Arc::clone(&channels), move |channels| {
            channels
                .restored_range(source, restoring, iterations)
                .map_err(grana_i18n::Fault::from)
        });
        self.notices
            .say(Message::info(Notice::CalibratingRestored(name.clone())));
        self.tasks.start_channel(PendingChannel::AddRestore {
            channels,
            source,
            name,
            tint: fundus.tint(),
            psf,
            iterations,
            task,
        });
        true
    }

    pub(super) fn add_smooth_channel(&mut self, source: usize, sigma: f32) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        let Some(info) = scene.dataset.channels().get(source) else {
            self.notices
                .say(Message::error(Notice::SmoothedChannelMissing));
            return;
        };
        if info.intensity().span() <= 0.0 {
            self.notices
                .say(Message::error(Notice::ChannelIntensityRangeSmooth));
            return;
        }
        let name = scene.unique_channel_name(&format!("{} smoothed", info.name()));
        let tint = info.tint();
        let intensity = info.intensity();
        let source_name = info.name().to_string();
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        let subject = name.clone();
        match scene.add_derived(DerivedSpec::smoothed(source, name, tint, intensity, sigma)) {
            Ok(channel) => {
                let name = scene.dataset.channels()[channel].name().to_string();
                self.relayout_channels();
                self.notices
                    .say(Message::info(Notice::SmoothedChannel(name, source_name)));
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                subject,
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn add_background_channel(&mut self, source: usize, radius: f32) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        let Some(info) = scene.dataset.channels().get(source) else {
            self.notices
                .say(Message::error(Notice::BackgroundChannelMissing));
            return;
        };
        let name = scene.unique_channel_name(&format!("{} background removed", info.name()));
        let tint = info.tint();
        let source_name = info.name().to_string();
        let max = info.intensity().max().max(0.0);
        let intensity = Intensity::new(0.0, if max > 0.0 { max } else { 1.0 });
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        let subject = name.clone();
        match scene.add_derived(DerivedSpec::background_subtracted(
            source, name, tint, intensity, radius,
        )) {
            Ok(channel) => {
                let name = scene.dataset.channels()[channel].name().to_string();
                self.relayout_channels();
                self.notices
                    .say(Message::info(Notice::BackgroundChannel(name, source_name)));
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                subject,
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn add_ratio_channel(&mut self, numerator: usize, denominator: usize) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        if numerator == denominator {
            self.notices
                .say(Message::error(Notice::RatioChannelDividesTwoDistinct));
            return;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices
                .say(Message::error(Notice::OpenDatasetDerivingRatioChannel));
            return;
        };
        let (up, down, name) = {
            let Some(scene) = self.scene.as_mut() else {
                return;
            };
            let (Some(up), Some(down)) = (
                scene.dataset.channels().get(numerator).cloned(),
                scene.dataset.channels().get(denominator).cloned(),
            ) else {
                self.notices
                    .say(Message::error(Notice::RatioChannelsMissing));
                return;
            };
            let name = scene.unique_channel_name(&format!("{} / {}", up.name(), down.name()));
            (up, down, name)
        };
        let tint = mixed_tint(&[up.tint(), down.tint()]);
        let task = calibrate(Arc::clone(&channels), move |channels| {
            channels
                .ratio_range(numerator, denominator)
                .map_err(grana_i18n::Fault::from)
        });
        self.notices
            .say(Message::info(Notice::CalibratingRatio(name.clone())));
        self.tasks.start_channel(PendingChannel::AddRatio {
            channels,
            numerator,
            denominator,
            name,
            tint,
            task,
        });
    }

    pub(super) fn add_arithmetic_channel(&mut self, terms: Vec<Term>, offset: f32) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices
                .say(Message::error(Notice::OpenDatasetDerivingChannelArithmetic));
            return;
        };
        let prepared = (|| {
            let scene = self.scene.as_ref()?;
            let operands = arithmetic_operands(scene.dataset.channels(), &terms, offset)?;
            let name = scene.unique_channel_name(&arithmetic_name(&operands));
            let tints = operands
                .iter()
                .map(|(info, _)| info.tint())
                .collect::<Vec<[f32; 3]>>();
            Some((name, mixed_tint(&tints)))
        })();
        let Some((name, tint)) = prepared else {
            self.notices
                .say(Message::error(Notice::LinearChannelSumsChannelsNames));
            return;
        };
        let requested = terms.clone();
        let task = calibrate(Arc::clone(&channels), move |channels| {
            channels
                .linear_range(&requested, offset)
                .map_err(grana_i18n::Fault::from)
        });
        self.notices
            .say(Message::info(Notice::CalibratingLinear(name.clone())));
        self.tasks.start_channel(PendingChannel::AddArithmetic {
            channels,
            terms,
            offset,
            name,
            tint,
            task,
        });
    }

    pub(super) fn set_arithmetic_channel(&mut self, channel: usize, terms: Vec<Term>, offset: f32) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices
                .say(Message::error(Notice::OpenDatasetDerivingChannelArithmetic));
            return;
        };
        let valid = (|| {
            let scene = self.scene.as_ref()?;
            let index = channel.checked_sub(scene.base_channels())?;
            scene.derived().get(index)?.spec().operation().linear()?;
            if terms.is_empty() || grana_scene::linear_is_identity(&terms, offset) {
                return None;
            }
            let held = scene.dataset.channels();
            if terms
                .iter()
                .any(|term| term.channel() >= channel || held.get(term.channel()).is_none())
            {
                return None;
            }
            Some(scene.derived()[index].spec().name().to_string())
        })();
        let Some(name) = valid else {
            self.notices
                .say(Message::error(Notice::LinearChannelSumsEarlierChannels));
            return;
        };
        let requested = terms.clone();
        let task = calibrate(Arc::clone(&channels), move |channels| {
            channels
                .linear_range(&requested, offset)
                .map_err(grana_i18n::Fault::from)
        });
        self.tasks.start_channel(PendingChannel::SetArithmetic {
            channels,
            channel,
            name,
            terms,
            offset,
            task,
        });
    }

    pub(super) fn add_boolean_channel(&mut self, operator: BooleanOperator, operands: Vec<usize>) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let prepared = (|| {
            let scene = self.scene.as_ref()?;
            let held = presence_channels(scene.dataset.channels(), &operands)?;
            let name = scene.unique_channel_name(&boolean_name(operator, &held));
            let tints = held
                .iter()
                .map(|info| info.tint())
                .collect::<Vec<[f32; 3]>>();
            Some((name, mixed_tint(&tints)))
        })();
        let Some((name, tint)) = prepared else {
            self.notices
                .say(Message::error(Notice::BooleanChannelCombinesTwoPresence));
            return;
        };
        let outcome = match self.scene.as_mut() {
            Some(scene) => {
                scene.add_derived(DerivedSpec::boolean(operator, operands, name.clone(), tint))
            }
            None => return,
        };
        match outcome {
            Ok(_) => {
                self.relayout_channels();
                self.notices
                    .say(Message::info(Notice::BooleanChannel(name)));
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                name,
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn set_boolean_channel(
        &mut self,
        channel: usize,
        operator: BooleanOperator,
        operands: Vec<usize>,
    ) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let valid = (|| {
            let scene = self.scene.as_ref()?;
            let index = channel.checked_sub(scene.base_channels())?;
            scene.derived().get(index)?.spec().operation().boolean()?;
            if operands.iter().any(|operand| *operand >= channel) {
                return None;
            }
            presence_channels(scene.dataset.channels(), &operands)?;
            Some(())
        })();
        if valid.is_none() {
            self.notices
                .say(Message::error(Notice::BooleanChannelCombinesTwoEarlier));
            return;
        }
        let outcome = self.scene.as_mut().map(|scene| {
            scene.set_operation(
                channel,
                Operation::Boolean(BooleanSpec::new(operator, operands)),
                None,
            )
        });
        match outcome {
            Some(Ok(true)) => self.relayout_channels(),
            Some(Ok(false)) => {}
            Some(Err(detail)) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(detail),
            ))),
            None => {}
        }
    }

    pub(super) fn add_bleach_channel(&mut self, source: usize) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices
                .say(Message::error(Notice::OpenDatasetCorrectingBleaching));
            return;
        };
        if self
            .scene
            .as_ref()
            .is_some_and(|scene| source >= scene.base_channels())
        {
            self.notices.say(Message::error(
                Notice::BleachCorrectionNormalizesStoredChannel,
            ));
            return;
        }
        let prepared = (|| {
            let scene = self.scene.as_ref()?;
            let info = scene.dataset.channels().get(source)?;
            if info.intensity().span() <= 0.0 {
                return None;
            }
            let name = scene.unique_channel_name(&format!("{} bleached", info.name()));
            Some((
                name,
                info.tint(),
                info.name().to_string(),
                scene.drifts().clone(),
            ))
        })();
        let Some((name, tint, source_name, drifts)) = prepared else {
            self.notices
                .say(Message::error(Notice::ChannelIntensityRangeNormalize));
            return;
        };
        let task = calibrate(Arc::clone(&channels), move |channels| {
            channels
                .bleach_range(source, &drifts)
                .map_err(grana_i18n::Fault::from)
        });
        self.notices
            .say(Message::info(Notice::NormalizingBleach(source_name)));
        self.tasks.start_channel(PendingChannel::AddBleach {
            channels,
            source,
            name,
            tint,
            task,
        });
    }

    pub(super) fn set_smooth_channel(&mut self, channel: usize, sigma: f32) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = match self.scene.as_mut() {
            Some(scene) => scene.set_smooth(channel, sigma),
            None => return,
        };
        match outcome {
            Ok(true) => self.relayout_channels(),
            Ok(false) => {}
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn set_background_channel(&mut self, channel: usize, radius: f32) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = match self.scene.as_mut() {
            Some(scene) => scene.set_background(channel, radius),
            None => return,
        };
        match outcome {
            Ok(true) => self.relayout_channels(),
            Ok(false) => {}
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn set_ratio_channel(&mut self, channel: usize, denominator: usize) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(numerator) = self.scene.as_ref().and_then(|scene| {
            scene
                .derived()
                .get(channel.checked_sub(scene.base_channels())?)
                .map(|entry| entry.spec().source())
        }) else {
            self.notices
                .say(Message::error(Notice::RatioChannelMissing));
            return;
        };
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices
                .say(Message::error(Notice::OpenDatasetDerivingRatioChannel));
            return;
        };
        let task = calibrate(Arc::clone(&channels), move |channels| {
            channels
                .ratio_range(numerator, denominator)
                .map_err(grana_i18n::Fault::from)
        });
        self.tasks.start_channel(PendingChannel::SetRatio {
            channels,
            channel,
            numerator,
            denominator,
            task,
        });
    }

    pub(super) fn set_restore_channel(&mut self, channel: usize, psf: Psf, iterations: u32) {
        if self.recipe.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = match self.scene.as_mut() {
            Some(scene) => scene.set_restore(channel, psf, iterations),
            None => return,
        };
        match outcome {
            Ok(true) => self.relayout_channels(),
            Ok(false) => {}
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn sync_channels(&mut self) {
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        if self
            .channels
            .as_ref()
            .is_none_or(|channels| !channels.matches(scene))
        {
            self.install_channels();
        }
    }

    pub(super) fn relayout_channels(&mut self) {
        self.mask_stamps.clear();
        self.mask_extents.clear();
        self.install_channels();
        self.reload_streamed();
    }

    pub(super) fn remove_derived_channel(&mut self, channel: usize) {
        if self.recipe.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayKeepsMaskChannels));
            return;
        }
        let removed = {
            let Some(scene) = self.scene.as_mut() else {
                return;
            };
            match scene.remove_derived(channel) {
                Ok(()) => true,
                Err(detail) => {
                    self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        self.channel_name(channel),
                        Notice::fault(detail),
                    )));
                    false
                }
            }
        };
        if removed {
            self.relayout_channels();
        }
    }

    pub(super) fn refresh_masks(&mut self) -> bool {
        let Some(scene) = self.scene.as_mut() else {
            self.mask_stamps.clear();
            self.mask_extents.clear();
            return false;
        };
        scene.sync_masks();
        let stamps = scene.mask_stamps();
        if stamps.len() != self.mask_stamps.len() {
            self.mask_stamps = stamps;
            match scene.mask_extents(scene.time()) {
                Ok(extents) => self.mask_extents = extents,
                Err(fault) => self.notices.say(Message::error(Notice::fault(fault))),
            }
            return false;
        }
        let mut changed = ChannelSet::NONE;
        for (index, (held, stamp)) in self.mask_stamps.iter().zip(&stamps).enumerate() {
            if held != stamp {
                changed = changed.with(scene.base_channels() + index);
            }
        }
        if changed.is_empty() {
            return false;
        }
        self.mask_stamps = stamps;
        let time = scene.time();
        let extents = match scene.mask_extents(time) {
            Ok(extents) => extents,
            Err(fault) => {
                self.notices.say(Message::error(Notice::fault(fault)));
                return false;
            }
        };
        let channels = scene.damaged_channels(changed);
        let damage = scene
            .mask_damage(channels, &extents, &self.mask_extents)
            .and_then(|region| Damage::new(region, channels));
        self.mask_extents = extents;
        match damage {
            Some(damage) => {
                self.damages.push(damage);
                self.discard_streamed();
            }
            None => self.reload_streamed(),
        }
        true
    }

    pub(super) fn finish_channel(
        &mut self,
        pending: PendingChannel,
        outcome: Result<Intensity, Fault>,
    ) {
        match outcome {
            Ok(intensity) => {
                let current = self.source.as_ref().and_then(Loader::channels);
                match current {
                    Some(current) if current.layout() == pending.channels().layout() => {
                        self.accept_channel(pending, intensity);
                    }
                    _ => {
                        self.notices
                            .say(Message::info(Notice::DerivedChannelFinishedAfterChannels));
                    }
                }
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.dataset_name(),
                Notice::fault(detail),
            ))),
        }
    }

    fn accept_channel(&mut self, pending: PendingChannel, intensity: Intensity) {
        let Some(recording) = self.begin_change(Edit::new(Action::Derived)) else {
            return;
        };
        self.install_channel(pending, intensity);
        self.commit_edit(recording);
    }

    fn install_channel(&mut self, pending: PendingChannel, intensity: Intensity) {
        match pending {
            PendingChannel::AddRestore {
                source,
                name,
                tint,
                psf,
                iterations,
                ..
            } => {
                let Some(scene) = self.scene.as_mut() else {
                    return;
                };
                let fundus = scene
                    .dataset
                    .channels()
                    .get(source)
                    .map_or_else(String::new, |channel| channel.name().to_string());
                match scene.add_derived(DerivedSpec::restored(
                    source,
                    name.clone(),
                    tint,
                    intensity,
                    psf,
                    iterations,
                )) {
                    Ok(_) => {
                        self.relayout_channels();
                        self.notices
                            .say(Message::info(Notice::RestoredChannel(name, fundus)));
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::context(
                            What::Applying,
                            name,
                            Notice::fault(detail),
                        )));
                    }
                }
            }
            PendingChannel::AddRatio {
                numerator,
                denominator,
                name,
                tint,
                ..
            } => {
                let Some(scene) = self.scene.as_mut() else {
                    return;
                };
                let names = (
                    scene
                        .dataset
                        .channels()
                        .get(numerator)
                        .map(|channel| channel.name().to_string()),
                    scene
                        .dataset
                        .channels()
                        .get(denominator)
                        .map(|channel| channel.name().to_string()),
                );
                let (Some(up), Some(down)) = names else {
                    self.notices
                        .say(Message::error(Notice::RatioChannelsMissing));
                    return;
                };
                match scene.add_derived(DerivedSpec::ratio(
                    numerator,
                    denominator,
                    name.clone(),
                    tint,
                    intensity,
                )) {
                    Ok(_) => {
                        self.relayout_channels();
                        self.notices
                            .say(Message::info(Notice::RatioChannel(name, up, down)));
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::context(
                            What::Applying,
                            name,
                            Notice::fault(detail),
                        )));
                    }
                }
            }
            PendingChannel::AddBleach {
                source, name, tint, ..
            } => {
                let Some(scene) = self.scene.as_mut() else {
                    return;
                };
                let fundus = scene
                    .dataset
                    .channels()
                    .get(source)
                    .map_or_else(String::new, |channel| channel.name().to_string());
                match scene.add_derived(DerivedSpec::bleached(
                    source,
                    name.clone(),
                    tint,
                    intensity,
                )) {
                    Ok(_) => {
                        self.relayout_channels();
                        self.notices
                            .say(Message::info(Notice::BleachChannel(name, fundus)));
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::context(
                            What::Applying,
                            name,
                            Notice::fault(detail),
                        )));
                    }
                }
            }
            PendingChannel::SetRatio {
                channel,
                numerator,
                denominator,
                ..
            } => {
                let source = self.scene.as_ref().and_then(|scene| {
                    channel
                        .checked_sub(scene.base_channels())
                        .and_then(|index| scene.derived().get(index))
                        .map(|entry| entry.spec().source())
                });
                if source != Some(numerator) {
                    self.notices
                        .say(Message::error(Notice::RatioChannelChangedWhileCalibrating));
                    return;
                }
                let outcome = self
                    .scene
                    .as_mut()
                    .map(|scene| scene.set_ratio(channel, denominator, intensity));
                match outcome {
                    Some(Ok(true)) => self.relayout_channels(),
                    Some(Ok(false)) => {}
                    Some(Err(detail)) => self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        self.channel_name(channel),
                        Notice::fault(detail),
                    ))),
                    None => {}
                }
            }
            PendingChannel::AddArithmetic {
                terms,
                offset,
                name,
                tint,
                ..
            } => {
                let Some(scene) = self.scene.as_mut() else {
                    return;
                };
                match scene.add_derived(DerivedSpec::linear(
                    terms,
                    offset,
                    name.clone(),
                    tint,
                    intensity,
                )) {
                    Ok(_) => {
                        self.relayout_channels();
                        self.notices.say(Message::info(Notice::LinearChannel(name)));
                    }
                    Err(detail) => self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        name,
                        Notice::fault(detail),
                    ))),
                }
            }
            PendingChannel::SetArithmetic {
                channel,
                name,
                terms,
                offset,
                ..
            } => {
                let held = self.scene.as_ref().is_some_and(|scene| {
                    channel
                        .checked_sub(scene.base_channels())
                        .and_then(|index| scene.derived().get(index))
                        .is_some_and(|entry| {
                            entry.spec().name() == name
                                && entry.spec().operation().linear().is_some()
                        })
                });
                if !held {
                    self.notices
                        .say(Message::error(Notice::LinearChannelChangedWhileCalibrating));
                    return;
                }
                let outcome = self.scene.as_mut().map(|scene| {
                    scene.set_operation(
                        channel,
                        Operation::Linear(grana_scene::LinearSpec::new(terms, offset)),
                        Some(intensity),
                    )
                });
                match outcome {
                    Some(Ok(true)) => self.relayout_channels(),
                    Some(Ok(false)) => {}
                    Some(Err(detail)) => self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        self.channel_name(channel),
                        Notice::fault(detail),
                    ))),
                    None => {}
                }
            }
        }
    }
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

fn mixed_tint(tints: &[[f32; 3]]) -> [f32; 3] {
    assert!(
        !tints.is_empty(),
        "a derived channel mixes the tints of the channels it reads"
    );
    [0, 1, 2].map(|axis| {
        (tints.iter().map(|tint| tint[axis]).sum::<f32>() / tints.len() as f32).clamp(0.0, 1.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_volume::Statistics;

    fn channel(name: &str) -> ChannelInfo {
        ChannelInfo::new(
            name,
            [0.5, 0.5, 0.5],
            Statistics::of(Intensity::new(0.0, 1.0), 256),
            grana_volume::VoxelFormat::U8,
        )
    }

    fn channels() -> Vec<ChannelInfo> {
        vec![channel("nuclei"), channel("membrane")]
    }

    #[test]
    fn a_single_unit_term_with_an_offset_is_not_the_identity() {
        let channels = channels();
        let terms = vec![Term::new(0, 1.0)];
        assert!(
            arithmetic_operands(&channels, &terms, 0.0).is_none(),
            "a unit coefficient at zero offset duplicates the source channel"
        );
        assert!(
            arithmetic_operands(&channels, &terms, 128.0).is_some(),
            "the offset disambiguates the combination from the source channel"
        );
    }

    #[test]
    fn empty_terms_and_missing_channels_are_rejected() {
        let channels = channels();
        assert!(arithmetic_operands(&channels, &[], 0.0).is_none());
        assert!(
            arithmetic_operands(&channels, &[Term::new(2, 1.0)], 0.0).is_none(),
            "a term outside the dataset has no operand"
        );
    }

    #[test]
    fn a_non_finite_offset_is_rejected_before_the_type_boundary() {
        let channels = channels();
        let terms = vec![Term::new(0, 1.0), Term::new(1, -1.0)];
        assert!(arithmetic_operands(&channels, &terms, f32::NAN).is_none());
        assert!(arithmetic_operands(&channels, &terms, f32::INFINITY).is_none());
        assert!(arithmetic_operands(&channels, &terms, 0.0).is_some());
    }

    #[test]
    fn the_operands_resolve_their_channels_and_coefficients() {
        let channels = channels();
        let terms = vec![Term::new(0, 1.0), Term::new(1, -0.5)];
        let operands = arithmetic_operands(&channels, &terms, 0.0).expect("valid terms resolve");
        assert_eq!(operands.len(), 2);
        assert_eq!(operands[0].0.name(), "nuclei");
        assert_eq!(operands[0].1, 1.0);
        assert_eq!(operands[1].0.name(), "membrane");
        assert_eq!(operands[1].1, -0.5);
    }
}
