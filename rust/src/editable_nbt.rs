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

impl<'a> Walk<'a> {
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
