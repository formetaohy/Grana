use std::path::{Path, PathBuf};

use crate::command::EvaluateArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: EvaluateArgs) -> Result<String, Error> {
    if !(arguments.iou.is_finite() && (0.0..=1.0).contains(&arguments.iou)) {
        return Err(Error::invalid_hint(
            "--iou must be a finite number between 0 and 1",
            "pass a threshold such as --iou 0.5",
        ));
    }
    let prediction = PathBuf::from(&arguments.prediction);
    let truth = PathBuf::from(&arguments.truth);
    for path in [&prediction, &truth] {
        if !path.exists() {
            return Err(Error::hinted(
                format!("{} does not exist", path.display()),
                "pass an existing mask file, mask folder, OME-Zarr label store or CTC folder",
            )
            .coded(Code::Input));
        }
    }
    if has_ctc_tracks(&prediction) && truth.is_dir() {
        return ctc(&prediction, &truth, &arguments);
    }
    if truth.join("SEG").is_dir()
        || truth
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("SEG") && truth.is_dir())
        || truth.join("TRA").is_dir()
    {
        return seg(&prediction, &truth, &arguments);
    }
    masks(&prediction, &truth, arguments.label.as_deref(), &arguments)
}

fn has_ctc_tracks(path: &Path) -> bool {
    path.is_dir()
        && (path.join("res_track.txt").is_file()
            || path.join("man_track.txt").is_file()
            || path.join("TRA").is_dir())
}

fn input(error: grana_evaluate::Error) -> Error {
    Error::failed(error.to_string())
        .coded(Code::Input)
        .with_hint(Some(
            "pass png, bmp, tif, mask folders, OME-Zarr labels or a CTC result and truth folder",
        ))
}

fn write_failed(error: std::io::Error, path: &Path) -> Error {
    Error::hinted(
        format!("failed to write {}: {error}", path.display()),
        "choose a writable csv output path",
    )
    .coded(Code::Output)
}

fn seg(prediction: &Path, truth: &Path, arguments: &EvaluateArgs) -> Result<String, Error> {
    let evaluation =
        grana_evaluate::evaluate_seg_only(prediction, truth, arguments.label.as_deref())
            .map_err(input)?;
    let mut output = format!("evaluate seg {}\n", truth.display());
    output.push_str(&format!("  annotations {}\n", evaluation.annotations));
    output.push_str(&format!("  frames {}\n", evaluation.frames));
    output.push_str(&format!("  truth_objects {}\n", evaluation.seg_objects));
    output.push_str(&format!("  seg {:.4}\n", evaluation.seg));
    if let Some(path) = &arguments.csv {
        let mut text = grana_measure::csv::line(&["frames", "annotations", "truth_objects", "seg"]);
        text.push_str(&grana_measure::csv::line(&[
            &evaluation.frames.to_string(),
            &evaluation.annotations.to_string(),
            &evaluation.seg_objects.to_string(),
            &format!("{:.6}", evaluation.seg),
        ]));
        grana_file::write(path, text.as_bytes()).map_err(|error| write_failed(error, path))?;
    }
    Ok(output)
}

fn masks(
    prediction: &Path,
    truth: &Path,
    label: Option<&str>,
    arguments: &EvaluateArgs,
) -> Result<String, Error> {
    let mut expected = grana_evaluate::MaskSource::open(truth, label, None)
        .map_err(|error| input(error.into()))?;
    if expected.frames() == 0 {
        return Err(input(grana_evaluate::Error::Invalid {
            detail: "the ground truth holds no frame".to_string(),
        }));
    }
    let extent = expected.extent();
    let mut predicted = grana_evaluate::MaskSource::open(prediction, label, Some(extent))
        .map_err(|error| input(error.into()))?;
    let evaluation = grana_evaluate::evaluate_sources(&mut predicted, &mut expected, arguments.iou)
        .map_err(input)?;
    let summary = evaluation.summary();
    let mut output = format!("evaluate masks {}\n", truth.display());
    output.push_str(&format!("  frames {}\n", evaluation.frames.len()));
    output.push_str(&format!("  truth {} objects\n", summary.truth_objects));
    output.push_str(&format!(
        "  predicted {} objects\n",
        summary.predicted_objects
    ));
    output.push_str(&format!(
        "  matched {} (fp {}, fn {})\n",
        summary.matched, summary.false_positive, summary.false_negative
    ));
    output.push_str(&format!("  dice {:.4}\n", summary.dice));
    output.push_str(&format!("  iou {:.4}\n", summary.iou));
    output.push_str(&format!("  precision {:.4}\n", summary.precision));
    output.push_str(&format!("  recall {:.4}\n", summary.recall));
    output.push_str(&format!("  detection_f1 {:.4}\n", summary.f1));
    output.push_str(&format!("  seg {:.4}\n", summary.seg));
    if let Some(path) = &arguments.csv {
        let mut text = grana_measure::csv::line(&[
            "frame",
            "truth_objects",
            "predicted_objects",
            "matched",
            "false_positive",
            "false_negative",
            "precision",
            "recall",
            "f1",
            "dice",
            "iou",
            "seg",
            "matched_iou",
            "matched_dice",
        ]);
        for frame in &evaluation.frames {
            let number = |value: u64| value.to_string();
            let ratio = |value: f64| format!("{value:.6}");
            text.push_str(&grana_measure::csv::line(&[
                &number(u64::from(frame.frame.unwrap_or(0))),
                &number(frame.truth_objects),
                &number(frame.predicted_objects),
                &number(frame.matched),
                &number(frame.false_positive),
                &number(frame.false_negative),
                &ratio(frame.precision),
                &ratio(frame.recall),
                &ratio(frame.f1),
                &ratio(frame.dice),
                &ratio(frame.iou),
                &ratio(frame.seg),
                &ratio(frame.matched_iou),
                &ratio(frame.matched_dice),
            ]));
        }
        grana_file::write(path, text.as_bytes()).map_err(|error| write_failed(error, path))?;
    }
    Ok(output)
}

fn ctc(prediction: &Path, truth: &Path, arguments: &EvaluateArgs) -> Result<String, Error> {
    let evaluation = grana_evaluate::evaluate_ctc(prediction, truth, !arguments.no_penalize_extra)
        .map_err(input)?;
    let mut output = format!("evaluate ctc {}\n", truth.display());
    output.push_str(&format!("  frames {}\n", evaluation.frames));
    output.push_str(&format!("  seg {:.4}\n", evaluation.seg));
    output.push_str(&format!("  det {:.4}\n", evaluation.det));
    output.push_str(&format!("  tra {:.4}\n", evaluation.tra));
    output.push_str(&format!("  op {:.4}\n", evaluation.op));
    output.push_str(&format!("  seg_objects {}\n", evaluation.seg_objects));
    output.push_str(&format!(
        "  nodes truth {} predicted {} matched_gt {} matched_pred {}\n",
        evaluation.truth_nodes,
        evaluation.predicted_nodes,
        evaluation.matched_nodes,
        evaluation.matched_pred
    ));
    output.push_str(&format!(
        "  edges truth {} predicted {}\n",
        evaluation.truth_edges, evaluation.predicted_edges
    ));
    output.push_str(&format!(
        "  node_errors fp {} fn {} ns {}\n",
        evaluation.fp_nodes, evaluation.fn_nodes, evaluation.ns_nodes
    ));
    output.push_str(&format!(
        "  edge_errors fp {} fn {} ws {}\n",
        evaluation.fp_edges, evaluation.fn_edges, evaluation.ws_edges
    ));
    output.push_str(&format!(
        "  aogm {:.4} reference {:.4}\n",
        evaluation.aogm, evaluation.aogm0
    ));
    if let Some(path) = &arguments.csv {
        let text = grana_measure::csv::line(&[
            "frames",
            "seg",
            "det",
            "tra",
            "op",
            "seg_objects",
            "truth_nodes",
            "predicted_nodes",
            "truth_edges",
            "predicted_edges",
            "matched_nodes",
            "matched_pred",
            "fp_nodes",
            "fn_nodes",
            "ns_nodes",
            "fp_edges",
            "fn_edges",
            "ws_edges",
            "aogm",
            "aogm0",
        ]);
        let number = |value: u64| value.to_string();
        let ratio = |value: f64| format!("{value:.6}");
        let mut text = text;
        text.push_str(&grana_measure::csv::line(&[
            &number(evaluation.frames),
            &ratio(evaluation.seg),
            &ratio(evaluation.det),
            &ratio(evaluation.tra),
            &ratio(evaluation.op),
            &number(evaluation.seg_objects),
            &number(evaluation.truth_nodes),
            &number(evaluation.predicted_nodes),
            &number(evaluation.truth_edges),
            &number(evaluation.predicted_edges),
            &number(evaluation.matched_nodes),
            &number(evaluation.matched_pred),
            &number(evaluation.fp_nodes),
            &number(evaluation.fn_nodes),
            &number(evaluation.ns_nodes),
            &number(evaluation.fp_edges),
            &number(evaluation.fn_edges),
            &number(evaluation.ws_edges),
            &ratio(evaluation.aogm),
            &ratio(evaluation.aogm0),
        ]));
        grana_file::write(path, text.as_bytes()).map_err(|error| write_failed(error, path))?;
    }
    Ok(output)
}
