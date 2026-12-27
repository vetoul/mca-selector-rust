//! A private, typed clipboard for one open NBT editor. Store just the selected
//! subtree in a one-key compound, even when it was an anonymous list member.
//! Its binary representation includes declared types of nested empty lists.
use super::{Document, IndexEdit, ListEdit, child, container_mut};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashMap;

pub struct CopiedTag {
    name: Option<String>,
    bytes: Vec<u8>,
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
    pub fn copy_tag(&self, layer: &str, path: &[String]) -> Result<CopiedTag> {
        let (key, parent) = path.split_last().context("select a tag to copy")?;
        let parent = self.get(layer, parent)?;
        let name = matches!(parent.as_ref(), Value::Compound(_)).then(|| key.clone());
        let value = child(&parent, key)?.into_owned();
        let wrapper = Value::Compound(HashMap::from([(String::new(), value)]));
        let source = self
            .layers
            .iter()
            .find(|l| l.name == layer)
            .context("layer absent")?;
        let edit = ListEdit::graft(path, &wrapper, &[String::new()])?;
        let bytes = crate::nbt_wire::encode_edit(&wrapper, source.bytes(), &edit)?;
        Ok(CopiedTag { name, bytes })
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
        let mut wrapper: HashMap<String, Value> = fastnbt::from_bytes(&tag.bytes)?;
        let item = wrapper.remove("").context("empty tag clipboard")?;
        let source =
            matches!(item, Value::Compound(_) | Value::List(_)).then_some(tag.bytes.as_slice());
        let name = tag.name.as_deref().unwrap_or("Unknown");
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
        graft_from: Option<&[u8]>,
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
        if let Some(bytes) = graft_from {
            let mut path = parent.to_vec();
            path.push(key);
            let source = [String::new()];
            let graft = ListEdit::graft(&source, &root, &path)?;
            layer.commit(root, &change, Some((bytes, &graft)))?;
        } else {
            layer.commit(root, &change, None)?;
        }
        Ok(row)
    }
}
