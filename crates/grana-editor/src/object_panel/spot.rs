use super::*;

pub(super) fn controls<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
) -> Vec<Element<'a, Message>> {
    let Some(set) = state.scene.objects.get(id) else {
        return Vec::new();
    };
    if !state.access.author() || set.kind() != ObjectKind::Spots {
        return Vec::new();
    }
    let language = ctx.language();
    let armed = state.workspace.spot.is_some_and(|editor| editor.set == id);
    let toggle = view::button_with(
        ctx,
        if armed {
            grana_i18n::common::done(language)
        } else {
            grana_i18n::object::edit_spots(language)
        },
        if armed {
            Role::Tonal
        } else {
            Role::SurfaceHigh
        },
        Length::Fill,
    )
    .named(&format!("spot.{}.edit", id.raw()))
    .press(if armed {
        Message::DisarmSpot
    } else {
        Message::ArmSpot(id)
    });
    let mut children = vec![toggle];
    let time = state.scene.time();
    let selected = state.scene.selection().and_then(|selection| {
        if selection.set != id {
            return None;
        }
        let Item::Object(object) = selection.item else {
            return None;
        };
        let frame = set.frame_shared(time).ok().flatten()?;
        let ObjectFrame::Spots(spots) = frame.as_ref() else {
            return None;
        };
        let index = spots.index_of(object)?;
        let spot = spots.spots().get(index)?;
        Some((spot.equivalent_radius(), spot.anchor()))
    });
    if let Some((radius, anchor)) = selected {
        let spacing = state.scene.dataset.voxel_size();
        let minimum = (0.25 * spacing.min_element()).max(0.05);
        let maximum = 50.0;
        let value = radius.clamp(minimum, maximum);
        let readout =
            grana_figure::value(value, grana_measure::Unit::length(state.scene.space()), 2);
        let label = grana_i18n::object::spot_radius(language);
        children.push(crate::view::slider_readout(
            ctx,
            &format!("spot.{}.radius", id.raw()),
            Some(label),
            value,
            (minimum..=maximum, false),
            &readout,
            move |value: f32| {
                let value = value.clamp(minimum, maximum);
                Command::EditSpot {
                    set: id,
                    edit: grana_object::SpotEdit::resize(time, anchor, value),
                }
            },
        ));
    }
    children
}
