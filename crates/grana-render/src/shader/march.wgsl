const NO_ROW: u32 = 0xffffffffu;

const PICK_LABEL: u32 = 3u;

struct Peaks {
    value: array<f32, CHANNEL_LIMIT>,
}

struct March {
    peaks: Peaks,
    depth: f32,
    row: u32,
}

struct ProjectionOutput {
    @location(0) depth: f32,
}

struct PickOutput {
    @location(0) identity: vec2<u32>,
    @builtin(frag_depth) depth: f32,
}

fn empty_march() -> March {
    var march: March;
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        march.peaks.value[channel] = -1.0;
    }
    march.depth = UNREACHED_DEPTH;
    march.row = NO_ROW;
    return march;
}

fn march_volume(resolution: Resolution, picking: bool) -> March {
    var march = empty_march();
    let begin = resolution.start;
    let finish = resolution.exit;
    if (finish <= begin) {
        return march;
    }
    let origin = resolution.origin;
    let direction = resolution.direction;
    let ray = voxel_ray(origin, direction);
    var t = begin;
    var walk = walk_open(ray, begin, finish);
    var held = 0xffffffffu;
    var occupied = true;
    var samples = 0u;
    var cells = 0u;
    while (t < finish && samples < frame.bounds.w && cells < frame.bounds.y) {
        if (!inside_volume(walk_voxel(walk, t))) {
            break;
        }
        if (t >= walk.exit) {
            walk = walk_open(ray, t, finish);
            held = 0xffffffffu;
            occupied = true;
            continue;
        }
        let limit = min(walk.exit, finish);
        if (walk.spot.kind != SPOT_DATA) {
            cells += 1u;
            t = limit;
            continue;
        }
        let slot = walk.spot.tap.slot;
        if (!occupied_brick(slot)) {
            cells += 1u;
            t = limit;
            continue;
        }
        let stride = frame.march.x / spot_scale(walk.spot);
        var cursor = t;
        while (cursor < limit && samples < frame.bounds.w && cells < frame.bounds.y) {
            cells += 1u;
            let voxel = walk_voxel(walk, cursor);
            let cell = cell_index(cell_coord(walk_local(walk, voxel)));
            if (cell != held) {
                held = cell;
                occupied = occupied_cell(slot, cell);
            }
            if (!occupied) {
                cursor = min(cursor + max(walk_cell_span(walk, voxel), stride), limit);
                continue;
            }
            let local = walk_local(walk, voxel);
            var grew = false;
            for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
                if (!pack_active(pack)) {
                    continue;
                }
                let values = tap_fetch(pack, walk.spot.tap, local);
                for (var component = 0u; component < PACK; component += 1u) {
                    let channel = pack * PACK + component;
                    if (!channel_active(channel)) {
                        continue;
                    }
                    let value = values[component];
                    if (!project_wins(channel, value, march.peaks.value[channel])) {
                        continue;
                    }
                    march.peaks.value[channel] = value;
                    if (picking) {
                        march.row = label_index(channel, value);
                    }
                    grew = true;
                }
            }
            if (grew && march.depth >= UNREACHED_DEPTH) {
                march.depth = clip_depth(origin + direction * cursor);
            }
            cursor += stride;
            samples += 1u;
        }
        t = min(max(cursor, t), limit);
    }
    return march;
}

@group(5) @binding(0) var<storage, read_write> peak_values: array<atomic<u32>>;

fn store_peaks(pixel: vec2<i32>, peaks: Peaks) {
    let lanes = peak_lane();
    let base = pixel_slot(pixel) * lanes;
    for (var channel = 0u; channel < lanes; channel += 1u) {
        let value = peaks.value[channel];
        if (value < 0.0) {
            continue;
        }
        atomicMax(&peak_values[base + channel], peak_encode(value));
    }
}

@fragment
fn fs_main(input: VertexOutput) -> ProjectionOutput {
    let pixel = vec2<i32>(input.clip_position.xy);
    var march = empty_march();
    if (volume_active()) {
        let ndc = input.ndc - frame.jitter.xy;
        let resolution = resolve(pixel, ndc, frame.jitter.z, frame.lens);
        march = march_volume(resolution, false);
        store_peaks(pixel, march.peaks);
    }
    return ProjectionOutput(march.depth);
}

@fragment
fn fs_pick(input: VertexOutput) -> PickOutput {
    let pixel = scene_pixel(input.ndc);
    let resolution = resolve(pixel, input.ndc, 0.5, frame.lens);
    let march = march_volume(resolution, true);
    if (march.row == NO_ROW) {
        discard;
    }
    return PickOutput(vec2<u32>(PICK_LABEL, march.row + 1u), march.depth);
}
