//! Splice a structure reference compound without reserializing terrain,
//! including opaque mod payloads, named roots and typed empty lists.
use super::Walk;
use crate::region::LIMIT;
use anyhow::{Context, Result, ensure};
use fastnbt::Tag;
use std::{collections::BTreeMap, ops::Range};

pub(crate) type References = BTreeMap<String, Vec<i64>>;

pub(crate) struct ReferenceTable {
    pub arrays: References,
    payload: Range<usize>,
    insert: Option<Parent>,
}

#[derive(Clone, Copy)]
enum Parent {
    Root,
    Level,
    Structures,
}

impl ReferenceTable {
    pub fn read(data: &[u8], budget: &mut usize) -> Result<Self> {
        let (mut cursor, _) = Walk::new(data)?;
        let table = Self::locate(&mut cursor, data.len(), Parent::Root, budget)?;
        ensure!(cursor.bytes.is_empty(), "trailing data after terrain NBT");
        Ok(table)
    }

    fn locate(
        cursor: &mut Walk<'_>,
        size: usize,
        parent: Parent,
        budget: &mut usize,
    ) -> Result<Self> {
        let mut found = None;
        loop {
            let at = size - cursor.bytes.len();
            let tag = cursor.tag()?;
            if tag == Tag::End {
                return Ok(found.unwrap_or_else(|| Self {
                    arrays: References::new(),
                    payload: at..at,
                    insert: Some(parent),
                }));
            }
            let name = cursor.string()?;
            let child = match (parent, name) {
                (Parent::Root, b"Level") => Some(Parent::Level),
                (Parent::Root | Parent::Level, b"Structures" | b"structures") => {
                    Some(Parent::Structures)
                }
                (Parent::Structures, b"References" | b"references") => None,
                _ => {
                    cursor.skip_value(tag)?;
                    continue;
                }
            };
            ensure!(
                tag == Tag::Compound && found.is_none(),
                "ambiguous or invalid structure reference path"
            );
            found = Some(match child {
                Some(next) => Self::locate(cursor, size, next, budget)?,
                None => Self::arrays(cursor, size, budget)?,
            });
        }
    }

    fn arrays(cursor: &mut Walk<'_>, size: usize, budget: &mut usize) -> Result<Self> {
        let start = size - cursor.bytes.len();
        let mut arrays = References::new();
        loop {
            match cursor.tag()? {
                Tag::End => break,
                Tag::LongArray => (),
                _ => anyhow::bail!("expected structure reference long array"),
            }
            let key = cesu8::from_java_cesu8(cursor.string()?)?.into_owned();
            let count = cursor.len()?;
            let bytes = cursor.bytes;
            cursor.skip(count, 8)?;
            // Charge the raw array and a conservative allowance for each
            // map entry before reserving any space for decoded coordinates.
            *budget = budget
                .checked_sub(128 + key.len() + count * 8)
                .context("structure reference tables exceed memory budget")?;
            let ids = bytes[..count * 8]
                .as_chunks::<8>()
                .0
                .iter()
                .copied()
                .map(i64::from_be_bytes)
                .collect();
            ensure!(
                arrays.insert(key, ids).is_none(),
                "duplicate structure reference key"
            );
        }
        Ok(Self {
            arrays,
            payload: start..size - cursor.bytes.len(),
            insert: None,
        })
    }

    pub fn replace(self, data: &mut Vec<u8>, next: &References) -> Result<bool> {
        if self.arrays == *next {
            return Ok(false);
        }
        self.write(data, next)
    }

    pub(crate) fn retain(mut self, data: &mut Vec<u8>, keep: impl Fn(i64) -> bool) -> Result<bool> {
        let mut changed = false;
        for ids in self.arrays.values_mut() {
            let len = ids.len();
            ids.retain(|&id| keep(id));
            changed |= ids.len() != len;
        }
        if !changed {
            return Ok(false);
        }
        self.write(data, &self.arrays)
    }

    fn write(&self, data: &mut Vec<u8>, next: &References) -> Result<bool> {
        let mut bytes = Vec::new();
        if let Some(parent) = self.insert {
            match parent {
                Parent::Root => bytes.extend_from_slice(b"\x0a\0\x0astructures"),
                Parent::Level => bytes.extend_from_slice(b"\x0a\0\x0aStructures"),
                Parent::Structures => (),
            }
            bytes.extend_from_slice(b"\x0a\0\x0aReferences");
        }
        for (key, ids) in next {
            let key = cesu8::to_java_cesu8(key);
            bytes.push(Tag::LongArray as u8);
            bytes.extend_from_slice(
                &u16::try_from(key.len())
                    .context("structure key too long")?
                    .to_be_bytes(),
            );
            bytes.extend_from_slice(&key);
            bytes.extend_from_slice(&i32::try_from(ids.len())?.to_be_bytes());
            for id in ids {
                bytes.extend_from_slice(&id.to_be_bytes());
            }
        }
        bytes.push(Tag::End as u8);
        if matches!(self.insert, Some(Parent::Root | Parent::Level)) {
            bytes.push(Tag::End as u8);
        }
        ensure!(
            data.len() - self.payload.len() + bytes.len() <= LIMIT,
            "structure references exceed chunk limit"
        );
        data.splice(self.payload.clone(), bytes);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{Value, nbt};

    fn read(data: &[u8]) -> Result<ReferenceTable> {
        let mut budget = LIMIT;
        ReferenceTable::read(data, &mut budget)
    }

    #[test]
    fn preserves_bytes_outside_the_table_including_named_root_and_typed_lists() -> Result<()> {
        let prefix =
            b"\x0a\0\x03abc\x09\0\x04list\x0a\0\0\0\0\x0a\0\x0astructures\x0a\0\x0areferences";
        let suffix = b"\0\x01\0\x01b\x05\0";
        let mut data = [&prefix[..], &[0], &suffix[..]].concat();
        let next = References::from([("mod:🌍".into(), vec![-1, 17])]);
        assert!(read(&data)?.replace(&mut data, &next)?);
        assert!(data.starts_with(prefix) && data.ends_with(suffix));
        let saved = data.clone();
        assert_eq!(read(&data)?.arrays, next);
        assert!(!read(&data)?.replace(&mut data, &next)?);
        assert_eq!(data, saved);
        assert_eq!(
            fastnbt::from_bytes::<Value>(&data)?,
            nbt!({"list":[], "structures":{
            "references":{"mod:🌍":[L;-1i64,17i64]}}, "b":5i8})
        );
        Ok(())
    }

    #[test]
    fn refuses_truncation_ambiguous_tables_and_excessive_allocation() -> Result<()> {
        let input = fastnbt::to_bytes(&nbt!({"structures":{"References":{"a":[L;0i64]}}}))?;
        for end in 0..input.len() {
            assert!(read(&input[..end]).is_err());
        }
        let mut budget = 32;
        assert!(ReferenceTable::read(&input, &mut budget).is_err());
        for invalid in [
            nbt!({"structures":{"References":{},"references":{}}}),
            nbt!({"structures":{},"Structures":{}}),
            nbt!({"Level":{},"structures":{}}),
            nbt!({"structures":{"References":{"x":[I;1]}}}),
        ] {
            assert!(read(&fastnbt::to_bytes(&invalid)?).is_err());
        }
        Ok(())
    }
}
