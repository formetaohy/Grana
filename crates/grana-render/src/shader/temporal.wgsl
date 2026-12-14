struct TemporalData {
    flags: vec4<f32>,
    limit: vec4<f32>,
    stream: vec4<f32>,
}

@group(1) @binding(0) var<uniform> temporal: TemporalData;
@group(1) @binding(1) var current: texture_2d<f32>;
@group(1) @binding(2) var<storage, read_write> mean_first: array<vec4<f32>>;
@group(1) @binding(3) var<storage, read_write> mean_second: array<vec4<f32>>;
@group(1) @binding(4) var resolved_write: texture_storage_2d<rgba16float, write>;

@group(2) @binding(0) var<storage, read_write> freeze_tiles: array<atomic<u32>>;
@group(2) @binding(1) var<storage, read_write> settle_states: array<atomic<u32>>;
@group(2) @binding(2) var<storage, read_write> stream_counts: array<atomic<u32>>;
@group(2) @binding(3) var<storage, read_write> stream_squares: array<vec4<f32>>;
@group(2) @binding(5) var<storage, read_write> ray_tags: array<atomic<u32>>;
@group(2) @binding(6) var<storage, read_write> retire_cursors: array<atomic<u32>>;
@group(2) @binding(7) var<storage, read_write> ray_colors: array<vec4<f32>>;
@group(2) @binding(8) var<storage, read> lane_records: array<vec4<f32>>;

@group(3) @binding(1) var<storage, read> wavefront: array<u32>;
@group(3) @binding(2) var<storage, read> control: Control;

fn wavefront_slot(serial: u32) -> u32 {
    if (control.mode == CONTROL_IDENTITY) {
        return serial;
    }
    return wavefront[serial];
}

const COUNT_SHIFT: u32 = 16u;
const COUNT_LIMIT: u32 = 0xffffu;

fn combine(first: vec4<f32>, count_first: u32, second: vec4<f32>, count_second: u32) -> vec4<f32> {
    if (count_second < 1u) {
        return first;
    }
    if (count_first < 1u) {
        return second;
    }
    return (first * f32(count_first) + second * f32(count_second)) / f32(count_first + count_second);
}

fn composite_live(pixel: vec2<i32>) -> vec4<f32> {
    let stride = lane_stride();
    let base = pixel_slot(pixel) * ray_slots() * stride;
    var colour = vec3<f32>(0.0);
    var held = 1.0;
    for (var channel = 0u; channel < stride; channel += 1u) {
        if (!channel_active(channel)) {
            continue;
        }
        let lane = resolve_lane(channel, lane_records[base + channel]);
        colour += held * lane.rgb;
        held *= 1.0 - clamp(lane.a, 0.0, 1.0);
    }
    return vec4<f32>(colour, 1.0 - held);
}

fn retire(pixel: vec2<i32>, lane_index: u32, colour: vec4<f32>, blocked: bool, slot: u32) {
    let held_counts = atomicLoad(&stream_counts[slot]);
    let count_first = held_counts & COUNT_LIMIT;
    let count_second = (held_counts >> COUNT_SHIFT) & COUNT_LIMIT;
    let first_stream = (count_first + count_second) % 2u == 0u;
    let ceiling = max(u32(temporal.limit.x + 0.5), 2u) - 1u;
    let next_first = min(count_first, ceiling) + select(0u, 1u, first_stream);
    let next_second = min(count_second, ceiling) + select(0u, 1u, !first_stream);
    let mixed_first = mix(
        mean_first[slot],
        colour,
        select(0.0, 1.0 / f32(next_first), first_stream),
    );
    let mixed_second = mix(
        mean_second[slot],
        colour,
        select(0.0, 1.0 / f32(next_second), !first_stream),
    );
    let squared = vec4<f32>(colour.rgb * colour.rgb, colour.a * colour.a);
    let crossed = vec4<f32>(colour.rgb * colour.a, 0.0);
    var first_square = stream_squares[slot * 4u];
    var first_cross = stream_squares[slot * 4u + 1u];
    var second_square = stream_squares[slot * 4u + 2u];
    var second_cross = stream_squares[slot * 4u + 3u];
    first_square = mix(first_square, squared, select(0.0, 1.0 / f32(next_first), first_stream));
    first_cross = mix(first_cross, crossed, select(0.0, 1.0 / f32(next_first), first_stream));
    second_square = mix(second_square, squared, select(0.0, 1.0 / f32(next_second), !first_stream));
    second_cross = mix(second_cross, crossed, select(0.0, 1.0 / f32(next_second), !first_stream));
    stream_squares[slot * 4u] = first_square;
    stream_squares[slot * 4u + 1u] = first_cross;
    stream_squares[slot * 4u + 2u] = second_square;
    stream_squares[slot * 4u + 3u] = second_cross;
    mean_first[slot] = mixed_first;
    mean_second[slot] = mixed_second;
    atomicStore(&stream_counts[slot], next_first | (next_second << COUNT_SHIFT));
    if (blocked) {
        atomicOr(&settle_states[slot], SETTLE_BLOCKED);
    } else {
        atomicOr(&settle_states[slot], SETTLE_PROVEN);
    }
}

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    if (id.y != 0u) {
        return;
    }
    let stride = groups.x * MARCH_TILE;
    for (var serial = id.x; serial < control.count; serial = serial + stride) {
        let slot = wavefront_slot(serial);
        let pixel = wavefront_pixel(slot);
        let tiled = freeze_tile_index(slot);
        let valid = temporal.flags.x > 0.5;
        if (!valid) {
            let was = atomicLoad(&settle_states[slot]);
            if ((was & SETTLE_STATE_MASK) >= SETTLE_FROZEN) {
                atomicSub(&freeze_tiles[tiled], 1u);
            }
            atomicStore(&settle_states[slot], SETTLE_LIVE);
            atomicStore(&stream_counts[slot], 0u);
            atomicStore(&retire_cursors[slot], 0u);
            for (var ray = 0u; ray < ray_slots(); ray = ray + 1u) {
                atomicStore(&ray_tags[pixel_slot(pixel) * ray_slots() + ray], RAY_CONSUMED);
            }
            textureStore(resolved_write, pixel, textureLoad(current, pixel, 0));
            continue;
        }
        let held_counts = atomicLoad(&stream_counts[slot]);
        let count_first = held_counts & COUNT_LIMIT;
        let count_second = (held_counts >> COUNT_SHIFT) & COUNT_LIMIT;
        var retired = 0u;
        loop {
            let cursor = atomicLoad(&retire_cursors[slot]);
            let ray = cursor % ray_slots();
            let lane_index = pixel_slot(pixel) * ray_slots() + ray;
            let tag = atomicLoad(&ray_tags[lane_index]);
            if ((tag & RAY_EPOCH) != cursor + 1u || tag == RAY_CONSUMED) {
                break;
            }
            retire(
                pixel,
                lane_index,
                ray_colors[lane_index],
                (tag & RAY_BLOCKED) != 0u,
                slot,
            );
            atomicStore(&ray_tags[lane_index], RAY_CONSUMED);
            atomicStore(&retire_cursors[slot], cursor + 1u);
            retired = retired + 1u;
        }
        if (retired > 0u) {
            let counts = atomicLoad(&stream_counts[slot]);
            let mixed_first = mean_first[slot];
            let mixed_second = mean_second[slot];
            textureStore(
                resolved_write,
                pixel,
                combine(mixed_first, counts & COUNT_LIMIT, mixed_second, (counts >> COUNT_SHIFT) & COUNT_LIMIT),
            );
        } else if (count_first + count_second == 0u) {
            textureStore(resolved_write, pixel, composite_live(pixel));
        }
    }
}
