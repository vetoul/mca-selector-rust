use super::*;

#[path = "field_canvas.rs"]
mod field_canvas;
#[path = "native_input.rs"]
mod native_input;
#[path = "script_colors.rs"]
mod script_colors;
#[path = "text_edit.rs"]
mod text_edit;
#[path = "text_lines.rs"]
mod text_lines;

use field_canvas::Geometry;
use text_edit::{Buffer, Caret};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Field {
    Query,
    Radius,
    RuleValue,
    RuleQuery,
    Find(field_search::Target),
    Changes,
    ChangeValue,
    DraftCommand,
    Sections,
    Name,
    Value,
    BitWidth,
    TagIndex,
    NewName,
    NewValue,
    Jump,
    Height,
    MapColor,
    Channel(usize),
    Offset(usize),
    ProcessThreads,
    WriteThreads,
    MaxLoadedFiles,
    Highlight(usize),
    Hue(usize),
    Low,
    High,
    OverlayData,
}

impl Field {
    fn input(self, text: &str) -> std::borrow::Cow<'_, str> {
        // Dropping separators from a spreadsheet row could turn two values
        // into one valid but very different offset. Keep the boundary visible.
        // One character beyond the limit is enough to reject an oversized paste.
        let bounded = || text.chars().take(text_edit::LINE_LIMIT + 1);
        if matches!(self, Self::Offset(_)) && bounded().any(char::is_control) {
            bounded()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
                .into()
        } else {
            text.into()
        }
    }

    fn multiline(self) -> bool {
        matches!(
            self,
            Self::Query
                | Self::RuleQuery
                | Self::Changes
                | Self::ChangeValue
                | Self::DraftCommand
                | Self::OverlayData
        )
    }
}

pub(super) struct Editing {
    pub(super) field: Field,
    original: String,
    prior_script: Option<(ScriptTarget, Arc<script_files::Snapshot>)>,
    buffer: Buffer,
    geometry: Geometry,
    colors: std::cell::RefCell<script_colors::Colors>,
    dragging: bool,
    column: Option<usize>,
}

impl Editing {
    pub(super) fn composing(&self) -> bool {
        self.buffer.marked.is_some()
    }

    pub(super) fn accepts_repeat(&self, key: &Keystroke) -> bool {
        // Leave composition and character entry to the native input handler.
        if self.buffer.marked.is_some() {
            return true;
        }
        match key.key.as_str() {
            "enter" => key.modifiers.shift && !key.modifiers.control && self.field.multiline(),
            "escape" => false,
            "f" | "n" | "o" | "s" => !key.modifiers.control,
            _ => true,
        }
    }
}

impl Studio {
    fn text(&mut self, kind: Field) -> &mut String {
        match kind {
            Field::Find(target) => &mut self.field_search[target as usize].text,
            Field::RuleValue => self.builder.as_mut().expect("open rule editor").value_mut(),
            Field::RuleQuery => self
                .builder
                .as_mut()
                .and_then(|b| b.query.as_mut())
                .expect("open draft query"),
            Field::Query => &mut self.filter.query,
            Field::Radius => &mut self.filter.radius,
            Field::Changes => &mut self.tools.fields,
            Field::DraftCommand => self
                .changes
                .as_mut()
                .and_then(field_editor::Draft::command_mut)
                .expect("open field command"),
            Field::ChangeValue => self
                .changes
                .as_mut()
                .expect("open field editor")
                .value_mut(),
            Field::Sections => &mut self.tools.sections,
            Field::Name => &mut self.tags.name,
            Field::Value => &mut self.tags.value,
            Field::BitWidth => &mut self.tags.bits,
            Field::TagIndex => &mut self.tags.index,
            Field::NewName => &mut self.tags.new_name,
            Field::NewValue => &mut self.tags.new_value,
            Field::OverlayData => &mut self.map.data,
            Field::Low => &mut self.map.low,
            Field::High => &mut self.map.high,
            Field::ProcessThreads => &mut self.processing.process,
            Field::WriteThreads => &mut self.processing.write,
            Field::MaxLoadedFiles => &mut self.processing.files,
            Field::MapColor => &mut self.map.style.color,
            Field::Offset(i) => {
                &mut self.offset_draft.as_mut().expect("open offset editor").text[i]
            }
            Field::Channel(i) => {
                &mut self.color_picker.as_mut().expect("open color picker").text[i]
            }
            Field::Highlight(i) => &mut self.map.style.tints[i],
            Field::Hue(i) => &mut self.map.hues.as_mut().expect("custom hues enabled")[i],
            Field::Jump => &mut self.map.jump,
            Field::Height => &mut self.height_picker.text,
        }
    }

    pub(super) fn edit(&mut self, field: Field) {
        // A click from the preceding frame can outlive the field it targets.
        if matches!(field, Field::Channel(_)) != self.color_picker.is_some()
            || matches!(field, Field::Offset(_)) != self.offset_draft.is_some()
        {
            return;
        }
        match field {
            Field::RuleValue => {
                let Some(draft) = self.builder.as_mut().filter(|b| b.shows_value()) else {
                    return;
                };
                draft.finish_value();
            }
            Field::RuleQuery if self.builder.as_ref().is_none_or(|b| b.query.is_none()) => return,
            Field::ChangeValue
                if !self
                    .changes
                    .as_ref()
                    .is_some_and(field_editor::Draft::editing_value) =>
            {
                return;
            }
            Field::DraftCommand
                if self
                    .changes
                    .as_ref()
                    .and_then(field_editor::Draft::command)
                    .is_none() =>
            {
                return;
            }
            _ => {}
        }
        if field == Field::Height {
            self.height_picker.text = self.height.to_string();
        }
        let original = self.text(field).clone();
        self.editing = Some(Editing {
            field,
            buffer: Buffer::selected(&original),
            original,
            prior_script: None,
            geometry: Geometry::default(),
            colors: Default::default(),
            dragging: false,
            column: None,
        });
    }

    /// Used only for a synchronous validation of the current command.
    pub(super) fn correct_assignment(&mut self, span: std::ops::Range<usize>) {
        self.edit(Field::Changes);
        self.highlight_assignment(span);
    }

    pub(super) fn highlight_assignment(&mut self, span: std::ops::Range<usize>) {
        if let Some(edit) = &mut self.editing {
            edit.buffer.caret = Caret::select(span);
        }
    }

    // Use the normal text buffer so the whole picker choice is one undo
    // step and Escape can restore the exact draft from before the choice.
    pub(super) fn insert_choice(
        &mut self,
        field: Field,
        span: std::ops::Range<usize>,
        input: &str,
    ) -> anyhow::Result<()> {
        self.edit(field);
        let Some(mut edit) = self.editing.take_if(|edit| edit.field == field) else {
            return Ok(());
        };
        edit.buffer.caret = Caret::select(span);
        let result = edit
            .buffer
            .insert(self.text(field), None, input, true, false, None);
        self.editing = Some(edit);
        result.map_err(|max| {
            anyhow::anyhow!(
                tr("Input exceeds {max} characters").replace("{max}", &formatted(max as u64))
            )
        })
    }

    fn script_target(&self, field: Field) -> Option<ScriptTarget> {
        match field {
            Field::Query => Some(ScriptTarget::Filter),
            Field::Changes => Some(ScriptTarget::Change),
            Field::OverlayData
                if self.map.overlay.metric == mca_selector::overlay::Metric::Script =>
            {
                Some(ScriptTarget::Overlay)
            }
            _ => None,
        }
    }

    // Empty script drafts still support New and Open. An ordinary query
    // or assignment in the same field must never dispatch a script command.
    pub(super) fn editing_script(&self, field: Field) -> Option<ScriptTarget> {
        self.script_target(field).filter(|&target| {
            target == ScriptTarget::Overlay
                || self
                    .script_field(target)
                    .trim_start()
                    .starts_with("Script:")
        })
    }

    pub(super) fn new_script_field(&mut self, target: ScriptTarget) {
        let (field, start) = match target {
            ScriptTarget::Filter => (Field::Query, "Script: "),
            ScriptTarget::Change => (Field::Changes, "Script: "),
            ScriptTarget::Overlay => (Field::OverlayData, ""),
        };
        // Keep the replaced expression as the Escape target until focus changes.
        self.edit(field);
        *self.text(field) = start.to_owned();
        if let Some(editor) = &mut self.editing {
            editor.prior_script = self.scripts.clean[target as usize]
                .take()
                .map(|file| (target, file));
            editor.buffer.caret.go(start.len(), false);
        }
    }

    fn field_value(&self, kind: Field) -> (&'static str, &String) {
        match kind {
            Field::Find(target) => ("field-search", &self.field_search[target as usize].text),
            Field::RuleValue => (
                "rule-value",
                self.builder.as_ref().expect("open rule editor").value(),
            ),
            Field::Query => ("query", &self.filter.query),
            Field::RuleQuery => (
                "rule-query",
                self.builder
                    .as_ref()
                    .and_then(|b| b.query.as_ref())
                    .expect("open draft query"),
            ),
            Field::Radius => ("radius", &self.filter.radius),
            Field::Changes => ("fields", &self.tools.fields),
            Field::DraftCommand => (
                "field-command",
                self.changes
                    .as_ref()
                    .and_then(field_editor::Draft::command)
                    .expect("open field command"),
            ),
            Field::ChangeValue => (
                "change-value",
                self.changes.as_ref().expect("open field editor").value(),
            ),
            Field::Sections => ("sections", &self.tools.sections),
            Field::Name => ("tag-name", &self.tags.name),
            Field::Value => ("tag-value", &self.tags.value),
            Field::BitWidth => ("tag-width", &self.tags.bits),
            Field::TagIndex => ("tag-index", &self.tags.index),
            Field::NewName => ("new-tag-name", &self.tags.new_name),
            Field::NewValue => ("new-tag-value", &self.tags.new_value),
            Field::OverlayData => ("overlay-data", &self.map.data),
            Field::Low => ("low", &self.map.low),
            Field::High => ("high", &self.map.high),
            Field::Hue(i) => (
                if i == 0 { "low-hue" } else { "high-hue" },
                self.gradient
                    .field(self.map.hues.as_ref().expect("custom hues enabled"), i),
            ),
            Field::ProcessThreads => ("process-threads", &self.processing.process),
            Field::WriteThreads => ("write-threads", &self.processing.write),
            Field::MaxLoadedFiles => ("max-loaded-files", &self.processing.files),
            Field::MapColor => ("low-detail-color", &self.map.style.color),
            Field::Offset(i) => (
                ["paste-x", "paste-y", "paste-z"][i],
                &self.offset_draft.as_ref().expect("open offset editor").text[i],
            ),
            Field::Channel(i) => (
                [
                    "channel-red",
                    "channel-green",
                    "channel-blue",
                    "channel-alpha",
                ][i],
                &self.color_picker.as_ref().expect("open color picker").text[i],
            ),
            Field::Highlight(i) => (
                ["chunk-tint", "region-tint", "paste-tint"][i],
                &self.map.style.tints[i],
            ),
            Field::Jump => ("jump", &self.map.jump),
            Field::Height => ("terrain-height", &self.height_picker.text),
        }
    }

    // Keep an active input together with its heading and primary actions.
    pub(super) fn reveal_input(&self, group: Div, kind: Field, panel: &ScrollHandle) -> Div {
        let Some(edit) = self.editing.as_ref().filter(|e| e.field == kind) else {
            return group;
        };
        let geometry = edit.geometry.clone();
        let caret = edit.buffer.caret;
        let panel = panel.clone();
        group.on_children_prepainted(move |rows, win, _| {
            if let [heading, field, actions, ..] = rows.as_slice() {
                geometry.reveal(&panel, caret, *field, Some((*heading, *actions)), win);
            }
        })
    }

    pub(super) fn entry(&self, cx: &mut Context<Self>, kind: Field) -> impl IntoElement + use<> {
        let (id, value) = self.field_value(kind);
        let active = self.editing.as_ref().filter(|v| v.field == kind);
        let mut field = div()
            .id(id)
            .anchor_scroll(
                active
                    .filter(|_| kind != Field::Low)
                    .and(self.jump_anchor.clone()),
            )
            .cursor_text()
            .min_w_0()
            .px_2()
            .py_2()
            .min_h(px(36.))
            .rounded_md()
            .bg(rgb(BASE))
            .border_1()
            .border_color(rgb(
                if matches!(kind, Field::Channel(_)) && color_picker::channel(value).is_none()
                    || matches!(kind, Field::Offset(i) if self.offset_draft.as_ref().is_some_and(|draft| draft.value(i).is_err())) {
                    0xff998c
                } else if active.is_some() {
                    ACCENT
                } else {
                    EDGE
                },
            ))
            .font_family("Consolas")
            .text_size(px(13.));
        if let Some(edit) = active {
            field = field
                .on_mouse_down(MouseButton::Left, cx.listener(Self::field_press))
                .on_mouse_move(cx.listener(Self::field_drag))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::field_release))
                .on_mouse_up_out(MouseButton::Left, cx.listener(Self::field_release))
                .child(field_canvas::active_field(
                    value,
                    edit,
                    self.editing_script(kind).is_some(),
                    self.focus.clone(),
                    cx.entity(),
                    // The query and change editors reveal their controls as a group.
                    (kind == Field::OverlayData)
                        .then(|| self.panel_scroll(ScrollPanel::View).clone()),
                ));
        } else {
            field = field.on_click(
                cx.listener(move |this, _, win, cx| this.act(Action::Edit(kind), win, cx)),
            );
            if kind == Field::RuleValue
                && let Some(path) = self
                    .builder
                    .as_ref()
                    .and_then(rule_builder::Builder::rule_path)
            {
                // Keep the filename visible. On focus the ordinary input
                // restores the complete path, including any dimension.
                let start = path.char_indices().rev().nth(159).map_or(0, |(i, _)| i);
                let mut text = path[start..].replace(['\r', '\n', '\t'], " ");
                if start != 0 {
                    text.insert(0, '…');
                }
                return field.child(div().truncate().text_ellipsis_start().child(text));
            }
            let end = value
                .char_indices()
                .nth(160)
                .map_or(value.len(), |(i, _)| i);
            let mut text = value[..end].replace(['\r', '\n', '\t'], " ");
            if text.is_empty() && kind == Field::ProcessThreads {
                text = tr("Auto").into();
            }
            if kind == Field::Height {
                text = self
                    .height_picker
                    .preview
                    .unwrap_or(self.height)
                    .to_string();
            } else if end < value.len() {
                text.push('…');
            }
            // Let users review combined conditions and assignments before
            // running them. Keep long scripts from displacing the actions.
            let preview = if matches!(kind, Field::Query | Field::Changes | Field::OverlayData) {
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .line_height(px(18.))
                    .line_clamp(3)
                    .text_ellipsis()
            } else {
                div().truncate()
            };
            field = field.child(preview.child(text));
        }
        field
    }

    fn input_result(
        &mut self,
        result: Result<(), usize>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(max) = result {
            self.status =
                tr("Input exceeds {max} characters").replace("{max}", &formatted(max as u64));
            self.error = true;
        } else {
            if let Some(Field::Find(target)) = self.editing.as_ref().map(|edit| edit.field) {
                self.refresh_fields(target);
            }
            win.notify_text_input_changed(&self.focus);
        }
        cx.notify();
    }

    fn submit(&mut self, mut edit: Editing, shift: bool, win: &mut Window, cx: &mut Context<Self>) {
        match edit.field {
            Field::Find(target) => {
                // Keep the active search visible to the same stale-click
                // checks used by a mouse selection. Dispatch ends the edit.
                self.editing = Some(edit);
                if let Some(action) = self.field_search[target as usize].selected(target) {
                    self.act(action, win, cx);
                }
            }
            Field::Height => {
                if let Some(y) = self.height_picker.parsed() {
                    self.act(Action::Height(y - self.height), win, cx);
                } else {
                    edit.buffer.caret = Caret::select(0..self.height_picker.text.len());
                    self.editing = Some(edit);
                    cx.notify();
                }
            }
            Field::Query | Field::Radius => {
                self.act(Action::Filter(filter_panel::Purpose::Select), win, cx)
            }
            Field::RuleQuery => {
                self.editing = Some(edit);
                self.act(Action::Rules(rule_builder::Edit::Update), win, cx);
            }
            Field::DraftCommand => {
                self.editing = Some(edit);
                self.act(Action::Fields(field_editor::Edit::Update), win, cx);
            }
            Field::Changes => {
                self.act(Action::Job(Command::Change(ChangeScope::Selected)), win, cx)
            }
            Field::ProcessThreads | Field::WriteThreads | Field::MaxLoadedFiles => {
                self.act(Action::Map(Control::SaveThreads), win, cx)
            }
            Field::RuleValue => {
                if let Some(draft) = &mut self.builder {
                    draft.finish_value();
                }
            }
            Field::Offset(_)
            | Field::Channel(_)
            | Field::MapColor
            | Field::Highlight(_)
            | Field::ChangeValue
            | Field::Sections => {}
            Field::Name => {
                if self
                    .inspector
                    .as_ref()
                    .is_some_and(|e| e.rename_needed(&self.tags.name))
                {
                    self.act(Action::Tag(Tool::Rename), win, cx)
                }
            }
            Field::BitWidth => {
                let overlap = self.inspector.as_ref().is_some_and(Editor::overlap);
                self.act(Action::Tag(Tool::Split(overlap)), win, cx);
            }
            Field::TagIndex => self.act(Action::Tag(Tool::Jump), win, cx),
            Field::NewName
                if self
                    .inspector
                    .as_ref()
                    .is_some_and(Editor::creation_has_value) =>
            {
                self.edit(Field::NewValue);
                cx.notify();
            }
            Field::NewName | Field::NewValue => self.act(Action::Tag(Tool::Create), win, cx),
            Field::Value => {
                if self.inspector.as_ref().is_some_and(Editor::can_set) {
                    self.act(Action::Tag(Tool::Set), win, cx)
                }
            }
            Field::Low | Field::High | Field::Hue(_) | Field::OverlayData => {
                self.act(Action::Map(Control::Apply), win, cx)
            }
            Field::Jump => self.act(Action::Map(Control::Go { zoom_in: shift }), win, cx),
        }
    }

    pub(super) fn type_key(&mut self, k: &Keystroke, win: &mut Window, cx: &mut Context<Self>) {
        let Some(mut edit) = self.editing.take() else {
            return;
        };
        // Native composition owns Enter, Escape and navigation until committed.
        if edit.buffer.marked.is_some() {
            self.editing = Some(edit);
            return;
        }
        if let Field::Find(target) = edit.field
            && matches!(
                k.key.as_str(),
                "up" | "down" | "pageup" | "pagedown" | "escape"
            )
        {
            self.editing = Some(edit);
            cx.stop_propagation();
            self.field_key(target, &k.key, win, cx);
            return;
        }
        let ctrl = k.modifiers.control && !k.modifiers.alt;
        let shift = k.modifiers.shift;
        if edit.field == Field::RuleValue && ctrl && !shift && k.key == "f" {
            cx.stop_propagation();
            self.act(Action::FocusPanel(Field::Query), win, cx);
            return;
        }
        if edit.field == Field::RuleQuery && k.key == "escape" {
            cx.stop_propagation();
            self.act(Action::Rules(rule_builder::Edit::Back), win, cx);
            return;
        }
        if edit.field == Field::ChangeValue && ctrl && !shift && k.key == "n" {
            cx.stop_propagation();
            self.act(Action::Fields(field_editor::Edit::Command), win, cx);
            return;
        }
        if edit.field == Field::DraftCommand && k.key == "escape" {
            cx.stop_propagation();
            self.act(Action::Fields(field_editor::Edit::Back), win, cx);
            return;
        }
        if let Some(editor) = &self.inspector {
            if matches!(edit.field, Field::NewName | Field::NewValue) {
                match k.key.as_str() {
                    "escape" | "tab" => {
                        cx.stop_propagation();
                        if k.key == "escape" {
                            self.act(Action::Tag(Tool::Close), win, cx);
                        } else if let Some(next) = editor.creation_tab(Some(edit.field), shift) {
                            self.edit(next);
                        }
                        cx.notify();
                        return;
                    }
                    "enter" if ctrl => {
                        cx.stop_propagation();
                        self.act(Action::Tag(Tool::Create), win, cx);
                        return;
                    }
                    _ => {}
                }
            } else if ctrl && !shift && k.key == "n" && editor.can_create() {
                cx.stop_propagation();
                self.act(Action::Tag(Tool::New), win, cx);
                return;
            }
        }
        if ctrl && !shift && matches!(k.key.as_str(), "n" | "o") {
            let target = self.editing_script(edit.field);
            self.editing = Some(edit);
            if let Some(target) = target {
                cx.stop_propagation();
                let request = if k.key == "n" {
                    script_files::Request::New
                } else {
                    script_files::Request::Load(None)
                };
                self.request_script(target, request, win, cx);
                cx.notify();
            }
            return;
        }
        if ctrl && k.key == "s" {
            let target = self.script_target(edit.field);
            self.editing = Some(edit);
            if let Some(target) = target
                && !self.busy
                && target.body(self.script_field(target)).is_some()
            {
                cx.stop_propagation();
                let action = if shift {
                    Action::SaveScriptAs(target)
                } else {
                    Action::SaveScript(target)
                };
                self.act(action, win, cx);
            }
            return;
        }
        let value = self.text(edit.field);
        if !matches!(k.key.as_str(), "up" | "down") {
            edit.column = None;
        }
        let buffer = &mut edit.buffer;
        let mut result = Ok(());
        let mut changed = false;
        match k.key.as_str() {
            "escape" => {
                *value = edit.original;
                if let Some((target, file)) = edit.prior_script {
                    self.scripts.clean[target as usize] = Some(file);
                }
                return;
            }
            "enter" if shift && !ctrl && edit.field.multiline() => {
                // Handle this once even when the platform supplies a newline
                // to the native input handler after the key event.
                cx.stop_propagation();
                let newline = if value.contains("\r\n") { "\r\n" } else { "\n" };
                result = buffer.insert(value, None, newline, true, false, None);
                changed = true;
            }
            "enter" => {
                cx.stop_propagation();
                self.submit(edit, shift, win, cx);
                return;
            }
            "a" if ctrl => buffer.caret = Caret::select(0..value.len()),
            "c" | "x" if ctrl => {
                let range = buffer.caret.range();
                if !range.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(value[range].to_owned()));
                    if k.key == "x" {
                        buffer.delete(value, false, false);
                        changed = true;
                    }
                }
            }
            "v" if ctrl => {
                if let Some(input) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    result = buffer.insert(
                        value,
                        None,
                        &edit.field.input(&input),
                        edit.field.multiline(),
                        false,
                        None,
                    );
                    changed = true;
                }
            }
            "z" | "y" if ctrl => {
                buffer.history(value, k.key == "y" || shift);
                changed = true;
            }
            "backspace" | "delete" => {
                buffer.delete(value, k.key == "backspace", ctrl);
                changed = true;
            }
            "left" | "right" => buffer.caret.move_by(value, k.key == "left", ctrl, shift),
            "up" | "down" if !ctrl && edit.field.multiline() => {
                let pos =
                    text_lines::vertical(value, buffer.caret.head, k.key == "up", &mut edit.column);
                buffer.caret.go(pos, shift);
            }
            "home" | "end" if !ctrl && edit.field.multiline() => {
                let line = text_lines::current(value, buffer.caret.head);
                buffer.caret.go(
                    if k.key == "home" {
                        line.start
                    } else {
                        line.end
                    },
                    shift,
                );
            }
            "home" | "end" => buffer
                .caret
                .go(if k.key == "home" { 0 } else { value.len() }, shift),
            _ => {
                // Printable characters arrive from the OS via EntityInputHandler.
                self.editing = Some(edit);
                return;
            }
        }
        self.editing = Some(edit);
        if changed {
            self.input_result(result, win, cx);
        } else {
            win.notify_text_selection_changed(&self.focus);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Field, Studio};
    use gpui::{TestAppContext, VisualTestContext};
    use std::sync::Arc;

    #[gpui::test]
    fn field_corrections_replace_only_the_invalid_token(cx: &mut TestAppContext) {
        use super::super::{Action, field_editor::Edit, tr, ui_language};
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let world = super::World::open(temp.path()).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.tools_open = true;
            studio
        });
        let prefix = r#"Custom="region.putString(\"例\", \"δ,😀=2\")","#;
        for locale in 0..crate::language::LANGUAGES.len() {
            ui_language::set(locale);
            for (bad, fix, suffix, hint) in [
                (
                    "InhabietdTime",
                    "InhabitedTime",
                    " = 7",
                    tr("Did you mean {field}?").replace("{field}", "InhabitedTime"),
                ),
                (
                    "場所",
                    "LastUpdate",
                    "=1",
                    tr("Check the field name.").to_owned(),
                ),
                (
                    "missing",
                    "Timestamp=42",
                    "",
                    tr("Enter field=value pairs, separated by commas.").to_owned(),
                ),
                (
                    "",
                    "FixStatus=0",
                    "",
                    tr("Enter field=value pairs, separated by commas.").to_owned(),
                ),
            ] {
                let command = format!("{prefix}{bad}{suffix},DeleteEntities=0");
                view.update_in(cx, |s, win, cx| {
                    s.tools.fields.clone_from(&command);
                    s.act(Action::Fields(Edit::Open), win, cx);
                    assert!(s.error && s.changes.is_none() && !s.busy);
                    assert_eq!(s.tools.fields, command);
                    let edit = s.editing.as_ref().unwrap();
                    assert!(edit.field == Field::Changes);
                    assert_eq!(&command[edit.buffer.caret.range()], bad);
                    assert_eq!(edit.buffer.caret.range().start, prefix.len());
                    assert!(
                        s.status.lines().next().unwrap().ends_with(&hint),
                        "{}",
                        s.status
                    );
                    assert!(s.status.contains("Field 2: "));
                });
                cx.simulate_input(fix);
                view.update_in(cx, |s, win, cx| {
                    let fixed = format!("{prefix}{fix}{suffix},DeleteEntities=0");
                    assert_eq!(s.tools.fields, fixed);
                    s.act(Action::Fields(Edit::Open), win, cx);
                    assert!(s.changes.is_some() && !s.error);
                    s.act(Action::Fields(Edit::Cancel), win, cx);
                    assert_eq!(s.tools.fields, fixed);
                });
            }
            view.update_in(cx, |s, win, cx| {
                let first = "ReplaceBlocks=stone=sand";
                let original = format!("{first},ReplaceBlocks=glass=stone");
                s.tools.fields.clone_from(&original);
                s.act(Action::Fields(Edit::Open), win, cx);
                s.act(Action::Fields(Edit::Use), win, cx);
                assert!(s.error && s.editing.is_none());
                assert_eq!(s.tools.fields, original);
                assert_eq!(s.changes.as_ref().unwrap().value(), "glass=stone");
                assert!(s.status.starts_with(
                    &tr("Use {field} only once.").replace("{field}", "ReplaceBlocks")
                ));
                s.act(Action::Fields(Edit::Remove), win, cx);
                s.act(Action::Fields(Edit::Use), win, cx);
                assert!(!s.error && s.changes.is_none());
                assert_eq!(s.tools.fields, r#"ReplaceBlocks="stone=sand""#);
            });
        }
        ui_language::set(0);
    }

    #[gpui::test]
    fn property_corrections_preserve_the_draft_and_other_replacements(cx: &mut TestAppContext) {
        use super::super::{Action, field_editor::Edit, tr, ui_language};
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let world = super::World::open(temp.path()).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut s = Studio::empty(None, window, cx);
            s.world = Some(Arc::new(world));
            s.tools_open = true;
            s
        });
        for locale in 0..crate::language::LANGUAGES.len() {
            ui_language::set(locale);
            for (block, before, bad, after, fix, label) in [
                (
                    "oak_stairs",
                    "",
                    "facign",
                    ":north",
                    "facing",
                    "Did you mean {field}?",
                ),
                (
                    "oak_stairs",
                    "",
                    "xyz",
                    ":north",
                    "facing",
                    "Choose a block property.",
                ),
                (
                    "oak_stairs",
                    "facing: ",
                    r#"\"up\""#,
                    "",
                    "'west'",
                    "Choose a property value.",
                ),
                (
                    "oak_stairs",
                    "waterlogged: ",
                    "1",
                    "",
                    "'true'",
                    "Put block property values in quotes.",
                ),
                (
                    "cave_vines",
                    "age: ",
                    "'26'",
                    "",
                    "'25'",
                    "Choose a property value.",
                ),
                (
                    "player_head",
                    "rotation: ",
                    "'16'",
                    "",
                    "'0'",
                    "Choose a property value.",
                ),
                (
                    "infested_deepslate",
                    "axis: ",
                    "'north'",
                    "",
                    "'z'",
                    "Choose a property value.",
                ),
                (
                    "snow",
                    "layers: ",
                    "'0'",
                    "",
                    "'8'",
                    "Choose a property value.",
                ),
            ] {
                let extra = if block == "oak_stairs" {
                    "half:top, "
                } else {
                    ""
                };
                let head = format!(
                    r#"LastUpdate=1,ReplaceBlocks="stone=chest;{{id:chest,Label:\"雪, facign, up, 1\"}},{block}={{Name:{block}, Properties:{{{extra}{before}"#
                );
                let tail = format!("{after}}}}},glass=stone\",FixStatus=0");
                let saved = format!("{head}{bad}{tail}");
                let fixed = format!("{head}{fix}{tail}");
                for command in [false, true] {
                    view.update_in(cx, |s, win, cx| {
                        s.tools.fields.clone_from(&saved);
                        s.act(Action::Fields(Edit::Open), win, cx);
                        if command {
                            s.act(Action::Fields(Edit::Command), win, cx);
                            s.act(Action::Fields(Edit::Update), win, cx);
                        } else {
                            s.act(Action::Fields(Edit::Use), win, cx);
                        }
                        assert!(s.error && !s.busy, "{}", s.status);
                        assert_eq!(s.tools.fields, saved);
                        let draft = s.changes.as_ref().unwrap();
                        let edit = s.editing.as_ref().unwrap();
                        let selected = edit.buffer.caret.range();
                        if command {
                            assert!(edit.field == Field::DraftCommand);
                            assert_eq!(selected.start, head.len());
                            assert_eq!(&draft.command().unwrap()[selected], bad);
                        } else {
                            assert!(edit.field == Field::ChangeValue);
                            assert_eq!(&draft.value()[selected], bad.replace("\\\"", "\""));
                        }
                        let (hint, details) = s.status.split_once('\n').unwrap();
                        assert!(
                            hint.starts_with(&tr(label).replace("{field}", "facing")),
                            "{}",
                            s.status
                        );
                        if locale != 0 {
                            assert_ne!(label, tr(label));
                        }
                        if bad.starts_with('\\') {
                            assert!(hint.contains("'west'"));
                        }
                        if block == "cave_vines" {
                            assert!(hint.ends_with("age   ·   '0'–'25'"), "{hint}");
                            assert!(details.contains("24 or 25"));
                        }
                        if block == "player_head" {
                            assert!(hint.ends_with("rotation   ·   '0'–'15'"), "{hint}");
                        }
                        if block == "snow" {
                            assert!(hint.ends_with("layers   ·   '1'–'8'"), "{hint}");
                        }
                        assert!(details.contains("Field 2"));
                    });
                    cx.simulate_input(fix);
                    view.update_in(cx, |s, win, cx| {
                        if command {
                            s.act(Action::Fields(Edit::Update), win, cx);
                            assert!(!s.error, "{}", s.status);
                        }
                        assert_eq!(s.tools.fields, saved);
                        s.act(Action::Fields(Edit::Use), win, cx);
                        assert!(!s.error && s.changes.is_none(), "{}", s.status);
                        assert_eq!(s.tools.fields, fixed);
                    });
                }
            }
        }
        ui_language::set(0);
    }

    #[gpui::test]
    fn invalid_field_returns_to_its_page_and_accepts_a_correction(cx: &mut TestAppContext) {
        use super::super::{Action, field_editor::Edit, ui_language};
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let world = super::World::open(temp.path()).unwrap();
        let prefix = "Timestamp=42,LastUpdate=2,FixStatus=0,InhabitedTime=3,DeleteEntities=0,";
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.tools_open = true;
            studio
        });
        for locale in 0..crate::language::LANGUAGES.len() {
            ui_language::set(locale);
            for (field, bad, corrected, reason) in [
                ("DataVersion", "wrong", "3465", "invalid digit"),
                ("Biome", "mod:bad:id", "plains", "invalid biome ID"),
                ("Biome", "swmap", "plains", "Unknown biome"),
                ("Status", "ful", "minecraft:full", "Unknown status"),
            ] {
                let saved = format!("{prefix}{field}={bad}");
                view.update_in(cx, |s, win, cx| {
                    s.tools.fields.clone_from(&saved);
                    s.act(Action::Fields(Edit::Open), win, cx);
                    s.act(Action::Fields(Edit::Use), win, cx);
                    assert!(s.error);
                    assert_eq!(s.tools.fields, saved);
                    assert_eq!(s.changes.as_ref().unwrap().value(), bad);
                    let edit = s.editing.as_ref().unwrap();
                    assert!(edit.field == Field::ChangeValue);
                    assert_eq!(edit.buffer.caret.range(), 0..bad.len());
                    let (summary, detail) = s.status.split_once('\n').unwrap();
                    assert!(summary.contains(field));
                    assert!(summary.contains(ui_language::tr("Invalid value")));
                    assert!(summary.contains(corrected));
                    assert!(detail.contains(reason));
                    if locale != 0 {
                        assert!(!summary.contains("Invalid value"));
                    }
                });
                cx.simulate_input(corrected);
                view.update_in(cx, |s, win, cx| {
                    assert_eq!(s.tools.fields, saved);
                    assert_eq!(s.changes.as_ref().unwrap().value(), corrected);
                    s.act(Action::Fields(Edit::Use), win, cx);
                    assert!(!s.error && s.changes.is_none(), "{}", s.status);
                    assert_eq!(s.tools.fields, format!("{prefix}{field}={corrected}"));
                });
            }
        }
        ui_language::set(0);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires Windows and a GPU for native GPUI frame readback"]
    fn compact_invalid_change_in_every_language() -> anyhow::Result<()> {
        use super::super::{Action, compact_layout, field_editor::Edit, ui_language};
        use anyhow::ensure;
        use gpui::{AppContext, Keystroke, px};
        compact_layout::compact_async(
            "MCA_SELECTOR_INVALID_FIELD_FRAMES",
            async |cx, handle, output| {
                let temp = tempfile::tempdir()?;
                std::fs::create_dir(temp.path().join("region"))?;
                let world = Arc::new(super::World::open(temp.path())?);
                let bad = "bad\nvalue\nwith\nseveral\nlines\nto\ncorrect";
                // The first page enables ForceBlend. Its warning must fit above
                // the correction on page two, even with a multiline value.
                let original = format!(
                    "LastUpdate=0,ForceBlend=1,FixStatus=1,DeleteEntities=0,InhabitedTime=1,LightPopulated=1,Biome=plains,FixHeightmaps=1,Timestamp=123,DataVersion={bad}"
                );
                for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
                    cx.update_window(handle, |root, win, cx| -> anyhow::Result<()> {
                        let studio = root.downcast::<Studio>().unwrap();
                        studio.update(cx, |s, cx| {
                            ui_language::set(index);
                            s.world = Some(world.clone());
                            s.tools_open = true;
                            s.tools.fields.clone_from(&original);
                            s.act(Action::Fields(Edit::Open), win, cx);
                            s.act(Action::Fields(Edit::Use), win, cx);
                        });
                        win.draw(cx).clear(cx);
                        for (key, pos) in [("ctrl-home", 0), ("ctrl-end", bad.len())] {
                            win.dispatch_keystroke(Keystroke::parse(key)?, cx);
                            win.draw(cx).clear(cx);
                            win.draw(cx).clear(cx);
                            let s = studio.read(cx);
                            ensure!(
                                s.error && s.status.contains(ui_language::tr("Invalid value")),
                                "{}",
                                s.status
                            );
                            ensure!(s.tools.fields == original);
                            let draft = s.changes.as_ref().unwrap();
                            let edit = s.editing.as_ref().unwrap();
                            ensure!(
                                edit.field == Field::ChangeValue && edit.buffer.caret.head == pos
                            );
                            ensure!(draft.value() == bad);
                            let caret = edit.geometry.bounds(pos..pos).unwrap();
                            let panel = draft.scroll.bounds();
                            ensure!(
                                panel.size.height > px(0.) && draft.scroll.max_offset().x <= px(1.),
                                "invalid change panel bounds in {}",
                                lang.code
                            );
                            ensure!(
                                caret.top() >= panel.top() && caret.bottom() <= panel.bottom(),
                                "hidden {key} caret in {}: {caret:?} in {panel:?}",
                                lang.code
                            );
                            // The last control is Use fields. Only its bottom
                            // padding may remain below the viewport.
                            ensure!(
                                draft.scroll.max_offset().y + draft.scroll.offset().y <= px(16.),
                                "Use fields is clipped in {}",
                                lang.code
                            );
                            if let Some(dir) = &output {
                                win.render_to_image()?
                                    .save(dir.join(format!("{}-{key}.png", lang.code)))?;
                            }
                        }
                        studio.update(cx, |s, cx| s.act(Action::Fields(Edit::Cancel), win, cx));
                        ensure!(studio.read(cx).tools.fields == original);

                        // A property mistake after several valid replacements
                        // must scroll into view in the original, decoded row.
                        let text = r#"LastUpdate=17,ReplaceBlocks="stone=dirt,glass=stone,oak_stairs={Name:oak_stairs, Properties:{half:top, facing:'up'}},blue_wool=sand""#;
                        studio.update(cx, |s, cx| {
                            s.tools.fields = text.into();
                            s.act(Action::Fields(Edit::Open), win, cx);
                            s.act(Action::Fields(Edit::Use), win, cx);
                        });
                        win.draw(cx).clear(cx);
                        win.draw(cx).clear(cx);
                        let s = studio.read(cx);
                        let edit = s.editing.as_ref().unwrap();
                        let draft = s.changes.as_ref().unwrap();
                        let range = edit.buffer.caret.range();
                        ensure!(s.tools.fields == text && &draft.value()[range.clone()] == "'up'");
                        ensure!(s.status.starts_with(ui_language::tr("Choose a property value.")));
                        let bounds = edit.geometry.bounds(range).unwrap();
                        let panel = draft.scroll.bounds();
                        ensure!(
                            bounds.top() >= panel.top() && bounds.bottom() <= panel.bottom()
                                && bounds.left() >= panel.left() && bounds.right() <= panel.right(),
                            "hidden property value in {}: {bounds:?} in {panel:?}", lang.code
                        );
                        if let Some(dir) = &output {
                            win.render_to_image()?.save(dir.join(format!("{}-property.png", lang.code)))?;
                        }
                        studio.update(cx, |s, cx| s.act(Action::Fields(Edit::Cancel), win, cx));

                        // The text editor lives further down the tools panel.
                        // Reveal a misspelled key on a later line without a click.
                        let text = "ReplaceBlocks=\"stone=dirt,sand=glass\",\nLastUpdate=7,\nFixStatus=0,\nInhabietdTime=80";
                        studio.update(cx, |s, cx| {
                            s.tools.fields = text.into();
                            s.panel_scroll(super::ScrollPanel::Tools).set_offset(Default::default());
                            s.act(Action::Fields(Edit::Open), win, cx);
                        });
                        win.draw(cx).clear(cx);
                        win.draw(cx).clear(cx);
                        let s = studio.read(cx);
                        let edit = s.editing.as_ref().unwrap();
                        let range = edit.buffer.caret.range();
                        ensure!(s.tools.fields == text && &text[range.clone()] == "InhabietdTime");
                        let selection = edit.geometry.bounds(range).unwrap();
                        let panel = s.panel_scroll(super::ScrollPanel::Tools).bounds();
                        ensure!(
                            selection.top() >= panel.top() && selection.bottom() <= panel.bottom()
                                && selection.left() >= panel.left() && selection.right() <= panel.right(),
                            "hidden field correction in {}: {selection:?} in {panel:?}", lang.code
                        );
                        // The final line needs 8px of padding, a 9px gap and
                        // the full 32px Edit fields button below it.
                        ensure!(selection.bottom() + px(49.) <= panel.bottom(),
                            "Edit fields clipped in {}", lang.code);
                        if let Some(dir) = &output {
                            win.render_to_image()?.save(dir.join(format!("{}-name.png", lang.code)))?;
                        }
                        Ok(())
                    })??;
                }
                Ok(())
            },
        )
    }

    #[gpui::test]
    fn edit_highlight_and_restore_with_escape(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let world = super::World::open(temp.path()).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.map.open = true;
            studio.map.structures = true;
            studio.map.section = super::super::map_controls::Section::Style;
            studio.edit(Field::Highlight(1));
            studio
        });
        let colors =
            |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.map.style.highlights());
        let original = colors(cx);
        cx.simulate_input("#4499CCB0");
        let updated = colors(cx);
        assert_eq!(updated.region, 0x4499ccb0);
        assert_eq!(updated.chunk, original.chunk);
        assert_eq!(updated.paste, original.paste);
        cx.simulate_keystrokes("escape");
        assert_eq!(colors(cx), original);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a Windows GPU for native GPUI text and frame readback"]
    fn compact_script_editor() -> anyhow::Result<()> {
        use super::super::{Action, compact_layout, map_controls::Section, ui_language};
        use super::ScrollPanel;
        use anyhow::ensure;
        use gpui::{AppContext, Keystroke, px};
        use mca_selector::overlay::{Metric, Overlay};
        compact_layout::compact_async("MCA_SELECTOR_SCRIPT_FRAMES", async |cx, handle, output| {
            let temp = tempfile::tempdir()?;
            let folder = temp.path().join("Script test");
            mca_selector::fixture::generate(&folder, 1, false)?;
            let world = Arc::new(super::World::open(&folder)?);
            let source = "Script: // Activity\r\nlet t = region.getLong(\r\n    \"InhabitedTime\"\r\n);\r\n\r\n// 最近の訪問\r\nt < 1200";
            mca_selector::query::Query::parse(source)?;
            let change = source.replace("t < 1200", "region.putLong(\"ticks\", t);");
            let overlay = source
                .trim_start_matches("Script: ")
                .replace("t < 1200", "t");
            for (field, scroll, script, source) in [
                (Field::Query, ScrollPanel::Selection, "query", source),
                (
                    Field::Changes,
                    ScrollPanel::Tools,
                    "change",
                    change.as_str(),
                ),
                (
                    Field::OverlayData,
                    ScrollPanel::View,
                    "overlay",
                    overlay.as_str(),
                ),
            ] {
                for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
                    cx.update_window(handle, |root, win, cx| -> anyhow::Result<()> {
                        let studio = root.downcast::<Studio>().unwrap();
                        studio.update(cx, |s, cx| {
                            ui_language::set(index);
                            s.accept_index(world.clone());
                            s.tools_open = field == Field::Changes;
                            s.map.open = field == Field::OverlayData;
                            if s.map.open {
                                s.map.section = Section::Overlay;
                                s.map.overlay = Overlay::preset(Metric::Script);
                            }
                            s.filter.options = true;
                            *s.text(field) = source.to_owned();
                            let target = s.script_target(field).unwrap();
                            let path = folder
                                .join("Very long saved script name - Unicode example 森林 🌲.rhai");
                            s.finish_script(
                                target,
                                target.body(source).unwrap().to_owned(),
                                path,
                                Ok(()),
                            );
                            s.panel_scroll(scroll).set_offset(Default::default());
                            let action = if field == Field::Query && index % 2 == 0 {
                                Action::FocusPanel(field)
                            } else {
                                Action::Edit(field)
                            };
                            s.act(action, win, cx);
                        });
                        win.draw(cx).clear(cx);
                        for (name, key, pos) in [
                            ("top", "ctrl-home", 0),
                            ("bottom", "ctrl-end", source.len()),
                        ] {
                            win.dispatch_keystroke(Keystroke::parse(key)?, cx);
                            win.draw(cx).clear(cx);
                            win.draw(cx).clear(cx);
                            let s = studio.read(cx);
                            let edit = s.editing.as_ref().unwrap();
                            ensure!(
                                edit.buffer.caret.head == pos && s.field_value(field).1 == source
                            );
                            let caret = edit.geometry.bounds(pos..pos).unwrap();
                            ensure!(
                                s.panel_scroll(scroll).max_offset().x <= px(1.),
                                "wide script controls for {}",
                                lang.code
                            );
                            let panel = s.panel_scroll(scroll).bounds();
                            ensure!(
                                caret.top() >= panel.top() && caret.bottom() <= panel.bottom(),
                                "hidden {script} {name} caret {caret:?} in {panel:?}"
                            );
                            if field == Field::Query {
                                // A 32px control row and its 8px gap should
                                // fit above and below the expanded editor.
                                if name == "top" {
                                    ensure!(
                                        caret.top() >= panel.top() + px(40.),
                                        "query heading clipped in {}",
                                        lang.code
                                    );
                                } else {
                                    ensure!(
                                        caret.bottom() + px(40.) <= panel.bottom(),
                                        "Run filter clipped in {}",
                                        lang.code
                                    );
                                }
                            }
                            if field == Field::Changes && name == "bottom" {
                                ensure!(
                                    caret.bottom() + px(49.) <= panel.bottom(),
                                    "Script newline hint clipped in {}",
                                    lang.code
                                );
                            }
                            let image = win.render_to_image()?;
                            if let Some(dir) = &output {
                                image
                                    .save(dir.join(format!("{}-{script}-{name}.png", lang.code)))?;
                            }
                            if matches!(field, Field::Query | Field::Changes) && name == "top" {
                                let handle = studio.read(cx).panel_scroll(scroll).clone();
                                // Short translations can fit the entire change
                                // editor at the top. Scroll down in that case.
                                let manual =
                                    if field == Field::Changes && handle.offset().y == px(0.) {
                                        -handle.max_offset().y
                                    } else {
                                        px(0.)
                                    };
                                ensure!(manual != handle.offset().y);
                                handle.set_offset(gpui::point(px(0.), manual));
                                win.draw(cx).clear(cx);
                                win.draw(cx).clear(cx);
                                ensure!(handle.offset().y == manual, "manual scroll undone");
                                // Moving to the last line must bring the action
                                // back into view on the next iteration.
                            }
                        }
                        win.dispatch_keystroke(Keystroke::parse("shift-enter")?, cx);
                        ensure!(studio.read(cx).field_value(field).1 == &format!("{source}\r\n"));
                        win.dispatch_keystroke(Keystroke::parse("escape")?, cx);
                        ensure!(
                            studio.read(cx).field_value(field).1 == source
                                && studio.read(cx).editing.is_none()
                        );
                        Ok(())
                    })??;
                }
            }
            Ok(())
        })
    }

    #[gpui::test]
    fn inactive_expressions_wrap_within_three_rows(cx: &mut TestAppContext) {
        use gpui::{
            AppContext, Context, Entity, IntoElement, ParentElement, Pixels, Render, Styled,
            Window, div, px,
        };
        use std::{cell::Cell, rc::Rc};

        struct Preview {
            studio: Entity<Studio>,
            field: Field,
            height: Rc<Cell<Pixels>>,
        }

        impl Render for Preview {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let entry = self.studio.update(cx, |s, cx| s.entry(cx, self.field));
                let height = self.height.clone();
                div()
                    .w(px(224.))
                    .child(entry)
                    .on_children_prepainted(move |children, _, _| {
                        height.set(children[0].size.height);
                    })
            }
        }

        let (view, cx) = cx.add_window_view(|win, cx| Preview {
            studio: cx.new(|cx| Studio::empty(None, win, cx)),
            field: Field::Query,
            height: Rc::default(),
        });
        let mut measure = |field, source: &str| {
            view.update(cx, |preview, cx| {
                preview.field = field;
                preview
                    .studio
                    .update(cx, |s, _| *s.text(field) = source.to_owned());
                cx.notify();
            });
            cx.update(|win, cx| win.draw(cx).clear(cx));
            view.read_with(cx, |preview, cx| {
                assert_eq!(preview.studio.read(cx).field_value(field).1, source);
                preview.height.get()
            })
        };
        let short = measure(Field::Query, "Status = full");
        let combined = measure(Field::Query, "InhabitedTime < 6000 AND Status = full");
        assert!(combined > short);
        let long = "InhabitedTime = 6000, LastUpdate = 100, ".repeat(100);
        for field in [Field::Query, Field::Changes, Field::OverlayData] {
            let height = measure(field, &long);
            assert!(height > combined && height <= short + px(36.));
        }
        assert_eq!(measure(Field::Name, &long), measure(Field::Name, "name"));
    }

    #[gpui::test]
    fn standalone_controls_follow_the_live_prefix_and_escape(cx: &mut TestAppContext) {
        use super::ScriptTarget;
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let world = super::World::open(temp.path()).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio
        });
        for (field, target, original) in [
            (Field::Query, ScriptTarget::Filter, "xPos = 1"),
            (Field::Changes, ScriptTarget::Change, "InhabitedTime=1200"),
        ] {
            view.update(cx, |s, cx| {
                s.tools_open = field == Field::Changes;
                *s.text(field) = original.to_owned();
                s.tools.force = true;
                assert_eq!(s.editing_script(field), None);
                s.new_script_field(target);
                assert_eq!(s.editing_script(field), Some(target));
                cx.notify();
            });
            cx.simulate_keystrokes("ctrl-a");
            cx.simulate_input("   Script: true");
            view.read_with(cx, |s, _| assert_eq!(s.editing_script(field), Some(target)));
            cx.simulate_keystrokes("ctrl-a");
            cx.simulate_input(original);
            view.read_with(cx, |s, _| assert_eq!(s.editing_script(field), None));
            cx.simulate_keystrokes("ctrl-a");
            cx.simulate_input("Script:");
            cx.simulate_keystrokes("escape");
            view.read_with(cx, |s, _| {
                assert_eq!(s.field_value(field).1, original);
                assert_eq!(s.editing_script(field), None);
                assert!(s.tools.force);
            });
        }
    }

    #[gpui::test]
    fn multiline_scripts_move_select_insert_and_cancel(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let world = super::World::open(temp.path()).unwrap();
        let original = "Script: 1\r\n雪\r\nlast line";
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.filter.query = original.into();
            studio.edit(Field::Query);
            studio
        });
        let query = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.filter.query.clone());
        let range = |cx: &mut VisualTestContext| {
            view.read_with(cx, |v, _| v.editing.as_ref().unwrap().buffer.caret.range())
        };
        let pos = |cx: &mut VisualTestContext, i: usize| {
            view.read_with(cx, |v, _| {
                v.editing
                    .as_ref()
                    .unwrap()
                    .geometry
                    .bounds(i..i)
                    .unwrap()
                    .center()
            })
        };
        let last = original.find("last").unwrap();
        let snow = pos(cx, original.find('雪').unwrap());
        cx.simulate_mouse_down(snow, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_up(snow, gpui::MouseButton::Left, Default::default());
        assert_eq!(range(cx), 11..11);
        let from = pos(cx, 8);
        let to = pos(cx, last + 4);
        assert!(from.y < to.y);
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_move(to, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
        assert_eq!(&original[range(cx)], "1\r\n雪\r\nlast");
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(query(cx), "Script: \r\n line");
        cx.simulate_keystrokes("ctrl-z ctrl-home right right right down down");
        assert_eq!(range(cx), last + 3..last + 3);
        cx.simulate_keystrokes("home shift-end");
        assert_eq!(&original[range(cx)], "last line");
        cx.simulate_keystrokes("up home shift-end");
        assert_eq!(&original[range(cx)], "雪");
        cx.simulate_keystrokes("ctrl-end shift-enter");
        cx.simulate_input("tail");
        assert_eq!(query(cx), format!("{original}\r\ntail"));
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(&"abc\n".repeat(1000));
        assert!(view.read_with(cx, |v, _| {
            v.editing.as_ref().unwrap().geometry.bounds(0..0).is_none()
        }));
        cx.simulate_keystrokes("ctrl-home shift-down");
        assert_eq!(range(cx), 0..4);
        assert!(pos(cx, 0).y < pos(cx, 4).y);
        cx.simulate_keystrokes("escape");
        assert_eq!(query(cx), original);
    }

    #[gpui::test]
    fn process_selection_and_unicode_through_the_window(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let world = super::World::open(temp.path()).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.filter.query = "InhabitedTime < 1200".into();
            studio.edit(Field::Query);
            studio
        });
        let query = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.filter.query.clone());
        // Use the shaped text bounds so this works with different fonts and DPI.
        let range = view.read_with(cx, |v, _| {
            v.editing
                .as_ref()
                .unwrap()
                .geometry
                .bounds(16..20)
                .expect("visible query field")
        });
        let from = gpui::point(range.left(), range.center().y);
        let to = gpui::point(range.right(), range.center().y);
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_move(to, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
        assert_eq!(
            view.read_with(cx, |v, _| v.editing.as_ref().unwrap().buffer.caret.range()),
            16..20
        );
        cx.simulate_keystrokes("7");
        assert_eq!(query(cx), "InhabitedTime < 7");
        cx.simulate_keystrokes("ctrl-z");

        cx.simulate_keystrokes("end ctrl-shift-left");
        cx.simulate_keystrokes("6 0 0 0");
        assert_eq!(query(cx), "InhabitedTime < 6000");
        // GPUI's simulated platform uses its own in-memory clipboard.
        cx.simulate_keystrokes("ctrl-shift-left ctrl-x");
        assert_eq!(query(cx), "InhabitedTime < ");
        cx.simulate_keystrokes("ctrl-v");
        assert_eq!(query(cx), "InhabitedTime < 6000");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("Biomes");
        assert_eq!(query(cx), "Biomes");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("森林🌳");
        assert_eq!(query(cx), "森林🌳");
        cx.simulate_keystrokes("backspace");
        assert_eq!(query(cx), "森林");
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(query(cx), "森林🌳");
        cx.simulate_keystrokes("ctrl-y");
        assert_eq!(query(cx), "森林");
        cx.simulate_keystrokes("escape");
        assert_eq!(query(cx), "InhabitedTime < 1200");
    }
}
