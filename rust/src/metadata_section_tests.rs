use super::super::{MAX_DEPTH, section_skip::skip_sections};
use super::*;
use fastnbt::{LongArray, Value, nbt};

// Keep both coordinates before the skipped list, and a requested tick count after it.
fn chunk(legacy: bool, payload: &[u8]) -> Vec<u8> {
    let mut bytes = b"\x0a\0\0\x03\0\x0bDataVersion".to_vec();
    let version: i32 = if legacy { 2586 } else { 3465 };
    bytes.extend(version.to_be_bytes());
    if legacy {
        bytes.extend(b"\x0a\0\x05Level");
    }
    bytes.extend(b"\x03\0\x04xPos");
    bytes.extend((-37i32).to_be_bytes());
    bytes.extend(b"\x03\0\x04zPos\0\0\0\x7f\x09\0\x08");
    bytes.extend(if legacy { b"Sections" } else { b"sections" });
    bytes.extend(payload);
    bytes.extend(b"\x04\0\x0dInhabitedTime");
    bytes.extend(i64::MAX.to_be_bytes());
    bytes.push(0);
    if legacy {
        bytes.push(0);
    }
    bytes
}

fn sections(legacy: bool) -> Result<Vec<u8>> {
    // Order the two sets of indices on opposite sides of the palettes.
    #[derive(serde::Serialize)]
    struct States {
        data: LongArray,
        palette: [Value; 1],
    }
    #[derive(serde::Serialize)]
    struct Biomes {
        palette: [&'static str; 1],
        data: LongArray,
    }
    #[derive(serde::Serialize)]
    struct Section {
        block_states: States,
        biomes: Biomes,
        extra: Vec<i32>,
    }
    let mut list = vec![10u8, 0, 0, 0, 3];
    for y in 0i64..3 {
        let block = if y < 2 {
            nbt!({"Name":"minecraft:air"})
        } else {
            nbt!({"Name":"minecraft:dirt","Properties":{"key":"value"}})
        };
        let data = LongArray::new(vec![y; y as usize + 1]);
        let section = if legacy {
            fastnbt::to_bytes(&nbt!({"Palette":[block],"BlockStates":data,"Y":(y as i8)}))?
        } else {
            fastnbt::to_bytes(&Section {
                block_states: States {
                    data,
                    palette: [block],
                },
                biomes: Biomes {
                    palette: [if y < 2 {
                        "minecraft:plains"
                    } else {
                        "minecraft:ocean"
                    }],
                    data: LongArray::new(vec![!y]),
                },
                extra: vec![7],
            })?
        };
        list.extend_from_slice(&section[3..]); // no root type or name inside a list
    }
    Ok(list)
}

#[test]
fn repeated_and_changed_palettes_preserve_metadata_and_list_boundaries() -> Result<()> {
    for legacy in [false, true] {
        let bytes = chunk(legacy, &sections(legacy)?);
        let (mut walk, _) = Walk::new(&bytes)?;
        let mut fields = Fields::default();
        assert!(fields.project(&mut walk, true)?);
        assert!(walk.bytes.is_empty());
        assert_eq!(fields, fastnbt::from_bytes::<Fields>(&bytes)?);
        assert_eq!(Fields::read(&bytes)?, fields);
        assert_eq!(fields.coordinate("xpos"), Some(-37));
        assert_eq!(fields.coordinate("zpos"), Some(127));
        assert_eq!(fields.inhabited_time(), i64::MAX);
        for end in 0..bytes.len() {
            assert!(Fields::read(&bytes[..end]).is_err(), "{legacy} {end}");
        }
    }
    Ok(())
}

#[test]
fn invalid_second_section_is_not_hidden_by_matching_positions() -> Result<()> {
    let list = sections(false)?;
    for (key, index) in [
        (b"data".as_slice(), 2),
        (b"data", 3),
        (b"palette\x0a", 1),
        (b"palette\x08", 1),
        (b"extra\x03", 1),
    ] {
        let start = list
            .windows(key.len())
            .enumerate()
            .filter(|(_, b)| *b == key)
            .nth(index)
            .unwrap()
            .0
            + key.len();
        for size in [-1i32, i32::MAX] {
            let mut invalid = list.clone();
            invalid[start..start + 4].copy_from_slice(&size.to_be_bytes());
            assert!(
                Fields::read(&chunk(false, &invalid)).is_err(),
                "{key:?} {size}"
            );
        }
    }
    Ok(())
}

#[test]
fn section_skips_match_the_generic_walk_after_single_byte_changes() -> Result<()> {
    // Exercise both field orders and a non-string property that hands the
    // rest of the palette back to the general walker.
    let mut list = b"\x0a\0\0\0\x01\x09\0\x07Palette\x0a\0\0\0\x03".to_vec();
    let name = b"\x08\0\x04Name\0\x03oak";
    let props = b"\x0a\0\x0aProperties\x08\0\x04axis\0\x01y\0";
    list.extend(name);
    list.extend(props);
    list.push(0);
    list.extend(props);
    list.extend(name);
    list.push(0);
    list.extend(name);
    list.extend(b"\x0a\0\x0aProperties\x03\0\x04bits\0\0\0\x02\0\0\0");
    let check = |bytes: &[u8]| -> Result<()> {
        let (mut old, _) = Walk::new(&[10, 0, 0])?;
        let (mut new, _) = Walk::new(&[10, 0, 0])?;
        old.bytes = bytes;
        new.bytes = bytes;
        let reference = old.skip_value(Tag::List);
        let actual = skip_sections(&mut new);
        assert_eq!(
            actual.map_err(|e| e.to_string()),
            reference.map_err(|e| e.to_string())
        );
        assert_eq!(new.bytes, old.bytes);
        Ok(())
    };
    // Also mutate both orders of the modern palette and data headers,
    // including their type, key length, spelling and compound terminator.
    for mut list in [list, sections(false)?] {
        check(&list)?;
        for i in 0..list.len() {
            let saved = list[i];
            for tag in [0, 1, 7, 8, 9, 10, 11, 12, 0xff] {
                list[i] = tag;
                check(&list)?;
            }
            list[i] = saved;
        }
    }
    Ok(())
}

#[test]
fn palette_reuse_respects_the_nesting_limit() -> Result<()> {
    // sections list, section compound, Palette list and its first element occupy depths 0..=3.
    let mut palette = b"\x0a\0\0\0\x01\x08\0\x04Name\0\x03air".to_vec();
    for _ in 3..MAX_DEPTH {
        palette.extend([10, 0, 0]);
    }
    palette.extend(std::iter::repeat_n(0, MAX_DEPTH - 3 + 1));
    for deeper in [false, true] {
        let mut list = b"\x0a\0\0\0\x01\x09\0\x07Palette".to_vec();
        list.extend(&palette);
        if deeper {
            list.extend(b"\x0a\0\x0cblock_states\x09\0\x07palette");
            list.extend(&palette);
            list.push(0);
        }
        list.push(0);
        let (mut generic, _) = Walk::new(&[10, 0, 0])?;
        let (mut fast, _) = Walk::new(&[10, 0, 0])?;
        generic.bytes = &list;
        fast.bytes = &list;
        assert_eq!(generic.skip_value(Tag::List).is_err(), deeper);
        assert_eq!(skip_sections(&mut fast).is_err(), deeper);
        assert_eq!(Fields::read(&chunk(false, &list)).is_err(), deeper);
    }
    Ok(())
}
