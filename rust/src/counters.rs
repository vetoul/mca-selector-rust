//! Update existing long counters without rebuilding the rest of the chunk.
//! Offsets come from a complete structural walk. Only exact named fields
//! at the root (or inside the legacy Level compound) are eligible.
use super::Walk;
use anyhow::{Result, ensure};
use fastnbt::{Tag, Value};

pub(crate) enum CounterEdit {
    Unchanged,
    Patched(Vec<u8>),
    Rebuild,
}

const NAMES: [&str; 2] = ["InhabitedTime", "LastUpdate"];
type Locations = [Option<(Tag, usize)>; 2];

fn locate(cursor: &mut Walk<'_>, size: usize, root: bool) -> Result<Locations> {
    let mut fields = [None; 2];
    let mut legacy = None;
    loop {
        let tag = cursor.tag()?;
        if tag == Tag::End {
            return Ok(legacy.unwrap_or(fields));
        }
        let name = cursor.string()?;
        if root && name == b"Level" && tag == Tag::Compound {
            ensure!(legacy.is_none(), "duplicate Level compound");
            legacy = Some(locate(cursor, size, false)?);
            continue;
        }
        if let Some(i) = NAMES.iter().position(|k| k.as_bytes() == name) {
            ensure!(fields[i].is_none(), "duplicate counter {}", NAMES[i]);
            fields[i] = Some((tag, size - cursor.bytes.len()));
        }
        cursor.skip_value(tag)?;
    }
}

pub(crate) fn edit_counters(
    input: &[u8],
    fields: &[(&str, Value)],
    force: bool,
) -> Result<CounterEdit> {
    let mut desired = [None; 2];
    for (name, value) in fields {
        let (Some(index), Value::Long(n)) = (NAMES.iter().position(|k| k == name), value) else {
            return Ok(CounterEdit::Rebuild);
        };
        desired[index] = Some(n.to_be_bytes());
    }
    let (mut cursor, name) = Walk::new(input)?;
    cesu8::from_java_cesu8(name)?;
    cursor.check_strings = true;
    let positions = locate(&mut cursor, input.len(), true)?;
    ensure!(
        cursor.bytes.is_empty(),
        "unexpected data following NBT root"
    );

    let mut patched = None;
    for (change, location) in desired.into_iter().zip(positions) {
        let Some(bytes) = change else { continue };
        match location {
            Some((Tag::Long, start)) => {
                let range = start..start + 8;
                if input[range.clone()] != bytes {
                    let out = patched.get_or_insert_with(|| input.to_vec());
                    out[range].copy_from_slice(&bytes);
                }
            }
            None if !force => {}
            _ => return Ok(CounterEdit::Rebuild),
        }
    }
    Ok(patched.map_or(CounterEdit::Unchanged, CounterEdit::Patched))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::Changes;
    use fastnbt::nbt;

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
        let [inhabited, last] = locate(&mut cursor, bytes.len(), true)?;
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
            assert!(edit_counters(&[head, tail].concat(), &fields, false).is_err());
        }
        Ok(())
    }
}
