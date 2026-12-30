//! A private clipboard for one open NBT editor. Keep a child in a one-key
//! compound to retain declared types of empty lists. A whole record already
//! owns its encoded bytes and can share them with the clipboard and history.
use super::{Document, IndexEdit, Layer, ListEdit, child, container_mut};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashMap;

pub struct CopiedTag(Contents);

enum Contents {
    Root(Layer),
    Child {
        name: Option<String>,
        bytes: Vec<u8>,
        compound: bool,
    },
}

impl CopiedTag {
    pub fn is_compound(&self) -> bool {
        matches!(
            self.0,
            Contents::Root(_) | Contents::Child { compound: true, .. }
        )
    }
}

fn unwrap_child(bytes: &[u8]) -> Result<Value> {
    let mut wrapper: HashMap<String, Value> = fastnbt::from_bytes(bytes)?;
    wrapper.remove("").context("empty tag clipboard")
}

pub(super) fn unique_name(map: &HashMap<String, Value>, name: &str) -> String {
    if !map.contains_key(name) {
        return name.to_owned();
    }
    // Use the same first free numeric suffix as the Java tree editor.
    let mut number = 1;
    loop {
        let candidate = format!("{name}{number}");
        if !map.contains_key(&candidate) {
            return candidate;
        }
        number += 1;
    }
}

fn inserted<T: Copy>(array: &[T], index: usize, value: T) -> Vec<T> {
    let mut new = Vec::with_capacity(array.len() + 1);
    new.extend_from_slice(&array[..index]);
    new.push(value);
    new.extend_from_slice(&array[index..]);
    new
}

impl Document {
    /// Capture the current revision, including any staged edits and the
    /// original root name. Later edits replace the buffers in the document.
    pub fn copy_root(&self, layer: &str) -> Result<CopiedTag> {
        let root = self
            .layers
            .iter()
            .find(|l| l.name == layer)
            .context("layer absent")?;
        Ok(CopiedTag(Contents::Root(root.clone())))
    }

    /// Only fill an absent record. A child becomes an unnamed root, without
    /// the surrounding key or the name of the record it came from.
    pub fn paste_root(&mut self, layer: &str, tag: &CopiedTag) -> Result<()> {
        ensure!(tag.is_compound(), "Only a compound can become a root");
        self.insert_root(layer, |name| match &tag.0 {
            Contents::Root(root) => Ok(Layer {
                name,
                ..root.clone()
            }),
            Contents::Child { bytes, .. } => {
                let item = unwrap_child(bytes)?;
                let mut target = Layer::empty(name)?;
                let source = [String::new()];
                let graft = ListEdit::graft(&source, &item, &[])?;
                target.commit(item, &ListEdit::Unchanged, Some((bytes, &graft)))?;
                Ok(target)
            }
        })
    }

    pub fn copy_tag(&self, layer: &str, path: &[String]) -> Result<CopiedTag> {
        let (key, parent) = path.split_last().context("select a tag to copy")?;
        let parent = self.get(layer, parent)?;
        let name = matches!(parent.as_ref(), Value::Compound(_)).then(|| key.clone());
        let value = child(&parent, key)?.into_owned();
        let compound = matches!(value, Value::Compound(_));
        let wrapper = Value::Compound(HashMap::from([(String::new(), value)]));
        let source = self
            .layers
            .iter()
            .find(|l| l.name == layer)
            .context("layer absent")?;
        let edit = ListEdit::graft(path, &wrapper, &[String::new()])?;
        let bytes = crate::nbt_wire::encode_edit(&wrapper, source.bytes(), &edit)?;
        Ok(CopiedTag(Contents::Child {
            name,
            bytes,
            compound,
        }))
    }

    /// Insert into a compound or indexed container. With an indexed selection
    /// insert after that entry, otherwise append. Return the new displayed row.
    pub fn paste_tag(
        &mut self,
        layer: &str,
        parent: &[String],
        after: Option<usize>,
        tag: &CopiedTag,
    ) -> Result<usize> {
        let key = [String::new()];
        let (name, item, source) = match &tag.0 {
            Contents::Root(root) => (
                "Unknown",
                root.value.as_ref().clone(),
                Some((root.bytes(), &[][..])),
            ),
            Contents::Child { name, bytes, .. } => {
                let item = unwrap_child(bytes)?;
                let source = matches!(item, Value::Compound(_) | Value::List(_))
                    .then_some((bytes.as_slice(), key.as_slice()));
                (name.as_deref().unwrap_or("Unknown"), item, source)
            }
        };
        self.insert_item(layer, parent, after, name, item, source)
    }

    // Insert a typed value directly. Only a pasted subtree carries source
    // bytes with nested empty-list declarations to transfer.
    pub(super) fn insert_item(
        &mut self,
        layer: &str,
        parent: &[String],
        after: Option<usize>,
        name: &str,
        item: Value,
        graft_from: Option<(&[u8], &[String])>,
    ) -> Result<usize> {
        let layer = self.layer_mut(layer)?;
        let mut root = layer.value.as_ref().clone();
        let target = container_mut(&mut root, parent)?;
        let mut change = ListEdit::Unchanged;
        let (key, row) = if let Value::Compound(map) = target {
            ensure!(after.is_none(), "named tags are sorted by key");
            let key = unique_name(map, name);
            let position = map.keys().filter(|k| **k < key).count();
            map.insert(key.clone(), item);
            (key, position)
        } else {
            let len = super::length(target).context("paste into a container")?;
            let index = match after {
                Some(i) if i < len => i + 1,
                Some(_) => bail!("choose an existing row"),
                None => len,
            };
            match (target, item) {
                (Value::List(items), value) => {
                    items.insert(index, value);
                    change = ListEdit::Entries {
                        parent,
                        from: index,
                        edit: IndexEdit::Insert,
                    };
                }
                (Value::ByteArray(a), Value::Byte(n)) => {
                    *a = fastnbt::ByteArray::new(inserted(a, index, n));
                }
                (Value::IntArray(a), Value::Int(n)) => {
                    *a = fastnbt::IntArray::new(inserted(a, index, n));
                }
                (Value::LongArray(a), Value::Long(n)) => {
                    *a = fastnbt::LongArray::new(inserted(a, index, n));
                }
                _ => bail!("the copied tag must match the array type"),
            }
            (index.to_string(), index)
        };
        if let Some((bytes, source)) = graft_from {
            let mut path = parent.to_vec();
            path.push(key);
            let graft = ListEdit::graft(source, &root, &path)?;
            layer.commit(root, &change, Some((bytes, &graft)))?;
        } else {
            layer.commit(root, &change, None)?;
        }
        Ok(row)
    }
}
