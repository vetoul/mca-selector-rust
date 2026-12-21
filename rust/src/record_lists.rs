//! Empty lists have no element type in fastnbt::Value. During section
//! edits, carry original list indices through filtering, appending and
//! sorting. Both inputs can supply metadata for one output chunk.
use super::{ListEdit, Step, encode_inputs};
use anyhow::{Context, Result};
use fastnbt::Value;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct SectionEdits {
    pub source: Records,
    pub destination: Records,
}

#[derive(Default)]
pub(crate) struct Records {
    // Original index -> output index. Missing records have no output path.
    lists: HashMap<&'static str, Vec<Option<u32>>>,
    poi: Option<HashMap<String, String>>,
    starts: Starts,
    poi_records: HashMap<String, Vec<Option<u32>>>,
}

#[derive(Default)]
pub(crate) struct Start {
    pub removed: bool,
    pub children: Vec<Option<u32>>,
    pub children_only: bool,
    pub renamed: Option<Vec<u8>>,
}

impl Start {
    pub fn appended(&mut self, indices: &[Option<u32>]) {
        self.children_only = true;
        for index in &mut self.children {
            *index = index.and_then(|i| indices[i as usize]);
        }
    }

    fn remap<'a>(&'a self, name: &mut &'a [u8], rest: &mut [Step<'a>]) -> bool {
        if self.removed {
            return false;
        }
        if let Some(new) = &self.renamed {
            *name = new;
        }
        if let [Step::Key(b"Children"), Step::Index(i), ..] = rest {
            return move_index(&self.children, i);
        }
        !self.children_only
    }
}

fn retained(items: &mut Vec<Value>, mut keep: impl FnMut(&mut Value) -> bool) -> Vec<Option<u32>> {
    let mut next = 0;
    let mut positions = Vec::with_capacity(items.len());
    items.retain_mut(|item| {
        let retain = keep(item);
        positions.push(retain.then_some(next));
        next += u32::from(retain);
        retain
    });
    positions
}

fn move_index(order: &[Option<u32>], index: &mut usize) -> bool {
    let Some(Some(to)) = order.get(*index) else {
        return false;
    };
    *index = *to as usize;
    true
}

// Each spelling pair is distinct in NBT. Keep the original wire names for
// matching, even for a modded family name encoded with modified UTF-8.
type Starts = HashMap<(&'static [u8], &'static [u8]), HashMap<Vec<u8>, Start>>;

impl Records {
    pub fn start(&mut self, parent: &'static str, key: &'static str, name: &str) -> &mut Start {
        self.starts
            .entry((parent.as_bytes(), key.as_bytes()))
            .or_default()
            .entry(cesu8::to_java_cesu8(name).into_owned())
            .or_default()
    }

    pub fn list(&mut self, name: &'static str, size: usize) -> &mut [Option<u32>] {
        self.lists.entry(name).or_insert_with(|| vec![None; size])
    }

    pub fn poi(&mut self) -> &mut HashMap<String, String> {
        self.poi.get_or_insert_with(HashMap::new)
    }

    /// A block replacement can follow DeleteSections in the same operation.
    /// Compose both changes so paths still refer to the *original* indices.
    pub fn filter(
        &mut self,
        key: &'static str,
        items: &mut Vec<Value>,
        keep: impl FnMut(&mut Value) -> bool,
    ) {
        let order = retained(items, keep);
        if let Some(previous) = self.lists.get_mut(key) {
            for index in previous {
                *index = index.and_then(|i| order.get(i as usize).copied().flatten());
            }
        } else {
            self.lists.insert(key, order);
        }
    }

    pub fn clear(&mut self, key: &'static str) {
        self.lists.insert(key, Vec::new());
    }

    pub fn filter_poi(
        &mut self,
        y: i32,
        items: &mut Vec<Value>,
        keep: impl FnMut(&mut Value) -> bool,
    ) {
        self.poi_records
            .insert(y.to_string(), retained(items, keep));
    }

    fn poi_order(&self, key: &[u8]) -> Option<&[Option<u32>]> {
        let name = std::str::from_utf8(key).ok()?;
        let to = match &self.poi {
            Some(moved) => moved.get(name)?.as_str(),
            None => name,
        };
        self.poi_records.get(to).map(Vec::as_slice)
    }

    pub(super) fn list_root(&self, path: &[Step<'_>]) -> bool {
        let path = path.strip_prefix(&[Step::Key(b"Level")]).unwrap_or(path);
        // A surviving element supplies the type at serialization. Do not
        // allocate a patch or re-walk the output just for populated lists.
        let moves = match path {
            [Step::Key(name)] => std::str::from_utf8(name)
                .ok()
                .and_then(|key| self.lists.get(key))
                .map(Vec::as_slice),
            [
                Step::Key(b"Sections"),
                Step::Key(key),
                Step::Key(b"Records"),
            ] => self.poi_order(key),
            _ => None,
        };
        moves.is_some_and(|order| order.iter().all(Option::is_none))
    }

    pub(super) fn remap<'a>(&'a self, path: &mut [Step<'a>], incoming: bool) -> bool {
        let path = if matches!(path.first(), Some(Step::Key(b"Level"))) {
            &mut path[1..]
        } else {
            path
        };
        if let [
            Step::Key(parent),
            Step::Key(key),
            Step::Key(name),
            rest @ ..,
        ] = path
            && let Some(families) = self.starts.get(&(*parent, *key))
            && let Some(start) = families.get(*name)
        {
            return start.remap(name, rest);
        }
        if let [
            Step::Key(b"Sections"),
            Step::Key(key),
            Step::Key(b"Records"),
            Step::Index(i),
            ..,
        ] = path
            && let Some(order) = self.poi_order(key)
            && !move_index(order, i)
        {
            return false;
        }
        if let [Step::Key(b"Sections"), Step::Key(key), ..] = path
            && let Some(sections) = &self.poi
        {
            let Some(to) = std::str::from_utf8(key).ok().and_then(|s| sections.get(s)) else {
                return false;
            };
            *key = to.as_bytes();
            return true;
        }
        if let [Step::Key(name), Step::Index(index), ..] = path
            && let Ok(key) = std::str::from_utf8(name)
            && let Some(moves) = self.lists.get(key)
        {
            return move_index(moves, index);
        }
        // A partial merge retains the destination root and extension tags.
        !incoming || self.list_root(path)
    }

    pub fn encode(&self, value: &Value, data: &[u8]) -> Result<Vec<u8>> {
        super::encode_edit(value, data, &ListEdit::Records(self, false))
    }
}

impl SectionEdits {
    /// The destination comes first. Only terrain sections then sort by Y.
    pub fn append(
        &mut self,
        name: &'static str,
        split: usize,
        entries: &mut Vec<Value>,
    ) -> Result<()> {
        let sections = entries.len() > 1 && matches!(name, "sections" | "Sections");
        let mut sorted = Vec::new();
        if sections {
            let mut indexed = entries.drain(..).enumerate().collect::<Vec<_>>();
            indexed.sort_by_key(|(_, e)| crate::query::get(e, "Y").and_then(Value::as_i64));
            sorted.resize(indexed.len(), 0);
            for (old, entry) in indexed {
                sorted[old] = entries.len();
                entries.push(entry);
            }
        }
        for (records, offset) in [(&mut self.destination, 0), (&mut self.source, split)] {
            if let Some(indices) = records.lists.get_mut(name) {
                for pos in indices.iter_mut().flatten() {
                    let joined = offset + *pos as usize;
                    *pos = if sections {
                        *sorted.get(joined).context("missing merged section")? as u32
                    } else {
                        joined as u32
                    };
                }
            }
        }
        Ok(())
    }

    pub fn encode(&self, value: &Value, data: &[u8], base: Option<&[u8]>) -> Result<Vec<u8>> {
        match base {
            Some(original) => encode_inputs(
                value,
                original,
                &ListEdit::Records(&self.destination, false),
                Some((data, &ListEdit::Records(&self.source, true))),
            ),
            None => self.source.encode(value, data),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::Sections;
    use fastnbt::{Tag, nbt};

    // Supply and check real wire types without depending on map iteration
    // order or on Value equality (which erases these distinctions).
    fn positions(raw: &[u8]) -> Result<Vec<usize>> {
        let (mut input, _) = super::super::Walk::new(raw)?;
        let mut positions = Vec::new();
        input.visit(Tag::Compound, 1, &mut |_, _, len, remaining| {
            if len == 0 {
                positions.push(raw.len() - remaining);
            }
            Ok(())
        })?;
        Ok(positions)
    }
    fn typed(value: &Value, kinds: &[Tag]) -> Result<Vec<u8>> {
        let mut raw = fastnbt::to_bytes(value)?;
        let locations = positions(&raw)?;
        assert_eq!(locations.len(), kinds.len());
        for (offset, kind) in locations.into_iter().zip(kinds) {
            raw[offset] = *kind as u8;
        }
        Ok(raw)
    }
    fn kinds(bytes: &[u8]) -> Result<Vec<u8>> {
        Ok(positions(bytes)?.into_iter().map(|i| bytes[i]).collect())
    }

    #[test]
    fn sorted_sections_keep_source_and_destination_list_types() -> Result<()> {
        let mut src = nbt!({"DataVersion":3465, "yPos":-4, "sections":[
            {"Y":-1i8,"typed":[]},{"Y":2i8,"typed":[]}
        ]});
        let mut dst = nbt!({"DataVersion":3465,"yPos":-4,"sections":[
            {"Y":4i8,"typed":[]},{"Y":3i8,"typed":[]},{"Y":-2i8,"typed":[]}
        ]});
        let source = typed(&src, &[Tag::Byte, Tag::Double])?;
        let base = typed(&dst, &[Tag::String, Tag::Int, Tag::Compound])?;
        let mut edits = SectionEdits::default();
        let slice = Sections::parse("2", 1)?;
        let span = slice.extract(&mut src, "region", &mut edits.source)?;
        slice.merge(&mut src, &mut dst, "region", span, &mut edits)?;
        let out = edits.encode(&dst, &source, Some(&base))?;
        assert_eq!(
            kinds(&out)?,
            [Tag::Compound as u8, Tag::Double as u8, Tag::String as u8]
        );
        Ok(())
    }

    #[test]
    fn legacy_filters_compose_and_preserve_the_type_of_an_emptied_list() -> Result<()> {
        let mut world = nbt!({"Level":{"TileEntities":[{"x":[]},{"x":[]},{"x":[]}]}});
        let bytes = typed(&world, &[Tag::Int, Tag::Byte, Tag::Float])?;
        let mut edits = Records::default();
        for expected in [Tag::Float, Tag::Compound] {
            let Value::List(objects) = crate::sections::body(&mut world)?
                .get_mut("TileEntities")
                .unwrap()
            else {
                panic!()
            };
            for _ in 0..objects.len().min(2) {
                let mut remove = true;
                edits.filter("TileEntities", objects, |_| !std::mem::take(&mut remove));
            }
            assert_eq!(kinds(&edits.encode(&world, &bytes)?)?, [expected as u8]);
        }
        Ok(())
    }
}
