use super::*;
use grana_scene::{DistanceSide, Job};

pub(super) fn controls<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
) -> Vec<Element<'a, Message>> {
    let Some(set) = state.scene.objects.get(id) else {
        return Vec::new();
    };
    if !matches!(
        set.kind(),
        ObjectKind::Surfaces | ObjectKind::Spots | ObjectKind::Filaments | ObjectKind::Cells
    ) {
        return Vec::new();
    }
    let profile = state.scene.distance_profile(id);
    if profile.is_none() && (set.detected() == 0 || !state.access.author()) {
        return Vec::new();
    }
    let language = ctx.language();
    let mut children = vec![view::section_header(
        ctx,
        grana_i18n::distance::section(language),
        None,
    )];
    if let Some(profile) = profile {
        let unit = grana_measure::Unit::length(state.scene.space()).suffix();
        let voxels = profile
            .voxels(DistanceSide::Inside)
            .saturating_add(profile.voxels(DistanceSide::Outside));
        children.push(view::weak(
            ctx,
            &grana_i18n::distance::summary(
                language,
                profile.bin_width(),
                unit,
                profile.inside().len(),
                profile.outside().len(),
                voxels,
            ),
        ));
        if let Some(page) = crate::distance::page(state.scene, id, language) {
            let digest = crate::distance::digest(profile);
            let theme = *ctx.theme();
            let style = grana_chart::Style::card(&theme, grana_chart::DistributionStyle::Box)
                .with_language(language);
            children.push(grana_ui::canvas(Length::Fill, 168.0).view(
                digest ^ id.raw(),
                move |_, painter, info| {
                    page.paint(painter, info.rect, &style, &grana_chart::Decor::default());
                },
            ));
        }
        let actions = vec![
            view::button_with(
                ctx,
                grana_i18n::distance::export_csv(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named(&format!("distance.{}.csv", id.raw()))
            .press(Message::Command(Command::ExportDistanceProfileCsv(id))),
            view::button_with(
                ctx,
                grana_i18n::distance::export_svg(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named(&format!("distance.{}.svg", id.raw()))
            .press(Message::Command(Command::ExportDistanceProfileSvg(id))),
        ];
        children.push(
            grana_ui::row()
                .width(Length::Fill)
                .gap(8.0)
                .children(actions),
        );
    }
    if state.access.author() && set.detected() > 0 {
        let running = view::progress(state.jobs, Job::DistanceProfile(id)).is_some();
        let (label, command) = if running {
            (
                grana_i18n::distance::cancel(language),
                Command::CancelDistanceProfile(id),
            )
        } else {
            (
                match profile {
                    Some(_) => grana_i18n::distance::recompute(language),
                    None => grana_i18n::distance::compute(language),
                },
                Command::ComputeDistanceProfile(id),
            )
        };
        children.push(
            view::button_with(ctx, label, Role::Filled, Length::Fill)
                .named(&format!("distance.{}.compute", id.raw()))
                .press(Message::Command(command)),
        );
    }
    children
}
