//! Locate one tag in an existing record without re-encoding its parents.
//! Walk the entire record so duplicate keys and trailing data are rejected.
use super::Walk;
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Tag;
use std::{ops::Range, sync::Arc};

/// Copy unchanged spans directly into the history buffer. The caller validates
/// the replacement against the decoded tag before publishing this revision.
pub(crate) fn replace_payload(
    input: &[u8],
    span: Range<usize>,
    payload: &[u8],
) -> Result<Arc<[u8]>> {
    if span.len() == payload.len() {
        let mut bytes = Arc::<[u8]>::from(input);
        Arc::get_mut(&mut bytes).unwrap()[span].copy_from_slice(payload);
        return Ok(bytes);
    }
    let len = input.len() - span.len() + payload.len();
    ensure!(len <= crate::region::LIMIT, "edited NBT exceeds 32 MiB");
    let mut bytes = Arc::<[u8]>::from_iter(std::iter::repeat_n(0, len));
    let dest = Arc::get_mut(&mut bytes).unwrap();
    let end = span.start + payload.len();
    dest[..span.start].copy_from_slice(&input[..span.start]);
    dest[span.start..end].copy_from_slice(payload);
    dest[end..].copy_from_slice(&input[span.end..]);
    Ok(bytes)
}

/// Compound fields have no count or length prefix on their parent. Insert
/// before its End tag, preserving sibling order, list headers and root name.
pub(crate) fn append_field(
    input: &[u8],
    parent: &[String],
    name: &str,
    value: &fastnbt::Value,
) -> Result<Arc<[u8]>> {
    let span = locate(input, parent, Tag::Compound, None)?;
    let end = span.end - 1;
    // Let fastnbt handle modified UTF-8, scalar widths and nested payloads.
    // Strip the anonymous root header and its terminator from this single field.
    let field = fastnbt::to_bytes(&std::collections::HashMap::from([(name, value)]))?;
    let (body, root_name) = Walk::new(&field)?;
    ensure!(
        root_name.is_empty() && body.bytes.len() > 1 && body.bytes.last() == Some(&0),
        "invalid field encoding"
    );
    replace_payload(input, end..end, &body.bytes[..body.bytes.len() - 1])
}

pub(crate) fn array_payload(
    input: &[u8],
    path: &[String],
    expected: Tag,
    count: usize,
) -> Result<Range<usize>> {
    ensure!(
        matches!(expected, Tag::ByteArray | Tag::IntArray | Tag::LongArray),
        "expected a numeric array"
    );
    locate(input, path, expected, Some(count))
}

/// An empty Value::List loses its declared element type. Read the original
/// leading tag byte only when the editor asks to insert the first item.
pub(crate) fn list_element_type(input: &[u8], path: &[String]) -> Result<Option<Tag>> {
    let span = locate(input, path, Tag::List, None)?;
    let tag = Tag::try_from(input[span.start])
        .ok()
        .context("invalid list type")?;
    Ok((tag != Tag::End).then_some(tag))
}

pub(crate) fn scalar_payload(input: &[u8], path: &[String], expected: Tag) -> Result<Range<usize>> {
    ensure!(
        matches!(
            expected,
            Tag::Byte | Tag::Short | Tag::Int | Tag::Long | Tag::Float | Tag::Double | Tag::String
        ),
        "expected a scalar"
    );
    locate(input, path, expected, None)
}

fn locate(
    input: &[u8],
    path: &[String],
    expected: Tag,
    count: Option<usize>,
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
    count: Option<usize>,
    size: usize,
}

impl Target {
    fn locate(&self, cursor: &mut Walk<'_>, kind: Tag, path: &[String]) -> Result<Range<usize>> {
        let Some((key, rest)) = path.split_first() else {
            ensure!(kind == self.expected, "tag type changed");
            // Array patches exclude the fixed count. A string replacement
            // includes its two-byte prefix because its byte length can change.
            if let Some(count) = self.count {
                let width = match kind {
                    Tag::ByteArray => 1,
                    Tag::IntArray => 4,
                    Tag::LongArray => 8,
                    _ => bail!("expected a numeric array"),
                };
                ensure!(cursor.len()? == count, "array layout changed");
                let start = self.size - cursor.bytes.len();
                cursor.skip(count, width)?;
                return Ok(start..self.size - cursor.bytes.len());
            }
            let start = self.size - cursor.bytes.len();
            cursor.skip_value(kind)?;
            return Ok(start..self.size - cursor.bytes.len());
        };
        match kind {
            Tag::Compound => {
                let mut found = None;
                loop {
                    let next = cursor.tag()?;
                    if next == Tag::End {
                        return found.context("missing tag path");
                    }
                    let name = cursor.string()?;
                    if cesu8::from_java_cesu8(name)? == key.as_str() {
                        ensure!(found.is_none(), "duplicate tag on edit path");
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
            _ => bail!("invalid tag path"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn field_insert_rejects_ambiguous_or_incomplete_parent_paths() {
        let path = ["c".to_string()];
        let field = fastnbt::Value::Byte(1);
        let first = b"\x0a\0\0\x0a\0\x01c\0";
        let mut input = first.to_vec();
        input.push(0);
        for end in 0..input.len() {
            assert!(append_field(&input[..end], &path, "v", &field).is_err());
        }
        let duplicate = [&first[..], &first[3..], &[0]].concat();
        assert!(append_field(&duplicate, &path, "v", &field).is_err());
        input.push(0);
        assert!(append_field(&input, &path, "v", &field).is_err());
    }

    #[test]
    fn scalar_lookup_checks_the_entire_record_and_type() -> Result<()> {
        let path = ["x".to_string()];
        let first = b"\x0a\0\0\x08\0\x01x\0\x02ok";
        let mut input = first.to_vec();
        input.push(0);
        assert_eq!(scalar_payload(&input, &path, Tag::String)?, 7..11);
        for end in 0..input.len() {
            assert!(scalar_payload(&input[..end], &path, Tag::String).is_err());
        }
        for wrong in [Tag::Int, Tag::ByteArray, Tag::End, Tag::List] {
            assert!(scalar_payload(&input, &path, wrong).is_err());
        }
        let duplicate = [&first[..], &first[3..], &[0]].concat();
        assert!(
            scalar_payload(&duplicate, &path, Tag::String)
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );
        input.push(0);
        assert!(scalar_payload(&input, &path, Tag::String).is_err());
        Ok(())
    }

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
