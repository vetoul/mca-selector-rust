//! Atomic drops in the NBT editor. Both ends of a move share one layer snapshot.
use super::{
    Document, IndexEdit, ListEdit, TagMoveError, clipboard::unique_name, container_mut, keys,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;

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

impl Document {
    /// Reorder an indexed container, drop onto a sibling in a compound,
    /// or lift to the parent when there is no target row.
    pub fn move_row(
        &mut self,
        layer: &str,
        path: &[String],
        from: usize,
        to: Option<usize>,
    ) -> Result<()> {
        let Some(index) = to else {
            return self.move_into(layer, path, from, None).map(|_| ());
        };
        ensure!(index != from, "Choose a different row");
        let source = self.get(layer, path)?;
        match source.as_ref() {
            Value::Compound(_) => return self.move_into(layer, path, from, to).map(|_| ()),
            Value::List(_) => {
                return self.modify(layer, |root| {
                    let Value::List(items) = container_mut(root, path)? else {
                        bail!(TagMoveError::Destination)
                    };
                    reorder(items, from, index)?;
                    Ok(ListEdit::Entries {
                        parent: path,
                        from,
                        edit: IndexEdit::Move(index),
                    })
                });
            }
            Value::ByteArray(_) | Value::IntArray(_) | Value::LongArray(_) => {}
            _ => bail!(TagMoveError::Destination),
        }
        let end = from
            .max(index)
            .checked_add(1)
            .context("Index out of range")?;
        let moved = from.min(index)..end;
        self.patch_array(layer, path, std::iter::once(moved), |array| match array {
            Value::ByteArray(items) => reorder(items, from, index),
            Value::IntArray(items) => reorder(items, from, index),
            Value::LongArray(items) => reorder(items, from, index),
            _ => bail!(TagMoveError::Destination),
        })
    }

    /// Move into a sibling container or the parent. Return the container's
    /// path and the moved row as they appear *after* removal and insertion.
    pub fn move_into(
        &mut self,
        layer: &str,
        path: &[String],
        from: usize,
        to: Option<usize>,
    ) -> Result<(Vec<String>, usize)> {
        self.relocate(layer, path, from, to, false)
    }

    /// Interactive drops use the first available numeric suffix, like paste.
    /// Programmatic moves still reject a collision unless explicitly requested.
    pub fn drop_into(
        &mut self,
        layer: &str,
        path: &[String],
        from: usize,
        to: Option<usize>,
    ) -> Result<(Vec<String>, usize)> {
        self.relocate(layer, path, from, to, true)
    }

    fn relocate(
        &mut self,
        layer: &str,
        path: &[String],
        from: usize,
        to: Option<usize>,
        number_duplicates: bool,
    ) -> Result<(Vec<String>, usize)> {
        ensure!(to != Some(from), "Choose a different row");
        let layer = self.layer_mut(layer)?;
        let mut root = layer.value.as_ref().clone();
        let source = container_mut(&mut root, path)?;
        let mut dest = path.to_vec();
        if let Some(index) = to {
            let key = match source {
                Value::List(list) => {
                    ensure!(index < list.len(), "Missing destination");
                    (index - usize::from(from < index)).to_string()
                }
                _ => keys(source, index, 1)
                    .pop()
                    .context("Missing destination")?,
            };
            dest.push(key);
        } else {
            dest.pop().context("Already at the root")?;
        }

        let key = keys(source, from, 1).pop().context("Missing source")?;
        let mut original = path.to_vec();
        original.push(key.clone());
        let (name, value) = match source {
            Value::Compound(map) => {
                let value = map.remove(&key).context("Missing tag")?;
                (Some(key), value)
            }
            Value::List(list) => (None, list.remove(from)),
            _ => bail!(TagMoveError::ArrayEntry),
        };

        let (key, row) = match container_mut(&mut root, &dest)? {
            Value::Compound(map) => {
                let key = match name {
                    None => unique_name(map, "Unknown"),
                    Some(key) if !map.contains_key(&key) => key,
                    Some(key) if number_duplicates => unique_name(map, &key),
                    Some(key) => bail!(TagMoveError::Duplicate(key)),
                };
                let row = map.keys().filter(|k| **k < key).count();
                map.insert(key.clone(), value);
                (key, row)
            }
            Value::List(list) => {
                let row = list.len();
                list.push(value);
                (row.to_string(), row)
            }
            _ => bail!(TagMoveError::Destination),
        };

        dest.push(key);
        let edit = ListEdit::relocate(&original, &root, &dest)?;
        // Commit validates list homogeneity and any type declared on an empty list.
        layer.commit(root, &edit, None)?;
        dest.pop();
        Ok((dest, row))
    }
}
