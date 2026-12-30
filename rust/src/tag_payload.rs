//! Locate one tag in an existing record without re-encoding its parents.
//! Reject ambiguous paths and trailing data while allowing unrelated duplicate keys.
use super::{Walk, verify::matches_value};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{Tag, Value};
use std::ops::Range;

/// Copy unchanged spans directly into the history buffer. The caller validates
/// the replacement against the decoded tag before publishing this revision.
pub(super) fn replace_payload(input: &[u8], span: Range<usize>, payload: &[u8]) -> Result<Vec<u8>> {
    if span.len() == payload.len() {
        let mut bytes = input.to_vec();
        bytes[span].copy_from_slice(payload);
        return Ok(bytes);
    }
    let len = input.len() - span.len() + payload.len();
    ensure!(len <= crate::region::LIMIT, "edited NBT exceeds 32 MiB");
    let mut bytes = Vec::with_capacity(len);
    bytes.extend_from_slice(&input[..span.start]);
    bytes.extend_from_slice(payload);
    bytes.extend_from_slice(&input[span.end..]);
    Ok(bytes)
}

/// Compound fields have no count or length prefix on their parent. Insert
/// before its End tag, preserving sibling order, list headers and root name.
pub(crate) fn append_field(
    input: &[u8],
    parent: &[String],
    name: &str,
    value: &Value,
) -> Result<Vec<u8>> {
    ensure!(!super::array_marker(name), crate::tags::TagInputError::Name);
    let span = locate(input, parent, Tag::Compound, None)?;
    let end = span.end - 1;
    let field = encode_field(name, value)?;
    replace_payload(input, end..end, &field[3..field.len() - 1])
}

/// Encode and verify one named value inside an anonymous compound. For an
/// unnamed list element the caller also strips the type and empty key.
pub(super) fn encode_field(name: &str, value: &Value) -> Result<Vec<u8>> {
    let field = fastnbt::to_bytes(&std::collections::HashMap::from([(name, value)]))?;
    let (mut body, root_name) = Walk::new(&field)?;
    ensure!(
        root_name.is_empty() && body.bytes.len() > 1 && body.bytes.last() == Some(&0),
        "invalid field encoding"
    );
    let tag = body.tag()?;
    ensure!(
        cesu8::from_java_cesu8(body.string()?)? == name
            && matches_value(&mut body, tag, value, 0)?
            && body.bytes == [0],
        "new field did not round-trip"
    );
    Ok(field)
}

/// Copy one payload verbatim, including any empty list declarations.
/// The clipboard uses an unnamed root compound with one empty-string key.
pub(crate) fn wrap_child(input: &[u8], path: &[String], tag: Tag) -> Result<Vec<u8>> {
    let payload = locate(input, path, tag, None)?;
    let size = payload.len() + 7;
    ensure!(size <= crate::region::LIMIT, "edited NBT exceeds 32 MiB");
    let mut bytes = Vec::with_capacity(size);
    bytes.extend([Tag::Compound.into(), 0, 0, tag.into(), 0, 0]);
    bytes.extend_from_slice(&input[payload]);
    bytes.push(Tag::End.into());
    Ok(bytes)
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

/// Insert one numeric word or remove one. Only the array count and the
/// selected span change. Validate the full resulting array against the
/// separate typed edit before publishing the new record.
pub(crate) fn resized_array(
    input: &[u8],
    span: Range<usize>,
    index: usize,
    adding: bool,
    edited: &Value,
) -> Result<Vec<u8>> {
    let (width, count) = match edited {
        Value::ByteArray(a) => (1, a.len()),
        Value::IntArray(a) => (4, a.len()),
        Value::LongArray(a) => (8, a.len()),
        _ => bail!("expected a numeric array"),
    };
    let old_len = span.len() / width;
    ensure!(index <= old_len, "invalid array index");
    let start = span.start + index * width;
    let mut out = if adding {
        ensure!(count == old_len + 1, "invalid array insertion");
        match edited {
            Value::ByteArray(a) => replace_payload(input, start..start, &a[index].to_be_bytes())?,
            Value::IntArray(a) => replace_payload(input, start..start, &a[index].to_be_bytes())?,
            Value::LongArray(a) => replace_payload(input, start..start, &a[index].to_be_bytes())?,
            _ => bail!("expected a numeric array"),
        }
    } else {
        ensure!(
            index < old_len && count + 1 == old_len,
            "invalid array removal"
        );
        replace_payload(input, start..start + width, &[])?
    };
    let header = span.start - 4;
    out[header..span.start].copy_from_slice(&i32::try_from(count)?.to_be_bytes());
    let mut cursor = Walk {
        bytes: &out[header..span.start + count * width],
        path: Vec::new(),
        check_strings: true,
        strings: (),
    };
    ensure!(
        matches_value(&mut cursor, crate::tags::tag_type(edited), edited, 0)?
            && cursor.bytes.is_empty(),
        "resized array did not round-trip"
    );
    Ok(out)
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

fn scalar_payload(input: &[u8], path: &[String], expected: Tag) -> Result<Range<usize>> {
    ensure!(
        matches!(
            expected,
            Tag::Byte | Tag::Short | Tag::Int | Tag::Long | Tag::Float | Tag::Double | Tag::String
        ),
        "expected a scalar"
    );
    locate(input, path, expected, None)
}

/// Validate the original record and read the replacement back in isolation.
/// A scalar is self-contained, even in a list without a per-item tag byte.
pub(crate) fn replace_scalar(
    input: &[u8],
    path: &[String],
    tag: Tag,
    payload: &[u8],
    value: &Value,
) -> Result<Vec<u8>> {
    let span = scalar_payload(input, path, tag)?;
    let start = span.start;
    let bytes = replace_payload(input, span, payload)?;
    let mut cursor = Walk {
        bytes: &bytes[start..start + payload.len()],
        path: Vec::new(),
        check_strings: true,
        strings: (),
    };
    ensure!(
        matches_value(&mut cursor, tag, value, 0)? && cursor.bytes.is_empty(),
        "edited scalar did not round-trip"
    );
    Ok(bytes)
}

/// A compound entry is a type byte, a length-prefixed key and a payload.
/// For a rename keep the payload verbatim, including nested list headers.
/// Record the key position while walking: its original encoding can differ
/// in length from a freshly encoded string.
pub(crate) fn edit_field_name(
    input: &[u8],
    path: &[String],
    tag: Tag,
    new_name: Option<&str>,
) -> Result<Vec<u8>> {
    let (payload, name_start) = locate_named(input, path, tag, None)?;
    let start = name_start.context("select a named tag")?;
    let Some(name) = new_name else {
        return replace_payload(input, start - 1..payload.end, &[]);
    };
    ensure!(!super::array_marker(name), crate::tags::TagInputError::Name);
    let raw = cesu8::to_java_cesu8(name);
    let size = u16::try_from(raw.len()).context("NBT string too long")?;
    let mut key = Vec::with_capacity(2 + raw.len());
    key.extend(size.to_be_bytes());
    key.extend_from_slice(&raw);
    let bytes = replace_payload(input, start..payload.start, &key)?;
    ensure!(
        cesu8::from_java_cesu8(&bytes[start + 2..start + key.len()])? == name,
        "renamed field did not round-trip"
    );
    Ok(bytes)
}

pub(super) fn locate(
    input: &[u8],
    path: &[String],
    expected: Tag,
    count: Option<usize>,
) -> Result<Range<usize>> {
    Ok(locate_named(input, path, expected, count)?.0)
}

fn locate_named(
    input: &[u8],
    path: &[String],
    expected: Tag,
    count: Option<usize>,
) -> Result<(Range<usize>, Option<usize>)> {
    ensure!(path.len() <= 96, "tag nesting exceeds 96 levels");
    let (mut cursor, _) = Walk::new(input)?;
    let mut target = Target {
        name_start: None,
        expected,
        count,
        size: input.len(),
    };
    let span = target.locate(&mut cursor, Tag::Compound, path)?;
    ensure!(
        cursor.bytes.is_empty(),
        "unexpected data following NBT root"
    );
    Ok((span, target.name_start))
}

struct Target {
    name_start: Option<usize>,
    expected: Tag,
    count: Option<usize>,
    size: usize,
}

impl Target {
    fn locate(
        &mut self,
        cursor: &mut Walk<'_>,
        kind: Tag,
        path: &[String],
    ) -> Result<Range<usize>> {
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
                    let name_start = self.size - cursor.bytes.len();
                    let name = cursor.string()?;
                    if cesu8::from_java_cesu8(name)? == key.as_str() {
                        if found.is_some() {
                            return Err(anyhow::Error::new(crate::tags::TagInputError::Lossy)
                                .context("duplicate tag on edit path"));
                        }
                        if rest.is_empty() {
                            self.name_start = Some(name_start);
                        }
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
