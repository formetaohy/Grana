#!/usr/bin/env python3
"""Download public microscopy benchmarks and run the Grana end-to-end tasks."""

from __future__ import annotations

import argparse
import csv
import json
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import urllib.request
import zipfile
from pathlib import Path

SOURCES = {
    "bbbc039-images": ("https://data.broadinstitute.org/bbbc/BBBC039/images.zip", "bbbc039/images.zip"),
    "bbbc039-masks": ("https://data.broadinstitute.org/bbbc/BBBC039/masks.zip", "bbbc039/masks.zip"),
    "opera": (
        "https://zenodo.org/api/records/7841360/files/"
        "Hoechst__2023-03-07T10_17_54-Measurement%202.zip/content",
        "opera/opera-zenodo7841360.zip",
    ),
    "ctc-2d": ("http://data.celltrackingchallenge.net/training-datasets/Fluo-C2DL-Huh7.zip", "ctc/Fluo-C2DL-Huh7.zip"),
    "ctc-2d-hela": ("http://data.celltrackingchallenge.net/training-datasets/Fluo-N2DL-HeLa.zip", "ctc/Fluo-N2DL-HeLa.zip"),
    "ctc-2d-gowt1": ("http://data.celltrackingchallenge.net/training-datasets/Fluo-N2DH-GOWT1.zip", "ctc/Fluo-N2DH-GOWT1.zip"),
    "ctc-2d-u373": ("http://data.celltrackingchallenge.net/training-datasets/PhC-C2DH-U373.zip", "ctc/PhC-C2DH-U373.zip"),
    "ctc-3d-a549": ("http://data.celltrackingchallenge.net/training-datasets/Fluo-C3DH-A549.zip", "ctc/Fluo-C3DH-A549.zip"),
    "ctc-3d-cho": ("http://data.celltrackingchallenge.net/training-datasets/Fluo-N3DH-CHO.zip", "ctc/Fluo-N3DH-CHO.zip"),
}

CTC_DATASETS = [
    "Fluo-C2DL-Huh7",
    "Fluo-C3DH-A549",
    "Fluo-N3DH-CHO",
    "Fluo-N2DL-HeLa",
    "Fluo-N2DH-GOWT1",
    "PhC-C2DH-U373",
]


def download(url: str, target: Path, force: bool) -> Path:
    if target.exists() and target.stat().st_size > 0 and not force:
        return target
    target.parent.mkdir(parents=True, exist_ok=True)
    print(f"download {url} -> {target}", flush=True)
    request = urllib.request.Request(url, headers={"User-Agent": "grana-benchmark/1"})
    with urllib.request.urlopen(request, timeout=120) as response, target.open("wb") as output:
        shutil.copyfileobj(response, output, length=1 << 20)
    return target


def extract(archive: Path, destination: Path, force: bool) -> None:
    marker = destination / f".{archive.stem}.extracted"
    if marker.exists() and not force:
        return
    destination.mkdir(parents=True, exist_ok=True)
    print(f"extract {archive} -> {destination}", flush=True)
    with zipfile.ZipFile(archive) as zipped:
        zipped.extractall(destination)
    marker.write_text(archive.name + "\n", encoding="utf-8")


def command(grana: str, arguments: list[str], cwd: Path | None = None) -> subprocess.CompletedProcess[str]:
    completed = subprocess.run(
        [grana, *arguments],
        cwd=cwd,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if completed.returncode != 0:
        detail = (completed.stderr or completed.stdout).strip()
        raise SystemExit(f"command failed: {grana} {' '.join(arguments)}\n{detail}")
    return completed


def link_or_copy(source: Path, target: Path) -> None:
    target.parent.mkdir(parents=True, exist_ok=True)
    if target.exists():
        target.unlink()
    try:
        target.hardlink_to(source)
    except OSError:
        shutil.copy2(source, target)


def download_all(root: Path, selected: list[str], force: bool) -> None:
    for name in selected:
        url, relative = SOURCES[name]
        archive = download(url, root / relative, force)
        destination = root / Path(relative).parent
        extract(archive, destination, force)


def add_label_export(protocol: Path, key: str) -> None:
    text = protocol.read_text(encoding="utf-8")
    line = f'label_images = ["{key}"]\n\n'
    if "label_images" not in text:
        protocol.write_text(line + text, encoding="utf-8")


def find_first(directory: Path, patterns: list[str]) -> Path:
    for pattern in patterns:
        for path in sorted(directory.rglob(pattern)):
            if path.is_file():
                return path
    raise SystemExit(f"no file matching {patterns} under {directory}")


def run_bbbc039(grana: str, root: Path, out: Path, jobs: int, limit: int) -> dict:
    image_root = root / "bbbc039" / "images"
    mask_root = root / "bbbc039" / "masks"
    images = sorted(path for path in image_root.rglob("*.tif") if not path.name.startswith("."))
    if not images:
        images = sorted(path for path in image_root.rglob("*.TIF") if not path.name.startswith("."))
    masks = {path.stem: path for path in mask_root.rglob("*.png")}
    if limit > 0:
        images = images[:limit]
    selected = [image for image in images if image.stem in masks]
    if not selected:
        raise SystemExit(f"BBBC039 images or masks missing under {root / 'bbbc039'}")
    work = out / "bbbc039"
    datasets = work / "datasets"
    if datasets.exists():
        shutil.rmtree(datasets)
    for image in selected:
        link_or_copy(image, datasets / image.stem / image.name)
    protocol = work / "protocol.toml"
    command(grana, ["protocol", "init", str(selected[0]), "--preset", "surfaces", "--output", str(protocol)])
    add_label_export(protocol, "surfaces")
    result = work / "analysis"
    if result.exists():
        shutil.rmtree(result)
    command(grana, ["analyze", str(protocol), str(datasets), str(result), "--jobs", str(jobs)])
    rows = []
    with tempfile.TemporaryDirectory() as scratch:
        for image in selected:
            matches = [
                path
                for path in result.rglob("Surfaces-labels.ome.zarr")
                if image.stem.lower() in path.as_posix().lower()
            ]
            if len(matches) != 1:
                raise SystemExit(
                    f"expected one label archive for {image.stem} under {result}, found {len(matches)}"
                )
            prediction = matches[0]
            truth = masks[image.stem]
            csv_path = Path(scratch) / f"{image.stem}.csv"
            completed = command(
                grana,
                ["evaluate", str(prediction), str(truth), "--csv", str(csv_path)],
            )
            fields = dict(re.findall(r"^\s{2}(\S+) ([\d.]+)$", completed.stdout, re.MULTILINE))
            row = {
                "dataset": image.stem,
                "dice": float(fields["dice"]),
                "iou": float(fields["iou"]),
                "detection_f1": float(fields["detection_f1"]),
                "seg": float(fields["seg"]),
            }
            rows.append(row)
    csv_path = out / "bbbc039.csv"
    with csv_path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=["dataset", "dice", "iou", "detection_f1", "seg"])
        writer.writeheader()
        writer.writerows(rows)
    summary = {
        "datasets": len(rows),
        "mean_dice": sum(row["dice"] for row in rows) / len(rows),
        "mean_iou": sum(row["iou"] for row in rows) / len(rows),
        "mean_detection_f1": sum(row["detection_f1"] for row in rows) / len(rows),
        "mean_seg": sum(row["seg"] for row in rows) / len(rows),
    }
    print(
        f"bbbc039 datasets={summary['datasets']} dice={summary['mean_dice']:.4f} "
        f"seg={summary['mean_seg']:.4f}",
        flush=True,
    )
    return summary


def run_opera(grana: str, root: Path, out: Path, jobs: int) -> dict:
    base = root / "opera"
    index = find_first(base, ["Index.idx.xml", "Index.xml"])
    work = out / "opera"
    work.mkdir(parents=True, exist_ok=True)
    protocol = work / "protocol.toml"
    command(grana, ["protocol", "init", str(index.parent), "--preset", "surfaces", "--output", str(protocol)])
    result = work / "analysis"
    if result.exists():
        shutil.rmtree(result)
    command(grana, ["analyze", str(protocol), str(index.parent), str(result), "--jobs", str(jobs)])
    quality = list(result.rglob("quality.csv"))[0]
    objects = 0
    with quality.open(encoding="utf-8") as handle:
        for row in csv.DictReader(handle):
            if row["metric"] == "objects" and row["kind"] == "Surfaces":
                objects = int(row["objects"])
    summary = {"datasets": 1, "objects": objects}
    print(f"opera objects={objects}", flush=True)
    return summary


def run_ctc(grana: str, root: Path, out: Path, jobs: int, sequences: list[str]) -> dict:
    rows = []
    for dataset in CTC_DATASETS:
        for sequence in sequences:
            folder = root / "ctc" / dataset / sequence
            truth = root / "ctc" / dataset / f"{sequence}_GT"
            if not folder.is_dir() or not truth.is_dir():
                continue
            work = out / "ctc" / f"{dataset}-{sequence}"
            work.mkdir(parents=True, exist_ok=True)
            protocol = work / "protocol.toml"
            command(grana, ["protocol", "init", str(folder), "--preset", "cell-tracking", "--output", str(protocol)])
            result = work / "analysis"
            if result.exists():
                shutil.rmtree(result)
            command(grana, ["analyze", str(protocol), str(folder), str(result), "--jobs", str(jobs)])
            completed = command(
                grana,
                ["evaluate", str(result / sequence / "cells-ctc"), str(truth)],
            )
            fields = dict(re.findall(r"^\s{2}(\S+) ([\d.]+)$", completed.stdout, re.MULTILINE))
            row = {
                "dataset": dataset,
                "sequence": sequence,
                "seg": float(fields["seg"]),
                "det": float(fields["det"]),
                "tra": float(fields["tra"]),
            }
            rows.append(row)
            print(
                f"ctc {dataset}/{sequence} seg={row['seg']:.4f} det={row['det']:.4f} tra={row['tra']:.4f}",
                flush=True,
            )
    csv_path = out / "ctc.csv"
    with csv_path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=["dataset", "sequence", "seg", "det", "tra"])
        writer.writeheader()
        writer.writerows(rows)
    return {"runs": rows}


def check(summary: dict, thresholds: Path) -> bool:
    config = tomllib.loads(thresholds.read_text(encoding="utf-8"))
    passed = True
    for item in config.get("check", []):
        section = item["section"]
        name = item.get("name")
        metric = item["metric"]
        if section not in summary:
            print(f"skip {section}: section was not run")
            continue
        if section == "bbbc039":
            value = summary["bbbc039"][metric]
            label = f"bbbc039.{metric}"
        elif section == "opera":
            value = summary["opera"][metric]
            label = f"opera.{metric}"
        elif section == "ctc":
            rows = [
                row
                for row in summary["ctc"]["runs"]
                if row["dataset"] == item["dataset"] and row["sequence"] == item["sequence"]
            ]
            if not rows:
                print(f"check failed: ctc {item['dataset']}/{item['sequence']} was not run")
                passed = False
                continue
            value = rows[0][metric]
            label = f"ctc.{item['dataset']}/{item['sequence']}.{metric}"
        else:
            raise SystemExit(f"unknown threshold section {section}")
        low = item.get("min")
        high = item.get("max")
        ok = (low is None or value >= low) and (high is None or value <= high)
        print(f"{'ok' if ok else 'failed'} {label} = {value:.4f}" + (f" (name {name})" if name else ""))
        passed = passed and ok
    return passed


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["download", "run", "all"])
    parser.add_argument("--root", type=Path, default=Path("real-benchmark-data"))
    parser.add_argument("--grana", default="grana")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--bbc-limit", type=int, default=20)
    parser.add_argument("--ctc-sequences", default="01,02")
    parser.add_argument("--no-opera", action="store_true")
    parser.add_argument("--no-ctc", action="store_true")
    parser.add_argument("--no-bbc", action="store_true")
    parser.add_argument("--force-download", action="store_true")
    parser.add_argument("--thresholds", type=Path)
    arguments = parser.parse_args()
    root = arguments.root.resolve()
    root.mkdir(parents=True, exist_ok=True)
    if arguments.command in ("download", "all"):
        selected = list(SOURCES)
        if arguments.no_opera:
            selected = [name for name in selected if name != "opera"]
        if arguments.no_ctc:
            selected = [name for name in selected if not name.startswith("ctc-")]
        if arguments.no_bbc:
            selected = [name for name in selected if not name.startswith("bbbc")]
        download_all(root, selected, arguments.force_download)
    if arguments.command == "download":
        return 0
    out = root / "results"
    out.mkdir(parents=True, exist_ok=True)
    summary: dict = {}
    if not arguments.no_bbc:
        summary["bbbc039"] = run_bbbc039(
            arguments.grana, root, out, arguments.jobs, arguments.bbc_limit
        )
    if not arguments.no_opera:
        summary["opera"] = run_opera(arguments.grana, root, out, arguments.jobs)
    if not arguments.no_ctc:
        sequences = [item.strip() for item in arguments.ctc_sequences.split(",") if item.strip()]
        summary["ctc"] = run_ctc(arguments.grana, root, out, arguments.jobs, sequences)
    (out / "results.toml").write_text(
        "\n".join(["format = 1", "", *json_to_toml(summary)]) + "\n",
        encoding="utf-8",
    )
    if arguments.thresholds:
        return 0 if check(summary, arguments.thresholds) else 1
    return 0


def toml_value(value: object) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, int):
        return str(value)
    if isinstance(value, float):
        return f"{value:.6f}"
    return json.dumps(value)


def json_to_toml(summary: dict) -> list[str]:
    lines: list[str] = []
    for section, value in summary.items():
        if section == "ctc":
            for row in value["runs"]:
                lines.append("[[ctc]]")
                for key, item in row.items():
                    lines.append(f"{key} = {toml_value(item)}")
                lines.append("")
            continue
        lines.append(f"[{section}]")
        for key, item in value.items():
            lines.append(f"{key} = {toml_value(item)}")
        lines.append("")
    return lines


if __name__ == "__main__":
    sys.exit(main())


