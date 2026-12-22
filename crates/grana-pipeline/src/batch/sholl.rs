use std::path::Path;

use grana_base::fault::Fault;
use grana_chart::{
    Axis, Curve, CurvePoint, DistributionStyle, Heading, Page, SeriesChart, SeriesPage,
};
use grana_measure::Unit;
use grana_scene::{ObjectKind, ObjectSet, Scene};

use crate::sholl::Sweep;

pub(super) fn write(scene: &Scene, folder: &Path) -> Result<Vec<Page>, Fault> {
    let mut pages = Vec::new();
    for set in scene
        .objects
        .iter()
        .filter(|set| set.kind() == ObjectKind::Filaments && set.detected() > 0)
    {
        let Some(sweep) = crate::sholl::sweep(scene, set.id())? else {
            continue;
        };
        let file = format!("{}-sholl.csv", set.key().as_str());
        grana_file::write(&folder.join(&file), sweep.text().as_bytes()).map_err(|error| {
            Fault::Write {
                path: folder.join(&file).display().to_string(),
                detail: error.to_string(),
            }
        })?;
        if sweep.objects() == 0 {
            continue;
        }
        pages.push(page(&sweep, set, scene.dataset.name()));
    }
    Ok(pages)
}

fn page(sweep: &Sweep, set: &ObjectSet, dataset: &str) -> Page {
    let unit = Unit::length(sweep.space());
    let heading = Heading::new(
        format!("{} · {}", set.name(), crate::copy::sholl()),
        crate::copy::sholl_intersections().to_string(),
        crate::copy::sholl_radius(unit.suffix()),
    )
    .with_summary(format!("{dataset} · {} objects", sweep.objects()));
    let summary = sweep.summary();
    let reach = summary
        .last()
        .map_or(sweep.step(), |(radius, ..)| *radius)
        .max(sweep.step());
    let peak = summary
        .iter()
        .map(|(_, _, _, upper)| *upper)
        .fold(0.0f32, f32::max)
        .max(1.0);
    let points = summary
        .into_iter()
        .map(|(x, value, lower, upper)| CurvePoint {
            x,
            value,
            lower,
            upper,
        })
        .collect();
    Page::Series(Box::new(SeriesPage {
        heading,
        chart: SeriesChart {
            x: Axis::new(0.0, reach, 5),
            y: Axis::new(0.0, peak, 4),
            curves: vec![Curve::new(String::new(), points)],
            bands: Vec::new(),
            notes: Vec::new(),
            outside: Vec::new(),
        },
        style: DistributionStyle::Box,
    }))
}
