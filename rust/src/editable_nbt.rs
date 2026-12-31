//! Materialize editable chunks directly into fastnbt's owned representation.
//! Use the same checked cursor as the wire edits. Array payloads go straight
//! from the decompressed input into their final vectors.
use super::{LIMIT, Walk};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{ByteArray, IntArray, LongArray, Tag, Value};
use std::collections::HashMap;

pub(crate) fn editable(bytes: &[u8]) -> Result<Value> {
    decode(bytes, &mut |_, _, _| Ok(()))
}

// Readers bridging to Java may need to transcode individual strings. Report
// the unread length so the caller can splice them without searching payloads.
pub(super) fn decode(
    bytes: &[u8],
    text: &mut impl FnMut(&[u8], &str, usize) -> Result<()>,
) -> Result<Value> {
    ensure!(bytes.len() <= LIMIT, "NBT exceeds 32 MiB");
    let (mut input, name) = Walk::new(bytes)?;
    text(name, &cesu8::from_java_cesu8(name)?, input.bytes.len())?;
    let root = input.value(Tag::Compound, 0, text)?;
    ensure!(input.bytes.is_empty(), "unexpected data following NBT root");
    Ok(root)
}

#[path = "overlay_path.rs"]
mod overlay_path;
pub(crate) use overlay_path::overlay_number;

struct CheckedStrings;
impl super::StringSink for CheckedStrings {
    // A high bit in a length or either string takes the normal checked path.
    fn can_skip_leaf(text: &[u8]) -> bool {
        text.is_ascii()
    }

    fn observe(&mut self, raw: &[u8], _: usize) -> Result<()> {
        if !raw.is_ascii() {
            cesu8::from_java_cesu8(raw)?;
        }
        Ok(())
    }
}

// Only scripts need to reproduce fastnbt's special treatment of array
// markers. An NBT path sees ordinary names and strings, as stored on disk.
struct ScriptStrings;
impl super::StringSink for ScriptStrings {
    // Keep names and string payloads containing a possible array marker
    // on the checked path. Other ASCII leaves need no decoding.
    fn can_skip_leaf(text: &[u8]) -> bool {
        text.is_ascii() && !text.contains(&b'_')
    }

    fn observe(&mut self, raw: &[u8], remaining: usize) -> Result<()> {
        ensure!(!raw.starts_with(b"__fastnbt_"), "reserved array marker");
        super::StringSink::observe(&mut CheckedStrings, raw, remaining)
    }
}

/// A script that cannot inspect the terrain still needs the same checks on
/// root type, lengths, nesting, strings and reserved array markers.
pub(crate) fn check_script_root(bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() <= LIMIT, "NBT exceeds 32 MiB");
    let (mut input, _) = Walk::with_strings(bytes, ScriptStrings)?;
    input.skip_value(Tag::Compound)?;
    ensure!(input.bytes.is_empty(), "trailing NBT data");
    Ok(())
}

/// A script can inspect compound keys and value types without obtaining a
/// handle to a list or array. Keep those names only if they are observable.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ScriptFields {
    pub nested: bool,
    pub keys: bool,
}

impl ScriptFields {
    pub fn read(self, bytes: &[u8]) -> Result<Value> {
        ensure!(bytes.len() <= LIMIT, "NBT exceeds 32 MiB");
        let (mut input, _) = Walk::with_strings(bytes, ScriptStrings)?;
        let root = input.script_fields(self, 0)?;
        ensure!(input.bytes.is_empty(), "trailing NBT data");
        Ok(root)
    }
}

impl Walk<'_, ScriptStrings> {
    fn script_fields(&mut self, plan: ScriptFields, depth: usize) -> Result<Value> {
        ensure!(depth <= super::MAX_DEPTH, "NBT nesting limit exceeded");
        // Modern terrain usually has coordinates, version, status, times
        // and light flags at the root. Avoid growing that map twice, but
        // do not reserve space across many small nested compounds.
        let mut fields = HashMap::with_capacity(if depth == 0 { 8 } else { 0 });
        let mut ignore = |_: &[u8], _: &str, _: usize| Ok(());
        loop {
            let tag = self.tag()?;
            if tag == Tag::End {
                return Ok(Value::Compound(fields));
            }
            // Most keys can borrow the wire bytes until we keep the field.
            let key = cesu8::from_java_cesu8(self.string()?)?;
            let value = match tag {
                Tag::Compound if plan.nested => self.script_fields(plan, depth + 1)?,
                Tag::Compound | Tag::List | Tag::ByteArray | Tag::IntArray | Tag::LongArray => {
                    self.skip_values_at(tag, 1, depth + 1)?;
                    if !plan.keys {
                        // A duplicate name replaces the previous value in fastnbt.
                        fields.remove(key.as_ref());
                        continue;
                    }
                    // Only the type is visible here. Any operation that can
                    // read this payload requires a full decode instead.
                    match tag {
                        Tag::Compound => Value::Compound(HashMap::new()),
                        Tag::List => Value::List(Vec::new()),
                        Tag::ByteArray => Value::ByteArray(ByteArray::new(Vec::new())),
                        Tag::IntArray => Value::IntArray(IntArray::new(Vec::new())),
                        Tag::LongArray => Value::LongArray(LongArray::new(Vec::new())),
                        _ => unreachable!(),
                    }
                }
                _ => self.value(tag, depth + 1, &mut ignore)?,
            };
            fields.insert(key.into_owned(), value);
        }
    }
}

impl<'a, S: super::StringSink> Walk<'a, S> {
    fn text(&mut self, visit: &mut impl FnMut(&[u8], &str, usize) -> Result<()>) -> Result<String> {
        let raw = self.string()?;
        let decoded = cesu8::from_java_cesu8(raw)?;
        visit(raw, &decoded, self.bytes.len())?;
        Ok(decoded.into_owned())
    }

    fn array<const N: usize>(&mut self) -> Result<&'a [[u8; N]]> {
        let size = self.len()?.checked_mul(N).context("NBT length overflow")?;
        let bytes = self
            .bytes
            .split_off(..size)
            .context("truncated NBT array")?;
        Ok(bytes.as_chunks().0)
    }

    fn value(
        &mut self,
        kind: Tag,
        depth: usize,
        text: &mut impl FnMut(&[u8], &str, usize) -> Result<()>,
    ) -> Result<Value> {
        ensure!(depth <= super::MAX_DEPTH, "NBT nesting limit exceeded");
        Ok(match kind {
            Tag::End => bail!("unexpected NBT end tag"),
            Tag::Byte => Value::Byte(i8::from_be_bytes(self.take()?)),
            Tag::Short => Value::Short(i16::from_be_bytes(self.take()?)),
            Tag::Int => Value::Int(i32::from_be_bytes(self.take()?)),
            Tag::Long => Value::Long(i64::from_be_bytes(self.take()?)),
            Tag::Float => Value::Float(f32::from_be_bytes(self.take()?)),
            Tag::Double => Value::Double(f64::from_be_bytes(self.take()?)),
            Tag::String => Value::String(self.text(text)?),
            Tag::ByteArray => Value::ByteArray(ByteArray::new(
                bytemuck::cast_slice(self.array::<1>()?).to_vec(),
            )),
            Tag::IntArray => Value::IntArray(IntArray::new(
                self.array()?
                    .iter()
                    .copied()
                    .map(i32::from_be_bytes)
                    .collect(),
            )),
            Tag::LongArray => Value::LongArray(LongArray::new(
                self.array()?
                    .iter()
                    .copied()
                    .map(i64::from_be_bytes)
                    .collect(),
            )),
            Tag::List => {
                let item = self.tag()?;
                let count = self.len()?;
                // Every nonempty list consumes at least one byte per item.
                // Do not reserve a large vector based on a length alone.
                ensure!(count <= self.bytes.len(), "truncated NBT list");
                let mut items = Vec::with_capacity(count.min(256));
                for _ in 0..count {
                    items.push(self.value(item, depth + 1, text)?);
                }
                Value::List(items)
            }
            Tag::Compound => {
                let mut entries = HashMap::new();
                loop {
                    let child = self.tag()?;
                    if child == Tag::End {
                        break;
                    }
                    let key = self.text(text)?;
                    ensure!(!super::array_marker(&key), "reserved fastnbt array key");
                    let value = self.value(child, depth + 1, text)?;
                    ensure!(entries.insert(key, value).is_none(), "duplicate NBT key");
                }
                Value::Compound(entries)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt_wire::{encode, same_tags};

    #[test]
    fn path_scans_validate_skipped_leaf_fields_like_the_full_walk() -> Result<()> {
        use crate::overlay_data::PathStep;
        let key = [PathStep::Field("x".into())];
        let mut input = b"\x0a\0\0\x01\0\x01x\x05\x0a\0\x01y".to_vec();
        input.extend(b"\x08\0\x04Name\0\x0dminecraft:air\x04\0\x02id");
        input.extend(i64::MIN.to_be_bytes());
        // Validate array names as strings, but leave all payload bytes opaque.
        input.extend(b"\x07\0\x03raw\0\0\0\x04\xff\xc0\0\xfe");
        input.extend(b"\x09\0\x03Pos\x06\0\0\0\x01\xff\xc0\0\xfe\0\0\0\0");
        input.extend(b"\x09\0\x02\xc3\xb8\x05\0\0\0\x01\xff\xff\xff\xff");
        input.extend(b"\x0b\0\x02\xc3\xb8\0\0\0\x01\xff\xff\xff\xff");
        input.extend(b"\x0c\0\x01L\0\0\0\x01");
        input.extend(i64::MIN.to_be_bytes());
        input.extend(b"\x08\0\x02\xc3\xa9\0\x02\xc0\x80\x08\0\0\0\x80");
        input.extend([b'a'; 128]);
        input.extend([0, 0]);
        assert_eq!(overlay_number(&input, &key, false)?, 5);
        // A tracked walk must always visit both strings. Compare all field
        // boundaries, including malformed names, values and lengths.
        let checked = |data: &[u8]| -> Result<()> {
            let (mut walk, _) = Walk::with_strings(data, CheckedStrings)?;
            walk.visit(Tag::Compound, 1, &mut |_, _, _, _| Ok(()))?;
            ensure!(walk.bytes.is_empty(), "trailing data");
            Ok(())
        };
        checked(&input)?;
        for i in 0..input.len() {
            assert!(overlay_number(&input[..i], &key, false).is_err());
            let mut changed = input.clone();
            for byte in [0, 1, 8, 10, 127, 128, 255] {
                changed[i] = byte;
                assert_eq!(
                    overlay_number(&changed, &key, false).is_ok(),
                    checked(&changed).is_ok(),
                    "byte {i} set to {byte}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn scalar_projection_tracks_primitive_roots_and_validates_skipped_payloads() -> Result<()> {
        use fastnbt::{ByteArray, IntArray, LongArray, nbt};
        let root = nbt!({
            "i": -2i32, "f": 0.5f32, "d": -0.0f64, "s": -7i16, "l": i64::MAX,
            "byte": 1i8, "name": "🪨", "lists": [{"nested":"value"}],
            "ints": IntArray::new(vec![0, 5]), "longs": LongArray::new(vec![1, 7]),
            "bytes": ByteArray::new(vec![-1, -16, 0, 1]),
            "Level": {"below": 4}
        });
        let bytes = fastnbt::to_bytes(&root)?;
        check_script_root(&bytes)?;
        let Value::Compound(fields) = ScriptFields::default().read(&bytes)? else {
            unreachable!()
        };
        let Value::Compound(full) = root else {
            unreachable!()
        };
        assert_eq!(fields.len(), 7);
        for (key, value) in fields {
            assert!(same_tags(&value, &full[&key]));
        }
        for end in 0..bytes.len() {
            assert!(
                ScriptFields::default().read(&bytes[..end]).is_err(),
                "end {end}"
            );
            assert!(check_script_root(&bytes[..end]).is_err(), "end {end}");
        }
        let bad = bytes.windows(5).position(|w| w == b"value").unwrap();
        let mut broken = bytes;
        broken[bad] = 0xff;
        assert!(check_script_root(&broken).is_err());
        assert!(ScriptFields::default().read(&broken).is_err());
        assert!(
            crate::script::Input::Fields(ScriptFields::default())
                .read(&broken)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn nested_scalar_projection_keeps_empty_compounds_and_validates_skipped_tags() -> Result<()> {
        use fastnbt::nbt;
        let root = nbt!({
            "DataVersion": 2586,
            "Level": {
                "InhabitedTime": 901i64,
                "Sections": [{"Y": 4i8, "name": "stone", "sky": [B; 2i8]}],
                "Heightmaps": {"surface": [L; 3i64]},
                "Biomes": [I; 1, 2],
                "nested": {"value": "🌊", "flag": -1i8}
            }
        });
        let bytes = fastnbt::to_bytes(&root)?;
        let input = crate::script::Program::compile(
            r#"def root = region; root.getCompoundTag("Level").getLong("InhabitedTime") > 900"#,
        )?
        .terrain_input();
        let expected = nbt!({
            "DataVersion": 2586,
            "Level": {
                "InhabitedTime": 901i64,
                "Heightmaps": {},
                "nested": {"value": "🌊", "flag": -1i8}
            }
        });
        assert_eq!(*input.read(&bytes)?, expected);
        let plan = ScriptFields {
            nested: true,
            keys: false,
        };
        for end in 0..bytes.len() {
            assert!(plan.read(&bytes[..end]).is_err(), "end {end}");
        }
        let bad = bytes.windows(5).position(|w| w == b"stone").unwrap();
        let mut broken = bytes;
        broken[bad] = 0xff;
        assert!(input.read(&broken).is_err());
        Ok(())
    }

    #[test]
    fn key_checks_keep_each_container_type_without_copying_payloads() -> Result<()> {
        use crate::script::{Input, Program};
        use fastnbt::nbt;
        let root = nbt!({
            "bytes": [B; 1i8, 2i8], "ints": [I; 300, 701], "longs": [L; -7i64],
            "sections": [{"Y": -1i8, "text": "水"}], "Level": {"child": [1,2]}, "id": 1
        });
        let bytes = fastnbt::to_bytes(&root)?;
        for nested in [false, true] {
            let expr = if nested {
                r#"region.getCompound("Level").contains("child", Tag.Type.LIST)"#
            } else {
                r#"region.contains("Level", Tag.Type.COMPOUND)"#
            };
            let program = Program::compile(expr)?;
            let Input::Fields(plan) = program.terrain_input() else {
                panic!("full read: {expr}")
            };
            assert!(plan.keys && plan.nested == nested);
            let Value::Compound(map) = plan.read(&bytes)? else {
                unreachable!()
            };
            assert_eq!(map.len(), 6);
            assert!(matches!(&map["bytes"],Value::ByteArray(a) if a.is_empty()));
            assert!(matches!(&map["ints"],Value::IntArray(a) if a.is_empty()));
            assert!(matches!(&map["longs"],Value::LongArray(a) if a.is_empty()));
            assert!(matches!(&map["sections"],Value::List(a) if a.is_empty()));
            assert!(matches!(&map["Level"],Value::Compound(a) if a.len()==usize::from(nested)));
            for end in 0..bytes.len() {
                assert!(plan.read(&bytes[..end]).is_err(), "end {end}");
            }
        }
        let full = Program::compile(
            r#"region.containsKey("sections") && region.getList("sections").size() == 1"#,
        )?
        .terrain_input();
        assert!(matches!(full, Input::Full));
        assert_eq!(*full.read(&bytes)?, root);
        Ok(())
    }

    #[test]
    fn scalar_projection_uses_the_last_key_and_defers_reserved_names() -> Result<()> {
        let scalar = b"\x03\0\x01k\0\0\0\x05".as_slice();
        let compound = b"\x0a\0\x01k\0".as_slice();
        for (first, last) in [(scalar, compound), (compound, scalar)] {
            let bytes = [b"\x0a\0\0".as_slice(), first, last, b"\0"].concat();
            let Value::Compound(full) = fastnbt::from_bytes::<Value>(&bytes)? else {
                unreachable!()
            };
            let Value::Compound(map) = ScriptFields::default().read(&bytes)? else {
                unreachable!()
            };
            assert_eq!(map.get("k").and_then(Value::as_i64), full["k"].as_i64());
            for keys in [false, true] {
                let plan = ScriptFields { nested: true, keys };
                assert_eq!(plan.read(&bytes)?, Value::Compound(full.clone()));
            }
        }
        // A reserved prefix in a string can safely fall back to the full decoder.
        let root = fastnbt::nbt!({"deep": [{"text": "__fastnbt_long_array"}]});
        let bytes = fastnbt::to_bytes(&root)?;
        assert!(check_script_root(&bytes).is_err());
        assert!(ScriptFields::default().read(&bytes).is_err());
        let input = crate::script::Program::compile("x == 0")?.terrain_input();
        assert_eq!(*input.read(&bytes)?, root);
        assert_eq!(
            *crate::script::Input::Fields(ScriptFields::default()).read(&bytes)?,
            root
        );
        Ok(())
    }

    #[test]
    fn matches_serde_for_unaligned_arrays_java_text_and_float_bits() -> Result<()> {
        let root = fastnbt::nbt!({
            "name\0🌍": ["\0", "a🌍b", ""],
            "nested": [{
                "bytes": ByteArray::new(vec![-128, 0, 127]),
                "ints": IntArray::new(vec![i32::MIN, 0, i32::MAX]),
                "longs": LongArray::new(vec![-1, i64::MIN, i64::MAX]),
                "f": [f32::from_bits(0xffc0_0007), -0.0f32],
                "d": [f64::from_bits(0x7ff8_0000_0000_0005), -0.0f64],
            }],
        });
        let raw = fastnbt::to_bytes(&root)?;
        let expected = fastnbt::from_bytes(&raw)?;
        for offset in 0..8 {
            let mut bytes = vec![0; offset];
            bytes.extend(&raw);
            let decoded = editable(&bytes[offset..])?;
            assert!(same_tags(&expected, &decoded));
            assert!(same_tags(
                &root,
                &fastnbt::from_bytes(&encode(&decoded, &raw)?)?
            ));
        }
        Ok(())
    }

    #[test]
    fn full_script_reads_follow_fastnbt_on_unusual_records() -> Result<()> {
        use crate::script::Input;
        let root = fastnbt::nbt!({
            "Level": {"sections": [{"Y": -4i8, "words": [L; 11i64, 12i64]}]},
            "name": "water\0🌊", "B": [B; -1i8, 42i8], "I": [I; -1, 8],
            "zero": -0.0f32, "nan": f64::from_bits(0x7ff8_0000_0000_1234)
        });
        let encoded = fastnbt::to_bytes(&root)?;
        let mut trailing = encoded.clone();
        trailing.push(1);
        let duplicate = b"\x0a\0\0\x01\0\x01x\x08\x03\0\x01x\0\0\0\x08\0";
        let marker = b"\x0a\0\0\x03\0\x13__fastnbt_int_array\0\0\0\x07\0";
        for input in [&encoded[..], &trailing, duplicate, marker] {
            match fastnbt::from_bytes::<Value>(input) {
                Ok(expected) => assert!(same_tags(&expected, Input::Full.read(input)?.as_ref())),
                Err(_) => assert!(Input::Full.read(input).is_err()),
            }
        }
        for end in 0..encoded.len() {
            assert!(Input::Full.read(&encoded[..end]).is_err(), "end {end}");
        }
        Ok(())
    }

    #[test]
    fn refuses_ambiguous_or_incomplete_input_before_editing() {
        for raw in [
            &b"\x0a\0\0\x01\0\x01x\x08\x03\0\x01x\0\0\0\x08\0"[..], // duplicate
            b"\x0a\0\0\0\0",                                        // trailing payload
            b"\x0a\0\x01\xff\0",                                    // root name
            b"\x0a\0\0\x01\0\x01\xff\0\0",                          // key
            b"\x0a\0\0\x08\0\0\0\x01\xff\0",                        // string
            b"\x0a\0\0\x09\0\0\0\0\0\0\x01\0",                      // nonempty End list
            b"\x0a\0\0\x09\0\0\x03\x7f\xff\xff\xff\0",
            b"\x0a\0\0\x09\0\0\x03\xff\xff\xff\xff\0",
            b"\x0a\0\0\x0c\0\0\x7f\xff\xff\xff\0",
            b"\x0a\0\0\x0b\0\0\xff\xff\xff\xff\0",
        ] {
            assert!(editable(raw).is_err(), "{raw:?}");
        }
    }
}
