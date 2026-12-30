use grana_core::{ChannelInfo, Level};
use grana_measure::ColocSettings;
use grana_object::TrackParams;
use grana_object::{FilamentParams, SpotParams, SurfaceFilter, SurfaceParams, Threshold};
use grana_scene::{ObjectKind, ObjectParams};

use crate::{
    BackgroundSpec, ChannelSpec, ColocPairSpec, ColocSettingsSpec, ColocSpec, DerivedSpec,
    MoleculesSpec, Protocol, ProtocolError, SetSpec, SourceSpec, StainKind, StainSpec,
    TrackExportSpec, TrackSpec, WindowSpec,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolPreset {
    Spots,
    Surfaces,
    Histology,
    Cells,
    Filaments,
    Neurons,
    Tracking,
    CellTracking,
    CellTrackingModel,
    Colocalization,
    Localizations,
}

impl ProtocolPreset {
    pub const ALL: [Self; 11] = [
        Self::Spots,
        Self::Surfaces,
        Self::Histology,
        Self::Cells,
        Self::Filaments,
        Self::Neurons,
        Self::Tracking,
        Self::CellTracking,
        Self::CellTrackingModel,
        Self::Colocalization,
        Self::Localizations,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "spots" => Some(Self::Spots),
            "surfaces" => Some(Self::Surfaces),
            "histology" => Some(Self::Histology),
            "cells" => Some(Self::Cells),
            "filaments" => Some(Self::Filaments),
            "neurons" => Some(Self::Neurons),
            "tracking" => Some(Self::Tracking),
            "cell-tracking" => Some(Self::CellTracking),
            "cell-tracking-model" => Some(Self::CellTrackingModel),
            "colocalization" => Some(Self::Colocalization),
            "localizations" => Some(Self::Localizations),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Spots => "spots",
            Self::Surfaces => "surfaces",
            Self::Histology => "histology",
            Self::Cells => "cells",
            Self::Filaments => "filaments",
            Self::Neurons => "neurons",
            Self::Tracking => "tracking",
            Self::CellTracking => "cell-tracking",
            Self::CellTrackingModel => "cell-tracking-model",
            Self::Colocalization => "colocalization",
            Self::Localizations => "localizations",
        }
    }
}

impl Protocol {
    pub fn with_segment_scale(mut self, scale: Option<f32>) -> Result<Self, ProtocolError> {
        if let Some(scale) = scale {
            for set in &mut self.sets {
                if let SourceSpec::Segments { scale: current, .. } = &mut set.source {
                    *current = scale;
                }
            }
        }
        self.checked()
    }

    pub fn starter(
        channels: &[ChannelInfo],
        level: Level,
        frames: u32,
        preset: ProtocolPreset,
        primary: Option<&str>,
        secondary: Option<&str>,
        diameter: Option<f32>,
    ) -> Result<Self, ProtocolError> {
        if channels.is_empty() {
            return Err(ProtocolError::Invalid(
                "the dataset holds no channel to build a protocol on".to_string(),
            ));
        }
        let spacing = level.spacing();
        let channel_specs = channels
            .iter()
            .map(|channel| {
                let window = channel.display();
                ChannelSpec {
                    name: channel.name().to_string(),
                    enabled: channel
                        .appearance()
                        .is_none_or(|appearance| appearance.enabled()),
                    opacity: channel
                        .appearance()
                        .map_or(1.0, |appearance| appearance.opacity()),
                    window: WindowSpec {
                        low: window.min(),
                        high: window.max(),
                    },
                    projection: None,
                    gamma: 1.0,
                    equalized: false,
                    transfer: None,
                    tint: Some(channel.tint()),
                }
            })
            .collect::<Vec<_>>();
        let resolve = |value: Option<&str>, role: &str| -> Result<String, ProtocolError> {
            match value {
                Some(name) => {
                    if let Some(channel) = channels.iter().find(|channel| channel.name() == name) {
                        return Ok(channel.name().to_string());
                    }
                    if let Ok(index) = name.parse::<usize>() {
                        return channels.get(index).map(|channel| channel.name().to_string()).ok_or_else(|| {
                            ProtocolError::Invalid(format!(
                                "the dataset holds {} channels; no channel index {index} for {role}",
                                channels.len()
                            ))
                        });
                    }
                    Err(ProtocolError::Invalid(format!(
                        "the dataset holds no channel named {name} for {role}"
                    )))
                }
                None => {
                    if matches!(preset, ProtocolPreset::Surfaces | ProtocolPreset::Filaments)
                        && let Some(name) = preferred_color_channel(channels)
                    {
                        return Ok(name);
                    }
                    Ok(channels
                        .iter()
                        .find(|channel| channel.intensity().span() > 0.0)
                        .unwrap_or(&channels[0])
                        .name()
                        .to_string())
                }
            }
        };
        let stain = if preset == ProtocolPreset::Histology {
            let rgb = rgb_channels(channels).ok_or_else(|| {
                ProtocolError::Invalid(
                    "the histology preset needs a colour dataset with red, green and blue channels"
                        .to_string(),
                )
            })?;
            Some(StainSpec {
                channels: rgb,
                stain: StainKind::Hematoxylin,
                name: "Hematoxylin".to_string(),
                tint: [0.45, 0.35, 0.95],
                intensity: [0.0, 2.0],
            })
        } else {
            None
        };
        let mut channel_specs = channel_specs;
        let mut derived = Vec::new();
        if let Some(stain) = &stain {
            channel_specs.push(ChannelSpec {
                name: stain.name.clone(),
                enabled: false,
                opacity: 1.0,
                window: WindowSpec {
                    low: stain.intensity[0],
                    high: stain.intensity[1],
                },
                projection: None,
                gamma: 1.0,
                equalized: false,
                transfer: None,
                tint: Some(stain.tint),
            });
            derived.push(DerivedSpec::Stain(stain.clone()));
        }
        let tracking_contrast = preset == ProtocolPreset::CellTracking;
        let primary = if preset == ProtocolPreset::Histology {
            "Hematoxylin".to_string()
        } else {
            resolve(primary, "the preset")?
        };
        let tracking_channel = channels
            .iter()
            .find(|channel| channel.name() == primary)
            .unwrap_or(&channels[0]);
        let tracking_volume = level.extent().z() > 1;
        let tracking = tracking_contrast.then(|| {
            cell_tracking_settings(tracking_channel, tracking_volume, diameter, level.spacing())
        });
        let mut tracking_target = primary.clone();
        if let Some(settings) = &tracking
            && let Some(background) = settings.background
        {
            let contrast = unique_channel_name(channels, "Contrast");
            channel_specs.push(ChannelSpec {
                name: contrast.clone(),
                enabled: false,
                opacity: 1.0,
                window: WindowSpec {
                    low: 0.0,
                    high: background.ceiling.max(1.0),
                },
                projection: None,
                gamma: 1.0,
                equalized: false,
                transfer: None,
                tint: Some([1.0, 1.0, 1.0]),
            });
            derived.push(DerivedSpec::Background(BackgroundSpec {
                channel: primary.clone(),
                name: contrast.clone(),
                tint: [1.0, 1.0, 1.0],
                intensity: [0.0, background.ceiling],
                radius: background.radius,
            }));
            tracking_target = contrast;
        }
        let voxel_volume = if level.extent().z() > 1 {
            spacing.x() * spacing.y() * spacing.z()
        } else {
            spacing.x() * spacing.y()
        };
        let minimum_volume = (15.0 * voxel_volume).clamp(1.0e-9, 1000.0);
        let (sets, coloc) = if preset == ProtocolPreset::Localizations {
            let last = frames.saturating_sub(1);
            let source = SourceSpec::FrameLocalizations {
                channel: primary,
                diameter: grana_object::LocalizationParams::DEFAULT_DIAMETER,
                contrast: grana_object::LocalizationParams::DEFAULT_CONTRAST,
                molecules: MoleculesSpec {
                    frames: [0, last],
                    pixel: 10.0,
                    blur: 20.0,
                    depth: 0.0,
                    projected: false,
                    clustered: false,
                    group_colored: false,
                    min_photons: None,
                    max_precision: None,
                    radius: 0.05,
                    dark: 3,
                    minimum: 2,
                },
            };
            (
                vec![set_of(
                    "molecules",
                    "Molecules",
                    [1.0, 0.5, 0.1],
                    source,
                    None,
                    Vec::new(),
                )],
                None,
            )
        } else if preset == ProtocolPreset::Cells {
            let source = SourceSpec::Segments {
                channel: primary,
                foreground: 0.5,
                density: 10.0,
                min_volume: minimum_volume,
                scale: 1.0,
                seeds: Vec::new(),
                seed_source: None,
            };
            (
                vec![set_of(
                    "cells",
                    "Cells",
                    [0.2, 0.7, 1.0],
                    source,
                    None,
                    Vec::new(),
                )],
                None,
            )
        } else if preset == ProtocolPreset::CellTrackingModel {
            let source = SourceSpec::Segments {
                channel: primary,
                foreground: 0.5,
                density: 10.0,
                min_volume: minimum_volume,
                scale: 1.0,
                seeds: Vec::new(),
                seed_source: None,
            };
            let style = ObjectKind::Surfaces.track_style(spacing);
            (
                vec![set_of(
                    "cells",
                    "Cells",
                    [0.2, 0.7, 1.0],
                    source,
                    Some(track_of(style.params(), style.thickness(), style.visible())),
                    vec![TrackExportSpec::Ctc],
                )],
                None,
            )
        } else if preset == ProtocolPreset::CellTracking {
            let settings = tracking.expect("cell tracking templates its tracking settings");
            let voxel_diameter = match (tracking_volume, settings.background.is_some()) {
                (true, _) => 44.0,
                (false, true) => 18.0,
                (false, false) => 32.0,
            };
            let pixel = spacing.x().min(spacing.y());
            let lateral = settings.diameter.map_or(voxel_diameter * pixel, |value| {
                value.clamp(4.0 * pixel, 160.0 * pixel)
            });
            let depth = lateral.max(grana_object::RADIUS_PER_SIGMA * spacing.z());
            let cell_minimum_volume = match (settings.background.is_some(), tracking_volume) {
                (true, _) => 0.6 * lateral * lateral * spacing.z(),
                (false, true) => 0.1 * lateral * lateral * depth,
                (false, false) => 0.15 * lateral * lateral * spacing.z(),
            }
            .max(minimum_volume)
            .clamp(1.0e-9, 1000.0);
            let cells_params = SurfaceParams::new(
                settings.threshold,
                grana_core::Reach::voxels(spacing, 3.0),
                settings.split,
                cell_minimum_volume,
                SurfaceFilter::new(0.0, 0.0, 0.0, settings.min_mean_intensity),
            )
            .with_polarity(match settings.background {
                Some(_) => grana_object::Polarity::Bright,
                None => grana_object::Polarity::Auto,
            });
            let style = ObjectKind::Surfaces.track_style(spacing);
            let mut sets = Vec::new();
            if settings.seeded {
                sets.push(set_of(
                    "seeds",
                    "Seeds",
                    [1.0, 0.9, 0.1],
                    source_of(
                        &tracking_target,
                        ObjectParams::Spots(SpotParams::new(
                            grana_core::Reach::new(lateral, depth),
                            settings.contrast,
                        )),
                    ),
                    None,
                    Vec::new(),
                ));
            }
            let seed_source = settings.seeded.then_some("seeds");
            sets.push(set_of(
                "cells",
                "Cells",
                [0.2, 0.7, 1.0],
                surfaces_source(&tracking_target, cells_params, seed_source),
                Some(track_of(style.params(), style.thickness(), style.visible())),
                vec![TrackExportSpec::Ctc],
            ));
            (sets, None)
        } else {
            let kind = match preset {
                ProtocolPreset::Spots
                | ProtocolPreset::Tracking
                | ProtocolPreset::Colocalization => ObjectKind::Spots,
                ProtocolPreset::Surfaces | ProtocolPreset::Histology => ObjectKind::Surfaces,
                ProtocolPreset::Filaments | ProtocolPreset::Neurons => ObjectKind::Filaments,
                ProtocolPreset::Cells
                | ProtocolPreset::CellTracking
                | ProtocolPreset::CellTrackingModel
                | ProtocolPreset::Localizations => {
                    unreachable!("cells, cell tracking and localizations build their own sets")
                }
            };
            let params = match preset {
                ProtocolPreset::Neurons => ObjectParams::Filaments(FilamentParams::new(
                    Threshold::local(0.9),
                    4.0,
                    0.0,
                    f32::INFINITY,
                )),
                ProtocolPreset::Spots | ProtocolPreset::Tracking => {
                    let mut params = kind.default_params(spacing);
                    if let ObjectParams::Spots(spot) = &mut params
                        && let Some(lateral) =
                            diameter.filter(|value| value.is_finite() && *value > 0.0)
                    {
                        let _ = spot.set_field(0, lateral);
                        let _ = spot.set_field(1, lateral);
                    }
                    params
                }
                _ => kind.default_params(spacing),
            };
            let primary_channel = channels
                .iter()
                .find(|channel| channel.name() == primary)
                .unwrap_or(&channels[0]);
            let params = match (preset, params) {
                (ProtocolPreset::Surfaces, ObjectParams::Surfaces(mut params)) => {
                    assert!(
                        params.set_field(5, minimum_volume),
                        "the starter surface minimum volume is a valid field"
                    );
                    let polarity = match surface_dark(channels, primary_channel) {
                        true => grana_object::Polarity::Dark,
                        false => grana_object::Polarity::Auto,
                    };
                    ObjectParams::Surfaces(params.with_polarity(polarity))
                }
                (ProtocolPreset::Histology, ObjectParams::Surfaces(mut params)) => {
                    assert!(
                        params.set_field(0, 0.42)
                            && params.set_field(1, 1.5)
                            && params.set_field(4, 0.3)
                            && params.set_field(5, minimum_volume),
                        "the starter histology surface parameters are valid fields"
                    );
                    ObjectParams::Surfaces(params.with_polarity(grana_object::Polarity::Bright))
                }
                (ProtocolPreset::Filaments, ObjectParams::Filaments(params)) => {
                    let polarity = match field_dark(primary_channel) {
                        true => grana_object::Polarity::Dark,
                        false => grana_object::Polarity::Auto,
                    };
                    ObjectParams::Filaments(params.with_polarity(polarity))
                }
                (_, params) => params,
            };
            let source = source_of(&primary, params);
            let key = match preset {
                ProtocolPreset::Neurons => "neurons",
                _ => kind.key(),
            };
            let name = match preset {
                ProtocolPreset::Neurons => "Neurons",
                _ => kind.name(),
            };
            let color = match preset {
                ProtocolPreset::Spots
                | ProtocolPreset::Tracking
                | ProtocolPreset::Colocalization => [1.0, 0.45, 0.1],
                ProtocolPreset::Surfaces
                | ProtocolPreset::Histology
                | ProtocolPreset::CellTracking => [0.2, 0.7, 1.0],
                ProtocolPreset::Filaments | ProtocolPreset::Neurons => [0.4, 1.0, 0.5],
                ProtocolPreset::Cells
                | ProtocolPreset::CellTrackingModel
                | ProtocolPreset::Localizations => {
                    unreachable!("cells and localizations build their own set")
                }
            };
            let track = match preset {
                ProtocolPreset::Tracking => {
                    let style = ObjectKind::Spots.track_style(spacing);
                    Some(track_of(style.params(), style.thickness(), style.visible()))
                }
                _ => None,
            };
            let coloc = match preset {
                ProtocolPreset::Colocalization => {
                    let second = match secondary {
                        Some(name) => resolve(Some(name), "the colocalization pair")?,
                        None => channels
                            .iter()
                            .filter(|channel| channel.name() != primary)
                            .find(|channel| channel.intensity().span() > 0.0)
                            .or_else(|| channels.iter().find(|channel| channel.name() != primary))
                            .map(|channel| channel.name().to_string())
                            .ok_or_else(|| {
                                ProtocolError::Invalid(
                                    "colocalization needs two channels in the dataset".to_string(),
                                )
                            })?,
                    };
                    let settings = ColocSettings::default();
                    Some(ColocSpec {
                        settings: ColocSettingsSpec {
                            permutations: settings.permutations(),
                            block: settings.block(),
                            precision: settings.precision().name().to_string(),
                        },
                        pairs: vec![ColocPairSpec {
                            a: primary,
                            b: second,
                            thresholds: crate::ColocThresholdSpec::costes(),
                        }],
                        mask: None,
                    })
                }
                _ => None,
            };
            (
                vec![set_of(key, name, color, source, track, Vec::new())],
                coloc,
            )
        };
        Protocol {
            origin: None,
            stitch: None,
            region: None,
            render: None,
            time_pages: false,
            channels: channel_specs,
            derived,
            drifts: Vec::new(),
            registration: None,
            mask_radius: 0.0,
            mask_filter: None,
            annotations: Vec::new(),
            profiles: Vec::new(),
            distance_profiles: Vec::new(),
            sets,
            relations: Vec::new(),
            coloc,
            composition: None,
            label_images: Vec::new(),
            view: None,
            animations: Vec::new(),
            selected_animation: None,
            views: Vec::new(),
            snapshot: None,
            figure: None,
            overrides: Vec::new(),
            disabled: Vec::new(),
        }
        .checked()
    }
}

fn unique_channel_name(channels: &[ChannelInfo], base: &str) -> String {
    if !channels.iter().any(|channel| channel.name() == base) {
        return base.to_string();
    }
    let mut index = 2;
    loop {
        let name = format!("{base} {index}");
        if !channels.iter().any(|channel| channel.name() == name) {
            return name;
        }
        index += 1;
    }
}

fn rgb_channels(channels: &[ChannelInfo]) -> Option<[String; 3]> {
    let find = |prefix: &str| {
        channels
            .iter()
            .find(|channel| {
                let name = channel.name().to_ascii_lowercase();
                name == prefix || name.starts_with(prefix)
            })
            .map(|channel| channel.name().to_string())
    };
    if let (Some(red), Some(green), Some(blue)) = (find("red"), find("green"), find("blue"))
        && red != green
        && red != blue
        && green != blue
    {
        return Some([red, green, blue]);
    }
    let color = channels
        .iter()
        .filter(|channel| channel.is_color())
        .map(|channel| channel.name().to_string())
        .collect::<Vec<_>>();
    (color.len() == 3).then(|| [color[0].clone(), color[1].clone(), color[2].clone()])
}

fn histogram_mean(channel: &ChannelInfo) -> Option<f32> {
    let histogram = channel.histogram()?;
    let range = histogram.range();
    let bins = histogram.bins();
    let total = bins.iter().sum::<u64>();
    if total == 0 || bins.len() < 2 {
        return None;
    }
    let width = range.span() / bins.len() as f32;
    let weighted = bins
        .iter()
        .enumerate()
        .map(|(index, count)| (index as f64 + 0.5) * *count as f64)
        .sum::<f64>();
    Some(range.min() + (weighted / total as f64) as f32 * width)
}

fn chromatic(channels: &[ChannelInfo]) -> bool {
    let color = channels
        .iter()
        .filter(|channel| channel.is_color())
        .collect::<Vec<_>>();
    if color.len() < 3 {
        return false;
    }
    let Some(means) = color
        .iter()
        .map(|channel| histogram_mean(channel))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let high = means.iter().copied().fold(f32::MIN, f32::max);
    let low = means.iter().copied().fold(f32::MAX, f32::min);
    let span = color
        .iter()
        .map(|channel| channel.intensity().span())
        .fold(0.0f32, f32::max);
    high - low > 0.04 * span
}

fn preferred_color_channel(channels: &[ChannelInfo]) -> Option<String> {
    let color = channels
        .iter()
        .filter(|channel| channel.is_color() && channel.intensity().span() > 0.0)
        .collect::<Vec<_>>();
    if color.len() < 2 {
        return None;
    }
    let scored = color
        .iter()
        .map(|channel| {
            let histogram = channel.histogram()?;
            let low = histogram.quantile(0.5) - histogram.quantile(0.1);
            let high = histogram.quantile(0.9) - histogram.quantile(0.5);
            Some((*channel, low.max(high), histogram_mean(channel)?))
        })
        .collect::<Option<Vec<_>>>()?;
    let best = scored
        .iter()
        .map(|(_, score, _)| *score)
        .fold(f32::MIN, f32::max);
    scored
        .iter()
        .filter(|(_, score, _)| *score >= 0.97 * best)
        .min_by(|(_, _, left), (_, _, right)| left.total_cmp(right))
        .map(|(channel, _, _)| channel.name().to_string())
}

fn surface_dark(channels: &[ChannelInfo], channel: &ChannelInfo) -> bool {
    if !channel.is_color() || !chromatic(channels) {
        return false;
    }
    let Some(histogram) = channel.histogram() else {
        return false;
    };
    let intensity = channel.intensity();
    let median = histogram.quantile(0.5);
    let top = histogram.quantile(0.999);
    median > intensity.min() + 0.35 * (top - intensity.min())
}

fn field_dark(channel: &ChannelInfo) -> bool {
    let Some(histogram) = channel.histogram() else {
        return false;
    };
    let intensity = channel.intensity();
    let span = intensity.span();
    if span <= 0.0 {
        return false;
    }
    let mode = histogram.background();
    if mode > intensity.min() + 0.5 * span {
        return true;
    }
    let p1 = histogram.quantile(0.01);
    let p50 = histogram.quantile(0.5);
    let p99 = histogram.quantile(0.99);
    let top = intensity.max();
    (p50 - p1) > 1.5 * (p99 - p50) || (top > 0.0 && p1 > 0.12 * top && p50 > 0.5 * top)
}

#[derive(Clone, Copy)]
struct BackgroundContrast {
    radius: f32,
    ceiling: f32,
}

struct CellTrackingSettings {
    threshold: Threshold,
    contrast: f32,
    seeded: bool,
    diameter: Option<f32>,
    background: Option<BackgroundContrast>,
    split: f32,
    min_mean_intensity: f32,
}

fn cell_tracking_settings(
    channel: &ChannelInfo,
    volume: bool,
    diameter: Option<f32>,
    spacing: grana_core::Spacing,
) -> CellTrackingSettings {
    let histogram = channel.histogram();
    let intensity = channel.intensity();
    let span = intensity.span();
    let saturation = histogram.map_or(0.0, |histogram| {
        if span <= 0.0 {
            return 0.0;
        }
        (histogram.quantile(0.995) - intensity.min()) / span
    });
    let dark_below = span > 0.0
        && histogram
            .is_some_and(|histogram| histogram.cdf(histogram.background() - 0.1 * span) >= 0.002);
    let bright_field = span > 0.0
        && histogram
            .is_some_and(|histogram| (histogram.background() - intensity.min()) / span > 0.3);
    if let Some(histogram) = histogram
        && !volume
        && span > 0.0
        && (0.08..0.32).contains(&((histogram.background() - intensity.min()) / span))
    {
        let pixel = spacing.x().min(spacing.y());
        let object = 18.0 * pixel;
        return CellTrackingSettings {
            threshold: Threshold::local(0.2),
            contrast: 0.4,
            seeded: false,
            diameter: None,
            background: Some(BackgroundContrast {
                radius: 1.1 * object,
                ceiling: span,
            }),
            split: 0.3,
            min_mean_intensity: 0.015,
        };
    }
    if let Some(histogram) = histogram
        && dark_below
        && saturation >= 0.9
        && bright_field
    {
        let background = histogram.background();
        let ceiling = histogram.quantile(0.995).max(background);
        return CellTrackingSettings {
            threshold: Threshold::absolute(background + 0.12 * (ceiling - background)),
            contrast: 0.15,
            seeded: true,
            diameter: Some(32.0),
            background: None,
            split: 0.2,
            min_mean_intensity: 0.0,
        };
    }
    if saturation >= 0.9 {
        return CellTrackingSettings {
            threshold: Threshold::local(0.02),
            contrast: 0.6,
            seeded: true,
            diameter: None,
            background: None,
            split: 0.2,
            min_mean_intensity: 0.0,
        };
    }
    if dark_below {
        return CellTrackingSettings {
            threshold: Threshold::local(0.1),
            contrast: 0.15,
            seeded: true,
            diameter: Some(32.0),
            background: None,
            split: 0.2,
            min_mean_intensity: 0.0,
        };
    }
    if volume {
        let coverage = histogram.map_or(1.0, |histogram| {
            histogram.above(histogram.background() * 2.0)
        });
        if coverage < 0.08 {
            let stretched = histogram.is_some_and(|histogram| {
                let background = histogram.background();
                background > 0.0 && histogram.quantile(0.999) > 6.0 * background
            });
            return CellTrackingSettings {
                threshold: Threshold::local(match stretched {
                    true => 0.3,
                    false => 1.0,
                }),
                contrast: 0.25,
                seeded: false,
                diameter: None,
                background: None,
                split: 0.2,
                min_mean_intensity: 0.0,
            };
        }
        return CellTrackingSettings {
            threshold: Threshold::local(0.3),
            contrast: 0.25,
            seeded: true,
            diameter: None,
            background: None,
            split: 0.2,
            min_mean_intensity: 0.0,
        };
    }
    let faint = histogram.is_some_and(|histogram| {
        let intensity = channel.intensity();
        let span = intensity.span();
        span > 0.0 && (histogram.quantile(0.95) - histogram.background()) / span < 0.04
    });
    let threshold = match faint {
        true => 0.05,
        false => 0.15,
    };
    CellTrackingSettings {
        threshold: Threshold::local(threshold),
        contrast: 0.15,
        seeded: true,
        diameter,
        background: None,
        split: 0.2,
        min_mean_intensity: 0.0,
    }
}

fn set_of(
    key: &str,
    name: &str,
    color: [f32; 3],
    source: SourceSpec,
    track: Option<TrackSpec>,
    track_exports: Vec<TrackExportSpec>,
) -> SetSpec {
    SetSpec {
        key: key.to_string(),
        name: name.to_string(),
        color,
        visible: true,
        labels: false,
        label: None,
        opacity: 1.0,
        material: None,
        color_by: None,
        track_by: None,
        classifier: None,
        grouping: None,
        external: Vec::new(),
        formulas: Vec::new(),
        object_coloc: None,
        source,
        mask: None,
        track,
        curation: None,
        measure: None,
        meshes: Vec::new(),
        track_exports,
        export_swc: key == "neurons",
        spatial: false,
    }
}

fn surfaces_source(channel: &str, params: SurfaceParams, seed_source: Option<&str>) -> SourceSpec {
    match source_of(channel, ObjectParams::Surfaces(params)) {
        SourceSpec::Surfaces {
            channel,
            threshold,
            threshold_absolute,
            polarity,
            grain,
            grain_y,
            grain_z,
            split,
            min_volume,
            opening,
            closing,
            min_sphericity,
            min_mean_intensity,
            seeds,
            ..
        } => SourceSpec::Surfaces {
            channel,
            threshold,
            threshold_absolute,
            polarity,
            grain,
            grain_y,
            grain_z,
            split,
            min_volume,
            opening,
            closing,
            min_sphericity,
            min_mean_intensity,
            seeds,
            seed_source: seed_source.map(str::to_string),
        },
        _ => unreachable!("a surface source is built from surface parameters"),
    }
}

fn source_of(channel: &str, params: ObjectParams) -> SourceSpec {
    match params {
        ObjectParams::Spots(params) => {
            let diameter = params.diameter();
            SourceSpec::Spots {
                channel: channel.to_string(),
                diameter: diameter.x(),
                diameter_y: (diameter.y() != diameter.x()).then(|| diameter.y()),
                diameter_z: (diameter.z() != diameter.x()).then(|| diameter.z()),
                contrast: params.threshold(),
            }
        }
        ObjectParams::Surfaces(params) => {
            let grain = params.grain();
            SourceSpec::Surfaces {
                channel: channel.to_string(),
                threshold: params.threshold().value(),
                threshold_absolute: params.threshold().is_absolute(),
                polarity: crate::PolaritySpec::of(params.polarity()),
                grain: grain.x(),
                grain_y: (grain.y() != grain.x()).then(|| grain.y()),
                grain_z: (grain.z() != grain.x()).then(|| grain.z()),
                split: params.split(),
                min_volume: params.min_volume(),
                opening: params.opening(),
                closing: params.closing(),
                min_sphericity: params.min_sphericity(),
                min_mean_intensity: params.min_mean_intensity(),
                seeds: Vec::new(),
                seed_source: None,
            }
        }
        ObjectParams::Filaments(params) => {
            let maximum = params.max_diameter();
            SourceSpec::Filaments {
                channel: channel.to_string(),
                threshold: params.threshold().value(),
                threshold_absolute: params.threshold().is_absolute(),
                polarity: crate::PolaritySpec::of(params.polarity()),
                min_length: params.min_length(),
                min_diameter: params.min_diameter(),
                max_diameter: maximum.is_finite().then_some(maximum),
                seeds: Vec::new(),
                seed_source: None,
            }
        }
        ObjectParams::Cells(_) | ObjectParams::Spines(_) => {
            unreachable!("a starter preset detects spots, surfaces or filaments")
        }
    }
}

fn track_of(params: TrackParams, thickness: f32, visible: bool) -> TrackSpec {
    let step = params.max_step();
    let events = params.events();
    let division = events.division_range();
    let merge = events.merge_range();
    TrackSpec {
        max_step: step.x(),
        max_step_y: (step.y() != step.x()).then(|| step.y()),
        max_step_z: (step.z() != step.x()).then(|| step.z()),
        max_gap: params.max_gap(),
        division: events.division(),
        division_range: division.x(),
        division_range_y: (division.y() != division.x()).then(|| division.y()),
        division_range_z: (division.z() != division.x()).then(|| division.z()),
        merge: events.merge(),
        merge_range: merge.x(),
        merge_range_y: (merge.y() != merge.x()).then(|| merge.y()),
        merge_range_z: (merge.z() != merge.x()).then(|| merge.z()),
        merge_overlap: events.merge_overlap(),
        thickness,
        visible,
    }
}
