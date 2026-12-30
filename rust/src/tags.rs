//! Typed single-chunk edits. Keep original bytes for an optimistic concurrency check.
use crate::{
    nbt_wire::{IndexEdit, ListEdit},
    packing::Packing,
    region::{LAYERS, Reader},
    selection::{Region, Selection},
    world::World,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{Tag, Value};
use std::{borrow::Cow, sync::Arc};

#[path = "tag_clipboard.rs"]
mod clipboard;
pub use clipboard::CopiedTag;
#[path = "tag_create.rs"]
mod create;
pub use create::{NewTag, TagTarget};
#[path = "tag_fill.rs"]
mod fill;
pub use fill::ArrayFill;
#[path = "tag_move.rs"]
mod movement;
#[path = "tag_scalar.rs"]
mod scalar;
pub use scalar::ScalarError;

#[derive(Clone)]
pub struct Document {
    pub x: i32,
    pub z: i32,
    paths: crate::world::Layers,
    // Original records outlive their editable roots, including across delete
    // and recreate. History snapshots share the original bytes.
    source: Arc<Source>,
    layers: Vec<Layer>,
}

struct Source {
    position: (Region, usize),
    records: Vec<(&'static str, Arc<Vec<u8>>)>,
}

pub(crate) struct LayerEdit<'a> {
    pub region: Region,
    pub slot: usize,
    pub before: Option<&'a [u8]>,
    pub after: Option<&'a [u8]>,
}

#[derive(Clone)]
struct Layer {
    name: &'static str,
    value: Arc<Value>,
    bytes: Arc<Vec<u8>>,
}

// Share the encoder's allocation between history snapshots. Avoid retaining
// spare space beyond the size charged to the history budget.
fn history_bytes(mut bytes: Vec<u8>) -> Arc<Vec<u8>> {
    bytes.shrink_to_fit();
    Arc::new(bytes)
}

impl Layer {
    fn empty(name: &'static str) -> Result<Self> {
        let value = Value::Compound(Default::default());
        Ok(Self {
            name,
            bytes: history_bytes(fastnbt::to_bytes(&value)?),
            value: Arc::new(value),
        })
    }

    fn bytes(&self) -> &[u8] {
        &self.bytes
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
        self.bytes = history_bytes(encoded);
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
    ArrayEntry,
    Destination,
    Duplicate(String),
}

impl std::fmt::Display for TagMoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ArrayEntry => f.write_str("Reorder array values within their array"),
            Self::Destination => f.write_str("Drop the tag onto a Compound or List tag"),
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
    type_name(tag_type(value))
}

fn tag_type(value: &Value) -> Tag {
    match value {
        Value::Byte(_) => Tag::Byte,
        Value::Short(_) => Tag::Short,
        Value::Int(_) => Tag::Int,
        Value::Long(_) => Tag::Long,
        Value::Float(_) => Tag::Float,
        Value::Double(_) => Tag::Double,
        Value::String(_) => Tag::String,
        Value::List(_) => Tag::List,
        Value::Compound(_) => Tag::Compound,
        Value::IntArray(_) => Tag::IntArray,
        Value::ByteArray(_) => Tag::ByteArray,
        Value::LongArray(_) => Tag::LongArray,
    }
}

pub fn type_name(tag: Tag) -> &'static str {
    match tag {
        Tag::End => "End",
        Tag::Byte => "Byte",
        Tag::Short => "Short",
        Tag::Int => "Int",
        Tag::Long => "Long",
        Tag::Float => "Float",
        Tag::Double => "Double",
        Tag::String => "String",
        Tag::List => "List",
        Tag::Compound => "Compound",
        Tag::IntArray => "Int array",
        Tag::ByteArray => "Byte array",
        Tag::LongArray => "Long array",
    }
}

pub fn length(v: &Value) -> Option<usize> {
    match v {
        Value::Compound(c) => Some(c.len()),
        Value::List(l) => Some(l.len()),
        _ => array_len(v),
    }
}

fn array_len(v: &Value) -> Option<usize> {
    match v {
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

// fastsnbt 0.3 tries numbers and booleans before bare strings. It can
// consume the "inf" in infested_stone and then expect a comma. Quote
// whole words with that ambiguity, leaving actual scalars unchanged.
fn ambiguous_word(input: &str) -> Option<&str> {
    let prefix = input.strip_prefix('-').unwrap_or(input).get(..3)?;
    let boolean = input.starts_with("true") || input.starts_with("false");
    if !boolean && !prefix.eq_ignore_ascii_case("inf") && !prefix.eq_ignore_ascii_case("nan") {
        return None;
    }
    let len = input
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || b"_-.+".contains(b))
        .count();
    let word = &input[..len];
    let number = word.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(word);
    if matches!(word, "true" | "false")
        || ["inf", "-inf", "nan", "infinity", "-infinity"]
            .iter()
            .any(|name| word.eq_ignore_ascii_case(name) || number.eq_ignore_ascii_case(name))
    {
        return None;
    }
    Some(word)
}

pub(crate) fn parse(text: &str) -> Result<Value> {
    ensure!(text.len() <= 1024 * 1024, TagInputError::TooLarge);
    // fastsnbt expects compact separators. Remove formatting whitespace
    // during the existing depth check, leaving quotes and escapes intact.
    // Never join adjacent tokens such as "1 2" or "north east".
    let text = text.trim();
    let mut compact = String::new();
    let mut copied = 0;
    let mut space = None;
    let mut quote = None;
    let mut escaped = false;
    let mut depth = 0i32;
    for (i, c) in text.char_indices() {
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
            continue;
        }
        if c.is_ascii_whitespace() {
            space.get_or_insert(i);
            continue;
        }
        if let Some(start) = space.take() {
            let before = text.as_bytes()[start - 1];
            if matches!(before, b',' | b':' | b';' | b'[' | b'{')
                || matches!(c, ',' | ':' | ']' | '}')
            {
                compact.push_str(&text[copied..start]);
                copied = i;
            }
        }
        if i >= copied
            && matches!(c, 'i' | 'I' | 'n' | 'N' | '-' | 't' | 'f')
            && (i == copied || matches!(text.as_bytes()[i - 1], b':' | b'[' | b',' | b'{'))
            && let Some(word) = ambiguous_word(&text[i..])
        {
            compact.push_str(&text[copied..i]);
            compact.push('"');
            compact.push_str(word);
            compact.push('"');
            copied = i + word.len();
        }
        if matches!(c, '"' | '\'') {
            quote = Some(c);
        } else if matches!(c, '[' | '{') {
            depth += 1;
        } else if matches!(c, ']' | '}') {
            depth -= 1;
        }
        ensure!((0..=64).contains(&depth), TagInputError::Unbalanced);
    }
    ensure!(depth == 0 && quote.is_none(), TagInputError::Incomplete);
    let input = if copied == 0 {
        text
    } else {
        compact.push_str(&text[copied..]);
        &compact
    };
    let v: Value = fastsnbt::from_str(input).context(TagInputError::Syntax)?;
    validate(&v, 0)?;
    Ok(v)
}
// NBT counts bytes in Java modified UTF-8. NUL doubles in size, and
// supplementary characters take six bytes. Short strings always fit.
fn check_string_length(text: &str) -> Result<()> {
    let limit = usize::from(u16::MAX);
    if text.len() > limit / 2 {
        ensure!(
            text.len() <= limit && cesu8::to_java_cesu8(text).len() <= limit,
            ScalarError::StringLength
        );
    }
    Ok(())
}

fn validate(v: &Value, depth: usize) -> Result<()> {
    ensure!(depth <= 96, TagInputError::TooDeep);
    match v {
        Value::List(list) => {
            for el in list {
                ensure!(tag_type(el) == tag_type(&list[0]), TagInputError::MixedList);
                validate(el, depth + 1)?;
            }
        }
        Value::Compound(map) => {
            for (key, el) in map {
                check_string_length(key)?;
                validate(el, depth + 1)?;
            }
        }
        Value::String(text) => check_string_length(text)?,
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
fn insert_child<'p>(
    node: &mut Value,
    path: &'p [String],
    name: &str,
    value: impl FnOnce() -> Result<Value>,
) -> Result<ListEdit<'p>> {
    match node {
        Value::Compound(map) => {
            ensure!(
                !name.is_empty() && !map.contains_key(name),
                TagInputError::Name
            );
            map.insert(name.into(), value()?);
            Ok(ListEdit::Unchanged)
        }
        Value::List(items) => {
            items.push(value()?);
            Ok(ListEdit::Entries {
                parent: path,
                from: items.len() - 1,
                edit: IndexEdit::Insert,
            })
        }
        _ => bail!("select a compound or list"),
    }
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
            Mutation::Insert(name, text) => return insert_child(node, path, name, || parse(text)),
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
            Mutation::Insert(_, text) => return insert_child(node, path, "", || parse(text)),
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
        _ => *node = updated_array(node, key, change)?,
    }
    Ok(ListEdit::Unchanged)
}

fn updated_array(node: &Value, key: &str, change: Mutation<'_>) -> Result<Value> {
    Ok(match node {
        Value::ByteArray(a) => Value::ByteArray(fastnbt::ByteArray::new(edit_array(
            a.to_vec(),
            key,
            change,
            |v| match v {
                Value::Byte(n) => Ok(n),
                _ => bail!("expected a byte such as 1b"),
            },
        )?)),
        Value::IntArray(a) => Value::IntArray(fastnbt::IntArray::new(edit_array(
            a.to_vec(),
            key,
            change,
            |v| match v {
                Value::Int(n) => Ok(n),
                _ => bail!("expected an integer"),
            },
        )?)),
        Value::LongArray(a) => Value::LongArray(fastnbt::LongArray::new(edit_array(
            a.to_vec(),
            key,
            change,
            |v| match v {
                Value::Long(n) => Ok(n),
                _ => bail!("expected a long such as 1L"),
            },
        )?)),
        _ => bail!("this tag cannot hold child entries"),
    })
}

impl Document {
    pub fn open(world: &World, selection: &Selection) -> Result<Self> {
        // An explicitly selected slot can hold just POI or entity data.
        // Keep the existing terrain-intersection rule for larger selections.
        let (r, i) = if !selection.inverted
            && selection.regions.len() == 1
            && let Some((&r, mask)) = selection.regions.first_key_value()
            && mask.len() == 1
        {
            (r, mask.indices().next().context("empty selection")?)
        } else {
            world.single_chunk(selection)?
        };
        Region::new(r.0, r.1)?;
        let (x, z) = r.chunk(i);
        let mut layers = vec![];
        let terrain = world.regions.get(&r).is_some_and(|m| m.contains(i));
        for name in LAYERS {
            let dir = world.layers.dir(name);
            if !world.revision.has_region(name, r) {
                ensure!(name != "region" || !terrain, "chunk is no longer available");
                continue;
            }
            let mut reader = Reader::open_slot(dir, r, i)?;
            ensure!(
                name != "region" || terrain == reader.mask.contains(i),
                "chunk is no longer available"
            );
            if !reader.mask.contains(i) {
                continue;
            }
            let mut data = vec![];
            reader.decode(i, &mut Vec::new(), &mut data)?;
            let value: Value = fastnbt::from_bytes(&data)?;
            ensure!(matches!(value, Value::Compound(_)), "invalid root tag");
            layers.push(Layer {
                name,
                value: Arc::new(value),
                bytes: history_bytes(data),
            });
        }
        Ok(Self {
            x,
            z,
            paths: world.layers.clone(),
            source: Arc::new(Source {
                position: (r, i),
                records: layers.iter().map(|l| (l.name, l.bytes.clone())).collect(),
            }),
            layers,
        })
    }
    pub fn layers(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.layers.iter().map(|l| l.name)
    }

    pub fn has_root(&self, name: &str) -> bool {
        self.layers().any(|layer| layer == name)
    }

    /// Add an empty compound in this slot only. Do not infer a Minecraft
    /// version or populate schema-dependent fields on the user's behalf.
    pub fn create_root(&mut self, name: &str) -> Result<()> {
        self.insert_root(name, Layer::empty)
    }

    fn insert_root(
        &mut self,
        name: &str,
        build: impl FnOnce(&'static str) -> Result<Layer>,
    ) -> Result<()> {
        let index = LAYERS
            .iter()
            .position(|&layer| layer == name)
            .context("unknown layer")?;
        ensure!(!self.has_root(name), "layer already exists");
        let layer = build(LAYERS[index])?;
        let at = self
            .layers()
            .filter(|n| LAYERS[..index].contains(n))
            .count();
        self.layers.insert(at, layer);
        Ok(())
    }

    pub fn remove_root(&mut self, name: &str) -> Result<()> {
        let index = self
            .layers
            .iter()
            .position(|l| l.name == name)
            .context("layer absent")?;
        self.layers.remove(index);
        Ok(())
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
        if matches!(mutation, Mutation::Shift(_) | Mutation::Set(_))
            && let Some((key, parent)) = path.split_last()
            && let Some(len) = array_len(self.get(layer, parent)?.as_ref())
        {
            let i = at(key, len)?;
            match mutation {
                Mutation::Set(text) => {
                    return self.fill_array(
                        layer,
                        parent,
                        std::slice::from_ref(&(i..i + 1)),
                        ArrayFill::Raw(text),
                    );
                }
                Mutation::Shift(by) => {
                    return self.swap_array(layer, parent, i, shifted(i, by, len)?);
                }
                _ => unreachable!(),
            }
        }
        self.modify(layer, |root| update(root, path, mutation))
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
        LAYERS
            .into_iter()
            .filter_map(|name| self.layer_edit(name)?.after)
            .map(<[u8]>::len)
            .sum()
    }
    pub fn dirty(&self) -> bool {
        LAYERS
            .into_iter()
            .any(|name| self.layer_edit(name).is_some())
    }
    pub(crate) fn validate_source(&self, world: &World) -> Result<()> {
        ensure!(self.paths == world.layers, "wrong world for edited chunk");
        ensure!(self.dirty(), "No changes to save");
        ensure!(
            Region::at(self.x, self.z) == self.source.position,
            "edited chunk coordinates changed"
        );
        Ok(())
    }

    pub(crate) fn layer_edit(&self, name: &str) -> Option<LayerEdit<'_>> {
        let before = self
            .source
            .records
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, bytes)| bytes);
        let after = self
            .layers
            .iter()
            .find(|l| l.name == name)
            .map(|l| &l.bytes);
        match (before, after) {
            (None, None) => return None,
            (Some(a), Some(b)) if Arc::ptr_eq(a, b) => return None,
            _ => {}
        }
        let (region, slot) = self.source.position;
        Some(LayerEdit {
            region,
            slot,
            before: before.map(|v| v.as_slice()),
            after: after.map(|v| v.as_slice()),
        })
    }
}

#[test]
fn history_reuses_full_buffers_and_detaches_only_on_success() -> Result<()> {
    let value = fastnbt::nbt!({"a": 1});
    let data = fastnbt::to_bytes(&value)?.into_boxed_slice().into_vec();
    let allocation = data.as_ptr();
    let mut layer = Layer {
        name: "region",
        value: Arc::new(value.clone()),
        bytes: history_bytes(data),
    };
    let original = layer.clone();
    assert_eq!(layer.bytes.as_ptr(), allocation);
    assert!(Arc::ptr_eq(&original.bytes, &layer.bytes));

    let invalid = Value::List(vec![Value::Int(1), Value::Long(2)]);
    assert!(layer.commit(invalid, &ListEdit::Unchanged, None).is_err());
    assert!(Arc::ptr_eq(&original.bytes, &layer.bytes));
    assert!(Arc::ptr_eq(&original.value, &layer.value));

    let value = fastnbt::nbt!({"a": 2});
    layer.commit(value.clone(), &ListEdit::Unchanged, None)?;
    assert!(!Arc::ptr_eq(&original.bytes, &layer.bytes));
    assert_eq!(
        fastnbt::from_bytes::<Value>(original.bytes())?,
        fastnbt::nbt!({"a": 1})
    );
    assert_eq!(fastnbt::from_bytes::<Value>(layer.bytes())?, value);
    Ok(())
}

#[cfg(test)]
mod snbt_tests {
    use super::*;

    #[test]
    fn scalar_prefixes_do_not_split_bare_names() -> Result<()> {
        for word in [
            "infested_deepslate",
            "Infested",
            "infinite",
            "nanotube",
            "true_north",
            "falsehood",
        ] {
            assert_eq!(parse(word)?, Value::String(word.into()));
            let formatted = format!("{{ {word} : [ {word} , '{word}' ] }}");
            let quoted = format!("{{'{word}':['{word}','{word}']}}");
            assert_eq!(parse(&formatted)?, parse(&quoted)?);
        }
        assert_eq!(parse("Inf")?, Value::Double(f64::INFINITY));
        assert_eq!(parse("-inff")?, Value::Float(f32::NEG_INFINITY));
        assert!(matches!(parse("NaNd")?, Value::Double(v) if v.is_nan()));
        assert_eq!(parse("'true'")?, Value::String("true".into()));
        assert_eq!(parse("0b")?, Value::Byte(0));
        assert!(parse("{Name:infested stone}").is_err());
        Ok(())
    }

    #[test]
    fn formatted_snbt_keeps_string_contents_and_numeric_types() -> Result<()> {
        let formatted = r#" {
            'a b' : [ { k : "雪 , [ ] \" q", n : 1b }, { k: ' a: b ', n: 2b } ],
            values : [I; -4, 5, 32 ], longs : [L; 1L, -9L ], bytes : [B; 0b, 1b ],
            blank : { }, empty : [ ]
        } "#;
        let compact = r#"{'a b':[{k:"雪 , [ ] \" q",n:1b},{k:' a: b ',n:2b}],values:[I;-4,5,32],longs:[L;1L,-9L],bytes:[B;0b,1b],blank:{},empty:[]}"#;
        assert_eq!(parse(formatted)?, parse(compact)?);
        assert_eq!(parse("\t '  x  ' \r\n")?, Value::String("  x  ".into()));
        for invalid in [
            "[1 2]",
            "{ x : north east }",
            "{x:1 b}",
            "1 .2",
            "{ x : 1 y : 2 }",
            "[1, 2b]",
        ] {
            assert!(parse(invalid).is_err(), "{invalid}");
        }
        Ok(())
    }
}
