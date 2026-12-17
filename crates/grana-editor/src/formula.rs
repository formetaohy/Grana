use glam::Vec2;
use grana_ui::{
    Align, Axis, BuildContext, Edges, Element, Icon, Key, Layer, Length, Level, Rect, Role,
    TextStyle,
};

use crate::message::Message;
use crate::state::View;
use crate::view;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    full: Rect,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let Some(sheet) = state.workspace.formula.as_ref() else {
        return Vec::new();
    };
    let open = sheet.open;
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let authoring = state.access.author();
    let width = (full.width() - 64.0).clamp(420.0, 620.0);
    let height = (full.height() - 96.0).clamp(300.0, 520.0);
    let Some(frame) = crate::dialog::sheet(
        ctx,
        full,
        Key::new("formula.dialog"),
        open,
        Vec2::new(width, height),
    ) else {
        return Vec::new();
    };
    let backdrop = crate::dialog::scrim(
        ctx,
        full,
        "formula.scrim",
        open,
        Layer::Hud,
        Some(Message::CancelFormula),
    );
    let Some(set) = state.scene.objects.get(sheet.set) else {
        return vec![backdrop];
    };
    let table = state
        .measure
        .table()
        .filter(|_| state.measure.set() == Some(sheet.set));
    let columns = table
        .map(|table| {
            table
                .columns()
                .iter()
                .map(|column| column.key().to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let key = sheet.key.trim();
    let name_ok = !sheet.label.trim().is_empty();
    let duplicate = set
        .formula_columns()
        .iter()
        .any(|formula| formula.key() == key)
        || set
            .external_columns()
            .iter()
            .any(|column| column.key() == key)
        || columns.iter().any(|column| column == key);
    let key_ok = grana_scene::valid_key(key) && !duplicate;
    let parsed = grana_measure::Formula::parse(sheet.expression.trim());
    let missing = parsed
        .as_ref()
        .ok()
        .filter(|_| !columns.is_empty())
        .and_then(|formula| {
            formula
                .keys()
                .iter()
                .find(|dependency| !columns.contains(dependency))
                .cloned()
        });
    let valid = authoring && name_ok && key_ok && parsed.is_ok() && missing.is_none();
    let touched = !sheet.label.trim().is_empty()
        || !sheet.key.trim().is_empty()
        || !sheet.expression.trim().is_empty();
    let error = if !touched {
        None
    } else if !key_ok {
        Some(match duplicate {
            true => grana_i18n::measure::formula_error(
                language,
                &grana_i18n::Fault::FormulaDuplicate {
                    key: key.to_string(),
                }
                .text(language),
            ),
            false => grana_i18n::measure::formula_error(
                language,
                &grana_i18n::Fault::FormulaKey {
                    key: key.to_string(),
                }
                .text(language),
            ),
        })
    } else if let Err(error) = &parsed {
        Some(grana_i18n::measure::formula_error(
            language,
            &error.to_string(),
        ))
    } else if let Some(dependency) = &missing {
        Some(grana_i18n::measure::formula_error(
            language,
            &grana_i18n::Fault::FormulaMissing {
                key: dependency.clone(),
            }
            .text(language),
        ))
    } else if !name_ok {
        Some(grana_i18n::measure::formula_error(
            language,
            &grana_i18n::Fault::FormulaExpression {
                detail: "a formula column carries a name".to_string(),
            }
            .text(language),
        ))
    } else {
        None
    };
    let head = grana_ui::row()
        .width(Length::Fill)
        .align(Align::Center)
        .children([
            view::card_title(
                ctx,
                Icon::Table,
                grana_i18n::measure::formula_title(language),
                None,
            )
            .width(Length::Fill),
            view::icon_button(
                ctx,
                "formula.close",
                Icon::Close,
                28.0,
                Role::SurfaceHigh,
                grana_i18n::common::close(language),
                Message::CancelFormula,
            ),
        ]);
    let label_style = TextStyle::new(theme.label_font(), palette.on_surface_variant());
    let field_style = TextStyle::new(theme.font(Level::Body), palette.on_surface());
    let mono_style = TextStyle::new(theme.font(Level::Monospace), palette.on_surface());
    let mut children: Vec<Element<'a, Message>> = vec![head];
    if !set.formula_columns().is_empty() {
        let mut rows = Vec::with_capacity(set.formula_columns().len());
        for (index, formula) in set.formula_columns().iter().enumerate() {
            let remove = view::icon_button(
                ctx,
                &format!("formula.remove.{index}"),
                Icon::Trash,
                26.0,
                Role::SurfaceHigh,
                grana_i18n::measure::remove_formula(language),
                Message::RemoveFormulaColumn(index),
            )
            .enabled(authoring);
            let label = grana_chart::describe::column(
                language,
                &grana_measure::Column::new(
                    formula.label(),
                    formula.key(),
                    grana_measure::Unit::Count,
                    3,
                ),
            );
            rows.push(
                grana_ui::row().gap(8.0).align(Align::Center).children([
                    grana_ui::text(label, field_style).width(Length::Fixed(120.0)),
                    grana_ui::text(
                        format!("{} = {}", formula.key(), formula.expression()),
                        TextStyle::new(theme.font(Level::Monospace), palette.on_surface())
                            .truncating(),
                    )
                    .width(Length::Fill),
                    remove,
                ]),
            );
        }
        children.push(
            grana_ui::column()
                .gap(4.0)
                .children(rows)
                .key(Key::new("formula.list"))
                .scroll(Axis::Column, Length::Fixed(110.0), None)
                .clipped(),
        );
    } else {
        children.push(view::caption(
            ctx,
            grana_i18n::measure::formula_none(language),
        ));
    }
    let name_error = touched && !name_ok;
    children.push(
        grana_ui::row().gap(8.0).align(Align::Center).children([
            grana_ui::text(grana_i18n::measure::formula_name(language), label_style)
                .width(Length::Fixed(110.0)),
            grana_ui::widget::text_field(
                &sheet.label,
                field_style,
                (width - 180.0).max(120.0),
                false,
            )
            .key(Key::new("formula.name"))
            .select_all()
            .enabled(authoring)
            .error(name_error)
            .on_commit(|text: &str| Message::SetFormulaName(text.to_string())),
        ]),
    );
    children.push(
        grana_ui::row().gap(8.0).align(Align::Center).children([
            grana_ui::text(grana_i18n::measure::formula_key(language), label_style)
                .width(Length::Fixed(110.0)),
            grana_ui::widget::text_field(&sheet.key, mono_style, (width - 180.0).max(120.0), false)
                .key(Key::new("formula.column"))
                .select_all()
                .enabled(authoring)
                .error(touched && !key_ok)
                .on_commit(|text: &str| Message::SetFormulaKey(text.to_string())),
        ]),
    );
    children.push(
        grana_ui::row().gap(8.0).align(Align::Center).children([
            grana_ui::text(
                grana_i18n::measure::formula_expression(language),
                label_style,
            )
            .width(Length::Fixed(110.0)),
            grana_ui::widget::text_field(
                &sheet.expression,
                mono_style,
                (width - 180.0).max(120.0),
                false,
            )
            .key(Key::new("formula.expression"))
            .select_all()
            .enabled(authoring)
            .error(error.is_some())
            .on_commit(|text: &str| Message::SetFormulaExpression(text.to_string())),
        ]),
    );
    if let Some(error) = &error {
        children.push(grana_ui::text(
            error.clone(),
            TextStyle::new(theme.font(Level::Caption), palette.error()),
        ));
    }
    if !columns.is_empty() {
        let mut list = columns.join(", ");
        list.truncate(720);
        children.push(view::caption(
            ctx,
            &format!("{}: {list}", grana_i18n::measure::formula_columns(language)),
        ));
    }
    let actions = grana_ui::row()
        .width(Length::Fill)
        .gap(8.0)
        .align(Align::Center)
        .justify(Align::End)
        .children([
            view::button_with(
                ctx,
                grana_i18n::common::cancel(language),
                Role::SurfaceHigh,
                Length::Fixed(110.0),
            )
            .named("formula.cancel")
            .press(Message::CancelFormula),
            view::button_with(
                ctx,
                grana_i18n::measure::add_formula(language),
                Role::Filled,
                Length::Fixed(130.0),
            )
            .named("formula.apply")
            .enabled(valid)
            .press(Message::ApplyFormula),
        ]);
    children.push(actions);
    let sheet_element = grana_ui::column()
        .padding(Edges::all(20.0))
        .gap(10.0)
        .background(frame.surface)
        .clipped()
        .children(children)
        .at(frame.rect)
        .layer(Layer::Popup)
        .blocks_pointer()
        .modal();
    vec![backdrop, sheet_element]
}
