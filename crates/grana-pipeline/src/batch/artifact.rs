use std::path::Path;

use grana_fault::Fault;

pub(super) const SUMMARY_CSV: &str = "summary.csv";

pub(super) const QUALITY_CSV: &str = "quality.csv";

pub(super) const COMPARISON_CSV: &str = "comparison.csv";

pub(super) const SIGNIFICANCE_CSV: &str = "comparison_significance.csv";

pub(super) const TREND_CSV: &str = "comparison_trend.csv";

pub(super) const FRAMES_CSV: &str = "comparison_frames.csv";

pub(super) const SAMPLES_CSV: &str = "samples.csv";

pub(super) const COMPARISON_SVG: &str = "comparison.svg";

pub(super) const REPORT_PDF: &str = "report.pdf";

pub(super) const REPORT_HTML: &str = "report.html";

pub(super) const SHEET_PNG: &str = "sheet.png";

pub(super) const SHEET_CSV: &str = "sheet.csv";

pub(super) const SIGNIFICANCE_PNG: &str = "significance.png";

pub(super) const PLATE_CSV: &str = "plate.csv";

pub(super) const FIGURE_PDF: &str = "figure.pdf";

pub(super) const FIGURE_PNG: &str = "figure.png";

pub(super) const FIGURE_SVG: &str = "figure.svg";

const CONDITIONAL: [&str; 10] = [
    COMPARISON_SVG,
    REPORT_PDF,
    REPORT_HTML,
    SHEET_PNG,
    SHEET_CSV,
    SIGNIFICANCE_PNG,
    PLATE_CSV,
    FIGURE_PDF,
    FIGURE_PNG,
    FIGURE_SVG,
];

pub(super) fn sweep(output: &Path, produced: &[&str]) -> Result<(), Fault> {
    for file in CONDITIONAL {
        if produced.contains(&file) {
            continue;
        }
        let path = output.join(file);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Fault::Remove {
                    path: path.display().to_string(),
                    detail: error.to_string(),
                });
            }
        }
    }
    Ok(())
}
