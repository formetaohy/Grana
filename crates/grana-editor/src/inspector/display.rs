use super::*;

use grana_scene::{RestoreSpec, Scene};

const DEFAULT_APERTURE: f32 = 1.4;
const DEFAULT_ITERATIONS: u32 = RestoreSpec::DEFAULT_ITERATIONS;
const DEFAULT_WAVELENGTH: f32 = 0.52;
const DEFAULT_IMMERSION: f32 = 1.515;
const DEFAULT_SAMPLE: f32 = 1.33;

const PROFILE_COLUMNS: usize = 128;

pub(super) fn restore_fields<'a>(
    ctx: &mut BuildContext<'_, Message>,
    channel: usize,
    spec: &grana_scene::RestoreSpec,
    depth_limit: f32,
) -> Vec<crate::view::View<'a>> {
    let language = ctx.language();
    let iterations = spec.iterations();
    let psf = spec.psf().clone();
    let set = move |psf: Psf, iterations: u32| Command::SetRestore {
        channel,
        psf,
        iterations,
    };
    let mut rows = Vec::new();
    rows.push(view::slider_readout(
        ctx,
        "restore.iterations",
        Some(grana_i18n::inspector::iterations(language)),
        iterations as f32,
        (1.0..=50.0, false),
        &format!("{iterations}"),
        move |value| set(psf.clone(), value.round().max(1.0) as u32),
    ));
    match spec.psf() {
        Psf::Theoretical(params) => {
            let params = *params;
            rows.push(view::slider_readout(
                ctx,
                "restore.aperture",
                Some(grana_i18n::inspector::aperture(language)),
                params.numerical_aperture(),
                (0.3..=1.45, false),
                &format!("{:.2} NA", params.numerical_aperture()),
                move |value| {
                    set(
                        Psf::theoretical(PsfParams::new(
                            value,
                            params.wavelength(),
                            params.immersion(),
                            params.sample(),
                            params.depth(),
                        )),
                        iterations,
                    )
                },
            ));
            rows.push(view::slider_readout(
                ctx,
                "restore.wavelength",
                Some(grana_i18n::inspector::emission(language)),
                params.wavelength(),
                (0.35..=0.8, false),
                &format!("{:.3} µm", params.wavelength()),
                move |value| {
                    set(
                        Psf::theoretical(PsfParams::new(
                            params.numerical_aperture(),
                            value,
                            params.immersion(),
                            params.sample(),
                            params.depth(),
                        )),
                        iterations,
                    )
                },
            ));
            rows.push(view::slider_readout(
                ctx,
                "restore.immersion",
                Some(grana_i18n::inspector::immersion(language)),
                params.immersion(),
                (1.3..=1.6, false),
                &format!("{:.3}", params.immersion()),
                move |value| {
                    set(
                        Psf::theoretical(PsfParams::new(
                            params.numerical_aperture(),
                            params.wavelength(),
                            value,
                            params.sample(),
                            params.depth(),
                        )),
                        iterations,
                    )
                },
            ));
            rows.push(view::slider_readout(
                ctx,
                "restore.sample",
                Some(grana_i18n::inspector::specimen(language)),
                params.sample(),
                (1.0..=1.6, false),
                &format!("{:.3}", params.sample()),
                move |value| {
                    set(
                        Psf::theoretical(PsfParams::new(
                            params.numerical_aperture(),
                            params.wavelength(),
                            params.immersion(),
                            value,
                            params.depth(),
                        )),
                        iterations,
                    )
                },
            ));
            rows.push(view::slider_readout(
                ctx,
                "restore.depth",
                Some(grana_i18n::inspector::depth(language)),
                params.depth(),
                (0.0..=depth_limit, false),
                &format!("{:.1} µm", params.depth()),
                move |value| {
                    set(
                        Psf::theoretical(PsfParams::new(
                            params.numerical_aperture(),
                            params.wavelength(),
                            params.immersion(),
                            params.sample(),
                            value,
                        )),
                        iterations,
                    )
                },
            ));
        }
        Psf::Measured(psf) => {
            let dims = psf.dims();
            rows.push(view::caption(
                ctx,
                &grana_i18n::inspector::measured_psf(
                    language,
                    psf.layers(),
                    dims[0],
                    dims[1],
                    dims[2],
                ),
            ));
            rows.push(
                view::button_with(
                    ctx,
                    grana_i18n::inspector::theoretical_model(language),
                    Role::SurfaceHigh,
                    Length::Fill,
                )
                .press(Message::Command(Command::SetRestore {
                    channel,
                    psf: Psf::theoretical(PsfParams::new(
                        DEFAULT_APERTURE,
                        DEFAULT_WAVELENGTH,
                        DEFAULT_IMMERSION,
                        DEFAULT_SAMPLE,
                        depth_limit * 0.5,
                    )),
                    iterations,
                })),
            );
        }
    }
    rows.push(
        view::button_with(
            ctx,
            grana_i18n::inspector::import_psf(language),
            Role::SurfaceHigh,
            Length::Fill,
        )
        .press(Message::Command(Command::ImportRestorePsf { channel })),
    );
    rows.push(
        view::button_with(
            ctx,
            grana_i18n::inspector::export_psf(language),
            Role::SurfaceHigh,
            Length::Fill,
        )
        .press(Message::Command(Command::ExportPsf { channel })),
    );
    rows
}

pub(super) fn display<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let scene = state.scene;
    let index = scene.selected;
    let channel_name = scene.channel(index).name().to_string();
    let tint = scene.channels[index].tint();
    let indexed = scene.channel(index).indexed();
    let data = scene.channel(index).intensity();
    let current = scene.channels[index].window;
    let start = current.min();
    let end = current.max();
    let available = data.min()..=data.max();
    let opacity = scene.channels[index].opacity;
    let transfer = scene.channels[index].transfer().clone();
    let gradient = transfer_colors(&transfer);
    let width = card_width();
    let language = ctx.language();
    let mut children = Vec::new();
    children.push(view::card_title(
        ctx,
        Icon::Sliders,
        grana_i18n::inspector::display(language),
        Some(&channel_name),
    ));
    if !indexed {
        let profile = scene.channel(index).histogram().map(|histogram| {
            grana_ui::HistogramProfile::new(histogram.profiled(data, PROFILE_COLUMNS))
        });
        children.push(
            grana_ui::widget::range_slider(start, end, available, &gradient, profile)
                .key(Key::new("display.window"))
                .on_range(move |low, high| {
                    Message::Command(Command::SetWindow {
                        channel: index,
                        window: Intensity::new(low.min(high), low.max(high)),
                    })
                }),
        );
        let mono = theme.font(Level::Monospace);
        let minimum = grana_i18n::inspector::minimum_readout(
            language,
            &grana_measure::significant(start.into(), 4),
        );
        let maximum = grana_i18n::inspector::maximum_readout(
            language,
            &grana_measure::significant(end.into(), 4),
        );
        children.push(grana_ui::canvas(Length::Fill, 15.0).view(
            (minimum.clone(), maximum.clone()),
            move |_, painter, info| {
                let rect = info.rect;
                let style = TextStyle::new(mono, palette.on_surface_variant());
                painter.text_in(
                    Rect::from_min_size(rect.min, Vec2::new(rect.width() * 0.5, rect.height())),
                    &minimum,
                    style,
                    Align::Center,
                );
                painter.text_in(
                    rect,
                    &maximum,
                    TextStyle::new(mono, palette.on_surface_variant()).aligned(Align::End),
                    Align::Center,
                );
            },
        ));
    } else {
        children.push(grana_ui::widget::gradient_bar(&gradient, 14.0));
    }
    let opacity_readout = format!("{:.0}%", opacity * 100.0);
    children.push(view::slider_readout(
        ctx,
        "display.opacity",
        Some(grana_i18n::inspector::opacity(language)),
        opacity,
        (0.0..=1.0, false),
        &opacity_readout,
        move |value| Command::SetChannelOpacity {
            channel: index,
            opacity: value.clamp(0.0, 1.0),
        },
    ));
    let measurable = !indexed && scene.channel(index).histogram().is_some();
    if !indexed {
        let gamma = scene.channels[index].gamma;
        children.push(view::slider_readout(
            ctx,
            "display.gamma",
            Some(grana_i18n::inspector::gamma(language)),
            gamma,
            (
                grana_volume::GAMMA_MINIMUM..=grana_volume::GAMMA_MAXIMUM,
                false,
            ),
            &format!("{gamma:.2}"),
            move |value| Command::SetChannelGamma {
                channel: index,
                gamma: value.clamp(grana_volume::GAMMA_MINIMUM, grana_volume::GAMMA_MAXIMUM),
            },
        ));
        if measurable {
            let equalized = scene.channels[index].equalized;
            children.push(
                grana_ui::widget::checkbox(
                    ctx.theme(),
                    grana_i18n::inspector::equalize(language),
                    equalized,
                )
                .key(Key::new("display.equalize"))
                .on_toggle(move |value| {
                    Message::Command(Command::SetChannelEqualized {
                        channel: index,
                        equalized: value,
                    })
                }),
            );
        }
    }
    let projection = scene.channels[index].projection();
    let modes = Projection::ALL.map(|mode| projection_label(language, mode));
    children.push(view::segmented_fill(
        ctx,
        "display.projection",
        &modes,
        projection.index(),
        move |selected| {
            Message::Command(Command::SetChannelProjection {
                channel: index,
                projection: Projection::from_index(selected)
                    .expect("the segment names a projection mode"),
            })
        },
    ));
    if !indexed {
        let colors = ctx.color_field(
            grana_ui::Key::new("display.tint"),
            tint,
            192.0,
            move |chosen: [f32; 3]| {
                Message::Command(Command::SetChannelTint {
                    channel: index,
                    tint: chosen,
                })
            },
        );
        children.push(view::form_row(
            ctx,
            grana_i18n::inspector::base_color(language),
            colors,
        ));
        let mut buttons = vec![
            view::button_with(
                ctx,
                grana_i18n::inspector::auto(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .press(Message::Command(Command::ResetWindow(index))),
        ];
        if measurable {
            buttons.push(
                view::button_with(
                    ctx,
                    grana_i18n::inspector::percentile(language),
                    Role::SurfaceHigh,
                    Length::Fill,
                )
                .press(Message::Command(Command::PercentileWindow(index))),
            );
        }
        buttons.push(
            view::button_with(
                ctx,
                grana_i18n::inspector::tinted(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .press(Message::Command(Command::SetTransfer {
                channel: index,
                transfer: TransferFunction::tinted(tint),
            })),
        );
        buttons.push(
            view::button_with(
                ctx,
                grana_i18n::inspector::gray(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .press(Message::Command(Command::SetTransfer {
                channel: index,
                transfer: TransferFunction::grayscale(),
            })),
        );
        children.push(ctx.button_group(buttons).width(Length::Fill));
    }
    let derived = (index >= scene.base_channels())
        .then(|| scene.derived().get(index - scene.base_channels()))
        .flatten()
        .map(|entry| entry.spec().clone());
    if let Some(operation) = derived.as_ref().map(|spec| spec.operation().clone()) {
        match &operation {
            grana_scene::Operation::Restore(restore) => children.extend(restore_fields(
                ctx,
                index,
                restore,
                scene.dataset.world_size().z.max(1.0),
            )),
            grana_scene::Operation::Smooth(smooth) => children.push(view::slider_event(
                ctx,
                "operator.sigma",
                Some(grana_i18n::inspector::sigma(language)),
                smooth.sigma(),
                0.05..=8.0,
                &format!(
                    "{:.2} {}",
                    smooth.sigma(),
                    grana_measure::Unit::length(scene.space()).suffix()
                ),
                move |value| {
                    Message::Command(Command::SetSmoothChannel {
                        channel: index,
                        sigma: value.clamp(0.05, 8.0),
                    })
                },
            )),
            grana_scene::Operation::Threshold(threshold) => {
                let source = derived.as_ref().map_or(0, |spec| spec.source());
                let range = scene.dataset.channels()[source].intensity();
                let value = threshold.threshold();
                let mut minimum = range.min();
                let mut maximum = range.max();
                if !(maximum.is_finite() && minimum.is_finite()) || maximum <= minimum {
                    minimum = value - 0.5;
                    maximum = value + 0.5;
                }
                let minimum = minimum.min(value);
                let maximum = maximum.max(value);
                let maximum = if maximum > minimum {
                    maximum
                } else {
                    minimum + 1.0
                };
                children.push(view::slider_event(
                    ctx,
                    "operator.threshold",
                    Some(grana_i18n::inspector::threshold(language)),
                    value,
                    minimum..=maximum,
                    &grana_measure::significant(f64::from(value), 4),
                    move |value| {
                        Message::Command(Command::SetThresholdChannel {
                            channel: index,
                            threshold: value.clamp(minimum, maximum),
                        })
                    },
                ));
                let automatic = scene.dataset.channels()[source]
                    .histogram()
                    .and_then(grana_volume::Histogram::otsu);
                if let Some(threshold) = automatic {
                    children.push(
                        view::button_with(
                            ctx,
                            grana_i18n::inspector::auto(language),
                            Role::SurfaceHigh,
                            Length::Fill,
                        )
                        .named("operator.threshold.auto")
                        .press(Message::Command(
                            Command::SetThresholdChannel {
                                channel: index,
                                threshold,
                            },
                        )),
                    );
                }
            }
            grana_scene::Operation::Median(median) => {
                let voxel = scene.dataset.voxel_size().min_element().max(1.0e-4);
                let current = median.radius();
                let minimum = current.min(voxel * 0.25);
                let maximum = current.max(voxel * 2.0);
                let maximum = if maximum > minimum {
                    maximum
                } else {
                    minimum + 1.0
                };
                children.push(view::slider_event(
                    ctx,
                    "operator.median.radius",
                    Some(grana_i18n::inspector::radius(language)),
                    current,
                    minimum..=maximum,
                    &format!(
                        "{:.2} {}",
                        current,
                        grana_measure::Unit::length(scene.space()).suffix()
                    ),
                    move |value| {
                        Message::Command(Command::SetMedianChannel {
                            channel: index,
                            radius: value.clamp(minimum, maximum),
                        })
                    },
                ));
            }
            grana_scene::Operation::Morphology(morphology) => {
                let voxel = scene.dataset.voxel_size().min_element().max(1.0e-4);
                let current = morphology.radius();
                let limit = grana_scene::morphology_limit(
                    morphology.kind(),
                    scene.dataset.spacing(),
                    scene.dataset.extent(),
                );
                let minimum = current.min(voxel * 0.25).max(1.0e-4);
                let maximum = current.max(limit).max(minimum * 2.0);
                children.push(view::slider_event(
                    ctx,
                    "operator.morphology.radius",
                    Some(grana_i18n::inspector::radius(language)),
                    current,
                    minimum..=maximum,
                    &format!(
                        "{:.2} {}",
                        current,
                        grana_measure::Unit::length(scene.space()).suffix()
                    ),
                    move |value| {
                        Message::Command(Command::SetMorphologyChannel {
                            channel: index,
                            radius: value.clamp(minimum, maximum),
                        })
                    },
                ));
            }
            grana_scene::Operation::Enhance(enhancement) => {
                let limit =
                    grana_scene::enhancement_limit(scene.dataset.spacing(), scene.dataset.extent())
                        .max(0.0001);
                let current = enhancement.sigma();
                let minimum = (limit * 0.01).max(0.0001).min(current);
                let maximum = current.max(limit).max(minimum * 2.0);
                children.push(view::slider_event(
                    ctx,
                    "operator.enhance.sigma",
                    Some(grana_i18n::inspector::sigma(language)),
                    current,
                    minimum..=maximum,
                    &format!(
                        "{:.2} {}",
                        current,
                        grana_measure::Unit::length(scene.space()).suffix()
                    ),
                    move |value| {
                        Message::Command(Command::SetEnhanceChannel {
                            channel: index,
                            sigma: value.clamp(minimum, maximum),
                        })
                    },
                ));
            }
            grana_scene::Operation::Background(background) => {
                children.push(view::slider_event(
                    ctx,
                    "operator.radius",
                    Some(grana_i18n::inspector::radius(language)),
                    background.radius(),
                    0.2..=40.0,
                    &format!(
                        "{:.2} {}",
                        background.radius(),
                        grana_measure::Unit::length(scene.space()).suffix()
                    ),
                    move |value| {
                        Message::Command(Command::SetBackgroundChannel {
                            channel: index,
                            radius: value.clamp(0.2, 40.0),
                        })
                    },
                ));
            }
            grana_scene::Operation::Ratio(ratio) => {
                let denominator = scene.channel(ratio.denominator()).name().to_string();
                children.push(view::weak(
                    ctx,
                    &grana_i18n::inspector::divides(
                        language,
                        scene
                            .channel(derived.as_ref().expect("a ratio channel exists").source())
                            .name(),
                        &denominator,
                    ),
                ));
            }
            grana_scene::Operation::Linear(linear) => {
                children.extend(arithmetic_fields(ctx, index, linear, scene, width));
            }
            grana_scene::Operation::Boolean(boolean) => {
                children.extend(boolean_fields(ctx, index, boolean, scene));
            }
            grana_scene::Operation::Distance(distance) => {
                let limit = scene.distance_limit();
                let current = distance.max_distance();
                let minimum = (limit * 0.01).max(1.0e-6).min(limit);
                children.push(view::slider_event(
                    ctx,
                    "operator.distance.range",
                    Some(grana_i18n::inspector::max_distance(language)),
                    current,
                    minimum..=limit,
                    &format!(
                        "{:.2} {}",
                        current,
                        grana_measure::Unit::length(scene.space()).suffix()
                    ),
                    move |value| {
                        Message::Command(Command::SetDistanceChannel {
                            channel: index,
                            max_distance: value.clamp(minimum, limit),
                        })
                    },
                ));
            }
            grana_scene::Operation::Mask { .. } => {}
            grana_scene::Operation::Bleach => {}
            grana_scene::Operation::PixelClassifier(classifier) => {
                children.extend(super::classifier::pixel_classifier_fields(
                    ctx, state, index, classifier, width,
                ));
            }
            grana_scene::Operation::Plugin(plugin) => {
                children.push(view::weak(
                    ctx,
                    &grana_i18n::inspector::processed_by(language, plugin.pinned().name()),
                ));
                let registry = grana_plugin_host::Registry::installed();
                let entry = registry
                    .entries()
                    .into_iter()
                    .find(|entry| entry.pinned() == *plugin.pinned());
                if let Some(entry) = entry {
                    let capability = grana_plugin_api::Capability::Channel;
                    let declared = entry.parameters(capability).to_vec();
                    let mut values = entry.defaults(capability);
                    for ((slot, held), parameter) in
                        values.iter_mut().zip(plugin.params()).zip(&declared)
                    {
                        *slot = parameter.clamp(*held);
                    }
                    for (slot, parameter) in declared.iter().enumerate() {
                        let base = values.clone();
                        let (minimum, maximum) = (parameter.minimum, parameter.maximum);
                        children.push(view::slider_event(
                            ctx,
                            &format!("operator.plugin.{index}.{slot}"),
                            Some(&parameter.name),
                            values[slot],
                            minimum..=maximum,
                            &format!("{:.3}", values[slot]),
                            move |value| {
                                let mut next = base.clone();
                                next[slot] = value.clamp(minimum, maximum);
                                Message::Command(Command::SetPluginChannel {
                                    channel: index,
                                    params: next,
                                })
                            },
                        ));
                    }
                }
            }
        }
    }
    if !indexed {
        let key = Key::new("display.transfer");
        let open = state.workspace.disclosures.is_open(key);
        let mut curve = Vec::new();
        if open {
            curve.extend(crate::transfer::edit(
                ctx,
                "display.transfer",
                index,
                &transfer,
                tint,
                current,
                width,
            ));
        }
        children.push(disclosure(
            ctx,
            "display.transfer",
            grana_i18n::inspector::transfer_curve(language),
            open,
            curve,
        ));
    }
    if derived.is_some() && state.access.author() {
        children.push(
            view::button_with(
                ctx,
                grana_i18n::inspector::remove_channel(language),
                Role::Error,
                Length::Fill,
            )
            .named("display.derived.remove")
            .press(Message::Command(Command::RemoveDerivedChannel {
                channel: index,
            })),
        );
    }
    if state.access.author() {
        let ops_key = Key::new("display.operators");
        let ops_open = state.workspace.disclosures.is_open(ops_key);
        let mut ops = Vec::new();
        if ops_open {
            let voxel = scene.dataset.voxel_size().min_element();
            let sigma = voxel.max(0.05);
            let radius = (10.0 * voxel).max(1.0);
            let smooth = view::button_with(
                ctx,
                grana_i18n::inspector::smooth(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("operator.smooth")
            .press(Message::Command(Command::AddSmoothChannel {
                source: index,
                sigma,
            }));
            let median = view::button_with(
                ctx,
                grana_i18n::inspector::median(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("operator.median")
            .press(Message::Command(Command::AddMedianChannel {
                source: index,
                radius: voxel.max(1.0e-4),
            }));
            let threshold = view::button_with(
                ctx,
                grana_i18n::inspector::threshold(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("operator.threshold")
            .press(Message::Command(Command::AddThresholdChannel {
                source: index,
                threshold: 0.5
                    * (scene.channels[index].window.min() + scene.channels[index].window.max()),
            }));
            let morphology = |ctx: &mut BuildContext<'_, Message>,
                              suffix: &str,
                              label: &str,
                              kind: grana_scene::MorphologyKind| {
                let limit = grana_scene::morphology_limit(
                    kind,
                    scene.dataset.spacing(),
                    scene.dataset.extent(),
                );
                let default_radius = if limit > 0.0 {
                    voxel.max(1.0e-4).min(limit)
                } else {
                    voxel.max(1.0e-4)
                };
                view::button_with(ctx, label, Role::SurfaceHigh, Length::Fill)
                    .named(&format!("operator.morphology.{suffix}"))
                    .press(Message::Command(Command::AddMorphologyChannel {
                        source: index,
                        kind,
                        radius: default_radius,
                    }))
            };
            let dilate = morphology(
                ctx,
                "dilate",
                grana_i18n::inspector::dilate(language),
                grana_scene::MorphologyKind::Dilate,
            );
            let erode = morphology(
                ctx,
                "erode",
                grana_i18n::inspector::erode(language),
                grana_scene::MorphologyKind::Erode,
            );
            let open = morphology(
                ctx,
                "open",
                grana_i18n::inspector::morph_open(language),
                grana_scene::MorphologyKind::Open,
            );
            let close = morphology(
                ctx,
                "close",
                grana_i18n::inspector::morph_close(language),
                grana_scene::MorphologyKind::Close,
            );
            let top_hat = morphology(
                ctx,
                "top_hat",
                grana_i18n::inspector::morph_top_hat(language),
                grana_scene::MorphologyKind::TopHat,
            );
            let black_hat = morphology(
                ctx,
                "black_hat",
                grana_i18n::inspector::morph_black_hat(language),
                grana_scene::MorphologyKind::BlackHat,
            );
            let limit =
                grana_scene::enhancement_limit(scene.dataset.spacing(), scene.dataset.extent());
            let enhance_sigma = if limit > 0.0 {
                (2.0 * voxel).clamp(0.05, 8.0).min(limit * 0.5).max(0.0001)
            } else {
                voxel.max(0.0001)
            };
            let enhance = |ctx: &mut BuildContext<'_, Message>,
                           suffix: &str,
                           label: &str,
                           kind: grana_scene::EnhanceKind| {
                view::button_with(ctx, label, Role::SurfaceHigh, Length::Fill)
                    .named(&format!("operator.enhance.{suffix}"))
                    .press(Message::Command(Command::AddEnhanceChannel {
                        source: index,
                        kind,
                        sigma: enhance_sigma,
                    }))
            };
            let gradient = enhance(
                ctx,
                "gradient",
                grana_i18n::inspector::gradient(language),
                grana_scene::EnhanceKind::Gradient,
            );
            let tubeness = enhance(
                ctx,
                "tubeness",
                grana_i18n::inspector::tubeness(language),
                grana_scene::EnhanceKind::Tubeness,
            );
            let dog = enhance(
                ctx,
                "dog",
                grana_i18n::inspector::dog(language),
                grana_scene::EnhanceKind::Dog,
            );
            let background = view::button_with(
                ctx,
                grana_i18n::inspector::background(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("operator.background")
            .press(Message::Command(Command::AddBackgroundChannel {
                source: index,
                radius,
            }));
            let ratio = view::button_with(
                ctx,
                grana_i18n::inspector::ratio(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("display.ratio")
            .press(Message::Noop);
            let bleach = view::button_with(
                ctx,
                grana_i18n::inspector::bleach(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("operator.bleach")
            .press(Message::Command(Command::AddBleachChannel {
                source: index,
            }));
            let arithmetic = view::button_with(
                ctx,
                grana_i18n::inspector::arithmetic(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("display.arithmetic")
            .press(arithmetic_message(scene, index));
            let boolean = view::button_with(
                ctx,
                grana_i18n::inspector::boolean(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("display.boolean")
            .press(Message::Noop);
            let distance = view::button_with(
                ctx,
                grana_i18n::inspector::distance(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("operator.distance")
            .press(Message::Command(Command::AddDistanceChannel {
                source: index,
            }));
            let classifier = view::button_with(
                ctx,
                grana_i18n::pixel::operator(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("display.classifier")
            .press(Message::Command(Command::AddPixelClassifier {
                source: index,
            }));
            ops.push(ctx.button_group_grid(
                2,
                [
                    smooth, median, dilate, erode, open, close, top_hat, black_hat, gradient,
                    tubeness, dog, threshold, background, ratio, bleach, arithmetic, boolean,
                    distance, classifier,
                ],
            ));
            let ratio_edit = matches!(
                derived.as_ref().map(|spec| spec.operation()),
                Some(grana_scene::Operation::Ratio(_))
            );
            let mut ratio_rows = Vec::new();
            for (candidate, info) in scene.dataset.channels().iter().enumerate() {
                if candidate == index {
                    continue;
                }
                let command = if ratio_edit {
                    Command::SetRatioChannel {
                        channel: index,
                        denominator: candidate,
                    }
                } else {
                    Command::AddRatioChannel {
                        numerator: index,
                        denominator: candidate,
                    }
                };
                ratio_rows.push(view::menu_row(
                    ctx,
                    &format!("display.ratio.{candidate}"),
                    info.name(),
                    false,
                    Some(Message::Command(command)),
                ));
            }
            ops.push(view::menu(
                ctx,
                Key::new("display.ratio"),
                220.0,
                ratio_rows,
            ));
            ops.push(boolean_menu(ctx, scene, index));
            let registry = grana_plugin_host::Registry::installed();
            for failure in registry.failures() {
                ops.push(view::weak(
                    ctx,
                    &grana_i18n::inspector::plugin_failure(language, &failure),
                ));
            }
            let channel_plugins = registry
                .entries()
                .into_iter()
                .filter(|entry| entry.capabilities().channel)
                .collect::<Vec<_>>();
            if !channel_plugins.is_empty() {
                let key = "display.plugins";
                let open = state.workspace.disclosures.is_open(Key::new(key));
                let mut rows = Vec::new();
                for entry in &channel_plugins {
                    let capability = grana_plugin_api::Capability::Channel;
                    let values = state.workspace.plugin_values(entry, capability);
                    rows.extend(view::plugin_sliders(
                        ctx,
                        &format!("display.plugin.{}", entry.name()),
                        entry,
                        capability,
                        &values,
                    ));
                    rows.push(
                        view::button_with(ctx, entry.name(), Role::SurfaceHigh, Length::Fill)
                            .press(Message::Command(Command::AddPluginChannel {
                                source: index,
                                pinned: entry.pinned(),
                                params: values,
                            })),
                    );
                }
                ops.push(disclosure(
                    ctx,
                    key,
                    grana_i18n::inspector::plugins(language),
                    open,
                    rows,
                ));
            }
            if derived.is_none() {
                let depth = scene.dataset.world_size().z * 0.5;
                let psf_key = Key::new("display.psf");
                let psf_open = state.workspace.disclosures.is_open(psf_key);
                let mut calibration = Vec::new();
                if psf_open {
                    calibration.push(view::slider_event(
                        ctx,
                        "restore.bead_threshold",
                        Some(grana_i18n::inspector::bead_threshold(language)),
                        state.workspace.psf_threshold,
                        2.0..=20.0,
                        &format!("{:.1} σ", state.workspace.psf_threshold),
                        Message::SetPsfThreshold,
                    ));
                    calibration.push(view::slider_event(
                        ctx,
                        "restore.bead_separation",
                        Some(grana_i18n::inspector::bead_spacing(language)),
                        state.workspace.psf_separation,
                        0.3..=5.0,
                        &format!("{:.1} µm", state.workspace.psf_separation),
                        Message::SetPsfSeparation,
                    ));
                }
                ops.push(disclosure(
                    ctx,
                    "display.psf",
                    grana_i18n::inspector::bead_calibration(language),
                    psf_open,
                    calibration,
                ));
                let deconvolve = view::button_with(
                    ctx,
                    grana_i18n::inspector::deconvolve(language),
                    Role::Tonal,
                    Length::Fill,
                )
                .named("display.restore.add")
                .press(Message::Command(Command::AddRestoreChannel {
                    source: index,
                    psf: Psf::theoretical(PsfParams::new(
                        DEFAULT_APERTURE,
                        DEFAULT_WAVELENGTH,
                        DEFAULT_IMMERSION,
                        DEFAULT_SAMPLE,
                        depth,
                    )),
                    iterations: DEFAULT_ITERATIONS,
                }));
                let beads = view::button_with(
                    ctx,
                    grana_i18n::inspector::from_beads(language),
                    Role::SurfaceHigh,
                    Length::Fill,
                )
                .named("display.restore.beads")
                .press(Message::Command(Command::CalibratePsf {
                    source: index,
                    threshold: state.workspace.psf_threshold,
                    separation: state.workspace.psf_separation,
                }));
                let psf = view::button_with(
                    ctx,
                    grana_i18n::inspector::from_psf(language),
                    Role::SurfaceHigh,
                    Length::Fill,
                )
                .named("display.restore.psf")
                .press(Message::Command(Command::AddRestoreFromPsf {
                    source: index,
                }));
                ops.push(ctx.button_group([deconvolve, beads, psf]));
            }
        }
        children.push(disclosure(
            ctx,
            "display.operators",
            grana_i18n::inspector::channel_operators(language),
            ops_open,
            ops,
        ));
    }
    view::card(ctx, 8.0, children)
}

fn projection_label(language: grana_i18n::Language, mode: Projection) -> &'static str {
    match mode {
        Projection::Maximum => grana_i18n::inspector::maximum_projection(language),
        Projection::Blend => grana_i18n::inspector::blend(language),
        Projection::Shading => grana_i18n::inspector::normal_shading(language),
    }
}

pub(super) fn transfer_colors(transfer: &TransferFunction) -> Vec<Color> {
    match transfer.stops() {
        Some(stops) => stops
            .iter()
            .map(|stop| {
                let [red, green, blue] = stop.color();
                Color::rgba(red, green, blue, 1.0)
            })
            .collect(),
        None if transfer.is_identity() => transfer
            .lut(64)
            .iter()
            .map(|[red, green, blue, _]| {
                Color::rgba(
                    grana_volume::linear_to_srgb(*red),
                    grana_volume::linear_to_srgb(*green),
                    grana_volume::linear_to_srgb(*blue),
                    1.0,
                )
            })
            .collect(),
        None => transfer
            .colors()
            .iter()
            .map(|[red, green, blue]| Color::rgba(*red, *green, *blue, 1.0))
            .collect(),
    }
}

fn arithmetic_message(scene: &Scene, index: usize) -> Message {
    let channels = scene.dataset.channels().len();
    if channels < 2 {
        return Message::Noop;
    }
    Message::Command(Command::AddArithmeticChannel {
        terms: vec![
            grana_scene::Term::new(index, 1.0),
            grana_scene::Term::new((index + 1) % channels, -1.0),
        ],
        offset: 0.0,
    })
}

fn presence_channels(scene: &Scene, limit: usize) -> Vec<usize> {
    (0..limit)
        .filter(|candidate| {
            scene.channel(*candidate).semantics() == grana_volume::VoxelSemantics::Presence
        })
        .collect()
}

fn boolean_operands(candidates: &[usize], index: usize) -> Option<Vec<usize>> {
    let first = candidates
        .iter()
        .copied()
        .find(|candidate| *candidate == index)
        .or_else(|| candidates.first().copied())?;
    let second = candidates
        .iter()
        .copied()
        .find(|candidate| *candidate != first)?;
    Some(vec![first, second])
}

fn boolean_menu<'a>(
    ctx: &mut BuildContext<'_, Message>,
    scene: &Scene,
    index: usize,
) -> crate::view::View<'a> {
    let language = ctx.language();
    let operands = boolean_operands(
        &presence_channels(scene, scene.dataset.channels().len()),
        index,
    );
    let and = view::menu_row(
        ctx,
        "display.boolean.and",
        grana_i18n::inspector::and(language),
        false,
        operands.as_ref().map(|operands| {
            Message::Command(Command::AddBooleanChannel {
                operator: grana_scene::BooleanOperator::And,
                channels: operands.clone(),
            })
        }),
    );
    let or = view::menu_row(
        ctx,
        "display.boolean.or",
        grana_i18n::inspector::or(language),
        false,
        operands.as_ref().map(|operands| {
            Message::Command(Command::AddBooleanChannel {
                operator: grana_scene::BooleanOperator::Or,
                channels: operands.clone(),
            })
        }),
    );
    view::menu(ctx, Key::new("display.boolean"), 220.0, vec![and, or])
}

fn arithmetic_fields<'a>(
    ctx: &mut BuildContext<'_, Message>,
    channel: usize,
    spec: &grana_scene::LinearSpec,
    scene: &Scene,
    width: f32,
) -> Vec<crate::view::View<'a>> {
    let language = ctx.language();
    let terms = spec.terms().to_vec();
    let offset = spec.offset();
    let gap = ctx.theme().metrics.group_gap();
    let choices = (0..channel)
        .map(|candidate| (candidate, scene.channel(candidate).name().to_string()))
        .collect::<Vec<(usize, String)>>();
    let combo_width = ((width - 28.0 - 2.0 * gap) * 0.42).max(64.0);
    let removals = terms
        .iter()
        .enumerate()
        .map(|(slot, _)| {
            let remaining = terms
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != slot)
                .map(|(_, term)| *term)
                .collect::<Vec<_>>();
            !remaining.is_empty() && !grana_scene::linear_is_identity(&remaining, offset)
        })
        .collect::<Vec<bool>>();
    let mut rows = Vec::with_capacity(terms.len() + 2);
    for (slot, term) in terms.iter().copied().enumerate() {
        let base = terms.clone();
        let selector = combo(
            ctx,
            &format!("display.arithmetic.{channel}.{slot}"),
            Length::Fixed(combo_width),
            combo_width,
            &choices,
            Some(term.channel()),
            move |candidate| {
                let mut next = base.clone();
                next[slot] = grana_scene::Term::new(candidate, next[slot].coefficient());
                Message::Command(Command::SetArithmeticChannel {
                    channel,
                    terms: next,
                    offset,
                })
            },
        );
        let base = terms.clone();
        let coefficient = view::slider_readout(
            ctx,
            &format!("display.arithmetic.{channel}.{slot}.coefficient"),
            Some(grana_i18n::inspector::coefficient(language)),
            term.coefficient(),
            (-8.0..=8.0, false),
            &format!("{:.2}", term.coefficient()),
            move |value| {
                let mut next = base.clone();
                next[slot] = grana_scene::Term::new(next[slot].channel(), value);
                Command::SetArithmeticChannel {
                    channel,
                    terms: next,
                    offset,
                }
            },
        );
        let mut row = vec![selector, coefficient];
        if removals[slot] {
            let base = terms.clone();
            row.push(view::icon_button(
                ctx,
                &format!("display.arithmetic.{channel}.{slot}.remove"),
                Icon::Close,
                28.0,
                Role::Standard,
                grana_i18n::inspector::remove_term(language),
                Message::Command(Command::SetArithmeticChannel {
                    channel,
                    offset,
                    terms: base
                        .into_iter()
                        .enumerate()
                        .filter(|(index, _)| *index != slot)
                        .map(|(_, term)| term)
                        .collect(),
                }),
            ));
        }
        rows.push(grana_ui::row().gap(gap).align(Align::Center).children(row));
    }
    let intensity = scene.channel(channel).intensity();
    let magnitude = intensity.span().max(1.0);
    let range = (intensity.min() - magnitude)..=(intensity.max() + magnitude);
    let base = terms.clone();
    rows.push(view::slider_readout(
        ctx,
        &format!("display.arithmetic.{channel}.offset"),
        Some(grana_i18n::inspector::offset(language)),
        offset.clamp(*range.start(), *range.end()),
        (range, false),
        &format!("{offset:.2}"),
        move |value| Command::SetArithmeticChannel {
            channel,
            terms: base.clone(),
            offset: value,
        },
    ));
    let used = spec
        .terms()
        .iter()
        .map(|term| term.channel())
        .collect::<Vec<usize>>();
    let candidate = (0..channel).find(|candidate| !used.contains(candidate));
    if let Some(candidate) = candidate {
        let mut extended = terms;
        extended.push(grana_scene::Term::new(candidate, 1.0));
        rows.push(
            view::button_with(
                ctx,
                grana_i18n::inspector::add_term(language),
                Role::Tonal,
                Length::Fill,
            )
            .named(&format!("display.arithmetic.{channel}.add"))
            .press(Message::Command(Command::SetArithmeticChannel {
                channel,
                terms: extended,
                offset,
            })),
        );
    }
    rows
}

fn boolean_fields<'a>(
    ctx: &mut BuildContext<'_, Message>,
    channel: usize,
    spec: &grana_scene::BooleanSpec,
    scene: &Scene,
) -> Vec<crate::view::View<'a>> {
    let language = ctx.language();
    let operator = spec.operator();
    let operands = spec.channels().to_vec();
    let options = [
        grana_i18n::inspector::and(language),
        grana_i18n::inspector::or(language),
    ];
    let selected = match operator {
        grana_scene::BooleanOperator::And => 0,
        grana_scene::BooleanOperator::Or => 1,
    };
    let current = operands.clone();
    let mut rows = vec![view::segmented_fill(
        ctx,
        "display.boolean.operator",
        &options,
        selected,
        move |choice| {
            Message::Command(Command::SetBooleanChannel {
                channel,
                operator: match choice {
                    0 => grana_scene::BooleanOperator::And,
                    _ => grana_scene::BooleanOperator::Or,
                },
                channels: current.clone(),
            })
        },
    )];
    for candidate in presence_channels(scene, channel) {
        let checked = operands.contains(&candidate);
        let base = operands.clone();
        rows.push(
            grana_ui::widget::checkbox(ctx.theme(), scene.channel(candidate).name(), checked)
                .key(Key::new(format!("display.boolean.{channel}.{candidate}")))
                .on_toggle(move |value| {
                    if value == checked {
                        return Message::Noop;
                    }
                    let mut next = base.clone();
                    if value {
                        next.push(candidate);
                    } else if base.len() > 2 {
                        next.retain(|operand| *operand != candidate);
                    } else {
                        return Message::Noop;
                    }
                    next.sort_unstable();
                    Message::Command(Command::SetBooleanChannel {
                        channel,
                        operator,
                        channels: next,
                    })
                }),
        );
    }
    rows
}
