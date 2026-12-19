use std::path::Path;

use grana_chart::{DistributionStyle, Heading, KymographChart, Page, SeriesPage};
use grana_i18n::{Fault, Language};
use grana_profile::{Kymograph, Profile};
use grana_scene::{Annotation, Scene};

const FALLBACK_TINT: [f32; 3] = [0.72, 0.78, 0.88];

pub(super) fn write(scene: &Scene, folder: &Path, language: Language) -> Result<Vec<Page>, Fault> {
    let tints = scene
        .dataset
        .channels()
        .iter()
        .map(|channel| channel.tint())
        .collect::<Vec<_>>();
    let mut pages = Vec::new();
    for (index, annotation) in scene.annotations.iter().enumerate() {
        let Some(profile) = annotation.profile() else {
            continue;
        };
        let stem = format!(
            "profile-{:02}-{}",
            index,
            grana_scene::slug(annotation.name())
        );
        let csv = format!("{stem}.csv");
        grana_file::write(&folder.join(&csv), table(profile).as_bytes()).map_err(|error| {
            Fault::Write {
                path: folder.join(&csv).display().to_string(),
                detail: error.to_string(),
            }
        })?;
        let page = page(
            annotation,
            profile,
            &tints,
            scene.dataset.name(),
            language,
            grana_measure::Unit::length(scene.space()).suffix(),
        );
        grana_page::write_page(&page, &folder.join(format!("{stem}.svg")))?;
        pages.push(page);
    }
    let unit = grana_measure::Unit::length(scene.space()).suffix();
    for (index, annotation) in scene.annotations.iter().enumerate() {
        let Some(kymograph) = annotation.kymograph() else {
            continue;
        };
        for (channel, name) in kymograph.names().iter().enumerate() {
            let stem = format!(
                "kymograph-{index:02}-{}-{}-c{}",
                grana_scene::slug(annotation.name()),
                grana_scene::slug(name),
                channel + 1
            );
            let csv = format!("{stem}.csv");
            let text = kymograph_table(kymograph, channel);
            grana_file::write(&folder.join(&csv), text.as_bytes()).map_err(|error| {
                Fault::Write {
                    path: folder.join(&csv).display().to_string(),
                    detail: error.to_string(),
                }
            })?;
            let page = kymograph_page(
                annotation,
                kymograph,
                channel,
                &tints,
                scene.dataset.name(),
                language,
                unit,
            );
            grana_page::write_page(&page, &folder.join(format!("{stem}.svg")))?;
            pages.push(page);
        }
    }
    Ok(pages)
}

fn kymograph_table(kymograph: &Kymograph, channel: usize) -> String {
    let offsets = kymograph
        .samples(0)
        .expect("a kymograph holds its first frame")
        .iter()
        .map(|sample| format!("{:.4}", sample.offset()))
        .collect::<Vec<_>>();
    let mut header = vec!["frame".to_string()];
    header.extend(offsets);
    let header = header.iter().map(String::as_str).collect::<Vec<_>>();
    let mut lines = vec![grana_measure::csv::line(&header)];
    for time in 0..kymograph.frame_count() {
        let samples = kymograph
            .samples(time)
            .expect("a kymograph frame holds its samples");
        let mut row = vec![(time + 1).to_string()];
        row.extend(samples.iter().map(|sample| {
            let value = sample.values()[channel];
            match value.is_finite() {
                true => format!("{value:.6}"),
                false => "nan".to_string(),
            }
        }));
        let row = row.iter().map(String::as_str).collect::<Vec<_>>();
        lines.push(grana_measure::csv::line(&row));
    }
    lines.concat()
}

fn kymograph_page(
    annotation: &Annotation,
    kymograph: &Kymograph,
    channel: usize,
    tints: &[[f32; 3]],
    dataset: &str,
    language: Language,
    unit: &str,
) -> Page {
    let channel_name = &kymograph.names()[channel];
    let mut summary = format!(
        "{dataset} · {}",
        grana_i18n::annotation::kymograph_span(
            language,
            kymograph.length(),
            unit,
            kymograph.frame_count(),
        )
    );
    if let Some((low, high)) = kymograph.range(channel) {
        summary.push_str(" · ");
        summary.push_str(&grana_i18n::annotation::kymograph_range(
            language, low, high,
        ));
    }
    let heading = Heading::new(
        format!("{} · {channel_name}", annotation.name()),
        grana_i18n::annotation::kymograph_axis(language),
        grana_i18n::annotation::profile_offset(language, unit),
    )
    .with_summary(summary)
    .with_empty(grana_i18n::annotation::empty_kymograph(language))
    .with_language(language);
    let tint = tints.get(channel).copied().unwrap_or(FALLBACK_TINT);
    Page::Kymograph(Box::new(KymographChart::new(
        heading, kymograph, channel, tint,
    )))
}

fn table(profile: &Profile) -> String {
    let mut header = vec!["offset".to_string()];
    header.extend(profile.names().iter().cloned());
    let mut lines = vec![grana_measure::csv::line(
        &header.iter().map(String::as_str).collect::<Vec<_>>(),
    )];
    for sample in profile.samples() {
        let mut row = vec![format!("{:.4}", sample.offset())];
        row.extend(sample.values().iter().map(|value| format!("{value:.6}")));
        lines.push(grana_measure::csv::line(
            &row.iter().map(String::as_str).collect::<Vec<_>>(),
        ));
    }
    lines.concat()
}

fn page(
    annotation: &Annotation,
    profile: &Profile,
    tints: &[[f32; 3]],
    dataset: &str,
    language: Language,
    unit: &str,
) -> Page {
    let heading = Heading::new(
        annotation.name(),
        grana_i18n::annotation::profile_axis(language),
        grana_i18n::annotation::profile_offset(language, unit),
    )
    .with_summary(format!(
        "{dataset} · {}",
        grana_i18n::annotation::profile_span(language, profile.length(), unit, profile.spacing(),)
    ))
    .with_empty(grana_i18n::annotation::empty_profile(language))
    .with_language(language);
    let tints = (0..profile.names().len())
        .map(|channel| tints.get(channel).copied().unwrap_or(FALLBACK_TINT))
        .collect::<Vec<_>>();
    Page::Series(Box::new(SeriesPage::of_profile(
        profile,
        &tints,
        heading,
        DistributionStyle::Box,
    )))
}
