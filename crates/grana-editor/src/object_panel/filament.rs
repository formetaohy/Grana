use super::*;

pub(super) fn controls<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
) -> Vec<Element<'a, Message>> {
    let Some(set) = state.scene.objects.get(id) else {
        return Vec::new();
    };
    if !state.access.author() || set.kind() != ObjectKind::Filaments {
        return Vec::new();
    }
    let language = ctx.language();
    let armed = state
        .workspace
        .filament
        .is_some_and(|editor| editor.set == id);
    let label = if armed {
        grana_i18n::common::done(language)
    } else if set.detected() == 0 {
        grana_i18n::object::draw_filaments(language)
    } else {
        grana_i18n::object::edit_filaments(language)
    };
    let role = if armed {
        Role::Tonal
    } else {
        Role::SurfaceHigh
    };
    let message = if armed {
        Message::DisarmFilament
    } else {
        Message::ArmFilament(id)
    };
    let mut children = vec![
        view::button_with(ctx, label, role, Length::Fill)
            .named(&format!("object.{}.filament.edit", id.raw()))
            .press(message),
    ];
    let has_spines = state.scene.objects.iter().any(|candidate| {
        candidate
            .provenance()
            .spines()
            .is_some_and(|(source, _)| source == id)
    });
    if !has_spines && set.detected() > 0 {
        children.push(
            view::button_with(
                ctx,
                grana_i18n::object::detect_spines(language),
                Role::Filled,
                Length::Fill,
            )
            .named(&format!("object.{}.spines.detect", id.raw()))
            .press(Message::Command(Command::DetectSpines(id))),
        );
    }
    children
}

pub(super) fn branches<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
    time: u32,
) -> Vec<Element<'a, Message>> {
    let Some(set) = state.scene.objects.get(id) else {
        return Vec::new();
    };
    if set.kind() != ObjectKind::Filaments {
        return Vec::new();
    }
    let editor = state.workspace.filament.filter(|editor| editor.set == id);
    let selected_index = state
        .scene
        .selection()
        .and_then(|selection| match selection.item {
            Item::Object(object) if selection.set == id => set
                .frame_handle(time)
                .and_then(|frame| frame.index_of(object)),
            _ => None,
        })
        .or_else(|| {
            editor
                .and_then(|editor| editor.object)
                .filter(|index| *index < set.object_count(time))
        });
    let Some(index) = selected_index else {
        return Vec::new();
    };
    let Some(handle) = set.frame_handle(time) else {
        return Vec::new();
    };
    let Some(frame) = handle.resident_frame() else {
        return Vec::new();
    };
    let ObjectFrame::Filaments(filaments) = frame else {
        return Vec::new();
    };
    let Some(object_id) = filaments.id(index) else {
        return Vec::new();
    };
    let Some(branches) = filaments.skeletons()[index].branches() else {
        return Vec::new();
    };
    let language = ctx.language();
    let unit = grana_measure::Unit::length(state.scene.space()).suffix();
    let selected_branch = state
        .workspace
        .filament_branch
        .filter(|(set_id, branch_object, _)| *set_id == id && *branch_object == object_id)
        .map(|(_, _, branch)| branch);
    let mut rows = Vec::new();
    for (branch_index, branch) in branches.branches().iter().enumerate() {
        let label = if branch.root() {
            grana_i18n::object::root_branch(language).to_string()
        } else {
            grana_i18n::object::branch_label(language, branch_index)
        };
        let text = format!("{label} · {:.2} {unit}", branch.length());
        let checked = selected_branch == Some(branch_index);
        rows.push(
            view::menu_row(
                ctx,
                &format!("object.{}.branch.{branch_index}", id.raw()),
                &text,
                checked,
                Some(Message::SelectFilamentBranch {
                    set: id,
                    object: object_id,
                    branch: branch_index,
                }),
            )
            .width(Length::Fill),
        );
    }
    vec![
        view::section_header(ctx, grana_i18n::object::branches(language), None),
        grana_ui::column().gap(2.0).children(rows),
    ]
}
