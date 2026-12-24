use std::path::Path;

use crate::app::workspace::{Command, Workspace};
use glam::Vec3;
use grana_core::{Clip, Convention, GAMMA_MAXIMUM, GAMMA_MINIMUM, Intensity, Projection};
use grana_display::{Camera, CameraProjection, CameraState, Shading};
use grana_scene::Scene;
use serde::{Deserialize, Serialize};

use crate::app::recipe::Error;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transparent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shading: Option<ShadingParams>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<ClipParams>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slice: Option<SliceParams>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub convention: Option<Convention>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraParams>,
    #[serde(default, rename = "channel", skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<ChannelParams>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gamma: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equalized: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShadingParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambient: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diffuse: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadows: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub azimuth: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipParams {
    pub normal: [f32; 3],
    pub offset: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SliceParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaw: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fov_y_degrees: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aperture: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<f32>,
}

impl ShadingParams {
    fn of(shading: Shading) -> Self {
        Self {
            ambient: Some(shading.ambient),
            diffuse: Some(shading.diffuse),
            shadows: Some(shading.shadows),
            azimuth: Some(shading.azimuth),
            elevation: Some(shading.elevation),
        }
    }
}

impl CameraParams {
    fn of(state: CameraState) -> Self {
        Self {
            pivot: Some(state.pivot),
            yaw: Some(state.yaw),
            pitch: Some(state.pitch),
            distance: Some(state.distance),
            fov_y_degrees: Some(state.fov_y.to_degrees()),
            projection: Some(state.projection.name().to_string()),
            aperture: Some(state.aperture),
            focus: Some(state.focus),
        }
    }
}

pub(crate) fn parse_projection(value: &str) -> Option<Projection> {
    match value.trim().to_ascii_lowercase().as_str() {
        "maximum" | "mip" => Some(Projection::Maximum),
        "blend" => Some(Projection::Blend),
        "shading" => Some(Projection::Shading),
        "additive" => Some(Projection::Additive),
        _ => None,
    }
}

pub(crate) fn projection_name(projection: Projection) -> &'static str {
    match projection {
        Projection::Maximum => "maximum",
        Projection::Blend => "blend",
        Projection::Shading => "shading",
        Projection::Additive => "additive",
    }
}

fn parse_camera_projection(value: &str) -> Option<CameraProjection> {
    CameraProjection::from_name(value.trim().to_ascii_lowercase().as_str())
}

fn resolve_channel(scene: &Scene, params: &ChannelParams) -> Result<usize, Error> {
    match (params.index, params.name.as_deref()) {
        (Some(index), None) => {
            if index >= scene.channels.len() {
                return Err(Error::detail(format!(
                    "the channel {index} lies outside the {} channels",
                    scene.channels.len()
                )));
            }
            Ok(index)
        }
        (None, Some(name)) => scene
            .dataset
            .channels()
            .iter()
            .position(|channel| channel.name() == name)
            .ok_or_else(|| Error::detail(format!("no channel is named `{name}`"))),
        _ => Err(Error::detail(
            "a channel override names exactly one of `index` or `name`".to_string(),
        )),
    }
}

impl RenderParams {
    pub fn read(path: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(path).map_err(|error| {
            Error::detail(format!(
                "failed to read the view parameters {}: {error}",
                path.display()
            ))
        })?;
        Self::parse(&text, &path.display().to_string())
    }

    pub fn parse(text: &str, origin: &str) -> Result<Self, Error> {
        toml::from_str(text).map_err(|error| {
            Error::detail(format!(
                "the view parameters at {origin} are not valid toml: {error}"
            ))
        })
    }

    pub fn to_toml(&self) -> Result<String, Error> {
        toml::to_string_pretty(self).map_err(|error| {
            Error::detail(format!("failed to encode the view parameters: {error}"))
        })
    }

    pub fn apply_scene(&self, workspace: &mut Workspace) -> Result<(), Error> {
        if let Some(frame) = self.frame {
            let frames = workspace
                .scene()
                .ok_or_else(|| Error::detail("the workspace holds no scene".to_string()))?
                .frame_count();
            if frame >= frames {
                return Err(Error::detail(format!(
                    "the frame {frame} lies outside the dataset's {frames} frames"
                )));
            }
            workspace.execute(Command::SetTime(frame));
        }
        for params in &self.channels {
            apply_channel(workspace, params)?;
        }
        if let Some(clip) = &self.clip {
            let clip = Clip::restore(clip.normal, clip.offset).ok_or_else(|| {
                Error::detail(format!(
                    "the clip normal {:?} must be a unit vector and the offset must be finite",
                    clip.normal
                ))
            })?;
            workspace.execute(Command::SetClip(clip));
        }
        if let Some(exposure) = self.exposure {
            if !(exposure.is_finite() && exposure > 0.0) {
                return Err(Error::detail(
                    "an exposure scales radiance by a positive finite factor".to_string(),
                ));
            }
            workspace.execute(Command::SetExposure(exposure));
        }
        if let Some(params) = &self.shading {
            let scene = workspace
                .scene()
                .ok_or_else(|| Error::detail("the workspace holds no scene".to_string()))?;
            let mut shading = scene.shading;
            if let Some(ambient) = params.ambient {
                shading.ambient = ambient;
            }
            if let Some(diffuse) = params.diffuse {
                shading.diffuse = diffuse;
            }
            if let Some(shadows) = params.shadows {
                shading.shadows = shadows;
            }
            if let Some(azimuth) = params.azimuth {
                shading.azimuth = azimuth;
            }
            if let Some(elevation) = params.elevation {
                shading.elevation = elevation;
            }
            if !(0.0..=1.0).contains(&shading.ambient)
                || !(0.0..=1.0).contains(&shading.diffuse)
                || !(0.0..=1.0).contains(&shading.shadows)
                || !shading.azimuth.is_finite()
                || shading.azimuth.abs() > grana_display::AZIMUTH_LIMIT
                || !shading.elevation.is_finite()
                || shading.elevation.abs() > grana_display::ELEVATION_LIMIT
            {
                return Err(Error::detail(
                    "shading keeps ambient, diffuse and shadows in the unit interval and finite angles inside their limits"
                        .to_string(),
                ));
            }
            workspace.execute(Command::SetShading(shading));
        }
        Ok(())
    }

    pub fn apply_camera(
        &self,
        workspace: &Workspace,
        camera: &mut Camera,
        aspect: f32,
    ) -> Result<(), Error> {
        if let Some(slice) = &self.slice {
            if slice.clear == Some(true) {
                camera.clear_slice();
            } else {
                let axis = slice
                    .axis
                    .ok_or_else(|| Error::detail("a slice override names an axis".to_string()))?;
                let depth = slice
                    .depth
                    .ok_or_else(|| Error::detail("a slice override names a depth".to_string()))?;
                if axis > 2 {
                    return Err(Error::detail("a slice follows axis 0, 1 or 2".to_string()));
                }
                if !(depth.is_finite() && (0.0..=1.0).contains(&depth)) {
                    return Err(Error::detail(
                        "a slice depth lies inside the unit interval".to_string(),
                    ));
                }
                let scene = workspace
                    .scene()
                    .ok_or_else(|| Error::detail("the workspace holds no scene".to_string()))?;
                let pyramid = scene.dataset.pyramid();
                let level = pyramid.level(0);
                let frame = pyramid.slice_frame(axis, self.convention.unwrap_or_default());
                let last = frame.count().saturating_sub(1);
                let index = if last == 0 {
                    0
                } else {
                    (depth * last as f32).round() as u32
                };
                camera.set_slice(grana_display::Slice::new(
                    axis,
                    frame.right(),
                    frame.up(),
                    frame.step(),
                ));
                camera.fit_slice(
                    Vec3::from(level.slice_center(axis, index)),
                    frame.half_width(),
                    frame.half_height(),
                    aspect,
                );
            }
        }
        if let Some(params) = &self.camera {
            let mut state = camera.state();
            if let Some(pivot) = params.pivot {
                state.pivot = pivot;
            }
            if let Some(yaw) = params.yaw {
                state.yaw = yaw;
            }
            if let Some(pitch) = params.pitch {
                state.pitch = pitch;
            }
            if let Some(distance) = params.distance {
                state.distance = distance;
            }
            if let Some(degrees) = params.fov_y_degrees {
                if !degrees.is_finite() || degrees <= 1.0 || degrees >= 179.0 {
                    return Err(Error::detail(
                        "a camera field of view lies between 1 and 179 degrees".to_string(),
                    ));
                }
                state.fov_y = degrees.to_radians();
            }
            if let Some(projection) = params.projection.as_deref() {
                state.projection = parse_camera_projection(projection).ok_or_else(|| {
                    Error::detail(format!(
                        "`{projection}` names no camera projection; use perspective or orthographic"
                    ))
                })?;
            }
            if let Some(aperture) = params.aperture {
                state.aperture = aperture;
            }
            if let Some(focus) = params.focus {
                state.focus = focus;
            }
            camera.try_restore(state).map_err(Error::detail)?;
        }
        Ok(())
    }

    pub fn capture(
        workspace: &Workspace,
        camera: &Camera,
        width: u32,
        height: u32,
        frame: u32,
        transparent: bool,
        convention: Convention,
    ) -> Self {
        let scene = workspace
            .scene()
            .expect("capturing render parameters reads an open scene");
        let state = camera.state();
        let slice = state.slice.map(|slice| {
            let pyramid = scene.dataset.pyramid();
            let level = pyramid.level(0);
            let index = level.slice_index(slice.axis(), state.pivot);
            let last = pyramid
                .slice_frame(slice.axis(), convention)
                .count()
                .saturating_sub(1);
            SliceParams {
                axis: Some(slice.axis()),
                depth: Some(if last == 0 {
                    0.0
                } else {
                    index as f32 / last as f32
                }),
                clear: None,
            }
        });
        let (normal, offset) = scene.clip.parts();
        let channels = scene
            .channels
            .iter()
            .enumerate()
            .map(|(index, channel)| ChannelParams {
                index: Some(index),
                name: None,
                enabled: Some(channel.enabled),
                opacity: Some(channel.opacity),
                window: Some([channel.window.min(), channel.window.max()]),
                tint: Some(channel.tint()),
                projection: Some(projection_name(channel.projection()).to_string()),
                gamma: Some(channel.gamma),
                equalized: Some(channel.equalized),
            })
            .collect();
        Self {
            width: Some(width),
            height: Some(height),
            frame: Some(frame),
            transparent: Some(transparent),
            exposure: Some(scene.exposure),
            shading: Some(ShadingParams::of(scene.shading)),
            clip: Some(ClipParams { normal, offset }),
            slice,
            convention: Some(convention),
            camera: Some(CameraParams::of(state)),
            channels,
        }
    }
}

fn apply_channel(workspace: &mut Workspace, params: &ChannelParams) -> Result<(), Error> {
    let index = {
        let scene = workspace
            .scene()
            .ok_or_else(|| Error::detail("the workspace holds no scene".to_string()))?;
        resolve_channel(scene, params)?
    };
    let indexed = workspace
        .scene()
        .expect("the workspace holds the scene it resolved the channel in")
        .dataset
        .channels()[index]
        .indexed();
    if let Some(enabled) = params.enabled {
        workspace.execute(Command::SetChannelEnabled {
            channel: index,
            enabled,
        });
    }
    if let Some(opacity) = params.opacity {
        if !(opacity.is_finite() && (0.0..=1.0).contains(&opacity)) {
            return Err(Error::detail(format!(
                "the opacity of channel {index} lies inside the unit interval"
            )));
        }
        workspace.execute(Command::SetChannelOpacity {
            channel: index,
            opacity,
        });
    }
    if let Some(window) = params.window {
        if !(window[0].is_finite() && window[1].is_finite() && window[0] <= window[1]) {
            return Err(Error::detail(format!(
                "the window of channel {index} holds finite ordered bounds"
            )));
        }
        if indexed {
            let current = workspace
                .scene()
                .expect("the workspace holds the scene it resolved the channel in")
                .channels[index]
                .window;
            if current.min() != window[0] || current.max() != window[1] {
                return Err(Error::detail(format!(
                    "the indexed channel {index} follows the window of its source palette"
                )));
            }
        } else {
            workspace.execute(Command::SetWindow {
                channel: index,
                window: Intensity::new(window[0], window[1]),
            });
        }
    }
    if let Some(tint) = params.tint {
        if !tint
            .iter()
            .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
        {
            return Err(Error::detail(format!(
                "the tint of channel {index} is an srgb triple inside the unit interval"
            )));
        }
        if indexed {
            let current = workspace
                .scene()
                .expect("the workspace holds the scene it resolved the channel in")
                .channels[index]
                .tint();
            if current != tint {
                return Err(Error::detail(format!(
                    "the indexed channel {index} follows the tint of its source palette"
                )));
            }
        } else {
            workspace.execute(Command::SetChannelTint {
                channel: index,
                tint,
            });
        }
    }
    if let Some(projection) = params.projection.as_deref() {
        let projection = parse_projection(projection).ok_or_else(|| {
            Error::detail(format!(
                "`{projection}` names no projection; use maximum, blend or shading"
            ))
        })?;
        workspace.execute(Command::SetChannelProjection {
            channel: index,
            projection,
        });
    }
    if let Some(gamma) = params.gamma {
        if !(gamma.is_finite() && (GAMMA_MINIMUM..=GAMMA_MAXIMUM).contains(&gamma)) {
            return Err(Error::detail(format!(
                "the gamma of channel {index} lies between {GAMMA_MINIMUM} and {GAMMA_MAXIMUM}"
            )));
        }
        if indexed {
            if gamma != 1.0 {
                return Err(Error::detail(format!(
                    "the indexed channel {index} carries no gamma curve"
                )));
            }
        } else {
            workspace.execute(Command::SetChannelGamma {
                channel: index,
                gamma,
            });
        }
    }
    if let Some(equalized) = params.equalized {
        if equalized {
            let scene = workspace
                .scene()
                .expect("the workspace holds the scene it resolved the channel in");
            if indexed {
                return Err(Error::detail(format!(
                    "the indexed channel {index} carries no equalization"
                )));
            }
            if scene.channel(index).histogram().is_none() {
                return Err(Error::detail(format!(
                    "the channel {index} holds no histogram to equalize"
                )));
            }
        }
        workspace.execute(Command::SetChannelEqualized {
            channel: index,
            equalized,
        });
    }
    Ok(())
}
