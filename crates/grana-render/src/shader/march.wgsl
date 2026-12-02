const SURFACE_OPACITY: f32 = 0.1;
const PICK_LABEL: u32 = 3u;

struct March {
    radiance: vec3<f32>,
    transmittance: f32,
    surface: vec2<f32>,
    normal: vec4<f32>,
}

struct VolumeOutput {
    @location(0) radiance: vec4<f32>,
    @location(1) surface: vec2<f32>,
    @location(2) normal: vec4<f32>,
}

struct PickOutput {
    @location(0) identity: vec2<u32>,
    @builtin(frag_depth) depth: f32,
}

fn empty_march() -> March {
    return March(
        vec3<f32>(0.0),
        1.0,
        vec2<f32>(UNREACHED_DEPTH, UNREACHED_DEPTH),
        vec4<f32>(0.0),
    );
}

fn reset_iso(prev_iso: ptr<function, array<f32, CHANNEL_LIMIT>>) {
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        (*prev_iso)[channel] = 0.0;
    }
}

fn march_volume(
    origin: vec3<f32>,
    begin: f32,
    finish: f32,
    direction: vec3<f32>,
    peaks: ptr<function, array<vec4<f32>, CHANNEL_LIMIT>>,
) -> March {
    var march = empty_march();
    if (finish <= begin) {
        return march;
    }
    let cat_packs = categorical_pack_mask();
    let ray = voxel_ray(origin, direction);
    var t = begin;
    var walk = walk_open(ray, begin, finish);
    var held = 0xffffffffu;
    var occupied = true;
    var samples = 0u;
    var cells = 0u;
    var prev_iso: array<f32, CHANNEL_LIMIT>;
    reset_iso(&prev_iso);
    var prev_t = begin;
    var has_prev = false;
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
            reset_iso(&prev_iso);
            prev_t = walk.exit;
            has_prev = true;
            t = walk.exit;
            continue;
        }
        let slot = walk.spot.tap.slot;
        if (!volume_brick_occupied(slot, cat_packs)) {
            cells += 1u;
            reset_iso(&prev_iso);
            prev_t = walk.exit;
            has_prev = true;
            t = walk.exit;
            continue;
        }
        var cursor = t;
        let limit = min(walk.exit, finish);
        while (cursor < limit && samples < frame.bounds.x && cells < frame.bounds.y) {
            cells += 1u;
            let stride = walk_stride(cursor);
            let voxel = walk_voxel(walk, cursor);
            let cell = cell_index(cell_coord(walk_local(walk, voxel)));
            if (cell != held) {
                held = cell;
                occupied = volume_cell_occupied(slot, cell, cat_packs);
            }
            if (!occupied) {
                let gap = walk_cell_span(walk, voxel);
                let next_cursor = min(cursor + max(gap, stride), limit);
                reset_iso(&prev_iso);
                prev_t = max(cursor, next_cursor - stride);
                has_prev = true;
                cursor = next_cursor;
                continue;
            }
            let local = walk_local(walk, voxel);
            let sample = optical_sample(walk.spot, voxel, has_prev, peaks, &prev_iso);
            let segment = min(stride, limit - cursor);
            let tau = sample.extinction * segment * walk.voxels;
            let alpha = 1.0 - exp(-tau);
            if (alpha > 0.0) {
                let world = origin + direction * cursor;
                let albedo = sample.emission / max(sample.extinction, OPTICAL_MINIMUM_TAU);
                let normal = sample_normal(walk.spot, sample.gradient);
                let lit = volume_lighting(albedo, normal, world);
                march.radiance += march.transmittance * alpha * lit;
                march.transmittance *= 1.0 - alpha;
                if (march.surface.x >= UNREACHED_DEPTH) {
                    march.surface.x = clip_depth(world);
                }
                if (march.surface.y >= 1.0 && 1.0 - march.transmittance >= SURFACE_OPACITY) {
                    march.surface.y = clip_depth(world);
                    march.normal = normal;
                }
            }
            if (sample.iso.found) {
                let channel = sample.iso.channel;
                let threshold = iso_threshold(channel);
                var low = prev_t;
                var high = cursor;
                for (var step = 0u; step < 6u; step += 1u) {
                    let middle = 0.5 * (low + high);
                    let probe = walk_local(walk, walk_voxel(walk, middle));
                    let held = spot_field(walk.spot, probe, channel);
                    if (iso_position(held, channel) >= threshold) {
                        high = middle;
                    } else {
                        low = middle;
                    }
                }
                let hit_t = high;
                let hit_local = walk_local(walk, walk_voxel(walk, hit_t));
                let hit_world = origin + direction * hit_t;
                let field = spot_field(walk.spot, hit_local, channel);
                let albedo = select(
                    channel_tau(channel, threshold).rgb,
                    label_colour(channel, field.label),
                    channel_categorical(channel),
                );
                let normal = sample_normal(walk.spot, field.gradient);
                let opacity = channel_opacity(channel);
                let lit = volume_lighting(albedo, normal, hit_world);
                march.radiance += march.transmittance * opacity * lit;
                march.transmittance *= 1.0 - opacity;
                let depth = clip_depth(hit_world);
                if (march.surface.x >= UNREACHED_DEPTH) {
                    march.surface.x = depth;
                }
                if (march.surface.y >= 1.0) {
                    march.surface.y = depth;
                    march.normal = normal;
                }
            }
            if (march.surface.y >= 1.0 && sample.peak) {
                march.surface.y = clip_depth(origin + direction * cursor);
                march.normal = sample_normal(walk.spot, sample.gradient);
            }
            prev_t = cursor;
            has_prev = true;
            cursor += segment;
            samples += 1u;
            if (march.transmittance < MINIMUM_TRANSMITTANCE) {
                return march;
            }
        }
        t = max(cursor, t);
    }
    return march;
}

fn march_peaks(march: March, peaks: array<vec4<f32>, CHANNEL_LIMIT>) -> March {
    var result = march;
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        if (!channel_peak(channel) || peaks[channel].a <= 0.0) {
            continue;
        }
        if (channel_categorical(channel)) {
            let opacity = peaks[channel].a;
            result.radiance += result.transmittance * opacity * peaks[channel].rgb;
            result.transmittance *= 1.0 - opacity;
        } else {
            let opacity = channel_opacity(channel);
            result.radiance += result.transmittance * opacity * channel_tau(channel, peaks[channel].x).rgb;
            result.transmittance *= 1.0 - opacity;
        }
    }
    return result;
}

@fragment
fn fs_main(input: VertexOutput) -> VolumeOutput {
    let ndc = input.ndc - frame.jitter.xy;
    let pixel = vec2<i32>(input.clip_position.xy);
    let resolution = resolve(pixel, ndc);
    let begin = resolution.start + min(resolution.jitter, max(resolution.exit - resolution.start, 0.0));
    var peaks: array<vec4<f32>, CHANNEL_LIMIT>;
    var march = empty_march();
    if (volume_active()) {
        if (projection()) {
            for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
                peaks[channel] = vec4<f32>(-1.0, 0.0, 0.0, 0.0);
            }
        }
        march = march_volume(resolution.origin, begin, resolution.exit, resolution.direction, &peaks);
        if (projection()) {
            march = march_peaks(march, peaks);
        }
    }
    return VolumeOutput(
        vec4<f32>(march.radiance, 1.0 - march.transmittance),
        march.surface,
        march.normal,
    );
}

@fragment
fn fs_pick(input: VertexOutput) -> PickOutput {
    let pixel = scene_pixel(input.ndc);
    let resolution = resolve(pixel, input.ndc);
    let hit = pick_categorical(
        resolution.origin,
        resolution.start,
        resolution.exit,
        resolution.direction,
    );
    if (!hit.found) {
        discard;
    }
    let world = resolution.origin + resolution.direction * hit.reach;
    return PickOutput(vec2<u32>(PICK_LABEL, hit.row + 1u), clip_depth(world));
}
