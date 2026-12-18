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
    if !matches!(
        set.kind(),
        ObjectKind::Spots | ObjectKind::Surfaces | ObjectKind::Filaments | ObjectKind::Cells
    ) {
        return Vec::new();
    }
    let language = ctx.language();
    let salt = format!("object.{}.labeling", id.raw());
    let key = Key::new(&salt);
    let open = state.workspace.disclosures.is_open(key);
    let mut children = Vec::new();
    if open {
        let time = state.scene.time();
        let mut selected = state
            .scene
            .selections()
            .iter()
            .filter(|selection| selection.set == id)
            .filter_map(|selection| match selection.item {
                Item::Object(object) => Some(object),
                Item::Track(_) => None,
            })
            .collect::<Vec<_>>();
        selected.sort_unstable();
        selected.dedup();
        let column = set.manual_label_column();
        let categories = column.and_then(|column| column.categories()).unwrap_or(&[]);
        if categories.is_empty() {
            children.push(view::weak(
                ctx,
                grana_i18n::object::select_to_label(language),
            ));
        } else {
            let current = selected
                .iter()
                .map(|object| column.and_then(|column| column.code(*object)))
                .collect::<Vec<_>>();
            let active = current
                .first()
                .copied()
                .flatten()
                .filter(|code| current.iter().all(|held| *held == Some(*code)));
            let mut buttons = Vec::with_capacity(categories.len());
            for (index, name) in categories.iter().enumerate() {
                let code = index as u32;
                let role = if active == Some(code) {
                    Role::Tonal
                } else {
                    Role::SurfaceHigh
                };
                let enabled = !selected.is_empty();
                let message = if enabled {
                    Message::Command(Command::SetManualLabel {
                        set: id,
                        time,
                        objects: selected.clone(),
                        label: Some(code),
                    })
                } else {
                    Message::Noop
                };
                buttons.push(
                    view::button_with(ctx, name, role, Length::Fill)
                        .named(&format!("{salt}.assign.{index}"))
                        .enabled(enabled)
                        .press(message),
                );
            }
            children.push(
                ctx.button_group_grid(2, buttons)
                    .named(&format!("{salt}.categories")),
            );
        }
        let name = state
            .workspace
            .label_name
            .get(&id)
            .map(String::as_str)
            .unwrap_or("");
        let theme = *ctx.theme();
        let field_style = TextStyle::new(theme.font(Level::Body), theme.palette.on_surface());
        let field_width = (width - 112.0).max(120.0);
        let field = grana_ui::widget::text_field(name, field_style, field_width, false)
            .key(Key::new(format!("{salt}.name")))
            .on_commit({
                let set = id;
                move |text: &str| Message::SetLabelName {
                    set,
                    text: text.to_string(),
                }
            });
        let add = view::button(
            ctx,
            grana_i18n::object::add_label(language),
            Role::SurfaceHigh,
        )
        .named(&format!("{salt}.add"))
        .enabled(!name.trim().is_empty())
        .press(Message::AddManualLabel { set: id });
        children.push(
            grana_ui::row()
                .gap(6.0)
                .align(Align::Center)
                .children([field, add]),
        );
        if !selected.is_empty() && column.is_some() {
            children.push(
                view::button(
                    ctx,
                    grana_i18n::object::clear_label(language),
                    Role::SurfaceHigh,
                )
                .named(&format!("{salt}.clear"))
                .press(Message::Command(Command::SetManualLabel {
                    set: id,
                    time,
                    objects: selected,
                    label: None,
                })),
            );
        }
    }
    vec![crate::inspector::disclosure(
        ctx,
        &salt,
        grana_i18n::object::manual_labels(language),
        open,
        children,
    )]
}
