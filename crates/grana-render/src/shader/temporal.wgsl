struct TemporalData {
    previous: mat4x4<f32>,
    eye: vec4<f32>,
    flags: vec4<f32>,
    depth: vec4<f32>,
    quantum: vec4<f32>,
    settle: vec4<f32>,
    stream: vec4<f32>,
}

@group(2) @binding(0) var<uniform> temporal: TemporalData;
@group(2) @binding(1) var current: texture_2d<f32>;
@group(2) @binding(2) var history_first: texture_2d<f32>;
@group(2) @binding(3) var history_statistics: texture_2d<f32>;
@group(2) @binding(4) var history_second: texture_2d<f32>;

const UNREACHED: f32 = 1.0e19;

const UNKNOWN: f32 = 1.0e18;

const DEPTH_MARGIN: f32 = 6.0;

const NO_SURFACE: f32 = 1.0;

const NO_SURFACE_EDGE: f32 = 0.995;

const ENCODED_CEILING: f32 = 0.99;

const SUBTEXEL: f32 = 256.0;

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    let corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var output: VertexOutput;
    output.clip = vec4<f32>(corners[index], 0.0, 1.0);
    return output;
}

struct TemporalOutput {
    @location(0) retained_first: vec4<f32>,
    @location(1) retained_second: vec4<f32>,
    @location(2) resolved: vec4<f32>,
    @location(3) statistics: vec4<f32>,
}

struct Range {
    low: vec4<f32>,
    high: vec4<f32>,
}

struct Reprojection {
    uv: vec2<f32>,
    valid: bool,
}

struct Specimen {
    world: vec3<f32>,
    known: bool,
    reach: f32,
}

fn to_ycocg(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.25 * rgb.r + 0.5 * rgb.g + 0.25 * rgb.b,
        0.5 * rgb.r - 0.5 * rgb.b,
        -0.25 * rgb.r + 0.5 * rgb.g - 0.25 * rgb.b,
    );
}

fn from_ycocg(value: vec3<f32>) -> vec3<f32> {
    let pivot = value.x - value.z;
    return vec3<f32>(pivot + value.y, value.x + value.z, pivot - value.y);
}

fn neighbourhood(at: vec2<i32>, low: vec2<i32>, high: vec2<i32>) -> Range {
    var range = Range(vec4<f32>(1.0e20), vec4<f32>(-1.0e20));
    for (var y = -1; y <= 1; y += 1) {
        for (var x = -1; x <= 1; x += 1) {
            let value = textureLoad(current, clamp(at + vec2<i32>(x, y), low, high), 0);
            let chroma = to_ycocg(value.rgb);
            range.low = min(range.low, vec4<f32>(chroma, value.a));
            range.high = max(range.high, vec4<f32>(chroma, value.a));
        }
    }
    return range;
}

fn clamp_history(stored: vec4<f32>, range: Range) -> vec4<f32> {
    let chroma = clamp(to_ycocg(stored.rgb), range.low.rgb, range.high.rgb);
    return vec4<f32>(from_ycocg(chroma), clamp(stored.a, range.low.a, range.high.a));
}

fn specimen(pixel: vec2<i32>, ndc: vec2<f32>) -> Specimen {
    let surface = motion_surface(pixel, ndc);
    let world = unproject(vec3<f32>(ndc, surface.depth));
    let reach = select(UNREACHED, length(world - temporal.eye.xyz), surface.known);
    return Specimen(world, surface.known, reach);
}

fn encode_reach(held: Specimen) -> f32 {
    if (!held.known) {
        return NO_SURFACE;
    }
    return clamp(0.5 * held.reach * temporal.depth.y, 0.0, ENCODED_CEILING);
}

fn sample_history(texture: texture_2d<f32>, uv: vec2<f32>, extent: vec2<f32>) -> vec4<f32> {
    let position = uv * extent - 0.5;
    let base = vec2<i32>(floor(position));
    let fraction = round(fract(position) * SUBTEXEL) / SUBTEXEL;
    let limit = vec2<i32>(extent) - vec2<i32>(1);
    let x00 = textureLoad(texture, clamp(base, vec2<i32>(0), limit), 0);
    let x10 = textureLoad(texture, clamp(base + vec2<i32>(1, 0), vec2<i32>(0), limit), 0);
    let x01 = textureLoad(texture, clamp(base + vec2<i32>(0, 1), vec2<i32>(0), limit), 0);
    let x11 = textureLoad(texture, clamp(base + vec2<i32>(1, 1), vec2<i32>(0), limit), 0);
    return mix(mix(x00, x10, fraction.x), mix(x01, x11, fraction.x), fraction.y);
}

struct Matched {
    statistics: vec4<f32>,
    valid: bool,
}

fn depth_difference(encoded: f32, world: Specimen) -> f32 {
    if (!world.known) {
        return select(1.0e20, 0.0, encoded >= NO_SURFACE_EDGE);
    }
    if (encoded >= NO_SURFACE_EDGE) {
        return 1.0e20;
    }
    let held = encoded * 2.0 * temporal.depth.z;
    return abs(held - world.reach);
}

fn matched_statistics(uv: vec2<f32>, extent: vec2<f32>, low: vec2<i32>, high: vec2<i32>, world: Specimen, strict: bool) -> Matched {
    let nearest = clamp(vec2<i32>(uv * extent), low, high);
    let statistics = textureLoad(history_statistics, nearest, 0);
    if (!strict) {
        return Matched(statistics, true);
    }
    let base = vec2<i32>(floor(uv * extent - 0.5));
    var score = depth_difference(statistics.y, world);
    for (var y = 0; y <= 1; y += 1) {
        for (var x = 0; x <= 1; x += 1) {
            let at = clamp(base + vec2<i32>(x, y), low, high);
            let candidate = textureLoad(history_statistics, at, 0);
            score = min(score, depth_difference(candidate.y, world));
        }
    }
    let margin = max(DEPTH_MARGIN * pixel_world(world.reach), temporal.quantum.x) + temporal.quantum.y;
    return Matched(statistics, score <= margin);
}

fn reproject(world: vec3<f32>, extent: vec2<f32>) -> Reprojection {
    let clip = temporal.previous * vec4<f32>(world, 1.0);
    let previous = clip.xy / clip.w;
    let local = vec2<f32>(previous.x * 0.5 + 0.5, 0.5 - previous.y * 0.5);
    let uv = (frame.viewport.xy + local * frame.viewport.zw) / extent;
    let reach = frame.viewport.xy + local * frame.viewport.zw;
    let valid = reach.x >= frame.viewport.x - 0.5
        && reach.y >= frame.viewport.y - 0.5
        && reach.x <= frame.viewport.x + frame.viewport.z - 0.5
        && reach.y <= frame.viewport.y + frame.viewport.w - 0.5;
    return Reprojection(uv, valid);
}

fn combine(first: vec4<f32>, count_first: f32, second: vec4<f32>, count_second: f32) -> vec4<f32> {
    if (count_second < 0.5) {
        return first;
    }
    if (count_first < 0.5) {
        return second;
    }
    return (first * count_first + second * count_second) / (count_first + count_second);
}

fn fresh(color: vec4<f32>, world: Specimen) -> TemporalOutput {
    let first = select(vec4<f32>(0.0), color, temporal.stream.x > 0.5);
    let second = select(color, vec4<f32>(0.0), temporal.stream.x > 0.5);
    let counts = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), temporal.stream.x > 0.5);
    return TemporalOutput(
        first,
        second,
        color,
        vec4<f32>(counts.x, encode_reach(world), SETTLE_LIVE, counts.y),
    );
}

fn frozen_static(pixel: vec2<i32>, valid: bool) -> bool {
    if (!valid || temporal.flags.w <= 0.5) {
        return false;
    }
    return textureLoad(history_statistics, pixel, 0).z >= SETTLE_FROZEN;
}

@fragment
fn fs_main(input: VertexOutput) -> TemporalOutput {
    let pixel = vec2<i32>(input.clip.xy);
    let extent = vec2<f32>(textureDimensions(current));
    let origin = vec2<i32>(frame.viewport.xy);
    let last = origin + vec2<i32>(frame.viewport.zw) - vec2<i32>(1);
    let local = (input.clip.xy - frame.viewport.xy) / frame.viewport.zw;
    let ndc = vec2<f32>(local.x * 2.0 - 1.0, 1.0 - local.y * 2.0);
    let colour = textureLoad(current, pixel, 0);
    let world = specimen(pixel, ndc);
    let valid = temporal.settle.x > 0.5;
    if (temporal.flags.x <= 0.5) {
        return fresh(colour, world);
    }
    if (frozen_static(pixel, valid)) {
        let held_first = textureLoad(history_first, pixel, 0);
        let held_second = textureLoad(history_second, pixel, 0);
        let stored = textureLoad(history_statistics, pixel, 0);
        return TemporalOutput(
            held_first,
            held_second,
            combine(held_first, stored.x, held_second, stored.w),
            stored,
        );
    }
    let projection = reproject(world.world, extent);
    if (!projection.valid) {
        return fresh(colour, world);
    }
    let matched = matched_statistics(projection.uv, extent, origin, last, world, temporal.flags.y > 0.5);
    if (!matched.valid) {
        return fresh(colour, world);
    }
    let stored = matched.statistics;
    var held_first = sample_history(history_first, projection.uv, extent);
    var held_second = sample_history(history_second, projection.uv, extent);
    if (temporal.flags.y > 0.5) {
        let range = neighbourhood(pixel, origin, last);
        held_first = clamp_history(held_first, range);
        held_second = clamp_history(held_second, range);
    }
    let first_stream = temporal.stream.x > 0.5;
    let limit = max(temporal.flags.z - 1.0, 1.0);
    let count_first = clamp(stored.x, 0.0, limit) + select(0.0, 1.0, first_stream);
    let count_second = clamp(stored.w, 0.0, limit) + select(0.0, 1.0, !first_stream);
    let mean_first = mix(held_first, colour, select(0.0, 1.0 / count_first, first_stream));
    let mean_second = mix(held_second, colour, select(0.0, 1.0 / count_second, !first_stream));
    let resolved = combine(mean_first, count_first, mean_second, count_second);
    var state = select(stored.z, SETTLE_LIVE, !valid);
    if (valid && temporal.settle.y > 0.5) {
        if (measurable(count_first, count_second)) {
            let error = split_error(
                mean_first,
                mean_second,
                temporal.settle.z,
                temporal.settle.w,
            );
            if (error <= temporal.quantum.w) {
                state = select(SETTLE_CANDIDATE, SETTLE_FROZEN, state >= SETTLE_CANDIDATE);
            } else {
                state = SETTLE_LIVE;
            }
        }
    }
    return TemporalOutput(
        mean_first,
        mean_second,
        resolved,
        vec4<f32>(count_first, encode_reach(world), state, count_second),
    );
}
