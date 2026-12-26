//! Read the named block palettes and list lengths in one bounded NBT walk.
//! Numeric sections and unusual field shapes use the existing Serde reader.
use super::Walk;
use crate::{entity_lists::EntityLists, palette_name::Name};
use fastnbt::Tag;

pub(crate) struct BlockNames<'a> {
    pub version: i64,
    pub blocks: Vec<Name<'a>>,
    pub lists: EntityLists,
}

#[derive(Default)]
struct Body<'a> {
    sections: Option<Vec<Name<'a>>>,
    entities: Option<i64>,
    tiles: Option<i64>,
}

impl<'a> BlockNames<'a> {
    pub(crate) fn read(bytes: &'a [u8]) -> Option<Self> {
        Self::scan::<true>(bytes)
    }

    pub(crate) fn counts(bytes: &'a [u8]) -> Option<EntityLists> {
        Self::scan::<false>(bytes).map(|p| p.lists)
    }

    fn scan<const BLOCKS: bool>(bytes: &'a [u8]) -> Option<Self> {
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
                    if level.is_some() || tag != Tag::Compound {
                        return None;
                    }
                    let mut body = Body::default();
                    loop {
                        let tag = input.tag().ok()?;
                        if tag == Tag::End {
                            break;
                        }
                        let name = input.string().ok()?;
                        body.field::<BLOCKS>(&mut input, name, tag)?;
                    }
                    level = Some(body);
                }
                name => flat.field::<BLOCKS>(&mut input, name, tag)?,
            }
        }
        let body = level.unwrap_or(flat);
        let version = version.unwrap_or_default();
        let lists = EntityLists::counts(
            Some(body.entities.unwrap_or(0)),
            body.tiles.unwrap_or(0),
            proto,
        );
        Some(Self {
            version,
            blocks: body.sections.unwrap_or_default(),
            lists: lists.for_terrain(version),
        })
    }
}

impl<'a> Body<'a> {
    fn field<const BLOCKS: bool>(
        &mut self,
        input: &mut Walk<'a>,
        name: &[u8],
        tag: Tag,
    ) -> Option<()> {
        match name {
            // Only a nested Level reaches these arms. Keep the Serde reader's
            // type checks for unexpected copies of root-only fields.
            b"DataVersion" | b"entities" | b"Level" => None,
            b"Entities" => count(input, tag, &mut self.entities),
            b"block_entities" | b"TileEntities" => count(input, tag, &mut self.tiles),
            b"sections" | b"Sections" if BLOCKS => {
                if self.sections.is_some() || tag != Tag::List {
                    return None;
                }
                let element = input.tag().ok()?;
                let len = input.len().ok()?;
                if len != 0 && element != Tag::Compound {
                    return None;
                }
                let mut names = Vec::new();
                for _ in 0..len {
                    section(input, &mut names)?;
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
fn skip_field(input: &mut Walk<'_>, key: &[u8], tag: Tag) -> Option<()> {
    if !key.is_ascii() || key.starts_with(b"__") {
        return None;
    }
    input.skip_value(tag).ok()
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

fn section<'a>(input: &mut Walk<'a>, names: &mut Vec<Name<'a>>) -> Option<()> {
    let mut seen = false;
    loop {
        let tag = input.tag().ok()?;
        if tag == Tag::End {
            return Some(());
        }
        match input.string().ok()? {
            b"Blocks" => return None,
            b"Palette" if !seen && tag == Tag::List => palette(input, names)?,
            b"block_states" if !seen && tag == Tag::Compound => {
                let mut found = false;
                loop {
                    let kind = input.tag().ok()?;
                    if kind == Tag::End {
                        break;
                    }
                    let key = input.string().ok()?;
                    if key == b"palette" {
                        if found || kind != Tag::List {
                            return None;
                        }
                        palette(input, names)?;
                        found = true;
                    } else {
                        skip_field(input, key, kind)?;
                    }
                }
            }
            // A section with both layouts needs the full precedence rules.
            b"Palette" | b"block_states" => return None,
            key => {
                skip_field(input, key, tag)?;
                continue;
            }
        }
        seen = true;
    }
}

fn palette<'a>(input: &mut Walk<'a>, names: &mut Vec<Name<'a>>) -> Option<()> {
    let element = input.tag().ok()?;
    let len = input.len().ok()?;
    // Never reserve memory based on an unchecked list length.
    for _ in 0..len {
        let bytes = match element {
            Tag::String => input.string().ok()?,
            Tag::Compound => {
                let mut id = None;
                loop {
                    let tag = input.tag().ok()?;
                    if tag == Tag::End {
                        break;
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
                id?
            }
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
        let names = BlockNames::read(&data).unwrap();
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
        let p = BlockNames::read(&data).unwrap();
        assert_eq!(p.blocks.len(), 1);
        assert_eq!(p.blocks[0].as_str(), "minecraft:chest");
        assert_eq!(p.lists.entities, Some(1));
        assert!(!p.lists.accepts_sidecar());
        assert_eq!(p.lists.blocks, 1);
        assert_eq!(p.lists.proto, Some(0));
        let missing = fastnbt::to_bytes(&nbt!({"Level":{}}))?;
        assert_eq!(BlockNames::read(&missing).unwrap().lists.proto, None);
        let nested = fastnbt::to_bytes(&nbt!({"Level":{"entities":[{}]}}))?;
        assert!(BlockNames::counts(&nested).is_none());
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
                BlockNames::read(&fastnbt::to_bytes(&value)?).is_none(),
                "{value:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn key_validation_matches_the_checked_reader() -> anyhow::Result<()> {
        let invalid = [10, 0, 0, 1, 0, 1, 0xff, 1, 0];
        assert!(BlockNames::counts(&invalid).is_none());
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
        assert!(BlockNames::read(&bytes).is_some());
        for end in 0..bytes.len() {
            assert!(
                BlockNames::read(&bytes[..end]).is_none(),
                "accepted {end} bytes"
            );
        }
        Ok(())
    }
}
