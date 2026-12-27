//! The Groovy adapter reads and returns full NBT. In particular, an empty
//! ListTag has an element type that fastnbt::Value cannot represent.
use super::{LIMIT, Walk, editable_nbt, encode};
use anyhow::{Context, Result, ensure};
use fastnbt::{Tag, Value};
use std::{borrow::Cow, collections::HashMap};

pub(crate) struct ScriptRecord<'a> {
    pub value: Value,
    pub bytes: Cow<'a, [u8]>,
    name: &'a [u8],
}

// Copy only records with strings that need Java's modified UTF-8. The
// unmodified spans include array data, which can contain any byte sequence.
struct JavaStrings<'a> {
    input: &'a [u8],
    start: usize,
    converted: Vec<u8>,
}

impl<'a> JavaStrings<'a> {
    fn new(input: &'a [u8]) -> Self {
        Self {
            input,
            start: 0,
            converted: Vec::new(),
        }
    }

    fn convert(&mut self, raw: &[u8], text: Option<&str>, remaining: usize) -> Result<()> {
        if !raw.iter().any(|&b| b == 0 || b >= 0xf0) {
            return Ok(());
        }
        // Editable records have already decoded this string.
        let text = match text {
            Some(text) => Cow::Borrowed(text),
            None => cesu8::from_java_cesu8(raw).context("invalid NBT string")?,
        };
        let java = cesu8::to_java_cesu8(&text);
        let len = u16::try_from(java.len()).context("NBT string too long for Java")?;
        let end = self.input.len() - remaining;
        self.converted
            .extend_from_slice(&self.input[self.start..end - raw.len() - 2]);
        self.converted.extend_from_slice(&len.to_be_bytes());
        self.converted.extend_from_slice(&java);
        ensure!(
            self.converted.len() + remaining <= LIMIT,
            "Script input exceeds 32 MiB"
        );
        self.start = end;
        Ok(())
    }

    fn finish(mut self) -> Cow<'a, [u8]> {
        if self.start == 0 {
            return Cow::Borrowed(self.input);
        }
        self.converted.extend_from_slice(&self.input[self.start..]);
        Cow::Owned(self.converted)
    }
}

impl super::StringSink for JavaStrings<'_> {
    const OBSERVE: bool = true;

    fn observe(&mut self, raw: &[u8], remaining: usize) -> Result<()> {
        self.convert(raw, None, remaining)
    }
}

impl<'a> ScriptRecord<'a> {
    /// Filters and overlays need the wire representation only. Do not
    /// materialize the arrays and maps that the Java callback will build.
    pub fn scan(input: &'a [u8]) -> Result<Cow<'a, [u8]>> {
        ensure!(input.len() <= LIMIT, "Script input exceeds 32 MiB");
        let (mut walk, _) = Walk::with_strings(input, JavaStrings::new(input))?;
        walk.skip_value(Tag::Compound)?;
        ensure!(walk.bytes.is_empty(), "unexpected data following NBT root");
        Ok(walk.strings.finish())
    }

    pub fn read(input: &'a [u8]) -> Result<Self> {
        let (_, name) = Walk::new(input)?;
        let mut strings = JavaStrings::new(input);
        let value = editable_nbt::decode(input, &mut |raw, text, remaining| {
            strings.convert(raw, Some(text), remaining)
        })?;
        Ok(Self {
            value,
            bytes: strings.finish(),
            name,
        })
    }

    /// The adapter emits an unnamed compound. Keep the original root name,
    /// but use the returned list declarations, even when only those changed.
    pub fn finish(
        self,
        mut response: Vec<u8>,
        changed: bool,
        repaired: Option<&Value>,
    ) -> Result<Option<Vec<u8>>> {
        ensure!(
            response.starts_with(&[10, 0, 0]),
            "Invalid script output root"
        );
        if !changed && same_declarations(&self.bytes, &response)? {
            return Ok(None);
        }
        if let Some(value) = repaired {
            response = encode(value, &response)?;
        }
        ensure!(
            response.len() + self.name.len() <= LIMIT,
            "edited NBT exceeds 32 MiB"
        );
        if !self.name.is_empty() {
            response[1..3].copy_from_slice(&(self.name.len() as u16).to_be_bytes());
            response.splice(3..3, self.name.iter().copied());
        }
        Ok(Some(response))
    }
}

// Equal decoded trees can still differ at empty lists. Compare only typed
// declarations, by key and list index. Compound iteration order is arbitrary.
fn same_declarations(before: &[u8], after: &[u8]) -> Result<bool> {
    let mut types = HashMap::new();
    let mut budget = LIMIT;
    Walk::new(before)?
        .0
        .visit(Tag::Compound, 1, &mut |path, kind, len, _| {
            if len == 0 && kind != Tag::End {
                budget = budget
                    .checked_sub(64 + std::mem::size_of_val(path))
                    .context("too many typed empty NBT lists")?;
                types.insert(path.to_vec(), kind);
            }
            Ok(())
        })?;
    let mut same = true;
    Walk::new(after)?
        .0
        .visit(Tag::Compound, 1, &mut |path, kind, len, _| {
            if len == 0 && kind != Tag::End {
                same &= types.remove(path) == Some(kind);
            }
            Ok(())
        })?;
    Ok(same && types.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt_wire::{editable, same_tags};

    // The two identical decoded rows differ only in their list headers.
    fn lists(name: &[u8], types: [u8; 2], reverse_keys: bool) -> Vec<u8> {
        let mut bytes = vec![10];
        bytes.extend_from_slice(&(name.len() as u16).to_be_bytes());
        bytes.extend_from_slice(name);
        let mut rows = vec![9, 0, 1, b'l', 10, 0, 0, 0, 2];
        for ty in types {
            rows.extend_from_slice(&[9, 0, 1, b'x', ty, 0, 0, 0, 0, 0]);
        }
        let other = [9, 0, 1, b'y', 4, 0, 0, 0, 0];
        if reverse_keys {
            bytes.extend_from_slice(&other);
            bytes.extend_from_slice(&rows);
        } else {
            bytes.extend_from_slice(&rows);
            bytes.extend_from_slice(&other);
        }
        bytes.push(0);
        bytes
    }

    #[test]
    fn track_types_by_index_and_key_independently_of_compound_order() -> Result<()> {
        let src = lists(b"terrain", [3, 8], false);
        let input = ScriptRecord::read(&src)?;
        assert!(matches!(input.bytes, Cow::Borrowed(_)));
        assert!(
            input
                .finish(lists(b"", [3, 8], true), false, None)?
                .is_none()
        );
        for (from, to) in [([3, 8], [8, 3]), ([3, 8], [0, 8]), ([0, 8], [4, 8])] {
            let src = lists(b"terrain", from, false);
            let returned = lists(b"", to, true);
            let decoded = editable(&returned)?;
            assert!(same_tags(&editable(&src)?, &decoded));
            let result = ScriptRecord::read(&src)?.finish(returned, false, None)?;
            assert_eq!(result, Some(lists(b"terrain", to, true)));
            let repaired =
                ScriptRecord::read(&src)?.finish(lists(b"", to, true), false, Some(&decoded))?;
            assert!(same_declarations(
                &repaired.unwrap(),
                &lists(b"", to, false)
            )?);
        }
        Ok(())
    }

    #[test]
    fn transcode_text_only_and_preserve_the_raw_root_name() -> Result<()> {
        let standard = "a\0💎".as_bytes();
        let java = b"a\xc0\x80\xed\xa0\xbd\xed\xb2\x8e";
        let record = |name: &[u8], text: &[u8]| {
            let mut buf = vec![10];
            for (prefix, item) in [(0, name), (9, text), (8, b"value".as_slice()), (0, text)] {
                if prefix != 0 {
                    buf.push(prefix);
                }
                buf.extend_from_slice(&(item.len() as u16).to_be_bytes());
                buf.extend_from_slice(item);
                if prefix == 9 {
                    buf.extend_from_slice(&[10, 0, 0, 0, 0]);
                }
            }
            buf.extend_from_slice(&[7, 0, 1, b'a', 0, 0, 0, 4, 0xf0, 0x9f, 0x92, 0x8e, 0]);
            buf
        };
        let source = record(standard, standard);
        let converted = ScriptRecord::read(&source)?;
        assert_eq!(&*converted.bytes, record(java, java));
        assert_eq!(ScriptRecord::scan(&source)?, converted.bytes);
        assert!(matches!(
            ScriptRecord::scan(&converted.bytes)?,
            Cow::Borrowed(_)
        ));
        assert!(matches!(
            ScriptRecord::read(&converted.bytes)?.bytes,
            Cow::Borrowed(_)
        ));
        let output = converted.finish(record(b"", java), true, None)?;
        assert_eq!(output, Some(record(standard, java)));
        Ok(())
    }

    #[test]
    fn scan_names_and_string_lists_without_touching_arrays() -> Result<()> {
        let record = |text: &[u8]| {
            let mut bytes = vec![10, 0, 0];
            // A palette-shaped list of two otherwise skippable compounds.
            bytes.extend([9, 0, 1, b'p', 10, 0, 0, 0, 2]);
            for _ in 0..2 {
                bytes.push(8);
                for _ in 0..2 {
                    bytes.extend((text.len() as u16).to_be_bytes());
                    bytes.extend(text);
                }
                bytes.push(0);
            }
            bytes.extend([9, 0, 1, b's', 8, 0, 0, 0, 2]);
            for _ in 0..2 {
                bytes.extend((text.len() as u16).to_be_bytes());
                bytes.extend(text);
            }
            for (tag, count) in [(7, 8), (11, 2), (12, 1)] {
                bytes.extend([tag, 0, 1, tag, 0, 0, 0, count]);
                bytes.extend([0, 4, 0xf0, 0x9f, 0x92, 0x8e, 0xff, 0]);
            }
            bytes.push(0);
            bytes
        };
        let standard = record("💎".as_bytes());
        let java = record(b"\xed\xa0\xbd\xed\xb2\x8e");
        assert_eq!(&*ScriptRecord::scan(&standard)?, java);
        assert!(matches!(ScriptRecord::scan(&java)?, Cow::Borrowed(_)));
        for end in 0..standard.len() {
            assert!(ScriptRecord::scan(&standard[..end]).is_err(), "end {end}");
        }
        assert!(ScriptRecord::scan(&record(&[0xf0])).is_err());
        Ok(())
    }

    #[test]
    fn reject_truncation_duplicates_and_oversized_modified_utf8() {
        let mut src = lists(b"", [8, 0], false);
        src.pop();
        assert!(ScriptRecord::read(&src).is_err());
        src.extend_from_slice(&[1, 0, 1, b'y', 1, 0]);
        assert!(ScriptRecord::read(&src).is_err());
        let oversized = lists("💎".repeat(12_000).as_bytes(), [1, 2], false);
        assert!(ScriptRecord::read(&oversized).is_err());
        assert!(ScriptRecord::scan(&oversized).is_err());
        let mut trailing = lists(b"", [1, 2], false);
        trailing.push(0);
        assert!(ScriptRecord::scan(&trailing).is_err());
    }
}
