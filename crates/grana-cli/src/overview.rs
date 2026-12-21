use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use grana_board::{Format, LegendItem, LegendKind, PlateCell, PlateSheet};
use grana_display::{Camera, OutputSize};
use grana_event::{Control as Input, Stage, Stream};
use grana_fault::Fault;
use grana_image::Plate;
use grana_offline::{Offline, Outcome, Plan as RenderPlan, Pose, SAMPLES, Task};
use grana_pipeline::Channels;
use grana_raster::Raster;
use grana_volume::{ORIENTATION_KEY, Space};
use grana_workspace::{Command, Workspace};

use crate::bricks::ImageBricks;
use crate::plate::PlateFilter;
use crate::render::{DecodeMetrics, RenderMetrics, RenderRun, Request};

const DEFAULT_CELL: u32 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    Well,
    Field,
}

impl Layout {
    fn name(self) -> &'static str {
        match self {
            Self::Well => "well",
            Self::Field => "field",
        }
    }
}

struct CellPlan {
    label: String,
    detail: String,
    series: Option<usize>,
}

pub(crate) fn plate_of_input(input: &str) -> Result<Option<Plate>, Fault> {
    if grana_image::is_remote(input) {
        let source = grana_image::Source::remote_series(input.to_string(), 0);
        return grana_image::plate(&source).map_err(|error| Fault::external(error.to_string()));
    }
    let path = Path::new(input);
    if !path.exists() {
        return Ok(None);
    }
    grana_image::plate_at(path).map_err(|error| Fault::Read {
        path: input.to_string(),
        detail: error.to_string(),
    })
}

fn cell_size(request: &Request) -> Result<OutputSize, Fault> {
    let width = request.width.or(request.height).unwrap_or(DEFAULT_CELL);
    let height = request.height.or(request.width).unwrap_or(DEFAULT_CELL);
    OutputSize::try_of(width, height).ok_or(Fault::OutputSize { width, height })
}

fn output_format(request: &Request) -> Result<Format, Fault> {
    let extension = request
        .output
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("png") => Ok(Format::Png),
        Some("svg") => Ok(Format::Svg),
        Some("pdf") => Ok(Format::Pdf),
        Some(other) => Err(Fault::RenderFormat {
            extension: other.to_string(),
        }),
        None => Err(Fault::RenderFormat {
            extension: String::new(),
        }),
    }
}

fn validate(request: &Request) -> Result<(), Fault> {
    if request.series_explicit {
        return Err(Fault::external(
            "a plate overview lays out the plate; pass --series to render one field instead"
                .to_string(),
        ));
    }
    if request.view.is_some() || request.save_view.is_some() {
        return Err(Fault::external(
            "a plate overview uses the default camera; render one field with --series for named views"
                .to_string(),
        ));
    }
    if request.lineage.is_some() {
        return Err(Fault::external(
            "a lineage page names an object set and renders no plate overview".to_string(),
        ));
    }
    if request.params.is_some() || request.write_params.is_some() {
        return Err(Fault::external(
            "a plate overview renders the plate defaults; pass --series for render parameters"
                .to_string(),
        ));
    }
    if request.resume {
        return Err(Fault::external(
            "a plate overview writes one page in a single pass and cannot resume".to_string(),
        ));
    }
    Ok(())
}

fn select_fields(
    plate: &Plate,
    layout: Layout,
    filter: &PlateFilter,
) -> Result<(usize, Vec<CellPlan>), Fault> {
    let filtered = filter.active();
    let mut cells = Vec::new();
    let columns;
    match layout {
        Layout::Well if !filtered => {
            columns = plate.columns().max(1);
            let rows = plate.rows().max(1);
            for row in 0..rows {
                for column in 0..columns {
                    let well = plate
                        .wells()
                        .iter()
                        .find(|well| well.row() == row && well.column() == column);
                    match well {
                        Some(well) => {
                            let field = well.fields().first();
                            let detail = match (field, well.fields().len()) {
                                (Some(_), count) if count > 1 => format!("{count} fields"),
                                _ => String::new(),
                            };
                            cells.push(CellPlan {
                                label: well.label().to_string(),
                                detail,
                                series: field.map(|field| field.series()),
                            });
                        }
                        None => {
                            let label = format!(
                                "{}{}",
                                plate.row_names().get(row).map_or("", String::as_str),
                                plate.column_names().get(column).map_or("", String::as_str)
                            );
                            cells.push(CellPlan {
                                label,
                                detail: String::new(),
                                series: None,
                            });
                        }
                    }
                }
            }
        }
        Layout::Well => {
            let mut wells = Vec::new();
            for well in plate.wells() {
                if let Some(field) = well.fields().iter().find(|field| {
                    filter.matches(well.label(), well.row(), well.column(), field.index())
                }) {
                    wells.push((well, field));
                }
            }
            if wells.is_empty() {
                return Err(no_match(plate));
            }
            columns = wells.len().min(plate.columns().max(1)).max(1);
            for (well, field) in wells {
                let detail = format!("field {}", field.index() + 1);
                cells.push(CellPlan {
                    label: well.label().to_string(),
                    detail: detail.clone(),
                    series: Some(field.series()),
                });
            }
        }
        Layout::Field => {
            let mut fields = Vec::new();
            for well in plate.wells() {
                for field in well.fields() {
                    if filter.matches(well.label(), well.row(), well.column(), field.index()) {
                        fields.push((well, field));
                    }
                }
            }
            if fields.is_empty() {
                return Err(no_match(plate));
            }
            let count = fields.len();
            let root = (count as f64).sqrt().ceil() as usize;
            columns = root.clamp(1, 12);
            for (well, field) in fields {
                let detail = format!("field {}", field.index() + 1);
                cells.push(CellPlan {
                    label: well.label().to_string(),
                    detail: detail.clone(),
                    series: Some(field.series()),
                });
            }
        }
    }
    Ok((columns, cells))
}

fn no_match(plate: &Plate) -> Fault {
    Fault::external(format!(
        "no field of the plate {} matches --well or --field; run grana inspect on the plate to list its wells and fields",
        plate.name()
    ))
}

pub(crate) fn run(
    request: &Request,
    plate: Option<Plate>,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<RenderRun, Fault> {
    let format = output_format(request)?;
    validate(request)?;
    let size = cell_size(request)?;
    let layout = request.layout.unwrap_or(Layout::Well);
    let plate = match plate {
        Some(plate) => plate,
        None => {
            if !grana_image::is_remote(&request.input) && !Path::new(&request.input).exists() {
                return Err(Fault::InputMissing {
                    path: request.input.clone(),
                });
            }
            return Err(Fault::external(format!(
                "{} is not a plate; pass an HCS measurement folder or an OME-Zarr plate root",
                request.input
            )));
        }
    };
    let (columns, plans) = select_fields(&plate, layout, &request.filter)?;
    let cell_width = size.width();
    let cell_height = size.height();
    let frame = request.frame.unwrap_or(0);
    let convention = request.convention.unwrap_or_default();
    let budget = request.budget.unwrap_or(grana_render::DEFAULT_BUDGET);
    let output_name = request
        .output
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("plate")
        .to_string();
    let fingerprint = grana_plan::Fingerprint::new("render")
        .field("plate", request.input.as_bytes())
        .field("layout", layout.name())
        .field("wells", request.filter.describe().into_bytes())
        .field("cell", format!("{cell_width}x{cell_height}"))
        .field("frame", frame.to_string())
        .field("projection", format!("{:?}", request.projection))
        .field("convention", convention.name())
        .field("budget", budget.to_string())
        .field("format", format.extension())
        .field("output", output_name.as_bytes())
        .finish();
    let state = grana_plan::State::of("render", &request.output, &fingerprint);
    let rendered_count = plans.iter().filter(|cell| cell.series.is_some()).count();
    let preview = grana_plan::Plan::new("render", &request.output, fingerprint.clone(), state)
        .step(
            "open",
            format!(
                "{} plate {}, {} fields",
                request.input,
                plate.name(),
                plate.len()
            ),
        )
        .step(
            "layout",
            format!(
                "{} layout, {} cells, {rendered_count} rendered",
                layout.name(),
                plans.len()
            ),
        )
        .step(
            "render",
            format!("{rendered_count} thumbnails {cell_width}x{cell_height}"),
        )
        .step("resources", format!("gpu {} MiB", budget >> 20))
        .step(
            "write",
            format!("{} {}", format.extension(), request.output.display()),
        );
    stream.stage_detail(Stage::Prepare, format!("plate {}", layout.name()));
    stream.emit("plan", crate::plan::event(&preview));
    if request.dry_run {
        return Ok(RenderRun::Planned(preview));
    }
    if state == grana_plan::State::UpToDate {
        return Ok(RenderRun::UpToDate(preview));
    }
    if let Some(parent) = request.output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| Fault::Create {
            path: parent.display().to_string(),
            detail: error.to_string(),
        })?;
    }
    let cancel = input.cancel().clone();
    let mut open_ms = 0.0f64;
    let mut render_ms = 0.0f64;
    let mut decode = DecodeMetrics::default();
    let mut offline: Option<Offline> = None;
    let mut rasters: Vec<Option<Raster>> = (0..plans.len()).map(|_| None).collect();
    let mut placements: Vec<Option<(f32, Space)>> = (0..plans.len()).map(|_| None).collect();
    let mut orientations = Vec::new();
    let mut legends: Vec<(String, [f32; 3])> = Vec::new();
    let total = rendered_count.max(1);
    let mut done = 0usize;
    let mut first = true;
    for (index, plan) in plans.iter().enumerate() {
        let Some(series) = plan.series else {
            continue;
        };
        input.poll_cancel(stream);
        if cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        if first {
            stream.stage(Stage::Open);
            first = false;
        }
        let opening = Instant::now();
        let source = plate.field_source(series).map_err(|error| Fault::Read {
            path: request.input.clone(),
            detail: error.to_string(),
        })?;
        let mut workspace = Workspace::open_source(source, &cancel)?;
        if let Some(projection) = request.projection {
            let channels = workspace.scene().map_or(0, |scene| scene.channels.len());
            for channel in 0..channels {
                workspace.execute(Command::SetChannelProjection {
                    channel,
                    projection,
                });
            }
            if let Some(fault) = workspace.take_error() {
                return Err(fault);
            }
        }
        let frames = workspace.scene().map_or(0, |scene| scene.frame_count());
        if frame >= frames {
            return Err(Fault::FrameOutside { frames, frame });
        }
        workspace.execute(Command::SetTime(frame));
        if let Some(fault) = workspace.take_error() {
            return Err(fault);
        }
        let scene = workspace
            .scene()
            .expect("an opened plate field holds a scene");
        let mut camera = Camera::new(35.0);
        camera.fit(scene.dataset.world_size(), size.aspect());
        let world_per_point = camera.world_per_point(size.height() as f32, camera.distance());
        let space = scene.space();
        let orientation = grana_offline::display_orientation(scene, &camera.state(), convention);
        if !orientations.contains(&orientation) {
            orientations.push(orientation);
        }
        if legends.is_empty() {
            let channels = scene.dataset.channels();
            legends = scene
                .channels
                .iter()
                .enumerate()
                .filter(|(_, channel)| channel.enabled)
                .filter_map(|(channel, state)| {
                    channels
                        .get(channel)
                        .map(|info| (info.name().to_string(), state.tint()))
                })
                .collect();
        }
        open_ms += opening.elapsed().as_secs_f64() * 1.0e3;
        let scene = workspace
            .scene()
            .expect("an opened plate field holds a scene");
        let image = workspace
            .image()
            .expect("an opened plate field holds an image");
        let decode_before = image.decode();
        let channels = Arc::new(Channels::render(Arc::clone(&image), scene));
        let cache = grana_pipeline::surface::Cache::new(Arc::clone(&channels), scene)?;
        let surfaces = Arc::new(crate::surfaces::Traced::new(Arc::new(cache)))
            as Arc<dyn grana_offline::Surfaces>;
        let render_plan = RenderPlan::picture(
            size,
            Pose {
                time: frame,
                camera: camera.state(),
                look: None,
            },
            scene.region,
            SAMPLES,
        );
        let task = Task {
            plan: render_plan,
            scene: scene.snapshot().into_scene(),
            bricks: Arc::new(ImageBricks::new(channels)),
            surfaces,
            budget: request.budget,
            memory: request.memory_budget,
            jobs: request.jobs,
        };
        if offline.is_none() {
            offline = Some(Offline::headless_with_budget(budget)?);
        }
        let running = Instant::now();
        stream.stage_detail(Stage::Render, format!("{} {total}", done + 1));
        let outcome = offline
            .as_mut()
            .expect("the offline context was opened")
            .run(task, &cancel, &mut |_, _| {
                input.poll_cancel(stream);
            });
        render_ms += running.elapsed().as_secs_f64() * 1.0e3;
        match outcome {
            Outcome::Picture { pixels, size } => {
                let raster = Raster::new(size[0], size[1], pixels);
                rasters[index] = Some(raster);
                placements[index] = Some((world_per_point, space));
            }
            Outcome::Failed { detail } => return Err(detail),
            Outcome::Cancelled => return Err(Fault::Cancelled),
            Outcome::Complete { .. } => {
                return Err(Fault::InternalFault {
                    subject: "the plate overview".to_string(),
                    detail: "a plate thumbnail returned a written path".to_string(),
                });
            }
        }
        let decode_after = image.decode();
        if let (Some(before), Some(after)) = (decode_before, decode_after) {
            decode.decoded_bytes += after.decoded_bytes().saturating_sub(before.decoded_bytes());
            decode.requested_bytes += after
                .requested_bytes()
                .saturating_sub(before.requested_bytes());
            decode.blocks += after.blocks().saturating_sub(before.blocks());
            decode.spent_ms += after.spent().saturating_sub(before.spent()) as f64 / 1.0e6;
            decode.loading_ms += after.loading().saturating_sub(before.loading()) as f64 / 1.0e6;
        }
        done += 1;
        stream.progress("plate", done, total);
    }
    let legend_items = if legends.is_empty() {
        Vec::new()
    } else {
        vec![LegendItem {
            title: "Channels".to_string(),
            kind: LegendKind::Categories {
                entries: legends.clone(),
            },
        }]
    };
    let mut footer = Vec::new();
    footer.push(format!("source {}", request.input));
    let mut plate_line = format!(
        "plate {} format={} rows={} columns={} wells={} fields={} complete={}",
        plate.name(),
        plate.format(),
        plate.rows(),
        plate.columns(),
        plate.wells().len(),
        plate.len(),
        plate.complete()
    );
    if plate.planes_missing() > 0 {
        plate_line.push_str(&format!(" missing={}", plate.planes_missing()));
    }
    footer.push(plate_line);
    footer.push(format!(
        "layout {} cells={} rendered={} frame={} thumbnail={}x{cell_height}",
        layout.name(),
        plans.len(),
        rendered_count,
        frame,
        cell_width
    ));
    if !legends.is_empty() {
        footer.push(format!(
            "channels {}",
            legends
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    footer.push(format!(
        "artifact {output_name} format={} manifest={output_name}.artifact.toml",
        format.extension()
    ));
    let sheet = PlateSheet {
        title: plate.name().to_string(),
        subtitle: format!(
            "{} · {} × {} plate · {} wells · {} fields · [{layout}]",
            plate.format(),
            plate.rows(),
            plate.columns(),
            plate.wells().len(),
            plate.len(),
            layout = layout.name()
        ),
        row_labels: if layout == Layout::Well && !request.filter.active() {
            plate.row_names().to_vec()
        } else {
            Vec::new()
        },
        column_labels: if layout == Layout::Well && !request.filter.active() {
            plate.column_names().to_vec()
        } else {
            Vec::new()
        },
        columns,
        cell_size: size.to_array(),
        cells: plans
            .iter()
            .enumerate()
            .map(|(index, plan)| PlateCell {
                label: plan.label.clone(),
                detail: plan.detail.clone(),
                image: rasters[index].as_ref(),
                world_per_point: placements[index].map_or(0.0, |(value, _)| value),
                space: placements[index].map_or(Space::Voxel, |(_, space)| space),
            })
            .collect(),
        legends: legend_items,
        footer,
        scale: grana_board::Scale::default(),
    };
    stream.stage(Stage::Write);
    let encoding = Instant::now();
    let page = grana_board::plate_page(&sheet)?;
    let metadata = if orientations.is_empty() {
        Vec::new()
    } else {
        vec![(ORIENTATION_KEY.to_string(), orientations.join(" | "))]
    };
    let write_start = Instant::now();
    let encode_ms = write_start.duration_since(encoding).as_secs_f64() * 1.0e3;
    let path = grana_board::write_with_metadata(
        &request.output,
        format,
        std::slice::from_ref(&page),
        &metadata,
    )?;
    let write_ms = write_start.elapsed().as_secs_f64() * 1.0e3;
    decode.amplification = if decode.requested_bytes > 0 {
        decode.decoded_bytes as f32 / decode.requested_bytes as f32
    } else {
        0.0
    };
    let (peak_gpu_bytes, statistics, probe_hits, probe_misses) = match offline.as_ref() {
        Some(offline) => {
            let (hits, misses) = offline.probe_cache();
            (offline.peak_gpu_bytes(), offline.statistics(), hits, misses)
        }
        None => (0, grana_render::Statistics::default(), 0, 0),
    };
    let metrics = RenderMetrics {
        open_ms,
        start_ms: 0.0,
        render_ms,
        decode: Some(decode),
        passes: None,
        statistics,
        probe_hits,
        probe_misses,
        peak_gpu_bytes,
        budget_bytes: budget,
        resumed_frames: 0,
        encode_ms,
        write_ms,
        chunks: 0,
    };
    Ok(RenderRun::Rendered {
        path,
        metrics: Box::new(metrics),
        fingerprint,
    })
}
