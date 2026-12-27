//! Borrow numeric section arrays for random access. fastnbt 2.6 exposes
//! its borrowed byte array through an iterator, but indexed reads need
//! the original slice. Use the same typed map as its owned ByteArray.
use serde::{Deserialize, Deserializer, de};
use std::{fmt, ops::Deref};

pub(crate) struct ByteArrayRef<'a>(&'a [i8]);

impl Deref for ByteArrayRef<'_> {
    type Target = [i8];

    fn deref(&self) -> &[i8] {
        self.0
    }
}

impl<'a, 'de: 'a> Deserialize<'de> for ByteArrayRef<'a> {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct Array;

        impl<'de> de::Visitor<'de> for Array {
            type Value = ByteArrayRef<'de>;

            fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt.write_str("an NBT byte array")
            }

            fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                // Requesting &[u8] directly would also accept strings and
                // wider arrays with a matching byte count.
                if map.next_key::<&str>()? != Some("__fastnbt_byte_array") {
                    return Err(de::Error::custom("expected an NBT byte array"));
                }
                let bytes = map.next_value::<&[u8]>()?;
                Ok(ByteArrayRef(bytemuck::cast_slice(bytes)))
            }
        }

        decoder.deserialize_map(Array)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{ByteArray, IntArray, LongArray, Value, nbt};

    #[derive(Deserialize)]
    struct Section<'a> {
        #[serde(borrow, rename = "Blocks")]
        blocks: Option<ByteArrayRef<'a>>,
    }

    #[test]
    fn borrows_signed_bytes_and_rejects_other_tag_types() -> anyhow::Result<()> {
        let data = [-128, 127, -1, 0, 1, 2, 3, 4];
        let bytes = fastnbt::to_bytes(&nbt!({"Blocks":ByteArray::new(data.to_vec())}))?;
        let section: Section = fastnbt::from_bytes(&bytes)?;
        let blocks = section.blocks.unwrap();
        assert_eq!(&*blocks, &data);
        assert!(bytes.as_ptr_range().contains(&blocks.as_ptr().cast()));
        for end in 0..bytes.len() {
            assert!(fastnbt::from_bytes::<Section>(&bytes[..end]).is_err());
        }
        for other in [
            Value::IntArray(IntArray::new(vec![0; 2])),
            Value::LongArray(LongArray::new(vec![0])),
            Value::String("12345678".into()),
            Value::List(vec![Value::Byte(1); 8]),
            Value::List(vec![Value::ByteArray(ByteArray::new(data.to_vec()))]),
            nbt!({"unknown":1}),
        ] {
            let bytes = fastnbt::to_bytes(&nbt!({"Blocks":other}))?;
            assert!(fastnbt::from_bytes::<Section>(&bytes).is_err());
        }
        Ok(())
    }
}
