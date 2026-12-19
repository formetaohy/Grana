use crate::labels;
use crate::messages;

labels! {
    section => "Distance Profile" / "距离强度剖面";
    compute => "Compute Profile" / "计算距离剖面";
    recompute => "Recompute" / "重新计算";
    cancel => "Cancel Profile" / "取消剖面";
    clear => "Clear Profile" / "清除剖面";
    export_csv => "Export CSV" / "导出 CSV";
    export_svg => "Export SVG" / "导出 SVG";
    intensity_axis => "intensity" / "强度";
    empty => "No distance profile" / "未计算距离剖面";
}

messages! {
    distance_axis(unit: &str) => "distance to boundary ({unit})" / "距边界距离 ({unit})";
    summary(bin_width: f32, unit: &str, inside: usize, outside: usize, voxels: u64) => "Δ{bin_width:.2} {unit} · inside {inside} bins · outside {outside} bins · {voxels} voxels" / "Δ{bin_width:.2} {unit} · 内部 {inside} 箱 · 外部 {outside} 箱 · {voxels} 体素";
}
