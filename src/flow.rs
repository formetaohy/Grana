use std::path::{Path, PathBuf};

use grana_core::ChannelInfo;
use grana_flow::{Flow, FlowParams, Kymograph, KymographParams, prepare_frame};
use grana_image::{Image, Source};
use grana_warp::Warp;

use crate::command::FlowArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: FlowArgs) -> Result<String, Error> {
    let params = FlowParams {
        window: arguments.window,
        background_radius: arguments.background,
        ..FlowParams::default()
    }
    .checked()
    .map_err(|detail| {
        Error::invalid_hint(
            detail,
            "pass an odd --window 1..129 and --background 0..256",
        )
    })?;
    if arguments.smooth == 0 || arguments.smooth.is_multiple_of(2) {
        return Err(Error::invalid_hint(
            "the temporal smoothing width must be a positive odd number of frames",
            "pass --smooth 1, 3, 5 or another odd value",
        ));
    }
    if !(arguments.patch.is_finite() && arguments.patch > 0.0) {
        return Err(Error::invalid_hint(
            "--patch must be a positive finite width in um",
            "pass --patch 15",
        ));
    }
    if arguments.distance == 0 {
        return Err(Error::invalid_hint(
            "--distance must be a positive distance in pixels",
            "pass --distance 300",
        ));
    }
    let spacing = crate::resources::spacing(
        arguments.spacing.as_deref(),
        "--spacing",
        "pass --spacing 1.24,1.24,1",
    )?;
    let time_pages = arguments.selection.time_pages;
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    let base = match grana_image::is_remote(&arguments.input) {
        true => Source::remote_series(arguments.input.clone(), 0),
        false => Source::file_series(PathBuf::from(&arguments.input), 0),
    };
    let source = base
        .with_group(group)
        .with_selection(selection)
        .with_spacing(spacing)
        .with_time_pages(time_pages);
    let image = Image::open(&source).map_err(|error| {
        Error::hinted(
            format!("failed to open {}: {error}", arguments.input),
            "run grana inspect on the dataset to check its readable series and frames",
        )
        .coded(Code::Input)
    })?;
    let pyramid = image.pyramid();
    let level = pyramid.level(0);
    let extent = level.extent();
    let frames = pyramid.frame_count();
    if extent.z() != 1 {
        return Err(Error::invalid_hint(
            format!(
                "flow tracks a 2D time-lapse; level 0 spans {} z slices",
                extent.z()
            ),
            "pass a 2D time-lapse dataset",
        ));
    }
    if frames < 2 {
        return Err(Error::invalid_hint(
            format!("flow needs at least two frames; the dataset holds {frames}"),
            "pass a time-lapse dataset",
        ));
    }
    let width = extent.x() as usize;
    let height = extent.y() as usize;
    let spacing_um = level.spacing();
    let pixel_size = spacing_um.x();
    let frame_interval = arguments
        .interval
        .unwrap_or_else(|| pyramid.frame_interval());
    let channel = resolve_channel(pyramid.channels(), arguments.channel.as_deref())?;
    let roi = read_roi(&arguments.roi, width, height)?;
    let kymograph_params = KymographParams {
        pixel_size_um: pixel_size,
        frame_interval_s: frame_interval,
        patch_um: arguments.patch,
        distance_px: arguments.distance,
        minimum_area_um2: 3600.0,
    }
    .checked()
    .map_err(|detail| Error::invalid_hint(detail, "check --patch, --distance and --interval"))?;
    let pairs = frames as usize - 1;
    let mut kymograph = Kymograph::new(&roi, width, height, kymograph_params, pairs);
    let ranges = [0..extent.x(), 0..extent.y(), 0..1];
    let mut progress = crate::progress::Progress::new();
    let mut previous = prepare_frame(
        &read_frame(&image, 0, channel, width, height, &ranges)?,
        width,
        height,
        params.background_radius,
    );
    let mut first: Option<(Vec<f32>, Vec<f32>)> = None;
    for pair in 0..pairs {
        let raw = read_frame(&image, pair as u32 + 1, channel, width, height, &ranges)?;
        let current = prepare_frame(&raw, width, height, params.background_radius);
        let flow = Flow::estimate_prepared(&previous, &current, width, height, &params);
        kymograph.accumulate(pair, &flow);
        if pair == 0 {
            first = Some((flow.x().to_vec(), flow.y().to_vec()));
        }
        previous = current;
        progress.update("Estimating flow", pair + 1, pairs);
    }
    progress.finish();
    let (first_x, first_y) = first.expect("a time-lapse holds at least one frame pair");
    kymograph.smooth_time(arguments.smooth);
    let scale = pixel_size / (frame_interval / 3600.0);
    let velocity_x: Vec<f32> = first_x.iter().map(|value| value * scale).collect();
    let velocity_y: Vec<f32> = first_y.iter().map(|value| value * scale).collect();
    grana_artifact::plan::validate_target(
        "flow",
        &arguments.output,
        grana_artifact::plan::Shape::Directory,
    )
    .map_err(|error| {
        Error::hinted(
            error.to_string(),
            "choose a writable output folder for the flow fields",
        )
        .coded(Code::Output)
    })?;
    std::fs::create_dir_all(&arguments.output).map_err(|error| {
        Error::hinted(
            format!("failed to create {}: {error}", arguments.output.display()),
            "choose a writable output folder",
        )
        .coded(Code::Output)
    })?;
    let write = |name: &str, width: u32, height: u32, values: &[f32]| -> Result<PathBuf, Error> {
        let path = arguments.output.join(name);
        grana_format::tiff::write_float_page(&path, width, height, values).map_err(|error| {
            Error::hinted(
                format!("failed to write {}: {error}", path.display()),
                "choose a writable output folder",
            )
            .coded(Code::Output)
        })?;
        Ok(path)
    };
    let velocity_x_path = write("velocity-x.tif", width as u32, height as u32, &velocity_x)?;
    let velocity_y_path = write("velocity-y.tif", width as u32, height as u32, &velocity_y)?;
    let kymograph_path = write(
        "kymograph.tif",
        kymograph.columns() as u32,
        kymograph.bins() as u32,
        kymograph.values(),
    )?;
    let mean_speed = kymograph.mean_speed();
    let summary = format!(
        "format = 1\nkind = \"flow\"\nframes = {pairs}\nwidth = {width}\nheight = {height}\npixel_size_um = {pixel_size}\nframe_interval_s = {frame_interval}\npatch_px = {}\nbins = {}\ncolumns = {}\ndistance_px = {}\nwindow = {}\nsmoothing_frames = {}\nmean_speed_um_h = {mean_speed}\n",
        kymograph.patch_pixels(),
        kymograph.bins(),
        kymograph.columns(),
        arguments.distance,
        arguments.window,
        arguments.smooth,
    );
    let summary_path = arguments.output.join("flow.toml");
    std::fs::write(&summary_path, summary).map_err(|error| {
        Error::hinted(
            format!("failed to write {}: {error}", summary_path.display()),
            "choose a writable output folder",
        )
        .coded(Code::Output)
    })?;
    grana_artifact::record_path_with("flow", &arguments.output, None).map_err(|error| {
        Error::hinted(
            format!("the flow finished but {error}"),
            "check the output folder permissions",
        )
        .coded(Code::Output)
    })?;
    let _ = (
        velocity_x_path,
        velocity_y_path,
        kymograph_path,
        summary_path,
    );
    Ok(format!(
        "{}\n  frames {} pairs, {width}x{height} voxels, dt {frame_interval} s, spacing {pixel_size} um/px\n  kymograph {} bins x {} frames, speed {:.2} um/h, patch {} px\n",
        arguments.output.display(),
        pairs,
        kymograph.bins(),
        kymograph.columns(),
        mean_speed,
        kymograph.patch_pixels(),
    ))
}

fn resolve_channel(channels: &[ChannelInfo], request: Option<&str>) -> Result<usize, Error> {
    let Some(request) = request else {
        return Ok(0);
    };
    if let Some(index) = channels
        .iter()
        .position(|channel| channel.name() == request)
    {
        return Ok(index);
    }
    if let Ok(index) = request.parse::<usize>() {
        if index < channels.len() {
            return Ok(index);
        }
        return Err(Error::invalid_hint(
            format!(
                "the dataset holds {} channels; channel {index} requested",
                channels.len()
            ),
            "pass a listed channel name or index",
        ));
    }
    Err(Error::invalid_hint(
        format!("the dataset holds no channel named {request}"),
        "pass a listed channel name or index",
    ))
}

fn read_frame(
    image: &Image,
    time: u32,
    channel: usize,
    width: usize,
    height: usize,
    ranges: &[std::ops::Range<u32>; 3],
) -> Result<Vec<f32>, Error> {
    let data = image
        .read_region(time, 0, channel, ranges, &Warp::IDENTITY)
        .map_err(|error| {
            Error::hinted(
                format!("failed to read frame {time}: {error}"),
                "run grana inspect on the dataset to check its readable frames",
            )
            .coded(Code::Input)
        })?;
    let count = width * height;
    assert_eq!(data.voxel_count(), count, "a frame covers its pixel grid");
    let mut values = Vec::with_capacity(count);
    for index in 0..count {
        values.push(data.value(index));
    }
    Ok(values)
}

fn read_roi(path: &Path, width: usize, height: usize) -> Result<Vec<bool>, Error> {
    let mut source = grana_image::mask::MaskSource::open(path, None, None).map_err(|error| {
        Error::hinted(
            format!("failed to read ROI {}: {error}", path.display()),
            "pass a binary mask TIFF, PNG or BMP matching the frame size",
        )
        .coded(Code::Input)
    })?;
    let extent = source.extent();
    if extent[0] as usize != width || extent[1] as usize != height {
        return Err(Error::invalid_hint(
            format!(
                "the ROI mask spans {}x{} voxels where the dataset is {width}x{height}",
                extent[0], extent[1]
            ),
            "pass an ROI mask with the dataset frame size",
        ));
    }
    if source.frames() == 0 {
        return Err(Error::invalid_hint(
            "the ROI mask holds no frame",
            "pass a binary mask TIFF, PNG or BMP",
        ));
    }
    let labels = source
        .read_block(0, [0, 0, 0], [extent[0], extent[1], 1])
        .map_err(|error| {
            Error::hinted(
                format!("failed to read ROI {}: {error}", path.display()),
                "pass a binary mask TIFF, PNG or BMP",
            )
            .coded(Code::Input)
        })?;
    Ok(labels.into_iter().map(|label| label != 0).collect())
}
