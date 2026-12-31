//! Preserve NBT metadata that fastnbt::Value does not represent. The root
//! name and the element type of an empty list are both part of the file.
//! Match lists by compound keys and list indices, independently of key order.
//! Borrow raw names so modified UTF-8 is neither decoded nor normalized here.
use crate::region::LIMIT;
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{Tag, Value};
use std::collections::HashMap;
use uuid::Uuid;

#[path = "banner_names.rs"]
mod banner_names;
pub(crate) use banner_names::banners;
#[path = "record_lists.rs"]
mod record_lists;
pub(crate) use record_lists::{PaletteOrder, Records, SectionEdits, Start};
#[path = "list_types.rs"]
mod list_types;
pub(crate) use list_types::ListEdit;
#[path = "list_payload.rs"]
mod list_payload;
pub(crate) use list_payload::{ListPatch, edit_list};
#[path = "query_fields.rs"]
mod query_fields;
pub(crate) use query_fields::Fields;
#[path = "section_names.rs"]
mod section_names;
pub(crate) use section_names::SectionNames;
#[path = "byte_array_ref.rs"]
mod byte_array_ref;
#[path = "section_skip.rs"]
mod section_skip;
pub(crate) use byte_array_ref::ByteArrayRef;
#[path = "terrain_position.rs"]
mod terrain_position;
pub(crate) use terrain_position::move_plain_terrain;
#[path = "terrain_actors.rs"]
mod terrain_actors;
pub(crate) use terrain_actors::skip_terrain_actors;
#[path = "actor_ids.rs"]
mod actor_ids;
pub(crate) use actor_ids::{ActorIds, ActorScope};
#[path = "identity_patch.rs"]
mod identity_patch;
pub(crate) use identity_patch::{ACTOR_REFERENCES, patch_identities};
#[path = "tag_payload.rs"]
mod tag_payload;
pub(crate) use tag_payload::{
    append_field, array_payload, edit_field_name, list_element_type, replace_scalar, resized_array,
    wrap_child,
};
#[path = "structure_tags.rs"]
mod structure_tags;
pub(crate) use structure_tags::StructureTags;
#[path = "reference_table.rs"]
mod reference_table;
pub(crate) use reference_table::{ReferenceTable, References};
#[path = "counters.rs"]
mod counters;
pub(crate) use counters::{NumberEdit, edit_numbers};
#[path = "editable_nbt.rs"]
mod editable_nbt;
pub(crate) use editable_nbt::{ScriptFields, check_script_root, editable, overlay_number};
#[path = "groovy_nbt.rs"]
mod groovy_nbt;
pub(crate) use groovy_nbt::ScriptRecord;
#[path = "verify_nbt.rs"]
mod verify;

// Serde interprets these names as wrappers, not ordinary compound keys.
fn array_marker(key: &str) -> bool {
    matches!(
        key,
        "__fastnbt_byte_array" | "__fastnbt_int_array" | "__fastnbt_long_array"
    )
}

/// Java stores UUIDs as four signed, big-endian words or a string.
pub(crate) fn uuid(value: &Value) -> Option<Uuid> {
    match value {
        Value::IntArray(words) if words.len() == 4 => {
            let mut bytes = [0; 16];
            for (part, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words.iter()) {
                *part = word.to_be_bytes();
            }
            Some(Uuid::from_bytes(bytes))
        }
        Value::String(text) => Uuid::try_parse(text).ok(),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Step<'a> {
    Key(&'a [u8]),
    Index(usize),
}

const MAX_DEPTH: usize = 256;

// Read-only clients can observe string boundaries without building a Value
// tree or tracking list paths. Other walks keep their usual skip behavior.
trait StringSink {
    // A sink can bypass the string callbacks for a complete leaf field.
    // String payloads include the value's two length bytes after the key.
    fn can_skip_leaf(_: &[u8]) -> bool {
        false
    }
    fn observe(&mut self, text: &[u8], remaining: usize) -> Result<()>;
}

impl StringSink for () {
    fn can_skip_leaf(_: &[u8]) -> bool {
        true
    }

    fn observe(&mut self, _: &[u8], _: usize) -> Result<()> {
        Ok(())
    }
}

// Lists of fixed-width numbers (Pos, Motion, Rotation) are contiguous
// like arrays. Check both the signed count and the entire payload before
// advancing. Defer variable-width lists and malformed fields to the walker.
#[inline]
fn after_leaf(kind: Tag, bytes: &[u8]) -> Option<&[u8]> {
    let (width, rest) = match kind {
        Tag::Byte => return bytes.get(1..),
        Tag::Short => return bytes.get(2..),
        Tag::Int | Tag::Float => return bytes.get(4..),
        Tag::Long | Tag::Double => return bytes.get(8..),
        Tag::String => {
            let (len, text) = bytes.split_first_chunk()?;
            return text.get(usize::from(u16::from_be_bytes(*len))..);
        }
        Tag::ByteArray => (1, bytes),
        Tag::IntArray => (4, bytes),
        Tag::LongArray => (8, bytes),
        Tag::List => {
            let (element, rest) = bytes.split_first()?;
            let width = match Tag::try_from(*element).ok()? {
                Tag::Byte => 1,
                Tag::Short => 2,
                Tag::Int | Tag::Float => 4,
                Tag::Long | Tag::Double => 8,
                _ => return None,
            };
            (width, rest)
        }
        _ => return None,
    };
    let (len, payload) = rest.split_first_chunk()?;
    let count = usize::try_from(i32::from_be_bytes(*len)).ok()?;
    payload.get(count.checked_mul(width)?..)
}

struct Walk<'a, S = ()> {
    bytes: &'a [u8],
    path: Vec<Step<'a>>,
    check_strings: bool,
    strings: S,
}

impl<'a> Walk<'a> {
    fn new(bytes: &'a [u8]) -> Result<(Self, &'a [u8])> {
        Self::with_strings(bytes, ())
    }
}

impl<'a, S: StringSink> Walk<'a, S> {
    fn with_strings(bytes: &'a [u8], strings: S) -> Result<(Self, &'a [u8])> {
        let mut cursor = Self {
            bytes,
            path: Vec::new(),
            check_strings: false,
            strings,
        };
        ensure!(cursor.tag()? == Tag::Compound, "expected NBT compound root");
        let name = cursor.string()?;
        Ok((cursor, name))
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (data, rest) = self.bytes.split_first_chunk().context("truncated NBT")?;
        self.bytes = rest;
        Ok(*data)
    }

    fn tag(&mut self) -> Result<Tag> {
        Tag::try_from(self.take::<1>()?[0])
            .ok()
            .context("invalid NBT tag")
    }

    fn len(&mut self) -> Result<usize> {
        usize::try_from(i32::from_be_bytes(self.take()?)).context("negative NBT length")
    }

    #[inline(always)]
    fn raw_string(&mut self) -> Result<&'a [u8]> {
        let n = usize::from(u16::from_be_bytes(self.take()?));
        self.bytes.split_off(..n).context("truncated NBT string")
    }

    #[inline(always)]
    fn string(&mut self) -> Result<&'a [u8]> {
        let text = self.raw_string()?;
        if self.check_strings {
            cesu8::from_java_cesu8(text).context("invalid NBT string")?;
        }
        self.strings.observe(text, self.bytes.len())?;
        Ok(text)
    }

    fn skip(&mut self, count: usize, width: usize) -> Result<()> {
        let n = count.checked_mul(width).context("NBT length overflow")?;
        self.bytes = self.bytes.get(n..).context("truncated NBT payload")?;
        Ok(())
    }

    // Only containers can contain typed empty lists. Skip arrays and entire
    // lists of fixed-width scalars in constant time.
    fn visit(
        &mut self,
        kind: Tag,
        count: usize,
        found: &mut impl FnMut(&[Step<'a>], Tag, usize, usize) -> Result<()>,
    ) -> Result<()> {
        self.visit_inner::<true>(kind, count, self.path.len(), found)
    }

    /// Reading scalar fields needs the same bounds checks, but no list
    /// callbacks or path allocation for the sections we pass over.
    fn skip_value(&mut self, kind: Tag) -> Result<()> {
        self.skip_values(kind, 1)
    }

    fn skip_values(&mut self, kind: Tag, count: usize) -> Result<()> {
        self.skip_values_at(kind, count, 0)
    }

    fn skip_values_at(&mut self, kind: Tag, count: usize, depth: usize) -> Result<()> {
        self.visit_inner::<false>(kind, count, depth, &mut |_, _, _, _| Ok(()))
    }

    // Only lists and compounds need a new stack frame. In particular, a
    // palette can contain thousands of names and scalar properties.
    #[inline(always)]
    fn visit_inner<const TRACK: bool>(
        &mut self,
        kind: Tag,
        count: usize,
        depth: usize,
        found: &mut impl FnMut(&[Step<'a>], Tag, usize, usize) -> Result<()>,
    ) -> Result<()> {
        ensure!(depth <= MAX_DEPTH, "NBT nesting limit exceeded");
        match kind {
            Tag::Byte => self.skip(count, 1),
            Tag::Short => self.skip(count, 2),
            Tag::Int | Tag::Float => self.skip(count, 4),
            Tag::Long | Tag::Double => self.skip(count, 8),
            Tag::End => bail!("unexpected NBT end tag"),
            Tag::String => {
                for _ in 0..count {
                    self.string()?;
                }
                Ok(())
            }
            Tag::ByteArray | Tag::IntArray | Tag::LongArray => {
                let width = match kind {
                    Tag::ByteArray => 1,
                    Tag::IntArray => 4,
                    _ => 8,
                };
                for _ in 0..count {
                    let len = self.len()?;
                    self.skip(len, width)?;
                }
                Ok(())
            }
            Tag::Compound | Tag::List => self.containers::<TRACK>(kind, count, depth, found),
        }
    }

    // Pass over runs of simple fields such as palette names and light
    // arrays. Leave nested containers and incomplete fields for the
    // ordinary walk so it retains its depth checks and diagnostics.
    fn skip_leaf_fields(&mut self) -> bool {
        while let Some(rest) = Self::after_named_leaf(self.bytes) {
            self.bytes = rest;
        }
        if let [0, rest @ ..] = self.bytes {
            self.bytes = rest;
            return true;
        }
        false
    }

    #[inline]
    fn after_named_leaf(bytes: &[u8]) -> Option<&[u8]> {
        let ([id, hi, lo], rest) = bytes.split_first_chunk()?;
        let key = usize::from(u16::from_be_bytes([*hi, *lo]));
        let kind = Tag::try_from(*id).ok()?;
        let (name, value) = rest.split_at_checked(key)?;
        let tail = after_leaf(kind, value)?;
        // Numeric payload bytes are opaque. A string leaf also needs its
        // length and contents checked by the sink.
        let text = if kind == Tag::String {
            &rest[..rest.len() - tail.len()]
        } else {
            name
        };
        S::can_skip_leaf(text).then_some(tail)
    }

    fn containers<const TRACK: bool>(
        &mut self,
        kind: Tag,
        count: usize,
        depth: usize,
        found: &mut impl FnMut(&[Step<'a>], Tag, usize, usize) -> Result<()>,
    ) -> Result<()> {
        // A numeric list adds one level for the field and one for its
        // elements. Tracked walks must still observe even empty lists.
        let skip_leaves = !TRACK && !self.check_strings && depth + 2 <= MAX_DEPTH;
        for _ in 0..count {
            match kind {
                Tag::Compound => loop {
                    if skip_leaves && self.skip_leaf_fields() {
                        break;
                    }
                    let next = self.tag()?;
                    if next == Tag::End {
                        break;
                    }
                    let key = self.string()?;
                    if TRACK {
                        self.path.push(Step::Key(key));
                    }
                    self.visit_inner::<TRACK>(next, 1, depth + 1, found)?;
                    if TRACK {
                        self.path.pop();
                    }
                },
                Tag::List => {
                    let remaining = self.bytes.len();
                    let item = self.tag()?;
                    let n = self.len()?;
                    found(&self.path, item, n, remaining)?;
                    if n == 0 {
                        continue;
                    }
                    if TRACK && matches!(item, Tag::Compound | Tag::List) {
                        for index in 0..n {
                            self.path.push(Step::Index(index));
                            self.visit_inner::<TRACK>(item, 1, depth + 1, found)?;
                            self.path.pop();
                        }
                    } else {
                        self.visit_inner::<TRACK>(item, n, depth + 1, found)?;
                    }
                }
                _ => unreachable!(),
            }
        }
        Ok(())
    }
}

pub(crate) fn encode(value: &Value, original: &[u8]) -> Result<Vec<u8>> {
    encode_edit(value, original, &ListEdit::Unchanged)
}

pub(crate) fn encode_edit(value: &Value, original: &[u8], edit: &ListEdit<'_>) -> Result<Vec<u8>> {
    encode_inputs(value, original, edit, None)
}

pub(crate) fn encode_inputs<'a>(
    value: &Value,
    original: &'a [u8],
    edit: &'a ListEdit<'a>,
    incoming: Option<(&'a [u8], &'a ListEdit<'a>)>,
) -> Result<Vec<u8>> {
    let (input, name) = Walk::new(original)?;
    let mut out = fastnbt::to_bytes(value)?;
    ensure!(out.len() + name.len() <= LIMIT, "edited NBT exceeds 32 MiB");
    if !name.is_empty() {
        out.splice(1..3, original[1..3 + name.len()].iter().copied());
    }

    let mut lists = HashMap::new();
    let mut budget = LIMIT;
    let mut gather = |mut input: Walk<'a>, edit: &'a ListEdit<'a>| {
        input.visit(Tag::Compound, 1, &mut |path, item, len, _| {
            if item != Tag::End && (len == 0 || edit.empties(path)) {
                let mut path = path.to_vec();
                if !edit.remap(&mut path) {
                    return Ok(());
                }
                budget = budget
                    .checked_sub(64 + std::mem::size_of_val(path.as_slice()))
                    .context("too many typed empty NBT lists")?;
                lists.entry(path).or_insert(u8::from(item));
            }
            Ok(())
        })
    };
    gather(input, edit)?;
    if let Some((other, moves)) = incoming {
        gather(Walk::new(other)?.0, moves)?;
    }
    if !lists.is_empty() {
        let mut patches = Vec::new();
        let (mut output, _) = Walk::new(&out)?;
        output.visit(Tag::Compound, 1, &mut |path, item, len, remaining| {
            if len == 0 && item == Tag::End {
                if let Some(&old) = lists.get(path) {
                    patches.push((out.len() - remaining, old));
                }
            } else if edit.inserts_at(path)
                && let Some(&old) = lists.get(path)
            {
                ensure!(u8::from(item) == old, crate::tags::TagInputError::MixedList);
            }
            Ok(())
        })?;
        for (position, item) in patches {
            out[position] = item;
        }
    }
    verify::encoded(&out, name, value).context("edited NBT did not round-trip")?;
    Ok(out)
}

// IEEE equality rejects identical NaNs and equates positive and negative zero.
// On disk both the NaN payload and the sign of zero are significant.
pub(crate) fn same_tags(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits(),
        (Value::Double(a), Value::Double(b)) => a.to_bits() == b.to_bits(),
        (Value::List(a), Value::List(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_tags(x, y))
        }
        (Value::Compound(a), Value::Compound(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, x)| b.get(key).is_some_and(|y| same_tags(x, y)))
        }
        _ => left == right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_and_untracked_walks_agree_on_all_leaf_types_and_truncations() -> Result<()> {
        use fastnbt::{ByteArray, IntArray, LongArray, nbt};
        let value = nbt!({
            "byte": -1i8, "short": -2i16, "int": 3i32, "long": -4i64,
            "floats": [0.25f32, 0.5f32], "double": 1.5f64,
            "names": ["", "mixed", "🌏"], "rows": [{"id":"foo"},{"id":"bar"}],
            "byte_arrays": [ByteArray::new(vec![1, 2]), ByteArray::new(vec![])],
            "int_arrays": [IntArray::new(vec![]), IntArray::new(vec![3, 4])],
            "long_arrays": [LongArray::new(vec![5, 6]), LongArray::new(vec![7])],
        });
        let bytes = fastnbt::to_bytes(&value)?;
        assert!(same_tags(&editable(&bytes)?, &value));
        for n in 0..bytes.len() {
            assert!(editable(&bytes[..n]).is_err(), "truncated at {n}");
        }
        let read = |data: &[u8], track| -> Result<()> {
            let (mut reader, _) = Walk::new(data)?;
            if track {
                reader.visit(Tag::Compound, 1, &mut |_, _, _, _| Ok(()))?;
            } else {
                reader.skip_value(Tag::Compound)?;
            }
            assert!(reader.path.is_empty() && reader.bytes.is_empty());
            Ok(())
        };
        for track in [false, true] {
            read(&bytes, track)?;
            for n in 0..bytes.len() {
                assert!(read(&bytes[..n], track).is_err(), "truncated at {n}");
            }
            // Root is depth 0. The leaf must count toward the depth limit.
            for depth in [256, 257] {
                for leaf in [&[1, 0, 0, 42][..], &[8, 0, 0, 0, 1, b'x']] {
                    let mut nested = [10, 0, 0].repeat(depth);
                    nested.extend(leaf);
                    nested.resize(nested.len() + depth, 0);
                    assert_eq!(read(&nested, track).is_ok(), depth == 256);
                    assert_eq!(editable(&nested).is_ok(), depth == 256);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn numeric_list_elements_count_toward_the_nesting_limit() -> Result<()> {
        for depth in [MAX_DEPTH - 2, MAX_DEPTH - 1, MAX_DEPTH] {
            for count in [0u8, 1] {
                let mut data = vec![10, 0, 0, 9, 0, 1, b'x', Tag::Byte as u8, 0, 0, 0, count];
                data.resize(data.len() + count as usize, 42);
                data.extend([0, 77]);
                let (mut input, _) = Walk::new(&data)?;
                let result = input.skip_values_at(Tag::Compound, 1, depth);
                let allowed = depth + 1 + count as usize <= MAX_DEPTH;
                assert_eq!(result.is_ok(), allowed, "depth={depth}, count={count}");
                if allowed {
                    assert_eq!(input.bytes, &[77]);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn skipped_scalar_runs_and_palette_entries_match_the_tracked_walk() {
        // Three palette entries, including a nested compound and empty strings.
        let mut bytes = b"\x08\0\x04Name\0\x0dminecraft:air\0".to_vec();
        bytes.extend(b"\x08\0\x04Name\0\x04test\x0a\0\x0aProperties\x08\0\x01a\0\x01b\0\0");
        bytes.extend([8, 0, 0, 0, 0, 0]);
        // Mixed numeric fields, arrays, then another scalar run. The
        // byte after the compound belongs to the parent.
        for (tag, width) in [
            (Tag::Byte, 1),
            (Tag::Short, 2),
            (Tag::Int, 4),
            (Tag::Long, 8),
            (Tag::Float, 4),
            (Tag::Double, 8),
        ] {
            bytes.extend([tag as u8, 0, 1, b'a' + tag as u8]);
            bytes.extend(&[0xff; 8][..width]);
            bytes.extend([9, 0, 1, b'p', tag as u8, 0, 0, 0, 2]);
            bytes.extend(&[0xff; 16][..2 * width]);
            bytes.extend([9, 0, 0, tag as u8, 0, 0, 0, 0]);
        }
        for (tag, width) in [(Tag::ByteArray, 1), (Tag::IntArray, 4), (Tag::LongArray, 8)] {
            bytes.extend([tag as u8, 0, 1, b'A', 0, 0, 0, 2]);
            bytes.extend_from_slice(&[0xff; 16][..2 * width]);
            bytes.extend([tag as u8, 0, 0, 0, 0, 0, 0]);
        }
        bytes.extend(b"\x08\0\x01i\0\x0fminecraft:water\x03\0\x01x\0\0\0\x09\0");
        let end = bytes.len();
        bytes.extend([1, 0, 0, 42, 0]);
        let walk = |data: &[u8], track: bool, check_strings: bool| {
            let mut input = Walk {
                bytes: data,
                path: Vec::new(),
                check_strings,
                strings: (),
            };
            if track {
                input.visit(Tag::Compound, 4, &mut |_, _, _, _| Ok(()))
            } else {
                input.skip_values(Tag::Compound, 4)
            }
            .map(|()| data.len() - input.bytes.len())
            .map_err(|err| err.to_string())
        };
        for check in [false, true] {
            assert_eq!(walk(&bytes, false, check), Ok(end));
            for i in 0..end {
                let truncated = walk(&bytes[..i], false, check);
                assert!(truncated.is_err(), "truncated at {i}");
                assert_eq!(truncated, walk(&bytes[..i], true, check));
                let mut changed = bytes.clone();
                for value in [0, 1, 8, 9, 10, 12, 13, 0xff] {
                    changed[i] = value;
                    assert_eq!(
                        walk(&changed, false, check),
                        walk(&changed, true, check),
                        "byte {i} set to {value}, check_strings={check}"
                    );
                }
            }
        }
    }

    #[test]
    fn skipped_string_lengths_can_both_reach_the_unsigned_limit() -> Result<()> {
        let mut data = vec![Tag::String as u8];
        for _ in 0..2 {
            data.extend(u16::MAX.to_be_bytes());
            data.extend(std::iter::repeat_n(b'x', usize::from(u16::MAX)));
        }
        data.extend([0, 42]);
        let mut input = Walk {
            bytes: &data,
            path: Vec::new(),
            check_strings: false,
            strings: (),
        };
        input.skip_value(Tag::Compound)?;
        assert_eq!(input.bytes, &[42]);
        Ok(())
    }

    #[test]
    fn round_trip_preserves_float_bits_when_editing_a_sibling() -> Result<()> {
        let float = f32::from_bits(0x7fc0_0004);
        let double = f64::from_bits(0xfff8_0000_0000_0042);
        assert!(!same_tags(
            &Value::Float(float),
            &Value::Float(f32::from_bits(float.to_bits() + 1))
        ));
        assert!(!same_tags(&Value::Double(0.0), &Value::Double(-0.0)));
        let mut value = fastnbt::nbt!({
            "nested":[{"floats":[float, -0.0f32, f32::INFINITY], "double":double}],
            "other":123,
        });
        let original = fastnbt::to_bytes(&value)?;
        let Value::Compound(root) = &mut value else {
            unreachable!()
        };
        root.insert("other".into(), Value::Int(456));
        let bytes = encode(&value, &original)?;
        let decoded: Value = fastnbt::from_bytes(&bytes)?;
        let Value::Compound(root) = decoded else {
            unreachable!()
        };
        assert_eq!(root["other"], Value::Int(456));
        let Value::List(items) = &root["nested"] else {
            unreachable!()
        };
        let Value::Compound(nested) = &items[0] else {
            unreachable!()
        };
        let Value::Double(actual) = nested["double"] else {
            unreachable!()
        };
        assert_eq!(actual.to_bits(), double.to_bits());
        let Value::List(floats) = &nested["floats"] else {
            unreachable!()
        };
        assert_eq!(floats.len(), 3);
        for (got, expected) in floats.iter().zip([float, -0.0, f32::INFINITY]) {
            let Value::Float(got) = got else {
                unreachable!()
            };
            assert_eq!(got.to_bits(), expected.to_bits());
        }
        Ok(())
    }

    #[test]
    fn keeps_named_root_and_typed_empty_lists_by_path() -> Result<()> {
        // Two entries in a list of compounds both have a list named "x".
        // The first holds empty ints, the second holds empty compounds.
        let original = b"\x0a\x00\x04Test\
            \x09\x00\x01a\x0a\x00\x00\x00\x02\
            \x09\x00\x01x\x03\x00\x00\x00\x00\x00\
            \x09\x00\x01x\x0a\x00\x00\x00\x00\x00\
            \x09\x00\x01b\x09\x00\x00\x00\x02\
            \x08\x00\x00\x00\x00\x04\x00\x00\x00\x00\
            \x00";
        let mut value = editable(original)?;
        assert!(same_tags(&value, &fastnbt::from_bytes(original)?));
        let Value::Compound(root) = &mut value else {
            unreachable!()
        };
        root.insert("other".into(), Value::Long(42));
        let encoded = encode(&value, original)?;
        assert!(encoded.starts_with(b"\x0a\x00\x04Test"));
        assert!(encoded.windows(29).any(|data| data == &original[7..36]));
        let nested = &original[36..original.len() - 1];
        assert!(encoded.windows(nested.len()).any(|data| data == nested));
        Ok(())
    }

    #[test]
    fn changing_element_type_does_not_reuse_previous_empty_list_type() -> Result<()> {
        let original = b"\x0a\x00\x00\x09\x00\x01x\x03\x00\x00\x00\x00\x00";
        let filled = fastnbt::nbt!({"x":["one"]});
        let result = encode(&filled, original)?;
        assert_eq!(result[7], Tag::String as u8);
        assert_eq!(fastnbt::from_bytes::<Value>(&result)?, filled);
        Ok(())
    }

    #[test]
    fn rejects_truncated_lengths_and_absurd_nesting_without_reading_past_the_end() {
        let root = fastnbt::nbt!({});
        for input in [
            &b"\x0a\xff\xff"[..],
            b"\x0a\x00\x00\x07\x00\x00\x7f\xff\xff\xff",
            b"\x0a\x00\x00\x09\x00\x00\x00\x00\x00\x00\x01\x00",
            b"\x0a\x00\x00\x0b\x00\x00\xff\xff\xff\xff",
            b"\x0a\x00\x00\x0c\x00\x00\x00\x00\x00\x01\x00",
        ] {
            assert!(encode(&root, input).is_err());
        }
        let mut deep = b"\x0a\x00\x00".repeat(260);
        deep.resize(deep.len() + 260, 0);
        assert!(encode(&root, &deep).is_err());
    }
}
