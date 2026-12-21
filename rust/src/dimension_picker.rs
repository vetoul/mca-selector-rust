//! Present the choices before the first region read. Hold the original
//! selection weakly so a previous discard confirmation cannot cover new edits.
use super::*;
use mca_selector::world::DimensionList;
use std::{path::Path, sync::Weak};

#[cfg(test)]
#[path = "dimension_picker_tests.rs"]
mod tests;

enum Source {
    Opening(DimensionList, Option<Weak<Selection>>),
    Switching(Arc<World>),
}

impl Source {
    fn base(&self) -> &Path {
        match self {
            Self::Opening(list, _) => list.base(),
            Self::Switching(world) => &world.base,
        }
    }

    fn entries(&self) -> &[(String, PathBuf)] {
        match self {
            Self::Opening(list, _) => list.entries(),
            Self::Switching(world) => &world.dimensions,
        }
    }

    fn current(&self) -> Option<usize> {
        match self {
            Self::Opening(..) => None,
            Self::Switching(world) => Some(world.dimension),
        }
    }
}

pub(super) struct Picker {
    source: Rc<Source>,
    focus: usize,
    scroll: UniformListScrollHandle,
}

impl Picker {
    pub(super) fn new(list: DimensionList, approved: Option<Weak<Selection>>) -> Self {
        Self::from_source(Source::Opening(list, approved))
    }

    fn from_source(source: Source) -> Self {
        let focus = source.current().unwrap_or_default();
        let scroll = UniformListScrollHandle::new();
        scroll.scroll_to_item(focus, ScrollStrategy::Center);
        Self {
            source: Rc::new(source),
            focus,
            scroll,
        }
    }

    pub(super) fn summary(&self, cx: &mut Context<Studio>) -> Div {
        let (id, path) = &self.source.entries()[self.focus];
        let base = self.source.base();
        let terrain = path
            .strip_prefix(base.parent().unwrap_or(base))
            .unwrap_or(path)
            .join("region");
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .w_full()
            .child(
                div()
                    .text_color(rgb(ACCENT))
                    .text_size(px(13.))
                    .child(format!(
                        "{}   ·   {} / {}",
                        tr("Select dimension"),
                        self.focus + 1,
                        self.source.entries().len()
                    )),
            )
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_ellipsis_middle()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(26.))
                    .child(id.clone()),
            )
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_color(rgb(MUTED))
                    .text_size(px(13.))
                    .child(terrain.to_string_lossy().into_owned()),
            )
            .child(button(cx, "Open dimension", Action::OpenDimension, true).mt_2())
    }

    pub(super) fn panel(&self, cx: &mut Context<Studio>) -> impl IntoElement + use<> {
        let source = self.source.clone();
        let focus = self.focus;
        let name = source
            .base()
            .file_name()
            .unwrap_or(source.base().as_os_str())
            .to_string_lossy()
            .into_owned();
        let select =
            Rc::new(cx.listener(|s, &index: &usize, win, cx| s.choose_dimension(index, win, cx)));
        let list = uniform_list("dimensions", source.entries().len(), move |range, _, _| {
            range
                .map(|i| {
                    let (id, path) = &source.entries()[i];
                    let current = source.current() == Some(i);
                    let select = select.clone();
                    let folder = path
                        .strip_prefix(source.base())
                        .unwrap_or(path)
                        .join("region");
                    div().h(px(62.)).pb_1().child(
                        row()
                            .id(("dimension", i))
                            .size_full()
                            .px_3()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(if i == focus { ACCENT } else { EDGE }))
                            .bg(rgb(if current { 0x1f3c40 } else { 0x222f3d }))
                            .hover(|d| d.bg(rgb(0x324657)))
                            .cursor_pointer()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_ellipsis_middle()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(id.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_ellipsis_middle()
                                            .text_size(px(12.))
                                            .text_color(rgb(MUTED))
                                            .child(folder.to_string_lossy().into_owned()),
                                    ),
                            )
                            .child(div().text_color(rgb(ACCENT)).child(if current {
                                "✓"
                            } else {
                                "›"
                            }))
                            .on_click(move |_, win, cx| select(&i, win, cx)),
                    )
                })
                .collect()
        });
        div()
            .w(px(panel_width()))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .p_4()
            .gap_3()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .child(label("Select dimension"))
            .child(
                div()
                    .truncate()
                    .text_size(px(19.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(list.track_scroll(&self.scroll).flex_1().min_h_0().w_full())
            .child(button(cx, "Cancel", Action::CloseDimensions, false))
    }
}

impl Studio {
    pub(super) fn open_focused_dimension(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = &self.dimension_picker {
            self.choose_dimension(picker.focus, win, cx);
        }
    }

    pub(super) fn switch_dimension(&mut self) {
        if !self.busy
            && let Some(w) = &self.world
            && w.dimensions.len() > 1
        {
            self.dimension_picker = Some(Picker::from_source(Source::Switching(w.clone())));
            self.status = "Select dimension".into();
            self.error = false;
        }
    }

    pub(super) fn dimension_key(
        &mut self,
        k: &Keystroke,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.dimension_picker.as_mut() else {
            return;
        };
        let last = picker.source.entries().len() - 1;
        let index = picker.focus;
        picker.focus = match k.key.as_str() {
            "up" => index.saturating_sub(1),
            "down" => (index + 1).min(last),
            "home" => 0,
            "end" => last,
            "enter" => return self.choose_dimension(index, win, cx),
            "escape" => return self.act(Action::CloseDimensions, win, cx),
            _ => return,
        };
        picker
            .scroll
            .scroll_to_item(picker.focus, ScrollStrategy::Nearest);
    }

    fn choose_dimension(&mut self, index: usize, win: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &self.dimension_picker else {
            return;
        };
        if self.busy || index >= picker.source.entries().len() {
            return;
        }
        if picker.source.current() == Some(index) {
            return self.act(Action::CloseDimensions, win, cx);
        }
        let source = picker.source.clone();
        let approved = matches!(source.as_ref(), Source::Opening(_, Some(previous))
            if previous.as_ptr() == Arc::as_ptr(&self.selected));
        let open = move |s: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            if !s
                .dimension_picker
                .as_ref()
                .is_some_and(|p| Rc::ptr_eq(&source, &p.source))
            {
                return;
            }
            // Re-resolve the exact ID on the worker. If a dimension disappeared
            // while the list was open, never substitute a different one.
            let path = source.base().to_owned();
            let id = source.entries()[index].0.clone();
            s.dimension_picker = None;
            s.opening_from = Some(Arc::downgrade(&s.selected));
            s.start_scan(ScanKind::SWITCH, move |progress| {
                jobs::open_layers(&path, Some(&id), &Default::default(), None, progress)
            });
            cx.notify();
        };
        if approved {
            open(self, win, cx);
        } else {
            self.guard_open(win, cx, open);
        }
    }
}
