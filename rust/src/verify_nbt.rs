//! Verify a just-serialized chunk without allocating another tree of tags.
//! fastnbt serializes each compound in the iteration order of its HashMap.
//! The tree is borrowed throughout the write, so walking it in the same
//! order also catches missing, duplicate and unexpected keys. This check
//! is only for our own output, not equality of independently loaded files.
use super::Walk;
use anyhow::{Result, ensure};
use fastnbt::{Tag, Value};

pub(super) fn encoded(bytes: &[u8], root_name: &[u8], expected: &Value) -> Result<()> {
    let (mut cursor, name) = Walk::new(bytes)?;
    ensure!(name == root_name, "root name changed");
    ensure!(
        matches_value(&mut cursor, Tag::Compound, expected, 0)?,
        "tag mismatch"
    );
    ensure!(cursor.bytes.is_empty(), "trailing bytes after root");
    Ok(())
}

fn text(bytes: &[u8], expected: &str) -> bool {
    bytes == expected.as_bytes() || bytes == cesu8::to_java_cesu8(expected).as_ref()
}

fn matches_value(cursor: &mut Walk<'_>, tag: Tag, value: &Value, depth: usize) -> Result<bool> {
    ensure!(depth <= 256, "NBT nesting limit exceeded");
    Ok(match (tag, value) {
        (Tag::Byte, Value::Byte(n)) => cursor.take()? == n.to_be_bytes(),
        (Tag::Short, Value::Short(n)) => cursor.take()? == n.to_be_bytes(),
        (Tag::Int, Value::Int(n)) => cursor.take()? == n.to_be_bytes(),
        (Tag::Long, Value::Long(n)) => cursor.take()? == n.to_be_bytes(),
        // Compare the sign of zero and every bit of a NaN payload.
        (Tag::Float, Value::Float(n)) => cursor.take()? == n.to_be_bytes(),
        (Tag::Double, Value::Double(n)) => cursor.take()? == n.to_be_bytes(),
        (Tag::String, Value::String(s)) => text(cursor.string()?, s),
        (Tag::ByteArray, Value::ByteArray(a)) => {
            cursor.len()? == a.len()
                && cursor.bytes.split_off(..a.len()) == Some(bytemuck::cast_slice(a.as_ref()))
        }
        (Tag::IntArray, Value::IntArray(a)) => words(cursor, a, i32::to_be_bytes)?,
        (Tag::LongArray, Value::LongArray(a)) => words(cursor, a, i64::to_be_bytes)?,
        (Tag::List, Value::List(values)) => {
            // For an empty list the declared type may have been restored
            // from the original chunk. It must still be a valid tag.
            let item = cursor.tag()?;
            if cursor.len()? != values.len() {
                return Ok(false);
            }
            for child in values {
                if !matches_value(cursor, item, child, depth + 1)? {
                    return Ok(false);
                }
            }
            true
        }
        (Tag::Compound, Value::Compound(entries)) => {
            for (key, child) in entries {
                let kind = cursor.tag()?;
                // fastnbt reserves these map keys for typed array wrappers.
                if kind == Tag::End
                    || !text(cursor.string()?, key)
                    || matches!(
                        key.as_str(),
                        "__fastnbt_byte_array" | "__fastnbt_int_array" | "__fastnbt_long_array"
                    )
                    || !matches_value(cursor, kind, child, depth + 1)?
                {
                    return Ok(false);
                }
            }
            cursor.tag()? == Tag::End
        }
        _ => false,
    })
}

fn words<T: Copy, const N: usize>(
    cursor: &mut Walk<'_>,
    expected: &[T],
    big_endian: impl Fn(T) -> [u8; N],
) -> Result<bool> {
    if cursor.len()? != expected.len() {
        return Ok(false);
    }
    for &word in expected {
        if cursor.take()? != big_endian(word) {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt_wire::{encode, same_tags};
    use fastnbt::{ByteArray, IntArray, LongArray, nbt};

    #[test]
    fn every_byte_of_a_mixed_chunk_is_checked() -> Result<()> {
        let value = nbt!({
            "byte": -1i8, "short": i16::MIN, "int": 7i32, "long": i64::MIN,
            "floats": [f32::from_bits(0x7fc0_0031), -0.0f32],
            "doubles": [f64::from_bits(0xfff8_0000_0000_0042), f64::INFINITY],
            "🌏\0": ["a\0b", "🍏", "あ", ""],
            "bytes": ByteArray::new(vec![0, -1, 127, -128]),
            "ints": IntArray::new(vec![1, -2, i32::MIN]),
            "longs": LongArray::new(vec![i64::MAX, -2, 3]),
            "chunks": [{"id":"first"}, {"id":"second"}],
            "nested": [[1i16], ["other"]]
        });
        let mut bytes = encode(&value, b"\x0a\x00\x03Map\x00")?;
        assert!(same_tags(&fastnbt::from_bytes(&bytes)?, &value));
        encoded(&bytes, b"Map", &value)?;
        for i in 0..bytes.len() {
            assert!(encoded(&bytes[..i], b"Map", &value).is_err(), "prefix {i}");
            bytes[i] ^= 1;
            assert!(encoded(&bytes, b"Map", &value).is_err(), "changed byte {i}");
            bytes[i] ^= 1;
        }
        bytes.push(0);
        assert!(encoded(&bytes, b"Map", &value).is_err());
        Ok(())
    }

    #[test]
    fn empty_lists_and_arrays_keep_their_own_wire_types() -> Result<()> {
        let value = nbt!({"a":[]});
        let mut bytes = fastnbt::to_bytes(&value)?;
        for kind in 0..=12 {
            bytes[7] = kind;
            encoded(&bytes, b"", &value)?;
            assert!(same_tags(&fastnbt::from_bytes(&bytes)?, &value));
        }
        bytes[7] = 13;
        assert!(encoded(&bytes, b"", &value).is_err());
        let arrays = nbt!({
            "b": ByteArray::new(vec![]), "i": IntArray::new(vec![]),
            "l": LongArray::new(vec![])
        });
        let bytes = fastnbt::to_bytes(&arrays)?;
        encoded(&bytes, b"", &arrays)?;
        assert!(same_tags(&fastnbt::from_bytes(&bytes)?, &arrays));
        let ints = nbt!({"a": IntArray::new(vec![0, 0])});
        let longs = nbt!({"a": LongArray::new(vec![0])});
        assert!(encoded(&fastnbt::to_bytes(&ints)?, b"", &longs).is_err());
        Ok(())
    }

    #[test]
    fn duplicate_keys_and_wrong_list_types_cannot_pass() -> Result<()> {
        let duplicate = b"\x0a\x00\x00\x01\x00\x01x\x08\x01\x00\x01x\x08\x00";
        let both = nbt!({"x":8i8, "y":8i8});
        assert!(encoded(duplicate, b"", &both).is_err());
        assert!(encoded(duplicate, b"", &nbt!({"x":8i8})).is_err());
        let list = nbt!({"x":[0i32, 0i32]});
        let mut bytes = fastnbt::to_bytes(&list)?;
        bytes[7] = Tag::Float as u8;
        assert!(encoded(&bytes, b"", &list).is_err());
        let mixed = nbt!({"x":[0i32, 0.0f32]});
        assert!(encode(&mixed, b"\x0a\x00\x00\x00").is_err());
        Ok(())
    }

    #[test]
    fn rejects_overlong_modified_utf8_and_reserved_keys() -> Result<()> {
        // An emoji takes six bytes in Java's modified UTF-8.
        let valid = nbt!({"text":"🌏".repeat(10922)});
        let data = encode(&valid, b"\x0a\x00\x00\x00")?;
        assert!(same_tags(&fastnbt::from_bytes(&data)?, &valid));
        let overlong = nbt!({"text":"🌏".repeat(10923)});
        assert!(encode(&overlong, b"\x0a\x00\x00\x00").is_err());
        for name in [
            "__fastnbt_int_array",
            "__fastnbt_byte_array",
            "__fastnbt_long_array",
        ] {
            let mut bytes = b"\x0a\x00\x00\x01".to_vec();
            bytes.extend((name.len() as u16).to_be_bytes());
            bytes.extend(name.as_bytes());
            bytes.extend([0, 0]);
            let expected = Value::Compound([(name.to_string(), Value::Byte(0))].into());
            assert!(fastnbt::from_bytes::<Value>(&bytes).is_err());
            assert!(encoded(&bytes, b"", &expected).is_err());
        }
        Ok(())
    }
}
