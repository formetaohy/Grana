pub fn set() -> &'static str {
    "Set"
}

pub fn plugin() -> &'static str {
    "Plugin"
}

pub fn view() -> &'static str {
    "View"
}

pub fn table() -> &'static str {
    "Table"
}

pub fn histogram() -> &'static str {
    "Histogram"
}

pub fn scatter() -> &'static str {
    "Scatter"
}

pub fn distribution() -> &'static str {
    "Distribution"
}

pub fn trend() -> &'static str {
    "Trend"
}

pub fn ripley() -> &'static str {
    "Ripley"
}

pub fn ripley_title() -> &'static str {
    "Ripley L"
}

pub fn ripley_curve() -> &'static str {
    "L(r) − r"
}

pub fn ripley_outside() -> &'static str {
    "outside"
}

pub fn nearest() -> &'static str {
    "Nearest"
}

pub fn nearest_title() -> &'static str {
    "Nearest neighbour"
}

pub fn nearest_curve() -> &'static str {
    "G(r)"
}

pub fn nearest_expected() -> &'static str {
    "CSR"
}

pub fn enrichment() -> &'static str {
    "Enrichment"
}

pub fn enrichment_title() -> &'static str {
    "COZI enrichment"
}

pub fn class_source() -> &'static str {
    "Class"
}

pub fn y_index_class() -> &'static str {
    "Y: index class"
}

pub fn x_neighbour_class() -> &'static str {
    "X: neighbour class"
}

pub fn no_classes() -> &'static str {
    "No classes"
}

pub fn target() -> &'static str {
    "Target"
}

pub fn no_spatial() -> &'static str {
    "No spatial frames"
}

pub fn box_plot() -> &'static str {
    "Box"
}

pub fn violin_plot() -> &'static str {
    "Violin"
}

pub fn value() -> &'static str {
    "Value"
}

pub fn style() -> &'static str {
    "Style"
}

pub fn x_axis() -> &'static str {
    "X"
}

pub fn y_axis() -> &'static str {
    "Y"
}

pub fn add_filter() -> &'static str {
    "Add filter"
}

pub fn remove_filter() -> &'static str {
    "Remove filter"
}

pub fn choose_columns() -> &'static str {
    "Choose columns"
}

pub fn show_all_columns() -> &'static str {
    "Show All Columns"
}

pub fn add_formula() -> &'static str {
    "Add Formula"
}

pub fn formula_title() -> &'static str {
    "Formula Columns"
}

pub fn remove_formula() -> &'static str {
    "Remove formula"
}

pub fn formula_name() -> &'static str {
    "Name"
}

pub fn formula_key() -> &'static str {
    "Column key"
}

pub fn formula_expression() -> &'static str {
    "Expression"
}

pub fn formula_columns() -> &'static str {
    "Available columns"
}

pub fn formula_none() -> &'static str {
    "No formula columns yet"
}

pub fn hide_filtered_rows() -> &'static str {
    "Hide Filtered"
}

pub fn extract_filtered() -> &'static str {
    "Extract Filtered"
}

pub fn delete_excluded() -> &'static str {
    "Delete Excluded"
}

pub fn filter() -> &'static str {
    "Filter"
}

pub fn clear_gate() -> &'static str {
    "Clear Gate"
}

pub fn no_measurements() -> &'static str {
    "No Measurements"
}

pub fn no_set_selected() -> &'static str {
    "No Object Set Selected"
}

pub fn measuring() -> &'static str {
    "Measuring…"
}

pub fn no_detection() -> &'static str {
    "No Detection"
}

pub fn no_rows() -> &'static str {
    "No Rows"
}

pub fn no_visible_columns() -> &'static str {
    "No Visible Columns"
}

pub fn no_objects() -> &'static str {
    "No objects"
}

pub fn no_frames_trend() -> &'static str {
    "No frames"
}

pub fn no_groups_compare() -> &'static str {
    "No groups to compare"
}

pub fn no_gated_samples() -> &'static str {
    "no gated samples"
}

pub fn no_samples() -> &'static str {
    "no samples"
}

pub fn ungated() -> &'static str {
    "Ungated"
}

pub fn y_objects() -> &'static str {
    "Y: Objects"
}

pub fn x_groups() -> &'static str {
    "X: Groups"
}

pub fn x_frame() -> &'static str {
    "X: Frame"
}

pub fn y_nearest() -> &'static str {
    "Y: G(r)"
}

pub fn x_conditions() -> &'static str {
    "X: Conditions"
}

pub fn x_frames() -> &'static str {
    "X: Frames"
}

pub fn aggregate_mean() -> &'static str {
    "Mean"
}

pub fn aggregate_sum() -> &'static str {
    "Sum"
}

pub fn aggregate_minimum() -> &'static str {
    "Min"
}

pub fn aggregate_maximum() -> &'static str {
    "Max"
}

pub fn aggregate_deviation() -> &'static str {
    "SD (σ)"
}

pub fn aggregate_median() -> &'static str {
    "Median"
}

pub fn all_objects() -> &'static str {
    "All objects"
}

pub fn all_tracks() -> &'static str {
    "All tracks"
}

pub fn all_molecules() -> &'static str {
    "All molecules"
}

pub fn unit_objects() -> &'static str {
    "object·frames"
}

pub fn unit_tracks() -> &'static str {
    "track·frames"
}

pub fn unit_molecules() -> &'static str {
    "molecule·frames"
}

pub fn x_radius(unit: &str) -> String {
    format!("X: r ({unit})")
}

pub fn y_ripley(unit: &str) -> String {
    format!("Y: L − r ({unit})")
}

pub fn rows(shown: usize, total: usize) -> String {
    format!("{shown}/{total}")
}

pub fn rows_roi(shown: usize, total: usize) -> String {
    format!("{shown}/{total} · ROI")
}

pub fn objects(total: u64) -> String {
    format!("{total} objects")
}

pub fn gated_objects(gated: u64, total: u64) -> String {
    format!("{gated}/{total} objects")
}

pub fn groups(count: usize) -> String {
    format!("{count} groups")
}

pub fn values_over_frames(count: u64, frames: u32) -> String {
    format!("{count} · {frames}f")
}

pub fn gated_values_over_frames(gated: u64, total: u64, frames: u32) -> String {
    format!("{gated}/{total} · {frames}f")
}

pub fn gated_count(gated: u64, total: u64) -> String {
    format!("{gated}/{total}")
}

pub fn frame(number: u32) -> String {
    format!("Frame {number}")
}

pub fn median(value: &str, unit: &str) -> String {
    format!("Median {value} {unit}")
}

pub fn mean(value: &str, unit: &str) -> String {
    format!("Mean {value} {unit}")
}

pub fn bin_readout(low: &str, high: &str, unit: &str, gated: u64, total: u64) -> String {
    format!("{low} – {high} {unit} · {gated}/{total}")
}

pub fn located_frame(frame: u32) -> String {
    format!(" · F{frame}")
}

pub fn located_object(frame: u32, object: usize) -> String {
    format!(" · F{frame} · #{object}")
}

pub fn located_track(track: usize) -> String {
    format!(" · T{track}")
}

pub fn histogram_title(column: &str) -> String {
    format!("Histogram of {column}")
}

pub fn scatter_title(vertical: &str, horizontal: &str) -> String {
    format!("{vertical} against {horizontal}")
}

pub fn distribution_title(column: &str) -> String {
    format!("Distribution of {column}")
}

pub fn trend_title(column: &str) -> String {
    format!("Trend of {column}")
}

pub fn trend_caption(unit: &str, count: u64, frames: u32) -> String {
    format!("{count} {unit} · {frames}f")
}

pub fn gated_trend_caption(unit: &str, gated: u64, total: u64, frames: u32) -> String {
    format!("{gated}/{total} {unit} · {frames}f")
}

pub fn ripley_summary(frames: u32, objects: u64) -> String {
    format!("{frames}f · {objects} objects")
}

pub fn paired_summary(frames: u32, objects: u64, partners: u64, target: &str) -> String {
    format!("{frames}f · {objects} vs {partners} {target}")
}

pub fn nearest_readout(
    radius: &str,
    value: &str,
    low: &str,
    high: &str,
    expected: &str,
    frames: u64,
) -> String {
    format!("r {radius} · G {value} · CI {low}–{high} · CSR {expected} · {frames}f")
}

pub fn enrichment_summary(classes: usize, radius: &str, permutations: u32) -> String {
    format!("{classes} classes · r {radius} · {permutations} permutations")
}

pub fn enrichment_significant(significant: usize) -> String {
    format!("{significant} significant pairs")
}

pub fn enrichment_readout(
    index: u32,
    neighbour: u32,
    observed: &str,
    z: &str,
    q: &str,
    ccr: &str,
) -> String {
    format!("class {index} → {neighbour} · S {observed} · z {z} · q {q} · CCR {ccr}")
}

pub fn ripley_single(single: u32) -> String {
    format!("{single} single-object frames")
}

pub fn ripley_envelope(simulations: u32) -> String {
    format!("CSR 95% · {simulations}")
}

pub fn ripley_test(p: &str, beyond: u32) -> String {
    format!("p {p} · {beyond}")
}

pub fn radial_readout(radius: &str, value: &str, low: &str, high: &str, frames: u64) -> String {
    format!("r {radius} · L − r {value} · CI {low}–{high} · {frames}f")
}

pub fn comparison_title(metric: &str) -> String {
    format!("Comparison of {metric}")
}

pub fn comparison_summary(count: usize) -> String {
    format!("{count} categories")
}

pub fn comparison_frames_summary(count: usize, frames: u32) -> String {
    format!("{count} series · {frames}f · 95% CI")
}

pub fn trend_interaction(faster: &str, slower: &str, q: &str) -> String {
    format!("{faster} > {slower} · q {q}")
}

pub fn trend_interaction_none(q: &str) -> String {
    format!("min q {q}")
}

pub fn formula_error(detail: &str) -> String {
    format!("Formula error: {detail}")
}

pub fn formula_example(key: &str) -> String {
    format!("e.g. {key} / area_um2")
}

pub fn no_relations_title() -> &'static str {
    "No Relations"
}

pub fn object_set() -> &'static str {
    "Object Set"
}

pub fn metric() -> &'static str {
    "Metric"
}

pub fn pair_matrix() -> &'static str {
    "Pair Matrix"
}

pub fn no_pair_filtered() -> &'static str {
    "No matching pairs"
}

pub fn no_pairs_frame() -> &'static str {
    "No pairs"
}

pub fn pairs() -> &'static str {
    "Pairs"
}

pub fn no_pairs_list() -> &'static str {
    "No pairs"
}

pub fn source_target() -> &'static str {
    "src / tgt"
}

pub fn contact() -> &'static str {
    "Contact"
}

pub fn distance() -> &'static str {
    "Distance"
}

pub fn overlap() -> &'static str {
    "Overlap"
}

pub fn centre() -> &'static str {
    "Centre"
}

pub fn measuring_frame(done: usize, total: usize) -> String {
    format!("{done}/{total} frames")
}

pub fn frame_not_measured(done: usize, total: usize, frame: u32) -> String {
    format!("{done}/{total}f · F{frame}")
}

pub fn matrix_scope(sources: usize, targets: usize) -> String {
    format!("{sources} × {targets}")
}

pub fn strongest(shown: usize, total: usize) -> String {
    format!("{shown}/{total}")
}

pub fn pair_count(count: usize) -> String {
    format!("{count}")
}

pub fn uniform_strength(low: &str) -> String {
    low.to_string()
}

pub fn near_far(low: &str, high: &str) -> String {
    format!("{low} – {high}")
}

pub fn low_high(low: &str, high: &str) -> String {
    format!("{low} – {high}")
}

pub fn column(label: &str) -> String {
    label.to_string()
}

pub fn distribution_group(label: &str) -> String {
    label.to_string()
}
