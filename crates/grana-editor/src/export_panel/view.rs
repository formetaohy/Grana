use grana_session::{Command, Export};
use grana_ui::{BuildContext, Element, Icon, Role};

use crate::message::Message;
use crate::state::View;

const WIDTHS: [u32; 5] = [0, 1280, 1920, 2560, 3840];

pub(super) fn sections<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let export = state.export;
    let viewport = state.stage.viewport();
    let stage_width = viewport.width().max(1.0);
    let stage_height = viewport.height().max(1.0);
    let width_labels = WIDTHS
        .iter()
        .map(|width| match *width {
            0 => grana_i18n::export::native_screen(language).to_string(),
            width => grana_i18n::export::image_width(language, width),
        })
        .collect::<Vec<_>>();
    let width_index = WIDTHS
        .iter()
        .position(|width| *width == export.image)
        .unwrap_or(0);
    let width_combo = super::combo(
        ctx,
        "export.width",
        width_index,
        &width_labels,
        move |index| match WIDTHS.get(index) {
            Some(width) => Message::SetExport(Export {
                image: *width,
                movie: *width,
                transparent: export.transparent,
            }),
            None => Message::Noop,
        },
    );
    let width = if export.image == 0 {
        (stage_width * ctx.scale()).round().max(1.0) as u32
    } else {
        export.image
    };
    let height = (width as f32 * stage_height / stage_width).round().max(1.0) as u32;
    let detail = format!("{width} × {height}");
    let width_row = super::form_row(ctx, grana_i18n::export::width(language), width_combo);
    let transparent = grana_ui::widget::toggle_row(
        ctx.theme(),
        grana_i18n::export::transparent(language),
        export.transparent,
    )
    .named("export.transparent")
    .on_toggle(move |value| {
        Message::SetExport(Export {
            transparent: value,
            ..export
        })
    });
    let still_buttons = vec![
        super::action(
            ctx,
            "export.image.save",
            grana_i18n::export::save_image(language),
            Role::Filled,
            open,
            Message::Command(Command::SaveSnapshot),
        ),
        super::action(
            ctx,
            "export.image.figure",
            grana_i18n::export::save_figure(language),
            Role::Tonal,
            open,
            Message::Command(Command::SaveFigure),
        ),
    ];
    let stills = super::action_group(ctx, "export.stills", still_buttons);
    let frames = state.io.frames;
    let ready = open && frames > 0;
    let motion_buttons = vec![
        super::action(
            ctx,
            "export.movie.mp4",
            grana_i18n::export::export_movie(language),
            Role::Filled,
            ready,
            Message::Command(Command::ExportMovie { transparent: false }),
        ),
        super::action(
            ctx,
            "export.movie.mov",
            grana_i18n::export::export_transparent(language),
            Role::Tonal,
            ready,
            Message::Command(Command::ExportMovie { transparent: true }),
        ),
        super::action(
            ctx,
            "export.sequence.all",
            grana_i18n::export::export_sequence(language),
            Role::Tonal,
            ready,
            Message::Command(Command::ExportSequence),
        ),
    ];
    let motion = super::action_group(ctx, "export.motion", motion_buttons);
    vec![
        super::card(
            ctx,
            "export.image",
            Icon::Camera,
            grana_i18n::export::view(language),
            Some(&detail),
            vec![width_row, transparent, stills],
        ),
        super::card(
            ctx,
            "export.movie",
            Icon::Film,
            grana_i18n::export::movie(language),
            Some(&grana_i18n::export::frame_count(language, frames)),
            vec![motion],
        ),
    ]
}
