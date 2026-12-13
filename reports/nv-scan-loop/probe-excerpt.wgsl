// ============================================================================
// 探针摘录说明（本文件为存档证据，非独立可编译单元；私有概念已仅在注释中提及，
// WGSL 代码本身逐字摘自 target/march-assembled.wgsl，未做任何修改）
//
// 来源：target/march-assembled.wgsl（2178 行，崩溃形态完整拼装 compute shader）。
//       完整备份同目录 march-assembled-backup.wgsl（复制于 target 被清理前）。
// 提取内容：
//   1. uniform 结构定义 LevelField / FrameData 与其绑定（行 129-206）；
//   2. 探针依赖的访问函数 window_count() / level_field()（行 381-396）；
//   3. cs_main 中两个互斥探针分支（行 2101-2162）：
//      - frame.bounds.x == 981u：常量界扫描（对照组形态，存活）；
//      - frame.bounds.x == 982u：运行时 uniform 界的双向扫描（崩溃拓扑最简骨架，
//        该行派发的 dispatch 会导致设备丢失 / TDR）。
// 关键对照：两个分支其余部分逐字节同构（同样的外层 strided 像素循环、同样的
// uniform 数组动态索引 level_field(rank)、同样的累加与写出），唯一差异是扫描
// 循环的循环界——981 用编译期常量 4u，982 用运行时 uniform 值 count / ideal。
// 外部证据：外层 marching 循环本身每射线有 48 次迭代硬上限（frame.bounds.y，
// 实测运行值 48），探针 982 仍然崩溃，说明死循环在扫描循环自身而非外层。
// ============================================================================

const LEVEL_LIMIT: u32 = 8u;

const PACK: u32 = 4u;

const CHANNEL_LIMIT: u32 = 16u;

const PACK_LIMIT: u32 = CHANNEL_LIMIT;

struct LevelField {
    scale: vec4<f32>,
    shift: vec4<f32>,
    grid: vec4<u32>,
    dims: vec4<f32>,
    span: vec4<u32>,
}

struct FrameData {
    view_projection: mat4x4<f32>,
    inv_view_projection: mat4x4<f32>,
    eye: vec4<f32>,
    light: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    region_center: vec4<f32>,
    region_axis: array<vec4<f32>, 3>,
    atlas: vec4<u32>,
    shading: vec4<f32>,
    march: vec4<f32>,
    viewport: vec4<f32>,
    jitter: vec4<f32>,
    planes: array<vec4<f32>, 6>,
    light_view: mat4x4<f32>,
    light_inverse: mat4x4<f32>,
    light_reach: vec4<f32>,
    oit: vec4<u32>,
    clip: vec4<f32>,
    tag: vec4<u32>,
    dims: vec4<f32>,
    origin: vec4<f32>,
    axes: array<vec4<f32>, 3>,
    inverses: array<vec4<f32>, 3>,
    projection: vec4<f32>,
    lens: vec4<f32>,
    sampling: vec4<f32>,
    slice: vec4<f32>,
    slice_view: vec4<f32>,
    occupancy: vec4<f32>,
    bounds: vec4<u32>,
    packs: vec4<u32>,
    levels: array<LevelField, LEVEL_LIMIT>,
    window: vec4<u32>,
    lane: vec4<u32>,
    settle: vec4<f32>,
    flags: vec4<f32>,
    pack_channels: array<vec4<u32>, PACK_LIMIT>,
}

@group(0) @binding(0) var<uniform> frame: FrameData;

fn window_count() -> u32 {
    return frame.window.x;
}

fn level_field(rank: u32) -> LevelField {
    return frame.levels[rank];
}

// ----------------------------------------------------------------------------
// cs_main 探针分支逐字摘录（行 2101-2162）。函数体内引用的其他例程
// （wavefront_pixel、resolve、level_measure、lane_state、store_lanes 等）
// 属于完整拼装 shader 的其余部分，见 march-assembled-backup.wgsl；
// 它们与误编译触发无关，两个探针分支在这部分完全一致。
// ----------------------------------------------------------------------------

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let stride = groups.x * MARCH_TILE;
    if (frame.bounds.x == 981u) {
        for (var serial = id.x; serial < control.count; serial = serial + stride) {
            let slot = wavefront_slot(serial);
            let pixel = wavefront_pixel(slot);
            reset_lanes();
            let ndc = jittered(pixel, base_ndc(pixel));
            let resolution = resolve(pixel, ndc, frame.lens);
            let ray = voxel_ray(resolution.origin, resolution.direction);
            let entry = voxel_at(ray, resolution.start);
            let measure = level_measure(entry, resolution.direction);
            let count = window_count();
            let ideal = min(u32(floor(measure)), count - 1u);
            var touched = 0u;
            for (var order = 0u; order < 4u; order += 1u) {
                let rank = min(ideal + order, count - 1u);
                let probe_field = level_field(rank);
                touched = touched + probe_field.grid.w;
            }
            for (var order = 0u; order < 4u; order += 1u) {
                let rank = min(select(0u, ideal - order, ideal >= order), count - 1u);
                let probe_field = level_field(rank);
                touched = touched + probe_field.grid.w;
            }
            lane_state[0] = vec4<f32>(f32(touched) + measure * 0.0);
            store_lanes(pixel);
            textureStore(volume_write, pixel, vec4<f32>(0.5, 0.0, 0.0, 0.0));
        }
        return;
    }
    if (frame.bounds.x == 982u) {
        for (var serial = id.x; serial < control.count; serial = serial + stride) {
            let slot = wavefront_slot(serial);
            let pixel = wavefront_pixel(slot);
            reset_lanes();
            let ndc = jittered(pixel, base_ndc(pixel));
            let resolution = resolve(pixel, ndc, frame.lens);
            let ray = voxel_ray(resolution.origin, resolution.direction);
            let entry = voxel_at(ray, resolution.start);
            let measure = level_measure(entry, resolution.direction);
            let count = window_count();
            let ideal = min(u32(floor(measure)), count - 1u);
            var touched = 0u;
            for (var rank = ideal; rank < count; rank += 1u) {
                let probe_field = level_field(rank);
                touched = touched + probe_field.grid.w;
            }
            for (var rank = ideal; rank > 0u; rank -= 1u) {
                let probe_field = level_field(rank - 1u);
                touched = touched + probe_field.grid.w;
            }
            lane_state[0] = vec4<f32>(f32(touched) + measure * 0.0);
            store_lanes(pixel);
            textureStore(volume_write, pixel, vec4<f32>(0.5, 0.0, 0.0, 0.0));
        }
        return;
    }
}
