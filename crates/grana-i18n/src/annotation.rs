use crate::labels;
use crate::messages;

labels! {
    measure => "Measure" / "测量";
    text_label => "Text" / "文本";
    point_tool => "Point" / "点";
    distance_tool => "Distance" / "距离";
    angle_tool => "Angle" / "角度";
    polyline_tool => "Polyline" / "折线";
    contour_tool => "Contour" / "轮廓";
    text_tool => "Text" / "文本";
    path_length => "Length" / "长度";
    perimeter => "Perimeter" / "周长";
    area => "Area" / "面积";
    vertices => "Vertices" / "顶点";
    region_tool => "Region" / "区域";
    brush_tool => "Brush" / "画笔";
    erase_tool => "Erase" / "橡皮擦";
    wand_tool => "Wand" / "魔棒";
    annotation_text => "Annotation Text" / "注记文本";
    annotations => "Annotations" / "标注";
    nothing_measured => "No annotations" / "暂无标注";
    remove_all => "Remove All" / "全部移除";
    hide => "Hide" / "隐藏";
    show => "Show" / "显示";
    single_frame_scope => "1f" / "单帧";
    every_frame_scope => "all" / "全部帧";
    on_every_frame => "Every frame" / "在所有帧显示";
    intensity_profile => "Intensity Profile" / "强度剖面";
    profile_axis => "intensity" / "强度";
    empty_profile => "No profile sampled" / "未采样剖面";
    resample => "Resample" / "重新采样";
    sample_profile => "Sample Profile" / "采样剖面";
    measurement_point => "Measurement Point" / "测量点";
    sample_point => "Sample" / "采样";
    not_sampled => "Not sampled" / "未采样";
    stale_sample => "Outdated" / "已过期";
    outside_dataset => "Outside the dataset" / "在数据集外";
    point_mean => "mean" / "均值";
    point_minimum => "min" / "最小";
    point_maximum => "max" / "最大";
    point_deviation => "SD" / "标准差";
    region_of_interest => "Region of Interest" / "感兴趣区域";
    restrict_region => "Restrict to region" / "限制在区域内";
    whole_volume => "whole volume" / "整个体数据";
    paint_mask => "Paint Mask" / "绘制掩膜";
    tolerance => "Tolerance" / "容差";
    radius => "Radius" / "半径";
    open_remote => "Open Remote OME-Zarr" / "打开远程 OME-Zarr";
}

messages! {
    profile_offset(unit: &str) => "distance ({unit})" / "距离 ({unit})";
    placed(count: usize) => "{count}" / "{count}";
    point_detail(scope: &str) => "{scope}" / "{scope}";
    distance_detail(length: &str, scope: &str) => "{length} · {scope}" / "{length} · {scope}";
    contour_detail(perimeter: &str, area: &str, scope: &str) => "{perimeter} · {area} · {scope}" / "{perimeter} · {area} · {scope}";
    draft_vertices(count: usize) => "{count} pts" / "{count} 点";
    draft_path(count: usize, length: &str) => "{count} pts · {length}" / "{count} 点 · {length}";
    draft_contour(count: usize, perimeter: &str, area: &str) => "{count} pts · P {perimeter} · A {area}" / "{count} 点 · 周长 {perimeter} · 面积 {area}";
    point_sample_detail(scope: &str, mean: &str) => "{scope} · {mean}" / "{scope} · {mean}";
    text_detail(scope: &str) => "{scope} · label" / "{scope} · 文本";
    reach_voxels(radius: f32) => "{radius:.0} vx" / "{radius:.0} 体素";
    frame_scope(frame: u32, total: u32) => "F{frame}/{total}" / "F{frame}/{total}";
    profile_detail(samples: usize, channels: usize) => "{samples} · {channels}C" / "{samples} · {channels}C";
    profile_span(span: f32, unit: &str, spacing: f32) => "0 – {span:.2} {unit} · Δ{spacing:.3} {unit}" / "0 – {span:.2} {unit} · Δ{spacing:.3} {unit}";
    recording(frame: u32, frames: u32) => "REC · {frame}/{frames}" / "REC · {frame}/{frames}";
}
