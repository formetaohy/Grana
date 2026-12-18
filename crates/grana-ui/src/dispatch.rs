use glam::Vec2;

use crate::edit::{Edit, Outcome};
use crate::element::{Axis, Content, Interaction, Phase, Pointer};
use crate::hit;
use crate::input::{Button, Key as InputKey};
use crate::node::NodeId;
use crate::ui::Ui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Finish {
    Submit,
    Write,
    Cancel,
}

fn primary_dragging<A: Clone>(ui: &Ui<A>) -> bool {
    ui.input.button(Button::Primary).down
}

impl<A: Clone> Ui<A> {
    pub(crate) fn dispatch(&mut self) {
        if self.input.cancelled() {
            if let Some(press) = self.press {
                self.pointer_events(press, Phase::Cancel);
            }
            self.press = None;
            self.drag = None;
            self.edit_drag = false;
            self.scrollbar = None;
        }
        if self.edit.is_some_and(|edit| !self.inside_modal(edit)) {
            self.finish_edit(Finish::Write);
        }
        self.hover_scrollbars();
        if self.drag_scrollbar() {
            self.wheel();
            if self.edit.is_some() {
                self.field_keys();
            } else {
                self.keys();
            }
            return;
        }
        let pointer = self.pointer;
        let hover = self
            .inside
            .then(|| hit::resolve(&self.hits, pointer).map(|hit| hit.node))
            .flatten();
        let hover_changed = hover != self.hover;
        if hover_changed {
            if !primary_dragging(self)
                && let Some(previous) = self.hover
                && matches!(
                    self.tree.nodes[previous].interaction,
                    Interaction::Pointer { .. }
                )
            {
                self.pointer_events(previous, Phase::Leave);
            }
            if let Some(previous) = self.hover {
                self.wake_hover_chain(previous);
            }
            if let Some(node) = hover {
                self.wake_hover_chain(node);
            }
            self.hover = hover;
        }
        if let Some(node) = self.hover {
            let content_cursor = crate::widget::cursor(&self.tree.nodes[node].content);
            if let Some(cursor) = self.tree.nodes[node].cursor.or(content_cursor) {
                self.cursor = cursor;
            }
            if matches!(
                self.tree.nodes[node].content,
                Content::Segment(_) | Content::Tabs(_)
            ) {
                let content = &self.tree.nodes[node].content;
                let rect = self.tree.nodes[node].rect;
                let index = crate::widget::segment::cell_at(content, rect, pointer, &mut self.text);
                let thumb = index.map_or(0, |index| index.min(u8::MAX as usize) as u8);
                if thumb != self.tree.nodes[node].runtime.thumb {
                    self.tree.nodes[node].runtime.thumb = thumb;
                    self.wake_animation(node);
                }
            }
        }
        let primary = self.input.button(Button::Primary);
        let press_pointer = self
            .input
            .press_position(Button::Primary)
            .unwrap_or(pointer);
        let release_pointer = self
            .input
            .release_position(Button::Primary)
            .unwrap_or(pointer);
        let editing = self.edit;
        if primary.pressed
            && let Some(node) = editing
            && self.tree.nodes[node].rect.contains(press_pointer)
        {
            self.edit_press(node, press_pointer);
        } else if primary.pressed {
            if let Some(previous) = self.press {
                self.wake_animation(previous);
            }
            self.press = hit::resolve(&self.hits, press_pointer).map(|hit| hit.node);
            if let Some(node) = self.press {
                self.wake_animation(node);
            }
            self.press_at = press_pointer;
            self.drag = None;
            self.focus_visible = false;
            self.dismiss_popups();
        } else if primary.down && self.edit_drag && self.input.delta() != Vec2::ZERO {
            self.edit_drag_to(pointer);
        }
        if primary.down
            && let Some(press) = self.press
            && self.drag.is_none()
            && (pointer - self.press_at).length() > crate::ui::CLICK_SLOP
        {
            self.drag = Some(press);
            self.wake_animation(press);
        }
        self.drag_values();
        self.drag_gesture();
        if primary.down
            && (primary.pressed || self.input.delta() != Vec2::ZERO)
            && let Some(press) = self.press
        {
            self.pointer_events(
                press,
                if primary.pressed {
                    Phase::Down
                } else {
                    Phase::Move
                },
            );
        }
        if !primary.down
            && (hover_changed || self.input.delta() != Vec2::ZERO)
            && let Some(node) = hover
            && matches!(
                self.tree.nodes[node].interaction,
                Interaction::Pointer { .. }
            )
        {
            self.pointer_events(node, Phase::Hover);
        }
        if primary.released {
            let released = hit::resolve(&self.hits, release_pointer).map(|hit| hit.node);
            if let Some(press) = self.press {
                self.wake_animation(press);
                let dragged = self.drag == Some(press);
                let toggle = matches!(
                    self.tree.nodes[press].interaction,
                    Interaction::Toggle { .. }
                );
                let switch = toggle
                    && match &self.tree.nodes[press].content {
                        Content::Toggle(content) => {
                            let rect = self.tree.nodes[press].rect;
                            crate::widget::toggle::switch_rect(content, rect, &self.theme.metrics)
                                .contains(self.press_at)
                        }
                        _ => false,
                    };
                let segment = dragged
                    && matches!(
                        self.tree.nodes[press].content,
                        Content::Segment(_) | Content::Tabs(_)
                    );
                let clicked = self.drag.is_none()
                    && released.is_none_or(|hover| hover == press)
                    && !self.edit_drag;
                if dragged && switch {
                    self.commit_toggle(press);
                } else if segment {
                    self.commit_segment(press);
                } else if clicked || (dragged && toggle) {
                    self.activate(press);
                }
                self.pointer_events(press, Phase::Up);
            }
            self.press = None;
            self.drag = None;
            self.edit_drag = false;
        }
        self.wheel();
        if self.edit.is_some() {
            self.field_keys();
        } else {
            self.keys();
        }
    }

    fn wheel(&mut self) {
        let wheel = self.input.wheel();
        if wheel == Vec2::ZERO {
            return;
        }
        let pointer = self.pointer;
        let Some(node) = hit::resolve_scroll(&self.hits, pointer).map(|hit| hit.node) else {
            return;
        };
        if let Some(top) = hit::top(&self.hits, pointer)
            && top.layer > self.tree.nodes[node].layer.index()
        {
            return;
        }
        let amount = match self.tree.nodes[node].scroll_axis() {
            Axis::Column => -wheel.y,
            Axis::Row => -wheel.x - wheel.y,
        };
        if amount == 0.0 {
            return;
        }
        if let Some(scroll) = self.tree.nodes[node].scroll.as_mut() {
            scroll.scroll_by(amount * 42.0);
        }
        self.tree.nodes[node].paint_dirty = true;
        self.tree.invalidate_arrange(node);
        self.wake_scroll(node);
        self.animating = true;
    }

    fn bar_at(
        &self,
        pointer: Vec2,
    ) -> Option<(NodeId, crate::scroll::Bar, crate::scroll::ScrollState)> {
        let top = hit::top(&self.hits, pointer).map_or(0, |hit| hit.layer);
        self.tree
            .scrolls
            .iter()
            .filter_map(|id| {
                let node = self.tree.nodes.get(*id)?;
                if !node.visible || node.rect.is_empty() || node.layer.index() < top {
                    return None;
                }
                let scroll = node.scroll?;
                node.scroll_spec?;
                if scroll.limit() <= 0.0 || !node.clip.contains(pointer) {
                    return None;
                }
                let bar = crate::scroll::bar(node.rect, node.scroll_axis(), scroll);
                bar.hit.contains(pointer).then_some((*id, bar, scroll))
            })
            .max_by(|left, right| {
                left.1
                    .thumb
                    .contains(self.pointer)
                    .cmp(&right.1.thumb.contains(self.pointer))
            })
    }

    fn hover_scrollbars(&mut self) {
        let pointer = self.pointer;
        let hovered = self
            .inside
            .then(|| self.bar_at(pointer))
            .flatten()
            .map(|(id, _, _)| id);
        let mut wake = Vec::new();
        for id in &self.tree.scrolls {
            let Some(node) = self.tree.nodes.get_mut(*id) else {
                continue;
            };
            let Some(scroll) = node.scroll.as_mut() else {
                continue;
            };
            let hover = hovered == Some(*id);
            if scroll.hover != hover {
                scroll.hover = hover;
                wake.push(*id);
            }
        }
        for id in wake {
            self.wake_scroll(id);
        }
    }

    fn drag_scrollbar(&mut self) -> bool {
        let pointer = self.pointer;
        let primary = self.input.button(Button::Primary);
        if primary.pressed {
            self.scrollbar = None;
        }
        if primary.pressed
            && let Some((node, bar, scroll)) = self.bar_at(pointer)
        {
            let offset = if bar.thumb.contains(pointer) {
                scroll.offset
            } else {
                bar.offset(pointer, scroll.limit())
            };
            if primary.down {
                self.scrollbar = Some((node, pointer, offset));
            }
            self.press = None;
            self.drag = None;
            self.scroll_to(node, offset);
            return true;
        }
        let Some((node, from, offset)) = self.scrollbar else {
            return false;
        };
        if !primary.down {
            self.scrollbar = None;
            return primary.released;
        }
        if let Some(scroll) = self.tree.nodes[node].scroll {
            let axis = self.tree.nodes[node].scroll_axis();
            let bar = crate::scroll::bar(self.tree.nodes[node].rect, axis, scroll);
            let delta = match axis {
                Axis::Column => pointer.y - from.y,
                Axis::Row => pointer.x - from.x,
            };
            let travel = bar.travel();
            let scale = if travel > 0.0 {
                scroll.limit() / travel
            } else {
                0.0
            };
            self.scroll_to(node, offset + delta * scale);
        }
        true
    }

    fn scroll_to(&mut self, node: NodeId, offset: f32) {
        let Some(scroll) = self.tree.nodes[node].scroll.as_mut() else {
            return;
        };
        let value = offset.clamp(0.0, scroll.limit());
        scroll.offset = value;
        scroll.target = value;
        scroll.velocity = 0.0;
        self.tree.nodes[node].paint_dirty = true;
        self.tree.invalidate_arrange(node);
        self.wake_scroll(node);
        self.animating = true;
    }

    fn drag_gesture(&mut self) {
        let Some(id) = self.drag else {
            return;
        };
        let delta = self.input.delta();
        let action = match &self.tree.nodes[id].interaction {
            Interaction::Drag { axis, handler } => {
                let amount = match axis {
                    Axis::Row => delta.x,
                    Axis::Column => delta.y,
                };
                if amount == 0.0 {
                    return;
                }
                handler(amount)
            }
            Interaction::DragVector { handler } => {
                if delta == Vec2::ZERO {
                    return;
                }
                handler(delta)
            }
            _ => return,
        };
        if let Some(action) = action {
            self.actions.push(action);
        }
    }

    fn drag_values(&mut self) {
        let Some(id) = self.drag.or(self.press) else {
            return;
        };
        if !self.tree.nodes[id].enabled {
            return;
        }
        let dragging = self.drag == Some(id);
        let pressed = self.press == Some(id);
        let pointer = self.pointer;
        let delta = self.input.delta().x;
        let shift = self.input.modifiers().shift;
        let text = &mut self.text;
        let theme = &self.theme;
        let node = &mut self.tree.nodes[id];
        let crate::node::Node {
            content,
            interaction,
            runtime,
            rect,
            ..
        } = node;
        let rect = *rect;
        let mut action = None;
        match interaction {
            Interaction::Slider { action: callback } if pressed => {
                if let Content::Slider(slider) = content {
                    let value = crate::widget::slider::value_at(slider, rect, pointer, text, theme);
                    runtime.drag_value = crate::widget::slider::normalized_value(slider, value);
                    if (value - slider.value).abs() > 1.0e-6 {
                        action = Some(callback(value));
                    }
                }
            }
            Interaction::RangeSlider { action: callback } if pressed => {
                if let Content::RangeSlider(range) = content {
                    let (low, high) = crate::widget::slider::range_at(range, rect, pointer);
                    let span = (*range.range.end() - *range.range.start()).max(1.0e-6);
                    runtime.drag_value = (low - *range.range.start()) / span;
                    runtime.drag_extent = (high - *range.range.start()) / span;
                    if (low - range.start).abs() > 1.0e-6 || (high - range.end).abs() > 1.0e-6 {
                        action = Some(callback(low, high));
                    }
                }
            }
            Interaction::Segment { action: callback } if dragging => {
                let index = crate::widget::segment::cell_at(content, rect, pointer, text);
                if let Some(index) = index
                    && index != crate::widget::segment::selected(content)
                {
                    action = Some(callback(index));
                }
            }
            Interaction::Toggle { .. } if dragging => {
                if let Content::Toggle(toggle) = content {
                    let switch = crate::widget::toggle::switch_rect(toggle, rect, &theme.metrics);
                    runtime.drag_value = if switch.contains(self.press_at) {
                        crate::widget::toggle::drag_value(switch, pointer)
                    } else {
                        crate::widget::toggle::normalized(toggle)
                    };
                }
            }
            Interaction::Color { action: callback } if pressed => {
                if let Content::ColorPicker(picker) = content {
                    let color = picker.color;
                    if let Some((picked, hue)) = crate::widget::color::pick(
                        rect,
                        color,
                        runtime.value.value,
                        runtime.seeded,
                        pointer,
                    ) {
                        runtime.value.snap(hue);
                        runtime.seeded = true;
                        if (picked[0] - color[0]).abs()
                            + (picked[1] - color[1]).abs()
                            + (picked[2] - color[2]).abs()
                            > 1.0e-6
                        {
                            action = Some(callback(picked));
                        }
                    }
                }
            }
            Interaction::DragValue {
                speed,
                action: callback,
            } if dragging => {
                if let Content::DragValue(drag) = content
                    && delta != 0.0
                {
                    let scale = if shift { 0.1 } else { 1.0 };
                    action = Some(callback(drag.value + delta * *speed * scale));
                }
            }
            _ => {}
        }
        if let Some(action) = action {
            self.actions.push(action);
        }
    }

    fn wake_hover_chain(&mut self, node: NodeId) {
        let mut current = Some(node);
        while let Some(id) = current {
            if !self.tree.nodes.contains_key(id) {
                return;
            }
            self.wake_animation(id);
            current = self.tree.nodes[id].parent;
        }
    }

    fn pointer_events(&mut self, node: NodeId, phase: Phase) {
        let action = {
            let node = &self.tree.nodes[node];
            if let Interaction::Pointer { handler } = &node.interaction {
                let position = match phase {
                    Phase::Down => self
                        .input
                        .press_position(Button::Primary)
                        .unwrap_or(self.pointer),
                    Phase::Move | Phase::Hover | Phase::Up | Phase::Leave | Phase::Cancel => {
                        self.pointer
                    }
                };
                let delta = match phase {
                    Phase::Down | Phase::Cancel => Vec2::ZERO,
                    Phase::Move | Phase::Hover | Phase::Up | Phase::Leave => self.input.delta(),
                };
                handler(Pointer {
                    position,
                    delta,
                    phase,
                    button: Button::Primary,
                    modifiers: self.input.modifiers(),
                    rect: node.rect,
                })
            } else {
                None
            }
        };
        if let Some(action) = action {
            self.actions.push(action);
        }
    }

    pub fn close_popups(&mut self) {
        for popup in self.popup_anchors.values().copied().collect::<Vec<_>>() {
            if self.tree.nodes[popup].runtime.open {
                self.set_popup(popup, false);
            }
        }
    }

    fn dismiss_popups(&mut self) {
        let pointer = self.pointer;
        let pressed = self.press;
        let open = self
            .popup_anchors
            .iter()
            .filter(|(_, id)| self.tree.nodes[**id].runtime.open)
            .map(|(anchor, id)| (*anchor, *id))
            .collect::<Vec<_>>();
        for (anchor, popup) in open {
            if pressed == self.tree.node_at(anchor) {
                continue;
            }
            let inside = self.tree.nodes[popup].rect.contains(pointer)
                || pressed.is_some_and(|node| is_inside(&self.tree, popup, node));
            if !inside {
                self.set_popup(popup, false);
            }
        }
    }

    fn activate(&mut self, node: NodeId) {
        let key = self.tree.nodes[node].key;
        if let Some(&popup) = self.popup_anchors.get(&key)
            && popup != node
        {
            let open = !self.tree.nodes[popup].runtime.open;
            self.set_popup(popup, open);
            self.focus = Some(node);
            return;
        }
        if matches!(self.tree.nodes[node].interaction, Interaction::Field { .. }) {
            if self.edit != Some(node) {
                self.begin_edit(node, true);
            }
            self.focus = Some(node);
            return;
        }
        if matches!(
            self.tree.nodes[node].content,
            Content::Segment(_) | Content::Tabs(_)
        ) {
            let content = &self.tree.nodes[node].content;
            let rect = self.tree.nodes[node].rect;
            let pointer = self.pointer;
            let index = crate::widget::segment::cell_at(content, rect, pointer, &mut self.text);
            if let Some(index) = index
                && let Interaction::Segment { action } = &self.tree.nodes[node].interaction
            {
                let action = action(index);
                self.close_ancestor_popup(node);
                self.actions.push(action);
            }
            self.focus = Some(node);
            return;
        }
        let action = match &self.tree.nodes[node].interaction {
            Interaction::Press(action) => Some(action.clone()),
            Interaction::Toggle { action } => {
                let value = match &self.tree.nodes[node].content {
                    Content::Toggle(toggle) => toggle.value,
                    Content::Checkbox(checkbox) => checkbox.value,
                    _ => false,
                };
                Some(action(!value))
            }
            _ => None,
        };
        if let Some(action) = action {
            self.close_ancestor_popup(node);
            self.actions.push(action);
        }
        self.focus = Some(node);
    }

    fn commit_toggle(&mut self, node: NodeId) {
        if !self.tree.nodes[node].enabled {
            return;
        }
        let current = match &self.tree.nodes[node].content {
            Content::Toggle(toggle) => toggle.value,
            _ => return,
        };
        let value = self.tree.nodes[node].runtime.drag_value >= 0.5;
        self.tree.nodes[node].runtime.commit = Some(if value { 1.0 } else { 0.0 });
        let action = if value != current {
            if let Interaction::Toggle { action } = &self.tree.nodes[node].interaction {
                Some(action(value))
            } else {
                None
            }
        } else {
            None
        };
        if let Some(action) = action {
            self.close_ancestor_popup(node);
            self.actions.push(action);
        }
        self.focus = Some(node);
    }

    fn commit_segment(&mut self, node: NodeId) {
        let rect = self.tree.nodes[node].rect;
        let index = {
            let content = &self.tree.nodes[node].content;
            crate::widget::segment::cell_at(content, rect, self.pointer, &mut self.text)
        };
        if let Some(index) = index {
            self.tree.nodes[node].runtime.commit = Some(index as f32);
        }
    }

    fn close_ancestor_popup(&mut self, node: NodeId) {
        let mut current = Some(node);
        while let Some(id) = current {
            if let Some(spec) = self.tree.nodes[id].popup_spec {
                if !spec.persistent {
                    self.set_popup(id, false);
                }
                return;
            }
            current = self.tree.nodes[id].parent;
        }
    }

    fn set_popup(&mut self, node: NodeId, open: bool) {
        self.tree.nodes[node].runtime.open = open;
        self.tree.nodes[node].paint_dirty = true;
        self.tree.invalidate_layout(node);
    }

    pub(crate) fn begin_edit(&mut self, node: NodeId, at_pointer: bool) {
        if self.edit != Some(node) {
            self.finish_edit(Finish::Write);
        }
        let (value, multiline, select_all) = match &self.tree.nodes[node].content {
            Content::Field(field) => (field.value.clone(), field.multiline, field.select_all),
            _ => return,
        };
        let key = self.tree.nodes[node].key;
        let mut edit = if multiline {
            Edit::multiline(key.id(), &value, self.time)
        } else {
            Edit::new(key.id(), &value, self.time)
        };
        if select_all {
            edit.select_all(self.time);
        } else if at_pointer {
            let Content::Field(field) = &self.tree.nodes[node].content else {
                return;
            };
            let rect = self.tree.nodes[node].rect;
            let preedit = self.preedit.clone();
            let caret = crate::widget::field::caret_at(
                &edit,
                preedit.as_deref(),
                field.style,
                field.multiline,
                rect,
                self.pointer,
                &mut self.text,
            );
            edit.place(caret, false, self.time);
            edit.click(self.pointer, self.time);
        }
        self.tree.nodes[node].runtime.edit = Some(edit);
        self.edit = Some(node);
        self.focus = Some(node);
        self.focus_visible = false;
        self.input.clear_preedit();
        self.wake_animation(node);
    }

    fn edit_press(&mut self, node: NodeId, at: Vec2) {
        let Content::Field(field) = &self.tree.nodes[node].content else {
            return;
        };
        let (style, multiline) = (field.style, field.multiline);
        let rect = self.tree.nodes[node].rect;
        let extend = self.input.modifiers().shift;
        let time = self.time;
        let pointer = at;
        let preedit = self.preedit.clone();
        let Some(edit) = self.tree.nodes[node].runtime.edit.as_mut() else {
            return;
        };
        let caret = crate::widget::field::caret_at(
            edit,
            preedit.as_deref(),
            style,
            multiline,
            rect,
            pointer,
            &mut self.text,
        );
        edit.place(caret, extend, time);
        let clicks = edit.click(pointer, time);
        match clicks {
            2 => {
                let (start, end) = edit.word(caret);
                edit.select((start, end), time);
            }
            3 => edit.select_all(time),
            _ => {}
        }
        self.edit_drag = clicks == 1;
        self.focus = Some(node);
        self.focus_visible = false;
    }

    fn edit_drag_to(&mut self, pointer: Vec2) {
        let Some(node) = self.edit else {
            return;
        };
        let Content::Field(field) = &self.tree.nodes[node].content else {
            return;
        };
        let (style, multiline) = (field.style, field.multiline);
        let rect = self.tree.nodes[node].rect;
        let time = self.time;
        let preedit = self.preedit.clone();
        let Some(edit) = self.tree.nodes[node].runtime.edit.as_mut() else {
            return;
        };
        let caret = crate::widget::field::caret_at(
            edit,
            preedit.as_deref(),
            style,
            multiline,
            rect,
            pointer,
            &mut self.text,
        );
        edit.place(caret, true, time);
    }

    fn field_keys(&mut self) {
        let Some(node) = self.edit else {
            return;
        };
        let live = matches!(
            &self.tree.nodes[node].interaction,
            Interaction::Field {
                commit: None,
                submit: Some(_),
                ..
            }
        );
        let finish = {
            let Some(edit) = self.tree.nodes[node].runtime.edit.as_mut() else {
                self.edit = None;
                return;
            };
            match edit.poll(&self.input, self.clipboard.as_mut(), self.time) {
                Some(Outcome::Commit) => Some(Finish::Submit),
                Some(Outcome::Advance) => Some(Finish::Write),
                Some(Outcome::Cancel) => Some(Finish::Cancel),
                None => {
                    let primary = self.input.button(Button::Primary);
                    if primary.pressed
                        && !self.tree.nodes[node].rect.contains(self.pointer)
                        && !live
                    {
                        Some(Finish::Write)
                    } else {
                        None
                    }
                }
            }
        };
        let Some(finish) = finish else {
            return;
        };
        self.finish_edit(finish);
        if finish == Finish::Write
            && self
                .input
                .keys()
                .iter()
                .any(|event| event.pressed && !event.repeat && event.key == Some(InputKey::Tab))
        {
            let forward = !self.input.modifiers().shift;
            if self.advance_focus(forward) {
                self.focus_visible = true;
            }
        }
    }

    pub(crate) fn finish_edit(&mut self, finish: Finish) {
        let Some(node) = self.edit else {
            return;
        };
        let text = self.tree.nodes[node]
            .runtime
            .edit
            .take()
            .map_or_else(String::new, |edit| edit.text().to_string());
        self.edit = None;
        self.input.clear_preedit();
        let action = match &self.tree.nodes[node].interaction {
            Interaction::Field {
                commit,
                submit,
                cancel,
            } => match finish {
                Finish::Submit => submit
                    .as_ref()
                    .or(commit.as_ref())
                    .map(|apply| apply(&text)),
                Finish::Write => commit.as_ref().map(|apply| apply(&text)),
                Finish::Cancel => cancel.as_ref().map(|apply| apply()),
            },
            _ => None,
        };
        if let Some(action) = action {
            self.actions.push(action);
        }
    }

    fn keys(&mut self) {
        let modifiers = self.input.modifiers();
        let keys = self
            .input
            .keys()
            .iter()
            .filter(|event| event.pressed && !event.repeat)
            .filter_map(|event| event.key)
            .collect::<Vec<_>>();
        if keys.contains(&InputKey::Tab) {
            if self.advance_focus(!modifiers.shift) {
                self.focus_visible = true;
            }
            return;
        }
        if keys.contains(&InputKey::Escape) {
            if self.popup_open_any() {
                self.close_popups();
            } else if self.modal.is_none() {
                self.close_popups();
                self.focus = None;
                self.focus_visible = false;
            } else {
                self.dismiss = true;
            }
            return;
        }
        let focused = self.focus.filter(|node| {
            self.tree.nodes.get(*node).is_some_and(|node| node.visible) && self.inside_modal(*node)
        });
        for key in &keys {
            if !matches!(key, InputKey::PageUp | InputKey::PageDown) {
                continue;
            }
            let held = focused.is_some_and(|node| accepts(&self.tree.nodes[node].content, *key));
            if !held {
                self.scroll_keys(focused, *key);
            }
        }
        let Some(node) = focused else {
            return;
        };
        for key in keys {
            let Some(direction) = step(key) else {
                continue;
            };
            if self.adjust(node, key, direction) {
                self.focus_visible = true;
            }
        }
        if self.focus_visible
            && self.input.keys().iter().any(|event| {
                event.pressed
                    && !event.repeat
                    && matches!(event.key, Some(InputKey::Enter | InputKey::Space))
            })
        {
            self.activate(node);
        }
    }

    fn scroll_keys(&mut self, anchor: Option<NodeId>, key: InputKey) {
        let Some(node) = anchor
            .or(self.hover)
            .filter(|node| self.inside_modal(*node))
        else {
            return;
        };
        let Some(scroller) = self.scroll_ancestor(node) else {
            return;
        };
        let Some(scroll) = self.tree.nodes[scroller].scroll else {
            return;
        };
        let direction = match key {
            InputKey::PageUp => -1.0,
            _ => 1.0,
        };
        let amount = scroll.viewport.max(24.0) * 0.9 * direction;
        self.scroll_to(scroller, scroll.target + amount);
    }

    fn scroll_ancestor(&self, node: NodeId) -> Option<NodeId> {
        let mut current = Some(node);
        while let Some(id) = current {
            let entry = &self.tree.nodes[id];
            if entry.scroll_spec.is_some() {
                return Some(id);
            }
            current = entry.parent;
        }
        None
    }

    fn adjust(&mut self, node: NodeId, key: InputKey, direction: f32) -> bool {
        match &self.tree.nodes[node].content {
            Content::Slider(slider) => {
                let value = match key {
                    InputKey::Home => *slider.range.start(),
                    InputKey::End => *slider.range.end(),
                    InputKey::PageUp => crate::widget::slider::step(slider, 1.0, true),
                    InputKey::PageDown => crate::widget::slider::step(slider, -1.0, true),
                    _ => crate::widget::slider::step(slider, direction, false),
                };
                if (value - slider.value).abs() <= 1.0e-6 {
                    return true;
                }
                if let Interaction::Slider { action } = &self.tree.nodes[node].interaction {
                    let action = action(value);
                    self.actions.push(action);
                }
                true
            }
            Content::RangeSlider(range) => {
                let (start, end) = match key {
                    InputKey::Home => (*range.range.start(), range.end),
                    InputKey::End => (range.start, *range.range.end()),
                    InputKey::PageUp => crate::widget::slider::range_step(range, 1.0, true),
                    InputKey::PageDown => crate::widget::slider::range_step(range, -1.0, true),
                    _ => crate::widget::slider::range_step(range, direction, false),
                };
                if (start - range.start).abs() <= 1.0e-6 && (end - range.end).abs() <= 1.0e-6 {
                    return true;
                }
                if let Interaction::RangeSlider { action } = &self.tree.nodes[node].interaction {
                    let action = action(start, end);
                    self.actions.push(action);
                }
                true
            }
            Content::Segment(_) | Content::Tabs(_) => {
                let content = &self.tree.nodes[node].content;
                let index = match key {
                    InputKey::Home => 0,
                    InputKey::End => crate::widget::segment::options_len(content).saturating_sub(1),
                    _ => crate::widget::segment::step_index(content, direction as isize),
                };
                if index == crate::widget::segment::selected(content) {
                    return true;
                }
                if let Interaction::Segment { action } = &self.tree.nodes[node].interaction {
                    let action = action(index);
                    self.actions.push(action);
                }
                true
            }
            Content::DragValue(drag) => {
                let value = match key {
                    InputKey::PageUp => crate::widget::slider::drag_step(drag, 1.0, true),
                    InputKey::PageDown => crate::widget::slider::drag_step(drag, -1.0, true),
                    InputKey::Home | InputKey::End => return true,
                    _ => crate::widget::slider::drag_step(drag, direction, false),
                };
                if let Interaction::DragValue { action, .. } = &self.tree.nodes[node].interaction {
                    let action = action(value);
                    self.actions.push(action);
                }
                true
            }
            _ => false,
        }
    }
}

fn traverses(content: &Content) -> bool {
    matches!(
        content,
        Content::Slider(_)
            | Content::RangeSlider(_)
            | Content::Segment(_)
            | Content::Tabs(_)
            | Content::DragValue(_)
    )
}

fn step(key: InputKey) -> Option<f32> {
    match key {
        InputKey::Left | InputKey::Down => Some(-1.0),
        InputKey::Right | InputKey::Up => Some(1.0),
        InputKey::Home | InputKey::End | InputKey::PageUp | InputKey::PageDown => Some(0.0),
        _ => None,
    }
}

pub(crate) fn accepts(content: &Content, key: InputKey) -> bool {
    traverses(content) && step(key).is_some()
}

pub(crate) fn is_inside<A>(tree: &crate::tree::Tree<A>, root: NodeId, node: NodeId) -> bool {
    let mut current = Some(node);
    while let Some(id) = current {
        if id == root {
            return true;
        }
        current = tree.nodes[id].parent;
    }
    false
}
