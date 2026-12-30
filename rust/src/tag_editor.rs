//! Desktop browser for one chunk. Keep tag selection separate from scroll position.
use super::*;
use anyhow::{Context as _, Result, ensure};
use fastnbt::{Tag, Value};
use mca_selector::packing::Packing;
use mca_selector::tags::{self, Document, Mutation};

#[path = "tag_rows.rs"]
mod array;
#[path = "tag_navigation.rs"]
mod navigation;
#[path = "tag_packing.rs"]
mod packed;
#[path = "tag_picker.rs"]
mod picker;
use array::Pick;
use packed::{bit_count, packed_scope, packed_value, packing};

#[path = "tag_drag.rs"]
mod drag;
#[path = "tag_scroll.rs"]
mod scroll;
pub(super) const SNBT_EXAMPLES: [(&str, &str); 5] = [
    ("String", r#""abc""#),
    ("Byte", "1b"),
    ("Long", "1L"),
    ("List", "[]"),
    ("Compound", "{}"),
];
const EMPTY_ROOT_HINT: &str =
    "Add the tags required by your game version before saving the new record.";
fn scalar(v: &Value) -> Result<String> {
    // Uppercase L remains distinct from 1 in the monospace value column.
    Ok(if let Value::Long(n) = v {
        format!("{n}L")
    } else {
        fastsnbt::to_string(v)?
    })
}
fn scalar_input(value: &Value, snbt: bool) -> Result<String> {
    if snbt {
        return scalar(value);
    }
    Ok(match value {
        Value::String(s) => s.clone(),
        Value::Byte(v) => v.to_string(),
        Value::Short(v) => v.to_string(),
        Value::Int(v) => v.to_string(),
        Value::Long(v) => v.to_string(),
        Value::Float(v) if v.is_infinite() => if v.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        }
        .into(),
        Value::Double(v) if v.is_infinite() => if v.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        }
        .into(),
        Value::Float(v) => v.to_string(),
        Value::Double(v) => v.to_string(),
        _ => anyhow::bail!("Select a field"),
    })
}
/// Raw arrays already specify their numeric type. Accept Java's signed
/// decimal input as well as the typed SNBT shown when a row is selected.
fn raw_input<'a>(parent: &Value, text: &'a str) -> Result<std::borrow::Cow<'a, str>> {
    use std::borrow::Cow;
    let raw = text.trim();
    let (min, max, suffix, digits) = match parent {
        Value::ByteArray(_) => (
            i8::MIN as i64,
            i8::MAX as i64,
            "b",
            raw.strip_suffix(['b', 'B']).unwrap_or(raw),
        ),
        Value::IntArray(_) => (i32::MIN as i64, i32::MAX as i64, "", raw),
        Value::LongArray(_) => (
            i64::MIN,
            i64::MAX,
            "L",
            raw.strip_suffix(['l', 'L']).unwrap_or(raw),
        ),
        _ => return Ok(Cow::Borrowed(text)),
    };
    // Retain the SNBT parser's handling of other tokens, including booleans.
    let magnitude = digits.strip_prefix(['-', '+']).unwrap_or(digits);
    if magnitude.is_empty() || !magnitude.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(Cow::Borrowed(text));
    }
    let value = digits
        .parse::<i64>()
        .ok()
        .filter(|v| (min..=max).contains(v))
        .with_context(|| format!("{}   ·   {min} … {max}", tr("expected an integer")))?;
    Ok(Cow::Owned(format!("{value}{suffix}")))
}

fn entries(n: usize) -> String {
    if ui_language::current() != 0 {
        format!("{}  {}", tr("Entries"), formatted(n as u64))
    } else if n == 1 {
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
    CreateRoot,
    AskRemoveRoot,
    RemoveRoot,
    CopyRoot,
    AskCutRoot,
    CutRoot,
    PasteRoot,
    Parent,
    Child,
    Row(usize),
    Mark(usize, Pick),
    Move(usize, DropTarget),
    Page(isize),
    Split(bool),
    Raw,
    Jump,
    FindNext,
    New,
    Choose(Tag),
    Create,
    Insert,
    Copy,
    Cut,
    Paste,
    Snbt(bool),
    Set,
    Rename,
    Remove,
    Up,
    Down,
    Undo,
    Redo,
}

#[derive(Clone, Copy)]
pub(super) enum DropTarget {
    Row(usize),
    Inside(usize),
    Parent,
}

#[derive(Clone)]
struct DragTag {
    revision: Rc<()>,
    layer: &'static str,
    path: Vec<String>,
    index: usize,
    name: String,
    point: Point<Pixels>,
}

impl Render for DragTag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pl(self.point.x).pt(self.point.y).child(
            div()
                .px_3()
                .py_1()
                .rounded_md()
                .shadow_md()
                .bg(rgb(ACCENT))
                .text_color(rgb(BASE))
                .text_size(px(13.))
                .max_w(px(250.))
                .truncate()
                .child(self.name.clone()),
        )
    }
}

pub(super) struct Inputs {
    pub name: String,
    pub value: String,
    pub bits: String,
    pub index: String,
    pub new_name: String,
    pub new_value: String,
}
impl Default for Inputs {
    fn default() -> Self {
        Self {
            name: String::new(),
            value: String::new(),
            bits: "9".into(),
            index: String::new(),
            new_name: String::new(),
            new_value: String::new(),
        }
    }
}

struct Snapshot {
    doc: tags::Checkpoint,
    layer: &'static str,
    path: Vec<String>,
    packing: Option<Packing>,
    first: usize,
}

/// Snapshots before the cursor are undo targets. Those at and after
/// it are redo targets. Both directions share a single memory budget.
#[derive(Default)]
struct History {
    // Close confirmations and drags must refer to this exact revision.
    revision: Rc<()>,
    entries: VecDeque<Snapshot>,
    cursor: usize,
}

impl History {
    fn record(&mut self, before: Snapshot) {
        self.entries.truncate(self.cursor);
        self.entries.push_back(before);
        self.cursor += 1;
        self.revise_and_trim();
    }

    fn step(&mut self, current: Snapshot, forward: bool, doc: &mut Document) -> Result<Snapshot> {
        let index = if forward {
            ensure!(self.cursor < self.entries.len(), "No tag changes to redo");
            self.cursor
        } else {
            self.cursor
                .checked_sub(1)
                .context("No tag changes to undo")?
        };
        doc.restore(&self.entries[index].doc)?;
        let next = std::mem::replace(&mut self.entries[index], current);
        self.cursor = index + usize::from(forward);
        self.revise_and_trim();
        Ok(next)
    }

    fn revise_and_trim(&mut self) {
        // Invalidate pending confirmations and drags on edits, undo or redo.
        Rc::make_mut(&mut self.revision);
        // Keep the nearest revisions when restoring a larger document.
        let mut bytes: usize = self.entries.iter().map(|s| s.doc.edit_bytes()).sum();
        while self.entries.len() > 12 || bytes > 16 * 1024 * 1024 {
            let removed = if self.cursor > self.entries.len() - self.cursor {
                self.cursor -= 1;
                self.entries.pop_front()
            } else {
                self.entries.pop_back()
            };
            bytes -= removed.unwrap().doc.edit_bytes();
        }
        // Keep immediate reversals cheap. Older large records can be
        // decoded again directly from their original history buffers.
        for (i, entry) in self.entries.iter_mut().enumerate() {
            if i + 1 < self.cursor || i > self.cursor {
                entry.doc.compact();
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prompt {
    Discard,
    RemoveRoot,
    CutRoot,
}

pub(super) struct Editor {
    packing: Option<Packing>,
    doc: Document,
    history: History,
    clipboard: Option<tags::CopiedTag>,
    layer: &'static str,
    path: Vec<String>,
    view: scroll::Table,
    selected: Option<String>,
    snbt: bool,
    marked: array::Rows,
    prompt: Option<Prompt>,
    draft: Option<picker::Draft>,
}
impl Editor {
    pub(super) fn new(doc: Document) -> Self {
        let layer = doc.layers().next().unwrap_or("region");
        Self {
            doc,
            packing: None,
            layer,
            path: vec![],
            view: Default::default(),
            selected: None,
            snbt: false,
            marked: Default::default(),
            prompt: None,
            draft: None,
            history: History::default(),
            clipboard: None,
        }
    }
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            doc: self.doc.checkpoint(),
            layer: self.layer,
            path: self.path.clone(),
            packing: self.packing,
            first: self.view.first,
        }
    }

    fn count(&self, root: &Value) -> usize {
        if let (Some(layout), Value::LongArray(words)) = (self.packing, root) {
            layout.count(words)
        } else {
            tags::length(root).unwrap_or_default()
        }
    }
    pub(super) fn dirty(&self) -> bool {
        self.doc.dirty()
    }

    pub(super) fn dirty_revision(&self) -> Option<Rc<()>> {
        self.dirty().then(|| self.history.revision.clone())
    }

    pub(super) fn rename_needed(&self, new_name: &str) -> bool {
        self.selected
            .as_deref()
            .is_some_and(|name| name != new_name)
            && self
                .doc
                .get(self.layer, &self.path)
                .is_ok_and(|v| matches!(v.as_ref(), Value::Compound(_)))
    }

    fn removing_root(&self) -> bool {
        matches!(self.prompt, Some(Prompt::RemoveRoot | Prompt::CutRoot))
    }

    fn root_selected(&self) -> bool {
        self.path.is_empty() && self.selected.is_none() && self.doc.has_root(self.layer)
    }

    fn require_raw(&self) -> Result<()> {
        ensure!(
            self.packing.is_none(),
            "{}",
            tr("Switch to {raw} to edit or copy tags").replace("{raw}", tr("Raw"))
        );
        Ok(())
    }

    pub(super) fn overlap(&self) -> bool {
        self.packing.is_some_and(Packing::overlap)
    }

    pub(super) fn can_set(&self) -> bool {
        self.selected.is_some()
            && (self.packing.is_some()
                || self
                    .select_path()
                    .ok()
                    .and_then(|p| self.doc.get(self.layer, &p).ok())
                    .is_some_and(|v| tags::length(&v).is_none()))
    }
    fn reset(&mut self) {
        self.packing = None;
        self.view.reset(0);
        self.marked.clear();
        self.selected = None;
    }
    fn select_path(&self) -> Result<Vec<String>> {
        let mut path = self.path.clone();
        path.push(self.selected.clone().context("Choose a row first")?);
        Ok(path)
    }
    // A selected list or compound receives the new child. For a scalar,
    // use its containing compound or insert after its row in an array/list.
    fn paste_target(&self) -> Result<(Vec<String>, Option<usize>)> {
        let mut path = self.path.clone();
        let mut after = None;
        if let Some(key) = &self.selected {
            let root = self.doc.get(self.layer, &path)?;
            let value = tags::child(&root, key)?;
            if matches!(value.as_ref(), Value::Compound(_) | Value::List(_)) {
                path.push(key.clone());
            } else if !matches!(root.as_ref(), Value::Compound(_)) {
                after = Some(key.parse()?);
            }
        }
        Ok((path, after))
    }

    fn apply(&mut self, tool: Tool, input: &mut Inputs) -> Result<()> {
        if self.draft.is_some() || matches!(tool, Tool::New | Tool::Choose(_) | Tool::Create) {
            return self.creation(tool, input);
        }
        let Inputs {
            name,
            value: text,
            bits,
            index: jump,
            ..
        } = input;
        let prompt = self.prompt.take();
        if self.marked.count > 1 {
            ensure!(
                !matches!(
                    tool,
                    Tool::Move(..)
                        | Tool::Insert
                        | Tool::Remove
                        | Tool::Copy
                        | Tool::Cut
                        | Tool::Paste
                        | Tool::Up
                        | Tool::Down
                        | Tool::Rename
                ),
                "Select a single row for this action"
            );
        }
        if !matches!(
            tool,
            Tool::Copy | Tool::CopyRoot | Tool::Row(_) | Tool::Mark(..) | Tool::Page(_)
        ) {
            self.view.invalidate();
        }
        match tool {
            Tool::Layer(layer) => {
                ensure!(
                    mca_selector::region::LAYERS.contains(&layer),
                    "unknown layer"
                );
                self.layer = layer;
                self.path.clear();
                self.reset();
            }
            Tool::CopyRoot => {
                ensure!(self.root_selected(), "Select the root first");
                self.clipboard = Some(self.doc.copy_root(self.layer)?);
                return Ok(());
            }
            Tool::AskRemoveRoot | Tool::AskCutRoot => {
                ensure!(
                    self.path.is_empty() && self.doc.has_root(self.layer),
                    "Select the root first"
                );
                self.prompt = Some(if matches!(tool, Tool::AskCutRoot) {
                    ensure!(self.root_selected(), "Select the root first");
                    Prompt::CutRoot
                } else {
                    Prompt::RemoveRoot
                });
                return Ok(());
            }
            Tool::CreateRoot | Tool::PasteRoot | Tool::RemoveRoot | Tool::CutRoot => {
                ensure!(self.path.is_empty(), "Select the root first");
                let before = self.snapshot();
                match tool {
                    Tool::CreateRoot => self.doc.create_root(self.layer)?,
                    Tool::PasteRoot => {
                        let tag = self.clipboard.as_ref().context("Copy a tag first")?;
                        self.doc.paste_root(self.layer, tag)?;
                    }
                    Tool::CutRoot => {
                        ensure!(prompt == Some(Prompt::CutRoot), "Confirm removal first");
                        let tag = self.doc.copy_root(self.layer)?;
                        self.doc.remove_root(self.layer)?;
                        self.clipboard = Some(tag);
                    }
                    Tool::RemoveRoot => {
                        ensure!(prompt == Some(Prompt::RemoveRoot), "Confirm removal first");
                        self.doc.remove_root(self.layer)?;
                    }
                    _ => unreachable!(),
                }
                self.history.record(before);
                self.reset();
            }
            Tool::Parent => return self.parent(input),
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
            Tool::Split(overlap) => {
                ensure!(
                    matches!(
                        self.doc.get(self.layer, &self.path)?.as_ref(),
                        Value::LongArray(_)
                    ),
                    "Open a long array first"
                );
                let layout = packing(bits, overlap)?;
                self.reset();
                self.packing = Some(layout);
            }
            Tool::Raw => self.reset(),
            Tool::Snbt(snbt) => {
                ensure!(
                    self.packing.is_none() && self.marked.count == 0,
                    "Select a field"
                );
                let path = self.select_path()?;
                let current = self.doc.get(self.layer, &path)?;
                // Reformat the saved value only. Keep a draft the user typed,
                // including an invalid one they want to fix in the other mode.
                if self.snbt != snbt && *text == scalar_input(&current, self.snbt)? {
                    *text = scalar_input(&current, snbt)?;
                }
                self.snbt = snbt;
                return Ok(());
            }
            Tool::Page(step) => {
                let first = self.view.page(step);
                return self.scroll_to(first, input);
            }
            Tool::Jump | Tool::FindNext => {
                let root = self.doc.get(self.layer, &self.path)?;
                if matches!(root.as_ref(), Value::Compound(_)) {
                    let after = if matches!(tool, Tool::FindNext) {
                        self.selected.as_deref()
                    } else {
                        None
                    };
                    let index = navigation::find(&root, jump, after)?;
                    return self.apply(Tool::Row(index), input);
                }
                let index = jump
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| anyhow::anyhow!("Enter a zero-based index"))?;
                ensure!(index < self.count(&root), "Index out of range");
                return self.apply(Tool::Row(index), input);
            }
            Tool::Row(index) | Tool::Mark(index, _) => {
                let root = self.doc.get(self.layer, &self.path)?;
                let count = self.count(&root);
                ensure!(index < count, "Row no longer available");
                self.view.reveal(index, count);
                if array::numeric(&root) {
                    let pick = match tool {
                        Tool::Mark(_, pick) => pick,
                        _ => Pick::Only,
                    };
                    let Some(active) = self.marked.select(pick, index, count) else {
                        self.selected = None;
                        jump.clear();
                        name.clear();
                        text.clear();
                        return Ok(());
                    };
                    // Ctrl-click can leave a single row outside the viewport.
                    if self.marked.count == 1 {
                        self.view.reveal(active, count);
                    }
                    *jump = active.to_string();
                    *name = jump.clone();
                    *text = if let (Some(layout), Value::LongArray(words)) =
                        (self.packing, root.as_ref())
                    {
                        layout.get(words, active)?.to_string()
                    } else {
                        scalar(tags::child(&root, jump)?.as_ref())?
                    };
                    self.selected = Some(jump.clone());
                    return Ok(());
                }
                self.marked.clear();
                if !matches!(root.as_ref(), Value::Compound(_)) {
                    *jump = index.to_string();
                }
                let key = self
                    .rows(&root)
                    .get(index - self.view.first)
                    .cloned()
                    .context("Row no longer available")?;
                let value = tags::child(&root, &key)?;
                *name = key.clone();
                self.snbt = false;
                *text = if tags::length(&value).is_some() {
                    String::new()
                } else {
                    scalar_input(&value, false)?
                };
                self.selected = Some(key);
                return Ok(());
            }
            Tool::Copy | Tool::Cut => {
                self.require_raw()?;
                let tag = self.doc.copy_tag(self.layer, &self.select_path()?)?;
                if matches!(tool, Tool::Cut) {
                    self.apply(Tool::Remove, input)?;
                }
                // A failed cut must leave the previous clipboard intact.
                self.clipboard = Some(tag);
                return Ok(());
            }
            Tool::Paste => {
                self.require_raw()?;
                let tag = self.clipboard.as_ref().context("Copy a tag first")?;
                let (target, after) = self.paste_target()?;
                let before = self.snapshot();
                let row = self.doc.paste_tag(self.layer, &target, after, tag)?;
                self.history.record(before);
                if self.path != target {
                    jump.clear();
                }
                self.path = target;
                return self.apply(Tool::Row(row), input);
            }
            Tool::Move(from, target) => {
                self.require_raw()?;
                let before = self.snapshot();
                let (path, row) = match target {
                    DropTarget::Row(to) => {
                        self.doc.move_row(self.layer, &self.path, from, Some(to))?;
                        (self.path.clone(), to)
                    }
                    DropTarget::Inside(to) => {
                        self.doc.drop_into(self.layer, &self.path, from, Some(to))?
                    }
                    DropTarget::Parent => self.doc.drop_into(self.layer, &self.path, from, None)?,
                };
                self.history.record(before);
                self.path = path;
                jump.clear();
                return self.apply(Tool::Row(row), input);
            }
            Tool::Undo | Tool::Redo => {
                let current = self.snapshot();
                let previous =
                    self.history
                        .step(current, matches!(tool, Tool::Redo), &mut self.doc)?;
                self.path = previous.path;
                self.layer = previous.layer;
                self.packing = previous.packing;
                let count = self
                    .doc
                    .get(self.layer, &self.path)
                    .map_or(0, |v| self.count(&v));
                self.view
                    .reset(previous.first.min(count.saturating_sub(self.view.capacity)));
                self.marked.clear();
                if let Some(layout) = self.packing {
                    *bits = layout.bits().to_string();
                }
                self.selected = None;
            }
            _ => {
                if !matches!(tool, Tool::Set) {
                    self.require_raw()?;
                }
                let previous = self.snapshot();
                let value = if self.packing.is_none() && matches!(tool, Tool::Set | Tool::Insert) {
                    raw_input(self.doc.get(self.layer, &self.path)?.as_ref(), text)?
                } else {
                    std::borrow::Cow::Borrowed(text.as_str())
                };
                if matches!(tool, Tool::Set) && (self.marked.count > 0 || self.packing.is_some()) {
                    ensure!(self.marked.count > 0, "Select a field");
                    let fill = match self.packing {
                        Some(layout) => {
                            tags::ArrayFill::Packed(layout, packed_value(layout, bits, text)?)
                        }
                        None => tags::ArrayFill::Raw(&value),
                    };
                    self.doc
                        .fill_array(self.layer, &self.path, &self.marked.ranges, fill)?;
                } else if matches!(tool, Tool::Set | Tool::Insert)
                    && !self.snbt
                    && self.marked.count == 0
                    && self.can_set()
                {
                    let insert_as = matches!(tool, Tool::Insert).then_some(name.as_str());
                    self.doc
                        .change_scalar(self.layer, &self.select_path()?, text, insert_as)?;
                } else {
                    let mut path = self.path.clone();
                    if !matches!(tool, Tool::Insert) {
                        path = self.select_path()?;
                    }
                    let change = match tool {
                        Tool::Insert => Mutation::Insert(name, &value),
                        Tool::Set => Mutation::Set(&value),
                        Tool::Rename => Mutation::Rename(name),
                        Tool::Up => Mutation::Shift(-1),
                        Tool::Down => Mutation::Shift(1),
                        Tool::Remove => Mutation::Remove,
                        _ => anyhow::bail!("unsupported action"),
                    };
                    self.doc.change(self.layer, &path, change)?;
                }
                self.history.record(previous);
                self.marked.clear();
                self.selected = None;
                let count = self.count(self.doc.get(self.layer, &self.path)?.as_ref());
                self.view.reset(
                    self.view
                        .first
                        .min(count.saturating_sub(self.view.capacity)),
                );
            }
        }
        jump.clear();
        name.clear();
        text.clear();
        Ok(())
    }
}

fn layer_label(layer: &str) -> &'static str {
    match layer {
        "region" => "Terrain",
        "entities" => "Entities",
        _ => "POI",
    }
}

impl Studio {
    fn drop_tag(
        &mut self,
        source: &DragTag,
        to: DropTarget,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = &self.inspector else { return };
        if self.busy
            || state.layer != source.layer
            || state.path != source.path
            || state.packing.is_some()
        {
            return;
        }
        // A numeric row index can now identify a different tag, even if
        // the layer, path and number of entries are all unchanged.
        if !Rc::ptr_eq(&source.revision, &state.history.revision) {
            self.status = "The tags changed. Drag the row again.".into();
            self.error = true;
            cx.notify();
            return;
        }
        if !matches!(to, DropTarget::Row(i) | DropTarget::Inside(i) if i == source.index) {
            let named = state
                .doc
                .get(state.layer, &state.path)
                .is_ok_and(|node| matches!(node.as_ref(), Value::Compound(_)));
            self.act(Action::Tag(Tool::Move(source.index, to)), win, cx);
            // Give the user the generated name ready for editing. Do not
            // start a rename on failed drops or when moving into a list.
            if named
                && !self.error
                && self.inspector.as_ref().is_some_and(|editor| {
                    !Rc::ptr_eq(&source.revision, &editor.history.revision)
                        && editor.rename_needed(&source.name)
                })
            {
                self.act(Action::Edit(Field::Name), win, cx);
            }
        }
    }

    pub(super) fn tag_action(&mut self, tool: Tool) {
        if self.busy
            || (self.inspector.as_ref().is_some_and(|e| e.draft.is_some())
                && !matches!(tool, Tool::Choose(_) | Tool::Create | Tool::Close))
        {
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
            Tool::Close if state.draft.is_some() => state.cancel_creation(&mut self.tags),
            Tool::Close if state.removing_root() => {
                state.prompt = None;
            }
            Tool::Close => {
                if state.doc.dirty() && state.prompt != Some(Prompt::Discard) {
                    state.prompt = Some(Prompt::Discard);
                    self.status =
                        "Unsaved tag changes. Choose Discard edits to return to the map.".into();
                } else {
                    self.inspector = None;
                    self.status = "World ready".into();
                }
            }
            Tool::Save => {
                state.prompt = None;
                let doc = state.doc.clone();
                let output = self.prepare_output();
                self.start("Preparing copy…", move || {
                    jobs::save_document(world, doc, &output)
                });
            }
            _ => match state.apply(tool, &mut self.tags) {
                Err(e) => {
                    self.error = true;
                    self.status = error_details::job_error(&e);
                }
                Ok(()) => {
                    self.status = if matches!(tool, Tool::Copy | Tool::CopyRoot) {
                        "Tag copied"
                    } else if state.doc.dirty() {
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
        let removing = state.removing_root();
        let mut tabs = row().child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(18.))
                .mr_4()
                .child(format!("{}  {}, {}", tr("Chunk"), state.doc.x, state.doc.z)),
        );
        if state.draft.is_some() {
            tabs = tabs.child(label(layer_label(state.layer)));
        } else {
            for layer in mca_selector::region::LAYERS {
                tabs = tabs.child(button(
                    cx,
                    layer_label(layer),
                    Action::Tag(Tool::Layer(layer)),
                    layer == state.layer,
                ));
            }
        }
        let close = if state.prompt == Some(Prompt::Discard) {
            "Discard edits"
        } else {
            "Back to map"
        };
        let top = tabs
            .flex_wrap()
            .min_h(px(64.))
            .py_2()
            .px_5()
            .bg(rgb(PANEL))
            .flex_none()
            .child(div().flex_1())
            .when(self.can_cancel_save(), |d| {
                d.child(button(cx, "Cancel  ·  Esc", Action::CancelJob, false))
            })
            .when(!removing && state.draft.is_none(), |d| {
                d.child(button(cx, close, Action::Tag(Tool::Close), false))
                    .child(button(
                        cx,
                        "Save copy",
                        Action::Tag(Tool::Save),
                        state.doc.dirty(),
                    ))
            });
        let body = if let Some(draft) = &state.draft {
            self.tag_picker(draft, cx)
        } else if removing || !state.doc.has_root(state.layer) {
            Self::root_panel(state, removing, cx)
        } else {
            self.tag_table(state, cx)
        };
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
            .when(state.view.grab.is_some(), |root| {
                root.on_mouse_move(cx.listener(Self::drag_tag_scroll))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| s.end_tag_scroll(cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| s.end_tag_scroll(cx)),
                    )
            })
            .child(top)
            .child(body)
            .child(
                row()
                    .bg(rgb(PANEL))
                    .px_5()
                    .h(px(36.))
                    .flex_none()
                    .text_size(px(13.))
                    .text_color(rgb(ACCENT))
                    .child(error_details::message(
                        self.save_status().as_deref().unwrap_or(&self.status),
                        self.error && !self.busy,
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn root_panel(state: &Editor, removing: bool, cx: &mut Context<Self>) -> AnyElement {
        let (heading, message) = if removing {
            (
                "Remove this record from the copy?",
                "This removes every tag in this record. Other layers keep their data.",
            )
        } else {
            ("No record in this layer", EMPTY_ROOT_HINT)
        };
        let buttons = if removing {
            let (label, confirm) = if state.prompt == Some(Prompt::CutRoot) {
                ("Cut root", Tool::CutRoot)
            } else {
                ("Remove root", Tool::RemoveRoot)
            };
            row()
                .child(button(cx, "Cancel", Action::Tag(Tool::Close), false))
                .child(button(cx, label, Action::Tag(confirm), false).bg(rgb(0x84353e)))
        } else {
            row()
                .child(button(
                    cx,
                    "Create empty compound",
                    Action::Tag(Tool::CreateRoot),
                    true,
                ))
                .when(
                    state
                        .clipboard
                        .as_ref()
                        .is_some_and(tags::CopiedTag::is_compound),
                    |d| {
                        d.child(button(
                            cx,
                            "Paste root",
                            Action::Tag(Tool::PasteRoot),
                            false,
                        ))
                    },
                )
                .child(button(cx, "Undo", Action::Tag(Tool::Undo), false))
                .child(button(cx, "Redo", Action::Tag(Tool::Redo), false))
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .p_5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .max_w(px(500.))
                    .rounded_lg()
                    .p_6()
                    .bg(rgb(PANEL))
                    .child(div().text_color(rgb(ACCENT)).child(format!(
                        "{}   ·   {}  {}, {}",
                        tr(layer_label(state.layer)),
                        tr("Chunk"),
                        state.doc.x,
                        state.doc.z
                    )))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr(heading)),
                    )
                    .child(div().text_color(rgb(MUTED)).child(tr(message)))
                    .child(buttons.flex_wrap()),
            )
            .into_any_element()
    }

    fn tag_table(&self, state: &Editor, cx: &mut Context<Self>) -> AnyElement {
        let Ok(root) = state.doc.get(state.layer, &state.path) else {
            return button(cx, "Root", Action::Tag(Tool::Layer(state.layer)), true)
                .into_any_element();
        };
        let count = state.count(&root);
        let crumbs = if state.path.is_empty() {
            tr("Root").to_owned()
        } else {
            format!("{}  /  {}", tr("Root"), state.path.join("  /  "))
        };
        let table = div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_w_0()
            .p_5()
            .child(
                row()
                    .when(!state.path.is_empty(), |d| {
                        d.child(
                            div()
                                .id("drop-parent")
                                .drag_over::<DragTag>(|style, _, _, _| {
                                    style.border_1().border_color(rgb(ACCENT))
                                })
                                .on_drop(cx.listener(|this, tag: &DragTag, win, cx| {
                                    this.drop_tag(tag, DropTarget::Parent, win, cx)
                                }))
                                .child(button(cx, "Parent", Action::Tag(Tool::Parent), false)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_ellipsis_start()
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
        let mut selected_scalar = None;
        let compound = matches!(root.as_ref(), Value::Compound(_));
        let array = array::numeric(&root);
        let multiple = state.marked.count > 1;
        let visible = state.view.range(count);
        let start = visible.start;
        let mut body = state.table_body(count, cx);
        for (i, key) in state.rows(&root).iter().cloned().enumerate() {
            let index = start + i;
            let selected = if array {
                state.marked.contains(index)
            } else {
                Some(&key) == state.selected.as_ref()
            };
            let (kind, summary, nested) =
                if let (Some(layout), Value::LongArray(words)) = (state.packing, root.as_ref()) {
                    let Ok(value) = layout.get(words, index) else {
                        continue;
                    };
                    (
                        bit_count(layout.bits()),
                        format!("{value}   ·   {value:0width$b}", width = layout.bits()),
                        false,
                    )
                } else {
                    let Ok(value) = tags::child(&root, &key) else {
                        continue;
                    };
                    let size = tags::length(&value);
                    if selected {
                        container = size.is_some();
                        if !container && !array {
                            selected_scalar = Some(tags::kind(&value));
                        }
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
                    let nested = matches!(value.as_ref(), Value::List(_) | Value::Compound(_));
                    (tags::kind(&value).to_owned(), summary, nested)
                };
            body = body.child(
                state
                    .draggable_row(index, &key, compound, nested, cx)
                    .h(px(scroll::HEIGHT))
                    .flex_none()
                    .px_3()
                    .rounded_md()
                    .bg(rgb(if selected { 0x20564e } else { PANEL }))
                    .hover(move |d| d.bg(rgb(if selected { 0x28665e } else { 0x223242 })))
                    .on_click(cx.listener(move |this, event: &ClickEvent, win, cx| {
                        let mods = event.modifiers();
                        if array && (mods.shift || mods.control) {
                            let pick = if mods.shift {
                                Pick::Extend
                            } else {
                                Pick::Toggle
                            };
                            this.act(Action::Tag(Tool::Mark(index, pick)), win, cx);
                            return;
                        }
                        this.act(Action::Tag(Tool::Row(index)), win, cx);
                        if event.click_count() == 2 {
                            if this.inspector.as_ref().is_some_and(Editor::can_set) {
                                this.act(Action::Edit(Field::Value), win, cx);
                            } else {
                                this.act(Action::Tag(Tool::Child), win, cx);
                            }
                        }
                    }))
                    .child(
                        div()
                            .id(("tag-key", index))
                            .w(px(170.))
                            .truncate()
                            .when(compound, |name| {
                                name.on_click(cx.listener(
                                    move |this, event: &ClickEvent, win, cx| {
                                        if event.click_count() == 2 {
                                            cx.stop_propagation();
                                            this.act(Action::Tag(Tool::Row(index)), win, cx);
                                            if !this.error {
                                                this.act(Action::Edit(Field::Name), win, cx);
                                            }
                                        }
                                    },
                                ))
                            })
                            .child(key),
                    )
                    .child(
                        div()
                            .w(px(98.))
                            .text_size(px(12.))
                            .text_color(rgb(ACCENT))
                            .child(kind),
                    )
                    .child(
                        div()
                            .id(("tag-value", index))
                            .flex_1()
                            .truncate()
                            .font_family("Consolas")
                            .text_size(px(13.))
                            .child(summary),
                    ),
            );
        }
        if !compound && !multiple && state.packing.is_none() && cx.has_active_drag() {
            body = state.drop_gaps(body, count, cx);
        }
        let table = table.child(body).child(
            row()
                .mt_2()
                .flex_none()
                .h(px(34.))
                .when(start > 0, |d| {
                    d.child(button(cx, "Previous", Action::Tag(Tool::Page(-1)), false))
                })
                .when(count > state.view.capacity, |d| {
                    let base = usize::from(compound);
                    d.child(div().text_color(rgb(MUTED)).child(format!(
                        "{} – {}",
                        formatted((start + base) as u64),
                        formatted((visible.end - 1 + base) as u64)
                    )))
                })
                .when(visible.end < count, |d| {
                    d.child(button(cx, "Next", Action::Tag(Tool::Page(1)), false))
                }),
        );
        let mut controls = div().flex().flex_col().gap_3().child(
            row()
                .flex_wrap()
                .child(label("EDIT TAG"))
                .child(div().flex_1())
                .child(button(cx, "Undo", Action::Tag(Tool::Undo), false))
                .child(button(cx, "Redo", Action::Tag(Tool::Redo), false)),
        );
        if state.packing.is_none() && !multiple {
            controls = controls.child(
                row()
                    .flex_wrap()
                    .child(button(cx, "New tag", Action::Tag(Tool::New), false))
                    .when(state.selected.is_some(), |d| {
                        d.child(button(cx, "Copy", Action::Tag(Tool::Copy), false))
                            .child(button(cx, "Cut", Action::Tag(Tool::Cut), false))
                    })
                    .when(state.root_selected(), |d| {
                        d.child(button(cx, "Copy root", Action::Tag(Tool::CopyRoot), false))
                            .child(button(cx, "Cut root", Action::Tag(Tool::AskCutRoot), false))
                    })
                    .when(state.clipboard.is_some(), |d| {
                        d.child(button(cx, "Paste", Action::Tag(Tool::Paste), false))
                    }),
            );
        }
        if matches!(root.as_ref(), Value::LongArray(_)) {
            controls = controls
                .child(label("BITS PER FIELD  ·  1 TO 64"))
                .child(self.entry(cx, Field::BitWidth))
                .child(
                    row()
                        .flex_wrap()
                        .child(button(
                            cx,
                            "Raw",
                            Action::Tag(Tool::Raw),
                            state.packing.is_none(),
                        ))
                        .child(button(
                            cx,
                            "Padded",
                            Action::Tag(Tool::Split(false)),
                            state.packing.is_some_and(|p| !p.overlap()),
                        ))
                        .child(button(
                            cx,
                            "Overlap",
                            Action::Tag(Tool::Split(true)),
                            state.overlap(),
                        )),
                );
        }
        let title = if compound { "Find tag" } else { "GO TO INDEX" };
        controls = controls
            .child(
                row().child(label(title)).child(div().flex_1()).child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(MUTED))
                        .child("Ctrl+F"),
                ),
            )
            .child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.entry(cx, Field::TagIndex)),
                    )
                    .child(button(cx, "Go", Action::Tag(Tool::Jump), false))
                    .when(compound && !self.tags.index.is_empty(), |d| {
                        d.child(button(cx, "F3", Action::Tag(Tool::FindNext), false))
                    }),
            );
        if array {
            controls = controls.child(
                row()
                    .flex_wrap()
                    .child(
                        div()
                            .text_color(rgb(ACCENT))
                            .text_size(px(13.))
                            .child(format!(
                                "{}  {}",
                                tr("selected"),
                                formatted(state.marked.count as u64)
                            )),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .text_size(px(12.))
                            .child("Ctrl+A  ·  Shift+↑ ↓"),
                    ),
            );
        }
        if let (Some(layout), Value::LongArray(words)) = (state.packing, root.as_ref()) {
            let width_changed = packing(&self.tags.bits, layout.overlap()).ok() != Some(layout);
            let invalid = width_changed
                || (state.selected.is_some() && layout.parse(&self.tags.value).is_err());
            let info = if width_changed {
                tr("Apply the new bit width first").to_owned()
            } else {
                format!(
                    "0 – {}   ·   {}",
                    layout.max_value(),
                    bit_count(layout.bits())
                )
            };
            controls = controls
                .gap_2()
                .child(
                    row()
                        .flex_wrap()
                        .gap_y_0()
                        .justify_between()
                        .child(label("UNSIGNED VALUE"))
                        .child(
                            div()
                                .text_color(rgb(if invalid { 0xffaaaa } else { MUTED }))
                                .text_size(px(12.))
                                .child(info),
                        ),
                )
                .child(self.entry(cx, Field::Value))
                .when(!width_changed, |d| {
                    d.child(packed_scope(layout, words, &state.marked))
                })
                .when(state.selected.is_some(), |d| {
                    d.child(button(
                        cx,
                        if multiple {
                            "Set selected values"
                        } else {
                            "Set field"
                        },
                        Action::Tag(Tool::Set),
                        !invalid,
                    ))
                });
        } else {
            let example = match root.as_ref() {
                Value::ByteArray(_) => Some("1b, -128b, 127b"),
                Value::LongArray(_) => Some("1L, -20L, 100L"),
                Value::IntArray(_) => Some("1, -20, 100"),
                _ => None,
            };
            let help = div().text_color(rgb(MUTED)).text_size(px(12.));
            let help = if let Some(kind) = selected_scalar.filter(|_| !state.snbt) {
                help.child(match kind {
                    "String" => tr("Quotes and spaces are part of the text.").to_owned(),
                    "Float" | "Double" => format!("{}   ·   2, -1.25, 3e-4", tr("Example")),
                    _ => format!("{}   ·   0, -1, 25", tr("Example")),
                })
            } else if let Some(example) = example {
                help.child(format!("{}   ·   {example}", tr("Example")))
            } else {
                // Wrap between examples, keeping the syntax with its label.
                help.flex()
                    .flex_wrap()
                    .gap_x_3()
                    .children(SNBT_EXAMPLES.map(|(name, value)| {
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .child(format!("{} {value}", tr(name)))
                    }))
            };
            controls = controls
                .when(compound, |d| {
                    d.child(label("NAME")).child(self.entry(cx, Field::Name))
                })
                .map(|d| {
                    if let Some(kind) = selected_scalar {
                        d.child(
                            row()
                                .child(label("VALUE").flex_1())
                                .child(caption_button(
                                    cx,
                                    "tag-scalar",
                                    kind.into(),
                                    Action::Tag(Tool::Snbt(false)),
                                    !state.snbt,
                                ))
                                .child(caption_button(
                                    cx,
                                    "tag-snbt",
                                    "SNBT".into(),
                                    Action::Tag(Tool::Snbt(true)),
                                    state.snbt,
                                )),
                        )
                    } else {
                        d.child(label("VALUE IN SNBT"))
                    }
                })
                .child(self.entry(cx, Field::Value))
                .child(help)
                .when(state.selected.is_some(), |d| {
                    d.child(
                        row()
                            .flex_wrap()
                            .child(if container {
                                button(cx, "Open tag", Action::Tag(Tool::Child), true)
                            } else {
                                button(
                                    cx,
                                    if multiple {
                                        "Set selected values"
                                    } else {
                                        "Set value"
                                    },
                                    Action::Tag(Tool::Set),
                                    true,
                                )
                            })
                            .when(compound, |d| {
                                d.child(button(cx, "Rename", Action::Tag(Tool::Rename), false))
                            })
                            .when(!multiple, |row| {
                                row.child(button(cx, "Delete", Action::Tag(Tool::Remove), false))
                            }),
                    )
                })
                .when(!compound && !multiple && state.selected.is_some(), |d| {
                    d.child(
                        row()
                            .flex_wrap()
                            .child(button(cx, "Move up", Action::Tag(Tool::Up), false))
                            .child(button(cx, "Move down", Action::Tag(Tool::Down), false)),
                    )
                })
                .when(!multiple, |d| {
                    d.child(button(
                        cx,
                        if compound {
                            "Add to this compound"
                        } else {
                            "Append item"
                        },
                        Action::Tag(Tool::Insert),
                        false,
                    ))
                });
        }
        let warning = if state.path.is_empty() && count == 0 {
            tr(EMPTY_ROOT_HINT)
        } else {
            tr(
                "Tag edits can change the meaning of a chunk. Save a separate copy and verify it in game.",
            )
        };
        let edit = div()
            .id("edit-tag")
            .overflow_y_scroll()
            .h_full()
            .bg(rgb(PANEL))
            .w(px(ui_language::panel_width().max(316.)))
            .flex_none()
            .p_5()
            .when(state.packing.is_some(), |d| d.py_3())
            .child(
                controls
                    .child(
                        div()
                            .border_t_1()
                            .border_color(rgb(EDGE))
                            .pt_3()
                            .when(state.packing.is_some(), |d| d.pt_2())
                            .text_color(rgb(MUTED))
                            .text_size(px(12.))
                            .child(warning),
                    )
                    .when(state.path.is_empty(), |d| {
                        d.child(
                            button(cx, "Remove root", Action::Tag(Tool::AskRemoveRoot), false)
                                .text_color(rgb(0xffb6b6)),
                        )
                    }),
            );
        row()
            .min_h_0()
            .flex_1()
            .gap_0()
            .child(table.h_full())
            .child(edit)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Editor, Inputs, Studio, Tool};
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, point, px};
    use mca_selector::{fixture, selection::Selection, tags::Document, world::World};
    use std::sync::Arc;

    #[gpui::test]
    fn rejected_snbt_keeps_input_and_undo_history(cx: &mut TestAppContext) {
        use super::{tr, ui_language};
        use crate::language::LANGUAGES;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test");
        fixture::generate(&path, 1, false).unwrap();
        let world = World::open(&path).unwrap();
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let doc = Document::open(&world, &selection).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.inspector = Some(Editor::new(doc));
            studio
        });
        view.update(cx, |s, _| {
            for i in 0..LANGUAGES.len() {
                ui_language::set(i);
                for (name, value, diagnostic) in [
                    ("地図", "{broken}", "invalid SNBT: "),
                    ("地図", "[1,2", "incomplete SNBT"),
                    ("地図", "]", "unbalanced or deeply nested SNBT"),
                    ("DataVersion", "3", "enter a unique name"),
                ] {
                    s.tags.name = name.into();
                    s.tags.value = value.into();
                    s.tag_action(Tool::Insert);
                    assert!(s.error, "{}", s.status);
                    let (hint, details) = s.status.split_once('\n').unwrap();
                    assert!(details.starts_with(diagnostic), "{details}");
                    if value == "{broken}" {
                        assert!(hint.contains(tr("Details")));
                        assert!(details.len() > diagnostic.len());
                    }
                    assert_eq!(s.tags.name, name);
                    assert_eq!(s.tags.value, value);
                    assert!(!s.inspector.as_ref().unwrap().doc.dirty());
                }
            }
            ui_language::set(0);
            s.tags.name = "地図".into();
            s.tags.value = "3".into();
            s.tag_action(Tool::Insert);
            assert!(!s.error && s.inspector.as_ref().unwrap().doc.dirty());
            s.tag_action(Tool::Undo);
            assert!(!s.error && !s.inspector.as_ref().unwrap().doc.dirty());
            s.tag_action(Tool::Undo);
            assert!(s.error);
            assert_eq!(s.status, "No tag changes to undo");
        });
    }

    pub(super) fn editor_fixture<'a>(
        cx: &'a mut TestAppContext,
        sample: &str,
    ) -> (
        tempfile::TempDir,
        gpui::Entity<Studio>,
        &'a mut gpui::VisualTestContext,
    ) {
        use mca_selector::tags::Mutation;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test");
        fixture::generate(&path, 1, false).unwrap();
        let world = World::open(&path).unwrap();
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let mut doc = Document::open(&world, &selection).unwrap();
        doc.change("region", &[], Mutation::Insert("sample", sample))
            .unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            let mut editor = Editor::new(doc);
            editor.path.push("sample".into());
            studio.inspector = Some(editor);
            studio
        });
        (temp, view, cx)
    }

    #[gpui::test]
    fn new_tag_keyboard_recovers_from_invalid_length_then_undoes_once(cx: &mut TestAppContext) {
        use fastnbt::{IntArray, Value};
        let (_temp, view, cx) = editor_fixture(cx, "{field:7L}");
        // Start at Int. The previous row and the private clipboard survive
        // validation errors and a successful insertion before that row.
        cx.simulate_keystrokes("home ctrl-c ctrl-n up tab");
        cx.simulate_input("Array");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("-1");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert!(s.error && e.draft.is_some(), "{}", s.status);
            assert_eq!(s.tags.new_value, "-1");
            assert_eq!(s.tags.new_name, "Array");
            assert_eq!(e.selected.as_deref(), Some("field"));
            assert_eq!(e.history.cursor, 0);
        });
        cx.simulate_keystrokes("shift-tab");
        cx.simulate_input("3");
        cx.simulate_keystrokes("ctrl-enter");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert!(!s.error && e.draft.is_none(), "{}", s.status);
            assert_eq!(e.selected.as_deref(), Some("Array"));
            assert_eq!(e.history.cursor, 1);
            assert_eq!(
                *e.doc.get("region", &e.select_path().unwrap()).unwrap(),
                Value::IntArray(IntArray::new(vec![0; 3]))
            );
        });
        cx.simulate_keystrokes("ctrl-z");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.history.cursor, 0);
            assert!(
                e.doc
                    .get("region", &["sample".into(), "Array".into()])
                    .is_err()
            );
        });
        cx.simulate_keystrokes("ctrl-y ctrl-v");
        view.read_with(cx, |s, _| {
            assert_eq!(s.tags.name, "field1");
            assert_eq!(s.tags.value, "7");
        });
    }

    #[gpui::test]
    fn new_tag_cancel_keeps_draft_and_nested_list_accepts_only_declared_type(
        cx: &mut TestAppContext,
    ) {
        use fastnbt::{Tag, Value};
        let (_temp, view, cx) = editor_fixture(cx, "{a:1,b:[1L,3L]}");
        cx.simulate_keystrokes("home enter ctrl-a");
        cx.simulate_input("draft");
        cx.simulate_keystrokes("ctrl-n tab");
        cx.simulate_input("abandoned");
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert!(e.draft.is_none() && s.editing.is_none());
            assert_eq!(e.history.cursor, 0);
            assert_eq!(s.tags.value, "draft");
            assert_eq!(s.tags.name, "a");
        });
        cx.simulate_keystrokes("end ctrl-n ctrl-s ctrl-z");
        view.update(cx, |s, _| {
            assert!(!s.busy);
            s.tag_action(Tool::Choose(Tag::Byte));
            assert!(s.error);
            assert_eq!(s.inspector.as_ref().unwrap().history.cursor, 0);
        });
        cx.simulate_keystrokes("tab");
        cx.simulate_input("4");
        cx.simulate_keystrokes("enter home ctrl-n tab");
        cx.simulate_input("2");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.path, ["sample", "b"]);
            assert_eq!(e.selected.as_deref(), Some("1"));
            assert_eq!(e.history.cursor, 2);
            assert_eq!(
                *e.doc.get("region", &e.path).unwrap(),
                Value::List((1..=4).map(Value::Long).collect())
            );
        });
    }

    #[gpui::test]
    fn new_array_item_inserts_after_one_raw_row_and_rejects_groups(cx: &mut TestAppContext) {
        use fastnbt::Value;
        for (sample, expected) in [
            ("[B;1b,3b]", "[B;1b,2b,3b]"),
            ("[I;1,3]", "[I;1,2,3]"),
            ("[L;1L,3L]", "[L;1L,2L,3L]"),
        ] {
            let (_temp, view, cx) = editor_fixture(cx, sample);
            cx.simulate_keystrokes("home shift-down ctrl-n");
            view.read_with(cx, |s, _| {
                let e = s.inspector.as_ref().unwrap();
                assert_eq!(e.marked.count, 2);
                assert!(e.draft.is_none());
            });
            cx.simulate_keystrokes("home ctrl-n tab");
            cx.simulate_input("2");
            cx.simulate_keystrokes("enter");
            view.update(cx, |s, _| {
                let e = s.inspector.as_ref().unwrap();
                assert_eq!(e.selected.as_deref(), Some("1"), "{}", s.status);
                assert_eq!(e.history.cursor, 1);
                assert_eq!(
                    *e.doc.get("region", &e.path).unwrap(),
                    fastsnbt::from_str::<Value>(expected).unwrap()
                );
                s.tag_action(Tool::Undo);
                let e = s.inspector.as_ref().unwrap();
                assert_eq!(
                    *e.doc.get("region", &e.path).unwrap(),
                    fastsnbt::from_str::<Value>(sample).unwrap()
                );
                if sample.starts_with("[L;") {
                    s.tag_action(Tool::Split(false));
                    assert!(!s.error, "{}", s.status);
                    assert!(!s.inspector.as_ref().unwrap().can_create());
                }
            });
        }
    }

    #[gpui::test]
    fn new_tag_selects_new_page_and_untyped_list_locks_on_first_item(cx: &mut TestAppContext) {
        use fastnbt::{Tag, Value};
        let (_temp, view, cx) = editor_fixture(cx, "{a:0,b:1,c:2,d:3,e:4,f:5,g:6,h:7,i:8,j:9}");
        cx.simulate_keystrokes("home ctrl-n down right tab");
        cx.simulate_input("z");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.selected.as_deref(), Some("z"), "{}", s.status);
            assert_eq!(e.view.first, 11usize.saturating_sub(e.view.capacity));
        });
        cx.simulate_keystrokes("ctrl-n down tab");
        cx.simulate_input("123L");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.path, ["sample", "z"]);
            assert_eq!(e.view.first, 0);
            assert_eq!(
                *e.doc.get("region", &e.select_path().unwrap()).unwrap(),
                Value::String("123L".into())
            );
            assert_eq!(
                e.doc.tag_target("region", &e.path).unwrap().required,
                Some(Tag::String)
            );
        });
    }

    #[gpui::test]
    fn typed_enter_keeps_a_long_and_snbt_allows_explicit_replacement(cx: &mut TestAppContext) {
        use fastnbt::Value;
        let (_temp, view, cx) = editor_fixture(cx, "{ticks:123L}");
        cx.simulate_keystrokes("home enter ctrl-a");
        cx.simulate_input("2");
        cx.simulate_keystrokes("enter");
        view.update(cx, |s, _| {
            let field = ["sample".into(), "ticks".into()];
            let read = |s: &Studio| {
                s.inspector
                    .as_ref()
                    .unwrap()
                    .doc
                    .get("region", &field)
                    .unwrap()
                    .into_owned()
            };
            assert_eq!(read(s), Value::Long(2));
            s.tag_action(Tool::Undo);
            assert_eq!(read(s), Value::Long(123));
            s.tag_action(Tool::Redo);
            assert_eq!(read(s), Value::Long(2));
            s.tag_action(Tool::Row(0));
            assert_eq!(s.tags.value, "2");
            s.tag_action(Tool::Snbt(true));
            assert_eq!(s.tags.value, "2L");
            s.tag_action(Tool::Snbt(false));
            assert_eq!(s.tags.value, "2");
            s.tags.value = "3b".into();
            s.tag_action(Tool::Set);
            assert!(s.error);
            assert_eq!(s.tags.value, "3b");
            assert_eq!(s.inspector.as_ref().unwrap().history.cursor, 1);
            assert_eq!(read(s), Value::Long(2));
            s.tag_action(Tool::Snbt(true));
            assert_eq!(s.tags.value, "3b");
            s.tag_action(Tool::Set);
            assert_eq!(read(s), Value::Byte(3));
            s.tag_action(Tool::Row(0));
            assert_eq!(s.tags.value, "3");
            s.tags.value = "128".into();
            s.tag_action(Tool::Set);
            assert!(s.error && s.status.contains("-128") && s.status.contains("127"));
            assert_eq!(read(s), Value::Byte(3));
            s.tag_action(Tool::Undo);
            assert_eq!(read(s), Value::Long(2));
        });
    }

    #[gpui::test]
    fn strings_remain_literal_on_set_and_insert(cx: &mut TestAppContext) {
        use fastnbt::Value;
        let (_temp, view, cx) = editor_fixture(cx, r#"{label:"test"}"#);
        view.update(cx, |s, _| {
            s.tag_action(Tool::Row(0));
            assert_eq!(s.tags.value, "test");
            s.tag_action(Tool::Snbt(true));
            assert_eq!(s.tags.value, r#""test""#);
            s.tag_action(Tool::Snbt(false));
            s.tags.value = "123".into();
            s.tag_action(Tool::Set);
            s.tag_action(Tool::Row(0));
            s.tags.name = "other".into();
            s.tags.value = "  \"quoted\"  ".into();
            s.tag_action(Tool::Insert);
            assert!(!s.error, "{}", s.status);
            let e = s.inspector.as_ref().unwrap();
            for (key, expected) in [("label", "123"), ("other", "  \"quoted\"  ")] {
                let path = ["sample".into(), key.into()];
                assert_eq!(
                    e.doc.get("region", &path).unwrap().as_ref(),
                    &Value::String(expected.into())
                );
            }
            s.tag_action(Tool::Row(1));
            assert_eq!(s.tags.value, "  \"quoted\"  ");
            s.tags.value.clear();
            s.tag_action(Tool::Set);
            assert!(!s.error, "{}", s.status);
            s.tag_action(Tool::Row(1));
            assert!(s.tags.value.is_empty());
        });
    }

    #[gpui::test]
    fn selected_list_item_supplies_the_append_type(cx: &mut TestAppContext) {
        use fastnbt::Value;
        let (_temp, view, cx) = editor_fixture(cx, "[1s,2s]");
        view.update(cx, |s, _| {
            s.tag_action(Tool::Row(1));
            s.tags.value = "+003".into();
            s.tag_action(Tool::Set);
            assert!(!s.error, "{}", s.status);
            s.tag_action(Tool::Row(0));
            s.tags.value = "-32768".into();
            s.tag_action(Tool::Insert);
            assert!(!s.error, "{}", s.status);
            s.tag_action(Tool::Row(0));
            s.tag_action(Tool::Snbt(true));
            s.tags.value = "1L".into();
            s.tag_action(Tool::Set);
            assert!(s.error);
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.history.cursor, 2);
            assert_eq!(
                e.doc.get("region", &["sample".into()]).unwrap().as_ref(),
                &Value::List(vec![
                    Value::Short(1),
                    Value::Short(3),
                    Value::Short(i16::MIN)
                ])
            );
        });
    }

    fn drag_row(cx: &mut gpui::VisualTestContext, row: usize, x: f32, y: f32) {
        let start = point(px(70.), px(174. + 40. * row as f32));
        let end = point(px(x), px(y));
        cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(
            point(px(95.), start.y),
            MouseButton::Left,
            Default::default(),
        );
        cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn stale_tag_actions_are_localized_without_changing_the_document(cx: &mut TestAppContext) {
        use super::{tr, ui_language};
        use crate::language::LANGUAGES;

        let (_temp, view, cx) = editor_fixture(cx, "{value:17}");
        view.update(cx, |s, _| {
            for (index, language) in LANGUAGES.iter().enumerate() {
                ui_language::set(index);
                for (tool, key) in [
                    (Tool::AskRemoveRoot, "Select the root first"),
                    (Tool::AskCutRoot, "Select the root first"),
                    (Tool::CopyRoot, "Select the root first"),
                    (Tool::PasteRoot, "Select the root first"),
                    (Tool::Create, "No new tag"),
                ] {
                    s.tag_action(tool);
                    assert!(s.error && s.status == key);
                    assert_eq!(tr(&s.status) == key, index == 0, "{} {key}", language.code);
                }
            }
            s.tag_action(Tool::Layer("region"));
            s.tag_action(Tool::AskRemoveRoot);
            s.tag_action(Tool::Close);
            s.tag_action(Tool::RemoveRoot);
            assert!(s.error);
            assert_eq!(s.status, "Confirm removal first");
            // The same status stays visible when the user changes language.
            for (index, language) in LANGUAGES.iter().enumerate() {
                ui_language::set(index);
                assert_eq!(tr(&s.status) == s.status, index == 0, "{}", language.code);
            }
            ui_language::set(0);
            let editor = s.inspector.as_ref().unwrap();
            assert!(editor.doc.has_root("region"));
            assert!(editor.prompt.is_none());
            assert_eq!(editor.history.cursor, 0);
        });
    }

    #[gpui::test]
    fn canceling_a_root_cut_keeps_the_previous_clipboard(cx: &mut TestAppContext) {
        use super::{Prompt, tr, ui_language};
        let (_tmp, view, cx) = editor_fixture(cx, "{value:17}");
        cx.simulate_keystrokes("home ctrl-c");
        view.update(cx, |s, _| s.tag_action(Tool::Layer("region")));
        cx.simulate_keystrokes("ctrl-x ctrl-v delete");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert!(e.prompt == Some(Prompt::CutRoot) && e.doc.has_root("region"));
            assert_eq!(e.history.cursor, 0);
        });
        cx.simulate_keystrokes("escape");
        view.update(cx, |s, _| {
            s.tag_action(Tool::CutRoot);
            assert!(s.error);
            s.tag_action(Tool::AskCutRoot);
            s.tag_action(Tool::Layer("poi"));
            s.tag_action(Tool::Layer("region"));
            s.tag_action(Tool::CutRoot);
            assert!(s.error);
            s.tag_action(Tool::AskRemoveRoot);
            s.tag_action(Tool::CutRoot);
            assert!(s.error);
            s.tag_action(Tool::Layer("poi"));
        });
        cx.simulate_keystrokes("ctrl-v");
        view.read_with(cx, |s, _| {
            assert!(s.error);
            assert_eq!(s.status, "Only a compound can become a root");
            for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
                ui_language::set(index);
                assert_eq!(tr(&s.status) == s.status, index == 0, "{}", lang.code);
            }
            ui_language::set(0);
            let e = s.inspector.as_ref().unwrap();
            assert!(e.doc.has_root("region") && !e.doc.has_root("poi"));
            assert_eq!(e.history.cursor, 0);
        });
    }

    #[gpui::test]
    fn root_clipboard_shortcuts_use_one_undo_step_per_change(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = editor_fixture(cx, "{value:17}");
        view.update(cx, |s, _| s.tag_action(Tool::Layer("region")));
        cx.simulate_keystrokes("ctrl-c");
        view.update(cx, |s, _| s.tag_action(Tool::Layer("poi")));
        cx.simulate_keystrokes("ctrl-v");
        view.update(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert!(!s.error, "{}", s.status);
            assert_eq!(e.history.cursor, 1);
            assert_eq!(
                e.doc.get("poi", &[]).unwrap(),
                e.doc.get("region", &[]).unwrap()
            );
            s.tag_action(Tool::PasteRoot);
            assert!(s.error);
        });
        cx.simulate_keystrokes("ctrl-z");
        view.read_with(cx, |s, _| {
            assert!(!s.inspector.as_ref().unwrap().doc.has_root("poi"))
        });
        cx.simulate_keystrokes("ctrl-y ctrl-x");
        view.update(cx, |s, _| {
            s.tag_action(Tool::CutRoot);
            assert!(!s.error, "{}", s.status);
            let e = s.inspector.as_ref().unwrap();
            assert!(!e.doc.has_root("poi") && e.doc.has_root("region"));
            assert_eq!(e.history.cursor, 2);
        });
        cx.simulate_keystrokes("insert ctrl-z");
        view.read_with(cx, |s, _| {
            assert!(!s.inspector.as_ref().unwrap().doc.has_root("poi"))
        });
        cx.simulate_keystrokes("ctrl-y");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.history.cursor, 3);
            assert_eq!(
                e.doc.get("poi", &[]).unwrap(),
                e.doc.get("region", &[]).unwrap()
            );
        });
    }

    #[gpui::test]
    fn removing_a_root_requires_confirmation_on_the_same_layer(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = editor_fixture(cx, "{value:17}");
        view.update(cx, |s, _| {
            s.tag_action(Tool::Layer("region"));
            s.tag_action(Tool::RemoveRoot);
            assert!(s.error);
            s.tag_action(Tool::AskRemoveRoot);
        });
        cx.simulate_keystrokes("delete escape");
        view.update(cx, |s, _| {
            let editor = s.inspector.as_ref().unwrap();
            assert!(editor.prompt.is_none() && editor.doc.has_root("region"));
            assert_eq!(editor.history.cursor, 0);
            s.tag_action(Tool::AskRemoveRoot);
            s.tag_action(Tool::Layer("poi"));
            s.tag_action(Tool::CreateRoot);
            assert!(!s.error, "{}", s.status);
            s.tag_action(Tool::RemoveRoot);
            assert!(s.error);
            s.tag_action(Tool::Layer("region"));
            s.tag_action(Tool::AskRemoveRoot);
            s.tag_action(Tool::RemoveRoot);
            let editor = s.inspector.as_ref().unwrap();
            assert!(!s.error && !editor.doc.has_root("region"));
            assert!(editor.doc.has_root("poi"));
            assert_eq!(editor.history.cursor, 2);
        });
        for (key, terrain, poi) in [
            ("ctrl-z", true, true),
            ("ctrl-z", true, false),
            ("ctrl-y", true, true),
            ("ctrl-y", false, true),
        ] {
            cx.simulate_keystrokes(key);
            view.read_with(cx, |s, _| {
                let editor = s.inspector.as_ref().unwrap();
                assert!(!s.error, "{}", s.status);
                assert_eq!(editor.doc.has_root("region"), terrain);
                assert_eq!(editor.doc.has_root("poi"), poi);
                if terrain {
                    let tag = editor
                        .doc
                        .get("region", &["sample".into(), "value".into()])
                        .unwrap();
                    assert_eq!(*tag, fastnbt::Value::Int(17));
                }
            });
        }
    }

    #[gpui::test]
    fn decimal_array_edits_check_width_and_preserve_selection_on_failure(cx: &mut TestAppContext) {
        use fastnbt::Value;
        for (sample, min, max, low, high, wrong, first, last) in [
            (
                "[B;1b,2b]",
                "-128",
                "127",
                "-129",
                "128",
                "3L",
                Value::Byte(i8::MIN),
                Value::Byte(i8::MAX),
            ),
            (
                "[I;1,2]",
                "-2147483648",
                "2147483647",
                "-2147483649",
                "2147483648",
                "3b",
                Value::Int(i32::MIN),
                Value::Int(i32::MAX),
            ),
            (
                "[L;1L,2L]",
                "-9223372036854775808",
                "9223372036854775807",
                "-9223372036854775809",
                "9223372036854775808",
                "3b",
                Value::Long(i64::MIN),
                Value::Long(i64::MAX),
            ),
        ] {
            let (_temp, view, cx) = editor_fixture(cx, sample);
            view.update(cx, |s, _| {
                s.tag_action(Tool::Row(0));
                s.tag_action(Tool::Mark(1, super::Pick::Extend));
                for bad in [low, high, wrong, "1e2", "2.5", "--4"] {
                    s.tags.value = bad.into();
                    s.tag_action(Tool::Set);
                    assert!(s.error, "{sample} accepted {bad}");
                    if bad == low || bad == high {
                        assert!(
                            s.status.contains(min) && s.status.contains(max),
                            "{}",
                            s.status
                        );
                    }
                    let e = s.inspector.as_ref().unwrap();
                    assert_eq!(e.history.cursor, 0);
                    assert_eq!(e.marked.count, 2);
                    assert_eq!(s.tags.value, bad);
                }
                s.tags.value = min.into();
                s.tag_action(Tool::Set);
                assert!(!s.error, "{}", s.status);
                s.tags.value = max.into();
                s.tag_action(Tool::Insert);
                assert!(!s.error, "{}", s.status);
                let e = s.inspector.as_ref().unwrap();
                for (i, expected) in [&first, &first, &last].into_iter().enumerate() {
                    let path = ["sample".into(), i.to_string()];
                    assert_eq!(e.doc.get("region", &path).unwrap().as_ref(), expected);
                }
                assert_eq!(e.history.cursor, 2);
                s.tag_action(Tool::Undo);
                s.tag_action(Tool::Undo);
                let e = s.inspector.as_ref().unwrap();
                assert_eq!(
                    *e.doc.get("region", &["sample".into()]).unwrap(),
                    fastsnbt::from_str::<Value>(sample).unwrap()
                );
            });
        }
    }

    #[gpui::test]
    fn array_entry_accepts_plain_decimal_and_typed_snbt_on_enter(cx: &mut TestAppContext) {
        let (_temp, view, cx) = editor_fixture(cx, "[L;0L]");
        for (text, value) in [("  +007  ", 7), ("-0009", -9), ("41L", 41)] {
            cx.simulate_keystrokes("home enter ctrl-a");
            cx.simulate_input(text);
            cx.simulate_keystrokes("enter");
            view.read_with(cx, |v, _| {
                assert!(!v.error, "{}", v.status);
                let editor = v.inspector.as_ref().unwrap();
                let stored = editor
                    .doc
                    .get("region", &["sample".into(), "0".into()])
                    .unwrap();
                assert_eq!(*stored, fastnbt::Value::Long(value));
            });
        }
    }

    #[gpui::test]
    fn dropping_a_conflicting_name_selects_the_first_free_suffix(cx: &mut TestAppContext) {
        let before = "{a:11,b:{a:22,a1:33,a3:44}}";
        let after = "{b:{a:22,a1:33,a2:11,a3:44}}";
        let (_temp, view, cx) = editor_fixture(cx, before);
        drag_row(cx, 0, 70., 214.);
        view.read_with(cx, |v, _| {
            let editor = v.inspector.as_ref().unwrap();
            assert!(!v.error, "{}", v.status);
            assert_eq!(editor.path, ["sample", "b"]);
            assert_eq!(editor.selected.as_deref(), Some("a2"));
            assert_eq!(v.tags.name, "a2");
            assert!(v.editing.is_some());
            assert_eq!(editor.history.cursor, 1);
        });
        for (keys, expected, cursor) in [
            ("enter", after, 1),
            ("ctrl-z", before, 0),
            ("ctrl-y", after, 1),
        ] {
            cx.simulate_keystrokes(keys);
            view.read_with(cx, |v, _| {
                let editor = v.inspector.as_ref().unwrap();
                assert!(!v.error, "{}", v.status);
                assert_eq!(editor.history.cursor, cursor);
                assert_eq!(
                    *editor.doc.get("region", &["sample".into()]).unwrap(),
                    fastsnbt::from_str::<fastnbt::Value>(expected).unwrap()
                );
            });
        }
    }

    #[gpui::test]
    fn suggested_drop_name_can_be_replaced_then_undone(cx: &mut TestAppContext) {
        let (_temp, view, cx) = editor_fixture(cx, "{a:11,b:{a:22}}");
        drag_row(cx, 0, 70., 214.);
        cx.simulate_input("custom");
        for (keys, expected) in [
            ("enter", "{b:{a:22,custom:11}}"),
            ("ctrl-z", "{b:{a:22,a1:11}}"),
            ("ctrl-z", "{a:11,b:{a:22}}"),
        ] {
            cx.simulate_keystrokes(keys);
            view.read_with(cx, |v, _| {
                assert!(!v.error, "{}", v.status);
                let editor = v.inspector.as_ref().unwrap();
                assert_eq!(
                    *editor.doc.get("region", &["sample".into()]).unwrap(),
                    fastsnbt::from_str::<fastnbt::Value>(expected).unwrap()
                );
            });
        }
    }

    #[gpui::test]
    fn oversized_drop_name_preserves_tree_and_history(cx: &mut TestAppContext) {
        use mca_selector::tags::Mutation;
        let (_temp, view, cx) = editor_fixture(cx, "{a:{}}");
        view.update(cx, |s, _| {
            // Exactly 65,535 bytes in modified UTF-8, with no room for "1".
            let name = format!("{}abc", "🌍".repeat(10922));
            let editor = s.inspector.as_mut().unwrap();
            for (path, value) in [
                (vec!["sample".into()], "11"),
                (vec!["sample".into(), "a".into()], "22"),
            ] {
                editor
                    .doc
                    .change("region", &path, Mutation::Insert(&name, value))
                    .unwrap();
            }
            let before = editor.doc.clone();
            s.tag_action(Tool::Move(1, super::DropTarget::Inside(0)));
            let editor = s.inspector.as_ref().unwrap();
            assert!(s.error, "{}", s.status);
            assert_eq!(editor.path, ["sample"]);
            assert_eq!(editor.history.cursor, 0);
            assert_eq!(
                editor.doc.get("region", &[]).unwrap(),
                before.get("region", &[]).unwrap()
            );
        });
    }

    #[gpui::test]
    fn dropping_into_list_and_lifting_to_parent_are_single_undo_steps(cx: &mut TestAppContext) {
        let (_temp, view, cx) = editor_fixture(cx, "{a:11,b:[22],c:33L}");
        drag_row(cx, 2, 70., 214.);
        view.read_with(cx, |v, _| {
            let editor = v.inspector.as_ref().unwrap();
            assert!(v.error);
            assert_eq!(editor.history.cursor, 0);
            assert_eq!(editor.path, ["sample"]);
        });
        drag_row(cx, 0, 70., 214.);
        view.read_with(cx, |v, _| {
            let editor = v.inspector.as_ref().unwrap();
            assert!(!v.error, "{}", v.status);
            assert_eq!(editor.path, ["sample", "b"]);
            assert_eq!(editor.selected.as_deref(), Some("1"));
            assert_eq!(v.tags.value, "11");
        });
        drag_row(cx, 1, 50., 98.);
        view.read_with(cx, |v, _| {
            let editor = v.inspector.as_ref().unwrap();
            assert!(!v.error, "{}", v.status);
            assert_eq!(editor.path, ["sample"]);
            assert_eq!(editor.selected.as_deref(), Some("Unknown"));
            assert_eq!(v.tags.value, "11");
            assert_eq!(editor.history.cursor, 2);
        });
        for (key, path, expected) in [
            ("ctrl-z", "sample/b", "{b:[22,11],c:33L}"),
            ("ctrl-z", "sample", "{a:11,b:[22],c:33L}"),
            ("ctrl-y", "sample/b", "{b:[22,11],c:33L}"),
            ("ctrl-y", "sample", "{Unknown:11,b:[22],c:33L}"),
        ] {
            cx.simulate_keystrokes(key);
            view.read_with(cx, |v, _| {
                let editor = v.inspector.as_ref().unwrap();
                assert!(!v.error, "{}", v.status);
                assert_eq!(editor.path.join("/"), path);
                let value = editor.doc.get("region", &["sample".into()]).unwrap();
                assert_eq!(
                    *value,
                    fastsnbt::from_str::<fastnbt::Value>(expected).unwrap()
                );
            });
        }
    }

    #[gpui::test]
    fn nested_value_drop_moves_inside_while_index_drop_reorders(cx: &mut TestAppContext) {
        let (_temp, view, cx) = editor_fixture(cx, "[{a:1},{b:2}]");
        let check = |cx: &mut gpui::VisualTestContext, path: &str, expected: &str| {
            view.read_with(cx, |v, _| {
                let editor = v.inspector.as_ref().unwrap();
                assert!(!v.error, "{}", v.status);
                assert_eq!(editor.path.join("/"), path);
                assert_eq!(editor.history.cursor, 1);
                let value = editor.doc.get("region", &["sample".into()]).unwrap();
                assert_eq!(
                    *value,
                    fastsnbt::from_str::<fastnbt::Value>(expected).unwrap()
                );
            });
        };
        drag_row(cx, 0, 70., 214.);
        check(cx, "sample", "[{b:2},{a:1}]");
        cx.simulate_keystrokes("ctrl-z");
        drag_row(cx, 0, 360., 214.);
        check(cx, "sample/0", "[{b:2,Unknown:{a:1}}]");
    }

    #[gpui::test]
    fn drop_cannot_move_another_array_entry_after_an_edit(cx: &mut TestAppContext) {
        let (_temp, view, cx) = editor_fixture(cx, "[I;11,22,33,44]");
        let read = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |v, _| {
                let editor = v.inspector.as_ref().unwrap();
                let value = editor.doc.get("region", &editor.path).unwrap();
                let fastnbt::Value::IntArray(array) = value.as_ref() else {
                    panic!()
                };
                array.to_vec()
            })
        };
        let start = point(px(70.), px(174.));
        let end = point(px(70.), px(254.));
        let begin = |cx: &mut gpui::VisualTestContext| {
            cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
            cx.simulate_mouse_move(
                point(px(95.), start.y),
                MouseButton::Left,
                Default::default(),
            );
            cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
        };
        begin(cx);
        // A keyboard edit can replace the row at the original numeric index.
        view.update(cx, |v, cx| {
            v.tag_action(Tool::Row(0));
            v.tag_action(Tool::Remove);
            assert!(!v.error, "{}", v.status);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(read(cx), [22, 33, 44]);
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        assert_eq!(read(cx), [22, 33, 44]);
        view.read_with(cx, |v, _| {
            assert!(v.error);
            assert_eq!(v.status, "The tags changed. Drag the row again.");
        });
        // A new drag on this revision must still work.
        begin(cx);
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        assert_eq!(read(cx), [33, 44, 22]);
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(read(cx), [22, 33, 44]);
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(read(cx), [11, 22, 33, 44]);
    }

    #[gpui::test]
    fn double_click_name_then_enter_undo_and_redo(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test");
        fixture::generate(&path, 1, false).unwrap();
        let world = World::open(&path).unwrap();
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let doc = Document::open(&world, &selection).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.inspector = Some(Editor::new(doc));
            studio
        });
        // Double-click inside the name column of the second row (InhabitedTime).
        let pos = point(px(61.), px(204.));
        cx.simulate_click(pos, Default::default());
        cx.simulate_event(MouseDownEvent {
            position: pos,
            button: MouseButton::Left,
            modifiers: Default::default(),
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: pos,
            button: MouseButton::Left,
            modifiers: Default::default(),
            click_count: 2,
        });
        view.read_with(cx, |v, _| {
            assert_eq!(v.tags.name, "InhabitedTime");
            assert!(v.editing.is_some());
        });
        cx.simulate_input("Visited");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |v, _| {
            let doc = &v.inspector.as_ref().unwrap().doc;
            assert!(doc.dirty(), "{}", v.status);
            assert!(doc.get("region", &["Visited".into()]).is_ok());
            assert!(doc.get("region", &["InhabitedTime".into()]).is_err());
        });
        cx.simulate_keystrokes("ctrl-z");
        view.read_with(cx, |v, _| {
            let doc = &v.inspector.as_ref().unwrap().doc;
            assert!(!doc.dirty());
            assert!(doc.get("region", &["InhabitedTime".into()]).is_ok());
        });
        for key in ["ctrl-shift-z", "ctrl-y"] {
            cx.simulate_keystrokes(key);
            view.read_with(cx, |v, _| {
                let doc = &v.inspector.as_ref().unwrap().doc;
                assert!(doc.dirty(), "{}: {}", key, v.status);
                assert!(doc.get("region", &["Visited".into()]).is_ok());
            });
            cx.simulate_keystrokes("ctrl-z");
        }
    }

    #[gpui::test]
    fn keyboard_tag_clipboard_and_text_editing_are_independent(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test");
        fixture::generate(&path, 1, false).unwrap();
        let world = World::open(&path).unwrap();
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let doc = Document::open(&world, &selection).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.inspector = Some(Editor::new(doc));
            studio
        });
        let pos = point(px(61.), px(204.));
        cx.simulate_click(pos, Default::default());
        cx.simulate_keystrokes("ctrl-c");
        view.read_with(cx, |v, _| {
            let state = v.inspector.as_ref().unwrap();
            assert_eq!(state.selected.as_deref(), Some("InhabitedTime"));
            assert!(state.clipboard.is_some(), "{}", v.status);
            assert!(!state.dirty());
        });
        // A text cut uses the ordinary GPUI test clipboard, never the tag.
        view.update_in(cx, |v, win, cx| {
            v.act(super::Action::Edit(super::Field::Name), win, cx);
        });
        cx.simulate_keystrokes("ctrl-a ctrl-x");
        view.read_with(cx, |v, _| {
            assert_eq!(v.tags.name, "");
            assert!(!v.inspector.as_ref().unwrap().dirty());
        });
        cx.simulate_keystrokes("ctrl-v");
        view.read_with(cx, |v, _| assert_eq!(v.tags.name, "InhabitedTime"));
        cx.simulate_keystrokes("escape ctrl-v");
        let check = |v: &Studio, present: bool| {
            let state = v.inspector.as_ref().unwrap();
            let tag = state.doc.get("region", &["InhabitedTime1".into()]);
            assert_eq!(tag.is_ok(), present, "{}", v.status);
            if present {
                assert_eq!(
                    tag.unwrap(),
                    state.doc.get("region", &["InhabitedTime".into()]).unwrap()
                );
            }
        };
        view.read_with(cx, |v, _| check(v, true));
        for (shortcut, present) in [
            ("ctrl-x", false),
            ("ctrl-z", true),
            ("ctrl-y", false),
            ("insert", true),
            ("delete", false),
            ("ctrl-z", true),
        ] {
            cx.simulate_keystrokes(shortcut);
            view.read_with(cx, |v, _| check(v, present));
        }
    }

    #[gpui::test]
    fn enter_on_width_preserves_overlapping_fields(cx: &mut TestAppContext) {
        use super::Field;
        use fastnbt::Value;
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("sample");
        fixture::generate(&source, 1, true).unwrap();
        let world = World::open(&source).unwrap();
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let mut editor = Editor::new(Document::open(&world, &selection).unwrap());
        editor.path = ["sections", "0", "block_states", "data"]
            .map(String::from)
            .to_vec();
        let words = |state: &Editor| {
            let data = state.doc.get("region", &state.path).unwrap();
            let Value::LongArray(a) = data.as_ref() else {
                panic!("missing long array")
            };
            a.to_vec()
        };
        let original = words(&editor);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.inspector = Some(editor);
            studio.tag_action(Tool::Split(true));
            studio.edit(Field::BitWidth);
            studio
        });
        cx.simulate_input("5");
        cx.simulate_keystrokes("enter");
        // Five-bit field 12 spans bits 60..63 of word 0 and bit 0 of word 1.
        let mut expected = original.clone();
        expected[0] ^= 0xf000_0000_0000_0000u64 as i64;
        expected[1] ^= 1;
        let old = ((original[0] as u64) >> 60) | ((original[1] as u64 & 1) << 4);
        view.update(cx, |s, cx| {
            let state = s.inspector.as_ref().unwrap();
            assert_eq!(state.packing, Some(super::Packing::new(5, true).unwrap()));
            assert!(!state.dirty());
            s.tag_action(Tool::Row(12));
            assert_eq!(s.tags.value, old.to_string());
            s.edit(Field::Value);
            cx.notify();
        });
        cx.simulate_input("32");
        cx.simulate_keystrokes("enter");
        view.update(cx, |s, cx| {
            let state = s.inspector.as_ref().unwrap();
            assert!(s.error && s.status.contains("31"), "{}", s.status);
            assert_eq!(words(state), original);
            assert!(!state.dirty());
            s.edit(Field::Value);
            cx.notify();
        });
        cx.simulate_input(&(old ^ 31).to_string());
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            assert!(!s.error, "{}", s.status);
            assert_eq!(words(s.inspector.as_ref().unwrap()), expected);
        });
        cx.simulate_keystrokes("ctrl-z");
        view.read_with(cx, |s, _| {
            assert_eq!(words(s.inspector.as_ref().unwrap()), original)
        });
    }

    #[test]
    fn packed_history_restores_layout_and_the_saved_copy() -> anyhow::Result<()> {
        use mca_selector::operations::{Edit, apply};
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("sample");
        let output = temp.path().join("edited");
        fixture::generate(&source, 1, true)?;
        let world = World::open(&source)?;
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let mut editor = Editor::new(Document::open(&world, &selection)?);
        editor.path = ["sections", "0", "block_states", "data"]
            .map(String::from)
            .to_vec();
        let mut input = Inputs {
            bits: "4".into(),
            ..Inputs::default()
        };
        editor.apply(Tool::Split(false), &mut input)?;
        input.index = "37".into();
        editor.apply(Tool::Jump, &mut input)?;
        for tool in [Tool::Copy, Tool::Cut, Tool::Paste, Tool::Remove] {
            assert!(editor.apply(tool, &mut input).is_err());
            assert!(editor.clipboard.is_none());
            assert!(!editor.dirty());
        }
        let old = input.value.clone();
        let new = if old == "1" { "2" } else { "1" };
        input.value = new.into();
        editor.apply(Tool::Set, &mut input)?;
        input.bits = "7".into();
        editor.apply(Tool::Undo, &mut input)?;
        assert!(!editor.doc.dirty());
        assert_eq!((editor.view.first, input.bits.as_str()), (28, "4"));
        editor.apply(Tool::Row(37), &mut input)?;
        assert_eq!(input.value, old);
        editor.apply(Tool::Raw, &mut input)?;
        editor.apply(Tool::Redo, &mut input)?;
        assert_eq!(editor.view.first, 28);
        assert_eq!(editor.packing, Some(super::Packing::new(4, false)?));
        editor.apply(Tool::Row(37), &mut input)?;
        assert_eq!(input.value, new);
        apply(&world, &selection, Edit::Tags(&editor.doc), &output)?;
        for (dir, expected) in [(&output, new), (&source, old.as_str())] {
            editor.doc = Document::open(&World::open(dir)?, &selection)?;
            editor.apply(Tool::Row(37), &mut input)?;
            assert_eq!(input.value, expected);
        }
        Ok(())
    }

    fn history_fixture() -> anyhow::Result<(tempfile::TempDir, World, Selection, Vec<i64>)> {
        use fastnbt::{ByteArray, LongArray, Value};
        use mca_selector::region::{Writer, encode};
        use std::fs;
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        let dir = src.join("region");
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
        let initial = vec![7i64; 1 << 17];
        let tag = Value::Compound(std::collections::HashMap::from([
            (
                "data".into(),
                Value::LongArray(LongArray::new(initial.clone())),
            ),
            (
                "extra".into(),
                Value::ByteArray(ByteArray::new(vec![19; 1 << 18])),
            ),
        ]));
        writer.push(0, 900, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        writer.finish()?;
        drop(tag);
        let world = World::open(&src)?;
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        Ok((tmp, world, selection, initial))
    }

    #[test]
    fn large_array_history_restores_branches_and_saves_exactly() -> anyhow::Result<()> {
        use fastnbt::Value;
        use mca_selector::operations::{Edit, apply};
        let (tmp, world, selection, mut expected) = history_fixture()?;
        let mut editor = Editor::new(Document::open(&world, &selection)?);
        editor.path = vec!["data".into()];
        let mut input = Inputs::default();
        for n in 0..12 {
            input.value = n.to_string();
            editor.apply(Tool::Insert, &mut input)?;
        }
        assert_eq!(editor.history.entries.len(), 12);
        for _ in 0..12 {
            editor.apply(Tool::Undo, &mut input)?;
        }
        assert!(!editor.dirty());
        assert!(editor.apply(Tool::Undo, &mut input).is_err());
        for n in 0..6 {
            editor.apply(Tool::Redo, &mut input)?;
            expected.push(n);
        }
        editor.apply(Tool::Row(2), &mut input)?;
        editor.apply(Tool::Remove, &mut input)?;
        expected.remove(2);
        assert!(editor.apply(Tool::Redo, &mut input).is_err());
        let out = tmp.path().join("copy");
        apply(&world, &selection, Edit::Tags(&editor.doc), &out)?;
        let saved = Document::open(&World::open(&out)?, &selection)?;
        let array = saved.get("region", &["data".into()])?;
        let Value::LongArray(words) = array.as_ref() else {
            anyhow::bail!("wrong type")
        };
        assert!(words.as_ref() == expected.as_slice());
        let original = Document::open(&world, &selection)?;
        assert_eq!(
            original.get("region", &["extra".into()])?,
            saved.get("region", &["extra".into()])?
        );
        assert!(!original.dirty());
        Ok(())
    }

    #[test]
    #[ignore = "measure array edits and undo history on a generated record"]
    fn benchmark_array_history() -> anyhow::Result<()> {
        use fastnbt::Value;
        use std::time::Instant;
        let (_tmp, world, selection, initial) = history_fixture()?;
        let labels = ["append", "remove", "paste", "set", "undo", "redo"];
        let mut samples = labels.map(|_| Vec::new());
        let check = |editor: &Editor, expected: &[i64]| -> anyhow::Result<()> {
            let array = editor.doc.get("region", &editor.path)?;
            let Value::LongArray(words) = array.as_ref() else {
                anyhow::bail!("wrong type")
            };
            assert!(words.as_ref() == expected);
            Ok(())
        };
        for trial in 0..=8 {
            let mut editor = Editor::new(Document::open(&world, &selection)?);
            editor.path = vec!["data".into()];
            let mut input = Inputs::default();
            editor.apply(Tool::Row(0), &mut input)?;
            editor.apply(Tool::Copy, &mut input)?;
            let mut expected = initial.clone();
            let mut time = |editor: &mut Editor,
                            input: &mut Inputs,
                            label: usize,
                            tool: Tool|
             -> anyhow::Result<()> {
                let start = Instant::now();
                editor.apply(tool, input)?;
                if trial > 0 {
                    samples[label].push(start.elapsed().as_nanos());
                }
                Ok(())
            };
            let mid = initial.len() / 2;
            for round in 0..3 {
                editor.apply(Tool::Row(mid), &mut input)?;
                input.value = (100 + round).to_string();
                time(&mut editor, &mut input, 0, Tool::Insert)?;
                expected.push(100 + round);
                check(&editor, &expected)?;
                editor.apply(Tool::Row(mid), &mut input)?;
                time(&mut editor, &mut input, 1, Tool::Remove)?;
                expected.remove(mid);
                check(&editor, &expected)?;
                editor.apply(Tool::Row(mid), &mut input)?;
                time(&mut editor, &mut input, 2, Tool::Paste)?;
                expected.insert(mid + 1, 7);
                check(&editor, &expected)?;
                editor.apply(Tool::Row(mid), &mut input)?;
                input.value = (-100 - round).to_string();
                time(&mut editor, &mut input, 3, Tool::Set)?;
                expected[mid] = -100 - round;
                check(&editor, &expected)?;
            }
            assert_eq!(editor.history.entries.len(), 12);
            for _ in 0..12 {
                time(&mut editor, &mut input, 4, Tool::Undo)?;
            }
            check(&editor, &initial)?;
            assert!(!editor.dirty());
            for _ in 0..12 {
                time(&mut editor, &mut input, 5, Tool::Redo)?;
            }
            check(&editor, &expected)?;
            assert!(editor.dirty());
        }
        for (label, mut group) in labels.into_iter().zip(samples) {
            group.sort_unstable();
            let mid = group.len() / 2;
            println!("{label} median_ns={}", (group[mid - 1] + group[mid]) / 2);
        }
        Ok(())
    }

    #[test]
    fn staged_edits_branch_only_on_success_and_limit_the_combined_history() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("test");
        fixture::generate(&path, 1, false)?;
        let world = World::open(&path)?;
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let mut editor = Editor::new(Document::open(&world, &selection)?);
        let mut inputs = Inputs::default();
        for i in 0..14 {
            inputs.name = format!("counter{i}");
            inputs.value = format!("{i}L");
            editor.apply(Tool::Insert, &mut inputs)?;
        }
        assert_eq!(editor.history.entries.len(), 12);
        for _ in 0..12 {
            editor.apply(Tool::Undo, &mut inputs)?;
        }
        assert!(editor.apply(Tool::Undo, &mut inputs).is_err());
        assert!(editor.doc.get("region", &["counter1".into()]).is_ok());
        assert!(editor.doc.get("region", &["counter2".into()]).is_err());
        inputs.name = "counter1".into();
        inputs.value = "13L".into();
        assert!(editor.apply(Tool::Insert, &mut inputs).is_err());
        editor.apply(Tool::Redo, &mut inputs)?;
        assert!(editor.doc.get("region", &["counter2".into()]).is_ok());
        inputs.name = "branch".into();
        inputs.value = "45".into();
        editor.apply(Tool::Insert, &mut inputs)?;
        assert!(editor.apply(Tool::Redo, &mut inputs).is_err());
        assert!(editor.doc.get("region", &["branch".into()]).is_ok());
        assert!(editor.doc.get("region", &["counter3".into()]).is_err());
        assert_eq!(editor.history.entries.len(), 2);
        Ok(())
    }
}
