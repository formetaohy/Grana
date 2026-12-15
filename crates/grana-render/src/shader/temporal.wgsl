struct TemporalData {
    flags: vec4<f32>,
    tiling: vec4<u32>,
}

@group(1) @binding(0) var<uniform> temporal: TemporalData;
@group(1) @binding(1) var current: texture_2d<f32>;
@group(1) @binding(2) var<storage, read_write> mean: array<vec4<f32>>;
@group(1) @binding(3) var<storage, read_write> counts: array<u32>;
@group(1) @binding(4) var resolved_write: texture_storage_2d<rgba16float, write>;
@group(1) @binding(5) var<storage, read> dirty: array<u32>;

fn tile_marked(at: vec2<u32>) -> bool {
    let tile = at / temporal.tiling.z;
    let index = tile.y * temporal.tiling.x + tile.x;
    return (dirty[index / 32u] & (1u << (index % 32u))) != 0u;
}

@compute @workgroup_size(8, 8)
fn cs_main(@builtin(global_invocation_id) id: vec3<u32>) {
    let extent = vec2<u32>(u32(frame.viewport.z + 0.5), u32(frame.viewport.w + 0.5));
    if (id.x >= extent.x || id.y >= extent.y) {
        return;
    }
    let pixel = vec2<i32>(frame.viewport.xy) + vec2<i32>(id.xy);
    let slot = pixel_slot(pixel);
    let sample = textureLoad(current, pixel, 0);
    let marked = temporal.flags.y > 0.5 && tile_marked(id.xy);
    if (temporal.flags.x < 0.5 || marked) {
        mean[slot] = sample;
        counts[slot] = 1u;
        textureStore(resolved_write, pixel, sample);
        return;
    }
    let held = counts[slot];
    let next = held + 1u;
    let averaged = (mean[slot] * f32(held) + sample) / f32(next);
    mean[slot] = averaged;
    counts[slot] = next;
    textureStore(resolved_write, pixel, averaged);
}
