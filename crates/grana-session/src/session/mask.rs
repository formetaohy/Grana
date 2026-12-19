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

    pub(super) fn update_analysis_channels(&mut self) {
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
        self.channels = Some(Arc::new(Channels::analysis(image, scene)));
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

    pub(super) fn add_set_distance_channel(&mut self, set: ObjectSetId) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let prepared = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            let Some(object) = scene.objects.get(set) else {
                self.notices.say(Message::error(Notice::NoDetectedObjects));
                return;
            };
            if scene.dataset.channels().get(object.channel()).is_none() {
                self.notices
                    .say(Message::error(Notice::DistanceChannelSource));
                return;
            }
            (
                scene.unique_channel_name(&format!("{} distance", object.name())),
                object.color(),
                object.channel(),
                default_distance(scene),
            )
        };
        let (name, tint, source, max_distance) = prepared;
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => scene.add_derived(DerivedSpec::distance_from_set(
                set,
                source,
                name.clone(),
                tint,
                max_distance,
            )),
            None => return,
        };
        match outcome {
            Ok(_) => {
                self.relayout_channels();
                self.notices
                    .say(Message::info(Notice::DistanceChannel(name)));
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                name,
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn add_distance_channel(&mut self, source: usize) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let prepared = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            let Some(info) = scene.dataset.channels().get(source) else {
                self.notices
                    .say(Message::error(Notice::DistanceChannelSource));
                return;
            };
            if !matches!(
                info.semantics(),
                VoxelSemantics::Presence | VoxelSemantics::Label
            ) {
                self.notices
                    .say(Message::error(Notice::DistanceChannelSource));
                return;
            }
            (
                scene.unique_channel_name(&format!("{} distance", info.name())),
                info.tint(),
                default_distance(scene),
            )
        };
        let (name, tint, max_distance) = prepared;
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => scene.add_derived(DerivedSpec::distanced(
                source,
                name.clone(),
                tint,
                max_distance,
            )),
            None => return,
        };
        match outcome {
            Ok(_) => {
                self.relayout_channels();
                self.notices
                    .say(Message::info(Notice::DistanceChannel(name)));
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                name,
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn set_distance_channel(&mut self, channel: usize, max_distance: f32) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => scene.set_distance(channel, max_distance),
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

    pub(super) fn add_threshold_channel(&mut self, source: usize, threshold: f32) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(info) = scene.dataset.channels().get(source) else {
            self.notices
                .say(Message::error(Notice::ThresholdChannelMissing));
            return;
        };
        if info.intensity().span() <= 0.0 {
            self.notices
                .say(Message::error(Notice::ChannelIntensityRangeThreshold));
            return;
        }
        let name = scene.unique_channel_name(&format!("{} threshold", info.name()));
        let tint = info.tint();
        let source_name = info.name().to_string();
        if !threshold.is_finite() {
            self.notices.say(Message::error(Notice::fault(
                grana_i18n::Fault::ThresholdValue { name },
            )));
            return;
        }
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        let subject = name.clone();
        match scene.add_derived(DerivedSpec::thresholded(source, name, tint, threshold)) {
            Ok(channel) => {
                let name = scene.dataset.channels()[channel].name().to_string();
                self.relayout_channels();
                self.notices
                    .say(Message::info(Notice::ThresholdChannel(name, source_name)));
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                subject,
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn add_median_channel(&mut self, source: usize, radius: f32) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(info) = scene.dataset.channels().get(source) else {
            self.notices
                .say(Message::error(Notice::MedianChannelMissing));
            return;
        };
        let name = scene.unique_channel_name(&format!("{} median", info.name()));
        let tint = info.tint();
        let intensity = if info.intensity().span() > 0.0 {
            info.intensity()
        } else {
            Intensity::new(0.0, 1.0)
        };
        let source_name = info.name().to_string();
        if !(radius.is_finite() && radius > 0.0) {
            self.notices.say(Message::error(Notice::fault(
                grana_i18n::Fault::MedianRadius { name },
            )));
            return;
        }
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        let subject = name.clone();
        match scene.add_derived(DerivedSpec::median_filtered(
            source, name, tint, intensity, radius,
        )) {
            Ok(channel) => {
                let name = scene.dataset.channels()[channel].name().to_string();
                self.relayout_channels();
                self.notices
                    .say(Message::info(Notice::MedianChannel(name, source_name)));
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                subject,
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn add_morphology_channel(
        &mut self,
        source: usize,
        kind: grana_scene::MorphologyKind,
        radius: f32,
    ) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let prepared = (|| {
            let scene = self.document.scene.as_ref()?;
            let info = scene.dataset.channels().get(source)?;
            let suffix = match kind {
                grana_scene::MorphologyKind::Dilate => "dilated",
                grana_scene::MorphologyKind::Erode => "eroded",
                grana_scene::MorphologyKind::Open => "opened",
                grana_scene::MorphologyKind::Close => "closed",
                grana_scene::MorphologyKind::TopHat => "top hat",
                grana_scene::MorphologyKind::BlackHat => "black hat",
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
                return Some((name, info.tint(), intensity, info.name().to_string(), false));
            }
            Some((name, info.tint(), intensity, info.name().to_string(), true))
        })();
        let Some((name, tint, intensity, source_name, valid)) = prepared else {
            self.notices
                .say(Message::error(Notice::MorphologyChannelMissing));
            return;
        };
        if !valid {
            self.notices.say(Message::error(Notice::fault(
                grana_i18n::Fault::MorphologyRadius { name },
            )));
            return;
        }
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        let subject = name.clone();
        match scene.add_derived(DerivedSpec::morphological(
            kind, source, name, tint, intensity, radius,
        )) {
            Ok(channel) => {
                let name = scene.dataset.channels()[channel].name().to_string();
                self.relayout_channels();
                self.notices
                    .say(Message::info(Notice::MorphologyChannel(name, source_name)));
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                subject,
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn set_morphology_channel(&mut self, channel: usize, radius: f32) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => scene.set_morphology(channel, radius),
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

    pub(super) fn add_enhance_channel(
        &mut self,
        source: usize,
        kind: grana_scene::EnhanceKind,
        sigma: f32,
    ) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let prepared = (|| {
            let scene = self.document.scene.as_ref()?;
            let info = scene.dataset.channels().get(source)?;
            let suffix = match kind {
                grana_scene::EnhanceKind::Gradient => "gradient",
                grana_scene::EnhanceKind::Tubeness => "tubeness",
                grana_scene::EnhanceKind::Dog => "band-pass",
            };
            let name = scene.unique_channel_name(&format!("{} {suffix}", info.name()));
            let tint = info.tint();
            let source_name = info.name().to_string();
            Some((name, tint, source_name))
        })();
        let Some((name, tint, source_name)) = prepared else {
            self.notices
                .say(Message::error(Notice::EnhanceChannelMissing));
            return;
        };
        let valid = self.document.scene.as_ref().is_some_and(|scene| {
            grana_scene::enhancement_halo(sigma, scene.dataset.spacing(), scene.dataset.extent())
                .is_some()
        });
        if !valid {
            self.notices.say(Message::error(Notice::fault(
                grana_i18n::Fault::EnhanceSigma { name },
            )));
            return;
        }
        match kind {
            grana_scene::EnhanceKind::Tubeness => {
                let outcome = match self.document.scene.as_mut() {
                    Some(scene) => scene.add_derived(grana_scene::DerivedSpec::enhanced(
                        kind,
                        source,
                        name.clone(),
                        tint,
                        grana_volume::Intensity::new(0.0, 1.0),
                        sigma,
                    )),
                    None => return,
                };
                match outcome {
                    Ok(_) => {
                        self.relayout_channels();
                        self.notices
                            .say(Message::info(Notice::TubenessChannel(name, source_name)));
                    }
                    Err(detail) => self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        name,
                        Notice::fault(detail),
                    ))),
                }
            }
            grana_scene::EnhanceKind::Gradient | grana_scene::EnhanceKind::Dog => {
                let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
                    self.notices
                        .say(Message::error(Notice::OpenDatasetEnhancingChannel));
                    return;
                };
                let requested = name.clone();
                let task = calibrate(Arc::clone(&channels), move |channels, cancel| {
                    channels
                        .enhancement_range(kind, &requested, source, sigma, cancel)
                        .map_err(grana_i18n::Fault::from)
                });
                self.notices
                    .say(Message::info(Notice::CalibratingEnhance(name.clone())));
                self.tasks.start_channel(PendingChannel::AddEnhance {
                    channels,
                    source,
                    name,
                    tint,
                    kind,
                    sigma,
                    task,
                });
            }
        }
    }

    pub(super) fn set_enhance_channel(&mut self, channel: usize, sigma: f32) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let info = (|| {
            let scene = self.document.scene.as_ref()?;
            let index = channel.checked_sub(scene.base_channels())?;
            let spec = scene.derived().get(index)?.spec();
            let enhancement = spec.operation().enhancement()?;
            Some((enhancement.kind(), spec.source(), spec.name().to_string()))
        })();
        let Some((kind, source, name)) = info else {
            let name = self.channel_name(channel);
            self.notices.say(Message::error(Notice::context(
                What::Applying,
                name.clone(),
                Notice::fault(grana_i18n::Fault::OperatorKind { name }),
            )));
            return;
        };
        let valid = self.document.scene.as_ref().is_some_and(|scene| {
            grana_scene::enhancement_halo(sigma, scene.dataset.spacing(), scene.dataset.extent())
                .is_some()
        });
        if !valid {
            self.notices.say(Message::error(Notice::fault(
                grana_i18n::Fault::EnhanceSigma { name },
            )));
            return;
        }
        match kind {
            grana_scene::EnhanceKind::Tubeness => {
                let outcome = self
                    .document
                    .scene
                    .as_mut()
                    .map(|scene| scene.set_enhancement(channel, sigma, None));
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
            grana_scene::EnhanceKind::Gradient | grana_scene::EnhanceKind::Dog => {
                let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
                    self.notices
                        .say(Message::error(Notice::OpenDatasetEnhancingChannel));
                    return;
                };
                let requested = name.clone();
                let task = calibrate(Arc::clone(&channels), move |channels, cancel| {
                    channels
                        .enhancement_range(kind, &requested, source, sigma, cancel)
                        .map_err(grana_i18n::Fault::from)
                });
                self.tasks.start_channel(PendingChannel::SetEnhance {
                    channels,
                    channel,
                    source,
                    kind,
                    sigma,
                    task,
                });
            }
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

    pub(super) fn set_threshold_channel(&mut self, channel: usize, threshold: f32) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => scene.set_threshold(channel, threshold),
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

    pub(super) fn set_median_channel(&mut self, channel: usize, radius: f32) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => scene.set_median(channel, radius),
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
            PendingChannel::AddEnhance {
                source,
                name,
                tint,
                kind,
                sigma,
                ..
            } => {
                let Some(scene) = self.document.scene.as_mut() else {
                    return true;
                };
                let source_name = scene
                    .dataset
                    .channels()
                    .get(source)
                    .map_or_else(String::new, |channel| channel.name().to_string());
                match scene.add_derived(grana_scene::DerivedSpec::enhanced(
                    kind,
                    source,
                    name.clone(),
                    tint,
                    intensity,
                    sigma,
                )) {
                    Ok(_) => {
                        self.relayout_channels();
                        let notice = match kind {
                            grana_scene::EnhanceKind::Gradient => {
                                Notice::GradientChannel(name, source_name)
                            }
                            grana_scene::EnhanceKind::Dog => Notice::DogChannel(name, source_name),
                            grana_scene::EnhanceKind::Tubeness => {
                                unreachable!("tubeness installs without calibration")
                            }
                        };
                        self.notices.say(Message::info(notice));
                    }
                    Err(detail) => self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        name,
                        Notice::fault(detail),
                    ))),
                }
            }
            PendingChannel::SetEnhance {
                channel,
                source,
                kind,
                sigma,
                ..
            } => {
                let held = self.document.scene.as_ref().is_some_and(|scene| {
                    channel
                        .checked_sub(scene.base_channels())
                        .and_then(|index| scene.derived().get(index))
                        .is_some_and(|entry| {
                            let spec = entry.spec();
                            spec.source() == source
                                && spec
                                    .operation()
                                    .enhancement()
                                    .is_some_and(|enhancement| enhancement.kind() == kind)
                        })
                });
                if !held {
                    self.notices.say(Message::error(
                        Notice::EnhanceChannelChangedWhileCalibrating,
                    ));
                    return true;
                }
                let outcome = self
                    .document
                    .scene
                    .as_mut()
                    .map(|scene| scene.set_enhancement(channel, sigma, Some(intensity)));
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
