//! During import, most terrain records have no live mobs. Walk those
//! records once without allocating a tree or scanning palette bytes for
//! names. Decode ambiguous records with the regular entity reader.
use super::Walk;
use anyhow::Result;
use fastnbt::Tag;

pub(crate) fn skip_terrain_actors(bytes: &[u8], check_links: bool) -> Result<bool> {
    let (mut input, _) = Walk::new(bytes)?;
    input.skip_terrain_actors(true, check_links)
}

impl Walk<'_> {
    fn skip_terrain_actors(&mut self, root: bool, check_links: bool) -> Result<bool> {
        let mut seen_actors = false;
        let mut seen_level = false;
        loop {
            let tag = self.tag()?;
            if tag == Tag::End {
                return Ok(true);
            }
            let name = self.string()?;
            match name {
                b"Level" if root => {
                    if seen_level
                        || tag != Tag::Compound
                        || !self.skip_terrain_actors(false, check_links)?
                    {
                        return Ok(false);
                    }
                    seen_level = true;
                }
                // A legacy spawn placeholder has no actors. Keep scanning
                // the remaining fields for malformed data and mob links.
                b"Entities" if !root && tag == Tag::LongArray => {
                    if seen_actors || self.len()? != 0 {
                        return Ok(false);
                    }
                    seen_actors = true;
                }
                b"Entities" | b"entities" => {
                    if seen_actors || tag != Tag::List {
                        return Ok(false);
                    }
                    self.tag()?;
                    if self.len()? != 0 {
                        return Ok(false);
                    }
                    seen_actors = true;
                }
                b"block_entities" | b"TileEntities" if check_links && tag == Tag::List => {
                    let item = self.tag()?;
                    let count = self.len()?;
                    if count != 0 && (item != Tag::Compound || self.has_mob_links(count)?) {
                        return Ok(false);
                    }
                }
                _ if name.starts_with(b"__") || !name.is_ascii() => return Ok(false),
                _ => self.skip_value(tag)?,
            }
        }
    }

    // Block entities can refer to mobs stored in a different file. Only
    // check direct fields. The write pass checks the ID and full path.
    fn has_mob_links(&mut self, count: usize) -> Result<bool> {
        for _ in 0..count {
            loop {
                let tag = self.tag()?;
                if tag == Tag::End {
                    break;
                }
                match (tag, self.string()?) {
                    (Tag::Compound, b"listener" | b"target_uuid")
                    | (Tag::IntArray, b"creaking" | b"Target")
                    | (Tag::List, b"current_mobs") => return Ok(true),
                    _ => self.skip_value(tag)?,
                }
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn probe_follows_only_live_entity_containers() -> Result<()> {
        for (body, empty, unlinked) in [
            (nbt!({"Entities":[],"Items":[{"listener":{}}]}), true, true),
            (nbt!({"entities":[{"Pos":[1.,2.,3.]}]}), false, false),
            (nbt!({"Entities":[{"Passengers":[{}]}]}), false, false),
            (
                nbt!({"TileEntities":[{"listener":{"event":{}}}]}),
                true,
                false,
            ),
            (
                nbt!({"block_entities":[{"current_mobs":[[I;1,2,3,4]]}]}),
                true,
                false,
            ),
            (
                nbt!({"block_entities":[{"Items":[{"listener":{},"current_mobs":[]}]}]}),
                true,
                true,
            ),
            (
                nbt!({"TileEntities":[{"target_uuid":{"M":1i64,"L":2i64}}]}),
                true,
                false,
            ),
            (
                nbt!({"block_entities":[{"creaking":[I;1,2,3,4]}]}),
                true,
                false,
            ),
            (
                nbt!({"block_entities":[{"Target":[I;1,2,3,4]}]}),
                true,
                false,
            ),
            (
                nbt!({"block_entities":[{"Target":"other","extra":{"creaking":[I;1,2,3,4]}}]}),
                true,
                true,
            ),
            (nbt!({"Entities":[],"entities":[]}), false, false),
            (nbt!({"Entities":{}}), false, false),
        ] {
            for doc in [nbt!({"Level":body.clone()}), body] {
                let bytes = fastnbt::to_bytes(&doc)?;
                assert_eq!(skip_terrain_actors(&bytes, false)?, empty, "{doc:?}");
                assert_eq!(skip_terrain_actors(&bytes, true)?, unlinked, "{doc:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn only_empty_level_actor_arrays_can_skip_identity_planning() -> Result<()> {
        let empty = fastnbt::LongArray::new(Vec::new());
        for (doc, skip, unlinked) in [
            (nbt!({"Level":{"Entities":empty.clone()}}), true, true),
            (
                nbt!({"Level":{"Entities":empty.clone(),"TileEntities":[{"listener":{}}]}}),
                true,
                false,
            ),
            (nbt!({"Level":{"Entities":[L;1]}}), false, false),
            (nbt!({"Level":{"entities":empty.clone()}}), false, false),
            (nbt!({"Entities":empty.clone()}), false, false),
        ] {
            let bytes = fastnbt::to_bytes(&doc)?;
            assert_eq!(skip_terrain_actors(&bytes, false)?, skip);
            assert_eq!(skip_terrain_actors(&bytes, true)?, unlinked);
        }
        Ok(())
    }

    #[test]
    fn no_truncated_record_is_treated_as_actor_free() -> Result<()> {
        let record = nbt!({"Level":{"Entities":[], "TileEntities":[{"x":0,"id":"minecraft:chest"}],
            "Sections":[{"BlockStates":[L;0,3,5,7],"Palette":[{"Name":"minecraft:stone"}]}]}});
        let bytes = fastnbt::to_bytes(&record)?;
        for check in [true, false] {
            assert!(skip_terrain_actors(&bytes, check)?);
            for end in 0..bytes.len() {
                assert!(
                    skip_terrain_actors(&bytes[..end], check).is_err(),
                    "end={end}"
                );
            }
        }
        Ok(())
    }
}
