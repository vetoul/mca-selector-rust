//! A private clipboard for one open NBT editor. Keep a child in a one-key
//! compound to retain declared types of empty lists. A whole record already
//! owns its encoded bytes and can share them with the clipboard and history.
use super::{Document, Layer, ListEdit, ListPatch, array_len, child, container_mut, tag_type};
use crate::nbt_wire;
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
        let (key, parent_path) = path.split_last().context("select a tag to copy")?;
        let parent = self.get(layer, parent_path)?;
        let name = matches!(parent.as_ref(), Value::Compound(_)).then(|| key.clone());
        let value = child(&parent, key)?;
        let compound = matches!(value.as_ref(), Value::Compound(_));
        let source = self
            .layers
            .iter()
            .find(|l| l.name == layer)
            .context("layer absent")?;
        let bytes = if let Some(len) = array_len(&parent) {
            // Array elements have no tag header of their own. In a record
            // with duplicate names, verify the array path before using it.
            if source.rebuild_error.is_some() {
                nbt_wire::array_payload(source.bytes(), parent_path, tag_type(&parent), len)?;
            }
            fastnbt::to_bytes(&HashMap::from([("", value.as_ref())]))?
        } else {
            let bytes = nbt_wire::wrap_child(source.bytes(), path, tag_type(&value))?;
            if source.rebuild_error.is_some() {
                // An unrelated duplicate outside this subtree need not
                // prevent copying a field. A duplicate inside it would be
                // lost when pasting into another container.
                nbt_wire::editable(&bytes).context(super::TagInputError::Lossy)?;
            }
            bytes
        };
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
            Contents::Root(root) => {
                root.require_complete()?;
                (
                    "Unknown",
                    root.value.as_ref().clone(),
                    Some((root.bytes(), &[][..])),
                )
            }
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
        let node = self.get(layer, parent)?;
        if !matches!(node.as_ref(), Value::Compound(_)) {
            let len = super::length(&node).context("paste into a container")?;
            let index = match after {
                Some(i) if i < len => i + 1,
                Some(_) => bail!("choose an existing row"),
                None => len,
            };
            if matches!(node.as_ref(), Value::List(_)) {
                return self.edit_list(
                    layer,
                    parent,
                    Some(index),
                    ListPatch::Insert(item, graft_from),
                );
            }
            self.resize_array(layer, parent, index, Some(item))?;
            return Ok(index);
        }
        ensure!(after.is_none(), "named tags are sorted by key");
        let layer = self.layer_mut(layer)?;
        layer.require_complete()?;
        let mut root = layer.value.as_ref().clone();
        let Value::Compound(map) = container_mut(&mut root, parent)? else {
            bail!("paste into a compound")
        };
        let key = unique_name(map, name);
        let row = map.keys().filter(|k| **k < key).count();
        map.insert(key.clone(), item);
        if let Some((bytes, source)) = graft_from {
            let mut path = parent.to_vec();
            path.push(key);
            let graft = ListEdit::graft(source, &root, &path)?;
            layer.commit(root, &ListEdit::Unchanged, Some((bytes, &graft)))?;
        } else {
            layer.commit(root, &ListEdit::Unchanged, None)?;
        }
        Ok(row)
    }
}
