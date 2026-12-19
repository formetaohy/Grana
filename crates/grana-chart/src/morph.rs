use grana_i18n::Language;
use grana_object::MorphProfile;

use crate::{Axis, Curve, CurvePoint, DistributionStyle, Heading, Page, SeriesChart, SeriesPage};

pub fn page(
    profile: &MorphProfile,
    title: impl Into<String>,
    unit: &str,
    distribution: DistributionStyle,
    language: Language,
) -> Page {
    let (_, peak_width) = profile.peak();
    let heading = Heading::new(
        title,
        grana_i18n::morph::width_axis(language),
        grana_i18n::morph::profile_offset(language, unit),
    )
    .with_summary(grana_i18n::morph::profile_summary(
        language,
        profile.length(),
        unit,
        peak_width,
    ))
    .with_language(language);
    let top = profile
        .samples()
        .iter()
        .map(|sample| sample.width())
        .fold(0.0f32, f32::max)
        .max(1.0e-4);
    let points = profile
        .samples()
        .iter()
        .map(|sample| CurvePoint {
            x: sample.offset(),
            value: sample.width(),
            lower: sample.width(),
            upper: sample.width(),
        })
        .collect::<Vec<_>>();
    Page::Series(Box::new(SeriesPage {
        heading,
        chart: SeriesChart {
            x: Axis::new(0.0, profile.length().max(1.0e-4), 5),
            y: Axis::new(0.0, top, 4),
            curves: vec![Curve::new(String::new(), points)],
            bands: Vec::new(),
            notes: Vec::new(),
            outside: Vec::new(),
        },
        style: distribution,
    }))
}
