use grana_chart::DistributionStyle;
use grana_i18n::Language;
use grana_measure::Unit;
use grana_scene::MorphProfile;
use grana_volume::Space;

const PRECISION: usize = 6;

pub fn csv_text(profile: &MorphProfile, space: Space) -> String {
    let length = Unit::length(space).key();
    let area = Unit::area(space).key();
    let header = [
        format!("offset_{length}"),
        format!("width_{length}"),
        format!("area_{area}"),
        format!("perimeter_{length}"),
    ];
    let header = header.iter().map(String::as_str).collect::<Vec<_>>();
    let mut text = grana_measure::csv::line(&header);
    for sample in profile.samples() {
        let offset = format!("{:.PRECISION$}", sample.offset());
        let width = format!("{:.PRECISION$}", sample.width());
        let area = format!("{:.PRECISION$}", sample.area());
        let perimeter = format!("{:.PRECISION$}", sample.perimeter());
        text.push_str(&grana_measure::csv::line(&[
            &offset, &width, &area, &perimeter,
        ]));
    }
    text
}

pub fn page(
    profile: &MorphProfile,
    title: &str,
    space: Space,
    language: Language,
) -> grana_chart::Page {
    let unit = Unit::length(space).suffix();
    grana_chart::morph::page(
        profile.shape(),
        title,
        unit,
        DistributionStyle::Box,
        language,
    )
}
