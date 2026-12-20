//! Desktop browser for one chunk. Only materialize the current page of array rows.
use super::*;
use anyhow::{Context as _, Result, ensure};
use fastnbt::Value;
use mca_selector::tags::{self, Document, Mutation};

const PAGE: usize = 10;
fn scalar(v: &Value) -> Result<String> {
    // Uppercase L remains distinct from 1 in the monospace value column.
    Ok(if let Value::Long(n) = v {
        format!("{n}L")
    } else {
        fastsnbt::to_string(v)?
    })
}
fn entries(n: usize) -> String {
    if n == 1 {
        "1 entry".into()
    } else {
        format!("{} entries", formatted(n as u64))
    }
}
#[derive(Clone, Copy)]
pub(super) enum Tool {
    Open,
    Close,
    Save,
    Layer(&'static str),
    Parent,
    Child,
    Row(usize),
    Page(isize),
    Insert,
    Set,
    Rename,
    Remove,
    Up,
    Down,
    Undo,
}

pub(super) struct Editor {
    doc: Document,
    history: VecDeque<Document>,
    layer: &'static str,
    path: Vec<String>,
    page: usize,
    selected: Option<String>,
    confirm: bool,
}
impl Editor {
    pub(super) fn new(doc: Document) -> Self {
        Self {
            doc,
            layer: "region",
            path: vec![],
            page: 0,
            selected: None,
            confirm: false,
            history: VecDeque::new(),
        }
    }
    fn reset(&mut self) {
        self.page = 0;
        self.selected = None;
    }
    fn select_path(&self) -> Result<Vec<String>> {
        let mut path = self.path.clone();
        path.push(self.selected.clone().context("Choose a row first")?);
        Ok(path)
    }
    fn apply(&mut self, tool: Tool, name: &mut String, text: &mut String) -> Result<()> {
        self.confirm = false;
        match tool {
            Tool::Layer(layer) => {
                self.layer = layer;
                self.path.clear();
                self.reset();
            }
            Tool::Parent => {
                self.path.pop();
                self.reset();
            }
            Tool::Child => {
                let path = self.select_path()?;
                let value = self.doc.get(self.layer, &path)?;
                ensure!(
                    tags::length(value.as_ref()).is_some(),
                    "Select a container to open"
                );
                self.path = path;
                self.reset();
            }
            Tool::Page(step) => {
                self.page = self.page.saturating_add_signed(step);
                self.selected = None;
            }
            Tool::Row(index) => {
                let root = self.doc.get(self.layer, &self.path)?;
                let key = tags::keys(root.as_ref(), index, 1)
                    .pop()
                    .context("Row no longer available")?;
                let value = tags::child(&root, &key)?;
                *name = key.clone();
                *text = if tags::length(&value).is_some() {
                    String::new()
                } else {
                    scalar(&value)?
                };
                self.selected = Some(key);
                return Ok(());
            }
            Tool::Undo => {
                self.doc = self.history.pop_back().context("No tag changes to undo")?;
                self.path.clear();
                self.reset();
            }
            _ => {
                let mut path = self.path.clone();
                if !matches!(tool, Tool::Insert) {
                    path = self.select_path()?;
                }
                let change = match tool {
                    Tool::Insert => Mutation::Insert(name, text),
                    Tool::Set => Mutation::Set(text),
                    Tool::Rename => Mutation::Rename(name),
                    Tool::Up => Mutation::Shift(-1),
                    Tool::Down => Mutation::Shift(1),
                    Tool::Remove => Mutation::Remove,
                    _ => anyhow::bail!("unsupported action"),
                };
                let previous = self.doc.clone();
                self.doc.change(self.layer, &path, change)?;
                self.history.push_back(previous);
                while self.history.len() > 12
                    || self.history.iter().map(Document::edit_bytes).sum::<usize>()
                        > 16 * 1024 * 1024
                {
                    self.history.pop_front();
                }
                self.selected = None;
                let count = tags::length(self.doc.get(self.layer, &self.path)?.as_ref())
                    .unwrap_or_default();
                self.page = self.page.min(count.saturating_sub(1) / PAGE);
            }
        }
        name.clear();
        text.clear();
        Ok(())
    }
}

impl Studio {
    pub(super) fn tag_action(&mut self, tool: Tool) {
        if self.busy {
            return;
        }
        self.error = false;
        self.status.clear();
        let Some(world) = self.world.clone() else {
            return;
        };
        if matches!(tool, Tool::Open) {
            let selection = self.selected.clone();
            self.start("Reading chunk data…", move || {
                Ok(Update::Inspected(Document::open(&world, &selection)?))
            });
            return;
        }
        let Some(state) = self.inspector.as_mut() else {
            return;
        };
        match tool {
            Tool::Close => {
                if state.doc.dirty() && !state.confirm {
                    state.confirm = true;
                    self.status =
                        "Unsaved tag changes. Choose Discard edits to return to the map.".into();
                } else {
                    self.inspector = None;
                    self.status = "Map ready".into();
                }
            }
            Tool::Save => {
                let doc = state.doc.clone();
                self.start("Saving edited copy…", move || {
                    jobs::save_document(world, doc)
                });
            }
            _ => match state.apply(tool, &mut self.tag_name, &mut self.tag_value) {
                Err(e) => {
                    self.error = true;
                    self.status = format!("{e:#}");
                }
                Ok(()) => {
                    self.status = if state.doc.dirty() {
                        "Changes staged   ·   Save a copy to keep them"
                    } else {
                        "Read from disk"
                    }
                    .into();
                }
            },
        }
    }
    pub(super) fn tag_panel(&self, state: &Editor, cx: &mut Context<Self>) -> AnyElement {
        let Ok(root) = state.doc.get(state.layer, &state.path) else {
            return button(cx, "Back to root", Action::Tag(Tool::Layer("region")), true)
                .into_any_element();
        };
        let page = state.page;
        let count = tags::length(&root).unwrap_or_default();
        let mut tabs = row().child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(18.))
                .mr_4()
                .child(format!("Chunk  {}, {}", state.doc.x, state.doc.z)),
        );
        for layer in state.doc.layers() {
            let name = match layer {
                "region" => "Terrain",
                "entities" => "Entities",
                _ => "POI",
            };
            tabs = tabs.child(button(
                cx,
                name,
                Action::Tag(Tool::Layer(layer)),
                layer == state.layer,
            ));
        }
        let close = if state.confirm {
            "Discard edits"
        } else {
            "Back to map"
        };
        let top = tabs
            .h(px(64.))
            .px_5()
            .bg(rgb(PANEL))
            .flex_none()
            .child(div().flex_1())
            .child(button(cx, close, Action::Tag(Tool::Close), false))
            .child(button(
                cx,
                "Save copy",
                Action::Tag(Tool::Save),
                state.doc.dirty(),
            ));
        let crumbs = if state.path.is_empty() {
            "Root".into()
        } else {
            format!("Root  /  {}", state.path.join("  /  "))
        };
        let mut table = div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_w_0()
            .p_5()
            .child(
                row()
                    .when(!state.path.is_empty(), |d| {
                        d.child(button(cx, "Parent", Action::Tag(Tool::Parent), false))
                    })
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(rgb(ACCENT))
                            .child(crumbs),
                    )
                    .child(div().text_color(rgb(MUTED)).child(entries(count))),
            )
            .child(
                row()
                    .h(px(32.))
                    .px_3()
                    .child(label("NAME / INDEX").w(px(170.)))
                    .child(label("TYPE").w(px(98.)))
                    .child(label("VALUE")),
            );
        let mut container = false;
        let compound = matches!(root.as_ref(), Value::Compound(_));
        for (i, key) in tags::keys(&root, page * PAGE, PAGE).into_iter().enumerate() {
            let index = i + page * PAGE;
            let Ok(value) = tags::child(&root, &key) else {
                continue;
            };
            let selected = Some(&key) == state.selected.as_ref();
            let size = tags::length(&value);
            if selected {
                container = size.is_some();
            }
            let summary = if let Some(n) = size {
                format!("{}   ›", entries(n))
            } else {
                scalar(&value)
                    .unwrap_or_else(|_| "Invalid value".into())
                    .chars()
                    .take(120)
                    .collect()
            };
            table = table.child(
                row()
                    .id(("tag", index))
                    .h(px(36.))
                    .px_3()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if selected { 0x20564e } else { PANEL }))
                    .hover(move |d| d.bg(rgb(if selected { 0x28665e } else { 0x223242 })))
                    .on_click(cx.listener(move |this, _, win, cx| {
                        this.act(Action::Tag(Tool::Row(index)), win, cx)
                    }))
                    .child(div().w(px(170.)).truncate().child(key))
                    .child(
                        div()
                            .w(px(98.))
                            .text_size(px(12.))
                            .text_color(rgb(ACCENT))
                            .child(tags::kind(&value)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .font_family("Consolas")
                            .text_size(px(13.))
                            .child(summary),
                    ),
            );
        }
        table = table.child(div().flex_1()).child(
            row()
                .mt_2()
                .when(page > 0, |d| {
                    d.child(button(cx, "Previous", Action::Tag(Tool::Page(-1)), false))
                })
                .child(div().text_color(rgb(MUTED)).child(format!(
                    "Page {} of {}",
                    page + 1,
                    count.div_ceil(PAGE).max(1)
                )))
                .when((page + 1) * PAGE < count, |d| {
                    d.child(button(cx, "Next", Action::Tag(Tool::Page(1)), false))
                }),
        );
        let edit=div().id("edit-tag").overflow_y_scroll().h_full().bg(rgb(PANEL)).w(px(316.)).flex_none().p_5()
            .child(div().flex().flex_col().gap_3()
                .child(row().child(label("EDIT TAG")).child(div().flex_1()).child(button(cx,"Undo edit",Action::Tag(Tool::Undo),false)))
                .when(compound,|d|d.child(label("NAME")).child(self.entry(cx,Field::Name)))
                .child(label("VALUE IN SNBT")).child(self.entry(cx,Field::Value))
                .child(div().text_color(rgb(MUTED)).text_size(px(12.)).child("Use quotes for strings, 1b for a byte, 1L for a long, [] for a list or {} for a compound."))
                .when(state.selected.is_some(),|d|d.child(row()
                    .child(if container {button(cx,"Open tag",Action::Tag(Tool::Child),true)}else{button(cx,"Set value",Action::Tag(Tool::Set),true)})
                    .when(compound,|d|d.child(button(cx,"Rename",Action::Tag(Tool::Rename),false)))
                    .child(button(cx,"Delete",Action::Tag(Tool::Remove),false))))
                .when(!compound && state.selected.is_some(),|d|d.child(row()
                    .child(button(cx,"Move up",Action::Tag(Tool::Up),false))
                    .child(button(cx,"Move down",Action::Tag(Tool::Down),false))))
                .child(button(cx,if compound{"Add to this compound"}else{"Append item"},Action::Tag(Tool::Insert),false))
                .child(div().border_t_1().border_color(rgb(EDGE)).pt_3().text_color(rgb(MUTED)).text_size(px(12.))
                    .child("Tag edits can change the meaning of a chunk. Save a separate copy and verify it in game.")));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BASE))
            .text_color(rgb(FG))
            .font_family("Segoe UI")
            .text_size(px(14.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(top)
            .child(
                row()
                    .min_h_0()
                    .flex_1()
                    .gap_0()
                    .child(table.h_full())
                    .child(edit),
            )
            .child(
                div()
                    .bg(rgb(PANEL))
                    .px_5()
                    .py_2()
                    .text_size(px(13.))
                    .truncate()
                    .text_color(rgb(if self.error { 0xffaaaa } else { ACCENT }))
                    .child(self.status.clone()),
            )
            .into_any_element()
    }
}
