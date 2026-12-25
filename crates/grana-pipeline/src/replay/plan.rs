use std::path::Path;

use crate::calibration::Settings;
use grana_base::fault::Fault;
use grana_measure::ColocSettings;
use grana_object::SurfaceCut;
use grana_protocol::ColocThresholdSpec;
use grana_scene::{Alignment, ObjectKind, ObjectParams, ObjectSetId, Provenance, Scene};

use super::notice::{Notice, What};
use super::work::{
    CalibrateWork, ClustersWork, ColocFields, ColocWork, DetectJob, DetectLocalizationsWork,
    DetectWork, DistanceProfileWork, DriftWork, EditTarget, EditWork, ImportInteropWork,
    ImportLabelsWork, ImportLocalizationsWork, LocalizeWork, ObjectColocWork, RecutWork,
    RegisterWork, RelationSpec, RelationWork, TrackWork,
};
use super::{Env, ReplayError, Work};
use crate::run;

const CALIBRATION_ITERATIONS: u32 = 10;

pub fn detect(scene: &Scene, env: &Env<'_>, set: ObjectSetId) -> Result<Work, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let channel = object.channel();
    let ids = object.id_source();
    let name = object.name().to_string();
    if channel >= scene.base_channels()
        && let Some(masked_set) = scene.derived()[channel - scene.base_channels()]
            .spec()
            .mask()
        && scene
            .objects
            .get(masked_set)
            .is_none_or(|held| held.detected() == 0)
    {
        return Err(ReplayError::notice(Notice::MaskChannelNeedsObjectSet));
    }
    let params = object.params();
    let segment = object.provenance().segment().cloned();
    let region = scene.region;
    let drifts = scene.drifts().clone();
    let seed_source = scene.seed_source(set);
    let seeds = scene.seed_frames(set)?;
    if let Some(source) = seed_source
        && !matches!(params, ObjectParams::Cells(_))
        && seeds.iter().all(|frame| frame.is_empty())
    {
        let source_name = scene
            .objects
            .get(source)
            .map_or("the seed source", |held| held.name())
            .to_string();
        return Err(ReplayError::notice(Notice::SeedDetectedNone(source_name)));
    }
    let filter_target = scene
        .mask_filter
        .is_some_and(|filter| filter.target() == set);
    let roi = if filter_target {
        None
    } else {
        match scene.mask {
            None => None,
            Some(source) => {
                if source == set {
                    return Err(ReplayError::notice(Notice::ObjectSetBeLimitedOwn));
                }
                let detected = scene
                    .objects
                    .get(source)
                    .is_some_and(|held| held.detected() > 0);
                if !detected {
                    return Err(ReplayError::notice(Notice::NoDetectedObjects));
                }
                match scene.mask_frames() {
                    Ok(Some(frames)) => Some(frames),
                    Ok(None) => return Err(ReplayError::notice(Notice::NoDetectedObjects)),
                    Err(fault) => {
                        let subject = scene
                            .objects
                            .get(source)
                            .map_or("the analysis mask", |held| held.name())
                            .to_string();
                        return Err(ReplayError::notice(Notice::context(
                            What::Detecting,
                            subject,
                            Notice::fault(fault),
                        )));
                    }
                }
            }
        }
    };
    if scene.dataset.channels()[channel].intensity().span() <= 0.0 {
        return Err(ReplayError::notice(
            Notice::SelectedChannelIntensityRangeDetect,
        ));
    }
    if region.enabled()
        && region
            .voxel_range(env.channels.pyramid().level(0))
            .is_none()
    {
        return Err(ReplayError::notice(Notice::RegionOutside));
    }
    let job = match (params, segment) {
        (ObjectParams::Cells(params), _) => {
            let Some(source) = seed_source else {
                return Err(ReplayError::notice(Notice::CellsGrowNucleusObjectSet));
            };
            let nuclei = scene.objects.get(source).ok_or(Fault::SetLeft)?;
            if nuclei.detected() == 0 {
                return Err(ReplayError::notice(Notice::NucleusObjectSetHoldsDetected));
            }
            DetectJob::Grow(run::GrowRequest::new(
                channel,
                ids,
                params,
                region,
                drifts,
                roi,
                nuclei.source(),
            ))
        }
        (_, Some(segment)) => {
            let request = run::SegmentRequest::new(channel, ids, segment, region, drifts, roi);
            DetectJob::Segment(if seeds.iter().any(|frame| !frame.is_empty()) {
                request.with_seeds(seeds)
            } else {
                request
            })
        }
        (params, None) => {
            let policy = match seed_source {
                Some(_) => crate::SeedPolicy::Sourced,
                None if seeds.iter().any(|frame| !frame.is_empty()) => crate::SeedPolicy::Strict,
                None => crate::SeedPolicy::Unseeded,
            };
            DetectJob::Detect(
                run::DetectRequest::new(
                    channel,
                    params,
                    region,
                    run::DetectSources {
                        roi,
                        drifts,
                        budget: grana_analysis::Budget::with_limit(env.workers, env.memory),
                        store: std::sync::Arc::clone(env.store),
                        ids,
                    },
                )
                .with_seeds(seeds, policy),
            )
        }
    };
    Ok(Work::Detect(DetectWork::new(
        set,
        name,
        std::sync::Arc::clone(env.channels),
        job,
    )))
}

pub fn begin_detect(scene: &mut Scene, set: ObjectSetId) -> Result<(), Fault> {
    let mask = scene.mask;
    scene.clear_tracks(set);
    scene.begin_replace(set)?;
    scene.set_detection_mask(set, mask);
    Ok(())
}

pub fn import(scene: &Scene, env: &Env<'_>, set: ObjectSetId) -> Result<Work, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    let channel = object.channel();
    let ids = object.id_source();
    let provenance = object.provenance().clone();
    let channels = std::sync::Arc::clone(env.channels);
    match provenance {
        Provenance::Imported { label } => {
            let drifts = scene.drifts().clone();
            let request = run::ImportRequest::new(channel, &label, drifts, ids);
            Ok(Work::ImportLabels(ImportLabelsWork::new(
                set, name, channels, request,
            )))
        }
        Provenance::Interop { file, .. } => {
            if localization_table(&file) {
                let alignment = Alignment::new(
                    channel,
                    scene.drift(channel).cloned().unwrap_or_default(),
                    scene.registration().clone(),
                );
                let request = run::LocalizationRequest::new(&file, alignment, ids);
                Ok(Work::ImportLocalizations(ImportLocalizationsWork::new(
                    set, name, channels, request,
                )))
            } else {
                let drifts = scene.drifts().clone();
                let request =
                    run::InteropRequest::new(&file, drifts, std::sync::Arc::clone(env.store));
                Ok(Work::ImportInterop(ImportInteropWork::new(
                    set, name, channels, request,
                )))
            }
        }
        Provenance::Localized { params } => {
            let alignment = Alignment::new(
                channel,
                scene.drift(channel).cloned().unwrap_or_default(),
                scene.registration().clone(),
            );
            let request = run::DetectLocalizationRequest::new(channel, params, alignment, ids);
            Ok(Work::DetectLocalizations(DetectLocalizationsWork::new(
                set, name, channels, request,
            )))
        }
        _ => Err(ReplayError::notice(Notice::OnlyImportedObjectSetReads)),
    }
}

fn ensure_photons(scene: &Scene, set: ObjectSetId) -> Result<(), ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let Some(source) = object.localization() else {
        return Ok(());
    };
    if source.spec().filter().photons() > 0.0 && !source.photons() {
        return Err(ReplayError::notice(
            Notice::LocalizationTableCarriesPhotonCount,
        ));
    }
    Ok(())
}

pub fn localize(scene: &Scene, set: ObjectSetId) -> Result<Work, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    ensure_photons(scene, set)?;
    let plan = run::render_plan(scene, set).map_err(ReplayError::from)?;
    let region = scene.region_scope();
    let request = run::LocalizationReportRequest::new(
        set,
        plan.revision,
        plan.window,
        plan.spec,
        region,
        plan.pixel,
        plan.grouped,
    );
    Ok(Work::Localize(LocalizeWork::new(set, name, request)))
}

pub fn clusters(scene: &Scene, set: ObjectSetId) -> Result<Work, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    ensure_photons(scene, set)?;
    let plan = run::cluster_plan(scene, set).map_err(ReplayError::from)?;
    let request = run::LocalizationClusterRequest::new(
        set,
        plan.revision,
        plan.window,
        plan.clusters,
        plan.filter,
        plan.grouped,
    );
    Ok(Work::Clusters(ClustersWork::new(set, name, request)))
}

pub fn relation(
    scene: &Scene,
    env: &Env<'_>,
    source: ObjectSetId,
    target: ObjectSetId,
    shift: i32,
) -> Result<Work, ReplayError> {
    let (Some(from), Some(to)) = (scene.objects.get(source), scene.objects.get(target)) else {
        return Err(Fault::SetLeft.into());
    };
    if to.detected() == 0 {
        return Err(ReplayError::notice(Notice::TargetObjectSetHoldsObjects));
    }
    let source_name = from.name().to_string();
    let target_name = to.name().to_string();
    let gate = scene.relation_gate(source, target);
    let same = source == target;
    Ok(Work::Relation(RelationWork::new(RelationSpec {
        source_set: source,
        target_set: target,
        shift,
        source: from.source(),
        target: to.source(),
        request: run::RelationRequest {
            shift,
            same,
            gate,
            workers: env.workers,
        },
        source_name,
        target_name,
    })))
}

pub fn coloc(
    scene: &Scene,
    env: &Env<'_>,
    thresholds: Option<ColocThresholdSpec>,
) -> Result<Work, ReplayError> {
    let pair = scene.coloc.pair().ok_or(ReplayError::notice(
        Notice::DatasetNeedsTwoChannelsColocalize,
    ))?;
    let settings: ColocSettings = scene.coloc.settings();
    if [pair.a(), pair.b()]
        .iter()
        .any(|channel| scene.dataset.channels()[*channel].intensity().span() <= 0.0)
    {
        return Err(ReplayError::notice(
            Notice::SelectedChannelsIntensityRangeColocalize,
        ));
    }
    let region = scene.region;
    if region.enabled()
        && region
            .voxel_range(env.channels.pyramid().level(0))
            .is_none()
    {
        return Err(ReplayError::notice(Notice::RegionOutside));
    }
    let mask_id = scene.mask.map(|mask| mask.raw());
    let roi = match scene.mask {
        None => None,
        Some(mask) => {
            let detected = scene
                .objects
                .get(mask)
                .is_some_and(|held| held.detected() > 0);
            if !detected {
                return Err(ReplayError::notice(Notice::NoDetectedObjects));
            }
            match scene.mask_frames() {
                Ok(Some(frames)) => Some(frames),
                Ok(None) => return Err(ReplayError::notice(Notice::NoDetectedObjects)),
                Err(fault) => {
                    let subject = scene
                        .objects
                        .get(mask)
                        .map_or("the analysis mask", |held| held.name())
                        .to_string();
                    return Err(ReplayError::notice(Notice::context(
                        What::Measuring,
                        subject,
                        Notice::fault(fault),
                    )));
                }
            }
        }
    };
    let first = scene.dataset.channels()[pair.a()].name().to_string();
    let second = scene.dataset.channels()[pair.b()].name().to_string();
    let drifts = scene.drifts().clone();
    let request = run::ColocRequest::new(pair, region, roi, mask_id, settings, drifts, env.workers);
    Ok(Work::Coloc(ColocWork::new(ColocFields {
        pair,
        thresholds,
        first,
        second,
        channels: std::sync::Arc::clone(env.channels),
        request,
    })))
}

pub fn object_coloc(scene: &Scene, env: &Env<'_>, set: ObjectSetId) -> Result<Work, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    if object.detected() == 0 {
        return Err(ReplayError::notice(Notice::NoObjectsToColocalize(name)));
    }
    let pair = scene.coloc.pair().ok_or(ReplayError::notice(
        Notice::DatasetNeedsTwoChannelsColocalize,
    ))?;
    let measured = object.measured_channels();
    if pair.a() >= measured || pair.b() >= measured {
        return Err(ReplayError::notice(Notice::PairChannelsBeyond(
            name, measured,
        )));
    }
    if [pair.a(), pair.b()]
        .iter()
        .any(|channel| scene.dataset.channels()[*channel].intensity().span() <= 0.0)
    {
        return Err(ReplayError::notice(
            Notice::SelectedChannelsIntensityRangeColocalize,
        ));
    }
    let region = scene.region;
    if region.enabled()
        && region
            .voxel_range(env.channels.pyramid().level(0))
            .is_none()
    {
        return Err(ReplayError::notice(Notice::RegionOutside));
    }
    let drifts = scene.drifts().clone();
    let source = object.source();
    let request =
        run::ObjectColocRequest::new(pair, region, source, drifts, env.workers, env.memory);
    Ok(Work::ObjectColoc(ObjectColocWork::new(
        set,
        name,
        std::sync::Arc::clone(env.channels),
        request,
    )))
}

pub fn distance_profile(
    scene: &Scene,
    env: &Env<'_>,
    set: ObjectSetId,
) -> Result<Work, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    if object.kind() == ObjectKind::Spines {
        return Err(Fault::DistanceProfileKind { name }.into());
    }
    if object.detected() == 0 || !(0..scene.frame_count()).any(|time| object.object_count(time) > 0)
    {
        return Err(ReplayError::notice(Notice::NoObjectsToProfile(name)));
    }
    let names = scene
        .dataset
        .channels()
        .iter()
        .map(|channel| channel.name().to_string())
        .collect();
    let request = crate::distance_profile::DistanceProfileRequest::new(
        object.source(),
        object.level(),
        names,
        scene.drifts().clone(),
    );
    Ok(Work::DistanceProfile(DistanceProfileWork::new(
        set,
        name,
        std::sync::Arc::clone(env.channels),
        request,
    )))
}

pub fn edit(scene: &Scene, env: &Env<'_>, set: ObjectSetId) -> Result<Work, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    let provenance = object.provenance().clone();
    let voxel = object.voxel();
    let channel = object.channel();
    let ids = object.id_source();
    let source = provenance
        .source()
        .ok_or_else(|| Fault::NoEdits { name: name.clone() })?;
    let objects = scene.objects.get(source).ok_or(Fault::SetLeft)?.source();
    let level = object.level();
    let measured = object.measured_channels();
    let target = EditTarget {
        set,
        name: name.clone(),
        channels: std::sync::Arc::clone(env.channels),
        store: std::sync::Arc::clone(env.store),
        objects,
        voxel,
        level,
        measured,
        ids,
        drifts: scene.drifts().clone(),
    };
    match provenance {
        Provenance::Edited { edits, .. } => Ok(Work::Edit(EditWork::edited(target, edits))),
        Provenance::FilamentEdited { edits, .. } => {
            Ok(Work::Edit(EditWork::filament_edited(target, edits)))
        }
        Provenance::Spines { edits, .. } => Ok(Work::Edit(EditWork::spined(target, edits))),
        Provenance::SpotEdited { edits, .. } => {
            Ok(Work::Edit(EditWork::spot_edited(target, edits)))
        }
        Provenance::Masked { strokes, .. } => {
            let drifts = scene.drifts().clone();
            Ok(Work::Edit(EditWork::masked(
                target, channel, strokes, drifts,
            )))
        }
        _ => Err(ReplayError::from(Fault::NoEdits { name })),
    }
}

pub fn track(scene: &Scene, set: ObjectSetId) -> Result<Option<Work>, ReplayError> {
    let Some(object) = scene.objects.get(set) else {
        return Ok(None);
    };
    if object.detected() == 0 {
        return Ok(None);
    }
    if scene.frame_count() < 2 && object.track_exports().is_empty() {
        return Ok(None);
    }
    if object.track_exports().is_empty() && scene.seeds_other_set(set) {
        return Ok(None);
    }
    let style = object.track_style();
    let mut detections = vec![Vec::new(); scene.frame_count() as usize];
    for item in object.frames() {
        let (time, frame) = item?;
        detections[time as usize] = frame.detections();
    }
    let params = style.params();
    let spacing = scene.dataset.spacing();
    let frame_interval = scene.dataset.frame_interval();
    let name = object.name().to_string();
    Ok(Some(Work::Track(TrackWork::new(
        set,
        name,
        params,
        spacing,
        frame_interval,
        detections,
    ))))
}

fn localization_table(file: &str) -> bool {
    let path = Path::new(file);
    path.is_file() && grana_format::readout::localization::has_extension(path)
}

pub fn label(scene: &Scene, env: &Env<'_>, set: ObjectSetId) -> Result<Work, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    let job = match env.output {
        Some(dir) => crate::label::prepare_archive(
            scene,
            set,
            dir.join(format!("{}-labels.ome.zarr", grana_scene::slug(&name))),
        )?,
        None => crate::label::prepare(
            scene,
            set,
            env.path.map(Path::to_path_buf),
            env.group.unwrap_or("/"),
        )?,
    };
    Ok(Work::Label(super::work::LabelWork::new(set, name, job)))
}

pub fn drift(
    scene: &Scene,
    env: &Env<'_>,
    channel: usize,
    reference: u32,
) -> Result<Work, ReplayError> {
    let frames = scene.frame_count();
    if frames < 2 {
        return Err(ReplayError::notice(Notice::DatasetHoldsOneFrameAlign));
    }
    if channel >= scene.dataset.channels().len() {
        return Err(ReplayError::notice(
            Notice::ProtocolAlignsChannelDatasetDoes,
        ));
    }
    if channel >= scene.base_channels() {
        return Err(ReplayError::notice(
            Notice::DriftCorrectionAlignsStoredChannel,
        ));
    }
    if reference >= frames {
        return Err(ReplayError::notice(Notice::ProtocolAlignsFrameDatasetDoes));
    }
    if scene.dataset.channels()[channel].intensity().span() <= 0.0 {
        return Err(ReplayError::notice(
            Notice::SelectedChannelIntensityRangeAlign,
        ));
    }
    Ok(Work::Drift(DriftWork::frames(
        scene.dataset.name().to_string(),
        std::sync::Arc::clone(env.channels),
        run::DriftRequest::new(channel, reference),
    )))
}

pub fn localization_drift(
    scene: &Scene,
    set: ObjectSetId,
    reference: u32,
) -> Result<Work, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    if object.kind() != ObjectKind::Spots {
        return Err(ReplayError::notice(
            Notice::LocalizationDriftAlignsSpotObject,
        ));
    }
    if object.localization().is_none() {
        return Err(ReplayError::notice(
            Notice::ObjectSetCarriesLocalizationTable,
        ));
    }
    if scene.frame_count() < 2 {
        return Err(ReplayError::notice(Notice::DatasetHoldsOneFrameAlign));
    }
    let name = object.name().to_string();
    let channel = object.channel();
    let base = scene.drift(channel).cloned().unwrap_or_default();
    if !base.is_empty() && base.reference() != reference {
        return Err(ReplayError::notice(Notice::ProtocolAlignsFrameDatasetDoes));
    }
    let request = run::LocalizationDriftRequest::new(object.source(), reference, channel, base);
    Ok(Work::Drift(DriftWork::localizations(name, request)))
}

pub fn register(scene: &Scene, env: &Env<'_>, reference: usize) -> Result<Work, ReplayError> {
    if scene.base_channels() < 2 {
        return Err(ReplayError::notice(Notice::DatasetHoldsOneChannelRegister));
    }
    if reference >= scene.base_channels() {
        return Err(ReplayError::notice(
            Notice::ChannelRegistrationAlignsStoredChannel,
        ));
    }
    let name = scene.dataset.channels()[reference].name().to_string();
    let request = run::RegisterRequest::new(reference, scene.time());
    Ok(Work::Register(RegisterWork::channels(
        name,
        std::sync::Arc::clone(env.channels),
        request,
    )))
}

pub struct FiducialPlan {
    pub work: Work,
    pub sets: Vec<ObjectSetId>,
    pub total: usize,
}

pub fn fiducial(scene: &Scene, reference: usize) -> Result<FiducialPlan, ReplayError> {
    if scene.base_channels() < 2 {
        return Err(ReplayError::notice(Notice::DatasetHoldsOneChannelRegister));
    }
    if reference >= scene.base_channels() {
        return Err(ReplayError::notice(
            Notice::ChannelRegistrationAlignsStoredChannel,
        ));
    }
    let fiducial = scene
        .objects
        .iter()
        .filter(|set| {
            set.kind() == ObjectKind::Spots
                && set.channel() < scene.base_channels()
                && set.localization().is_some()
        })
        .map(|set| (set.id(), set.channel()))
        .collect::<Vec<_>>();
    let Some(source) = fiducial
        .iter()
        .find(|(_, channel)| *channel == reference)
        .map(|(set, _)| *set)
    else {
        return Err(ReplayError::notice(
            Notice::SelectedChannelCarriesLocalizationTable,
        ));
    };
    let mut moving = Vec::new();
    let mut channels = Vec::new();
    for (set, channel) in &fiducial {
        if *channel == reference || channels.contains(channel) {
            continue;
        }
        channels.push(*channel);
        moving.push(*set);
    }
    if moving.is_empty() {
        return Err(ReplayError::notice(
            Notice::AnotherChannelNeedsLocalizationTable,
        ));
    }
    let scale = scene
        .dataset
        .pyramid()
        .level(0)
        .voxel()
        .into_iter()
        .fold(f32::INFINITY, f32::min);
    let reference_points = fiducial_points(scene, source)?;
    let reference = run::FiducialChannel::new(reference, reference_points);
    let mut moving_channels = Vec::new();
    for (set, channel) in moving.iter().zip(channels) {
        moving_channels.push(run::FiducialChannel::new(
            channel,
            fiducial_points(scene, *set)?,
        ));
    }
    let sets = std::iter::once(source)
        .chain(moving.iter().copied())
        .collect::<Vec<_>>();
    let total = moving.len();
    let channels = scene.base_channels();
    let name = scene.dataset.channels()[reference.channel()]
        .name()
        .to_string();
    let request = run::FiducialRequest::new(reference, moving_channels, channels, scale);
    Ok(FiducialPlan {
        work: Work::Register(RegisterWork::fiducial(name, request)),
        sets,
        total,
    })
}

pub fn calibrate(
    scene: &Scene,
    env: &Env<'_>,
    source: usize,
    threshold: f32,
    separation: f32,
) -> Result<Work, ReplayError> {
    if source >= scene.base_channels() {
        return Err(ReplayError::notice(
            Notice::PointSpreadFunctionCalibratedStored,
        ));
    }
    let image = env.channels.image_shared();
    let defaults = Settings::for_image(&image, source, scene.time());
    let voxel = scene.dataset.voxel_size();
    let settings = Settings::new(
        source,
        scene.time(),
        threshold.clamp(1.0, 64.0),
        separation.max(2.0 * voxel.x.min(voxel.y)).min(1.0e3),
        defaults.half(),
        defaults.bands(),
    );
    Ok(Work::Calibrate(CalibrateWork::new(
        scene.dataset.name().to_string(),
        image,
        settings,
        CALIBRATION_ITERATIONS,
    )))
}

pub fn recut(
    scene: &Scene,
    set: ObjectSetId,
    cut: SurfaceCut,
    workers: usize,
    store: &std::sync::Arc<grana_store::SpillStore>,
) -> Result<Option<Work>, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let source = object.source();
    if source.counts().iter().all(Option::is_none) {
        return Ok(None);
    }
    let ids = object.id_source();
    let name = object.name().to_string();
    Ok(Some(Work::Recut(RecutWork::new(
        set,
        name,
        source,
        cut,
        workers,
        std::sync::Arc::clone(store),
        ids,
    ))))
}

fn fiducial_points(scene: &Scene, set: ObjectSetId) -> Result<Vec<[f32; 3]>, Fault> {
    let Some(object) = scene.objects.get(set) else {
        return Ok(Vec::new());
    };
    let grouped = object
        .localization()
        .is_some_and(|source| source.clustered());
    if !grouped {
        let mut points = Vec::new();
        for time in 0..object.frame_count() {
            let Some(frame) = object.frame_shared(time)? else {
                continue;
            };
            for (index, spot) in frame.spots_of().iter().enumerate() {
                if object.visible_object(time, index)? {
                    points.push(spot.center());
                }
            }
        }
        return Ok(points);
    }
    let mut groups = std::collections::BTreeMap::<u32, (u32, [f64; 3])>::new();
    for time in 0..object.frame_count() {
        let Some(frame) = object.frame_shared(time)? else {
            continue;
        };
        for (index, spot) in frame.spots_of().iter().enumerate() {
            let Some(group) = spot.group() else {
                continue;
            };
            if !object.visible_object(time, index)? {
                continue;
            }
            let entry = groups.entry(group).or_insert((0, [0.0; 3]));
            entry.0 += 1;
            for (axis, value) in spot.center().iter().enumerate() {
                entry.1[axis] += f64::from(*value);
            }
        }
    }
    Ok(groups
        .values()
        .map(|(count, sum)| [0, 1, 2].map(|axis| (sum[axis] / f64::from(*count)) as f32))
        .collect())
}
