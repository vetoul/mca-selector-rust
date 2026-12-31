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

/// Old palette slot to compacted slot. Unreferenced states have no destination.
pub(crate) type PaletteOrder = Vec<Option<u16>>;

#[derive(Default)]
struct ListOrder {
    // Original index -> output index. Removed records have no output path.
    positions: Vec<Option<u32>>,
    // Unlike an entity or section, a cleared row still occupies a slot.
    keep_empty_rows: bool,
}

impl ListOrder {
    fn cleared(&self, index: usize) -> bool {
        self.keep_empty_rows && self.positions.get(index) == Some(&None)
    }
}

#[derive(Default)]
pub(crate) struct Records {
    lists: HashMap<&'static str, ListOrder>,
    // Keep nested upgrade ticks separate from identically named mod tags.
    pub(crate) upgrade_ticks: std::collections::BTreeMap<&'static str, Vec<Option<u32>>>,
    poi: Option<HashMap<String, String>>,
    starts: Starts,
    poi_records: HashMap<String, Vec<Option<u32>>>,
    // The section key uses its post-DeleteSections position. Only palettes
    // containing empty lists need to keep a second level of indices.
    palettes: HashMap<(&'static [u8], usize), PaletteOrder>,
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
        &mut self
            .lists
            .entry(name)
            .or_insert_with(|| ListOrder {
                positions: vec![None; size],
                keep_empty_rows: false,
            })
            .positions
    }

    pub fn keep_empty_rows(&mut self, name: &'static str, keep: bool) {
        if let Some(order) = self.lists.get_mut(name) {
            order.keep_empty_rows = keep;
        }
    }

    /// Emptying a packed tick row does not shift later rows. A preceding
    /// DeleteSections may already have cleared other rows in the same list.
    pub fn clear_row(&mut self, name: &'static str, count: usize, row: usize) -> Result<()> {
        let order = self.lists.entry(name).or_insert_with(|| ListOrder {
            positions: (0..count as u32).map(Some).collect(),
            keep_empty_rows: true,
        });
        *order
            .positions
            .get_mut(row)
            .context("missing original tick row")? = None;
        order.keep_empty_rows = true;
        Ok(())
    }

    pub fn palette(&mut self, key: &'static str, section: usize, indices: PaletteOrder) {
        self.palettes.insert((key.as_bytes(), section), indices);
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
            for index in &mut previous.positions {
                *index = index.and_then(|i| order.get(i as usize).copied().flatten());
            }
        } else {
            self.lists.insert(
                key,
                ListOrder {
                    positions: order,
                    keep_empty_rows: false,
                },
            );
        }
    }

    pub fn clear(&mut self, key: &'static str) {
        self.lists.insert(key, ListOrder::default());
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
            [Step::Key(b"UpgradeData"), Step::Key(name)] => std::str::from_utf8(name)
                .ok()
                .and_then(|key| self.upgrade_ticks.get(key))
                .map(Vec::as_slice),
            [Step::Key(name)] => std::str::from_utf8(name)
                .ok()
                .and_then(|key| self.lists.get(key))
                .map(|order| order.positions.as_slice()),
            [Step::Key(name), Step::Index(index)] => {
                return std::str::from_utf8(name)
                    .ok()
                    .and_then(|key| self.lists.get(key))
                    .is_some_and(|order| order.cleared(*index));
            }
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
            Step::Key(b"UpgradeData"),
            Step::Key(name),
            Step::Index(index),
            ..,
        ] = path
            && let Some(order) = std::str::from_utf8(name)
                .ok()
                .and_then(|key| self.upgrade_ticks.get(key))
        {
            return move_index(order, index);
        }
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
        if let [Step::Key(name), Step::Index(index), rest @ ..] = path {
            let order = std::str::from_utf8(name)
                .ok()
                .and_then(|key| self.lists.get(key));
            if let Some(order) = order
                && !move_index(&order.positions, index)
            {
                return rest.is_empty() && order.cleared(*index);
            }
            if let [Step::Key(b"Palette"), Step::Index(slot), ..]
            | [
                Step::Key(b"block_states"),
                Step::Key(b"palette"),
                Step::Index(slot),
                ..,
            ] = rest
                && let Some(palette) = self.palettes.get(&(*name, *index))
            {
                let Some(Some(new)) = palette.get(*slot) else {
                    return false;
                };
                *slot = usize::from(*new);
            }
            if order.is_some() {
                return true;
            }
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
            if let Some(order) = records.lists.get_mut(name) {
                for pos in order.positions.iter_mut().flatten() {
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
    fn cleared_rows_keep_their_list_types_in_both_layouts() -> Result<()> {
        for name in [
            "PostProcessing",
            "ToBeTicked",
            "LiquidsToBeTicked",
            "Lights",
        ] {
            for wrapped in [true, false] {
                // One empty row outside the range, one empty row inside it
                // and a populated short list that becomes empty.
                let mut level = nbt!({"yPos":-1i8});
                let Value::Compound(tags) = &mut level else {
                    unreachable!()
                };
                tags.insert(name.into(), nbt!([[], [], [12i16]]));
                let chunk = if wrapped {
                    nbt!({"Level":level})
                } else {
                    level
                };
                let input = typed(&chunk, &[Tag::Byte, Tag::Int])?;
                for cut in [false, true] {
                    let mut changed = chunk.clone();
                    let slice = Sections::parse("0:1", 0)?;
                    let mut records = Records::default();
                    if cut {
                        slice.cut(&mut changed, "region", &mut records)?;
                    } else {
                        assert!(slice.clear(&mut changed, "region", &mut records)?);
                    }
                    let output = records.encode(&changed, &input)?;
                    assert_eq!(
                        kinds(&output)?,
                        [Tag::Byte as u8, Tag::Int as u8, Tag::Short as u8],
                        "{name} {wrapped} {cut}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn upgrade_tick_extensions_follow_their_original_row_after_splicing() -> Result<()> {
        let tick = |y| nbt!({"x":16,"y":y,"z":1,"mod:extra":[]});
        let mut src = nbt!({"DataVersion":3465,"yPos":-4,
            "UpgradeData":{"Indices":{"2":[I;24],"3":[I;43]},
                "neighbor_block_ticks":[tick(5),tick(-13)]}});
        let mut dst = nbt!({"DataVersion":3465,"yPos":-4,
            "UpgradeData":{"Indices":{"4":[I;33],"5":[I;13]},
                "neighbor_block_ticks":[tick(3),tick(23)]}});
        let source = typed(&src, &[Tag::Byte, Tag::Long])?;
        let base = typed(&dst, &[Tag::String, Tag::Double])?;
        let mut edits = SectionEdits::default();
        let slice = Sections::parse("-1", 1)?;
        let span = slice.extract(&mut src, "region", &mut edits.source)?;
        crate::sections::upgrade_data::translate(crate::sections::body(&mut src)?, (0, 0), 16)?;
        assert!(slice.merge(&mut src, &mut dst, "region", span, &mut edits)?);
        let out = edits.encode(&dst, &source, Some(&base))?;
        assert_eq!(kinds(&out)?, [Tag::Double as u8, Tag::Long as u8]);
        let data = crate::query::get(&dst, "UpgradeData").unwrap();
        assert_eq!(
            crate::query::get(data, "Indices"),
            Some(&nbt!({"4":[I;43],"5":[I;13]}))
        );
        Ok(())
    }

    #[test]
    fn clearing_neighbor_updates_preserves_a_typed_empty_tick_list() -> Result<()> {
        let mut chunk = nbt!({"DataVersion":3465,"yPos":-4,
            "UpgradeData":{"Sides":1i8,"Indices":{"3":[I;1],"4":[I;32]},
                "neighbor_fluid_ticks":[{"x":-1,"y":-13,"z":5}] }});
        let original = fastnbt::to_bytes(&chunk)?;
        let mut records = Records::default();
        assert!(Sections::parse("-1", 0)?.clear(&mut chunk, "region", &mut records)?);
        let output = records.encode(&chunk, &original)?;
        assert_eq!(kinds(&output)?, [Tag::Compound as u8]);
        assert_eq!(
            crate::query::get(&chunk, "UpgradeData"),
            Some(&nbt!({"Sides":1i8,"Indices":{"4":[I;32]},"neighbor_fluid_ticks":[]}))
        );
        Ok(())
    }

    #[test]
    fn incoming_processing_rows_own_their_types_even_after_a_shift() -> Result<()> {
        for incoming in [Some(Tag::Short), Some(Tag::End), None] {
            let mut src = if incoming.is_some() {
                nbt!({"PostProcessing":[[], [], []]})
            } else {
                nbt!({})
            };
            let source = match incoming {
                Some(tag) => typed(&src, &[tag, Tag::Int, Tag::Byte])?,
                None => fastnbt::to_bytes(&src)?,
            };
            let mut dst = nbt!({"PostProcessing":[[], [7i32], []]});
            let base = typed(&dst, &[Tag::Double, Tag::String])?;
            let mut edits = SectionEdits::default();
            let slice = Sections::parse("0", 1)?;
            let span = slice.extract(&mut src, "region", &mut edits.source)?;
            slice.merge(&mut src, &mut dst, "region", span, &mut edits)?;
            let out = edits.encode(&dst, &source, Some(&base))?;
            assert_eq!(
                kinds(&out)?,
                [
                    Tag::Double as u8,
                    incoming.unwrap_or(Tag::Int) as u8,
                    Tag::String as u8
                ]
            );
        }
        Ok(())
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
    fn compacted_palettes_keep_distinct_wire_types_after_section_deletion() -> Result<()> {
        use crate::{operations::Changes, query::get};
        use fastnbt::LongArray;
        // The two machines differ only by the element type of an empty queue.
        // Both move, one old section disappears, and an unused state is pruned.
        let mut data = vec![0; 256];
        data[0] = 0x12;
        let input = nbt!({"DataVersion": 2230, "Level": {"Sections":[
            {"Y":1i8,"removed":[]},
            {"Y":0i8,"BlockStates":LongArray::new(data),"Palette":[
                {"Name":"minecraft:stone"},
                {"Name":"test:machine","extra":[{"queue":[]}]},
                {"Name":"test:machine","extra":[{"queue":[]}]},
                {"Name":"test:unused","extra":[{"queue":[]}]}
            ]}
        ]}});
        let raw = typed(&input, &[Tag::Byte, Tag::Int, Tag::Long, Tag::Double])?;
        for rule in [
            "stone=dirt",
            "test:machine={Name:'test:machine',Properties:{facing:south}}",
        ] {
            let changes = Changes::parse(
                &format!(r#"DeleteSections=1,ReplaceBlocks="{rule}""#),
                false,
            )?;
            let out = changes.apply(&raw, "region", (0, 0), None)?.unwrap();
            assert_eq!(kinds(&out)?, [Tag::Long as u8, Tag::Int as u8]);
            let root: Value = fastnbt::from_bytes(&out)?;
            let Some(Value::List(rows)) = get(get(&root, "Level").unwrap(), "Sections") else {
                unreachable!()
            };
            assert_eq!(rows.len(), 1);
            let Some(Value::List(palette)) = get(&rows[0], "Palette") else {
                unreachable!()
            };
            assert_eq!(palette.len(), 3);
            assert_eq!(palette[0], palette[1]);
            if rule.starts_with("test:") {
                assert_eq!(
                    get(&palette[0], "Properties"),
                    Some(&nbt!({"facing":"south"}))
                );
            }
        }
        Ok(())
    }

    #[test]
    fn block_edit_preserves_float_bits_in_unrelated_palette_entries() -> Result<()> {
        use crate::{operations::Changes, query::get};
        use fastnbt::LongArray;
        let mut words = vec![0; 256];
        words[0] = 0x4321;
        let a = f32::from_bits(0x7fc01234);
        let b = f32::from_bits(0xffc04321);
        let input = nbt!({"DataVersion": 3465, "yPos": -4i32, "sections":[
            {"Y":0i8,"block_states":{"palette":[
                {"Name":"minecraft:stone"},
                {"Name":"test:machine","offset":0.0f64},
                {"Name":"test:machine","offset":-0.0f64},
                {"Name":"test:machine","offset":a},
                {"Name":"test:machine","offset":b}
            ],"data":LongArray::new(words)}}
        ]});
        let raw = fastnbt::to_bytes(&input)?;
        let changes = Changes::parse("ReplaceBlocks=stone=dirt", false)?;
        let out = changes.apply(&raw, "region", (0, 0), None)?.unwrap();
        let root: Value = fastnbt::from_bytes(&out)?;
        let Some(Value::List(rows)) = get(&root, "sections") else {
            unreachable!()
        };
        let storage = get(&rows[0], "block_states").unwrap();
        let Some(Value::List(palette)) = get(storage, "palette") else {
            unreachable!()
        };
        let Some(Value::LongArray(data)) = get(storage, "data") else {
            unreachable!()
        };
        for (i, expected) in [
            Value::Double(0.),
            Value::Double(-0.),
            Value::Float(a),
            Value::Float(b),
        ]
        .iter()
        .enumerate()
        {
            let slot = (data[0] >> (i * 4)) as usize & 15;
            assert!(crate::nbt_wire::same_tags(
                get(&palette[slot], "offset").unwrap(),
                expected
            ));
        }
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
