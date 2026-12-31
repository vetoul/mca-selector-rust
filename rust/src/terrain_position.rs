//! Some horizontal imports only need the two chunk coordinates changed.
//! Walk the entire record before touching either integer. Anything with live
//! coordinates in another field goes through the ordinary relocation code.
use super::Walk;
use anyhow::{Result, ensure};
use fastnbt::Tag;

pub(crate) fn move_plain_terrain(data: &mut [u8], to: (i32, i32)) -> Result<bool> {
    let (mut cursor, name) = Walk::new(data)?;
    cesu8::from_java_cesu8(name)?;
    cursor.check_strings = true;
    let Some((x, z)) = locate(&mut cursor, data.len(), true)? else {
        return Ok(false);
    };
    ensure!(
        cursor.bytes.is_empty(),
        "unexpected data following NBT root"
    );
    data[x..x + 4].copy_from_slice(&to.0.to_be_bytes());
    data[z..z + 4].copy_from_slice(&to.1.to_be_bytes());
    Ok(true)
}

fn locate(cursor: &mut Walk<'_>, size: usize, root: bool) -> Result<Option<(usize, usize)>> {
    let (mut x, mut z) = (None, None);
    let mut level = None;
    loop {
        let tag = cursor.tag()?;
        if tag == Tag::End {
            return Ok(level.or_else(|| x.zip(z)));
        }
        match cursor.string()? {
            b"Level" if root => {
                if level.is_some() || tag != Tag::Compound {
                    return Ok(None);
                }
                level = locate(cursor, size, false)?;
                if level.is_none() {
                    return Ok(None);
                }
            }
            name @ (b"xPos" | b"zPos") => {
                let target = if name == b"xPos" { &mut x } else { &mut z };
                if tag != Tag::Int || target.is_some() {
                    return Ok(None);
                }
                *target = Some(size - cursor.bytes.len());
                cursor.skip_value(tag)?;
            }
            b"TileEntities" | b"block_entities" | b"Entities" | b"entities" | b"TileTicks"
            | b"LiquidTicks" | b"block_ticks" | b"fluid_ticks" => {
                if tag != Tag::List {
                    return Ok(None);
                }
                cursor.tag()?;
                if cursor.len()? != 0 {
                    return Ok(None);
                }
            }
            // UpgradeData can schedule ticks at absolute coordinates in
            // neighboring chunks. Leave their validation to the full walk.
            b"UpgradeData" => return Ok(None),
            b"Structures" | b"structures" => {
                if tag != Tag::Compound || !empty_structures(cursor)? {
                    return Ok(None);
                }
            }
            name if name.starts_with(b"__") || !name.is_ascii() => return Ok(None),
            _ => cursor.skip_value(tag)?,
        }
    }
}

fn empty_structures(cursor: &mut Walk<'_>) -> Result<bool> {
    loop {
        match cursor.tag()? {
            Tag::End => return Ok(true),
            Tag::Compound
                if matches!(
                    cursor.string()?,
                    b"Starts" | b"starts" | b"References" | b"references"
                ) && cursor.tag()? == Tag::End => {}
            _ => return Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{Value, nbt};

    #[test]
    fn moves_only_the_coordinates_and_preserves_the_wire_format() -> Result<()> {
        // Named root, a typed empty list, and a decoy outside the legacy Level.
        let mut bytes = b"\x0a\0\x03abc\x03\0\x04xPos\0\0\0\x03\x0a\0\x05Level\x03\0\x04xPos\0\0\0\x01\x03\0\x04zPos\0\0\0\x02\x09\0\x08Entities\x0a\0\0\0\0\0\0".to_vec();
        let before = bytes.clone();
        assert!(move_plain_terrain(&mut bytes, (11, 12))?);
        let mut expected = before;
        expected[35] = 11;
        expected[46] = 12;
        assert_eq!(bytes, expected);
        Ok(())
    }

    #[test]
    fn ignores_nested_fields_and_accepts_only_empty_structure_tables() -> Result<()> {
        let mut input = nbt!({
            "xPos": 1i32, "zPos": 2i32,
            "block_entities": [], "block_ticks": [], "fluid_ticks": [],
            "structures":{"starts":{}, "References":{}},
            "mod":{"xPos":7i32,"zPos":8i32,"text":"🌋","data":[1234i64,5555i64]}
        });
        let mut bytes = fastnbt::to_bytes(&input)?;
        assert!(move_plain_terrain(&mut bytes, (-1256, 74))?);
        let Value::Compound(fields) = &mut input else {
            unreachable!()
        };
        fields.insert("xPos".into(), Value::Int(-1256));
        fields.insert("zPos".into(), Value::Int(74));
        assert_eq!(fastnbt::from_bytes::<Value>(&bytes)?, input);
        Ok(())
    }

    #[test]
    fn complex_records_fall_back_without_mutating_either_axis() -> Result<()> {
        for name in [
            "TileEntities",
            "block_entities",
            "Entities",
            "entities",
            "TileTicks",
            "LiquidTicks",
            "block_ticks",
            "fluid_ticks",
            "structures",
            "Structures",
            "Level",
            "xPos",
            "zPos",
        ] {
            let Value::Compound(mut root) = nbt!({"xPos": 1i32,"zPos": 2i32}) else {
                unreachable!()
            };
            let value = match name {
                "Structures" | "structures" => nbt!({"References":{"Village":[12i64]}}),
                "xPos" | "zPos" => Value::Long(42),
                "Level" => nbt!({"zPos":3i32}),
                _ => nbt!([{"x":1i32,"z":2i32}]),
            };
            root.insert(name.to_owned(), value);
            let mut bytes = fastnbt::to_bytes(&root)?;
            let before = bytes.clone();
            assert!(!move_plain_terrain(&mut bytes, (-1, 23))?, "{name}");
            assert_eq!(before, bytes);
        }
        Ok(())
    }

    #[test]
    fn corruption_after_the_coordinates_cannot_partially_patch_a_chunk() {
        let prefix = b"\x0a\0\0\x03\0\x04xPos\0\0\0\x01\x03\0\x04zPos\0\0\0\x02";
        for suffix in [
            b"\0\x02".as_slice(),                 // trailing bytes
            b"\x08\0\x01a\0\x01\xff\0",           // invalid string
            b"\x0c\0\x01a\0\0\0\x02\0",           // truncated array
            b"\x09\0\x01a\x03\xff\xff\xff\xff\0", // negative count
            b"",                                  // no end tag
        ] {
            let mut bytes = [prefix.as_slice(), suffix].concat();
            let before = bytes.clone();
            assert!(move_plain_terrain(&mut bytes, (123, 456)).is_err());
            assert_eq!(before, bytes);
        }
    }
}
