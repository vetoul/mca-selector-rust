//! Find the bytes of an existing numeric array without re-encoding its
//! parents. Validate the whole record before publishing a patch.
use super::Walk;
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Tag;
use std::ops::Range;

pub(crate) fn array_payload(
    input: &[u8],
    path: &[String],
    expected: Tag,
    count: usize,
) -> Result<Range<usize>> {
    ensure!(path.len() <= 96, "tag nesting exceeds 96 levels");
    let (mut cursor, _) = Walk::new(input)?;
    let target = Target {
        expected,
        count,
        size: input.len(),
    };
    let span = target.locate(&mut cursor, Tag::Compound, path)?;
    ensure!(
        cursor.bytes.is_empty(),
        "unexpected data following NBT root"
    );
    Ok(span)
}

struct Target {
    expected: Tag,
    count: usize,
    size: usize,
}

impl Target {
    fn locate(&self, cursor: &mut Walk<'_>, kind: Tag, path: &[String]) -> Result<Range<usize>> {
        let Some((key, rest)) = path.split_first() else {
            let width = match kind {
                Tag::ByteArray => 1,
                Tag::IntArray => 4,
                Tag::LongArray => 8,
                _ => bail!("expected a numeric array"),
            };
            ensure!(
                kind == self.expected && cursor.len()? == self.count,
                "array layout changed"
            );
            let start = self.size - cursor.bytes.len();
            cursor.skip(self.count, width)?;
            return Ok(start..self.size - cursor.bytes.len());
        };
        match kind {
            Tag::Compound => {
                let mut found = None;
                loop {
                    let next = cursor.tag()?;
                    if next == Tag::End {
                        return found.context("missing array path");
                    }
                    let name = cursor.string()?;
                    if cesu8::from_java_cesu8(name)? == key.as_str() {
                        ensure!(found.is_none(), "duplicate tag on array path");
                        found = Some(self.locate(cursor, next, rest)?);
                    } else {
                        cursor.skip_value(next)?;
                    }
                }
            }
            Tag::List => {
                let item = cursor.tag()?;
                let count = cursor.len()?;
                let i: usize = key.parse()?;
                ensure!(i < count, "index out of range");
                cursor.skip_values(item, i)?;
                let span = self.locate(cursor, item, rest)?;
                cursor.skip_values(item, count - i - 1)?;
                Ok(span)
            }
            _ => bail!("invalid array path"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn reject_ambiguous_or_incomplete_payloads() {
        let path = ["x".to_owned()];
        let first = b"\x0a\0\0\x0b\0\x01x\0\0\0\x01\0\0\0\x02";
        let mut record = first.to_vec();
        record.push(0);
        assert_eq!(
            array_payload(&record, &path, Tag::IntArray, 1).unwrap(),
            11..15
        );
        for n in 0..record.len() {
            assert!(array_payload(&record[..n], &path, Tag::IntArray, 1).is_err());
        }
        assert!(array_payload(&record, &path, Tag::IntArray, 2).is_err());
        assert!(array_payload(&record, &path, Tag::ByteArray, 1).is_err());
        record.push(0);
        assert!(array_payload(&record, &path, Tag::IntArray, 1).is_err());
        let duplicate = [&first[..], &first[3..], &[0]].concat();
        assert!(
            array_payload(&duplicate, &path, Tag::IntArray, 1)
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );
    }

    #[test]
    fn nested_array_lists_and_modified_utf8_keys() -> Result<()> {
        let key = "2\u{0}🦀";
        let root = nbt!({key:[[I;0],[I;1,-2],[I;3]]});
        let record = fastnbt::to_bytes(&root)?;
        let span = array_payload(&record, &[key.into(), "1".into()], Tag::IntArray, 2)?;
        assert_eq!(&record[span], &[0, 0, 0, 1, 255, 255, 255, 254]);
        for wrong in ["-1", "3", "bad"] {
            assert!(array_payload(&record, &[key.into(), wrong.into()], Tag::IntArray, 2).is_err());
        }
        Ok(())
    }
}
