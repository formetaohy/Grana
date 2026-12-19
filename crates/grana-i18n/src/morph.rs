use crate::labels;
use crate::messages;

labels! {
    morphology => "Morphology" / "形态学剖面";
    add_profile => "New Profile" / "新增剖面";
    principal => "Principal" / "主轴";
    width_axis => "width" / "宽度";
    section => "Section" / "截面";
    profile_axis => "Axis" / "方向";
    child_objects => "Child Objects" / "子对象";
    locate => "Locate" / "定位";
    no_child => "No child objects along this profile" / "剖面内没有子对象";
    no_contour => "No section contour" / "无截面轮廓";
    no_profile => "No morphology profile" / "无形态学剖面";
    remove_profile => "Remove Profile" / "移除剖面";
    export_csv => "Export CSV" / "导出 CSV";
    export_svg => "Export SVG" / "导出 SVG";
}

messages! {
    profile_offset(unit: &str) => "position ({unit})" / "位置 ({unit})";
    profile_summary(span: f32, unit: &str, peak: f32) => "0 – {span:.2} {unit} · peak {peak:.2} {unit}" / "0 – {span:.2} {unit} · 峰值 {peak:.2} {unit}";
    section_readout(offset: f32, width: f32, unit: &str) => "{offset:.2} {unit} · {width:.2} {unit}" / "{offset:.2} {unit} · {width:.2} {unit}";
    profile_detail(axis: &str, span: f32, unit: &str) => "{axis} · {span:.2} {unit}" / "{axis} · {span:.2} {unit}";
    child_offset(name: &str, id: u32, offset: f32, unit: &str) => "{name} #{id} · {offset:.2} {unit}" / "{name} #{id} · {offset:.2} {unit}";
}
