pub(crate) fn width_axis() -> &'static str {
    "width"
}

pub(crate) fn profile_offset(unit: &str) -> String {
    format!("position ({unit})")
}

pub(crate) fn profile_summary(span: f32, unit: &str, peak: f32) -> String {
    format!("0 – {span:.2} {unit} · peak {peak:.2} {unit}")
}
