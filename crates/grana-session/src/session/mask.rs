use grana_i18n::what::What;
use grana_pipeline::Channels;
use grana_scene::{BooleanOperator, BooleanSpec, DerivedSpec, ObjectSetId, Operation, Term};
use grana_volume::{ChannelInfo, ChannelSet, Damage, Intensity, VoxelSemantics};

use super::derived::{ChannelOutcome, PendingChannel, UnmixedChannel, calibrate};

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
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let render = Channels::render(Arc::clone(&image), scene);
        self.channels = Some(Arc::new(Channels::analysis(image, scene)));
        if let Some(loader) = self.source.as_ref() {
            loader.set_channels(render);
        }
    }

    pub(super) fn add_mask_channel(&mut self, set: ObjectSetId) {
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayBuildsOwnMask));
            return;
        }
        let name = {
            let Some(scene) = self.document.scene.as_mut() else {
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
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return false;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices
                .say(Message::error(Notice::OpenDatasetRestoring));
            return false;
        };
        let (fundus, name) = {
            let Some(scene) = self.document.scene.as_mut() else {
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
        let task = calibrate(Arc::clone(&channels), move |channels, cancel| {
            channels
                .restored_range(source, restoring, iterations, cancel)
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
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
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
        let Some(scene) = self.document.scene.as_mut() else {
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
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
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
        let Some(scene) = self.document.scene.as_mut() else {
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

    pub(super) fn add_plugin_channel(
        &mut self,
        source: usize,
        pinned: grana_plugin_api::Pinned,
        params: Vec<f32>,
    ) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(info) = scene.dataset.channels().get(source) else {
            self.notices
                .say(Message::error(Notice::PluginChannelMissing));
            return;
        };
        if info.intensity().span() <= 0.0 {
            self.notices
                .say(Message::error(Notice::ChannelIntensityRangePlugin));
            return;
        }
        let plugin = pinned.name().to_string();
        let name = scene.unique_channel_name(&format!("{} · {}", info.name(), plugin));
        let tint = info.tint();
        let intensity = if info.intensity().span() > 0.0 {
            info.intensity()
        } else {
            Intensity::new(0.0, 1.0)
        };
        let source_name = info.name().to_string();
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        let subject = name.clone();
        match scene.add_derived(DerivedSpec::processed(
            source, name, tint, intensity, pinned, params,
        )) {
            Ok(channel) => {
                let name = scene.dataset.channels()[channel].name().to_string();
                self.relayout_channels();
                self.notices.say(Message::info(Notice::PluginChannel(
                    name,
                    source_name,
                    plugin,
                )));
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                subject,
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn add_ratio_channel(&mut self, numerator: usize, denominator: usize) {
        if self.replay.is_some() {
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
            let Some(scene) = self.document.scene.as_mut() else {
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
        let task = calibrate(Arc::clone(&channels), move |channels, cancel| {
            channels
                .ratio_range(numerator, denominator, cancel)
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
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices
                .say(Message::error(Notice::OpenDatasetDerivingChannelArithmetic));
            return;
        };
        let prepared = (|| {
            let scene = self.document.scene.as_ref()?;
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
        let task = calibrate(Arc::clone(&channels), move |channels, cancel| {
            channels
                .linear_range(&requested, offset, cancel)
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

    pub(super) fn add_unmixed_channels(&mut self, dyes: Vec<(String, Vec<f32>)>) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices
                .say(Message::error(Notice::OpenDatasetUnmixingChannels));
            return;
        };
        let Some(scene) = self.document.scene.as_ref() else {
            self.notices
                .say(Message::error(Notice::OpenDatasetUnmixingChannels));
            return;
        };
        let prepared = match unmix_rows(&dyes, scene) {
            Ok(rows) => rows,
            Err(notice) => {
                self.notices.say(Message::error(notice));
                return;
            }
        };
        let names = prepared
            .iter()
            .map(|channel| channel.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let requested = prepared
            .iter()
            .map(|channel| channel.terms.clone())
            .collect::<Vec<_>>();
        let task = calibrate(Arc::clone(&channels), move |channels, cancel| {
            requested
                .iter()
                .map(|terms| {
                    channels
                        .linear_range(terms, 0.0, cancel)
                        .map_err(grana_i18n::Fault::from)
                })
                .collect()
        });
        self.notices
            .say(Message::info(Notice::CalibratingUnmix(names)));
        self.tasks.start_channel(PendingChannel::AddUnmix {
            channels,
            rows: prepared,
            task,
        });
    }

    pub(super) fn set_arithmetic_channel(&mut self, channel: usize, terms: Vec<Term>, offset: f32) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices
                .say(Message::error(Notice::OpenDatasetDerivingChannelArithmetic));
            return;
        };
        let valid = (|| {
            let scene = self.document.scene.as_ref()?;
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
        let task = calibrate(Arc::clone(&channels), move |channels, cancel| {
            channels
                .linear_range(&requested, offset, cancel)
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
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let prepared = (|| {
            let scene = self.document.scene.as_ref()?;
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
        let outcome = match self.document.scene.as_mut() {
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
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let valid = (|| {
            let scene = self.document.scene.as_ref()?;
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
        let outcome = self.document.scene.as_mut().map(|scene| {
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
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices
                .say(Message::error(Notice::OpenDatasetCorrectingBleaching));
            return;
        };
        if self
            .document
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
            let scene = self.document.scene.as_ref()?;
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
        let task = calibrate(Arc::clone(&channels), move |channels, _| {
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
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = match self.document.scene.as_mut() {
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

    pub(super) fn set_plugin_channel(&mut self, channel: usize, params: Vec<f32>) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let pinned = (|| {
            let scene = self.document.scene.as_ref()?;
            let index = channel.checked_sub(scene.base_channels())?;
            scene
                .derived()
                .get(index)?
                .spec()
                .operation()
                .plugin()
                .map(|plugin| plugin.pinned().clone())
        })();
        let Some(pinned) = pinned else {
            self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(grana_i18n::Fault::OperatorKind {
                    name: self.channel_name(channel),
                }),
            )));
            return;
        };
        let resolved = match grana_plugin_api::installed()
            .ok_or_else(|| "the plugin runtime is not installed".to_string())
            .and_then(|runtime| {
                runtime
                    .resolve(&pinned, grana_plugin_api::Capability::Channel, &params)
                    .map_err(|error| error.to_string())
            }) {
            Ok(resolved) => resolved,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.channel_name(channel),
                    Notice::fault(grana_i18n::Fault::external(detail)),
                )));
                return;
            }
        };
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => scene.set_plugin_params(channel, resolved),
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
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = match self.document.scene.as_mut() {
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
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(numerator) = self.document.scene.as_ref().and_then(|scene| {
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
        let task = calibrate(Arc::clone(&channels), move |channels, cancel| {
            channels
                .ratio_range(numerator, denominator, cancel)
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
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = match self.document.scene.as_mut() {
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
        let Some(scene) = self.document.scene.as_ref() else {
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
        self.document.mask_stamps.clear();
        self.mask_extents.clear();
        self.install_channels();
        self.reload_streamed();
    }

    pub(super) fn remove_derived_channel(&mut self, channel: usize) {
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayKeepsMaskChannels));
            return;
        }
        let removed = {
            let Some(scene) = self.document.scene.as_mut() else {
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
        let Some(scene) = self.document.scene.as_mut() else {
            self.document.mask_stamps.clear();
            self.mask_extents.clear();
            return false;
        };
        scene.sync_masks();
        let stamps = scene.mask_stamps();
        if stamps.len() != self.document.mask_stamps.len() {
            self.document.mask_stamps = stamps;
            match scene.mask_extents(scene.time()) {
                Ok(extents) => self.mask_extents = extents,
                Err(fault) => self.notices.say(Message::error(Notice::fault(fault))),
            }
            return false;
        }
        let mut changed = ChannelSet::NONE;
        for (index, (held, stamp)) in self.document.mask_stamps.iter().zip(&stamps).enumerate() {
            if held != stamp {
                changed = changed.with(scene.base_channels() + index);
            }
        }
        if changed.is_empty() {
            return false;
        }
        self.document.mask_stamps = stamps;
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
        outcome: Result<ChannelOutcome, Fault>,
    ) {
        match outcome {
            Ok(outcome) => {
                let current = self.source.as_ref().and_then(Loader::channels);
                match current {
                    Some(current) if current.layout() == pending.channels().layout() => {
                        self.accept_channel(pending, outcome);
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

    fn accept_channel(&mut self, pending: PendingChannel, outcome: ChannelOutcome) {
        let Some(recording) = self.begin_change(Edit::new(Action::Derived)) else {
            return;
        };
        if self.install_channel(pending, outcome) {
            self.commit_edit(recording);
        }
    }

    fn install_unmixed(&mut self, rows: Vec<UnmixedChannel>, intensities: Vec<Intensity>) -> bool {
        let Some(scene) = self.document.scene.as_mut() else {
            return false;
        };
        assert_eq!(
            rows.len(),
            intensities.len(),
            "an unmixing calibrates exactly the rows it solves"
        );
        let count = rows.len();
        let mut installed = Vec::with_capacity(count);
        let mut failed = None;
        for (channel, intensity) in rows.into_iter().zip(intensities) {
            let name = channel.name;
            match scene.add_derived(DerivedSpec::linear(
                channel.terms,
                0.0,
                name.clone(),
                channel.tint,
                intensity,
            )) {
                Ok(_) => installed.push(name),
                Err(detail) => {
                    failed = Some((name, detail));
                    break;
                }
            }
        }
        match failed {
            Some((name, detail)) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    name,
                    Notice::fault(detail),
                )));
                false
            }
            None => {
                self.relayout_channels();
                self.notices.say(Message::info(Notice::UnmixedChannels(
                    count,
                    installed.join(", "),
                )));
                true
            }
        }
    }

    fn install_channel(&mut self, pending: PendingChannel, outcome: ChannelOutcome) -> bool {
        let (pending, intensity) = match (pending, outcome) {
            (
                PendingChannel::TrainPixelClassifier {
                    channel,
                    name,
                    spec,
                    ..
                },
                ChannelOutcome::Model(model),
            ) => {
                return self.install_pixel_model(channel, name, &spec, model);
            }
            (PendingChannel::AddUnmix { rows, .. }, ChannelOutcome::Intensities(intensities)) => {
                return self.install_unmixed(rows, intensities);
            }
            (pending, ChannelOutcome::Intensity(intensity)) => (pending, intensity),
            (_, ChannelOutcome::Intensities(_)) | (_, ChannelOutcome::Model(_)) => {
                unreachable!("a calibration answers in the shape its pending channel requested")
            }
        };
        match pending {
            PendingChannel::AddRestore {
                source,
                name,
                tint,
                psf,
                iterations,
                ..
            } => {
                let Some(scene) = self.document.scene.as_mut() else {
                    return true;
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
                let Some(scene) = self.document.scene.as_mut() else {
                    return true;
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
                    return true;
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
                let Some(scene) = self.document.scene.as_mut() else {
                    return true;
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
                let source = self.document.scene.as_ref().and_then(|scene| {
                    channel
                        .checked_sub(scene.base_channels())
                        .and_then(|index| scene.derived().get(index))
                        .map(|entry| entry.spec().source())
                });
                if source != Some(numerator) {
                    self.notices
                        .say(Message::error(Notice::RatioChannelChangedWhileCalibrating));
                    return true;
                }
                let outcome = self
                    .document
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
                let Some(scene) = self.document.scene.as_mut() else {
                    return true;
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
                let held = self.document.scene.as_ref().is_some_and(|scene| {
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
                    return true;
                }
                let outcome = self.document.scene.as_mut().map(|scene| {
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
            PendingChannel::AddUnmix { .. } => {
                unreachable!("an unmixing installs its rows before this match")
            }
            PendingChannel::TrainPixelClassifier { .. } => {
                unreachable!("a pixel classifier installs its model before this match")
            }
        }
        true
    }
}

fn unmix_rows(dyes: &[(String, Vec<f32>)], scene: &Scene) -> Result<Vec<UnmixedChannel>, Notice> {
    if dyes.len() < 2 {
        return Err(Notice::UnmixingSeparatesTwoDyes);
    }
    let base = scene.base_channels();
    if base < 2 {
        return Err(Notice::UnmixingNeedsTwoStoredChannels);
    }
    if dyes.len() > base {
        return Err(Notice::UnmixingSpectraStayInseparable);
    }
    if scene.dataset.channels().len() + dyes.len() > grana_volume::CHANNEL_LIMIT {
        return Err(Notice::fault(Fault::ChannelLimit {
            base: scene.dataset.channels().len() + dyes.len(),
            limit: grana_volume::CHANNEL_LIMIT,
        }));
    }
    if dyes.iter().any(|(name, _)| name.trim().is_empty())
        || dyes
            .iter()
            .enumerate()
            .any(|(index, (name, _))| dyes[..index].iter().any(|(earlier, _)| earlier == name))
    {
        return Err(Notice::UnmixingDyesCarryDistinctNames);
    }
    if dyes.iter().any(|(_, spectra)| {
        spectra.len() != base || spectra.iter().any(|weight| !weight.is_finite())
    }) {
        return Err(Notice::UnmixingSpectraSpanFiniteChannels);
    }
    let unmix = grana_scene::Unmix::new(
        dyes.iter()
            .map(|(name, spectra)| grana_scene::Dye::new(name.clone(), spectra.clone()))
            .collect(),
        base,
    );
    let solved = unmix
        .solve()
        .ok_or(Notice::UnmixingSpectraStayInseparable)?;
    let mut rows = Vec::with_capacity(solved.len());
    for ((dye, _), weights) in dyes.iter().zip(solved) {
        let terms = weights
            .iter()
            .map(|(channel, coefficient)| Term::new(*channel, *coefficient))
            .collect::<Vec<_>>();
        if grana_scene::linear_is_identity(&terms, 0.0) {
            return Err(Notice::UnmixingCopiesStoredChannel);
        }
        let name = scene.unique_channel_name(&format!("{dye} unmixed"));
        if rows.iter().any(|held: &UnmixedChannel| held.name == name) {
            return Err(Notice::UnmixingDyesCarryDistinctNames);
        }
        let tint = grana_display::categorical(rows.len());
        rows.push(UnmixedChannel { name, tint, terms });
    }
    Ok(rows)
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
    use grana_volume::{Spacing, Statistics, Volume, VoxelData};

    fn channel(name: &str) -> ChannelInfo {
        ChannelInfo::new(
            name,
            [0.5, 0.5, 0.5],
            Statistics::of(Intensity::new(0.0, 1.0), 256),
            grana_volume::VoxelFormat::U8,
        )
    }

    fn scene(names: &[&str]) -> Scene {
        let channels = names
            .iter()
            .map(|name| {
                grana_volume::Channel::new(
                    *name,
                    [0.5, 0.5, 0.5],
                    VoxelData::U8(vec![0, 64, 128, 255]),
                )
            })
            .collect();
        let volume = Volume::new(
            grana_volume::Extent::new(4, 1, 1),
            Spacing::new(1.0, 1.0, 1.0),
            channels,
        );
        Scene::new(grana_scene::Dataset::synthetic("test", volume.pyramid()))
    }

    fn dye(name: &str, spectra: &[f32]) -> (String, Vec<f32>) {
        (name.to_string(), spectra.to_vec())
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

    #[test]
    fn unmixing_rejects_a_single_dye() {
        let scene = scene(&["a", "b"]);
        let dyes = vec![dye("dapi", &[1.0, 0.0])];
        assert!(matches!(
            unmix_rows(&dyes, &scene),
            Err(Notice::UnmixingSeparatesTwoDyes)
        ));
    }

    #[test]
    fn unmixing_needs_two_stored_channels() {
        let scene = scene(&["a"]);
        let dyes = vec![dye("dapi", &[1.0]), dye("fitc", &[0.0])];
        assert!(matches!(
            unmix_rows(&dyes, &scene),
            Err(Notice::UnmixingNeedsTwoStoredChannels)
        ));
    }

    #[test]
    fn unmixing_rejects_degenerate_inputs() {
        let scene = scene(&["a", "b"]);
        let duplicated = vec![dye("dapi", &[1.0, 0.5]), dye("dapi", &[0.5, 1.0])];
        assert!(matches!(
            unmix_rows(&duplicated, &scene),
            Err(Notice::UnmixingDyesCarryDistinctNames)
        ));
        let empty = vec![dye(" ", &[1.0, 0.5]), dye("fitc", &[0.5, 1.0])];
        assert!(matches!(
            unmix_rows(&empty, &scene),
            Err(Notice::UnmixingDyesCarryDistinctNames)
        ));
        let nan = vec![dye("dapi", &[f32::NAN, 0.5]), dye("fitc", &[0.5, 1.0])];
        assert!(matches!(
            unmix_rows(&nan, &scene),
            Err(Notice::UnmixingSpectraSpanFiniteChannels)
        ));
        let short = vec![dye("dapi", &[1.0]), dye("fitc", &[0.5, 1.0])];
        assert!(matches!(
            unmix_rows(&short, &scene),
            Err(Notice::UnmixingSpectraSpanFiniteChannels)
        ));
    }

    #[test]
    fn unmixing_rejects_rank_deficient_spectra() {
        let scene = scene(&["a", "b"]);
        let dyes = vec![dye("dapi", &[1.0, 0.5]), dye("fitc", &[2.0, 1.0])];
        assert!(matches!(
            unmix_rows(&dyes, &scene),
            Err(Notice::UnmixingSpectraStayInseparable)
        ));
    }

    #[test]
    fn unmixing_rejects_more_dyes_than_channels() {
        let scene = scene(&["a", "b"]);
        let dyes = vec![
            dye("dapi", &[1.0, 0.0]),
            dye("fitc", &[0.0, 1.0]),
            dye("tritc", &[0.5, 0.5]),
        ];
        assert!(matches!(
            unmix_rows(&dyes, &scene),
            Err(Notice::UnmixingSpectraStayInseparable)
        ));
    }

    #[test]
    fn unmixing_rejects_the_channel_limit() {
        let names = (0..16).map(|index| format!("c{index}")).collect::<Vec<_>>();
        let held = names.iter().map(String::as_str).collect::<Vec<_>>();
        let scene = scene(&held);
        let zero = vec![0.0; 16];
        let mut first = zero.clone();
        first[0] = 1.0;
        let mut second = zero.clone();
        second[1] = 1.0;
        let mut third = zero;
        third[2] = 1.0;
        let dyes = vec![
            dye("dapi", &first),
            dye("fitc", &second),
            dye("tritc", &third),
        ];
        assert!(matches!(
            unmix_rows(&dyes, &scene),
            Err(Notice::Fault(grana_i18n::Fault::ChannelLimit { .. }))
        ));
    }

    #[test]
    fn unmixing_rejects_spectra_that_copy_a_stored_channel() {
        let scene = scene(&["a", "b"]);
        let dyes = vec![dye("dapi", &[1.0, 0.0]), dye("fitc", &[0.5, 1.0])];
        assert!(matches!(
            unmix_rows(&dyes, &scene),
            Err(Notice::UnmixingCopiesStoredChannel)
        ));
    }

    #[test]
    fn unmixing_solves_invertible_spectra_into_named_rows() {
        let scene = scene(&["a", "b"]);
        let dyes = vec![dye("dapi", &[0.9, 0.2]), dye("fitc", &[0.3, 0.8])];
        let rows = unmix_rows(&dyes, &scene).expect("invertible spectra solve");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "dapi unmixed");
        assert_eq!(rows[1].name, "fitc unmixed");
        assert_eq!(rows[0].tint, grana_display::categorical(0));
        assert_eq!(rows[1].tint, grana_display::categorical(1));
        let first = rows[0]
            .terms
            .iter()
            .map(|term| (term.channel(), term.coefficient()))
            .collect::<Vec<_>>();
        let second = rows[1]
            .terms
            .iter()
            .map(|term| (term.channel(), term.coefficient()))
            .collect::<Vec<_>>();
        let epsilon = 1.0e-5;
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].0, 0);
        assert!((first[0].1 - 1.212_121_2).abs() < epsilon);
        assert_eq!(first[1].0, 1);
        assert!((first[1].1 + 0.454_545_46).abs() < epsilon);
        assert_eq!(second.len(), 2);
        assert_eq!(second[0].0, 0);
        assert!((second[0].1 + 0.303_030_3).abs() < epsilon);
        assert_eq!(second[1].0, 1);
        assert!((second[1].1 - 1.363_636_4).abs() < epsilon);
    }

    #[test]
    fn unmixing_uniques_the_derived_channel_names() {
        let scene = scene(&["dapi unmixed", "b"]);
        let dyes = vec![dye("dapi", &[0.9, 0.2]), dye("fitc", &[0.3, 0.8])];
        let rows = unmix_rows(&dyes, &scene).expect("invertible spectra solve");
        assert_eq!(rows[0].name, "dapi unmixed 2");
        assert_eq!(rows[1].name, "fitc unmixed");
    }

    #[test]
    fn an_unmixing_installs_every_dye_in_one_undoable_edit() {
        crate::test_ledger();
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/data/tcyx.ome.zarr");
        if !path.exists() {
            eprintln!("the zarr fixture is absent, skipping");
            return;
        }
        let mut session = Session::new();
        session.execute(crate::Command::OpenPath(path));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while session.scene().is_none() || session.loading().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "the dataset never opened"
            );
            session.poll();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let base = session.scene().expect("the scene is open").base_channels();
        if base < 2 {
            eprintln!("the fixture holds one channel, skipping");
            return;
        }
        let spectra = |first: f32, second: f32| {
            let mut weights = vec![0.0f32; base];
            weights[0] = first;
            weights[1] = second;
            weights
        };
        let dyes = vec![
            ("dapi".to_string(), spectra(0.9, 0.2)),
            ("fitc".to_string(), spectra(0.3, 0.8)),
        ];
        let derived_before = session.scene().expect("the scene is open").derived().len();
        session.execute(crate::Command::UnmixChannels { dyes });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while session.deriving() {
            assert!(
                std::time::Instant::now() < deadline,
                "the unmixing never finished calibrating"
            );
            session.poll();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        session.poll();
        let scene = session.scene().expect("the scene is open");
        assert_eq!(
            scene.derived().len(),
            derived_before + 2,
            "every dye installs its own derived channel"
        );
        let names = scene
            .derived()
            .iter()
            .skip(derived_before)
            .map(|entry| entry.spec().name().to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec!["dapi unmixed".to_string(), "fitc unmixed".to_string()]
        );
        for entry in scene.derived().iter().skip(derived_before) {
            assert!(
                entry.spec().operation().linear().is_some(),
                "an unmixed channel is a linear combination"
            );
        }
        session.execute(crate::Command::Undo);
        let scene = session.scene().expect("the scene is open");
        assert_eq!(
            scene.derived().len(),
            derived_before,
            "one undo removes the whole batch of unmixed channels"
        );
        session.execute(crate::Command::Redo);
        let scene = session.scene().expect("the scene is open");
        assert_eq!(
            scene.derived().len(),
            derived_before + 2,
            "one redo restores the whole batch of unmixed channels"
        );
    }

    fn install_reference_runtime() {
        static RUNTIME: std::sync::Once = std::sync::Once::new();
        RUNTIME.call_once(|| {
            let mut registry = grana_plugin_host::Registry::default();
            registry.register(
                grana_plugin_reference::reference_manifest(),
                grana_plugin_reference::reference_wasm().to_vec(),
            );
            let _ = grana_plugin_api::install(std::sync::Arc::new(registry));
        });
    }

    #[test]
    fn a_plugin_channel_parameters_reedit_through_the_runtime() {
        crate::test_ledger();
        install_reference_runtime();
        let mut session = Session::new();
        session.document.scene = Some(scene(&["chan"]));
        let pinned = grana_plugin_api::Pinned::new(
            "reference",
            grana_plugin_api::Digest::of(grana_plugin_reference::reference_wasm()),
        );
        session.add_plugin_channel(0, pinned.clone(), vec![1.0, 0.0]);
        let params = |session: &Session| {
            session.scene().expect("the scene is open").derived()[0]
                .spec()
                .operation()
                .plugin()
                .expect("the derived channel is a plugin channel")
                .params()
                .to_vec()
        };
        assert_eq!(params(&session), vec![1.0, 0.0]);
        session.execute(crate::Command::SetPluginChannel {
            channel: 1,
            params: vec![2.5],
        });
        assert_eq!(
            params(&session),
            vec![2.5, 0.0],
            "the re-edit fills the offset default and keeps the pin"
        );
        assert_eq!(
            session.scene().expect("the scene is open").derived()[0]
                .spec()
                .operation()
                .plugin()
                .expect("the derived channel is a plugin channel")
                .pinned(),
            &pinned
        );
        session.execute(crate::Command::SetPluginChannel {
            channel: 1,
            params: vec![65.0, 0.0],
        });
        assert_eq!(
            params(&session),
            vec![2.5, 0.0],
            "an out-of-range gain is refused without touching the channel"
        );
        session.execute(crate::Command::Undo);
        assert_eq!(
            params(&session),
            vec![1.0, 0.0],
            "one undo restores the parameters"
        );
        session.execute(crate::Command::Redo);
        assert_eq!(params(&session), vec![2.5, 0.0], "one redo reapplies them");
        session.add_smooth_channel(0, 1.0);
        session.execute(crate::Command::SetPluginChannel {
            channel: 2,
            params: vec![3.0, 0.0],
        });
        let scene = session.scene().expect("the scene is open");
        assert_eq!(
            scene.derived()[1].spec().operation().smooth(),
            Some(1.0),
            "a smoothing channel refuses a plugin parameter edit"
        );
        assert_eq!(params(&session), vec![2.5, 0.0]);
    }

    #[test]
    fn a_plugin_channel_derives_from_the_named_source() {
        crate::test_ledger();
        let mut session = Session::new();
        session.document.scene = Some(scene(&["chan"]));
        let pinned = grana_plugin_api::Pinned::new(
            "reference",
            grana_plugin_api::Digest::of(b"the reference module"),
        );
        session.add_plugin_channel(0, pinned, Vec::new());
        let scene = session.scene().expect("the scene is open");
        assert_eq!(scene.derived().len(), 1);
        assert_eq!(scene.derived()[0].spec().name(), "chan · reference");
        assert!(matches!(
            scene.derived()[0].spec().operation(),
            Operation::Plugin(_)
        ));
    }
}
