use std::collections::VecDeque;
use std::path::PathBuf;

use grana_canvas::Canvas;
use grana_display::{Camera, CameraState};
use grana_gpu::{Poll, Readback};
use grana_render::{Delivery, FrameInfo, Renderer};
use grana_scene::Scene;
use grana_video::Timing;
use grana_volume::{Convention, DisplayOrientation, ORIENTATION_KEY, ViewKind};
use wgpu::{
    CommandEncoderDescriptor, Device, Queue, Texture, TextureFormat, TextureView,
    TextureViewDescriptor,
};

use crate::capture;
use crate::compose::{self, Composer};
use crate::figure::{self, Figure};
use crate::plan::{Destination, Overlay, Plan, Pose, Still, camera, detail_lens, still};
use crate::sink::{Output, Sink};
use grana_i18n::Fault;
use grana_page::Format;

const ATTEMPTS: u32 = 4096;
const READBACK_SLOTS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Footprint {
    bytes: u64,
}

impl Footprint {
    pub(crate) fn of(
        device: &Device,
        format: TextureFormat,
        size: [u32; 2],
    ) -> Result<Self, Fault> {
        if !matches!(
            format,
            TextureFormat::Rgba8Unorm
                | TextureFormat::Rgba8UnormSrgb
                | TextureFormat::Bgra8Unorm
                | TextureFormat::Bgra8UnormSrgb
        ) {
            return Err(Fault::ReadbackEightBit);
        }
        let stride = grana_render::picture_stride(size[0]);
        let slot = stride
            .checked_mul(u64::from(size[1]))
            .ok_or(Fault::ReadbackMemory {
                width: size[0],
                height: size[1],
                mebibytes: 0,
                limit: (device.limits().max_buffer_size >> 20) as u32,
            })?;
        let buffers = device.limits().max_buffer_size;
        if slot > buffers {
            return Err(Fault::ReadbackMemory {
                width: size[0],
                height: size[1],
                mebibytes: (slot >> 20) as u32,
                limit: (buffers >> 20) as u32,
            });
        }
        Ok(Self {
            bytes: 2 * capture::bytes(format, size)
                + grana_render::picture_bytes(size)
                + Readback::bytes_of(slot, READBACK_SLOTS)
                + compose::bytes(size),
        })
    }

    pub(crate) fn bytes(self) -> u64 {
        self.bytes
    }
}

pub(crate) enum Step {
    Running,
    Complete(PathBuf),
    Picture { pixels: Vec<u8>, size: [u32; 2] },
    Failed(Fault),
}

pub(crate) struct Export {
    sink: Option<Sink>,
    poses: Vec<Pose>,
    frame: usize,
    written: usize,
    resumed: u32,
    finished: Option<PathBuf>,
    attempts: u32,
    viewport: grana_engine::Viewport,
    lens: Option<(Camera, u32)>,
    levels: Vec<usize>,
    samples: u32,
    transparent: bool,
    overlay_mode: Overlay,
    language: grana_i18n::Language,
    convention: Convention,
    figure: Option<Format>,
    draw: (Texture, TextureView),
    overlay: (Texture, TextureView),
    picture: (Texture, TextureView),
    readback: Readback,
    staged: VecDeque<[u32; 2]>,
    stride: u64,
    scratch: grana_figure::LabelScratch,
    timing: Timing,
}

pub(crate) struct Setup<'a> {
    pub(crate) device: &'a Device,
    pub(crate) format: TextureFormat,
    pub(crate) levels: Vec<usize>,
    pub(crate) language: grana_i18n::Language,
    pub(crate) samples: u32,
    pub(crate) metadata: Option<&'a grana_video::MovieMetadata>,
}

impl Export {
    pub(crate) fn start(plan: &Plan, setup: Setup<'_>) -> Result<Self, Fault> {
        let Setup {
            device,
            format,
            levels,
            language,
            samples,
            metadata,
        } = setup;
        let destination = plan.destination();
        let size = plan.size();
        let transparent = plan.transparent();
        let poses = plan.poses().to_vec();
        let fps = plan.fps();
        assert!(!poses.is_empty(), "an export holds at least one pose");
        if matches!(
            destination,
            Destination::Lineage { .. } | Destination::Chart { .. }
        ) {
            return Err(Fault::VectorNoRenderer);
        }
        let movie = matches!(destination, Destination::Movie { .. });
        let overlay_mode = plan.overlay();
        assert!(!movie || fps > 0, "a movie holds a positive frame rate");
        assert!(
            !movie || size.height().is_multiple_of(2) && size.width().is_multiple_of(2),
            "a movie frame holds an even number of pixels"
        );
        let figure = match &destination {
            Destination::Figure { path } => {
                Some(Format::of(path).ok_or_else(|| grana_page::Format::fault(path))?)
            }
            _ => None,
        };
        if figure.is_some() && poses.len() != 1 {
            return Err(Fault::VectorOneFrame);
        }
        let viewport = grana_engine::Viewport::export(size);
        let limit = device.limits().max_texture_dimension_2d;
        if viewport.size[0] > limit || viewport.size[1] > limit {
            return Err(Fault::PixelLimit {
                width: viewport.size[0],
                height: viewport.size[1],
                limit,
            });
        }
        let kind = match &destination {
            Destination::Image { path } => Some(still(path)?),
            _ => None,
        };
        let draw = capture::texture(device, "grana.export", format, viewport.size);
        let draw_view = draw.create_view(&TextureViewDescriptor::default());
        let overlay = capture::texture(device, "grana.export.overlay", format, viewport.size);
        let overlay_view = overlay.create_view(&TextureViewDescriptor::default());
        let picture = grana_render::picture_target(device, viewport.size);
        let picture_view = picture.create_view(&TextureViewDescriptor::default());
        let stride = grana_render::picture_stride(viewport.size[0]);
        let readback_bytes = stride * u64::from(viewport.size[1]);
        let readback = Readback::try_new(
            device,
            "grana.export.readback",
            readback_bytes,
            READBACK_SLOTS,
        )
        .map_err(|_| Fault::ReadbackMemory {
            width: viewport.size[0],
            height: viewport.size[1],
            mebibytes: (readback_bytes >> 20) as u32,
            limit: (device.limits().max_buffer_size >> 20) as u32,
        })?;
        let mut frame = 0u32;
        let mut resumed = 0u32;
        let mut finished = None;
        let mut timing = Timing::default();
        let sink = match destination {
            Destination::Image { path } => Some(match kind.expect("the still was classified") {
                Still::Png => Sink::Png { path: path.clone() },
                Still::Tiff => Sink::Tiff { path: path.clone() },
            }),
            Destination::Figure { path } => Some(Sink::Figure { path: path.clone() }),
            Destination::Lineage { .. } | Destination::Chart { .. } => {
                unreachable!("a vector page never reaches the renderer")
            }
            Destination::Movie { path } => {
                let started = grana_video::MovieFrames::start(grana_video::MovieSpec {
                    path,
                    size: viewport.size,
                    fps,
                    transparent,
                    frames: poses.len() as u32,
                    fingerprint: &plan.fingerprint(),
                    metadata,
                    resume: plan.resume(),
                })
                .map_err(|error| Fault::external(error.to_string()))?;
                frame = started.start;
                resumed = started.resumed;
                if frame == poses.len() as u32 {
                    let (path, movie) = started
                        .frames
                        .finish()
                        .map_err(|error| Fault::external(error.to_string()))?;
                    timing = movie;
                    finished = Some(path);
                    None
                } else {
                    Some(Sink::Movie {
                        frames: started.frames,
                        pending: Vec::new(),
                        size: viewport.size,
                        transparent,
                        timing: Timing::default(),
                    })
                }
            }
            Destination::Sequence { directory, stem } => {
                let started = grana_video::Sequence::start(
                    directory,
                    stem,
                    poses.len() as u32,
                    &plan.fingerprint(),
                    plan.resume(),
                )
                .map_err(|error| Fault::external(error.to_string()))?;
                frame = started.start;
                resumed = started.resumed;
                if frame == poses.len() as u32 {
                    let path = started
                        .sequence
                        .finish()
                        .map_err(|error| Fault::external(error.to_string()))?;
                    finished = Some(path);
                    None
                } else {
                    Some(Sink::Sequence {
                        sequence: started.sequence,
                        pending: Vec::new(),
                        size: viewport.size,
                        samples: match transparent {
                            true => 4,
                            false => 3,
                        },
                        transparent,
                        timing: Timing::default(),
                    })
                }
            }
            Destination::Frames { directory, stem } => {
                std::fs::create_dir_all(directory).map_err(|error| Fault::Write {
                    path: directory.display().to_string(),
                    detail: error.to_string(),
                })?;
                Some(Sink::Frames {
                    directory: directory.clone(),
                    stem: stem.clone(),
                    transparent,
                    next: 0,
                    timing: Timing::default(),
                })
            }
            Destination::Picture => Some(Sink::Picture { pixels: None }),
        };
        let lens = detail_lens(&poses, viewport.size[1]);
        Ok(Self {
            sink,
            poses,
            frame: frame as usize,
            written: frame as usize,
            resumed,
            finished,
            attempts: 0,
            viewport,
            lens,
            levels,
            samples,
            transparent,
            overlay_mode,
            language,
            convention: plan.convention(),
            figure,
            draw: (draw, draw_view),
            overlay: (overlay, overlay_view),
            picture: (picture, picture_view),
            readback,
            staged: VecDeque::new(),
            stride,
            scratch: grana_figure::LabelScratch::default(),
            timing,
        })
    }

    pub(crate) fn resumed(&self) -> u32 {
        self.resumed
    }

    pub(crate) fn timing(&self) -> Timing {
        self.timing
    }

    pub(crate) fn finished(&mut self) -> Option<PathBuf> {
        self.finished.take()
    }

    pub(crate) fn lens(&self) -> Option<grana_engine::Lens<'_>> {
        self.lens
            .as_ref()
            .map(|(camera, height)| grana_engine::Lens {
                camera,
                height: *height,
            })
    }

    pub(crate) fn pose(&self) -> Pose {
        self.poses[self.frame.min(self.poses.len() - 1)].clone()
    }

    pub(crate) fn next_surface_time(&self) -> Option<u32> {
        let current = self.pose().time;
        self.poses
            .iter()
            .skip(self.frame + 1)
            .map(|pose| pose.time)
            .find(|time| *time != current)
    }

    pub(crate) fn progress(&self) -> (u32, u32) {
        (self.written as u32, self.poses.len() as u32)
    }

    pub(crate) fn render(
        &mut self,
        renderer: &mut Renderer,
        context: Context<'_>,
        scene: &Scene,
        rendered: &grana_engine::RenderedScene,
    ) -> Step {
        let Context {
            device,
            queue,
            ui,
            composer,
        } = context;
        if let Some(step) = self.harvest(device, scene, Poll::Now) {
            return step;
        }
        if self.frame == self.poses.len() {
            return self
                .harvest(device, scene, Poll::Await)
                .unwrap_or(Step::Running);
        }
        let pose = self.poses[self.frame].clone();
        if self.attempts == 0 {
            renderer.restart();
        }
        let camera = camera(&pose.camera);
        let overlays = grana_engine::overlays(scene);
        let info = match grana_engine::draw(
            renderer,
            device,
            queue,
            grana_engine::FrameRequest {
                slot: grana_render::SlotId::PRIMARY,
                target: &self.draw.1,
                scene,
                rendered,
                camera: &camera,
                size: self.viewport.size,
                delivery: Delivery::assured(
                    std::num::NonZeroU32::new(self.samples)
                        .expect("an export accumulates at least one sample"),
                ),
                overlays: &overlays,
                transparent: self.transparent,
                floor: Some(self.levels[self.frame.min(self.levels.len() - 1)]),
            },
        ) {
            Ok(info) => info,
            Err(error) => return self.fail(Fault::external(error)),
        };
        self.attempts += 1;
        if info.truncated || info.starved {
            return self.fail(truncation(info));
        }
        if info.drawn && !info.surfaces.complete() {
            return self.fail(Fault::SurfaceLayers {
                frame: (self.frame + 1) as u32,
                drawn: info.surfaces.drawn(),
                carried: info.surfaces.requested(),
                dropped: info.surfaces.dropped(),
            });
        }
        if !info.composed {
            if self.attempts > ATTEMPTS {
                return self.fail(Fault::StreamResolve);
            }
            return Step::Running;
        }
        if info.accumulated < self.samples {
            if self.attempts > ATTEMPTS {
                return self.fail(Fault::SampleCount {
                    drawn: info.accumulated as usize,
                    promised: self.samples as usize,
                });
            }
            return Step::Running;
        }
        let drawn = Drawn {
            renderer,
            device,
            queue,
            scene,
            pose,
        };
        match self.store(ui, drawn, composer) {
            Ok(step) => step,
            Err(fault) => Step::Failed(fault),
        }
    }

    pub(crate) fn discard(mut self) {
        if let Some(sink) = self.sink.take() {
            sink.discard();
        }
    }

    fn fail(&mut self, fault: Fault) -> Step {
        if let Some(sink) = self.sink.take() {
            sink.discard();
        }
        Step::Failed(fault)
    }

    fn harvest(&mut self, device: &Device, scene: &Scene, poll: Poll) -> Option<Step> {
        let size = *self.staged.front()?;
        let stride = self.stride as usize;
        let waited = std::time::Instant::now();
        match self.readback.ready(device, poll) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(error) => return Some(self.fail(Fault::external(error.to_string()))),
        }
        let pose = self.poses[self.written.min(self.poses.len() - 1)].clone();
        let camera = camera(&pose.camera);
        let physical = camera.world_per_point(self.viewport.size[1] as f32, camera.distance());
        let transparent = self.transparent;
        let orientation = display_orientation(scene, &pose.camera, self.convention);
        let mut sink = self.sink.take().expect("the export is alive");
        let readback = &mut self.readback;
        let started = std::time::Instant::now();
        let written = readback.take_ready(|_, bytes| {
            let picture = grana_render::Pixels::new(bytes, size, stride);
            if picture.blank() {
                return Err(Fault::BlackFrame);
            }
            sink.push(
                pose.time,
                picture,
                scene,
                physical,
                transparent,
                &orientation,
            )
        });
        if std::env::var_os("GRANA_TRACE").is_some() {
            eprintln!(
                "harvest wait={:.1}ms write={:.1}ms",
                waited.elapsed().as_secs_f64() * 1e3,
                started.elapsed().as_secs_f64() * 1e3
            );
        }
        self.staged.pop_front();
        if let Err(fault) = written {
            self.timing = sink.timing();
            sink.discard();
            return Some(Step::Failed(fault));
        }
        self.timing = sink.timing();
        self.written += 1;
        if self.written == self.poses.len() {
            return Some(match sink.finish() {
                Ok((Output::Path(path), timing)) => {
                    self.timing = timing;
                    Step::Complete(path)
                }
                Ok((Output::Picture { pixels, size }, timing)) => {
                    self.timing = timing;
                    Step::Picture { pixels, size }
                }
                Err(fault) => Step::Failed(fault),
            });
        }
        self.sink = Some(sink);
        Some(Step::Running)
    }
    fn store(
        &mut self,
        ui: &mut Canvas,
        mut drawn: Drawn<'_>,
        composer: &mut Composer,
    ) -> Result<Step, Fault> {
        if let Some(format) = self.figure {
            return match self.write_figure(ui, &mut drawn, format) {
                Ok(path) => Ok(Step::Complete(path)),
                Err(detail) => Err(detail),
            };
        }
        let free = self.readback.reserve();
        let slot = match free {
            Some(slot) => slot,
            None => match self.harvest(drawn.device, drawn.scene, Poll::Await) {
                Some(Step::Running) => self.readback.reserve().ok_or(Fault::ReadbackStalled)?,
                Some(step) => return Ok(step),
                None => return Err(Fault::ReadbackStalled),
            },
        };
        let size = self.viewport.size;
        let overlay = &self.overlay.1;
        if self.overlay_mode == Overlay::None {
            let mut encoder = drawn
                .device
                .create_command_encoder(&CommandEncoderDescriptor {
                    label: Some("grana.export.picture_overlay"),
                });
            capture::clear(&mut encoder, overlay);
            drawn.queue.submit([encoder.finish()]);
        } else {
            let full = self.overlay_mode == Overlay::Full;
            let legends = if full {
                grana_figure::legends(drawn.scene, self.language)?
            } else {
                Vec::new()
            };
            let caption =
                full.then(|| grana_figure::caption(drawn.scene, drawn.pose.time, self.language));
            let labels = grana_figure::labels(drawn.scene, drawn.pose.time)?;
            let annotations = grana_figure::annotations(drawn.scene, drawn.pose.time);
            let camera = camera(&drawn.pose.camera);
            let directions = slice_directions(drawn.scene, &drawn.pose.camera);
            let figure = Figure {
                viewport: &self.viewport,
                camera: &camera,
                world: drawn.scene.dataset.world_size(),
                labels: &labels,
                annotations: &annotations,
                legends: &legends,
                caption: caption.as_ref(),
                backdrop: !self.transparent,
                scale_bar: full,
                space: drawn.scene.space(),
                directions,
                anatomy: drawn.scene.dataset.pyramid().anatomy(),
            };
            let instances = figure::instances(ui, figure, &mut self.scratch);
            let scale = self.viewport.pixels_per_point;
            ui.flush(drawn.queue);
            let mut encoder = drawn
                .device
                .create_command_encoder(&CommandEncoderDescriptor {
                    label: Some("grana.export.figure"),
                });
            capture::clear(&mut encoder, overlay);
            let (figure, atlas, images) = ui.renderer_and_atlas();
            figure.paint_figure(
                &mut encoder,
                grana_canvas::Figure {
                    target: overlay,
                    size,
                    scale,
                    instances: &instances,
                },
                atlas,
                images,
            );
            drawn.queue.submit([encoder.finish()]);
        }
        drawn.renderer.present_picture(
            drawn.device,
            drawn.queue,
            grana_render::SlotId::PRIMARY,
            &self.picture.1,
            drawn.scene.exposure,
            self.transparent,
        )?;
        let composed = composer.compose(
            drawn.device,
            drawn.queue,
            &self.picture.1,
            overlay,
            size,
            self.transparent,
        );
        let mut encoder = drawn
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("grana.export.readback"),
            });
        self.readback
            .stage_image(&mut encoder, slot, composed, size, self.stride);
        let submitted = drawn.queue.submit([encoder.finish()]);
        self.readback.submitted(submitted);
        self.readback.register();
        self.staged.push_back(size);
        self.frame += 1;
        self.attempts = 0;
        Ok(Step::Running)
    }

    fn write_figure(
        &mut self,
        ui: &mut Canvas,
        drawn: &mut Drawn<'_>,
        format: Format,
    ) -> Result<PathBuf, Fault> {
        let legends = grana_figure::legends(drawn.scene, self.language)?;
        let caption = grana_figure::caption(drawn.scene, drawn.pose.time, self.language);
        let labels = grana_figure::labels(drawn.scene, drawn.pose.time)?;
        let annotations = grana_figure::annotations(drawn.scene, drawn.pose.time);
        let camera = camera(&drawn.pose.camera);
        let directions = slice_directions(drawn.scene, &drawn.pose.camera);
        let figure = Figure {
            viewport: &self.viewport,
            camera: &camera,
            world: drawn.scene.dataset.world_size(),
            labels: &labels,
            annotations: &annotations,
            legends: &legends,
            caption: Some(&caption),
            backdrop: !self.transparent,
            scale_bar: self.overlay_mode == Overlay::Full,
            space: drawn.scene.space(),
            directions,
            anatomy: drawn.scene.dataset.pyramid().anatomy(),
        };
        let marks = figure::marks(ui, figure, &mut self.scratch);
        let transparent = self.transparent;
        let (blank, image) = drawn
            .renderer
            .picture(
                drawn.device,
                drawn.queue,
                grana_render::SlotId::PRIMARY,
                drawn.scene.exposure,
                transparent,
                |pixels| (pixels.blank(), crate::quantize::rgba8(pixels, transparent)),
            )
            .map_err(|error| Fault::external(error.to_string()))?;
        if blank {
            return Err(Fault::BlackFrame);
        }
        let size = self.viewport.size;
        let sink = self.sink.take().expect("the export is alive");
        let Sink::Figure { path } = sink else {
            unreachable!("a vector figure writes a figure sink")
        };
        let mut page = grana_vector::Page::new(size[0] as f32, size[1] as f32);
        page.push_picture(grana_vector::Picture::covering(grana_vector::Image::new(
            size, image,
        )));
        grana_page::push(&mut page, &marks)?;
        let orientation = display_orientation(drawn.scene, &drawn.pose.camera, self.convention);
        let document = grana_vector::Document::of(page).with_metadata(ORIENTATION_KEY, orientation);
        grana_page::write_document(&path, format, &document)?;
        self.frame += 1;
        self.written += 1;
        self.attempts = 0;
        Ok(path)
    }
}

fn slice_directions(
    scene: &grana_scene::Scene,
    camera: &grana_display::CameraState,
) -> Option<grana_volume::Directions> {
    let slice = camera.slice?;
    let directions = scene
        .dataset
        .pyramid()
        .slice_directions(slice.right().to_array(), slice.up().to_array());
    (!directions.is_empty()).then_some(directions)
}

pub(crate) fn movie_metadata(plan: &Plan, scene: &Scene) -> Option<grana_video::MovieMetadata> {
    let poses = plan.poses();
    if poses.is_empty() {
        return None;
    }
    let orientations = poses
        .iter()
        .map(|pose| display_orientation(scene, &pose.camera, plan.convention()))
        .collect();
    Some(grana_video::MovieMetadata::per_frame(
        Some(scene.dataset.name().to_string()),
        orientations,
    ))
}

pub(crate) fn display_orientation(
    scene: &Scene,
    state: &CameraState,
    convention: Convention,
) -> String {
    let pyramid = scene.dataset.pyramid();
    let anatomy = pyramid.anatomy();
    let view = camera(state);
    let (kind, right, up) = match state.slice {
        Some(slice) => (ViewKind::Slice, slice.right(), slice.up()),
        None => (ViewKind::Volume, view.right(), view.up()),
    };
    let directions = anatomy.screen_directions(right, up);
    let convention = match (kind, directions.left, directions.right) {
        (ViewKind::Slice, Some("R"), Some("L"))
        | (ViewKind::Slice, Some("R"), _)
        | (ViewKind::Slice, _, Some("L")) => Convention::Radiological,
        (ViewKind::Slice, Some("L"), _) | (ViewKind::Slice, _, Some("R")) => {
            Convention::Neurological
        }
        _ => convention,
    };
    DisplayOrientation::new(convention, kind, anatomy, right, up).encode()
}

pub(crate) struct Context<'a> {
    pub(crate) device: &'a Device,
    pub(crate) queue: &'a Queue,
    pub(crate) ui: &'a mut Canvas,
    pub(crate) composer: &'a mut Composer,
}

struct Drawn<'a> {
    renderer: &'a mut Renderer,
    device: &'a Device,
    queue: &'a Queue,
    scene: &'a Scene,
    pose: Pose,
}

fn truncation(info: FrameInfo) -> Fault {
    match info.truncated {
        true => Fault::TruncationShow {
            level: info.view.level,
            shown: info.view.visible,
            total: info.view.capacity,
        },
        false => Fault::TruncationWait {
            level: info.view.level,
            waiting: info.view.demand.saturating_sub(info.view.resident),
            total: info.view.demand,
        },
    }
}
