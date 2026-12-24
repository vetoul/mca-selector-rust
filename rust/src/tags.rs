//! Typed single-chunk edits. Keep original bytes for an optimistic concurrency check.
use crate::{
    nbt_wire::{IndexEdit, ListEdit},
    packing::Packing,
    region::{LAYERS, Reader},
    selection::{Region, Selection},
    world::World,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::{borrow::Cow, sync::Arc};

#[path = "tag_clipboard.rs"]
mod clipboard;
pub use clipboard::CopiedTag;
#[path = "tag_fill.rs"]
mod fill;
pub use fill::ArrayFill;

#[derive(Clone)]
pub struct Document {
    pub x: i32,
    pub z: i32,
    paths: crate::world::Layers,
    layers: Vec<Layer>,
}
#[derive(Clone)]
struct Layer {
    name: &'static str,
    original: Arc<[u8]>,
    value: Arc<Value>,
    edited: Option<Arc<[u8]>>,
}

impl Layer {
    fn bytes(&self) -> &[u8] {
        self.edited.as_deref().unwrap_or(&self.original)
    }

    fn commit(
        &mut self,
        value: Value,
        edit: &ListEdit<'_>,
        incoming: Option<(&[u8], &ListEdit<'_>)>,
    ) -> Result<()> {
        validate(&value, 0)?;
        let encoded = crate::nbt_wire::encode_inputs(&value, self.bytes(), edit, incoming)?;
        self.value = Arc::new(value);
        self.edited = Some(encoded.into());
        Ok(())
    }
}

/// Distinguish validation failures from arbitrary file and parser messages.
/// Keep the original diagnostics for CLI users and the desktop Details dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagInputError {
    TooLarge,
    Unbalanced,
    Incomplete,
    Syntax,
    TooDeep,
    MixedList,
    Name,
}

impl std::fmt::Display for TagInputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "SNBT exceeds 1 MiB",
            Self::Unbalanced => "unbalanced or deeply nested SNBT",
            Self::Incomplete => "incomplete SNBT",
            Self::Syntax => "invalid SNBT",
            Self::TooDeep => "tag nesting exceeds 96 levels",
            Self::MixedList => "list entries must have a single tag type",
            Self::Name => "enter a unique name",
        })
    }
}

impl std::error::Error for TagInputError {}

/// Keep a conflicting name in the diagnostic, outside the localized hint.
#[derive(Debug, PartialEq, Eq)]
pub enum TagMoveError {
    NamedOnly,
    Destination,
    Duplicate(String),
}

impl std::fmt::Display for TagMoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NamedOnly => f.write_str("Only named tags can move to the parent"),
            Self::Destination => f.write_str("Drop a named tag into another compound"),
            Self::Duplicate(name) => write!(f, "A tag named {name} already exists there"),
        }
    }
}

impl std::error::Error for TagMoveError {}

pub enum Mutation<'a> {
    Set(&'a str),
    Insert(&'a str, &'a str),
    Remove,
    Rename(&'a str),
    Shift(isize),
}

pub fn kind(value: &Value) -> &'static str {
    match value {
        Value::Byte(_) => "Byte",
        Value::Short(_) => "Short",
        Value::Int(_) => "Int",
        Value::Long(_) => "Long",
        Value::Float(_) => "Float",
        Value::Double(_) => "Double",
        Value::String(_) => "String",
        Value::List(_) => "List",
        Value::Compound(_) => "Compound",
        Value::IntArray(_) => "Int array",
        Value::ByteArray(_) => "Byte array",
        Value::LongArray(_) => "Long array",
    }
}

pub fn length(v: &Value) -> Option<usize> {
    match v {
        Value::Compound(c) => Some(c.len()),
        Value::List(l) => Some(l.len()),
        Value::IntArray(a) => Some(a.len()),
        Value::LongArray(a) => Some(a.len()),
        Value::ByteArray(a) => Some(a.len()),
        _ => None,
    }
}
pub fn keys(v: &Value, start: usize, limit: usize) -> Vec<String> {
    if let Value::Compound(entries) = v {
        if start >= entries.len() || limit == 0 {
            return Vec::new();
        }
        // Narrow the unordered keys to the requested ranks before sorting.
        // Movement and paste order must agree with the visible page.
        let mut names = entries.keys().collect::<Vec<_>>();
        if start > 0 {
            names.select_nth_unstable(start);
        }
        let page = &mut names[start..];
        let page = if page.len() > limit {
            page.select_nth_unstable(limit).0
        } else {
            page
        };
        page.sort_unstable();
        page.iter().map(|key| (*key).clone()).collect()
    } else {
        (start..length(v).unwrap_or(0))
            .take(limit)
            .map(|n| n.to_string())
            .collect()
    }
}
fn at(s: &str, n: usize) -> Result<usize> {
    let i = s.parse::<usize>().context("expected a numeric index")?;
    ensure!(i < n, "index out of range");
    Ok(i)
}
pub fn child<'a>(parent: &'a Value, key: &str) -> Result<Cow<'a, Value>> {
    Ok(match parent {
        Value::Compound(c) => Cow::Borrowed(c.get(key).context("unknown tag")?),
        Value::List(l) => Cow::Borrowed(&l[at(key, l.len())?]),
        Value::IntArray(a) => Cow::Owned(Value::Int(a[at(key, a.len())?])),
        Value::ByteArray(a) => Cow::Owned(Value::Byte(a[at(key, a.len())?])),
        Value::LongArray(a) => Cow::Owned(Value::Long(a[at(key, a.len())?])),
        _ => bail!("not a container"),
    })
}

pub(crate) fn parse(text: &str) -> Result<Value> {
    ensure!(text.len() <= 1024 * 1024, TagInputError::TooLarge);
    let mut quote = None;
    let mut escaped = false;
    let mut depth = 0i32;
    for c in text.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
        } else if matches!(c, '"' | '\'') {
            quote = Some(c);
        } else if matches!(c, '[' | '{') {
            depth += 1;
        } else if matches!(c, ']' | '}') {
            depth -= 1;
        }
        ensure!((0..=64).contains(&depth), TagInputError::Unbalanced);
    }
    ensure!(depth == 0 && quote.is_none(), TagInputError::Incomplete);
    let v: Value = fastsnbt::from_str(text.trim()).context(TagInputError::Syntax)?;
    validate(&v, 0)?;
    Ok(v)
}
fn validate(v: &Value, depth: usize) -> Result<()> {
    ensure!(depth <= 96, TagInputError::TooDeep);
    match v {
        Value::List(list) => {
            for el in list {
                ensure!(kind(el) == kind(&list[0]), TagInputError::MixedList);
                validate(el, depth + 1)?;
            }
        }
        Value::Compound(map) => {
            for el in map.values() {
                validate(el, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn container_mut<'a>(root: &'a mut Value, path: &[String]) -> Result<&'a mut Value> {
    let mut node = root;
    for key in path {
        node = match node {
            Value::Compound(map) => map.get_mut(key).context("unknown tag")?,
            Value::List(list) => {
                let i = at(key, list.len())?;
                &mut list[i]
            }
            _ => bail!("cannot traverse this tag"),
        };
    }
    Ok(node)
}
fn edit_array<T: Copy>(
    mut a: Vec<T>,
    key: &str,
    change: Mutation<'_>,
    convert: impl Fn(Value) -> Result<T>,
) -> Result<Vec<T>> {
    match change {
        Mutation::Insert(_, s) => a.push(convert(parse(s)?)?),
        Mutation::Set(s) => {
            let i = at(key, a.len())?;
            a[i] = convert(parse(s)?)?;
        }
        Mutation::Remove => {
            a.remove(at(key, a.len())?);
        }
        Mutation::Shift(by) => {
            let i = at(key, a.len())?;
            let j = shifted(i, by, a.len())?;
            a.swap(i, j);
        }
        Mutation::Rename(_) => bail!("array entries cannot be renamed"),
    }
    Ok(a)
}
fn shifted(i: usize, by: isize, len: usize) -> Result<usize> {
    i.checked_add_signed(by)
        .filter(|&n| n < len)
        .context("cannot move past the end")
}
fn update<'p>(root: &mut Value, path: &'p [String], change: Mutation<'_>) -> Result<ListEdit<'p>> {
    let (node, key) = if matches!(change, Mutation::Insert(..)) {
        (container_mut(root, path)?, "")
    } else {
        let (key, parents) = path.split_last().context("select a tag")?;
        (container_mut(root, parents)?, key.as_str())
    };
    match node {
        Value::Compound(map) => match change {
            Mutation::Insert(name, text) => {
                ensure!(
                    !name.is_empty() && !map.contains_key(name),
                    TagInputError::Name
                );
                map.insert(name.into(), parse(text)?);
            }
            Mutation::Set(text) => {
                let current = map.get_mut(key).context("missing tag")?;
                *current = parse(text)?;
            }
            Mutation::Rename(name) => {
                ensure!(
                    !name.is_empty() && !map.contains_key(name),
                    TagInputError::Name
                );
                let value = map.remove(key).context("missing tag")?;
                map.insert(name.into(), value);
                return Ok(ListEdit::keys(&path[..path.len() - 1], &[key], &[name]));
            }
            Mutation::Remove => {
                map.remove(key).context("missing tag")?;
            }
            Mutation::Shift(_) => bail!("compound tags are unordered"),
        },
        Value::List(items) => match change {
            Mutation::Insert(_, text) => {
                items.push(parse(text)?);
                return Ok(ListEdit::Entries {
                    parent: path,
                    from: items.len() - 1,
                    edit: IndexEdit::Insert,
                });
            }
            Mutation::Set(text) => {
                let i = at(key, items.len())?;
                items[i] = parse(text)?;
            }
            Mutation::Remove => {
                let i = at(key, items.len())?;
                items.remove(i);
                return Ok(ListEdit::Entries {
                    parent: &path[..path.len() - 1],
                    from: i,
                    edit: IndexEdit::Remove,
                });
            }
            Mutation::Shift(by) => {
                let i = at(key, items.len())?;
                let j = shifted(i, by, items.len())?;
                items.swap(i, j);
                return Ok(ListEdit::Entries {
                    parent: &path[..path.len() - 1],
                    from: i,
                    edit: IndexEdit::Swap(j),
                });
            }
            Mutation::Rename(_) => bail!("list entries cannot be renamed"),
        },
        Value::ByteArray(a) => {
            *a = fastnbt::ByteArray::new(edit_array(a.to_vec(), key, change, |v| match v {
                Value::Byte(n) => Ok(n),
                _ => bail!("expected a byte such as 1b"),
            })?)
        }
        Value::IntArray(a) => {
            *a = fastnbt::IntArray::new(edit_array(a.to_vec(), key, change, |v| match v {
                Value::Int(n) => Ok(n),
                _ => bail!("expected an integer"),
            })?)
        }
        Value::LongArray(a) => {
            *a = fastnbt::LongArray::new(edit_array(a.to_vec(), key, change, |v| match v {
                Value::Long(n) => Ok(n),
                _ => bail!("expected a long such as 1L"),
            })?)
        }
        _ => bail!("this tag cannot hold child entries"),
    }
    Ok(ListEdit::Unchanged)
}

/// Move the item to its new index, preserving the order of all other items.
fn reorder<T>(values: &mut [T], from: usize, to: usize) -> Result<()> {
    ensure!(
        from < values.len() && to < values.len(),
        "Index out of range"
    );
    if from < to {
        values[from..=to].rotate_left(1);
    } else {
        values[to..=from].rotate_right(1);
    }
    Ok(())
}

fn relocate_row<'p>(
    root: &mut Value,
    path: &'p [String],
    from: usize,
    to: Option<usize>,
) -> Result<ListEdit<'p>> {
    ensure!(to != Some(from), "Choose a different row");
    let source = container_mut(root, path)?;
    if let Some(index) = to {
        match source {
            Value::List(items) => {
                reorder(items, from, index)?;
                return Ok(ListEdit::Entries {
                    parent: path,
                    from,
                    edit: IndexEdit::Move(index),
                });
            }
            Value::ByteArray(items) => {
                return reorder(items, from, index).map(|_| ListEdit::Unchanged);
            }
            Value::IntArray(items) => {
                return reorder(items, from, index).map(|_| ListEdit::Unchanged);
            }
            Value::LongArray(items) => {
                return reorder(items, from, index).map(|_| ListEdit::Unchanged);
            }
            _ => {}
        }
    }
    // The caller edits a private copy. A rejected target cannot detach a live tag.
    let mut target = path.to_vec();
    if let Some(index) = to {
        target.push(
            keys(source, index, 1)
                .pop()
                .context("Missing destination")?,
        );
    } else {
        target.pop().context("Already at the root")?;
    }
    let key = keys(source, from, 1).pop().context("Missing source")?;
    let Value::Compound(map) = source else {
        bail!(TagMoveError::NamedOnly)
    };
    let value = map.remove(&key).context("Missing tag")?;
    let Value::Compound(dest) = container_mut(root, &target)? else {
        bail!(TagMoveError::Destination)
    };
    ensure!(!dest.contains_key(&key), TagMoveError::Duplicate(key));
    let edit = if to.is_some() {
        ListEdit::keys(
            path,
            &[&key],
            &[target.last().context("Missing destination")?, &key],
        )
    } else {
        ListEdit::keys(
            &path[..target.len()],
            &[path.last().context("Already at the root")?, &key],
            &[&key],
        )
    };
    dest.insert(key, value);
    Ok(edit)
}

impl Document {
    pub fn open(world: &World, selection: &Selection) -> Result<Self> {
        let (r, i) = world.single_chunk(selection)?;
        let (x, z) = r.chunk(i);
        let mut layers = vec![];
        for name in LAYERS {
            let dir = world.layers.dir(name);
            if name != "region" && !dir.join(r.name()).try_exists()? {
                continue;
            }
            let mut reader = Reader::open_slot(dir, r, i)?;
            if !reader.mask.contains(i) {
                ensure!(name != "region", "chunk is no longer available");
                continue;
            }
            let mut data = vec![];
            reader.decode(i, &mut Vec::new(), &mut data)?;
            let value: Value = fastnbt::from_bytes(&data)?;
            ensure!(matches!(value, Value::Compound(_)), "invalid root tag");
            layers.push(Layer {
                name,
                value: Arc::new(value),
                original: data.into(),
                edited: None,
            });
        }
        Ok(Self {
            x,
            z,
            paths: world.layers.clone(),
            layers,
        })
    }
    pub fn layers(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.layers.iter().map(|l| l.name)
    }
    pub fn get(&self, layer: &str, path: &[String]) -> Result<Cow<'_, Value>> {
        let v = self
            .layers
            .iter()
            .find(|l| l.name == layer)
            .context("layer absent")?
            .value
            .as_ref();
        let Some((key, parents)) = path.split_last() else {
            return Ok(Cow::Borrowed(v));
        };
        let mut parent = v;
        for k in parents {
            let Cow::Borrowed(child) = child(parent, k)? else {
                bail!("invalid array path")
            };
            parent = child;
        }
        child(parent, key)
    }
    pub fn change(&mut self, layer: &str, path: &[String], mutation: Mutation<'_>) -> Result<()> {
        self.modify(layer, |root| update(root, path, mutation))
    }

    /// A target row reorders indexed containers or names a sibling compound.
    /// Passing no target lifts a named tag to the parent compound.
    pub fn move_row(
        &mut self,
        layer: &str,
        path: &[String],
        from: usize,
        to: Option<usize>,
    ) -> Result<()> {
        self.modify(layer, |root| relocate_row(root, path, from, to))
    }

    pub fn set_bits(
        &mut self,
        layer: &str,
        path: &[String],
        packing: Packing,
        index: usize,
        value: u64,
    ) -> Result<()> {
        let end = index.checked_add(1).context("Field index out of bounds")?;
        self.fill_array(
            layer,
            path,
            std::slice::from_ref(&(index..end)),
            ArrayFill::Packed(packing, value),
        )
    }

    fn modify<'p>(
        &mut self,
        layer: &str,
        change: impl FnOnce(&mut Value) -> Result<ListEdit<'p>>,
    ) -> Result<()> {
        let layer = self.layer_mut(layer)?;
        let mut value = layer.value.as_ref().clone();
        let edit = change(&mut value)?;
        layer.commit(value, &edit, None)
    }

    fn layer_mut(&mut self, name: &str) -> Result<&mut Layer> {
        self.layers
            .iter_mut()
            .find(|l| l.name == name)
            .context("layer absent")
    }

    pub fn edit_bytes(&self) -> usize {
        self.layers
            .iter()
            .filter_map(|l| l.edited.as_ref())
            .map(|b| b.len())
            .sum()
    }
    pub fn dirty(&self) -> bool {
        self.layers.iter().any(|l| l.edited.is_some())
    }
    pub(crate) fn validate_source(&self, world: &World) -> Result<()> {
        ensure!(self.paths == world.layers, "wrong world for edited chunk");
        ensure!(self.dirty(), "No changes to save");
        let (r, i) = Region::at(self.x, self.z);
        for layer in self.layers.iter().filter(|l| l.edited.is_some()) {
            ensure!(
                Reader::open(world.layers.dir(layer.name), r)?
                    .mask
                    .contains(i),
                "edited chunk disappeared"
            );
        }
        Ok(())
    }
    pub(crate) fn replacement(&self, layer: &str, position: (i32, i32)) -> Option<(&[u8], &[u8])> {
        if position != (self.x, self.z) {
            return None;
        }
        let l = self.layers.iter().find(|l| l.name == layer)?;
        Some((&l.original, l.edited.as_deref()?))
    }
}
