struct TemporalData {
    flags: vec4<f32>,
    limit: vec4<f32>,
    stream: vec4<f32>,
}

@group(1) @binding(0) var<uniform> temporal: TemporalData;
@group(1) @binding(1) var current: texture_2d<f32>;
@group(1) @binding(2) var mean_first_read: texture_2d<f32>;
@group(1) @binding(3) var mean_first_write: texture_storage_2d<rgba32float, write>;
@group(1) @binding(4) var mean_second_read: texture_2d<f32>;
@group(1) @binding(5) var mean_second_write: texture_storage_2d<rgba32float, write>;
@group(1) @binding(6) var resolved_write: texture_storage_2d<rgba16float, write>;

@group(2) @binding(0) var<storage, read_write> freeze_tiles: array<atomic<u32>>;
@group(2) @binding(1) var<storage, read_write> settle_states: array<atomic<u32>>;
@group(2) @binding(2) var<storage, read_write> stream_counts: array<atomic<u32>>;
@group(2) @binding(3) var<storage, read_write> stream_squares: array<vec2<f32>>;

const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

@group(3) @binding(1) var<storage, read> wavefront_pixels: array<u32>;
@group(3) @binding(2) var<storage, read> wavefront_control: Control;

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

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let stride = groups.x * MARCH_TILE;
    for (var serial = id.x; serial < wavefront_control.count; serial = serial + stride) {
        let slot = wavefront_pixels[serial];
        let pixel = wavefront_pixel(slot);
        let tiled = freeze_tile_index(slot);
        let held_counts = atomicLoad(&stream_counts[slot]);
        let count_first = held_counts & COUNT_LIMIT;
        let count_second = (held_counts >> COUNT_SHIFT) & COUNT_LIMIT;
        let first_stream = temporal.stream.x > 0.5;
        let colour = textureLoad(current, pixel, 0);
        let valid = temporal.flags.x > 0.5;
        var next_first = count_first;
        var next_second = count_second;
        if (!valid) {
            next_first = select(0u, 1u, first_stream);
            next_second = select(0u, 1u, !first_stream);
        } else {
            let ceiling = max(u32(temporal.limit.x + 0.5), 2u) - 1u;
            next_first = min(count_first, ceiling) + select(0u, 1u, first_stream);
            next_second = min(count_second, ceiling) + select(0u, 1u, !first_stream);
        }
        var mean_first = vec4<f32>(0.0);
        var mean_second = vec4<f32>(0.0);
        if (!valid) {
            mean_first = select(vec4<f32>(0.0), colour, first_stream);
            mean_second = select(colour, vec4<f32>(0.0), first_stream);
        } else {
            mean_first = mix(
                textureLoad(mean_first_read, pixel, 0),
                colour,
                select(0.0, 1.0 / f32(next_first), first_stream),
            );
            mean_second = mix(
                textureLoad(mean_second_read, pixel, 0),
                colour,
                select(0.0, 1.0 / f32(next_second), !first_stream),
            );
        }
        let luma = max(dot(max(colour.rgb, vec3<f32>(0.0)), LUMA), 0.0);
        var squares = stream_squares[slot];
        if (!valid) {
            squares = vec2<f32>(
                select(0.0, luma * luma, first_stream),
                select(luma * luma, 0.0, first_stream),
            );
        } else {
            squares.x = mix(squares.x, luma * luma, select(0.0, 1.0 / f32(next_first), first_stream));
            squares.y = mix(squares.y, luma * luma, select(0.0, 1.0 / f32(next_second), !first_stream));
        }
        stream_squares[slot] = squares;
        textureStore(mean_first_write, pixel, mean_first);
        textureStore(mean_second_write, pixel, mean_second);
        textureStore(
            resolved_write,
            pixel,
            combine(mean_first, next_first, mean_second, next_second),
        );
        atomicStore(&stream_counts[slot], next_first | (next_second << COUNT_SHIFT));
        if (!valid) {
            let was = atomicLoad(&settle_states[slot]);
            if ((was & SETTLE_STATE_MASK) >= SETTLE_FROZEN) {
                atomicSub(&freeze_tiles[tiled], 1u);
            }
            atomicStore(&settle_states[slot], SETTLE_LIVE);
        }
    }
}
