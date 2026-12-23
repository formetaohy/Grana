use std::path::Path;

use grana_base::fault::Fault;
use grana_base::sync::Cancel;
use grana_chart::{DistributionStyle, Heading, Page, SeriesPage};
use grana_measure::Unit;
use grana_scene::{DistanceSide, ObjectKind, Scene};

use crate::channels::Channels;
use crate::distance_profile::{DistanceProfileRequest, compute, csv_text};

const FALLBACK_TINT: [f32; 3] = [0.72, 0.78, 0.88];

pub(super) fn write(
    scene: &mut Scene,
    channels: &Channels,
    folder: &Path,
    cancel: &Cancel,
    specs: &[grana_protocol::DistanceProfileSpec],
) -> Result<Vec<Page>, Fault> {
    let mut pages = Vec::new();
    let names = scene
        .dataset
        .channels()
        .iter()
        .map(|channel| channel.name().to_string())
        .collect::<Vec<_>>();
    let drifts = scene.drifts().clone();
    let targets = scene
        .objects
        .iter()
        .filter(|set| {
            matches!(
                set.kind(),
                ObjectKind::Surfaces
                    | ObjectKind::Spots
                    | ObjectKind::Filaments
                    | ObjectKind::Cells
            ) && set.detected() > 0
                && specs.iter().any(|spec| spec.set() == set.key().as_str())
                && (0..scene.frame_count()).any(|time| set.object_count(time) > 0)
        })
        .map(|set| {
            (
                set.id(),
                set.source(),
                set.level(),
                set.key().as_str().to_string(),
                set.name().to_string(),
            )
        })
        .collect::<Vec<_>>();
    for (id, source, level, key, name) in targets {
        let request = DistanceProfileRequest::new(source, level, names.clone(), drifts.clone());
        let profile = compute(channels, request, cancel, &mut |_, _, _| {})?;
        scene.install_distance_profile(id, profile.clone());
        let csv = format!("{key}-distance-profile.csv");
        grana_file::write(&folder.join(&csv), csv_text(&profile).as_bytes()).map_err(|error| {
            Fault::Write {
                path: folder.join(&csv).display().to_string(),
                detail: error.to_string(),
            }
        })?;
        let page = page(&profile, &name, scene);
        grana_page::write_page(&page, &folder.join(format!("{key}-distance-profile.svg")))?;
        pages.push(page);
    }
    Ok(pages)
}

fn page(profile: &grana_scene::DistanceProfile, name: &str, scene: &Scene) -> Page {
    let unit = Unit::length(scene.space());
    let voxels = profile
        .voxels(DistanceSide::Inside)
        .saturating_add(profile.voxels(DistanceSide::Outside));
    let heading = Heading::new(
        format!("{name} · {}", crate::copy::section()),
        crate::copy::intensity_axis().to_string(),
        crate::copy::distance_axis(unit.suffix()),
    )
    .with_summary(format!(
        "{} · {}",
        scene.dataset.name(),
        crate::copy::summary(
            profile.bin_width(),
            unit.suffix(),
            profile.inside().len(),
            profile.outside().len(),
            voxels,
        )
    ))
    .with_empty(crate::copy::empty());
    let tints = (0..profile.names().len())
        .map(|channel| {
            scene
                .dataset
                .channels()
                .get(channel)
                .map_or(FALLBACK_TINT, |info| info.tint())
        })
        .collect::<Vec<_>>();
    Page::Series(Box::new(SeriesPage::of_distance(
        profile,
        &tints,
        heading,
        DistributionStyle::Box,
    )))
}
