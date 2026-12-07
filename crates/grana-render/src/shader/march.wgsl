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

@group(5) @binding(0) var<storage, read_write> peak_values: array<atomic<u32>>;

@group(6) @binding(0) var<storage, read_write> label_records: array<LabelRecord>;

fn empty_march() -> March {
    var march: March;
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        march.peaks.value[channel] = -1.0;
    }
    march.depth = UNREACHED_DEPTH;
    march.row = NO_ROW;
    return march;
}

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

fn store_label(pixel: vec2<i32>, channel: u32, depth: f32, colour: vec4<f32>) {
    let at = pixel_slot(pixel) * label_lane() + channel_record(channel);
    let bits = label_near_encode(depth);
    let previous = atomicMax(&label_records[at].near, bits);
    if (previous >= bits) {
        return;
    }
    let packed = label_pack(colour);
    label_records[at].rg = packed.x;
    label_records[at].ba = packed.y;
}

fn march_volume(pixel: vec2<i32>, resolution: Resolution, picking: bool) -> March {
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
            var grew = false;
            for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
                if (!pack_active(pack)) {
                    continue;
                }
                let corners = spot_corners(pack, walk.spot, voxel);
                let values = corners_blend(corners);
                for (var component = 0u; component < PACK; component += 1u) {
                    let channel = pack * PACK + component;
                    if (!channel_active(channel)) {
                        continue;
                    }
                    if (channel_categorical(channel)) {
                        let presence = corners_presence(corners, channel, component);
                        if (presence.w < LABEL_ISOVALUE) {
                            continue;
                        }
                        let label = corners_label(corners, channel, component);
                        if (label < 0.0) {
                            continue;
                        }
                        let opaque = label_alpha(channel, label) * channel_opacity(channel);
                        if (opaque <= 0.0) {
                            continue;
                        }
                        if (picking) {
                            if (march.row == NO_ROW) {
                                march.row = label_index(channel, label);
                            }
                            grew = true;
                            continue;
                        }
                        let position = origin + direction * cursor;
                        let gradient = volume_gradient(presence.xyz);
                        let reach = dot(gradient, gradient);
                        if (reach <= 1.0e-30) {
                            continue;
                        }
                        let normal = gradient * inverseSqrt(reach);
                        let albedo = project_colour(channel, label);
                        let shaded = label_shaded(albedo, opaque, normal, position);
                        store_label(pixel, channel, clip_depth(position), shaded);
                        grew = true;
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

@fragment
fn fs_main(input: VertexOutput) -> ProjectionOutput {
    let pixel = vec2<i32>(input.clip_position.xy);
    var march = empty_march();
    if (volume_active()) {
        let ndc = input.ndc - frame.jitter.xy;
        let resolution = resolve(pixel, ndc, frame.jitter.z, frame.lens);
        march = march_volume(pixel, resolution, false);
        store_peaks(pixel, march.peaks);
    }
    return ProjectionOutput(march.depth);
}

@fragment
fn fs_pick(input: VertexOutput) -> PickOutput {
    let pixel = scene_pixel(input.ndc);
    let resolution = resolve(pixel, input.ndc, 0.5, frame.lens);
    let march = march_volume(pixel, resolution, true);
    if (march.row == NO_ROW) {
        discard;
    }
    return PickOutput(vec2<u32>(PICK_LABEL, march.row + 1u), march.depth);
}
