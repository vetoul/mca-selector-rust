//! Update existing long counters and the root data version without rebuilding the chunk.
//! Offsets come from a complete structural walk. Only exact named fields
//! at the root (or inside the legacy Level compound) are eligible.
use super::Walk;
use anyhow::{Result, ensure};
use fastnbt::{Tag, Value};

pub(crate) enum NumberEdit {
    Unchanged,
    Patched,
    Rebuild,
}

const NAMES: [&str; 3] = ["InhabitedTime", "LastUpdate", "DataVersion"];
const VERSION: usize = 2;
type Locations = [Option<(Tag, usize)>; NAMES.len()];

enum Number {
    Int([u8; 4]),
    Long([u8; 8]),
}

fn locate(cursor: &mut Walk<'_>, size: usize, root: bool) -> Result<Locations> {
    let mut fields = [None; NAMES.len()];
    let mut legacy: Option<Locations> = None;
    loop {
        let tag = cursor.tag()?;
        if tag == Tag::End {
            // In legacy terrain the two counters live inside Level. The
            // version always belongs to the root, in either field order.
            if let Some(body) = legacy {
                fields[..VERSION].copy_from_slice(&body[..VERSION]);
            }
            return Ok(fields);
        }
        let name = cursor.string()?;
        if root && name == b"Level" && tag == Tag::Compound {
            ensure!(legacy.is_none(), "duplicate Level compound");
            legacy = Some(locate(cursor, size, false)?);
            continue;
        }
        if let Some(i) = NAMES.iter().position(|k| k.as_bytes() == name)
            && (root || i != VERSION)
        {
            ensure!(fields[i].is_none(), "duplicate field {}", NAMES[i]);
            fields[i] = Some((tag, size - cursor.bytes.len()));
        }
        cursor.skip_value(tag)?;
    }
}

pub(crate) fn edit_numbers(
    input: &mut [u8],
    fields: &[(&str, Value)],
    force: bool,
) -> Result<NumberEdit> {
    let mut desired = [const { None }; NAMES.len()];
    for (name, value) in fields {
        let Some(index) = NAMES.iter().position(|k| k == name) else {
            return Ok(NumberEdit::Rebuild);
        };
        desired[index] = Some(match (index, value) {
            (VERSION, Value::Int(n)) => Number::Int(n.to_be_bytes()),
            (i, Value::Long(n)) if i != VERSION => Number::Long(n.to_be_bytes()),
            _ => return Ok(NumberEdit::Rebuild),
        });
    }
    let (mut cursor, name) = Walk::new(input)?;
    cesu8::from_java_cesu8(name)?;
    cursor.check_strings = true;
    let positions = locate(&mut cursor, input.len(), true)?;
    ensure!(
        cursor.bytes.is_empty(),
        "unexpected data following NBT root"
    );

    // Validate the entire batch first. Fallback must see the untouched
    // record even if an earlier counter would have been patchable.
    let mut pending = [None; NAMES.len()];
    for ((change, location), patch) in desired.iter().zip(positions).zip(&mut pending) {
        let Some(change) = change else { continue };
        let (expected, bytes): (Tag, &[u8]) = match change {
            Number::Int(data) => (Tag::Int, data),
            Number::Long(data) => (Tag::Long, data),
        };
        match location {
            Some((tag, start)) if tag == expected => {
                let range = start..start + bytes.len();
                if &input[range.clone()] != bytes {
                    *patch = Some((start, bytes));
                }
            }
            None if !force => {}
            _ => return Ok(NumberEdit::Rebuild),
        }
    }
    let mut result = NumberEdit::Unchanged;
    for (start, bytes) in pending.into_iter().flatten() {
        input[start..start + bytes.len()].copy_from_slice(bytes);
        result = NumberEdit::Patched;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::Changes;
    use fastnbt::nbt;

    #[test]
    fn patch_version_at_root_and_counters_in_level_in_either_order() -> Result<()> {
        let version = b"\x03\x00\x0bDataVersion\x00\x00\x00\x2a";
        let level = b"\x0a\x00\x05Level\x03\x00\x0bDataVersion\x00\x00\x00\x2a\x04\x00\x0aLastUpdate\x00\x00\x00\x00\x00\x00\x00\x01\x00";
        let head = b"\x0a\x00\x01R\x04\x00\x0aLastUpdate\x00\x00\x00\x00\x00\x00\x00\x01";
        let tail = b"\x09\x00\x01q\x04\x00\x00\x00\x00\x00";
        let edits = Changes::parse("DataVersion=35,LastUpdate=9,DataVersion=36", false)?;
        for first in [true, false] {
            let mut before = head.to_vec();
            let mut expected = before.clone();
            for root in [first, !first] {
                let field = if root {
                    version.as_slice()
                } else {
                    level.as_slice()
                };
                before.extend(field);
                expected.extend(field);
                let at = expected.len() - if root { 1 } else { 2 };
                expected[at] = if root { 36 } else { 9 };
            }
            before.extend(tail);
            expected.extend(tail);
            let result = edits.apply(&before, "region", (0, 0), None)?.unwrap();
            assert_eq!(result, expected);
            assert!(edits.apply(&result, "region", (0, 0), None)?.is_none());
        }
        Ok(())
    }

    #[test]
    fn version_patch_requires_an_existing_int_and_an_unambiguous_record() -> Result<()> {
        let fields = [("DataVersion", Value::Int(3465))];
        let nested = nbt!({"Level":{"DataVersion":42},"other":{"DataVersion":1}});
        let mut raw = fastnbt::to_bytes(&nested)?;
        assert!(matches!(
            edit_numbers(&mut raw, &fields, false)?,
            NumberEdit::Unchanged
        ));
        assert!(matches!(
            edit_numbers(&mut raw, &fields, true)?,
            NumberEdit::Rebuild
        ));
        let mut old = fastnbt::to_bytes(&nbt!({"DataVersion":42i64}))?;
        assert!(matches!(
            edit_numbers(&mut old, &fields, false)?,
            NumberEdit::Rebuild
        ));
        let command = Changes::parse("DataVersion=3465", true)?;
        for input in [&raw, &old] {
            let changed = command.apply(input, "region", (0, 0), None)?.unwrap();
            let expected: Value = fastnbt::from_bytes(input)?;
            let Value::Compound(mut entries) = expected else {
                unreachable!()
            };
            entries.insert("DataVersion".into(), Value::Int(3465));
            assert_eq!(
                fastnbt::from_bytes::<Value>(&changed)?,
                Value::Compound(entries)
            );
        }
        let head = b"\x0a\0\0\x03\0\x0bDataVersion\0\0\0\x07";
        for tail in [
            &b""[..],
            b"\0\x01",
            b"\x08\0\x01x\0\x01\xff\0",
            &[&head[3..], b"\0"].concat(),
        ] {
            assert!(edit_numbers(&mut [head, tail].concat(), &fields, false).is_err());
        }
        Ok(())
    }

    #[test]
    fn later_rebuild_or_error_preserves_all_original_counter_bytes() -> Result<()> {
        let fields = [
            ("InhabitedTime", Value::Long(88)),
            ("DataVersion", Value::Int(42)),
        ];
        for source in [
            nbt!({"InhabitedTime":1i64,"DataVersion":7i16}),
            nbt!({"InhabitedTime":1i64}),
        ] {
            let mut buffer = fastnbt::to_bytes(&source)?;
            let original = buffer.clone();
            assert!(matches!(
                edit_numbers(&mut buffer, &fields, true)?,
                NumberEdit::Rebuild
            ));
            assert_eq!(buffer, original);
            buffer.push(1);
            let invalid = buffer.clone();
            assert!(edit_numbers(&mut buffer, &fields, false).is_err());
            assert_eq!(buffer, invalid);
        }
        Ok(())
    }

    #[test]
    fn legacy_counter_patch_leaves_every_other_byte_intact() -> Result<()> {
        let value = nbt!({
            "InhabitedTime":42i64,
            "Level":{"InhabitedTime":1i64,"LastUpdate":2i64,
                     "nested":[{"InhabitedTime":3i64}], "CustomName":"🗺️"},
        });
        let original = fastnbt::to_bytes(&value)?;
        let changes = Changes::parse("InhabitedTime=8,LastUpdate=5,InhabitedTime=9", false)?;
        let edited = changes.apply(&original, "region", (0, 0), None)?.unwrap();
        assert_eq!(edited.len(), original.len());
        assert_eq!(
            original.iter().zip(&edited).filter(|(a, b)| a != b).count(),
            2
        );
        assert_eq!(
            fastnbt::from_bytes::<Value>(&edited)?,
            nbt!({
                "InhabitedTime":42i64,
                "Level":{"InhabitedTime":9i64,"LastUpdate":5i64,
                         "nested":[{"InhabitedTime":3i64}], "CustomName":"🗺️"},
            })
        );
        assert!(changes.apply(&edited, "region", (0, 0), None)?.is_none());
        Ok(())
    }

    #[test]
    fn missing_or_wrong_width_fields_follow_normal_editor_rules() -> Result<()> {
        let src = fastnbt::to_bytes(&nbt!({"InhabitedTime":1i64}))?;
        let fields = "InhabitedTime=2,LastUpdate=3";
        for force in [false, true] {
            let command = Changes::parse(fields, force)?;
            let changed = command.apply(&src, "region", (0, 0), None)?.unwrap();
            let expected = if force {
                nbt!({"InhabitedTime":2i64,"LastUpdate":3i64})
            } else {
                nbt!({"InhabitedTime":2i64})
            };
            assert_eq!(fastnbt::from_bytes::<Value>(&changed)?, expected);
        }
        let src = fastnbt::to_bytes(&nbt!({"InhabitedTime":42i32}))?;
        let mixed = Changes::parse("InhabitedTime=4,Status=full", true)?;
        let edited = mixed.apply(&src, "region", (0, 0), None)?.unwrap();
        assert_eq!(
            fastnbt::from_bytes::<Value>(&edited)?,
            nbt!({"InhabitedTime":4i64,"Status":"full"})
        );
        let plain = Changes::parse("InhabitedTime=4", false)?;
        let edited = plain.apply(&src, "region", (0, 0), None)?.unwrap();
        assert_eq!(
            fastnbt::from_bytes::<Value>(&edited)?,
            nbt!({"InhabitedTime":4i64})
        );
        Ok(())
    }

    #[test]
    fn locating_counters_skips_nested_data_without_allocating_a_path() -> Result<()> {
        let bytes = fastnbt::to_bytes(&nbt!({
            "InhabitedTime":17i64, "sections":[{"block_states":{
                "palette":[{"Name":"minecraft:oak_stairs","Properties":{"facing":"east"}}]
            }}],"nested":[[{"LastUpdate":88i64}],[{"LastUpdate":77i64}]]
        }))?;
        let (mut cursor, _) = Walk::new(&bytes)?;
        cursor.check_strings = true;
        let [inhabited, last, _] = locate(&mut cursor, bytes.len(), true)?;
        let (Tag::Long, start) = inhabited.unwrap() else {
            panic!("expected long counter")
        };
        assert_eq!(&bytes[start..start + 8], &17i64.to_be_bytes());
        assert!(last.is_none() && cursor.bytes.is_empty());
        assert_eq!(cursor.path.capacity(), 0);
        // The tracking walk still records typed lists for structured edits.
        let (mut tracked, _) = Walk::new(&bytes)?;
        let mut lists = 0;
        tracked.visit(Tag::Compound, 1, &mut |_, _, _, _| {
            lists += 1;
            Ok(())
        })?;
        assert_eq!(lists, 5);
        assert!(tracked.path.capacity() > 0 && tracked.bytes.is_empty());
        Ok(())
    }

    #[test]
    fn validate_whole_chunk_before_returning_patched_bytes() -> Result<()> {
        let head = b"\x0a\x00\x00\x04\x00\x0dInhabitedTime\x00\x00\x00\x00\x00\x00\x00\x00";
        let fields = [("InhabitedTime", Value::Long(4))];
        for tail in [
            &b""[..],
            b"\x00\x01",
            b"\x08\x00\x01x\x00\x01\xff\x00",
            b"\x09\x00\x01x\x04\x00\x01\x00\x00\x00",
            &[&head[3..], b"\x00"].concat(),
        ] {
            assert!(edit_numbers(&mut [head, tail].concat(), &fields, false).is_err());
        }
        Ok(())
    }
}
