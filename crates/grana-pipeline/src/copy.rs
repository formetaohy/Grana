pub(crate) fn kymograph_span(span: f32, unit: &str, frames: usize) -> String {
    format!("0 – {span:.2} {unit} · {frames} frames")
}

pub(crate) fn kymograph_range(low: f32, high: f32) -> String {
    format!("{low:.2} – {high:.2}")
}

pub(crate) fn kymograph_axis() -> &'static str {
    "frame"
}

pub(crate) fn profile_offset(unit: &str) -> String {
    format!("distance ({unit})")
}

pub(crate) fn empty_kymograph() -> &'static str {
    "No kymograph sampled"
}

pub(crate) fn profile_axis() -> &'static str {
    "intensity"
}

pub(crate) fn profile_span(span: f32, unit: &str, spacing: f32) -> String {
    format!("0 – {span:.2} {unit} · Δ{spacing:.3} {unit}")
}

pub(crate) fn empty_profile() -> &'static str {
    "No profile sampled"
}

pub(crate) fn distance_axis(unit: &str) -> String {
    format!("distance to boundary ({unit})")
}

pub(crate) fn empty() -> &'static str {
    "No distance profile"
}

pub(crate) fn intensity_axis() -> &'static str {
    "intensity"
}

pub(crate) fn section() -> &'static str {
    "Distance Profile"
}

pub(crate) fn summary(
    bin_width: f32,
    unit: &str,
    inside: usize,
    outside: usize,
    voxels: u64,
) -> String {
    format!(
        "Δ{bin_width:.2} {unit} · inside {inside} bins · outside {outside} bins · {voxels} voxels"
    )
}

pub(crate) fn cancelled() -> &'static str {
    "Cancelled"
}

pub(crate) fn complete() -> &'static str {
    "Complete"
}

pub(crate) fn failed() -> &'static str {
    "Failed"
}

pub(crate) fn queued() -> &'static str {
    "Queued"
}

pub(crate) fn resumed() -> &'static str {
    "Resumed"
}

pub(crate) fn units_apart(first: &str, second: &str, unit: &str) -> String {
    format!(
        "{first} and {second} report {unit} differently, so the columns they share stay out of the comparison"
    )
}

pub(crate) fn missing_view() -> &'static str {
    "Named view missing"
}

pub(crate) fn no_comparison() -> &'static str {
    "No comparison data"
}

pub(crate) fn unavailable_chart() -> &'static str {
    "Chart unavailable"
}

pub(crate) fn joint_histogram() -> &'static str {
    "Joint Histogram"
}

pub(crate) fn sholl() -> &'static str {
    "Sholl"
}

pub(crate) fn sholl_intersections() -> &'static str {
    "intersections"
}

pub(crate) fn sholl_radius(unit: &str) -> String {
    format!("radius ({unit})")
}
