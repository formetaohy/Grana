pub fn share_tag() -> &'static str {
    "share report"
}

pub fn reproduce_title() -> &'static str {
    "How the analysis reproduces"
}

pub fn reproduce_note() -> &'static str {
    "protocol.toml replays these steps over the dataset in this package."
}

pub fn holds_title() -> &'static str {
    "What this package holds"
}

pub fn recorded_view_alt() -> &'static str {
    "the recorded view"
}

pub fn no_view() -> &'static str {
    "no recorded view"
}

pub fn measurement() -> &'static str {
    "measurement"
}

pub fn unit() -> &'static str {
    "unit"
}

pub fn support_label() -> &'static str {
    "n"
}

pub fn object_one() -> &'static str {
    "object"
}

pub fn object_many() -> &'static str {
    "objects"
}

pub fn track_one() -> &'static str {
    "track"
}

pub fn track_many() -> &'static str {
    "tracks"
}

pub fn dimensions() -> &'static str {
    "dimensions"
}

pub fn voxel_size() -> &'static str {
    "voxel size"
}

pub fn field_of_view() -> &'static str {
    "field of view"
}

pub fn time() -> &'static str {
    "time"
}

pub fn channels() -> &'static str {
    "channels"
}

pub fn object_sets_label() -> &'static str {
    "object sets"
}

pub fn stored_levels() -> &'static str {
    "stored levels"
}

pub fn series() -> &'static str {
    "series"
}

pub fn calibration() -> &'static str {
    "calibration"
}

pub fn calibration_project() -> &'static str {
    "the project overrides the voxel size the file records"
}

pub fn calibration_inferred() -> &'static str {
    "inferred from the plane positions"
}

pub fn calibration_assumed() -> &'static str {
    "assumed to equal the lateral spacing"
}

pub fn calibration_declared() -> &'static str {
    "declared for uncalibrated data"
}

pub fn calibration_uncalibrated() -> &'static str {
    "not recorded; measurements stay in voxel units"
}

pub fn source_fingerprint() -> &'static str {
    "source fingerprint"
}

pub fn batch_tag() -> &'static str {
    "batch report"
}

pub fn batch_datasets_title() -> &'static str {
    "Datasets"
}

pub fn batch_comparison_title() -> &'static str {
    "Group comparison"
}

pub fn batch_significance_title() -> &'static str {
    "Significance"
}

pub fn batch_artifacts_title() -> &'static str {
    "What this run holds"
}

pub fn batch_dataset_name() -> &'static str {
    "Dataset"
}

pub fn batch_group_name() -> &'static str {
    "Group"
}

pub fn batch_scene_name() -> &'static str {
    "Scene"
}

pub fn batch_status_name() -> &'static str {
    "Status"
}

pub fn batch_objects_name() -> &'static str {
    "Objects"
}

pub fn batch_detail_name() -> &'static str {
    "Detail"
}

pub fn batch_calibration_name() -> &'static str {
    "Calibration"
}

pub fn batch_comparison_name() -> &'static str {
    "Comparison"
}

pub fn batch_images_name() -> &'static str {
    "Images"
}

pub fn batch_measurement_name() -> &'static str {
    "Measurement"
}

pub fn batch_set_name() -> &'static str {
    "Object set"
}

pub fn batch_frame_name() -> &'static str {
    "Frame"
}

pub fn batch_rank_p() -> &'static str {
    "Rank p"
}

pub fn batch_rank_q() -> &'static str {
    "Rank q"
}

pub fn batch_welch_p() -> &'static str {
    "p"
}

pub fn batch_welch_q() -> &'static str {
    "q"
}

pub fn batch_effect() -> &'static str {
    "g"
}

pub fn batch_interval() -> &'static str {
    "95% CI"
}

pub fn batch_mark() -> &'static str {
    "Mark"
}

pub fn batch_slope_a() -> &'static str {
    "Slope A"
}

pub fn batch_slope_b() -> &'static str {
    "Slope B"
}

pub fn batch_trend_title() -> &'static str {
    "Trend interactions"
}

pub fn batch_frame_tests_title() -> &'static str {
    "Frame-wise tests"
}

pub fn batch_no_snapshot() -> &'static str {
    "no recorded view"
}

pub fn batch_build() -> &'static str {
    "Build"
}

pub fn batch_groups() -> &'static str {
    "Groups"
}

pub fn batch_captured() -> &'static str {
    "Captured"
}

pub fn batch_protocol_digest() -> &'static str {
    "Protocol digest"
}

pub fn batch_batch_title() -> &'static str {
    "Batch report"
}

pub fn batch_figure_title() -> &'static str {
    "Figure plate"
}

pub fn footer(version: &str, created: &str) -> String {
    format!(
        "Grana {version} wrote this report on {created}. The recorded analysis opens in Grana from analysis.grana; every table is a plain CSV file beside it."
    )
}

pub fn every_object(file: &str) -> String {
    format!("every object, frame by frame: {file}")
}

pub fn statistics_of(name: &str) -> String {
    format!("Statistics of {name}")
}

pub fn statistics_note(name: &str) -> String {
    format!("statistics over every frame of {name}")
}

pub fn support(present: usize, rows: usize) -> String {
    format!("{present} of {rows}")
}

pub fn dimensions_value(x: &str, y: &str, z: &str) -> String {
    format!("{x} × {y} × {z} voxels")
}

pub fn spacing_value(x: &str, y: &str, z: &str, unit: &str) -> String {
    format!("{x} × {y} × {z} {unit}")
}

pub fn frames_value(frames: u32, interval: &str) -> String {
    format!("{frames} frames · {interval} s apart")
}

pub fn one_frame() -> String {
    "one frame".to_string()
}

pub fn object_sets_value(sets: usize, objects: &str) -> String {
    format!("{sets} · {objects} objects")
}

pub fn ratio_value(part: usize, whole: usize) -> String {
    format!("{part} of {whole}")
}

pub fn file_dataset(data: &str) -> String {
    format!("{data} — the dataset this analysis reads")
}

pub fn file_imports(file: &str) -> String {
    format!("{file} — the external files this analysis reads")
}

pub fn file_project(file: &str) -> String {
    format!("{file} — the recorded analysis, opens in Grana")
}

pub fn file_report(file: &str) -> String {
    format!("{file} — this report")
}

pub fn file_manifest(file: &str) -> String {
    format!("{file} — the manifest of this package")
}

pub fn file_thumbnail(file: &str) -> String {
    format!("{file} — the recorded view of this report")
}

pub fn file_protocol(file: &str) -> String {
    format!("{file} — the steps that reproduce the analysis")
}

pub fn file_objects(file: &str, label: &str) -> String {
    format!("{file} — every object of {label} at every frame")
}

pub fn crate_description() -> String {
    "A share package that records an analysis".to_string()
}

pub fn crate_project() -> String {
    "the recorded analysis".to_string()
}

pub fn crate_protocol() -> String {
    "the protocol that reproduces the analysis".to_string()
}

pub fn crate_dataset() -> String {
    "the dataset this analysis reads".to_string()
}

pub fn crate_imports() -> String {
    "the external files this analysis reads".to_string()
}

pub fn crate_objects(label: &str) -> String {
    format!("the objects of {label} at every frame")
}

pub fn crate_action(name: &str, label: &str) -> String {
    format!("{name} of {label}")
}

pub fn crate_action_description(name: &str, version: u32, objects: usize) -> String {
    format!("{name} v{version} over {objects} objects")
}

pub fn crate_report() -> String {
    "a self contained report that reads in a browser".to_string()
}

pub fn crate_thumbnail() -> String {
    "the recorded view of this report".to_string()
}

pub fn batch_footer(version: &str, created: &str) -> String {
    format!(
        "Grana {version} wrote this batch report on {created}. protocol.toml and run.toml beside it reproduce and record every dataset of the run, and every CSV table reads beside this report."
    )
}

pub fn batch_reproduce_note() -> String {
    "protocol.toml replays these steps over every dataset in this run.".to_string()
}

pub fn batch_no_comparison() -> String {
    "the run holds no comparable measurements".to_string()
}

pub fn batch_no_tests() -> String {
    "no group pair reached a statistical test".to_string()
}

pub fn batch_no_trends() -> String {
    "no trend interaction reached a statistical test".to_string()
}

pub fn batch_significant(significant: usize, tests: usize) -> String {
    format!("{significant} of {tests} tests significant at q < 0.05")
}

pub fn batch_test_note() -> String {
    "p-values compare groups with clustered Welch tests; q-values are Benjamini-Hochberg adjusted across every pairwise comparison of a measurement. Rank tests compare dataset means with Mann-Whitney U.".to_string()
}

pub fn batch_trend_note() -> String {
    "Trend interactions compare the frame slopes of each dataset between groups.".to_string()
}

pub fn batch_snapshot_alt(name: &str) -> String {
    format!("the recorded view of {name}")
}

pub fn batch_summary(datasets: usize, groups: usize) -> String {
    format!("{datasets} datasets · {groups} groups")
}

pub fn batch_objects(count: usize) -> String {
    format!("{count} objects")
}

pub fn batch_plate_title() -> &'static str {
    "Plate"
}

pub fn batch_plate_overview_alt(name: &str) -> String {
    format!("the plate overview of {name}")
}

pub fn batch_plate_no_overview() -> &'static str {
    "no plate overview"
}

pub fn batch_plate_layout() -> &'static str {
    "Layout"
}

pub fn batch_plate_filter() -> &'static str {
    "Selection"
}

pub fn batch_plate_fields() -> &'static str {
    "Fields"
}

pub fn batch_plate_table() -> &'static str {
    "Plate table"
}

pub fn batch_plate_pages() -> &'static str {
    "pages"
}

pub fn batch_plate_previous() -> &'static str {
    "Previous"
}

pub fn batch_plate_next() -> &'static str {
    "Next"
}

pub fn batch_plate_all_fields() -> &'static str {
    "all wells and fields"
}

pub fn batch_plate_csv_title() -> String {
    "plate.csv".to_string()
}

pub fn batch_plate_page_title(plate: &str, layout: &str) -> String {
    format!("Plate summary · {plate} · {layout}")
}

pub fn batch_plate_scope(wells: &str, field: Option<usize>) -> String {
    let mut parts = Vec::new();
    if !wells.is_empty() {
        parts.push(format!("wells {wells}"));
    }
    if let Some(field) = field {
        parts.push(format!("field {}", field + 1));
    }
    match parts.is_empty() {
        true => batch_plate_all_fields().to_string(),
        false => parts.join(", "),
    }
}
