//! Edit a single homogeneous list without re-encoding the surrounding tree.
//! Keep raw entries intact, including the types of nested empty lists.
use super::{
    Walk,
    tag_payload::{encode_field, locate, replace_payload},
};
use crate::tags::{TagInputError, tag_type};
use anyhow::{Result, ensure};
use fastnbt::{Tag, Value};

pub(crate) enum ListPatch<'a> {
    // A clipboard subtree already has an encoding with the original list types.
    Insert(Value, Option<(&'a [u8], &'a [String])>),
    Remove,
    Swap(usize),
    Move(usize),
}

/// Locate the list once, then scan at most as far as the last affected row.
/// The cursor skips fixed-width scalars in bulk. No offset table is needed.
pub(crate) fn edit_list(
    input: &[u8],
    path: &[String],
    len: usize,
    index: usize,
    patch: &ListPatch<'_>,
) -> Result<Vec<u8>> {
    let span = locate(input, path, Tag::List, None)?;
    let mut cursor = Walk {
        bytes: &input[span.clone()],
        path: Vec::new(),
        check_strings: false,
        strings: (),
    };
    let item = cursor.tag()?;
    ensure!(cursor.len()? == len, "list length changed");
    ensure!(len == 0 || item != Tag::End, "missing list type");
    let mut advance = |count| -> Result<usize> {
        if count > 0 {
            cursor.skip_values(item, count)?;
        }
        Ok(span.end - cursor.bytes.len())
    };
    let header = span.start;
    match patch {
        ListPatch::Insert(value, source) => {
            ensure!(index <= len, "Index out of range");
            let kind = tag_type(value);
            ensure!(item == Tag::End || item == kind, TagInputError::MixedList);
            let start = if index == len {
                span.end
            } else {
                advance(index)?
            };
            let field;
            let payload = if let Some((bytes, source_path)) = source {
                &bytes[locate(bytes, source_path, kind, None)?]
            } else {
                field = encode_field("", value)?;
                // Anonymous root, item type and empty key, then the payload and End.
                &field[6..field.len() - 1]
            };
            let mut out = replace_payload(input, start..start, payload)?;
            out[header] = kind.into();
            out[header + 1..header + 5].copy_from_slice(&i32::try_from(len + 1)?.to_be_bytes());
            Ok(out)
        }
        ListPatch::Remove => {
            ensure!(index < len, "Index out of range");
            let start = advance(index)?;
            let end = advance(1)?;
            let mut out = replace_payload(input, start..end, &[])?;
            // Preserve the declared item type even after deleting the last row.
            out[header + 1..header + 5].copy_from_slice(&i32::try_from(len - 1)?.to_be_bytes());
            Ok(out)
        }
        ListPatch::Move(to) | ListPatch::Swap(to) => {
            let to = *to;
            ensure!(index < len && to < len, "Index out of range");
            if index == to {
                return Ok(input.to_vec());
            }
            let first = advance(index.min(to))?;
            let left_end = advance(1)?;
            let last = advance(index.abs_diff(to) - 1)?;
            let right_end = advance(1)?;
            let left = &input[first..left_end];
            let middle = &input[left_end..last];
            let right = &input[last..right_end];
            // A drag shifts intervening rows. A keyboard swap leaves them in order
            // between the endpoints, which may have different encoded lengths.
            let spans = match patch {
                ListPatch::Move(_) if index < to => [middle, right, left],
                ListPatch::Move(_) => [right, left, middle],
                _ => [right, middle, left],
            };
            let mut out = Vec::with_capacity(input.len());
            out.extend_from_slice(&input[..first]);
            for part in spans {
                out.extend_from_slice(part);
            }
            out.extend_from_slice(&input[right_end..]);
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{ByteArray, IntArray, LongArray, nbt};

    // Compare the direct edit with independent Vec operations followed by
    // fastnbt serialization. One-key compounds keep their encoding deterministic.
    fn encode(rows: Vec<Value>) -> Vec<u8> {
        let root = std::collections::HashMap::from([("rows", Value::List(rows))]);
        fastnbt::to_bytes(&root).unwrap()
    }

    #[test]
    fn every_list_type_supports_insert_move_swap_and_remove() -> Result<()> {
        let path = ["rows".to_string()];
        let sample = |i: i32| {
            let count = i as usize;
            [
                Value::Byte(i as i8),
                Value::Short(-(i as i16)),
                Value::Int(i),
                Value::Long(i64::from(i) << 42),
                Value::Float(f32::from_bits(0x7fc0_0000 + i as u32)),
                Value::Double(-f64::from(i)),
                Value::ByteArray(ByteArray::new(vec![-1; count])),
                Value::String("a\0🌍".repeat(count)),
                Value::List(vec![Value::Short(-2); count]),
                nbt!({"name": "abc".repeat(count)}),
                Value::IntArray(IntArray::new(vec![i; count])),
                Value::LongArray(LongArray::new(vec![i64::MIN; count])),
            ]
        };
        for kind in 0..12 {
            let rows: Vec<_> = (0..4).map(|i| sample(i)[kind].clone()).collect();
            let empty = encode(vec![]);
            let first = ListPatch::Insert(rows[0].clone(), None);
            assert_eq!(
                edit_list(&empty, &path, 0, 0, &first)?,
                encode(vec![rows[0].clone()])
            );
            let input = encode(rows.clone());
            let edit = |index, patch| edit_list(&input, &path, rows.len(), index, &patch);
            for at in 0..=rows.len() {
                let mut inserted = rows.clone();
                let new = sample(5)[kind].clone();
                inserted.insert(at, new.clone());
                assert_eq!(edit(at, ListPatch::Insert(new, None))?, encode(inserted));
                if at == rows.len() {
                    break;
                }
                let mut removed = rows.clone();
                removed.remove(at);
                assert_eq!(edit(at, ListPatch::Remove)?, encode(removed));
                for to in 0..rows.len() {
                    let mut moved = rows.clone();
                    let row = moved.remove(at);
                    moved.insert(to, row);
                    assert_eq!(edit(at, ListPatch::Move(to))?, encode(moved));
                    let mut swapped = rows.clone();
                    swapped.swap(at, to);
                    assert_eq!(edit(at, ListPatch::Swap(to))?, encode(swapped));
                }
            }
        }
        Ok(())
    }
}
