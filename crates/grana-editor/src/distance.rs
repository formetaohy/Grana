use grana_chart::{DistributionStyle, Heading, Page, SeriesPage};
use grana_i18n::Language;
use grana_measure::Unit;
use grana_scene::{DistanceProfile, DistanceSide, ObjectSetId, Scene};

pub(crate) fn page(scene: &Scene, set: ObjectSetId, language: Language) -> Option<Page> {
    let profile = scene.distance_profile(set)?;
    let object = scene.objects.get(set)?;
    let unit = Unit::length(scene.space()).suffix();
    let voxels = profile
        .voxels(DistanceSide::Inside)
        .saturating_add(profile.voxels(DistanceSide::Outside));
    let heading = Heading::new(
        object.name(),
        grana_i18n::distance::intensity_axis(language),
        grana_i18n::distance::distance_axis(language, unit),
    )
    .with_summary(grana_i18n::distance::summary(
        language,
        profile.bin_width(),
        unit,
        profile.inside().len(),
        profile.outside().len(),
        voxels,
    ))
    .with_empty(grana_i18n::distance::empty(language))
    .with_language(language);
    let tints = (0..profile.names().len())
        .map(|channel| scene.dataset.channels()[channel].tint())
        .collect::<Vec<_>>();
    Some(Page::Series(Box::new(SeriesPage::of_distance(
        profile,
        &tints,
        heading,
        DistributionStyle::Box,
    ))))
}

pub(crate) fn digest(profile: &DistanceProfile) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |value: u64| {
        hash ^= value;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(u64::from(profile.bin_width().to_bits()));
    for name in profile.names() {
        for byte in name.bytes() {
            mix(u64::from(byte));
        }
    }
    for side in [DistanceSide::Inside, DistanceSide::Outside] {
        mix(profile.bin_count(side) as u64);
        for bin in profile.bins(side) {
            for stat in bin.stats() {
                mix(stat.voxels());
                mix(stat.mean().to_bits());
                mix(stat.deviation().to_bits());
            }
        }
    }
    hash
}
