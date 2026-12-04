const SURFACE_OPACITY: f32 = 0.1;
const PICK_LABEL: u32 = 3u;
const NO_ROW: u32 = 0xffffffffu;

struct March {
    radiance: vec3<f32>,
    ambient: vec3<f32>,
    transmittance: f32,
    surface: vec2<f32>,
    normal: vec4<f32>,
    row: u32,
    solid: bool,
}

struct VolumeOutput {
    @location(0) radiance: vec4<f32>,
    @location(1) surface: vec2<f32>,
    @location(2) normal: vec4<f32>,
    @location(3) ambient: vec4<f32>,
}

struct PickOutput {
    @location(0) identity: vec2<u32>,
    @builtin(frag_depth) depth: f32,
}

fn empty_march() -> March {
    return March(
        vec3<f32>(0.0),
        vec3<f32>(0.0),
        1.0,
        vec2<f32>(UNREACHED_DEPTH, UNREACHED_DEPTH),
        vec4<f32>(0.0),
        NO_ROW,
        false,
    );
}

fn march_volume(
    pixel: vec2<i32>,
    origin: vec3<f32>,
    begin: f32,
    finish: f32,
    direction: vec3<f32>,
    phase: f32,
    peaks: ptr<function, array<f32, CHANNEL_LIMIT>>,
    picking: bool,
) -> March {
    var march = empty_march();
    if (frame.slab.z > 0.5) {
        march = carried_march(pixel);
    }
    if (march.transmittance < MINIMUM_TRANSMITTANCE) {
        return march;
    }
    if (finish <= begin) {
        return march;
    }
    let solids = solid_pack_mask();
    let sampling = scalar_active() && !picking;
    let tight = frame.bounds.z != 0u;
    let near = max(begin, max(finish, 1.0e-6) * 1.0e-4);
    let rate = select(
        0.0,
        log(max(finish, near * 1.000001) / near) / max(f32(frame.bounds.x) - 4.0, 1.0),
        tight,
    );
    let ray = voxel_ray(origin, direction);
    var t = begin;
    var walk = walk_open(ray, begin, finish);
    var held = 0xffffffffu;
    var occupied = true;
    var samples = 0u;
    var cells = 0u;
    while (t < finish && samples < frame.bounds.x && cells < frame.bounds.y) {
        if (!inside_volume(walk_voxel(walk, t))) {
            break;
        }
        if (t >= walk.exit) {
            walk = walk_open(ray, t, finish);
            held = 0xffffffffu;
            occupied = true;
            continue;
        }
        if (walk.spot.kind != SPOT_DATA) {
            cells += 1u;
            t = walk.exit;
            continue;
        }
        let slot = walk.spot.tap.slot;
        if (!volume_brick_occupied(slot, solids)) {
            cells += 1u;
            t = walk.exit;
            continue;
        }
        var cursor = t;
        let limit = min(walk.exit, finish);
        while (cursor < limit && samples < frame.bounds.x && cells < frame.bounds.y) {
            cells += 1u;
            let voxel = walk_voxel(walk, cursor);
            let cell = cell_index(cell_coord(walk_local(walk, voxel)));
            let budget = select(0.0, max(cursor - near, 0.0) * rate, tight);
            let stride = max(walk_stride(walk, cursor), budget);
            if (cell != held) {
                held = cell;
                occupied = volume_cell_occupied(slot, cell, solids);
            }
            if (!occupied) {
                let gap = walk_cell_span(walk, voxel);
                cursor = min(cursor + max(gap, stride), limit);
                continue;
            }
            let local = walk_local(walk, voxel);
            let solid_step = max(frame.solid.x / spot_scale(walk.spot), budget);
            let segment = min(
                select(stride, solid_step, solids != 0u),
                limit - cursor,
            );
            if (solids != 0u) {
                let hit = solid_sample(walk.spot, local, solids);
                if (hit.found) {
                    let slope = dot(hit.gradient, walk.rate * walk.spot.scale);
                    let offset = select(
                        0.0,
                        (solid_threshold(hit.channel) - hit.value) / slope,
                        abs(slope) > 1.0e-9,
                    );
                    let reach = cursor + clamp(offset, -segment, segment);
                    let world = origin + direction * reach;
                    let depth = clip_depth(world);
                    if (picking) {
                        march.row = solid_row(hit);
                        march.solid = true;
                        march.surface = vec2<f32>(depth, depth);
                        return march;
                    }
                    let normal = sample_normal(walk.spot, hit.gradient);
                    let tau = SOLID_EXTINCTION * channel_opacity(hit.channel)
                        * hit.density
                        * segment
                        * walk.voxels;
                    let alpha = 1.0 - exp(-tau);
                    if (alpha > 0.0) {
                        let lit = volume_lighting(solid_albedo(hit), normal, world);
                        march.radiance += march.transmittance * alpha * (lit.ambient + lit.direct);
                        march.ambient += march.transmittance * alpha * lit.ambient;
                        march.transmittance *= 1.0 - alpha;
                        if (march.surface.x >= UNREACHED_DEPTH) {
                            march.surface.x = depth;
                        }
                        if (march.surface.y >= 1.0) {
                            march.surface.y = depth;
                            march.normal = normal;
                        }
                    }
                    march.row = solid_row(hit);
                    march.solid = true;
                    if (march.transmittance < MINIMUM_TRANSMITTANCE) {
                        return march;
                    }
                }
            }
            if (sampling) {
                let sample = optical_sample(
                    walk.spot,
                    walk_voxel(walk, cursor + segment * phase),
                    peaks,
                );
                let tau = sample.extinction * segment * walk.voxels;
                let alpha = 1.0 - exp(-tau);
                if (alpha > 0.0) {
                    let world = origin + direction * cursor;
                    let albedo = sample.emission / max(sample.extinction, OPTICAL_MINIMUM_TAU);
                    let normal = sample_normal(walk.spot, sample.gradient);
                    let lit = volume_lighting(albedo, normal, world);
                    march.radiance += march.transmittance * alpha * (lit.ambient + lit.direct);
                    march.ambient += march.transmittance * alpha * lit.ambient;
                    march.transmittance *= 1.0 - alpha;
                    if (march.surface.x >= UNREACHED_DEPTH) {
                        march.surface.x = clip_depth(world);
                    }
                    if (march.surface.y >= 1.0 && 1.0 - march.transmittance >= SURFACE_OPACITY) {
                        march.surface.y = clip_depth(world);
                        march.normal = normal;
                    }
                }
                if (march.surface.y >= 1.0 && sample.peak) {
                    march.surface.y = clip_depth(origin + direction * cursor);
                    march.normal = sample_normal(walk.spot, sample.gradient);
                }
                if (march.transmittance < MINIMUM_TRANSMITTANCE) {
                    return march;
                }
            }
            cursor += segment;
            samples += 1u;
        }
        t = max(cursor, t);
    }
    return march;
}

@group(7) @binding(0) var<storage, read_write> peak_values: array<atomic<u32>>;

fn march_peaks(march: March, peaks: array<f32, CHANNEL_LIMIT>) -> March {
    let applied = peak_apply(march.radiance, march.transmittance, peaks);
    var result = march;
    result.radiance = applied.rgb;
    result.transmittance = 1.0 - applied.a;
    return result;
}

fn store_peaks(pixel: vec2<i32>, peaks: array<f32, CHANNEL_LIMIT>) {
    let base = pixel_slot(pixel) * peak_lane();
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        if (!channel_peak(channel) || peaks[channel] < 0.0) {
            continue;
        }
        atomicMax(&peak_values[base + channel], peak_encode(peaks[channel]));
    }
}

@fragment
fn fs_main(input: VertexOutput) -> VolumeOutput {
    let ndc = input.ndc - frame.jitter.xy;
    let pixel = vec2<i32>(input.clip_position.xy);
    let resolution = resolve(pixel, ndc);
    var peaks: array<f32, CHANNEL_LIMIT>;
    if (MIP) {
        for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
            peaks[channel] = -1.0;
        }
    }
    var march = empty_march();
    if (volume_active()) {
        march = march_volume(
            pixel,
            resolution.origin,
            resolution.start,
            resolution.exit,
            resolution.direction,
            resolution.phase,
            &peaks,
            false,
        );
        if (MIP && projection()) {
            if (peak_chained()) {
                store_peaks(pixel, peaks);
            } else {
                march = march_peaks(march, peaks);
            }
        }
    }
    return VolumeOutput(
        vec4<f32>(march.radiance, 1.0 - march.transmittance),
        march.surface,
        march.normal,
        vec4<f32>(march.ambient, 0.0),
    );
}

@fragment
fn fs_pick(input: VertexOutput) -> PickOutput {
    let pixel = scene_pixel(input.ndc);
    let resolution = resolve(pixel, input.ndc);
    var peaks: array<f32, CHANNEL_LIMIT>;
    let march = march_volume(
        pixel,
        resolution.origin,
        resolution.start,
        resolution.exit,
        resolution.direction,
        0.5,
        &peaks,
        true,
    );
    if (!march.solid) {
        discard;
    }
    return PickOutput(vec2<u32>(PICK_LABEL, march.row + 1u), march.surface.x);
}
