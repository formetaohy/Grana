use super::metrics::spine_kind_name;
use super::*;

pub(super) fn controls<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
    width: f32,
) -> Vec<Element<'a, Message>> {
    let Some(set) = state.scene.objects.get(id) else {
        return Vec::new();
    };
    if !state.access.author() || set.kind() != ObjectKind::Spines {
        return Vec::new();
    }
    let language = ctx.language();
    let armed = state.workspace.spine.is_some_and(|editor| editor.set == id);
    let add = view::button_with(
        ctx,
        if armed {
            grana_i18n::common::done(language)
        } else {
            grana_i18n::object::add_spine(language)
        },
        if armed {
            Role::Tonal
        } else {
            Role::SurfaceHigh
        },
        Length::Fill,
    )
    .named(&format!("spine.{}.add", id.raw()))
    .press(if armed {
        Message::DisarmSpine
    } else {
        Message::ArmSpine(id)
    });
    let mut children = vec![add];
    let time = state.scene.time();
    let selected = state.scene.selection().and_then(|selection| {
        if selection.set != id {
            return None;
        }
        let Item::Object(object) = selection.item else {
            return None;
        };
        let frame = set.frame_shared(time).ok().flatten()?;
        let ObjectFrame::Spines(spines) = frame.as_ref() else {
            return None;
        };
        let index = spines.index_of(object)?;
        let statistics = spines.object(index)?;
        let anchor = grana_object::ObjectAnchor::new(statistics.centroid(), statistics.bounds());
        Some((statistics.kind(), anchor))
    });
    if let Some((kind, anchor)) = selected {
        let options = grana_object::SpineKind::ALL
            .into_iter()
            .map(|candidate| (candidate, spine_kind_name(language, candidate).to_string()))
            .collect::<Vec<_>>();
        children.push(crate::inspector::form_combo(
            ctx,
            &format!("spine.{}.class", id.raw()),
            grana_i18n::object::property(language, "Spine type").as_str(),
            &options,
            Some(kind),
            width - crate::panel::FORM_LABEL,
            move |chosen: grana_object::SpineKind| {
                Message::Command(Command::EditSpine {
                    set: id,
                    edit: grana_object::SpineEdit::classify(time, anchor, chosen),
                })
            },
        ));
        children.push(
            view::button_with(
                ctx,
                grana_i18n::object::remove_spine(language),
                Role::Error,
                Length::Fill,
            )
            .named(&format!("spine.{}.remove", id.raw()))
            .press(Message::Command(Command::EditSpine {
                set: id,
                edit: grana_object::SpineEdit::remove(time, anchor),
            })),
        );
    }
    children
}
