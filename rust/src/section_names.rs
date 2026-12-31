//! Read requested section palettes, biome grids, list lengths and entity IDs in one bounded NBT walk.
//! Numeric block sections and unusual field shapes use the existing Serde reader.
use super::Walk;
use crate::{
    chunk_status,
    entity_lists::{EntityLists, Identifiers, Layer},
    legacy::BiomeGrid,
    palette_name::Name,
};
use fastnbt::Tag;
use std::ops::Range;

pub(crate) struct SectionNames<'a> {
    pub version: i64,
    pub blocks: Vec<Name<'a>>,
    pub biomes: Vec<Name<'a>>,
    /// Includes empty active storage, even when no name could be collected.
    pub has_section_biomes: bool,
    pub grid: Option<BiomeGrid<'a>>,
    pub lists: EntityLists,
}

#[derive(Default)]
struct Body<'a> {
    sections: Option<Sections<'a>>,
    status: Option<Name<'a>>,
    grid: Option<BiomeGrid<'a>>,
    entities: Option<i64>,
    names: Identifiers,
    tiles: Option<i64>,
}

#[derive(Default)]
struct Sections<'a> {
    blocks: Vec<Name<'a>>,
    previous_blocks: Option<(&'a [u8], Range<usize>)>,
    biomes: Vec<Name<'a>>,
    has_full_biomes: bool,
    membership: bool,
    // DataVersion and status can follow the sections. Only sections with
    // noise storage need to record which of two ranges must be discarded.
    choices: Vec<(Range<usize>, Range<usize>)>,
}

impl<'a> Sections<'a> {
    fn block_palette(&mut self, input: &mut Walk<'a>) -> Option<()> {
        // Consecutive sections often have the same palette and different
        // packed indices. Compare only the complete, already validated NBT
        // list (including its type and length). The surrounding compound
        // still needs to be checked for trailing fields and duplicate keys.
        if let Some((encoded, entries)) = &self.previous_blocks
            && let Some(rest) = input.bytes.strip_prefix(*encoded)
        {
            input.bytes = rest;
            // Membership predicates have already seen every name in this
            // list. Full projections retain the original order and repeats.
            if !self.membership {
                self.blocks.extend_from_within(entries.clone());
            }
            return Some(());
        }
        let bytes = input.bytes;
        let start = self.blocks.len();
        palette(input, &mut self.blocks)?;
        let encoded = &bytes[..bytes.len() - input.bytes.len()];
        self.previous_blocks = Some((encoded, start..self.blocks.len()));
        Some(())
    }

    fn choose_biomes(&mut self, pending: bool) {
        if self.choices.is_empty() {
            return;
        }
        let mut discard = self
            .choices
            .drain(..)
            .flat_map(|(full, noise)| if pending { full } else { noise })
            .peekable();
        let mut index = 0;
        self.biomes.retain(|_| {
            let keep = discard.next_if_eq(&index).is_none();
            index += 1;
            keep
        });
    }
}

impl<'a> SectionNames<'a> {
    pub(crate) fn membership(bytes: &'a [u8], names: bool, biomes: bool) -> Option<Self> {
        if biomes {
            Self::scan::<true, true>(bytes, names, Layer::Terrain, true)
        } else {
            Self::scan::<true, false>(bytes, names, Layer::Terrain, true)
        }
    }

    pub(crate) fn blocks(bytes: &'a [u8], names: bool) -> Option<Self> {
        Self::scan::<true, false>(bytes, names, Layer::Terrain, false)
    }

    pub(crate) fn biomes(bytes: &'a [u8], names: bool) -> Option<Self> {
        Self::scan::<false, true>(bytes, names, Layer::Terrain, false)
    }

    pub(crate) fn both(bytes: &'a [u8], names: bool) -> Option<Self> {
        Self::scan::<true, true>(bytes, names, Layer::Terrain, false)
    }

    pub(crate) fn lists(bytes: &'a [u8], names: bool, layer: Layer) -> Option<EntityLists> {
        Self::scan::<false, false>(bytes, names, layer, false).map(|p| p.lists)
    }

    fn scan<const BLOCKS: bool, const BIOMES: bool>(
        bytes: &'a [u8],
        names: bool,
        layer: Layer,
        membership: bool,
    ) -> Option<Self> {
        let (mut input, _) = Walk::new(bytes).ok()?;
        let mut version = None;
        let mut proto = None;
        let mut flat = Body::default();
        let mut level = None;
        loop {
            let tag = input.tag().ok()?;
            if tag == Tag::End {
                break;
            }
            match input.string().ok()? {
                b"DataVersion" => {
                    if version.is_some() || tag != Tag::Int {
                        return None;
                    }
                    version = Some(i32::from_be_bytes(input.take().ok()?) as i64);
                }
                // Proto-entities are always read from the root, even for Level chunks.
                b"entities" => count(&mut input, tag, &mut proto)?,
                b"Level" => {
                    if layer == Layer::Sidecar || level.is_some() || tag != Tag::Compound {
                        return None;
                    }
                    let mut body = Body::default();
                    loop {
                        let tag = input.tag().ok()?;
                        if tag == Tag::End {
                            break;
                        }
                        let name = input.string().ok()?;
                        body.field::<BLOCKS, BIOMES>(&mut input, name, tag, names, membership)?;
                    }
                    level = Some(body);
                }
                name => flat.field::<BLOCKS, BIOMES>(&mut input, name, tag, names, membership)?,
            }
        }
        let body = level.unwrap_or(flat);
        let version = version.unwrap_or_default();
        let mut lists = EntityLists::counts(
            Some(body.entities.unwrap_or(0)),
            body.tiles.unwrap_or(0),
            proto,
        );
        lists.names = body.names;
        if layer == Layer::Terrain {
            lists = lists.for_terrain(version);
        }
        let mut sections = body.sections.unwrap_or_default();
        let mut has_section_biomes = false;
        if BIOMES {
            let pending = chunk_status::pending(version, body.status.as_ref().map(Name::as_str));
            has_section_biomes =
                sections.has_full_biomes || (pending && !sections.choices.is_empty());
            sections.choose_biomes(pending);
        }
        Some(Self {
            version,
            has_section_biomes,
            blocks: sections.blocks,
            biomes: sections.biomes,
            grid: body.grid,
            lists,
        })
    }
}

impl<'a> Body<'a> {
    fn field<const BLOCKS: bool, const BIOMES: bool>(
        &mut self,
        input: &mut Walk<'a>,
        name: &[u8],
        tag: Tag,
        names: bool,
        membership: bool,
    ) -> Option<()> {
        match name {
            // Only a nested Level reaches these arms. Keep the Serde reader's
            // type checks for unexpected copies of root-only fields.
            b"DataVersion" | b"entities" | b"Level" => None,
            b"Entities" if names => {
                if self.entities.is_some() || tag != Tag::List {
                    return None;
                }
                self.entities = Some(entity_ids(input, &mut self.names)?);
                Some(())
            }
            b"Entities" => count(input, tag, &mut self.entities),
            b"block_entities" | b"TileEntities" => count(input, tag, &mut self.tiles),
            b"status" if BIOMES => {
                if self.status.is_some() || tag != Tag::String {
                    return None;
                }
                self.status = Some(Name::from_nbt(input.string().ok()?)?);
                Some(())
            }
            b"Biomes" if BIOMES => {
                if self.grid.is_some() {
                    return None;
                }
                let len = input.len().ok()?;
                self.grid = Some(match tag {
                    Tag::ByteArray if len == 256 => {
                        BiomeGrid::Columns(bytemuck::cast_slice(input.bytes.split_off(..len)?))
                    }
                    Tag::IntArray if BiomeGrid::valid_cells(len) => {
                        let bytes = input.bytes.split_off(..len * 4)?;
                        BiomeGrid::Encoded(bytes.as_chunks::<4>().0)
                    }
                    // Includes empty structure placeholders. The full reader
                    // checks their exact version, status and section shape.
                    _ => return None,
                });
                Some(())
            }
            b"sections" | b"Sections" if BLOCKS || BIOMES => {
                if self.sections.is_some() || tag != Tag::List {
                    return None;
                }
                let element = input.tag().ok()?;
                let len = input.len().ok()?;
                if len != 0 && element != Tag::Compound {
                    return None;
                }
                let mut names = Sections {
                    membership,
                    ..Sections::default()
                };
                let mut skipped = SkippedPalette::default();
                for _ in 0..len {
                    section::<BLOCKS, BIOMES>(input, &mut names, &mut skipped)?;
                }
                self.sections = Some(names);
                Some(())
            }
            _ => skip_field(input, name, tag),
        }
    }
}

// Serde checks the spelling of visited keys, including unrequested ones.
// Defer modified UTF-8 and reserved array tokens to its exact checks.
#[inline]
fn skip_field(input: &mut Walk<'_>, key: &[u8], tag: Tag) -> Option<()> {
    if !key.is_ascii() || key.starts_with(b"__") {
        return None;
    }
    if let Some(tail) = super::after_leaf(tag, input.bytes) {
        input.bytes = tail;
        return Some(());
    }
    input.skip_value(tag).ok()
}

// Read only direct children of Entities. Passengers, inventories and
// other nested compounds can have their own unrelated id fields.
fn entity_ids(input: &mut Walk<'_>, names: &mut Identifiers) -> Option<i64> {
    let element = input.tag().ok()?;
    let len = input.len().ok()?;
    if len != 0 && element != Tag::Compound {
        return None;
    }
    let mut last_id = None;
    for _ in 0..len {
        let mut found = false;
        loop {
            let tag = input.tag().ok()?;
            if tag == Tag::End {
                break;
            }
            let key = input.string().ok()?;
            if key == b"id" {
                if found || tag != Tag::String {
                    return None;
                }
                found = true;
                // Repeated mobs still count individually. Only the set of
                // distinct IDs needs decoding and hashing.
                let raw = input.string().ok()?;
                if last_id != Some(raw) {
                    let id = Name::from_nbt(raw)?;
                    names.get_or_insert_with(id.as_str(), |s| s.into());
                    last_id = Some(raw);
                }
            } else {
                skip_field(input, key, tag)?;
            }
        }
    }
    Some(len as i64)
}

// Keep a missing proto list distinct from an empty one. A legacy spawn
// placeholder is a long array and must go through the checked list reader.
fn count(input: &mut Walk<'_>, tag: Tag, out: &mut Option<i64>) -> Option<()> {
    if out.is_some() || tag != Tag::List {
        return None;
    }
    let element = input.tag().ok()?;
    let len = input.len().ok()?;
    if len != 0 {
        input.skip_values(element, len).ok()?;
    }
    *out = Some(len as i64);
    Some(())
}

// Section indices are packed longs. Use the same checked length and
// payload bounds as the general walker without dispatching a subtree.
fn skip_indices(input: &mut Walk<'_>) -> Option<()> {
    let count = input.len().ok()?;
    input.bytes = input.bytes.get(count.checked_mul(8)?..)?;
    Some(())
}

// A biome-only search still has to validate the intervening block data.
// Reuse a checked list only at the same nesting depth. Packed indices and
// every other field, including those after the list, are read independently.
#[derive(Default)]
struct SkippedPalette<'a> {
    last: Option<(&'a [u8], usize)>,
}

impl<'a> SkippedPalette<'a> {
    fn list(&mut self, input: &mut Walk<'a>, depth: usize) -> Option<()> {
        let start = input.bytes;
        if let Some((encoded, prev_depth)) = self.last
            && depth == prev_depth
            && let Some(rest) = start.strip_prefix(encoded)
        {
            input.bytes = rest;
            return Some(());
        }
        let item = input.tag().ok()?;
        let mut remaining = input.len().ok()?;
        // For lists that change every section, most entries still consist
        // of a single Name. Stop at the first other field. The ordinary
        // walker then finishes that compound and all following entries.
        if item == Tag::Compound {
            while remaining != 0 {
                let Some(rest) = input.bytes.strip_prefix(b"\x08\0\x04Name") else {
                    break;
                };
                input.bytes = rest;
                input.string().ok()?;
                let Some(rest) = input.bytes.strip_prefix(&[0]) else {
                    break;
                };
                input.bytes = rest;
                remaining -= 1;
            }
        }
        if remaining != 0 {
            input.skip_values_at(item, remaining, depth + 1).ok()?;
        }
        self.last = Some((&start[..start.len() - input.bytes.len()], depth));
        Some(())
    }

    fn states(&mut self, input: &mut Walk<'a>) -> Option<()> {
        loop {
            let tag = input.tag().ok()?;
            if tag == Tag::End {
                return Some(());
            }
            let key = input.string().ok()?;
            if tag == Tag::List && key == b"palette" {
                self.list(input, 1)?;
            } else if tag == Tag::LongArray && key == b"data" {
                skip_indices(input)?;
            } else {
                input.skip_values_at(tag, 1, 1).ok()?;
            }
        }
    }
}

fn section<'a, const BLOCKS: bool, const BIOMES: bool>(
    input: &mut Walk<'a>,
    names: &mut Sections<'a>,
    skipped: &mut SkippedPalette<'a>,
) -> Option<()> {
    let mut blocks = false;
    let mut full = None;
    let mut noise = None;
    loop {
        let tag = input.tag().ok()?;
        if tag == Tag::End {
            break;
        }
        match input.string().ok()? {
            b"Blocks" if BLOCKS => return None,
            // Biome-only scans of numeric chunks pass these arrays in every
            // section. Their lengths are in bytes, regardless of chunk version.
            b"Blocks" | b"Data" | b"Add" | b"BlockLight" | b"SkyLight"
                if !BLOCKS && tag == Tag::ByteArray =>
            {
                let len = input.len().ok()?;
                input.bytes = input.bytes.get(len..)?;
            }
            b"BlockStates" if tag == Tag::LongArray => skip_indices(input)?,
            b"Y" if tag == Tag::Byte => {
                input.bytes = input.bytes.get(1..)?;
            }
            key @ (b"Palette" | b"block_states") if BLOCKS => {
                if blocks {
                    return None;
                }
                blocks = true;
                match (key, tag) {
                    (b"Palette", Tag::List) => names.block_palette(input)?,
                    (b"block_states", Tag::Compound) => storage(input, |r| names.block_palette(r))?,
                    _ => return None,
                }
            }
            b"Palette" if !BLOCKS && tag == Tag::List => skipped.list(input, 0)?,
            b"block_states" if !BLOCKS && tag == Tag::Compound => skipped.states(input)?,
            key @ (b"biomes" | b"noise_biomes") if BIOMES => {
                let range = if key == b"biomes" {
                    names.has_full_biomes = true;
                    &mut full
                } else {
                    &mut noise
                };
                if range.is_some() || tag != Tag::Compound {
                    return None;
                }
                // A standard Overworld column has 24 sections. Allocate
                // only on the first biome field, never from a file count.
                if names.biomes.capacity() == 0 {
                    names.biomes.reserve(24);
                }
                let start = names.biomes.len();
                storage(input, |r| palette(r, &mut names.biomes))?;
                *range = Some(start..names.biomes.len());
            }
            key => skip_field(input, key, tag)?,
        }
    }
    if let Some(noise) = noise {
        names.choices.push((full.unwrap_or_default(), noise));
    }
    Some(())
}

fn storage<'a>(
    input: &mut Walk<'a>,
    mut read: impl FnMut(&mut Walk<'a>) -> Option<()>,
) -> Option<()> {
    // Uniform biome sections often contain only this one list. Still
    // validate the terminator, duplicate keys and any extension fields.
    let mut found = false;
    if let Some(rest) = input.bytes.strip_prefix(b"\x09\0\x07palette") {
        input.bytes = rest;
        read(input)?;
        found = true;
    }
    loop {
        let kind = input.tag().ok()?;
        if kind == Tag::End {
            return Some(());
        }
        let key = input.string().ok()?;
        if key == b"palette" {
            if found || kind != Tag::List {
                return None;
            }
            read(input)?;
            found = true;
        } else if kind == Tag::LongArray && key == b"data" {
            skip_indices(input)?;
        } else {
            skip_field(input, key, kind)?;
        }
    }
}

fn compound_name<'a>(input: &mut Walk<'a>) -> Option<&'a [u8]> {
    // Most states start with TAG_String "Name". Match the entire tag header
    // in one comparison, but still read through the compound terminator.
    let mut id = None;
    if let Some(rest) = input.bytes.strip_prefix(b"\x08\0\x04Name") {
        input.bytes = rest;
        id = Some(input.string().ok()?);
    }
    loop {
        let tag = input.tag().ok()?;
        if tag == Tag::End {
            return id;
        }
        match input.string().ok()? {
            b"Name" | b"id" | b"" => {
                if id.is_some() || tag != Tag::String {
                    return None;
                }
                id = Some(input.string().ok()?);
            }
            key => skip_field(input, key, tag)?,
        }
    }
}

fn palette<'a>(input: &mut Walk<'a>, names: &mut Vec<Name<'a>>) -> Option<()> {
    let element = input.tag().ok()?;
    let len = input.len().ok()?;
    // Never reserve memory based on an unchecked list length.
    for _ in 0..len {
        let bytes = match element {
            Tag::String => input.string().ok()?,
            Tag::Compound => compound_name(input)?,
            _ => return None,
        };
        names.push(Name::from_nbt(bytes)?);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{ByteArray, IntArray, LongArray, nbt};

    #[test]
    fn leading_name_still_checks_the_rest_of_each_state() -> anyhow::Result<()> {
        // Set the wire order explicitly. Every state must leave the cursor
        // at the next compound, even when a property has its own Name.
        #[derive(serde::Serialize)]
        #[serde(rename_all = "PascalCase")]
        struct State {
            name: &'static str,
            properties: fastnbt::Value,
            note: &'static str,
        }
        #[derive(serde::Serialize)]
        struct Section {
            #[serde(rename = "Palette")]
            palette: [State; 2],
        }
        #[derive(serde::Serialize)]
        struct Chunk {
            sections: [Section; 1],
        }
        let mut bytes = fastnbt::to_bytes(&Chunk {
            sections: [Section {
                palette: ["minecraft:stone", "pack:🧱"].map(|name| State {
                    name,
                    properties: nbt!({"Name":"ignored","values":[1,2,3]}),
                    note: "custom",
                }),
            }],
        })?;
        let names = SectionNames::both(&bytes, false).unwrap();
        assert!(
            names
                .blocks
                .iter()
                .map(Name::as_str)
                .eq(["minecraft:stone", "pack:🧱"])
        );
        for end in 0..bytes.len() {
            assert!(SectionNames::both(&bytes[..end], false).is_none(), "{end}");
        }
        let key = bytes.windows(4).rposition(|b| b == b"Note").unwrap();
        bytes[key..key + 4].copy_from_slice(b"Name");
        assert!(SectionNames::both(&bytes, false).is_none());
        Ok(())
    }

    #[test]
    fn adjacent_block_lists_preserve_every_name_and_other_section_fields() -> anyhow::Result<()> {
        let repeated = nbt!([{"Name":"minecraft:stone"},{"Name":"pack:🧱"}]);
        let data = fastnbt::to_bytes(&nbt!({
            "DataVersion":5141,
            "sections":[
                {"Palette":repeated.clone(),"biomes":{"palette":["pack:a"]}},
                {"block_states":{"palette":repeated.clone(),"data":LongArray::new(vec![0])},
                    "biomes":{"palette":["pack:b"]}},
                {"block_states":{"palette":repeated.clone(),"data":LongArray::new(vec![1])}},
                {"block_states":{"palette":[{"Name":"minecraft:stone"},{"Name":"pack:🪵"}]}},
                {"block_states":{"palette":repeated.clone()}},
                {"Palette":["minecraft:stone","pack:🧱"]},
                {"Palette":["minecraft:stone","pack:🧱"]}
            ],
            "block_entities":[{},{}]
        }))?;
        let raw = SectionNames::both(&data, false).unwrap();
        let expected: Vec<_> = (0..7)
            .flat_map(|i| {
                [
                    "minecraft:stone",
                    if i == 3 { "pack:🪵" } else { "pack:🧱" },
                ]
            })
            .collect();
        assert!(raw.blocks.iter().map(Name::as_str).eq(expected));
        for biomes in [false, true] {
            let hits = SectionNames::membership(&data, false, biomes).unwrap();
            // The same list under a new key or with different packed indices
            // still has the same members. A changed ID must start another run.
            assert!(hits.blocks.iter().map(Name::as_str).eq([
                "minecraft:stone",
                "pack:🧱",
                "minecraft:stone",
                "pack:🪵",
                "minecraft:stone",
                "pack:🧱",
                "minecraft:stone",
                "pack:🧱",
            ]));
            assert_eq!(hits.biomes.len(), if biomes { 2 } else { 0 });
            assert_eq!(hits.lists.blocks, 2);
        }
        assert!(raw.biomes.iter().map(Name::as_str).eq(["pack:a", "pack:b"]));
        assert_eq!(raw.lists.blocks, 2);
        for end in 0..data.len() {
            assert!(SectionNames::both(&data[..end], false).is_none(), "{end}");
            assert!(
                SectionNames::membership(&data[..end], false, true).is_none(),
                "{end}"
            );
        }
        Ok(())
    }

    #[test]
    fn packed_indices_require_complete_nonnegative_lengths() -> anyhow::Result<()> {
        let indices = LongArray::new(vec![0, 1]);
        let data = fastnbt::to_bytes(&nbt!({"sections":[
            {"Palette":[{"Name":"minecraft:stone"}], "BlockStates":indices.clone()},
            {"block_states":{"palette":["minecraft:stone"],"data":indices.clone()},
             "biomes":{"palette":["minecraft:river","minecraft:forest"],"data":indices}}
        ]}))?;
        for raw in [
            SectionNames::biomes(&data, false),
            SectionNames::both(&data, false),
        ] {
            assert!(
                raw.unwrap()
                    .biomes
                    .iter()
                    .map(Name::as_str)
                    .eq(["minecraft:river", "minecraft:forest"])
            );
        }
        let reject = |bytes: &[u8]| {
            assert!(SectionNames::biomes(bytes, false).is_none());
            assert!(SectionNames::both(bytes, false).is_none());
        };
        let mut count = 0;
        for header in [b"\x0c\0\x0bBlockStates".as_slice(), b"\x0c\0\x04data"] {
            for (start, field) in data.windows(header.len()).enumerate() {
                if field != header {
                    continue;
                }
                count += 1;
                let pos = start + header.len();
                for len in [-1i32, i32::MAX] {
                    let mut invalid = data.clone();
                    invalid[pos..pos + 4].copy_from_slice(&len.to_be_bytes());
                    reject(&invalid);
                }
            }
        }
        assert_eq!(count, 3);
        for end in 0..data.len() {
            reject(&data[..end]);
        }
        Ok(())
    }

    #[test]
    fn repeated_block_lists_do_not_hide_invalid_trailing_fields() -> anyhow::Result<()> {
        #[derive(serde::Serialize)]
        struct Storage {
            palette: [&'static str; 1],
            palettx: [&'static str; 1],
        }
        #[derive(serde::Serialize)]
        struct Section {
            block_states: Storage,
        }
        #[derive(serde::Serialize)]
        struct Chunk {
            sections: [Section; 2],
        }
        let mut data = fastnbt::to_bytes(&Chunk {
            sections: std::array::from_fn(|_| Section {
                block_states: Storage {
                    palette: ["minecraft:stone"],
                    palettx: ["minecraft:dirt"],
                },
            }),
        })?;
        assert_eq!(SectionNames::blocks(&data, false).unwrap().blocks.len(), 2);
        let key = data.windows(7).rposition(|b| b == b"palettx").unwrap();
        data[key + 6] = b'e';
        assert!(SectionNames::blocks(&data, false).is_none());
        assert!(SectionNames::both(&data, false).is_none());
        Ok(())
    }

    #[test]
    fn late_status_selects_each_sections_own_biome_source() -> anyhow::Result<()> {
        // A struct fixes the field order, including version after status.
        #[derive(serde::Serialize)]
        struct Chunk {
            sections: fastnbt::Value,
            status: &'static str,
            #[serde(rename = "DataVersion")]
            version: i32,
        }
        for (version, status, pending) in [
            (5115, "minecraft:noise_biomes", false),
            (5116, "minecraft:noise_biomes", true),
            (5141, "noise_biomes", true),
            (5141, "minecraft:full", false),
            (5141, "pack:noise_biomes", false),
        ] {
            let bytes = fastnbt::to_bytes(&Chunk {
                sections: nbt!([
                    {"biomes":{"palette":["a","b"]},"noise_biomes":{"palette":["one"]}},
                    {"biomes":{"palette":["c"]},"block_states":{"palette":["minecraft:stone"]}},
                    {"noise_biomes":{"palette":["two","three"]}},
                    {"biomes":{"palette":["d"]},"noise_biomes":{}},
                    {"biomes":{"palette":[{"id":"pack:🌲"}]},"noise_biomes":{"palette":["four"]}},
                    {"biomes":{"palette":["e"]}}
                ]),
                status,
                version,
            })?;
            let expected = if pending {
                ["one", "c", "two", "three", "four", "e"]
            } else {
                ["a", "b", "c", "d", "pack:🌲", "e"]
            };
            for (both, raw) in [
                (false, SectionNames::biomes(&bytes, false)),
                (true, SectionNames::both(&bytes, false)),
            ] {
                let raw = raw.unwrap();
                assert_eq!(raw.blocks.len(), usize::from(both));
                assert!(
                    raw.biomes.iter().map(Name::as_str).eq(expected),
                    "{status} {version}"
                );
                assert!(
                    bytes
                        .as_ptr_range()
                        .contains(&raw.biomes[0].as_str().as_ptr())
                );
            }
        }
        Ok(())
    }

    #[test]
    fn biome_only_scans_check_data_around_repeated_block_lists() -> anyhow::Result<()> {
        // Fix the order to put differently sized arrays before and after a repeated palette.
        #[derive(serde::Serialize)]
        struct Storage {
            before: LongArray,
            palette: [fastnbt::Value; 2],
            after: LongArray,
        }
        #[derive(serde::Serialize)]
        struct Section {
            block_states: Storage,
            biomes: fastnbt::Value,
        }
        #[derive(serde::Serialize)]
        struct Chunk {
            sections: [Section; 3],
        }
        let bytes = fastnbt::to_bytes(&Chunk {
            sections: std::array::from_fn(|i| Section {
                block_states: Storage {
                    before: LongArray::new(vec![i as i64; i]),
                    palette: [
                        nbt!({"Name":"minecraft:air"}),
                        nbt!({"Name":(if i < 2 { "minecraft:stone" } else { "minecraft:dirt" })}),
                    ],
                    after: LongArray::new(vec![-1; 3 - i]),
                },
                biomes: nbt!({"palette":[format!("pack:biome_{i}")]}),
            }),
        })?;
        let scan = SectionNames::biomes(&bytes, false).unwrap();
        assert!(scan.blocks.is_empty());
        assert!(scan.biomes.iter().map(Name::as_str).eq([
            "pack:biome_0",
            "pack:biome_1",
            "pack:biome_2"
        ]));
        for end in 0..bytes.len() {
            assert!(
                SectionNames::biomes(&bytes[..end], false).is_none(),
                "{end}"
            );
        }
        for key in [b"before".as_slice(), b"after", b"palette"] {
            let second = bytes
                .windows(key.len())
                .enumerate()
                .filter(|(_, b)| *b == key)
                .nth(if key == b"palette" { 2 } else { 1 })
                .unwrap()
                .0;
            let len = second + key.len() + usize::from(key == b"palette");
            for size in [-1i32, i32::MAX] {
                let mut invalid = bytes.clone();
                invalid[len..len + 4].copy_from_slice(&size.to_be_bytes());
                assert!(SectionNames::biomes(&invalid, false).is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn skipped_lists_finish_partial_states_and_stop_at_the_following_tag() -> anyhow::Result<()> {
        // First entry has only a name. The next has extra properties, so
        // the regular NBT walker resumes inside the second compound.
        let mut list = vec![10, 0, 0, 0, 3];
        let name = b"\x08\0\x04Name\0\x03air";
        list.extend(name);
        list.push(0);
        list.extend(name);
        list.extend(b"\x0a\0\x0aProperties\x08\0\x03key\0\x03val\0\0");
        list.extend(b"\x03\0\x02id\0\0\0\x01\0");
        let mut data = vec![10, 0, 0];
        data.extend(&list);
        data.extend(&list);
        data.push(42);
        for end in 3..data.len() {
            let (mut input, _) = Walk::new(&data[..end])?;
            let mut prev = SkippedPalette::default();
            assert_eq!(prev.list(&mut input, 1).is_some(), end >= 3 + list.len());
            if end >= 3 + list.len() {
                assert_eq!(prev.list(&mut input, 1).is_some(), end == data.len() - 1);
            }
        }
        let (mut input, _) = Walk::new(&data)?;
        let mut prev = SkippedPalette::default();
        assert!(prev.list(&mut input, 1).is_some());
        assert!(prev.list(&mut input, 1).is_some());
        assert_eq!(input.bytes, &[42]);
        Ok(())
    }

    #[test]
    fn skipped_palette_cannot_bypass_the_nesting_limit() -> anyhow::Result<()> {
        // A direct Palette starts at depth zero. The identical list under
        // block_states starts one level deeper and exceeds the limit.
        let mut encoded = vec![];
        for _ in 1..super::super::MAX_DEPTH {
            encoded.extend_from_slice(&[9, 0, 0, 0, 1]);
        }
        encoded.extend_from_slice(&[1, 0, 0, 0, 1, 42]);
        let mut data = vec![10, 0, 0];
        data.extend_from_slice(&encoded);
        data.extend_from_slice(&encoded);
        let (mut input, _) = Walk::new(&data)?;
        let mut prev = SkippedPalette::default();
        assert!(prev.list(&mut input, 0).is_some());
        assert_eq!(input.bytes, encoded);
        assert!(prev.list(&mut input, 1).is_none());
        Ok(())
    }

    #[test]
    fn biome_scans_check_skipped_section_arrays_and_the_next_tag() -> anyhow::Result<()> {
        // Keep the arrays in front of a required field. The contents also
        // contain NBT tag bytes, so a scan for the next key would be wrong.
        #[derive(serde::Serialize)]
        #[serde(rename_all = "PascalCase")]
        struct Section {
            y: i8,
            blocks: ByteArray,
            data: ByteArray,
            add: ByteArray,
            block_light: ByteArray,
            sky_light: ByteArray,
            #[serde(rename = "biomes")]
            biomes: fastnbt::Value,
        }
        #[derive(serde::Serialize)]
        struct Body {
            sections: [Section; 1],
        }
        let bytes = fastnbt::to_bytes(&Body {
            sections: [Section {
                y: -4,
                blocks: ByteArray::new(b"\x0a\0\x06biomes".iter().map(|&b| b as i8).collect()),
                data: ByteArray::new(vec![7, 0, 0]),
                add: ByteArray::new(vec![]),
                block_light: ByteArray::new(vec![-1; 11]),
                sky_light: ByteArray::new(vec![0; 31]),
                biomes: nbt!({"palette":["pack:ridge"]}),
            }],
        })?;
        let raw = SectionNames::biomes(&bytes, false).unwrap();
        assert!(raw.biomes.iter().map(Name::as_str).eq(["pack:ridge"]));
        assert!(SectionNames::both(&bytes, false).is_none());
        for end in 0..bytes.len() {
            assert!(
                SectionNames::biomes(&bytes[..end], false).is_none(),
                "{end}"
            );
        }
        for key in ["Blocks", "Data", "Add", "BlockLight", "SkyLight"] {
            let offset = bytes
                .windows(key.len())
                .position(|b| b == key.as_bytes())
                .unwrap()
                + key.len();
            for len in [-1i32, i32::MAX] {
                let mut invalid = bytes.clone();
                invalid[offset..offset + 4].copy_from_slice(&len.to_be_bytes());
                assert!(
                    SectionNames::biomes(&invalid, false).is_none(),
                    "{key} {len}"
                );
            }
        }
        let wrong_tag = fastnbt::to_bytes(&nbt!({"sections":[
            {"Y":1,"biomes":ByteArray::new(vec![])}
        ]}))?;
        assert!(SectionNames::biomes(&wrong_tag, false).is_none());
        Ok(())
    }

    #[test]
    fn tall_and_sparse_sections_keep_biome_order_after_growth() -> anyhow::Result<()> {
        let mut sections = Vec::new();
        for i in 0..80 {
            sections.push(nbt!({ "Y": i * 2 }));
            let name = format!("pack:full_{i}");
            let other = format!("pack:noise_{i}");
            sections.push(nbt!({
                "Y": i * 2 + 1,
                "biomes":{"palette":[name]},
                "noise_biomes":{"palette":[other]}
            }));
        }
        let bytes = fastnbt::to_bytes(&nbt!({
            "sections": fastnbt::Value::List(sections),
            "status": "minecraft:noise_biomes",
            "DataVersion": 5141
        }))?;
        for raw in [
            SectionNames::biomes(&bytes, false),
            SectionNames::both(&bytes, false),
        ] {
            let names = raw.unwrap().biomes;
            assert_eq!(names.len(), 80);
            for (i, name) in names.iter().enumerate() {
                assert_eq!(name.as_str(), format!("pack:noise_{i}"));
            }
        }
        Ok(())
    }

    #[test]
    fn numeric_grids_borrow_unsigned_columns_and_big_endian_cells() -> anyhow::Result<()> {
        let data = fastnbt::to_bytes(&nbt!({"Level":{"Biomes":ByteArray::new(vec![-1;256])}}))?;
        let grid = SectionNames::biomes(&data, false).unwrap().grid.unwrap();
        let BiomeGrid::Columns(columns) = grid else {
            panic!()
        };
        assert!(data.as_ptr_range().contains(&columns.as_ptr().cast()));
        assert!(grid.matches(-1, true) && grid.matches(255, true));
        assert!(!grid.matches(256, false));
        for len in [64, 256, 1024, 64 * 256] {
            let mut ids = vec![0x01234567; len];
            ids[len - 1] = -1;
            let data = fastnbt::to_bytes(&nbt!({"Level":{"Biomes":IntArray::new(ids)}}))?;
            let grid = SectionNames::both(&data, false).unwrap().grid.unwrap();
            let BiomeGrid::Encoded(cells) = grid else {
                panic!()
            };
            assert!(data.as_ptr_range().contains(&cells.as_ptr().cast()));
            assert_eq!(cells[0], [1, 35, 69, 103]);
            assert!(grid.matches(0x01234567, false));
            assert!(!grid.matches(0x01234567, true));
            assert!(grid.matches(-1, false) && !grid.matches(255, false));
        }
        Ok(())
    }

    #[test]
    fn malformed_biome_fields_and_placeholders_use_the_checked_decoder() -> anyhow::Result<()> {
        for root in [
            nbt!({"Level":{"Biomes":IntArray::new(Vec::new())}}),
            nbt!({"Biomes":IntArray::new(vec![1;65])}),
            nbt!({"Biomes":IntArray::new(vec![1;64*257])}),
            nbt!({"Biomes":ByteArray::new(vec![0;255])}),
            nbt!({"Biomes":LongArray::new(vec![0;256])}),
            nbt!({"sections":[{"biomes":{"palette":"bad"}}]}),
            nbt!({"sections":[{"noise_biomes":{"palette":[{"id":"x","Name":"y"}]}}]}),
            nbt!({"sections":[{"biomes":["x"]}]}),
            nbt!({"status":123,"sections":[]}),
        ] {
            let data = fastnbt::to_bytes(&root)?;
            assert!(SectionNames::biomes(&data, false).is_none());
            assert!(SectionNames::both(&data, false).is_none());
        }
        let bytes = fastnbt::to_bytes(
            &nbt!({"Level":{"Sections":[{"biomes":{"palette":["minecraft:plains"]}}],
            "Biomes":IntArray::new(vec![0;64])}}),
        )?;
        assert!(SectionNames::both(&bytes, false).is_some());
        for end in 0..bytes.len() {
            assert!(
                SectionNames::both(&bytes[..end], false).is_none(),
                "accepted {end} bytes"
            );
        }
        Ok(())
    }

    #[test]
    fn mixed_formats_keep_order_and_borrow_names() -> anyhow::Result<()> {
        let data = fastnbt::to_bytes(&nbt!({
            "DataVersion":5141,
            "sections":[
                {"Palette":[{"Name":"minecraft:stone","Properties":{"id":"skip"}}]},
                {"block_states":{"palette":[{"id":"pack:雪"},{"":"minecraft:air"},{"id":"pack:🧱"}]}},
                {"block_states":{"palette":["mod:first","mod:second"]}},
                {"biomes":{"palette":["minecraft:plains"]}}
            ],
            "block_entities":[{"Items":[{"id":"minecraft:diamond"}]},{}],
            "Entities":[{"id":"unused"}],
            "entities":[{}, {}, {}]
        }))?;
        let names = SectionNames::blocks(&data, false).unwrap();
        assert_eq!(names.version, 5141);
        assert!(names.blocks.iter().map(Name::as_str).eq([
            "minecraft:stone",
            "pack:雪",
            "minecraft:air",
            "pack:🧱",
            "mod:first",
            "mod:second"
        ]));
        assert!(
            data.as_ptr_range()
                .contains(&names.blocks[0].as_str().as_ptr())
        );
        assert_eq!(names.lists.entities, Some(0));
        assert!(names.lists.accepts_sidecar());
        assert_eq!(names.lists.blocks, 2);
        assert_eq!(names.lists.proto, Some(3));
        Ok(())
    }

    #[test]
    fn level_owns_live_lists_but_never_the_proto_list() -> anyhow::Result<()> {
        let data = fastnbt::to_bytes(&nbt!({
            "DataVersion":2567,
            "Level":{
                "Biomes":IntArray::new(vec![1;1024]),
                "Sections":[{"Palette":[{"Name":"minecraft:chest"}]}],
                "Entities":[{"id":"minecraft:pig","Passengers":[{},{}]}],
                "TileEntities":[{}]
            },
            "sections":[{"Palette":["ignore"]}],
            "Entities":[], "block_entities":[{},{}], "entities":[]
        }))?;
        let p = SectionNames::blocks(&data, false).unwrap();
        assert_eq!(p.blocks.len(), 1);
        assert_eq!(p.blocks[0].as_str(), "minecraft:chest");
        assert_eq!(p.lists.entities, Some(1));
        assert!(!p.lists.accepts_sidecar());
        assert_eq!(p.lists.blocks, 1);
        assert_eq!(p.lists.proto, Some(0));
        let missing = fastnbt::to_bytes(&nbt!({"Level":{}}))?;
        assert_eq!(
            SectionNames::blocks(&missing, false).unwrap().lists.proto,
            None
        );
        let nested = fastnbt::to_bytes(&nbt!({"Level":{"entities":[{}]}}))?;
        assert!(SectionNames::lists(&nested, false, Layer::Terrain).is_none());
        assert_eq!(EntityLists::terrain(&nested, false)?.proto, None);
        Ok(())
    }

    #[test]
    fn unsupported_or_ambiguous_shapes_go_to_the_compatible_reader() -> anyhow::Result<()> {
        for value in [
            nbt!({"Level":{"Sections":[{"Blocks":ByteArray::new(vec![1;4096])}]}}),
            nbt!({"Level":{"Entities":LongArray::new(Vec::new())}}),
            nbt!({"Sections":[],"sections":[]}),
            nbt!({"sections":[{"Palette":["stone"],"block_states":{"palette":["air"]}}]}),
            nbt!({"sections":[{"Palette":[{"Name":"a","id":"b"}]}]}),
            nbt!({"sections":[{"Palette":[{"properties":{}}]}]}),
            nbt!({"TileEntities":[],"block_entities":[]}),
            nbt!({"DataVersion": 100i16}),
        ] {
            assert!(
                SectionNames::blocks(&fastnbt::to_bytes(&value)?, false).is_none(),
                "{value:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn key_validation_matches_the_checked_reader() -> anyhow::Result<()> {
        let invalid = [10, 0, 0, 1, 0, 1, 0xff, 1, 0];
        assert!(SectionNames::lists(&invalid, false, Layer::Terrain).is_none());
        assert!(EntityLists::terrain(&invalid, false).is_err());
        let valid = fastnbt::to_bytes(&nbt!({"世界":"🧱","block_entities":[{}]}))?;
        assert_eq!(EntityLists::terrain(&valid, false)?.blocks, 1);
        let mut reserved = fastnbt::to_bytes(&nbt!({"_xfastnbt_int_array":1}))?;
        reserved[7] = b'_';
        assert!(EntityLists::terrain(&reserved, false).is_err());
        Ok(())
    }

    #[test]
    fn no_complete_projection_from_a_partial_chunk() -> anyhow::Result<()> {
        let bytes = fastnbt::to_bytes(&nbt!({
            "sections":[{"block_states":{"palette":[{"Name":"x"}],"data":LongArray::new(vec![42;32])}}],
            "block_entities":[{"Items":[{"tag":{"v":[1,2,3]}}]}]
        }))?;
        assert!(SectionNames::blocks(&bytes, false).is_some());
        for end in 0..bytes.len() {
            assert!(
                SectionNames::blocks(&bytes[..end], false).is_none(),
                "accepted {end} bytes"
            );
        }
        Ok(())
    }
}
