@group(1) @binding(0) var volume_depth: texture_2d<f32>;

@group(5) @binding(0) var<storage, read> lane_records: array<vec4<f32>>;

@group(6) @binding(0) var<storage, read> control: Control;
@group(6) @binding(1) var<storage, read> tile_list: array<u32>;
@group(6) @binding(2) var<storage, read> settle_states: array<u32>;
@group(6) @binding(3) var<storage, read> wavefront: array<u32>;

struct ComposeOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
}

@vertex
fn vs_compose(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) instance: u32,
) -> ComposeOutput {
    let across = freeze_tile_count_x();
    let tile = select(tile_list[instance], instance, control.mode == CONTROL_IDENTITY);
    let at = vec2<u32>(tile % across, tile / across) * FREEZE_TILE;
    let width = min(FREEZE_TILE, wavefront_width() - at.x);
    let height = min(FREEZE_TILE, wavefront_height() - at.y);
    let corner = vec2<f32>(f32(vertex % 2u), f32(vertex / 2u));
    let coverage = vec2<f32>(f32(width), f32(height));
    let point = vec2<f32>(at) + corner * coverage;
    let ndc = vec2<f32>(
        point.x / frame.viewport.z * 2.0 - 1.0,
        1.0 - point.y / frame.viewport.w * 2.0,
    );
    var output: ComposeOutput;
    output.clip_position = vec4<f32>(ndc, 0.0, 1.0);
    output.ndc = ndc;
    return output;
}

struct Slab {
    colour: vec3<f32>,
    opacity: f32,
    depth: f32,
}

fn volume_texel(at: vec2<i32>) -> vec2<i32> {
    let extent = vec2<i32>(textureDimensions(volume_depth));
    return clamp(at, vec2<i32>(0), extent - vec2<i32>(1));
}

fn lane_projected(at: vec2<i32>) -> vec4<f32> {
    let stride = lane_stride();
    let base = pixel_slot(at) * ray_slots() * stride;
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

fn resolve_slab(clip_position: vec4<f32>) -> Slab {
    let at = vec2<i32>(clip_position.xy);
    let projected = lane_projected(at);
    let depth = textureLoad(volume_depth, volume_texel(at), 0).r;
    return Slab(projected.rgb, projected.a, depth);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    if (control.mode != CONTROL_IDENTITY) {
        let at = vec2<i32>(input.clip_position.xy);
        let state = settle_states[pixel_slot(at)] & SETTLE_STATE_MASK;
        if (state >= SETTLE_FROZEN) {
            discard;
        }
    }
    let slab = resolve_slab(input.clip_position);
    let layers = append_residual(gather_layers(input.clip_position), input.clip_position);
    var boundary = 0u;
    while (boundary < layers.count && layers.depth[boundary] < slab.depth) {
        boundary += 1u;
    }
    if (slab.depth >= 1.0) {
        boundary = 0u;
    }
    var radiance = vec3<f32>(0.0);
    var transmittance = 1.0;
    for (var index = layers.count; index > boundary; index -= 1u) {
        let layer = layer_color(layers.color[index - 1u]);
        radiance = layer.rgb + (1.0 - layer.a) * radiance;
        transmittance *= 1.0 - layer.a;
    }
    radiance = slab.colour + (1.0 - slab.opacity) * radiance;
    transmittance *= 1.0 - slab.opacity;
    for (var index = boundary; index > 0u; index -= 1u) {
        let layer = layer_color(layers.color[index - 1u]);
        radiance = layer.rgb + (1.0 - layer.a) * radiance;
        transmittance *= 1.0 - layer.a;
    }
    return vec4<f32>(radiance, 1.0 - transmittance);
}
