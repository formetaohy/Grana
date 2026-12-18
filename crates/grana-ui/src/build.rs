use std::ops::RangeInclusive;

use crate::color::Color;
use crate::content::HistogramProfile;
use crate::element::{Element, Key, Length, text};
use crate::geometry::{Band, Corners, Edges};
use crate::icon::{Icon, IconStyle};
use crate::motion::Motion;
use crate::style::Surface;
use crate::text::TextStyle;
use crate::theme::{Role, TypeStyle};
use crate::ui::BuildContext;
use crate::widget;

impl<'a, A> BuildContext<'a, A> {
    pub fn text<'e>(&self, value: impl Into<String>, style: TextStyle) -> Element<'e, A> {
        text(value, style)
    }

    pub fn icon<'e>(
        &self,
        symbol: Icon,
        size: f32,
        color: Color,
        style: IconStyle,
    ) -> Element<'e, A> {
        widget::icon(symbol, size, color, style)
    }

    pub fn surface<'e>(&self, surface: Surface) -> Element<'e, A> {
        Element::column().background(surface)
    }

    pub fn button<'e>(&self, label: &str, role: Role) -> Element<'e, A> {
        widget::button(self.theme(), label, role)
    }

    pub fn button_width<'e>(&self, label: &str, role: Role, width: Length) -> Element<'e, A> {
        widget::button_width(self.theme(), label, role, width)
    }

    pub fn button_enabled<'e>(
        &self,
        label: &str,
        role: Role,
        width: Length,
        enabled: bool,
    ) -> Element<'e, A> {
        widget::button_enabled(self.theme(), label, role, width, enabled)
    }

    pub fn action_button<'e>(&self, symbol: Icon, label: &str, role: Role) -> Element<'e, A> {
        widget::action_button(self.theme(), symbol, label, role)
    }

    pub fn button_group<'e>(
        &self,
        buttons: impl IntoIterator<Item = Element<'e, A>>,
    ) -> Element<'e, A> {
        widget::button_group(self.theme(), buttons)
    }

    pub fn button_group_with_selection<'e>(
        &self,
        buttons: impl IntoIterator<Item = (Element<'e, A>, bool)>,
    ) -> Element<'e, A> {
        widget::button_group_with_selection(self.theme(), buttons)
    }

    pub fn button_group_grid<'e>(
        &self,
        columns: usize,
        buttons: impl IntoIterator<Item = Element<'e, A>>,
    ) -> Element<'e, A> {
        widget::button_group_grid(self.theme(), columns, buttons)
    }

    pub fn icon_button<'e>(
        &self,
        symbol: Icon,
        size: f32,
        role: Role,
        tooltip: &str,
    ) -> Element<'e, A> {
        widget::icon_button(symbol, size, role, tooltip)
    }

    pub fn split_button<'e>(&self, spec: widget::Split<'_, A>) -> Element<'e, A>
    where
        A: Clone,
    {
        widget::split_button(self.theme(), spec)
    }

    pub fn field<'e>(
        &self,
        value: &str,
        style: TextStyle,
        width: f32,
        multiline: bool,
    ) -> Element<'e, A> {
        widget::text_field(value, style, width, multiline)
    }

    pub fn slider<'e>(
        &self,
        label: Option<&str>,
        value: f32,
        range: RangeInclusive<f32>,
        logarithmic: bool,
        readout: &str,
    ) -> Element<'e, A> {
        widget::slider_readout(self.theme(), label, value, range, logarithmic, readout)
    }

    pub fn slider_sized<'e>(
        &self,
        label: Option<&str>,
        value: f32,
        range: RangeInclusive<f32>,
        logarithmic: bool,
        width: Length,
    ) -> Element<'e, A> {
        widget::slider_sized(self.theme(), label, value, range, logarithmic, width)
    }

    pub fn range_slider<'e>(
        &self,
        start: f32,
        end: f32,
        range: RangeInclusive<f32>,
        gradient: &[Color],
        histogram: Option<HistogramProfile>,
    ) -> Element<'e, A> {
        widget::range_slider(start, end, range, gradient, histogram)
    }

    pub fn drag_value<'e>(&self, value: f32, decimals: usize) -> Element<'e, A> {
        widget::drag_value(self.theme(), value, decimals)
    }

    pub fn progress<'e>(&self, fraction: f32, width: f32) -> Element<'e, A> {
        widget::progress(fraction, width)
    }

    pub fn gradient_bar<'e>(&self, colors: &[Color], height: f32) -> Element<'e, A> {
        widget::gradient_bar(colors, height)
    }

    pub fn toggle<'e>(&self, value: bool) -> Element<'e, A> {
        widget::toggle(self.theme(), value)
    }

    pub fn toggle_row<'e>(&self, label: &str, value: bool) -> Element<'e, A> {
        widget::toggle_row(self.theme(), label, value)
    }

    pub fn checkbox<'e>(&self, label: &str, value: bool) -> Element<'e, A> {
        widget::checkbox(self.theme(), label, value)
    }

    pub fn segmented<'e>(&self, options: &[&str], selected: usize) -> Element<'e, A> {
        widget::segmented(self.theme(), options, selected)
    }

    pub fn segmented_fill<'e>(&self, options: &[&str], selected: usize) -> Element<'e, A> {
        widget::segmented_fill(self.theme(), options, selected)
    }

    pub fn tabs<'e>(&self, options: &[&str], selected: usize) -> Element<'e, A> {
        widget::tabs(self.theme(), options, selected)
    }

    pub fn caption<'e>(&self, text: &str) -> Element<'e, A> {
        widget::caption(self.theme(), text)
    }

    pub fn weak<'e>(&self, text: &str) -> Element<'e, A> {
        widget::weak(self.theme(), text)
    }

    pub fn badge<'e>(&self, label: &str, tint: Color) -> Element<'e, A> {
        widget::badge(label, tint)
    }

    pub fn labelled<'e>(&self, label: &str, value: &str) -> Element<'e, A> {
        widget::labelled(self.theme(), label, value)
    }

    pub fn loading<'e>(&self) -> Element<'e, A> {
        widget::loading(self.theme().metrics.spinner)
    }

    pub fn color_swatch<'e>(&self, color: [f32; 3], size: f32) -> Element<'e, A> {
        widget::color_swatch(color, size)
    }

    pub fn color_picker<'e>(&self, color: [f32; 3]) -> Element<'e, A> {
        widget::color_picker(color)
    }

    pub fn color_field<'e>(
        &self,
        key: Key,
        color: [f32; 3],
        popup_width: f32,
        action: impl Fn([f32; 3]) -> A + 'static,
    ) -> Element<'e, A> {
        widget::color_field(key, color, popup_width, action)
    }

    pub fn label_style(&self) -> TextStyle {
        TextStyle::new(
            self.theme().label_font(),
            self.theme().palette.on_surface_variant,
        )
    }

    pub fn font(&self, level: crate::theme::Level) -> TypeStyle {
        self.theme().font(level)
    }

    pub fn action_row<'e>(
        &self,
        symbol: Icon,
        label: &str,
        shortcut: Option<&str>,
    ) -> Element<'e, A> {
        widget::action_row(self.theme(), symbol, label, shortcut)
    }

    pub fn disclosure_row<'e>(
        &self,
        symbol: Icon,
        label: &str,
        detail: &str,
        open: bool,
        angle: f32,
        band: Band,
    ) -> Element<'e, A> {
        widget::disclosure_row(self.theme(), symbol, label, detail, open, angle, band)
    }

    pub fn menu_row<'e>(&self, label: &str, checked: bool) -> Element<'e, A> {
        widget::menu_row(self.theme(), label, checked)
    }

    pub fn card<'e>(
        &self,
        role: Role,
        padding: Edges,
        gap: f32,
        children: impl IntoIterator<Item = Element<'e, A>>,
    ) -> Element<'e, A> {
        widget::card(self.theme(), role, padding, gap, children)
    }

    pub fn group_card<'e>(
        &self,
        slot: (usize, usize),
        active: bool,
        padding: Edges,
        gap: f32,
        children: impl IntoIterator<Item = Element<'e, A>>,
    ) -> Element<'e, A> {
        widget::group_card(self.theme(), slot, active, padding, gap, children)
    }

    pub fn group_surface(&self, slot: (usize, usize), active: bool) -> Surface {
        widget::group_surface(self.theme(), slot, active)
    }

    pub fn card_title<'e>(
        &self,
        symbol: Icon,
        title: &str,
        detail: Option<&str>,
    ) -> Element<'e, A> {
        widget::card_title(self.theme(), symbol, title, detail)
    }

    pub fn section_header<'e>(&self, title: &str, detail: Option<&str>) -> Element<'e, A> {
        widget::section_header(self.theme(), title, detail)
    }

    pub fn form_row<'e>(&self, width: f32, label: &str, content: Element<'e, A>) -> Element<'e, A> {
        widget::form_row(self.theme(), width, label, content)
    }

    pub fn field_label<'e>(&self, label: &str) -> Element<'e, A> {
        widget::field_label(self.theme(), label)
    }

    pub fn progress_row<'e>(&self, label: &str) -> Element<'e, A> {
        widget::progress_row(self.theme(), label)
    }

    pub fn task_progress<'e>(&self, label: &str, fraction: f32, width: f32) -> Element<'e, A> {
        widget::task_progress(self.theme(), label, fraction, width)
    }

    pub fn list_tile<'e>(
        &self,
        symbol: Icon,
        title: &str,
        detail: Option<&str>,
        trailing: impl IntoIterator<Item = Element<'e, A>>,
        enabled: bool,
    ) -> Element<'e, A> {
        widget::list_tile(self.theme(), symbol, title, detail, trailing, enabled)
    }

    pub fn combo<'e>(
        &self,
        key: Key,
        width: Length,
        popup_width: f32,
        labels: &[String],
        selected: usize,
        message: impl Fn(usize) -> A + 'static,
    ) -> Element<'e, A> {
        widget::combo(
            self.theme(),
            key,
            width,
            popup_width,
            labels,
            selected,
            message,
        )
    }

    pub fn disclosure<'e>(
        &mut self,
        key: Key,
        title: &str,
        open: bool,
        action: A,
    ) -> Element<'e, A> {
        let angle = self.animate(
            key.then("arrow").id(),
            if open { 1.0 } else { 0.0 },
            Motion::spatial_fast(),
        );
        let corners = Corners::all(self.theme().metrics.corner_sm());
        widget::disclosure(self.theme(), title, angle)
            .key(key)
            .press(action)
            .focus_ring(corners)
            .cursor(crate::input::Cursor::Pointing)
    }

    pub fn empty_state<'e>(&self, symbol: Icon, title: &str) -> Element<'e, A> {
        widget::empty_state(self.theme(), symbol, title)
    }
}
