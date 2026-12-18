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
    if !state.access.author() {
        return Vec::new();
    }
    let candidates = state
        .scene
        .objects
        .iter()
        .filter(|other| other.id() != id && other.detected() > 0)
        .map(|other| (other.id(), other.name().to_string()))
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return Vec::new();
    }
    let language = ctx.language();
    let salt = format!("object.{}.boolean", id.raw());
    let open = state.workspace.disclosures.is_open(Key::new(&salt));
    let chosen = state
        .workspace
        .boolean
        .get(&id)
        .copied()
        .filter(|other| candidates.iter().any(|(candidate, _)| candidate == other))
        .unwrap_or(candidates[0].0);
    let mut children = Vec::new();
    if open {
        children.push(crate::inspector::form_combo(
            ctx,
            &format!("{salt}.other"),
            grana_i18n::object::combine_with(language),
            &candidates,
            Some(chosen),
            width - crate::panel::FORM_LABEL,
            move |other| Message::SetBooleanOther { set: id, other },
        ));
        let button = |ctx: &mut BuildContext<'_, Message>,
                      suffix: &str,
                      label: &str,
                      operator: grana_scene::SetOperator| {
            view::button_with(ctx, label, Role::SurfaceHigh, Length::Fill)
                .named(&format!("{salt}.{suffix}"))
                .press(Message::Command(Command::BooleanObjects {
                    left: id,
                    right: chosen,
                    operator,
                }))
        };
        let mut buttons = vec![
            button(
                ctx,
                "intersect",
                grana_i18n::object::boolean_intersect(language),
                grana_scene::SetOperator::Intersect,
            ),
            button(
                ctx,
                "difference",
                grana_i18n::object::boolean_difference(language),
                grana_scene::SetOperator::Difference,
            ),
        ];
        if set.kind()
            == state
                .scene
                .objects
                .get(chosen)
                .map_or(ObjectKind::Spots, ObjectSet::kind)
        {
            buttons.push(button(
                ctx,
                "union",
                grana_i18n::object::boolean_union(language),
                grana_scene::SetOperator::Union,
            ));
        }
        children.push(ctx.button_group(buttons).named(&format!("{salt}.actions")));
    }
    vec![crate::inspector::disclosure(
        ctx,
        &salt,
        grana_i18n::object::combine(language),
        open,
        children,
    )]
}
