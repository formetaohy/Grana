use grana_animation::Animations;
use grana_display::Coloring;
use grana_measure::{Aggregate, Group, channel_keys};
use grana_optics::{Psf, PsfParams};
use grana_scene::{
    Measure, ObjectColor, ObjectParams, ObjectSet, Provenance, Recipe, Scene, Seeds, SegmentParams,
    TrackColor,
};
use grana_volume::{Fingerprint, Reach};

use crate::{
    AnnotationSpec, BackgroundSpec, BleachSpec, BooleanOperator, BooleanSpec, ChannelSpec,
    ClassifierSpec, ColocPairSpec, ColocSettingsSpec, ColocSpec, ColorSpec, CurationSpec,
    DerivedSpec, DistanceSpec, DriftSpec, EnhanceKind, EnhanceSpec, ExternalColumnSpec, FilterSpec,
    FormulaSpec, GroupSpec, LassoSpec, LatticeSpec, LinearSpec, MaskEditSpec, MaskFilterSpec,
    MaskSpec, MaterialSpec, MeasureSpec, MeasuredSpec, MedianSpec, MetricSpec, MorphologySpec,
    NamedViewSpec, OriginSpec, PairSpec, PartSpec, PixelClassifierSpec, PixelModelSpec,
    PixelOutputSpec, PixelStrokeSpec, PluginSpec, ProjectionSpec, Protocol, ProtocolError,
    RatioSpec, RegionSpec, RegistrationSpec, RelationSpec, RenderSpec, RestoreSpec, SetSpec,
    SmoothSpec, SnapshotSpec, SortSpec, SourceSpec, SurfaceEditSpec, TermSpec, ThresholdSpec,
    TrackSpec, TransferSpec, ViewSpec, WarpSpec, WindowSpec,
};

impl Protocol {
    pub fn capture(
        scene: &Scene,
        measure: &Measure,
        view: Option<ViewSpec>,
        animations: &Animations,
        views: Vec<NamedViewSpec>,
        fingerprint: Option<Fingerprint>,
        carried: Option<&Protocol>,
    ) -> Result<Self, ProtocolError> {
        let channels = scene
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>();
        let keys = channel_keys(&channels);
        let derived = scene
            .derived()
            .iter()
            .map(|entry| {
                let spec = entry.spec();
                let intensity = spec.intensity();
                let channel = scene
                    .dataset
                    .channels()
                    .get(spec.source())
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "the derived channel {} derives from a channel of the dataset that left the scene",
                            spec.name()
                        ))
                    })?
                    .name()
                    .to_string();
                Ok(match spec.operation() {
                    grana_scene::Operation::Mask { set } => {
                        let object = scene.objects.get(*set).ok_or_else(|| {
                            ProtocolError::Invalid(format!(
                                "the mask channel {} masks an object set that left the scene",
                                spec.name()
                            ))
                        })?;
                        DerivedSpec::Mask(MaskSpec {
                            set: object.key().as_str().to_string(),
                            channel,
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                        })
                    }
                    grana_scene::Operation::Restore(restore) => {
                        let (params, measured) = match restore.psf() {
                            Psf::Theoretical(params) => (*params, None),
                            Psf::Measured(psf) => {
                                let mut values = Vec::new();
                                for kernel in psf.kernels() {
                                    values.extend_from_slice(kernel.values());
                                }
                                let spacing = psf.spacing();
                                (
                                    PsfParams::new(1.4, 0.52, 1.515, 1.33, 0.0),
                                    Some(MeasuredSpec {
                                        spacing: [spacing.x(), spacing.y(), spacing.z()],
                                        dims: psf.dims(),
                                        values,
                                    }),
                                )
                            }
                        };
                        DerivedSpec::Restore(RestoreSpec {
                            channel,
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                            intensity: [intensity.min(), intensity.max()],
                            numerical_aperture: params.numerical_aperture(),
                            wavelength: params.wavelength(),
                            immersion: params.immersion(),
                            sample: params.sample(),
                            depth: params.depth(),
                            measured,
                            iterations: restore.iterations(),
                        })
                    }
                    grana_scene::Operation::Smooth(smooth) => DerivedSpec::Smooth(SmoothSpec {
                        channel,
                        name: spec.name().to_string(),
                        tint: spec.tint(),
                        intensity: [intensity.min(), intensity.max()],
                        sigma: smooth.sigma(),
                    }),
                    grana_scene::Operation::Threshold(threshold) => {
                        DerivedSpec::Threshold(ThresholdSpec {
                            channel,
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                            threshold: threshold.threshold(),
                        })
                    }
                    grana_scene::Operation::Median(median) => DerivedSpec::Median(MedianSpec {
                        channel,
                        name: spec.name().to_string(),
                        tint: spec.tint(),
                        intensity: [intensity.min(), intensity.max()],
                        radius: median.radius(),
                    }),
                    grana_scene::Operation::Morphology(morphology) => {
                        DerivedSpec::Morphology(MorphologySpec {
                            channel,
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                            intensity: [intensity.min(), intensity.max()],
                            operator: crate::MorphologyKind::of(morphology.kind()),
                            radius: morphology.radius(),
                        })
                    }
                    grana_scene::Operation::Enhance(enhancement) => {
                        DerivedSpec::Enhance(EnhanceSpec {
                            channel,
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                            intensity: [intensity.min(), intensity.max()],
                            operator: EnhanceKind::of(enhancement.kind()),
                            sigma: enhancement.sigma(),
                        })
                    }
                    grana_scene::Operation::Background(background) => {
                        DerivedSpec::Background(BackgroundSpec {
                            channel,
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                            intensity: [intensity.min(), intensity.max()],
                            radius: background.radius(),
                        })
                    }
                    grana_scene::Operation::Ratio(ratio) => {
                        let denominator = scene
                            .dataset
                            .channels()
                            .get(ratio.denominator())
                            .ok_or_else(|| {
                                ProtocolError::Invalid(format!(
                                    "the ratio channel {} divides a channel of the dataset that left the scene",
                                    spec.name()
                                ))
                            })?
                            .name()
                            .to_string();
                        DerivedSpec::Ratio(RatioSpec {
                            channel,
                            denominator,
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                            intensity: [intensity.min(), intensity.max()],
                        })
                    }
                    grana_scene::Operation::Bleach => DerivedSpec::Bleach(BleachSpec {
                        channel,
                        name: spec.name().to_string(),
                        tint: spec.tint(),
                        intensity: [intensity.min(), intensity.max()],
                    }),
                    grana_scene::Operation::Linear(linear) => {
                        let terms = linear
                            .terms()
                            .iter()
                            .map(|term| {
                                let channel = scene
                                    .dataset
                                    .channels()
                                    .get(term.channel())
                                    .ok_or_else(|| {
                                        ProtocolError::Invalid(format!(
                                            "the linear channel {} reads a channel of the dataset that left the scene",
                                            spec.name()
                                        ))
                                    })?
                                    .name()
                                    .to_string();
                                Ok(TermSpec {
                                    channel,
                                    coefficient: term.coefficient(),
                                })
                            })
                            .collect::<Result<Vec<TermSpec>, ProtocolError>>()?;
                        DerivedSpec::Linear(LinearSpec {
                            terms,
                            offset: linear.offset(),
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                            intensity: [intensity.min(), intensity.max()],
                        })
                    }
                    grana_scene::Operation::Boolean(boolean) => {
                        let channels = boolean
                            .channels()
                            .iter()
                            .map(|operand| {
                                scene
                                    .dataset
                                    .channels()
                                    .get(*operand)
                                    .ok_or_else(|| {
                                        ProtocolError::Invalid(format!(
                                            "the boolean channel {} combines a channel of the dataset that left the scene",
                                            spec.name()
                                        ))
                                    })
                                    .map(|channel| channel.name().to_string())
                            })
                            .collect::<Result<Vec<String>, ProtocolError>>()?;
                        DerivedSpec::Boolean(BooleanSpec {
                            operator: operator(boolean.operator()),
                            channels,
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                        })
                    }
                    grana_scene::Operation::Plugin(plugin) => {
                        DerivedSpec::Plugin(PluginSpec {
                            channel,
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                            intensity: [intensity.min(), intensity.max()],
                            plugin: plugin.pinned().name().to_string(),
                            sha256: plugin.pinned().digest(),
                            params: plugin.params().to_vec(),
                        })
                    }
                    grana_scene::Operation::PixelClassifier(classifier) => {
                        let channels = classifier
                            .channels()
                            .iter()
                            .map(|operand| {
                                scene
                                    .dataset
                                    .channels()
                                    .get(*operand)
                                    .ok_or_else(|| {
                                        ProtocolError::Invalid(format!(
                                            "the pixel classifier {} reads a channel of the dataset that left the scene",
                                            spec.name()
                                        ))
                                    })
                                    .map(|channel| channel.name().to_string())
                            })
                            .collect::<Result<Vec<String>, ProtocolError>>()?;
                        let strokes = classifier
                            .strokes()
                            .iter()
                            .map(|stroke| PixelStrokeSpec {
                                frame: stroke.frame(),
                                class: pixel_class(stroke.class()),
                                correction: stroke.is_correction(),
                                radius: stroke.radius(),
                                points: stroke.points().to_vec(),
                            })
                            .collect();
                        let model = classifier.model().map(|model| PixelModelSpec {
                            mean: model.mean().to_vec(),
                            scale: model.scale().to_vec(),
                            weights: model.weights().to_vec(),
                            bias: model.bias().to_vec(),
                            counts: model
                                .counts()
                                .iter()
                                .map(|count| *count as u32)
                                .collect(),
                            accuracy: model.accuracy(),
                        });
                        DerivedSpec::PixelClassifier(PixelClassifierSpec {
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                            channels,
                            classes: classifier.classes().to_vec(),
                            target: classifier.target(),
                            output: PixelOutputSpec::of(classifier.output()),
                            sigma: classifier.sigma(),
                            strokes,
                            model,
                        })
                    }
                    grana_scene::Operation::Distance(distance) => {
                        let set = match distance.set() {
                            Some(set) => Some(
                                scene
                                    .objects
                                    .get(set)
                                    .ok_or_else(|| {
                                        ProtocolError::Invalid(format!(
                                            "the distance channel {} measures an object set that left the scene",
                                            spec.name()
                                        ))
                                    })?
                                    .key()
                                    .as_str()
                                    .to_string(),
                            ),
                            None => None,
                        };
                        DerivedSpec::Distance(DistanceSpec {
                            channel,
                            set,
                            name: spec.name().to_string(),
                            tint: spec.tint(),
                            intensity: [intensity.min(), intensity.max()],
                            max_distance: distance.max_distance(),
                        })
                    }
                })
            })
            .collect::<Result<Vec<_>, ProtocolError>>()?;
        let specs = scene
            .channels
            .iter()
            .zip(&channels)
            .map(|(channel, name)| ChannelSpec {
                name: name.clone(),
                enabled: channel.enabled,
                opacity: channel.opacity,
                window: WindowSpec {
                    low: channel.window.min(),
                    high: channel.window.max(),
                },
                projection: Some(ProjectionSpec::of(channel.projection())),
                gamma: channel.gamma,
                equalized: channel.equalized,
                transfer: TransferSpec::of(channel.transfer()),
                tint: Some(channel.tint()),
            })
            .collect::<Vec<_>>();
        let filter_target = scene
            .mask_filter
            .and_then(|filter| scene.objects.get(filter.target()))
            .map(|set| set.key().as_str().to_string());
        let sets = scene
            .objects
            .iter()
            .filter(|set| !set.provenance().is_attached() && !set.provenance().is_traced())
            .map(|set| {
                Ok(SetSpec {
                    key: set.key().as_str().to_string(),
                    name: set.name().to_string(),
                    color: set.color(),
                    visible: set.visible(),
                    labels: set.labels(),
                    label: set
                        .label_metric()
                        .and_then(|metric| MetricSpec::of(metric, scene, set, &keys)),
                    opacity: set.opacity(),
                    material: MaterialSpec::of(set.material()),
                    color_by: object_color(
                        set.object_coloring(),
                        scene,
                        &channels,
                        &keys,
                        set.external_columns(),
                        set.formula_columns(),
                    ),
                    track_by: track_color(set.track_coloring(), scene),
                    classifier: set.classifier().map(ClassifierSpec::of),
                    grouping: GroupSpec::of(set.grouping(), &keys),
                    external: set
                        .external_columns()
                        .iter()
                        .map(ExternalColumnSpec::of)
                        .collect(),
                    formulas: set.formula_columns().iter().map(FormulaSpec::of).collect(),
                    object_coloc: set
                        .object_coloc()
                        .and_then(|coloc| channel_pair(coloc.pair(), &channels)),
                    source: source(scene, &channels, set)?,
                    mask: if filter_target.as_deref() == Some(set.key().as_str()) {
                        None
                    } else {
                        set.detection_mask()
                            .and_then(|id| scene.objects.get(id))
                            .map(|mask| mask.key().as_str().to_string())
                    },
                    track: {
                        let style = set.track_style();
                        Some(TrackSpec {
                            max_step: lateral(style.params().max_step()),
                            max_step_y: width(style.params().max_step()),
                            max_step_z: depth(style.params().max_step()),
                            max_gap: style.params().max_gap(),
                            division: style.params().division(),
                            division_range: lateral(style.params().division_range()),
                            division_range_y: width(style.params().division_range()),
                            division_range_z: depth(style.params().division_range()),
                            merge: style.params().merge(),
                            merge_range: lateral(style.params().merge_range()),
                            merge_range_y: width(style.params().merge_range()),
                            merge_range_z: depth(style.params().merge_range()),
                            merge_overlap: style.params().merge_overlap(),
                            thickness: style.thickness(),
                            visible: set.track_visible(),
                        })
                    },
                    curation: CurationSpec::of(set.curation()),
                    measure: (measure.set() == Some(set.id()))
                        .then(|| MeasureSpec::of(measure, scene)),
                    meshes: set.meshes().to_vec(),
                })
            })
            .collect::<Result<Vec<_>, ProtocolError>>()?;
        let sets = ordered(sets, &derived)?;
        let relations = scene
            .objects
            .iter()
            .filter(|set| !set.provenance().is_attached() && !set.provenance().is_traced())
            .flat_map(|set| {
                set.relations().iter().filter_map(|relation| {
                    let target = scene.objects.get(relation.target())?;
                    if target.provenance().is_attached() {
                        return None;
                    }
                    Some(RelationSpec {
                        source: set.key().as_str().to_string(),
                        target: target.key().as_str().to_string(),
                        key: relation.key().to_string(),
                        shift: relation.shift(),
                    })
                })
            })
            .collect::<Vec<_>>();
        let coloc = if scene.coloc.results().is_empty() {
            None
        } else {
            let pairs = scene
                .coloc
                .results()
                .iter()
                .map(|result| {
                    let pair = result.pair();
                    ColocPairSpec {
                        a: channels[pair.a()].clone(),
                        b: channels[pair.b()].clone(),
                        thresholds: [result.thresholds().a(), result.thresholds().b()],
                    }
                })
                .collect::<Vec<_>>();
            let mask = scene
                .mask
                .and_then(|id| scene.objects.get(id))
                .map(|set| set.key().as_str().to_string());
            let settings = scene.coloc.settings();
            Some(ColocSpec {
                settings: ColocSettingsSpec {
                    permutations: settings.permutations(),
                    block: settings.block(),
                    precision: settings.precision().name().to_string(),
                },
                pairs,
                mask,
            })
        };
        let snapshot = Some(SnapshotSpec::of(
            view.as_ref().and_then(ViewSpec::export),
            views.iter().map(|named| named.name.clone()).collect(),
        ));
        let drifts = scene
            .drifts()
            .held()
            .map(|drift| {
                Ok(DriftSpec {
                    channel: channels[drift.channel()].clone(),
                    reference: drift.reference(),
                    lattice: lattice(drift.warps())?,
                    warps: drift.warps().iter().map(warp_spec).collect(),
                })
            })
            .collect::<Result<Vec<_>, ProtocolError>>()?;
        let registration = match scene.registration() {
            registration if registration.is_empty() => None,
            registration => Some(RegistrationSpec {
                reference: channels[registration.reference()].clone(),
                lattice: lattice(registration.warps())?,
                warps: registration.warps().iter().map(warp_spec).collect(),
            }),
        };
        let mask_filter = scene.mask_filter.and_then(|filter| {
            let source = scene.mask.and_then(|mask| scene.objects.get(mask))?;
            let target = scene.objects.get(filter.target())?;
            Some(MaskFilterSpec {
                source: source.key().as_str().to_string(),
                target: target.key().as_str().to_string(),
                shift: filter.shift(),
                field: filter.field().key(),
                minimum: filter.range()[0],
                maximum: filter.range()[1],
            })
        });
        let annotations = scene
            .annotations
            .iter()
            .map(AnnotationSpec::of)
            .collect::<Vec<_>>();
        let profiles = scene
            .profiles
            .iter()
            .map(|profile| {
                let set = scene.objects.get(profile.set()).ok_or_else(|| {
                    ProtocolError::Invalid(
                        "a morphology profile names an object set that left the scene".to_string(),
                    )
                })?;
                Ok(crate::MorphProfileSpec::of(profile, set.key().as_str()))
            })
            .collect::<Result<Vec<_>, ProtocolError>>()?;
        let distance_profiles = scene
            .distance_profiles
            .iter()
            .map(|(set, profile)| {
                let object = scene.objects.get(set).ok_or_else(|| {
                    ProtocolError::Invalid(
                        "a distance profile names an object set that left the scene".to_string(),
                    )
                })?;
                Ok(crate::DistanceProfileSpec::of(
                    profile,
                    object.key().as_str(),
                ))
            })
            .collect::<Result<Vec<_>, ProtocolError>>()?;
        let label_images = scene
            .objects
            .iter()
            .filter(|set| set.label_export().is_some())
            .map(|set| set.key().as_str().to_string())
            .collect::<Vec<_>>();
        let animation_specs = animations
            .entries()
            .iter()
            .map(|entry| crate::AnimationSpec::of(entry.name(), entry.timeline()))
            .collect::<Vec<_>>();
        let selected_animation = Some(animations.current_name().to_string());
        let mut protocol = Protocol {
            origin: Some(OriginSpec::of(scene, fingerprint)),
            stitch: carried.and_then(|protocol| protocol.stitch.clone()),
            region: RegionSpec::of(scene.region, scene.dataset.world_size()),
            render: Some(RenderSpec::of(scene.shading, scene.exposure, scene.clip)),
            channels: specs,
            derived,
            drifts,
            registration,
            mask_radius: scene.mask_radius,
            mask_filter,
            annotations,
            profiles,
            distance_profiles,
            sets,
            relations,
            coloc,
            composition: carried.and_then(|protocol| protocol.composition.clone()),
            label_images,
            view,
            animations: animation_specs,
            selected_animation,
            views,
            snapshot,
            figure: None,
            overrides: carried.map_or_else(Vec::new, |protocol| protocol.overrides.clone()),
            disabled: Vec::new(),
        };
        if let Some(carried) = carried {
            let steps = protocol
                .workflow()
                .into_iter()
                .map(|step| step.id)
                .collect::<Vec<_>>();
            protocol.disabled = carried
                .disabled
                .iter()
                .filter(|step| steps.contains(step))
                .cloned()
                .collect();
        }
        protocol.checked()
    }
}

fn source(
    scene: &Scene,
    channels: &[String],
    set: &ObjectSet,
) -> Result<SourceSpec, ProtocolError> {
    match set.provenance() {
        Provenance::Detection => {
            let blank = (0..set.frame_count()).all(|time| set.frame_handle(time).is_none())
                && matches!(
                    set.surface_seeds(),
                    Seeds::Points(frames) if frames.iter().all(Vec::is_empty)
                );
            if blank {
                Ok(SourceSpec::Empty {
                    object: set.kind().key().to_string(),
                    channel: channels[set.channel()].clone(),
                })
            } else {
                detection(
                    scene,
                    &channels[set.channel()],
                    set.params(),
                    set.surface_seeds(),
                )
            }
        }
        Provenance::Segmented { params } => {
            segments(&channels[set.channel()], params, scene, set.surface_seeds())
        }
        Provenance::Imported { label } => Ok(SourceSpec::Labels {
            label: label.clone(),
        }),
        Provenance::Interop { file, .. } => Ok(match set.localization() {
            Some(localizations) => SourceSpec::Localizations {
                channel: channels[set.channel()].clone(),
                file: file.clone(),
                molecules: crate::MoleculesSpec::of(localizations),
            },
            None => SourceSpec::External { file: file.clone() },
        }),
        Provenance::Localized { params } => {
            let localizations = set.localization().ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} carries no localization source to capture",
                    set.name()
                ))
            })?;
            Ok(SourceSpec::FrameLocalizations {
                channel: channels[set.channel()].clone(),
                diameter: params.diameter(),
                contrast: params.contrast(),
                molecules: crate::MoleculesSpec::of(localizations),
            })
        }
        Provenance::Attached { .. } | Provenance::Traced { .. } => {
            Err(ProtocolError::Invalid(format!(
                "{} is derived from its dataset and does not belong to a protocol",
                set.name()
            )))
        }
        Provenance::Filtered { source, criteria } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} filters an object set that left the scene",
                    set.name()
                ))
            })?;
            Ok(SourceSpec::Filtered {
                source: reference.key().as_str().to_string(),
                group: criteria.group().key().to_string(),
                filters: criteria
                    .filters()
                    .iter()
                    .map(|filter| FilterSpec::of_range(filter.key(), filter))
                    .collect(),
                lasso: criteria.lasso().map(|lasso| LassoSpec {
                    x: lasso.x().to_string(),
                    y: lasso.y().to_string(),
                    points: lasso.points().to_vec(),
                }),
            })
        }
        Provenance::Copied { source } => match scene.objects.get(*source) {
            Some(reference) => Ok(SourceSpec::Copy {
                source: reference.key().as_str().to_string(),
            }),
            None => detection(
                scene,
                &channels[set.channel()],
                set.params(),
                set.surface_seeds(),
            ),
        },
        Provenance::Transformed {
            source,
            pinned,
            params,
        } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} transforms an object set that left the scene",
                    set.name()
                ))
            })?;
            Ok(SourceSpec::Transformed {
                source: reference.key().as_str().to_string(),
                plugin: pinned.name().to_string(),
                sha256: pinned.digest(),
                params: params.clone(),
            })
        }
        Provenance::Edited { source, edits } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} edits an object set that left the scene",
                    set.name()
                ))
            })?;
            Ok(SourceSpec::Edited {
                source: reference.key().as_str().to_string(),
                edits: edits.iter().map(SurfaceEditSpec::of).collect(),
            })
        }
        Provenance::FilamentEdited { source, edits } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} edits an object set that left the scene",
                    set.name()
                ))
            })?;
            Ok(SourceSpec::FilamentEdited {
                source: reference.key().as_str().to_string(),
                edits: edits.iter().map(crate::FilamentEditSpec::of).collect(),
            })
        }
        Provenance::Spines { source, edits } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} detects spines from an object set that left the scene",
                    set.name()
                ))
            })?;
            Ok(SourceSpec::Spines {
                source: reference.key().as_str().to_string(),
                edits: edits.iter().map(crate::SpineEditSpec::of).collect(),
            })
        }
        Provenance::SpotEdited { source, edits } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} edits an object set that left the scene",
                    set.name()
                ))
            })?;
            Ok(SourceSpec::SpotEdited {
                source: reference.key().as_str().to_string(),
                edits: edits.iter().map(crate::SpotEditSpec::of).collect(),
            })
        }
        Provenance::Masked { source, strokes } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} paints an object set that left the scene",
                    set.name()
                ))
            })?;
            Ok(SourceSpec::Masked {
                source: reference.key().as_str().to_string(),
                edits: strokes.iter().map(MaskEditSpec::of).collect(),
            })
        }
        Provenance::Merged { parts } => Ok(SourceSpec::Merged {
            parts: parts
                .iter()
                .map(|part| part_spec(scene, channels, part))
                .collect::<Result<Vec<_>, ProtocolError>>()?,
        }),
        Provenance::Boolean {
            operator,
            left,
            right,
        } => {
            let left = scene.objects.get(*left).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} combines an object set that left the scene",
                    set.name()
                ))
            })?;
            let right = scene.objects.get(*right).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} combines an object set that left the scene",
                    set.name()
                ))
            })?;
            Ok(SourceSpec::Boolean {
                operator: crate::SetOperator::of(*operator),
                left: left.key().as_str().to_string(),
                right: right.key().as_str().to_string(),
            })
        }
    }
}

fn part_spec(scene: &Scene, channels: &[String], part: &Recipe) -> Result<PartSpec, ProtocolError> {
    let source = match part.provenance() {
        Provenance::Detection => detection(
            scene,
            &channels[part.channel()],
            part.params(),
            part.seeds(),
        )?,
        Provenance::Segmented { params } => {
            segments(&channels[part.channel()], params, scene, part.seeds())?
        }
        Provenance::Imported { label } => SourceSpec::Labels {
            label: label.clone(),
        },
        Provenance::Interop { file, .. } => SourceSpec::External { file: file.clone() },
        Provenance::Localized { .. } => {
            return Err(ProtocolError::Invalid(format!(
                "{} localizes from frames and cannot be a merged part",
                part.name()
            )));
        }
        Provenance::Attached { .. } | Provenance::Traced { .. } => {
            return Err(ProtocolError::Invalid(format!(
                "{} is derived from its dataset and does not belong to a protocol",
                part.name()
            )));
        }
        Provenance::Filtered { source, criteria } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} filters an object set that left the scene",
                    part.name()
                ))
            })?;
            SourceSpec::Filtered {
                source: reference.key().as_str().to_string(),
                group: criteria.group().key().to_string(),
                filters: criteria
                    .filters()
                    .iter()
                    .map(|filter| FilterSpec::of_range(filter.key(), filter))
                    .collect(),
                lasso: criteria.lasso().map(|lasso| LassoSpec {
                    x: lasso.x().to_string(),
                    y: lasso.y().to_string(),
                    points: lasso.points().to_vec(),
                }),
            }
        }
        Provenance::Copied { source } => match scene.objects.get(*source) {
            Some(reference) => SourceSpec::Copy {
                source: reference.key().as_str().to_string(),
            },
            None => detection(
                scene,
                &channels[part.channel()],
                part.params(),
                part.seeds(),
            )?,
        },
        Provenance::Transformed {
            source,
            pinned,
            params,
        } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} transforms an object set that left the scene",
                    part.name()
                ))
            })?;
            SourceSpec::Transformed {
                source: reference.key().as_str().to_string(),
                plugin: pinned.name().to_string(),
                sha256: pinned.digest(),
                params: params.clone(),
            }
        }
        Provenance::Edited { source, edits } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} edits an object set that left the scene",
                    part.name()
                ))
            })?;
            SourceSpec::Edited {
                source: reference.key().as_str().to_string(),
                edits: edits.iter().map(SurfaceEditSpec::of).collect(),
            }
        }
        Provenance::FilamentEdited { source, edits } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} edits an object set that left the scene",
                    part.name()
                ))
            })?;
            SourceSpec::FilamentEdited {
                source: reference.key().as_str().to_string(),
                edits: edits.iter().map(crate::FilamentEditSpec::of).collect(),
            }
        }
        Provenance::Spines { source, edits } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} detects spines from an object set that left the scene",
                    part.name()
                ))
            })?;
            SourceSpec::Spines {
                source: reference.key().as_str().to_string(),
                edits: edits.iter().map(crate::SpineEditSpec::of).collect(),
            }
        }
        Provenance::SpotEdited { source, edits } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} edits an object set that left the scene",
                    part.name()
                ))
            })?;
            SourceSpec::SpotEdited {
                source: reference.key().as_str().to_string(),
                edits: edits.iter().map(crate::SpotEditSpec::of).collect(),
            }
        }
        Provenance::Masked { source, strokes } => {
            let reference = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} paints an object set that left the scene",
                    part.name()
                ))
            })?;
            SourceSpec::Masked {
                source: reference.key().as_str().to_string(),
                edits: strokes.iter().map(MaskEditSpec::of).collect(),
            }
        }
        Provenance::Merged { parts } => SourceSpec::Merged {
            parts: parts
                .iter()
                .map(|nested| part_spec(scene, channels, nested))
                .collect::<Result<Vec<_>, ProtocolError>>()?,
        },
        Provenance::Boolean {
            operator,
            left,
            right,
        } => {
            let left = scene.objects.get(*left).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} combines an object set that left the scene",
                    part.name()
                ))
            })?;
            let right = scene.objects.get(*right).ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "{} combines an object set that left the scene",
                    part.name()
                ))
            })?;
            SourceSpec::Boolean {
                operator: crate::SetOperator::of(*operator),
                left: left.key().as_str().to_string(),
                right: right.key().as_str().to_string(),
            }
        }
    };
    Ok(PartSpec {
        name: part.name().to_string(),
        source,
        curation: CurationSpec::of(part.curation()),
    })
}

fn detection(
    scene: &Scene,
    channel: &str,
    params: ObjectParams,
    seeds: &Seeds,
) -> Result<SourceSpec, ProtocolError> {
    match params {
        ObjectParams::Spots(params) => Ok(SourceSpec::Spots {
            channel: channel.to_string(),
            diameter: lateral(params.diameter()),
            diameter_y: width(params.diameter()),
            diameter_z: depth(params.diameter()),
            contrast: params.threshold(),
        }),
        ObjectParams::Surfaces(params) => {
            let seed = seed_spec(scene, seeds)?;
            Ok(SourceSpec::Surfaces {
                channel: channel.to_string(),
                threshold: params.threshold().value(),
                threshold_absolute: params.threshold().is_absolute(),
                grain: lateral(params.grain()),
                grain_y: width(params.grain()),
                grain_z: depth(params.grain()),
                split: params.split(),
                min_volume: params.min_volume(),
                opening: params.opening(),
                closing: params.closing(),
                min_sphericity: params.min_sphericity(),
                min_mean_intensity: params.min_mean_intensity(),
                seeds: seed.points,
                seed_source: seed.source,
            })
        }
        ObjectParams::Filaments(params) => {
            let seed = seed_spec(scene, seeds)?;
            Ok(SourceSpec::Filaments {
                channel: channel.to_string(),
                threshold: params.threshold().value(),
                threshold_absolute: params.threshold().is_absolute(),
                min_length: params.min_length(),
                min_diameter: params.min_diameter(),
                max_diameter: params
                    .max_diameter()
                    .is_finite()
                    .then_some(params.max_diameter()),
                seeds: seed.points,
                seed_source: seed.source,
            })
        }
        ObjectParams::Cells(params) => {
            let Seeds::Source(source) = seeds else {
                return Err(ProtocolError::Invalid(
                    "the cells grow from a nucleus object set".to_string(),
                ));
            };
            let source = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(
                    "a cell body grows from an object set that left the scene".to_string(),
                )
            })?;
            Ok(SourceSpec::Cells {
                channel: channel.to_string(),
                reach: params.reach(),
                grain: lateral(params.grain()),
                grain_y: width(params.grain()),
                grain_z: depth(params.grain()),
                seed_source: source.key().as_str().to_string(),
            })
        }
        ObjectParams::Spines(_) => Err(ProtocolError::Invalid(
            "spines are detected from a filament object set".to_string(),
        )),
    }
}

fn lateral(reach: Reach) -> f32 {
    reach.x()
}

fn width(reach: Reach) -> Option<f32> {
    (reach.y() != reach.x()).then(|| reach.y())
}

fn depth(reach: Reach) -> Option<f32> {
    (reach.z() != reach.x()).then(|| reach.z())
}

fn seed_spec(scene: &Scene, seeds: &Seeds) -> Result<SeedSpec, ProtocolError> {
    match seeds {
        Seeds::Points(frames) => Ok(SeedSpec {
            points: frames.clone(),
            source: None,
        }),
        Seeds::Source(source) => {
            let source = scene.objects.get(*source).ok_or_else(|| {
                ProtocolError::Invalid(
                    "a detection seeds from an object set that left the scene".to_string(),
                )
            })?;
            Ok(SeedSpec {
                points: Vec::new(),
                source: Some(source.key().as_str().to_string()),
            })
        }
    }
}

struct SeedSpec {
    points: Vec<Vec<[f32; 3]>>,
    source: Option<String>,
}

fn segments(
    channel: &str,
    params: &SegmentParams,
    scene: &Scene,
    seeds: &Seeds,
) -> Result<SourceSpec, ProtocolError> {
    let seed = seed_spec(scene, seeds)?;
    Ok(SourceSpec::Segments {
        channel: channel.to_string(),
        foreground: params.foreground_threshold(),
        density: params.density_threshold(),
        min_volume: params.minimum_volume(),
        seeds: seed.points,
        seed_source: seed.source,
    })
}

fn ordered(mut sets: Vec<SetSpec>, derived: &[DerivedSpec]) -> Result<Vec<SetSpec>, ProtocolError> {
    let mut ordered: Vec<SetSpec> = Vec::with_capacity(sets.len());
    while !sets.is_empty() {
        let position = sets
            .iter()
            .position(|set| {
                dependencies(set, derived)
                    .iter()
                    .all(|key| ordered.iter().any(|placed| placed.key == *key))
            })
            .ok_or_else(|| {
                ProtocolError::Invalid(
                    "the object sets of the protocol depend on each other in a cycle".to_string(),
                )
            })?;
        ordered.push(sets.remove(position));
    }
    Ok(ordered)
}

fn dependencies(set: &SetSpec, derived: &[DerivedSpec]) -> Vec<String> {
    let mut names = set.mask.iter().cloned().collect::<Vec<_>>();
    collect_dependencies(&set.source, derived, &mut names);
    names
}

fn collect_dependencies(source: &SourceSpec, derived: &[DerivedSpec], names: &mut Vec<String>) {
    if let Some(channel) = source.channel()
        && let Some(set) = mask_set(derived, channel)
    {
        names.push(set.to_string());
    }
    match source {
        SourceSpec::Surfaces { seed_source, .. } | SourceSpec::Segments { seed_source, .. } => {
            names.extend(seed_source.clone())
        }
        SourceSpec::Cells { seed_source, .. } => names.push(seed_source.clone()),
        SourceSpec::Filtered { source, .. }
        | SourceSpec::Copy { source }
        | SourceSpec::Edited { source, .. }
        | SourceSpec::FilamentEdited { source, .. }
        | SourceSpec::SpotEdited { source, .. }
        | SourceSpec::Spines { source, .. }
        | SourceSpec::Masked { source, .. }
        | SourceSpec::Transformed { source, .. } => {
            names.push(source.clone());
        }
        SourceSpec::Merged { parts } => {
            for part in parts {
                collect_dependencies(&part.source, derived, names);
            }
        }
        SourceSpec::Boolean { left, right, .. } => {
            names.push(left.clone());
            names.push(right.clone());
        }
        SourceSpec::Spots { .. }
        | SourceSpec::Filaments { .. }
        | SourceSpec::Labels { .. }
        | SourceSpec::External { .. }
        | SourceSpec::Localizations { .. }
        | SourceSpec::FrameLocalizations { .. }
        | SourceSpec::Empty { .. } => {}
    }
}

fn mask_set<'a>(derived: &'a [DerivedSpec], channel: &str) -> Option<&'a str> {
    derived.iter().find_map(|spec| match spec {
        DerivedSpec::Mask(mask) if mask.name == channel => Some(mask.set.as_str()),
        DerivedSpec::Distance(distance) if distance.name == channel => distance.set.as_deref(),
        _ => None,
    })
}

fn channel_pair(pair: grana_measure::ColocPair, channels: &[String]) -> Option<PairSpec> {
    Some(PairSpec {
        a: channels.get(pair.a())?.clone(),
        b: channels.get(pair.b())?.clone(),
    })
}

fn object_color(
    coloring: &Coloring<ObjectColor>,
    scene: &Scene,
    channels: &[String],
    keys: &[String],
    external: &[grana_scene::ExternalColumn],
    formulas: &[grana_scene::FormulaColumn],
) -> Option<ColorSpec> {
    let metric = coloring.metric()?;
    let color = ColorSpec {
        palette: coloring.palette().name().to_ascii_lowercase(),
        reversed: coloring.reversed(),
        range: coloring.manual().map(|(low, high)| [low, high]),
        key: None,
        target: None,
        field: None,
        aggregate: None,
        child: false,
        shift: 0,
        pair: None,
        external: false,
    };
    Some(match metric {
        ObjectColor::Identity => ColorSpec {
            key: Some(crate::spec::IDENTITY_KEY.to_string()),
            ..color
        },
        ObjectColor::ClassifierClass => ColorSpec {
            key: Some(grana_measure::CLASS_KEY.to_string()),
            ..color
        },
        ObjectColor::ClassifierProbability => ColorSpec {
            key: Some(grana_measure::PROBABILITY_KEY.to_string()),
            ..color
        },
        ObjectColor::Coloc { pair, metric } => ColorSpec {
            key: Some(metric.name().to_string()),
            pair: channel_pair(pair, channels),
            ..color
        },
        ObjectColor::Measurement(measurement) => ColorSpec {
            key: Some(measurement.key(keys)),
            ..color
        },
        ObjectColor::Relation {
            target,
            field,
            shift,
        } => ColorSpec {
            target: Some(scene.objects.get(target)?.key().as_str().to_string()),
            field: Some(field.key()),
            shift,
            ..color
        },
        ObjectColor::Child { target, field } => ColorSpec {
            key: Some(
                field
                    .metric()
                    .map_or_else(|| "count".to_string(), |metric| metric.key(keys)),
            ),
            target: Some(scene.objects.get(target)?.key().as_str().to_string()),
            aggregate: field
                .statistic()
                .map(|statistic| statistic.key().to_string()),
            child: true,
            ..color
        },
        ObjectColor::External(index) => {
            let column = external.get(index as usize)?;
            if !column.is_categorical() {
                return None;
            }
            ColorSpec {
                key: Some(column.key().to_string()),
                external: true,
                ..color
            }
        }
        ObjectColor::Formula(index) => {
            let column = formulas.get(index as usize)?;
            ColorSpec {
                key: Some(column.key().to_string()),
                ..color
            }
        }
    })
}

fn track_color(coloring: &Coloring<TrackColor>, scene: &Scene) -> Option<ColorSpec> {
    let metric = coloring.metric()?;
    let color = ColorSpec {
        key: None,
        target: None,
        field: None,
        aggregate: None,
        child: false,
        shift: 0,
        pair: None,
        palette: coloring.palette().name().to_ascii_lowercase(),
        reversed: coloring.reversed(),
        range: coloring.manual().map(|(low, high)| [low, high]),
        external: false,
    };
    Some(match metric {
        TrackColor::Measurement(measurement) => ColorSpec {
            key: Some(measurement.column().key().to_string()),
            ..color
        },
        TrackColor::Relation {
            target,
            field,
            aggregate,
            shift,
        } => ColorSpec {
            target: Some(scene.objects.get(target)?.key().as_str().to_string()),
            field: Some(field.key()),
            aggregate: Some(aggregate.key().to_string()),
            shift,
            ..color
        },
    })
}

impl MeasureSpec {
    pub fn of(measure: &Measure, scene: &Scene) -> Self {
        let group = measure.group();
        let aggregate = if group == Group::Object {
            Aggregate::MEAN
        } else {
            measure.aggregate()
        };
        let table = measure.table();
        let columns = match (table, measure.visible()) {
            (Some(table), visible) => table
                .columns()
                .iter()
                .zip(visible)
                .filter(|(_, shown)| **shown)
                .map(|(column, _)| column.key().to_string())
                .collect(),
            _ => Vec::new(),
        };
        let filters = match table {
            Some(table) => measure
                .filters()
                .iter()
                .map(|filter| {
                    let column = table
                        .columns()
                        .get(filter.column())
                        .expect("a measure filter names a column of its table");
                    FilterSpec::of_filter(column.key(), filter)
                })
                .collect(),
            None => Vec::new(),
        };
        let axes = table.map(|table| {
            measure
                .axes()
                .map(|axis| table.columns()[axis].key().to_string())
        });
        let lasso = table.and_then(|table| {
            let lasso = measure.lasso()?;
            Some(LassoSpec {
                x: table.columns().get(lasso.x())?.key().to_string(),
                y: table.columns().get(lasso.y())?.key().to_string(),
                points: lasso.points().to_vec(),
            })
        });
        let (plugin, sha256, plugin_params) = match measure.plugin() {
            Some((pinned, params)) => (
                Some(pinned.name().to_string()),
                Some(pinned.digest()),
                params.clone(),
            ),
            None => (None, None, Vec::new()),
        };
        Self {
            group: group.key().to_string(),
            aggregate: aggregate.key().to_string(),
            scope: Some(measure.scope().label().to_string()),
            target: measure
                .target()
                .and_then(|id| scene.objects.get(id))
                .filter(|target| !target.provenance().is_attached())
                .map(|set| set.key().as_str().to_string()),
            visible: measure.visibility(),
            view: Some(measure.view().name().to_string()),
            axes,
            lasso,
            filters,
            columns,
            compare: Vec::new(),
            sort: table.and_then(|table| {
                let (column, descending) = measure.sort()?;
                Some(SortSpec {
                    column: table.columns().get(column)?.key().to_string(),
                    descending,
                })
            }),
            plugin,
            sha256,
            plugin_params,
        }
    }
}

fn warp_spec(warp: &grana_warp::Warp) -> WarpSpec {
    if let Some((matrix, offset)) = warp.affine_parts() {
        return WarpSpec::Affine { matrix, offset };
    }
    match warp.field_grid() {
        Some(grid) => WarpSpec::Field {
            values: grid.values().to_vec(),
        },
        None => WarpSpec::Shift {
            offset: warp.translation(),
        },
    }
}

fn lattice(warps: &[grana_warp::Warp]) -> Result<Option<LatticeSpec>, ProtocolError> {
    let mut lattice: Option<&grana_warp::Grid> = None;
    for warp in warps {
        let Some(grid) = warp.field_grid() else {
            continue;
        };
        match lattice {
            None => lattice = Some(grid),
            Some(held)
                if held.same_lattice(grid) && held.interpolation() == grid.interpolation() => {}
            Some(_) => {
                return Err(ProtocolError::Invalid(
                    "the drift frames carry displacements on different lattices".to_string(),
                ));
            }
        }
    }
    Ok(lattice.map(|grid| LatticeSpec {
        dims: grid.dims(),
        origin: grid.origin(),
        step: grid.step(),
        interpolation: grid.interpolation(),
    }))
}

fn pixel_class(class: grana_scene::PixelStrokeClass) -> Option<u32> {
    class.class()
}

fn operator(operator: grana_scene::BooleanOperator) -> BooleanOperator {
    match operator {
        grana_scene::BooleanOperator::And => BooleanOperator::And,
        grana_scene::BooleanOperator::Or => BooleanOperator::Or,
    }
}
