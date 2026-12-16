use super::*;
use grana_i18n::what::What;

use grana_i18n::notice::Notice;
pub(super) struct CapturedProtocol {
    pub(super) revision: Revision,
    pub(super) protocol: Protocol,
}

impl Session {
    pub(crate) fn set_protocol(&mut self, protocol: Protocol) {
        self.protocol_text = Some(protocol.summary());
        self.captured = Some(CapturedProtocol {
            revision: self.revision,
            protocol: protocol.clone(),
        });
        self.protocol = Some(protocol);
        self.batch_sweep.clear();
        self.reset_batch_rows();
        self.batch_message = None;
    }

    pub fn replaying(&self) -> bool {
        self.recipe.is_some()
    }

    pub(super) fn capture_protocol(&mut self) {
        match self.protocol_of() {
            Ok(protocol) => self.set_protocol(protocol),
            Err(fault) => self.batch_message = Some(Notice::fault(fault)),
        }
    }

    pub(super) fn captured_protocol(&mut self) -> Option<Protocol> {
        let revision = self.revision;
        if let Some(captured) = self.captured.as_ref()
            && captured.revision == revision
        {
            return Some(captured.protocol.clone());
        }
        match self.protocol_of() {
            Ok(protocol) => {
                self.captured = Some(CapturedProtocol {
                    revision,
                    protocol: protocol.clone(),
                });
                Some(protocol)
            }
            Err(fault) => {
                self.batch_message = Some(Notice::fault(fault));
                None
            }
        }
    }

    pub(super) fn protocol_of(&self) -> Result<Protocol, Fault> {
        let Some(scene) = self.document.scene.as_ref() else {
            return Err(Fault::DatasetBeforeCapture);
        };
        let time = scene.time();
        let protocol = self
            .document
            .current_view
            .as_ref()
            .map(|view| ViewSpec::of(view, time));
        let views = self
            .document
            .views
            .iter()
            .map(|named| NamedViewSpec::of(named.name.clone(), ViewSpec::of(&named.view, time)))
            .collect();
        let protocol = Protocol::capture(
            scene,
            &self.document.measure,
            protocol,
            views,
            self.fingerprint,
            self.protocol.as_ref(),
        )
        .map_err(|error| Fault::external(error.to_string()))?;
        match self.stitch_spec.clone() {
            Some(stitch) => protocol
                .with_stitch(stitch)
                .map_err(|error| Fault::external(error.to_string())),
            None => Ok(protocol),
        }
    }

    pub(super) fn apply_protocol(&mut self) {
        let Some(protocol) = self.protocol.clone() else {
            self.notices
                .say(Message::error(Notice::CaptureOrLoadProtocolFirst));
            return;
        };
        if self.loading.is_some() {
            return;
        }
        if self.source.is_none() || self.document.scene.is_none() {
            self.notices
                .say(Message::error(Notice::OpenDatasetApplyingProtocol));
            return;
        }
        let (draft, staged) = match self.staged_protocol(&protocol) {
            Ok(staged) => staged,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Replaying,
                    self.protocol_name(),
                    Notice::fault(detail),
                )));
                return;
            }
        };
        self.replace_document(draft);
        let sets = staged.sets().to_vec();
        let steps = staged.steps().to_vec();
        self.realign();
        let pairs = match protocol.coloc() {
            Some(coloc) => staged
                .pairs()
                .iter()
                .zip(coloc.pairs())
                .map(|(pair, spec)| {
                    (
                        *pair,
                        ColocThresholds::new(spec.thresholds()[0], spec.thresholds()[1]),
                    )
                })
                .collect::<Vec<_>>(),
            None => Vec::new(),
        };
        let settings = protocol
            .coloc()
            .map_or_else(Default::default, |coloc| coloc.settings());
        self.recipe = Some(Recipe::new(steps, sets, pairs, settings));
        self.drive_recipe();
    }

    fn replace_document(&mut self, draft: Scene) {
        self.discard_analysis();
        self.tasks.clear();
        self.edits.clear();
        self.labels_queue.clear();
        self.labels_failed.clear();
        self.document.measure.reset();
        self.document.history.clear();
        if let Some(scene) = self.document.scene.as_mut() {
            *scene = draft;
        }
        self.document.mask_stamps.clear();
        self.mask_extents.clear();
        self.install_channels();
    }

    fn staged_protocol(&self, protocol: &Protocol) -> Result<(Scene, Staged), Fault> {
        let Some(live) = self.document.scene.as_ref() else {
            return Err(Fault::DatasetBeforeProtocol);
        };
        let base = live.base_channels();
        let infos = protocol
            .derived_infos(&live.dataset.channels()[..base])
            .map_err(|error| Fault::external(error.to_string()))?;
        if base + infos.len() > grana_volume::CHANNEL_LIMIT {
            return Err(Fault::ProtocolChannelLimit {
                derived: infos.len(),
                base,
                limit: grana_volume::CHANNEL_LIMIT,
            });
        }
        let mut draft = Scene::new(live.stored_dataset());
        draft.channels = live.channels.clone();
        draft.selected = live.selected;
        draft.shading = live.shading;
        draft.exposure = live.exposure;
        draft.region = live.region;
        draft.clip = live.clip;
        draft.set_derived_layout(infos)?;
        let staged = protocol
            .stage(&mut draft)
            .map_err(|error| Fault::external(error.to_string()))?;
        let derived = protocol
            .derived_specs(&draft, &staged)
            .map_err(|error| Fault::external(error.to_string()))?;
        draft.bind_derived(derived)?;
        Ok((draft, staged))
    }

    pub(super) fn drive_recipe(&mut self) {
        loop {
            let Some(recipe) = self.recipe.as_ref() else {
                return;
            };
            let step = recipe.step().clone();
            let settings = recipe.settings();
            match step {
                Step::Present => {
                    self.present_recipe();
                    return;
                }
                Step::Drift {
                    channel,
                    reference,
                    warps,
                } => {
                    if let Some(scene) = self.document.scene.as_mut()
                        && let Err(detail) = scene.set_drift(grana_scene::Drift::new(
                            channel,
                            reference,
                            warps.clone(),
                        ))
                    {
                        self.notices.say(Message::error(Notice::fault(detail)));
                    }
                    self.realign();
                    self.advance_step();
                    continue;
                }
                Step::Register { reference, warps } => {
                    if let Some(scene) = self.document.scene.as_mut()
                        && let Err(detail) = scene.set_registration(grana_scene::Registration::new(
                            reference,
                            warps.clone(),
                        ))
                    {
                        self.notices.say(Message::error(Notice::fault(detail)));
                    }
                    self.install_channels();
                    self.realign();
                    self.advance_step();
                    continue;
                }
                Step::Detect {
                    set,
                    mask,
                    mask_radius,
                    filter,
                } => {
                    if let Some(scene) = self.document.scene.as_mut() {
                        scene.set_mask(mask);
                        scene.set_mask_radius(mask_radius);
                        scene.set_mask_filter(filter);
                    }
                    self.start_detect(set);
                }
                Step::Import { set } => self.start_import(set),
                Step::Localize { set, molecules } => {
                    let spec = molecules.localization();
                    let supported = self
                        .document
                        .scene
                        .as_ref()
                        .and_then(|scene| scene.objects.get(set))
                        .and_then(|object| object.localization())
                        .is_some_and(|source| source.photons());
                    if spec.filter().photons() > 0.0 && !supported {
                        self.abort_recipe();
                        self.notices
                            .say(Message::error(Notice::LocalizationTableCarriesPhotonCount));
                        return;
                    }
                    if let Some(scene) = self.document.scene.as_mut() {
                        scene.set_localization_spec(set, spec);
                        scene.set_localization_clusters(set, molecules.clusters());
                        scene.set_localization_group_colored(set, molecules.group_colored());
                        scene.set_localization_projected(set, molecules.projected());
                    }
                    let clusters_ready = self
                        .recipe
                        .as_ref()
                        .is_some_and(|recipe| recipe.clusters_ready());
                    if molecules.clustered() && !clusters_ready {
                        if let Err(detail) = self.start_clusters(set) {
                            self.abort_recipe();
                            self.notices.say(Message::error(Notice::context(
                                What::Replaying,
                                self.object_name(set),
                                Notice::fault(detail),
                            )));
                        }
                        return;
                    }
                    self.start_localizations(set);
                }
                Step::Relation {
                    source,
                    target,
                    shift,
                    ..
                } => {
                    self.start_relation(source, target, shift);
                }
                Step::Coloc {
                    pair,
                    mask,
                    mask_radius,
                    filter,
                } => {
                    let Some(recipe) = self.recipe.as_ref() else {
                        return;
                    };
                    let (pair, thresholds) = recipe.pair(pair);
                    self.document.coloc_thresholds = Some((pair, thresholds));
                    if let Some(scene) = self.document.scene.as_mut() {
                        scene.coloc.set_settings(settings);
                        scene.coloc.set_pair(pair, scene.channels.len());
                        scene.set_mask(mask);
                        scene.set_mask_radius(mask_radius);
                        scene.set_mask_filter(filter);
                    }
                    self.start_coloc();
                }
                Step::ObjectColoc { set, pair } => {
                    if let Some(scene) = self.document.scene.as_mut() {
                        scene.coloc.set_pair(pair, scene.channels.len());
                    }
                    self.start_object_coloc(set);
                }
                Step::Labels { set } => {
                    if self.tasks.labels.is_some() {
                        return;
                    }
                    if let Err(detail) = self.begin_labels(set) {
                        self.abort_recipe();
                        self.notices.say(Message::error(Notice::context(
                            What::Replaying,
                            self.object_name(set),
                            Notice::fault(detail),
                        )));
                    }
                    return;
                }
                Step::Filter { set, .. } => match self.reload_filtered(set) {
                    Ok(()) => {
                        self.derive_settled(set, true);
                        self.advance_step();
                        continue;
                    }
                    Err(detail) => {
                        self.abort_recipe();
                        self.notices.say(Message::error(Notice::context(
                            What::Replaying,
                            self.object_name(set),
                            Notice::fault(detail),
                        )));
                        return;
                    }
                },
                Step::Copy { set, source } => match self.copy_frames(set, source) {
                    Ok(()) => {
                        self.derive_settled(set, false);
                        self.advance_step();
                        continue;
                    }
                    Err(detail) => {
                        self.abort_recipe();
                        self.notices.say(Message::error(Notice::context(
                            What::Replaying,
                            self.object_name(set),
                            Notice::fault(detail),
                        )));
                        return;
                    }
                },
                Step::Transform {
                    set,
                    source,
                    pinned,
                    params,
                } => match self.transform_frames(set, source, &pinned, &params) {
                    Ok(()) => {
                        self.derive_settled(set, false);
                        self.advance_step();
                        continue;
                    }
                    Err(detail) => {
                        self.abort_recipe();
                        self.notices.say(Message::error(Notice::context(
                            What::Replaying,
                            self.object_name(set),
                            Notice::fault(detail),
                        )));
                        return;
                    }
                },
                Step::Edit { set, .. } => {
                    self.enqueue_edit(set, Rollback::Keep, Follow::Refresh);
                    return;
                }
                Step::Merge { set, part } => {
                    let waiting = self.analysis.iter().any(|analysis| {
                        analysis.job().involves(set) || analysis.job().involves(part)
                    });
                    if waiting {
                        return;
                    }
                    match self.merge_sets(set, part) {
                        Ok(()) => {
                            self.advance_step();
                            continue;
                        }
                        Err(detail) => {
                            self.abort_recipe();
                            self.notices.say(Message::error(Notice::context(
                                What::Replaying,
                                self.object_name(set),
                                Notice::fault(detail),
                            )));
                            return;
                        }
                    }
                }
            }
            let running = self.recipe.as_ref().is_some_and(|recipe| {
                self.analysis
                    .iter()
                    .any(|analysis| recipe.matches(analysis.job()))
            });
            if !running && self.recipe.is_some() {
                self.abort_recipe();
                if self.notices.top().is_none() {
                    self.notices
                        .say(Message::error(Notice::ProtocolCouldStartNextStep));
                }
            }
            return;
        }
    }

    pub(super) fn advance_step(&mut self) {
        if let Some(recipe) = self.recipe.as_mut() {
            recipe.advance();
        }
    }

    fn derive_settled(&mut self, set: ObjectSetId, track: bool) {
        self.defer_relations(set);
        if self.recipe.is_none() {
            self.resume_relations(set);
        }
        if track {
            self.start_tracks(set);
        }
    }

    pub(super) fn advance_recipe(&mut self, job: Job) {
        let Some(recipe) = self.recipe.as_ref() else {
            return;
        };
        if recipe.job().is_none() {
            self.drive_recipe();
            return;
        }
        if !recipe.matches(job) {
            return;
        }
        let waiting = self.analysis.iter().any(|analysis| {
            recipe
                .step_sets()
                .iter()
                .any(|set| analysis.job().involves(*set))
        });
        if waiting {
            return;
        }
        if matches!(job, Job::Clusters(_))
            && matches!(recipe.step(), grana_protocol::Step::Localize { molecules, .. } if molecules.clustered())
        {
            let Some(recipe) = self.recipe.as_mut() else {
                return;
            };
            recipe.clusters_done();
            self.drive_recipe();
            return;
        }
        let Some(recipe) = self.recipe.as_mut() else {
            return;
        };
        recipe.advance();
        self.drive_recipe();
    }

    pub(super) fn present_recipe(&mut self) {
        let Some(recipe) = self.recipe.take() else {
            return;
        };
        self.document.coloc_thresholds = None;
        let Some(protocol) = self.protocol.clone() else {
            return;
        };
        if let Some(view) = protocol.view() {
            if let Some(scene) = self.document.scene.as_mut() {
                let time = view.time().min(scene.frame_count().saturating_sub(1));
                scene.set_time(time);
                let reel = grana_volume::Reel::new(scene.frame_count(), time);
                self.feed.retain_live(|request| reel.live(request.time));
                if let Some(source) = self.source.as_ref() {
                    source.set_time(time);
                }
            }
            if let Some(timeline) = view.timeline() {
                self.restore_timeline(timeline);
            }
            if let Some(export) = view.export() {
                self.document.export = export;
            }
            self.document.view = Some(ViewState {
                camera: view.camera(),
                timeline: self.document.timeline.clone(),
                export: self.document.export,
            });
        }
        if !protocol.views().is_empty() {
            self.document.views = protocol
                .views()
                .iter()
                .map(|named| {
                    NamedView::new(
                        named.name().to_string(),
                        ViewState {
                            camera: named.view().camera(),
                            timeline: named
                                .view()
                                .timeline()
                                .unwrap_or_else(|| self.document.timeline.clone()),
                            export: named.view().export().unwrap_or(self.document.export),
                        },
                    )
                })
                .collect();
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        if let Err(fault) =
            protocol.present_measure(recipe.sets(), &mut self.document.measure, scene)
        {
            self.notices.say(Message::error(Notice::fault(fault)));
            return;
        }
        if let Some(origin) = protocol.origin() {
            let drift = origin.verify(scene, self.fingerprint);
            if !drift.is_empty() {
                self.notices
                    .say(Message::info(Notice::ReplayDrift(drift.join("; "))));
            }
        }
    }

    pub(super) fn abort_recipe(&mut self) {
        self.recipe = None;
        self.document.coloc_thresholds = None;
    }

    pub(super) fn load_protocol(&mut self) {
        self.ask(
            Inquiry::choose(grana_i18n::dialog::open_protocol(self.language)).filter(
                grana_i18n::dialog::filter_protocol(self.language),
                &[grana_protocol::Protocol::EXTENSION],
            ),
            |session, path| {
                if let Some(path) = path {
                    session.read_protocol(path);
                }
            },
        );
    }

    fn read_protocol(&mut self, path: PathBuf) {
        match Protocol::read(&path) {
            Ok(protocol) => self.set_protocol(protocol),
            Err(error) => {
                self.batch_message = Some(Notice::fault(Fault::external(error.to_string())))
            }
        }
    }

    pub(super) fn save_protocol(&mut self) {
        if self.captured_protocol().is_none() {
            return;
        }
        let suggested = format!(
            "{}-protocol.{}",
            crate::slug(
                self.document
                    .scene
                    .as_ref()
                    .map_or("grana", |scene| scene.dataset.name())
            ),
            grana_protocol::Protocol::EXTENSION
        );
        self.ask(
            Inquiry::save(grana_i18n::dialog::save_protocol(self.language), suggested).filter(
                grana_i18n::dialog::filter_protocol(self.language),
                &[grana_protocol::Protocol::EXTENSION],
            ),
            |session, path| {
                if let Some(path) = path {
                    session.write_protocol(path);
                }
            },
        );
    }

    fn write_protocol(&mut self, path: PathBuf) {
        let Some(protocol) = self.captured_protocol() else {
            return;
        };
        match protocol.write(&path) {
            Ok(()) => self.batch_message = None,
            Err(error) => {
                self.batch_message = Some(Notice::fault(Fault::external(error.to_string())))
            }
        }
    }
}
